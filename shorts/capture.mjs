// Съёмка кадров для коротких роликов: та же страница панели, что и в
// tests/ui/screens.mjs, но с выдуманными данными — настоящие сессии, каталоги и
// переписка в кадр не попадают. Кадры складываются в shorts/assets/<ролик>/,
// карточки хука и финала — туда же.
//
// Запуск: node shorts/capture.mjs 001
// Нужен Chrome (или Edge); путь можно задать в CHROME_PATH.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const CARDS = path.join(ROOT, 'shorts/cards');
const SLUG = process.argv[2] || '001';
const OUT = path.join(ROOT, 'shorts/assets', SLUG);

function findChrome() {
  const candidates = [
    process.env.CHROME_PATH,
    'C:/Program Files/Google/Chrome/Application/chrome.exe',
    'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
    'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
    'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
  ].filter(Boolean);
  return candidates.find((p) => fs.existsSync(p)) || null;
}

const chromePath = findChrome();
if (!chromePath) {
  console.log('Chrome не найден: кадры не сняты (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- данные

const now = Date.now();
let n = 0;
const base = [];
const add = (list, role, kind, text, extra = {}) => {
  n += 1;
  const id = `m${n}`;
  list.push({ id, ts: now - (100 - n) * 5000, role, kind, text, ...extra });
  return id;
};

const before = [];
add(before, 'user', 'text', 'Допиши тесты на /api/sessions и прогони их.');
add(
  before,
  'assistant',
  'thinking',
  'Сначала посмотрю, что уже покрыто в tests/api_test.rs, потом добавлю недостающие случаи.',
);
const read = add(before, 'assistant', 'tool_use', 'tests/api_test.rs', { tool: 'Read' });
add(before, 'assistant', 'tool_result', '#[tokio::test]\nasync fn list_sessions_ok() {\n    // …\n}', {
  id: `${read}:r`,
});

const after = before.map((m) => ({ ...m }));
add(after, 'assistant', 'text', 'Готово: 128 тестов, 0 падений.');
add(
  after,
  'assistant',
  'diff',
  '--- a/src/api/sessions.rs\n' +
    '+++ b/src/api/sessions.rs\n' +
    '@@ -44,7 +44,9 @@ pub async fn list(State(st): State<App>) -> Json<Vec<Session>> {\n' +
    '     let mut out = Vec::new();\n' +
    '     for (key, session) in st.sessions.lock().await.iter() {\n' +
    '-        out.push(session.view(key));\n' +
    '+        if session.visible() {\n' +
    '+            out.push(session.view(key));\n' +
    '+        }\n' +
    '     }\n' +
    '     Json(out)\n',
);

const sessions = [
  {
    key: 'claude:demo-1',
    tool: 'claude',
    title: 'Тесты для API',
    cwd: '~/projects/api',
    status: 'wait',
    live: true,
    updated_at: now - 40 * 1000,
    model: 'opus',
  },
  {
    key: 'opencode:demo-2',
    tool: 'opencode',
    title: 'Подсветка синтаксиса',
    cwd: '~/projects/demo',
    status: 'busy',
    live: true,
    updated_at: now - 5 * 60 * 1000,
    model: 'opencode-go/deepseek-v4.1-flash',
  },
  {
    key: 'codex:demo-3',
    tool: 'codex',
    title: 'Разбор логов выкатки',
    cwd: '~/projects/logs',
    status: 'idle',
    live: false,
    updated_at: now - 3 * 60 * 60 * 1000,
  },
];

const agents = [{ name: 'home-pc', online: true, os: 'windows', version: '7.0', sessions }];

const prompt = {
  id: 'p1',
  kind: 'permission',
  title: 'Требуется разрешение',
  text: 'Bash: cargo test --workspace',
  save: ['Bash(cargo test:*)'],
};

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const first = ${JSON.stringify(sessions[0].key)};
  const before = ${JSON.stringify(before)};
  const after = ${JSON.stringify(after)};
  const prompt = ${JSON.stringify(prompt)};
  let opened = null;
  class FakeSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 0;
      setTimeout(() => {
        this.readyState = 1;
        if (this.onopen) this.onopen();
        this.emit({ t: 'agents', agents });
      }, 0);
    }
    send(text) {
      const msg = JSON.parse(text);
      if (msg.t === 'watch') {
        opened = { agent: msg.agent, session: msg.session };
        setTimeout(() => this.emit({
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items: before,
        }), 0);
        setTimeout(() => this.emit({
          t: 'prompts', agent: msg.agent, session: msg.session, prompts: [prompt],
        }), 700);
      } else if (msg.t === 'prompt_reply') {
        setTimeout(() => this.emit({ t: 'result', id: msg.id, ok: true }), 120);
        setTimeout(() => this.emit({
          t: 'prompts', agent: msg.agent, session: msg.session, prompts: [],
        }), 260);
        setTimeout(() => this.emit({
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items: after,
        }), 900);
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({ t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null }), 0);
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
  }
  window.WebSocket = FakeSocket;
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) =>
    String(url) === '/api/me'
      ? Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: '7.0' }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }))
      : realFetch(url, opts);
  window.__shorts = { first, before, after };
})();
`;

const fixture = fs
  .readFileSync(path.join(STATIC, 'index.html'), 'utf8')
  .replace('<script src="/hl.js"></script>', `<script>${stub}</script>\n<script src="/hl.js"></script>`);

// ---------------------------------------------------------------- страница

const assets = new Map([
  ['/md.js', 'text/javascript; charset=utf-8'],
  ['/hl.js', 'text/javascript; charset=utf-8'],
  ['/suggest.js', 'text/javascript; charset=utf-8'],
  ['/style.css', 'text/css; charset=utf-8'],
  ['/icon.svg', 'image/svg+xml'],
  ['/icon-192.png', 'image/png'],
]);
for (const name of fs.readdirSync(STATIC).filter((f) => /^app\..*\.js$/.test(f))) {
  assets.set(`/${name}`, 'text/javascript; charset=utf-8');
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://127.0.0.1');
  if (url.pathname === '/' || url.pathname === '/index.html') {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end(fixture);
    return;
  }
  const type = assets.get(url.pathname);
  if (!type) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { 'Content-Type': type }).end(fs.readFileSync(path.join(STATIC, url.pathname.slice(1))));
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const pageUrl = `http://127.0.0.1:${server.address().port}/`;

// ---------------------------------------------------------------- браузер

const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'aipanel-shorts-'));
const chrome = spawn(
  chromePath,
  [
    '--headless=new',
    '--remote-debugging-port=0',
    `--user-data-dir=${profile}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-gpu',
    '--hide-scrollbars',
    '--allow-file-access-from-files',
    ...(process.platform === 'linux' ? ['--disable-dev-shm-usage'] : []),
    ...(process.platform === 'linux' && process.getuid && process.getuid() === 0 ? ['--no-sandbox'] : []),
    '--window-size=1080,1920',
    'about:blank',
  ],
  { stdio: 'ignore' },
);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function devtoolsPort() {
  const file = path.join(profile, 'DevToolsActivePort');
  for (let i = 0; i < 100; i++) {
    if (fs.existsSync(file)) {
      const port = Number(fs.readFileSync(file, 'utf8').split('\n')[0]);
      if (port) return port;
    }
    await sleep(100);
  }
  throw new Error('браузер не открыл порт отладки');
}

const port = await devtoolsPort();
let page = null;
for (let i = 0; i < 50 && !page; i++) {
  try {
    const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    page = list.find((p) => p.type === 'page');
  } catch {}
  if (!page) await sleep(100);
}
if (!page) throw new Error('не нашёл вкладку браузера');

const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  ws.onopen = resolve;
  ws.onerror = () => reject(new Error('нет соединения с браузером'));
});

let seq = 0;
const pending = new Map();
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && pending.has(msg.id)) {
    const p = pending.get(msg.id);
    pending.delete(msg.id);
    msg.error ? p.reject(new Error(JSON.stringify(msg.error))) : p.resolve(msg.result);
  }
};
const send = (method, params = {}) =>
  new Promise((resolve, reject) => {
    const id = ++seq;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });

async function evaluate(expression) {
  const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
  return r.result.value;
}

async function waitFor(expression, ms = 8000) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    if (await evaluate(expression)) return true;
    await sleep(60);
  }
  return false;
}

async function shot(name) {
  const r = await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false });
  const file = path.join(OUT, `${name}.png`);
  fs.writeFileSync(file, Buffer.from(r.data, 'base64'));
  console.log(`ok    ${path.relative(ROOT, file)}`);
}

// Кадры панели: вертикаль 9:16 — 432×768 при масштабе 2.5 даёт ровно 1080×1920.
async function shootPanel() {
  await send('Emulation.setDeviceMetricsOverride', {
    width: 432,
    height: 768,
    deviceScaleFactor: 2.5,
    mobile: true,
  });
  await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
  await send('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-color-scheme', value: 'dark' }],
  });
  await send('Page.navigate', { url: pageUrl });
  if (!(await waitFor(`document.querySelectorAll('#sessions .session').length === ${sessions.length}`))) {
    throw new Error('сессии не появились в списке');
  }
  await sleep(400);
  await evaluate(`document.querySelector('#sessions .session').click()`);
  if (!(await waitFor(`document.querySelectorAll('#feed .item').length === ${before.length}`))) {
    throw new Error('лента не заполнилась');
  }
  if (!(await waitFor(`!!document.querySelector('#prompts .prompt')`))) {
    throw new Error('карточка разрешения не появилась');
  }
  await sleep(500);
  await shot('01-prompt');

  const clicked = await evaluate(`(() => {
    const b = [...document.querySelectorAll('#prompts .prompt button')].find((x) => x.textContent.trim() === 'Разрешить');
    if (!b) return false;
    b.click();
    return true;
  })()`);
  if (!clicked) throw new Error('кнопка «Разрешить» не найдена');

  if (!(await waitFor(`document.querySelectorAll('#feed .item').length === ${after.length}`))) {
    throw new Error('лента не обновилась после ответа');
  }
  await sleep(700);
  await shot('02-approved');

  // Прокрутка к диффу: он последний, но лента могла остаться на месте.
  await evaluate(`(() => { const box = document.querySelector('#feed'); box.scrollTop = box.scrollHeight; })()`);
  await sleep(500);
  await shot('03-diff');
}

// Карточки хука и финала — отдельные страницы 1080×1920.
async function shootCards() {
  await send('Emulation.setDeviceMetricsOverride', {
    width: 1080,
    height: 1920,
    deviceScaleFactor: 1,
    mobile: false,
  });
  await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'dark' }] });
  for (const name of fs.readdirSync(CARDS).filter((f) => f.endsWith('.html')).sort()) {
    const file = path.join(CARDS, name);
    await send('Page.navigate', { url: `file:///${file.replace(/\\/g, '/')}` });
    await sleep(700);
    await shot(path.basename(name, '.html'));
  }
}

try {
  fs.mkdirSync(OUT, { recursive: true });
  await send('Page.enable');
  await send('Runtime.enable');
  await shootPanel();
  await shootCards();
} finally {
  try {
    await send('Browser.close');
  } catch {}
  try {
    ws.close();
  } catch {}
  server.close();
  chrome.kill();
  await sleep(300);
  try {
    fs.rmSync(profile, { recursive: true, force: true, maxRetries: 3, retryDelay: 200 });
  } catch {}
}
