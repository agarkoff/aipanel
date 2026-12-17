// Проверка списка сессий в настоящем браузере: index.html, style.css и части
// панели берутся из crates/server/static, а сервер и агент заменены заглушкой
// (WebSocket и /api/me подменяются до загрузки панели). Тест смотрит на порядок
// строк: сессии одного каталога собраны в проекты и не меняются местами от
// нового времени активности, закреплённые стоят выше проектов, а обновление
// списка переиспользует узлы и не выбивает поле правки имени.
//
// Запуск: node tests/ui/sessions.mjs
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
  console.log('Chrome не найден: тест списка сессий пропущен (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- данные списка

const now = Date.now();
const HOUR = 3600e3;

// Порядок как у агента: по последней активности, самая свежая сверху.
// Две сессии живут в одном каталоге — это один проект.
const WORK = 'C:\\work\\api';
const DOCS = 'C:\\work\\docs';
const sessions = () => [
  { key: 'opencode:a', tool: 'opencode', title: 'Бегунок', cwd: WORK, status: 'busy', live: true, updated_at: now, delivery: 'api' },
  { key: 'opencode:b', tool: 'opencode', title: 'Второй', cwd: WORK, status: 'busy', live: true, updated_at: now - 1000, delivery: 'api' },
  { key: 'opencode:w', tool: 'opencode', title: 'Спросит', cwd: DOCS, status: 'waiting', live: true, updated_at: now - 2000, delivery: 'api' },
  { key: 'claude:i', tool: 'claude', title: 'Спит', cwd: DOCS, status: 'idle', live: true, updated_at: now - 3 * HOUR, delivery: 'console' },
  { key: 'claude:s', tool: 'claude', title: 'Старая', cwd: DOCS, status: 'stopped', live: false, updated_at: now - 4 * HOUR, delivery: 'none' },
];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  // Заглушка агента хранит состояние списка (закреплённые и свёрнутые проекты)
  // за панель: в жизни это файл list.json на машине агента, здесь sessionStorage,
  // чтобы состояние переживало перезагрузку страницы.
  const state = JSON.parse(sessionStorage.getItem('aipanel-test-list') || '{"pins":[],"closed":[],"collapsed":[]}');
  state.pins = state.pins || [];
  state.closed = state.closed || [];
  state.collapsed = state.collapsed || [];
  // Ширина списка сессий: её тоже помнит агент, как и закрепы.
  state.width = state.width || 0;
  const save = () => sessionStorage.setItem('aipanel-test-list', JSON.stringify(state));
  let sessions = [];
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
      if (msg.t === 'pin_session') {
        state.pins = msg.on
          ? [msg.session, ...state.pins.filter((k) => k !== msg.session)]
          : state.pins.filter((k) => k !== msg.session);
      } else if (msg.t === 'collapse_project') {
        state.closed = msg.on
          ? [...state.closed.filter((k) => k !== msg.project), msg.project]
          : state.closed.filter((k) => k !== msg.project);
      } else if (msg.t === 'collapse_session') {
        state.collapsed = msg.on
          ? [...state.collapsed.filter((k) => k !== msg.session), msg.session]
          : state.collapsed.filter((k) => k !== msg.session);
      } else if (msg.t === 'list_width') {
        state.width = msg.width;
      } else if (msg.t === 'move') {
        // Переезд сессии в другой каталог: у настоящего opencode меняется её
        // location.directory, и следующий список приходит уже с новым местом.
        const moved = sessions.find((s) => s.key === msg.session);
        if (moved) moved.cwd = msg.cwd;
        window.__moves.push({ session: msg.session, cwd: msg.cwd });
        this.emit({ t: 'result', id: msg.id, ok: true });
        save();
        this.emitAgents();
        return;
      } else if (msg.t === 'delete') {
        // Удаление убирает сессию из списка; ответ приходит уже после того, как
        // панель запомнила номер команды, — как у настоящего агента.
        sessions = sessions.filter((s) => s.key !== msg.session);
        setTimeout(() => {
          this.emit({ t: 'result', id: msg.id, ok: true });
          this.emitAgents();
        }, 0);
        return;
      } else {
        return;
      }
      save();
      this.emitAgents();
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
    emitAgents() {
      this.emit({
        t: 'agents',
        list_width: state.width,
        agents: [
          { name: 'pc', online: true, os: 'win', version: window.__agentVersion || '25.54.0', limits: window.__limits, sessions, pins: state.pins, closed: state.closed, collapsed: state.collapsed },
        ],
      });
    }
  }
  window.WebSocket = FakeSocket;
  // Список агента целиком: тест подменяет его между проверками.
  window.__send = (list) => {
    sessions = list;
    window.__socket.emitAgents();
  };
  window.__moves = [];
  window.__state = state;
  // Остаток лимитов подписки, как его присылает агент: тест подменяет его сам.
  window.__limits = [];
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

// Список так, как его видно: закреплённые строки, проекты и строки внутри них.
const view = `(() => {
  const pinned = [];
  const projects = [];
  let current = null;
  for (const node of document.getElementById('sessions').children) {
    if (node.classList.contains('list-group')) {
      current = null;
      continue;
    }
    if (node.classList.contains('project')) {
      current = {
        name: node.querySelector('.project-name').textContent,
        expanded: node.querySelector('.project-main').getAttribute('aria-expanded'),
        count: node.querySelector('.project-count').textContent,
        rows: [],
      };
      projects.push(current);
      continue;
    }
    if (node.classList.contains('session-row')) {
      const name = node.querySelector('.name').textContent;
      if (current) current.rows.push(name);
      else pinned.push(name);
    }
  }
  return {
    pinned,
    projects,
    marked: [...document.querySelectorAll('#sessions .session-row')].filter((r) => r.dataset.mark === 'keep').length,
  };
})()`;

const sendList = (list) => evaluate(`window.__send(${JSON.stringify(list)})`);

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
  await sendList(sessions());
  const ready = await waitFor(`document.querySelectorAll('#sessions .session-row').length === 5`);
  check('список сессий отрисован', ready);

  const first = await evaluate(view);
  const firstProject = (name) => first.projects.find((p) => p.name === name);
  check(
    'каталоги стали проектами: места выданы по активности',
    first.projects.map((p) => p.name).join(',') === 'api,docs',
    first.projects,
  );
  check(
    'внутри проекта ждущая сверху, затем по активности',
    JSON.stringify(firstProject('docs').rows) === JSON.stringify(['Спросит', 'Спит', 'Старая']) &&
      JSON.stringify(firstProject('api').rows) === JSON.stringify(['Бегунок', 'Второй']),
    first.projects,
  );
  check(
    'проекты раскрыты и показывают число сессий',
    first.projects.every((p) => p.expanded === 'true') &&
      firstProject('docs').count === '3' &&
      firstProject('api').count === '2',
    first.projects,
  );
  check(
    'значок раскрытия нарисован, а не набран текстом',
    await evaluate(
      `[...document.querySelectorAll('#sessions .project-toggle')].every((t) => t.querySelectorAll('svg path').length === 2)`,
    ),
  );

  // Плюсик справа от имени проекта открывает «Новую сессию» с каталогом этого
  // проекта, а не открытой сессии, и сам проект при этом не сворачивает.
  const plus = await evaluate(`(() => {
    const project = [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'api');
    const btn = project.querySelector('.project-new');
    const drawn = btn.querySelectorAll('svg path').length;
    btn.click();
    return {
      drawn,
      open: document.getElementById('launch').open,
      agent: document.getElementById('launch-agent').value,
      cwd: document.getElementById('launch-cwd').value,
      expanded: project.querySelector('.project-main').getAttribute('aria-expanded'),
    };
  })()`);
  check(
    'плюсик у проекта запускает сессию в его каталоге',
    plus.drawn === 2 && plus.open && plus.agent === 'pc' && plus.cwd === WORK && plus.expanded === 'true',
    plus,
  );
  await evaluate(`document.getElementById('launch').close()`);

  // Кнопки закрепа, закрытия и удаления стоят во второй строке: время первой
  // строки не должно под них заходить, а сами кнопки идут по порядку.
  const layout = await evaluate(`(() => {
    const row = document.querySelector('#sessions .session-row');
    const when = row.querySelector('.when').getBoundingClientRect();
    const pin = row.querySelector('.session-pin').getBoundingClientRect();
    const close = row.querySelector('.session-close').getBoundingClientRect();
    const del = row.querySelector('.session-delete').getBoundingClientRect();
    const meta = row.querySelector('.meta').getBoundingClientRect();
    const metaPad = parseFloat(getComputedStyle(row.querySelector('.meta')).paddingRight);
    const order = [...row.children].map((n) => n.className);
    return {
      whenBottom: Math.round(when.bottom),
      pinTop: Math.round(pin.top),
      pinRight: Math.round(pin.right),
      closeLeft: Math.round(close.left),
      delLeft: Math.round(del.left),
      metaTextRight: Math.round(meta.right - metaPad),
      pinLeft: Math.round(pin.left),
      order,
    };
  })()`);
  check('время сессии выше кнопок второй строки', layout.whenBottom <= layout.pinTop, layout);
  check(
    'кнопки строки идут по порядку: закрепить, закрыть, удалить',
    layout.pinRight <= layout.closeLeft && layout.pinRight <= layout.delLeft && layout.closeLeft < layout.delLeft,
    layout,
  );
  check('подпись строки не заходит под кнопки', layout.metaTextRight <= layout.pinLeft, layout);

  // Скрепка не ждёт наведения на строку: она и метка состояния, и кнопка,
  // поэтому видна всегда и только подсвечивается под курсором.
  const pinIdle = await evaluate(
    `getComputedStyle(document.querySelector('#sessions .session-pin')).opacity`,
  );
  check('скрепка видна без наведения на строку', Number(pinIdle) > 0.2, { opacity: pinIdle });

  // Длинный проект: сразу видно только пять строк, под ними — невысокая строка
  // с шевроном вниз. Она догружает следующую пятёрку, поиск показывает все
  // совпадения, а свёрнутый и снова раскрытый проект начинается снова с пяти.
  const crowded = [...sessions()];
  for (let i = 0; i < 7; i++) {
    crowded.push({
      key: `opencode:x${i}`,
      tool: 'opencode',
      title: `Свежая ${i + 1}`,
      cwd: WORK,
      status: 'idle',
      live: true,
      updated_at: now - (5 + i) * HOUR,
      delivery: 'api',
    });
  }
  await sendList(crowded);
  await waitFor(`document.querySelectorAll('#sessions .session-row').length === 8`);
  const capped = await evaluate(view);
  const cappedApi = capped.projects.find((p) => p.name === 'api');
  check(
    'в проекте сразу видно не больше пяти сессий',
    cappedApi && cappedApi.rows.length === 5 && cappedApi.count === '9',
    capped.projects,
  );
  const more = await evaluate(`(() => {
    const node = document.querySelector('#sessions .project-more');
    const row = document.querySelector('#sessions .session-row');
    return node && {
      text: node.textContent,
      chevron: node.querySelectorAll('svg path').length,
      height: Math.round(node.getBoundingClientRect().height),
      rowHeight: Math.round(row.getBoundingClientRect().height),
    };
  })()`);
  check(
    'под пятой строкой — короткая строка с шевроном вниз',
    !!more && more.chevron === 1 && more.text.includes('4') && more.height < more.rowHeight,
    more,
  );

  // Поиск не прячет найденное за «Ещё»: совпадения в проекте видны все.
  await evaluate(`(() => {
    const f = document.getElementById('filter');
    f.value = 'Свежая';
    f.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);
  await sleep(80);
  const found = await evaluate(view);
  const foundApi = found.projects.find((p) => p.name === 'api');
  check(
    'поиск показывает все найденные сессии проекта',
    foundApi && foundApi.rows.length === 7 && !(await evaluate(`!!document.querySelector('#sessions .project-more')`)),
    found.projects,
  );
  await evaluate(`(() => {
    const f = document.getElementById('filter');
    f.value = '';
    f.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);
  await sleep(80);

  // Шеврон догружает остальные строки проекта, и «Ещё» пропадает.
  await evaluate(`document.querySelector('#sessions .project-more').click()`);
  await sleep(80);
  const loaded = await evaluate(view);
  const loadedApi = loaded.projects.find((p) => p.name === 'api');
  check(
    'шеврон догружает остальные сессии проекта',
    loadedApi && loadedApi.rows.length === 9 && !(await evaluate(`!!document.querySelector('#sessions .project-more')`)),
    loaded.projects,
  );

  // Свернули и раскрыли — проект снова показывает первые пять.
  await evaluate(`(() => {
    [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'api').click();
  })()`);
  await sleep(60);
  await evaluate(`(() => {
    [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'api').click();
  })()`);
  await sleep(60);
  const reopened = await evaluate(view);
  check(
    'после сворачивания проект снова показывает пять строк',
    reopened.projects.find((p) => p.name === 'api').rows.length === 5 &&
      (await evaluate(`!!document.querySelector('#sessions .project-more')`)),
    reopened.projects,
  );
  await sendList(sessions());
  await waitFor(`document.querySelectorAll('#sessions .session-row').length === 5`);

  // Агент присылает новый порядок: у «Второго» последняя активность стала свежее.
  // Места внутри проекта уже выданы, поэтому строки не переставляются.
  await evaluate(`document.querySelectorAll('#sessions .session-row')[1].dataset.mark = 'keep'`);
  const churn = sessions().map((s) => ({ ...s }));
  churn[0].updated_at = now - 5000;
  churn[1].updated_at = now + 5000;
  await sendList(churn);
  await sleep(120);
  const second = await evaluate(view);
  check(
    'работающие сессии не меняются местами от нового времени активности',
    JSON.stringify(second.projects) === JSON.stringify(first.projects),
    second.projects,
  );
  check('строка переиспользована, а не создана заново', second.marked === 1, second);

  // Название открытой сессии правится на месте: обновление списка не должно
  // выбить поле из строки, иначе набираемое имя пропадёт.
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Бегунок');
    row.querySelector('.session').click();
  })()`);
  await sleep(150);
  check(
    'после выбора сессии в списке курсор в поле ввода',
    await evaluate(`document.activeElement === document.getElementById('text')`),
  );
  await evaluate(`[...document.querySelectorAll('#sessions .name')]
    .find((n) => n.textContent === 'Бегунок').click()`);
  await sleep(100);
  const editing = await evaluate(`!!document.querySelector('#sessions .rename-list')`);
  await sendList(churn);
  await sleep(120);
  const kept = await evaluate(`!!document.querySelector('#sessions .rename-list')`);
  check('обновление списка не выбивает поле правки имени', editing && kept, { editing, kept });
  await evaluate(`document.querySelector('#sessions .rename-list')
    .dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
  await sleep(120);

  // Сворачивание: плюсик на заголовке проекта прячет его строки и запоминается.
  await evaluate(`(() => {
    [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'api').click();
  })()`);
  await sleep(80);
  const collapsed = await evaluate(view);
  const collapsedApi = collapsed.projects.find((p) => p.name === 'api');
  check(
    'свёрнутый проект прячет свои строки',
    collapsedApi.expanded === 'false' && collapsedApi.rows.length === 0,
    collapsed.projects,
  );
  check(
    'свёрнутость сохранена у агента',
    await evaluate(`window.__state.closed.length === 1`),
  );

  // Обновление списка от агента не раскрывает свёрнутый проект обратно.
  await sendList(churn);
  await sleep(120);
  const stillCollapsed = await evaluate(view);
  check(
    'свёрнутый проект остаётся свёрнутым',
    stillCollapsed.projects.find((p) => p.name === 'api').expanded === 'false',
    stillCollapsed.projects,
  );

  // Закрепление: строка уходит из проекта в блок «Закреплённые» наверху, чтобы
  // её было видно всегда, в том числе когда проект свёрнут.
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Спит');
    row.querySelector('.session-pin').click();
  })()`);
  await sleep(80);
  const pinnedState = await evaluate(view);
  const docsPinned = pinnedState.projects.find((p) => p.name === 'docs');
  check(
    'закреплённая сессия уходит наверх и не повторяется в проекте',
    JSON.stringify(pinnedState.pinned) === JSON.stringify(['Спит']) && !docsPinned.rows.includes('Спит'),
    pinnedState,
  );
  check(
    'счётчик проекта считает и закреплённую сессию',
    docsPinned.count === '3',
    docsPinned,
  );
  check(
    'кнопка закрепа помечает сессию',
    await evaluate(`!!document.querySelector('#sessions .session-pin.on[aria-pressed="true"]')`),
  );
  check('закреп сохранён у агента', await evaluate(`window.__state.pins.includes('claude:i')`));

  // Сворачиваем проект с закреплённой: наверху она остаётся, строки проекта прячутся.
  await evaluate(`(() => {
    [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'docs').click();
  })()`);
  await sleep(80);
  const collapsedDocs = await evaluate(view);
  check(
    'в свёрнутом проекте закреплённая тоже видна',
    collapsedDocs.projects.find((p) => p.name === 'docs').expanded === 'false' &&
      JSON.stringify(collapsedDocs.pinned) === JSON.stringify(['Спит']),
    collapsedDocs,
  );

  // Раскрываем обратно: закреплённая остаётся наверху, в проекте её нет.
  await evaluate(`(() => {
    [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'docs').click();
  })()`);
  await sleep(80);
  const expandedDocs = await evaluate(view);
  check(
    'после раскрытия проекта закреплённая остаётся наверху',
    JSON.stringify(expandedDocs.pinned) === JSON.stringify(['Спит']) &&
      !expandedDocs.projects.find((p) => p.name === 'docs').rows.includes('Спит'),
    expandedDocs,
  );

  // Сессия начинает ждать ответа — её свёрнутый проект раскрывается сам, но
  // остаётся на своём месте: список не перетасовывается под курсором.
  await evaluate(`(() => {
    [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'docs').click();
  })()`);
  await sleep(80);
  const beforeAsk = await evaluate(view);
  const ask = churn.map((s) => ({ ...s }));
  ask[4].status = 'waiting';
  await sendList(ask);
  await sleep(120);
  const revealed = await evaluate(view);
  const docs = revealed.projects.find((p) => p.name === 'docs');
  check('проект раскрывается, когда в нём появился вопрос', docs.expanded === 'true', revealed.projects);
  check(
    'проект с вопросом остаётся на своём месте',
    revealed.projects.map((p) => p.name).join(',') ===
      beforeAsk.projects.map((p) => p.name).join(','),
    { before: beforeAsk.projects.map((p) => p.name), after: revealed.projects.map((p) => p.name) },
  );

  // Свежая загрузка без адреса открытой сессии: в адресе (`#agent=…`) она бы
  // снова открылась и раскрыла свой проект — это не про состояние списка.
  // Перед ней сворачиваем проект, в котором уже есть ждущая сессия: при загрузке
  // он не должен раскрыться сам.
  await evaluate(`(() => {
    [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'docs').click();
  })()`);
  await sleep(120);
  await send('Page.navigate', { url: pageUrl });
  await waitFor(`!!window.__socket && !!document.getElementById('sessions')`, 8000);
  await sendList(sessions());
  await waitFor(`document.querySelectorAll('#sessions .project').length === 2`, 8000);
  const reloaded = await evaluate(view);
  check(
    'закреп и свёрнутый проект приходят после перезагрузки',
    JSON.stringify(reloaded.pinned) === JSON.stringify(['Спит']) &&
      reloaded.projects.find((p) => p.name === 'api').expanded === 'false',
    reloaded,
  );
  check(
    'уже ждущая сессия не раскрывает свёрнутый проект при загрузке',
    reloaded.projects.find((p) => p.name === 'docs').expanded === 'false',
    reloaded.projects,
  );

  // Раскрываем проект, чтобы после открепления строка вернулась на видное место.
  await evaluate(`(() => {
    [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'docs').click();
  })()`);
  await sleep(120);

  // Открепление: строка возвращается в свой проект.
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Спит');
    row.querySelector('.session-pin').click();
  })()`);
  await sleep(80);
  const unpinned = await evaluate(view);
  check(
    'после открепления строка вернулась в проект',
    unpinned.pinned.length === 0 &&
      unpinned.projects.find((p) => p.name === 'docs').rows.includes('Спит'),
    unpinned,
  );
  check(
    'закреп убран из хранилища агента',
    await evaluate(`window.__state.pins.length === 0`),
  );

  // Перенос строки в другой проект: у opencode сессия меняет каталог, а с ним и
  // проект в списке. На компьютере перенос начинается движением мыши.
  await evaluate(`sessionStorage.removeItem('aipanel-test-list')`);
  await send('Page.navigate', { url: pageUrl });
  await waitFor(`!!window.__socket && !!document.getElementById('sessions')`, 8000);
  await sendList(sessions());
  await waitFor(`document.querySelectorAll('#sessions .project').length === 2`, 8000);

  const dragBox = await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Бегунок');
    const project = [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'docs');
    const from = row.getBoundingClientRect();
    const to = project.getBoundingClientRect();
    return {
      x1: Math.round(from.left + from.width / 2),
      y1: Math.round(from.top + from.height / 2),
      x2: Math.round(to.left + to.width / 2),
      y2: Math.round(to.top + to.height / 2),
    };
  })()`);
  const mouse = (type, x, y, buttons) =>
    send('Input.dispatchMouseEvent', { type, x, y, button: 'left', buttons, clickCount: 1 });
  await mouse('mousePressed', dragBox.x1, dragBox.y1, 0);
  await mouse('mouseMoved', dragBox.x1 + 24, dragBox.y1 + 8, 1);
  await mouse('mouseMoved', dragBox.x2, dragBox.y2, 1);
  await sleep(80);
  const carrying = await evaluate(`({
    ghost: !!document.querySelector('.drag-ghost'),
    target: !!document.querySelector('#sessions .project.drop-target'),
  })`);
  check('при переносе видна копия строки и подсвечен проект', carrying.ghost && carrying.target, carrying);
  await mouse('mouseReleased', dragBox.x2, dragBox.y2, 0);
  await sleep(250);
  const moves = await evaluate(`window.__moves`);
  check(
    'строка, брошенная на проект, переезжает в его каталог',
    moves.length === 1 && moves[0].session === 'opencode:a' && moves[0].cwd === DOCS,
    moves,
  );
  const movedView = await evaluate(view);
  const docsAfter = movedView.projects.find((p) => p.name === 'docs');
  check(
    'переехавшая сессия видна в новом проекте',
    !!docsAfter && docsAfter.rows.includes('Бегунок'),
    movedView.projects,
  );

  // Строка другой сессии целью не считается: перенос — это смена каталога, а не
  // передача задачи соседней сессии. Бросок на неё ничего не делает.
  const rowBox = await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Спросит');
    const target = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Второй');
    const from = row.getBoundingClientRect();
    const to = target.getBoundingClientRect();
    return {
      x1: Math.round(from.left + from.width / 2),
      y1: Math.round(from.top + from.height / 2),
      x2: Math.round(to.left + to.width / 2),
      y2: Math.round(to.top + to.height / 2),
    };
  })()`);
  await mouse('mousePressed', rowBox.x1, rowBox.y1, 0);
  await mouse('mouseMoved', rowBox.x1 + 24, rowBox.y1 + 8, 1);
  await mouse('mouseMoved', rowBox.x2, rowBox.y2, 1);
  await sleep(80);
  const rowHover = await evaluate(`!!document.querySelector('#sessions .session-row.drop-target')`);
  await mouse('mouseReleased', rowBox.x2, rowBox.y2, 0);
  await sleep(200);
  check(
    'строка другой сессии не цель переноса',
    !rowHover && (await evaluate(`window.__moves.length`)) === 1,
    { rowHover, moves: await evaluate(`window.__moves`) },
  );

  // Claude Code так не умеет: его переписка привязана к каталогу проекта. Панель
  // говорит об этом сразу, а не после ответа агента.
  const claudeBox = await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Спит');
    const project = [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'api');
    const from = row.getBoundingClientRect();
    const to = project.getBoundingClientRect();
    return {
      x1: Math.round(from.left + from.width / 2),
      y1: Math.round(from.top + from.height / 2),
      x2: Math.round(to.left + to.width / 2),
      y2: Math.round(to.top + to.height / 2),
    };
  })()`);
  await mouse('mousePressed', claudeBox.x1, claudeBox.y1, 0);
  await mouse('mouseMoved', claudeBox.x1 + 24, claudeBox.y1 + 8, 1);
  await mouse('mouseMoved', claudeBox.x2, claudeBox.y2, 1);
  await sleep(80);
  const refused = await evaluate(`({
    ghost: !!document.querySelector('.drag-ghost'),
    hint: document.getElementById('hint-list').textContent,
  })`);
  await mouse('mouseReleased', claudeBox.x2, claudeBox.y2, 0);
  await sleep(120);
  check(
    'сессию Claude Code перенести нельзя — сказано почему',
    !refused.ghost && refused.hint.includes('opencode'),
    refused,
  );
  check('для Claude Code команда агенту не уходит', (await evaluate(`window.__moves.length`)) === 1);

  // Агент ниже минимальной версии (24): панель один раз просит обновиться, но
  // команды, которые такой агент знает, работают как обычно — перенос не
  // блокируется.
  await evaluate(`window.__agentVersion = '20.17.0'`);
  await sendList(sessions());
  const oldNotice = await waitFor(
    `(document.getElementById('hint-list').textContent || '').includes('устарел')`,
  );
  const oldWho = await evaluate(`document.getElementById('user').textContent`);
  check('агент ниже минимума — подсказка обновиться', oldNotice, oldNotice);
  check('в шапке версия устаревшего агента помечена', oldWho.includes('20.17!'), oldWho);
  await waitFor(`document.querySelectorAll('#sessions .project').length === 2`);
  const oldBox = await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Спросит');
    const from = row.getBoundingClientRect();
    return {
      x1: Math.round(from.left + from.width / 2),
      y1: Math.round(from.top + from.height / 2),
    };
  })()`);
  await mouse('mousePressed', oldBox.x1, oldBox.y1, 0);
  await mouse('mouseMoved', oldBox.x1 + 24, oldBox.y1 + 8, 1);
  await sleep(80);
  const oldGhost = await evaluate(`!!document.querySelector('.drag-ghost')`);
  await mouse('mouseReleased', oldBox.x1, oldBox.y1, 0);
  await sleep(120);
  check('агент ниже минимума перенос не блокирует', oldGhost);
  await evaluate(`window.__agentVersion = '25.54.0'`);
  await sendList(sessions());
  await sleep(80);

  // Ширину списка тянут за правый край — как у панели файлов и Git. Ширина
  // одна на пользователя, поэтому её помнит агент, а сервер сверяет время.
  const split = await evaluate(`(() => {
    const s = document.getElementById('sidebar-resize');
    const sidebar = document.getElementById('sidebar');
    const r = s.getBoundingClientRect();
    return {
      hidden: s.hidden,
      width: Math.round(r.width),
      cursor: getComputedStyle(s).cursor,
      edge: Math.round(r.left + r.width / 2 - sidebar.getBoundingClientRect().right),
      before: Math.round(sidebar.getBoundingClientRect().width),
    };
  })()`);
  check(
    'правый край списка — разделитель ширины',
    !split.hidden && split.width >= 5 && split.cursor === 'col-resize' && Math.abs(split.edge) <= 2,
    split,
  );

  // Край панели остаётся обычной границей: подсветки в цвет акцента нет ни при
  // наведении, ни в фокусе, ни во время перетаскивания — иначе это яркая полоса
  // во всю высоту окна.
  const stripe = await evaluate(`(() => {
    const s = document.getElementById('sidebar-resize');
    s.focus();
    const after = getComputedStyle(s, '::after');
    const line = { content: after.content, background: after.backgroundColor };
    s.blur();
    return line;
  })()`);
  check('край списка не подсвечивается синей полосой', stripe.content === 'none', stripe);

  const widened = await evaluate(`(() => {
    const s = document.getElementById('sidebar-resize');
    const sidebar = document.getElementById('sidebar');
    const r = s.getBoundingClientRect();
    const before = Math.round(sidebar.getBoundingClientRect().width);
    s.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, clientX: r.left + 3 }));
    document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: r.left + 63 }));
    document.dispatchEvent(new PointerEvent('pointerup', { bubbles: true }));
    return { before, after: Math.round(sidebar.getBoundingClientRect().width) };
  })()`);
  check('ширина списка тянется мышью', widened.after - widened.before >= 50, widened);
  check(
    'новая ширина списка ушла агенту',
    await evaluate(`window.__state.width === ${widened.after}`),
    widened,
  );

  const restoredWidth = await evaluate(`(() => {
    window.__state.width = 420;
    window.__socket.emitAgents();
    return Math.round(document.getElementById('sidebar').getBoundingClientRect().width);
  })()`);
  check('ширина списка из состояния агента применяется', restoredWidth === 420, restoredWidth);

  const keyedWidth = await evaluate(`(() => {
    const s = document.getElementById('sidebar-resize');
    const sidebar = document.getElementById('sidebar');
    const before = Math.round(sidebar.getBoundingClientRect().width);
    s.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    return { before, after: Math.round(sidebar.getBoundingClientRect().width) };
  })()`);
  check('стрелка вправо расширяет список', keyedWidth.after === keyedWidth.before + 24, keyedWidth);

  const resetWidth = await evaluate(`(() => {
    document.getElementById('sidebar-resize').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
    return {
      columns: document.getElementById('app').style.gridTemplateColumns,
      width: Math.round(document.getElementById('sidebar').getBoundingClientRect().width),
      saved: window.__state.width,
    };
  })()`);
  check(
    'двойной щелчок возвращает ширину списка по умолчанию',
    resetWidth.columns === '' && resetWidth.width === 340 && resetWidth.saved === 0,
    resetWidth,
  );

  // На телефоне перенос начинается долгим нажатием: обычное движение пальцем
  // по-прежнему прокручивает список, а горизонтальный жест удаляет строку.
  const touchBox = await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Второй');
    const project = [...document.querySelectorAll('#sessions .project')]
      .find((p) => p.querySelector('.project-name').textContent === 'docs');
    const from = row.getBoundingClientRect();
    const to = project.getBoundingClientRect();
    return {
      x1: Math.round(from.left + from.width / 2),
      y1: Math.round(from.top + from.height / 2),
      x2: Math.round(to.left + to.width / 2),
      y2: Math.round(to.top + to.height / 2),
    };
  })()`);
  await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 });
  const touchAt = (type, x, y) =>
    send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x, y }] });
  await touchAt('touchStart', touchBox.x1, touchBox.y1);
  await sleep(600);
  const holding = await evaluate(`!!document.querySelector('.drag-ghost')`);
  await touchAt('touchMove', touchBox.x2, touchBox.y2);
  await sleep(60);
  await touchAt('touchEnd', touchBox.x2, touchBox.y2);
  await sleep(250);
  const touchMoves = await evaluate(`window.__moves`);
  check('долгое нажатие пальцем тоже переносит сессию', holding && touchMoves.length === 2, {
    holding,
    moves: touchMoves,
  });

  // Телефон: зона нажатия закрепа должна быть под палец, а не 24 точки.
  await send('Emulation.setDeviceMetricsOverride', { width: 390, height: 800, deviceScaleFactor: 1, mobile: true });
  await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 });
  await sleep(250);
  const touch = await evaluate(`(() => {
    const row = document.querySelector('#sessions .session-row');
    const pin = row.querySelector('.session-pin').getBoundingClientRect();
    const when = row.querySelector('.when').getBoundingClientRect();
    return {
      width: Math.round(pin.width),
      height: Math.round(pin.height),
      pinLeft: Math.round(pin.left),
      whenRight: Math.round(when.right),
      viewport: window.innerWidth,
    };
  })()`);
  check(
    'на телефоне в кнопку закрепа легко попасть',
    touch.width >= 40 && touch.height >= 40 && touch.pinLeft >= touch.whenRight,
    touch,
  );
  check(
    'на телефоне разделителя ширины списка нет',
    await evaluate(`document.getElementById('sidebar-resize').hidden`),
  );
  await send('Emulation.setTouchEmulationEnabled', { enabled: false, maxTouchPoints: 1 });
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });

  // Лимит подписки выбран до нуля: в реестре инструмента сессия «ждёт ответа», но
  // спрашивать человека не о чем — она ждёт сброса. Точка тёмно-серая (класс
  // limit). В списке такая строка идёт после зелёных, но выше закрытых, и место
  // в очереди этого не меняет: группы важнее свежести.
  await evaluate(`(() => {
    for (const p of document.querySelectorAll('#sessions .project')) {
      if (p.querySelector('.project-main').getAttribute('aria-expanded') === 'false') p.click();
    }
  })()`);
  await evaluate(`window.__limits = []`);
  // «Спросит» больше не ждёт, а ждёт ввода — зелёная.
  const greenFirst = sessions().map((s) => ({ ...s }));
  greenFirst[2].status = 'idle';
  await sendList(greenFirst);
  await sleep(80);

  await evaluate(`window.__limits = [{
    tool: 'claude',
    title: 'Claude Code',
    meters: [{ label: 'неделя', left: 0, resets_at: Date.now() + 3600e3 }],
    updated_at: Date.now(),
  }]`);
  // «Спит» встаёт на лимит: её место в очереди свежее, чем у зелёной.
  const limitList = greenFirst.map((s) => ({ ...s }));
  limitList[3].status = 'waiting';
  await sendList(limitList);
  await sleep(120);
  // А «Старая» получает место ещё свежее — и всё равно должна остаться внизу.
  const closedFresh = limitList.map((s) => ({ ...s }));
  closedFresh[4].status = 'waiting';
  await sendList(closedFresh);
  await sleep(80);
  closedFresh[4].status = 'stopped';
  await sendList(closedFresh);
  await sleep(120);

  const limited = await evaluate(view);
  const dots = await evaluate(
    `[...document.querySelectorAll('#sessions .session-row')]
      .map((r) => [r.querySelector('.name').textContent, r.querySelector('.dot').className])`,
  );
  check(
    'ждущая лимит — после зелёных, но выше закрытых',
    JSON.stringify(limited.projects.find((p) => p.name === 'docs').rows) ===
      JSON.stringify(['Спросит', 'Спит', 'Старая']),
    limited.projects,
  );
  check(
    'точка ждущей лимит тёмно-серая, а не красная',
    dots.some(([name, cls]) => name === 'Спит' && cls === 'dot limit'),
    dots,
  );

  // Плашка в шапке говорит, чего сессия ждёт: лимита, а не ответа.
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name').textContent === 'Спит');
    row.querySelector('.session').click();
  })()`);
  await sleep(150);
  const badge = await evaluate(`(() => {
    const node = document.getElementById('status');
    return { text: node.textContent, cls: node.className, title: node.title };
  })()`);
  check(
    'плашка ждущей лимит называет сброс',
    badge.text === 'ждёт сброса лимита' && badge.cls === 'badge limit' && badge.title.includes('Claude Code'),
    badge,
  );

  // Тот же остаток лимита, но ход уже пошёл: сессия работает, и старые 0% не
  // должны называть её ждущей сброса. Данные могли остаться от прежнего
  // аккаунта — его сменили в консоли инструмента, а агент ещё не перепроверил.
  const busyLimitList = limitList.map((s) => ({ ...s }));
  busyLimitList[3].status = 'busy';
  await sendList(busyLimitList);
  await sleep(150);
  const busyBadge = await evaluate(`(() => {
    const node = document.getElementById('status');
    return { text: node.textContent, cls: node.className, title: node.title };
  })()`);
  check(
    'работающая сессия не ждёт сброса лимита',
    busyBadge.text === 'работает' && busyBadge.cls === 'badge busy' && busyBadge.title === '',
    busyBadge,
  );

  // Фоновая команда сессии Claude Code: ход закончился, идёт только команда.
  // Такая сессия стоит среди ждущих ввода, а точка у неё зелёная.
  await evaluate(`window.__limits = []`);
  const shellList = sessions().map((s) => ({ ...s }));
  shellList[0].status = 'shell'; // «Бегунок»: ход кончился, команда осталась в фоне
  await sendList(shellList);
  await sleep(150);
  const shellView = await evaluate(view);
  const shellDots = await evaluate(
    `[...document.querySelectorAll('#sessions .session-row')]
      .map((r) => [r.querySelector('.name').textContent, r.querySelector('.dot').className])`,
  );
  check(
    'фоновая команда: сессия среди ждущих ввода, после занятых',
    JSON.stringify(shellView.projects.find((p) => p.name === 'api').rows) ===
      JSON.stringify(['Второй', 'Бегунок']),
    shellView.projects,
  );
  check(
    'фоновая команда: точка зелёная',
    shellDots.some(([name, cls]) => name === 'Бегунок' && cls === 'dot idle'),
    shellDots,
  );

  // Дерево копий: копия стоит под исходной сессией, копия копии — глубже,
  // даже если по статусу она стояла бы выше; стрелка сворачивает ветку.
  await evaluate(
    `window.__state.pins = []; window.__state.closed = []; window.__state.collapsed = []`,
  );
  const treeList = [
    { key: 'claude:p', tool: 'claude', title: 'Родитель', cwd: DOCS, status: 'stopped', live: false, updated_at: now, delivery: 'none' },
    { key: 'claude:c', tool: 'claude', title: 'Копия', cwd: DOCS, status: 'idle', live: true, updated_at: now - 1000, delivery: 'console', parent: 'claude:p' },
    { key: 'claude:g', tool: 'claude', title: 'Копия копии', cwd: DOCS, status: 'busy', live: true, updated_at: now - 2000, delivery: 'console', parent: 'claude:c' },
  ];
  await sendList(treeList);
  await sleep(150);
  const tree = await evaluate(`(() => {
    const rows = [...document.querySelectorAll('#sessions .session-row')];
    const info = (name) => {
      const row = rows.find((r) => r.querySelector('.name')?.textContent === name);
      if (!row) return null;
      const toggle = row.querySelector('.session-toggle');
      return {
        order: rows.indexOf(row),
        depth: row.style.getPropertyValue('--tree-depth'),
        tree: row.classList.contains('session-tree'),
        leaf: row.classList.contains('session-leaf'),
        open: toggle.classList.contains('open'),
        shown: getComputedStyle(toggle).visibility,
      };
    };
    return {
      names: rows.map((r) => r.querySelector('.name').textContent),
      parent: info('Родитель'),
      child: info('Копия'),
      grand: info('Копия копии'),
    };
  })()`);
  check(
    'копия стоит под исходной сессией, копия копии — глубже',
    JSON.stringify(tree.names) === JSON.stringify(['Родитель', 'Копия', 'Копия копии']) &&
      tree.parent.depth === '0' &&
      tree.child.depth === '1' &&
      tree.grand.depth === '2',
    tree,
  );
  check(
    'у родителя стрелка, у листа она не видна',
    tree.parent.tree && !tree.parent.leaf && tree.parent.shown === 'visible' &&
      tree.child.tree && !tree.child.leaf && tree.child.shown === 'visible' &&
      tree.grand.tree && tree.grand.leaf && tree.grand.shown === 'hidden',
    tree,
  );
  const arrowPos = await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name')?.textContent === 'Родитель');
    const t = row.querySelector('.session-toggle').getBoundingClientRect();
    const d = row.querySelector('.dot').getBoundingClientRect();
    const m = row.querySelector('.meta');
    const mr = m.getBoundingClientRect();
    return {
      line: Math.abs(t.y + t.height / 2 - (mr.y + mr.height / 2)),
      dx: Math.abs(t.x + t.width / 2 - (d.x + d.width / 2)),
      gap: t.y - d.bottom,
    };
  })()`);
  check(
    'стрелка строго под кружком, на строке с инструментом и каталогом',
    arrowPos.dx <= 1 && arrowPos.line <= 2 && arrowPos.gap >= 2,
    arrowPos,
  );

  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name')?.textContent === 'Родитель');
    row.querySelector('.session-toggle').click();
  })()`);
  await sleep(120);
  const folded = await evaluate(
    `[...document.querySelectorAll('#sessions .session-row .name')].map((n) => n.textContent)`,
  );
  check(
    'стрелка сворачивает копии и сохраняет это у агента',
    JSON.stringify(folded) === JSON.stringify(['Родитель']) &&
      (await evaluate(`window.__state.collapsed.includes('claude:p')`)),
    folded,
  );

  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name')?.textContent === 'Родитель');
    row.querySelector('.session-toggle').click();
  })()`);
  await sleep(120);
  const unfolded = await evaluate(
    `[...document.querySelectorAll('#sessions .session-row .name')].map((n) => n.textContent)`,
  );
  check(
    'повторная стрелка возвращает копии',
    JSON.stringify(unfolded) === JSON.stringify(['Родитель', 'Копия', 'Копия копии']),
    unfolded,
  );

  const togglePin = (name) => evaluate(`[...document.querySelectorAll('#sessions .session-row')]
    .find(r => r.querySelector('.name').textContent === ${JSON.stringify(name)})
    .querySelector('.session-pin').click()`);
  await togglePin('Родитель');
  const branch = await evaluate(view);
  check('вся ветка переезжает в закреплённые без дублей',
    JSON.stringify(branch.pinned) === JSON.stringify(unfolded) &&
      branch.projects.every(p => !p.rows.length), branch);
  await togglePin('Копия');
  await togglePin('Родитель');
  const separate = await evaluate(view);
  check('отдельный закреп сохраняет свою ветку',
    JSON.stringify(separate.pinned) === JSON.stringify(['Копия', 'Копия копии']) &&
      JSON.stringify(separate.projects[0].rows) === JSON.stringify(['Родитель']), separate);
  await togglePin('Копия');

  // Открытая копия не мешает свернуть её ветку: строка выбрана, но стрелка на
  // родителе должна остаться в силе, а не раскрывать ветку обратно.
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name')?.textContent === 'Копия');
    row.querySelector('.session').click();
  })()`);
  await sleep(150);
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name')?.textContent === 'Родитель');
    row.querySelector('.session-toggle').click();
  })()`);
  await sleep(120);
  const openedChild = await evaluate(
    `[...document.querySelectorAll('#sessions .session-row .name')].map((n) => n.textContent)`,
  );
  check(
    'открытая копия не отменяет свёртывание своей ветки',
    JSON.stringify(openedChild) === JSON.stringify(['Родитель']) &&
      (await evaluate(`window.__state.collapsed.includes('claude:p')`)),
    openedChild,
  );

  // Удаление открытой сессии убирает и её ленту: под заголовком «Выберите
  // сессию» переписка удалённой сессии оставаться не должна.
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name')?.textContent === 'Родитель');
    row.querySelector('.session-toggle').click();
  })()`);
  await sleep(120);
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name')?.textContent === 'Копия');
    row.querySelector('.session').click();
  })()`);
  await sleep(150);
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#sessions .session-row')]
      .find((r) => r.querySelector('.name')?.textContent === 'Копия');
    row.querySelector('.session-delete').click();
  })()`);
  await sleep(80);
  await evaluate(`document.getElementById('delete-ok').click()`);
  await sleep(250);
  const afterDelete = await evaluate(`(() => ({
    viewing: document.getElementById('app').classList.contains('viewing'),
    title: document.getElementById('title').textContent,
    rows: [...document.querySelectorAll('#sessions .session-row .name')].map((n) => n.textContent),
    feed: [...document.getElementById('feed').children].map((n) => n.id || n.className),
    hash: location.hash,
  }))()`);
  check(
    'удалённая сессия пропадает из списка и ленты',
    !afterDelete.viewing &&
      afterDelete.title === 'Выберите сессию' &&
      !afterDelete.rows.includes('Копия') &&
      JSON.stringify(afterDelete.feed) === JSON.stringify(['older']) &&
      afterDelete.hash === '',
    afterDelete,
  );

  check('ошибок на странице нет', pageErrors.length === 0, pageErrors);
} catch (error) {
  failures.push(String(error));
  console.error('Ошибка теста:', error);
  try {
    const shot = await send('Page.captureScreenshot', { format: 'png' });
    const file = path.join(os.tmpdir(), 'aipanel-ui-sessions-failure.png');
    fs.writeFileSync(file, Buffer.from(shot.data, 'base64'));
    console.error('Снимок страницы:', file);
  } catch {}
} finally {
  try {
    await send('Browser.close');
  } catch {}
  // На Windows процесс не всегда успевает выйти до удаления профиля.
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
