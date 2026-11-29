// Продолжение закрытой сессии: тред создаётся одним процессом app-server, а
// второй (как после перезапуска агента) поднимает его через thread/resume и
// получает ответ на новое сообщение. Это путь `send` для закрытой сессии.

import { cleanup, initialize, rpc, stdioTransport, tmpDir } from "./lib.mjs";

const cwd = tmpDir("resume");
const tag = `probe-${Date.now()}`;
let threadId = "";

async function withServer(fn) {
  const transport = stdioTransport(["app-server", "--stdio"]);
  const client = rpc(transport, { onRequest: () => ({ decision: "decline" }) });
  try {
    await initialize(client);
    return await fn(client);
  } finally {
    transport.close();
  }
}

async function turn(client, text) {
  await client.request("turn/start", { threadId, input: [{ type: "text", text }] });
  const done = await client.waitFor(
    (e) => e.method === "turn/completed" && e.params?.threadId === threadId,
    180_000,
  );
  const answer = client.events
    .filter((e) => e.method === "item/completed" && e.params?.threadId === threadId)
    .map((e) => e.params.item)
    .filter((i) => i.type === "agentMessage")
    .at(-1)?.text;
  return { turn: done.method, answer };
}

const t0 = Date.now();
try {
  const first = await withServer(async (client) => {
    const models = await client.request("model/list", { limit: 50 });
    const model = models.data?.find((m) => m.isDefault)?.model;
    const started = await client.request("thread/start", {
      cwd,
      approvalPolicy: "never",
      sandbox: "read-only",
      model,
    });
    threadId = started.thread.id;
    return turn(client, "Ответь одним словом: раз");
  });

  // Пауза, чтобы первый сервер точно закрыл файлы состояния.
  await new Promise((r) => setTimeout(r, 1500));

  const second = await withServer(async (client) => {
    await client.request("thread/resume", { threadId });
    return turn(client, "Ответь одним словом: два");
  });

  await withServer(async (client) => {
    await client.request("thread/delete", { threadId });
  });

  console.log(
    JSON.stringify(
      { variant: "resume", ok: true, ms: Date.now() - t0, threadId, tag, first, second },
      null,
      2,
    ),
  );
} catch (e) {
  console.error(JSON.stringify({ variant: "resume", ok: false, error: String(e) }, null, 2));
  process.exitCode = 1;
} finally {
  cleanup(cwd);
}
