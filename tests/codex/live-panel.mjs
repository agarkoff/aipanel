// Живой стенд панели для Codex: настоящий сервер, настоящий агент и тот же
// протокол, что у браузера. Проверяет запуск сессии, ленту ответа, смену модели
// и удаление — то есть весь путь «панель → сервер → агент → codex app-server».
//
// Запуск: CODEX_BIN=<codex.exe> [AIPANEL_BIN=<каталог с aipanel-server.exe>] \
//         node tests/codex/live-panel.mjs
// Без CODEX_BIN тест пропускается: на машинах без Codex он ничего не значит.

import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { wsTransport } from "./ws.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const EXE = process.platform === "win32" ? ".exe" : "";
const BIN = process.env.AIPANEL_BIN || path.join(ROOT, "target", "debug");

const CODEX = process.env.CODEX_BIN;
if (!CODEX || !fs.existsSync(CODEX)) {
  console.log("CODEX_BIN не задан: живой стенд Codex пропущен.");
  process.exit(0);
}
for (const name of ["aipanel-server", "aipanel-agent"]) {
  const file = path.join(BIN, name + EXE);
  if (!fs.existsSync(file)) {
    console.log(`Нет ${file}: соберите cargo build -p aipanel-server -p aipanel-agent.`);
    process.exit(0);
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const freePort = () =>
  new Promise((resolve, reject) => {
    const probe = net.createServer();
    probe.on("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const { port } = probe.address();
      probe.close(() => resolve(port));
    });
  });

const failures = [];
function check(name, ok, details) {
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok || details === undefined ? "" : ` — ${JSON.stringify(details)}`}`);
  if (!ok) failures.push(name);
}

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aipanel-codex-live-"));
const CWD = path.join(tmp, "demo");
const state = path.join(tmp, "state");
fs.mkdirSync(CWD, { recursive: true });
fs.mkdirSync(state, { recursive: true });

const children = [];
function start(name, file, args, env) {
  const child = spawn(file, args, {
    env: { ...process.env, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
  child.log = "";
  child.stdout.on("data", (d) => (child.log += d));
  child.stderr.on("data", (d) => (child.log += d));
  children.push({ name, child });
  return child;
}
function stopAll() {
  for (const { child } of children) {
    try {
      child.kill();
    } catch {}
  }
}
function logs() {
  return children.map(({ name, child }) => `[${name}]\n${child.log}`.trim()).join("\n\n");
}

const AGENT = "codex-live";
const USER = "codex";
const PASS = "codex-pass-1234";
const TOKEN = "codex-token-1234";

let ws = null;
try {
  // ---------------------------------------------------------------- сервер
  const port = await freePort();
  const base = `http://127.0.0.1:${port}`;
  const server = start("сервер", path.join(BIN, "aipanel-server" + EXE), [], {
    PANEL_USERS: JSON.stringify({ [USER]: { password: PASS, token: TOKEN } }),
    BIND: `127.0.0.1:${port}`,
  });
  let up = false;
  for (let i = 0; i < 200 && !up; i++) {
    if (server.exitCode !== null) break;
    try {
      up = (await fetch(`${base}/healthz`)).ok;
    } catch {}
    if (!up) await sleep(100);
  }
  if (!up) throw new Error("сервер не поднялся:\n" + logs());

  const login = await fetch(`${base}/api/login`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ password: PASS }),
  });
  if (!login.ok) throw new Error(`вход не удался: ${login.status}`);
  const cookie = (login.headers.getSetCookie?.() ?? [])
    .map((c) => c.split(";")[0])
    .join("; ");
  if (!cookie) throw new Error("вход не вернул cookie");

  // ---------------------------------------------------------------- агент
  const cfg = path.join(tmp, "agent.toml");
  fs.writeFileSync(
    cfg,
    `server = "ws://127.0.0.1:${port}/agent"
token = "${TOKEN}"
name = "${AGENT}"

[claude]
enabled = false

[opencode]
enabled = false

[codex]
enabled = true
bin = "${CODEX.replace(/\\/g, "\\\\")}"
sandbox = "read-only"
approval = "never"
max_sessions = 10

[dsh]
enabled = false
`,
    "utf8",
  );
  start("агент", path.join(BIN, "aipanel-agent" + EXE), ["--config", cfg, "--home", state], {
    AIPANEL_STATE: state,
  });

  // ---------------------------------------------------------------- браузер
  const messages = [];
  const waiters = [];
  ws = wsTransport({ port, path: "/ws", headers: { Cookie: cookie } });
  ws.onMessage((msg) => {
    messages.push(msg);
    for (const w of [...waiters]) {
      if (w.pred(msg)) {
        waiters.splice(waiters.indexOf(w), 1);
        clearTimeout(w.timer);
        w.resolve(msg);
      }
    }
  });
  const waitFor = (pred, timeout = 120_000) => {
    const seen = messages.find(pred);
    if (seen) return Promise.resolve(seen);
    return new Promise((resolve, reject) => {
      const w = { pred, resolve, timer: null };
      w.timer = setTimeout(() => {
        waiters.splice(waiters.indexOf(w), 1);
        reject(new Error("сообщение не пришло вовремя"));
      }, timeout);
      waiters.push(w);
    });
  };
  const send = (msg) => ws.send(msg);

  const online = await waitFor(
    (m) => m.t === "agents" && m.agents?.some((a) => a.name === AGENT && a.online),
    60_000,
  );
  check("агент подключился", Boolean(online));

  // ---------------------------------------------------------------- модели
  send({ t: "tool_models", id: "tm1", agent: AGENT, tool: "codex", cwd: CWD });
  const tm = await waitFor((m) => m.t === "tool_models" && m.id === "tm1", 60_000);
  check("модели Codex пришли в окно запуска", tm.models?.length > 0, tm.models);
  check("провайдер моделей — openai", tm.models?.[0]?.provider === "openai", tm.models?.[0]);
  const model = tm.models[0].id;

  send({ t: "launch_state", id: "ls1", agent: AGENT });
  const stateMsg = await waitFor((m) => m.t === "launch_state" && m.id === "ls1", 30_000);
  check("параметры запуска пришли с полем codex", "codex" in stateMsg, stateMsg);

  // ---------------------------------------------------------------- запуск
  send({ t: "start", id: "st1", agent: AGENT, tool: "codex", cwd: CWD, model });
  const started = await waitFor((m) => m.t === "result" && m.id === "st1", 60_000);
  check("сессия Codex запущена", started.ok && /^codex:/.test(started.session || ""), started);
  const session = started.session;

  send({ t: "watch", agent: AGENT, session });
  const history = await waitFor(
    (m) => m.t === "history" && m.session === session && m.reset === true,
    30_000,
  );
  check("лента новой сессии открылась", Array.isArray(history.items), history);

  // ---------------------------------------------------------------- сообщение
  send({
    t: "send",
    id: "snd1",
    agent: AGENT,
    session,
    text: "Ответь одним словом: ок",
  });
  const answer = await waitFor(
    (m) =>
      m.t === "history" &&
      m.session === session &&
      m.items?.some((i) => i.role === "assistant" && i.kind === "text" && i.text.trim()),
    180_000,
  );
  const text = answer.items.filter((i) => i.role === "assistant" && i.kind === "text").at(-1).text;
  check("ответ Codex дошёл до панели", Boolean(text.trim()), text);
  // Сообщение пользователя приходит своей лентой (или раньше ответа): ждём его
  // отдельно, а не проверяем последнюю пришедшую ленту.
  const userMsg = await waitFor(
    (m) =>
      m.t === "history" &&
      m.session === session &&
      m.items?.some((i) => i.role === "user" && i.text?.includes("ок")),
    30_000,
  );
  check("в ленте есть сообщение пользователя", Boolean(userMsg), userMsg.items?.map((i) => [i.role, i.kind]));

  // ---------------------------------------------------------------- модель
  send({ t: "models", agent: AGENT, session });
  const models = await waitFor((m) => m.t === "models" && m.session === session, 30_000);
  check("список моделей сессии пришёл", models.models?.length > 0, models.models?.length);
  if (models.models?.length > 1) {
    const other = models.models.find((m) => m.id !== model) || models.models[0];
    send({
      t: "set_model",
      id: "sm1",
      agent: AGENT,
      session,
      provider: other.provider,
      model: other.id,
    });
    const set = await waitFor((m) => m.t === "result" && m.id === "sm1", 30_000);
    check("модель сессии переключилась", set.ok, set);
  }

  // ---------------------------------------------------------------- копия
  // Название придумывает модель в фоне: ответ на «Обсудить» не должен его ждать,
  // а в списке копия сначала называется по тексту, потом — по модели.
  const longText =
    "Обсуждение кэширования ответов в сервисе: почему TTL истекает раньше времени и что с этим делать, плюс несколько вариантов решения проблемы";
  const spawnAt = Date.now();
  send({ t: "spawn", id: "sp1", agent: AGENT, session, text: longText });
  const spawned = await waitFor((m) => m.t === "result" && m.id === "sp1", 30_000);
  const spawnMs = Date.now() - spawnAt;
  check("копия создана", spawned.ok && spawned.session, spawned);
  check("копия не ждёт название модели", spawnMs < 4000, { spawnMs });
  const copy = spawned.session;
  const copyTitle = (m) => {
    const agent = m.agents?.find((a) => a.name === AGENT);
    return agent?.sessions?.find((s) => s.key === copy)?.title || "";
  };
  const listed = await waitFor((m) => m.t === "agents" && copyTitle(m), 30_000);
  check(
    "копия сразу названа текстом",
    copyTitle(listed).endsWith("…"),
    copyTitle(listed),
  );

  // Название модели приходит уже после ответа — ждём его в списке, пока копия жива.
  const aiTitle = await waitFor(
    (m) => m.t === "agents" && copyTitle(m) && !copyTitle(m).endsWith("…"),
    20_000,
  );
  check("название копии придумала модель", Boolean(copyTitle(aiTitle)), copyTitle(aiTitle));

  // ---------------------------------------------------------------- удаление
  // Сначала копию: Codex не удаляет поток, на который ссылается форк.
  send({ t: "delete", id: "del2", agent: AGENT, session: copy });
  const deletedCopy = await waitFor((m) => m.t === "result" && m.id === "del2", 60_000);
  check("копия удалена", deletedCopy.ok, deletedCopy);
  send({ t: "delete", id: "del1", agent: AGENT, session });
  const deleted = await waitFor((m) => m.t === "result" && m.id === "del1", 60_000);
  check("сессия Codex удалена", deleted.ok, deleted);

  const pageErrors = messages.filter((m) => m.t === "error");
  check("ошибок протокола нет", pageErrors.length === 0, pageErrors);
} catch (e) {
  console.log(`FAIL  стенд: ${e.message}`);
  failures.push("стенд");
  console.log(logs());
} finally {
  try {
    ws?.close();
  } catch {}
  stopAll();
  await sleep(300);
  try {
    fs.rmSync(tmp, { recursive: true, force: true });
  } catch {}
}

if (failures.length) {
  console.log(`\nПровалено: ${failures.join(", ")}`);
  process.exit(1);
}
console.log("\nВсе проверки прошли.");
