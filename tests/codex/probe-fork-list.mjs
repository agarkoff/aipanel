// Виден ли форк в thread/list и приходит ли его name после thread/name/set.

import { cleanup, initialize, rpc, stdioTransport, tmpDir } from "./lib.mjs";

const cwd = tmpDir("forklist");
const transport = stdioTransport(["app-server", "--stdio"]);
const client = rpc(transport, { onRequest: () => ({ decision: "decline" }) });
try {
  await initialize(client);
  const models = await client.request("model/list", { limit: 50 });
  const model = models.data?.find((m) => m.isDefault)?.model;
  const s = await client.request("thread/start", { cwd, approvalPolicy: "never", sandbox: "read-only", model });
  const id = s.thread.id;
  await client.request("turn/start", { threadId: id, input: [{ type: "text", text: "Ответь: ок" }] });
  await client.waitFor((e) => e.method === "turn/completed" && e.params?.threadId === id, 120_000);
  const fork = await client.request("thread/fork", { threadId: id });
  const forkId = fork.thread.id;
  await client.request("thread/name/set", { threadId: forkId, name: "Название копии" });
  const all = await client.request("thread/list", { limit: 50, sortKey: "updated_at", sortDirection: "desc" });
  const hit = all.data?.find((t) => t.id === forkId);
  const read = await client.request("thread/read", { threadId: forkId });
  console.log(JSON.stringify({
    total: all.data?.length,
    hit: hit ? { name: hit.name, preview: hit.preview, parentThreadId: hit.parentThreadId, source: hit.source, updatedAt: hit.updatedAt, status: hit.status } : null,
    read: { name: read.thread.name, preview: read.thread.preview },
  }, null, 2));
  await client.request("thread/delete", { threadId: forkId });
  await client.request("thread/delete", { threadId: id });
} catch (e) {
  console.error(String(e), transport.errors.join("").slice(-2000));
} finally {
  transport.close();
  cleanup(cwd);
  setTimeout(() => process.exit(0), 100).unref();
}
