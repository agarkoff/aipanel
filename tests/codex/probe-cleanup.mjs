// Убирает треды, созданные пробами: их cwd — временные каталоги aipanel-*.
// Эфемерные треды (thread/start с ephemeral) не сохраняются, а TUI сохраняет
// обычный, поэтому за собой надо прибрать.

import { initialize, rpc, stdioTransport } from "./lib.mjs";

const marks = ["aipanel-codex-", "aipanel-vk-", "aipanel-start-", "aipanel-con-", "aipanel-wt-"];
const transport = stdioTransport(["app-server", "--stdio"]);
const client = rpc(transport, { onRequest: () => ({ decision: "decline" }) });
try {
  await initialize(client);
  const list = await client.request("thread/list", {
    limit: 100,
    sortKey: "updated_at",
    sortDirection: "desc",
    useStateDbOnly: false,
  });
  const mine = (list.data ?? []).filter((t) => marks.some((m) => (t.cwd ?? "").includes(m)));
  for (const t of mine) {
    await client.request("thread/delete", { threadId: t.id });
  }
  console.log(JSON.stringify({ total: list.data?.length ?? 0, deleted: mine.map((t) => ({ id: t.id, cwd: t.cwd, name: t.name })) }, null, 2));
} catch (e) {
  console.error(JSON.stringify({ ok: false, error: String(e), tail: transport.errors.join("").slice(-2000) }, null, 2));
  process.exitCode = 1;
} finally {
  transport.close();
}
