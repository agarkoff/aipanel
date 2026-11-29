// Вариант 1: свой `codex app-server` по stdio. Один процесс на агента, много
// потоков внутри, никаких окон. Так же работает IDE-расширение Codex.

import { cleanup, exercise, initialize, rpc, stdioTransport, tmpDir } from "./lib.mjs";

const cwd = tmpDir("stdio");
// Пользовательский CODEX_HOME и его авторизация — как есть.
const transport = stdioTransport(["app-server", "--stdio"]);
const client = rpc(transport, {
  onRequest(msg) {
    return { decision: "decline" };
  },
});

const t0 = Date.now();
try {
  const info = await initialize(client);
  const result = await exercise(client, { cwd });
  console.log(
    JSON.stringify(
      {
        variant: "stdio",
        ok: true,
        ms: Date.now() - t0,
        server: { platformOs: info.platformOs, codexHome: info.codexHome },
        ...result,
      },
      null,
      2,
    ),
  );
} catch (e) {
  console.error(
    JSON.stringify(
      {
        variant: "stdio",
        ok: false,
        ms: Date.now() - t0,
        error: String(e),
        requests: client.requests.map((r) => r.method),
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
}
