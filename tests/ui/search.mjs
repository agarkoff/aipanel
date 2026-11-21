// Проверка поиска по тексту всех сессий в настоящем браузере: поле над списком
// сначала фильтрует строки, а после паузы показывает найденное в переписке.
// Нажатие на результат открывает сессию на этом сообщении.
//
// Запуск: node tests/ui/search.mjs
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
  console.log('Chrome не найден: тест поиска пропущен (задайте путь в CHROME_PATH).');
  process.exit(0);
}

const now = Date.now();
const WORK = 'C:\\work\\api';
const DOCS = 'C:\\work\\docs';
const sessions = [
  { key: 'opencode:b', tool: 'opencode', title: 'Второй', cwd: WORK, status: 'idle', live: true, updated_at: now, delivery: 'api' },
  { key: 'claude:i', tool: 'claude', title: 'Спит', cwd: DOCS, status: 'idle', live: true, updated_at: now - 60e3, delivery: 'console' },
];

// Заглушка агента: отвечает на оба запроса панели — список сессий и поиск.
const stub = `
(() => {
  let sessions = [];
  const hits = [
    { session: 'opencode:b', item: 'm1:0', ts: ${now - 2000}, role: 'user', kind: 'text', text: 'Проверяем поиск по тексту переписки' },
    { session: 'claude:i', item: 'x:0', ts: ${now - 5000}, role: 'assistant', kind: 'text', text: 'Тут тоже есть текст, но раньше' },
  ];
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
      if (msg.t === 'search') {
        window.__searches += 1;
        const found = /нет/i.test(msg.q) ? [] : hits;
        setTimeout(() => this.emit({ t: 'search', id: msg.id, agent: 'pc', hits: found }), 60);
        return;
      }
      if (msg.t === 'watch') {
        const items = hits
          .filter((h) => h.session === msg.session)
          .map((h) => ({ id: h.item, ts: h.ts, role: h.role, kind: h.kind, text: h.text }));
        this.emit({ t: 'history', agent: msg.agent, session: msg.session, reset: true, items, more: false });
        return;
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
    emitAgents() {
      this.emit({
        t: 'agents',
        agents: [{ name: 'pc', online: true, os: 'win', version: window.__agentVersion || '19.13.0', sessions, pins: [], closed: [] }],
      });
    }
  }
  window.WebSocket = FakeSocket;
  window.__searches = 0;
  window.__agentVersion = '19.13.0';
  window.__send = (list) => {
    sessions = list;
    window.__socket.emitAgents();
  };
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) =>
    String(url) === '/api/me'
      ? Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: 'test' }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }))
      : realFetch(url, opts);
})();
`;

const fixture = fs
  .readFileSync(path.join(STATIC, 'index.html'), 'utf8')
  .replace('<script src="/hl.js"></script>', `<script>${stub}</script>\n<script src="/hl.js"></script>`);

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
    pageErrors.push(msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text);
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

async function waitFor(expression, ms = 6000) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    if (await evaluate(expression)) return true;
    await sleep(50);
  }
  return false;
}

const failures = [];
function check(name, ok, details) {
  console.log(`${ok ? 'ok  ' : 'FAIL'}  ${name}${ok || details === undefined ? '' : ` — ${JSON.stringify(details)}`}`);
  if (!ok) failures.push(name);
}

const typeQuery = (q) =>
  evaluate(`(() => {
    const f = document.getElementById('filter');
    f.value = ${JSON.stringify(q)};
    f.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);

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
  check('панель загрузилась', booted, pageErrors);
  if (!booted) throw new Error(`панель не загрузилась: ${pageErrors.join('; ')}`);
  await evaluate(`window.__send(${JSON.stringify(sessions)})`);
  const ready = await waitFor(`document.querySelectorAll('#sessions .session-row').length === 2`);
  check('список сессий отрисован', ready);

  await typeQuery('текст');
  await sleep(600);
  const off = await evaluate(`(() => {
    const b = document.getElementById('filter-chats');
    return {
      text: b.textContent,
      pressed: b.getAttribute('aria-pressed'),
      on: b.classList.contains('on'),
      searches: window.__searches,
      status: !!document.querySelector('#sessions .search-status'),
      hits: document.querySelectorAll('#sessions .search-hit').length,
    };
  })()`);
  check(
    'по умолчанию «в чатах» серая и поиск по переписке выключен',
    off.text === 'в чатах' && off.pressed === 'false' && !off.on && off.searches === 0 && !off.status && off.hits === 0,
    off,
  );

  await evaluate(`document.getElementById('filter-chats').click()`);
  const toggled = await evaluate(`(() => {
    const b = document.getElementById('filter-chats');
    return {
      pressed: b.getAttribute('aria-pressed'),
      on: b.classList.contains('on'),
      color: getComputedStyle(b).color,
    };
  })()`);
  check('нажатие включает «в чатах» и делает ссылку синей', toggled.pressed === 'true' && toggled.on, toggled);

  const waiting = await evaluate(`document.querySelector('#sessions .search-status')?.textContent || ''`);
  check('пока идёт поиск, это видно', waiting.includes('Ищу в переписке'), waiting);

  const found = await waitFor(`document.querySelectorAll('#sessions .search-hit').length === 2`);
  const view = await evaluate(`(() => {
    const hits = [...document.querySelectorAll('#sessions .search-hit')];
    return {
      head: document.querySelector('#sessions .search-head')?.textContent || '',
      titles: hits.map((h) => h.querySelector('.search-hit-title').textContent),
      marks: hits.map((h) => h.querySelector('.search-hit-snippet mark')?.textContent || ''),
      snippets: hits.map((h) => h.querySelector('.search-hit-snippet').textContent),
      status: document.querySelector('#sessions .search-status')?.textContent || '',
      box: document.getElementById('filter').value,
    };
  })()`);
  check('найденное в переписке показывается в том же поле поиска', found && view.box === 'текст', view);
  check('заголовок считает совпадения', view.head.includes('2'), view.head);
  check(
    'новые совпадения сверху, подсветка на месте',
    view.titles.join(',') === 'Второй,Спит' && view.marks.every((m) => m.toLowerCase() === 'текст'),
    view,
  );
  check('когда всё найдено, строка состояния не мешает', view.status === '', view.status);

  // Нажатие на результат открывает сессию и ведёт к найденному сообщению.
  await evaluate(`document.querySelector('#sessions .search-hit').click()`);
  const opened = await waitFor(`document.getElementById('app').classList.contains('viewing')`);
  const jumped = await waitFor(`!!document.querySelector('#feed .item[data-id="m1:0"].flash')`);
  const title = await evaluate(`document.getElementById('title').textContent`);
  check('результат открывает свою сессию', opened && title === 'Второй', { opened, title });
  check('лента встаёт на найденное сообщение', jumped);

  // Возврат к списку: поиск остался на месте, его можно продолжить.
  await evaluate(`document.getElementById('back').click()`);
  const back = await waitFor(`!document.getElementById('app').classList.contains('viewing')`);
  const kept = await evaluate(`document.querySelectorAll('#sessions .search-hit').length`);
  check('после возврата найденное остаётся в списке', back && kept === 2, { back, kept });

  // Ничего не найдено — так и написано; очистка поля убирает весь блок.
  await typeQuery('нет такого');
  const empty = await waitFor(
    `(document.querySelector('#sessions .search-status')?.textContent || '').includes('ничего не найдено')`,
  );
  check('пустой ответ поиска объясняется', empty);
  await typeQuery('');
  await sleep(80);
  const cleared = await evaluate(`({
    hits: document.querySelectorAll('#sessions .search-hit').length,
    status: !!document.querySelector('#sessions .search-status'),
    rows: document.querySelectorAll('#sessions .session-row').length,
  })`);
  check('очистка поля убирает поиск и оставляет список', cleared.hits === 0 && !cleared.status && cleared.rows === 2, cleared);

  // Старый агент команду не знает: панель не ждёт ответа впустую, а просит обновить.
  await evaluate(`window.__agentVersion = '19.12.0'; window.__send(${JSON.stringify(sessions)})`);
  await typeQuery('текст');
  const oldAgent = await waitFor(
    `(document.querySelector('#sessions .search-status')?.textContent || '').includes('обновите агент')`,
  );
  const sends = await evaluate(`window.__searches`);
  check('старый агент не получает запрос, а просит обновиться', oldAgent && sends === 2, { oldAgent, sends });
  await evaluate(`window.__agentVersion = '19.13.0'; window.__send(${JSON.stringify(sessions)})`);
  await typeQuery('');
  await sleep(80);

  // Выключили «в чатах» — поле снова фильтрует только строки и агентов не спрашивает.
  await evaluate(`document.getElementById('filter-chats').click()`);
  await typeQuery('Второй');
  await sleep(600);
  const disabled = await evaluate(`({
    pressed: document.getElementById('filter-chats').getAttribute('aria-pressed'),
    searches: window.__searches,
    status: !!document.querySelector('#sessions .search-status'),
    rows: document.querySelectorAll('#sessions .session-row').length,
  })`);
  check(
    'выключенные «в чатах» не ищут по переписке, а фильтр списка работает',
    disabled.pressed === 'false' && disabled.searches === 2 && !disabled.status && disabled.rows === 1,
    disabled,
  );
  await typeQuery('');
  await sleep(80);

  check('ошибок на странице нет', pageErrors.length === 0, pageErrors);
} finally {
  ws.close();
  chrome.kill();
  server.close();
}

if (failures.length) {
  console.log(`\nПровалились: ${failures.join(', ')}`);
  process.exit(1);
}
console.log('\nВсе проверки прошли.');
