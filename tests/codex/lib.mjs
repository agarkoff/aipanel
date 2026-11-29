// Общая часть проб Codex: JSON-RPC поверх stdio и поверх WebSocket, ожидание
// ответов и событий. Это исследовательский код, а не тест панели: он отвечает
// на вопрос, каким транспортом агент сможет говорить с `codex app-server`.

import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

export const CODEX = process.env.CODEX_BIN || "codex";

export function tmpDir(name) {
  return mkdtempSync(path.join(tmpdir(), `aipanel-codex-${name}-`));
}

export function cleanup(dir) {
  try {
    rmSync(dir, { recursive: true, force: true });
  } catch {}
}

/** Строка JSON на сообщение — транспорт app-server по stdio. */
export function stdioTransport(args, opts = {}) {
  const child = spawn(CODEX, args, {
    cwd: opts.cwd,
    env: { ...process.env, ...opts.env },
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: true,
  });
  const listeners = [];
  const errors = [];
  let buf = "";
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    buf += chunk;
    let nl;
    while ((nl = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      if (!line) continue;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        errors.push(`не JSON: ${line.slice(0, 200)}`);
        continue;
      }
      for (const fn of listeners) fn(msg);
    }
  });
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => errors.push(chunk));

  return {
    kind: "stdio",
    send(msg) {
      child.stdin.write(`${JSON.stringify(msg)}\n`);
    },
    onMessage(fn) {
      listeners.push(fn);
    },
    errors,
    close() {
      try {
        child.stdin.end();
      } catch {}
      child.kill();
    },
    pid: child.pid,
    child,
  };
}

/**
 * Клиент JSON-RPC: нумерует запросы, ждёт ответы по id и раздаёт события.
 * Встречные запросы сервера (разрешения, вопросы) получают `onRequest`:
 * по умолчанию отказ, чтобы проба не выполнила лишнего.
 */
export function rpc(transport, { onRequest } = {}) {
  let next = 1;
  const pending = new Map();
  const events = [];
  const waiters = new Set();
  const requests = [];

  transport.onMessage((msg) => {
    if (msg.id !== undefined && msg.method === undefined) {
      const p = pending.get(msg.id);
      if (!p) return;
      pending.delete(msg.id);
      if (msg.error) p.reject(new Error(`${msg.error.message} (${msg.error.code})`));
      else p.resolve(msg.result);
      return;
    }
    if (msg.id !== undefined && msg.method) {
      requests.push(msg);
      const result = onRequest ? onRequest(msg) : { decision: "decline" };
      transport.send({ id: msg.id, result: result ?? {} });
      return;
    }
    events.push(msg);
    for (const w of [...waiters]) {
      if (w.pred(msg)) {
        waiters.delete(w);
        clearTimeout(w.timer);
        w.resolve(msg);
      }
    }
  });

  return {
    events,
    requests,
    request(method, params = {}, timeout = 60_000) {
      const id = next++;
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          pending.delete(id);
          reject(new Error(`${method}: нет ответа за ${timeout} мс`));
        }, timeout);
        pending.set(id, {
          resolve: (v) => {
            clearTimeout(timer);
            resolve(v);
          },
          reject: (e) => {
            clearTimeout(timer);
            reject(e);
          },
        });
        transport.send({ id, method, params });
      });
    },
    waitFor(pred, timeout = 120_000) {
      const seen = events.find(pred);
      if (seen) {
        events.splice(events.indexOf(seen), 1);
        return Promise.resolve(seen);
      }
      return new Promise((resolve, reject) => {
        const w = { pred, resolve, reject, timer: null };
        w.timer = setTimeout(() => {
          waiters.delete(w);
          reject(new Error("событие не пришло вовремя"));
        }, timeout);
        waiters.add(w);
      });
    },
  };
}

/** Рукопожатие так же, как у клиента IDE: имя, версия и экспериментальные методы. */
export async function initialize(client) {
  return client.request("initialize", {
    clientInfo: { name: "aipanel-probe", title: "AiPanel probe", version: "0.1.0" },
    capabilities: { experimentalApi: true },
  });
}

/** Общая для всех вариантов проверка: список моделей, список потоков, ход. */
export async function exercise(client, { cwd, prompt = "Ответь одним словом: ok", sandbox = "read-only" }) {
  const models = await client.request("model/list", { limit: 50 });
  const list = await client.request("thread/list", { limit: 5, useStateDbOnly: true });
  // Модель из config.toml может быть недоступна аккаунту (у Codex это
  // отдельная ошибка modelNotFound), поэтому берём каталожную по умолчанию.
  const model = models.data?.find((m) => m.isDefault)?.model;
  const started = await client.request("thread/start", {
    cwd,
    ephemeral: true,
    approvalPolicy: "never",
    sandbox,
    model,
  });
  const threadId = started.thread.id;
  await client.request("turn/start", {
    threadId,
    input: [{ type: "text", text: prompt }],
  });
  const done = await client.waitFor(
    (e) =>
      (e.method === "turn/completed" && e.params?.threadId === threadId) ||
      (e.method === "error" && e.params?.threadId === threadId),
    180_000,
  );
  const final = client.events
    .filter((e) => e.method === "item/completed" && e.params?.threadId === threadId)
    .map((e) => e.params.item)
    .filter((i) => i.type === "agentMessage")
    .at(-1);
  const deltas = client.events.filter(
    (e) => e.method === "item/agentMessage/delta" && e.params?.threadId === threadId,
  ).length;
  return {
    models: models.data?.length ?? 0,
    defaultModel: models.data?.find((m) => m.isDefault)?.model,
    threads: list.data?.length ?? 0,
    threadId,
    turn: done.method,
    status: done.params?.turn?.status ?? done.params?.status ?? "?",
    text: final?.text ?? "",
    deltas,
    error: done.method === "error" ? done.params : undefined,
    lastEvents: client.events.slice(-12).map((e) => e.method),
  };
}
