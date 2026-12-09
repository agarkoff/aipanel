// Запись ролика про подагентов: настоящий интерфейс панели под Playwright.
// Один запрос разбит на три задачи, в ленте — три карточки подагентов: время,
// токены и статус, у каждой открывается своя лента поверх ленты сессии.
// Данные выдуманные: WebSocket подменён заглушкой, как в скриншотах README.
//
// Кадры снимаются screencast'ом DevTools: в отличие от recordVideo он пишет
// в разрешении устройства (432×768 при 2.5 = 1080×1920).
//
// Результат: shorts/out/.tmp/<ролик>/take.mp4, marks.json, кадры карточек
// в shorts/assets/<ролик>/.
//
// Запуск: node shorts/record-subagents.mjs 008

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const CARDS = path.join(ROOT, 'shorts/cards');
const SLUG = process.argv[2] || '008';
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
  list.push({ id, ts: now - (100 - n) * 5000, role, kind, text, ...extra });
  return id;
};

// Лента сессии заполнена сверху и снизу от карточек: на вертикальном кадре
// не должно оставаться пустых полей, а карточки подагентов — стоять в середине.
add(before, 'user', 'text', 'Разбей задачу: найди все вызовы chargeCard, перепиши возврат, прогони тесты оплаты.');
add(before, 'assistant', 'thinking', 'Три части независимы — запущу три подагента параллельно.');
add(before, 'assistant', 'subagent', 'Найти все вызовы chargeCard', { tool: 'Agent', sub: 'explore-1' });
add(before, 'tool', 'subagent_result', '7 вызовов в 4 файлах: src/charge.rs, src/refund.rs, src/api.rs, tests/charge_test.rs.', {
  sub: 'explore-1',
});
add(before, 'assistant', 'subagent', 'Переписать обработчик возврата', { tool: 'Agent', sub: 'general-2' });
add(before, 'assistant', 'subagent', 'Прогнать тесты оплаты', { tool: 'Agent', sub: 'general-3' });
add(before, 'assistant', 'text', 'Пока двое работают, проверю, как возврат считается по новой схеме.');
const sessionRead = add(before, 'assistant', 'tool_use', 'src/refund.rs', { tool: 'Read' });
add(before, 'tool', 'tool_result', 'pub fn refund_amount(order: &Order) -> Money {\n    order.total - order.fee\n}', {
  id: `${sessionRead}:r`,
});

// Список тоже заполнен: у настоящего пользователя в нём десятки сессий,
// а три строки на весь экран выглядят как обрезанный макет.
const sessions = [
  {
    key: 'claude:demo-1',
    tool: 'claude',
    title: 'Переводы на новую схему',
    cwd: '~/projects/payments',
    status: 'busy',
    live: true,
    updated_at: now - 30 * 1000,
    model: 'opus',
  },
  {
    key: 'claude:demo-2',
    tool: 'claude',
    title: 'Виток на новый API',
    cwd: '~/projects/payments',
    status: 'idle',
    live: false,
    updated_at: now - 12 * 60 * 1000,
    model: 'sonnet',
  },
  {
    key: 'claude:demo-3',
    tool: 'claude',
    title: 'Возвраты: правка схемы',
    cwd: '~/projects/payments',
    status: 'idle',
    live: false,
    updated_at: now - 2 * 60 * 60 * 1000,
    model: 'opus',
  },
  {
    key: 'opencode:demo-4',
    tool: 'opencode',
    title: 'Подсветка синтаксиса',
    cwd: '~/projects/demo',
    status: 'busy',
    live: true,
    updated_at: now - 4 * 60 * 1000,
    model: 'opencode-go/deepseek-v4.1-flash',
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
  },
  {
    key: 'codex:demo-6',
    tool: 'codex',
    title: 'Разбор логов выкатки',
    cwd: '~/projects/logs',
    status: 'idle',
    live: false,
    updated_at: now - 3 * 60 * 60 * 1000,
  },
  {
    key: 'claude:demo-7',
    tool: 'claude',
    title: 'Лендинг: тексты и метрики',
    cwd: '~/projects/web',
    status: 'idle',
    live: false,
    updated_at: now - 26 * 60 * 60 * 1000,
    model: 'sonnet',
  },
];

const agents = [{ name: 'home-pc', online: true, os: 'windows', version: '7.0', sessions }];

// Подагенты: первый уже закончил, два ещё работают. Время и токены карточка
// берёт из этого списка, поэтому заглушка присылает его заново, как настоящий
// агент, — цифры на карточках растут, а третий подагент успевает завершиться.
const subagents = [
  {
    id: 'explore-1',
    title: 'Найти все вызовы chargeCard',
    agent: 'Explore',
    running: false,
    started_at: now - 98_000,
    ended_at: now - 41_000,
    turn: { started_at: now - 98_000, input: 48_200, output: 6_100 },
  },
  {
    id: 'general-2',
    title: 'Переписать обработчик возврата',
    agent: 'general-purpose',
    running: true,
    started_at: now - 26_000,
    turn: { started_at: now - 26_000, input: 12_400, output: 2_800 },
  },
  {
    id: 'general-3',
    title: 'Прогнать тесты оплаты',
    agent: 'general-purpose',
    running: true,
    started_at: now - 18_000,
    turn: { started_at: now - 18_000, input: 9_600, output: 1_200 },
  },
];

// Лента подагента «Переписать обработчик возврата»: его собственный ход,
// открывается поверх ленты сессии. Заполнена целиком — панель не должна
// показывать пустоту под последним сообщением.
const subItems = [
  {
    id: 's1',
    ts: now - 25_000,
    role: 'assistant',
    kind: 'thinking',
    text: 'Открою src/refund.rs: посмотрю, как возврат считается сейчас.',
  },
  {
    id: 's2',
    ts: now - 23_000,
    role: 'assistant',
    kind: 'tool_use',
    text: 'chargeCard',
    tool: 'Grep',
  },
  {
    id: 's2:r',
    ts: now - 22_500,
    role: 'tool',
    kind: 'tool_result',
    text: 'src/charge.rs:42: fn charge_card(…)\nsrc/refund.rs:118: refund_amount(…)\nsrc/api.rs:77: post_refund(…)',
  },
  {
    id: 's3',
    ts: now - 20_000,
    role: 'assistant',
    kind: 'tool_use',
    text: 'src/refund.rs',
    tool: 'Read',
  },
  {
    id: 's3:r',
    ts: now - 19_000,
    role: 'tool',
    kind: 'tool_result',
    text: 'pub fn refund_amount(order: &Order) -> Money {\n    order.total - order.fee\n}',
  },
  {
    id: 's4',
    ts: now - 12_000,
    role: 'assistant',
    kind: 'text',
    text: 'Считаю возврат от суммы позиций: так схема сходится с бухгалтерией.',
  },
  {
    id: 's5',
    ts: now - 9_000,
    role: 'assistant',
    kind: 'tool_use',
    text: 'src/refund.rs',
    tool: 'Edit',
  },
  {
    id: 's5:r',
    ts: now - 8_500,
    role: 'tool',
    kind: 'tool_result',
    text: 'Обновлён src/refund.rs: 1 добавление, 1 удаление.',
  },
  {
    id: 's6',
    ts: now - 4_000,
    role: 'assistant',
    kind: 'text',
    text: 'Правлю обработчик возврата, дальше прогоню тесты оплаты.',
  },
];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const before = ${JSON.stringify(before)};
  const baseSubs = ${JSON.stringify(subagents)};
  const subItems = ${JSON.stringify(subItems)};
  class FakeSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 0;
      this.tick = 0;
      setTimeout(() => {
        this.readyState = 1;
        if (this.onopen) this.onopen();
        this.emit({ t: 'agents', agents });
      }, 0);
    }
    // Цифры подагентов меняются, как у настоящего агента: токены растут,
    // третий подагент через несколько секунд завершается.
    subList() {
      const list = baseSubs.map((s) => ({ ...s, turn: s.turn ? { ...s.turn } : s.turn }));
      const grow = this.tick;
      for (const s of list) {
        if (s.id === 'general-2') s.turn.output = 2800 + grow * 1200;
        if (s.id === 'general-3') s.turn.output = 1200 + grow * 900;
      }
      const last = list.find((s) => s.id === 'general-3');
      if (grow >= 3) {
        last.running = false;
        last.ended_at = Date.now();
        last.turn.output = 4200;
      }
      return list;
    }
    send(text) {
      const msg = JSON.parse(text);
      if (msg.t === 'watch') {
        setTimeout(() => this.emit({
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items: before,
        }), 0);
        setTimeout(() => this.emit({
          t: 'subagents', agent: msg.agent, session: msg.session, subagents: this.subList(),
        }), 120);
        if (!this.timer) {
          this.timer = setInterval(() => {
            this.tick += 1;
            this.emit({
              t: 'subagents', agent: msg.agent, session: msg.session, subagents: this.subList(),
            });
          }, 2000);
        }
      } else if (msg.t === 'watch_sub') {
        setTimeout(() => this.emit({
          t: 'sub_history', agent: msg.agent, session: msg.session, sub: msg.sub,
          reset: true, items: subItems,
        }), 80);
      } else if (msg.t === 'unwatch_sub') {
        // Лента закрытой панели больше не нужна.
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({ t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null }), 0);
      }
    }
    close() {
      this.readyState = 3;
      if (this.timer) clearInterval(this.timer);
    }
    emit(msg) { if (this.onmessage) this.onmessage({ data: JSON.stringify(msg) }); }
  }
  window.WebSocket = FakeSocket;
  const realFetch = window.fetch.bind(window);
  window.fetch = (url, opts) =>
    String(url) === '/api/me'
      ? Promise.resolve(new Response(JSON.stringify({ user: 'owner', version: '7.0' }), {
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
const cardCtx = await browser.newContext({ viewport: { width: 1080, height: 1920 }, colorScheme: 'dark' });
const cardPage = await cardCtx.newPage();
for (const name of fs.readdirSync(CARDS).filter((f) => f.endsWith('.html')).sort()) {
  await cardPage.goto(`file:///${path.join(CARDS, name).replace(/\\/g, '/')}`);
  await cardPage.waitForTimeout(400);
  await cardPage.screenshot({ path: path.join(ASSETS, `${path.basename(name, '.html')}.png`) });
  console.log(`ok    ${path.basename(name, '.html')}.png`);
}
await cardCtx.close();

// Запись панели: кадры снимаем сами через CDP. Screencast отдаёт картинку
// в CSS-пикселях (432×768), а captureScreenshot — в пикселях устройства
// (1080×1920), то есть с чётким текстом.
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

async function tapCard(index, hold = 260) {
  const loc = page.locator('#feed .sub-card').nth(index);
  await loc.scrollIntoViewIfNeeded();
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
  await page.waitForTimeout(700);

  await tap('#sessions .session');
  mark('open');
  await page.waitForFunction((count) => document.querySelectorAll('#feed .item').length === count, before.length);
  await page.waitForFunction((count) => document.querySelectorAll('#feed .sub-card').length === count, 3);
  // Статус и токены приходят отдельным списком и обновляются раз в секунду:
  // ждём их, иначе кадр начинается с пустых подписей «Agent».
  await page.waitForFunction(
    () => [...document.querySelectorAll('#feed .sub-card-meta')].filter((n) => n.textContent.trim()).length === 3,
  );
  // Лента открывается в конце; прокручиваем к карточкам, чтобы они встали
  // в середину кадра, а сверху и снизу был настоящий текст, а не пустота.
  await page.waitForTimeout(500);
  await page.evaluate(() => document.querySelector('#feed').scrollBy({ top: -260, behavior: 'smooth' }));
  await page.waitForTimeout(900);
  mark('prompt');

  // Карточки живут: время на «идёт» тикает, токены растут, третий подагент
  // успевает завершиться — его точка перестаёт пульсировать.
  await page.waitForTimeout(4200);

  await tapCard(1);
  mark('tap');
  await page.waitForFunction((count) => document.querySelectorAll('#sub-feed .item').length >= count, subItems.length);
  mark('sub');
  await page.waitForTimeout(3800);

  await tap('#sub-view-back');
  await page.waitForFunction(() => document.querySelector('#sub-view').hidden);
  mark('result');
  await page.waitForTimeout(600);
  mark('scroll-up');
  await page.waitForTimeout(1800);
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

// Кадры пишем на диск: в памяти держать сотни мегабайт незачем.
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
