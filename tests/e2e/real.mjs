// Сквозная проверка на живом стенде: настоящий сервер, настоящий агент и
// настоящий браузер. Сессия Claude Code — синтетический транскрипт во временном
// каталоге, поэтому ничего из машины не читается и не меняется.
//
// Проверяется путь, которого не видят тесты со заглушками: вход по паролю,
// обнаружение сессии агентом, лента из транскрипта, избранное, переименование и
// панели файлов и Git (браузер -> сервер -> агент -> каталог сессии -> обратно).
//
// Запуск: node tests/e2e/real.mjs
// Нужны cargo, Chrome (или Edge; путь можно задать в CHROME_PATH) и свободный
// порт. Без них тест пропускается с кодом 0.

import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const BIN = path.join(ROOT, 'target/debug');
const EXE = process.platform === 'win32' ? '.exe' : '';

const USER = 'e2e';
const PASS = 'e2e-pass-1234';
const TOKEN = 'e2e-token-1234';
const SESSION_ID = '11111111-2222-3333-4444-555555555555';
const USER_TEXT = 'привет из e2e';
const REPLY_TEXT = 'ответ из e2e';
const THINK_TEXT = 'секретная мысль e2e';
// Подагент: вызов `Agent` в основном транскрипте и его собственный транскрипт
// рядом, в `<sessionId>/subagents` — так их хранит Claude Code.
const SUB_ID = 'aabbccdd11223344';
const SUB_ASK = 'найди причину';
const SUB_REPLY = 'причина в кэше';
const SUB_TOOL_ID = 'toolu_sub1';
// Черновик: набранный в поле текст хранится у агента, поэтому его видит второе
// устройство — как в мессенджере.
const DRAFT_TEXT = 'черновик с компьютера';
const DRAFT_PHONE = 'продолжение с телефона';
// Коммит в каталоге сессии: нижняя панель Git показывает настоящую историю
// этого репозитория.
const GIT_SUBJECT = 'Первый коммит e2e';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function findChrome() {
  return [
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
  ]
    .filter(Boolean)
    .find((p) => fs.existsSync(p));
}

const chromePath = findChrome();
if (!chromePath) {
  console.log('Chrome не найден: e2e пропущен (задайте путь в CHROME_PATH).');
  process.exit(0);
}

// ---------------------------------------------------------------- сборка

function build() {
  return new Promise((resolve, reject) => {
    const child = spawn('cargo', ['build', '-q', '-p', 'aipanel-server', '-p', 'aipanel-agent'], {
      cwd: ROOT,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let out = '';
    child.stdout.on('data', (d) => (out += d));
    child.stderr.on('data', (d) => (out += d));
    child.on('error', reject);
    child.on('close', (code) => (code === 0 ? resolve() : reject(new Error(out))));
  });
}

try {
  await build();
} catch (e) {
  console.log(`Не удалось собрать агент и сервер: e2e пропущен.\n${e.message}`);
  process.exit(0);
}

// ---------------------------------------------------------------- данные

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'aipanel-e2e-'));
const claudeHome = path.join(tmp, 'claude');
const stateHome = path.join(tmp, 'state');
// Проект сессии — во временном каталоге: панель файлов читает его по-настоящему,
// и ни один настоящий проект на машине от этого не затрагивается.
const CWD = path.join(tmp, 'demo');
const project = path.join(claudeHome, 'projects', 'demo');
fs.mkdirSync(project, { recursive: true });
fs.mkdirSync(stateHome, { recursive: true });
fs.mkdirSync(CWD, { recursive: true });
fs.writeFileSync(path.join(CWD, 'e2e-note.txt'), 'файл из e2e\nвторая строка\n');
// Вложенный файл: подробности коммита показывают файлы деревом.
fs.mkdirSync(path.join(CWD, 'src'), { recursive: true });
fs.writeFileSync(path.join(CWD, 'src', 'inner.txt'), 'внутри\n');
// Объявление и вызов в одном файле: клик по имени должен привести к объявлению.
fs.writeFileSync(
  path.join(CWD, 'src', 'defs.rs'),
  'fn target() -> i32 { 7 }\nfn caller() -> i32 { target() + 1 }\n',
);
// Минифицированный JSON: панель файлов и дифф коммита показывают его
// развёрнутым — агент делает это до отправки, браузер только подсвечивает.
const JSON_NAME = 'data.json';
const JSON_TEXT = JSON.stringify({
  name: 'e2e',
  version: '20.44',
  tags: ['panel', 'files', 'json', 'diff'],
  sessions: [
    { id: 'claude:1f4c2a9e', tool: 'claude', live: true },
    { id: 'opencode:ses_dd8e2279', tool: 'opencode', live: false },
  ],
});
fs.writeFileSync(path.join(CWD, JSON_NAME), JSON_TEXT);

// Каталог сессии — настоящий git-репозиторий с одним коммитом: панель Git
// спрашивает историю у агента, и в ней должен быть этот коммит. Без git
// проверки панели пропускаются, остальной тест продолжает работать.
let hasGit = false;
try {
  const git = (args) =>
    execFileSync('git', args, {
      cwd: CWD,
      stdio: 'ignore',
      env: { ...process.env, GIT_CONFIG_NOSYSTEM: '1' },
    });
  git(['init', '-q', '-b', 'master']);
  git(['config', 'commit.gpgsign', 'false']);
  git(['-c', 'user.name=E2E', '-c', 'user.email=e2e@example.ru', 'add', '-A']);
  git(['-c', 'user.name=E2E', '-c', 'user.email=e2e@example.ru', 'commit', '-q', '-m', GIT_SUBJECT, '-m', 'Тело: проверка поиска по описанию коммита.']);
  // Вторая ветка с файлом, которого нет в рабочей копии: панель файлов
  // показывает дерево ветки, а файл из неё открывает её версией.
  git(['checkout', '-q', '-b', 'other']);
  fs.writeFileSync(path.join(CWD, 'branch-note.txt'), 'файл из ветки e2e\n');
  git(['-c', 'user.name=E2E', '-c', 'user.email=e2e@example.ru', 'add', '-A']);
  git(['-c', 'user.name=E2E', '-c', 'user.email=e2e@example.ru', 'commit', '-q', '-m', 'Ветка e2e']);
  git(['checkout', '-q', 'master']);
  hasGit = true;
} catch {}

// Транскрипт в том же виде, в каком его пишет Claude Code: у каждой строки свой
// uuid (по нему панель различает элементы), каталог для заголовка и токены хода.
const transcript = path.join(project, `${SESSION_ID}.jsonl`);
fs.writeFileSync(
  transcript,
  [
    JSON.stringify({
      type: 'user',
      uuid: 'u1',
      timestamp: '2026-11-17T09:00:00.000Z',
      cwd: CWD,
      message: { role: 'user', content: USER_TEXT },
    }),
    JSON.stringify({
      type: 'assistant',
      uuid: 'a0',
      timestamp: '2026-11-17T09:00:02.000Z',
      cwd: CWD,
      message: {
        id: 'msg_0',
        role: 'assistant',
        content: [
          {
            type: 'tool_use',
            id: SUB_TOOL_ID,
            name: 'Agent',
            input: { description: SUB_ASK, subagent_type: 'explore', prompt: 'найди причину' },
          },
        ],
      },
    }),
    JSON.stringify({
      type: 'user',
      uuid: 'u2',
      timestamp: '2026-11-17T09:00:04.000Z',
      cwd: CWD,
      message: {
        role: 'user',
        content: [{ type: 'tool_result', tool_use_id: SUB_TOOL_ID, content: [{ type: 'text', text: 'подагент закончил' }] }],
      },
    }),
    JSON.stringify({
      type: 'assistant',
      uuid: 'a1',
      timestamp: '2026-11-17T09:00:05.000Z',
      cwd: CWD,
      message: {
        id: 'msg_1',
        role: 'assistant',
        content: [
          { type: 'thinking', thinking: THINK_TEXT },
          { type: 'text', text: REPLY_TEXT },
        ],
        usage: { input_tokens: 12, cache_creation_input_tokens: 0, cache_read_input_tokens: 0, output_tokens: 34 },
      },
    }),
  ].join('\n') + '\n',
  'utf8',
);

// Транскрипт подагента и его метаданные: описание, тип агента и id вызова — всё,
// что панели нужно для карточки в ленте и для ленты самого подагента.
const subDir = path.join(project, SESSION_ID, 'subagents');
fs.mkdirSync(subDir, { recursive: true });
fs.writeFileSync(
  path.join(subDir, `agent-${SUB_ID}.meta.json`),
  JSON.stringify({
    agentType: 'explore',
    isBuiltIn: true,
    description: SUB_ASK,
    toolUseId: SUB_TOOL_ID,
    spawnDepth: 1,
    finished: true,
  }),
  'utf8',
);
fs.writeFileSync(
  path.join(subDir, `agent-${SUB_ID}.jsonl`),
  [
    JSON.stringify({
      type: 'user',
      isSidechain: true,
      agentId: SUB_ID,
      uuid: 'su1',
      timestamp: '2026-11-17T09:00:02.000Z',
      cwd: CWD,
      message: { role: 'user', content: SUB_ASK },
    }),
    JSON.stringify({
      type: 'assistant',
      isSidechain: true,
      agentId: SUB_ID,
      uuid: 'sa1',
      timestamp: '2026-11-17T09:00:03.000Z',
      cwd: CWD,
      message: {
        id: 'msg_sub',
        role: 'assistant',
        content: [{ type: 'text', text: SUB_REPLY }],
        usage: { input_tokens: 1200, cache_creation_input_tokens: 0, cache_read_input_tokens: 300, output_tokens: 40 },
      },
    }),
  ].join('\n') + '\n',
  'utf8',
);

// ---------------------------------------------------------------- процессы

const children = [];
function start(name, file, args, env) {
  const child = spawn(file, args, { env: { ...process.env, ...env }, stdio: ['ignore', 'pipe', 'pipe'] });
  child.log = '';
  child.stdout.on('data', (d) => (child.log += d));
  child.stderr.on('data', (d) => (child.log += d));
  children.push({ name, child });
  return child;
}

function stopAll() {
  for (const { child } of children) {
    try {
      child.kill();
    } catch {}
  }
}

function logs() {
  return children.map(({ name, child }) => `[${name}]\n${child.log}`.trim()).join('\n\n');
}

const freePort = () =>
  new Promise((resolve, reject) => {
    const probe = net.createServer();
    probe.on('error', reject);
    probe.listen(0, '127.0.0.1', () => {
      const { port } = probe.address();
      probe.close(() => resolve(port));
    });
  });

const failures = [];
// Экспорт в PDF собирает pdflatex на машине агента: без него проверку не делаем.
let hasLatex = false;
try {
  execFileSync('pdflatex', ['--version'], { stdio: 'ignore' });
  hasLatex = true;
} catch {}
function check(name, ok, details) {
  console.log(`${ok ? 'ok  ' : 'FAIL'}  ${name}${ok || details === undefined ? '' : ` — ${JSON.stringify(details)}`}`);
  if (!ok) failures.push(name);
}

let browser = null;

try {
  // ---------------------------------------------------------------- сервер
  const port = await freePort();
  const base = `http://127.0.0.1:${port}`;
  const server = start(
    'сервер',
    path.join(BIN, `aipanel-server${EXE}`),
    [],
    { PANEL_USERS: JSON.stringify({ [USER]: { password: PASS, token: TOKEN } }), BIND: `127.0.0.1:${port}` },
  );

  let up = false;
  for (let i = 0; i < 200 && !up; i++) {
    if (server.exitCode !== null) break;
    try {
      up = (await fetch(`${base}/healthz`)).ok;
    } catch {}
    if (!up) await sleep(100);
  }
  if (!up) throw new Error('сервер не поднялся:\n' + logs());
  console.log(`стенд на ${port}`);

  // Части панели отдаются таблицей SCRIPTS из assets.rs, а не отдельным маршрутом.
  const assets = await Promise.all(
    ['/app.core.js', '/app.main.js', '/style.css'].map((p) => fetch(`${base}${p}`).then((r) => r.text().then((t) => [p, r.status, t.length]))),
  );
  check('сервер отдаёт части панели', assets.every(([, status, size]) => status === 200 && size > 0), assets);

  // ---------------------------------------------------------------- агент
  const cfg = path.join(tmp, 'agent.toml');
  // Программа Claude Code на машине проверки может не стоять (в CI её нет):
  // агенту для сессий хватит существующего файла, он его не запускает.
  const claudeBin = path.join(tmp, 'claude-bin');
  fs.writeFileSync(claudeBin, '', 'utf8');
  fs.writeFileSync(
    cfg,
    `server = "ws://127.0.0.1:${port}/agent"
token = "${TOKEN}"
name = "e2e"

[claude]
enabled = true
bin = "${claudeBin.replace(/\\/g, '/')}"
home = "${claudeHome.replace(/\\/g, '/')}"
recent_days = 7
max_recent = 30
resume_args = []
trust_dirs = false

[opencode]
enabled = false

[codex]
enabled = false

[dsh]
enabled = false
`,
    'utf8',
  );
  start('агент', path.join(BIN, `aipanel-agent${EXE}`), ['--config', cfg, '--home', stateHome], {
    // Память панели (закрепы, черновики, место чтения) по умолчанию общая на
    // машину (`~/.aipanel`); проверка уводит её в свой каталог, чтобы не трогать
    // настоящие данные.
    AIPANEL_STATE: stateHome,
  });

  // ---------------------------------------------------------------- браузер
  const profile = path.join(tmp, 'chrome');
  browser = spawn(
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

  let devPort = 0;
  for (let i = 0; i < 100 && !devPort; i++) {
    const file = path.join(profile, 'DevToolsActivePort');
    if (fs.existsSync(file)) devPort = Number(fs.readFileSync(file, 'utf8').split('\n')[0]);
    if (!devPort) await sleep(100);
  }
  let page = null;
  for (let i = 0; i < 50 && !page; i++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${devPort}/json/list`)).json();
      page = list.find((p) => p.type === 'page');
    } catch {}
    if (!page) await sleep(100);
  }
  if (!page) throw new Error('браузер не открыл вкладку');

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
  const send = (method, params = {}, sessionId) =>
    new Promise((resolve, reject) => {
      const id = ++seq;
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify(sessionId ? { id, method, params, sessionId } : { id, method, params }));
    });
  const evaluateIn = async (sessionId, expression) => {
    const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId);
    if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
    return r.result.value;
  };
  const evaluate = async (expression) => evaluateIn(undefined, expression);
  // Клик по слову в тексте файла: координаты берутся из диапазона вокруг него.
  const clickWord = async (word, occurrence = 0) =>
    evaluate(`(() => {
      const body = document.getElementById('file-body');
      const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
      let node;
      let seen = 0;
      while ((node = walker.nextNode())) {
        const at = node.data.indexOf(${JSON.stringify(word)});
        if (at < 0) continue;
        if (seen++ < ${occurrence}) continue;
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + ${JSON.stringify(word)}.length);
        const rect = range.getBoundingClientRect();
        node.parentElement.dispatchEvent(new MouseEvent('click', {
          bubbles: true,
          ctrlKey: true,
          clientX: rect.left + 2,
          clientY: rect.top + rect.height / 2,
        }));
        return true;
      }
      return false;
    })()`);
  const waitFor = async (expression, ms = 10000, sessionId) => {
    const until = Date.now() + ms;
    while (Date.now() < until) {
      try {
        if (await evaluateIn(sessionId, expression)) return true;
      } catch {}
      await sleep(50);
    }
    return false;
  };

  // ---------------------------------------------------------------- проверки
  await send('Page.enable');
  await send('Runtime.enable');
  await send('Page.navigate', { url: `${base}/` });

  check('страница отдаётся сервером', await waitFor(`!!document.querySelector('#login') && !document.querySelector('#login').hidden`));
  await evaluate(`(() => {
    document.querySelector('#password').value = ${JSON.stringify(PASS)};
    document.querySelector('#login').requestSubmit();
    return true;
  })()`);
  check('вход по паролю', await waitFor(`!document.querySelector('#app').hidden`, 15000));

  // Агент сканирует транскрипты раз в две секунды: ждём, пока сессия доедет.
  check(
    'сессия Claude Code из транскрипта видна в списке',
    await waitFor(
      `!!document.querySelector('.session-row') && document.querySelector('#sessions').innerText.includes('demo')`,
      30000,
    ),
    await evaluate(`document.querySelector('#sessions')?.innerText || ''`),
  );

  await evaluate(`(() => { document.querySelector('.session-row .session').click(); return true; })()`);
  check(
    'лента показывает оба сообщения транскрипта',
    await waitFor(
      `(() => {
         const t = document.querySelector('#feed')?.innerText || '';
         return t.includes(${JSON.stringify(USER_TEXT)}) && t.includes(${JSON.stringify(REPLY_TEXT)});
       })()`,
      15000,
    ),
    await evaluate(`document.querySelector('#feed')?.innerText || ''`),
  );

  // Токены сессии за всё время агент складывает по всему транскрипту: у
  // единственного ответа с usage — 12 на входе и 34 на выходе. Ответ подагента
  // не считается: у него свой счёт. Строка стоит под идентификатором в панели
  // под стрелкой.
  check(
    'под идентификатором сессии — токены за всё время',
    await waitFor(
      `(() => {
         const t = document.getElementById('sm-total');
         return t && !t.hidden && t.textContent === '↑ 12 вход ↓ 34 выход 46 токенов всего';
       })()`,
      10000,
    ),
    await evaluate(`(() => ({ hidden: document.getElementById('sm-total')?.hidden, text: document.getElementById('sm-total')?.textContent }))()`),
  );

  // Поле ввода не должно показывать полосу прокрутки сразу после открытия
  // сессии: раньше оно измерялось ещё скрытым и получало высоту 2px, и у
  // правого края появлялась полоса до первого нажатия клавиши.
  check(
    'поле ввода открылось без полосы прокрутки',
    await waitFor(
      `(() => {
         const area = document.querySelector('#text');
         // offsetWidth минус clientWidth — рамки поля; шире — значит, полоса.
         return area.offsetWidth - area.clientWidth <= 2 && area.style.height !== '2px';
       })()`,
      5000,
    ),
    await evaluate(`(() => {
      const area = document.querySelector('#text');
      return { border: area.offsetWidth - area.clientWidth, height: area.style.height };
    })()`),
  );

  // Подагент: вызов `Agent` — карточка в ленте на своём месте, его итог — под
  // ней, а лента подагента открывается панелью поверх ленты сессии.
  check(
    'подагент: вызов виден карточкой, его итог — под ней',
    await waitFor(
      `(() => {
         const feed = document.querySelector('#feed')?.innerText || '';
         const card = document.querySelector('#feed .item.subagent .sub-card');
         return feed.includes(${JSON.stringify(SUB_ASK)})
           && feed.includes('Итог подагента')
           && card && card.dataset.sub === ${JSON.stringify(SUB_ID)};
       })()`,
      15000,
    ),
    await evaluate(`(() => ({ feed: document.querySelector('#feed')?.innerText || '', cards: document.querySelectorAll('#feed .sub-card').length }))()`),
  );

  await evaluate(`(() => { document.querySelector('#feed .sub-card').click(); return true; })()`);
  check(
    'подагент: карточка открывает его ленту панелью',
    await waitFor(
      `(() => {
         const panel = document.querySelector('#sub-view');
         const t = document.querySelector('#sub-feed')?.innerText || '';
         return panel && !panel.hidden && t.includes(${JSON.stringify(SUB_REPLY)});
       })()`,
      15000,
    ),
    await evaluate(`(() => ({ hidden: document.querySelector('#sub-view')?.hidden, sub: document.querySelector('#sub-feed')?.innerText || '' }))()`),
  );

  // Панель показывает токены и полное время подагента: он завершён, поэтому
  // время считается от начала до его `idle`.
  check(
    'подагент: в шапке панели его токены и время',
    await waitFor(
      `(() => {
         const m = document.querySelector('#sub-view-meta');
         return m && m.innerText.includes('↑ 1.5k') && m.innerText.includes('↓ 40')
           && m.innerText.includes('1с');
       })()`,
      5000,
    ),
    await evaluate(`document.querySelector('#sub-view-meta')?.innerText || ''`),
  );

  check(
    'подагент: поле ввода остаётся и на панели, и пишет в основную сессию',
    await evaluate(`(() => {
      const box = document.querySelector('#composer');
      return !!box && box.hidden === false && !document.querySelector('#text').disabled;
    })()`),
  );

  check(
    'подагент: лента сессии осталась за панелью',
    await evaluate(`(() => {
      const t = document.querySelector('#feed')?.innerText || '';
      return t.includes(${JSON.stringify(USER_TEXT)}) && !t.includes(${JSON.stringify(SUB_REPLY)});
    })()`),
  );

  await evaluate(`(() => { document.querySelector('#sub-view-back').click(); return true; })()`);
  check(
    'подагент: закрытая панель убирается, лента сессии на месте',
    await waitFor(
      `(() => {
         const panel = document.querySelector('#sub-view');
         const t = document.querySelector('#feed')?.innerText || '';
         return panel && panel.hidden && t.includes(${JSON.stringify(USER_TEXT)});
       })()`,
      5000,
    ),
    await evaluate(`(() => ({ hidden: document.querySelector('#sub-view')?.hidden, feed: document.querySelector('#feed')?.innerText || '' }))()`),
  );

  check(
    'подагент: поле ввода вернулось после закрытия панели',
    await waitFor(`document.querySelector('#composer').hidden === false`, 5000),
  );

  // Ссылка в адресе ведёт в панель подагента, и F5 на ней открывает панель
  // заново: лента подагента приходит, а не остаётся на «Загрузка…». Подписка на
  // ленту подагента уходит агенту только после подписки на сессию, поэтому
  // порядок этих двух сообщений и проверяется.
  await evaluate(`(() => { document.querySelector('#feed .sub-card').click(); return true; })()`);
  check(
    'подагент: панель открылась до перезагрузки',
    await waitFor(`(document.querySelector('#sub-feed')?.innerText || '').includes(${JSON.stringify(SUB_REPLY)})`, 10000),
    await evaluate(`document.querySelector('#sub-feed')?.innerText || ''`),
  );
  await send('Page.reload', { ignoreCache: true });
  check(
    'подагент: F5 на ссылке открывает панель подагента с лентой',
    await waitFor(
      `(() => {
         const panel = document.querySelector('#sub-view');
         const t = document.querySelector('#sub-feed')?.innerText || '';
         return panel && !panel.hidden && t.includes(${JSON.stringify(SUB_REPLY)})
           && location.hash.includes('sub=${SUB_ID}');
       })()`,
      30000,
    ),
    await evaluate(`(() => ({
      hash: location.hash,
      panel: document.querySelector('#sub-view')?.hidden,
      sub: document.querySelector('#sub-feed')?.innerText || '',
    }))()`),
  );
  await evaluate(`(() => { document.querySelector('#sub-view-back').click(); return true; })()`);
  check(
    'подагент: после F5 панель закрывается, лента сессии на месте',
    await waitFor(
      `(() => {
         const panel = document.querySelector('#sub-view');
         return panel && panel.hidden && document.querySelector('#composer').hidden === false;
       })()`,
      10000,
    ),
  );

  // Избранное: звезда в браузере -> агент пишет favorites.json в своём каталоге.
  await evaluate(`(() => { const star = document.querySelector('.fav'); if (star) star.click(); return true; })()`);
  check('звезда избранного нажалась', await waitFor(`!!document.querySelector('.fav[aria-pressed="true"]')`, 10000));
  const favorites = path.join(stateHome, 'favorites.json');
  let favoritesText = '';
  for (let i = 0; i < 100 && !favoritesText; i++) {
    if (fs.existsSync(favorites)) favoritesText = fs.readFileSync(favorites, 'utf8');
    if (!favoritesText) await sleep(100);
  }
  check(
    'агент записал избранное в свой каталог',
    favoritesText.includes(SESSION_ID) && favoritesText.includes(USER_TEXT),
    favoritesText.slice(0, 200),
  );

  // Экспорт в PDF: браузер просит у агента PDF сообщения, агент собирает
  // LaTeX через pdflatex и возвращает готовый файл, панель скачивает его.
  if (hasLatex) {
    const exported = await evaluate(`(async () => {
      const btn = document.querySelector('#feed .item.text .foot .export-pdf');
      if (!btn) return { missing: true };
      let clicked = null;
      let blobType = '';
      let blobSize = 0;
      const realClick = HTMLAnchorElement.prototype.click;
      const realCreate = URL.createObjectURL;
      const realRevoke = URL.revokeObjectURL;
      URL.createObjectURL = (blob) => { blobType = blob.type; blobSize = blob.size; return 'blob:e2e'; };
      URL.revokeObjectURL = () => {};
      HTMLAnchorElement.prototype.click = function () { clicked = { href: this.href, download: this.download }; };
      btn.click();
      const start = Date.now();
      while (!clicked && !document.getElementById('hint').classList.contains('error') && Date.now() - start < 40000) {
        await new Promise((r) => setTimeout(r, 100));
      }
      const result = {
        clicked,
        blobType,
        blobSize,
        hint: document.getElementById('hint').textContent,
        disabled: btn.disabled,
      };
      HTMLAnchorElement.prototype.click = realClick;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
      return result;
    })()`);
    check(
      'экспорт в PDF: агент собрал LaTeX и отдал файл',
      exported.clicked && exported.clicked.href === 'blob:e2e' &&
        exported.clicked.download.endsWith('.pdf') && exported.blobType === 'application/pdf' &&
        exported.blobSize > 1000 && !exported.disabled,
      exported,
    );
  }

  // Состояние списка: свёрнутый проект и закреплённая сессия живут у агента
  // (list.json), а не в браузере — поэтому одинаковы на всех устройствах.
  const listFile = path.join(stateHome, 'list.json');
  const readList = async () => {
    for (let i = 0; i < 100; i++) {
      if (fs.existsSync(listFile)) {
        const text = fs.readFileSync(listFile, 'utf8');
        if (text.includes('closed') || text.includes('pins')) return text;
      }
      await sleep(100);
    }
    return '';
  };
  await evaluate(`(() => { const p = document.querySelector('#sessions .project'); if (p) p.click(); return true; })()`);
  const collapsedText = await readList();
  check(
    'агент записал свёрнутый проект в свой каталог',
    collapsedText.includes('dir:') || collapsedText.includes('repo:'),
    collapsedText.slice(0, 200),
  );
  // Раскрываем обратно и закрепляем сессию: в файле должен появиться её ключ.
  await evaluate(`(() => { const p = document.querySelector('#sessions .project'); if (p) p.click(); return true; })()`);
  await waitFor(`!!document.querySelector('#sessions .session-pin')`, 5000);
  await evaluate(`(() => { const b = document.querySelector('#sessions .session-pin'); if (b) b.click(); return true; })()`);
  let pinnedText = '';
  for (let i = 0; i < 100 && !pinnedText.includes('claude:'); i++) {
    pinnedText = fs.existsSync(listFile) ? fs.readFileSync(listFile, 'utf8') : '';
    if (!pinnedText.includes('claude:')) await sleep(100);
  }
  check(
    'агент записал закреплённую сессию в свой каталог',
    pinnedText.includes('claude:') && pinnedText.includes(SESSION_ID),
    pinnedText.slice(0, 200),
  );

  // Ширина списка сессий: её тянут за правый край, и агент запоминает её в том
  // же list.json — список стоит так же после перезагрузки и на другом устройстве.
  const widthDrag = await evaluate(`(() => {
    const s = document.getElementById('sidebar-resize');
    const sidebar = document.getElementById('sidebar');
    const r = s.getBoundingClientRect();
    const before = Math.round(sidebar.getBoundingClientRect().width);
    s.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, clientX: r.left + 3 }));
    document.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: r.left + 83 }));
    document.dispatchEvent(new PointerEvent('pointerup', { bubbles: true }));
    return { before, after: Math.round(sidebar.getBoundingClientRect().width) };
  })()`);
  check('список сессий расширяется за правый край', widthDrag.after - widthDrag.before >= 60, widthDrag);
  let widthText = '';
  for (let i = 0; i < 100 && !widthText.includes(`"width": ${widthDrag.after}`); i++) {
    widthText = fs.existsSync(listFile) ? fs.readFileSync(listFile, 'utf8') : '';
    if (!widthText.includes(`"width": ${widthDrag.after}`)) await sleep(100);
  }
  check(
    'агент записал ширину списка в свой каталог',
    widthText.includes(`"width": ${widthDrag.after}`),
    widthText.slice(0, 200),
  );
  await send('Page.reload', { ignoreCache: true });
  check(
    'ширина списка вернулась после перезагрузки',
    await waitFor(
      `Math.round(document.getElementById('sidebar').getBoundingClientRect().width) === ${widthDrag.after}`,
      15000,
    ),
    await evaluate(`Math.round(document.getElementById('sidebar').getBoundingClientRect().width)`),
  );

  // Файлы проекта: дерево читает агент на машине сессии, файл открывается
  // вкладкой с номерами строк, а закреп панели агент запоминает в files.json.
  await evaluate(`(() => { document.getElementById('files-btn').click(); return true; })()`);
  check(
    'файлы проекта: дерево пришло от агента',
    await waitFor(
      `document.querySelector('#files-tree')?.innerText.includes('e2e-note.txt')`,
      15000,
    ),
    await evaluate(`document.querySelector('#files-tree')?.innerText || ''`),
  );
  if (process.platform === 'win32') {
    check(
      'файлы проекта: системные значки пришли от оболочки Windows',
      await waitFor(
        `!!document.querySelector('#files-tree .tree-row img.tree-icon.system')`,
        15000,
      ),
      await evaluate(`document.querySelector('#files-tree')?.innerHTML.slice(0, 300) || ''`),
    );
    const iconsFile = path.join(stateHome, 'icons.json');
    let iconsText = '';
    for (let i = 0; i < 100; i++) {
      iconsText = fs.existsSync(iconsFile) ? fs.readFileSync(iconsFile, 'utf8') : '';
      if (iconsText.includes('ext:txt')) break;
      await sleep(100);
    }
    check(
      'файлы проекта: агент закешировал значки в свой каталог',
      iconsText.includes('ext:txt') && iconsText.includes('iVBORw0KGgo'),
      iconsText.slice(0, 200),
    );
  }
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#files-tree .tree-row')]
      .find((r) => r.dataset.path === 'e2e-note.txt');
    if (row) row.click();
    return true;
  })()`);
  check(
    'файлы проекта: файл открылся вкладкой с текстом',
    await waitFor(
      `(() => {
         const tab = document.querySelector('#file-tabs .file-tab.active');
         const text = document.querySelector('#file-body')?.innerText || '';
         return tab && tab.textContent.trim().startsWith('e2e-note.txt')
           && text.includes('файл из e2e') && text.includes('вторая строка');
       })()`,
      15000,
    ),
    await evaluate(`document.querySelector('#file-body')?.innerText || ''`),
  );
  // Минифицированный JSON: агент отдаёт его развёрнутым, и вкладка показывает
  // построчно, а не одной строкой с горизонтальной прокруткой.
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#files-tree .tree-row')]
      .find((r) => r.dataset.path === ${JSON.stringify(JSON_NAME)});
    if (row) row.click();
    return true;
  })()`);
  check(
    'файлы проекта: однострочный JSON открылся развёрнутым',
    await waitFor(
      `(() => {
         const text = document.getElementById('file-body')?.innerText || '';
         return document.querySelectorAll('#file-body .code-line').length > 5
           && text.includes('"name": "e2e"');
       })()`,
      15000,
    ),
    await evaluate(`(document.getElementById('file-body')?.innerText || '').slice(0, 300)`),
  );
  check(
    'файлы проекта: поле ввода осталось на вкладке файла',
    await evaluate(`document.getElementById('file-view')?.hidden === false
      && document.getElementById('composer')?.hidden === false`),
  );
  await evaluate(`(() => { document.getElementById('file-back').click(); return true; })()`);
  check(
    'файлы проекта: возврат к сессии вернул поле ввода',
    await waitFor(
      `document.getElementById('file-view')?.hidden === true
        && document.getElementById('composer')?.hidden === false`,
      5000,
    ),
  );
  // Вкладка файла осталась в полосе рядом с сессией — закрываем её, чтобы
  // дальше не мешала проверке диффа.
  await evaluate(`(() => {
    for (const x of document.querySelectorAll('#file-tabs .file-tab .file-tab-x')) x.click();
    return true;
  })()`);
  check(
    'файлы проекта: полоса вкладок прячется без файлов',
    await waitFor(`document.getElementById('file-head').hidden === true`, 5000),
  );

  // Клик по имени в файле ведёт к объявлению: настоящий агент разбирает файл
  // tree-sitter, находит `target` и панель подсвечивает его строку.
  await evaluate(`(() => { document.getElementById('files-btn').click(); return true; })()`);
  await waitFor(`!document.getElementById('files-view')?.hidden`, 5000);
  await evaluate(`(() => {
    const dir = [...document.querySelectorAll('#files-tree .tree-row')]
      .find((r) => r.dataset.path === 'src');
    if (dir) dir.click();
    return true;
  })()`);
  check(
    'файлы проекта: папка src раскрылась',
    await waitFor(
      `[...document.querySelectorAll('#files-tree .tree-row')].some((r) => r.dataset.path === 'src/defs.rs')`,
      5000,
    ),
  );
  await evaluate(`(() => {
    const row = [...document.querySelectorAll('#files-tree .tree-row')]
      .find((r) => r.dataset.path === 'src/defs.rs');
    if (row) row.click();
    return true;
  })()`);
  check(
    'файлы проекта: defs.rs открылся вкладкой',
    await waitFor(
      `(() => {
         const tab = document.querySelector('#file-tabs .file-tab.active');
         const text = document.getElementById('file-body')?.innerText || '';
         return tab && tab.textContent.trim() === 'defs.rs' && text.includes('target');
       })()`,
      10000,
    ),
  );
  // Второе вхождение `target` — вызов в `caller`, а не объявление.
  await clickWord('target', 1);
  check(
    'переход к определению: строка объявления подсвечена',
    await waitFor(
      `(() => {
         const lines = [...document.querySelectorAll('#file-body .code-line')];
         const flash = document.querySelector('#file-body .code-line.goto-flash');
         return !!flash && lines.indexOf(flash) === 0;
       })()`,
      15000,
    ),
    await evaluate(`document.getElementById('file-meta')?.textContent || ''`),
  );
  // Убираем вкладку, чтобы дальше не мешала остальным проверкам.
  await evaluate(`(() => {
    for (const x of document.querySelectorAll('#file-tabs .file-tab .file-tab-x')) x.click();
    return true;
  })()`);
  await waitFor(`document.getElementById('file-head').hidden === true`, 5000);

  await evaluate(`(() => { document.getElementById('files-btn').click(); return true; })()`);
  await waitFor(`!document.getElementById('files-view')?.hidden`, 5000);
  await evaluate(`(() => { document.getElementById('files-pin').click(); return true; })()`);
  check(
    'файлы проекта: кнопка закрепа нажалась',
    await waitFor(
      `document.getElementById('files-pin').getAttribute('aria-pressed') === 'true'`,
      5000,
    ),
  );
  const filesFile = path.join(stateHome, 'files.json');
  let filesText = '';
  for (let i = 0; i < 100; i++) {
    filesText = fs.existsSync(filesFile) ? fs.readFileSync(filesFile, 'utf8') : '';
    if (filesText.includes('"pinned": true')) break;
    await sleep(100);
  }
  check(
    'агент записал панель файлов в свой каталог',
    filesText.includes('"open": true') && filesText.includes('"pinned": true'),
    filesText.slice(0, 200),
  );
  await evaluate(`(() => { document.getElementById('files-close').click(); return true; })()`);

  // Ветка в шапке панели: список веток, дерево выбранной ветки и файл из неё.
  await evaluate(`(() => { document.getElementById('files-btn').click(); return true; })()`);
  await waitFor(`!document.getElementById('files-view')?.hidden`, 5000);
  check(
    'файлы проекта: в шапке текущая ветка',
    await waitFor(
      `document.getElementById('files-branch')?.textContent === 'master'`,
      10000,
    ),
    await evaluate(`document.getElementById('files-branch')?.textContent || ''`),
  );
  await evaluate(`(() => { document.getElementById('files-branch').click(); return true; })()`);
  check(
    'файлы проекта: список веток открылся',
    await waitFor(
      `[...document.querySelectorAll('#files-branch-menu .branch-item')]
        .some((b) => b.textContent.trim() === 'other')`,
      5000,
    ),
  );
  await evaluate(`(() => {
    [...document.querySelectorAll('#files-branch-menu .branch-item')]
      .find((b) => b.textContent.trim() === 'other').click();
    return true;
  })()`);
  check(
    'файлы проекта: дерево переключилось на ветку',
    await waitFor(
      `[...document.querySelectorAll('#files-tree .tree-row')]
        .some((r) => r.dataset.path === 'branch-note.txt')`,
      10000,
    ),
  );
  await evaluate(`(() => {
    [...document.querySelectorAll('#files-tree .tree-row')]
      .find((r) => r.dataset.path === 'branch-note.txt').click();
    return true;
  })()`);
  check(
    'файлы проекта: файл открылся версией ветки',
    await waitFor(
      `(() => {
         const tab = document.querySelector('#file-tabs .file-tab.active');
         const text = document.getElementById('file-body')?.innerText || '';
         return !!tab && tab.textContent.trim() === 'branch-note.txt · other'
           && text.includes('файл из ветки e2e');
       })()`,
      15000,
    ),
    await evaluate(`document.querySelector('#file-tabs .file-tab.active')?.textContent || ''`),
  );
  // Возврат к рабочей копии.
  await evaluate(`(() => {
    document.querySelector('#file-tabs .file-tab.active .file-tab-x')?.click();
    return true;
  })()`);
  await sleep(150);
  await evaluate(`(() => { document.getElementById('files-btn').click(); return true; })()`);
  await sleep(200);
  await evaluate(`(() => { document.getElementById('files-branch').click(); return true; })()`);
  await sleep(150);
  await evaluate(`(() => {
    [...document.querySelectorAll('#files-branch-menu .branch-item')]
      .find((b) => b.textContent.trim() === 'Рабочая копия').click();
    return true;
  })()`);
  check(
    'файлы проекта: возврат к рабочей копии',
    await waitFor(
      `document.getElementById('files-branch')?.textContent === 'master'
        && [...document.querySelectorAll('#files-tree .tree-row')]
          .some((r) => r.dataset.path === 'e2e-note.txt')`,
      10000,
    ),
  );
  await evaluate(`(() => { document.getElementById('files-close').click(); return true; })()`);

  // Нижняя панель Git: историю читает агент настоящим `git log` в каталоге
  // сессии, а открытость панели запоминает в git.json.
  if (hasGit) {
    await evaluate(`(() => { document.getElementById('git-btn').click(); return true; })()`);
    check(
      'Git: история пришла от агента',
      await waitFor(
        `(() => {
           const text = document.querySelector('#git-body')?.innerText || '';
           return text.includes(${JSON.stringify(GIT_SUBJECT)})
             && document.getElementById('git-branch')?.textContent === 'Все ветки'
             && !!document.querySelector('#git-body .git-graph svg')
             && !!document.querySelector('#git-body .git-dot');
         })()`,
        15000,
      ),
      await evaluate(`document.querySelector('#git-body')?.innerText || ''`),
    );
    const gitFile = path.join(stateHome, 'git.json');
    // Поиск по тексту — настоящим `git log` на агенте, а не по загруженной
    // порции: история сужается до одного коммита и возвращается обратно.
    await evaluate(`(() => {
      const input = document.getElementById('git-search');
      input.value = 'Первый коммит';
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
      return true;
    })()`);
    check(
      'Git: поиск по тексту сузил историю',
      await waitFor(
        `(() => {
           const rows = [...document.querySelectorAll('#git-body .git-commit')];
           return rows.length === 1
             && rows[0].innerText.includes(${JSON.stringify(GIT_SUBJECT)})
             && !!document.querySelector('#git-body .git-mark');
         })()`,
        10000,
      ),
      await evaluate(`document.querySelector('#git-body')?.innerText || ''`),
    );
    await evaluate(`(() => {
      const input = document.getElementById('git-search');
      input.value = 'по описанию';
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
      return true;
    })()`);
    check(
      'Git: поиск по телу показывает строку совпадения',
      await waitFor(
        `(() => {
           const rows = [...document.querySelectorAll('#git-body .git-commit')];
           const snippet = document.querySelector('#git-body .git-match');
           return rows.length === 1
             && rows[0].innerText.includes(${JSON.stringify(GIT_SUBJECT)})
             && !!snippet
             && snippet.textContent.includes('по описанию')
             && !!snippet.querySelector('.git-mark');
         })()`,
        10000,
      ),
      await evaluate(`document.querySelector('#git-body')?.innerText || ''`),
    );
    await evaluate(`(() => {
      const input = document.getElementById('git-search');
      input.value = '';
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
      return true;
    })()`);
    check(
      'Git: сброс поиска вернул историю',
      await waitFor(`document.querySelectorAll('#git-body .git-commit').length >= 2`, 10000),
    );
    // Подробности справа от истории: тот же коммит, но сообщение, автор и файлы
    // читает `git show` — это второй, отдельный запрос к агенту. Коммит ищем по
    // теме: у ветки `other` свой, более новый, и первым в истории может оказаться он.
    await evaluate(`(() => {
      const row = [...document.querySelectorAll('#git-body .git-commit')]
        .find((r) => r.innerText.includes(${JSON.stringify(GIT_SUBJECT)}));
      if (row) row.click();
      return true;
    })()`);
    check(
      'Git: справа подробности коммита — автор и файлы',
      await waitFor(
        `(() => {
           const box = document.getElementById('git-detail');
           if (!box || box.hidden) return false;
           return box.innerText.includes(${JSON.stringify(GIT_SUBJECT)})
             && box.innerText.includes('E2E')
             && box.innerText.includes('e2e-note.txt')
             && box.innerText.includes('inner.txt')
             && !!box.querySelector('.git-dir-name')
             && !box.querySelector('.git-signature')
             && !box.querySelector('.git-tags')
             && box.querySelector('.git-branch-name')?.textContent === 'master'
             && box.querySelector('.git-branches-label')?.textContent?.startsWith('Ветк')
             && box.querySelector('.git-file-name.tone-new')
             && box.querySelector('.git-file-path .git-type-icon')
             && box.querySelector('.git-file-status') === null;
         })()`,
        15000,
      ),
      await evaluate(`document.getElementById('git-detail')?.innerText || ''`),
    );
    // Файл в дереве выделяется строкой на всю ширину, как в IDEA.
    await evaluate(`(() => { document.querySelector('#git-detail .git-file')?.click(); return true; })()`);
    check(
      'Git: файл в дереве выделяется',
      await waitFor(`!!document.querySelector('#git-detail .git-file.selected')`, 5000),
    );
    // Клик по файлу открывает вкладку диффа с патчем этого файла; сессия —
    // первая вкладка полосы, хеш стоит в имени вкладки диффа.
    check(
      'Git: файл открылся вкладкой диффа',
      await waitFor(
        `(() => {
           const body = document.getElementById('file-body');
           const tabs = [...document.querySelectorAll('#file-tabs .file-tab')];
           return tabs.length === 2 && tabs[0].textContent.trim() === 'Сессия'
             && tabs[1].classList.contains('active')
             && / · (HEAD|[0-9a-f]{7})$/.test(tabs[1].textContent.trim())
             && !!body.querySelector('.diff-add, .diff-del, .diff-hunk');
         })()`,
        15000,
      ),
      await evaluate(`document.getElementById('file-meta')?.textContent || ''`),
    );
    check(
      'Git: в диффе есть добавленная строка',
      await waitFor(`!!document.querySelector('#file-body .diff-add')`, 5000),
    );
    check(
      'Git: переключатель вида стоит в полосе вкладок',
      await evaluate(`(() => {
        const modes = document.getElementById('file-modes');
        return !!modes && document.getElementById('file-head').contains(modes)
          && modes.querySelectorAll('.file-mode-btn').length === 2;
      })()`),
    );
    await evaluate(`(() => {
      document.querySelector('#file-tabs .file-tab.active .file-tab-x')?.click();
      return true;
    })()`);
    check(
      'Git: вкладка диффа закрылась, осталась сессия',
      await waitFor(
        `document.getElementById('file-view').hidden
          && document.getElementById('file-head').hidden`,
        5000,
      ),
    );

    // Клик по имени в диффе ищет объявление в версии коммита и открывает файл
    // той версии (вкладка `commit:`), а не рабочую копию.
    const defsFile = await evaluate(`(() => {
      const row = [...document.querySelectorAll('#git-detail .git-file')]
        .find((r) => r.querySelector('.git-file-name')?.textContent === 'defs.rs');
      if (row) row.click();
      return !!row;
    })()`);
    check('Git: в подробностях есть defs.rs', defsFile);
    check(
      'Git: дифф defs.rs открылся',
      await waitFor(
        `(() => {
           const tab = document.querySelector('#file-tabs .file-tab.active');
           const text = document.getElementById('file-body')?.innerText || '';
           return !!tab && tab.textContent.includes('defs.rs') && text.includes('target');
         })()`,
        15000,
      ),
    );
    // Второе вхождение `target` — вызов в `caller`, а не объявление.
    await clickWord('target', 1);
    check(
      'переход из диффа открыл файл версии коммита',
      await waitFor(
        `(() => {
           const tab = document.querySelector('#file-tabs .file-tab.active');
           const lines = [...document.querySelectorAll('#file-body .code-line')];
           const flash = document.querySelector('#file-body .code-line.goto-flash');
           return !!tab && (tab.dataset.id || '').startsWith('commit:')
             && !!flash && lines.indexOf(flash) === 0;
         })()`,
        15000,
      ),
      await evaluate(`document.querySelector('#file-tabs .file-tab.active')?.dataset.id || ''`),
    );
    // Дифф минифицированного JSON пересобран по развёрнутым версиям: видно,
    // какие поля добавлены, а не одну строку файла целиком удалённой и
    // добавленной. Заголовки файла и статус «новый» остаются от git.
    const jsonRow = await evaluate(`(() => {
      const row = [...document.querySelectorAll('#git-detail .git-file')]
        .find((r) => r.querySelector('.git-file-name')?.textContent === ${JSON.stringify(JSON_NAME)});
      if (row) row.click();
      return !!row;
    })()`);
    check('Git: в подробностях есть data.json', jsonRow);
    check(
      'Git: дифф однострочного JSON развёрнут',
      await waitFor(
        `(() => {
           const tab = document.querySelector('#file-tabs .file-tab.active');
           const text = document.getElementById('file-body')?.innerText || '';
           return !!tab && tab.textContent.includes(${JSON.stringify(JSON_NAME)})
             && document.querySelectorAll('#file-body .diff-add').length > 5
             && text.includes('"name": "e2e"');
         })()`,
        15000,
      ),
      await evaluate(`(document.getElementById('file-body')?.innerText || '').slice(0, 300)`),
    );
    await evaluate(`(() => {
      for (const x of document.querySelectorAll('#file-tabs .file-tab-x')) x.click();
      return true;
    })()`);
    await waitFor(`document.getElementById('file-view').hidden`, 5000);
    let gitText = '';
    for (let i = 0; i < 100; i++) {
      gitText = fs.existsSync(gitFile) ? fs.readFileSync(gitFile, 'utf8') : '';
      if (gitText.includes(SESSION_ID)) break;
      await sleep(100);
    }
    check(
      'Git: агент записал панель в свой каталог',
      gitText.includes('"sessions"') && gitText.includes(SESSION_ID),
      gitText.slice(0, 200),
    );
    await evaluate(`(() => { document.getElementById('git-btn').click(); return true; })()`);
    check(
      'Git: панель закрылась и вернула ленту',
      await waitFor(
        `document.getElementById('git-view')?.hidden === true
          && getComputedStyle(document.getElementById('feed')).display !== 'none'`,
        5000,
      ),
    );
  }

  // Черновик: браузер -> агент -> файл drafts.json, затем второе устройство
  // (своя вкладка со своим соединением) видит тот же недописанный текст.
  await evaluate(`(() => {
    const area = document.querySelector('#text');
    area.focus();
    area.value = ${JSON.stringify(DRAFT_TEXT)};
    area.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  })()`);
  const draftsFile = path.join(stateHome, 'drafts.json');
  let draftsText = '';
  for (let i = 0; i < 100 && !draftsText; i++) {
    if (fs.existsSync(draftsFile)) draftsText = fs.readFileSync(draftsFile, 'utf8');
    if (!draftsText) await sleep(100);
  }
  check(
    'агент сохранил черновик в своём каталоге',
    draftsText.includes(SESSION_ID) && draftsText.includes(DRAFT_TEXT),
    draftsText.slice(0, 200),
  );

  // Место чтения: прокрутка ленты и списка тоже уходит агенту, в scroll.json —
  // поэтому сессия открывается там, где её читали, и на другом устройстве.
  await evaluate(`(() => {
    const feed = document.getElementById('feed');
    feed.dispatchEvent(new Event('scroll'));
    document.getElementById('sessions').dispatchEvent(new Event('scroll'));
    return true;
  })()`);
  const scrollFile = path.join(stateHome, 'scroll.json');
  let scrollText = '';
  for (let i = 0; i < 100; i++) {
    scrollText = fs.existsSync(scrollFile) ? fs.readFileSync(scrollFile, 'utf8') : '';
    if (scrollText.includes(SESSION_ID) && scrollText.includes('"list"')) break;
    await sleep(100);
  }
  check('агент записал место чтения ленты', scrollText.includes(SESSION_ID), scrollText.slice(0, 200));
  check('агент записал место списка сессий', scrollText.includes('"list"'), scrollText.slice(0, 200));

  // Второе устройство: отдельная вкладка с собственным WebSocket — как телефон.
  const phoneTarget = await send('Target.createTarget', { url: `${base}/` });
  const phone = (await send('Target.attachToTarget', { targetId: phoneTarget.targetId, flatten: true })).sessionId;
  check('телефон: панель открылась', await waitFor(`!!document.querySelector('.session-row')`, 20000, phone));
  await evaluateIn(phone, `(() => { document.querySelector('.session-row .session').click(); return true; })()`);
  check(
    'телефон: черновик с компьютера пришёл в поле',
    await waitFor(`document.querySelector('#text').value === ${JSON.stringify(DRAFT_TEXT)}`, 15000, phone),
    await evaluateIn(phone, `document.querySelector('#text').value`),
  );
  // И обратно: набранное на «телефоне» подхватывает открытая сессия на компьютере.
  await evaluateIn(phone, `(() => {
    const area = document.querySelector('#text');
    area.value = ${JSON.stringify(DRAFT_PHONE)};
    area.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  })()`);
  check(
    'компьютер: текст, набранный на телефоне, появился в поле',
    await waitFor(`document.querySelector('#text').value === ${JSON.stringify(DRAFT_PHONE)}`, 15000),
    await evaluate(`document.querySelector('#text').value`),
  );
  await send('Target.closeTarget', { targetId: phoneTarget.targetId });

  // Отложенные сообщения: браузер -> сервер -> агент -> scheduled.json. Время
  // берём завтрашнее, чтобы агент не отправил сообщение в настоящий Claude во
  // время проверки; после проверки убираем отложку, чтобы не оставлять память.
  await evaluate(`(() => {
    const area = document.getElementById('text');
    area.value = 'Отложка e2e';
    area.dispatchEvent(new Event('input', { bubbles: true }));
    document.getElementById('send').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
    document.getElementById('send-later').click();
    const d = new Date(Date.now() + 24 * 3600000);
    const p = (n) => String(n).padStart(2, '0');
    document.getElementById('schedule-at').value =
      d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate()) + 'T' + p(d.getHours()) + ':' + p(d.getMinutes());
    document.getElementById('schedule-form').requestSubmit();
    return true;
  })()`);
  const scheduledFile = path.join(stateHome, 'scheduled.json');
  let scheduledText = '';
  for (let i = 0; i < 100 && !scheduledText.includes('Отложка e2e'); i++) {
    scheduledText = fs.existsSync(scheduledFile) ? fs.readFileSync(scheduledFile, 'utf8') : '';
    if (!scheduledText.includes('Отложка e2e')) await sleep(100);
  }
  check(
    'агент записал отложку в свой каталог',
    scheduledText.includes('Отложка e2e') && scheduledText.includes(SESSION_ID),
    scheduledText.slice(0, 300),
  );
  check(
    'календарик отложек появился у поля ввода',
    await waitFor(`!document.getElementById('schedule-btn').hidden`, 15000),
  );
  await evaluate(`document.getElementById('schedule-btn').click()`);
  check(
    'вкладка отложек показывает сообщение',
    await waitFor(`document.getElementById('scheduled-body').innerText.includes('Отложка e2e')`, 5000),
  );
  // Убираем за собой: список отложек живёт в общем каталоге памяти машины.
  await evaluate(
    `document.querySelectorAll('#scheduled-body .sched-row')[0].querySelectorAll('.sched-action')[1].click()`,
  );
  let cleanedSchedules = scheduledText;
  for (let i = 0; i < 100 && cleanedSchedules.includes('Отложка e2e'); i++) {
    cleanedSchedules = fs.existsSync(scheduledFile) ? fs.readFileSync(scheduledFile, 'utf8') : '';
    if (cleanedSchedules.includes('Отложка e2e')) await sleep(100);
  }
  check('отложка убрана из памяти агента', !cleanedSchedules.includes('Отложка e2e'), cleanedSchedules.slice(0, 200));
  await evaluate(`document.getElementById('scheduled-back').click()`);

  // Переименование: браузер -> агент -> строка custom-title в транскрипте.
  await evaluate(`(() => { document.querySelector('#title').click(); return true; })()`);
  const typed = await evaluate(`(() => {
    const input = document.querySelector('#title input.rename');
    if (!input) return false;
    input.value = 'E2E сессия';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    return true;
  })()`);
  check('поле переименования открылось', typed);
  check(
    'агент подтвердил переименование',
    await waitFor(`document.querySelector('#hint').innerText.includes('переименована')`, 15000),
    await evaluate(`document.querySelector('#hint')?.innerText || ''`),
  );
  const renamed = fs.readFileSync(transcript, 'utf8');
  check('в транскрипте появился custom-title', renamed.includes('"custom-title"') && renamed.includes('E2E сессия'));
  check(
    'новое имя вернулось в список сессий',
    await waitFor(`document.querySelector('#sessions').innerText.includes('E2E сессия')`, 15000),
    await evaluate(`document.querySelector('#sessions')?.innerText || ''`),
  );

  // ------------------------------------------------ ссылка на просмотр сессии
  check(
    'обычная лента показывает размышления',
    await waitFor(`document.querySelector('#feed .item.thinking')?.innerText.includes(${JSON.stringify(THINK_TEXT)}) || false`),
    await evaluate(`[...document.querySelectorAll('#feed .item')].map((n) => n.className)`),
  );
  await evaluate(`(() => { document.getElementById('model-btn').click(); return true; })()`);
  check(
    'кнопка «Отозвать» скрыта, пока ссылки нет',
    await waitFor(
      `document.getElementById('sm-share-revoke').hidden === true`,
      10000,
    ),
    await evaluate(`(() => ({ hidden: document.getElementById('sm-share-revoke')?.hidden }))()`),
  );
  await evaluate(`(() => { document.getElementById('sm-share').click(); return true; })()`);
  check(
    'панель выпустила ссылку на просмотр',
    await waitFor(`document.getElementById('sm-share-status').innerText.includes('/s/')`, 10000),
    await evaluate(`document.getElementById('sm-share-status')?.innerText || ''`),
  );
  const shareText = await evaluate(`document.getElementById('sm-share-status').innerText`);
  const shareUrl = (shareText.match(/https?:\/\/\S+\/s\/[0-9a-f]{64}/) || [''])[0];
  check('ссылка уникальная и не совпадает с рабочей', shareUrl !== '' && !shareUrl.includes('#'), shareText);
  check(
    'кнопка «Отозвать» появилась вместе со ссылкой',
    await waitFor(`document.getElementById('sm-share-revoke').hidden === false`, 10000),
  );
  const shareRes = await fetch(shareUrl);
  const shareHtml = await shareRes.text();
  check(
    'страница по ссылке отдаётся без входа и без данных сессии',
    shareRes.status === 200 && shareHtml.includes('/share.js') && !shareHtml.includes(USER_TEXT) && !shareHtml.includes(REPLY_TEXT),
    shareRes.status,
  );
  // Стираем cookie браузера: открытая панель уже держит свой сокет, а ссылка
  // должна открыться в новой вкладке как у человека без входа в панель.
  await send('Network.clearBrowserCookies');
  const shareTarget = await send('Target.createTarget', { url: shareUrl });
  const shareSid = (
    await send('Target.attachToTarget', { targetId: shareTarget.targetId, flatten: true })
  ).sessionId;
  check(
    'ссылка открывает ленту в отдельном браузере без cookie',
    await waitFor(
      `(() => {
        const feed = document.getElementById('share-feed');
        const text = feed?.innerText || '';
        return document.querySelectorAll('#share-feed .item').length >= 2
          && text.includes(${JSON.stringify(USER_TEXT)})
          && text.includes(${JSON.stringify(REPLY_TEXT)});
      })()`,
      20000,
      shareSid,
    ),
    await evaluateIn(shareSid, `document.getElementById('share-feed')?.innerText || ''`),
  );
  check(
    'по ссылке только переписка: без размышлений, вызовов инструментов и панели',
    await evaluateIn(
      shareSid,
      `(() => {
        const text = document.getElementById('share-feed')?.innerText || '';
        const items = [...document.querySelectorAll('#share-feed .item')];
        return !text.includes(${JSON.stringify(THINK_TEXT)})
          && !text.includes('подагент закончил')
          && items.length >= 2
          && items.every((n) => n.classList.contains('text'))
          && !document.querySelector('.item.thinking, .item.tool_use, .item.tool_result, .sub-card')
          && !document.querySelector('#composer, #login, #model-btn, #files-view, #git-view, #term-view');
      })()`,
    ),
    await evaluateIn(shareSid, `document.getElementById('share-feed')?.innerText || ''`),
  );
  await evaluate(`(() => { document.getElementById('sm-share-revoke').click(); return true; })()`);
  check(
    'ссылка отзывается из панели',
    await waitFor(`document.getElementById('sm-share-status').innerText.includes('отозваны')`, 10000),
    await evaluate(`document.getElementById('sm-share-status')?.innerText || ''`),
  );
  const revoked = await fetch(shareUrl);
  check('отозванная ссылка больше не открывается', revoked.status === 404, revoked.status);
  check(
    'после отзыва кнопка «Отозвать» снова скрыта',
    await waitFor(`document.getElementById('sm-share-revoke').hidden === true`, 10000),
  );
  await send('Target.closeTarget', { targetId: shareTarget.targetId });

  check('ошибок на странице нет', pageErrors.length === 0, pageErrors);
} catch (e) {
  failures.push('исключение');
  console.log(`Ошибка теста: ${e.message}`);
} finally {
  try {
    browser?.kill();
  } catch {}
  stopAll();
  await sleep(300);
  try {
    fs.rmSync(tmp, { recursive: true, force: true });
  } catch {}
}

if (failures.length) {
  console.log('\nлог стенда:\n' + logs());
  console.log(`\nНе прошло проверок: ${failures.length}`);
  process.exit(1);
}
console.log('\nВсе проверки прошли.');
