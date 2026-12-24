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
// Время строк задано от полуночей, а не «час назад»: иначе тест, запущенный
// сразу после полуночи, увидел бы «yesterday» вместо «today».
const todayAt = new Date();
todayAt.setHours(10, 30, 0, 0);
const yesterdayAt = new Date(todayAt);
yesterdayAt.setDate(yesterdayAt.getDate() - 1);
yesterdayAt.setHours(9, 15, 0, 0);
const olderAt = new Date(2020, 0, 5, 14, 5, 0, 0);
const WORK = 'C:\\work\\api';

// 1×1 PNG: тесту важно, что картинка доехала и встала на место, а не её вид.
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';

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
    repo: {
      name: 'api', url: 'host/o/api', branch: 'master', worktree: false, root: WORK,
      ahead: 2, behind: 3, upstream: 'origin/master', dirty: true, checked_at: now,
    },
  },
  {
    key: 'claude:c',
    tool: 'claude',
    title: 'Вторая Git сессия',
    cwd: WORK,
    status: 'idle',
    live: true,
    updated_at: now - 30_000,
    delivery: 'headless',
    repo: { name: 'api', url: 'host/o/api', branch: 'master', worktree: false, root: WORK },
  },
  {
    key: 'claude:d',
    tool: 'claude',
    title: 'Длинная история',
    cwd: WORK,
    status: 'idle',
    live: true,
    updated_at: now - 45_000,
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

// История, какой её прислал бы агент: все ветки, от новых к старым. Первая
// строка — merge: у неё два родителя, поэтому в графе будет ответвление.
const H0 = '9f442cd0123456789abcdef0123456789abcdef0';
const H1 = 'aaaaaaa0123456789abcdef0123456789abcdef0';
const H2 = 'bbbbbbb0123456789abcdef0123456789abcdef0';
const H3 = 'ddddddd0123456789abcdef0123456789abcdef0';
const H4 = 'ccccccc0123456789abcdef0123456789abcdef0';
const COMMITS = [
  {
    hash: H0,
    short: '9f442cd',
    subject: 'Панель: панель Git снизу',
    author: 'Стас',
    ts: todayAt.getTime(),
    refs: ['master', 'origin/master'],
    tags: [],
    parents: [H1, H3],
  },
  {
    hash: H1,
    short: 'aaaaaaa',
    subject: 'Агент: история коммитов',
    body: 'Запрашивает данные о процессах и показывает их в окне.',
    author: 'Ann',
    ts: yesterdayAt.getTime(),
    refs: [],
    tags: ['v19.28'],
    parents: [H2],
  },
  {
    hash: H2,
    short: 'bbbbbbb',
    subject: 'Первая версия',
    author: 'Стас',
    ts: olderAt.getTime(),
    // Удалённая ветка без локальной показывается своим remote.
    refs: ['origin/release/19.28'],
    tags: [],
    parents: [H4],
  },
  {
    hash: H3,
    short: 'ddddddd',
    subject: 'Ветка: sealed outbox',
    author: 'Ann',
    ts: olderAt.getTime() - 3_600_000,
    // Локальная ветка со слешем в имени, копии в remote у неё нет.
    refs: ['sealed/outbox'],
    tags: [],
    parents: [H4],
  },
  {
    hash: H4,
    short: 'ccccccc',
    subject: 'Корень истории',
    author: 'Стас',
    ts: olderAt.getTime() - 86_400_000,
    // Локальная ветка со слешем и её копия в remote — тоже одна пометка.
    refs: ['origin/feature/x', 'feature/x'],
    tags: [],
    parents: [],
  },
];

// Подробности, какие их прислал бы агент по нажатию на коммит.
const DETAILS = Object.fromEntries(
  COMMITS.map((c) => [
    c.hash,
    {
      hash: c.hash,
      short: c.short,
      subject: c.subject,
      body: c.hash === COMMITS[0].hash ? 'Почему так сделано.\nВторая строка сообщения.' : '',
      author: c.author,
      email: c.author === 'Стас' ? 'stas@example.ru' : 'ann@example.ru',
      ts: c.ts,
      tags: c.tags,
      signature:
        c.hash === COMMITS[0].hash
          ? {
              state: 'verified',
              signer: 'agarkov.s2@rwb.ru',
              key: 'SHA256:QQAwEqucm4FmIV5EWgvSNz4ikS+NbuG0c+CdWhhuupE',
              detail: 'Good "git" signature for agarkov.s2@rwb.ru with ED25519 key SHA256:QQAw',
            }
          : c.hash === COMMITS[1].hash
            ? { state: 'bad', signer: 'someone@example.ru', key: 'SHA256:bad', detail: 'BAD signature' }
            : undefined,
      branches:
        c.hash === COMMITS[0].hash
          ? [
              { name: 'master', current: true },
              { name: 'origin/master', current: false },
              { name: 'release/19.28', current: false },
            ]
          : c.hash === COMMITS[1].hash
            ? [
                { name: 'topic/x', current: true },
                { name: 'master', current: false },
              ]
            // Коммит есть только в другой ветке: он не на текущей.
            : c.hash === COMMITS[3].hash
              ? [{ name: 'sealed/outbox', current: false }]
              : undefined,
      files:
        c.hash === COMMITS[0].hash
          ? [
              { path: 'crates/server/static/app.git.js', status: 'M', additions: 120, deletions: 3 },
              { path: 'docs/git.md', status: 'A', additions: 40, deletions: 0 },
              { path: 'name.rs', orig: 'old-name.rs', status: 'R', additions: 1, deletions: 1 },
              { path: 'logo.png', status: 'M', additions: 0, deletions: 0, binary: true },
            ]
          : [
              { path: 'src/main.rs', status: 'D', additions: 0, deletions: 12 },
              { path: 'src/deep/impl.rs', status: 'A', additions: 5, deletions: 0 },
            ],
      additions: c.hash === COMMITS[0].hash ? 161 : 0,
      deletions: c.hash === COMMITS[0].hash ? 4 : 12,
    },
  ]),
);

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const sent = [];
  const state = { sizes: [], sessions: [], queries: [] };
  let sessions = [];
  const commits = ${JSON.stringify(COMMITS)};
  let branches = [
    { name: 'master', hash: commits[0].hash, current: true, remote: false },
    { name: 'feature/x', hash: commits[4].hash, current: false, remote: false },
    { name: 'origin/master', hash: commits[0].hash, current: false, remote: true },
  ];
  window.__setBranches = (list) => {
    branches = list;
  };
  const details = ${JSON.stringify(DETAILS)};
  // 1×1 PNG: тесту важно, что картинка доехала и встала на место, а не её вид.
  const png = ${JSON.stringify(PNG)};
  // Патч для вкладки диффа: заменённая строка и удаление. Удаление нужно, чтобы
  // в side-by-side номер неизменённой строки в старой и новой колонках
  // расходился — иначе перепутанные колонки незаметны. Длинная добавленная
  // строка нужна для горизонтальной прокрутки: по ней проверяются липкие номера.
  const DIFF = '@@ -1,4 +1,3 @@\\n line1\\n-old line\\n-old line2\\n+new line ' +
    'x'.repeat(200) + '\\n line3\\n';
  // Длинная история для проверки порций: 250 коммитов, порядок — от новых.
  const longHash = (i) => 'e' + String(i).padStart(39, '0');
  const long = Array.from({ length: 250 }, (_, i) => ({
    hash: longHash(i),
    short: longHash(i).slice(0, 7),
    subject: 'Длинная история ' + (250 - i),
    author: 'Ann',
    ts: Date.now() - i * 60_000,
    refs: i === 0 ? ['master'] : [],
    tags: [],
    parents: i + 1 < 250 ? [longHash(i + 1)] : [],
  }));
  // История с сотней параллельных веток: каждая даёт вторую дорожку графа.
  // Без сжатия граф вытолкнул бы тему, автора и время за правый край.
  const wideHash = (i) => 'a' + String(i).padStart(39, '0');
  const wide = Array.from({ length: 80 }, (_, i) => ({
    hash: wideHash(i),
    short: wideHash(i).slice(0, 7),
    subject: 'Ветка ' + (80 - i),
    author: 'Ann',
    ts: Date.now() - i * 60_000,
    refs: [],
    tags: [],
    // Вторая ветка — коммит, который тоже есть в списке, поэтому дорожки
    // копятся по-настоящему и проверяют предел ширины графа.
    parents: i + 1 < 80 ? [wideHash(i + 1), ...(i < 40 ? [wideHash(i + 40)] : [])] : [],
  }));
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
        let source = msg.session === 'claude:d' ? long : msg.session === 'claude:w' ? wide : commits;
        // Фильтры истории — как у настоящего агента: поиск, автор, период,
        // ветка. Тесту важно, что панель передала их и показала сузившийся список.
        if (msg.user) source = source.filter((c) => c.author === msg.user);
        if (msg.since) source = source.filter((c) => c.ts >= msg.since);
        if (msg.until) source = source.filter((c) => c.ts <= msg.until);
        if (msg.branch) source = source.filter((c) => (c.refs || []).includes(msg.branch));
        if (msg.query) {
          let re = null;
          if (msg.regex) {
            try { re = new RegExp(msg.query, msg.case_sensitive ? '' : 'i'); } catch { re = null; }
          }
          const needle = msg.case_sensitive ? msg.query : msg.query.toLowerCase();
          const text = (value) => msg.case_sensitive ? String(value || '') : String(value || '').toLowerCase();
          const matches = (value) => re ? re.test(String(value || '')) : text(value).includes(needle);
          source = source.filter(
            (c) => matches(c.subject) || matches(c.body || '') || (!re && text(c.hash).startsWith(needle)),
          );
          // Совпадение только в теле — строка под темой, как у настоящего агента.
          source = source.map((c) => {
            if (matches(c.subject)) return c;
            const line = String(c.body || '').split('\\n').find((l) => l.trim() && matches(l));
            return line ? { ...c, snippet: line.trim() } : c;
          });
        }
        const limit = msg.limit || source.length;
        const skip = msg.skip || 0;
        this.emit({
          t: 'commits',
          id: msg.id,
          branch: 'master',
          commits: source.slice(skip, skip + limit),
          error: null,
        });
      } else if (msg.t === 'branches') {
        this.emit({ t: 'branches', id: msg.id, remote: 'git@host:o/api.git', branches, error: null });
      } else if (msg.t === 'cherry_pick') {
        this.emit({ t: 'cherry_pick', id: msg.id, error: window.__cherryError || null });
      } else if (msg.t === 'git_sync') {
        window.__syncAsks.push(msg);
        // Ответ по умолчанию повторяет состояние первой сессии: fetch при
        // открытии не должен стирать стрелки, которые проверяет тест.
        const repo = ((sessions.find((s) => s.key === 'claude:a') || {}).repo) || {};
        this.emit({
          t: 'git_sync',
          id: msg.id,
          branch: repo.branch || 'master',
          ahead: repo.ahead || 0,
          behind: repo.behind || 0,
          upstream: repo.upstream || '',
          dirty: Boolean(repo.dirty),
          checked_at: Date.now(),
          ...(window.__syncReply || {}),
        });
      } else if (msg.t === 'commit') {
        if (window.__missingCommit && msg.hash === window.__missingCommit) {
          this.emit({
            t: 'commit',
            id: msg.id,
            commit: null,
            error: 'коммит не найден в репозитории',
          });
          return;
        }
        const commit = details[msg.hash] || {
          hash: msg.hash,
          short: String(msg.hash).slice(0, 7),
          subject: 'Длинная история',
          body: '',
          author: 'Ann',
          email: 'ann@example.ru',
          ts: Date.now(),
          refs: [],
          files: [],
          additions: 0,
          deletions: 0,
          files_truncated: false,
        };
        if (window.__slowCommit && msg.hash === window.__slowCommit) {
          // Ответ намеренно запаздывает: проверяем, что плашка не мелькает
          // пустой и не переезжает, когда подробности наконец пришли.
          const socket = this;
          setTimeout(() => socket.emit({ t: 'commit', id: msg.id, commit, error: null }), 300);
        } else {
          this.emit({ t: 'commit', id: msg.id, commit, error: null });
        }
      } else if (msg.t === 'commit_diff') {
        this.emit({
          t: 'commit_diff',
          id: msg.id,
          // Свой патч подставляют проверки скрытых кусков: им нужны два хунка
          // и файл, из которого видно, какие строки раскрылись.
          text: window.__diffPatch || DIFF,
          truncated: false,
          error: null,
        });
      } else if (msg.t === 'commit_file') {
        this.emit({
          t: 'commit_file',
          id: msg.id,
          text: window.__diffFile ||
            'fn line1() {}\\nfn line2() {}\\nfn line3() {}\\nfn line4() {}\\nfn line5() {}\\nfn line6() {}\\n',
          truncated: false,
          error: null,
        });
      } else if (msg.t === 'definition') {
        this.emit({
          t: 'definition',
          id: msg.id,
          name: msg.name,
          definitions: msg.name === 'line1'
            ? [{ path: 'crates/server/static/app.git.js', line: 1, column: 1, name: 'line1', kind: 'function', changed: true }]
            : msg.name === 'line3'
              ? [{ path: 'crates/server/static/app.git.js', line: 6, column: 1, name: 'line3', kind: 'function', changed: true }]
              : [],
          error: null,
        });
      } else if (msg.t === 'git_state_set') {
        state.sessions = state.sessions.filter((key) => key !== msg.session);
        if (msg.open) state.sessions.push(msg.session);
        if (Array.isArray(msg.queries)) state.queries = msg.queries;
        // Размер запоминается за сессией, как у настоящего агента.
        if (msg.session) {
          state.sizes = state.sizes.filter((size) => size.session !== msg.session);
          if (msg.width > 0 || msg.height > 0) {
            state.sizes.push({ session: msg.session, width: msg.width, height: msg.height });
          }
        }
        this.emitAgents();
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
    emitAgents() {
      const all = window.__wide
        ? sessions.concat([{
            key: 'claude:w',
            tool: 'opencode',
            title: 'Широкая история',
            cwd: 'C:\\\\work\\\\api',
            status: 'idle',
            live: true,
            updated_at: Date.now(),
            delivery: 'api',
            repo: { name: 'api', url: 'host/o/api', branch: 'master', worktree: false, root: 'C:\\\\work\\\\api' },
          }])
        : sessions;
      this.emit({
        t: 'agents',
        agents: [{
          name: 'pc', online: true, os: 'windows', version: '24.15.0',
          limits: [], pins: [], closed: [],
          git: { sizes: state.sizes, sessions: state.sessions, queries: state.queries },
          sessions: all,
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
  // Запросы синхронизации и ответ на них: тест подставляет цифры, какие ему
  // нужны, не пересобирая весь список сессий.
  window.__syncAsks = [];
  window.__syncReply = null;
  window.__setRepo = (fields) => {
    sessions = sessions.map((s) =>
      s.key === 'claude:a' ? { ...s, repo: { ...s.repo, ...fields } } : s,
    );
    window.__socket.emitAgents();
  };
  window.fetch = (url) => {
    const href = String(url);
    if (href === '/api/me') {
      return Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: 'test' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }));
    }
    // Рисунок отдаёт /api/image: тест смотрит, что спросили и с какими параметрами.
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
  window.__slowCommit = '';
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

// Клик по слову в тексте файла или диффа: координаты берутся из диапазона.
async function clickWord(word, occurrence = 0) {
  return evaluate(`(() => {
    const body = document.getElementById('file-body');
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    let node;
    let seen = 0;
    while ((node = walker.nextNode())) {
      const at = node.data.indexOf(${JSON.stringify(word)});
      if (at < 0) continue;
      if (seen++ < ${occurrence}) continue;
      const range = document.createRange();
      range.setStart(node, at);
      range.setEnd(node, at + ${JSON.stringify(word)}.length);
      const rect = range.getBoundingClientRect();
      node.parentElement.dispatchEvent(new MouseEvent('click', {
        bubbles: true,
        ctrlKey: true,
        clientX: rect.left + 2,
        clientY: rect.top + rect.height / 2,
      }));
      return true;
    }
    return false;
  })()`);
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

// Настоящий клик мышью по строке истории: модификатор 2 — Ctrl, 8 — Shift.
// Синтетический MouseEvent не ставит фокус, а именно порядок «фокус → click»
// раньше съедал Ctrl-выбор, поэтому такая ошибка на нём и не видна.
async function mouseClickCommit(index, modifiers = 0) {
  const at = await evaluate(`(() => {
    const row = document.querySelectorAll('#git-body .git-commit')[${index}];
    const rect = row.getBoundingClientRect();
    return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
  })()`);
  const base = { x: at.x, y: at.y, button: 'left', clickCount: 1, modifiers };
  await send('Input.dispatchMouseEvent', { ...base, type: 'mousePressed', buttons: 1 });
  await send('Input.dispatchMouseEvent', { ...base, type: 'mouseReleased', buttons: 0 });
  await sleep(150);
}

const commitView = `[...document.querySelectorAll('#git-body .git-commit')].map((row) => ({
  subject: row.querySelector('.git-subject')?.textContent,
  author: row.querySelector('.git-author')?.textContent,
  when: row.querySelector('.git-when')?.textContent,
  branches: [...row.querySelectorAll('.git-branch-ref')].map((r) => r.textContent),
  tags: [...row.querySelectorAll('.git-ref')].map((r) => r.textContent),
}))`;

// Ввод в поле поиска и Enter: дебаунс не ждём, проверяем сам запрос.
const gitSearch = (text) =>
  evaluate(`(() => {
    const input = document.getElementById('git-search');
    input.value = ${JSON.stringify(text)};
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    return true;
  })()`);

const clickMenuItem = (label) =>
  evaluate(`(() => {
    const item = [...document.querySelectorAll('.git-menu .git-menu-item')]
      .find((b) => b.textContent.includes(${JSON.stringify(label)}));
    if (!item) return false;
    item.click();
    return true;
  })()`);

const lastCommits = `window.__sent.filter((m) => m.t === 'commits').slice(-1)[0] || {}`;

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
  const ready = await waitFor(`document.querySelectorAll('#sessions .session').length === 4`);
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
  check('в списке все коммиты по порядку', rows.length === 5 && rows[0].subject === 'Панель: панель Git снизу', rows);
  check(
    'у коммита автор и пометки веток',
    rows[0].author === 'Стас' &&
      JSON.stringify(rows[0].branches) === JSON.stringify(['origin & master']) &&
      JSON.stringify(rows[1].tags) === JSON.stringify(['v19.28']),
    rows[0],
  );
  // Пометки веток — как в IDEA: копия в remote и локальная ветка на одном
  // коммите сливаются в одну, удалённая без локальной зовётся своим remote.
  check(
    'ветки одного коммита — по одной пометке на ветку',
    JSON.stringify(rows[2].branches) === JSON.stringify(['origin/release/19.28']) &&
      JSON.stringify(rows[3].branches) === JSON.stringify(['sealed/outbox']) &&
      JSON.stringify(rows[4].branches) === JSON.stringify(['origin & feature/x']),
    rows.map((r) => r.branches),
  );
  check(
    'слияние пометок понимает два remote и не путает слеш в имени',
    JSON.stringify(
      await evaluate(`gitBranchLabels(['master', 'origin/master', 'github/master'])`),
    ) === JSON.stringify(['origin & master', 'github/master']) &&
      JSON.stringify(await evaluate(`gitBranchLabels(['origin/feature/x', 'feature/x'])`)) ===
        JSON.stringify(['origin & feature/x']) &&
      JSON.stringify(await evaluate(`gitBranchLabels(['task/1', 'x'])`)) ===
        JSON.stringify(['task/1', 'x']),
  );
  // Пометки стоят у правого края темы, а не вплотную к её тексту: колонка автора
  // общая для всех строк, поэтому правый край пометок совпадает у всех строк.
  const marks = await evaluate(`(() => {
    const rows = [...document.querySelectorAll('#git-body .git-commit')];
    const boxes = rows.map((row) => {
      const marks = row.querySelector('.git-refs');
      const cell = row.querySelector('.git-subject-cell').getBoundingClientRect();
      const subject = row.querySelector('.git-subject').getBoundingClientRect();
      return {
        author: row.querySelector('.git-author').textContent,
        right: marks ? Math.round(marks.getBoundingClientRect().right) : null,
        cell: Math.round(cell.right),
        gap: marks ? Math.round(marks.getBoundingClientRect().left - subject.right) : 0,
      };
    });
    return { boxes, labels: rows.map((row) => [...row.querySelectorAll('.git-branch-ref')].map((r) => r.textContent)) };
  })()`);
  check(
    'пометки веток выровнены по правому краю',
    marks.boxes.every((b) => b.right === b.cell) &&
      new Set(marks.boxes.map((b) => b.cell)).size === 1 &&
      marks.boxes[0].gap > 0,
    marks.boxes,
  );
  check(
    'автор прижат к времени даже когда колонка шире имени',
    await evaluate(`(() => {
      const rows = [...document.querySelectorAll('#git-body .git-commit')];
      return rows.every((row) => {
        const author = row.querySelector('.git-author').getBoundingClientRect();
        const when = row.querySelector('.git-when').getBoundingClientRect();
        return Math.round(when.left - author.right) <= 15;
      });
    })()`),
  );
  check(
    'время коммита: today и yesterday со временем, дальше дата',
    /^today \d{2}:\d{2}$/.test(rows[0].when) &&
      /^yesterday \d{2}:\d{2}$/.test(rows[1].when) &&
      /^\d{2}\.\d{2}\.\d{4} \d{2}:\d{2}$/.test(rows[2].when),
    rows.map((r) => r.when),
  );
  check(
    'колонки хеша в списке нет',
    await evaluate(`document.querySelector('#git-body .git-hash') === null`),
  );
  // Как в IDEA: коммит — одна строка, а тема, автор и время идут колонками.
  const line = await evaluate(`(() => {
    const row = document.querySelector('#git-body .git-commit');
    const sels = ['.git-subject-cell', '.git-author', '.git-when'];
    const boxes = sels.map((sel) => row.querySelector(sel).getBoundingClientRect());
    return {
      spread: Math.round(Math.max(...boxes.map((b) => b.top)) - Math.min(...boxes.map((b) => b.top))),
      height: Math.round(row.getBoundingClientRect().height),
      lefts: sels.map((sel) => Math.round(row.querySelector(sel).getBoundingClientRect().left)),
    };
  })()`);
  check('строка коммита занимает одну строку', line.height <= 32 && line.spread <= 4, line);
  check(
    'колонки идут как в IDEA: тема, автор, время',
    line.lefts[0] < line.lefts[1] && line.lefts[1] < line.lefts[2],
    line,
  );
  check(
    'заголовков колонок в списке нет',
    await evaluate(`document.querySelector('.git-cols') === null`),
  );

  // Граф слева от списка: у каждой строки своя дорожка, у merge — ответвление.
  const graph = await evaluate(`(() => {
    const rows = [...document.querySelectorAll('#git-body .git-commit')];
    const first = rows[0].querySelector('.git-graph svg');
    const paths = first ? [...first.querySelectorAll('path')] : [];
    return {
      rowsWithSvg: rows.filter((r) => r.querySelector('.git-graph svg')).length,
      dots: rows[0].querySelectorAll('.git-dot').length,
      curves: paths.filter((p) => (p.getAttribute('d') || '').includes('C')).length,
      graphLeft: Math.round(rows[0].querySelector('.git-graph').getBoundingClientRect().left),
      subjectLeft: Math.round(rows[0].querySelector('.git-subject-cell').getBoundingClientRect().left),
      graphWidth: first ? Math.round(first.getBoundingClientRect().width) : 0,
      graphHeight: first ? Math.round(first.getBoundingClientRect().height) : 0,
      widthVar: getComputedStyle(document.querySelector('.git-list')).getPropertyValue('--git-graph').trim(),
    };
  })()`);
  check('граф есть у каждой строки', graph.rowsWithSvg === 5 && graph.dots === 1, graph);
  check(
    'граф стоит слева от темы и тянется по высоте',
    graph.graphLeft < graph.subjectLeft &&
      graph.graphWidth > 0 &&
      graph.graphHeight > 0 &&
      graph.widthVar !== '0px',
    graph,
  );
  check('у merge-коммита в графе есть ответвление', graph.curves >= 1, graph);

  // При широко открытых подробностях автор остаётся — и по-прежнему вплотную
  // ко времени, а тема просто становится уже.
  const wide = await evaluate(`(() => {
    window.__state.width = 560;
    window.__socket.emitAgents();
    const row = document.querySelector('#git-body .git-commit');
    const subj = row.querySelector('.git-subject-cell').getBoundingClientRect();
    const author = row.querySelector('.git-author').getBoundingClientRect();
    const when = row.querySelector('.git-when').getBoundingClientRect();
    return {
      list: Math.round(document.querySelector('.git-list').getBoundingClientRect().width),
      authorHidden: getComputedStyle(row.querySelector('.git-author')).display === 'none',
      subjectWidth: Math.round(subj.width),
      authorGap: Math.round(when.left - author.right),
    };
  })()`);
  check(
    'при широких подробностях автор остаётся рядом со временем',
    !wide.authorHidden && wide.subjectWidth > 100 && wide.authorGap <= 15,
    wide,
  );
  // Возвращаем ширину по умолчанию: следующие проверки тянут разделитель от неё.
  await evaluate(`(() => { window.__state.width = 0; window.__socket.emitAgents(); return true; })()`);

  // Автор — по содержимому, вплотную ко времени; тема забирает остальное.
  const columns = await evaluate(`(() => {
    const row = document.querySelector('#git-body .git-commit');
    const subj = row.querySelector('.git-subject-cell').getBoundingClientRect();
    const author = row.querySelector('.git-author').getBoundingClientRect();
    const when = row.querySelector('.git-when').getBoundingClientRect();
    return {
      subjectGap: Math.round(author.left - subj.right),
      authorGap: Math.round(when.left - author.right),
      authorWidth: Math.round(author.width),
    };
  })()`);
  check(
    'автор вплотную ко времени, тема занимает остальное',
    columns.subjectGap <= 15 &&
      columns.authorGap <= 15 &&
      columns.authorWidth > 0 &&
      columns.authorWidth < 132,
    columns,
  );
  const head = await evaluate(`(() => ({
    branch: document.getElementById('git-branch').textContent,
    meta: document.getElementById('git-meta').textContent,
    expanded: document.getElementById('git-btn').getAttribute('aria-expanded'),
  }))()`);
  check('в шапке панели фильтр веток и число коммитов', head.branch === 'Все ветки' && head.meta === '5 коммитов · все ветки', head);
  check('кнопка в шапке отмечена нажатой', head.expanded === 'true', head);

  // Шапка — панель поиска и фильтров, как в окне Git IDEA.
  check(
    'в шапке поле поиска, `.*`, `Cc`, Branch, User, Date и действия',
    await evaluate(`['git-search','git-regex','git-case','git-branch-filter','git-user-filter','git-date-filter','git-refresh','git-cherry-pick']
      .every((id) => document.getElementById(id))`),
  );
  const toolbar = await evaluate(`(() => {
    const head = document.querySelector('.git-head');
    const box = (id) => document.getElementById(id).getBoundingClientRect();
    return {
      overflow: head.scrollWidth - head.clientWidth,
      search: box('git-search-box').width,
      height: head.getBoundingClientRect().height,
      cherry: box('git-cherry-pick').width,
      actionsRight: Math.round(box('git-close').right),
      headRight: Math.round(head.getBoundingClientRect().right),
      filters: ['git-branch-filter','git-user-filter','git-date-filter'].map((id) => Math.round(box(id).left)),
    };
  })()`);
  check(
    'панель поиска и фильтров помещается в одну строку',
    toolbar.overflow <= 1 &&
      toolbar.search >= 200 &&
      toolbar.height <= 40 &&
      toolbar.filters[0] < toolbar.filters[1] &&
      toolbar.filters[1] < toolbar.filters[2] &&
      Math.abs(toolbar.actionsRight - toolbar.headRight) <= 10,
    toolbar,
  );

  // ------------------------------------------------------ расхождение с remote
  // Цифры относятся к открытой сессии: в шапке они есть, в строках списка — нет.
  const listBefore = await evaluate(`Array.from(document.querySelectorAll('#sessions .session-row .name, #sessions .session-row .meta'))
    .map((n) => n.textContent).join('|')`);
  await evaluate(`window.__setRepo({ ahead: 2, behind: 3, dirty: true, upstream: 'origin/master', checked_at: Date.now() })`);
  await sleep(150);
  let sync = await evaluate(`({
    text: document.getElementById('sync').textContent,
    hidden: document.getElementById('sync').hidden,
    title: document.getElementById('sync').title,
  })`);
  check(
    'в шапке ленты ↑2 ↓3 и незакоммиченное',
    !sync.hidden && sync.text.includes('↑2') && sync.text.includes('↓3') && sync.text.includes('·'),
    sync,
  );
  check(
    'подсказка шапки называет upstream и время',
    sync.title.includes('origin/master') && sync.title.includes('обновлено'),
    sync,
  );
  const listAfter = await evaluate(`Array.from(document.querySelectorAll('#sessions .session-row .name, #sessions .session-row .meta'))
    .map((n) => n.textContent).join('|')`);
  check('в списке сессий ничего не изменилось', listBefore === listAfter, { listBefore, listAfter });

  // Клик по ↑ спрашивает подтверждение и говорит про незакоммиченное.
  await evaluate(`document.querySelector('.sync-ahead').click()`);
  await sleep(100);
  const pushDialog = await evaluate(`({
    open: document.getElementById('git-sync').open,
    text: document.getElementById('git-sync-text').textContent,
    hint: document.getElementById('git-sync-hint').textContent,
    label: document.getElementById('git-sync-ok').textContent,
  })`);
  check(
    'клик по ↑ спрашивает подтверждение',
    pushDialog.open &&
      pushDialog.text.includes('2 коммита') &&
      pushDialog.label === 'Push' &&
      pushDialog.hint.includes('незакоммиченные'),
    pushDialog,
  );
  await evaluate(`window.__syncReply = { ahead: 0, checked_at: Date.now() }`);
  await evaluate(`document.getElementById('git-sync-form').requestSubmit()`);
  await sleep(150);
  const pushAsk = await evaluate(`window.__syncAsks.filter((m) => m.action === 'push').slice(-1)[0] || {}`);
  check('push ушёл агенту с этой сессией', pushAsk.t === 'git_sync' && pushAsk.session === 'claude:a', pushAsk);
  sync = await evaluate(`({
    text: document.getElementById('sync').textContent,
    repo: (() => { const c = current(); return c && c.session.repo; })(),
  })`);
  check('после push ↑ пропала', !sync.text.includes('↑'), sync);
  let hintText = await evaluate(`document.getElementById('hint').textContent`);
  check('успех показан коротко: ↑2 → 0', hintText.includes('Push: ↑2 → 0'), hintText);

  // Ошибка git показывается дословно, кнопки снова активны.
  await evaluate(`window.__setRepo({ ahead: 1, behind: 0, dirty: false })`);
  await evaluate(`window.__syncReply = { ahead: 1, error: 'error: failed to push some refs\\nto origin', checked_at: Date.now() }`);
  await sleep(100);
  await evaluate(`document.querySelector('.sync-ahead').click()`);
  await sleep(80);
  await evaluate(`document.getElementById('git-sync-form').requestSubmit()`);
  await sleep(150);
  hintText = await evaluate(`document.getElementById('hint').textContent`);
  check(
    'ошибка git видна в подсказке дословно',
    hintText.includes('Push:') && hintText.includes('failed to push some refs'),
    hintText,
  );

  // Разошедшаяся ветка: ↓ открывает меню из rebase и merge.
  await evaluate(`window.__syncReply = null`);
  await evaluate(`window.__setRepo({ ahead: 2, behind: 3, dirty: false })`);
  await sleep(100);
  await evaluate(`document.getElementById('sync-behind').click()`);
  await sleep(100);
  const menu = await evaluate(`Array.from(document.querySelectorAll('.git-menu-item .git-menu-text'))
    .map((n) => n.textContent)`);
  check(
    'расхождение предлагает Pull (rebase) и Pull (merge)',
    menu.includes('Pull (rebase)') && menu.includes('Pull (merge)'),
    menu,
  );
  await evaluate(`document.querySelectorAll('.git-menu-item')[0].click()`);
  await sleep(100);
  const pullDialog = await evaluate(`({
    open: document.getElementById('git-sync').open,
    text: document.getElementById('git-sync-text').textContent,
    label: document.getElementById('git-sync-ok').textContent,
  })`);
  check(
    'Pull (rebase) подтверждается и называет upstream',
    pullDialog.open &&
      pullDialog.label === 'Pull (rebase)' &&
      pullDialog.text.includes('origin/master'),
    pullDialog,
  );
  await evaluate(`window.__syncReply = { ahead: 0, behind: 0, checked_at: Date.now() }`);
  await evaluate(`document.getElementById('git-sync-form').requestSubmit()`);
  await sleep(150);
  const pullAsk = await evaluate(`window.__syncAsks.filter((m) => m.action === 'pull_rebase').slice(-1)[0] || {}`);
  check('rebase ушёл агенту', pullAsk.action === 'pull_rebase' && pullAsk.session === 'claude:a', pullAsk);

  // Те же цифры включают кнопки панели: свои коммиты отправляются, отставания нет.
  await evaluate(`window.__syncReply = null`);
  await evaluate(`window.__setRepo({ ahead: 2, behind: 0, dirty: true, upstream: 'origin/master' })`);
  await sleep(100);
  const buttons = await evaluate(`({
    fetch: document.getElementById('git-fetch').disabled,
    pull: document.getElementById('git-pull').disabled,
    push: document.getElementById('git-push').disabled,
    pullTitle: document.getElementById('git-pull').title,
  })`);
  check(
    'панель: Push доступен, Pull — нет',
    !buttons.fetch && buttons.pull && !buttons.push && buttons.pullTitle.includes('подтягивать'),
    buttons,
  );

  // Узкая шапка: сначала пропадает ·, потом вторая стрелка.
  await evaluate(`window.__setRepo({ ahead: 2, behind: 3, dirty: true })`);
  await send('Emulation.setDeviceMetricsOverride', { width: 600, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(120);
  let narrow = await evaluate(`({
    dirty: getComputedStyle(document.querySelector('.sync-dirty')).display,
    behind: getComputedStyle(document.querySelector('.sync-behind')).display,
    ahead: getComputedStyle(document.querySelector('.sync-ahead')).display,
  })`);
  check(
    'узко: сначала прячется незакоммиченное',
    narrow.dirty === 'none' && narrow.behind !== 'none' && narrow.ahead !== 'none',
    narrow,
  );
  await send('Emulation.setDeviceMetricsOverride', { width: 460, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(120);
  narrow = await evaluate(`({
    behind: getComputedStyle(document.querySelector('.sync-behind')).display,
    ahead: getComputedStyle(document.querySelector('.sync-ahead')).display,
    fit: (() => {
      const box = document.getElementById('sync').getBoundingClientRect();
      return { right: Math.round(box.right), width: innerWidth };
    })(),
    branch: document.getElementById('subtitle').getBoundingClientRect().width,
  })`);
  check(
    'уже: остаётся одна стрелка и ветка влезает',
    narrow.behind === 'none' && narrow.ahead !== 'none' && narrow.fit.right <= narrow.fit.width && narrow.branch > 0,
    narrow,
  );
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(150);

  // Поиск по тексту: Enter отправляет фильтр агенту и сужает историю.
  await gitSearch('Агент');
  await sleep(200);
  let filterAsk = await evaluate(lastCommits);
  let filterRows = await evaluate(commitView);
  check(
    'поиск ушёл агенту и сузил историю',
    filterAsk.query === 'Агент' && filterRows.length === 1 && filterRows[0].subject === 'Агент: история коммитов',
    { asked: filterAsk, filtered: filterRows },
  );

  // `.*` включает регулярное выражение, `Cc` — регистрозависимость.
  await evaluate(`document.getElementById('git-regex').click()`);
  await sleep(200);
  check('`.*` включает регулярное выражение', (await evaluate(lastCommits)).regex === true);
  await gitSearch('Агент|Ветка');
  await sleep(200);
  filterRows = await evaluate(commitView);
  check('регулярка ищет по двум совпадениям', filterRows.length === 2, filterRows);
  await evaluate(`document.getElementById('git-regex').click()`);
  await evaluate(`document.getElementById('git-case').click()`);
  await gitSearch('агент');
  await sleep(200);
  filterAsk = await evaluate(lastCommits);
  filterRows = await evaluate(commitView);
  check(
    '`Cc` ищет с учётом регистра',
    filterAsk.case_sensitive === true && filterRows.length === 0,
    { asked: filterAsk, filtered: filterRows },
  );
  await evaluate(`document.getElementById('git-case').click()`);

  // Лупа запускает поиск; найденное в теме подсвечено, а пустая выдача не
  // выдаёт себя за пустой репозиторий.
  await evaluate(`(() => { document.getElementById('git-search').value = 'Ветка'; return true; })()`);
  await evaluate(`document.getElementById('git-search-go').click()`);
  await sleep(250);
  filterAsk = await evaluate(lastCommits);
  filterRows = await evaluate(commitView);
  check(
    'лупа запускает поиск и подсвечивает найденное',
    filterAsk.query === 'Ветка' &&
      filterRows.length === 1 &&
      (await evaluate(`document.querySelector('#git-body .git-mark')?.textContent`)) === 'Ветка',
    { asked: filterAsk, filtered: filterRows, marks: await evaluate(`document.querySelectorAll('#git-body .git-mark').length`) },
  );
  // Совпадение только в теле — под темой видна строка, в которой оно есть.
  await gitSearch('данные о процессах');
  await sleep(250);
  filterRows = await evaluate(commitView);
  const snippet = await evaluate(`document.querySelector('#git-body .git-match')?.textContent || ''`);
  check(
    'поиск по телу показывает строку совпадения',
    filterRows.length === 1 &&
      filterRows[0].subject === 'Агент: история коммитов' &&
      snippet.includes('данные о процессах') &&
      (await evaluate(`document.querySelector('#git-body .git-match .git-mark')?.textContent || ''`)) ===
        'данные о процессах',
    { filtered: filterRows, snippet },
  );
  await gitSearch('zzzzzz');
  await sleep(250);
  check(
    'пустая выдача объясняет, что ничего не найдено',
    (await evaluate(`document.querySelector('#git-body .git-note')?.textContent.includes('Ничего не найдено') === true`)) &&
      (await evaluate(`!!document.querySelector('.git-note-reset')`)),
  );
  await evaluate(`document.querySelector('.git-note-reset').click()`);
  await sleep(250);
  check(
    'сброс фильтров из пустой выдачи вернул историю',
    (await evaluate(commitView)).length === 5 &&
      (await evaluate(`document.getElementById('git-search').value`)) === '',
  );

  // Недавние запросы живут в памяти агента и открываются стрелкой.
  await sleep(100);
  check(
    'недавний запрос сохранён у агента',
    await evaluate(`window.__state.queries.includes('Агент')`),
    await evaluate(`window.__state.queries`),
  );
  await evaluate(`document.getElementById('git-search-recent').click()`);
  check(
    'стрелка открывает недавние запросы',
    await evaluate(`[...document.querySelectorAll('.git-menu .git-menu-item')].some((b) => b.textContent.includes('Агент'))`),
  );
  await evaluate(`document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }))`);
  await gitSearch('');
  await sleep(200);
  check('сброс поиска вернул всю историю', (await evaluate(commitView)).length === 5);

  // Branch — выпадающий фильтр по веткам из агента.
  await evaluate(`document.getElementById('git-branch-filter').click()`);
  await sleep(200);
  check(
    'фильтр веток показывает ветки из агента',
    await evaluate(`[...document.querySelectorAll('.git-menu .git-menu-item')].some((b) => b.textContent.includes('feature/x'))`),
  );
  await clickMenuItem('feature/x');
  await sleep(200);
  filterAsk = await evaluate(lastCommits);
  filterRows = await evaluate(commitView);
  check(
    'фильтр по ветке ушёл агенту',
    filterAsk.branch === 'feature/x' && filterRows.length === 1 && filterRows[0].subject === 'Корень истории',
    { asked: filterAsk, filtered: filterRows },
  );
  check(
    'в шапке видно выбранную ветку',
    (await evaluate(`document.getElementById('git-branch').textContent`)) === 'feature/x',
  );
  await evaluate(`document.getElementById('git-branch-filter').click()`);
  await clickMenuItem('Все ветки');
  await sleep(200);

  // Высокий список в выпадающем меню листают на месте: прокрутка внутри меню
  // его не закрывает, а прокрутка панели под ним — закрывает, как прежде.
  await evaluate(`window.__setBranches(Array.from({ length: 30 }, (_, i) => ({
    name: 'ветка-' + String(i + 1).padStart(2, '0'),
    hash: ${JSON.stringify(COMMITS[0].hash)},
    current: i === 0,
    remote: false,
  })))`);
  await evaluate(`document.getElementById('git-branch-filter').click()`);
  await sleep(200);
  const scrolledMenu = await evaluate(`(() => {
    const box = document.querySelector('.git-menu');
    const over = box.scrollHeight > box.clientHeight;
    box.scrollTop = 60;
    return over && box.scrollTop > 0;
  })()`);
  await sleep(100);
  check(
    'прокрутка высокого списка веток не закрывает меню',
    scrolledMenu &&
      (await evaluate(`(() => {
        const box = document.querySelector('.git-menu');
        return box && !box.hidden && box.scrollTop > 0;
      })()`)),
  );
  await evaluate(`document.getElementById('git-body').dispatchEvent(new Event('scroll'))`);
  check(
    'прокрутка панели под меню по-прежнему закрывает его',
    await evaluate(`document.querySelector('.git-menu').hidden`),
  );
  await evaluate(`window.__setBranches([
    { name: 'master', hash: ${JSON.stringify(COMMITS[0].hash)}, current: true, remote: false },
    { name: 'feature/x', hash: ${JSON.stringify(COMMITS[4].hash)}, current: false, remote: false },
    { name: 'origin/master', hash: ${JSON.stringify(COMMITS[0].hash)}, current: false, remote: true },
  ])`);

  // User — фильтр по автору из загруженной истории.
  await evaluate(`document.getElementById('git-user-filter').click()`);
  await sleep(100);
  await clickMenuItem('Ann');
  await sleep(200);
  filterAsk = await evaluate(lastCommits);
  filterRows = await evaluate(commitView);
  check(
    'фильтр по автору ушёл агенту',
    filterAsk.user === 'Ann' && filterRows.length === 2 && filterRows.every((r) => r.author === 'Ann'),
    { asked: filterAsk, filtered: filterRows },
  );
  await evaluate(`document.getElementById('git-user-filter').click()`);
  await clickMenuItem('Все пользователи');
  await sleep(200);

  // Date — 24 часа, 7 дней и свой период в модалке.
  await evaluate(`document.getElementById('git-date-filter').click()`);
  await clickMenuItem('Последние 24 часа');
  await sleep(200);
  filterAsk = await evaluate(lastCommits);
  check('пресет 24 часа уходит агенту', filterAsk.since > 0 && !filterAsk.until, filterAsk);
  await evaluate(`document.getElementById('git-date-filter').click()`);
  await clickMenuItem('Последние 7 дней');
  await sleep(200);
  filterRows = await evaluate(commitView);
  check('пресет 7 дней оставляет сегодня и вчера', filterRows.length === 2, filterRows);
  await evaluate(`document.getElementById('git-date-filter').click()`);
  await clickMenuItem('Свой период…');
  await sleep(100);
  const dateDialog = await evaluate(`document.getElementById('git-date-dialog').open`);
  await evaluate(`(() => {
    const pad = (n) => String(n).padStart(2, '0');
    const fmt = (d) => d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate()) +
      'T' + pad(d.getHours()) + ':' + pad(d.getMinutes());
    document.getElementById('git-date-from').value = fmt(new Date(Date.now() - 3 * 86400000));
    document.getElementById('git-date-to').value = fmt(new Date());
    document.getElementById('git-date-form').requestSubmit();
    return true;
  })()`);
  await sleep(200);
  filterAsk = await evaluate(lastCommits);
  check('свой период вводится в модалке', dateDialog && filterAsk.since > 0 && filterAsk.until > 0, { dateDialog, asked: filterAsk });
  await evaluate(`document.getElementById('git-date-filter').click()`);
  await clickMenuItem('Все время');
  await sleep(200);
  check('сброс даты вернул всю историю', (await evaluate(commitView)).length === 5);

  // Кнопка обновления перечитывает историю с теми же фильтрами.
  const askedBefore = await evaluate(`window.__sent.filter((m) => m.t === 'commits').length`);
  await evaluate(`document.getElementById('git-refresh').click()`);
  await sleep(150);
  const askedAfter = await evaluate(`window.__sent.filter((m) => m.t === 'commits').length`);
  check('кнопка обновления перечитывает историю', askedAfter === askedBefore + 1, { askedBefore, askedAfter });

  // Cherry-pick: подтверждение, запрос агенту и сообщение о результате.
  const cherryHash = await evaluate(`(() => {
    const row = document.querySelectorAll('#git-body .git-commit')[1];
    row.click();
    return row.dataset.hash;
  })()`);
  await sleep(200);
  await evaluate(`document.getElementById('git-cherry-pick').click()`);
  await sleep(100);
  check('черри-пик спрашивает подтверждение', await evaluate(`document.getElementById('git-cherry').open`));
  await evaluate(`document.getElementById('git-cherry-form').requestSubmit()`);
  await sleep(200);
  const cherry = await evaluate(`window.__sent.filter((m) => m.t === 'cherry_pick').slice(-1)[0] || {}`);
  check('черри-пик ушёл агенту с выбранным хешем', cherry.hash === cherryHash, { cherry, cherryHash });
  check(
    'успешный черри-пик сообщает результат',
    await evaluate(`document.getElementById('hint').textContent.includes('перенесён')`),
  );
  await evaluate(`window.__cherryError = 'конфликт при переносе коммита: изменения отменены'`);
  await evaluate(`document.querySelectorAll('#git-body .git-commit')[1].click()`);
  await sleep(150);
  await evaluate(`document.getElementById('git-cherry-pick').click()`);
  await evaluate(`document.getElementById('git-cherry-form').requestSubmit()`);
  await sleep(200);
  check(
    'конфликт черри-пика показывается ошибкой',
    await evaluate(`document.getElementById('hint').textContent.includes('конфликт')`),
  );
  await evaluate(`window.__cherryError = ''`);
  // Возвращаем выбор на HEAD: дальнейшие проверки смотрят его подробности.
  await evaluate(`document.querySelector('#git-body .git-commit').click()`);
  await sleep(200);

  // Подробности выбранного коммита — справа от истории, как в IDEA. При
  // открытии панели выбран HEAD, поэтому его данные уже пришли.
  const detail = await evaluate(`(() => {
    const box = document.getElementById('git-detail');
    const rect = box.getBoundingClientRect();
    // Цвета переменных темы: имя файла красится ими, а не буквой статуса.
    const varColor = (name) => {
      const s = document.createElement('span');
      s.style.color = 'var(' + name + ')';
      box.append(s);
      const color = getComputedStyle(s).color;
      s.remove();
      return color;
    };
    return {
      hidden: box.hidden,
      headerHidden: getComputedStyle(box.querySelector('.git-detail-head')).display === 'none',
      hasTitle: Boolean(document.getElementById('git-detail-title')),
      colors: { new: varColor('--idle'), modified: varColor('--accent'), deleted: varColor('--muted') },
      subject: box.querySelector('.git-detail-subject')?.textContent,
      rows: [...box.querySelectorAll('.git-detail-row')].map((r) => ({
        label: r.querySelector('dt')?.textContent,
        value: r.querySelector('dd')?.textContent,
      })),
      body: box.querySelector('.git-detail-message')?.textContent,
      signature: (() => {
        const line = box.querySelector('.git-signature');
        if (!line) return null;
        return {
          cls: line.className,
          text: line.innerText,
          title: line.title,
          signer: line.querySelector('.git-signature-signer')?.textContent,
          hasKey: Boolean(line.querySelector('.git-signature-key')),
        };
      })(),
      branches: (() => {
        const line = box.querySelector('.git-branches');
        if (!line) return null;
        const names = [...line.querySelectorAll('.git-branch-name')];
        const style = names.length ? getComputedStyle(names[0]) : null;
        return {
          label: line.querySelector('.git-branches-label')?.textContent,
          chips: names.map((chip) => ({
            name: chip.textContent,
            current: chip.classList.contains('current'),
          })),
          // Ветки — не овальные метки: ни фона, ни скругления, ни отступов.
          plain: style
            ? { background: style.backgroundColor, radius: style.borderTopLeftRadius, pad: style.paddingLeft }
            : null,
        };
      })(),
      tags: (() => {
        const line = box.querySelector('.git-tags');
        if (!line) return null;
        return {
          label: line.querySelector('.git-tags-label')?.textContent,
          chips: [...line.querySelectorAll('.git-tag')].map((chip) => chip.textContent),
        };
      })(),
      // Ветки начинаются там же, где значения «Автор/Дата/Хеш».
      branchAlign: (() => {
        const list = box.querySelector('.git-branches-list');
        const value = box.querySelector('.git-detail-value');
        if (!list || !value) return null;
        return {
          branch: Math.round(list.getBoundingClientRect().left),
          value: Math.round(value.getBoundingClientRect().left),
        };
      })(),
      head: (box.querySelector('.git-files-head')?.textContent || '').replace(/\\s+/g, ' ').trim(),
      statusMarks: box.querySelectorAll('.git-file-status').length,
      files: [...box.querySelectorAll('.git-file')].map((r) => {
        const name = r.querySelector('.git-file-name');
        return {
          name: name?.textContent,
          tone: name ? [...name.classList].find((c) => c.startsWith('tone-')) || '' : '',
          color: name ? getComputedStyle(name).color : '',
          icon: r.querySelector('.git-type-icon')?.dataset.type || '',
          orig: r.querySelector('.git-file-orig')?.textContent || '',
          depth: r.style.getPropertyValue('--depth'),
          stat: r.querySelector('.git-file-stat')?.textContent,
          bin: r.querySelector('.git-file-bin')?.textContent,
        };
      }),
      dirs: [...box.querySelectorAll('.git-dir-name')].map((n) => n.textContent),
      left: Math.round(rect.left),
      listRight: Math.round(document.querySelector('.git-list').getBoundingClientRect().right),
    };
  })()`);
  check(
    'подробности коммита показаны справа от истории',
    !detail.hidden && detail.left >= detail.listRight - 1,
    detail,
  );
  check(
    'шапки с хешем в подробностях нет',
    detail.headerHidden && !detail.hasTitle,
    { headerHidden: detail.headerHidden, hasTitle: detail.hasTitle },
  );
  check(
    'в подробностях тема, автор с почтой, дата и полный хеш',
    detail.subject === 'Панель: панель Git снизу' &&
      detail.rows.some((r) => r.label === 'Автор' && r.value.includes('stas@example.ru')) &&
      detail.rows.some((r) => r.label === 'Дата' && /^\d{2}\.\d{2}\.\d{4} \d{2}:\d{2}$/.test(r.value)) &&
      detail.rows.some((r) => r.label === 'Хеш' && r.value === COMMITS[0].hash),
    detail.rows,
  );
  check(
    'в подробностях сообщение целиком',
    (detail.body || '').includes('Вторая строка сообщения.'),
    detail.body,
  );
  check(
    'подпись коммита: проверена и подписант, без отпечатка в строке',
    detail.signature !== null &&
      detail.signature.cls.includes('ok') &&
      detail.signature.text.includes('Подпись проверена') &&
      detail.signature.signer === 'agarkov.s2@rwb.ru' &&
      detail.signature.hasKey === false &&
      detail.signature.title.includes('Good'),
    detail.signature,
  );
  check(
    'в подробностях ветки, в которых есть коммит',
    detail.branches !== null &&
      detail.branches.label === 'Ветки' &&
      JSON.stringify(detail.branches.chips) ===
        JSON.stringify([
          { name: 'master', current: true },
          { name: 'origin/master', current: false },
          { name: 'release/19.28', current: false },
        ]),
    detail.branches,
  );
  check(
    'ветки — простые имена, а не овальные метки',
    detail.branches !== null &&
      detail.branches.plain.background === 'rgba(0, 0, 0, 0)' &&
      detail.branches.plain.radius === '0px' &&
      detail.branches.plain.pad === '0px',
    detail.branches,
  );
  check(
    'ветки начинаются там же, где значения автора и даты',
    detail.branchAlign !== null &&
      Math.abs(detail.branchAlign.branch - detail.branchAlign.value) <= 1,
    detail.branchAlign,
  );
  check('у коммита без тегов блока тегов нет', detail.tags === null, detail.tags);
  const byName = Object.fromEntries(detail.files.map((f) => [f.name, f]));
  check(
    'файлы коммита: имя, статистика и рисунок вместо двоичного',
    detail.files.length === 4 &&
      detail.files.every((f) => f.name) &&
      byName['app.git.js'].stat === '+120−3' &&
      byName['logo.png'].bin === 'рисунок' &&
      byName['name.rs'].orig === 'old-name.rs',
    detail.files,
  );
  check(
    'цвет имени вместо буквы статуса: новый зелёный, изменённый синий',
    detail.statusMarks === 0 &&
      byName['git.md'].tone === 'tone-new' &&
      byName['git.md'].color === detail.colors.new &&
      byName['app.git.js'].tone === 'tone-modified' &&
      byName['app.git.js'].color === detail.colors.modified &&
      byName['name.rs'].tone === 'tone-modified',
    { files: detail.files, colors: detail.colors, marks: detail.statusMarks },
  );
  // Значки типов — как в IDEA: своя рисованная плашка на тип, без запросов к
  // оболочке машины.
  check(
    'значки типов как в IDEA: js, md, картинка и папка',
    byName['app.git.js'].icon === 'js' &&
      byName['git.md'].icon === 'md' &&
      byName['logo.png'].icon === 'image' &&
      (await evaluate(`document.querySelector('#git-detail .git-dir-row .git-type-icon')?.dataset.type`)) === 'dir',
    detail.files.map((f) => [f.name, f.icon]),
  );
  check(
    'значки не запрашиваются у оболочки',
    (await evaluate(`window.__sent.filter((m) => m.t === 'file_icons').length`)) === 0,
  );

  // Выделение файла: светло-сиреневая строка на всю ширину дерева, как в IDEA.
  const picked = await evaluate(`(() => {
    const box = document.getElementById('git-detail');
    const target = [...box.querySelectorAll('.git-file')].find(
      (r) => r.querySelector('.git-file-name')?.textContent === 'app.git.js',
    );
    target.click();
    const tree = box.querySelector('.git-tree').getBoundingClientRect();
    const row = target.getBoundingClientRect();
    const probe = document.createElement('span');
    probe.style.color = 'var(--select)';
    box.append(probe);
    const expected = getComputedStyle(probe).color;
    probe.remove();
    return {
      selected: box.querySelectorAll('.git-file.selected').length,
      background: getComputedStyle(target).backgroundColor,
      expected,
      rowWidth: Math.round(row.width),
      treeWidth: Math.round(tree.width),
    };
  })()`);
  check(
    'выделенный файл — сиреневая строка на всю ширину дерева',
    picked.selected === 1 &&
      picked.background === picked.expected &&
      Math.abs(picked.rowWidth - picked.treeWidth) <= 1,
    picked,
  );
  // Вертикаль: плашка, имя и статистика стоят по центру строки, без перекоса.
  const aligned = await evaluate(`(() => {
    const row = document.querySelector('#git-detail .git-file');
    const mid = (sel) => {
      const b = row.querySelector(sel).getBoundingClientRect();
      return (b.top + b.bottom) / 2;
    };
    const rowBox = row.getBoundingClientRect();
    const rowMid = (rowBox.top + rowBox.bottom) / 2;
    const statBox = row.querySelector('.git-file-stat').getBoundingClientRect();
    return {
      row: Math.round(rowMid * 10) / 10,
      icon: Math.round(mid('.git-type-icon') * 10) / 10,
      name: Math.round(mid('.git-file-name') * 10) / 10,
      stat: Math.round(mid('.git-file-stat') * 10) / 10,
      gapRight: Math.round(rowBox.right - statBox.right),
    };
  })()`);
  check(
    'значок, имя и статистика выровнены по центру строки',
    Math.abs(aligned.icon - aligned.row) <= 1 &&
      Math.abs(aligned.name - aligned.row) <= 1 &&
      Math.abs(aligned.stat - aligned.row) <= 1,
    aligned,
  );
  check(
    'справа у статистики есть отступ от края выделения',
    aligned.gapRight >= 6 && aligned.gapRight <= 14,
    aligned,
  );

  // Клик по файлу открывает вкладку с его патчем: номера строк, добавления,
  // удаления и переключатель unified / side-by-side в полосе вкладок.
  check(
    'клик по файлу открыл вкладку диффа',
    await waitFor(`!!document.querySelector('#file-tabs .file-tab')`),
  );
  const diff = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    return {
      tabs: [...document.querySelectorAll('#file-tabs .file-tab')].map((t) => t.textContent.trim()),
      metaHidden: document.getElementById('file-meta').hidden,
      meta: document.getElementById('file-meta').textContent,
      hunk: body.querySelectorAll('.diff-hunk').length,
      added: body.querySelectorAll('.diff-add').length,
      removed: body.querySelectorAll('.diff-del').length,
      numbers: [...body.querySelectorAll('.code-line .code-num')].map((n) => n.textContent),
      diffLines: [...body.querySelectorAll('.code-line')].map((l) => l.dataset.line || ''),
      modes: [...document.querySelectorAll('#file-modes .file-mode-btn')].map(
        (b) => b.textContent + ':' + (b.classList.contains('on') ? 'on' : ''),
      ),
      modesInHead: document.querySelector('#file-head')?.contains(document.getElementById('file-modes')),
    };
  })()`);
  check(
    'сессия стала первой вкладкой, дифф — второй',
    diff.tabs.length === 2 && diff.tabs[0] === 'Сессия' && diff.tabs[1] === 'app.git.js · HEAD',
    diff.tabs,
  );
  check(
    'вкладка диффа HEAD подписана HEAD',
    /^app\.git\.js · HEAD$/.test(diff.tabs[1]),
    diff.tabs,
  );
  check('строки с именем и хешем над патчем нет', diff.metaHidden && diff.meta === '', diff);
  check(
    'вкладка диффа: номера строк, добавление и удаление',
    diff.hunk === 1 && diff.added === 1 && diff.removed === 2 && diff.numbers.includes('2'),
    diff,
  );
  check(
    'у строк диффа есть номер в новом файле — по нему ищется определение',
    diff.diffLines.includes('2'),
    diff.diffLines,
  );
  check(
    'переключатель вида стоит в правой части полосы вкладок',
    diff.modesInHead && diff.modes.join(',') === 'Unified:on,Side-by-side:',
    diff.modes,
  );

  // Пустая колонка в добавленной или удалённой строке не должна быть уже
  // колонки с числом: иначе номера соседних строк стоят не друг под другом.
  const diffCols = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    const rows = [...body.querySelectorAll('.code-line.diff-ctx, .code-line.diff-add, .code-line.diff-del')];
    return rows.map((line) => [...line.querySelectorAll('.diff-nums .code-num')].map((n) => {
      const r = n.getBoundingClientRect();
      return [Math.round(r.left), Math.round(r.width)];
    }));
  })()`);
  check(
    'колонки номеров в диффе одной ширины на всех строках',
    diffCols.length >= 4 &&
      diffCols.every(
        (cols) =>
          cols.length === 2 &&
          cols[0][0] === diffCols[0][0][0] &&
          cols[0][1] === diffCols[0][0][1] &&
          cols[1][0] === diffCols[0][1][0] &&
          cols[1][1] === diffCols[0][1][1],
      ),
    diffCols,
  );

  // Горизонтальная прокрутка: номера старого и нового файла липнут к левому
  // краю парой — второй не наезжает на первый.
  const sticky = await evaluate(`(() => {
    const box = document.getElementById('file-body');
    const code = box.querySelector('.diff-code');
    code.scrollLeft = 120;
    const line = box.querySelector('.code-line.diff-add');
    const nums = [...line.querySelectorAll('.code-num')].map((n) =>
      Math.round(n.getBoundingClientRect().left),
    );
    const left = Math.round(code.getBoundingClientRect().left);
    const scrolled = code.scrollLeft;
    code.scrollLeft = 0;
    return { nums, left, scrolled };
  })()`);
  check(
    'у прокрученного диффа номера липнут парой, а не друг на друге',
    sticky.scrolled > 0 && sticky.nums[0] === sticky.left && sticky.nums[1] > sticky.nums[0] + 10,
    sticky,
  );

  await evaluate(`document.querySelectorAll('#file-modes .file-mode-btn')[1].click()`);
  await sleep(150);
  const splitView = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    return {
      pairs: body.querySelectorAll('.diff-pair').length,
      sides: body.querySelectorAll('.diff-side').length,
      lines: [...body.querySelectorAll('.diff-side')].map((s) => s.dataset.line || ''),
      nums: [...body.querySelectorAll('.diff-pair')].map((p) =>
        [...p.querySelectorAll('.diff-side')].map((s) => s.querySelector('.code-num').textContent),
      ),
      split: body.querySelector('.diff-code')?.classList.contains('diff-split'),
      modes: [...document.querySelectorAll('#file-modes .file-mode-btn')].map(
        (b) => b.textContent + ':' + (b.classList.contains('on') ? 'on' : ''),
      ),
    };
  })()`);
  check(
    'side-by-side: две колонки с парами строк',
    splitView.pairs >= 1 && splitView.sides >= 2 && splitView.split,
    splitView,
  );
  check(
    'у колонок side-by-side тоже есть номер строки',
    splitView.lines.some((line) => line !== ''),
    splitView.lines,
  );
  check(
    'side-by-side: справа у неизменённой строки номер нового файла',
    JSON.stringify(splitView.nums[splitView.nums.length - 1]) === JSON.stringify(['4', '3']),
    splitView.nums,
  );
  check(
    'переключатель отметил side-by-side',
    JSON.stringify(splitView.modes) === JSON.stringify(['Unified:', 'Side-by-side:on']),
    splitView.modes,
  );
  const splitCols = await evaluate(`(() => {
    const widths = [...document.querySelectorAll('#file-body .diff-side .code-num')].map((n) =>
      Math.round(n.getBoundingClientRect().width),
    );
    return [...new Set(widths)];
  })()`);
  check(
    'в side-by-side колонка номера одной ширины у всех строк',
    splitCols.length === 1,
    splitCols,
  );

  // Вкладка сессии возвращает к переписке, вкладка диффа остаётся на месте.
  await evaluate(`document.querySelector('#file-tabs .file-tab-session').click()`);
  await sleep(120);
  const backToChat = await evaluate(`(() => ({
    hidden: document.getElementById('file-view').hidden,
    head: document.getElementById('file-head').hidden,
    tabs: [...document.querySelectorAll('#file-tabs .file-tab')].map((t) => t.textContent.trim()),
    active: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
    feed: getComputedStyle(document.getElementById('feed')).display !== 'none',
    composer: document.getElementById('composer')?.hidden,
  }))()`);
  check(
    'вкладка сессии вернула к ленте и оставила вкладку диффа',
    backToChat.hidden && !backToChat.head && backToChat.feed && backToChat.tabs.length === 2
      && backToChat.active === 'Сессия' && backToChat.composer === false,
    backToChat,
  );
  await evaluate(`(() => {
    const tab = [...document.querySelectorAll('#file-tabs .file-tab')]
      .find((t) => t.textContent.includes(' · '));
    tab.click();
    return true;
  })()`);
  await sleep(120);

  // Клик по имени в диффе ищет объявление в версии коммита и открывает файл
  // той версии, а не рабочую копию.
  await clickWord('line1');
  await sleep(250);
  const snapshot = await evaluate(`(() => {
    const asked = window.__sent.filter((m) => m.t === 'definition').map((m) => [m.name, m.line, m.commit]);
    const tab = document.querySelector('#file-tabs .file-tab.active');
    return {
      asked,
      tab: tab?.textContent.trim(),
      tabs: [...document.querySelectorAll('#file-tabs .file-tab')].map((t) => t.textContent.trim()),
      ids: [...document.querySelectorAll('#file-tabs .file-tab')].map((t) => t.dataset.id),
      text: document.getElementById('file-body')?.innerText || '',
      marks: [...document.querySelectorAll('#file-body [data-line]')].map(
        (node) => node.className + '|' + node.dataset.line,
      ),
      flash: document.querySelectorAll('#file-body .goto-flash').length,
    };
  })()`);
  check(
    'клик в диффе спросил определение в версии коммита',
    JSON.stringify(snapshot.asked[0]) === JSON.stringify(['line1', 1, H0]),
    snapshot.asked,
  );
  check(
    'строка из патча: вкладка осталась диффом',
    snapshot.tab === 'app.git.js · HEAD' &&
      snapshot.text.includes('old line') &&
      (await evaluate(`!!document.querySelector('#file-body [data-line="1"].goto-flash')`)),
    snapshot,
  );
  await clickWord('line3');
  await sleep(300);
  const loaded = await evaluate(`(() => {
    const tab = document.querySelector('#file-tabs .file-tab.active');
    const lines = [...document.querySelectorAll('#file-body .code-line')];
    const flash = document.querySelector('#file-body .code-line.goto-flash');
    return {
      tab: tab?.textContent.trim(),
      id: tab?.dataset.id,
      hunk: document.querySelectorAll('#file-body .diff-hunk').length,
      text: document.getElementById('file-body')?.innerText || '',
      line: flash ? lines.indexOf(flash) + 1 : 0,
      tabs: [...document.querySelectorAll('#file-tabs .file-tab')].length,
    };
  })()`);
  check(
    'строки нет в патче — в той же вкладке подгрузился полный файл',
    loaded.tab === 'app.git.js · HEAD' &&
      loaded.hunk === 0 &&
      loaded.text.includes('fn line6') &&
      loaded.line === 6 &&
      loaded.tabs === 2,
    loaded,
  );
  check(
    'патч и файл одного коммита — одна вкладка',
    loaded.tabs === 2 && loaded.tab === 'app.git.js · HEAD',
    loaded,
  );
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);
  check(
    'закрытие вкладки возвращает к панели Git',
    await evaluate(`document.getElementById('file-view').hidden &&
      document.getElementById('file-head').hidden`),
  );
  const moved = await evaluate(`(() => {
    const box = document.getElementById('git-detail');
    const row = [...box.querySelectorAll('.git-file')].find(
      (r) => r.querySelector('.git-file-name')?.textContent === 'git.md',
    );
    row.click();
    return [...box.querySelectorAll('.git-file.selected')].map(
      (r) => r.querySelector('.git-file-name')?.textContent,
    );
  })()`);
  check('выделение переходит на другой файл', JSON.stringify(moved) === JSON.stringify(['git.md']), moved);

  // Картинка из коммита: патча у неё нет, поэтому вкладка показывает версию до
  // правки и после — двумя кадрами рядом, и каждый открывается с увеличением.
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#git-detail .git-file')]
      .find((r) => r.querySelector('.git-file-name')?.textContent === 'logo.png');
    row.click();
    return true;
  })()`);
  check(
    'рисунок из коммита открылся картинкой',
    await waitFor(`document.querySelectorAll('#file-body .file-image-img').length === 2`),
  );
  const gitImage = await evaluate(`(() => ({
    tab: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim(),
    labels: [...document.querySelectorAll('#file-body .file-image-label')].map((l) => l.textContent),
    asked: window.__images.filter((q) => q.path === 'logo.png').slice(-2),
    diff: window.__sent.some((m) => m.t === 'commit_diff' && m.path === 'logo.png'),
    modes: document.querySelectorAll('#file-modes button').length,
  }))()`);
  check(
    'у рисунка было и стало рядом, а патч не читался',
    gitImage.tab === 'logo.png · HEAD' &&
      !gitImage.diff &&
      JSON.stringify(gitImage.labels) === JSON.stringify(['Было', 'Стало']) &&
      gitImage.modes === 0,
    gitImage,
  );
  check(
    'кадры спрошены из дерева коммита и его родителя',
    gitImage.asked.length === 2 &&
      gitImage.asked.some((q) => q.rev === H0 && q.path === 'logo.png') &&
      gitImage.asked.some((q) => q.rev === H0 + '^' && q.path === 'logo.png'),
    gitImage.asked,
  );
  await evaluate(`document.querySelectorAll('#file-body .file-image-img')[1].click()`);
  check(
    'щелчок по кадру открывает просмотр с увеличением',
    await evaluate(`document.getElementById('shot').open === true`),
  );
  await evaluate(`document.getElementById('shot').close()`);
  await sleep(100);
  check(
    'в столбце изменений у картинки сказано «рисунок»',
    (await evaluate(`[...document.querySelectorAll('#git-detail .git-file')]
      .find((r) => r.querySelector('.git-file-name')?.textContent === 'logo.png')
      ?.querySelector('.git-file-stat')?.textContent.trim()`)) === 'рисунок',
  );
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(150);
  check(
    'в шапке файлов число и общий итог изменений',
    detail.head.includes('4 файла') && detail.head.includes('+161') && detail.head.includes('−4'),
    detail.head,
  );

  // Файлы — деревом каталогов: папки идут раньше файлов, вложенность видна
  // отступом, папка сворачивается, а цепочка каталогов без своих файлов
  // схлопывается в одну строку, как Compact Middle Packages в IDEA.
  check(
    'файлы показаны деревом, цепочка каталогов схлопнута',
    JSON.stringify(detail.dirs) === JSON.stringify(['crates/server/static', 'docs']),
    detail.dirs,
  );
  const nested = Object.fromEntries(detail.files.map((f) => [f.name, f.depth]));
  check(
    'вложенность файлов видна отступом',
    nested['app.git.js'] === '1' && nested['git.md'] === '1' && nested['logo.png'] === '0',
    nested,
  );
  const folded = await evaluate(`(() => {
    const box = document.getElementById('git-detail');
    box.querySelector('.git-dir-twist').click();
    const collapsed = !!box.querySelector('.git-dir.collapsed');
    const kids = box.querySelector('.git-dir.collapsed .git-dir-kids');
    const hidden = !kids || kids.getBoundingClientRect().height === 0;
    box.querySelector('.git-dir-twist').click();
    return { collapsed, hidden, back: !box.querySelector('.git-dir.collapsed') };
  })()`);
  check('папка дерева сворачивается и разворачивается', folded.collapsed && folded.hidden && folded.back, folded);

  // Имена каталогов — обычным цветом текста, а не серым.
  const dirTone = await evaluate(`(() => {
    const box = document.getElementById('git-detail');
    const name = box.querySelector('.git-dir-name');
    const probe = document.createElement('span');
    probe.style.color = 'var(--text)';
    box.append(probe);
    const expected = getComputedStyle(probe).color;
    probe.remove();
    return { color: name ? getComputedStyle(name).color : '', expected };
  })()`);
  check('имена каталогов обычным цветом текста', dirTone.color === dirTone.expected, dirTone);

  // Ширина панели подробностей: разделитель тянется мышью и меняется
  // стрелками, а новая ширина уходит агенту и применяется из его состояния.
  const split = await evaluate(`(() => {
    const s = document.getElementById('git-split');
    return { hidden: s.hidden, width: Math.round(s.getBoundingClientRect().width), cursor: getComputedStyle(s).cursor };
  })()`);
  check(
    'между историей и подробностями есть разделитель',
    !split.hidden && split.width >= 5 && split.cursor === 'col-resize',
    split,
  );
  const dragged = await evaluate(`(() => {
    const split = document.getElementById('git-split');
    const box = document.getElementById('git-detail');
    const r = split.getBoundingClientRect();
    const before = Math.round(box.getBoundingClientRect().width);
    split.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, clientX: r.left + 3 }));
    document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: r.left - 57 }));
    document.dispatchEvent(new PointerEvent('pointerup', { bubbles: true }));
    return {
      before,
      after: Math.round(box.getBoundingClientRect().width),
      saved: window.__sent.filter((m) => m.t === 'git_state_set').map((m) => m.width),
    };
  })()`);
  check('ширина панели тянется мышью', dragged.after - dragged.before >= 50, dragged);
  check('новая ширина ушла агенту', dragged.saved.includes(dragged.after), dragged);

  const restored = await evaluate(`(() => {
    window.__state.sizes = [{ session: 'claude:a', width: 300, height: 0 }];
    window.__socket.emitAgents();
    return Math.round(document.getElementById('git-detail').getBoundingClientRect().width);
  })()`);
  check('ширина из состояния агента применяется', restored === 300, restored);

  const keyed = await evaluate(`(() => {
    const split = document.getElementById('git-split');
    const box = document.getElementById('git-detail');
    const before = Math.round(box.getBoundingClientRect().width);
    split.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
    return { before, after: Math.round(box.getBoundingClientRect().width) };
  })()`);
  check('стрелка с клавиатуры меняет ширину панели', keyed.after === keyed.before + 24, keyed);

  const reset = await evaluate(`(() => {
    document.getElementById('git-split').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
    return document.getElementById('git-detail').style.width;
  })()`);
  check('двойной щелчок возвращает ширину по умолчанию', reset === '', reset);

  // Высоту панели тянут за верхний край; двойной щелчок возвращает по умолчанию.
  const top = await evaluate(`(() => {
    const s = document.getElementById('git-resize');
    return { hidden: s.hidden, height: Math.round(s.getBoundingClientRect().height), cursor: getComputedStyle(s).cursor };
  })()`);
  check(
    'верх панели Git — разделитель высоты',
    !top.hidden && top.height >= 5 && top.cursor === 'row-resize',
    top,
  );

  const raised = await evaluate(`(() => {
    const s = document.getElementById('git-resize');
    const box = document.getElementById('git-view');
    const r = s.getBoundingClientRect();
    const before = Math.round(box.getBoundingClientRect().height);
    s.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, clientY: r.top + 3 }));
    document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientY: r.top - 57 }));
    document.dispatchEvent(new PointerEvent('pointerup', { bubbles: true }));
    return {
      before,
      after: Math.round(box.getBoundingClientRect().height),
      saved: window.__sent.filter((m) => m.t === 'git_state_set').map((m) => m.height),
    };
  })()`);
  check('высота панели тянется вверх', raised.after - raised.before >= 50, raised);
  check('новая высота ушла агенту', raised.saved.includes(raised.after), raised);

  const restoredHeight = await evaluate(`(() => {
    window.__state.sizes = [{ session: 'claude:a', width: 0, height: 250 }];
    window.__socket.emitAgents();
    return Math.round(document.getElementById('git-view').getBoundingClientRect().height);
  })()`);
  check('высота из состояния агента применяется', restoredHeight === 250, restoredHeight);

  const keyedHeight = await evaluate(`(() => {
    const s = document.getElementById('git-resize');
    const box = document.getElementById('git-view');
    const before = Math.round(box.getBoundingClientRect().height);
    s.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true }));
    return { before, after: Math.round(box.getBoundingClientRect().height) };
  })()`);
  check('стрелка вверх увеличивает высоту панели', keyedHeight.after === keyedHeight.before + 24, keyedHeight);

  const resetHeight = await evaluate(`(() => {
    document.getElementById('git-resize').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
    return document.getElementById('git-view').style.height;
  })()`);
  check('двойной щелчок возвращает высоту по умолчанию', resetHeight === '', resetHeight);

  // Строки стали ниже: одна строка истории — около 23 точек, не 27.
  check('строка истории стала ниже', line.height <= 26, line);

  // Подробности соседних коммитов грузятся заранее: переход по списку не ждёт
  // агента.
  await sleep(260);
  const prefetched = await evaluate(`window.__sent.filter((m) => m.t === 'commit').length`);
  check('подробности соседних коммитов загружены заранее', prefetched >= 2, prefetched);
  await evaluate(`document.querySelectorAll('#git-body .git-commit')[1].click()`);
  await sleep(160);
  check(
    'клик по коммиту с готовыми подробностями не просит агента',
    (await evaluate(`window.__sent.filter((m) => m.t === 'commit').length`)) === prefetched,
  );

  // Нажатие на другой коммит меняет подробности.
  await evaluate(`document.querySelectorAll('#git-body .git-commit')[1].click()`);
  await sleep(150);
  const other = await evaluate(`(() => {
    const box = document.getElementById('git-detail');
    return {
      subject: box.querySelector('.git-detail-subject')?.textContent,
      author: [...box.querySelectorAll('.git-detail-row')].map((r) => r.querySelector('dd')?.textContent).join(' '),
      dirs: [...box.querySelectorAll('.git-dir-name')].map((n) => n.textContent),
      files: [...box.querySelectorAll('.git-file')].map((r) => {
        const name = r.querySelector('.git-file-name');
        return {
          name: name?.textContent,
          tone: name ? [...name.classList].find((c) => c.startsWith('tone-')) || '' : '',
          color: name ? getComputedStyle(name).color : '',
        };
      }),
      deletedColor: (() => {
        const s = document.createElement('span');
        s.style.color = 'var(--muted)';
        box.append(s);
        const color = getComputedStyle(s).color;
        s.remove();
        return color;
      })(),
      signature: (() => {
        const line = box.querySelector('.git-signature');
        return line ? { cls: line.className, text: line.innerText } : null;
      })(),
      branches: (() => {
        const line = box.querySelector('.git-branches');
        if (!line) return null;
        return {
          chips: [...line.querySelectorAll('.git-branch-name')].map((chip) => ({
            name: chip.textContent,
            current: chip.classList.contains('current'),
          })),
        };
      })(),
      tags: (() => {
        const line = box.querySelector('.git-tags');
        if (!line) return null;
        return {
          label: line.querySelector('.git-tags-label')?.textContent,
          chips: [...line.querySelectorAll('.git-tag')].map((chip) => chip.textContent),
        };
      })(),
    };
  })()`);
  check(
    'нажатие на коммит показывает его подробности',
    other.subject === 'Агент: история коммитов' &&
      other.author.includes('ann@example.ru') &&
      JSON.stringify(other.dirs) === JSON.stringify(['src', 'deep']) &&
      JSON.stringify(other.files.map((f) => [f.name, f.tone])) ===
        JSON.stringify([
          ['impl.rs', 'tone-new'],
          ['main.rs', 'tone-deleted'],
        ]) &&
      other.files.find((f) => f.name === 'main.rs').color === other.deletedColor &&
      other.branches !== null &&
      JSON.stringify(other.branches.chips) ===
        JSON.stringify([
          { name: 'topic/x', current: true },
          { name: 'master', current: false },
        ]) &&
      other.tags !== null &&
      other.tags.label === 'Тег' &&
      JSON.stringify(other.tags.chips) === JSON.stringify(['v19.28']),
    other,
  );
  check(
    'у коммита с плохой подписью метка красная',
    other.signature !== null && other.signature.cls.includes('bad') && other.signature.text.includes('Подпись неверна'),
    other.signature,
  );

  // Коммит есть только в другой ветке: в имени вкладки диффа стоит её имя,
  // а не хеш и не HEAD.
  await evaluate(`document.querySelectorAll('#git-body .git-commit')[3].click()`);
  await sleep(150);
  await evaluate(`(() => {
    document.querySelector('#git-detail .git-file').click();
    return true;
  })()`);
  await sleep(150);
  const branchTab = await evaluate(
    `document.querySelector('#file-tabs .file-tab.active')?.textContent.trim() || ''`,
  );
  check(
    'вкладка диффа коммита другой ветки подписана именем ветки',
    branchTab.endsWith(' · sealed/outbox'),
    branchTab,
  );
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(120);
  // Коммит из середины истории: ни HEAD, ни другой ветки — остаётся хеш.
  await evaluate(`document.querySelectorAll('#git-body .git-commit')[2].click()`);
  await sleep(150);
  await evaluate(`(() => {
    document.querySelector('#git-detail .git-file').click();
    return true;
  })()`);
  await sleep(150);
  const hashTab = await evaluate(
    `document.querySelector('#file-tabs .file-tab.active')?.textContent.trim() || ''`,
  );
  check('вкладка диффа обычного коммита подписана коротким хешем', / · bbbbbbb$/.test(hashTab), hashTab);
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(120);

  // Коммит без подписи: метки нет вовсе, а не «не подписан».
  await evaluate(`document.querySelectorAll('#git-body .git-commit')[2].click()`);
  await sleep(150);
  check(
    'у коммита без подписи метки нет',
    await evaluate(`document.querySelector('#git-detail .git-signature') === null`),
  );
  check(
    'у коммита без веток списка веток нет',
    await evaluate(`document.querySelector('#git-detail .git-branches') === null`),
  );
  check(
    'у коммита без тегов блока тегов нет',
    await evaluate(`document.querySelector('#git-detail .git-tags') === null`),
  );

  // Обновление истории: тот же список спрашивается заново.
  const refreshBefore = await evaluate(`window.__sent.filter((m) => m.t === 'commits').length`);
  await evaluate(`document.getElementById('git-refresh').click()`);
  await sleep(150);
  const refreshAfter = await evaluate(`window.__sent.filter((m) => m.t === 'commits').length`);
  check('обновление повторяет запрос истории', refreshAfter === refreshBefore + 1, {
    refreshBefore,
    refreshAfter,
  });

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

  // Несколько выбранных коммитов, как в RustRover: Ctrl добавляет строку к
  // выбору, справа — общий дифф, а текст, автор и дата — от последнего по дате.
  await mouseClickCommit(0);
  // Как выглядит строка при обычном, единственном выборе: у выбора из двух она
  // должна выглядеть точно так же.
  const singleLook = await evaluate(`(() => {
    const row = document.querySelectorAll('#git-body .git-commit')[0];
    const style = getComputedStyle(row);
    return { background: style.backgroundColor, outline: style.outlineStyle };
  })()`);
  await mouseClickCommit(2, 2);
  const multi = await evaluate(`(() => {
    const rows = [...document.querySelectorAll('#git-body .git-commit')];
    const picked = rows.map((row, i) => (row.classList.contains('picked') ? i : -1)).filter((i) => i >= 0);
    const current = rows.map((row, i) => (row.classList.contains('current') ? i : -1)).filter((i) => i >= 0);
    const asked = window.__sent.filter((m) => m.t === 'commit' && m.base).slice(-1)[0] || {};
    const box = document.getElementById('git-detail');
    const style = getComputedStyle(rows[0]);
    return {
      picked,
      current,
      ask: { hash: asked.hash, base: asked.base },
      hidden: box.hidden,
      subject: box.querySelector('.git-detail-subject')?.textContent,
      range: box.querySelector('.git-detail-range')?.innerText.replace(/\\s+/g, ' ').trim(),
      files: box.querySelectorAll('.git-file').length,
      author: [...box.querySelectorAll('.git-detail-row')].map((r) => r.querySelector('dd')?.textContent).join(' '),
      // Одинаковый ли вид у выбранных строк и нет ли рамки фокуса.
      backgrounds: picked.map((i) => getComputedStyle(rows[i]).backgroundColor),
      outline: style.outlineStyle,
      currentOutline: getComputedStyle(rows[current[0]]).outlineStyle,
      userSelect: style.userSelect,
      selection: window.getSelection().isCollapsed,
    };
  })()`);
  check(
    'Ctrl добавляет коммит к выбору и показывает общий дифф',
    JSON.stringify(multi.picked) === '[0,2]' &&
      JSON.stringify(multi.current) === '[2]' &&
      multi.ask.hash === COMMITS[0].hash &&
      multi.ask.base === COMMITS[4].hash &&
      multi.subject === COMMITS[0].subject &&
      multi.range.includes('Общий дифф 2 коммита') &&
      multi.range.includes(`${COMMITS[2].short}..${COMMITS[0].short}`) &&
      multi.files === 4 &&
      multi.author.includes('stas@example.ru') &&
      !multi.hidden,
    multi,
  );
  check(
    'выбранные строки выглядят как одна выбранная, без рамки и выделения текста',
    multi.backgrounds.length === 2 &&
      multi.backgrounds.every((color) => color === singleLook.background) &&
      singleLook.outline === 'none' &&
      multi.outline === 'none' &&
      multi.currentOutline === 'none' &&
      multi.userSelect === 'none' &&
      multi.selection,
    { singleLook, ...multi },
  );

  // Патч файла из общего диффа — за весь диапазон, а не за один коммит.
  await evaluate(`document.querySelector('#git-detail .git-file').click()`);
  await sleep(200);
  const rangeDiff = await evaluate(`(() => {
    const asked = window.__sent.filter((m) => m.t === 'commit_diff').slice(-1)[0] || {};
    return {
      hash: asked.hash,
      base: asked.base,
      tab: document.querySelector('#file-tabs .file-tab.active')?.textContent.trim() || '',
    };
  })()`);
  check(
    'вкладка общего диффа просит патч за весь диапазон',
    rangeDiff.hash === COMMITS[0].hash &&
      rangeDiff.base === COMMITS[4].hash &&
      rangeDiff.tab.includes(`${COMMITS[2].short}..${COMMITS[0].short}`),
    rangeDiff,
  );
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(120);

  // Shift выделяет диапазон строк — тоже общий дифф.
  await mouseClickCommit(0);
  await mouseClickCommit(3, 8);
  const spanned = await evaluate(`(() => {
    const rows = [...document.querySelectorAll('#git-body .git-commit')];
    const asked = window.__sent.filter((m) => m.t === 'commit' && m.base).slice(-1)[0] || {};
    return {
      picked: rows.map((row, i) => (row.classList.contains('picked') ? i : -1)).filter((i) => i >= 0),
      hash: asked.hash,
      base: asked.base,
      // Shift+клик не должен выделять текст строки.
      selection: window.getSelection().isCollapsed,
    };
  })()`);
  check(
    'Shift выделяет диапазон коммитов и показывает его дифф',
    JSON.stringify(spanned.picked) === '[0,1,2,3]' &&
      spanned.hash === COMMITS[0].hash &&
      spanned.base === COMMITS[4].hash &&
      spanned.selection,
    spanned,
  );

  // Esc схлопывает выбор до одного: панель при этом остаётся открытой.
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await sleep(150);
  const collapsed = await evaluate(`(() => {
    const rows = [...document.querySelectorAll('#git-body .git-commit')];
    return {
      picked: rows.map((row, i) => (row.classList.contains('picked') ? i : -1)).filter((i) => i >= 0),
      hidden: document.getElementById('git-view').hidden,
    };
  })()`);
  check(
    'Esc схлопывает выбор коммитов до одного',
    JSON.stringify(collapsed.picked) === '[3]' && collapsed.hidden === false,
    collapsed,
  );
  // Дальше проверки снова идут с одним выбранным коммитом.
  await evaluate(`document.querySelectorAll('#git-body .git-commit')[0].click()`);
  await sleep(150);

  // У каждой сессии своя панель: на соседнюю она не переезжает, а своя
  // открывается снова, когда возвращаешься. Размер тоже свой у каждой.
  const own = await evaluate(`(() => {
    window.__state.sizes = [{ session: 'claude:a', width: 300, height: 280 }];
    window.__socket.emitAgents();
    return {
      width: Math.round(document.getElementById('git-detail').getBoundingClientRect().width),
      height: Math.round(document.getElementById('git-view').getBoundingClientRect().height),
    };
  })()`);
  check('размер сессии берётся из её записи', own.width === 300 && own.height === 280, own);

  await clickSession('Вторая Git сессия');
  await sleep(250);
  const away = await evaluate(`({
    hidden: document.getElementById('git-view').hidden,
    sessions: window.__state.sessions,
  })`);
  check(
    'при переключении сессии панель скрыта',
    away.hidden && away.sessions.includes('claude:a') && !away.sessions.includes('claude:c'),
    away,
  );
  await clickSession('Git история');
  await sleep(300);
  check(
    'своя панель сессии открывается снова',
    await evaluate(`!document.getElementById('git-view').hidden`),
  );
  const back = await evaluate(`({
    width: Math.round(document.getElementById('git-detail').getBoundingClientRect().width),
    height: Math.round(document.getElementById('git-view').getBoundingClientRect().height),
  })`);
  check('после возврата размер своей сессии на месте', back.width === 300 && back.height === 280, back);

  // Состояние панели сохраняется у агента, как у панели файлов: открытость и
  // ширина подробностей.
  const saved = await evaluate(`window.__sent.filter((m) => m.t === 'git_state_set').map((m) => m.open)`);
  check('открытие панели сохранено у агента', saved.length >= 1 && saved.every(Boolean), saved);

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
    closed.saved[closed.saved.length - 1] === false && closed.saved.slice(0, -1).every(Boolean),
    closed.saved,
  );

  // Широкий граф: история с сотней параллельных веток не должна выталкивать
  // тему, автора и время за правый край. Без сжатия --git-graph был бы 960px.
  check(
    'граф сжимается до шестнадцати дорожек',
    await evaluate(`(() => {
      const many = fitGitGraph(122, 12);
      const few = fitGitGraph(4, 12);
      return many.width === 192 &&
        Math.abs(many.lane - 192 / 122) < 0.001 &&
        few.width === 48 &&
        few.lane === 12;
    })()`),
  );
  check(
    'родители вне выдачи не занимают дорожки',
    await evaluate(`(() => {
      const commits = Array.from({ length: 80 }, (_, i) => ({
        hash: 'a' + i,
        parents: i + 1 < 80 ? ['a' + (i + 1), 'b' + i] : [],
      }));
      return layoutGitGraph(commits).lanes <= 2;
    })()`),
  );
  await evaluate(`(() => { window.__wide = true; window.__socket.emitAgents(); return true; })()`);
  await sleep(200);
  await clickSession('Широкая история');
  await sleep(200);
  await evaluate(`(() => {
    if (document.getElementById('git-view').hidden) document.getElementById('git-btn').click();
    return true;
  })()`);
  await waitFor(`document.querySelectorAll('#git-body .git-commit').length === 80`);
  const wideGraph = await evaluate(`(() => {
    const list = document.querySelector('.git-list');
    const body = document.getElementById('git-body');
    const row = document.querySelector('#git-body .git-commit');
    return {
      graph: getComputedStyle(list).getPropertyValue('--git-graph').trim(),
      subject: Math.round(row.querySelector('.git-subject-cell').getBoundingClientRect().width),
      whenRight: Math.round(row.querySelector('.git-when').getBoundingClientRect().right),
      listRight: Math.round(list.getBoundingClientRect().right),
      overflow: body.scrollWidth - body.clientWidth,
    };
  })()`);
  check(
    'широкий граф не выталкивает тему и время из списка',
    wideGraph.graph === '192px' &&
      wideGraph.subject > 100 &&
      wideGraph.whenRight <= wideGraph.listRight &&
      wideGraph.overflow <= 1,
    wideGraph,
  );
  await evaluate(`(() => {
    if (!document.getElementById('git-view').hidden) document.getElementById('git-close').click();
    window.__wide = false;
    window.__socket.emitAgents();
    return true;
  })()`);
  await clickSession('Git история');
  await sleep(200);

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
      search: (() => {
        const search = document.getElementById('git-search-box').getBoundingClientRect();
        const filter = document.getElementById('git-branch-filter').getBoundingClientRect();
        const head = document.querySelector('.git-head').getBoundingClientRect();
        return {
          width: Math.round(search.width),
          head: Math.round(head.width),
          ownRow: search.bottom <= filter.top + 1,
          overflow: document.querySelector('.git-head').scrollWidth - document.querySelector('.git-head').clientWidth,
        };
      })(),
    };
  })()`);
  check('на телефоне панель во всю ширину', phone.width === phone.main, phone);
  check(
    'на телефоне поиск своей строкой во всю ширину',
    phone.search.ownRow && phone.search.width > phone.search.head * 0.7 && phone.search.overflow <= 1,
    phone.search,
  );
  check('на телефоне панель занимает меньше половины экрана', phone.height < phone.viewport * 0.5, phone);
  check('строка коммита на телефоне попадает под палец', phone.row >= 40, phone);
  check('кнопка Git на телефоне размером с палец', phone.btn >= 40, phone);

  // На телефоне панель открывается списком, а подробности накрывают его целиком;
  // возврат в их шапке возвращает список.
  check(
    'на телефоне панель открылась списком, а не подробностями',
    await evaluate(`document.getElementById('git-detail').hidden`),
  );
  check(
    'на телефоне разделителя ширины нет',
    await evaluate(`document.getElementById('git-split').hidden`),
  );
  check(
    'на телефоне высота панели не тянется',
    await evaluate(`document.getElementById('git-resize').hidden`),
  );
  // Граф на телефоне не пропадает: дорожки узкие (9 точек), но видны.
  const phoneGraph = await evaluate(`(() => {
    const g = document.querySelector('.git-graph');
    const svg = g?.querySelector('svg');
    const dot = g?.querySelector('.git-dot');
    const subject = g?.closest('.git-commit')?.querySelector('.git-subject-cell');
    return {
      display: g ? getComputedStyle(g).display : '',
      width: g ? Math.round(g.getBoundingClientRect().width) : 0,
      height: g ? Math.round(g.getBoundingClientRect().height) : 0,
      paths: svg ? svg.querySelectorAll('path').length : 0,
      dots: g ? g.querySelectorAll('.git-dot').length : 0,
      dotW: dot ? Math.round(dot.getBoundingClientRect().width) : 0,
      dotH: dot ? Math.round(dot.getBoundingClientRect().height) : 0,
      graphRight: g ? Math.round(g.getBoundingClientRect().right) : 0,
      subjectLeft: subject ? Math.round(subject.getBoundingClientRect().left) : 0,
    };
  })()`);
  check(
    'на телефоне граф узкий, но нарисован',
    phoneGraph.display !== 'none' &&
      phoneGraph.width > 0 &&
      phoneGraph.width <= 54 &&
      phoneGraph.height > 0 &&
      phoneGraph.paths > 0 &&
      phoneGraph.dots >= 1 &&
      phoneGraph.graphRight <= phoneGraph.subjectLeft,
    phoneGraph,
  );
  check(
    'точка коммита на телефоне круглая, а не овал',
    phoneGraph.dotW > 0 && Math.abs(phoneGraph.dotW - phoneGraph.dotH) <= 1,
    phoneGraph,
  );
  await evaluate(`document.querySelectorAll('#git-body .git-commit')[0].click()`);
  await sleep(150);
  const overlay = await evaluate(`(() => {
    const box = document.getElementById('git-detail');
    const main = document.querySelector('.git-main').getBoundingClientRect();
    const rect = box.getBoundingClientRect();
    return {
      hidden: box.hidden,
      width: Math.round(rect.width),
      mainWidth: Math.round(main.width),
      back: getComputedStyle(document.getElementById('git-detail-back')).display !== 'none',
      subject: box.querySelector('.git-detail-subject')?.textContent,
    };
  })()`);
  check(
    'на телефоне подробности накрывают список во всю ширину',
    !overlay.hidden &&
      overlay.width === overlay.mainWidth &&
      overlay.back &&
      overlay.subject === 'Панель: панель Git снизу',
    overlay,
  );
  await evaluate(`document.getElementById('git-detail-back').click()`);
  await sleep(150);
  check(
    'возврат закрывает подробности и оставляет список',
    await evaluate(`document.getElementById('git-detail').hidden`),
  );

  // История грузится порциями: первая — 200, при прокрутке к низу панель
  // просит следующую заранее и дописывает её, не прыгая к началу.
  await send('Emulation.setDeviceMetricsOverride', {
    width: 1280,
    height: 900,
    deviceScaleFactor: 1,
    mobile: false,
  });
  await sleep(150);
  await clickSession('Длинная история');
  await sleep(250);
  await evaluate(`(() => {
    const view = document.getElementById('git-view');
    if (view.hidden) document.getElementById('git-btn').click();
    return true;
  })()`);
  check(
    'длинная история: первая порция',
    await waitFor(`document.querySelectorAll('#git-body .git-commit').length === 200`, 5000),
    await evaluate(`document.querySelectorAll('#git-body .git-commit').length`),
  );
  const firstPage = await evaluate(`window.__sent.filter((m) => m.t === 'commits').slice(-1)[0]`);
  check('первая порция — 200 коммитов с начала', firstPage.limit === 200 && firstPage.skip === 0, firstPage);

  await evaluate(`(() => {
    const box = document.getElementById('git-body');
    box.scrollTop = box.scrollHeight;
    box.dispatchEvent(new Event('scroll'));
    return true;
  })()`);
  check(
    'докрутка грузит следующую порцию',
    await waitFor(`document.querySelectorAll('#git-body .git-commit').length === 250`, 5000),
    await evaluate(`document.querySelectorAll('#git-body .git-commit').length`),
  );
  const nextPage = await evaluate(`window.__sent.filter((m) => m.t === 'commits').slice(-1)[0]`);
  check('следующая порция — 200 после 200', nextPage.limit === 200 && nextPage.skip === 200, nextPage);
  check(
    'при догрузке список не прыгает к началу',
    (await evaluate(`document.getElementById('git-body').scrollTop`)) > 0,
  );
  const before = await evaluate(`window.__sent.filter((m) => m.t === 'commits').length`);
  await evaluate(`(() => {
    const box = document.getElementById('git-body');
    box.scrollTop = box.scrollHeight;
    box.dispatchEvent(new Event('scroll'));
    return true;
  })()`);
  await sleep(300);
  check(
    'после конца истории новых запросов нет',
    (await evaluate(`window.__sent.filter((m) => m.t === 'commits').length`)) === before,
  );

  // Хеш в ответе агента — ссылка с подчёркиванием чёрточками: подсказка при
  // наведении и переход к строке нижней панели по клику.
  await clickSession('Git история');
  await sleep(250);
  const hashText = `Коммиты ${COMMITS[1].short} и ${COMMITS[0].hash}, ещё \`${COMMITS[2].short}\`.`;
  const hashLinks = await evaluate(`(() => {
    const box = document.createElement('div');
    box.id = 'hash-test';
    box.className = 'md';
    box.append(renderMarkdown(${JSON.stringify(hashText)}, mdOptions()));
    document.body.append(box);
    const links = [...box.querySelectorAll('a.git-hash')];
    const style = links.length ? getComputedStyle(links[0]) : null;
    return {
      count: links.length,
      texts: links.map((a) => a.textContent),
      underline: style
        ? { line: style.textDecorationLine, style: style.textDecorationStyle }
        : null,
    };
  })()`);
  check(
    'короткий и полный хеш в ленте — ссылки',
    hashLinks.count === 3 &&
      JSON.stringify(hashLinks.texts) ===
        JSON.stringify([COMMITS[1].short, COMMITS[0].hash, COMMITS[2].short]),
    hashLinks,
  );
  check(
    'хеш подчёркнут чёрточками',
    hashLinks.underline !== null &&
      hashLinks.underline.line.includes('underline') &&
      hashLinks.underline.style === 'dashed',
    hashLinks.underline,
  );
  await evaluate(`document.querySelector('#hash-test a.git-hash').dispatchEvent(new MouseEvent('mouseenter'))`);
  await sleep(200);
  const hashPop = await evaluate(`(() => {
    const box = document.querySelector('.git-pop');
    if (!box) return { missing: true };
    const sel = document.querySelector('.sel-bar');
    const boxStyle = getComputedStyle(box);
    const selStyle = getComputedStyle(sel);
    return {
      hidden: box.hidden,
      when: box.querySelector('.git-pop-when')?.textContent || '',
      subject: box.querySelector('.git-pop-subject')?.textContent || '',
      author: box.querySelector('.git-pop-value')?.textContent || '',
      branches: [...box.querySelectorAll('.git-pop-branch')].map((b) => ({
        name: b.textContent,
        current: b.classList.contains('current'),
      })),
      tags: [...box.querySelectorAll('.git-pop-tag')].map((t) => t.textContent),
      font: parseFloat(boxStyle.fontSize),
      radius: boxStyle.borderRadius,
      background: boxStyle.backgroundColor,
      selRadius: selStyle.borderRadius,
      selBackground: selStyle.backgroundColor,
      pointer: boxStyle.pointerEvents,
    };
  })()`);
  check(
    'подсказка хеша — своя плашка, крупнее системной',
    !hashPop.hidden &&
      hashPop.font >= 13.5 &&
      hashPop.radius === hashPop.selRadius &&
      hashPop.background === hashPop.selBackground &&
      // На плашку наводят мышью, поэтому она принимает события указателя.
      hashPop.pointer === 'auto',
    hashPop,
  );
  check(
    'подсказка: дата, описание, автор и теги',
    /^\d{2}\.\d{2}\.\d{4} \d{2}:\d{2}$/.test(hashPop.when) &&
      hashPop.subject === 'Агент: история коммитов' &&
      hashPop.author === 'Ann' &&
      JSON.stringify(hashPop.tags) === JSON.stringify(['v19.28']),
    hashPop,
  );
  check(
    'ветки столбиком: текущая первой',
    JSON.stringify(hashPop.branches) ===
      JSON.stringify([
        { name: 'topic/x', current: true },
        { name: 'master', current: false },
      ]),
    hashPop.branches,
  );
  // Курсор должен свободно переходить с хеша на плашку: между ними зазор в
  // несколько пикселей, и раньше он считался уходом мыши — плашка исчезала ровно
  // тогда, когда до неё тянулись мышью. Проверяем настоящим курсором, а не
  // событиями: только так видно, что плашка принимает наведение.
  await evaluate(`(() => {
    document.querySelector('#hash-test a.git-hash').dispatchEvent(new MouseEvent('mouseleave'));
    const host = document.getElementById('hash-test');
    host.style.cssText = 'position: fixed; left: 20px; top: 120px; z-index: 39; padding: 4px;';
    return true;
  })()`);
  await sleep(300);
  const hashSpot = await evaluate(`(() => {
    const link = document.querySelector('#hash-test a.git-hash');
    const rect = link.getBoundingClientRect();
    return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
  })()`);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: hashSpot.x, y: hashSpot.y });
  await waitFor(`(() => {
    const box = document.querySelector('.git-pop');
    return !!box && !box.hidden;
  })()`);
  const popPath = await evaluate(`(() => {
    const box = document.querySelector('.git-pop');
    const link = document.querySelector('#hash-test a.git-hash');
    const rect = box.getBoundingClientRect();
    const lrect = link.getBoundingClientRect();
    const x = lrect.left + lrect.width / 2;
    const below = rect.top >= lrect.top;
    return {
      hidden: box.hidden,
      hit: document.elementFromPoint(${hashSpot.x}, ${hashSpot.y}) === link,
      // Точка в зазоре между хешем и плашкой, затем — на самой плашке.
      gap: { x, y: below ? (lrect.bottom + rect.top) / 2 : (rect.bottom + lrect.top) / 2 },
      box: { x: rect.left + Math.min(40, rect.width / 2), y: rect.top + Math.min(12, rect.height / 2) },
    };
  })()`);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: popPath.gap.x, y: popPath.gap.y });
  await sleep(60);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: popPath.box.x, y: popPath.box.y });
  await sleep(350);
  const popKept = await evaluate(`(() => {
    const box = document.querySelector('.git-pop');
    return { hidden: box.hidden, hovered: box.matches(':hover') };
  })()`);
  check(
    'курсор переходит с хеша на плашку, и она остаётся',
    popPath.hit && !popPath.hidden && !popKept.hidden && popKept.hovered,
    { ...popPath, ...popKept },
  );
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 5, y: 5 });
  await sleep(350);
  check(
    'ушла мышь — плашка закрылась',
    (await evaluate(`document.querySelector('.git-pop').hidden`)) === true,
  );
  await evaluate(`(() => {
    document.getElementById('hash-test').style.cssText = '';
    return true;
  })()`);
  const thinkLinks = await evaluate(`(() => {
    const text = 'Смотрю коммит ${COMMITS[1].short} и \`${COMMITS[2].short}\` в размышлении.\\n\\n' +
      '\`\`\`console\\ngit log --oneline\\n${COMMITS[0].hash} Панель: панель Git снизу\\n\`\`\`';
    const node = buildItem({ id: 'think-hash', ts: 0, role: 'assistant', kind: 'thinking', text }, null);
    document.body.append(node);
    const links = [...node.querySelectorAll('a.git-hash')].map((a) => a.textContent);
    node.remove();
    return links;
  })()`);
  check(
    'хеши в размышлении — ссылки, в том числе в блоке кода',
    JSON.stringify(thinkLinks) ===
      JSON.stringify([COMMITS[1].short, COMMITS[2].short, COMMITS[0].hash]),
    thinkLinks,
  );
  // Хеш в `коде` не один: агент пишет `646871d — тема коммита`. Ссылкой должен
  // стать и такой хеш, иначе в ответе он остаётся мёртвым текстом.
  const codeHash = await evaluate(`(() => {
    const text = 'Готово: \`${COMMITS[1].short} Агент: история коммитов\` — проверки прошли.';
    const box = document.createElement('div');
    box.className = 'md';
    box.append(renderMarkdown(text, mdOptions()));
    document.body.append(box);
    const links = [...box.querySelectorAll('a.git-hash')];
    const style = links.length ? getComputedStyle(links[0]) : null;
    const res = {
      count: links.length,
      texts: links.map((a) => a.textContent),
      inCode: links.length === 1 && !!links[0].closest('code'),
      underline: style
        ? { line: style.textDecorationLine, style: style.textDecorationStyle }
        : null,
    };
    box.remove();
    return res;
  })()`);
  check(
    'хеш в коде вместе с текстом — ссылка внутри кода',
    codeHash.count === 1 &&
      codeHash.texts[0] === COMMITS[1].short &&
      codeHash.inCode &&
      codeHash.underline !== null &&
      codeHash.underline.line.includes('underline') &&
      codeHash.underline.style === 'dashed',
    codeHash,
  );
  // Вывод инструмента: `git log --oneline` показывает хеш в первой строке, и
  // он же стоит в подписи свёрнутого результата. Ссылка нужна в обоих местах,
  // свёрнутом и раскрытом.
  const resultHash = await evaluate(`(() => {
    const text = '${COMMITS[1].short} Агент: история коммитов\\n';
    const call = { id: 'call-out', kind: 'tool_use', tool: 'shell', text: 'git log --oneline -1' };
    const node = buildItem({ id: 'call-out:r', ts: 0, role: 'assistant', kind: 'tool_result', text }, call);
    document.body.append(node);
    const links = [...node.querySelectorAll('a.git-hash')];
    const style = links.length ? getComputedStyle(links[0]) : null;
    const res = {
      count: links.length,
      texts: links.map((a) => a.textContent),
      inSummary: links.some((a) => a.closest('summary') !== null),
      inBody: links.some((a) => a.closest('.body') !== null),
      underline: style
        ? { line: style.textDecorationLine, style: style.textDecorationStyle }
        : null,
    };
    node.remove();
    return res;
  })()`);
  check(
    'хеш в выводе инструмента — ссылка и в подписи, и в теле',
    resultHash.count === 2 &&
      JSON.stringify(resultHash.texts) ===
        JSON.stringify([COMMITS[1].short, COMMITS[1].short]) &&
      resultHash.inSummary &&
      resultHash.inBody &&
      resultHash.underline !== null &&
      resultHash.underline.style === 'dashed',
    resultHash,
  );
  const openedHash = await evaluate(`(() => {
    const text = '${COMMITS[1].short} Агент: история коммитов\\n';
    const call = { id: 'call-open', kind: 'tool_use', tool: 'shell', text: 'git log --oneline -1' };
    const node = buildItem({ id: 'call-open:r', ts: 0, role: 'assistant', kind: 'tool_result', text }, call);
    document.body.append(node);
    const details = node.querySelector('details');
    details.open = true;
    details.dispatchEvent(new Event('toggle'));
    const body = node.querySelector('.body');
    const res = {
      texts: [...body.querySelectorAll('a.git-hash')].map((a) => a.textContent),
      hl: body.classList.contains('hl'),
    };
    node.remove();
    return res;
  })()`);
  check(
    'раскрытый вывод инструмента хеш не теряет',
    JSON.stringify(openedHash.texts) === JSON.stringify([COMMITS[1].short]),
    openedHash,
  );
  // Пока подробностей нет, плашки не видно: она не должна мелькнуть маленькой
  // внизу, а потом переехать выше хеша, когда ответ агента вырастет.
  const slowHash = 'f'.repeat(40);
  await evaluate(`(() => {
    window.__slowCommit = ${JSON.stringify(slowHash)};
    const link = gitHashLink(${JSON.stringify(slowHash)});
    link.id = 'slow-hash';
    document.body.append(link);
    document.querySelectorAll('#hash-test a.git-hash')[0].dispatchEvent(new MouseEvent('mouseleave'));
    link.dispatchEvent(new MouseEvent('mouseenter'));
    return true;
  })()`);
  const slowBefore = await evaluate(`(() => ({
    hidden: document.querySelector('.git-pop')?.hidden,
    loading: document.querySelector('.git-pop-loading') !== null,
  }))()`);
  check(
    'пока подробности не пришли, плашки нет',
    slowBefore.hidden === true && slowBefore.loading === false,
    slowBefore,
  );
  await sleep(400);
  const slowAfter = await evaluate(`(() => {
    const box = document.querySelector('.git-pop');
    return {
      hidden: box?.hidden,
      subject: box?.querySelector('.git-pop-subject')?.textContent || '',
      loading: box?.querySelector('.git-pop-loading') !== null,
    };
  })()`);
  check(
    'после ответа плашка появляется сразу в окончательном виде',
    slowAfter.hidden === false && slowAfter.subject === 'Длинная история' && !slowAfter.loading,
    slowAfter,
  );
  await evaluate(`(() => {
    window.__slowCommit = '';
    document.getElementById('slow-hash')?.remove();
    return true;
  })()`);
  const hashJump = await evaluate(`(() => {
    document.getElementById('git-close').click();
    document.querySelector('#hash-test a.git-hash').click();
    return {
      hidden: document.getElementById('git-view').hidden,
      current: document.querySelector('#git-body .git-commit.current')?.dataset.hash,
      focused: document.activeElement?.dataset?.hash || '',
      subject: document.querySelector('#git-detail .git-detail-subject')?.textContent,
      popHidden: document.querySelector('.git-pop')?.hidden,
    };
  })()`);
  check(
    'клик по хешу открыл панель и выбрал строку коммита',
    !hashJump.hidden &&
      hashJump.popHidden &&
      hashJump.current === COMMITS[1].hash &&
      hashJump.focused === COMMITS[1].hash &&
      hashJump.subject === 'Агент: история коммитов',
    hashJump,
  );
  // Подпись результата — сама по себе кнопка раскрытия. Хеш в ней ведёт в
  // панель Git и не должен заодно разворачивать вывод.
  const summaryClick = await evaluate(`(() => {
    const text = '${COMMITS[1].short} Агент: история коммитов\\n';
    const call = { id: 'call-sum', kind: 'tool_use', tool: 'shell', text: 'git log --oneline -1' };
    const node = buildItem({ id: 'call-sum:r', ts: 0, role: 'assistant', kind: 'tool_result', text }, call);
    document.body.append(node);
    const details = node.querySelector('details');
    node.querySelector('summary a.git-hash').click();
    const res = {
      open: details.open,
      subject: document.querySelector('#git-detail .git-detail-subject')?.textContent,
    };
    node.remove();
    return res;
  })()`);
  check(
    'клик по хешу в подписи вывода открыл панель, а вывод не развернулся',
    summaryClick.open === false && summaryClick.subject === 'Агент: история коммитов',
    summaryClick,
  );
  await evaluate(`document.getElementById('hash-test').remove()`);

  // Хеш из соседнего репозитория в мультирепозиторной сессии: агент отвечает
  // «коммит не найден в репозитории», и раньше ссылка исчезала прямо под
  // курсором, превращаясь в обычный текст. Теперь она остаётся на месте, а при
  // наведении плашка объясняет, что в репозитории сессии такого коммита нет.
  await evaluate(`(() => {
    const close = document.getElementById('git-close');
    if (close && !document.getElementById('git-view').hidden) close.click();
    window.__missingCommit = 'deadbee';
    const box = document.createElement('div');
    box.id = 'missing-hash-test';
    box.className = 'md';
    box.style.cssText = 'position: fixed; left: 100px; top: 200px; z-index: 38;';
    box.append(renderMarkdown('Коммит deadbee из соседнего репозитория.', mdOptions()));
    document.body.append(box);
    return true;
  })()`);
  // Закрытие панели выше могло вызвать прокрутку страницы: событие scroll
  // прячет уже открытые подсказки, поэтому даём ей пройти до наведения.
  await sleep(150);
  const missingStart = await evaluate(`(() => {
    const link = document.querySelector('#missing-hash-test a.git-hash');
    if (!link) return { count: 0 };
    const rect = link.getBoundingClientRect();
    return {
      count: document.querySelectorAll('#missing-hash-test a.git-hash').length,
      text: link.textContent,
      x: rect.left + rect.width / 2,
      y: rect.top + rect.height / 2,
    };
  })()`);
  check(
    'хеш из соседнего репозитория сначала ссылка',
    missingStart.count === 1 && missingStart.text === 'deadbee',
    missingStart,
  );
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: missingStart.x, y: missingStart.y });
  await waitFor(`(() => {
    const box = document.querySelector('.git-pop');
    return !!box && !box.hidden && (box.querySelector('.git-pop-subject')?.textContent || '').includes('deadbee');
  })()`);
  const missingPop = await evaluate(`(() => {
    const link = document.querySelector('#missing-hash-test a.git-hash');
    const box = document.querySelector('.git-pop');
    const lr = link.getBoundingClientRect();
    const br = box.getBoundingClientRect();
    const x = lr.left + lr.width / 2;
    const y = lr.top + lr.height / 2;
    const overlap =
      br.left < lr.right && br.right > lr.left && br.top < lr.bottom && br.bottom > lr.top;
    return {
      links: document.querySelectorAll('#missing-hash-test a.git-hash').length,
      text: link.textContent,
      hidden: box.hidden,
      subject: box.querySelector('.git-pop-subject')?.textContent || '',
      body: box.querySelector('.git-pop-body')?.textContent || '',
      hit: document.elementFromPoint(x, y) === link,
      overlap,
      sent: window.__sent.filter((m) => m.t === 'commit' && m.hash === 'deadbee').length,
    };
  })()`);
  check(
    'ненайденный хеш не исчезает при наведении, а объясняет причину',
    missingPop.links === 1 &&
      missingPop.text === 'deadbee' &&
      !missingPop.hidden &&
      missingPop.subject.includes('deadbee') &&
      missingPop.body.includes('нет в репозитории') &&
      missingPop.hit &&
      !missingPop.overlap &&
      missingPop.sent === 1,
    missingPop,
  );
  // Клик по такому хешу не открывает панель Git на пустом месте, а оставляет
  // ту же плашку с объяснением.
  await send('Input.dispatchMouseEvent', {
    type: 'mousePressed',
    x: missingStart.x,
    y: missingStart.y,
    button: 'left',
    clickCount: 1,
    buttons: 1,
  });
  await send('Input.dispatchMouseEvent', {
    type: 'mouseReleased',
    x: missingStart.x,
    y: missingStart.y,
    button: 'left',
    clickCount: 1,
    buttons: 0,
  });
  const missingClick = await evaluate(`(() => ({
    gitHidden: document.getElementById('git-view').hidden,
    links: document.querySelectorAll('#missing-hash-test a.git-hash').length,
    popHidden: document.querySelector('.git-pop')?.hidden,
  }))()`);
  check(
    'клик по ненайденному хешу не открывает панель Git',
    missingClick.gitHidden && missingClick.links === 1 && missingClick.popHidden === false,
    missingClick,
  );
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 5, y: 5 });
  await sleep(350);
  // Перерисовка сообщения после ответа «не найден» тоже не теряет ссылку:
  // второе появление хеша снова ссылка, а агента повторно не спрашиваем.
  const missingAgain = await evaluate(`(() => {
    const box = document.createElement('div');
    box.id = 'missing-hash-again';
    box.className = 'md';
    box.style.cssText = 'position: fixed; left: 100px; top: 300px; z-index: 38;';
    box.append(renderMarkdown('Ещё раз deadbee.', mdOptions()));
    document.body.append(box);
    const link = box.querySelector('a.git-hash');
    if (!link) return { count: 0 };
    const rect = link.getBoundingClientRect();
    return {
      count: box.querySelectorAll('a.git-hash').length,
      x: rect.left + rect.width / 2,
      y: rect.top + rect.height / 2,
      sent: window.__sent.filter((m) => m.t === 'commit' && m.hash === 'deadbee').length,
    };
  })()`);
  check(
    'второе появление ненайденного хеша — снова ссылка без нового запроса',
    missingAgain.count === 1 && missingAgain.sent === 1,
    missingAgain,
  );
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: missingAgain.x, y: missingAgain.y });
  await waitFor(`(() => {
    const box = document.querySelector('.git-pop');
    return !!box && !box.hidden && (box.querySelector('.git-pop-subject')?.textContent || '').includes('deadbee');
  })()`);
  const missingAgainPop = await evaluate(`(() => ({
    links: document.querySelectorAll('#missing-hash-test a.git-hash, #missing-hash-again a.git-hash').length,
    sent: window.__sent.filter((m) => m.t === 'commit' && m.hash === 'deadbee').length,
    subject: document.querySelector('.git-pop-subject')?.textContent || '',
  }))()`);
  check(
    'подсказка о ненайденном хеше открывается и из второго места',
    missingAgainPop.links === 2 &&
      missingAgainPop.sent === 1 &&
      missingAgainPop.subject.includes('deadbee'),
    missingAgainPop,
  );
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 5, y: 5 });
  await sleep(350);
  await evaluate(`(() => {
    window.__missingCommit = '';
    document.getElementById('missing-hash-test')?.remove();
    document.getElementById('missing-hash-again')?.remove();
    return true;
  })()`);

  // Высокая плашка в невысоком окне: сверху и снизу не хватает места на всё
  // содержимое. Раньше плашку прижимало к краю экрана, и она ложилась поверх
  // самого хеша: курсор с него пропадал, клик до ссылки не доходил. Теперь
  // высота урезается по свободной стороне, а хеш остаётся ссылкой под курсором.
  await send('Emulation.setDeviceMetricsOverride', {
    width: 1280,
    height: 700,
    deviceScaleFactor: 1,
    mobile: false,
  });
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 1, y: 1 });
  await sleep(50);
  const tallHash = 'e'.repeat(40);
  await evaluate(`(() => {
    const hash = ${JSON.stringify(tallHash)};
    const tall = {
      hash,
      short: hash.slice(0, 7),
      subject: 'Коммит во многих ветках',
      body: 'Длинное описание\\n'.repeat(12),
      author: 'Ann',
      ts: Date.now(),
      branches: Array.from({ length: 12 }, (_, i) => ({ name: 'branch-' + i, current: i === 0 })),
      tags: ['v1', 'v2', 'v3', 'v4', 'v5', 'v6', 'v7', 'v8'],
    };
    rememberGitHash(selected.agent, selected.session, hash, tall);
    const link = gitHashLink(hash);
    link.id = 'tall-hash';
    link.style.cssText = 'position: fixed; left: 100px; top: 300px; z-index: 39;';
    document.body.append(link);
    window.__origOpenGitCommit = openGitCommit;
    window.__tallClick = '';
    openGitCommit = (_agent, _session, wanted) => {
      window.__tallClick = wanted;
    };
    return true;
  })()`);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 120, y: 310 });
  await waitFor(`(() => {
    const box = document.querySelector('.git-pop');
    return !!box && !box.hidden;
  })()`);
  const tallPop = await evaluate(`(() => {
    const link = document.getElementById('tall-hash');
    const box = document.querySelector('.git-pop');
    const lr = link.getBoundingClientRect();
    const br = box.getBoundingClientRect();
    const x = lr.left + lr.width / 2;
    const y = lr.top + lr.height / 2;
    const overlap =
      br.left < lr.right && br.right > lr.left && br.top < lr.bottom && br.bottom > lr.top;
    return {
      overlap,
      hit: document.elementFromPoint(x, y) === link,
      cursor: getComputedStyle(link).cursor,
      x,
      y,
      inside: br.top >= 8 && br.bottom <= window.innerHeight - 8,
      scrollable: box.scrollHeight > box.clientHeight,
    };
  })()`);
  await send('Input.dispatchMouseEvent', {
    type: 'mousePressed',
    x: tallPop.x,
    y: tallPop.y,
    button: 'left',
    clickCount: 1,
    buttons: 1,
  });
  await send('Input.dispatchMouseEvent', {
    type: 'mouseReleased',
    x: tallPop.x,
    y: tallPop.y,
    button: 'left',
    clickCount: 1,
    buttons: 0,
  });
  const tallClick = await evaluate(`window.__tallClick`);
  check(
    'высокая плашка не накрывает хеш и не мешает кликнуть по нему',
    !tallPop.overlap &&
      tallPop.hit &&
      tallPop.cursor === 'pointer' &&
      tallPop.inside &&
      tallPop.scrollable &&
      tallClick === tallHash,
    { ...tallPop, tallClick },
  );
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 1, y: 1 });
  await sleep(350);
  await send('Emulation.clearDeviceMetricsOverride');
  await evaluate(`(() => {
    openGitCommit = window.__origOpenGitCommit;
    document.getElementById('tall-hash')?.remove();
    return true;
  })()`);

  // Скрытые куски патча: git оставляет вокруг правки три строки, остальное
  // прячет. В колонке номеров у куска стоят стрелки, как в GitLab: вверх —
  // строки ближе к началу файла, вниз — ближе к концу.
  const gapFile = Array.from({ length: 46 }, (_, i) => `line${i + 1}`);
  const gapPatch = [
    '@@ -3,3 +3,4 @@',
    ' line3',
    ' line4',
    '+added',
    ' line5',
    '@@ -40,3 +41,3 @@',
    ' line39',
    '-gone',
    '+made',
    ' line40',
    '',
  ].join('\n');
  await evaluate(`(() => {
    window.__diffPatch = ${JSON.stringify(gapPatch)};
    window.__diffFile = ${JSON.stringify(`${gapFile.join('\n')}\n`)};
    document.querySelectorAll('#git-body .git-commit')[0].click();
    return true;
  })()`);
  await sleep(200);
  await evaluate(`document.querySelector('#git-detail .git-file').click()`);
  await sleep(250);
  // Вид строк — unified: в нём каждая строка один узел, и считать их проще.
  await evaluate(`document.querySelectorAll('#file-modes .file-mode-btn')[0].click()`);
  await sleep(150);
  const gaps = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    const numWidth = Math.round(
      body.querySelector('.code-line[data-line] .diff-nums .code-num').getBoundingClientRect().width,
    );
    return {
      gaps: [...body.querySelectorAll('.diff-gap')].map((g) => ({
        text: g.querySelector('.diff-gap-text').textContent,
        arrows: [...g.querySelectorAll('.diff-expand')].map((b) => b.className.replace('code-num ', '')),
        nums: g.querySelectorAll('.diff-nums').length,
        widths: [...g.querySelectorAll('.diff-expand')].map((b) =>
          Math.round(b.getBoundingClientRect().width),
        ),
      })),
      texts: [...body.querySelectorAll('.code-line[data-line] .code-text')].map((t) => t.textContent),
      numWidth,
    };
  })()`);
  check(
    'скрытые куски показаны разделителями со стрелками в колонке номеров',
    JSON.stringify(gaps.gaps.map((g) => g.text)) ===
      JSON.stringify(['⋯ 2 строки', '⋯ 34 строки', '⋯ 3 строки']) &&
      gaps.gaps.every(
        (g) => g.nums === 1 && g.arrows.join(',') === 'diff-expand up,diff-expand down',
      ) &&
      JSON.stringify(gaps.texts) ===
        JSON.stringify(['line3', 'line4', 'added', 'line5', 'line39', 'gone', 'made', 'line40']),
    gaps,
  );
  check(
    'стрелки скрытого куска стоят по ширине колонок номеров',
    gaps.gaps.every((g) => g.widths.every((w) => w === gaps.numWidth)),
    gaps,
  );

  await evaluate(`[...document.querySelectorAll('#file-body .diff-gap')][1]
    .querySelector('.diff-expand.up').click()`);
  await sleep(150);
  const gapUp = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    const lines = [...body.querySelectorAll('.code-line[data-line]')];
    const at = lines.findIndex((n) => n.dataset.line === '7');
    return {
      label: [...body.querySelectorAll('.diff-gap')][1].querySelector('.diff-gap-text').textContent,
      nums: lines.slice(at, at + 3).map((n) =>
        [...n.querySelectorAll('.code-num')].map((c) => c.textContent.trim()).join('/')),
      texts: lines.slice(at, at + 3).map((n) => n.querySelector('.code-text').textContent),
      above: at > 0 ? lines[at - 1].dataset.line : '',
    };
  })()`);
  check(
    'стрелка вверх раскрыла 20 строк над разделителем — с обоими номерами',
    gapUp.label === '⋯ 14 строк' &&
      JSON.stringify(gapUp.nums) === JSON.stringify(['6/7', '7/8', '8/9']) &&
      JSON.stringify(gapUp.texts) === JSON.stringify(['line7', 'line8', 'line9']) &&
      gapUp.above === '6',
    gapUp,
  );

  await evaluate(`[...document.querySelectorAll('#file-body .diff-gap')][1]
    .querySelector('.diff-expand.down').click()`);
  await sleep(150);
  const gapAll = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    return {
      labels: [...body.querySelectorAll('.diff-gap-text')].map((g) => g.textContent),
      hunks: [...body.querySelectorAll('.diff-hunk')].map((h) => [h.textContent, h.hidden]),
      last: [...body.querySelectorAll('.code-line[data-line="40"]')].map(
        (n) => n.querySelector('.code-text').textContent,
      ),
    };
  })()`);
  check(
    'стрелка вниз раскрыла кусок до конца: разделитель и заголовок хунка ушли',
    JSON.stringify(gapAll.labels) === JSON.stringify(['⋯ 2 строки', '⋯ 3 строки']) &&
      gapAll.hunks.length === 2 &&
      gapAll.hunks[0][1] === false &&
      gapAll.hunks[1][1] === true &&
      gapAll.last[0] === 'line40',
    gapAll,
  );

  await evaluate(`document.querySelector('#file-body .diff-gap .diff-expand.up').click()`);
  await sleep(150);
  await evaluate(`document.querySelectorAll('#file-modes .file-mode-btn')[1].click()`);
  await sleep(150);
  const gapSplit = await evaluate(`(() => {
    const body = document.getElementById('file-body');
    return {
      labels: [...body.querySelectorAll('.diff-gap-text')].map((g) => g.textContent),
      sides: body.querySelectorAll('.diff-side[data-line]').length,
      first: [...body.querySelectorAll('.diff-pair')].map((p) =>
        [...p.querySelectorAll('.code-num')].map((n) => n.textContent.trim()).join('/'))[0],
      firstText: body.querySelector('.diff-pair .code-text')?.textContent || '',
    };
  })()`);
  check(
    'раскрытое не свернулось при смене вида: строки куска видны и в side-by-side',
    JSON.stringify(gapSplit.labels) === JSON.stringify(['⋯ 3 строки']) &&
      gapSplit.sides >= 68 &&
      gapSplit.first === '1/1' &&
      gapSplit.firstText === 'line1',
    gapSplit,
  );
  await evaluate(`document.querySelectorAll('#file-modes .file-mode-btn')[0].click()`);
  await sleep(120);
  await evaluate(`document.querySelector('#file-tabs .file-tab.active .file-tab-x').click()`);
  await sleep(120);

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
