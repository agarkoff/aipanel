// Перекрёстная проверка: сессию, открытую в TUI (вариант 3), видно через
// app-server (вариант 1) — значит, панели не нужно читать .jsonl.zst самой.

import { initialize, rpc, stdioTransport } from "./lib.mjs";

const cwd = process.env.PROBE_CWD;
if (!cwd) throw new Error("PROBE_CWD не задан");

const transport = stdioTransport(["app-server", "--stdio"]);
const client = rpc(transport, { onRequest: () => ({ decision: "decline" }) });
try {
  await initialize(client);
  const list = await client.request("thread/list", {
    limit: 10,
    cwd,
    sortKey: "updated_at",
    sortDirection: "desc",
    useStateDbOnly: false,
  });
  const thread = list.data?.[0];
  if (!thread) {
    console.log(JSON.stringify({ ok: false, threads: 0 }, null, 2));
    process.exitCode = 1;
  } else {
    const read = await client.request("thread/read", { threadId: thread.id, includeTurns: true });
    const items = (read.thread?.turns ?? []).flatMap((t) => t.items ?? []);
    console.log(
      JSON.stringify(
        {
          ok: true,
          threads: list.data.length,
          id: thread.id,
          name: thread.name,
          source: thread.source ?? thread.originator,
          status: thread.status,
          turns: read.thread?.turns?.length ?? 0,
          user: items.filter((i) => i.type === "userMessage").map((i) => i.text ?? i.content),
          agent: items.filter((i) => i.type === "agentMessage").map((i) => i.text),
          commands: items.filter((i) => i.type === "commandExecution").map((i) => i.command),
        },
        null,
        2,
      ),
    );
  }
} catch (e) {
  console.error(JSON.stringify({ ok: false, error: String(e), tail: transport.errors.join("").slice(-2000) }, null, 2));
  process.exitCode = 1;
} finally {
  transport.close();
}
