// Разрешения Codex: что приходит в панель и чем отвечают. Проверяем оба вида
// запроса — на выполнение команды и на изменение файла, — и что после ответа
// команда действительно выполняется.

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { cleanup, initialize, rpc, stdioTransport, tmpDir } from "./lib.mjs";

const cwd = tmpDir("approve");
const outside = tmpDir("outside");
const target = path.join(outside, "approved.txt");
const transport = stdioTransport(["app-server", "--stdio"]);
const seen = [];
const client = rpc(transport, {
  onRequest(msg) {
    seen.push({ method: msg.method, params: msg.params });
    // Панель отвечает так же: разрешить этот вызов.
    return { decision: "accept" };
  },
});

const t0 = Date.now();
try {
  await initialize(client);
  const models = await client.request("model/list", { limit: 50 });
  const model = models.data?.find((m) => m.isDefault)?.model;
  const started = await client.request("thread/start", {
    cwd,
    ephemeral: true,
    approvalPolicy: "on-request",
    sandbox: "workspace-write",
    model,
  });
  const threadId = started.thread.id;
  await client.request("turn/start", {
    threadId,
    input: [
      {
        type: "text",
        text: `Выполни командой оболочки: запиши строку hi в файл ${target} (путь вне рабочего каталога), затем ответь словом done.`,
      },
    ],
  });
  const done = await client.waitFor(
    (e) =>
      (e.method === "turn/completed" && e.params?.threadId === threadId) ||
      (e.method === "error" && e.params?.threadId === threadId),
    240_000,
  );
  const items = client.events
    .filter((e) => e.method === "item/completed" && e.params?.threadId === threadId)
    .map((e) => e.params.item);
  console.log(
    JSON.stringify(
      {
        variant: "approvals",
        ok: done.method === "turn/completed",
        ms: Date.now() - t0,
        threadId,
        turn: done.method,
        error: done.method === "error" ? done.params : undefined,
        requests: seen.map((r) => ({
          method: r.method,
          keys: Object.keys(r.params ?? {}),
          command: r.params?.command ?? r.params?.item?.command ?? undefined,
          reason: r.params?.reason ?? undefined,
          decisions: r.params?.availableDecisions ?? undefined,
        })),
        fileCreated: existsSync(target),
        fileText: existsSync(target) ? readFileSync(target, "utf8").trim() : "",
        itemTypes: items.map((i) => i.type),
        text: items.filter((i) => i.type === "agentMessage").at(-1)?.text ?? "",
      },
      null,
      2,
    ),
  );
} catch (e) {
  console.error(
    JSON.stringify(
      {
        variant: "approvals",
        ok: false,
        ms: Date.now() - t0,
        error: String(e),
        requests: seen.map((r) => ({ method: r.method, keys: Object.keys(r.params ?? {}) })),
        tail: transport.errors.join("").slice(-3000),
      },
      null,
      2,
    ),
  );
  process.exitCode = 1;
} finally {
  transport.close();
  cleanup(cwd);
  cleanup(outside);
}
