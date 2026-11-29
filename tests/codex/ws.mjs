// Минимальный клиент WebSocket для пробы: Node умеет `WebSocket` без заголовков,
// а app-server ждёт `Authorization: Bearer <capability token>`. Здесь только то,
// что нужно протоколу: рукопожатие, текстовые кадры, фрагменты, ping/pong.

import { randomBytes } from "node:crypto";
import { connect } from "node:net";

export function wsTransport({ host = "127.0.0.1", port, path: p = "/", token, headers = {} }) {
  const listeners = [];
  const errors = [];
  let buffer = Buffer.alloc(0);
  let open = false;
  let fragment = "";
  let fragOp = 0;
  let handshaken = false;
  const outbox = [];

  const socket = connect(port, host);
  const key = randomBytes(16).toString("base64");

  socket.on("connect", () => {
    const lines = [
      `GET ${p} HTTP/1.1`,
      `Host: ${host}:${port}`,
      "Upgrade: websocket",
      "Connection: Upgrade",
      `Sec-WebSocket-Key: ${key}`,
      "Sec-WebSocket-Version: 13",
    ];
    if (token) lines.push(`Authorization: Bearer ${token}`);
    for (const [name, value] of Object.entries(headers)) lines.push(`${name}: ${value}`);
    socket.write(`${lines.join("\r\n")}\r\n\r\n`);
  });

  socket.on("data", (chunk) => {
    buffer = Buffer.concat([buffer, chunk]);
    if (!handshaken) {
      const end = buffer.indexOf("\r\n\r\n");
      if (end < 0) return;
      const head = buffer.subarray(0, end).toString("latin1");
      buffer = buffer.subarray(end + 4);
      if (!/^HTTP\/1\.1 101/.test(head)) {
        errors.push(`рукопожатие отклонено: ${head.split("\r\n")[0]}`);
        socket.destroy();
        return;
      }
      handshaken = true;
      open = true;
      for (const msg of outbox.splice(0)) {
        frame(0x1, Buffer.from(JSON.stringify(msg), "utf8"));
      }
      pump();
      return;
    }
    pump();
  });

  socket.on("error", (e) => errors.push(String(e)));
  socket.on("close", () => {
    open = false;
    errors.push("сокет закрыт");
  });

  function pump() {
    for (;;) {
      if (buffer.length < 2) return;
      const b0 = buffer[0];
      const b1 = buffer[1];
      const fin = (b0 & 0x80) !== 0;
      const op = b0 & 0x0f;
      const masked = (b1 & 0x80) !== 0;
      let len = b1 & 0x7f;
      let off = 2;
      if (len === 126) {
        if (buffer.length < 4) return;
        len = buffer.readUInt16BE(2);
        off = 4;
      } else if (len === 127) {
        if (buffer.length < 10) return;
        len = Number(buffer.readBigUInt64BE(2));
        off = 10;
      }
      let mask = null;
      if (masked) {
        if (buffer.length < off + 4) return;
        mask = buffer.subarray(off, off + 4);
        off += 4;
      }
      if (buffer.length < off + len) return;
      let payload = buffer.subarray(off, off + len);
      buffer = buffer.subarray(off + len);
      if (mask) {
        payload = Buffer.from(payload);
        for (let i = 0; i < payload.length; i += 1) payload[i] ^= mask[i % 4];
      }

      if (op === 0x8) {
        socket.end();
        return;
      }
      if (op === 0x9) {
        frame(0xa, payload);
        continue;
      }
      if (op === 0xa) continue;

      const text = payload.toString("utf8");
      if (op === 0x1) {
        fragment = text;
        fragOp = op;
      } else if (op === 0x0) {
        fragment += text;
      } else {
        continue;
      }
      if (fin) {
        const whole = fragment;
        fragment = "";
        fragOp = 0;
        let msg;
        try {
          msg = JSON.parse(whole);
        } catch {
          errors.push(`не JSON: ${whole.slice(0, 200)}`);
          continue;
        }
        for (const fn of listeners) fn(msg);
      }
    }
  }

  function frame(op, payload) {
    if (!open) return;
    const mask = randomBytes(4);
    const len = payload.length;
    let head;
    if (len < 126) {
      head = Buffer.from([0x80 | op, 0x80 | len]);
    } else if (len < 65536) {
      head = Buffer.alloc(4);
      head[0] = 0x80 | op;
      head[1] = 0x80 | 126;
      head.writeUInt16BE(len, 2);
    } else {
      head = Buffer.alloc(10);
      head[0] = 0x80 | op;
      head[1] = 0x80 | 127;
      head.writeBigUInt64BE(BigInt(len), 2);
    }
    const body = Buffer.from(payload);
    for (let i = 0; i < body.length; i += 1) body[i] ^= mask[i % 4];
    socket.write(Buffer.concat([head, mask, body]));
  }

  return {
    kind: "ws",
    send(msg) {
      if (!open) {
        outbox.push(msg);
        return;
      }
      frame(0x1, Buffer.from(JSON.stringify(msg), "utf8"));
    },
    onMessage(fn) {
      listeners.push(fn);
    },
    errors,
    close() {
      try {
        frame(0x8, Buffer.alloc(0));
        socket.end();
      } catch {}
    },
  };
}
