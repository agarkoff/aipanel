// Ранние сообщения в мобильной ленте. Вся переписка выдумана.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const SLUG = process.argv[2] || '016';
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

const thread = [
  'При возврате заказа доставку не возвращаем. Добавь это правило в расчёт.',
  'Вычту стоимость доставки из суммы заказа. Для заказа на 3 500 ₽ с доставкой 300 ₽ покупателю вернётся **3 200 ₽**.',
  'Что будет, если доставка бесплатная?',
  'Тогда вернём все **3 500 ₽**. Добавлю оба случая в тесты.',
  'Проверь ещё частичный возврат.',
  '### Частичный возврат\nЗапрошенная сумма не должна превышать доступный остаток.\n\n- Запрос 500 ₽ → вернём 500 ₽.\n- Запрос 4 000 ₽ → вернём 3 200 ₽.',
  'А если возврат уже прошёл?',
  'Проверю флаг `refunded` до расчёта остатка. Повторный запрос вернёт ноль.',
  'Покажи итоговый расчёт и запусти тесты.',
  '### Расчёт возврата\n```rust\nlet available = total - shipping;\nif refunded { return 0; }\nrequested.min(available.max(0))\n```\n### Проверка\n- Полный возврат — 3 200 ₽\n- Частичный — 500 ₽\n- Повторный — 0 ₽\n- Бесплатная доставка — 3 500 ₽\n\n**cargo test · 32 из 32 прошли**',
].map((text,i) => ({ id: 'm'+i, ts: at(11-i), kind:'text', role:i%2?'assistant':'user', text }));

const timingFile = path.join(ASSETS, 'voice/timing.json');
const timing = JSON.parse(fs.readFileSync(timingFile, 'utf8'));
const voiceLen = (id) => timing.lines.find((l) => l.id === id)?.duration ?? 4;

const mainStub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const history = ${JSON.stringify(thread.slice(4))};
  const earlier = ${JSON.stringify(thread.slice(0,4))};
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
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items: history, more: true,
        }), 20);
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({
          t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null,
        }), 0);
      } else if (msg.t === 'older') {
        setTimeout(() => this.emit({
          t: 'older', agent: msg.agent, session: msg.session, items: earlier, more: false,
        }), 950);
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
  if (!box) throw new Error('не нашёл кнопку возврата в конец');
  await ripple(box.x + box.width / 2, box.y + box.height / 2, 700);
  await page.waitForTimeout(hold);
  if (!(await loc.boundingBox())) throw new Error('кнопка возврата в конец пропала до нажатия');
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

  const top = () => page.locator('#feed').evaluate(el => el.scrollTo({top:0,behavior:'smooth'}));
  const hold = async (name,id) => {
    await sleep(Math.max(0, voiceLen(id)*1000 + 300 - since(name)));
  };
  await sleep(2350);
  await top();
  await sleep(500);
  mark('edge');
  await probe('edge');
  await hold('start','02-scroll');
  mark('load');
  await page.getByText('При возврате заказа', {exact:false}).first().waitFor({state:'attached',timeout:3000});
  await sleep(400);
  await top();
  await sleep(750);
  await probe('rule');
  await hold('load','03-load');
  mark('rule');
  await hold('rule','04-rule');
  mark('back');
  await sleep(400);
  await tap(page.locator('#to-end'));
  await sleep(800);
  await probe('back');
  await hold('back','05-back');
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
