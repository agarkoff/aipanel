// Проверка нижней панели Git в настоящем браузере: index.html, style.css и
// части панели берутся из crates/server/static, а сервер и агент заменены
// заглушкой (WebSocket и /api/me подменяются до загрузки панели). Тест смотрит
// на главное: кнопка в шапке есть только у сессии в репозитории, история
// приходит от агента, пометки веток видны, панель закрывается и своё состояние
// сохраняет у агента, а на телефоне занимает низ экрана.
//
// Запуск: node tests/ui/git.mjs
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
  console.log('Chrome не найден: тест панели Git пропущен (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- данные

const now = Date.now();
const WORK = 'C:\\work\\api';

const sessions = () => [
  {
    key: 'claude:a',
    tool: 'claude',
    title: 'Git история',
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
    title: 'Без репозитория',
    cwd: 'C:\\work\\notes',
    status: 'idle',
    live: true,
    updated_at: now - 60_000,
    delivery: 'api',
  },
];

// История, какой её прислал бы агент: от HEAD к старым.
const COMMITS = [
  {
    hash: '9f442cd0123456789abcdef0123456789abcdef0',
    short: '9f442cd',
    subject: 'Панель: панель Git снизу',
    author: 'Стас',
    ts: now - 3_600_000,
    refs: ['master', 'origin/master'],
  },
  {
    hash: 'aaaaaaa0123456789abcdef0123456789abcdef0',
    short: 'aaaaaaa',
    subject: 'Агент: история коммитов',
    author: 'Ann',
    ts: now - 86_400_000,
    refs: ['v19.28'],
  },
  {
    hash: 'bbbbbbb0123456789abcdef0123456789abcdef0',
    short: 'bbbbbbb',
    subject: 'Первая версия',
    author: 'Стас',
    ts: now - 86_400_000 * 3,
    refs: [],
  },
];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const sent = [];
  const state = { open: false };
  let sessions = [];
  const commits = ${JSON.stringify(COMMITS)};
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
      if (msg.t === 'commits') {
        this.emit({ t: 'commits', id: msg.id, branch: 'master', commits, error: null });
      } else if (msg.t === 'git_state_set') {
        state.open = msg.open;
        this.emitAgents();
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
    emitAgents() {
      this.emit({
        t: 'agents',
        agents: [{
          name: 'pc', online: true, os: 'windows', version: '19.28.0',
          limits: [], pins: [], closed: [], git: { open: state.open },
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
  window.fetch = (url) =>
    String(url) === '/api/me'
      ? Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: 'test' }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }))
      : new Response('', { status: 404 });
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

const commitView = `[...document.querySelectorAll('#git-body .git-commit')].map((row) => ({
  subject: row.querySelector('.git-subject')?.textContent,
  hash: row.querySelector('.git-hash')?.textContent,
  author: row.querySelector('.git-author')?.textContent,
  refs: [...row.querySelectorAll('.git-ref')].map((r) => r.textContent),
}))`;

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
  await evaluate(`window.__send(${JSON.stringify(sessions())})`);
  const ready = await waitFor(`document.querySelectorAll('#sessions .session').length === 2`);
  check('список сессий отрисован', ready);

  // У обычного каталога репозитория нет: кнопки Git в шапке тоже нет.
  await clickSession('Без репозитория');
  await sleep(150);
  check('у сессии без репозитория кнопки Git нет', await evaluate(`document.getElementById('git-btn').hidden`));

  await clickSession('Git история');
  await sleep(150);
  check('у сессии в репозитории кнопка Git видна', await evaluate(`!document.getElementById('git-btn').hidden`));
  check('панель закрыта, пока её не открыли', await evaluate(`document.getElementById('git-view').hidden`));

  // Открытие: история спрашивается у агента, строки рисуются как в IDEA.
  await evaluate(`document.getElementById('git-btn').click()`);
  await sleep(200);
  const asked = await evaluate(`window.__sent.filter((m) => m.t === 'commits').length`);
  const shown = await evaluate(`!document.getElementById('git-view').hidden`);
  check('панель открылась', shown);
  check('история спрошена у агента', asked === 1, asked);
  const rows = await evaluate(commitView);
  check('в списке все коммиты по порядку', rows.length === 3 && rows[0].subject === 'Панель: панель Git снизу', rows);
  check(
    'у коммита хеш, автор и пометки веток',
    rows[0].hash === '9f442cd' &&
      rows[0].author === 'Стас' &&
      JSON.stringify(rows[0].refs) === JSON.stringify(['master', 'origin/master']),
    rows[0],
  );
  // Как в IDEA: коммит — одна строка, а тема, автор, время и хеш идут колонками.
  const line = await evaluate(`(() => {
    const row = document.querySelector('#git-body .git-commit');
    const sels = ['.git-subject-cell', '.git-author', '.git-when', '.git-hash'];
    const boxes = sels.map((sel) => row.querySelector(sel).getBoundingClientRect());
    return {
      spread: Math.round(Math.max(...boxes.map((b) => b.top)) - Math.min(...boxes.map((b) => b.top))),
      height: Math.round(row.getBoundingClientRect().height),
      lefts: sels.map((sel) => Math.round(row.querySelector(sel).getBoundingClientRect().left)),
    };
  })()`);
  check('строка коммита занимает одну строку', line.height <= 32 && line.spread <= 4, line);
  check(
    'колонки идут как в IDEA: тема, автор, время, хеш',
    line.lefts[0] < line.lefts[1] && line.lefts[1] < line.lefts[2] && line.lefts[2] < line.lefts[3],
    line,
  );
  const head = await evaluate(`(() => ({
    branch: document.getElementById('git-branch').textContent,
    meta: document.getElementById('git-meta').textContent,
    expanded: document.getElementById('git-btn').getAttribute('aria-expanded'),
  }))()`);
  check('в шапке панели ветка и число коммитов', head.branch === 'master' && head.meta === '3 коммита', head);
  check('кнопка в шапке отмечена нажатой', head.expanded === 'true', head);

  // Обновление истории: тот же список спрашивается заново.
  await evaluate(`document.getElementById('git-refresh').click()`);
  await sleep(150);
  check(
    'обновление повторяет запрос истории',
    (await evaluate(`window.__sent.filter((m) => m.t === 'commits').length`)) === 2,
  );

  // Стрелки ходят по списку, не сбивая первый элемент с табуляции.
  await evaluate(`document.querySelector('#git-body .git-commit').focus()`);
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'ArrowDown', code: 'ArrowDown', windowsVirtualKeyCode: 40 });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'ArrowDown', code: 'ArrowDown', windowsVirtualKeyCode: 40 });
  await sleep(100);
  check(
    'стрелка вниз ведёт ко второму коммиту',
    (await evaluate(`document.querySelector('#git-body .git-commit.current')?.dataset.hash`)) ===
      COMMITS[1].hash,
  );

  // Состояние панели сохраняется у агента, как у панели файлов.
  const saved = await evaluate(`window.__sent.filter((m) => m.t === 'git_state_set').map((m) => m.open)`);
  check('открытие панели сохранено у агента', JSON.stringify(saved) === JSON.stringify([true]), saved);

  // Esc закрывает панель, не трогая ленту.
  await evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`);
  await sleep(100);
  const closed = await evaluate(`(() => ({
    hidden: document.getElementById('git-view').hidden,
    saved: window.__sent.filter((m) => m.t === 'git_state_set').map((m) => m.open),
    feed: getComputedStyle(document.getElementById('feed')).display,
  }))()`);
  check('Esc закрывает панель и оставляет ленту', closed.hidden && closed.feed !== 'none', closed);
  check(
    'закрытие панели тоже сохранено',
    JSON.stringify(closed.saved) === JSON.stringify([true, false]),
    closed.saved,
  );

  // Телефон: панель внизу, во всю ширину и не выше половины экрана.
  await send('Emulation.setDeviceMetricsOverride', {
    width: 390,
    height: 780,
    deviceScaleFactor: 2,
    mobile: true,
  });
  await sleep(150);
  await evaluate(`document.getElementById('git-btn').click()`);
  await sleep(200);
  const phone = await evaluate(`(() => {
    const dock = document.getElementById('git-view').getBoundingClientRect();
    const main = document.querySelector('.main').getBoundingClientRect();
    return {
      width: Math.round(dock.width),
      main: Math.round(main.width),
      height: Math.round(dock.height),
      viewport: window.innerHeight,
      row: Math.round(document.querySelector('#git-body .git-commit').getBoundingClientRect().height),
      btn: Math.round(document.getElementById('git-btn').getBoundingClientRect().width),
    };
  })()`);
  check('на телефоне панель во всю ширину', phone.width === phone.main, phone);
  check('на телефоне панель занимает меньше половины экрана', phone.height < phone.viewport * 0.5, phone);
  check('строка коммита на телефоне попадает под палец', phone.row >= 40, phone);
  check('кнопка Git на телефоне размером с палец', phone.btn >= 40, phone);

  check('ошибок на странице нет', pageErrors.length === 0, pageErrors);
} catch (error) {
  failures.push(String(error));
  console.error('Ошибка теста:', error);
  try {
    const shot = await send('Page.captureScreenshot', { format: 'png' });
    const file = path.join(os.tmpdir(), 'aipanel-ui-git-failure.png');
    fs.writeFileSync(file, Buffer.from(shot.data, 'base64'));
    console.error('Снимок страницы:', file);
  } catch {}
} finally {
  try {
    await send('Browser.close');
  } catch {}
  await new Promise((resolve) => {
    if (chrome.exitCode !== null) return resolve();
    const timer = setTimeout(resolve, 3000);
    chrome.once('exit', () => {
      clearTimeout(timer);
      resolve();
    });
  });
  try {
    chrome.kill();
  } catch {}
  server.close();
  try {
    fs.rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  } catch {}
}

if (failures.length) {
  console.error(`\nНе прошло проверок: ${failures.length}`);
  process.exit(1);
}
console.log('\nВсе проверки прошли.');
process.exit(0);
