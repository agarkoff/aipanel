'use strict';

// Нижняя панель терминала открытой сессии: команда выполняется в каталоге
// сессии на машине агента, вывод идёт в окно под строкой ввода. Команду можно
// запустить от имени администратора: Windows покажет подтверждение (UAC) на
// машине агента. Открытость и высоту панели помнит агент (`terminal.json`),
// поэтому она стоит одинаково во всех браузерах и на всех устройствах.

// Сколько команд панель держит в выводе: старые убираются, чтобы страница не
// росла вместе с числом запусков.
const TERM_MAX_GROUPS = 60;
const TERM_MAX_CHARS = 400 * 1024;

const termPanel = {
  agent: '', // агент открытой сессии
  session: '',
  shown: false,
  height: 0, // высота панели; 0 — по умолчанию
  heightDragging: false,
  // Открытость только что переключили: пока сервер не подтвердил, старое
  // состояние из списка агентов не должно закрыть панель обратно.
  pending: null,
  // Флажок администратора только что нажали: эхо старого состояния не должно
  // снять его до ответа агента.
  adminUntil: 0,
  // Идущая команда: её id в браузере, кнопки и куда писать вывод.
  running: false,
  req: '',
  run: null,
  stopAsked: false,
  // История команд: стрелки вверх и вниз в строке ввода.
  history: [],
  hist: -1,
  draft: '',
  logChars: 0,
};

function termStateOf(agentName) {
  const agent = agents.find((a) => a.name === agentName);
  return agent && agent.terminal ? agent.terminal : null;
}

// Высота панели у сессии: у каждой она своя.
function termSizeOf(state, session) {
  const sizes = Array.isArray(state.sizes) ? state.sizes : [];
  const own = sizes.find((size) => size.session === session);
  return own || { height: 0 };
}

// Кнопка в шапке: есть у любой открытой сессии — команду можно выполнить в
// любом каталоге.
function syncTerminalButton() {
  const cur = current();
  const on = Boolean(cur);
  const active = on && termPanel.shown && bottomTab === 'term';
  $('term-btn').hidden = !on;
  $('term-btn').setAttribute('aria-expanded', String(active));
  $('term-btn').classList.toggle('on', active);
  if (!on && termPanel.shown) hideTerminalPanel(false);
}

function syncTerminalCwd() {
  const cur = current();
  const cwd = cur && cur.session.cwd ? cur.session.cwd : '';
  $('term-cwd').textContent = cwd;
  if (cwd) $('term-cwd').title = cwd;
  else $('term-cwd').removeAttribute('title');
}

// Состояние панели из списка агентов: открытость у каждой сессии своя, высота
// тоже. Панель, открытую у прежней сессии, на новую не переносим.
function applyTerminalAgents() {
  syncTerminalButton();
  syncTerminalCwd();
  if (!selected) return;
  const state = termStateOf(selected.agent);
  if (!state) return;
  if (!termPanel.heightDragging) applyTerminalHeight(termSizeOf(state, selected.session).height);
  if (!termPanel.adminUntil || Date.now() >= termPanel.adminUntil) {
    $('term-admin').checked = Boolean(state.admin);
  }
  const sessions = Array.isArray(state.sessions) ? state.sessions : [];
  let open = sessions.includes(selected.session);
  const pending = termPanel.pending;
  if (pending && pending.session === selected.session && Date.now() < pending.until) {
    if (open === pending.open) termPanel.pending = null;
    else open = termPanel.shown;
  }
  if (open && !termPanel.shown) {
    // На телефоне панель не открывается сама: место ленты там дороже.
    if (wideScreen()) showTerminalPanel(false);
  } else if (!open && termPanel.shown) {
    hideTerminalPanel(false);
  }
}

function saveTerminalState() {
  if (!selected) return;
  termPanel.pending = {
    session: selected.session,
    open: termPanel.shown,
    until: Date.now() + 3000,
  };
  send({
    t: 'terminal_state_set',
    open: termPanel.shown,
    height: termPanel.height,
    admin: $('term-admin').checked,
    session: selected.session,
  });
}

// Высота панели: 0 — по умолчанию из стилей. Сохранённая высота не должна
// оставить ленте меньше ~240 точек, а самой панели — место для строки ввода.
function termHeightBounds() {
  const max = Math.max(140, Math.min(640, window.innerHeight - 240));
  return { min: 140, max };
}

function applyTerminalHeight(height) {
  let value = Number(height) > 0 ? Math.min(Math.round(Number(height)), 2000) : 0;
  const box = $('term-view');
  const phone = window.matchMedia('(max-width: 760px)').matches;
  if (value && !box.hidden) {
    const { min, max } = termHeightBounds();
    value = Math.min(max, Math.max(min, value));
  }
  termPanel.height = value;
  if (value && !phone) box.style.height = `${value}px`;
  else box.style.height = '';
  syncTerminalResize();
}

// Разделитель высоты виден только на компьютере: на телефоне панель занимает
// свою долю экрана и край не тянется.
function syncTerminalResize() {
  const split = $('term-resize');
  const shown = !$('term-view').hidden && !window.matchMedia('(max-width: 760px)').matches;
  split.hidden = !shown;
  if (shown) {
    split.setAttribute(
      'aria-valuenow',
      String(Math.round($('term-view').getBoundingClientRect().height)),
    );
  }
}

function setTerminalHeight(height, save) {
  const { min, max } = termHeightBounds();
  termPanel.height = Math.round(Math.min(max, Math.max(min, height)));
  $('term-view').style.height = `${termPanel.height}px`;
  syncTerminalResize();
  if (save) saveTerminalState();
}

// Высота тянется мышью за верхний край: тянем вверх — панель выше.
function startTerminalResize(e) {
  if (e.button !== 0) return;
  const box = $('term-view');
  if (box.hidden) return;
  e.preventDefault();
  termPanel.heightDragging = true;
  $('term-resize').classList.add('dragging');
  document.body.classList.add('term-height-resizing');
  const startY = e.clientY;
  const startHeight = box.getBoundingClientRect().height;
  const move = (ev) => setTerminalHeight(startHeight - (ev.clientY - startY), false);
  const done = () => {
    termPanel.heightDragging = false;
    $('term-resize').classList.remove('dragging');
    document.body.classList.remove('term-height-resizing');
    document.removeEventListener('pointermove', move);
    document.removeEventListener('pointerup', done);
    document.removeEventListener('pointercancel', done);
    saveTerminalState();
  };
  document.addEventListener('pointermove', move);
  document.addEventListener('pointerup', done);
  document.addEventListener('pointercancel', done);
}

// С клавиатуры то же самое: стрелка вверх — выше, вниз — ниже.
function onTerminalResizeKey(e) {
  if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
  e.preventDefault();
  const height = $('term-view').getBoundingClientRect().height;
  setTerminalHeight(height + (e.key === 'ArrowUp' ? 24 : -24), true);
}

// Сессия открыта или сменилась: у неё свой каталог и свой вывод.
function syncTerminalSession() {
  if (!selected) return false;
  if (termPanel.agent === selected.agent && termPanel.session === selected.session) return false;
  resetTerminalOutput();
  termPanel.agent = selected.agent;
  termPanel.session = selected.session;
  syncTerminalCwd();
  return true;
}

function resetTerminalOutput() {
  termPanel.running = false;
  termPanel.req = '';
  termPanel.run = null;
  termPanel.stopAsked = false;
  termPanel.history = [];
  termPanel.hist = -1;
  termPanel.logChars = 0;
  $('term-log').replaceChildren();
  renderTerminalEmpty();
  updateTerminalButtons();
}

function renderTerminalEmpty() {
  const log = $('term-log');
  if (log.childElementCount) return;
  const empty = el('div', 'term-empty', uiText('Здесь появится вывод команды.'));
  log.append(empty);
}

function showTerminalPanel(sync) {
  if (!selected) return;
  syncTerminalSession();
  termPanel.shown = true;
  bottomTab = 'term';
  syncBottomPanels();
  if (termPanel.height) setTerminalHeight(termPanel.height, false);
  syncTerminalResize();
  syncTerminalCwd();
  syncTerminalButton();
  if (typeof syncGitButton === 'function') syncGitButton();
  if (sync) {
    saveTerminalState();
    $('term-input').focus();
  }
}

function hideTerminalPanel(sync) {
  if (!termPanel.shown) return;
  termPanel.shown = false;
  syncBottomPanels();
  syncTerminalResize();
  syncTerminalButton();
  if (typeof syncGitButton === 'function') syncGitButton();
  if (sync) saveTerminalState();
}

function toggleTerminalPanel() {
  if (termPanel.shown && bottomTab === 'term') hideTerminalPanel(true);
  else if (termPanel.shown) {
    bottomTab = 'term';
    syncBottomPanels();
    syncTerminalButton();
    if (typeof syncGitButton === 'function') syncGitButton();
  } else showTerminalPanel(true);
}

function updateTerminalButtons() {
  const busy = termPanel.running;
  $('term-run').hidden = busy;
  $('term-stop').hidden = !busy;
  $('term-stop').disabled = busy && termPanel.stopAsked;
  $('term-input').setAttribute('aria-busy', String(busy));
}

// Один запуск: строка команды, окно вывода и строка состояния.
function termAppendCommand(command, admin) {
  const log = $('term-log');
  const empty = log.querySelector('.term-empty');
  if (empty) empty.remove();
  const group = el('div', 'term-group');
  const head = el('div', 'term-cmd');
  head.append(el('span', 'term-sign', '$'));
  head.append(el('span', 'term-cmd-text', command));
  if (admin) head.append(el('span', 'term-badge', uiText('админ')));
  const out = el('pre', 'term-out');
  const status = el('div', 'term-status', uiText('выполняется…'));
  group.append(head, out, status);
  log.append(group);
  trimTerminalLog();
  scrollTerminalToEnd(true);
  return { group, out, status };
}

function trimTerminalLog() {
  const log = $('term-log');
  while (log.childElementCount > TERM_MAX_GROUPS) {
    const first = log.firstElementChild;
    termPanel.logChars = Math.max(0, termPanel.logChars - textLength(first));
    first.remove();
  }
  // Совсем длинный вывод одной команды тоже не должен копиться бесконечно.
  while (termPanel.logChars > TERM_MAX_CHARS && log.childElementCount > 1) {
    const first = log.firstElementChild;
    termPanel.logChars = Math.max(0, termPanel.logChars - textLength(first));
    first.remove();
  }
}

function textLength(node) {
  return node && node.textContent ? node.textContent.length : 0;
}

function scrollTerminalToEnd(force) {
  const log = $('term-log');
  const nearEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 48;
  if (force || nearEnd) log.scrollTop = log.scrollHeight;
}

// Очередная порция вывода команды. Чужие и уже законченные не принимаем.
function onTerminalOutput(msg) {
  if (!termPanel.running || msg.id !== termPanel.req || !termPanel.run) return;
  const run = termPanel.run;
  if (msg.data) {
    run.out.textContent += msg.data;
    termPanel.logChars += msg.data.length;
    scrollTerminalToEnd(false);
    trimTerminalLog();
  }
  if (msg.error) {
    run.status.textContent = msg.error;
    run.status.classList.add('err');
  }
  if (!msg.done) return;
  termPanel.running = false;
  termPanel.req = '';
  termPanel.stopAsked = false;
  const code = Number(msg.code || 0);
  if (!msg.error) {
    if (code === 0) {
      run.status.textContent = uiText('готово');
    } else {
      run.status.textContent = uiFormat`код ${code}`;
      run.status.classList.add('err');
    }
  }
  termPanel.run = null;
  updateTerminalButtons();
  $('term-input').focus();
}

// Сервер не принял команду (нет агента, пустая строка): панель так и говорит.
function onTerminalError(id, error) {
  if (!termPanel.running || id !== termPanel.req) return false;
  termPanel.running = false;
  termPanel.req = '';
  termPanel.stopAsked = false;
  if (termPanel.run) {
    termPanel.run.status.textContent = error;
    termPanel.run.status.classList.add('err');
  }
  termPanel.run = null;
  updateTerminalButtons();
  return true;
}

function runTerminal() {
  if (!selected || termPanel.running) return;
  const input = $('term-input');
  const command = input.value.trim();
  if (!command) {
    setHint(uiText('Введите команду.'));
    return;
  }
  const id = String(++cmdSeq);
  const admin = $('term-admin').checked;
  if (!send({ t: 'terminal_run', id, agent: selected.agent, session: selected.session, command, admin })) {
    setHint(uiText('Нет связи с сервером: команда не отправлена.'));
    return;
  }
  termPanel.running = true;
  termPanel.req = id;
  termPanel.stopAsked = false;
  termPanel.run = termAppendCommand(command, admin);
  termPanel.history.push(command);
  termPanel.hist = termPanel.history.length;
  termPanel.draft = '';
  input.value = '';
  updateTerminalButtons();
  setHint('');
}

function stopTerminal() {
  if (!termPanel.running || termPanel.stopAsked) return;
  if (!send({ t: 'terminal_stop', agent: termPanel.agent, id: termPanel.req })) {
    setHint(uiText('Нет связи с сервером: остановить команду нельзя.'));
    return;
  }
  termPanel.stopAsked = true;
  updateTerminalButtons();
}

// Стрелки в строке ввода листают историю команд, как в терминале.
function onTerminalInputKey(e) {
  if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
  if (!termPanel.history.length) return;
  e.preventDefault();
  const input = $('term-input');
  if (e.key === 'ArrowUp') {
    if (termPanel.hist >= termPanel.history.length) termPanel.draft = input.value;
    termPanel.hist = Math.max(0, termPanel.hist - 1);
    input.value = termPanel.history[termPanel.hist] || '';
  } else {
    if (termPanel.hist < termPanel.history.length) termPanel.hist += 1;
    input.value = termPanel.hist >= termPanel.history.length
      ? termPanel.draft
      : termPanel.history[termPanel.hist] || '';
  }
  // Каретка в конец: команда целиком перед глазами.
  input.setSelectionRange(input.value.length, input.value.length);
}

function clearTerminalOutput() {
  $('term-log').replaceChildren();
  termPanel.logChars = 0;
  renderTerminalEmpty();
}

// ------------------------------------------------------------ события

$('term-btn').addEventListener('click', toggleTerminalPanel);
$('term-close').addEventListener('click', () => hideTerminalPanel(true));
$('term-clear').addEventListener('click', clearTerminalOutput);
$('term-form').addEventListener('submit', (e) => {
  e.preventDefault();
  runTerminal();
});
$('term-stop').addEventListener('click', stopTerminal);
$('term-input').addEventListener('keydown', onTerminalInputKey);
$('term-admin').addEventListener('change', () => {
  termPanel.adminUntil = Date.now() + 3000;
  saveTerminalState();
});
$('term-resize').addEventListener('pointerdown', startTerminalResize);
$('term-resize').addEventListener('keydown', onTerminalResizeKey);
$('term-resize').addEventListener('dblclick', () => {
  applyTerminalHeight(0);
  saveTerminalState();
});

window.addEventListener('resize', () => {
  if (!termPanel.shown) return;
  if (termPanel.height) setTerminalHeight(termPanel.height, false);
  syncTerminalResize();
});

// Esc закрывает панель терминала первой: она ниже панели Git. Гити-панель
// (см. app.git.js) при открытом терминале Esc пропускает.
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (!termPanel.shown || bottomTab !== 'term') return;
  if (document.querySelector('dialog[open]')) return;
  if (!$('favorites-menu').hidden || !$('session-menu').hidden || !$('settings-menu').hidden) return;
  if (fileTab || filesPanel.shown) return;
  // Esc из строки ввода сначала просто возвращает фокус, не закрывая панель.
  if (document.activeElement === $('term-input')) {
    $('term-input').blur();
    return;
  }
  hideTerminalPanel(true);
});

// Сессию закрыли: вывод к ней больше не относится. Идущую команду просим
// остановить: её вывод больше некуда показать, а процесс не должен висеть.
function resetTerminalView() {
  if (termPanel.running && termPanel.req) {
    send({ t: 'terminal_stop', agent: termPanel.agent, id: termPanel.req });
  }
  termPanel.pending = null;
  termPanel.agent = '';
  termPanel.session = '';
  termPanel.shown = false;
  syncBottomPanels();
  syncTerminalResize();
  syncTerminalButton();
  resetTerminalOutput();
}

// После переподключения прежний вывод потерян: сервер снял ожидание команды
// вместе с соединением. Так и говорим, вместо «выполняется…» навсегда.
function reloadTerminalOnReconnect() {
  if (!termPanel.shown) return;
  syncTerminalCwd();
  if (termPanel.running && termPanel.run) {
    termPanel.run.status.textContent = uiText('связь прервалась: вывод команды потерян');
    termPanel.run.status.classList.add('err');
    termPanel.running = false;
    termPanel.req = '';
    termPanel.run = null;
    updateTerminalButtons();
  }
}
