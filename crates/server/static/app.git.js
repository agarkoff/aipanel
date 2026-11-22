'use strict';

// Нижняя панель Git открытой сессии — как окно Git в IDEA: история коммитов
// текущей ветки. Читает её агент на машине сессии, когда панель открывают:
// история в частый опрос сессий не входит. Открытость панели помнит агент
// (`git.json`), поэтому она стоит одинаково во всех браузерах и на всех
// устройствах.

const GIT_TIMEOUT = 15000;

const gitPanel = {
  stateAgent: '', // агент, чьё состояние уже применили
  synced: false,
  agent: '', // агент открытой сессии
  session: '',
  shown: false,
  loading: false,
  loaded: false,
  branch: '',
  commits: [],
  error: '',
  req: '', // id текущего запроса истории
  timer: null,
  focus: '',
};

function gitStateOf(agentName) {
  const agent = agents.find((a) => a.name === agentName);
  return agent && agent.git ? agent.git : null;
}

// Кнопка в шапке: есть только у открытой сессии в git-репозитории. В обычном
// каталоге истории нет, и кнопка не появляется — как в IDEA без репозитория.
function syncGitButton() {
  const cur = current();
  const on = Boolean(cur && cur.session.repo);
  $('git-btn').hidden = !on;
  $('git-btn').setAttribute('aria-expanded', String(on && gitPanel.shown));
  $('git-btn').classList.toggle('on', on && gitPanel.shown);
  if (!on && gitPanel.shown) hideGitPanel(false);
}

// Состояние панели из списка агентов. Первый раз для агента панель открывается
// так, как её оставили на компьютере; дальше чужая вкладка её не распахивает.
function applyGitAgents() {
  syncGitButton();
  if (!selected) return;
  const state = gitStateOf(selected.agent);
  if (!state) return;
  const first = !gitPanel.synced || gitPanel.stateAgent !== selected.agent;
  gitPanel.stateAgent = selected.agent;
  gitPanel.synced = true;
  const cur = current();
  const repo = Boolean(cur && cur.session.repo);
  if (first && state.open && repo) {
    // На телефоне панель не открывается сама: место ленты там дороже.
    if (wideScreen()) showGitPanel(false);
  }
}

function saveGitState() {
  send({ t: 'git_state_set', open: gitPanel.shown });
}

// Сессия открыта или сменилась: у неё свой репозиторий и своя история.
function syncGitSession() {
  if (!selected) return false;
  if (gitPanel.agent === selected.agent && gitPanel.session === selected.session) return false;
  clearTimeout(gitPanel.timer);
  gitPanel.timer = null;
  gitPanel.req = '';
  gitPanel.agent = selected.agent;
  gitPanel.session = selected.session;
  gitPanel.branch = '';
  gitPanel.commits = [];
  gitPanel.error = '';
  gitPanel.loading = false;
  gitPanel.loaded = false;
  gitPanel.focus = '';
  $('git-body').replaceChildren();
  renderGitTitle();
  return true;
}

function showGitPanel(sync) {
  if (!selected) return;
  const cur = current();
  if (!cur || !cur.session.repo) return;
  syncGitSession();
  gitPanel.shown = true;
  $('git-view').hidden = false;
  syncGitButton();
  // Открытие панели — повод прочитать историю заново: пока её не показывали,
  // в репозитории могли появиться коммиты.
  loadCommits();
  if (sync) saveGitState();
}

function hideGitPanel(sync) {
  if (!gitPanel.shown) return;
  gitPanel.shown = false;
  $('git-view').hidden = true;
  syncGitButton();
  if (sync) saveGitState();
}

function toggleGitPanel() {
  if (gitPanel.shown) hideGitPanel(true);
  else showGitPanel(true);
}

function loadCommits() {
  if (!gitPanel.agent || !gitPanel.session) return;
  const id = String(++cmdSeq);
  clearTimeout(gitPanel.timer);
  gitPanel.req = id;
  gitPanel.loading = true;
  gitPanel.error = '';
  gitPanel.timer = setTimeout(() => {
    if (gitPanel.req !== id) return;
    gitPanel.req = '';
    gitPanel.loading = false;
    gitPanel.error = 'Агент не ответил.';
    renderGitList();
  }, GIT_TIMEOUT);
  if (!send({ t: 'commits', id, agent: gitPanel.agent, session: gitPanel.session })) {
    clearTimeout(gitPanel.timer);
    gitPanel.timer = null;
    gitPanel.req = '';
    gitPanel.loading = false;
    gitPanel.error = 'Нет соединения с панелью.';
  }
  renderGitList();
}

function onCommits(msg) {
  if (!gitPanel.req || msg.id !== gitPanel.req) return false;
  clearTimeout(gitPanel.timer);
  gitPanel.timer = null;
  gitPanel.req = '';
  gitPanel.loading = false;
  gitPanel.error = msg.error || '';
  gitPanel.loaded = !msg.error;
  gitPanel.commits = Array.isArray(msg.commits) ? msg.commits : [];
  if (msg.branch) gitPanel.branch = msg.branch;
  gitPanel.focus = '';
  renderGitList();
  return true;
}

// Команда не дошла до агента (нет в сети): ответ приходит как ошибка сервера.
function onCommitsError(id, error) {
  if (!gitPanel.req || id !== gitPanel.req) return false;
  clearTimeout(gitPanel.timer);
  gitPanel.timer = null;
  gitPanel.req = '';
  gitPanel.loading = false;
  gitPanel.error = error || 'Не удалось прочитать историю.';
  renderGitList();
  return true;
}

// ------------------------------------------------------------ отрисовка

function commitWord(n) {
  const tail = n % 100;
  if (tail >= 11 && tail <= 14) return 'коммитов';
  if (n % 10 === 1) return 'коммит';
  if (n % 10 >= 2 && n % 10 <= 4) return 'коммита';
  return 'коммитов';
}

function renderGitTitle() {
  const cur = current();
  const repo = cur ? cur.session.repo : null;
  const branch = gitPanel.branch || (repo && repo.branch) || '';
  $('git-branch').textContent = branch;
  $('git-branch').title = branch;
  const parts = [];
  if (!gitPanel.loading && !gitPanel.error && gitPanel.commits.length) {
    parts.push(`${gitPanel.commits.length} ${commitWord(gitPanel.commits.length)}`);
  }
  $('git-meta').textContent = parts.join(' · ');
}

function gitRows() {
  return [...$('git-body').querySelectorAll('.git-commit')];
}

function gitRow(hash) {
  return gitRows().find((row) => row.dataset.hash === hash) || null;
}

function renderGitList() {
  if (!gitPanel.shown) return;
  renderGitTitle();
  const box = $('git-body');
  const hadFocus = box.contains(document.activeElement);
  const focusHash = gitPanel.focus;
  box.replaceChildren();

  if (gitPanel.loading && !gitPanel.commits.length) {
    box.append(el('div', 'git-note', 'Загрузка истории…'));
  } else if (gitPanel.error) {
    box.append(el('div', 'git-note error', gitPanel.error));
  } else if (!gitPanel.commits.length) {
    box.append(el('div', 'git-note', gitPanel.loaded ? 'В репозитории нет коммитов.' : 'Загрузка истории…'));
  } else {
    gitPanel.commits.forEach((commit, i) => box.append(renderGitCommit(commit, i)));
  }

  if (!box.querySelector('.git-commit[tabindex="0"]')) {
    const first = box.querySelector('.git-commit');
    if (first) first.tabIndex = 0;
  }
  if (hadFocus) gitRow(focusHash)?.focus();
}

function renderGitCommit(commit, index) {
  const row = el('div', 'git-commit');
  const hash = String(commit.hash || '');
  const short = String(commit.short || hash.slice(0, 7));
  const focus = hash === gitPanel.focus || (!gitPanel.focus && index === 0);
  row.dataset.hash = hash;
  row.tabIndex = focus ? 0 : -1;
  row.setAttribute('role', 'listitem');
  const when = commit.ts ? new Date(commit.ts).toLocaleString() : '';
  row.title = [hash, commit.subject, commit.author, when].filter(Boolean).join('\n');

  // Строка — как в списке коммитов IDEA: в одну строку несколько колонок.
  // Тема с пометками веток занимает остаток ширины, автор, время и хеш стоят
  // колонками с постоянной шириной, поэтому строки выровнены друг под другом.
  const cell = el('span', 'git-subject-cell');
  cell.append(el('span', 'git-subject', commit.subject || '(без темы)'));
  if (Array.isArray(commit.refs) && commit.refs.length) {
    const refs = el('span', 'git-refs');
    for (const ref of commit.refs) refs.append(el('span', 'git-ref', String(ref)));
    cell.append(refs);
  }
  row.append(cell);

  const author = el('span', 'git-author', commit.author || '');
  row.append(author);
  if (commit.ts) {
    const time = el('time', 'git-when', ago(commit.ts));
    time.dateTime = new Date(commit.ts).toISOString();
    time.title = when;
    row.append(time);
  } else {
    row.append(el('span', 'git-when'));
  }
  row.append(el('code', 'git-hash', short));

  row.addEventListener('keydown', onGitKey);
  row.addEventListener('click', () => {
    gitPanel.focus = hash;
    markGitFocus();
    row.focus();
  });
  row.addEventListener('focus', () => {
    gitPanel.focus = hash;
    markGitFocus();
  });
  return row;
}

// Выделение строки: у списка нет выбора элемента, но фокус должен быть виден
// и не теряться при обновлении истории.
function markGitFocus() {
  for (const row of gitRows()) {
    const on = row.dataset.hash === gitPanel.focus;
    row.classList.toggle('current', on);
    row.tabIndex = on ? 0 : -1;
    if (on) row.setAttribute('aria-current', 'true');
    else row.removeAttribute('aria-current');
  }
}

function moveGitFocus(from, delta) {
  const rows = gitRows();
  const at = rows.findIndex((row) => row.dataset.hash === from);
  if (at < 0) return;
  const next = rows[Math.max(0, Math.min(rows.length - 1, at + delta))];
  if (!next) return;
  gitPanel.focus = next.dataset.hash;
  markGitFocus();
  next.focus();
}

function onGitKey(e) {
  const hash = e.currentTarget.dataset.hash;
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault();
    moveGitFocus(hash, e.key === 'ArrowDown' ? 1 : -1);
  } else if (e.key === 'Home' || e.key === 'End') {
    e.preventDefault();
    const rows = gitRows();
    const next = e.key === 'Home' ? rows[0] : rows[rows.length - 1];
    if (!next) return;
    gitPanel.focus = next.dataset.hash;
    markGitFocus();
    next.focus();
  }
}

// ------------------------------------------------------------ события

$('git-btn').addEventListener('click', toggleGitPanel);
$('git-refresh').addEventListener('click', loadCommits);
$('git-close').addEventListener('click', () => hideGitPanel(true));

// Esc закрывает панель, если её не закрывает что-то другое: диалог, меню,
// лента подагента или панель файлов.
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (document.querySelector('dialog[open]')) return;
  if (!$('favorites-menu').hidden || !$('session-menu').hidden) return;
  if (fileTab || filesPanel.shown) return;
  if (gitPanel.shown) hideGitPanel(true);
});

// Сессию закрыли: история к ней больше не относится.
function resetGitView() {
  clearTimeout(gitPanel.timer);
  gitPanel.timer = null;
  gitPanel.req = '';
  gitPanel.stateAgent = '';
  gitPanel.synced = false;
  gitPanel.agent = '';
  gitPanel.session = '';
  gitPanel.branch = '';
  gitPanel.commits = [];
  gitPanel.error = '';
  gitPanel.loading = false;
  gitPanel.loaded = false;
  gitPanel.focus = '';
  $('git-body').replaceChildren();
  $('git-branch').textContent = '';
  $('git-meta').textContent = '';
  gitPanel.shown = false;
  $('git-view').hidden = true;
  syncGitButton();
}

// После переподключения история могла измениться, а запрос — потеряться.
function reloadGitOnReconnect() {
  if (!gitPanel.shown) return;
  loadCommits();
}
