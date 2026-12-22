// Запись ролика про экспорт сообщения в PDF: настоящий интерфейс панели
// под Playwright. У сообщения агента в ленте нажимаем кнопку экспорта —
// панель показывает «Собираем PDF через LaTeX…», агент (заглушка) отвечает
// через время сборки, панель скачивает файл и пишет «PDF сохранён.».
// Монтаж вставит между «Собираем…» и «PDF сохранён.» кадры готового PDF.
// Данные выдуманные: WebSocket подменён заглушкой, как в скриншотах README.
//
// Кадры снимаются captureScreenshot'ом DevTools: 432×768 при 2.5 = 1080×1920.
// Результат: shorts/out/.tmp/<ролик>/{take.mp4,marks.json}.
// Проверка раскладки: PROBE=1 node shorts/record-pdf.mjs 015 — сохранит
// screenshots состояний в shorts/out/.tmp/015/probe-*.png.
//
// Запуск: node shorts/record-pdf.mjs 015

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const SLUG = process.argv[2] || '015';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');
const PROBE = Boolean(process.env.PROBE);

const VIEW = { width: 432, height: 768 };
const SCALE = 2.5; // 432×768 × 2.5 = 1080×1920, ровно вертикаль 9:16

// ---------------------------------------------------------------- данные панели

const now = Date.now();
const at = (min) => now - min * 60_000;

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
];

const agents = [
  {
    name: 'home-pc',
    online: true,
    os: 'windows',
    version: '25.61',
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

// Ответ агента с формулой, таблицей, кодом и списком — тот же Markdown, из
// которого агент собирает PDF (shorts/assets/015/pdf/message.tex).
const ANSWER = [
  '### Возврат заказа',
  '',
  'Полный возврат обнуляет сумму, частичный — не больше остатка:',
  '',
  '$$',
  'R = \\min\\bigl(S,\\; T - F - D\\bigr)',
  '$$',
  '',
  'где $S$ — сумма заказа, $F$ — комиссия, $D$ — доставка.',
  '',
  '| Тип возврата | Сумма |',
  '|---|---:|',
  '| Полный | $T - F - D$ |',
  '| Частичный | $\\min(S,\\; T - F - D)$ |',
  '',
  '```rust',
  'if base.is_negative() {',
  '    return Money::zero(order.currency);',
  '}',
  '```',
  '',
  '### Что проверяет тест',
  '',
  '- полный возврат после отмены возвращает $T - F - D$;',
  '- при `order.refunded` сумма всегда ноль;',
  '- частичный возврат не больше остатка.',
  '',
  '```rust',
  '#[test]',
  'fn refunded_order_returns_zero() {',
  '    let mut order = Order::sample(4_890);',
  '    order.refunded = true;',
  '    assert_eq!(refund_amount(&order), Money::zero());',
  '}',
  '```',
  '',
  '**Итог:** изменения в `src/order.rs` и `tests/refund_test.rs`.',
  '',
  '### Крайние случаи',
  '',
  '| Случай | Что возвращается |',
  '|---|---:|',
  '| Скидка больше заказа | $0$ |',
  '| Возврат уже был | $0$ |',
  '| Доставка и комиссия | не возвращаются |',
  '',
  '**Проверка:** `cargo test --workspace` — 32 из 32.',
].join('\n');

const HISTORY = [
  {
    id: 'm1', ts: at(9), role: 'user', kind: 'text',
    text: 'Проверь расчёт возврата: полный и частичный, и добавь тесты.',
  },
  {
    id: 'm2', ts: at(8.6), role: 'assistant', kind: 'thinking',
    text: 'Смотрю src/order.rs: refund_amount уже есть, проверю отрицательный остаток и добавлю тесты.',
  },
  {
    id: 'm3', ts: at(8.4), role: 'assistant', kind: 'tool_use',
    tool: 'Read', text: 'src/order.rs',
  },
  {
    id: 'm3:r', ts: at(8.2), role: 'tool', kind: 'tool_result',
    text: 'pub fn refund_amount(order: &Order) -> Money {\n    let base = order.total - order.fee - order.shipping;\n    if order.refunded || base.is_negative() {\n        return Money::zero(order.currency);\n    }\n    base\n}',
  },
  {
    id: 'm4', ts: at(8.0), role: 'assistant', kind: 'text',
    text: ANSWER,
  },
];

// ---------------------------------------------------------------- заглушки

const timingFile = path.join(ASSETS, 'voice/timing.json');
const timing = JSON.parse(fs.readFileSync(timingFile, 'utf8'));
const voiceLen = (id) => timing.lines.find((l) => l.id === id)?.duration ?? 4;

const TAP_MS = 2300;
const CUT_A_MS = (voiceLen('02-tap') + 0.35) * 1000;
// Ответ агента приходит после стольких секунд сборки, сколько занимают
// реплики 03 и 04 плюс кадры готового PDF (S1 + S2 в build-pdf.mjs).
const BUILD_MS = (voiceLen('03-latex') + voiceLen('04-pdf') + 0.9) * 1000;
const RESPONSE_DELAY = Math.max(600, Math.round(CUT_A_MS + BUILD_MS - TAP_MS));

const mainStub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const history = ${JSON.stringify(HISTORY)};
  const responseDelay = ${RESPONSE_DELAY};
  const pdfData = btoa('%PDF-1.4 demo');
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
      } else if (msg.t === 'export_pdf') {
        setTimeout(() => this.emit({
          t: 'export_pdf', id: msg.id, data: pdfData, error: null,
        }), responseDelay);
      } else if (msg.t === 'ping') {
        this.emit({ t: 'pong' });
      }
    }
    close() { this.readyState = 3; }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
  }
  window.WebSocket = FakeSocket;
  // Скачивание PDF: панель нажимает ссылку с download — в записи файл не нужен.
  const realClick = HTMLAnchorElement.prototype.click;
  HTMLAnchorElement.prototype.click = function () {
    if (this.download) {
      window.__downloads = (window.__downloads || []).concat(this.download);
      return;
    }
    return realClick.call(this);
  };
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) => {
    const href = String(url);
    if (href === '/api/me') {
      return Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: '25.61' }), {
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
  .replace('<script src="/hl.js"></script>', `<script>${mainStub}</script>\n<script src="/hl.js"></script>`);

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
const origin = `http://127.0.0.1:${server.address().port}`;
const pageUrl = `${origin}/`;

// ---------------------------------------------------------------- браузер

fs.mkdirSync(ASSETS, { recursive: true });
fs.rmSync(WORK, { recursive: true, force: true });
fs.mkdirSync(FRAMES, { recursive: true });

// Страница готового PDF для вставок и карточки хука: собираем из message.tex
// тем же pdflatex, что и агент (нужен MiKTeX или TeX Live).
{
  const pdfDir = path.join(ASSETS, 'pdf');
  const tex = path.join(pdfDir, 'message.tex');
  const png = path.join(pdfDir, 'page-1.png');
  if (!fs.existsSync(png) || fs.statSync(png).mtimeMs < fs.statSync(tex).mtimeMs) {
    const buildDir = path.join(WORK, 'tex');
    fs.mkdirSync(buildDir, { recursive: true });
    fs.copyFileSync(tex, path.join(buildDir, 'message.tex'));
    try {
      execFileSync('pdflatex', ['-interaction=nonstopmode', '-halt-on-error', 'message.tex'], { cwd: buildDir, stdio: ['ignore', 'pipe', 'pipe'] });
      execFileSync('pdftoppm', ['-png', '-r', '300', '-f', '1', '-l', '1', '-singlefile', 'message.pdf', 'page'], { cwd: buildDir, stdio: ['ignore', 'pipe', 'pipe'] });
    } catch (e) {
      throw new Error(`не собрал assets/${SLUG}/pdf/page-1.png через pdflatex/pdftoppm: ${e.stderr?.toString().slice(-400) || e.message}`);
    }
    fs.copyFileSync(path.join(buildDir, 'page.png'), png);
    console.log('ok    pdf/page-1.png');
  }
}

async function launch() {
  try {
    return await chromium.launch();
  } catch {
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
  await cardPage.waitForTimeout(500);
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
  locale: 'ru-RU',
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
      // Кадр мог не сняться — следующий успеет.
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
        `<span style="position:absolute;left:-48px;top:-48px;width:96px;height:96px;border-radius:50%;` +
        `background:rgba(110,160,255,.30);border:3px solid rgba(110,160,255,.95);` +
        `animation:tapRing ${ms}ms ease-out forwards"></span>`;
      if (!document.getElementById('tap-style')) {
        const st = document.createElement('style');
        st.id = 'tap-style';
        st.textContent = '@keyframes tapRing{from{transform:scale(.3);opacity:.95}to{transform:scale(1.3);opacity:0}}';
        document.head.append(st);
      }
      document.body.append(d);
    },
    { x, y, ms },
  );

async function tap(loc, hold = 160) {
  const box = await loc.boundingBox();
  if (!box) throw new Error('не нашёл кнопку экспорта');
  await ripple(box.x + box.width / 2, box.y + box.height / 2, 700);
  await page.waitForTimeout(hold);
  if (!(await loc.boundingBox())) throw new Error('кнопка экспорта пропала до нажатия');
  await loc.evaluate((el) => el.click());
}

const sleep = (ms) => page.waitForTimeout(ms);
const since = (name) => (Date.now() / 1000 - marks[name]) * 1000;

try {
  await cdp.send('Page.enable');
  await cdp.send('Emulation.setDeviceMetricsOverride', {
    width: VIEW.width,
    height: VIEW.height,
    deviceScaleFactor: SCALE,
    mobile: true,
  });
  await page.goto(`${pageUrl}#agent=home-pc&session=claude:demo-1`);
  await page.waitForFunction(
    () => document.querySelectorAll('#feed .item').length >= 4 &&
      !document.getElementById('model-btn').hidden &&
      document.querySelectorAll('#feed .item .export-pdf').length >= 2,
    null,
    { timeout: 6000 },
  );
  await page.waitForTimeout(350);

  recording = true;
  grabber = grabLoop();
  await page.waitForTimeout(180);
  mark('start');
  await probe('start');

  // Кнопка экспорта у ответа агента с формулой, таблицей и кодом.
  const answer = page.locator('#feed .item.text').filter({ hasText: 'Что проверяет тест' }).first();
  const exportBtn = answer.locator('.foot .export-pdf').first();
  while (since('start') < TAP_MS) await sleep(50);
  await probe('tap-before');
  await tap(exportBtn);
  await page.waitForFunction(
    () => {
      const box = document.getElementById('hint');
      return box && box.textContent.includes('Собираем PDF');
    },
    null,
    { timeout: 2000 },
  );
  await sleep(280);
  mark('building');
  await probe('building');

  while (since('start') < CUT_A_MS) await sleep(50);
  mark('cutA');
  await probe('cutA');

  // Ответ агента: панель скачивает PDF и показывает «PDF сохранён.».
  await page.waitForFunction(
    () => {
      const box = document.getElementById('hint');
      return box && box.textContent.includes('PDF сохранён');
    },
    null,
    { timeout: 20000 },
  );
  await sleep(60);
  mark('saved');
  await probe('saved');

  const savedHold = (voiceLen('05-saved') + 0.55) * 1000;
  while (since('saved') < savedHold) await sleep(50);
  mark('end');
  await probe('end');
  await sleep(450);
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
