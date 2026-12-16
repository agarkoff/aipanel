// Запись ролика про три агента в одной панели: настоящий интерфейс под Playwright.
// Список сессий Claude Code, opencode и Codex, открытая сессия Claude Code и
// продолжение её в opencode через меню сессии: три инструмента с моделями,
// выбор модели, новая сессия в том же каталоге.
// Данные выдуманные: WebSocket подменён заглушкой, как в скриншотах README.
//
// Кадры снимаются captureScreenshot'ом DevTools: он пишет в пикселях устройства
// (432×768 при 2.5 = 1080×1920), то есть с чётким текстом.
//
// Результат: shorts/out/.tmp/<ролик>/{take.mp4,marks.json}.
//
// Запуск: node shorts/record-three.mjs 010

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const SLUG = process.argv[2] || '010';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');

const VIEW = { width: 432, height: 768 };
const SCALE = 2.5; // 432×768 × 2.5 = 1080×1920, ровно вертикаль 9:16

// ---------------------------------------------------------------- данные

const now = Date.now();
let n = 0;
const before = [];
const add = (list, role, kind, text, extra = {}) => {
  n += 1;
  const id = `m${n}`;
  list.push({ id, ts: now - (100 - n) * 4000, role, kind, text, ...extra });
  return id;
};

// Лента сессии Claude Code заполнена: на вертикальном кадре не должно быть
// пустых полей ни сверху, ни снизу.
add(before, 'user', 'text', 'Возврат считается не по позициям, а по сумме заказа: проверь и прогони тесты оплаты.');
add(before, 'assistant', 'thinking', 'Сначала посмотрю, как возврат считается сейчас.');
const read = add(before, 'assistant', 'tool_use', 'src/refund.rs', { tool: 'Read' });
add(before, 'tool', 'tool_result', 'pub fn refund_amount(order: &Order) -> Money {\n    order.total - order.fee\n}', {
  id: `${read}:r`,
});
add(before, 'assistant', 'text', 'Считает от суммы заказа — схема сходится с бухгалтерией. Правлю тест возврата.');
const edit = add(before, 'assistant', 'tool_use', 'tests/refund_test.rs', { tool: 'Edit' });
add(before, 'tool', 'tool_result', 'Обновлён tests/refund_test.rs: 6 добавлений, 2 удаления.', { id: `${edit}:r` });
add(before, 'assistant', 'text', 'Дальше прогоняю тесты оплаты целиком: их тридцать два.');
const run = add(before, 'assistant', 'tool_use', 'cargo test --workspace', { tool: 'Bash' });
add(before, 'tool', 'tool_result', 'running 32 tests\ntest result: ok. 32 passed; 0 failed', { id: `${run}:r` });

// Список заполнен: у настоящего пользователя в нём десятки сессий, а три
// строки на весь экран выглядят как обрезанный макет.
const sessions = [
  {
    key: 'claude:demo-1',
    tool: 'claude',
    title: 'Тесты для API',
    cwd: '~/projects/payments',
    status: 'busy',
    live: true,
    updated_at: now - 30 * 1000,
    model: 'opus',
    repo: { root: '~/projects/payments', branch: 'main' },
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
    key: 'claude:demo-6',
    tool: 'claude',
    title: 'Возвраты: правка схемы',
    cwd: '~/projects/payments',
    status: 'idle',
    live: false,
    updated_at: now - 2 * 60 * 60 * 1000,
    model: 'opus',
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
    key: 'opencode:demo-5',
    tool: 'opencode',
    title: 'Список файлов и иконки',
    cwd: '~/projects/demo',
    status: 'idle',
    live: false,
    updated_at: now - 6 * 60 * 60 * 1000,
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

const agents = [{ name: 'home-pc', online: true, os: 'windows', version: '25.17', sessions }];

// Новая сессия opencode, в которую переезжает работа из Claude Code: тот же
// каталог и та же задача, только инструмент другой.
const continued = {
  key: 'opencode:demo-10',
  tool: 'opencode',
  title: 'Тесты для API',
  cwd: '~/projects/payments',
  status: 'busy',
  live: true,
  updated_at: now,
  model: 'opencode-go/deepseek-v4.1-flash',
  repo: { root: '~/projects/payments', branch: 'main' },
};

const after = [
  {
    id: 'h1',
    ts: now - 60_000,
    role: 'user',
    kind: 'text',
    text:
      'Продолжение сессии из Claude Code. \n\n' +
      'Задача: возврат считается по сумме заказа, а не по позициям.\n' +
      'Сделано: правка src/refund.rs, тест возврата, cargo test --workspace — 32 теста прошли.\n' +
      'Дальше: проверить, что возврат сходится на заказе с доставкой.',
  },
  {
    id: 'h2',
    ts: now - 52_000,
    role: 'assistant',
    kind: 'thinking',
    text: 'Переписку принял: возврат уже считается по сумме. Проверю заказ с доставкой.',
  },
  {
    id: 'h3',
    ts: now - 48_000,
    role: 'assistant',
    kind: 'tool_use',
    text: 'cargo test refund -- --nocapture',
    tool: 'Bash',
  },
  {
    id: 'h3:r',
    ts: now - 44_000,
    role: 'tool',
    kind: 'tool_result',
    text: 'running 3 tests\ntest result: ok. 3 passed; 0 failed',
  },
  {
    id: 'h4',
    ts: now - 36_000,
    role: 'assistant',
    kind: 'text',
    text: 'Тесты на возврат проходят. Дальше — заказ с доставкой: там сумма позиций и доставка считаются отдельно.',
  },
  {
    id: 'h5',
    ts: now - 28_000,
    role: 'assistant',
    kind: 'tool_use',
    text: 'src/refund.rs',
    tool: 'Read',
  },
  {
    id: 'h5:r',
    ts: now - 24_000,
    role: 'tool',
    kind: 'tool_result',
    text: 'pub fn refund_total(order: &Order) -> Money {\n    order.items + order.shipping\n}',
  },
  {
    id: 'h6',
    ts: now - 16_000,
    role: 'assistant',
    kind: 'tool_use',
    text: 'tests/refund_test.rs',
    tool: 'Edit',
  },
  {
    id: 'h6:r',
    ts: now - 12_000,
    role: 'tool',
    kind: 'tool_result',
    text: 'Обновлён tests/refund_test.rs: 4 добавления.',
  },
  {
    id: 'h7',
    ts: now - 6_000,
    role: 'assistant',
    kind: 'text',
    text: 'Добавил тест на заказ с доставкой — прогоняю оплату ещё раз.',
  },
];

// Модели для перехода: их показывает меню сессии и список выбора.
const opencodeModels = [
  { provider: 'opencode-go', id: 'deepseek-v4.1-flash', name: 'DeepSeek V4.1 Flash' },
  { provider: 'opencode-go', id: 'kimi-k2', name: 'Kimi K2' },
  { provider: 'opencode-go', id: 'qwen3-coder', name: 'Qwen3 Coder' },
];
const codexModels = [
  { id: 'gpt-5-codex', name: 'GPT-5 Codex' },
  { id: 'gpt-5', name: 'GPT-5' },
];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const before = ${JSON.stringify(before)};
  const after = ${JSON.stringify(after)};
  const continued = ${JSON.stringify(continued)};
  const opencodeModels = ${JSON.stringify(opencodeModels)};
  const codexModels = ${JSON.stringify(codexModels)};
  const first = ${JSON.stringify(sessions[0].key)};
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
        const items = msg.session === continued.key ? after : before;
        setTimeout(() => this.emit({
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items,
        }), 0);
      } else if (msg.t === 'launch_state') {
        setTimeout(() => this.emit({
          t: 'launch_state', id: msg.id, agent: msg.agent, tool: 'claude',
          claude: 'opus', opencode: 'opencode-go/deepseek-v4.1-flash', codex: 'gpt-5-codex',
        }), 0);
      } else if (msg.t === 'tool_models') {
        const models = msg.tool === 'opencode' ? opencodeModels : msg.tool === 'codex' ? codexModels : [];
        const recents = msg.tool === 'opencode' ? ['opencode-go/deepseek-v4.1-flash'] : ['gpt-5-codex'];
        setTimeout(() => this.emit({ t: 'tool_models', id: msg.id, models, recents }), 60);
      } else if (msg.t === 'handoff') {
        // Переход отвечает так же, как агент: ok и ключ новой сессии.
        setTimeout(() => {
          this.emit({ t: 'result', id: msg.id, ok: true, session: continued.key });
          agents[0].sessions.unshift(continued);
          setTimeout(() => this.emit({ t: 'agents', agents }), 120);
        }, 500);
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({ t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null }), 0);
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

async function tap(selector, hold = 260) {
  const loc = page.locator(selector).first();
  const box = await loc.boundingBox();
  if (box) await ripple(box.x + box.width / 2, box.y + box.height / 2);
  await page.waitForTimeout(hold);
  await loc.tap();
}

try {
  await cdp.send('Page.enable');
  // Явно включаем масштаб устройства: без этого снимок выходит в CSS-пикселях.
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
  mark('list');
  // Список — часть кадра: показываем его целиком, а не одним кадром на склейке.
  await page.waitForTimeout(2000);

  await tap('#sessions .session');
  mark('open');
  await page.waitForFunction((count) => document.querySelectorAll('#feed .item').length >= count, before.length);
  await page.waitForTimeout(1200);
  mark('menu');
  await tap('#model-btn');
  // Меню показывает три инструмента с моделями: ждём, пока придут настройки
  // запуска, иначе у строк будет «выбрать модель» вместо названий.
  await page.waitForFunction(
    () =>
      document.querySelectorAll('#sm-providers .sm-provider').length === 3 &&
      [...document.querySelectorAll('#sm-providers .sm-provider-model')].every((n) => n.textContent.trim()),
  );
  await page.waitForTimeout(2200);
  mark('pick');
  await page.locator('#sm-providers .sm-provider').nth(1).tap();

  await page.waitForFunction(() => document.querySelectorAll('#models .model').length >= 3);
  await page.waitForTimeout(1500);
  mark('new');
  await page.locator('#models .model').first().tap();

  // Переход: панель сама открывает новую сессию, в ней — переписка из старой.
  await page.waitForFunction((count) => document.querySelectorAll('#feed .item').length >= count, after.length);
  await page.waitForTimeout(600);
  mark('continued');
  await page.waitForTimeout(2200);
  mark('end');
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
