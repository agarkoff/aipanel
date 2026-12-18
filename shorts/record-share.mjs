// Запись ролика про ссылку на сессию только для чтения: настоящий интерфейс
// под Playwright. В панели сессии меню «Поделиться» создаёт ссылку и копирует
// её; в соседней вкладке та же сессия открывается по /s/<токен> без входа —
// только переписка, без размышлений, вызовов инструментов и файлов. Потом
// возвращаемся в панель и отзываем ссылку в том же меню.
// Данные выдуманные: WebSocket подменён заглушкой, как в скриншотах README.
//
// Кадры снимаются captureScreenshot'ом DevTools: он пишет в пикселях устройства
// (432×768 при 2.5 = 1080×1920), то есть с чётким текстом. Во время перехода
// между вкладками grabber переключается на CDP-сессию активной страницы.
//
// Результат: shorts/out/.tmp/<ролик>/{take.mp4,marks.json}.
// Проверка раскладки: PROBE=1 node shorts/record-share.mjs 014 — сохранит
// screenshots состояний в shorts/out/.tmp/014/probe-*.png.
//
// Запуск: node shorts/record-share.mjs 014

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const SLUG = process.argv[2] || '014';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');
const PROBE = Boolean(process.env.PROBE);

const VIEW = { width: 432, height: 768 };
const SCALE = 2.5; // 432×768 × 2.5 = 1080×1920, ровно вертикаль 9:16

// ---------------------------------------------------------------- данные панели

const now = Date.now();
const at = (min) => now - min * 60_000;

// Токен выдуманный, но той же формы, что выдаёт сервер: 64 hex-символа.
const SHARE_TOKEN = '7f3a9c2e4b1d5a60f8c3e2d1b4a5968778695a4b3c2d1e0f9a8b7c6d5e4f3a2b';
const SHARE_EXPIRES_AT = Math.floor(now / 1000) + 7 * 24 * 3600;

const sessions = [
  {
    key: 'claude:demo-1',
    tool: 'claude',
    title: 'Возвраты: сумма возврата',
    cwd: '~/projects/payments',
    status: 'idle',
    live: true,
    updated_at: at(0.5),
    model: 'opus',
    total: { input: 1_284_000, output: 96_400 },
    repo: { root: '~/projects/payments', branch: 'main' },
  },
  {
    key: 'claude:demo-4',
    tool: 'claude',
    title: 'Тесты для API возвратов',
    cwd: '~/projects/payments',
    status: 'idle',
    live: false,
    updated_at: at(18),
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
    updated_at: at(4),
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
    updated_at: at(180),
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
    updated_at: at(26 * 60),
    model: 'gpt-5-codex',
    repo: { root: '~/projects/web', branch: 'main' },
  },
];

const agents = [
  {
    name: 'home-pc',
    online: true,
    os: 'windows',
    version: '25.54',
    limits: [
      {
        tool: 'claude',
        title: 'Claude',
        updated_at: now,
        meters: [
          { label: '5 часов', left: 62, resets_at: now + 2 * 3600 * 1000 },
          { label: 'Неделя', left: 84, resets_at: now + 4 * 24 * 3600 * 1000 },
        ],
      },
    ],
    sessions,
  },
];

// Одна и та же переписка в панели и по ссылке. В панели видны размышления,
// вызовы инструментов, результат правки и дифф; по ссылке — только сообщения
// человека и ответы агента.
const DIFF = `--- a/tests/refund_test.rs
+++ b/tests/refund_test.rs
@@ -18,6 +18,14 @@ fn full_refund_returns_total() {
     assert_eq!(refund_amount(&order), Money::new(4_890));
 }
 
+#[test]
+fn refunded_order_returns_zero() {
+    let mut order = Order::sample(4_890);
+    order.refunded = true;
+    assert_eq!(refund_amount(&order), Money::zero());
+}
+
 #[test]
 fn partial_refund_keeps_remainder() {`;

const HISTORY = [
  {
    id: 'm1', ts: at(9), role: 'user', kind: 'text',
    text: 'Разбей возврат на сумму и полный: нужна общая `refund_amount`.',
  },
  {
    id: 'm2', ts: at(8.6), role: 'assistant', kind: 'thinking',
    text: 'Смотрю order.rs и refund.rs: refund_amount уже есть, надо проверить вызовы и добавить тесты.',
  },
  {
    id: 'm3', ts: at(8.4), role: 'assistant', kind: 'tool_use',
    tool: 'Read', text: 'src/order.rs',
  },
  {
    id: 'm3:r', ts: at(8.2), role: 'tool', kind: 'tool_result',
    text: 'pub fn refund_amount(order: &Order) -> Money {\n    if order.refunded {\n        return Money::zero(order.currency);\n    }\n    let base = order.total - order.fee - order.shipping;\n    if base.is_negative() {\n        return Money::zero(order.currency);\n    }\n    base\n}',
  },
  {
    id: 'm5', ts: at(8), role: 'assistant', kind: 'text',
    text: 'Готово: `refund_amount` считает сумму возврата, а `partial_refund` ограничивает её остатком.',
  },
  {
    id: 'm6', ts: at(7.2), role: 'user', kind: 'text',
    text: 'Добавь тесты на возврат после отмены и на частичный возврат.',
  },
  {
    id: 'm7', ts: at(6.9), role: 'assistant', kind: 'tool_use',
    tool: 'Edit', text: 'tests/refund_test.rs',
  },
  {
    id: 'm7:r', ts: at(6.7), role: 'tool', kind: 'tool_result',
    text: 'Обновлён tests/refund_test.rs: 38 добавлений, 2 удаления.',
  },
  {
    id: 'm9', ts: at(6.6), role: 'assistant', kind: 'diff',
    text: DIFF,
  },
  {
    id: 'm10', ts: at(6.2), role: 'assistant', kind: 'text',
    text: 'Добавил в `tests/refund_test.rs`: возврат после отмены обнуляет сумму, а частичный не превышает остаток. Все 32 теста прошли.',
  },
  {
    id: 'm11', ts: at(5.4), role: 'user', kind: 'text',
    text: 'Проверь, что сумма не уходит в минус при скидке больше заказа.',
  },
  {
    id: 'm12', ts: at(5.0), role: 'assistant', kind: 'text',
    text: 'Добавил защиту в `src/order.rs`:\n\n```rust\nif base.is_negative() {\n    return Money::zero(order.currency);\n}\n```\n\n`refund_amount` возвращает ноль, если скидка и доставка больше суммы заказа.',
  },
  {
    id: 'm13', ts: at(4.2), role: 'user', kind: 'text',
    text: 'Отлично, оставляем.',
  },
  {
    id: 'm14', ts: at(4), role: 'assistant', kind: 'text',
    text: 'Готово. Изменения только в `src/order.rs` и `tests/refund_test.rs`.',
  },
];

const SHARED_COUNT = HISTORY.filter(
  (item) => item.kind === 'text' && (item.role === 'user' || item.role === 'assistant'),
).length;

// ---------------------------------------------------------------- заглушки

const mainStub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const history = ${JSON.stringify(HISTORY)};
  const shareToken = ${JSON.stringify(SHARE_TOKEN)};
  const shareExpiresAt = ${SHARE_EXPIRES_AT};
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
      } else if (msg.t === 'share_create') {
        setTimeout(() => this.emit({
          t: 'share_link', id: msg.id, ok: true, token: shareToken, expires_at: shareExpiresAt,
        }), 180);
      } else if (msg.t === 'share_revoke') {
        setTimeout(() => this.emit({
          t: 'share_revoked', id: msg.id, ok: true,
        }), 160);
      } else if (msg.t === 'ping') {
        this.emit({ t: 'pong' });
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
  }
  window.WebSocket = FakeSocket;
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) => {
    const href = String(url);
    if (href === '/api/me') {
      return Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: '25.54' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }));
    }
    return realFetch(url, opts);
  };
})();
`;

const shareStub = `
(() => {
  const history = ${JSON.stringify(HISTORY)};
  class FakeShareSocket {
    static OPEN = 1;
    constructor(url) {
      this.url = url;
      this.readyState = 0;
      setTimeout(() => {
        this.readyState = 1;
        if (this.onopen) this.onopen();
        setTimeout(() => this.emit({
          t: 'history', agent: 'shared', session: 'shared', reset: true,
          items: history, drop: [], more: false,
        }), 60);
      }, 0);
    }
    send(text) {
      const msg = JSON.parse(text);
      if (msg.t === 'ping') this.emit({ t: 'pong' });
      else if (msg.t === 'older') this.emit({
        t: 'older', agent: 'shared', session: 'shared', items: [], more: false,
      });
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
  }
  window.WebSocket = FakeShareSocket;
})();
`;

const fixture = fs
  .readFileSync(path.join(STATIC, 'index.html'), 'utf8')
  .replace('<script src="/hl.js"></script>', `<script>${mainStub}</script>\n<script src="/hl.js"></script>`);

const shareFixture = fs
  .readFileSync(path.join(STATIC, 'share.html'), 'utf8')
  .replace('<script src="/share.js"></script>', `<script>${shareStub}</script>\n<script src="/share.js"></script>`);

const assets = new Map([
  ['/md.js', 'text/javascript; charset=utf-8'],
  ['/hl.js', 'text/javascript; charset=utf-8'],
  ['/suggest.js', 'text/javascript; charset=utf-8'],
  ['/share.js', 'text/javascript; charset=utf-8'],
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
  if (/^\/s\/[0-9a-f]{64}\/?$/.test(url.pathname)) {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end(shareFixture);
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
const origin = `http://127.0.0.1:${server.address().port}`;
const pageUrl = `${origin}/`;
const shareUrl = `${origin}/s/${SHARE_TOKEN}`;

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
const timing = JSON.parse(fs.readFileSync(timingFile, 'utf8'));
const voiceLen = (id) => timing.lines.find((l) => l.id === id)?.duration ?? 4;

const ctx = await browser.newContext({
  viewport: VIEW,
  deviceScaleFactor: SCALE,
  isMobile: true,
  hasTouch: true,
  colorScheme: 'dark',
  locale: 'ru-RU',
  permissions: ['clipboard-read', 'clipboard-write'],
});
const page = await ctx.newPage();
page.on('pageerror', (e) => console.error(`pageerror: ${e.message}`));
page.on('console', (m) => {
  if (m.type() === 'error') console.error(`console: ${m.text()}`);
});
const cdp = await ctx.newCDPSession(page);

// Вторая вкладка: по ссылке открывается та же сессия без входа в панель.
const sharePage = await ctx.newPage();
sharePage.on('pageerror', (e) => console.error(`share pageerror: ${e.message}`));
sharePage.on('console', (m) => {
  if (m.type() === 'error') console.error(`share console: ${m.text()}`);
});
const shareCdp = await ctx.newCDPSession(sharePage);

const frames = [];
let recording = false;
let grabber = null;
let activeCdp = cdp;

async function grabLoop() {
  while (recording) {
    const t = Date.now() / 1000;
    const session = activeCdp;
    try {
      const shot = await session.send('Page.captureScreenshot', { format: 'jpeg', quality: 95, fromSurface: true });
      frames.push({ t, data: shot.data });
    } catch {
      // Кадр мог не сняться в момент переключения вкладки — следующий успеет.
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
  const shot = await activeCdp.send('Page.captureScreenshot', { format: 'png', fromSurface: true });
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

const sleep = (ms) => page.waitForTimeout(ms);
const since = (name) => (Date.now() / 1000 - marks[name]) * 1000;

// Плавная прокрутка ленты на странице ссылки: от последних сообщений к началу.
async function scrollShareTo(top, ms = 1400) {
  const start = await sharePage.evaluate(() => {
    const feed = document.getElementById('share-feed');
    return feed.scrollTop;
  });
  const steps = Math.max(1, Math.round(ms / 50));
  for (let i = 1; i <= steps; i++) {
    const k = i / steps;
    const eased = k < 0.5 ? 2 * k * k : 1 - Math.pow(-2 * k + 2, 2) / 2;
    const value = Math.round(start + (top - start) * eased);
    await sharePage.evaluate((v) => {
      document.getElementById('share-feed').scrollTop = v;
    }, value);
    await sharePage.waitForTimeout(50);
  }
}

try {
  await cdp.send('Page.enable');
  await shareCdp.send('Page.enable');
  await cdp.send('Emulation.setDeviceMetricsOverride', {
    width: VIEW.width,
    height: VIEW.height,
    deviceScaleFactor: SCALE,
    mobile: true,
  });
  await page.goto(`${pageUrl}#agent=home-pc&session=claude:demo-1`);
  await page.waitForFunction(
    () => document.querySelectorAll('#feed .item').length >= 8 &&
      !document.getElementById('model-btn').hidden,
    null,
    { timeout: 6000 },
  );
  await page.waitForTimeout(350);

  recording = true;
  grabber = grabLoop();
  await page.waitForTimeout(180);
  mark('start');
  await probe('start');

  // Панель сессии: меню открывается нажатием на модель. В секции «Поделиться»
  // кнопка «Ссылка для просмотра» и «Отозвать».
  await sleep(350);
  await tap('#model-btn');
  await page.waitForSelector('#session-menu:not([hidden])', { timeout: 3000 });
  await sleep(220);
  await probe('menu');

  // Нажимаем «Ссылка для просмотра» — ссылка копируется, статус под кнопками.
  while (since('start') < 2600) await sleep(50);
  await tap('#sm-share');
  await page.waitForFunction(
    () => {
      const box = document.getElementById('sm-share-status');
      return !box.hidden && box.textContent.includes('Ссылка');
    },
    null,
    { timeout: 3000 },
  );
  await sleep(160);
  mark('link');
  await probe('link');

  const menuBeat = (voiceLen('02-menu') + 0.55) * 1000;
  while (since('start') < menuBeat) await sleep(50);

  // Открываем скопированную ссылку в соседней вкладке: пока она грузится,
  // в кадре остаётся панель со статусом «Ссылка скопирована».
  await sharePage.goto(shareUrl);
  await sharePage.waitForFunction(
    (count) => {
      const state = document.getElementById('share-state');
      return document.querySelectorAll('#share-feed .item').length === count && state.hidden;
    },
    SHARED_COUNT,
    { timeout: 5000 },
  );
  await sharePage.waitForTimeout(260);
  await sharePage.bringToFront();
  await sharePage.waitForTimeout(140);
  activeCdp = shareCdp;
  await sharePage.waitForTimeout(180);
  mark('view');
  await probe('view');

  const viewBeat = (voiceLen('03-open') + 0.45) * 1000;
  while (since('view') < viewBeat) await sleep(50);

  // Прокручиваем переписку к началу: видно, что в ленте только сообщения
  // человека и ответы агента, без размышлений и вызовов инструментов.
  mark('readonly');
  await probe('readonly');
  await scrollShareTo(0, 1500);
  await sharePage.waitForTimeout(220);
  await probe('readonly-top');

  const readonlyBeat = (voiceLen('04-readonly') + 0.55) * 1000;
  while (since('readonly') < readonlyBeat) await sleep(50);

  // Возвращаемся во вкладку панели и отзываем ссылку в том же меню.
  await page.bringToFront();
  await sleep(150);
  activeCdp = cdp;
  await sleep(160);
  mark('revoke');
  await probe('revoke-before');

  if (await page.locator('#session-menu').isHidden()) {
    await tap('#model-btn');
    await page.waitForSelector('#session-menu:not([hidden])', { timeout: 3000 });
    await sleep(180);
  }
  await sleep(750);
  await tap('#sm-share-revoke');
  await page.waitForFunction(
    () => {
      const box = document.getElementById('sm-share-status');
      return !box.hidden && box.textContent.includes('отозваны');
    },
    null,
    { timeout: 3000 },
  );
  await sleep(180);
  await probe('revoke');

  const revokeBeat = (voiceLen('05-revoke') + 0.45) * 1000;
  while (since('revoke') < revokeBeat) await sleep(50);
  await sleep(420);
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
