// Запись ролика про терминал под админом: настоящий интерфейс панели под Playwright.
// В сессии служба держит старый конфиг, команда без прав отказывает, галочка
// «под админом» пропускает ту же команду без запроса UAC. Данные выдуманные:
// WebSocket подменён заглушкой, как в скриншотах README.
//
// Кадры снимаются screencast'ом DevTools: в отличие от recordVideo он пишет
// в разрешении устройства (432×768 при 2.5 = 1080×1920), а не растягивает
// маленький кадр на большой холст.
//
// Результат: shorts/out/.tmp/<ролик>/take.mp4, marks.json, кадры карточек
// в shorts/assets/<ролик>/.
//
// Запуск: node shorts/record-terminal.mjs 009

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const CARDS = path.join(ROOT, 'shorts/cards');
const SLUG = process.argv[2] || '009';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');

const VIEW = { width: 432, height: 768 };
const SCALE = 2.5; // 432×768 × 2.5 = 1080×1920, ровно вертикаль 9:16

// ---------------------------------------------------------------- данные

const now = Date.now();
let n = 0;
const feed = [];
const add = (list, role, kind, text, extra = {}) => {
  n += 1;
  const id = `m${n}`;
  list.push({ id, ts: now - (100 - n) * 5000, role, kind, text, ...extra });
  return id;
};

// Лента сессии: правка конфига не применилась, потому что служба читает его
// при старте. Перезапуск требует прав администратора — его и показываем.
add(feed, 'user', 'text', 'Правка в daemon.json не подхватилась: контейнеры бегут со старым конфигом.');
add(feed, 'assistant', 'thinking', 'Docker читает daemon.json только при старте — службу надо перезапустить.');
const read = add(feed, 'assistant', 'tool_use', 'infra/daemon.json', { tool: 'Read' });
add(
  feed,
  'tool',
  'tool_result',
  '{\n  "registry-mirrors": ["https://mirror.local"],\n  "default-address-pools": [{ "base": "10.20.0.0/16", "size": 24 }]\n}',
  { id: `${read}:r` },
);
add(
  feed,
  'assistant',
  'text',
  'Файл на месте, правка верная. Чтобы она применилась, службу надо перезапустить — из сессии прав не хватит.',
);
add(feed, 'user', 'text', 'Давай через терминал панели, там есть галочка администратора.');

// Список заполнен: у живого пользователя в нём десятки сессий, а три строки
// на весь экран выглядят как обрезанный макет.
const sessions = [
  {
    key: 'claude:demo-1',
    tool: 'claude',
    title: 'Docker: правка daemon.json',
    cwd: '~/projects/infra',
    status: 'idle',
    live: true,
    updated_at: now - 40 * 1000,
    model: 'opus',
  },
  {
    key: 'claude:demo-2',
    tool: 'claude',
    title: 'Слой кэша для образов',
    cwd: '~/projects/infra',
    status: 'idle',
    live: false,
    updated_at: now - 9 * 60 * 1000,
    model: 'sonnet',
  },
  {
    key: 'opencode:demo-3',
    tool: 'opencode',
    title: 'Скрипт запуска контейнеров',
    cwd: '~/projects/demo',
    status: 'busy',
    live: true,
    updated_at: now - 3 * 60 * 1000,
    model: 'opencode-go/deepseek-v4.1-flash',
  },
  {
    key: 'claude:demo-4',
    tool: 'claude',
    title: 'Логи выкатки: фильтр',
    cwd: '~/projects/logs',
    status: 'idle',
    live: false,
    updated_at: now - 42 * 60 * 1000,
    model: 'sonnet',
  },
  {
    key: 'codex:demo-5',
    tool: 'codex',
    title: 'Разбор падений CI',
    cwd: '~/projects/api',
    status: 'idle',
    live: false,
    updated_at: now - 2 * 60 * 60 * 1000,
  },
  {
    key: 'opencode:demo-6',
    tool: 'opencode',
    title: 'Порты в compose',
    cwd: '~/projects/demo',
    status: 'idle',
    live: false,
    updated_at: now - 5 * 60 * 60 * 1000,
    model: 'opencode-go/deepseek-v4.1-flash',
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

// Панель терминала: открытость и галочка администратора живут у агента
// (`terminal.json`), поэтому заглушка держит их и присылает назад в списке.
const terminal = { sizes: [], sessions: [], admin: false };

const agents = [{ name: 'home-pc', online: true, os: 'windows', version: '7.0', terminal, sessions }];

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const feed = ${JSON.stringify(feed)};
  const terminal = ${JSON.stringify(terminal)};
  const STOP = 'net stop com.docker.service';
  const START = 'net start com.docker.service';
  class FakeSocket {
    static OPEN = 1;
    constructor() {
      this.readyState = 0;
      setTimeout(() => {
        this.readyState = 1;
        if (this.onopen) this.onopen();
        this.emitAgents();
      }, 0);
    }
    emitAgents() {
      this.emit({ t: 'agents', agents });
    }
    send(text) {
      const msg = JSON.parse(text);
      if (msg.t === 'watch') {
        setTimeout(() => this.emit({
          t: 'history', agent: msg.agent, session: msg.session, reset: true, items: feed,
        }), 0);
      } else if (msg.t === 'scroll') {
        setTimeout(() => this.emit({ t: 'scroll', id: msg.id, agent: msg.agent, session: msg.session, pos: null }), 0);
      } else if (msg.t === 'terminal_state_set') {
        terminal.sessions = terminal.sessions.filter((key) => key !== msg.session);
        if (msg.open) terminal.sessions.push(msg.session);
        terminal.admin = Boolean(msg.admin);
        if (msg.session) {
          terminal.sizes = terminal.sizes.filter((size) => size.session !== msg.session);
          if (msg.height > 0) terminal.sizes.push({ session: msg.session, height: msg.height });
        }
        this.emitAgents();
      } else if (msg.t === 'terminal_run') {
        // Вывод идёт порциями, как от настоящего агента: сначала текст,
        // потом код возврата. Без прав — System error 5, с правами — успех.
        const out = (data, done, code) => this.emit({
          t: 'terminal', id: msg.id, data, done, code: code || 0, error: null,
        });
        if (msg.command.trim() === 'docker compose ps') {
          setTimeout(() => out('NAME      IMAGE              STATUS\\n', false), 240);
          setTimeout(() => out('api-1     infra/api:2.4      Up 3 hours\\n', false), 420);
          setTimeout(() => out('redis-1   redis:7            Up 3 hours\\n', false), 620);
          setTimeout(() => out('', true, 0), 860);
        } else if (!msg.admin) {
          setTimeout(() => out('System error 5 has occurred.\\n\\n', false), 260);
          setTimeout(() => out('Access is denied.\\n', false), 620);
          setTimeout(() => out('', true, 2), 900);
        } else {
          const ok = msg.command.trim() === START
            ? 'The Docker Desktop Service service was started successfully.\\n'
            : 'The Docker Desktop Service service was stopped successfully.\\n';
          setTimeout(() => out(ok, false), 420);
          setTimeout(() => out('', true, 0), 760);
        }
      } else if (msg.t === 'terminal_stop') {
        this.emit({ t: 'terminal', id: msg.id, data: '\\n[остановлено]\\n', done: true, code: 130, error: null });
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

// Команда набирается по буквам: в кадре видно, что её печатают, а не вставляют.
async function typeCommand(command, delay = 35) {
  await tap('#term-input', 200);
  await page.locator('#term-input').pressSequentially(command, { delay });
  await page.waitForTimeout(220);
  await page.keyboard.press('Enter');
}

const lastStatus = () =>
  page.evaluate(() => {
    const list = [...document.querySelectorAll('.term-status')];
    return list.length ? list.at(-1).textContent : '';
  });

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
  await page.waitForTimeout(700);

  await tap('#sessions .session');
  mark('open');
  await page.waitForFunction((count) => document.querySelectorAll('#feed .item').length >= count, feed.length);
  await page.waitForTimeout(1000);

  // Панель терминала открывается кнопкой в шапке сессии.
  await tap('#term-btn');
  mark('term');
  await page.waitForFunction(() => !document.getElementById('term-view').hidden);
  await page.waitForTimeout(400);

  // Сначала обычная команда: терминал рабочий, и лог не стоит пустым.
  await typeCommand('docker compose ps', 28);
  await page.waitForFunction(() => [...document.querySelectorAll('.term-status')].at(-1)?.textContent === 'готово');
  mark('ps');
  await page.waitForTimeout(700);

  // Та же команда без прав: служба не останавливается, в статусе код 2.
  await typeCommand('net stop com.docker.service');
  await page.waitForFunction(() => [...document.querySelectorAll('.term-status')].at(-1)?.classList.contains('err'));
  mark('fail');
  await page.waitForTimeout(1000);

  // Галочка «под админом»: у агента одна служебная задача, UAC больше не спрашивает.
  await tap('#term-admin-label', 300);
  await page.waitForFunction(() => document.getElementById('term-admin').checked);
  mark('admin');
  await page.waitForTimeout(800);

  // Та же команда с галочкой проходит; следующая — тоже без запроса.
  await typeCommand('net stop com.docker.service');
  await page.waitForFunction(() => [...document.querySelectorAll('.term-status')].at(-1)?.textContent === 'готово');
  mark('run');
  await page.waitForTimeout(260);
  await typeCommand('net start com.docker.service');
  await page.waitForFunction(() => {
    const list = [...document.querySelectorAll('.term-status')];
    return list.length >= 3 && list.at(-1).textContent === 'готово';
  });
  mark('done');
  await page.waitForTimeout(1300);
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
