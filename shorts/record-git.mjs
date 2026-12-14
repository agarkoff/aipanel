// Запись ролика про историю Git: настоящий интерфейс под Playwright.
// Панель Git под лентой сессии: история всех веток с графом, фильтр по ветке,
// подробности коммита (файлы со +/−) и патч файла цветным диффом.
// Данные выдуманные: WebSocket подменён заглушкой, как в скриншотах README.
//
// Кадры снимаются captureScreenshot'ом DevTools: он пишет в пикселях устройства
// (432×768 при 2.5 = 1080×1920), то есть с чётким текстом.
//
// Результат: shorts/out/.tmp/<ролик>/{take.mp4,marks.json}.
// Проверка раскладки: PROBE=1 node shorts/record-git.mjs 011 — сохранит
// screenshots состояний в shorts/out/.tmp/011/probe-*.png.
//
// Запуск: node shorts/record-git.mjs 011

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const SLUG = process.argv[2] || '011';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');
const PROBE = Boolean(process.env.PROBE);

const VIEW = { width: 432, height: 768 };
const SCALE = 2.5; // 432×768 × 2.5 = 1080×1920, ровно вертикаль 9:16

// ---------------------------------------------------------------- данные

const now = Date.now();
const at = (min) => now - min * 60_000;

// Лента сессии: под панелью Git остаётся верхняя половина кадра, и она должна
// быть заполнена — тот же разговор, из которого выросла панель истории.
let n = 0;
const before = [];
const add = (role, kind, text, extra = {}) => {
  n += 1;
  const id = `m${n}`;
  before.push({ id, ts: now - (60 - n) * 37_000, role, kind, text, ...extra });
  return id;
};

add('user', 'text', 'История коммитов нужна нижней панелью: все ветки, граф, фильтр по ветке.');
add('assistant', 'thinking', 'Панель уже читает git log. Добавлю граф по родителям и меню Branch.');
const log = add('assistant', 'tool_use', 'crates/server/static/app.git.js', { tool: 'Read' });
add('tool', 'tool_result', 'export async function commits(ctx, req) {\n  const log = await git(cwd, ["log", "--all", "--date=unix"]);\n  return { t: "commits", id: req.id, branch, commits: parse(log) };\n}', { id: `${log}:r` });
add('assistant', 'text', 'История всех веток уже приходит: `git log --all`. Теперь граф — дорожки по родителям коммита.');
const edit = add('assistant', 'tool_use', 'crates/server/static/app.git.js', { tool: 'Edit' });
add('tool', 'tool_result', 'Обновлён crates/server/static/app.git.js: 214 добавлений, 86 удалений.', { id: `${edit}:r` });
add('assistant', 'text', 'Граф рисуется по `parents`: слияния сводят дорожки, ветки расходятся. Дальше — меню Branch.');
const style = add('assistant', 'tool_use', 'crates/server/static/style.css', { tool: 'Edit' });
add('tool', 'tool_result', 'Обновлён crates/server/static/style.css: 61 добавление, 12 удалений.', { id: `${style}:r` });
add('assistant', 'text', 'Фильтр по ветке готов: список перечитывается с `git log <branch>`, дорожки остаются на месте.');

// История всех веток: четыре ветки, два слияния, тег. Хеши — выдуманные, но
// родители настоящие: по ним панель и рисует граф.
const C = {
  m9: '4f1a9c7d2e8b3a6c5d0f1e2b3c4d5e6f70819203',
  f4: 'b7d1e0f2a4c6b8d0e2f4a6c8b0d2e4f6a8c0b2d4',
  m8: 'a2c4e6f8b0d2a4c6e8f0b2d4a6c8e0f2b4d6a8c0',
  r3: 'c3d5e7f9a1b3c5d7e9f1a3b5c7d9e1f3a5b7c9d1',
  d2: 'e9f1a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3e5f7',
  m7: 'd4e6f8a0b2c4d6e8f0a2b4c6d8e0f2a4b6c8d0e2',
  f3: 'e5f7a9b1c3d5e7f9a1b3c5d7e9f1a3b5c7d9e1f3',
  m6: 'f6a8b0c2d4e6f8a0b2c4d6e8f0a2b4c6d8e0f2a4',
  f2: 'a7b9c1d3e5f7a9b1c3d5e7f9a1b3c5d7e9f1a3b5',
  r2: 'b8c0d2e4f6a8b0c2d4e6f8a0b2c4d6e8f0a2b4c6',
  d1: 'f0a2b4c6d8e0f2a4b6c8d0e2f4a6b8c0d2e4f6a8',
  m5: 'c9d1e3f5a7b9c1d3e5f7a9b1c3d5e7f9a1b3c5d7',
  f1: 'd0e2f4a6b8c0d2e4f6a8b0c2d4e6f8a0b2c4d6e8',
  m4: 'e1f3a5b7c9d1e3f5a7b9c1d3e5f7a9b1c3d5e7f9',
  r1: 'f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2d4e6f8a0',
  m3: 'a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3e5f7a9b1',
  m2: 'b4c6d8e0f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2',
  m1: 'c5d7e9f1a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3',
};

const commits = [
  { hash: C.m9, subject: 'Панель: граф всех веток', author: 'Стас', ts: at(22), refs: ['main', 'origin/main'], tags: ['v25.17'], parents: [C.m8, C.f4] },
  { hash: C.f4, subject: 'Панель: меню ветки', author: 'Стас', ts: at(95), refs: ['feat/limits'], parents: [C.f3] },
  { hash: C.d2, subject: 'Документация: скриншоты', author: 'Аня', ts: at(160), refs: ['docs/readme'], parents: [C.d1] },
  { hash: C.r3, subject: 'Возвраты: тест доставки', author: 'Стас', ts: at(240), refs: ['fix/refund'], parents: [C.r2] },
  { hash: C.m8, subject: 'Панель: фильтры истории', author: 'Аня', ts: at(320), refs: [], parents: [C.m7] },
  { hash: C.f3, subject: 'Панель: дорожки графа', author: 'Стас', ts: at(400), refs: [], parents: [C.f2] },
  { hash: C.m7, subject: 'Агент: патч коммита', author: 'Стас', ts: at(520), refs: [], parents: [C.m6] },
  { hash: C.m6, subject: 'Слияние ветки возвратов', author: 'Аня', ts: at(640), refs: [], parents: [C.m5, C.r2] },
  { hash: C.f2, subject: 'Агент: branch --contains', author: 'Стас', ts: at(760), refs: [], parents: [C.f1] },
  { hash: C.r2, subject: 'Возвраты: сумма заказа', author: 'Аня', ts: at(880), refs: [], parents: [C.r1] },
  { hash: C.d1, subject: 'Документация: установка', author: 'Аня', ts: at(1000), refs: [], parents: [C.m5] },
  { hash: C.m5, subject: 'Сервер: статика в бинарнике', author: 'Стас', ts: at(1180), refs: [], parents: [C.m4] },
  { hash: C.f1, subject: 'Агент: git log --all', author: 'Стас', ts: at(1360), refs: [], parents: [C.m3] },
  { hash: C.r1, subject: 'Возвраты: схема', author: 'Аня', ts: at(1600), refs: [], parents: [C.m4] },
  { hash: C.m4, subject: 'Агент: сессии Codex', author: 'Стас', ts: at(1800), refs: [], parents: [C.m3] },
  { hash: C.m3, subject: 'Панель: лента документом', author: 'Стас', ts: at(2100), refs: [], parents: [C.m2] },
  { hash: C.m2, subject: 'Агент: WebSocket', author: 'Стас', ts: at(2400), refs: [], parents: [C.m1] },
  { hash: C.m1, subject: 'Первый коммит', author: 'Стас', ts: at(2700), refs: [], parents: [] },
].map((commit) => ({ ...commit, short: commit.hash.slice(0, 7) }));

const branchCommits = {
  'feat/limits': [C.f4, C.f3, C.f2, C.f1, C.m3, C.m2, C.m1],
  'fix/refund': [C.r3, C.r2, C.r1, C.m4, C.m3, C.m2, C.m1],
  'docs/readme': [C.d2, C.d1, C.m5, C.m4, C.m3, C.m2, C.m1],
};

function commitsFor(branch) {
  const only = branchCommits[branch];
  if (!only) return commits;
  return commits.filter((commit) => only.includes(commit.hash));
}

const branches = [
  { name: 'main', hash: C.m9, current: true },
  { name: 'feat/limits', hash: C.f4 },
  { name: 'fix/refund', hash: C.r3 },
  { name: 'docs/readme', hash: C.d2 },
  { name: 'origin/main', hash: C.m9, remote: true },
  { name: 'origin/feat/limits', hash: C.f4, remote: true },
];

// Подробности коммита, который открывают в ролике: ветка feat/limits поверх
// основной линии. Файлы — те, что правда менялись в панели Git.
const detail = {
  hash: C.f4,
  short: 'b7d1e0f',
  subject: 'Панель: меню ветки',
  body:
    'Ветки приходят тем же ответом `branches`, что и в панели файлов.\n' +
    'Текущая ветка отмечена, удалённые — под разделителем.',
  author: 'Стас',
  email: 'stas@example.dev',
  ts: at(95),
  tags: [],
  branches: [
    { name: 'feat/limits' },
    { name: 'origin/feat/limits', remote: true },
    { name: 'main', current: true },
    { name: 'origin/main', remote: true },
  ],
  files: [
    { path: 'crates/server/static/app.git.js', status: 'M', additions: 34, deletions: 2 },
    { path: 'crates/server/static/style.css', status: 'M', additions: 27, deletions: 3 },
    { path: 'tests/ui/git.mjs', status: 'M', additions: 41, deletions: 0 },
    { path: 'shorts/scripts/011-git.md', status: 'A', additions: 78, deletions: 0 },
  ],
  additions: 180,
  deletions: 5,
};

const diffText = `diff --git a/crates/server/static/app.git.js b/crates/server/static/app.git.js
index 3f2a1c9..8b7d4e2 100644
--- a/crates/server/static/app.git.js
+++ b/crates/server/static/app.git.js
@@ -1065,6 +1065,40 @@ function showGitSearchRecent() {
 function showGitBranchMenu(keep) {
   const items = [{
     label: 'Все ветки',
     checked: !gitPanel.branchFilter,
     action: () => {
       gitPanel.branchFilter = '';
       applyGitFilters();
     },
   }];
+  // Ветка — пункт с галочкой: выбранная в истории, у текущей подсказка.
+  const add = (branch) => items.push({
+    label: branch.name,
+    hint: branch.current ? 'текущая' : '',
+    checked: gitPanel.branchFilter === branch.name,
+    action: () => {
+      gitPanel.branchFilter = branch.name;
+      applyGitFilters();
+    },
+  });
+  for (const branch of gitPanel.branches.filter((b) => !b.remote)) add(branch);
+  const remotes = gitPanel.branches.filter((b) => b.remote);
+  if (remotes.length) {
+    items.push({ sep: true });
+    for (const branch of remotes) add(branch);
+  }
   showGitMenu('git-branch-filter', items, keep);
   if (!keep) loadGitBranches();
 }
@@ -1281,6 +1315,7 @@ function loadCommits() {
     session: gitPanel.session,
     limit: gitPanel.page,
     skip: 0,
+    ...gitFilter(),
   })
@@ -1298,7 +1333,7 @@ function loadCommits() {
     gitPanel.reqMode = '';
     gitPanel.loading = false;
-    gitPanel.error = 'Агент не ответил.';
+    gitPanel.error = 'Агент не ответил.';
     renderGitList();
   }, GIT_TIMEOUT);
 }
`;

const detailOf = (hash) =>
  hash === C.f4
    ? detail
    : {
        hash,
        short: hash.slice(0, 7),
        subject: (commits.find((commit) => commit.hash === hash) || {}).subject || '',
        files: [],
        additions: 0,
        deletions: 0,
      };

const sessions = [
  {
    key: 'claude:demo-1',
    tool: 'claude',
    title: 'История Git в панели',
    cwd: '~/projects/payments',
    status: 'idle',
    live: true,
    updated_at: now - 30 * 1000,
    model: 'opus',
    repo: { root: '~/projects/payments', branch: 'feat/limits' },
  },
  {
    key: 'claude:demo-4',
    tool: 'claude',
    title: 'Виток на новый API',
    cwd: '~/projects/payments',
    status: 'idle',
    live: false,
    updated_at: now - 12 * 60 * 1000,
    model: 'sonnet',
    repo: { root: '~/projects/payments', branch: 'main' },
  },
  {
    key: 'opencode:demo-2',
    tool: 'opencode',
    title: 'Подсветка синтаксиса',
    cwd: '~/projects/demo',
    status: 'busy',
    live: true,
    updated_at: now - 4 * 60 * 1000,
    model: 'opencode-go/deepseek-v4.1-flash',
    repo: { root: '~/projects/demo', branch: 'feat/hl' },
  },
  {
    key: 'codex:demo-3',
    tool: 'codex',
    title: 'Разбор логов выкатки',
    cwd: '~/projects/logs',
    status: 'idle',
    live: false,
    updated_at: now - 3 * 60 * 60 * 1000,
    model: 'gpt-5-codex',
    repo: { root: '~/projects/logs', branch: 'main' },
  },
];

const agents = [{ name: 'home-pc', online: true, os: 'windows', version: '25.17', sessions }];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const before = ${JSON.stringify(before)};
  const commits = ${JSON.stringify(commits)};
  const branches = ${JSON.stringify(branches)};
  const sessions = agents[0].sessions;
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
        setTimeout(() => this.emit({ t: 'history', agent: msg.agent, session: msg.session, reset: true, items: before }), 0);
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({ t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null }), 0);
      } else if (msg.t === 'branches') {
        setTimeout(() => this.emit({ t: 'branches', id: msg.id, branches }), 80);
      } else if (msg.t === 'commits') {
        const reachable = {
          'feat/limits': ['b7d1e0f2a4c6b8d0e2f4a6c8b0d2e4f6a8c0b2d4', 'e5f7a9b1c3d5e7f9a1b3c5d7e9f1a3b5c7d9e1f3',
            'a7b9c1d3e5f7a9b1c3d5e7f9a1b3c5d7e9f1a3b5', 'd0e2f4a6b8c0d2e4f6a8b0c2d4e6f8a0b2c4d6e8',
            'a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3e5f7a9b1', 'b4c6d8e0f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2',
            'c5d7e9f1a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3'],
          'fix/refund': ['c3d5e7f9a1b3c5d7e9f1a3b5c7d9e1f3a5b7c9d1', 'b8c0d2e4f6a8b0c2d4e6f8a0b2c4d6e8f0a2b4c6',
            'f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2d4e6f8a0', 'e1f3a5b7c9d1e3f5a7b9c1d3e5f7a9b1c3d5e7f9',
            'a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3e5f7a9b1', 'b4c6d8e0f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2',
            'c5d7e9f1a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3'],
          'docs/readme': ['e9f1a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3e5f7', 'f0a2b4c6d8e0f2a4b6c8d0e2f4a6b8c0d2e4f6a8',
            'c9d1e3f5a7b9c1d3e5f7a9b1c3d5e7f9a1b3c5d7', 'e1f3a5b7c9d1e3f5a7b9c1d3e5f7a9b1c3d5e7f9',
            'a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3e5f7a9b1', 'b4c6d8e0f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2',
            'c5d7e9f1a3b5c7d9e1f3a5b7c9d1e3f5a7b9c1d3'],
        };
        const only = msg.branch && reachable[msg.branch];
        const list = only ? commits.filter((c) => only.includes(c.hash)) : commits;
        setTimeout(() => this.emit({ t: 'commits', id: msg.id, branch: msg.branch || 'main', commits: list }), 320);
      } else if (msg.t === 'commit') {
        const commit = commits.find((c) => c.hash === msg.hash) || {};
        const full = {
          hash: msg.hash,
          short: String(msg.hash).slice(0, 7),
          subject: commit.subject || '',
          body: '',
          author: commit.author || '',
          email: 'stas@example.dev',
          ts: commit.ts || Date.now(),
          branches: commit.refs && commit.refs.length ? [{ name: commit.refs[0] }] : [],
          files: [],
          additions: 0,
          deletions: 0,
        };
        setTimeout(() => this.emit({ t: 'commit', id: msg.id, commit: msg.hash === 'b7d1e0f2a4c6b8d0e2f4a6c8b0d2e4f6a8c0b2d4' ? ${JSON.stringify(detail)} : full }), 220);
      } else if (msg.t === 'commit_diff') {
        setTimeout(() => this.emit({ t: 'commit_diff', id: msg.id, text: ${JSON.stringify(diffText)}, truncated: false }), 70);
      } else if (msg.t === 'git_state_set') {
        // Панель Git запоминает открытость — в ролике это не нужно.
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
  }
  window.WebSocket = FakeSocket;
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) =>
    String(url) === '/api/me'
      ? Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: '25.17' }), {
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

// ---------------------------------------------------------------- браузер

fs.mkdirSync(ASSETS, { recursive: true });
fs.rmSync(WORK, { recursive: true, force: true });
fs.mkdirSync(FRAMES, { recursive: true });

async function launch() {
  try {
    return await chromium.launch();
  } catch {
    // Запасной путь: установленный Chrome, если браузеры Playwright не скачаны.
    return await chromium.launch({ channel: 'chrome' });
  }
}

const browser = await launch();

// Карточки хука и финала — обычные скриншоты страниц 1080×1920.
const meta = JSON.parse(fs.readFileSync(path.join(ROOT, 'shorts/scripts', `${SLUG}.meta.json`), 'utf8'));
const cardCtx = await browser.newContext({ viewport: { width: 1080, height: 1920 }, colorScheme: 'dark' });
const cardPage = await cardCtx.newPage();
for (const png of [meta.cards.hook, meta.cards.cta]) {
  const html = png.replace(/\.png$/, '.html');
  await cardPage.goto(`file:///${path.join(ROOT, 'shorts/cards', html).replace(/\\/g, '/')}`);
  await cardPage.waitForTimeout(400);
  await cardPage.screenshot({ path: path.join(ASSETS, png) });
  console.log(`ok    ${png}`);
}
await cardCtx.close();

const ctx = await browser.newContext({
  viewport: VIEW,
  deviceScaleFactor: SCALE,
  isMobile: true,
  hasTouch: true,
  colorScheme: 'dark',
});
const page = await ctx.newPage();
// Ошибки страницы видно сразу: молчащий таймаут в ожидании ленты иначе ни о чём не говорит.
page.on('pageerror', (e) => console.error(`pageerror: ${e.message}`));
page.on('console', (m) => {
  if (m.type() === 'error') console.error(`console: ${m.text()}`);
});
const cdp = await ctx.newCDPSession(page);

const frames = [];
let recording = false;
let grabber = null;

async function grabLoop() {
  while (recording) {
    const t = Date.now() / 1000;
    try {
      const shot = await cdp.send('Page.captureScreenshot', { format: 'jpeg', quality: 95, fromSurface: true });
      frames.push({ t, data: shot.data });
    } catch {
      break;
    }
    await new Promise((r) => setTimeout(r, 15));
  }
}

const marks = {};
const mark = (name) => {
  marks[name] = Number((Date.now() / 1000).toFixed(3));
};

async function probe(name) {
  if (!PROBE) return;
  const shot = await cdp.send('Page.captureScreenshot', { format: 'png', fromSurface: true });
  fs.writeFileSync(path.join(WORK, `probe-${name}.png`), Buffer.from(shot.data, 'base64'));
  console.log(`ok    probe-${name}.png`);
}

// Кружок «касания»: курсора в записи нет, а нажатие должно быть видно.
const ripple = (x, y) =>
  page.evaluate(
    ({ x, y }) => {
      document.querySelector('#tap')?.remove();
      const d = document.createElement('div');
      d.id = 'tap';
      d.style.cssText = `position:fixed;left:${x}px;top:${y}px;width:0;height:0;z-index:99999;pointer-events:none;`;
      d.innerHTML =
        '<span style="position:absolute;left:-36px;top:-36px;width:72px;height:72px;border-radius:50%;' +
        'background:rgba(110,160,255,.30);border:2px solid rgba(110,160,255,.95);' +
        'animation:tapRing .6s ease-out forwards"></span>';
      if (!document.getElementById('tap-style')) {
        const st = document.createElement('style');
        st.id = 'tap-style';
        st.textContent = '@keyframes tapRing{from{transform:scale(.3);opacity:.95}to{transform:scale(1.3);opacity:0}}';
        document.head.append(st);
      }
      document.body.append(d);
    },
    { x, y },
  );

// Нажатие: касание в центр элемента. Событие шлём прямо элементу: при явном
// масштабе устройства Chromium считает координаты Input в пикселях кадра, и
// палец по координатам бьёт мимо (нижнюю панель так не нажать). Кружок
// «касания» рисуется отдельно, интерфейс реагирует на тот же `click`.
async function tap(selector, hold = 260) {
  const loc = typeof selector === 'string' ? page.locator(selector).first() : selector;
  let box = await loc.boundingBox();
  if (!box) throw new Error(`не нашёл ${selector}`);
  await ripple(box.x + box.width / 2, box.y + box.height / 2);
  await page.waitForTimeout(hold);
  // Шапка перерисовывается, пока грузится сессия: к моменту нажатия элемент
  // мог переехать — берём его заново.
  if (!(await loc.boundingBox())) throw new Error(`${selector} пропал до нажатия`);
  await loc.evaluate((el) => el.click());
}

// Свайп — прокрутка содержимого под пальцем. Координаты тоже умножаются на
// масштаб устройства: Input понимает их как пиксели кадра.
async function swipe(x1, y1, x2, y2, steps = 10) {
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: x1 * SCALE, y: y1 * SCALE }] });
  for (let i = 1; i <= steps; i++) {
    const x = x1 + ((x2 - x1) * i) / steps;
    const y = y1 + ((y2 - y1) * i) / steps;
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: x * SCALE, y: y * SCALE }] });
    await page.waitForTimeout(16);
  }
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
}

try {
  await cdp.send('Page.enable');
  // Явно включаем масштаб устройства: без этого снимок выходит в CSS-пикселях,
  // а контекст с deviceScaleFactor 2.5 после этого путает координаты нажатий.
  // Поэтому нажатия шлём через Input напрямую (см. tap).
  await cdp.send('Emulation.setDeviceMetricsOverride', {
    width: VIEW.width,
    height: VIEW.height,
    deviceScaleFactor: SCALE,
    mobile: true,
  });
  await page.goto(pageUrl);
  await page.waitForSelector('#sessions .session');
  await page.waitForTimeout(300);

  recording = true;
  grabber = grabLoop();
  await page.waitForTimeout(200);

  // Сессия проекта: у неё есть репозиторий, значит есть и панель Git. Список
  // дорисовывается после рукопожатия — нажатие повторяем, если лента не встала.
  for (let attempt = 1; ; attempt++) {
    await tap('#sessions .session');
    try {
      await page.waitForFunction((count) => document.querySelectorAll('#feed .item').length >= count, before.length, { timeout: 5000 });
      break;
    } catch (e) {
      if (attempt >= 3) throw e;
    }
  }
  await page.waitForTimeout(900);

  // Панель Git открывается кнопкой в шапке — под лентой, как в IDEA.
  for (let attempt = 1; ; attempt++) {
    const hidden = await page.evaluate(() => document.querySelector('#git-view').hidden);
    if (hidden) await tap('#git-btn');
    try {
      await page.waitForFunction(
        () => !document.querySelector('#git-view').hidden && document.querySelectorAll('#git-body .git-commit').length > 0,
        null,
        { timeout: 5000 },
      );
      break;
    } catch (e) {
      if (attempt >= 3) throw e;
    }
  }
  await page.waitForTimeout(900);

  // Титр закрывает верх ленты: сдвигаем ленту так, чтобы под полосой начиналось
  // целое сообщение, а не обрезанная строка. Край полосы — 142 + 250 в кадре,
  // то есть 157 CSS-пикселей записи.
  await page.evaluate(() => {
    const feed = document.querySelector('#feed');
    const edge = 157;
    const above = [...feed.querySelectorAll('.item')]
      .map((el) => el.getBoundingClientRect())
      .filter((r) => r.top < edge)
      .sort((a, b) => b.top - a.top)[0];
    if (above) feed.scrollTop -= edge - above.top;
  });
  await page.waitForTimeout(300);
  mark('list');
  // Реплика про граф длиннее одного взгляда: список держим на экране, пока она
  // не закончится (3.6 с), — титр и голос идут вместе.
  await page.waitForTimeout(3800);
  await probe('list');

  // Фильтр по ветке: меню Branch, выбор feat/limits.
  await tap('#git-branch-filter');
  await page.waitForFunction(() => {
    const items = [...document.querySelectorAll('.git-menu .git-menu-item')];
    return !document.querySelector('.git-menu[hidden]') && items.some((b) => b.textContent.includes('feat/limits'));
  });
  mark('menu');
  await page.waitForTimeout(1500);
  await probe('menu');

  await tap(page.locator('.git-menu .git-menu-item', { hasText: 'feat/limits' }).first());
  await page.waitForTimeout(1200);
  mark('filtered');
  await page.waitForTimeout(1800);
  await probe('filtered');

  // Коммит: подробности поверх списка — сообщение, автор и файлы. Нажимаем
  // строку по хешу: подробности открываются только у коммита с файлами.
  const commitRow = `.git-commit[data-hash="${C.f4}"]`;
  for (let attempt = 1; ; attempt++) {
    await tap(commitRow);
    try {
      await page.waitForSelector('#git-detail:not([hidden]) .git-file', { timeout: 5000 });
      break;
    } catch (e) {
      if (attempt >= 3) throw e;
    }
  }
  await page.waitForTimeout(500);
  mark('commit');
  await page.waitForTimeout(700);
  await probe('commit');

  // Файлы коммита лежат под сообщением и автором: прокручиваем подробности —
  // так в кадре они оказываются на большей части бита.
  const fileRow = '.git-file[data-path="crates/server/static/app.git.js"]';
  const showFileRow = () =>
    page.evaluate((sel) => {
      const body = document.querySelector('#git-detail-body');
      if (!body) return;
      // Верх списка файлов — к верхнему краю подробностей: иначе над ним
      // остаётся обрезанная строка заголовка «4 файла».
      const head = body.querySelector('.git-files-head');
      if (head) body.scrollTop += head.getBoundingClientRect().top - body.getBoundingClientRect().top - 2;
      const row = body.querySelector(sel);
      if (!row) return;
      const r = row.getBoundingClientRect();
      const b = body.getBoundingClientRect();
      if (r.bottom > b.bottom) body.scrollTop += r.bottom - b.bottom + 8;
    }, fileRow);
  await swipe(216, 730, 216, 560);
  await page.waitForTimeout(500);
  // Инерция свайпа уводит список по-разному: доводим строку до видимой части.
  await showFileRow();
  await page.waitForTimeout(2000);
  await probe('commit-files');

  // Патч файла: цветной дифф на весь экран. Строка бывает у края кадра —
  // повторяем, если касание не открыло дифф.
  let opened = false;
  for (let attempt = 1; attempt <= 3 && !opened; attempt++) {
    await tap(fileRow);
    try {
      await page.waitForSelector('.diff-code', { timeout: 4000 });
      opened = true;
    } catch {
      await showFileRow();
    }
  }
  if (!opened) throw new Error('патч файла не открылся');
  // Бит патча начинается тогда, когда дифф уже виден: титр не должен обещать
  // его раньше кадра.
  mark('patch');
  await page.waitForTimeout(500);
  // Панель истории больше не нужна: патч занимает кадр целиком.
  await tap('#git-close');
  await page.waitForTimeout(2600);
  await probe('patch');

  mark('end');
  await page.waitForTimeout(600);
  recording = false;
  await grabber;
} finally {
  recording = false;
  await ctx.close();
  await browser.close();
  server.close();
}

// Кадры сняты с разным шагом, поэтому видео собираем через concat
// с длительностями: кадр держится до следующего.
if (frames.length < 10) throw new Error(`слишком мало кадров: ${frames.length}`);

frames.forEach((f, i) => {
  f.file = `f${String(i + 1).padStart(5, '0')}.jpg`;
  fs.writeFileSync(path.join(FRAMES, f.file), Buffer.from(f.data, 'base64'));
  delete f.data;
});

const first = frames[0].t;
const span = marks.end - first + 0.25; // доводим видео до последней метки
const lines = [];
for (let i = 0; i < frames.length; i++) {
  const start = frames[i].t - first;
  const next = i + 1 < frames.length ? frames[i + 1].t - first : span;
  const dur = Math.max(1 / 60, next - start);
  lines.push(`file '${frames[i].file}'`);
  lines.push(`duration ${dur.toFixed(4)}`);
}
// Последняя длительность учитывается, только если за ней есть ещё запись.
lines.push(`file '${frames[frames.length - 1].file}'`);
lines.push(`file '${frames[frames.length - 1].file}'`);
fs.writeFileSync(path.join(FRAMES, 'list.txt'), lines.join('\n'), 'utf8');

execFileSync(
  'ffmpeg',
  [
    '-y', '-loglevel', 'error',
    '-f', 'concat', '-safe', '0', '-i', path.join(FRAMES, 'list.txt'),
    '-fps_mode', 'vfr', '-pix_fmt', 'yuv420p',
    '-c:v', 'libx264', '-preset', 'medium', '-crf', '16',
    path.join(WORK, 'take.mp4'),
  ],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);

// Метки — в секундах от первого кадра: по ним сборка ставит титры и озвучку.
const rel = {};
for (const [k, v] of Object.entries(marks)) rel[k] = Number((v - first).toFixed(3));
const duration = Number(
  execFileSync('ffprobe', ['-v', 'error', '-show_entries', 'format=duration', '-of', 'default=nw=1:nk=1', path.join(WORK, 'take.mp4')])
    .toString()
    .trim(),
);

fs.writeFileSync(
  path.join(WORK, 'marks.json'),
  JSON.stringify({ duration: Number(duration.toFixed(2)), frames: frames.length, marks: rel }, null, 2),
  'utf8',
);

fs.rmSync(FRAMES, { recursive: true, force: true });
console.log(`ok    take.mp4 — ${duration.toFixed(2)} с, ${frames.length} кадров`);
console.log(`ok    метки: ${Object.entries(rel).map(([k, v]) => `${k} ${v}`).join(', ')}`);
