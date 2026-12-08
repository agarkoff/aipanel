// Запись ролика про десктопную версию: настоящая страница панели в окне монитора
// (1440×900, без мобильной эмуляции) и та же сессия на телефоне. Данные выдуманные:
// WebSocket подменён заглушкой, как в скриншотах README.
//
// Результат: shorts/out/.tmp/<ролик>/take.mp4 (десктоп), take-phone.mp4 (телефон),
// marks.json, layout.json и кадры карточек в shorts/assets/<ролик>/.
//
// Запуск: node shorts/record-desktop.mjs 007

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const CARDS = path.join(ROOT, 'shorts/cards');
const SLUG = process.argv[2] || '007';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);

const DESK = { width: 1440, height: 900, scale: 2 }; // 2880×1800 пикселей устройства
const PHONE = { width: 432, height: 768, scale: 2.5 }; // 1080×1920, как в остальных роликах

// ---------------------------------------------------------------- данные

const now = Date.now();
let n = 0;
const row = [];
const add = (list, role, kind, text, extra = {}) => {
  n += 1;
  const id = `m${n}`;
  list.push({ id, ts: now - (100 - n) * 5000, role, kind, text, ...extra });
  return id;
};

add(row, 'user', 'text', 'Удали из списка сессии, которые скрыты: они висят после удаления.');
add(
  row,
  'assistant',
  'thinking',
  'В ленте фильтр visible() уже есть, а список отдаёт всё подряд — поправлю его.',
);
const edit = add(row, 'assistant', 'tool_use', 'src/api/sessions.rs', { tool: 'Edit' });
add(row, 'assistant', 'tool_result', 'The file src/api/sessions.rs has been updated.', {
  id: `${edit}:r`,
});

const before = row.map((m) => ({ ...m }));
const after = row.map((m) => ({ ...m }));
add(
  after,
  'assistant',
  'diff',
  '--- a/src/api/sessions.rs\n' +
    '+++ b/src/api/sessions.rs\n' +
    '@@ -44,7 +44,10 @@ pub async fn list(State(st): State<App>) -> Json<Vec<Session>> {\n' +
    '     let mut out = Vec::new();\n' +
    '     for (key, session) in st.sessions.lock().await.iter() {\n' +
    '-        out.push(session.view(key));\n' +
    '+        if session.visible() {\n' +
    '+            out.push(session.view(key));\n' +
    '+        }\n' +
    '     }\n' +
    '     Json(out)\n' +
    ' }\n',
);
add(after, 'assistant', 'text', 'Готово: 128 тестов, 0 падений.');

const sessions = [
  {
    key: 'claude:demo-1',
    tool: 'claude',
    title: 'Фильтр удалённых сессий',
    cwd: '~/projects/api',
    status: 'busy',
    live: true,
    updated_at: now - 20 * 1000,
    model: 'opus',
  },
  {
    key: 'opencode:demo-2',
    tool: 'opencode',
    title: 'Подсветка синтаксиса',
    cwd: '~/projects/demo',
    status: 'busy',
    live: true,
    updated_at: now - 5 * 60 * 1000,
    model: 'opencode-go/deepseek-v4.1-flash',
  },
  {
    key: 'codex:demo-3',
    tool: 'codex',
    title: 'Разбор логов выкатки',
    cwd: '~/projects/logs',
    status: 'idle',
    live: false,
    updated_at: now - 3 * 60 * 60 * 1000,
  },
];

const agents = [{ name: 'home-pc', online: true, os: 'windows', version: '7.0', sessions }];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const before = ${JSON.stringify(before)};
  const after = ${JSON.stringify(after)};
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
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items: before,
        }), 0);
        // Ход агента заканчивается через секунду с небольшим: появляется дифф.
        setTimeout(() => this.emit({
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items: after,
        }), 1300);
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
fs.mkdirSync(WORK, { recursive: true });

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

// Кадры снимаем сами через CDP: captureScreenshot отдаёт картинку в пикселях
// устройства, поэтому текст остаётся чётким и после уменьшения в монтаже.
async function record({ view, mobile, steps, file }) {
  const dir = path.join(WORK, path.basename(file, '.mp4'));
  fs.mkdirSync(dir, { recursive: true });

  const ctx = await browser.newContext({
    viewport: { width: view.width, height: view.height },
    deviceScaleFactor: view.scale,
    isMobile: mobile,
    hasTouch: mobile,
    colorScheme: 'dark',
  });
  const page = await ctx.newPage();
  const cdp = await ctx.newCDPSession(page);

  const frames = [];
  let recording = false;
  let grabber = null;

  const grabLoop = async () => {
    while (recording) {
      const t = Date.now() / 1000;
      try {
        const shot = await cdp.send('Page.captureScreenshot', { format: 'jpeg', quality: 90, fromSurface: true });
        frames.push({ t, data: shot.data });
      } catch {
        break;
      }
      await new Promise((r) => setTimeout(r, 35));
    }
  };

  const marks = {};
  const mark = (name) => {
    marks[name] = Number((Date.now() / 1000).toFixed(3));
  };
  const layout = {};

  try {
    await cdp.send('Page.enable');
    await cdp.send('Emulation.setDeviceMetricsOverride', {
      width: view.width,
      height: view.height,
      deviceScaleFactor: view.scale,
      mobile,
    });
    await page.goto(pageUrl);
    await page.waitForSelector('#sessions .session');
    await page.waitForTimeout(300);

    recording = true;
    grabber = grabLoop();
    await page.waitForTimeout(250);
    mark('list');

    await steps({ page, mark, layout, view });
    mark('end');
    recording = false;
    await grabber;
  } finally {
    recording = false;
    await ctx.close();
  }

  if (frames.length < 10) throw new Error(`слишком мало кадров: ${frames.length}`);

  const files = [];
  frames.forEach((f, i) => {
    const name = `f${String(i + 1).padStart(5, '0')}.jpg`;
    fs.writeFileSync(path.join(dir, name), Buffer.from(f.data, 'base64'));
    files.push(name);
  });

  const first = frames[0].t;
  const span = marks.end - first + 0.25;
  const lines = [];
  for (let i = 0; i < frames.length; i++) {
    const start = frames[i].t - first;
    const next = i + 1 < frames.length ? frames[i + 1].t - first : span;
    lines.push(`file '${files[i]}'`);
    lines.push(`duration ${Math.max(1 / 60, next - start).toFixed(4)}`);
  }
  lines.push(`file '${files[files.length - 1]}'`);
  lines.push(`file '${files[files.length - 1]}'`);
  fs.writeFileSync(path.join(dir, 'list.txt'), lines.join('\n'), 'utf8');

  execFileSync(
    'ffmpeg',
    [
      '-y', '-loglevel', 'error',
      '-f', 'concat', '-safe', '0', '-i', path.join(dir, 'list.txt'),
      '-fps_mode', 'vfr', '-pix_fmt', 'yuv420p',
      '-c:v', 'libx264', '-preset', 'medium', '-crf', '16',
      file,
    ],
    { stdio: ['ignore', 'pipe', 'pipe'] },
  );

  const rel = {};
  for (const [k, v] of Object.entries(marks)) rel[k] = Number((v - first).toFixed(3));
  const duration = Number(
    execFileSync('ffprobe', ['-v', 'error', '-show_entries', 'format=duration', '-of', 'default=nw=1:nk=1', file])
      .toString()
      .trim(),
  );

  fs.rmSync(dir, { recursive: true, force: true });
  console.log(`ok    ${path.relative(ROOT, file)} — ${duration.toFixed(2)} с, ${frames.length} кадров`);
  return { marks: rel, duration: Number(duration.toFixed(2)), layout };
}

const box = (b) => (b ? { x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.width), h: Math.round(b.height) } : null);

// 1. Десктоп: та же сессия, дифф в ленте, список сессий слева.
const desk = await record({
  view: DESK,
  mobile: false,
  file: path.join(WORK, 'take.mp4'),
  steps: async ({ page, mark, layout }) => {
    await page.locator('#sessions .session').first().click();
    mark('open');
    await page.waitForSelector('.item.diff');

    // Дифф ставим в верхнюю часть ленты: при наезде камеры он не уйдёт за кадр.
    await page.evaluate(() => {
      const feed = document.querySelector('#feed');
      const card = document.querySelector('.item.diff');
      feed.scrollTo({ top: Math.max(0, card.offsetTop - 90), behavior: 'smooth' });
    });
    await page.waitForTimeout(700);
    mark('prompt');
    layout.diff = box(await page.locator('.item.diff').boundingBox());
    layout.sidebar = box(await page.locator('#sidebar').boundingBox());
    layout.feed = box(await page.locator('#feed').boundingBox());
    await page.waitForTimeout(2600);

    await page.evaluate(() => {
      const feed = document.querySelector('#feed');
      feed.scrollTo({ top: feed.scrollHeight, behavior: 'smooth' });
    });
    mark('scroll');
    await page.waitForTimeout(1700);
    await page.evaluate(() => document.querySelector('#feed').scrollBy({ top: -260, behavior: 'smooth' }));
    await page.waitForTimeout(1200);
  },
});

// 2. Телефон: та же сессия и тот же дифф — «когда уходишь из-за стола».
const phone = await record({
  view: PHONE,
  mobile: true,
  file: path.join(WORK, 'take-phone.mp4'),
  steps: async ({ page, mark, layout }) => {
    await page.locator('#sessions .session').first().tap();
    mark('open');
    await page.waitForSelector('.item.diff');
    await page.evaluate(() => {
      const feed = document.querySelector('#feed');
      const card = document.querySelector('.item.diff');
      feed.scrollTo({ top: Math.max(0, card.offsetTop - 150), behavior: 'smooth' });
    });
    await page.waitForTimeout(600);
    mark('prompt');
    layout.diff = box(await page.locator('.item.diff').boundingBox());
    await page.waitForTimeout(3200);
  },
});

await browser.close();
server.close();

fs.writeFileSync(
  path.join(WORK, 'marks.json'),
  JSON.stringify({ desktop: desk, phone }, null, 2),
  'utf8',
);
fs.writeFileSync(path.join(WORK, 'layout.json'), JSON.stringify({ desktop: desk.layout, phone: phone.layout }, null, 2), 'utf8');

console.log(`ok    десктоп: ${Object.entries(desk.marks).map(([k, v]) => `${k} ${v}`).join(', ')}`);
console.log(`ok    телефон: ${Object.entries(phone.marks).map(([k, v]) => `${k} ${v}`).join(', ')}`);
console.log(`ok    дифф на десктопе: ${JSON.stringify(desk.layout.diff)}`);
