// Синтетические скриншоты для README: та же страница, что и в tests/ui/feed.mjs,
// но с выдуманными сессиями, каталогами, коммитами и перепиской — настоящие
// данные машины в кадр не попадают. Скриншоты складываются в docs/.
//
// Запуск: node tests/ui/screens.mjs
// Нужен установленный Chrome (или Edge); путь можно задать в CHROME_PATH.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const STATIC = path.join(ROOT, 'crates/server/static');
const OUT = path.join(ROOT, 'docs');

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
  console.log('Chrome не найден: скриншоты не сняты (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- данные

const now = Date.now();
const items = [];
let n = 0;
const add = (role, kind, text, extra = {}) => {
  n += 1;
  const id = `m${n}`;
  items.push({ id, ts: now - (100 - n) * 4000, role, kind, text, ...extra });
  return id;
};

add('user', 'text', 'Добавь в ленту подсветку синтаксиса для блоков кода и для правок файлов.');
add(
  'assistant',
  'thinking',
  'У блока кода язык приходит из разметки, у правки — только из расширения файла в заголовке диффа. Значит нужен разбор пути и таблица расширений; для неизвестных расширений оставляем текст как есть.',
);
const call = add('assistant', 'tool_use', 'src/highlight.js', { tool: 'Read' });
add('assistant', 'tool_result', 'export function tokens(text, lang) {\n  // …\n}', { id: `${call}:r` });
add(
  'assistant',
  'text',
  'Разбор языка сделан по расширению файла, для правок используется тот же код:\n\n' +
    '```kotlin\n' +
    'fun langOfPath(path: String): String? =\n' +
    '    path.substringAfterLast(\'.\', "").lowercase().let(EXTENSIONS::get)\n' +
    '```\n\n' +
    'Неизвестные расширения остаются без подсветки — так проще не ошибиться.',
);
add(
  'assistant',
  'diff',
  '--- a/src/App.kt\n' +
    '+++ b/src/App.kt\n' +
    '@@ -12,7 +12,9 @@ fun main() {\n' +
    '     val panel = Panel()\n' +
    '-    panel.render(feed)\n' +
    '+    panel.render(feed, highlight = true)\n' +
    '+    panel.scrollToEnd()\n' +
    ' }\n',
);
add('user', 'text', 'Покажи, как это выглядит в ленте.');
add('assistant', 'text', 'Готово: блоки кода и правки подсвечиваются, длинные строки прокручиваются, а без языка текст остаётся как был.');

const demoKey = 'opencode:demo-1';
const demoCwd = '~/projects/demo';
const sessions = [
  {
    key: demoKey,
    tool: 'opencode',
    title: 'Подсветка синтаксиса',
    cwd: demoCwd,
    status: 'busy',
    live: true,
    updated_at: now - 60 * 1000,
    model: 'opencode-go/deepseek-v4.1-flash',
    repo: {
      name: 'demo',
      url: 'git@example.com:demo/demo.git',
      branch: 'main',
      worktree: false,
      root: demoCwd,
      ahead: 1,
      behind: 0,
      upstream: 'origin/main',
      dirty: true,
      checked_at: now,
    },
  },
  {
    key: 'claude:demo-2',
    tool: 'claude',
    title: 'Тесты для API',
    cwd: '~/projects/api',
    status: 'idle',
    live: true,
    updated_at: now - 12 * 60 * 1000,
  },
  {
    key: 'opencode:demo-3',
    tool: 'opencode',
    title: 'Разбор логов выкатки',
    cwd: '~/projects/logs',
    status: 'idle',
    live: false,
    updated_at: now - 3 * 60 * 60 * 1000,
  },
];

// ---------------------------------------------------------------- файлы проекта

const FILES_TREE = {
  '': [
    { name: 'src', path: 'src', dir: true, size: 0, icon: 'dir' },
    { name: 'tests', path: 'tests', dir: true, size: 0, icon: 'dir' },
    { name: 'docs', path: 'docs', dir: true, size: 0, icon: 'dir' },
    { name: 'README.md', path: 'README.md', dir: false, size: 2380, icon: 'ext:md' },
    { name: 'package.json', path: 'package.json', dir: false, size: 486, icon: 'ext:json' },
  ],
  src: [
    { name: 'panel', path: 'src/panel', dir: true, size: 0, icon: 'dir' },
    { name: 'diff.js', path: 'src/diff.js', dir: false, size: 3420, icon: 'ext:js' },
    { name: 'highlight.js', path: 'src/highlight.js', dir: false, size: 5340, icon: 'ext:js' },
    { name: 'theme.css', path: 'src/theme.css', dir: false, size: 1980, icon: 'ext:css' },
  ],
  'src/panel': [
    { name: 'feed.js', path: 'src/panel/feed.js', dir: false, size: 9240, icon: 'ext:js' },
    { name: 'sidebar.js', path: 'src/panel/sidebar.js', dir: false, size: 6120, icon: 'ext:js' },
  ],
  tests: [
    { name: 'highlight.test.js', path: 'tests/highlight.test.js', dir: false, size: 2870, icon: 'ext:js' },
  ],
  docs: [
    { name: 'syntax.md', path: 'docs/syntax.md', dir: false, size: 1540, icon: 'ext:md' },
  ],
};

const HIGHLIGHT_JS = `// Подсветка кода для ленты и вкладок файлов.
import { tokenize } from './tokenize.js';

const EXTENSIONS = new Map([
  ['js', 'javascript'],
  ['ts', 'typescript'],
  ['kt', 'kotlin'],
  ['rs', 'rust'],
]);

export function langOfPath(path) {
  const dot = path.lastIndexOf('.');
  if (dot < 0) return null;
  return EXTENSIONS.get(path.slice(dot + 1).toLowerCase()) || null;
}

export function tokens(text, lang) {
  const out = [];
  for (const line of text.split('\\n')) {
    out.push(tokenize(line, lang));
  }
  return out;
}

// Неизвестные расширения остаются без подсветки — так проще не ошибиться.
export function highlight(text, path) {
  const lang = langOfPath(path);
  if (!lang) return text.split('\\n').map((line) => [line]);
  return tokens(text, lang);
}
`;

const FILES_TEXT = {
  'src/highlight.js': HIGHLIGHT_JS,
  'src/diff.js': `// Разбор универсального патча на строки для вкладки диффа.
export function rows(patch) {
  const out = [];
  let oldNo = 0;
  let newNo = 0;
  for (const text of patch.split('\\n')) {
    if (text.startsWith('@@')) {
      const m = /-(\\d+).*\\+(\\d+)/.exec(text);
      oldNo = m ? Number(m[1]) : oldNo;
      newNo = m ? Number(m[2]) : newNo;
      out.push({ kind: 'hunk', text });
    } else if (text.startsWith('+')) {
      out.push({ kind: 'add', newNo: newNo++, text: text.slice(1) });
    } else if (text.startsWith('-')) {
      out.push({ kind: 'del', oldNo: oldNo++, text: text.slice(1) });
    } else if (text.startsWith(' ')) {
      out.push({ kind: 'ctx', oldNo: oldNo++, newNo: newNo++, text: text.slice(1) });
    }
  }
  return out;
}
`,
  'README.md': '# Демо\n\nНебольшой редактор с подсветкой кода, деревом файлов и патчами.\n',
};

// ---------------------------------------------------------------- Git

const hashOf = (prefix) =>
  (prefix + '0123456789abcdef0123456789abcdef0123456789abcdef').slice(0, 40);

const H0 = hashOf('9f442cd');
const H1 = hashOf('7a1f3c4');
const H2 = hashOf('5c0d9e2');
const H3 = hashOf('3e8b6a1');
const H4 = hashOf('2d4f7b8');
const H5 = hashOf('1b9e2c3');
const H6 = hashOf('0f6a4d7');
const H7 = hashOf('8c2e1b5');

const min = 60 * 1000;
const hour = 60 * min;
const day = 24 * hour;

const GIT_COMMITS = [
  {
    hash: H0,
    short: H0.slice(0, 7),
    subject: 'Подсветка синтаксиса в ленте и диффах',
    body: 'Блоки кода в ленте и патчи файлов разбираются одним highlight.js.\nНеизвестные расширения остаются без подсветки — строки показываются как есть.',
    author: 'Алина',
    ts: now - 6 * min,
    refs: ['main', 'origin/main'],
    tags: [],
    parents: [H1, H3],
  },
  {
    hash: H1,
    short: H1.slice(0, 7),
    subject: 'Файлы проекта: дерево и вкладки',
    author: 'Игорь',
    ts: now - hour - 18 * min,
    refs: [],
    tags: [],
    parents: [H2],
  },
  {
    hash: H2,
    short: H2.slice(0, 7),
    subject: 'Лента: раскрытые вызовы инструментов',
    author: 'Алина',
    ts: now - 3 * hour,
    refs: [],
    tags: [],
    parents: [H4],
  },
  {
    hash: H3,
    short: H3.slice(0, 7),
    subject: 'Дифф: раскладка side-by-side',
    body: 'Две колонки в одном патче: старая версия слева, новая справа.',
    author: 'Мария',
    ts: now - day - 25 * min,
    refs: ['feature/split-diff'],
    tags: [],
    parents: [H4],
  },
  {
    hash: H4,
    short: H4.slice(0, 7),
    subject: 'Панель Git: история и график веток',
    author: 'Игорь',
    ts: now - day - 3 * hour,
    refs: [],
    tags: ['v0.9'],
    parents: [H5],
  },
  {
    hash: H5,
    short: H5.slice(0, 7),
    subject: 'README: скриншоты интерфейса',
    author: 'Алина',
    ts: now - 2 * day - hour,
    refs: [],
    tags: [],
    parents: [H6],
  },
  {
    hash: H6,
    short: H6.slice(0, 7),
    subject: 'Сборка: статика в бинарнике сервера',
    author: 'Игорь',
    ts: now - 4 * day - 2 * hour,
    refs: [],
    tags: [],
    parents: [H7],
  },
  {
    hash: H7,
    short: H7.slice(0, 7),
    subject: 'Первая версия панели',
    author: 'Алина',
    ts: now - 9 * day,
    refs: [],
    tags: [],
    parents: [],
  },
];

const HIGHLIGHT_DIFF = [
  'diff --git a/src/highlight.js b/src/highlight.js',
  'index 3f1a2c0..9b7e4d2 100644',
  '--- a/src/highlight.js',
  '+++ b/src/highlight.js',
  '@@ -1,9 +1,10 @@',
  ' // Подсветка кода для ленты и вкладок файлов.',
  " import { tokenize } from './tokenize.js';",
  ' ',
  ' const EXTENSIONS = new Map([',
  "   ['js', 'javascript'],",
  "   ['ts', 'typescript'],",
  "   ['kt', 'kotlin'],",
  "+  ['rs', 'rust'],",
  ' ]);',
  ' ',
  '@@ -24,5 +25,6 @@',
  ' // Неизвестные расширения остаются без подсветки — так проще не ошибиться.',
  '-export function highlight(text, path) {',
  "-  const lang = langOfPath(path) || 'text';",
  '+export function highlight(text, path) {',
  '+  const lang = langOfPath(path);',
  "+  if (!lang) return text.split('\\n').map((line) => [line]);",
  '   return tokens(text, lang);',
  ' }',
  '',
].join('\n');

const GIT_DETAILS = Object.fromEntries(
  GIT_COMMITS.map((commit) => {
    const detail = {
      hash: commit.hash,
      short: commit.short,
      subject: commit.subject,
      body: commit.body || '',
      author: commit.author,
      email: commit.author === 'Алина'
        ? 'alina@example.ru'
        : commit.author === 'Игорь'
          ? 'igor@example.ru'
          : 'maria@example.ru',
      ts: commit.ts,
      tags: commit.tags,
      branches: commit.refs.includes('main')
        ? [
            { name: 'main', current: true },
            { name: 'origin/main', current: false },
          ]
        : commit.refs.includes('feature/split-diff')
          ? [
              { name: 'feature/split-diff', current: false },
              { name: 'main', current: false },
            ]
          : [],
      files:
        commit.hash === H0
          ? [
              { path: 'src/highlight.js', status: 'M', additions: 31, deletions: 8 },
              { path: 'src/diff.js', status: 'M', additions: 12, deletions: 4 },
              { path: 'tests/highlight.test.js', status: 'A', additions: 38, deletions: 0 },
              { path: 'docs/syntax.md', status: 'M', additions: 5, deletions: 1 },
              { path: 'assets/logo.png', status: 'M', additions: 0, deletions: 0, binary: true },
            ]
          : [
              { path: 'src/panel/feed.js', status: 'M', additions: 18, deletions: 6 },
              { path: 'src/panel/sidebar.js', status: 'M', additions: 9, deletions: 2 },
            ],
      additions: commit.hash === H0 ? 86 : 27,
      deletions: commit.hash === H0 ? 13 : 8,
    };
    if (commit.hash === H0) {
      detail.signature = {
        state: 'verified',
        signer: 'alina@example.ru',
        key: 'SHA256:QQAwEqucm4FmIV5EWgvSNz4ikS+NbuG0c+CdWhhuupE',
        detail: 'Good "git" signature for alina@example.ru with ED25519 key SHA256:QQAw',
      };
    }
    return [commit.hash, detail];
  }),
);

const GIT_BRANCHES = [
  { name: 'main', hash: H0, current: true, remote: false },
  { name: 'feature/split-diff', hash: H3, current: false, remote: false },
  { name: 'origin/main', hash: H0, current: false, remote: true },
];

const commands = [
  { name: 'init', description: 'создать AGENTS.md для проекта' },
  { name: 'review', description: 'просмотреть изменения' },
  { name: 'clear', description: 'начать новую сессию' },
];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const sessionList = ${JSON.stringify(sessions)};
  const agents = ${JSON.stringify([{ name: 'home-pc', online: true, os: 'windows', version: '24.15.0' }])};
  agents[0].sessions = sessionList;
  agents[0].files = { open: false, pinned: false, widths: [] };
  agents[0].git = { sizes: [], sessions: [], queries: [] };
  const first = ${JSON.stringify(demoKey)};
  const items = ${JSON.stringify(items)};
  const commands = ${JSON.stringify(commands)};
  const branches = ${JSON.stringify(GIT_BRANCHES)};
  const commits = ${JSON.stringify(GIT_COMMITS)};
  const details = ${JSON.stringify(GIT_DETAILS)};
  const trees = ${JSON.stringify(FILES_TREE)};
  const texts = ${JSON.stringify(FILES_TEXT)};
  const highlightJs = ${JSON.stringify(HIGHLIGHT_JS)};
  const highlightDiff = ${JSON.stringify(HIGHLIGHT_DIFF)};
  const shot = new URLSearchParams(location.search).get('shot') || '';
  const gitSizes = shot === 'git'
    ? [{ session: first, width: 440, height: 430 }]
    : shot === 'diff'
      ? [{ session: first, width: 420, height: 330 }]
      : [];
  const agentList = () => [{
    name: 'home-pc', online: true, os: 'windows', version: '24.15.0',
    sessions: sessionList,
    files: { open: false, pinned: false, widths: [] },
    git: { sizes: gitSizes, sessions: [], queries: [] },
  }];
  class FakeSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 0;
      setTimeout(() => {
        this.readyState = 1;
        if (this.onopen) this.onopen();
        this.emit({ t: 'agents', agents: agentList() });
      }, 0);
    }
    send(text) {
      const msg = JSON.parse(text);
      if (msg.t === 'watch') {
        setTimeout(() => this.emit({ t: 'history', agent: msg.agent, session: msg.session, reset: true, items }), 0);
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({ t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null }), 0);
      } else if (msg.t === 'commands') {
        setTimeout(() => this.emit({ t: 'commands', agent: msg.agent, session: msg.session, commands }), 0);
      } else if (msg.t === 'files') {
        const key = msg.rev ? 'rev:' + msg.rev + ':' + msg.path : msg.path;
        this.emit({ t: 'files', id: msg.id, path: msg.path, entries: trees[key] || [], truncated: false, error: null });
      } else if (msg.t === 'branches') {
        this.emit({ t: 'branches', id: msg.id, remote: 'git@example.com:demo/demo.git', branches, error: null });
      } else if (msg.t === 'file_icons') {
        this.emit({ t: 'file_icons', id: msg.id, icons: [] });
      } else if (msg.t === 'read_file') {
        const text = texts[msg.path];
        this.emit(text === undefined
          ? { t: 'file_text', id: msg.id, path: msg.path, text: '', size: 0, truncated: false, error: 'Файл не найден' }
          : { t: 'file_text', id: msg.id, path: msg.path, text, size: text.length, truncated: false, error: null });
      } else if (msg.t === 'commits') {
        this.emit({ t: 'commits', id: msg.id, branch: 'main', commits, error: null });
      } else if (msg.t === 'commit') {
        const commit = details[msg.hash] || details[commits[0].hash];
        this.emit({ t: 'commit', id: msg.id, commit, error: null });
      } else if (msg.t === 'commit_diff') {
        const text = msg.path === 'src/highlight.js' ? highlightDiff : 'diff --git a/README.md b/README.md\\n--- a/README.md\\n+++ b/README.md\\n@@ -1 +1,2 @@\\n # Демо\\n+Обновлено.\\n';
        this.emit({ t: 'commit_diff', id: msg.id, text, truncated: false, error: null });
      } else if (msg.t === 'commit_file') {
        const text = msg.path === 'src/highlight.js' ? highlightJs : texts[msg.path] || '// Файл из коммита\\n';
        this.emit({ t: 'commit_file', id: msg.id, text, truncated: false, error: null });
      } else if (msg.t === 'git_sync') {
        this.emit({
          t: 'git_sync',
          id: msg.id,
          branch: 'main',
          ahead: 1,
          behind: 0,
          upstream: 'origin/main',
          dirty: true,
          checked_at: Date.now(),
        });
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
// Части панели: имена берём из каталога, порядок задаёт index.html.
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

const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'aipanel-shots-'));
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
    ...(process.platform === 'linux' ? ['--disable-dev-shm-usage'] : []),
    ...(process.platform === 'linux' && process.getuid && process.getuid() === 0 ? ['--no-sandbox'] : []),
    '--window-size=1440,900',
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
  if (msg.method === 'Runtime.exceptionThrown') {
    console.error('page exception:', msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text);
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

async function waitFor(expression, ms = 8000) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    if (await evaluate(expression)) return true;
    await sleep(60);
  }
  return false;
}

async function shoot(name, width, height, mobile, prepare, shot = name) {
  await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile });
  await send('Emulation.setTouchEmulationEnabled', { enabled: mobile, maxTouchPoints: mobile ? 5 : 1 });
  // На узком экране вёрстка зависит от `pointer: coarse`, поэтому страницу
  // перезагружаем уже с включённым касанием — как на телефоне.
  await open(shot);
  if (prepare) await prepare();
  await sleep(600);
  const shotData = await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false });
  const file = path.join(OUT, `${name}.png`);
  fs.writeFileSync(file, Buffer.from(shotData.data, 'base64'));
  const kb = Math.round(fs.statSync(file).size / 1024);
  console.log(`ok    ${path.relative(ROOT, file)} — ${width}×${height}, ${kb} КБ`);
}

// Открывает страницу и ленту первой сессии: у каждой ширины экрана она своя,
// потому что мобильная вёрстка включает другое поведение.
async function open(shot = '') {
  await send('Page.navigate', { url: shot ? `${pageUrl}?shot=${encodeURIComponent(shot)}` : pageUrl });
  if (!(await waitFor(`document.querySelectorAll('#sessions .session').length === ${sessions.length}`))) {
    throw new Error('сессии не появились в списке');
  }
  await evaluate(`document.querySelector('#sessions .session').click()`);
  if (!(await waitFor(`document.querySelectorAll('#feed .item').length === ${items.length}`))) {
    throw new Error('лента не заполнилась');
  }
}

const prepareFiles = async () => {
  await evaluate(`document.getElementById('files-btn').click()`);
  if (!(await waitFor(`document.querySelector('#files-tree .tree-row[data-path="src"]')`))) {
    throw new Error('дерево проекта не загрузилось');
  }
  await evaluate(`document.getElementById('files-pin').click()`);
  await sleep(100);
  await evaluate(`document.querySelector('#files-tree .tree-row[data-path="src"]').click()`);
  if (!(await waitFor(`document.querySelector('#files-tree .tree-row[data-path="src/panel"]')`))) {
    throw new Error('папка src не раскрылась');
  }
  await evaluate(`document.querySelector('#files-tree .tree-row[data-path="src/panel"]').click()`);
  if (!(await waitFor(`document.querySelector('#files-tree .tree-row[data-path="src/panel/feed.js"]')`))) {
    throw new Error('папка src/panel не раскрылась');
  }
  await evaluate(`document.querySelector('#files-tree .tree-row[data-path="src/highlight.js"]').click()`);
  if (!(await waitFor(`document.querySelectorAll('#file-body .file-code .code-line').length > 20`))) {
    throw new Error('файл не открылся');
  }
};

const prepareGit = async () => {
  await evaluate(`document.getElementById('git-btn').click()`);
  if (!(await waitFor(`document.querySelectorAll('#git-body .git-commit').length === ${GIT_COMMITS.length}`))) {
    throw new Error('история коммитов не загрузилась');
  }
  if (!(await waitFor(`document.querySelector('#git-detail .git-detail-subject') && document.querySelector('#git-detail .git-tree')`))) {
    throw new Error('подробности коммита не загрузились');
  }
};

const prepareDiff = async () => {
  await evaluate(`document.getElementById('git-btn').click()`);
  if (!(await waitFor(`document.querySelector('#git-detail .git-file[data-path="src/highlight.js"]')`))) {
    throw new Error('подробности коммита не загрузились');
  }
  await evaluate(`document.querySelector('#git-detail .git-file[data-path="src/highlight.js"]').click()`);
  if (!(await waitFor(`document.querySelector('#file-body .diff-code .code-line')`))) {
    throw new Error('дифф не открылся');
  }
  await sleep(200);
  await evaluate(`document.getElementById('git-close').click()`);
  await sleep(200);
};

try {
  fs.mkdirSync(OUT, { recursive: true });
  await send('Page.enable');
  await send('Runtime.enable');

  await shoot('screen-feed', 1440, 900, false);
  await shoot('screen-mobile', 390, 844, true, null, 'mobile');
  await shoot('screen-files', 1440, 900, false, prepareFiles);
  await shoot('screen-git', 1440, 900, false, prepareGit, 'git');
  await shoot('screen-diff', 1440, 900, false, prepareDiff, 'diff');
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
