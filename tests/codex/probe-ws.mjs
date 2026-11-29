// Вариант 2: общий app-server по WebSocket. Демон приложения (`daemon start`)
// на этой установке не поднимается, зато сам `app-server --listen` работает:
// localhost, capability token в заголовке Authorization.

import { randomBytes } from "node:crypto";
import { writeFileSync } from "node:fs";
import { createServer } from "node:net";
import path from "node:path";
import { CODEX, cleanup, exercise, initialize, rpc, tmpDir } from "./lib.mjs";
import { wsTransport } from "./ws.mjs";
import { spawn } from "node:child_process";

function freePort() {
  return new Promise((resolve, reject) => {
    const srv = createServer();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
  });
}

async function waitHealthz(port, timeout = 30_000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    try {
      const r = await fetch(`http://127.0.0.1:${port}/healthz`);
      if (r.ok) return await r.text();
    } catch {}
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error("app-server не ответил на /healthz");
}

const cwd = tmpDir("ws");
const dir = tmpDir("wstoken");
const tokenFile = path.join(dir, "token");
const token = randomBytes(32).toString("hex");
writeFileSync(tokenFile, token);
const port = await freePort();
const server = spawn(
  CODEX,
  [
    "app-server",
    "--listen",
    `ws://127.0.0.1:${port}`,
    "--ws-auth",
    "capability-token",
    "--ws-token-file",
    tokenFile,
  ],
  { stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
);
const serverErr = [];
server.stderr.setEncoding("utf8");
server.stderr.on("data", (c) => serverErr.push(c));

const t0 = Date.now();
try {
  const health = await waitHealthz(port);
  const transport = wsTransport({ port, token });
  const client = rpc(transport, { onRequest: () => ({ decision: "decline" }) });
  await initialize(client);
  const result = await exercise(client, { cwd });
  // Тот же сервер без токена обязан отказать: либо рукопожатие, либо ответ.
  let rejectedWithoutToken = false;
  const bad = wsTransport({ port, token: "" });
  const badClient = rpc(bad, {});
  try {
    await Promise.race([
      initialize(badClient),
      new Promise((_, reject) => setTimeout(() => reject(new Error("нет ответа")), 4000)),
    ]);
  } catch {
    rejectedWithoutToken = true;
  }
  bad.close();
  const badErrors = bad.errors.join(" ");
  console.log(
    JSON.stringify(
      {
        variant: "ws",
        ok: true,
        ms: Date.now() - t0,
        health,
        ...result,
        rejectedWithoutToken,
        badErrors,
        serverErrors: serverErr.join("").slice(-1000),
      },
      null,
      2,
    ),
  );
  transport.close();
} catch (e) {
  console.error(
    JSON.stringify(
      {
        variant: "ws",
        ok: false,
        ms: Date.now() - t0,
        error: String(e),
        serverErrors: serverErr.join("").slice(-3000),
      },
      null,
      2,
    ),
  );
  process.exitCode = 1;
} finally {
  server.kill();
  cleanup(cwd);
  cleanup(dir);
}
