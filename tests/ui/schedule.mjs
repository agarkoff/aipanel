// Проверка отложенных сообщений: меню по правой кнопке на кнопке отправки,
// выбор времени, «после конца хода», календарик с красной точкой и вкладка со
// списком. Сервер и агент заменены заглушкой (WebSocket подменяется до загрузки
// панели), поэтому проверяется сама панель и то, какие команды она шлёт.
//
// Запуск: node tests/ui/schedule.mjs
// Нужен установленный Chrome (или Edge); путь можно задать в CHROME_PATH.
// Без браузера проверка пропускается.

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
  console.log('Chrome не найден: проверка пропущена (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- стенд

const now = Date.now();
const session = {
  key: 'opencode:ui-test',
  tool: 'opencode',
  title: 'Отложки',
  cwd: 'C:\\ui-test',
  status: 'idle',
  live: true,
  updated_at: now,
  delivery: 'api',
  model: 'opencode-go/deepseek-v4.1-flash',
};

// Заглушка сервера: одна сессия, пустая лента. Ответы на команды отложек
// повторяют агента: сначала `result`, затем полный список.
const stub = `
(() => {
  const session = ${JSON.stringify(session)};
  window.__sent = [];
  let socket = null;
  class FakeSocket {
    static OPEN = 1;
    constructor() {
      socket = this;
      this.readyState = 0;
      setTimeout(() => {
        this.readyState = 1;
        if (this.onopen) this.onopen();
        this.emit({ t: 'agents', agents: [{ name: 'ui-test', online: true, os: 'test', version: 'test', sessions: [session] }] });
      }, 0);
    }
    send(text) {
      const msg = JSON.parse(text);
      window.__sent.push(msg);
      if (msg.t === 'watch') {
        setTimeout(() => {
          this.emit({ t: 'history', agent: msg.agent, session: msg.session, reset: true, items: [], more: false });
          this.emit({ t: 'schedules', agent: msg.agent, session: msg.session, items: [] });
        }, 0);
      } else if (msg.t === 'favorites') {
        setTimeout(() => this.emit({ t: 'favorites', agent: msg.agent, session: msg.session, items: [] }), 0);
      } else if (msg.t === 'schedule_add') {
        window.__lastAdd = msg;
        setTimeout(() => {
          this.emit({ t: 'result', id: msg.id, ok: true });
          this.emit({
            t: 'schedules', agent: msg.agent, session: msg.session,
            items: [{ id: 's1', session: msg.session, text: msg.text, after_turn: msg.kind === 'turn', at: msg.at || 0, created: Date.now(), error: '' }],
          });
        }, 0);
      } else if (msg.t === 'attach_staged') {
        window.__staged = msg;
        setTimeout(() => this.emit({ t: 'attached', id: msg.id, path: '.aipanel-uploads/pic.png' }), 0);
      } else if (msg.t === 'schedule_now' || msg.t === 'schedule_delete') {
        setTimeout(() => this.emit({ t: 'result', id: msg.id, ok: true }), 0);
      } else if (msg.t === 'send') {
        setTimeout(() => this.emit({ t: 'result', id: msg.id, ok: true }), 0);
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
  }
  window.WebSocket = FakeSocket;
  window.__emit = (msg) => socket && socket.emit(msg);
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) =>
    String(url) === '/api/me' ? Promise.resolve(new Response(null, { status: 204 })) : realFetch(url, opts);
})();
`;

const fixture = fs
  .readFileSync(path.join(STATIC, 'index.html'), 'utf8')
  .replace('<script src="/hl.js"></script>', `<script>${stub}</script>\n<script src="/hl.js"></script>`);

const types = {
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.md': 'text/markdown; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.ico': 'image/x-icon',
  '.webmanifest': 'application/manifest+json',
};

const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://127.0.0.1');
  if (url.pathname === '/' || url.pathname === '/index.html') {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end(fixture);
    return;
  }
  const file = path.join(STATIC, url.pathname.slice(1));
  if (!file.startsWith(STATIC) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
    res.writeHead(404).end();
    return;
  }
  const type = types[path.extname(file)] || 'application/octet-stream';
  res.writeHead(200, { 'Content-Type': type }).end(fs.readFileSync(file));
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
  throw new Error('Браузер не начал отвечать');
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
if (!page) throw new Error('Не нашлась вкладка браузера');

const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  ws.onopen = resolve;
  ws.onerror = () => reject(new Error('Нет соединения с браузером'));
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
  console.log(`${ok ? 'ok  ' : 'FAIL'}  ${name}${ok || details === undefined ? '' : ` - ${JSON.stringify(details)}`}`);
  if (!ok) failures.push(name);
}

await send('Page.enable');
await send('Runtime.enable');
await send('Page.navigate', { url: pageUrl });
await waitFor(`!document.getElementById('app').hidden`);

// Открываем сессию и набираем текст.
await evaluate(`document.querySelector('#sessions .session').click()`);
await waitFor(`document.getElementById('app').classList.contains('viewing')`);
check('календарик скрыт, пока отложек нет', await evaluate(`document.getElementById('schedule-btn').hidden`));

await evaluate(`(() => {
  const t = document.getElementById('text');
  t.value = 'Отправь это после хода';
  t.dispatchEvent(new Event('input', { bubbles: true }));
})()`);
await evaluate(`document.getElementById('send').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
check('правая кнопка открывает меню', await evaluate(`!document.getElementById('send-menu').hidden`));
check(
  'в меню два пункта',
  await evaluate(`document.querySelectorAll('#send-menu .send-menu-item').length === 2`),
);

// «После конца хода»: команда с kind=turn, поле очищается после ответа агента.
await evaluate(`document.getElementById('send-after-turn').click()`);
await waitFor(`window.__sent.some((m) => m.t === 'schedule_add')`);
const turnAdd = await evaluate(`window.__sent.find((m) => m.t === 'schedule_add')`);
check('отложка после хода — kind=turn', turnAdd.kind === 'turn' && turnAdd.text === 'Отправь это после хода', turnAdd);
await waitFor(`document.getElementById('text').value === ''`);
check('после отложки поле очищено', await evaluate(`document.getElementById('text').value === ''`));
check('календарик появился', await evaluate(`!document.getElementById('schedule-btn').hidden`));
const dot = await evaluate(`(() => {
  const d = document.querySelector('#schedule-btn .schedule-dot');
  return { exists: Boolean(d), color: d ? getComputedStyle(d).backgroundColor : '' };
})()`);
check('у календарика красная точка', dot.exists && dot.color !== 'rgba(0, 0, 0, 0)', dot);

// Вкладка: после конца хода сверху, по времени ниже.
await evaluate(`window.__emit({
  t: 'schedules', agent: 'ui-test', session: 'opencode:ui-test',
  items: [
    { id: 't1', session: 'opencode:ui-test', text: 'после хода', after_turn: true, at: 0, created: 1, error: '' },
    { id: 'w2', session: 'opencode:ui-test', text: 'второе', after_turn: false, at: Date.now() + 7200000, created: 3, error: '' },
    { id: 'w1', session: 'opencode:ui-test', text: 'первое', after_turn: false, at: Date.now() + 3600000, created: 2, error: '' },
  ],
})`);
await evaluate(`document.getElementById('schedule-btn').click()`);
await waitFor(`document.getElementById('app').classList.contains('schedules')`);
check('вкладка отложек открылась', await evaluate(`!document.getElementById('scheduled').hidden`));
const groups = await evaluate(`(() => {
  const titles = [...document.querySelectorAll('#scheduled-body .sched-group-title')].map((h) => h.textContent.replace(/\\d+/g, '').trim());
  const rows = [...document.querySelectorAll('#scheduled-body .sched-row')].map((r) => r.querySelector('.sched-text').textContent);
  return { titles, rows };
})()`);
check('группы: после хода, затем по времени', JSON.stringify(groups.titles) === JSON.stringify(['После конца хода', 'По времени']), groups);
check('внутри времени — по возрастанию', JSON.stringify(groups.rows) === JSON.stringify(['после хода', 'первое', 'второе']), groups);
check('вкладка занимает место ленты', await evaluate(`getComputedStyle(document.querySelector('.main > header.top:not(.notes-head)')).display === 'none'`));

// «Отправить сейчас» из вкладки.
await evaluate(`document.querySelector('#scheduled-body .sched-row .sched-action').click()`);
await waitFor(`window.__sent.some((m) => m.t === 'schedule_now')`);
check('отправка сейчас шлёт команду агенту', await evaluate(`window.__sent.filter((m) => m.t === 'schedule_now').length === 1`));

// Назад к чату и выбор времени в диалоге.
await evaluate(`document.getElementById('scheduled-back').click()`);
await waitFor(`document.getElementById('scheduled').hidden`);
check('«назад» возвращает к ленте', await evaluate(`!document.getElementById('app').classList.contains('schedules')`));

await evaluate(`(() => {
  const t = document.getElementById('text');
  t.value = 'Позже';
  t.dispatchEvent(new Event('input', { bubbles: true }));
})()`);
await evaluate(`document.getElementById('send').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
await evaluate(`document.getElementById('send-later').click()`);
check('«отправить позже» открывает диалог', await evaluate(`document.getElementById('schedule-dialog').open`));
const at = await evaluate(`(() => {
  const input = document.getElementById('schedule-at');
  const d = new Date(Date.now() + 2 * 3600000);
  const p = (n) => String(n).padStart(2, '0');
  input.value = d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate()) + 'T' + p(d.getHours()) + ':' + p(d.getMinutes());
  return new Date(input.value).getTime();
})()`);
await evaluate(`document.getElementById('schedule-form').requestSubmit()`);
await waitFor(`window.__sent.filter((m) => m.t === 'schedule_add' && m.kind === 'time').length === 1`);
const timeAdd = await evaluate(`window.__sent.find((m) => m.t === 'schedule_add' && m.kind === 'time')`);
check('выбор времени ушёл с at', timeAdd.at === at && timeAdd.text === 'Позже', { sent: timeAdd, at });
check('диалог закрылся', await evaluate(`!document.getElementById('schedule-dialog').open`));

// Картинка из буфера до отправки живёт на сервере в памяти. При откладывании
// она, как и при обычной отправке, сначала сохраняется в проект, а отложка
// получает путь к файлу — поэтому картинки тоже можно откладывать.
await evaluate(`(() => {
  pendingImages.push({
    name: 'pic.png',
    url: URL.createObjectURL(new Blob(['x'], { type: 'image/png' })),
    staged: 'st1',
    path: '',
    removed: false,
    ready: Promise.resolve('st1'),
  });
  renderAttachments();
  const t = document.getElementById('text');
  t.value = 'С картинкой';
  t.dispatchEvent(new Event('input', { bubbles: true }));
})()`);
await evaluate(`document.getElementById('send').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
await evaluate(`document.getElementById('send-later').click()`);
await evaluate(`(() => {
  const input = document.getElementById('schedule-at');
  const d = new Date(Date.now() + 3 * 3600000);
  const p = (n) => String(n).padStart(2, '0');
  input.value = d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate()) + 'T' + p(d.getHours()) + ':' + p(d.getMinutes());
  document.getElementById('schedule-form').requestSubmit();
})()`);
await waitFor(`window.__sent.some((m) => m.t === 'attach_staged') && window.__sent.filter((m) => m.t === 'schedule_add' && m.text.includes('pic.png')).length === 1`);
const imageAdd = await evaluate(`window.__sent.find((m) => m.t === 'schedule_add' && m.text.includes('pic.png'))`);
check(
  'картинка сохранена в проект, отложка несёт путь',
  imageAdd.text === 'С картинкой\n\n.aipanel-uploads/pic.png',
  imageAdd,
);
await waitFor(`pendingImages.length === 0`);
check('миниатюра убрана из поля после откладывания', await evaluate(`document.getElementById('attachments').hidden`));

// Долгое нажатие открывает меню и не отправляет сообщение.
await evaluate(`document.getElementById('send-menu').hidden = true`);
const rect = await evaluate(`(() => {
  const r = document.getElementById('send').getBoundingClientRect();
  return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
})()`);
await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: rect.x, y: rect.y, button: 'left', clickCount: 1 });
await sleep(700);
await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: rect.x, y: rect.y, button: 'left', clickCount: 1 });
check('долгое нажатие открывает меню', await evaluate(`!document.getElementById('send-menu').hidden`));
const sentBefore = await evaluate(`window.__sent.filter((m) => m.t === 'send').length`);
await sleep(200);
check('после долгого нажатия ничего не отправлено', (await evaluate(`window.__sent.filter((m) => m.t === 'send').length`)) === sentBefore);

// Телефон: меню не выходит за экран, вкладка занимает его целиком.
await send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 3, mobile: true });
await send('Page.navigate', { url: `${pageUrl}?mobile=1` });
await waitFor(`location.search === '?mobile=1' && !document.getElementById('app').hidden`);
await evaluate(`document.querySelector('#sessions .session').click()`);
await waitFor(`document.getElementById('app').classList.contains('viewing')`);
await evaluate(`(() => {
  const t = document.getElementById('text');
  t.value = 'С телефона';
  t.dispatchEvent(new Event('input', { bubbles: true }));
})()`);
await evaluate(`document.getElementById('send').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
const menu = await evaluate(`(() => {
  const r = document.getElementById('send-menu').getBoundingClientRect();
  return { left: Math.round(r.left), right: Math.round(r.right), width: Math.round(r.width) };
})()`);
check('на телефоне меню в пределах экрана', menu.left >= 0 && menu.right <= 390 && menu.width > 0, menu);
await evaluate(`document.getElementById('send-after-turn').click()`);
await waitFor(`window.__sent.some((m) => m.t === 'schedule_add' && m.kind === 'turn')`);
await evaluate(`document.getElementById('schedule-btn').click()`);
await waitFor(`document.getElementById('app').classList.contains('schedules')`);
await sleep(200);
const mobile = await evaluate(`(() => {
  const section = document.getElementById('scheduled');
  const body = document.getElementById('scheduled-body');
  return {
    sidebar: getComputedStyle(document.getElementById('sidebar')).display,
    height: Math.round(section.getBoundingClientRect().height),
    body: Math.round(body.getBoundingClientRect().height),
  };
})()`);
check('на телефоне вкладка занимает экран', mobile.sidebar === 'none' && mobile.height > 400 && mobile.body > 300, mobile);
await send('Emulation.clearDeviceMetricsOverride');

check('ошибок на странице нет', pageErrors.length === 0, pageErrors);

chrome.kill();
server.close();
if (failures.length) {
  console.log(`\nПровалено: ${failures.length}`);
  process.exit(1);
}
console.log('\nГотово: отложенные сообщения работают.');
