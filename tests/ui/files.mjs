// Проверка правой панели файлов в настоящем браузере: index.html, style.css и
// части панели берутся из crates/server/static, а сервер и агент заменены
// заглушкой (WebSocket и /api/me подменяются до загрузки панели). Тест смотрит
// на главное: дерево приходит от агента, папка раскрывается, файл открывается
// вкладкой с подсветкой и номерами строк, панель закрывается, закреп делает её
// колонкой, а на телефоне она занимает весь блок ленты.
//
// Запуск: node tests/ui/files.mjs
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
  console.log('Chrome не найден: тест панели файлов пропущен (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- данные

const now = Date.now();
const WORK = 'C:\\work\\api';

const sessions = () => [
  {
    key: 'opencode:a',
    tool: 'opencode',
    title: 'Панель файлов',
    cwd: WORK,
    status: 'idle',
    live: true,
    updated_at: now,
    delivery: 'api',
  },
];

// Дерево, каким его прислал бы агент: пути относительные, разделитель `/`.
const TREES = {
  '': [
    { name: 'shots', path: 'shots', dir: true, size: 0, icon: 'dir' },
    { name: 'src', path: 'src', dir: true, size: 0, icon: 'dir' },
    { name: 'empty', path: 'empty', dir: true, size: 0, icon: 'dir', empty: true },
    { name: 'README.md', path: 'README.md', dir: false, size: 12, icon: 'ext:md' },
  ],
  // Пустая папка: раскрывается, но треугольника у неё нет.
  empty: [],
  src: [
    { name: 'lib.rs', path: 'src/lib.rs', dir: false, size: 30, icon: 'ext:rs' },
    { name: 'main.rs', path: 'src/main.rs', dir: false, size: 40, icon: 'ext:rs' },
  ],
  // Картинки: панель показывает их рисунком, а не текстом.
  shots: [
    { name: 'logo.svg', path: 'shots/logo.svg', dir: false, size: 60, icon: 'ext:svg' },
    { name: 'photo.heic', path: 'shots/photo.heic', dir: false, size: 2400, icon: 'ext:heic' },
    { name: 'shot.webp', path: 'shots/shot.webp', dir: false, size: 900, icon: 'ext:webp' },
  ],
  // Дерево ветки feature: в рабочей копии этого файла нет.
  'rev:feature:': [
    { name: 'branch.txt', path: 'branch.txt', dir: false, size: 16, icon: 'ext:txt' },
  ],
};

// 1×1 PNG: тесту важно, что картинка доехала и встала на место, а не её вид.
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';

const TEXT = {
  'src/main.rs': 'fn main() {\n    println!("hi");\n}\n',
  'src/lib.rs': 'pub fn add(a: i32, b: i32) -> i32 {\n    obj.compute(a)\n}\n',
  'README.md': '# Проект\n\nТекст с `код`.\n\n- раз\n- два\n\n| a | b |\n|---|---|\n| 1 | 2 |\n',
  'shots/logo.svg': '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>\n',
};

// Патч README.md из коммита и новый файл этой версии: по ним видно, что у
// Markdown-патча «Чтение» — это документ, а не строки патча.
const README_DIFF = [
  'diff --git a/README.md b/README.md',
  'index 1111111..2222222 100644',
  '--- a/README.md',
  '+++ b/README.md',
  '@@ -1 +1,3 @@',
  '-# Проект',
  '+# Проект',
  '+',
  '+Новый абзац',
  '',
].join('\n');

const README_AT_COMMIT = '# Проект\n\nНовый абзац\n';

// Длинный документ: правка лежит посередине, поэтому в «Чтении» видно, встал
// ли документ на изменённое место или показал файл с начала.
// Патч таблицы: удалённая строка возвращается в таблицу строкой на своё место,
// а добавленная красится строкой, а не всей таблицей.
const TABLE_DIFF = [
  'diff --git a/docs/table.md b/docs/table.md',
  'index 7777777..8888888 100644',
  '--- a/docs/table.md',
  '+++ b/docs/table.md',
  '@@ -1,9 +1,9 @@',
  ' # Файлы',
  ' ',
  ' | Файл | Что внутри |',
  ' |---|---|',
  ' | 01.md | решения |',
  '-| 02.md | планы |',
  ' | 03.md | тесты |',
  '+| 04.md | новые тесты |',
  ' ',
  ' Планы ведутся отдельно.',
  '',
].join('\n');

const TABLE_AT_COMMIT =
  '# Файлы\n\n| Файл | Что внутри |\n|---|---|\n| 01.md | решения |\n| 03.md | тесты |' +
  '\n| 04.md | новые тесты |\n\nПланы ведутся отдельно.\n';

const LONG_HEAD = Array.from({ length: 40 }, (_, i) => `Абзац ${i + 1}`).join('\n\n');
const LONG_TAIL = Array.from({ length: 60 }, (_, i) => `Абзац ${i + 41}`).join('\n\n');
const LONG_AT_COMMIT =
  `# Длинный документ\n\n${LONG_HEAD}\n\n## Новый раздел\n\nНовая строка\n\n${LONG_TAIL}\n`;
const LONG_DIFF = [
  'diff --git a/docs/long.md b/docs/long.md',
  'index 3333333..4444444 100644',
  '--- a/docs/long.md',
  '+++ b/docs/long.md',
  '@@ -83,2 +83,3 @@',
  '-## Старый раздел',
  '+## Новый раздел',
  '+',
  '+Новая строка',
  '',
].join('\n');

// Патч с тремя далеко разнесёнными изменениями: по нему видно, что стрелки
// в шапке прыгают между правками, а не прокручивают на один экран.
const MULTI_DIFF = (() => {
  const out = [
    'diff --git a/src/multi.js b/src/multi.js',
    'index 5555555..6666666 100644',
    '--- a/src/multi.js',
    '+++ b/src/multi.js',
    '@@ -1,125 +1,125 @@',
  ];
  for (let i = 1; i <= 125; i++) {
    if (i === 2 || i === 60 || i === 118) out.push(`-old ${i}`, `+new ${i}`);
    else out.push(` line ${i}`);
  }
  out.push('');
  return out.join('\n');
})();

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const sent = [];
  const state = { open: false, pinned: false, widths: [] };
  let sessions = [];
  const trees = ${JSON.stringify(TREES)};
  const texts = ${JSON.stringify(TEXT)};
  const png = ${JSON.stringify(PNG)};
  const readmeDiff = ${JSON.stringify(README_DIFF)};
  const readmeAtCommit = ${JSON.stringify(README_AT_COMMIT)};
  const longDiff = ${JSON.stringify(LONG_DIFF)};
  const longAtCommit = ${JSON.stringify(LONG_AT_COMMIT)};
  const tableDiff = ${JSON.stringify(TABLE_DIFF)};
  const tableAtCommit = ${JSON.stringify(TABLE_AT_COMMIT)};
  const multiDiff = ${JSON.stringify(MULTI_DIFF)};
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
      if (msg.t === 'files') {
        const key = msg.rev ? 'rev:' + msg.rev + ':' + msg.path : msg.path;
        this.emit({ t: 'files', id: msg.id, path: msg.path, entries: trees[key] || [], truncated: !msg.rev, error: null });
      } else if (msg.t === 'branches') {
        this.emit({
          t: 'branches',
          id: msg.id,
          remote: 'git@example.com:demo.git',
          branches: [
            { name: 'master', hash: 'aaaaaaa0123456789abcdef0123456789abcdef0', current: true, remote: false },
            { name: 'feature', hash: 'bbbbbbb0123456789abcdef0123456789abcdef0', current: false, remote: false },
          ],
          error: null,
        });
      } else if (msg.t === 'commit_file') {
        this.emit({
          t: 'commit_file',
          id: msg.id,
          text: msg.path === 'README.md' ? readmeAtCommit : msg.path === 'docs/long.md' ? longAtCommit
            : msg.path === 'docs/table.md' ? tableAtCommit : 'файл из ветки\\n',
          truncated: false,
          error: null,
        });
      } else if (msg.t === 'commit_diff') {
        this.emit({
          t: 'commit_diff',
          id: msg.id,
          text: msg.path === 'docs/long.md' ? longDiff : msg.path === 'docs/table.md' ? tableDiff
            : msg.path === 'src/multi.js' ? multiDiff : readmeDiff,
          truncated: false,
          error: null,
        });
      } else if (msg.t === 'read_file') {
        const text = texts[msg.path];
        this.emit(text === undefined
          ? { t: 'file_text', id: msg.id, path: msg.path, text: '', size: 0, truncated: false, error: 'не найдено: ' + msg.path }
          : { t: 'file_text', id: msg.id, path: msg.path, text, size: text.length, truncated: false, error: null });
      } else if (msg.t === 'definition') {
        const defs = msg.name === 'main'
          ? [{ path: 'src/lib.rs', line: 1, column: 8, name: 'main', kind: 'function' }]
          : msg.name === 'println'
            ? [
                { path: 'src/main.rs', line: 1, column: 1, name: 'println', kind: 'function' },
                { path: 'src/lib.rs', line: 3, column: 5, name: 'println', kind: 'macro' },
              ]
          : msg.name === 'add'
            ? [{ path: 'src/main.rs', line: 1, column: 1, name: 'add', kind: 'function' }]
            : [];
        this.emit({ t: 'definition', id: msg.id, name: msg.name, definitions: defs, error: null });
      } else if (msg.t === 'usages') {
        const usages = msg.name === 'compute'
          ? [
              { path: 'src/lib.rs', line: 2, column: 9, name: 'compute', text: '    obj.compute(a)', definition: false },
              { path: 'src/main.rs', line: 2, column: 5, name: 'compute', text: '    println!("hi");', definition: false },
            ]
          : msg.name === 'println'
            ? [
                { path: 'src/main.rs', line: 2, column: 5, name: 'println', text: '    println!("hi");', definition: false },
                { path: 'src/lib.rs', line: 2, column: 9, name: 'println', text: '    obj.compute(a)', definition: false },
              ]
            : msg.name === 'add'
              ? [{ path: 'src/lib.rs', line: 1, column: 8, name: 'add', text: 'pub fn add(a: i32, b: i32) -> i32 {', definition: true }]
              : [];
        this.emit({ t: 'usages', id: msg.id, name: msg.name, usages, error: null });
      } else if (msg.t === 'files_state_set') {
        state.open = msg.open;
        state.pinned = msg.pinned;
        // Ширина запоминается за сессией, как у настоящего агента.
        if (msg.session) {
          state.widths = state.widths.filter((w) => w.session !== msg.session);
          if (msg.width > 0) state.widths.push({ session: msg.session, width: msg.width });
        }
        this.emitAgents();
      } else if (msg.t === 'file_icons') {
        window.__icons.push(msg.keys);
        this.emit({ t: 'file_icons', id: msg.id, icons: msg.keys.map((key) => ({ key, data: png })) });
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
    emitAgents() {
      this.emit({
        t: 'agents',
        agents: [{
          name: 'pc', online: true, os: 'windows', version: '24.15.0',
          limits: [], pins: [], closed: [], files: { open: state.open, pinned: state.pinned, widths: state.widths },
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
  window.__icons = [];
  window.__state = state;
  window.fetch = (url, opts) => {
    const href = String(url);
    if (href === '/api/me') {
      return Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: 'test' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }));
    }
    // Рисунок отдаёт /api/image: тесту важно, что спросили и с какими параметрами.
    if (href.startsWith('/api/image?')) {
      window.__images.push(Object.fromEntries(new URLSearchParams(href.slice(href.indexOf('?') + 1))));
      const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
      return Promise.resolve(new Response(bytes, {
        status: 200,
        headers: { 'Content-Type': 'image/png' },
      }));
    }
    return new Response('', { status: 404 });
  };
  window.__images = [];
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

// Видимое дерево: путь и тип каждой строки в порядке показа.
const treeView = `[...document.querySelectorAll('#files-tree .tree-row')].map((r) => ({
  path: r.dataset.path,
  dir: r.dataset.dir === '1',
  open: r.getAttribute('aria-expanded'),
}))`;

const clickRow = (selector, text) =>
  evaluate(`(() => {
    const row = [...document.querySelectorAll(${JSON.stringify(selector)})]
      .find((r) => r.textContent.trim().startsWith(${JSON.stringify(text)}));
    if (!row) return false;
    row.click();
    return true;
  })()`);

// Клик по слову в тексте файла: координаты берутся из диапазона вокруг слова,
// как будто человек нажал мышью на букву. По умолчанию с Ctrl — так теперь
// открывается определение; обычный клик передаётся с ctrl: false.
const clickWord = (word, opts = {}) =>
  evaluate(`(() => {
    const body = document.getElementById('file-body');
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      const at = node.data.indexOf(${JSON.stringify(word)});
      if (at < 0) continue;
      const range = document.createRange();
      range.setStart(node, at);
      range.setEnd(node, at + ${JSON.stringify(word)}.length);
      const rect = range.getBoundingClientRect();
      node.parentElement.dispatchEvent(new MouseEvent('click', {
        bubbles: true,
        ctrlKey: ${opts.ctrl !== false},
        clientX: rect.left + 2,
        clientY: rect.top + rect.height / 2,
      }));
      return true;
    }
    return false;
  })()`);

const rightClickWord = (word) =>
  evaluate(`(() => {
    const body = document.getElementById('file-body');
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      const at = node.data.indexOf(${JSON.stringify(word)});
      if (at < 0) continue;
      const range = document.createRange();
      range.setStart(node, at);
      range.setEnd(node, at + ${JSON.stringify(word)}.length);
      const rect = range.getBoundingClientRect();
      const event = new MouseEvent('contextmenu', {
        bubbles: true,
        cancelable: true,
        clientX: rect.left + 2,
        clientY: rect.top + rect.height / 2,
      });
      node.parentElement.dispatchEvent(event);
      return { prevented: event.defaultPrevented };
    }
    return false;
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
  check('панель загрузилась', booted);
  await evaluate(`window.__send(${JSON.stringify(sessions())})`);
  const ready = await waitFor(`document.querySelectorAll('#sessions .session-row').length === 1`);
  check('список сессий отрисован', ready);

  await evaluate(`document.querySelector('#sessions .session').click()`);
  await sleep(150);
  check(
    'кнопка файлов видна у открытой сессии',
    await evaluate(`!document.getElementById('files-btn').hidden`),
  );
  check(
    'панель закрыта, пока её не открыли',
    await evaluate(`document.getElementById('files-view').hidden`),
  );

  // Открытие панели: у агента спрашивается корень проекта.
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(150);
  const asked = await evaluate(
    `window.__sent.filter((m) => m.t === 'files').map((m) => m.path)`,
  );
  check('панель спросила корень проекта', JSON.stringify(asked) === JSON.stringify(['']), asked);
  const roots = await evaluate(treeView);
  check('корень сообщает о неполном списке', await evaluate(`document.getElementById('files-tree').textContent.includes('Список неполный.')`));
  check(
    'в дереве папки и файлы, папка раскрыта кликом',
    JSON.stringify(roots.map((r) => r.path)) === JSON.stringify(['shots', 'src', 'empty', 'README.md']) &&
      roots[0].dir &&
      roots[1].dir &&
      roots[2].dir &&
      !roots[3].dir,
    roots,
  );

  // Системные значки: в списке каталога пришёл ключ, а картинка спрашивается
  // отдельно и один раз на тип.
  const rootIcons = await waitFor(
    `!!document.querySelector('#files-tree .tree-row[data-path="src"] img.tree-icon.system')
      && !!document.querySelector('#files-tree .tree-row[data-path="README.md"] img.tree-icon.system')`,
  );
  const firstIcons = await evaluate(`window.__icons`);
  check('значки типов пришли от агента и встали в дерево', rootIcons, firstIcons);
  check(
    'первый запрос значков — папка и markdown, без картинок в списках',
    firstIcons.length === 1 &&
      JSON.stringify(firstIcons[0].slice().sort()) === JSON.stringify(['dir', 'ext:md']),
    firstIcons,
  );

  // Пустая папка: агент говорит об этом заранее, поэтому треугольника нет
  // сразу, ещё до раскрытия, а строка остаётся на своём месте — место под
  // треугольник сохраняется, а не превращается в отступ пустого состояния.
  const emptyBefore = await evaluate(`(() => {
    const row = document.querySelector('#files-tree .tree-row[data-path="empty"]');
    return {
      arrow: Boolean(row.querySelector('.tree-twist svg')),
      name: row.querySelector('.tree-name').getBoundingClientRect().left,
      twist: row.querySelector('.tree-twist').getBoundingClientRect().width,
    };
  })()`);
  await clickRow('#files-tree .tree-row', 'empty');
  await sleep(200);
  const emptyAfter = await evaluate(`(() => {
    const row = document.querySelector('#files-tree .tree-row[data-path="empty"]');
    const twist = row.querySelector('.tree-twist');
    return {
      open: row.getAttribute('aria-expanded'),
      arrow: Boolean(twist.querySelector('svg')),
      name: row.querySelector('.tree-name').getBoundingClientRect().left,
      twist: twist.getBoundingClientRect().width,
      hidden: getComputedStyle(twist).visibility,
    };
  })()`);
  check(
    'у пустой папки нет треугольника сразу',
    emptyBefore.arrow === false && emptyAfter.arrow === false,
    { emptyBefore, emptyAfter },
  );
  check(
    'раскрытая пустая папка не съезжает вправо',
    emptyAfter.open === 'true' &&
      emptyAfter.name === emptyBefore.name &&
      emptyAfter.twist === emptyBefore.twist &&
      emptyAfter.hidden === 'hidden',
    { emptyBefore, emptyAfter },
  );

  // Раскрытие папки: путь относительный, без диска.
  await clickRow('#files-tree .tree-row', 'src');
  await sleep(150);
  const expanded = await evaluate(treeView);
  check(
    'папка раскрывается, внутри свои файлы',
    JSON.stringify(expanded.map((r) => r.path)) ===
      JSON.stringify(['shots', 'src', 'src/lib.rs', 'src/main.rs', 'empty', 'README.md']) &&
      expanded[1].open === 'true',
    expanded,
  );
  const nested = await evaluate(
    `window.__sent.filter((m) => m.t === 'files').map((m) => m.path)`,
  );
  check('содержимое папки спрошено по относительному пути', nested.includes('src'), nested);
  check('вложенная папка сообщает о неполном списке', await evaluate(`document.querySelector('#files-tree .tree-children').textContent.includes('Список неполный.')`));

  // Второй раз значки уже в кеше: новые — только rust.
  const secondIcons = await waitFor(
    `window.__icons.length === 2
      && window.__icons[1].length === 1
      && window.__icons[1][0] === 'ext:rs'`,
  );
  check('раскрытая папка не просит значки, которые уже есть', secondIcons, firstIcons);
  check(
    'значок rust встал в обе строки из одного кеша',
    await evaluate(
      `document.querySelectorAll('#files-tree .tree-row[data-path^="src/"] img.tree-icon.system').length === 2`,
    ),
  );

  // Ветка в шапке: кнопка с dashed-подчёркиванием открывает список, выбор
  // показывает дерево ветки, а файл открывается её версией.
  check(
    'в шапке панели текущая ветка',
    await waitFor(`document.getElementById('files-branch')?.textContent === 'master'`),
  );
  const remote = await evaluate(`document.getElementById('files-remote')?.textContent || ''`);
  check('рядом с веткой адрес репозитория', remote.includes('example.com'), remote);
  check(
    'адрес репозитория стоит перед веткой',
    await evaluate(
      `document.getElementById('files-remote').getBoundingClientRect().right
        <= document.getElementById('files-branch').getBoundingClientRect().left`,
    ),
  );
  await evaluate(`document.getElementById('files-branch').click()`);
  await sleep(120);
  const branchMenu = await evaluate(`(() => {
    const box = document.getElementById('files-branch-menu');
    return {
      shown: Boolean(box),
      items: box ? [...box.querySelectorAll('.branch-item')].map((b) => b.textContent.trim()) : [],
    };
  })()`);
  check(
    'список веток открылся',
    branchMenu.shown &&
      branchMenu.items.includes('feature') &&
      branchMenu.items.includes('Рабочая копия'),
    branchMenu,
  );
  await evaluate(`[...document.querySelectorAll('#files-branch-menu .branch-item')]
    .find((b) => b.textContent.trim() === 'feature').click()`);
  await sleep(250);
  const branchView = await evaluate(`(() => ({
    chip: document.getElementById('files-branch').textContent,
    rows: [...document.querySelectorAll('#files-tree .tree-row')].map((r) => r.dataset.path),
    rev: window.__sent.filter((m) => m.t === 'files').slice(-1)[0]?.rev,
  }))()`);
  check(
    'дерево переключилось на ветку',
    branchView.chip === 'feature' && branchView.rev === 'feature' && branchView.rows.includes('branch.txt'),
    branchView,
  );
  check('полный список не показывает предупреждение', await evaluate(`!document.getElementById('files-tree').textContent.includes('Список неполный.')`));
  await clickRow('#files-tree .tree-row', 'branch.txt');
  await sleep(250);
  const branchFile = await evaluate(`(() => ({
    tab: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
    id: document.querySelector('#file-tabs .file-tab.active')?.dataset.id,
    text: document.getElementById('file-body')?.innerText || '',
  }))()`);
  check(
    'файл ветки открылся её версией',
    branchFile.tab === 'branch.txt · feature' &&
      branchFile.id === 'commit:bbbbbbb0123456789abcdef0123456789abcdef0:branch.txt' &&
      branchFile.text.includes('файл из ветки'),
    branchFile,
  );
  // Закрываем файл и возвращаемся к рабочей копии.
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(200);
  await evaluate(`document.getElementById('files-branch').click()`);
  await sleep(120);
  await evaluate(`[...document.querySelectorAll('#files-branch-menu .branch-item')]
    .find((b) => b.textContent.trim() === 'Рабочая копия').click()`);
  await sleep(250);
  check(
    'возврат к рабочей копии',
    await waitFor(
      `document.getElementById('files-branch')?.textContent === 'master'
        && [...document.querySelectorAll('#files-tree .tree-row')].some((r) => r.dataset.path === 'src')`,
    ),
  );
  await clickRow('#files-tree .tree-row', 'src');
  await sleep(150);

  // Картинки: панель показывает рисунок, а не двоичный текст. Файл отдаёт
  // `/api/image`, путь к нему — точный (в дереве проекта искать по концу пути
  // незачем), а фотография iPhone приходит уже пережатой в JPEG.
  await clickRow('#files-tree .tree-row', 'shots');
  await sleep(150);
  await clickRow('#files-tree .tree-row', 'shot.webp');
  check(
    'рисунок открылся картинкой',
    await waitFor(`!!document.querySelector('#file-body img.file-image-img')`),
  );
  const image = await evaluate(`(() => ({
    src: document.querySelector('#file-body img.file-image-img')?.src || '',
    lines: document.querySelectorAll('#file-body .code-line').length,
    meta: document.getElementById('file-meta').textContent,
    asked: window.__images,
    readText: window.__sent.some((m) => m.t === 'read_file' && m.path === 'shots/shot.webp'),
    findHidden: document.getElementById('file-find').hidden,
  }))()`);
  check(
    'картинка взята байтами, а не прочитана текстом',
    image.src.startsWith('blob:') && image.lines === 0 && !image.readText,
    image,
  );
  check('у рисунка плашки поиска нет', image.findHidden, image);
  check(
    'путь картинки спрошен точный и в своей сессии',
    image.asked.length === 1 &&
      image.asked[0].path === 'shots/shot.webp' &&
      image.asked[0].exact === 'true' &&
      image.asked[0].agent === 'pc' &&
      image.asked[0].session === 'opencode:a',
    image.asked,
  );
  check('в шапке вкладки сказано, что это рисунок', image.meta.includes('рисунок'), image.meta);

  // Кадр открывается тем же просмотром с увеличением, что и снимок экрана.
  await evaluate(`document.querySelector('#file-body .file-image-img').click()`);
  check(
    'щелчок по рисунку открывает просмотр с увеличением',
    await evaluate(`document.getElementById('shot').open === true`),
  );
  await evaluate(`document.getElementById('shot').close()`);
  await sleep(100);

  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(100);
  await clickRow('#files-tree .tree-row', 'photo.heic');
  check(
    'фотография iPhone тоже открылась рисунком',
    await waitFor(
      `document.querySelector('#file-tabs .file-tab.active')?.textContent.trim() === 'photo.heic'
        && !!document.querySelector('#file-body img.file-image-img')`,
    ),
  );
  const iphone = await evaluate(
    `window.__images.filter((q) => q.path === 'shots/photo.heic').slice(-1)[0]`,
  );
  check(
    'снимок с телефона спрошен у агента своим пунктом',
    Boolean(iphone) && iphone.exact === 'true' && iphone.rev === undefined,
    iphone,
  );

  // SVG — и рисунок, и исходник: переключатель в полосе вкладок.
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(100);
  await clickRow('#files-tree .tree-row', 'logo.svg');
  check(
    'svg открылся рисунком',
    await waitFor(`!!document.querySelector('#file-body img.file-image-img')`),
  );
  const svgModes = await evaluate(
    `[...document.querySelectorAll('#file-modes .file-mode-btn')].map(
      (b) => b.textContent + ':' + (b.classList.contains('on') ? 'on' : ''))`,
  );
  check(
    'у svg есть переключатель рисунок/исходник',
    JSON.stringify(svgModes) === JSON.stringify(['Рисунок:on', 'Исходник:']),
    svgModes,
  );
  await evaluate(`document.querySelectorAll('#file-modes .file-mode-btn')[1].click()`);
  await sleep(200);
  const svgSource = await evaluate(`(() => ({
    img: document.querySelectorAll('#file-body img.file-image-img').length,
    lines: document.querySelectorAll('#file-body .code-line').length,
    text: document.querySelector('#file-body .code-text')?.textContent || '',
    findShown: !document.getElementById('file-find').hidden,
  }))()`);
  check(
    'исходник svg показан текстом',
    svgSource.img === 0 && svgSource.lines >= 1 && svgSource.text.startsWith('<svg'),
    svgSource,
  );
  check('у исходника svg появляется плашка поиска', svgSource.findShown, svgSource);
  await evaluate(`(() => {
    for (const x of document.querySelectorAll('#file-tabs .file-tab .file-tab-x')) x.click();
    return true;
  })()`);
  await sleep(150);
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(100);

  // Файл открывается вкладкой: текст, номера строк и подсветка.
  await clickRow('#files-tree .tree-row', 'main.rs');
  await sleep(200);
  const tab = await evaluate(`(() => {
    const view = document.getElementById('file-view');
    const lines = [...document.querySelectorAll('#file-body .code-line')];
    return {
      hidden: view.hidden,
      tabs: [...document.querySelectorAll('#file-tabs .file-tab')].map((t) => t.textContent.trim()),
      active: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
      nums: lines.map((l) => l.querySelector('.code-num').textContent.trim()),
      text: lines.map((l) => l.querySelector('.code-text').textContent).join('\\n'),
      highlighted: Boolean(document.querySelector('#file-body .hl-k')),
      feedHidden: document.getElementById('feed').getClientRects().length === 0,
      // Файл занимает всю высоту под вкладками: скрытая лента не оставляет
      // после себя пустое место сверху на половину окна.
      viewTop: Math.round(view.getBoundingClientRect().top),
      headBottom: Math.round(document.getElementById('file-head').getBoundingClientRect().bottom),
      wrapBottom: Math.round(document.querySelector('.feed-wrap').getBoundingClientRect().bottom),
      viewBottom: Math.round(view.getBoundingClientRect().bottom),
      dockHidden: document.getElementById('files-view').hidden,
      composerHidden: document.getElementById('composer').hidden,
    };
  })()`);
  check('файл открылся вкладкой', !tab.hidden && tab.tabs.length === 2, tab);
  check('сессия стала первой вкладкой, файл — второй', tab.tabs[0] === 'Сессия' && tab.tabs[1] === 'main.rs', tab.tabs);
  check('номера строк идут с единицы', tab.nums.join(',') === '1,2,3,4', tab.nums);
  check('текст файла на месте', tab.text === 'fn main() {\n    println!("hi");\n}\n', tab.text);
  check('ключевые слова подсвечены', tab.highlighted);
  check('лента уступила место файлу', tab.feedHidden);
  check(
    'файл занимает всю высоту под вкладками',
    tab.viewTop - tab.headBottom <= 1 && tab.wrapBottom - tab.viewBottom <= 1,
    tab,
  );
  check('выезжающая панель убралась, когда файл открыли', tab.dockHidden);
  // Из диффа копируют строки и спрашивают о них в чате: поле ввода остаётся.
  check('поле ввода не пропало на вкладке файла', tab.composerHidden === false, tab);
  // И вопрос с этой вкладки уходит в сессию, не закрывая файл.
  const askFromFile = await evaluate(`(() => {
    const area = document.getElementById('text');
    area.value = 'что делает fn main?';
    area.dispatchEvent(new Event('input', { bubbles: true }));
    document.getElementById('composer').requestSubmit();
    return {
      sent: window.__sent.filter((m) => m.t === 'send').map((m) => m.text),
      tab: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
      view: !document.getElementById('file-view').hidden,
      value: area.value,
    };
  })()`);
  check(
    'с вкладки файла вопрос уходит в сессию, а вкладка остаётся',
    askFromFile.sent.includes('что делает fn main?') && askFromFile.tab === 'main.rs' && askFromFile.view && askFromFile.value === '',
    askFromFile,
  );

  // Плашка вкладки файла: поиск как в панели Git, жёлтые совпадения прямо в
  // тексте и стрелки вверх/вниз по результатам поиска.
  const findBar = await evaluate(`(() => {
    const bar = document.getElementById('file-find');
    const view = document.getElementById('file-view');
    return {
      inside: view.contains(bar),
      shown: !bar.hidden,
      jumpsHidden: document.getElementById('file-find-jumps').hidden,
      regex: document.getElementById('file-find-regex')?.textContent || '',
      cc: document.getElementById('file-find-case')?.textContent || '',
      recent: Boolean(document.getElementById('file-find-recent')),
    };
  })()`);
  check(
    'плашка поиска стоит внутри вкладки файла, а не в шапке',
    findBar.inside && findBar.shown && findBar.jumpsHidden &&
      findBar.regex === '.*' && findBar.cc === 'Cc' && findBar.recent,
    findBar,
  );
  const fileFind = (text) =>
    evaluate(`(() => {
      const input = document.getElementById('file-find-input');
      input.value = ${JSON.stringify(text)};
      input.dispatchEvent(new Event('input', { bubbles: true }));
      return true;
    })()`);
  const fileFindKey = (key, opts = {}) =>
    evaluate(`(() => {
      const input = document.getElementById('file-find-input');
      input.dispatchEvent(new KeyboardEvent('keydown', {
        key: ${JSON.stringify(key)},
        shiftKey: ${JSON.stringify(Boolean(opts.shift))},
        bubbles: true,
        cancelable: true,
      }));
      return true;
    })()`);
  await fileFind('main');
  const foundOne = await evaluate(`(() => {
    const marks = [...document.querySelectorAll('#file-body mark.file-find-mark')];
    return {
      count: marks.length,
      texts: marks.map((m) => m.textContent),
      current: marks.filter((m) => m.classList.contains('file-find-current')).length,
      label: document.getElementById('file-find-count').textContent,
      bg: marks[0] ? getComputedStyle(marks[0]).backgroundColor : '',
      line: Boolean(marks[0]?.closest('.code-line.file-find-line')),
      lineBg: marks[0]
        ? getComputedStyle(marks[0].closest('.code-line') || marks[0]).backgroundColor
        : '',
      disabled: document.getElementById('file-find-prev').disabled,
    };
  })()`);
  check(
    'поиск сразу выделяет найденное жёлтым и подсвечивает строку',
    foundOne.count === 1 && foundOne.texts[0] === 'main' &&
      foundOne.current === 1 && foundOne.label === '1 из 1' &&
      foundOne.bg !== '' && foundOne.bg !== 'rgba(0, 0, 0, 0)' &&
      foundOne.line && foundOne.lineBg !== '' && foundOne.lineBg !== 'rgba(0, 0, 0, 0)' &&
      !foundOne.disabled,
    foundOne,
  );
  await fileFind('i');
  const foundMany = await evaluate(`(() => {
    const marks = [...document.querySelectorAll('#file-body mark.file-find-mark')];
    return {
      count: marks.length,
      current: marks.findIndex((m) => m.classList.contains('file-find-current')),
      label: document.getElementById('file-find-count').textContent,
      line: document.querySelector('#file-body .code-line.file-find-line .code-text')?.textContent || '',
    };
  })()`);
  check(
    'все совпадения выделены, текущее одно, его строка — светло-жёлтая',
    foundMany.count === 3 && foundMany.current === 0 && foundMany.label === '1 из 3' &&
      foundMany.line === 'fn main() {',
    foundMany,
  );
  await evaluate(`document.getElementById('file-find-next').click()`);
  const nextTwo = await evaluate(`(() => {
    const marks = [...document.querySelectorAll('#file-body mark.file-find-mark')];
    return {
      current: marks.findIndex((m) => m.classList.contains('file-find-current')),
      label: document.getElementById('file-find-count').textContent,
      line: document.querySelector('#file-body .code-line.file-find-line .code-text')?.textContent || '',
    };
  })()`);
  check(
    'стрелка вниз ведёт ко второму совпадению и выделяет его строку',
    nextTwo.current === 1 && nextTwo.label === '2 из 3' &&
      nextTwo.line.includes('println!'),
    nextTwo,
  );
  await evaluate(`document.querySelectorAll('#file-body mark.file-find-mark')[2].click()`);
  const clickedMatch = await evaluate(`(() => {
    const marks = [...document.querySelectorAll('#file-body mark.file-find-mark')];
    return {
      current: marks.findIndex((m) => m.classList.contains('file-find-current')),
      label: document.getElementById('file-find-count').textContent,
      line: document.querySelector('#file-body .code-line.file-find-line .code-text')?.textContent || '',
    };
  })()`);
  check(
    'нажатие на результат поиска выделяет его строку светло-жёлтым',
    clickedMatch.current === 2 && clickedMatch.label === '3 из 3' &&
      clickedMatch.line.includes('println!'),
    clickedMatch,
  );
  await evaluate(`document.getElementById('file-find-prev').click()`);
  const prevTwo = await evaluate(`(() => {
    const marks = [...document.querySelectorAll('#file-body mark.file-find-mark')];
    return {
      current: marks.findIndex((m) => m.classList.contains('file-find-current')),
      label: document.getElementById('file-find-count').textContent,
      line: document.querySelector('#file-body .code-line.file-find-line .code-text')?.textContent || '',
    };
  })()`);
  check(
    'стрелка вверх ведёт к предыдущему совпадению и его строке',
    prevTwo.current === 1 && prevTwo.label === '2 из 3' && prevTwo.line.includes('println!'),
    prevTwo,
  );
  await evaluate(`document.getElementById('file-find-prev').click()`);
  const prevOne = await evaluate(`(() => {
    const marks = [...document.querySelectorAll('#file-body mark.file-find-mark')];
    return {
      current: marks.findIndex((m) => m.classList.contains('file-find-current')),
      label: document.getElementById('file-find-count').textContent,
      line: document.querySelector('#file-body .code-line.file-find-line .code-text')?.textContent || '',
    };
  })()`);
  check(
    'стрелка вверх возвращает к первому совпадению и его строке',
    prevOne.current === 0 && prevOne.label === '1 из 3' && prevOne.line === 'fn main() {',
    prevOne,
  );

  await fileFind('FN');
  await evaluate(`document.getElementById('file-find-case').click()`);
  const caseOff = await evaluate(`({
    marks: document.querySelectorAll('#file-body mark.file-find-mark').length,
    label: document.getElementById('file-find-count').textContent,
    disabled: document.getElementById('file-find-prev').disabled,
    pressed: document.getElementById('file-find-case').getAttribute('aria-pressed'),
  })`);
  check(
    '`Cc` включает регистр: другое написание не находится',
    caseOff.marks === 0 && caseOff.label === '0' && caseOff.disabled && caseOff.pressed === 'true',
    caseOff,
  );
  await evaluate(`document.getElementById('file-find-case').click()`);
  const caseOn = await evaluate(`({
    marks: document.querySelectorAll('#file-body mark.file-find-mark').length,
    pressed: document.getElementById('file-find-case').getAttribute('aria-pressed'),
  })`);
  check('без `Cc` то же слово находится в любом регистре', caseOn.marks === 1 && caseOn.pressed === 'false', caseOn);

  await fileFind('m.in');
  await evaluate(`document.getElementById('file-find-regex').click()`);
  const regexOn = await evaluate(`({
    marks: [...document.querySelectorAll('#file-body mark.file-find-mark')].map((m) => m.textContent),
    pressed: document.getElementById('file-find-regex').getAttribute('aria-pressed'),
  })`);
  check(
    '`.*` ищет регулярное выражение прямо в файле',
    regexOn.marks.join(',') === 'main' && regexOn.pressed === 'true',
    regexOn,
  );
  await fileFind('[');
  check('незавершённая регулярка не ломает поиск', await evaluate(`(() => ({
    marks: document.querySelectorAll('#file-body mark.file-find-mark').length,
    label: document.getElementById('file-find-count').textContent,
  }))()`).then((v) => v.marks === 0 && v.label === '0'));
  await evaluate(`document.getElementById('file-find-regex').click()`);

  // Enter запоминает запрос в общем списке недавних, а стрелка открывает его.
  await fileFind('main');
  await fileFindKey('Enter');
  await sleep(80);
  const recent = await evaluate(`(() => {
    const sent = window.__sent.filter((m) => m.t === 'git_state_set');
    document.getElementById('file-find-recent').click();
    const items = [...document.querySelectorAll('.git-menu .git-menu-item')].map((b) => b.textContent);
    return {
      saved: sent.some((m) => Array.isArray(m.queries) && m.queries.includes('main')),
      items,
    };
  })()`);
  check(
    'недавние запросы поиска по файлу — один общий список с Git',
    recent.saved && recent.items.some((item) => item.includes('main')),
    recent,
  );
  await evaluate(`document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }))`);
  await fileFindKey('Escape');
  const cleared = await evaluate(`({
    value: document.getElementById('file-find-input').value,
    marks: document.querySelectorAll('#file-body mark.file-find-mark').length,
    label: document.getElementById('file-find-count').textContent,
    tab: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
  })`);
  check(
    'Esc очищает поиск, не закрывая вкладку файла',
    cleared.value === '' && cleared.marks === 0 && cleared.label === '' && cleared.tab === 'main.rs',
    cleared,
  );
  await evaluate(`document.getElementById('file-find-recent').click()`);
  await evaluate(`[...document.querySelectorAll('.git-menu .git-menu-item')]
    .find((b) => b.textContent.includes('main')).click()`);
  const recentPick = await evaluate(`({
    value: document.getElementById('file-find-input').value,
    marks: [...document.querySelectorAll('#file-body mark.file-find-mark')].map((m) => m.textContent),
  })`);
  check(
    'выбор недавнего запроса возвращает поиск в поле',
    recentPick.value === 'main' && recentPick.marks.join(',') === 'main',
    recentPick,
  );
  await fileFindKey('Escape');

  // Вторая вкладка и переключение: панель открываем снова, файл — другой.
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(100);
  await clickRow('#files-tree .tree-row', 'README.md');
  await sleep(200);
  const two = await evaluate(`(() => ({
    tabs: [...document.querySelectorAll('#file-tabs .file-tab')].map((t) => t.textContent.trim()),
    active: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
    heading: document.querySelector('#file-body .file-doc h1')?.textContent || '',
    code: Boolean(document.querySelector('#file-body .file-code')),
    lists: document.querySelectorAll('#file-body .file-doc li').length,
    table: Boolean(document.querySelector('#file-body .file-doc table')),
    inline: document.querySelector('#file-body .file-doc p code')?.textContent || '',
    marks: document.querySelectorAll('#file-body .file-doc .doc-add, #file-body .file-doc .doc-del').length,
    buttons: [...document.querySelectorAll('#file-modes .file-mode-btn')].map(
      (b) => b.textContent + ':' + (b.classList.contains('on') ? 'on' : ''),
    ),
  }))()`);
  check('второй файл стал второй вкладкой', two.tabs.join(',') === 'Сессия,main.rs,README.md', two.tabs);
  check('активна только что открытая вкладка', two.active === 'README.md', two);
  check(
    'Markdown открывается документом: заголовок вместо строк',
    two.heading === 'Проект' && !two.code,
    two,
  );
  check(
    'у файла из дерева нет красно-зелёных пометок: это не патч',
    two.marks === 0,
    two,
  );
  check(
    'разметка документа: список, таблица и код в тексте',
    two.lists === 2 && two.table && two.inline === 'код',
    two,
  );
  check(
    'у Markdown есть виды «Чтение» и «Код»',
    two.buttons.join(',') === 'Чтение:on,Код:',
    two.buttons,
  );

  // Поиск в документе Markdown находит слово внутри разметки и переживает
  // переключение вида: тот же запрос подсвечивается в исходнике.
  await fileFind('код');
  const mdFind = await evaluate(`(() => ({
    marks: [...document.querySelectorAll('#file-body .file-doc mark.file-find-mark')].map((m) => m.textContent),
    label: document.getElementById('file-find-count').textContent,
    line: document.querySelector('#file-body .file-doc .file-find-line')?.textContent || '',
  }))()`);
  check(
    'поиск в «Чтении» Markdown находит текст внутри разметки и выделяет блок',
    mdFind.marks.join(',') === 'код' && mdFind.label === '1 из 1' &&
      mdFind.line.includes('код'),
    mdFind,
  );

  // «Код» возвращает исходник, «Чтение» — снова документ: вид живёт во вкладке.
  await evaluate(`[...document.querySelectorAll('#file-modes .file-mode-btn')]
    .find((b) => b.textContent === 'Код').click()`);
  await sleep(120);
  const mdCode = await evaluate(`(() => ({
    text: document.querySelector('#file-body .code-text')?.textContent || '',
    num: document.querySelector('#file-body .code-num')?.textContent.trim() || '',
    buttons: [...document.querySelectorAll('#file-modes .file-mode-btn')].map(
      (b) => b.textContent + ':' + (b.classList.contains('on') ? 'on' : ''),
    ),
  }))()`);
  check(
    '«Код» показывает строки исходника Markdown',
    mdCode.text === '# Проект' && mdCode.num === '1' && mdCode.buttons.join(',') === 'Чтение:,Код:on',
    mdCode,
  );
  const mdFindCode = await evaluate(`(() => ({
    marks: [...document.querySelectorAll('#file-body .code-text mark.file-find-mark')].map((m) => m.textContent),
    value: document.getElementById('file-find-input').value,
  }))()`);
  check(
    'запрос поиска перешёл в «Код» и подсветился в исходнике',
    mdFindCode.marks.join(',') === 'код' && mdFindCode.value === 'код',
    mdFindCode,
  );
  await evaluate(`[...document.querySelectorAll('#file-modes .file-mode-btn')]
    .find((b) => b.textContent === 'Чтение').click()`);
  await sleep(120);
  check(
    '«Чтение» возвращает документ',
    (await evaluate(`document.querySelector('#file-body .file-doc h1')?.textContent`)) === 'Проект',
  );
  await fileFindKey('Escape');

  await evaluate(`[...document.querySelectorAll('#file-tabs .file-tab')]
    .find((t) => t.textContent.trim() === 'main.rs').click()`);
  await sleep(100);
  check(
    'переключение вкладки возвращает свой текст',
    (await evaluate(`document.querySelector('#file-body .code-text').textContent`)) === 'fn main() {',
  );

  // Замена содержимого активной вкладки при обновлении файла не нужна: закрытие
  // вкладки оставляет соседнюю, а последняя возвращает к сессии.
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(100);
  check(
    'закрытая вкладка оставляет соседнюю',
    await evaluate(`[...document.querySelectorAll('#file-tabs .file-tab')].length === 2 &&
      document.querySelector('#file-tabs .file-tab.active').textContent.trim() === 'README.md'`),
  );
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(100);
  check(
    'последняя вкладка возвращает к сессии',
    await evaluate(`document.getElementById('file-view').hidden &&
      document.getElementById('file-head').hidden &&
      document.getElementById('composer').hidden === false &&
      getComputedStyle(document.getElementById('feed')).display !== 'none'`),
  );

  // Патч Markdown: новый файл коммита показывается документом, а «Патч»
  // возвращает строки — как у файла из дерева.
  await evaluate(`openFileDiff({
    hash: 'ccccccc0123456789abcdef0123456789abcdef0',
    short: 'ccccccc',
    label: 'HEAD',
    path: 'README.md',
    orig: '',
    agent: 'pc',
    session: 'opencode:a',
  })`);
  await sleep(250);
  const mdDiff = await evaluate(`(() => ({
    heading: document.querySelector('#file-body .file-doc h1')?.textContent || '',
    para: [...document.querySelectorAll('#file-body .file-doc p')].map((p) => p.textContent),
    code: Boolean(document.querySelector('#file-body .diff-code')),
    asked: window.__sent.filter((m) => m.t === 'commit_file' && m.path === 'README.md').length,
    added: document.querySelectorAll('#file-body .file-doc .doc-add').length,
    removed: document.querySelectorAll('#file-body .file-doc .doc-del').length,
    removedText: [...document.querySelectorAll('#file-body .file-doc .doc-del h1')].map((h) => h.textContent),
    order: [...document.querySelectorAll('#file-body .file-doc > *')].map(
      (n) => (n.classList.contains('doc-del') ? 'del:' : n.classList.contains('doc-add') ? 'add:' : '') + n.textContent,
    ),
    buttons: [...document.querySelectorAll('#file-modes .file-mode-btn')].map(
      (b) => b.textContent + ':' + (b.classList.contains('on') ? 'on' : ''),
    ),
    jumps: document.querySelectorAll('#file-find .diff-jump-btn').length,
  }))()`);
  check(
    'патч Markdown открылся документом, а не строками патча',
    mdDiff.heading === 'Проект' && mdDiff.para.includes('Новый абзац') && !mdDiff.code,
    mdDiff,
  );
  check('документ патча пришёл из файла этой версии коммита', mdDiff.asked === 1, mdDiff);
  check(
    'в документе патча изменённое зелёное, удалённое красное',
    mdDiff.added === 2 && mdDiff.removed === 1 && mdDiff.removedText.join(',') === 'Проект',
    mdDiff,
  );
  check(
    'удалённый кусок стоит перед изменённым, как в патче',
    mdDiff.order[0]?.startsWith('del:Проект') && mdDiff.order[1]?.startsWith('add:Проект'),
    mdDiff.order,
  );
  check(
    'у патча Markdown виды «Чтение» и «Патч»',
    mdDiff.buttons.join(',') === 'Чтение:on,Патч:',
    mdDiff.buttons,
  );
  check('у патча есть стрелки перехода между изменениями', mdDiff.jumps === 2, mdDiff.jumps);

  // Удалённая и добавленная строки таблицы остаются строками на своих местах:
  // первая красная, вторая зелёная, а не абзац с вертикальными чертами.
  await evaluate(`openFileDiff({
    hash: 'fffffff0123456789abcdef0123456789abcdef0',
    short: 'fffffff',
    label: 'HEAD',
    path: 'docs/table.md',
    orig: '',
    agent: 'pc',
    session: 'opencode:a',
  })`);
  await sleep(250);
  const mdTable = await evaluate(`(() => {
    const doc = document.querySelector('#file-body .file-doc');
    const rows = doc ? [...doc.querySelectorAll('table tbody tr')] : [];
    return {
      cells: rows.map((tr) => [...tr.cells].map((td) => td.textContent.trim()).join('|')),
      marks: rows.map((tr) => (tr.classList.contains('doc-del') ? 'del' : tr.classList.contains('doc-add') ? 'add' : '')),
      stray: doc ? doc.querySelectorAll('.file-doc > .doc-del, .file-doc > .doc-add').length : -1,
      tableAdd: Boolean(doc && doc.querySelector('.table-wrap.doc-add')),
    };
  })()`);
  check(
    'удалённая строка таблицы встала строкой на своё место',
    mdTable.cells.join(',') === '01.md|решения,02.md|планы,03.md|тесты,04.md|новые тесты' &&
      mdTable.marks.join(',') === ',del,,add',
    mdTable,
  );
  check(
    'строки таблицы покрашены по одной, а не абзацем с чертами перед таблицей',
    mdTable.stray === 0 && !mdTable.tableAdd,
    mdTable,
  );
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);

  // Длинный документ открывается на правке, а не с начала файла: изменённое
  // место стоит у верха окна чтения, как в патче.
  await evaluate(`openFileDiff({
    hash: 'ddddddd0123456789abcdef0123456789abcdef0',
    short: 'ddddddd',
    label: 'HEAD',
    path: 'docs/long.md',
    orig: '',
    agent: 'pc',
    session: 'opencode:a',
  })`);
  await sleep(250);
  const longDoc = await evaluate(`(() => {
    const box = document.querySelector('#file-body .file-read');
    const first = box && box.querySelector('.doc-del, .doc-add');
    return {
      scroll: box ? Math.round(box.scrollTop) : -1,
      height: box ? Math.round(box.clientHeight) : 0,
      top: box && first
        ? Math.round(first.getBoundingClientRect().top - box.getBoundingClientRect().top)
        : -9999,
      text: first ? first.textContent.trim().slice(0, 40) : '',
    };
  })()`);
  check(
    'документ патча встал на правку, а не с начала файла',
    longDoc.scroll > 0 && longDoc.top >= -4 && longDoc.top < Math.round(longDoc.height / 2),
    longDoc,
  );
  check(
    'изменённое место в окне чтения — то самое',
    longDoc.text.startsWith('Старый раздел'),
    longDoc,
  );
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);

  await evaluate(`[...document.querySelectorAll('#file-modes .file-mode-btn')]
    .find((b) => b.textContent === 'Патч').click()`);
  await sleep(150);
  const mdPatch = await evaluate(`(() => ({
    added: document.querySelectorAll('#file-body .diff-add').length,
    removed: document.querySelectorAll('#file-body .diff-del').length,
    buttons: [...document.querySelectorAll('#file-modes .file-mode-btn')].map(
      (b) => b.textContent + ':' + (b.classList.contains('on') ? 'on' : ''),
    ),
  }))()`);
  check('«Патч» показывает строки патча', mdPatch.added >= 2 && mdPatch.removed === 1, mdPatch);
  check(
    'у строк патча снова есть раскладка unified/side-by-side',
    mdPatch.buttons.join(',') === 'Чтение:,Патч:on,Unified:on,Side-by-side:',
    mdPatch.buttons,
  );
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);

  // Стрелки вверху патча прыгают по изменениям: вниз — к следующему, вверх —
  // к предыдущему; в side-by-side они тоже работают.
  await evaluate(`openFileDiff({
    hash: 'eeeeeee0123456789abcdef0123456789abcdef0',
    short: 'eeeeeee',
    label: 'HEAD',
    path: 'src/multi.js',
    orig: '',
    agent: 'pc',
    session: 'opencode:a',
  })`);
  await waitFor(`document.querySelectorAll('#file-body .diff-add').length === 3`);
  const jumpBox = await evaluate(`(() => {
    const jumps = [...document.querySelectorAll('#file-find .diff-jump-btn')];
    return {
      count: jumps.length,
      titles: jumps.map((b) => b.title),
      scroll: Math.round(document.querySelector('#file-body .diff-code').scrollTop),
    };
  })()`);
  check(
    'у патча вверху кнопки вверх и вниз',
    jumpBox.count === 2 &&
      jumpBox.titles.join(',') === 'Предыдущее изменение,Следующее изменение' &&
      jumpBox.scroll === 0,
    jumpBox,
  );
  const jump = (dir) =>
    evaluate(`document.querySelectorAll('#file-find .diff-jump-btn')[${dir < 0 ? 0 : 1}].click()`);
  await jump(1);
  await sleep(80);
  const jumpDown = await evaluate(`(() => {
    const box = document.querySelector('#file-body .diff-code');
    return {
      scroll: Math.round(box.scrollTop),
      flash: document.querySelectorAll('#file-body .diff-jump-flash').length,
    };
  })()`);
  check(
    'стрелка вниз прыгает к первому изменению',
    jumpDown.scroll > 0 && jumpDown.flash > 0,
    jumpDown,
  );
  await jump(1);
  await sleep(80);
  const jumpNext = await evaluate(`Math.round(document.querySelector('#file-body .diff-code').scrollTop)`);
  check('следующее нажатие вниз ведёт ко второму изменению', jumpNext > jumpDown.scroll, {
    first: jumpDown.scroll,
    second: jumpNext,
  });
  await jump(-1);
  await sleep(80);
  const jumpUp = await evaluate(`Math.round(document.querySelector('#file-body .diff-code').scrollTop)`);
  check('стрелка вверх возвращает к первому изменению', jumpUp < jumpNext && jumpUp > 0, {
    first: jumpUp,
    second: jumpNext,
  });
  await evaluate(`[...document.querySelectorAll('#file-modes .file-mode-btn')]
    .find((b) => b.textContent === 'Side-by-side').click()`);
  await sleep(120);
  await evaluate(`document.querySelector('#file-body .diff-code').scrollTop = 0`);
  await jump(1);
  await sleep(80);
  const jumpSplit = await evaluate(`(() => ({
    scroll: Math.round(document.querySelector('#file-body .diff-code').scrollTop),
    split: Boolean(document.querySelector('#file-body .diff-split .diff-pair .diff-add')),
    flash: document.querySelectorAll('#file-body .diff-jump-flash').length,
  }))()`);
  check(
    'в side-by-side стрелки тоже прыгают по изменениям',
    jumpSplit.split && jumpSplit.scroll > 0 && jumpSplit.flash > 0,
    jumpSplit,
  );
  // Поиск в патче: совпадения в строках добавляются к общей плашке, а
  // стрелки найденного листают результаты сверху вниз.
  await fileFind('new ');
  const diffFind = await evaluate(`(() => {
    const marks = [...document.querySelectorAll('#file-body .diff-code mark.file-find-mark')];
    return {
      count: new Set(marks.map((m) => m.dataset.find)).size,
      label: document.getElementById('file-find-count').textContent,
      jumpsShown: !document.getElementById('file-find-jumps').hidden,
      jumpOutsideModes: document.querySelectorAll('#file-modes .diff-jump-btn').length === 0,
    };
  })()`);
  check(
    'поиск по патчу подсвечивает все добавленные строки, стрелки изменений — в той же плашке',
    diffFind.count === 3 && diffFind.label === '1 из 3' && diffFind.jumpsShown && diffFind.jumpOutsideModes,
    diffFind,
  );
  await evaluate(`document.getElementById('file-find-next').click()`);
  await sleep(60);
  await evaluate(`document.getElementById('file-find-next').click()`);
  await sleep(60);
  const diffFindLast = await evaluate(`(() => ({
    label: document.getElementById('file-find-count').textContent,
    scroll: Math.round(document.querySelector('#file-body .diff-code').scrollTop),
    current: [...document.querySelectorAll('#file-body mark.file-find-mark.file-find-current')]
      .map((m) => m.textContent).join(''),
    line: document.querySelector('#file-body .file-find-line .code-text')?.textContent || '',
  }))()`);
  check(
    'стрелки вниз листают результаты поиска по патчу, прокручивают и выделяют строку',
    diffFindLast.label === '3 из 3' && diffFindLast.scroll > 0 &&
      diffFindLast.current === 'new ' && diffFindLast.line === 'new 118',
    diffFindLast,
  );
  await fileFindKey('Escape');
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);

  // Клик по имени в тексте ищет определение: одно — сразу открывает файл и
  // подсвечивает строку, несколько — показывает список.
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(100);
  await clickRow('#files-tree .tree-row', 'main.rs');
  await sleep(250);
  // Обычный клик больше не уводит к определению: только Ctrl+клик.
  await clickWord('main', { ctrl: false });
  await sleep(150);
  check(
    'обычный клик по слову не ищет определение',
    (await evaluate(`window.__sent.filter((m) => m.t === 'definition').length`)) === 0,
  );
  // С зажатым Ctrl над словом курсор становится рукой.
  const ctrlCursor = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      const at = node.data.indexOf('main');
      if (at < 0) continue;
      const range = document.createRange();
      range.setStart(node, at);
      range.setEnd(node, at + 4);
      const rect = range.getBoundingClientRect();
      node.parentElement.dispatchEvent(new PointerEvent('pointermove', {
        bubbles: true, ctrlKey: true, clientX: rect.left + 2, clientY: rect.top + rect.height / 2,
      }));
      return {
        cls: body.classList.contains('ctrl-link'),
        cursor: getComputedStyle(node.parentElement).cursor,
      };
    }
    return null;
  })()`);
  check(
    'при Ctrl над словом курсор-рука',
    ctrlCursor && ctrlCursor.cls && ctrlCursor.cursor === 'pointer',
    ctrlCursor,
  );
  await evaluate(`(() => {
    document.getElementById('file-body').dispatchEvent(new PointerEvent('pointerleave', { bubbles: true }));
    document.body.classList.remove('ctrl-down');
    return document.getElementById('file-body').classList.contains('ctrl-link');
  })()`);
  await clickWord('main');
  await sleep(250);
  const single = await evaluate(`(() => ({
    asked: window.__sent.filter((m) => m.t === 'definition')
      .map((m) => [m.path, m.name, m.line, m.column]),
    active: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
    flash: !!document.querySelector('#file-body .code-line.goto-flash'),
    lines: [...document.querySelectorAll('#file-body .code-line')].length,
  }))()`);
  check(
    'клик по имени спросил у агента путь, имя, строку и столбец',
    JSON.stringify(single.asked[0].slice(0, 3)) === JSON.stringify(['src/main.rs', 'main', 1]) &&
      single.asked[0][3] > 0,
    single.asked,
  );
  check(
    'одно определение открыло другой файл',
    single.active === 'lib.rs' && single.lines === 4,
    single,
  );
  check('строка определения подсвечена', single.flash, single);

  // Имя после точки — поле или метод, а не локальная переменная: запрос это
  // помечает, чтобы агент не прыгал в параметр с тем же именем.
  await clickWord('compute');
  await sleep(150);
  const member = await evaluate(
    `window.__sent.filter((m) => m.t === 'definition').map((m) => [m.name, m.member]).slice(-1)[0]`,
  );
  check(
    'имя после точки помечено как поле или метод',
    JSON.stringify(member) === JSON.stringify(['compute', true]),
    member,
  );

  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);
  await clickWord('println');
  await sleep(200);
  const menu = await evaluate(`(() => {
    const box = document.getElementById('def-menu');
    return {
      shown: Boolean(box),
      items: box ? [...box.querySelectorAll('.def-item')].length : 0,
      kinds: box ? [...box.querySelectorAll('.def-kind')].map((k) => k.textContent) : [],
      places: box ? [...box.querySelectorAll('.def-where')].map((w) => w.textContent) : [],
    };
  })()`);
  check('несколько определений показаны списком', menu.shown && menu.items === 2, menu);
  check(
    'в списке род объявления и место',
    menu.kinds.join(',') === 'функция,макрос' &&
      menu.places[0] === 'src/main.rs:1' &&
      menu.places[1] === 'src/lib.rs:3',
    menu,
  );
  await evaluate(`document.querySelectorAll('#def-menu .def-item')[1].click()`);
  await sleep(250);
  const chosen = await evaluate(`(() => {
    const lines = [...document.querySelectorAll('#file-body .code-line')];
    const flash = document.querySelector('#file-body .code-line.goto-flash');
    return {
      active: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
      line: flash ? lines.indexOf(flash) + 1 : 0,
      menu: Boolean(document.getElementById('def-menu')),
    };
  })()`);
  check(
    'выбор из списка открыл файл на нужной строке',
    chosen.active === 'lib.rs' && chosen.line === 3 && !chosen.menu,
    chosen,
  );

  // Файл уже открыт вкладкой — переход не открывает вторую.
  await clickWord('add');
  await sleep(200);
  const reused = await evaluate(`(() => {
    const tabs = [...document.querySelectorAll('#file-tabs .file-tab')].map((t) => t.textContent.trim());
    return {
      tabs,
      active: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
      counts: tabs.filter((t) => t === 'main.rs').length,
    };
  })()`);
  check(
    'переход в уже открытый файл не плодит вкладку',
    reused.tabs.length === 3 && reused.active === 'main.rs' && reused.counts === 1,
    reused,
  );

  // Правая кнопка на слове открывает меню с поиском использований; результаты
  // приходят в отдельную вкладку нижней панели рядом с Git и терминалом.
  const wordMenu = await rightClickWord('println');
  await sleep(150);
  const wordMenuView = await evaluate(`(() => {
    const menu = document.getElementById('word-menu');
    return {
      shown: Boolean(menu),
      head: menu?.querySelector('.def-head')?.textContent || '',
      items: menu ? [...menu.querySelectorAll('.word-item')].map((b) => b.textContent.trim()) : [],
    };
  })()`);
  check(
    'правая кнопка на слове открыла меню слова',
    wordMenu && wordMenu.prevented && wordMenuView.shown &&
      wordMenuView.head === 'println' &&
      JSON.stringify(wordMenuView.items) === JSON.stringify(['Перейти к определению', 'Где используется']),
    { wordMenu, wordMenuView },
  );
  await evaluate(`[...document.querySelectorAll('#word-menu .word-item')]
    .find((b) => b.textContent.includes('Где используется')).click()`);
  await sleep(250);
  const usages = await evaluate(`(() => {
    const view = document.getElementById('usages-view');
    const rows = [...document.querySelectorAll('#usages-body .usage-row')];
    return {
      sent: window.__sent.filter((m) => m.t === 'usages').map((m) => ({
        path: m.path, name: m.name, line: m.line, column: m.column, member: m.member, commit: m.commit,
      })).slice(-1)[0],
      shown: !view.hidden,
      activeTab: document.querySelector('.bottom-tab.on')?.dataset.tab || '',
      tabShown: !document.getElementById('bottom-tabs').hidden,
      tabText: document.getElementById('bottom-tab-usages')?.textContent.trim() || '',
      groups: [...document.querySelectorAll('#usages-body .usage-file-path')].map((n) => n.textContent),
      rows: rows.map((r) => ({
        path: r.dataset.path, line: r.dataset.line,
        text: r.querySelector('.usage-text')?.textContent || '',
        mark: r.querySelector('.usage-word')?.textContent || '',
      })),
      meta: document.getElementById('usages-meta')?.textContent || '',
      name: document.getElementById('usages-name')?.textContent || '',
      tabs: [...document.querySelectorAll('.bottom-tab')]
        .filter((b) => !b.hidden)
        .map((b) => [b.dataset.tab, b.classList.contains('on'), b.textContent.trim()]),
    };
  })()`);
  check(
    'полоса вкладок показывает открытые инструменты',
    JSON.stringify(usages.tabs.map((t) => [t[0], t[1]])) === JSON.stringify([['term', false], ['usages', true]]) &&
      usages.tabs[1][2].startsWith('Использования'),
    usages.tabs,
  );
  check(
    '«Где используется» спросило у агента слово и место',
    usages.sent.name === 'println' &&
      usages.sent.path === 'src/main.rs' &&
      usages.sent.line === 2 &&
      usages.sent.column > 0 &&
      usages.sent.member === false &&
      usages.sent.commit === '',
    usages.sent,
  );
  check(
    'результаты открылись отдельной вкладкой нижней панели',
    usages.shown && usages.activeTab === 'usages' && usages.tabShown &&
      usages.tabText.startsWith('Использования') && usages.name === 'println',
    usages,
  );
  check(
    'использования сгруппированы по файлам и подсвечивают слово',
    JSON.stringify(usages.groups) === JSON.stringify(['src/main.rs', 'src/lib.rs']) &&
      usages.rows.length === 2 &&
      usages.rows[0].line === '2' &&
      usages.rows[0].mark === 'println' &&
      usages.meta.includes('2 использования') &&
      usages.meta.includes('2 файла'),
    usages,
  );
  await evaluate(`document.querySelectorAll('#usages-body .usage-row')[1].click()`);
  await sleep(250);
  const jumped = await evaluate(`(() => {
    const lines = [...document.querySelectorAll('#file-body .code-line')];
    const flash = document.querySelector('#file-body .code-line.goto-flash');
    return {
      active: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
      line: flash ? lines.indexOf(flash) + 1 : 0,
    };
  })()`);
  check(
    'нажатие на использование открыло файл на нужной строке',
    jumped.active === 'lib.rs' && jumped.line === 2,
    jumped,
  );
  // Вкладки нижней панели переключают инструменты, как в IDEA: терминал и
  // использования занимают одно место.
  const switched = await evaluate(`(() => {
    document.getElementById('bottom-tab-term').click();
    const termShown = !document.getElementById('term-view').hidden && document.getElementById('usages-view').hidden;
    document.getElementById('bottom-tab-usages').click();
    const usagesShown = !document.getElementById('usages-view').hidden && document.getElementById('term-view').hidden;
    return {
      termShown,
      usagesShown,
      tab: document.querySelector('.bottom-tab.on')?.dataset.tab || '',
    };
  })()`);
  check(
    'вкладки нижней панели переключают терминал и использования',
    switched.termShown && switched.usagesShown && switched.tab === 'usages',
    switched,
  );
  // Закрываем сначала терминал (он остался открыт во вкладке), потом использования.
  await evaluate(`(() => {
    document.getElementById('bottom-tab-term').click();
    document.getElementById('term-close').click();
    return true;
  })()`);
  await sleep(100);
  await evaluate(`document.getElementById('usages-close').click()`);
  await sleep(100);
  check(
    'крестик закрывает панель использований',
    await evaluate(`document.getElementById('usages-view').hidden && document.getElementById('bottom-tabs').hidden`),
  );

  // Убираем вкладки: дальше тест проверяет закреп.
  await evaluate(`(() => {
    for (const x of document.querySelectorAll('#file-tabs .file-tab .file-tab-x')) x.click();
    return true;
  })()`);
  await sleep(150);

  // Закреп: панель становится колонкой и состояние уходит агенту.
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(100);
  await evaluate(`document.getElementById('files-pin').click()`);
  await sleep(100);
  const pinned = await evaluate(`(() => {
    const wrap = document.querySelector('.feed-wrap');
    const dock = document.getElementById('files-view');
    return {
      cls: wrap.className,
      position: getComputedStyle(dock).position,
      width: Math.round(dock.getBoundingClientRect().width),
      sent: window.__sent.filter((m) => m.t === 'files_state_set').map((m) => [m.open, m.pinned]),
      pressed: document.getElementById('files-pin').getAttribute('aria-pressed'),
    };
  })()`);
  check('закреп делает панель колонкой', pinned.position !== 'absolute' && pinned.width === 300, pinned);
  check('закреп отмечен на кнопке', pinned.pressed === 'true', pinned);
  check(
    'состояние панели сохраняется у агента',
    JSON.stringify(pinned.sent.at(-1)) === JSON.stringify([true, true]),
    pinned.sent,
  );

  // Ширину панели тянут за левый край; двойной щелчок возвращает по умолчанию.
  const split = await evaluate(`(() => {
    const s = document.getElementById('files-resize');
    return { hidden: s.hidden, width: Math.round(s.getBoundingClientRect().width), cursor: getComputedStyle(s).cursor };
  })()`);
  check(
    'левый край панели файлов — разделитель ширины',
    !split.hidden && split.width >= 5 && split.cursor === 'col-resize',
    split,
  );

  const dragged = await evaluate(`(() => {
    const s = document.getElementById('files-resize');
    const box = document.getElementById('files-view');
    const r = s.getBoundingClientRect();
    const before = Math.round(box.getBoundingClientRect().width);
    s.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, clientX: r.left + 3 }));
    document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: r.left - 57 }));
    document.dispatchEvent(new PointerEvent('pointerup', { bubbles: true }));
    return {
      before,
      after: Math.round(box.getBoundingClientRect().width),
      saved: window.__sent.filter((m) => m.t === 'files_state_set').map((m) => m.width),
    };
  })()`);
  check('ширина панели тянется мышью', dragged.after - dragged.before >= 50, dragged);
  check('новая ширина ушла агенту', dragged.saved.includes(dragged.after), dragged);

  const restoredWidth = await evaluate(`(() => {
    window.__state.widths = [{ session: 'opencode:a', width: 340 }];
    window.__socket.emitAgents();
    return Math.round(document.getElementById('files-view').getBoundingClientRect().width);
  })()`);
  check('ширина из состояния агента применяется', restoredWidth === 340, restoredWidth);

  const keyed = await evaluate(`(() => {
    const s = document.getElementById('files-resize');
    const box = document.getElementById('files-view');
    const before = Math.round(box.getBoundingClientRect().width);
    s.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
    return { before, after: Math.round(box.getBoundingClientRect().width) };
  })()`);
  check('стрелка влево расширяет панель', keyed.after === keyed.before + 24, keyed);

  const resetWidth = await evaluate(`(() => {
    document.getElementById('files-resize').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
    return document.getElementById('files-view').style.width;
  })()`);
  check('двойной щелчок возвращает ширину по умолчанию', resetWidth === '', resetWidth);

  // Закрытие панели: и закреп, и открытость уходят агенту.
  await evaluate(`document.getElementById('files-close').click()`);
  await sleep(100);
  const closed = await evaluate(`(() => ({
    hidden: document.getElementById('files-view').hidden,
    sent: window.__sent.filter((m) => m.t === 'files_state_set').map((m) => [m.open, m.pinned]),
  }))()`);
  check('панель закрылась кнопкой', closed.hidden);
  check(
    'закрытие панели тоже сохранено',
    JSON.stringify(closed.sent.at(-1)) === JSON.stringify([false, true]),
    closed.sent,
  );

  // Телефон: панель на весь блок ленты, закрепа нет, кнопка «К сессии» есть.
  await send('Emulation.setDeviceMetricsOverride', {
    width: 390,
    height: 780,
    deviceScaleFactor: 2,
    mobile: true,
  });
  await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 });
  await sleep(150);
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(150);
  const phone = await evaluate(`(() => {
    const dock = document.getElementById('files-view');
    const wrap = document.querySelector('.feed-wrap').getBoundingClientRect();
    const rect = dock.getBoundingClientRect();
    return {
      width: Math.round(rect.width),
      wrap: Math.round(wrap.width),
      pin: getComputedStyle(document.getElementById('files-pin')).display,
      back: getComputedStyle(document.getElementById('files-back')).display,
      row: Math.round(document.querySelector('#files-tree .tree-row').getBoundingClientRect().height),
    };
  })()`);
  check('на телефоне панель во всю ширину ленты', phone.width === phone.wrap, phone);
  check('на телефоне закрепа нет, а возврат есть', phone.pin === 'none' && phone.back !== 'none', phone);
  check(
    'на телефоне ширина панели не тянется',
    await evaluate(`document.getElementById('files-resize').hidden`),
  );
  check('строка дерева компактна и попадает под палец', phone.row >= 27 && phone.row <= 30, phone);

  await clickRow('#files-tree .tree-row', 'README.md');
  await sleep(200);
  const phoneFile = await evaluate(`(() => {
    const view = document.getElementById('file-view');
    const wrap = document.querySelector('.feed-wrap').getBoundingClientRect();
    const tab = document.querySelector('#file-tabs .file-tab.active');
    return {
      hidden: view.hidden,
      width: Math.round(view.getBoundingClientRect().width),
      wrap: Math.round(wrap.width),
      tab: tab?.textContent.trim(),
      tabHeights: [...document.querySelectorAll('#file-tabs .file-tab')].map((t) =>
        Math.round(t.getBoundingClientRect().height),
      ),
      headHeight: Math.round(document.getElementById('file-head').getBoundingClientRect().height),
      composerHidden: document.getElementById('composer').hidden,
      findShown: !document.getElementById('file-find').hidden,
      findRight: Math.round(document.getElementById('file-find').getBoundingClientRect().right),
      wrapRight: Math.round(wrap.right),
      findInputFont: parseFloat(
        getComputedStyle(document.getElementById('file-find-input')).fontSize,
      ),
    };
  })()`);
  check('на телефоне файл занимает весь блок ленты', phoneFile.width === phoneFile.wrap, phoneFile);
  check('вкладка файла открыта и на телефоне', phoneFile.tab === 'README.md' && !phoneFile.hidden, phoneFile);
  check('на телефоне поле ввода тоже остаётся', phoneFile.composerHidden === false, phoneFile);
  check(
    'на телефоне плашка поиска влезает по ширине',
    phoneFile.findShown && phoneFile.findRight <= phoneFile.wrapRight + 1 && phoneFile.findInputFont >= 16,
    phoneFile,
  );
  check(
    'вкладки на телефоне компактные, а не в пол-ленты',
    phoneFile.tabHeights.length >= 1 &&
      phoneFile.tabHeights.every((height) => height >= 26 && height <= 32) &&
      phoneFile.headHeight <= 48,
    phoneFile,
  );
  // Крестик последней вкладки возвращает к сессии.
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);
  check(
    'крестик на телефоне возвращает к сессии',
    await evaluate(`document.getElementById('file-view').hidden &&
      document.getElementById('file-head').hidden &&
      getComputedStyle(document.getElementById('feed')).display !== 'none'`),
  );
  // Снова открываем файл: «К сессии» должна вести к переписке.
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(150);
  await clickRow('#files-tree .tree-row', 'README.md');
  await sleep(200);
  await evaluate(`document.getElementById('file-back').click()`);
  await sleep(100);
  check(
    '«К сессии» возвращает ленту',
    await evaluate(`document.getElementById('file-view').hidden &&
      getComputedStyle(document.getElementById('feed')).display !== 'none'`),
  );

  // Длинный тап по слову на телефоне — то же меню, что правая кнопка мыши.
  await evaluate(`document.getElementById('files-btn').click()`);
  await sleep(150);
  await clickRow('#files-tree .tree-row', 'main.rs');
  await waitFor(
    `document.querySelector('#file-tabs .file-tab.active')?.textContent.trim() === 'main.rs' &&
      document.querySelectorAll('#file-body .code-line').length >= 3`,
  );
  const touchWord = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      const at = node.data.indexOf('println');
      if (at < 0) continue;
      const range = document.createRange();
      range.setStart(node, at);
      range.setEnd(node, at + 7);
      const rect = range.getBoundingClientRect();
      return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
    }
    return null;
  })()`);
  if (!touchWord) throw new Error('на телефоне не нашёл println в main.rs');
  // Сдвиг пальца (прокрутка) длинный тап отменяет.
  await send('Input.dispatchTouchEvent', {
    type: 'touchStart',
    touchPoints: [{ x: touchWord.x, y: touchWord.y, id: 1, radiusX: 2, radiusY: 2, force: 1 }],
  });
  await send('Input.dispatchTouchEvent', {
    type: 'touchMove',
    touchPoints: [{ x: touchWord.x, y: touchWord.y + 30, id: 1, radiusX: 2, radiusY: 2, force: 1 }],
  });
  await sleep(650);
  await send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  await sleep(80);
  const movedPress = await evaluate(`Boolean(document.getElementById('word-menu'))`);
  check('сдвиг пальца не открывает меню слова', !movedPress);
  await send('Input.dispatchTouchEvent', {
    type: 'touchStart',
    touchPoints: [{ x: touchWord.x, y: touchWord.y, id: 1, radiusX: 2, radiusY: 2, force: 1 }],
  });
  await sleep(650);
  await send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  await sleep(100);
  const longPress = await evaluate(`(() => {
    const menu = document.getElementById('word-menu');
    return {
      shown: Boolean(menu),
      head: menu?.querySelector('.def-head')?.textContent || '',
      items: menu ? [...menu.querySelectorAll('.word-item')].map((b) => b.textContent.trim()) : [],
    };
  })()`);
  check(
    'длинный тап по слову открывает то же меню, что ПКМ',
    longPress.shown &&
      longPress.head === 'println' &&
      JSON.stringify(longPress.items) === JSON.stringify(['Перейти к определению', 'Где используется']),
    longPress,
  );
  await evaluate(`[...document.querySelectorAll('#word-menu .word-item')]
    .find((b) => b.textContent.includes('Где используется')).click()`);
  await sleep(250);
  check(
    'на телефоне из меню открылась вкладка использований',
    await evaluate(`!document.getElementById('usages-view').hidden &&
      document.querySelectorAll('#usages-body .usage-row').length === 2`),
  );

  check('ошибок на странице нет', pageErrors.length === 0, pageErrors);
} catch (error) {
  failures.push(String(error));
  console.error('Ошибка теста:', error);
  try {
    const shot = await send('Page.captureScreenshot', { format: 'png' });
    const file = path.join(os.tmpdir(), 'aipanel-ui-files-failure.png');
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
