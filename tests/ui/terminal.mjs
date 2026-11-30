// Проверка нижней панели терминала в настоящем браузере: index.html, style.css
// и части панели берутся из crates/server/static, а сервер и агент заменены
// заглушкой (WebSocket и /api/me подменяются до загрузки панели). Тест смотрит
// на главное: панель открывается у любой сессии, команда уходит агенту вместе с
// флажком администратора, вывод приходит порциями, «Стоп» просит остановку,
// открытость и высота запоминаются по сессиям, Esc закрывает панель.
//
// Запуск: node tests/ui/terminal.mjs
// Нужен установленный Chrome (или Edge); путь можно задать в CHROME_PATH.
// Без браузера тест пропускается с кодом 0.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const STATIC = path.join(ROOT, 'crates/server/static');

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
  console.log('Chrome не найден: тест панели терминала пропущен (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- данные

const now = Date.now();
const WORK = 'C:\\work\\api';

let sessions = [
  {
    key: 'claude:a',
    tool: 'claude',
    title: 'Терминал',
    cwd: WORK,
    status: 'idle',
    live: true,
    updated_at: now,
    delivery: 'headless',
    repo: { name: 'api', url: 'host/o/api', branch: 'master', worktree: false, root: WORK },
  },
  {
    key: 'opencode:b',
    tool: 'opencode',
    title: 'Вторая сессия',
    cwd: 'C:\\work\\notes',
    status: 'idle',
    live: true,
    updated_at: now - 30_000,
    delivery: 'api',
  },
];

const state = { height: 0, sizes: [], sessions: [], admin: false };

const stub = `(() => {
  const sent = [];
  let sessions = ${JSON.stringify(sessions)};
  const state = ${JSON.stringify(state)};
  window.__runs = [];
  window.__stops = [];
  class FakeSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 0;
      window.__socket = this;
      setTimeout(() => {
        this.readyState = 1;
        if (this.onopen) this.onopen();
      }, 0);
    }
    send(text) {
      const msg = JSON.parse(text);
      sent.push(msg);
      if (msg.t === 'terminal_state_set') {
        state.sessions = state.sessions.filter((key) => key !== msg.session);
        if (msg.open) state.sessions.push(msg.session);
        state.admin = Boolean(msg.admin);
        if (msg.session) {
          state.sizes = state.sizes.filter((size) => size.session !== msg.session);
          if (msg.height > 0) state.sizes.push({ session: msg.session, height: msg.height });
        }
        state.height = msg.height || 0;
        this.emitAgents();
      } else if (msg.t === 'terminal_run') {
        window.__runs.push(msg);
        setTimeout(() => {
          this.emit({ t: 'terminal', id: msg.id, data: 'command: ' + msg.command + '\\n', done: false, code: 0, error: null });
          if (msg.command === 'долго') {
            this.emit({ t: 'terminal', id: msg.id, data: 'начало\\n', done: false, code: 0, error: null });
            return;
          }
          const code = msg.command === 'fail' ? 2 : 0;
          this.emit({ t: 'terminal', id: msg.id, data: '', done: true, code, error: null });
        }, 10);
      } else if (msg.t === 'terminal_stop') {
        window.__stops.push(msg);
        this.emit({ t: 'terminal', id: msg.id, data: '\\n[остановлено]\\n', done: true, code: 130, error: null });
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
    emitAgents() {
      this.emit({
        t: 'agents',
        agents: [{
          name: 'pc', online: true, os: 'windows', version: '21.6.0',
          limits: [], pins: [], closed: [],
          terminal: { height: state.height, sizes: state.sizes, sessions: state.sessions, admin: state.admin },
          sessions,
        }],
      });
    }
  }
  window.WebSocket = FakeSocket;
  window.__send = (list) => {
    sessions = list;
    window.__socket.emitAgents();
  };
  window.__sent = sent;
  window.__state = state;
  window.fetch = (url) => {
    const href = String(url);
    if (href === '/api/me') {
      return Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: 'test' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }));
    }
    return new Response('', { status: 404 });
  };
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

const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'aipanel-ui-'));
const chrome = spawn(
  chromePath,
  [
    '--headless=new',
    '--remote-debugging-port=0',
    `--user-data-dir=${profile}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-gpu',
    ...(process.platform === 'linux' ? ['--disable-dev-shm-usage'] : []),
    ...(process.platform === 'linux' && process.getuid && process.getuid() === 0 ? ['--no-sandbox'] : []),
    '--window-size=1280,900',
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
const pageErrors = [];
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.method === 'Runtime.exceptionThrown') {
    const d = msg.params.exceptionDetails;
    pageErrors.push(`${d.url || ''}:${d.lineNumber}:${d.columnNumber} ${d.exception?.description || d.text}`);
  }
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

async function waitFor(expression, ms = 5000) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    if (await evaluate(expression)) return true;
    await sleep(50);
  }
  return false;
}

// ---------------------------------------------------------------- проверки

const failures = [];
function check(name, ok, details) {
  console.log(`${ok ? 'ok  ' : 'FAIL'}  ${name}${ok || details === undefined ? '' : ` — ${JSON.stringify(details)}`}`);
  if (!ok) failures.push(name);
}

const clickSession = (title) =>
  evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session')]
      .find((r) => r.textContent.includes(${JSON.stringify(title)}));
    if (!row) return false;
    row.click();
    return true;
  })()`);

const logText = `document.getElementById('term-log').textContent`;

try {
  await send('Page.enable');
  await send('Runtime.enable');
  await send('Emulation.setDeviceMetricsOverride', {
    width: 1280,
    height: 900,
    deviceScaleFactor: 1,
    mobile: false,
  });
  await send('Page.navigate', { url: pageUrl });
  const booted = await waitFor(`!!window.__socket && !!document.getElementById('sessions')`);
  check('панель загрузилась', booted);
  await evaluate(`window.__send(${JSON.stringify(sessions)})`);
  const ready = await waitFor(`document.querySelectorAll('#sessions .session').length === 2`);
  check('список сессий отрисован', ready);

  // Кнопка есть у любой сессии: команду можно выполнить в любом каталоге.
  await clickSession('Вторая сессия');
  await sleep(150);
  check('у сессии без репозитория кнопка терминала видна', await evaluate(`!document.getElementById('term-btn').hidden`));

  await clickSession('Терминал');
  await sleep(150);
  check('панель закрыта, пока её не открыли', await evaluate(`document.getElementById('term-view').hidden`));
  check('каталог сессии виден в шапке панели', await evaluate(`document.getElementById('term-cwd').textContent === ${JSON.stringify(WORK)}`));

  await evaluate(`document.getElementById('term-btn').click()`);
  const opened = await waitFor(`!document.getElementById('term-view').hidden`);
  check('панель открылась', opened);
  check('пустая панель просит ввести команду', await evaluate(`${logText}.includes('Здесь появится вывод')`));
  check('открытость сохранена у агента', await evaluate(`window.__state.sessions.includes('claude:a')`));

  // Обычная команда: уходит агенту, вывод приходит порциями.
  await evaluate(`(() => {
    const input = document.getElementById('term-input');
    input.value = 'echo привет';
    document.getElementById('term-form').requestSubmit();
  })()`);
  const printed = await waitFor(`${logText}.includes('command: echo привет')`);
  check('вывод команды пришёл в панель', printed);
  check('строка команды видна в выводе', await evaluate(`${logText}.includes('echo привет')`));
  check('команда ушла без прав администратора', await evaluate(`window.__runs[0].admin === false`));
  const finished = await waitFor(`document.querySelectorAll('.term-status').length > 0 && [...document.querySelectorAll('.term-status')].every((s) => s.textContent !== 'выполняется…')`);
  check('команда закончилась', finished);
  check('код возврата показан', await evaluate(`[...document.querySelectorAll('.term-status')].at(-1).textContent === 'готово'`));

  // Ошибка команды: ненулевой код виден.
  await evaluate(`(() => {
    const input = document.getElementById('term-input');
    input.value = 'fail';
    document.getElementById('term-form').requestSubmit();
    input.value = 'fail';
  })()`);
  await waitFor(`[...document.querySelectorAll('.term-status')].at(-1).textContent === 'код 2'`);
  check('ненулевой код виден', await evaluate(`[...document.querySelectorAll('.term-status')].at(-1).classList.contains('err')`));

  // История: стрелка вверх подставляет прошлую команду.
  await evaluate(`document.getElementById('term-input').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true, cancelable: true }))`);
  check('стрелка вверх листает историю', await evaluate(`document.getElementById('term-input').value === 'fail'`));

  // Флажок администратора: команда уходит с admin, в выводе есть пометка.
  await evaluate(`(() => {
    const box = document.getElementById('term-admin');
    box.checked = true;
    box.dispatchEvent(new Event('change', { bubbles: true }));
    box.checked = true;
  })()`);
  await waitFor(`window.__sent.some((m) => m.t === 'terminal_state_set' && m.admin === true)`);
  check('флажок администратора сохранён у агента', await evaluate(`window.__state.admin === true`));
  await evaluate(`(() => {
    const input = document.getElementById('term-input');
    input.value = 'whoami';
    document.getElementById('term-form').requestSubmit();
  })()`);
  await waitFor(`window.__runs.length > 2 && window.__runs.at(-1).admin === true`);
  check('команда ушла под администратором', await evaluate(`window.__runs.at(-1).admin === true`));
  await waitFor(`${logText}.includes('command: whoami')`);
  check('у команды администратора есть пометка', await evaluate(`[...document.querySelectorAll('.term-badge')].some((b) => b.textContent === 'админ')`));

  // Долгая команда: «Стоп» просит остановить её, вывод заканчивается.
  await evaluate(`(() => {
    const input = document.getElementById('term-input');
    input.value = 'долго';
    document.getElementById('term-form').requestSubmit();
  })()`);
  await waitFor(`!document.getElementById('term-stop').hidden`);
  check('во время команды видна кнопка «Стоп»', await evaluate(`!document.getElementById('term-stop').hidden`));
  await evaluate(`document.getElementById('term-stop').click()`);
  await waitFor(`window.__stops.length === 1`);
  check('остановка запрошена у агента', await evaluate(`window.__stops.length === 1`));
  const stopped = await waitFor(`document.getElementById('term-stop').hidden`);
  check('после остановки команда закончилась', stopped);
  check('вывод после остановки виден', await evaluate(`${logText}.includes('[остановлено]')`));

  // Высота панели запоминается у агента.
  await evaluate(`(async () => {
    const before = window.__state.sizes.find((s) => s.session === 'claude:a')?.height || 0;
    document.getElementById('term-resize').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true, cancelable: true }));
    return before;
  })()`);
  await waitFor(`window.__state.sizes.some((s) => s.session === 'claude:a' && s.height > 0)`);
  const savedHeight = await evaluate(`window.__state.sizes.find((s) => s.session === 'claude:a').height`);
  check('высота панели сохранена', savedHeight > 0, savedHeight);

  // Открытость у каждой сессии своя: у соседней панель закрыта, при возврате
  // открывается снова.
  await clickSession('Вторая сессия');
  await evaluate(`window.__socket.emitAgents()`);
  await sleep(200);
  check('у соседней сессии панель закрыта', await evaluate(`document.getElementById('term-view').hidden`));
  await clickSession('Терминал');
  await evaluate(`window.__socket.emitAgents()`);
  await waitFor(`!document.getElementById('term-view').hidden`);
  check('при возврате панель открывается снова', await evaluate(`!document.getElementById('term-view').hidden`));

  // «Очистить» убирает вывод.
  await evaluate(`document.getElementById('term-clear').click()`);
  check('очистка убирает вывод', await evaluate(`!${logText}.includes('command:')`));

  // Esc закрывает панель и оставляет ленту.
  await evaluate(`document.getElementById('term-input').blur()`);
  await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))`);
  await sleep(150);
  check('Esc закрывает панель', await evaluate(`document.getElementById('term-view').hidden`));
  check('открытость закрытия сохранена', await evaluate(`!window.__state.sessions.includes('claude:a')`));

  // Телефон: панель занимает низ экрана, кнопка «Выполнить» не нужна — Enter.
  await send('Emulation.setDeviceMetricsOverride', {
    width: 390,
    height: 844,
    deviceScaleFactor: 2,
    mobile: true,
  });
  await sleep(150);
  await evaluate(`document.getElementById('term-btn').click()`);
  await waitFor(`!document.getElementById('term-view').hidden`);
  check(
    'на телефоне панель занимает низ экрана',
    await evaluate(`(() => {
      const box = document.getElementById('term-view').getBoundingClientRect();
      return box.height > 200 && box.width > 300;
    })()`),
  );
  check('на телефоне кнопка «Выполнить» скрыта', await evaluate(`getComputedStyle(document.getElementById('term-run')).display === 'none'`));

  check('ошибок в консоли страницы нет', pageErrors.length === 0, pageErrors);
} finally {
  ws.close();
  chrome.kill();
  server.close();
}

console.log(failures.length ? `\n${failures.length} проверок не прошло: ${failures.join(', ')}` : '\nВсе проверки прошли.');
process.exit(failures.length ? 1 : 0);
