// Запись ролика про контекстное меню слова на телефоне: настоящий интерфейс
// под Playwright. В панели открыт файл src/order.rs; долгий тап по
// refund_amount открывает меню как по правой кнопке, «Где используется»
// собирает места по файлам, тап по строке открывает src/refund.rs на нужной
// строке. Данные выдуманные: WebSocket подменён заглушкой.
//
// Кадры снимаются captureScreenshot'ом DevTools: он пишет в пикселях устройства
// (432×768 при 2.5 = 1080×1920), то есть с чётким текстом.
//
// Результат: shorts/out/.tmp/<ролик>/{take.mp4,marks.json}.
// Проверка раскладки: PROBE=1 node shorts/record-usages.mjs 013 — сохранит
// screenshots состояний в shorts/out/.tmp/013/probe-*.png.
//
// Запуск: node shorts/record-usages.mjs 013

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const SLUG = process.argv[2] || '013';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');
const PROBE = Boolean(process.env.PROBE);

const VIEW = { width: 432, height: 768 };
const SCALE = 2.5; // 432×768 × 2.5 = 1080×1920, ровно вертикаль 9:16

// ---------------------------------------------------------------- данные панели

const now = Date.now();

// Список сессий заполнен: за файлом остаётся список проекта, как у живого пользователя.
const sessions = [
  {
    key: 'claude:demo-1',
    tool: 'claude',
    title: 'Возвраты: сумма возврата',
    cwd: '~/projects/payments',
    status: 'idle',
    live: true,
    updated_at: now - 30 * 1000,
    model: 'opus',
    repo: { root: '~/projects/payments', branch: 'main' },
  },
  {
    key: 'claude:demo-4',
    tool: 'claude',
    title: 'Тесты для API возвратов',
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
  {
    key: 'codex:demo-7',
    tool: 'codex',
    title: 'Лендинг: тексты и метрики',
    cwd: '~/projects/web',
    status: 'idle',
    live: false,
    updated_at: now - 26 * 60 * 60 * 1000,
    model: 'gpt-5-codex',
    repo: { root: '~/projects/web', branch: 'main' },
  },
];

const agents = [{ name: 'home-pc', online: true, os: 'windows', version: '25.44', sessions }];

// Дерево проекта для панели файлов: пути относительные, разделитель `/`.
const TREES = {
  '': [
    { name: 'src', path: 'src', dir: true, size: 0, icon: 'dir' },
    { name: 'tests', path: 'tests', dir: true, size: 0, icon: 'dir' },
    { name: 'Cargo.toml', path: 'Cargo.toml', dir: false, size: 512, icon: 'ext:toml' },
    { name: 'README.md', path: 'README.md', dir: false, size: 2110, icon: 'ext:md' },
  ],
  src: [
    { name: 'api', path: 'src/api', dir: true, size: 0, icon: 'dir' },
    { name: 'ledger.rs', path: 'src/ledger.rs', dir: false, size: 4820, icon: 'ext:rs' },
    { name: 'money.rs', path: 'src/money.rs', dir: false, size: 3110, icon: 'ext:rs' },
    { name: 'order.rs', path: 'src/order.rs', dir: false, size: 6240, icon: 'ext:rs' },
    { name: 'refund.rs', path: 'src/refund.rs', dir: false, size: 5480, icon: 'ext:rs' },
    { name: 'webhook.rs', path: 'src/webhook.rs', dir: false, size: 7290, icon: 'ext:rs' },
  ],
  'src/api': [
    { name: 'order.rs', path: 'src/api/order.rs', dir: false, size: 4180, icon: 'ext:rs' },
    { name: 'refund.rs', path: 'src/api/refund.rs', dir: false, size: 3620, icon: 'ext:rs' },
  ],
  tests: [
    { name: 'order_test.rs', path: 'tests/order_test.rs', dir: false, size: 2690, icon: 'ext:rs' },
    { name: 'refund_test.rs', path: 'tests/refund_test.rs', dir: false, size: 3410, icon: 'ext:rs' },
  ],
};

const TEXTS = {
  'src/order.rs': `use crate::money::{Currency, Money};

#[derive(Clone, Debug)]
pub struct Order {
    pub id: u64,
    pub total: Money,
    pub fee: Money,
    pub shipping: Money,
    pub refunded: bool,
    pub currency: Currency,
}

pub fn refund_amount(order: &Order) -> Money {
    if order.refunded {
        return Money::zero(order.currency);
    }
    let base = order.total - order.fee - order.shipping;
    if base.is_negative() {
        return Money::zero(order.currency);
    }
    if base > order.total {
        return Money::zero(order.currency);
    }
    base
}

pub fn full_refund(order: &Order) -> Money {
    refund_amount(order)
}

pub fn partial_refund(order: &Order, part: Money) -> Money {
    let due = refund_amount(order);
    if part > due {
        return due;
    }
    part
}

pub fn refund_preview(order: &Order) -> String {
    format!("{} {}", order.id, refund_amount(order))
}
`,
  'src/refund.rs': `use crate::money::Money;
use crate::order::{refund_amount, Order};

pub struct Refund {
    pub order: Order,
    pub amount: Money,
    pub reason: String,
}

impl Refund {
    pub fn new(
        order: Order,
        amount: Money,
        reason: &str,
    ) -> Self {
        Self {
            order,
            amount,
            reason: reason.to_string(),
        }
    }

    pub fn due(&self) -> Money {
        refund_amount(&self.order)
    }

    pub fn approve(&mut self) -> Result<Money, &'static str> {
        let due = refund_amount(&self.order);
        if self.amount > due {
            self.amount = due;
        }
        if self.amount.is_zero() {
            return Err("нечего возвращать");
        }
        Ok(self.amount)
    }
}

impl Default for Refund {
    fn default() -> Self {
        Self::new(Order::empty(), Money::zero(), "возврат")
    }
}
`,
  'src/api/refund.rs': `use crate::money::Money;
use crate::order::{refund_amount, Order};
use crate::refund::Refund;

pub async fn refund_handler(
    order: Order,
    part: Money,
) -> Result<Money, String> {
    if part.is_zero() {
        return Err("сумма не задана".into());
    }
    let mut refund = Refund::new(order, part, "api");
    let due = refund_amount(&refund.order);
    if part > due {
        return Err("больше суммы возврата".into());
    }
    refund.approve().map_err(|e| e.to_string())
}

pub fn preview(order: &Order) -> Money {
    refund_amount(order)
}
`,
  'tests/refund_test.rs': `use payments::money::Money;
use payments::order::{refund_amount, Order};

#[test]
fn full_refund_returns_total() {
    let order = Order::sample(4_890);
    assert_eq!(refund_amount(&order), Money::new(4_890));
}

#[test]
fn refunded_order_returns_zero() {
    let mut order = Order::sample(4_890);
    order.refunded = true;
    assert_eq!(refund_amount(&order), Money::zero());
}
`,
  'README.md': '# payments\n\nВозвраты, лимиты и вебхуки.\n',
  'Cargo.toml': '[package]\nname = "payments"\nversion = "0.4.0"\n',
};

function lineOf(file, needle, occurrence = 0) {
  const lines = TEXTS[file].split('\n');
  let seen = 0;
  for (let i = 0; i < lines.length; i++) {
    let from = 0;
    for (;;) {
      const at = lines[i].indexOf(needle, from);
      if (at < 0) break;
      if (seen === occurrence) {
        return {
          path: file,
          line: i + 1,
          column: new TextEncoder().encode(lines[i].slice(0, at)).length + 1,
          name: needle,
          text: lines[i],
        };
      }
      seen += 1;
      from = at + 1;
    }
  }
  throw new Error(`не нашёл ${needle} в ${file}`);
}

// Использования refund_amount: сначала файл, в который будем переходить, затем
// объявление и остальные вызовы по файлам. Верхние строки списка видны из-под
// полосы титра.
const USAGES = [
  { ...lineOf('src/refund.rs', 'refund_amount', 1), definition: false },
  { ...lineOf('src/refund.rs', 'refund_amount', 2), definition: false },
  { ...lineOf('src/order.rs', 'refund_amount', 0), definition: true },
  { ...lineOf('src/order.rs', 'refund_amount', 1), definition: false },
  { ...lineOf('src/order.rs', 'refund_amount', 2), definition: false },
  { ...lineOf('src/api/refund.rs', 'refund_amount', 1), definition: false },
  { ...lineOf('src/api/refund.rs', 'refund_amount', 2), definition: false },
  { ...lineOf('tests/refund_test.rs', 'refund_amount', 1), definition: false },
];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const trees = ${JSON.stringify(TREES)};
  const texts = ${JSON.stringify(TEXTS)};
  const usages = ${JSON.stringify(USAGES)};
  const state = { open: false, pinned: false };
  const history = [
    {
      id: 'm1', ts: ${now - 60_000}, role: 'user', kind: 'text',
      text: 'Разбей возврат на сумму и полный: нужна общая refund_amount.',
    },
    {
      id: 'm2', ts: ${now - 50_000}, role: 'assistant', kind: 'text',
      text: 'Готово: refund_amount считает сумму возврата, partial_refund ограничивает её остатком.',
    },
  ];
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
        setTimeout(() => this.emit({
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items: history,
        }), 20);
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({
          t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null,
        }), 0);
      } else if (msg.t === 'files') {
        this.emit({
          t: 'files', id: msg.id, path: msg.path,
          entries: trees[msg.path] || [], truncated: false, error: null,
        });
      } else if (msg.t === 'branches') {
        this.emit({
          t: 'branches', id: msg.id, remote: 'git@example.com:payments.git',
          branches: [
            { name: 'main', hash: 'aaaaaaa0123456789abcdef0123456789abcdef0', current: true, remote: false },
          ],
          error: null,
        });
      } else if (msg.t === 'read_file') {
        const text = texts[msg.path];
        this.emit(text === undefined
          ? { t: 'file_text', id: msg.id, path: msg.path, text: '', size: 0, truncated: false, error: 'не найдено: ' + msg.path }
          : { t: 'file_text', id: msg.id, path: msg.path, text, size: text.length, truncated: false, error: null });
      } else if (msg.t === 'usages') {
        const list = msg.name === 'refund_amount'
          ? usages.map((u) => ({ ...u, name: 'refund_amount' }))
          : [];
        setTimeout(() => this.emit({
          t: 'usages', id: msg.id, name: msg.name, usages: list, error: null,
        }), 140);
      } else if (msg.t === 'definition') {
        const defs = msg.name === 'refund_amount'
          ? [{ path: 'src/order.rs', line: 11, column: 8, name: 'refund_amount', kind: 'function' }]
          : [];
        this.emit({ t: 'definition', id: msg.id, name: msg.name, definitions: defs, error: null });
      } else if (msg.t === 'files_state_set') {
        state.open = msg.open;
        state.pinned = msg.pinned;
        this.emitAgents();
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
    emitAgents() {
      this.emit({
        t: 'agents',
        agents: [{
          name: 'home-pc', online: true, os: 'windows', version: '25.44',
          limits: [], pins: [], closed: [],
          files: { open: state.open, pinned: state.pinned, widths: [] },
          sessions: agents[0].sessions,
        }],
      });
    }
  }
  window.WebSocket = FakeSocket;
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) => {
    const href = String(url);
    if (href === '/api/me') {
      return Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: '25.44' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }));
    }
    return realFetch(url, opts);
  };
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

// Длительности реплик: ожидание между битами подстраивается под озвучку.
const timingFile = path.join(ASSETS, 'voice/timing.json');
const timing = fs.existsSync(timingFile) ? JSON.parse(fs.readFileSync(timingFile, 'utf8')) : null;
const voiceLen = (id) => timing?.lines.find((l) => l.id === id)?.duration ?? 4;

const ctx = await browser.newContext({
  viewport: VIEW,
  deviceScaleFactor: SCALE,
  isMobile: true,
  hasTouch: true,
  colorScheme: 'dark',
});
const page = await ctx.newPage();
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

// Кружок касания: в записи нет курсора, а нажатие должно быть видно.
const ripple = (x, y, ms = 620) =>
  page.evaluate(
    ({ x, y, ms }) => {
      document.querySelector('#tap')?.remove();
      const d = document.createElement('div');
      d.id = 'tap';
      d.style.cssText = `position:fixed;left:${x}px;top:${y}px;width:0;height:0;z-index:99999;pointer-events:none;`;
      d.innerHTML =
        `<span style="position:absolute;left:-36px;top:-36px;width:72px;height:72px;border-radius:50%;` +
        `background:rgba(110,160,255,.30);border:2px solid rgba(110,160,255,.95);` +
        `animation:tapRing ${ms}ms ease-out forwards"></span>`;
      if (!document.getElementById('tap-style')) {
        const st = document.createElement('style');
        st.id = 'tap-style';
        st.textContent = '@keyframes tapRing{from{transform:scale(.3);opacity:.95}to{transform:scale(1.35);opacity:0}}';
        document.head.append(st);
      }
      document.body.append(d);
    },
    { x, y, ms },
  );

async function tap(selector, hold = 160) {
  const loc = typeof selector === 'string' ? page.locator(selector).first() : selector;
  const box = await loc.boundingBox();
  if (!box) throw new Error(`не нашёл ${selector}`);
  await ripple(box.x + box.width / 2, box.y + box.height / 2, 520);
  await page.waitForTimeout(hold);
  if (!(await loc.boundingBox())) throw new Error(`${selector} пропал до нажатия`);
  await loc.evaluate((el) => el.click());
}

async function wordCenters(word) {
  return page.evaluate((word) => {
    const body = document.getElementById('file-body');
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    const out = [];
    let node;
    while ((node = walker.nextNode())) {
      let from = 0;
      for (;;) {
        const at = node.data.indexOf(word, from);
        if (at < 0) break;
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + word.length);
        const rect = range.getBoundingClientRect();
        if (rect.width > 0 && rect.height > 0) {
          out.push({
            x: Math.round(rect.left + rect.width / 2),
            y: Math.round(rect.top + rect.height / 2),
            top: Math.round(rect.top),
          });
        }
        from = at + word.length;
      }
    }
    return out;
  }, word);
}

async function longPress(x, y) {
  await ripple(x, y, 900);
  // Касание отправляем как pointer-событие с pointerType=touch: обработчик
  // длинного тапа в панели слушает именно pointerdown, а координаты здесь —
  // те же CSS-пиксели, что вернул getBoundingClientRect слова.
  await page.evaluate(({ x, y }) => {
    document.getElementById('file-body').dispatchEvent(new PointerEvent('pointerdown', {
      pointerType: 'touch',
      pointerId: 1,
      isPrimary: true,
      button: 0,
      buttons: 1,
      clientX: x,
      clientY: y,
      bubbles: true,
      cancelable: true,
    }));
  }, { x, y });
  await page.waitForTimeout(650);
  await page.evaluate(({ x, y }) => {
    document.getElementById('file-body').dispatchEvent(new PointerEvent('pointerup', {
      pointerType: 'touch',
      pointerId: 1,
      isPrimary: true,
      button: 0,
      buttons: 0,
      clientX: x,
      clientY: y,
      bubbles: true,
      cancelable: true,
    }));
  }, { x, y });
}

const sleep = (ms) => page.waitForTimeout(ms);

try {
  await cdp.send('Page.enable');
  await cdp.send('Emulation.setDeviceMetricsOverride', {
    width: VIEW.width,
    height: VIEW.height,
    deviceScaleFactor: SCALE,
    mobile: true,
  });
  await page.goto(`${pageUrl}#agent=home-pc&session=claude:demo-1`);
  await page.waitForSelector('#files-btn:not([hidden])');
  await page.waitForTimeout(300);

  // Подготовка до записи: открываем панель файлов и src/order.rs.
  await page.evaluate(() => document.getElementById('files-btn').click());
  await page.waitForFunction(
    () => [...document.querySelectorAll('#files-tree .tree-row')].some((r) => r.textContent.includes('src')),
    null,
    { timeout: 5000 },
  );
  await page.locator('#files-tree .tree-row', { hasText: /^src/ }).first().evaluate((el) => el.click());
  await page.waitForFunction(
    () => [...document.querySelectorAll('#files-tree .tree-row')].some((r) => r.textContent.includes('order.rs')),
    null,
    { timeout: 5000 },
  );
  await page.locator('#files-tree .tree-row', { hasText: 'order.rs' }).first().evaluate((el) => el.click());
  await page.waitForFunction(
    () => document.querySelector('#file-tabs .file-tab.active')?.textContent.includes('order.rs') &&
      document.querySelectorAll('#file-body .code-line').length >= 30,
    null,
    { timeout: 5000 },
  );
  await page.waitForTimeout(300);

  recording = true;
  grabber = grabLoop();
  await page.waitForTimeout(120);
  mark('file');
  await probe('file');

  // Долгий тап по вызову refund_amount в full_refund: выбираем видимое место в коде.
  const centers = await wordCenters('refund_amount');
  console.log('refund_amount:', centers.map((c) => `${c.x},${c.y}`).join(' '));
  if (centers.length < 1) throw new Error('не нашёл refund_amount в order.rs');
  // Тапаем объявление в начале функции: меню открывается в верхней половине
  // кадра и не попадает под полосу титра.
  const target = centers[0];
  await sleep(650);
  await longPress(target.x, target.y);
  await page.waitForSelector('#word-menu', { timeout: 3000 });
  mark('menu');
  await probe('menu');

  // Держим меню, пока идёт реплика про меню.
  const sinceFile = () => (Date.now() / 1000 - marks.file) * 1000;
  while (sinceFile() < (voiceLen('02-menu') + 0.8) * 1000) await sleep(100);

  // «Где используется» в меню слова.
  await tap(`#word-menu .word-item:has-text("Где используется")`);
  await page.waitForFunction(
    () => !document.getElementById('usages-view').hidden &&
      document.querySelectorAll('#usages-body .usage-row').length === 8,
    null,
    { timeout: 5000 },
  );
  await page.waitForTimeout(250);
  mark('usages');
  await probe('usages');

  const sinceUsages = () => (Date.now() / 1000 - marks.usages) * 1000;
  while (sinceUsages() < (voiceLen('03-usages') + 0.7) * 1000) await sleep(100);

  // Тап по использованию в src/refund.rs: файл открывается на нужной строке.
  const row = await page.evaluate(() => {
    const rows = [...document.querySelectorAll('#usages-body .usage-row')];
    const hit = rows.find((r) => r.dataset.path === 'src/refund.rs' && r.dataset.line === '28') ||
      rows.find((r) => r.dataset.path === 'src/refund.rs');
    if (!hit) return null;
    const rect = hit.getBoundingClientRect();
    return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
  });
  if (!row) throw new Error('не нашёл строку использования в src/refund.rs');
  await ripple(row.x, row.y, 520);
  await sleep(160);
  await page.evaluate(() => {
    const rows = [...document.querySelectorAll('#usages-body .usage-row')];
    const hit = rows.find((r) => r.dataset.path === 'src/refund.rs' && r.dataset.line === '28') ||
      rows.find((r) => r.dataset.path === 'src/refund.rs');
    hit?.click();
  });
  await page.waitForFunction(
    () => document.querySelector('#file-tabs .file-tab.active')?.textContent.includes('refund.rs') &&
      document.querySelectorAll('#file-body .code-line').length >= 30,
    null,
    { timeout: 5000 },
  );
  await page.waitForSelector('#file-body .code-line.goto-flash', { timeout: 3000 });
  await page.waitForTimeout(500);
  mark('jump');
  await probe('jump');

  const sinceJump = () => (Date.now() / 1000 - marks.jump) * 1000;
  while (sinceJump() < (voiceLen('04-jump') + 0.7) * 1000) await sleep(100);
  await sleep(450);
  mark('end');
  await sleep(500);
  recording = false;
  await grabber;
} finally {
  recording = false;
  await ctx.close();
  await browser.close();
  server.close();
}

// Кадры сняты с разным шагом, поэтому видео собираем через concat с длительностями.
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
