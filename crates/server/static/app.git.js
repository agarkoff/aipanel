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
  // Подробности выбранного коммита: панель справа от истории, как в IDEA.
  detail: null,
  detailHash: '',
  detailReq: '',
  detailTimer: null,
  detailLoading: false,
  detailError: '',
  detailOpen: false, // на телефоне панель накрывает список — открыта ли она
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
  clearGitDetail();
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
  // На телефоне панель при следующем открытии снова показывает список, а не
  // подробности прошлого коммита.
  gitPanel.detailOpen = false;
  renderGitDetail();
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
  if (gitPanel.error) {
    // Историю не прочитали: и подробностям прежнего коммита места нет.
    gitPanel.focus = '';
    clearGitDetail();
  } else {
    // Выбор переживает обновление, если коммит на месте; иначе — HEAD, как в
    // IDEA: справа сразу видно подробности верхнего коммита.
    const known = gitPanel.focus && gitPanel.commits.some((c) => String(c.hash) === gitPanel.focus);
    gitPanel.focus = known ? gitPanel.focus : String((gitPanel.commits[0] || {}).hash || '');
    if (gitPanel.focus) loadGitDetail(gitPanel.focus);
    else clearGitDetail();
  }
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
  gitPanel.focus = '';
  clearGitDetail();
  renderGitList();
  return true;
}

// ------------------------------------------------------------ подробности

// Подробности выбранного коммита просим у агента: он читает их тем же git в
// каталоге сессии. Выбор строки — это и есть «показать коммит».
function loadGitDetail(hash) {
  if (!hash || !gitPanel.agent || !gitPanel.session) return;
  const id = String(++cmdSeq);
  clearTimeout(gitPanel.detailTimer);
  gitPanel.detailReq = id;
  gitPanel.detailHash = hash;
  gitPanel.detail = null;
  gitPanel.detailError = '';
  gitPanel.detailLoading = true;
  gitPanel.detailTimer = setTimeout(() => {
    if (gitPanel.detailReq !== id) return;
    gitPanel.detailReq = '';
    gitPanel.detailLoading = false;
    gitPanel.detailError = 'Агент не ответил.';
    renderGitDetail();
  }, GIT_TIMEOUT);
  if (!send({ t: 'commit', id, agent: gitPanel.agent, session: gitPanel.session, hash })) {
    clearTimeout(gitPanel.detailTimer);
    gitPanel.detailTimer = null;
    gitPanel.detailReq = '';
    gitPanel.detailLoading = false;
    gitPanel.detailError = 'Нет соединения с панелью.';
  }
  renderGitDetail();
}

function onCommit(msg) {
  if (!gitPanel.detailReq || msg.id !== gitPanel.detailReq) return false;
  clearTimeout(gitPanel.detailTimer);
  gitPanel.detailTimer = null;
  gitPanel.detailReq = '';
  gitPanel.detailLoading = false;
  gitPanel.detailError = msg.error || '';
  gitPanel.detail = msg.commit || null;
  // Ответ мог прийти на коммит, который уже сменили стрелками.
  if (gitPanel.detail && String(gitPanel.detail.hash) !== gitPanel.detailHash) {
    gitPanel.detail = null;
    if (!gitPanel.detailError) gitPanel.detailError = 'Ответ пришёл на другой коммит.';
  }
  renderGitDetail();
  return true;
}

function onCommitError(id, error) {
  if (!gitPanel.detailReq || id !== gitPanel.detailReq) return false;
  clearTimeout(gitPanel.detailTimer);
  gitPanel.detailTimer = null;
  gitPanel.detailReq = '';
  gitPanel.detailLoading = false;
  gitPanel.detailError = error || 'Не удалось прочитать коммит.';
  renderGitDetail();
  return true;
}

function clearGitDetail() {
  clearTimeout(gitPanel.detailTimer);
  gitPanel.detailTimer = null;
  gitPanel.detailReq = '';
  gitPanel.detailHash = '';
  gitPanel.detail = null;
  gitPanel.detailError = '';
  gitPanel.detailLoading = false;
  gitPanel.detailOpen = false;
  renderGitDetail();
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
  markGitFocus();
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
    // На телефоне нажатие раскрывает подробности поверх списка.
    gitPanel.detailOpen = true;
    markGitFocus();
    row.focus();
    loadGitDetail(hash);
  });
  row.addEventListener('focus', () => {
    // Фокус без нажатия (Tab, стрелки) тоже показывает коммит. Уже загруженный
    // не перезапрашиваем: фокус ставится и программно, после нажатия.
    if (gitPanel.focus === hash && gitPanel.detailHash === hash) return;
    gitPanel.focus = hash;
    markGitFocus();
    loadGitDetail(hash);
  });
  return row;
}

// ------------------------------------------------------------ панель коммита

function fileWord(n) {
  const tail = n % 100;
  if (tail >= 11 && tail <= 14) return 'файлов';
  if (n % 10 === 1) return 'файл';
  if (n % 10 >= 2 && n % 10 <= 4) return 'файла';
  return 'файлов';
}

const GIT_STATUS_WORDS = {
  A: 'добавлен',
  M: 'изменён',
  D: 'удалён',
  R: 'переименован',
  C: 'скопирован',
  T: 'сменился тип',
  U: 'конфликт',
};

// Панель справа от истории. На компьютере она занимает своё место, пока выбран
// коммит; на телефоне накрывает список и открывается нажатием на строку.
function renderGitDetail() {
  const box = $('git-detail');
  const on = Boolean(gitPanel.detailHash) && gitPanel.focus === gitPanel.detailHash;
  const shown = on && (wideScreen() || gitPanel.detailOpen);
  box.hidden = !shown;
  if (!shown) return;
  const commit = gitPanel.detail;
  $('git-detail-title').textContent = (commit && commit.short) || gitPanel.detailHash.slice(0, 7);
  const body = $('git-detail-body');
  if (gitPanel.detailLoading) {
    body.replaceChildren(el('div', 'git-note', 'Загрузка коммита…'));
    return;
  }
  if (gitPanel.detailError) {
    body.replaceChildren(el('div', 'git-note error', gitPanel.detailError));
    return;
  }
  if (!commit) {
    body.replaceChildren(el('div', 'git-note', 'Выберите коммит.'));
    return;
  }
  body.replaceChildren(renderCommitDetail(commit));
}

function renderCommitDetail(commit) {
  const box = el('div', 'git-detail-inner');
  box.append(el('h3', 'git-detail-subject', commit.subject || '(без темы)'));
  if (Array.isArray(commit.refs) && commit.refs.length) {
    const refs = el('div', 'git-refs git-detail-refs');
    for (const ref of commit.refs) refs.append(el('span', 'git-ref', String(ref)));
    box.append(refs);
  }

  const meta = el('dl', 'git-detail-meta');
  const row = (label, value, code) => {
    const line = el('div', 'git-detail-row');
    line.append(el('dt', 'git-detail-label', label));
    const dd = el('dd', 'git-detail-value');
    if (code) dd.append(el('code', 'git-detail-hash', value));
    else dd.textContent = value;
    line.append(dd);
    return line;
  };
  const author = [commit.author, commit.email ? `<${commit.email}>` : '']
    .filter(Boolean)
    .join(' ');
  if (author) meta.append(row('Автор', author));
  if (commit.ts) meta.append(row('Дата', new Date(commit.ts).toLocaleString()));
  meta.append(row('Хеш', commit.hash || '', true));
  box.append(meta);

  // Сообщение целиком: тема уже стоит заголовком, ниже — остальное.
  if (commit.body) box.append(el('pre', 'git-detail-message', commit.body));

  const files = Array.isArray(commit.files) ? commit.files : [];
  const head = el('div', 'git-files-head');
  head.append(el('span', 'git-files-title', `${files.length} ${fileWord(files.length)}`));
  if (commit.additions) head.append(el('span', 'git-file-stat add', `+${commit.additions}`));
  if (commit.deletions) head.append(el('span', 'git-file-stat del', `−${commit.deletions}`));
  box.append(head);

  if (!files.length) {
    box.append(el('div', 'git-note', 'В коммите нет изменённых файлов.'));
  } else {
    const list = el('div', 'git-files');
    list.setAttribute('role', 'list');
    for (const file of files) list.append(renderCommitFile(file));
    box.append(list);
  }
  if (commit.files_truncated) box.append(el('div', 'git-note', 'Показаны не все файлы.'));
  return box;
}

function renderCommitFile(file) {
  const status = String(file.status || '?');
  const row = el('div', 'git-file');
  row.setAttribute('role', 'listitem');
  const mark = el('span', `git-file-status st-${status.toLowerCase()}`, status);
  mark.title = GIT_STATUS_WORDS[status] || status;
  row.append(mark);

  const where = el('span', 'git-file-path');
  if (file.orig && file.orig !== file.path) {
    where.append(el('span', 'git-file-orig', String(file.orig)));
    where.append(el('span', 'git-file-arrow', '→'));
    where.append(el('span', 'git-file-new', String(file.path)));
    row.title = `${file.orig} → ${file.path}`;
  } else {
    where.textContent = file.path || '';
    row.title = file.path || '';
  }
  row.append(where);

  const stat = el('span', 'git-file-stat');
  if (file.binary) {
    stat.append(el('span', 'git-file-bin', 'двоичный'));
  } else {
    if (file.additions) stat.append(el('span', 'add', `+${file.additions}`));
    if (file.deletions) stat.append(el('span', 'del', `−${file.deletions}`));
    if (!file.additions && !file.deletions) stat.append(el('span', 'git-file-bin', '0'));
  }
  row.append(stat);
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
// На телефоне подробности накрывают список: сначала возврат к истории.
$('git-detail-back').addEventListener('click', () => {
  gitPanel.detailOpen = false;
  renderGitDetail();
});
// Ширина окна решает, стоит панель подробностей рядом со списком или накрывает
// его: при повороте телефона её видимость пересчитывается.
window.addEventListener('resize', () => {
  if (gitPanel.shown) renderGitDetail();
});

// Esc закрывает панель, если её не закрывает что-то другое: диалог, меню,
// лента подагента или панель файлов.
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (document.querySelector('dialog[open]')) return;
  if (!$('favorites-menu').hidden || !$('session-menu').hidden) return;
  if (fileTab || filesPanel.shown) return;
  // На телефоне открытые подробности закрываются раньше самой панели Git.
  if (gitPanel.shown && gitPanel.detailOpen && !wideScreen()) {
    gitPanel.detailOpen = false;
    renderGitDetail();
    return;
  }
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
  clearGitDetail();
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
