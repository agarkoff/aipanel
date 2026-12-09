// Проверка связи после возврата в окно и переподключения: пока вкладка была в
// фоне (свернули окно, погасили экран телефона), сокет мог умереть — и браузер
// об этом не всегда знает. Панель не должна ни пугать подсказкой «нет связи»,
// пока её никто не видит, ни подключаться вслепую: она спрашивает сервер
// («ping» → «pong») и, не дождавшись ответа, подключается сразу, без двух
// секунд. А когда агент присылает ленту заново, она не должна собираться
// заново: человек не обязан видеть переподключение вообще.
//
// Сервер и агент заменены заглушкой: WebSocket создаётся подставным классом,
// видимость страницы переключает сам тест. Так проверяется именно поведение
// app.boot.js и app.feed.js, а не сеть.
//
// Запуск: node tests/ui/conn.mjs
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
  console.log('Chrome не найден: тест связи пропущен (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- данные ленты

const session = {
  key: 'opencode:conn-test',
  tool: 'opencode',
  title: 'Тест связи',
  cwd: 'C:\\conn-test',
  status: 'idle',
  live: true,
  updated_at: Date.now(),
  delivery: 'api',
  model: 'opencode-go/deepseek-v4.1-flash',
};

// Лента выше экрана: так видно, что переподключение не двигает место чтения.
const filler =
  'Строка ленты для проверки переподключения: она нужна, чтобы лента была выше экрана ' +
  'и место чтения можно было проверить.';
const history = [];
for (let i = 1; i <= 30; i++) {
  history.push({
    id: `m${i}`,
    ts: Date.now() - (31 - i) * 1000,
    role: i % 3 === 0 ? 'user' : 'assistant',
    kind: 'text',
    text: i % 3 === 0 ? `Вопрос ${i}` : `${filler}\n\n${filler}`,
  });
}

// ---------------------------------------------------------------- заглушка

// Сокеты записываются в `__socks`, отправленное панелью — в `__sent`.
// `die()` — обрыв, о котором браузер сообщает панели (`onclose`);
// `__hidden` и `__setHidden` — видимость вкладки: свернули окно или нет.
// На `watch` приходит вся лента с `reset` — так отвечает агент, когда панель
// переподключается и просит её заново.
const stub = `
(() => {
  const session = ${JSON.stringify(session)};
  window.__history = ${JSON.stringify(history)};
  window.__watched = 0;
  window.__socks = [];
  window.__sent = [];
  window.__hidden = false;
  window.__pong = true;
  Object.defineProperty(document, 'visibilityState', {
    configurable: true,
    get: () => (window.__hidden ? 'hidden' : 'visible'),
  });
  window.__setHidden = (hidden) => {
    window.__hidden = hidden;
    document.dispatchEvent(new Event('visibilitychange'));
  };
  class FakeSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 0;
      window.__socks.push(this);
      window.__sock = this;
      setTimeout(() => {
        if (this.readyState !== 0) return;
        this.readyState = 1;
        if (this.onopen) this.onopen();
        this.emit({ t: 'agents', agents: [{ name: 'conn-test', online: true, os: 'test', version: 'test', sessions: [session] }] });
      }, 0);
    }
    send(text) {
      const msg = JSON.parse(text);
      window.__sent.push(msg);
      if (msg.t === 'watch') {
        window.__watched += 1;
        setTimeout(() => this.emit({
          t: 'history', agent: msg.agent, session: msg.session, reset: true,
          items: window.__history, more: false,
        }), window.__watchDelay || 0);
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({ t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null }), 0);
      } else if (msg.t === 'favorites') {
        setTimeout(() => this.emit({ t: 'favorites', agent: msg.agent, session: msg.session, items: [] }), 0);
      } else if (msg.t === 'ping' && window.__pong) {
        // Живой сервер отвечает на проверку сразу; тест может «потерять» ответ.
        setTimeout(() => this.emit({ t: 'pong' }), 0);
      }
    }
    close() { this.die(); }
    die() {
      if (this.readyState === 3) return;
      this.readyState = 3;
      if (this.onclose) this.onclose();
    }
    emit(msg) {
      if (this.readyState === 1 && this.onmessage) this.onmessage({ data: JSON.stringify(msg) });
    }
  }
  window.WebSocket = FakeSocket;
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) =>
    String(url) === '/api/me'
      ? Promise.resolve(new Response(JSON.stringify({ user: 'tester', version: '19.30.0' }), {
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

const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'aipanel-conn-'));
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
    // Пока страница грузится, выражения вроде `window.__socks.length` падают:
    // это не провал проверки, а повод попробовать ещё раз — документ вот-вот
    // доедет до подставного скрипта.
    let value = false;
    try {
      value = await evaluate(expression);
    } catch {}
    if (value) return true;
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

const sockets = () => evaluate('window.__socks.length');
const pings = () => evaluate("window.__sent.filter((m) => m.t === 'ping').length");
const hint = () => evaluate("document.getElementById('hint').textContent");
const isOn = () => evaluate("document.getElementById('conn').classList.contains('on')");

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

  if (!(await waitFor('window.__socks.length === 1 && window.__socks[0].readyState === 1'))) {
    throw new Error('панель не подключилась');
  }
  check('панель подключилась', await isOn());

  // Вкладка в фоне, сокет умер — так телефон и рвёт связь, когда гаснет экран.
  await evaluate('window.__setHidden(true)');
  await evaluate('window.__socks[0].die()');
  await sleep(3000);
  check('в фоне панель не переподключается', (await sockets()) === 1, await sockets());
  check('в фоне нет подсказки о потере связи', !(await hint()).includes('Нет связи'), await hint());

  // Вернулись в окно: сокета нет — подключаемся сразу, а не через две секунды.
  await evaluate('window.__setHidden(false)');
  check('после возврата подключились сразу', (await sockets()) === 2, await sockets());
  check('значок связи снова зелёный', await waitFor('document.getElementById("conn").classList.contains("on")', 2000));

  // Сокет «открыт», но на самом деле мёртв: браузер об этом не сообщил.
  // Панель обязана это заметить и подключиться заново, а не делать вид, что живёт.
  await evaluate('window.__setHidden(true)');
  await sleep(1200);
  await evaluate('window.__pong = false');
  const beforeProbe = await pings();
  await evaluate('window.__setHidden(false)');
  check('после возврата панель проверила связь', (await pings()) === beforeProbe + 1, await pings());
  check('мёртвое соединение заменено новым', await waitFor('window.__socks.length === 3', 3000), await sockets());
  await sleep(2500);
  check('старое соединение не подключает заново', (await sockets()) === 3, await sockets());

  // Сокет живой: проверка подтверждает связь, соединение не трогаем.
  await evaluate('window.__setHidden(true)');
  await sleep(1200);
  await evaluate('window.__pong = true');
  const beforeAlive = await pings();
  await evaluate('window.__setHidden(false)');
  check('живое соединение тоже проверяется', (await pings()) === beforeAlive + 1, await pings());
  await sleep(2200);
  check('живое соединение не пересоздаётся', (await sockets()) === 3, await sockets());

  // Короткий переход в другую вкладку проверять незачем.
  const beforeShort = await pings();
  await evaluate('window.__setHidden(true)');
  await sleep(200);
  await evaluate('window.__setHidden(false)');
  await sleep(300);
  check('короткий переход вкладки не проверяет связь', (await pings()) === beforeShort, await pings());

  // Обычный обрыв на виду: панель по-прежнему переподключается через две секунды.
  await evaluate('window.__socks[window.__socks.length - 1].die()');
  // Кнопка у поля одна на отправку и на микрофон: без связи она серая, иначе
  // человек нажимает и ничего не происходит.
  check('без связи кнопка отправки серая', await evaluate(`document.getElementById('send').disabled`));
  check('на виду панель подключается заново', await waitFor('window.__socks.length === 4', 4000), await sockets());
  check('значок связи вернулся', await waitFor('document.getElementById("conn").classList.contains("on")', 2000));
  check('со связью кнопка отправки снова работает', !(await evaluate(`document.getElementById('send').disabled`)));

  // --- лента не моргает, когда агент присылает её заново ---------------------

  await evaluate(`document.querySelector('#sessions .session').click()`);
  if (!(await waitFor(`document.querySelectorAll('#feed .item').length === ${history.length}`, 8000))) {
    throw new Error('лента не открылась');
  }
  const before = await evaluate(`(() => {
    const feed = document.getElementById('feed');
    feed.scrollTop = Math.round((feed.scrollHeight - feed.clientHeight) / 2);
    window.__nodes = [...feed.querySelectorAll('#feed .item')];
    return { count: window.__nodes.length, top: feed.scrollTop, scrollable: feed.scrollHeight > feed.clientHeight };
  })()`);
  check('лента прокручивается (тест на месте)', before.scrollable, before);

  // Переподключение: агент присылает ту же ленту с `reset`, но пересобирать её
  // нельзя — человек не должен видеть ни перерисовки, ни сдвига места чтения.
  let watched = await evaluate('window.__watched');
  await evaluate(`window.__socks[window.__socks.length - 1].die()`);
  if (!(await waitFor(`window.__watched > ${watched} && window.__socks.length === 5`, 8000))) {
    throw new Error('панель не переподключилась заново');
  }
  await sleep(400);
  const after = await evaluate(`(() => {
    const feed = document.getElementById('feed');
    const items = [...feed.querySelectorAll('#feed .item')];
    return {
      count: items.length,
      same: items.length === window.__nodes.length && items.every((n, i) => n === window.__nodes[i]),
      top: feed.scrollTop,
    };
  })()`);
  check('лента не пересобралась', after.same, { было: before.count, стало: after.count });
  check('место чтения не сдвинулось', Math.abs(after.top - before.top) <= 1, { до: before.top, после: after.top });

  // За время без связи переписка изменилась: ответ дописался, пришло новое
  // сообщение, а одно исчезло (так уходит элемент очереди, когда попадает в ход).
  const gone = await evaluate(`(() => {
    const feed = document.getElementById('feed');
    const box = feed.getBoundingClientRect();
    const first = [...feed.querySelectorAll('#feed .item')].find((n) => n.getBoundingClientRect().bottom > box.top + 1);
    window.__anchor = { id: first.dataset.id, off: Math.round(first.getBoundingClientRect().top - box.top) };
    const h = window.__history;
    h[h.length - 1].text = 'Ответ, который дописался, пока связи не было';
    h.push({ id: 'm-new', ts: Date.now(), role: 'assistant', kind: 'text', text: 'Новое сообщение после переподключения' });
    const gone = h.splice(3, 1)[0].id;
    window.__nodes = [...document.querySelectorAll('#feed .item')];
    return gone;
  })()`);
  watched = await evaluate('window.__watched');
  await evaluate(`window.__socks[window.__socks.length - 1].die()`);
  if (!(await waitFor(`window.__watched > ${watched} && window.__socks.length === 6`, 8000))) {
    throw new Error('панель не переподключилась после изменения ленты');
  }
  await sleep(400);
  const changed = await evaluate(`(() => {
    const feed = document.getElementById('feed');
    const box = feed.getBoundingClientRect();
    const items = [...feed.querySelectorAll('#feed .item')];
    const has = (text) => items.some((n) => n.textContent.includes(text));
    const first = items.find((n) => n.getBoundingClientRect().bottom > box.top + 1);
    return {
      count: items.length,
      appended: has('Новое сообщение после переподключения'),
      updated: has('Ответ, который дописался'),
      gone: !feed.querySelector('[data-id="${gone}"]'),
      // Сообщение у верхней кромки и его смещение: читающий остался там же.
      anchor: first.dataset.id,
      off: Math.round(first.getBoundingClientRect().top - box.top),
      // Неизменившиеся элементы остались теми же узлами: их не перерисовывали.
      same: items.slice(3, 28).every((n, i) => n === window.__nodes[i + 4]),
      was: window.__anchor,
    };
  })()`);
  check('новое сообщение дописано', changed.appended, changed);
  check('изменившийся ответ обновлён', changed.updated, changed);
  check('исчезнувшее сообщение убрано', changed.gone, changed);
  check('остальные сообщения не перерисованы', changed.same, changed);
  check('лента той же длины', changed.count === history.length, { было: history.length, стало: changed.count });
  check(
    'место чтения осталось у того же сообщения',
    changed.anchor === changed.was.id && Math.abs(changed.off - changed.was.off) <= 1,
    { было: changed.was, стало: { id: changed.anchor, off: changed.off } },
  );

  // --- вход в сессию: «Загрузка ленты» не мелькает ---------------------------

  // Лента приходит быстро — надписи не должно быть вовсе, вместо неё сразу лента.
  await evaluate(`document.getElementById('back').click()`);
  if (!(await waitFor(`!!document.querySelector('#sessions .session')`))) throw new Error('список не вернулся');
  await evaluate('window.__watchDelay = 100');
  await evaluate(`document.querySelector('#sessions .session').click()`);
  await sleep(160);
  check('быстрый вход: «Загрузка ленты» не мелькнула', !(await evaluate(`!!document.querySelector('#feed .empty')`)));
  check('быстрый вход: лента на месте', await waitFor(`document.querySelectorAll('#feed .item').length === ${history.length}`, 5000));

  // Лента идёт долго — надпись появляется и уступает место ленте.
  await evaluate(`document.getElementById('back').click()`);
  if (!(await waitFor(`!!document.querySelector('#sessions .session')`))) throw new Error('список не вернулся');
  await evaluate('window.__watchDelay = 900');
  await evaluate(`document.querySelector('#sessions .session').click()`);
  await sleep(450);
  check('долгий вход: «Загрузка ленты» видна', (await evaluate(`document.getElementById('feed').textContent`)).includes('Загрузка ленты'));
  check(
    'долгий вход: лента заменила надпись',
    await waitFor(`document.querySelectorAll('#feed .item').length === ${history.length} && !document.querySelector('#feed .empty')`, 5000),
  );

  check('ошибок на странице нет', pageErrors.length === 0, pageErrors);
  if (pageErrors.length) console.error('Ошибки на странице:', pageErrors);
} finally {
  try {
    await send('Browser.close');
  } catch {}
  // На Windows процесс выходит не сразу: даём ему время закрыться.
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
