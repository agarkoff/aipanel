// Запись ролика про снимок экрана машины агента: настоящий интерфейс под Playwright.
// Телефон показывает список сессий; синий значок панели в шапке снимает экран
// домашней машины, открывает снимок поверх панели. В ролике — вертикальный
// монитор с терминалом (щипок приближает строки, «Обновить» приносит снимок,
// где тесты прошли), стрелка листает на второй, основной монитор.
// Данные выдуманные: WebSocket подменён заглушкой, экраны мониторов нарисованы
// страницами с выдуманным проектом payments.
//
// Кадры снимаются captureScreenshot'ом DevTools: он пишет в пикселях устройства
// (432×768 при 2.5 = 1080×1920), то есть с чётким текстом.
//
// Результат: shorts/out/.tmp/<ролик>/{take.mp4,marks.json}.
// Проверка раскладки: PROBE=1 node shorts/record-shots.mjs 012 — сохранит
// screenshots состояний в shorts/out/.tmp/012/probe-*.png.
//
// Запуск: node shorts/record-shots.mjs 012

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const STATIC = path.join(ROOT, 'crates/server/static');
const SLUG = process.argv[2] || '012';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');
const PROBE = Boolean(process.env.PROBE);

const VIEW = { width: 432, height: 768 };
const SCALE = 2.5; // 432×768 × 2.5 = 1080×1920, ровно вертикаль 9:16

// ---------------------------------------------------------------- данные панели

const now = Date.now();

// Список заполнен: у пользователя в нём десятки сессий, а три строки на весь
// экран выглядят как обрезанный макет.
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

// ---------------------------------------------------------------- экраны мониторов

const FONT = '"Segoe UI", system-ui, sans-serif';
const MONO = '"Cascadia Mono", Consolas, "Courier New", monospace';

// Вертикальный монитор (1440×2560): терминал с тестами и снизу локальная
// панель стенда. В первом снимке тесты ещё идут, после «Обновить» — прошли.
function verticalScreen(passed) {
  const statusText = passed ? 'Тесты прошли · 32 из 32' : 'Тесты идут · 14 из 32';
  const statusClass = passed ? 'ok' : 'run';
  const tests = [
    ['order::creates_order', 'ok'],
    ['order::rounds_kopeks', 'ok'],
    ['refund::full_refund', 'ok'],
    ['refund::partial_refund', 'ok'],
    ['refund::refund_with_shipping', 'ok'],
    ['refund::refund_twice_is_zero', 'ok'],
    ['refund::refund_after_close', 'ok'],
    ['limits::daily_limit', 'ok'],
    ['limits::monthly_limit', 'ok'],
    ['limits::limit_resets', 'ok'],
    ['webhook::retries', passed ? 'ok' : 'run'],
    ['webhook::signature', passed ? 'ok' : 'run'],
    ['webhook::timeout', passed ? 'ok' : 'run'],
    ['ledger::debit_entry', passed ? 'ok' : 'run'],
    ['ledger::credit_entry', passed ? 'ok' : 'run'],
    ['ledger::balance_check', passed ? 'ok' : 'run'],
  ];
  const testRows = tests
    .map(([name, state]) => {
      const dot = state === 'ok' ? 'ok' : 'run';
      const tail = state === 'ok' ? 'ok' : 'идёт';
      return `<div class="tline"><span class="tdim">test&nbsp;</span><span>${name}</span><span class="tdots"></span><span class="${dot}">${tail}</span></div>`;
    })
    .join('');
  const summary = passed
    ? '<div class="summary ok">test result: ok. 32 passed; 0 failed</div>'
    : '<div class="summary run">… ещё 18 тестов идут</div>';
  const bars = [38, 54, 47, 72, 63, 88, 58, 74, 69, 92, 81, 66]
    .map((h, i) => `<span style="height:${h}%;background:${i === 9 ? '#6ea0ff' : '#3f5f95'}"></span>`)
    .join('');
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    html,body{margin:0;padding:0;width:1440px;height:2560px;overflow:hidden;}
    body{background:#0b0d12;color:#e7e9ee;font-family:${FONT};display:flex;flex-direction:column;}
    *{box-sizing:border-box;}
    .top{height:82px;flex:none;background:#151923;border-bottom:1px solid #2a3040;display:flex;align-items:center;padding:0 38px;gap:16px;font-size:30px;}
    .win{display:flex;gap:11px;margin-right:12px;}
    .win i{width:16px;height:16px;border-radius:50%;background:#3d4454;display:block;}
    .win i:nth-child(1){background:#d05c4d;}.win i:nth-child(2){background:#d7a24b;}.win i:nth-child(3){background:#4fa56b;}
    .title{font-weight:600;color:#cdd1db;}
    .clock{margin-left:auto;color:#8f95a5;font-size:27px;font-family:${MONO};}
    .term{flex:none;padding:30px 30px 34px;display:flex;flex-direction:column;gap:18px;background:#0b0d12;}
    .termhead{display:flex;align-items:center;gap:16px;font-size:31px;color:#8f95a5;letter-spacing:.02em;}
    .tab{background:#1a1f2b;border:1px solid #2c3446;border-radius:10px;padding:8px 18px;color:#dfe3ec;font-size:28px;}
    .cmd{font-family:${MONO};font-size:40px;color:#7fa9ff;white-space:nowrap;}
    .banner{border-left:14px solid ${passed ? '#45b86a' : '#e0a43f'};background:${passed ? 'rgba(69,184,106,.13)' : 'rgba(224,164,63,.13)'};padding:16px 28px;font-size:48px;font-weight:700;color:${passed ? '#7fe09c' : '#f2c56b'};display:flex;align-items:center;gap:22px;}
    .banner .pulse{width:22px;height:22px;border-radius:50%;background:${passed ? '#57c27a' : '#e0ae4f'};flex:none;}
    .lines{display:flex;flex-direction:column;gap:6px;font-family:${MONO};font-size:28px;line-height:1.28;color:#cfd4df;}
    .tline{display:flex;align-items:baseline;white-space:nowrap;overflow:hidden;}
    .tdim{color:#6f7687;}.tdots{flex:1;border-bottom:2px dotted #343b4b;margin:0 14px 7px;min-width:30px;}
    .ok{color:#63cf88;}.run{color:#e6b457;}
    .summary{margin-top:6px;padding-top:14px;border-top:1px solid #252b38;font-family:${MONO};font-size:34px;font-weight:700;}
    .lower{flex:1;min-height:0;border-top:2px solid #2a3040;background:#10141c;display:flex;flex-direction:column;}
    .browser{height:56px;flex:none;background:#171c27;display:flex;align-items:center;gap:18px;padding:0 34px;color:#9aa1b2;font-size:25px;border-bottom:1px solid #252b38;}
    .addr{flex:1;background:#0d1017;border:1px solid #283043;border-radius:9px;padding:6px 18px;font-family:${MONO};font-size:24px;color:#b6bdcc;white-space:nowrap;overflow:hidden;}
    .dash{flex:1;padding:24px 36px;display:flex;flex-direction:column;gap:20px;}
    .cards{display:flex;gap:20px;}
    .card{flex:1;background:#161b26;border:1px solid #283043;border-radius:16px;padding:18px 22px;}
    .lbl{font-size:23px;color:#8f95a5;margin-bottom:6px;}
    .num{font-size:42px;font-weight:700;color:#eef1f7;}
    .delta{font-size:22px;color:#63cf88;margin-top:2px;}
    .chart{flex:1;background:#141924;border:1px solid #283043;border-radius:16px;padding:18px 22px;display:flex;flex-direction:column;}
    .chart-title{display:flex;justify-content:space-between;font-size:23px;color:#8f95a5;margin-bottom:10px;}
    .bars{flex:1;display:flex;align-items:flex-end;gap:14px;}
    .bars span{flex:1;border-radius:6px 6px 0 0;display:block;}
  </style></head><body>
    <div class="top">
      <span class="win"><i></i><i></i><i></i></span>
      <span class="title">Логи · payments</span>
      <span class="clock">18:42</span>
    </div>
    <div class="term">
      <div class="termhead"><span class="tab">Терминал — payments</span><span>ветка main</span></div>
      <div class="cmd">$ cargo test --workspace</div>
      <div class="banner ${statusClass}"><span class="pulse"></span>${statusText}</div>
      <div class="lines">
        <div class="tline"><span class="tdim">running 32 tests</span></div>
        ${testRows}
        ${summary}
      </div>
    </div>
    <div class="lower">
      <div class="browser">
        <span>Стенд · payments</span>
        <span class="addr">localhost:8080/payments</span>
      </div>
      <div class="dash">
        <div class="cards">
          <div class="card"><div class="lbl">Заказы сегодня</div><div class="num">1 284</div><div class="delta">+12% к вчера</div></div>
          <div class="card"><div class="lbl">Возвраты</div><div class="num">3,2%</div><div class="delta">−0,4 п.п.</div></div>
          <div class="card"><div class="lbl">Средний чек</div><div class="num">4 890 ₽</div><div class="delta">+3%</div></div>
        </div>
        <div class="chart">
          <div class="chart-title"><span>Заказы по часам</span><span>сегодня · payments</span></div>
          <div class="bars">${bars}</div>
        </div>
      </div>
    </div>
  </body></html>`;
}

// Основной монитор (1920×1080): редактор с деревом файлов и терминалом справа.
// В ролике его приближают щипком — в кадре остаются строки кода и тестов.
function horizontalScreen() {
  const tree = [
    ['payments', 'dir', true, 0],
    ['src', 'dir', true, 1],
    ['refund.rs', 'rs', false, 2],
    ['order.rs', 'rs', false, 2],
    ['limits.rs', 'rs', false, 2],
    ['webhook.rs', 'rs', false, 2],
    ['tests', 'dir', true, 1],
    ['refund_test.rs', 'rs', false, 2],
    ['Cargo.toml', 'toml', false, 1],
    ['README.md', 'md', false, 1],
  ]
    .map(([name, kind, dir, depth]) => {
      const color = kind === 'rs' ? '#7fa9ff' : kind === 'toml' ? '#e0ae4f' : kind === 'md' ? '#9aa1b2' : '#808a9c';
      const icon = dir ? '▾' : kind === 'rs' ? '▸' : '·';
      const active = name === 'refund.rs';
      return `<div class="frow${active ? ' active' : ''}" style="padding-left:${24 + depth * 28}px"><span style="color:${color}">${icon}</span><span>${name}</span></div>`;
    })
    .join('');
  const code = [
    [1, '<span class="kw">use</span> crate::money::Money;'],
    [2, '<span class="kw">use</span> crate::order::Order;'],
    [3, ''],
    [4, '<span class="kw">pub fn</span> <span class="fn">refund_amount</span>(order: &amp;Order) -&gt; Money {'],
    [5, '    <span class="kw">if</span> order.refunded {'],
    [6, '        <span class="kw">return</span> Money::zero();'],
    [7, '    }'],
    [8, '    <span class="kw">let</span> base = order.total - order.fee;'],
    [9, '    <span class="kw">if</span> base.is_negative() {'],
    [10, '        <span class="kw">return</span> Money::zero();'],
    [11, '    }'],
    [12, '    base'],
    [13, '}'],
    [14, ''],
    [15, '<span class="kw">pub fn</span> <span class="fn">refund_with_shipping</span>(order: &amp;Order) -&gt; Money {'],
    [16, '    refund_amount(order) + order.shipping'],
    [17, '}'],
    [18, ''],
    [19, '<span class="cm">#[cfg(test)]</span>'],
    [20, '<span class="kw">mod</span> tests {'],
    [21, '    <span class="kw">use</span> super::*;'],
    [22, '    <span class="kw">use</span> crate::fixtures::order;'],
    [23, ''],
    [24, '    <span class="cm">#[test]</span>'],
    [25, '    <span class="kw">fn</span> <span class="fn">full_refund</span>() {'],
    [26, '        <span class="kw">let</span> order = order(<span class="num">4_890</span>);'],
    [27, '        assert_eq!(refund_amount(&amp;order), Money::new(<span class="num">4_890</span>));'],
    [28, '    }'],
    [29, '}'],
  ]
    .map(([n, text]) => `<div class="cline"><span class="ln">${n}</span><span class="src">${text}</span></div>`)
    .join('');
  const termLines = [
    ['cmd', '$ cargo test --workspace'],
    ['dim', '   Compiling payments v0.4.0'],
    ['dim', '    Finished test profile in 4.18s'],
    ['plain', '     Running unittests src/lib.rs'],
    ['plain', ''],
    ['plain', 'running 32 tests'],
    ['ok', 'test order::creates_order ... ok'],
    ['ok', 'test order::rounds_kopeks ... ok'],
    ['ok', 'test refund::full_refund ... ok'],
    ['ok', 'test refund::partial_refund ... ok'],
    ['ok', 'test refund::refund_with_shipping ... ok'],
    ['ok', 'test refund::refund_twice_is_zero ... ok'],
    ['ok', 'test limits::daily_limit ... ok'],
    ['ok', 'test limits::monthly_limit ... ok'],
    ['run', 'test webhook::retries ... идёт'],
    ['run', 'test webhook::signature ... идёт'],
    ['run', 'test ledger::debit_entry ... идёт'],
    ['dim', ''],
    ['dim', 'running 32 tests · 14 passed · 18 идут'],
  ]
    .map(([cls, text]) => `<div class="tline ${cls}">${text || '&nbsp;'}</div>`)
    .join('');
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    html,body{margin:0;padding:0;width:1920px;height:1080px;overflow:hidden;}
    body{background:#0d1016;color:#dfe3ec;font-family:${FONT};display:flex;flex-direction:column;}
    *{box-sizing:border-box;}
    .top{height:62px;flex:none;background:#151923;border-bottom:1px solid #2a3040;display:flex;align-items:center;padding:0 28px;gap:16px;font-size:25px;}
    .win{display:flex;gap:9px;margin-right:10px;}
    .win i{width:13px;height:13px;border-radius:50%;background:#3d4454;display:block;}
    .win i:nth-child(1){background:#d05c4d;}.win i:nth-child(2){background:#d7a24b;}.win i:nth-child(3){background:#4fa56b;}
    .title{font-weight:600;color:#d6dae4;}
    .crump{color:#7f8798;font-family:${MONO};font-size:21px;margin-left:18px;}
    .clock{margin-left:auto;color:#8f95a5;font-family:${MONO};font-size:22px;}
    .work{flex:1;min-height:0;display:grid;grid-template-columns:330px 1fr 640px;}
    .tree{background:#11151e;border-right:1px solid #252b38;padding:20px 0;display:flex;flex-direction:column;gap:2px;}
    .thead{padding:0 24px 14px;font-size:19px;letter-spacing:.12em;color:#7f8798;font-weight:600;}
    .frow{display:flex;align-items:center;gap:12px;height:42px;font-size:23px;color:#c1c7d4;padding-right:18px;white-space:nowrap;overflow:hidden;}
    .frow.active{background:#1d2a44;color:#eef3ff;border-left:3px solid #6ea0ff;padding-left:21px !important;}
    .editor{background:#0d1016;display:flex;flex-direction:column;min-width:0;}
    .tabs{height:48px;flex:none;background:#121620;border-bottom:1px solid #252b38;display:flex;align-items:center;padding:0 20px;gap:8px;}
    .tab{height:34px;padding:5px 16px;border-radius:8px;background:#1a2131;border:1px solid #2b354a;font-family:${MONO};font-size:20px;color:#c8d1e2;}
    .tab.active{background:#0d1016;color:#f1f4fa;border-color:#3a4762;}
    .code{flex:1;padding:16px 0;font-family:${MONO};font-size:24px;line-height:36px;overflow:hidden;}
    .cline{display:flex;white-space:pre;}
    .ln{width:70px;flex:none;text-align:right;padding-right:22px;color:#4f586b;user-select:none;}
    .src{padding-left:4px;}
    .kw{color:#c792ea;}.fn{color:#82aaff;}.num{color:#f78c6c;}.cm{color:#637083;font-style:italic;}
    .term{background:#0b0d12;border-left:1px solid #252b38;display:flex;flex-direction:column;min-width:0;}
    .termhead{height:48px;flex:none;background:#121620;border-bottom:1px solid #252b38;display:flex;align-items:center;padding:0 22px;gap:14px;font-size:21px;color:#9aa1b2;}
    .termhead .dot{width:10px;height:10px;border-radius:50%;background:#e0ae4f;}
    .termbody{flex:1;min-height:0;padding:16px 14px 16px 96px;display:flex;flex-direction:column;gap:15px;font-family:${MONO};font-size:21px;line-height:1.62;overflow:hidden;}
    .termbody .tline{white-space:pre;overflow:hidden;}
    .termbody .cmd{color:#7fa9ff;font-size:22px;}
    .termbody .dim{color:#778196;}
    .termbody .plain{color:#c7cedc;}
    .termbody .ok{color:#63cf88;}
    .termbody .run{color:#e6b457;}
  </style></head><body>
    <div class="top">
      <span class="win"><i></i><i></i><i></i></span>
      <span class="title">payments — редактор</span>
      <span class="crump">src / refund.rs</span>
      <span class="clock">18:42</span>
    </div>
    <div class="work">
      <aside class="tree">
        <div class="thead">ПРОЕКТ PAYMENTS</div>
        ${tree}
      </aside>
      <section class="editor">
        <div class="tabs"><span class="tab active">refund.rs</span><span class="tab">order.rs</span><span class="tab">Cargo.toml</span></div>
        <div class="code">${code}</div>
      </section>
      <section class="term">
        <div class="termhead"><span>Терминал · payments</span><span class="dot"></span></div>
        <div class="termbody">${termLines}</div>
      </section>
    </div>
  </body></html>`;
}

async function renderScreen(browser, width, height, html) {
  const ctx = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: 1, colorScheme: 'dark' });
  const page = await ctx.newPage();
  await page.setContent(html, { waitUntil: 'load' });
  await page.waitForTimeout(120);
  const png = await page.screenshot({ type: 'png' });
  await ctx.close();
  return png.toString('base64');
}

async function launch() {
  try {
    return await chromium.launch();
  } catch {
    // Запасной путь: установленный Chrome, если браузеры Playwright не скачаны.
    return await chromium.launch({ channel: 'chrome' });
  }
}

fs.mkdirSync(ASSETS, { recursive: true });
fs.rmSync(WORK, { recursive: true, force: true });
fs.mkdirSync(FRAMES, { recursive: true });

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

// Экраны мониторов для заглушки: два состояния вертикального и основной.
const shotVerticalRun = await renderScreen(browser, 1440, 2560, verticalScreen(false));
const shotVerticalOk = await renderScreen(browser, 1440, 2560, verticalScreen(true));
const shotMain = await renderScreen(browser, 1920, 1080, horizontalScreen());
console.log('ok    экраны мониторов');

// ---------------------------------------------------------------- заглушка

const stub = `
(() => {
  const agents = ${JSON.stringify(agents)};
  const screens = {
    verticalRun: ${JSON.stringify(shotVerticalRun)},
    verticalOk: ${JSON.stringify(shotVerticalOk)},
    main: ${JSON.stringify(shotMain)},
  };
  let captures = 0;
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
      if (msg.t === 'screens') {
        const passed = captures > 0;
        captures += 1;
        setTimeout(() => this.emit({
          t: 'screen', id: msg.id, index: 0, count: 2,
          label: 'Экран 1 · высокий',
          width: 1440, height: 2560,
          data: passed ? screens.verticalOk : screens.verticalRun,
        }), 120);
        setTimeout(() => this.emit({
          t: 'screen', id: msg.id, index: 1, count: 2,
          label: 'Экран 2 · широкий',
          width: 1920, height: 1080,
          data: screens.main,
        }), 220);
        setTimeout(() => this.emit({ t: 'screens', id: msg.id, error: null }), 260);
      } else if (msg.t === 'watch') {
        setTimeout(() => this.emit({ t: 'history', agent: msg.agent, session: msg.session, reset: true, items: [] }), 0);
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
  .replace('<script src="/hl.js"></script>', `<script>${stub}</script>\n<script src="/hl.js"></script>`)
  // В записи жесты шлются через CDP: без общего запрета браузерный щипок
  // масштабирует саму страницу вместо сцены снимка.
  .replace('</head>', '<style>html,body{touch-action:none}</style></head>');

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

// Кружок «касания»: курсора в записи нет, а нажатие должно быть видно. В
// открытом полноэкранном снимке кружок живёт в диалоге: он поверх остальных слоёв.
const ripple = (x, y) =>
  page.evaluate(
    ({ x, y }) => {
      document.querySelector('#tap')?.remove();
      const host = document.querySelector('#shot[open]') || document.body;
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
      host.append(d);
    },
    { x, y },
  );

async function tap(selector, hold = 180) {
  const loc = typeof selector === 'string' ? page.locator(selector).first() : selector;
  const box = await loc.boundingBox();
  if (!box) throw new Error(`не нашёл ${selector}`);
  await ripple(box.x + box.width / 2, box.y + box.height / 2);
  await page.waitForTimeout(hold);
  if (!(await loc.boundingBox())) throw new Error(`${selector} пропал до нажатия`);
  await loc.evaluate((el) => el.click());
}

// Щипок двумя пальцами по сцене снимка: координаты Input — в пикселях кадра,
// поэтому умножаем их на масштаб устройства.
async function pinch(cx, cy, fromDist, toDist) {
  for (let i = 0; i <= 10; i++) {
    const d = (fromDist + (toDist - fromDist) * i / 10) / 2;
    await cdp.send('Input.dispatchTouchEvent', {
      type: i ? 'touchMove' : 'touchStart',
      touchPoints: [{x: (cx - d) * SCALE, y: cy * SCALE, id: 1}, {x: (cx + d) * SCALE, y: cy * SCALE, id: 2}],
    });
    await page.waitForTimeout(24);
  }
  await cdp.send('Input.dispatchTouchEvent', {type: 'touchEnd', touchPoints: []});
}

// Щипок с проверкой: если браузер под нагрузкой съел жест, повторяем, пока
// масштаб в подписи не попадёт в нужный диапазон.
async function zoomTo(name, cx, cy, fromDist, toDist, target, tol = 10) {
  for (let attempt = 1; attempt <= 4; attempt++) {
    const label = await page.locator('#shot-label').textContent();
    const m = label.match(/· (\d+)%/);
    const scale = m ? Number(m[1]) : 100;
    const ev = await page.evaluate(() => window.__pe.splice(0));
    const met = await page.evaluate(() => `${window.innerWidth}x${window.innerHeight} dpr=${window.devicePixelRatio} vv=${window.visualViewport?.scale} stage=${Math.round(document.querySelector('#shot-stage').getBoundingClientRect().width)}`);
    console.log(`${name} try${attempt}`, scale, label, met, 'events', ev.join(' '));
    if (Math.abs(scale - target) <= tol) return;
    if (attempt > 1 && scale > 100) {
      await pinch(cx, cy, 100, (100 * target) / scale, 8, 320);
    } else {
      await pinch(cx, cy, fromDist, toDist, 8, 320);
    }
    await page.waitForTimeout(180);
  }
  const label = await page.locator('#shot-label').textContent();
  throw new Error(`${name}: масштаб не пришёл к ${target}% — ${label}`);
}

// Панорама до края: повторяем свайп, пока сдвиг в transform не дойдёт до
// предела (вправо — к началу строк, влево — к правому краю картинки).
async function panTo(name, x1, y1, x2, y2, ok) {
  for (let attempt = 1; attempt <= 4; attempt++) {
    await swipe(x1, y1, x2, y2, 12, 240);
    await page.waitForTimeout(160);
    const transform = await page.locator('#shot-strip img').nth(name === 'pan3' ? 1 : 0).evaluate((el) => el.style.transform);
    const m = transform.match(/translate\((-?[\d.]+)px/);
    const x = m ? Number(m[1]) : 0;
    if (ok(x)) {
      const ev = await page.evaluate(() => window.__pe.splice(0));
      console.log(name, transform, await page.locator('#shot-label').textContent(), 'events', ev.join(' '));
      return;
    }
  }
  throw new Error(`${name}: панорама не дошла до края`);
}

// Свайп одним пальцем: листание экранов или панорама приближённого снимка.
async function swipe(x1, y1, x2, y2, steps = 10, ms = 180) {
  await cdp.send('Input.dispatchTouchEvent', {
    type: 'touchStart',
    touchPoints: [{ x: x1 * SCALE, y: y1 * SCALE, id: 1, radiusX: 1, radiusY: 1, force: 1 }],
  });
  await page.waitForTimeout(30);
  for (let i = 1; i <= steps; i++) {
    const x = x1 + ((x2 - x1) * i) / steps;
    const y = y1 + ((y2 - y1) * i) / steps;
    await cdp.send('Input.dispatchTouchEvent', {
      type: 'touchMove',
      touchPoints: [{ x: x * SCALE, y: y * SCALE, id: 1, radiusX: 1, radiusY: 1, force: 1 }],
    });
    await page.waitForTimeout(ms / steps);
  }
  await page.waitForTimeout(30);
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  await page.waitForTimeout(40);
}

try {
  await cdp.send('Page.enable');
  // Явно включаем масштаб устройства: без этого снимок выходит в CSS-пикселях,
  // а контекст с deviceScaleFactor 2.5 после этого путает координаты нажатий.
  await cdp.send('Emulation.setDeviceMetricsOverride', {
    width: VIEW.width,
    height: VIEW.height,
    deviceScaleFactor: SCALE,
    mobile: true,
  });
  await page.goto(pageUrl);
  await page.waitForSelector('#sessions .session');
  await page.waitForTimeout(300);
  await page.evaluate(() => {
    window.__pe = [];
    for (const t of ['pointerdown', 'pointerup', 'pointercancel']) {
      window.addEventListener(t, (e) => window.__pe.push(`${t}:${e.pointerId}:${Math.round(e.clientX)},${Math.round(e.clientY)}`), true);
    }
  });

  recording = true;
  grabber = grabLoop();
  await page.waitForTimeout(200);

  // Список сессий: отсюда синий значок в шапке снимает экран машины агента.
  mark('list');
  await page.waitForTimeout(1300);
  await probe('list');

  await tap('#shots');
  await page.waitForFunction(
    () => document.querySelector('#shot').open && document.querySelector('#shot-strip img') !== null,
    null,
    { timeout: 5000 },
  );
  mark('open');
  await page.waitForTimeout(1700);
  await probe('open');

  // Щипок на вертикальном мониторе: строки терминала крупнее. Центр выше
  // середины — в кадр попадают баннер, все тесты и итог, а не пустой низ.
  await zoomTo('zoom1', 150, 110, 70, 140, 200);
  await page.waitForTimeout(120);
  // Панорама вправо до края: в кадре начала строк, ничего не обрезано слева.
  await panTo('pan1', 60, 330, 420, 330, (x) => x > 170);
  await page.waitForTimeout(120);
  mark('zoom');
  await page.waitForTimeout(2500);
  await probe('zoom');

  // «Обновить»: новый снимок с прошедшими тестами.
  await tap('#shot-refresh');
  await page.waitForFunction(
    () => {
      const img = document.querySelector('#shot-strip img');
      return document.querySelector('#shot').open && img && img.complete && img.naturalWidth > 0 && img.src.length > 1000;
    },
    null,
    { timeout: 5000 },
  );
  await page.waitForTimeout(450);
  mark('refresh');
  await page.waitForTimeout(280);
  // Приближаем тот же монитор: видны зелёный баннер, прошедшие тесты и итог.
  await zoomTo('zoom2', 150, 110, 70, 140, 200);
  await page.waitForTimeout(100);
  await panTo('pan2', 60, 330, 420, 330, (x) => x > 170);
  await page.waitForTimeout(2000);
  await probe('refresh');

  // Стрелка на второй монитор. Сразу приближаем втрое — колонка терминала
  // шириной 640 px как раз занимает кадр целиком.
  await tap('#shot-next');
  await page.waitForFunction(() => document.querySelector('#shot-label').textContent.startsWith('Экран 2'), null, { timeout: 3000 });
  await page.waitForTimeout(200);
  await zoomTo('zoom3', 280, 360, 60, 180, 300);
  await page.waitForTimeout(120);
  // Панорама влево до края: в кадре вся колонка терминала.
  await panTo('pan3', 360, 300, 30, 300, (x) => x < -330);
  await page.waitForTimeout(120);
  mark('switch');
  await page.waitForTimeout(3000);
  await probe('switch');

  // Закрытие снимка — панель на месте.
  await tap('#shot-close');
  await page.waitForFunction(() => !document.querySelector('#shot').open, null, { timeout: 3000 });
  await page.waitForTimeout(220);
  mark('close');
  await page.waitForTimeout(2900);
  await probe('close');

  mark('end');
  await page.waitForTimeout(600);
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
