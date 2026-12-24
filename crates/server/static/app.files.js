'use strict';

// Правая панель файлов проекта открытой сессии — как окно проекта в IDEA.
// Дерево читает агент на машине сессии, поэтому пути здесь относительные: от
// каталога сессии. Без закрепа панель выезжает поверх ленты и уходит, когда
// файл открыли; с закрепом стоит колонкой справа. Открытые файлы — вкладки над
// лентой сессии, тем же способом, что и лента подагента.

// Сколько строк файла показывать: файл может быть и в сотни тысяч строк, а
// разметка каждой строки — это узел в документе.
const MAX_FILE_LINES = 20000;
const FILES_TIMEOUT = 15000;
// Картинку агент читает (а снимок с телефона ещё и пережимает в JPEG) дольше,
// чем текст, и сервер ждёт её до 20 секунд.
const IMAGE_TIMEOUT = 30000;

// Файлы, которые вкладка показывает рисунком, а не текстом. Содержимое у них
// двоичное, поэтому читает их не `read_file`, а `/api/image`: агент отдаёт
// готовые байты (фотографию iPhone — уже в JPEG).
const IMAGE_EXTS = [
  'png', 'jpg', 'jpeg', 'gif', 'webp', 'avif', 'bmp', 'ico', 'svg', 'heic', 'heif',
];

function fileExt(path) {
  const name = String(path || '');
  const dot = name.lastIndexOf('.');
  return dot < 0 ? '' : name.slice(dot + 1).toLowerCase();
}

function isImagePath(path) {
  return IMAGE_EXTS.includes(fileExt(path));
}

// SVG — и рисунок, и исходник: у такой вкладки виден переключатель вида.
function hasSourceView(path) {
  return fileExt(path) === 'svg';
}

// Markdown читается документом, а не строками исходника: разметку строит
// md.js — тот же, что у ленты и Release Notes. У таких вкладок два вида:
// «Чтение» (документ) и «Код» (исходник), у патча — «Патч».
const MD_EXTS = new Set(['md', 'markdown', 'mdx', 'mkd']);
function isMarkdownPath(path) {
  const base = baseName(String(path || '')).toLowerCase();
  const dot = base.lastIndexOf('.');
  return dot > 0 && MD_EXTS.has(base.slice(dot + 1));
}

// Состояние панели. `open` и `pinned` — то, что помнит агент (`files.json`);
// `shown` — видна ли панель сейчас в этом браузере. На телефоне панель не
// открывается сама: место ленты там дороже.
const filesPanel = {
  stateAgent: '', // агент, чьё состояние уже применили
  synced: false,
  agent: '', // агент открытой сессии
  session: '',
  root: '',
  shown: false,
  pinned: false,
  open: false,
  width: 0, // ширина панели; 0 — по умолчанию
  dragging: false, // тянут левый край панели
  expanded: new Set(),
  nodes: new Map(), // путь -> { entries, error, loading, timer }
  reqs: new Map(), // id команды -> { path, timer }
  focus: '',
  rev: '', // выбранная ветка; '' — рабочая копия
  branches: [], // ветки репозитория сессии
  remote: '', // адрес origin
  place: '', // «машина · каталог», когда веток нет
};

// Открытые вкладки: файл или дифф из коммита. Текст и готовая разметка
// остаются в вкладке, поэтому переключение не читает заново и не теряет
// прокрутку. У файла id — путь, у диффа — `diff:<хеш>:<путь>`.
const fileTabs = [];
let fileTab = ''; // id активной вкладки, '' — ничего не открыто
const fileReqs = new Map(); // id команды -> { path, agent, session, tab, timer }
const diffReqs = new Map(); // то же для патчей коммита
const commitFileReqs = new Map(); // то же для файлов из коммита
const defReqs = new Map(); // id команды -> { tab, word, line, commit, label, x, y, timer }
let diffMode = 'unified'; // 'unified' | 'split'
let defMenu = null; // открытый список объявлений
let defNoteTimer = null;
let branchReq = ''; // id запроса списка веток
let branchMenu = null; // открытый список веток

// Путь активного файла (для отметок в дереве): у диффа своего места в дереве нет.
function activeFilePath() {
  const tab = findFileTab(fileTab);
  return tab && tab.kind === 'file' ? tab.path : '';
}

// Системные значки типов файлов. В списке каталога приходит только ключ
// (`ext:rs`, `dir`), а картинка — один раз на ключ и на машину: дальше она
// лежит здесь и в дереве показывается из памяти. Ключ с именем агента:
// у разных машин значки разные.
const fileIcons = new Map(); // "агент\nключ" -> data URL
const iconPending = new Set(); // ключи, которые спросили, но ответа ещё нет
const iconMissing = new Set(); // ключи, которых у машины нет
const iconRequests = new Map(); // id команды -> { agent, keys, timer }
let iconAskTimer = null;

function wideScreen() {
  return window.matchMedia('(min-width: 1200px)').matches;
}

// Закреплённая панель — колонка только на широком экране: на узком её место
// занимает лента, и панель остаётся выезжающей.
function filesColumn() {
  return filesPanel.pinned && wideScreen();
}

// Панель закрывает ленту (выезжает поверх неё), а не стоит колонкой рядом.
function filesCoversFeed() {
  return filesPanel.shown && !filesColumn();
}

// Ширина панели: 0 — по умолчанию из стилей. Сохранённая ширина не должна
// оставить ленте меньше ~360 точек, а панели — места для дерева.
function filesWidthBounds() {
  const wrap = document.querySelector('.feed-wrap');
  const room = Math.max(0, (wrap ? wrap.clientWidth : 0) - 360);
  return { min: 180, max: Math.max(180, Math.min(640, room)) };
}

function applyFilesWidth(width) {
  let value = Number(width) > 0 ? Math.min(Math.round(Number(width)), 2000) : 0;
  const box = $('files-view');
  const phone = window.matchMedia('(max-width: 760px)').matches;
  if (value && filesPanel.shown) {
    const { min, max } = filesWidthBounds();
    value = Math.min(max, Math.max(min, value));
  }
  filesPanel.width = value;
  if (value && !phone) box.style.width = `${value}px`;
  else box.style.width = '';
  syncFilesSplit();
}

// Разделитель ширины виден только на компьютере: на телефоне панель занимает
// весь блок ленты и своего края не имеет.
function syncFilesSplit() {
  const split = $('files-resize');
  const shown = filesPanel.shown && !window.matchMedia('(max-width: 760px)').matches;
  split.hidden = !shown;
  if (shown) {
    split.setAttribute(
      'aria-valuenow',
      String(Math.round($('files-view').getBoundingClientRect().width)),
    );
  }
}

function setFilesWidth(width, save) {
  const { min, max } = filesWidthBounds();
  filesPanel.width = Math.round(Math.min(max, Math.max(min, width)));
  $('files-view').style.width = `${filesPanel.width}px`;
  syncFilesSplit();
  if (save) saveFilesState();
}

// Ширина тянется мышью за левый край: тянем влево — панель шире.
function startFilesResize(e) {
  if (e.button !== 0) return;
  const box = $('files-view');
  if (box.hidden) return;
  e.preventDefault();
  filesPanel.dragging = true;
  $('files-resize').classList.add('dragging');
  document.body.classList.add('files-resizing');
  const startX = e.clientX;
  const startWidth = box.getBoundingClientRect().width;
  const move = (ev) => setFilesWidth(startWidth - (ev.clientX - startX), false);
  const done = () => {
    filesPanel.dragging = false;
    $('files-resize').classList.remove('dragging');
    document.body.classList.remove('files-resizing');
    document.removeEventListener('pointermove', move);
    document.removeEventListener('pointerup', done);
    document.removeEventListener('pointercancel', done);
    saveFilesState();
  };
  document.addEventListener('pointermove', move);
  document.addEventListener('pointerup', done);
  document.addEventListener('pointercancel', done);
}

// С клавиатуры то же самое: стрелка влево — шире, вправо — уже.
function onFilesResizeKey(e) {
  if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
  e.preventDefault();
  const width = $('files-view').getBoundingClientRect().width;
  setFilesWidth(width + (e.key === 'ArrowLeft' ? 24 : -24), true);
}

function filesStateOf(agentName) {
  const agent = agents.find((a) => a.name === agentName);
  return agent && agent.files ? agent.files : null;
}

// Ширина панели у сессии: у каждой она своя.
function filesWidthOf(state, session) {
  const widths = Array.isArray(state.widths) ? state.widths : [];
  const own = widths.find((w) => w.session === session);
  return own ? own.width || 0 : 0;
}

// Кнопка в шапке: есть только у открытой сессии.
function syncFilesButton() {
  const on = Boolean(current());
  $('files-btn').hidden = !on;
  $('files-btn').setAttribute('aria-expanded', String(filesPanel.shown));
  $('files-btn').classList.toggle('on', filesPanel.shown);
}

// Состояние панели из списка агентов. Первый раз для агента панель
// открывается так, как её оставили (на компьютере), дальше закреп только
// подтягивается: открытие — действие этого браузера, и чужая вкладка не должна
// распахивать её посреди работы.
function applyFilesAgents() {
  syncFilesButton();
  if (!selected) return;
  const state = filesStateOf(selected.agent);
  if (!state) return;
  const first = !filesPanel.synced || filesPanel.stateAgent !== selected.agent;
  filesPanel.stateAgent = selected.agent;
  filesPanel.synced = true;
  filesPanel.pinned = Boolean(state.pinned);
  // Ширину панели помнит агент, причём у каждой сессии своя. Пока тянут край,
  // чужим значением её не перебиваем.
  if (!filesPanel.dragging) applyFilesWidth(filesWidthOf(state, selected.session));
  if (first) {
    filesPanel.open = Boolean(state.open);
    if (filesPanel.open && wideScreen()) showFilesPanel(false);
  }
  renderFilesPin();
  syncFilesLayout();
}

function saveFilesState() {
  filesPanel.open = filesPanel.shown;
  if (!selected) return;
  send({
    t: 'files_state_set',
    open: filesPanel.open,
    pinned: filesPanel.pinned,
    width: filesPanel.width,
    session: selected.session,
  });
}

function renderFilesPin() {
  const pin = $('files-pin');
  pin.setAttribute('aria-pressed', String(filesPanel.pinned));
  pin.title = filesPanel.pinned ? uiText('Открепить панель') : uiText('Закрепить панель');
  pin.setAttribute('aria-label', pin.title);
}

// Шапка панели: ветка с dashed-подчёркиванием и адрес удалённого (origin, а
// без него — первого). Если веток нет (не репозиторий или список ещё не
// пришёл), показываем «машина · каталог».
function renderFilesHead() {
  const chip = $('files-branch');
  const remote = $('files-remote');
  const current = filesPanel.branches.find((branch) => branch.current);
  const shown = filesPanel.rev || (current ? current.name : '');
  if (!shown) {
    chip.hidden = true;
    chip.textContent = '';
    remote.textContent = filesPanel.place || '';
    remote.title = filesPanel.place || '';
    return;
  }
  chip.hidden = false;
  chip.textContent = shown;
  chip.title = filesPanel.rev
    ? uiFormat`Показана ветка ${shown}; нажмите, чтобы выбрать другую`
    : uiFormat`Текущая ветка ${shown}; нажмите, чтобы посмотреть другую`;
  remote.textContent = shortRemote(filesPanel.remote);
  remote.title = filesPanel.remote || '';
}

function shortRemote(url) {
  let text = String(url || '').trim();
  if (!text) return '';
  text = text.replace(/^[a-z+]+:\/\//i, '').replace(/^[^@/]+@([^:]+):/, '$1/');
  text = text.replace(/\.git$/, '');
  return text.length > 48 ? `${text.slice(0, 47)}…` : text;
}

// Ветки спрашиваются при открытии панели: они не нужны, пока её не открыли.
function loadBranches() {
  if (!selected || !filesPanel.agent || !filesPanel.session) return;
  const id = String(++cmdSeq);
  branchReq = id;
  if (!send({ t: 'branches', id, agent: filesPanel.agent, session: filesPanel.session })) {
    branchReq = '';
  }
}

function onBranches(msg) {
  if (msg.id !== branchReq) return false;
  branchReq = '';
  if (msg.error) return true;
  filesPanel.remote = String(msg.remote || '');
  filesPanel.branches = Array.isArray(msg.branches) ? msg.branches : [];
  // Выбранной ветки больше нет — возвращаемся к рабочей копии.
  if (filesPanel.rev && !filesPanel.branches.some((branch) => branch.name === filesPanel.rev)) {
    filesPanel.rev = '';
    resetFilesTree();
    renderFilesTree();
    loadFilesDir('');
  }
  renderFilesHead();
  return true;
}

function onBranchesError(id) {
  if (id !== branchReq) return false;
  branchReq = '';
  return true;
}

function showBranchMenu() {
  closeDefMenu();
  closeBranchMenu();
  const menu = el('div', 'def-menu branch-menu');
  menu.id = 'files-branch-menu';
  menu.setAttribute('role', 'menu');
  const items = [
    { name: '', label: uiText('Рабочая копия'), current: !filesPanel.rev, remote: false },
  ].concat(
    filesPanel.branches.map((branch) => ({
      name: branch.name,
      label: branch.name,
      current: filesPanel.rev ? filesPanel.rev === branch.name : branch.current,
      remote: branch.remote,
    })),
  );
  for (const item of items) {
    const row = el('button', `def-item branch-item${item.current ? ' current' : ''}`);
    row.type = 'button';
    row.setAttribute('role', 'menuitem');
    row.append(el('span', 'def-name', item.label));
    if (item.remote) row.append(el('span', 'def-where', uiText('удалённая')));
    row.addEventListener('click', () => switchFilesRev(item.name));
    menu.append(row);
  }
  const rect = $('files-branch').getBoundingClientRect();
  document.body.append(menu);
  placeDefPopup(menu, rect.left, rect.bottom + 2);
  branchMenu = menu;
  menu.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeBranchMenu();
    }
  });
  menu.querySelector('.branch-item.current')?.focus();
}

function closeBranchMenu() {
  if (!branchMenu) return false;
  branchMenu.remove();
  branchMenu = null;
  return true;
}

// Переключение дерева на ветку: файлы читаются из её кончика, а не с диска.
function switchFilesRev(rev) {
  closeBranchMenu();
  rev = String(rev || '');
  if (filesPanel.rev === rev) return;
  filesPanel.rev = rev;
  resetFilesTree();
  renderFilesHead();
  renderFilesTree();
  loadFilesDir('');
  refreshFilesMarks();
}

// Файл из дерева: в режиме ветки открывается её версия (только для чтения).
function openProjectFile(path) {
  if (filesPanel.rev) {
    const branch = filesPanel.branches.find((item) => item.name === filesPanel.rev);
    if (branch) {
      openFileAtCommit(
        branch.hash,
        path,
        0,
        filesPanel.rev,
        filesPanel.agent,
        filesPanel.session,
      );
      return;
    }
  }
  openFile(path);
}

// Классы раскладки: закреп — отдельная колонка, открытый файл занимает ленту.
function syncFilesLayout() {
  const wrap = document.querySelector('.feed-wrap');
  if (!wrap) return;
  wrap.classList.toggle('files-open', filesPanel.shown);
  wrap.classList.toggle('files-pinned', filesPanel.shown && filesColumn());
  wrap.classList.toggle('file-open', Boolean(fileTab));
  $('app').classList.toggle('file-open', Boolean(fileTab));
  // Закреплённая колонка ленту не закрывает: закреп сообщения в ней остаётся.
  $('app').classList.toggle('files-cover', filesCoversFeed());
  // Сохранённая ширина не должна оставить ленте ноль места после смены окна.
  applyFilesWidth(filesPanel.width);
}

// Сессия открыта или сменилась: у неё свой каталог и своё дерево.
function syncFilesSession() {
  if (!selected) return false;
  if (filesPanel.agent === selected.agent && filesPanel.session === selected.session) return false;
  resetFilesTree();
  filesPanel.agent = selected.agent;
  filesPanel.session = selected.session;
  filesPanel.rev = '';
  filesPanel.branches = [];
  filesPanel.remote = '';
  const cur = current();
  const cwd = cur ? cur.session.cwd : '';
  filesPanel.root = cwd;
  filesPanel.place = cur ? placeFull(cur.session) : '';
  $('files-title').textContent = cwd ? baseName(cwd) : uiText('Проект');
  $('files-title').title = cwd;
  renderFilesHead();
  return true;
}

function showFilesPanel(sync) {
  if (!selected) return;
  syncFilesSession();
  filesPanel.shown = true;
  $('files-view').hidden = false;
  syncFilesLayout();
  syncFilesButton();
  renderFilesPin();
  loadBranches();
  renderFilesHead();
  renderFilesTree();
  loadFilesDir('');
  if (sync) saveFilesState();
}

function hideFilesPanel(sync) {
  if (!filesPanel.shown) return;
  filesPanel.shown = false;
  $('files-view').hidden = true;
  syncFilesLayout();
  syncFilesButton();
  renderFilesPin();
  if (sync) saveFilesState();
}

function toggleFilesPanel() {
  if (filesPanel.shown) hideFilesPanel(true);
  else showFilesPanel(true);
}

function toggleFilesPin() {
  filesPanel.pinned = !filesPanel.pinned;
  renderFilesPin();
  syncFilesLayout();
  saveFilesState();
}

// Дерево проекта: узлы грузятся при раскрытии, как в проводнике.
function filesNode(path) {
  let node = filesPanel.nodes.get(path);
  if (!node) {
    node = { entries: null, error: '', loading: false, timer: null };
    filesPanel.nodes.set(path, node);
  }
  return node;
}

function loadFilesDir(path) {
  const node = filesNode(path);
  if (node.loading || (node.entries && !node.error)) return;
  const agent = filesPanel.agent;
  const session = filesPanel.session;
  if (!agent || !session) return;
  const id = String(++cmdSeq);
  node.loading = true;
  node.error = '';
  // Запрос ставим до отправки: ответ (в тесте — моментальный) должен найти свой узел.
  const timer = setTimeout(() => {
    if (!filesPanel.reqs.has(id)) return;
    filesPanel.reqs.delete(id);
    const state = filesPanel.nodes.get(path);
    if (!state) return;
    state.loading = false;
    state.error = uiText('Агент не ответил.');
    renderFilesTree();
  }, FILES_TIMEOUT);
  filesPanel.reqs.set(id, { path, timer });
  if (!send({ t: 'files', id, agent, session, path, rev: filesPanel.rev })) {
    filesPanel.reqs.delete(id);
    clearTimeout(timer);
    node.loading = false;
    node.error = uiText('Нет соединения с панелью.');
    renderFilesTree();
    return;
  }
  renderFilesTree();
}

// Ответ агента на раскрытие папки: только тому узлу, который просил.
function onFilesResult(msg) {
  const req = filesPanel.reqs.get(msg.id);
  if (!req) return false;
  filesPanel.reqs.delete(msg.id);
  clearTimeout(req.timer);
  const node = filesPanel.nodes.get(req.path);
  if (!node) return true;
  node.entries = Array.isArray(msg.entries) ? msg.entries : [];
  node.truncated = Boolean(msg.truncated);
  node.error = msg.error || '';
  if (node.error) node.entries = null;
  node.loading = false;
  renderFilesTree();
  return true;
}

// Команда не дошла до агента (нет в сети): ответ приходит как ошибка сервера.
function onFilesError(id, error) {
  const req = filesPanel.reqs.get(id);
  if (!req) return false;
  filesPanel.reqs.delete(id);
  clearTimeout(req.timer);
  const node = filesPanel.nodes.get(req.path);
  if (node) {
    node.loading = false;
    node.entries = null;
    node.error = error || uiText('Не удалось прочитать папку.');
    renderFilesTree();
  }
  return true;
}

function resetFilesTree() {
  for (const req of filesPanel.reqs.values()) clearTimeout(req.timer);
  filesPanel.reqs.clear();
  for (const req of iconRequests.values()) clearTimeout(req.timer);
  iconRequests.clear();
  iconPending.clear();
  clearTimeout(iconAskTimer);
  iconAskTimer = null;
  filesPanel.nodes.clear();
  filesPanel.expanded.clear();
  filesPanel.focus = '';
}

// Обновление дерева: раскрытые папки закрываются — проще и честнее, чем
// перечитывать каждую ветку по очереди и показывать полупустое дерево.
function refreshFilesTree() {
  resetFilesTree();
  loadFilesDir('');
  renderFilesTree();
}

// ------------------------------------------------------------ отрисовка дерева

function filesRows() {
  return [...$('files-tree').querySelectorAll('.tree-row')];
}

function filesRow(path) {
  return filesRows().find((row) => row.dataset.path === path) || null;
}

function isFileOpened(path) {
  return fileTabs.some((tab) => tab.kind === 'file' && tab.path === path);
}

function fmtFileSize(bytes) {
  if (!bytes) return '';
  if (bytes < 1024) return uiFormat`${bytes} Б`;
  if (bytes < 1024 * 1024) return uiFormat`${Math.round(bytes / 1024)} КБ`;
  return uiFormat`${(bytes / (1024 * 1024)).toFixed(1)} МБ`;
}

function filesNote(text, depth, isError) {
  const note = el('div', isError ? 'tree-note error' : 'tree-note', text);
  note.style.paddingLeft = `${6 + depth * 14 + 18}px`;
  return note;
}

// ------------------------------------------------------------ значки файлов

function iconId(key) {
  return fileIconId(filesPanel.agent, key);
}
// Ключ значка общий для всех деревьев: одна и та же картинка на тип файла у
// разных агентов хранится отдельно.
function fileIconId(agent, key) {
  return `${agent}\n${key}`;
}

// Значок строки дерева: системный, если картинка уже пришла, иначе нарисованный.
// Панель Git переиспользует его для файлов коммита.
function fileIconSlot(agent, key, kind) {
  const slot = el('span', 'tree-icon-slot');
  slot.dataset.icon = fileIconId(agent, key);
  const url = fileIcons.get(slot.dataset.icon);
  if (url) slot.append(systemIcon(url));
  else slot.append(treeGlyph(kind));
  wantIcon(agent, key);
  return slot;
}

function filesIcon(entry) {
  return fileIconSlot(
    filesPanel.agent,
    entry.icon || (entry.dir ? 'dir' : 'file'),
    entry.dir ? 'folder' : 'file',
  );
}

function systemIcon(url) {
  const img = document.createElement('img');
  img.className = 'tree-icon system';
  img.src = url;
  img.width = 16;
  img.height = 16;
  img.alt = '';
  img.draggable = false;
  return img;
}

// Спрашиваем только те ключи, которых в кеше нет. Ключи не повторяются ни
// между раскрытиями папок, ни при обновлении дерева: картинка одна на тип.
function wantIcons(entries, agent = filesPanel.agent) {
  if (!entries || !entries.length) return;
  for (const entry of entries) {
    wantIcon(agent, entry.icon);
  }
}

function wantIcon(agent, key) {
  if (!agent || !key) return;
  const id = fileIconId(agent, key);
  if (fileIcons.has(id) || iconPending.has(id) || iconMissing.has(id)) return;
  iconPending.add(id);
  askIcons();
}

// Ответы приходят пачками по MAX_FILE_ICONS ключей; ключи в пачке — одного
// агента, поэтому и имя машины у них общее. Панель Git просит значки для своей
// машины, панель файлов — для своей: группируем очередь по агенту.
function askIcons() {
  if (iconAskTimer) return;
  iconAskTimer = setTimeout(() => {
    iconAskTimer = null;
    const groups = new Map();
    for (const id of iconPending) {
      const sep = id.indexOf('\n');
      if (sep <= 0) continue;
      const agent = id.slice(0, sep);
      const key = id.slice(sep + 1);
      if (!groups.has(agent)) groups.set(agent, []);
      groups.get(agent).push(key);
    }
    for (const [agent, keys] of groups) {
      for (let i = 0; i < keys.length; i += 100) {
        const chunk = keys.slice(i, i + 100);
        const id = String(++cmdSeq);
        const ids = chunk.map((key) => fileIconId(agent, key));
        const timer = setTimeout(() => {
          // Ответа нет — не держим ключи вечно: следующий показ дерева спросит снова.
          if (!iconRequests.has(id)) return;
          iconRequests.delete(id);
          for (const key of ids) iconPending.delete(key);
        }, FILES_TIMEOUT);
        iconRequests.set(id, { agent, keys: ids, timer });
        if (!send({ t: 'file_icons', id, agent, keys: chunk })) {
          clearTimeout(timer);
          iconRequests.delete(id);
          for (const key of ids) iconPending.delete(key);
        }
      }
    }
  }, 30);
}

function onFileIcons(msg) {
  const req = iconRequests.get(msg.id);
  if (!req) return false;
  iconRequests.delete(msg.id);
  clearTimeout(req.timer);
  const got = new Set();
  for (const icon of msg.icons || []) {
    if (!icon || !icon.key || !icon.data) continue;
    const id = fileIconId(req.agent, icon.key);
    got.add(id);
    fileIcons.set(id, `data:image/png;base64,${icon.data}`);
  }
  for (const id of req.keys) {
    iconPending.delete(id);
    // Машина значок не дала (не Windows или такого типа нет) — не переспрашиваем.
    if (!got.has(id)) iconMissing.add(id);
  }
  applyFileIcons();
  return true;
}

// Команда не дошла до агента: ключи освобождаем, но «нет значка» не решаем —
// при следующем показе дерева попробуем снова.
function onFileIconsError(id) {
  const req = iconRequests.get(id);
  if (!req) return false;
  iconRequests.delete(id);
  clearTimeout(req.timer);
  for (const key of req.keys) iconPending.delete(key);
  return true;
}

// Картинки пришли после отрисовки: меняем нарисованный значок на системный
// на месте, не пересобирая дерево и не трогая фокус.
function applyFileIcons() {
  // Деревьев два: панель файлов и файлы коммита в панели Git — значки общие.
  for (const slot of document.querySelectorAll('.tree-icon-slot')) {
    const url = fileIcons.get(slot.dataset.icon);
    if (!url || slot.querySelector('img')) continue;
    slot.replaceChildren(systemIcon(url));
  }
}

function renderFilesEntry(entry, depth) {
  const open = entry.dir && filesPanel.expanded.has(entry.path);
  const state = entry.dir ? filesNode(entry.path) : null;
  const nodeEl = el('div', open ? 'tree-node open' : 'tree-node');

  const row = el('div', 'tree-row');
  row.style.paddingLeft = `${6 + depth * 14}px`;
  row.dataset.path = entry.path;
  row.dataset.dir = entry.dir ? '1' : '';
  const openPath = activeFilePath();
  const current = entry.path === openPath;
  const focus = entry.path === (filesPanel.focus || openPath);
  row.tabIndex = focus ? 0 : -1;
  row.setAttribute('role', 'treeitem');
  row.setAttribute('aria-level', String(depth + 1));
  if (entry.dir) row.setAttribute('aria-expanded', String(open));
  if (current) {
    row.classList.add('current');
    row.setAttribute('aria-selected', 'true');
  }
  if (!entry.dir && isFileOpened(entry.path)) row.classList.add('opened');
  row.title = entry.dir ? entry.path : `${entry.path}\n${fmtFileSize(entry.size)}`;

  // Папка без детей: агент говорит об этом заранее, а раскрытая папка может
  // оказаться пустой. Треугольник такому узлу не нужен, но его место остаётся,
  // чтобы строки соседей не съезжали.
  const blank = Boolean(entry.dir) && (entry.empty === true || Boolean(state && state.entries && !state.entries.length));
  const twist = el('span', blank ? 'tree-twist blank' : 'tree-twist');
  twist.setAttribute('aria-hidden', 'true');
  if (entry.dir && !blank) {
    const chevron = document.createElementNS(SVG_NS, 'svg');
    chevron.setAttribute('viewBox', '0 0 16 16');
    chevron.setAttribute('width', '12');
    chevron.setAttribute('height', '12');
    const path = document.createElementNS(SVG_NS, 'path');
    path.setAttribute('d', 'M6 4l4 4-4 4');
    path.setAttribute('fill', 'none');
    path.setAttribute('stroke', 'currentColor');
    path.setAttribute('stroke-width', '1.4');
    path.setAttribute('stroke-linecap', 'round');
    path.setAttribute('stroke-linejoin', 'round');
    chevron.append(path);
    twist.append(chevron);
  }

  row.append(twist, filesIcon(entry), el('span', 'tree-name', entry.name));
  if (!entry.dir && entry.size) row.append(el('span', 'file-size', fmtFileSize(entry.size)));
  row.addEventListener('click', () => {
    filesPanel.focus = entry.path;
    if (entry.dir) toggleFilesDir(entry.path);
    else openProjectFile(entry.path);
  });
  row.addEventListener('keydown', onFilesKey);
  nodeEl.append(row);

  if (open) {
    const children = el('div', 'tree-children');
    if (!state || (state.loading && !state.entries && !state.error)) {
      children.append(filesNote(uiText('Загрузка…'), depth + 1));
    } else if (state.error) {
      children.append(filesNote(state.error, depth + 1, true));
    } else if (state.entries) {
      for (const child of state.entries) children.append(renderFilesEntry(child, depth + 1));
      if (state.truncated) children.append(filesNote(uiFormat`Показаны первые ${state.entries.length} элементов. Список неполный.`, depth + 1));
      wantIcons(state.entries);
    }
    nodeEl.append(children);
  }
  return nodeEl;
}

function renderFilesTree() {
  const box = $('files-tree');
  if (!filesPanel.shown) return;
  const hadFocus = box.contains(document.activeElement);
  const focusPath = filesPanel.focus || activeFilePath();
  box.replaceChildren();

  const root = filesPanel.nodes.get('');
  if (!root || (root.loading && !root.entries && !root.error)) {
    box.append(filesNote(uiText('Загрузка…'), 0));
  } else if (root.error) {
    box.append(filesNote(root.error, 0, true));
  } else if (!root.entries) {
    box.append(filesNote(uiText('Загрузка…'), 0));
  } else if (!root.entries.length) {
    box.append(filesNote(uiText('В проекте нет файлов.'), 0));
  } else {
    for (const entry of root.entries) box.append(renderFilesEntry(entry, 0));
    if (root.truncated) box.append(filesNote(uiFormat`Показаны первые ${root.entries.length} элементов. Список неполный.`, 0));
    wantIcons(root.entries);
  }

  if (!box.querySelector('.tree-row[tabindex="0"]')) {
    const first = box.querySelector('.tree-row');
    if (first) first.tabIndex = 0;
  }
  if (hadFocus) filesRow(focusPath)?.focus();
}

// Строку открытого файла видно в дереве: вкладки закрывают, а дерево остаётся.
function refreshFilesMarks() {
  for (const row of filesRows()) {
    const path = row.dataset.path;
    const openPath = activeFilePath();
    row.classList.toggle('current', path === openPath);
    row.classList.toggle('opened', isFileOpened(path));
    if (path === openPath) row.setAttribute('aria-selected', 'true');
    else row.removeAttribute('aria-selected');
  }
}

function toggleFilesDir(path, force) {
  const open = force === undefined ? !filesPanel.expanded.has(path) : force;
  const node = filesNode(path);
  filesPanel.focus = path;
  if (open) {
    filesPanel.expanded.add(path);
    // Раскрыли папку с ошибкой — пробуем прочитать её заново.
    if (node.error || (node.entries && !node.entries.length)) {
      node.error = '';
      node.entries = null;
    }
  } else {
    filesPanel.expanded.delete(path);
  }
  renderFilesTree();
  if (open) loadFilesDir(path);
  filesRow(path)?.focus();
}

function moveFilesFocus(from, delta) {
  const rows = filesRows();
  const at = rows.findIndex((row) => row.dataset.path === from);
  const next = rows[Math.max(0, Math.min(rows.length - 1, at + delta))];
  if (!next) return;
  filesPanel.focus = next.dataset.path;
  renderFilesTree();
  filesRow(next.dataset.path)?.focus();
}

function onFilesKey(e) {
  const path = e.currentTarget.dataset.path;
  const dir = e.currentTarget.dataset.dir === '1';
  if (e.key === 'ArrowDown') {
    e.preventDefault();
    moveFilesFocus(path, 1);
  } else if (e.key === 'ArrowUp') {
    e.preventDefault();
    moveFilesFocus(path, -1);
  } else if (e.key === 'Home') {
    e.preventDefault();
    const first = filesRows()[0];
    if (first) moveFilesFocus(first.dataset.path, 0);
  } else if (e.key === 'End') {
    e.preventDefault();
    const rows = filesRows();
    const last = rows[rows.length - 1];
    if (last) moveFilesFocus(last.dataset.path, 0);
  } else if (e.key === 'ArrowRight' && dir) {
    e.preventDefault();
    if (!filesPanel.expanded.has(path)) toggleFilesDir(path, true);
    else moveFilesFocus(path, 1);
  } else if (e.key === 'ArrowLeft') {
    if (dir && filesPanel.expanded.has(path)) {
      e.preventDefault();
      toggleFilesDir(path, false);
      return;
    }
    const cut = path.lastIndexOf('/');
    if (cut <= 0) return;
    e.preventDefault();
    const parent = path.slice(0, cut);
    filesPanel.focus = parent;
    renderFilesTree();
    filesRow(parent)?.focus();
  } else if (e.key === 'Enter' || e.key === ' ') {
    e.preventDefault();
    if (dir) toggleFilesDir(path);
    else openProjectFile(path);
  }
}

// ------------------------------------------------------------ вкладки файлов

function findFileTab(id) {
  return fileTabs.find((tab) => tab.id === id) || null;
}

// Вкладка остаётся одна на файл, но показывает другую версию: сбрасываем её
// содержимое и отменяем запросы, которые были за него в полёте.
function resetTab(tab, next) {
  for (const [id, req] of fileReqs) {
    if (req.tab !== tab) continue;
    clearTimeout(req.timer);
    fileReqs.delete(id);
  }
  for (const [id, req] of commitFileReqs) {
    if (req.tab !== tab) continue;
    clearTimeout(req.timer);
    commitFileReqs.delete(id);
  }
  releaseTabImage(tab);
  Object.assign(tab, {
    id: next.id,
    kind: next.kind,
    path: next.path,
    hash: next.hash || '',
    base: next.base || '',
    label: next.label || '',
    orig: next.orig || '',
    name: baseName(next.path),
    agent: next.agent,
    session: next.session,
    text: '',
    size: 0,
    truncated: false,
    error: '',
    loading: false,
    loaded: false,
    box: null,
    scroll: 0,
    find: null,
    ...docState(next.path),
    ...diffState(),
    image: next.image === undefined ? isImagePath(next.path) : Boolean(next.image),
    status: next.status || '',
    imgUrl: '',
    imgSeq: tab.imgSeq || 0,
  });
}

// Поля вкладки для чтения документа. У файла и снимка коммита текст уже
// приходит целиком, у патча новый файл читается отдельно (`commit_file`):
// строк патча для документа мало — ему нужен файл этой версии.
function docState(path) {
  return {
    view: isMarkdownPath(path) ? 'read' : 'code',
    readText: '',
    readTruncated: false,
    readError: '',
    readLoading: false,
    readLoaded: false,
    readBox: null,
    readScroll: 0,
    // Документ патча встаёт на первую правку один раз: дальше место чтения
    // помнит человек, и возвращаться к правке при каждом показе незачем.
    readPlaced: false,
  };
}

// Поля патча, которыми раскрывают скрытые куски: git оставляет вокруг правки
// три строки, остальное прячет, а стрелки в колонке номеров показывают их
// снова. Строк в патче нет — их читает `commit_file` из файла этой версии.
function diffState() {
  return {
    expand: new Map(), // ключ куска -> { up, down }: сколько строк раскрыто
    fillLines: null, // строки файла версии; null — ещё не просили
    fillSide: '', // 'new' — файл после правки, 'old' — до неё
    fillTotal: 0, // сколько в нём строк: по хвосту видно, где конец файла
    fillAsked: false,
    fillLoading: false,
    fillError: '',
    fillQueue: [], // нажатия стрелок, которые ждут текст файла
  };
}

function openFile(path) {
  if (!selected || !filesPanel.session) return;
  // Лента подагента и файл занимают одно и то же место: одну панель закрываем.
  if (subDrawer) closeSubDrawer();
  let tab = findFileTab(path);
  if (!tab) {
    tab = {
      id: path,
      kind: 'file',
      path,
      name: baseName(path),
      agent: filesPanel.agent,
      session: filesPanel.session,
      text: '',
      size: 0,
      truncated: false,
      error: '',
      loading: false,
      loaded: false,
      box: null,
      ...docState(path),
      // Рисунок показывается картинкой, пока у вкладки не выбран исходник.
      image: isImagePath(path),
      imgUrl: '', // готовые байты от агента, пока вкладка открыта
      imgSeq: 0, // номер запроса: ответ прежнего уже не нужен
      status: '',
    };
    fileTabs.push(tab);
  }
  fileTab = path;
  showFileView();
  renderFileTabs();
  renderFileBody();
  refreshFilesMarks();
  loadFileTab(tab);
  // Без закрепа панель уезжает: файл открыт, и место теперь у него.
  if (filesPanel.shown && !filesColumn()) hideFilesPanel(true);
}

// Содержимое вкладки: рисунок агент отдаёт байтами, текст — строкой.
function loadFileTab(tab) {
  if (tab.image) {
    if (tab.loading || tab.imgDone) return;
    if (tab.kind === 'diff') loadImageDiff(tab);
    else loadFileImage(tab);
    return;
  }
  if (tab.loaded || tab.loading) return;
  if (tab.kind === 'diff') loadDiff(tab);
  else if (tab.kind === 'snapshot') loadCommitFile(tab);
  else loadFileText(tab);
}

// Рисунок приходит из `/api/image` blob'ом: адрес проверен, а причину отказа
// (файла нет, агент не в сети) видно текстом, а не сломанной картинкой.
function fetchImage(url) {
  return fetch(url, { credentials: 'same-origin' }).then(async (response) => {
    if (!response.ok) {
      throw new Error((await response.text()).trim() || uiFormat`ошибка ${response.status}`);
    }
    return URL.createObjectURL(await response.blob());
  });
}

// Рисунок файла целиком: один кадр во всю панель.
function loadFileImage(tab) {
  const seq = (tab.imgSeq || 0) + 1;
  tab.imgSeq = seq;
  tab.loading = true;
  tab.error = '';
  tab.box = null;
  const finish = (error) => {
    if (tab.imgSeq !== seq) return;
    tab.loading = false;
    tab.imgDone = true;
    tab.error = error;
    tab.box = null;
    if (tab.id === fileTab) renderFileBody();
  };
  // Снимок с телефона агент декодирует и сжимает на месте: это дольше, чем
  // прочитать скриншот, поэтому времени на ответ больше.
  const timer = setTimeout(() => finish(uiText('Агент не ответил.')), IMAGE_TIMEOUT);
  fetchImage(fileImageUrl(tab))
    .then((url) => {
      clearTimeout(timer);
      if (tab.imgSeq !== seq) {
        URL.revokeObjectURL(url);
        return;
      }
      if (tab.imgUrl) URL.revokeObjectURL(tab.imgUrl);
      tab.imgUrl = url;
      finish('');
    })
    .catch((e) => {
      clearTimeout(timer);
      finish(uiFormat`Не удалось показать рисунок: ${e.message}`);
    });
  if (tab.id === fileTab) renderFileBody();
}

// Дифф рисунка: слева версия до правки (родитель коммита), справа — после.
// У нового файла пары нет, у удалённого — тоже: тогда показывается один кадр.
function loadImageDiff(tab) {
  const seq = (tab.imgSeq || 0) + 1;
  tab.imgSeq = seq;
  tab.loading = true;
  tab.error = '';
  tab.imgError = '';
  tab.oldError = '';
  tab.box = null;
  const oldPath = tab.orig || tab.path;
  const jobs = [];
  if (tab.status !== 'D') {
    jobs.push(
      fetchImage(imageUrl(tab, tab.path, tab.hash)).then(
        (url) => {
          if (tab.imgSeq !== seq) URL.revokeObjectURL(url);
          else tab.imgUrl = url;
        },
        (e) => {
          if (tab.imgSeq === seq) tab.imgError = e.message;
        },
      ),
    );
  }
  if (tab.status !== 'A') {
    // Версия до правки: у общего диффа выбора это начало диапазона, у одного
    // коммита — его родитель.
    jobs.push(
      fetchImage(imageUrl(tab, oldPath, tab.base || `${tab.hash}^`)).then(
        (url) => {
          if (tab.imgSeq !== seq) URL.revokeObjectURL(url);
          else tab.oldUrl = url;
        },
        (e) => {
          if (tab.imgSeq === seq) tab.oldError = e.message;
        },
      ),
    );
  }
  const finish = () => {
    if (tab.imgSeq !== seq) return;
    tab.loading = false;
    tab.imgDone = true;
    tab.box = null;
    if (tab.id === fileTab) renderFileBody();
  };
  const timer = setTimeout(finish, IMAGE_TIMEOUT);
  Promise.allSettled(jobs).then(() => {
    clearTimeout(timer);
    finish();
  });
  if (tab.id === fileTab) renderFileBody();
}

// Адрес рисунка: пустой `rev` — файл рабочей копии проекта (точный путь, не
// поиск по концу пути), иначе файл из дерева коммита; `rev` с `^` — версия до
// правки.
function imageUrl(tab, path, rev) {
  const query = new URLSearchParams({ agent: tab.agent, session: tab.session, path });
  if (rev) query.set('rev', rev);
  else query.set('exact', 'true');
  return `/api/image?${query}`;
}

function fileImageUrl(tab) {
  return imageUrl(tab, tab.path, tab.kind === 'snapshot' ? tab.hash : '');
}

// Запрос прежнего рисунка больше не нужен, а готовые object URL освобождаются:
// иначе при переходе по вкладкам память браузера копила бы целые картинки.
function releaseTabImage(tab) {
  tab.imgSeq = (tab.imgSeq || 0) + 1;
  if (tab.imgUrl) URL.revokeObjectURL(tab.imgUrl);
  if (tab.oldUrl) URL.revokeObjectURL(tab.oldUrl);
  tab.imgUrl = '';
  tab.oldUrl = '';
  tab.imgDone = false;
  tab.imgError = '';
  tab.oldError = '';
}

function loadFileText(tab) {
  const id = String(++cmdSeq);
  tab.loading = true;
  tab.error = '';
  const timer = setTimeout(() => {
    if (!fileReqs.has(id)) return;
    fileReqs.delete(id);
    tab.loading = false;
    tab.error = uiText('Агент не ответил.');
    if (tab.id === fileTab) renderFileBody();
  }, FILES_TIMEOUT);
  fileReqs.set(id, { path: tab.path, agent: tab.agent, session: tab.session, tab, timer });
  if (!send({ t: 'read_file', id, agent: tab.agent, session: tab.session, path: tab.path })) {
    fileReqs.delete(id);
    clearTimeout(timer);
    tab.loading = false;
    tab.error = uiText('Нет соединения с панелью.');
    if (tab.id === fileTab) renderFileBody();
    return;
  }
  if (tab.id === fileTab) renderFileBody();
}

function onFileText(msg) {
  const req = fileReqs.get(msg.id);
  if (!req) return false;
  fileReqs.delete(msg.id);
  clearTimeout(req.timer);
  const tab = req.tab;
  if (findFileTab(tab.path) !== tab) return true;
  tab.loading = false;
  tab.error = msg.error || '';
  tab.text = msg.error ? '' : String(msg.text || '');
  tab.size = Number(msg.size) || 0;
  tab.truncated = Boolean(msg.truncated);
  tab.loaded = !msg.error;
  if (tab.id === fileTab) renderFileBody();
  return true;
}

function onFileTextError(id, error) {
  const req = fileReqs.get(id);
  if (!req) return false;
  fileReqs.delete(id);
  clearTimeout(req.timer);
  const tab = req.tab;
  if (findFileTab(tab.path) !== tab) return true;
  tab.loading = false;
  tab.error = error || uiText('Не удалось прочитать файл.');
  if (tab.id === fileTab) renderFileBody();
  return true;
}

// Вкладка диффа из коммита: id включает хеш, поэтому один и тот же файл из
// разных коммитов — разные вкладки, как в IDEA. У общего диффа нескольких
// коммитов в id входит и начало диапазона.
function diffTabId(hash, path, base = '') {
  return base ? `range:${base}..${hash}:${path}` : `commit:${hash}:${path}`;
}

function openFileDiff(info) {
  if (!selected) return;
  if (subDrawer) closeSubDrawer();
  // У коммита и файла одна вкладка на путь: из неё переходят к определению и
  // обратно к патчу, а не открывают вторую с тем же коммитом в имени.
  const base = info.base || '';
  const id = diffTabId(info.hash, info.path, base);
  let tab = findFileTab(id);
  const image = Boolean(info.image);
  if (tab && tab.kind === 'snapshot') {
    resetTab(tab, {
      id,
      kind: 'diff',
      path: info.path,
      hash: info.hash,
      base,
      label: info.label || info.short || String(info.hash).slice(0, 7),
      agent: info.agent,
      session: info.session,
      orig: info.orig || '',
      image,
      status: info.status || '',
    });
  }
  if (!tab) {
    tab = {
      id,
      kind: 'diff',
      path: info.path,
      orig: info.orig || '',
      hash: info.hash,
      // Начало диапазона у общего диффа нескольких коммитов; пусто — один.
      base,
      short: info.short || String(info.hash).slice(0, 7),
      // Что писать в имени вкладки: HEAD, имя ветки или короткий хеш.
      label: info.label || info.short || String(info.hash).slice(0, 7),
      name: baseName(info.path),
      agent: info.agent,
      session: info.session,
      text: '',
      truncated: false,
      error: '',
      loading: false,
      loaded: false,
      box: null,
      ...docState(info.path),
      ...diffState(),
      // Рисунок патчем не покажешь: у него видно версию до и после правки.
      image,
      status: info.status || '',
      imgUrl: '',
      oldUrl: '',
      imgSeq: 0,
    };
    fileTabs.push(tab);
  }
  fileTab = id;
  showFileView();
  renderFileTabs();
  renderFileBody();
  loadFileTab(tab);
  // Без закрепа панель уезжает: дифф занимает место.
  if (filesPanel.shown && !filesColumn()) hideFilesPanel(true);
}

function loadDiff(tab) {
  const id = String(++cmdSeq);
  tab.loading = true;
  tab.error = '';
  const timer = setTimeout(() => {
    if (!diffReqs.has(id)) return;
    diffReqs.delete(id);
    tab.loading = false;
    tab.error = uiText('Агент не ответил.');
    if (tab.id === fileTab) renderFileBody();
  }, FILES_TIMEOUT);
  diffReqs.set(id, { tab, timer });
  if (
    !send({
      t: 'commit_diff',
      id,
      agent: tab.agent,
      session: tab.session,
      hash: tab.hash,
      base: tab.base || '',
      path: tab.path,
      orig: tab.orig,
    })
  ) {
    diffReqs.delete(id);
    clearTimeout(timer);
    tab.loading = false;
    tab.error = uiText('Нет соединения с панелью.');
    if (tab.id === fileTab) renderFileBody();
    return;
  }
  if (tab.id === fileTab) renderFileBody();
}

function onCommitDiff(msg) {
  const req = diffReqs.get(msg.id);
  if (!req) return false;
  diffReqs.delete(msg.id);
  clearTimeout(req.timer);
  const tab = req.tab;
  if (findFileTab(tab.id) !== tab) return true;
  tab.loading = false;
  tab.error = msg.error || '';
  tab.text = msg.error ? '' : String(msg.text || '');
  tab.truncated = Boolean(msg.truncated);
  tab.loaded = !msg.error;
  if (tab.id === fileTab) renderFileBody();
  return true;
}

function onCommitDiffError(id, error) {
  const req = diffReqs.get(id);
  if (!req) return false;
  diffReqs.delete(id);
  clearTimeout(req.timer);
  const tab = req.tab;
  if (findFileTab(tab.id) !== tab) return true;
  tab.loading = false;
  tab.error = error || uiText('Не удалось прочитать патч.');
  if (tab.id === fileTab) renderFileBody();
  return true;
}

// Файл из коммита — версия той ветки, по которой сделан клик в диффе, а не
// рабочая копия. Вкладка только для чтения, но по именам в ней тоже можно
// ходить к определениям — в той же версии.
function openFileAtCommit(hash, path, line, label, agent, session) {
  if (!selected || !hash || !path) return;
  const owner = {
    agent: agent || filesPanel.agent || (selected && selected.agent) || '',
    session: session || filesPanel.session || (selected && selected.session) || '',
  };
  if (!owner.agent || !owner.session) return;
  if (subDrawer) closeSubDrawer();
  const id = `commit:${hash}:${path}`;
  let tab = findFileTab(id);
  if (tab && tab.kind === 'diff') {
    // Тот же коммит и путь, но нужен файл: вкладка одна, меняется вид.
    resetTab(tab, {
      id,
      kind: 'snapshot',
      hash,
      path,
      label,
      agent: owner.agent,
      session: owner.session,
    });
  }
  if (!tab) {
    tab = {
      id,
      kind: 'snapshot',
      hash,
      path,
      label: label || String(hash).slice(0, 7),
      name: baseName(path),
      agent: owner.agent,
      session: owner.session,
      text: '',
      size: 0,
      truncated: false,
      error: '',
      loading: false,
      loaded: false,
      box: null,
      ...docState(path),
      image: isImagePath(path),
      imgUrl: '',
      imgSeq: 0,
      status: '',
    };
    fileTabs.push(tab);
  }
  fileTab = id;
  tab.gotoLine = Number(line) || 0;
  // Строка — это место в исходнике: документ её не показывает.
  if (tab.gotoLine) tab.view = 'code';
  showFileView();
  renderFileTabs();
  renderFileBody();
  loadFileTab(tab);
  if (filesPanel.shown && !filesColumn()) hideFilesPanel(true);
}

function loadCommitFile(tab) {
  const id = String(++cmdSeq);
  tab.loading = true;
  tab.error = '';
  const timer = setTimeout(() => {
    if (!commitFileReqs.has(id)) return;
    commitFileReqs.delete(id);
    tab.loading = false;
    tab.error = uiText('Агент не ответил.');
    if (tab.id === fileTab) renderFileBody();
  }, FILES_TIMEOUT);
  commitFileReqs.set(id, { tab, timer });
  if (!send({ t: 'commit_file', id, agent: tab.agent, session: tab.session, hash: tab.hash, path: tab.path })) {
    commitFileReqs.delete(id);
    clearTimeout(timer);
    tab.loading = false;
    tab.error = uiText('Нет соединения с панелью.');
    if (tab.id === fileTab) renderFileBody();
  }
}

// Новый файл версии для «Чтения» патча: тот же `commit_file`, что и у снимка,
// но текст ложится в отдельное поле — строки патча остаются на месте.
function loadDocText(tab) {
  if (tab.kind !== 'diff') return;
  const id = String(++cmdSeq);
  tab.readLoading = true;
  tab.readError = '';
  const timer = setTimeout(() => {
    if (!commitFileReqs.has(id)) return;
    commitFileReqs.delete(id);
    tab.readLoading = false;
    tab.readError = uiText('Агент не ответил.');
    if (tab.id === fileTab) renderFileBody();
  }, FILES_TIMEOUT);
  commitFileReqs.set(id, { tab, timer, read: true });
  if (!send({ t: 'commit_file', id, agent: tab.agent, session: tab.session, hash: tab.hash, path: tab.path })) {
    commitFileReqs.delete(id);
    clearTimeout(timer);
    tab.readLoading = false;
    tab.readError = uiText('Нет соединения с панелью.');
    if (tab.id === fileTab) renderFileBody();
  }
}

function onCommitFile(msg) {
  const req = commitFileReqs.get(msg.id);
  if (!req) return false;
  commitFileReqs.delete(msg.id);
  clearTimeout(req.timer);
  const tab = req.tab;
  if (findFileTab(tab.id) !== tab) return true;
  if (req.read) {
    tab.readLoading = false;
    tab.readError = msg.error || '';
    tab.readText = msg.error ? '' : String(msg.text || '');
    tab.readTruncated = Boolean(msg.truncated);
    tab.readLoaded = !msg.error;
    if (tab.id === fileTab) renderFileBody();
    return true;
  }
  if (req.fill) {
    onDiffFill(tab, msg);
    return true;
  }
  tab.loading = false;
  tab.error = msg.error || '';
  tab.text = msg.error ? '' : String(msg.text || '');
  tab.size = tab.text.length;
  tab.truncated = Boolean(msg.truncated);
  tab.loaded = !msg.error;
  if (tab.id === fileTab) renderFileBody();
  return true;
}

function onCommitFileError(id, error) {
  const req = commitFileReqs.get(id);
  if (!req) return false;
  commitFileReqs.delete(id);
  clearTimeout(req.timer);
  const tab = req.tab;
  if (findFileTab(tab.id) !== tab) return true;
  if (req.read) {
    tab.readLoading = false;
    tab.readError = error || uiText('Не удалось прочитать файл из коммита.');
    if (tab.id === fileTab) renderFileBody();
    return true;
  }
  if (req.fill) {
    tab.fillLoading = false;
    tab.fillError = error || uiText('Не удалось прочитать строки файла.');
    tab.fillQueue = [];
    if (tab.id === fileTab) renderFileBody();
    return true;
  }
  tab.loading = false;
  tab.error = error || uiText('Не удалось прочитать файл из коммита.');
  if (tab.id === fileTab) renderFileBody();
  return true;
}

function showFileView() {
  $('file-view').hidden = false;
  syncFilesLayout();
  renderHeader();
}

// Закрывает все вкладки: файлы относятся к сессии, как и её панель подагентов.
function closeFileView(sync) {
  for (const tab of fileTabs) releaseTabImage(tab);
  clearFileRequests();
  fileTabs.length = 0;
  fileTab = '';
  $('file-tabs').replaceChildren();
  $('file-modes').replaceChildren();
  $('file-head').hidden = true;
  $('file-body').replaceChildren();
  $('file-find').hidden = true;
  $('file-find-input').value = '';
  $('file-find-count').textContent = '';
  $('file-meta').textContent = '';
  $('file-meta').hidden = true;
  $('file-view').hidden = true;
  syncFilesLayout();
  if (sync !== false) renderHeader();
  refreshFilesMarks();
}

function clearFileRequests() {
  for (const req of fileReqs.values()) clearTimeout(req.timer);
  fileReqs.clear();
  for (const req of diffReqs.values()) clearTimeout(req.timer);
  diffReqs.clear();
  for (const req of commitFileReqs.values()) clearTimeout(req.timer);
  commitFileReqs.clear();
  for (const req of defReqs.values()) clearTimeout(req.timer);
  defReqs.clear();
  closeDefMenu();
}

// Вкладку закрыли: соседняя становится активной, а последняя возвращает к
// сессии — её вкладка в полосе остаётся.
function closeFileTab(id) {
  const at = fileTabs.findIndex((tab) => tab.id === id);
  if (at < 0) return;
  const closing = fileTabs[at];
  releaseTabImage(closing);
  for (const [reqId, req] of fileReqs) {
    if (req.tab !== closing) continue;
    clearTimeout(req.timer);
    fileReqs.delete(reqId);
  }
  for (const [reqId, req] of diffReqs) {
    if (req.tab !== closing) continue;
    clearTimeout(req.timer);
    diffReqs.delete(reqId);
  }
  for (const [reqId, req] of commitFileReqs) {
    if (req.tab !== closing) continue;
    clearTimeout(req.timer);
    commitFileReqs.delete(reqId);
  }
  for (const [reqId, req] of defReqs) {
    if (req.tab !== closing) continue;
    clearTimeout(req.timer);
    defReqs.delete(reqId);
  }
  fileTabs.splice(at, 1);
  if (fileTab === id) {
    const next = fileTabs[Math.min(at, fileTabs.length - 1)];
    fileTab = next ? next.id : '';
  }
  renderFileTabs();
  renderFileBody();
  syncFilesLayout();
  refreshFilesMarks();
  // Шапка, вкладки и поле ввода зависят от того, что открыто: вкладка файла
  // поле не прячет, а панель подагента прячет.
  renderHeader();
}

// Сессия — первая вкладка полосы: она активна, когда файл или дифф не открыт.
function activateSessionTab() {
  if (!fileTabs.length || fileTab === '') return;
  fileTab = '';
  renderFileTabs();
  renderFileBody();
  syncFilesLayout();
  refreshFilesMarks();
  renderHeader();
}

function renderFileTabs() {
  const box = $('file-tabs');
  const modes = $('file-modes');
  const head = $('file-head');
  head.hidden = fileTabs.length === 0;
  box.replaceChildren();
  modes.replaceChildren();
  const active = findFileTab(fileTab);
  $('file-close').hidden = !active;
  if (!fileTabs.length) {
    syncFileFindBar(null);
    return;
  }

  // Сессия — первая вкладка, без крестика: к переписке возвращаются ею.
  const sessionOn = !active;
  const session = el('div', sessionOn ? 'file-tab file-tab-session active' : 'file-tab file-tab-session');
  session.setAttribute('role', 'tab');
  session.setAttribute('aria-selected', String(sessionOn));
  session.tabIndex = sessionOn ? 0 : -1;
  session.dataset.id = '';
  session.title = uiText('Сессия');
  session.append(el('span', 'file-tab-name', uiText('Сессия')));
  session.addEventListener('click', activateSessionTab);
  session.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      activateSessionTab();
    }
  });
  box.append(session);

  for (const tab of fileTabs) {
    const on = tab.id === fileTab;
    const row = el('div', on ? 'file-tab active' : 'file-tab');
    row.setAttribute('role', 'tab');
    row.setAttribute('aria-selected', String(on));
    row.tabIndex = on ? 0 : -1;
    row.title = tab.kind === 'file' ? tab.path : `${tab.hash} · ${tab.path}`;
    row.dataset.id = tab.id;
    // У диффа и файла из коммита ссылка на коммит стоит в имени вкладки.
    const title = tab.kind === 'file' ? tab.name : `${tab.name} · ${tab.label}`;
    row.append(el('span', 'file-tab-name', title));
    const close = el('button', 'file-tab-x');
    close.type = 'button';
    close.setAttribute('aria-label', uiFormat`Закрыть ${tab.name}`);
    close.title = uiText('Закрыть вкладку');
    close.append(icon(['M4.5 4.5l5 5', 'M9.5 4.5l-5 5']));
    close.addEventListener('click', (e) => {
      e.stopPropagation();
      closeFileTab(tab.id);
    });
    row.append(close);
    row.addEventListener('click', () => activateFileTab(tab.id));
    row.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        activateFileTab(tab.id);
      } else if (e.key === 'Delete' || e.key === 'Backspace') {
        e.preventDefault();
        closeFileTab(tab.id);
      }
    });
    box.append(row);
  }

  // Вид вкладки: у Markdown — документ или исходник, у патча — документ,
  // строки патча и ещё раскладка строк (unified / side-by-side).
  if (active && isMarkdownPath(active.path)) {
    for (const [view, label] of [
      ['read', uiText('Чтение')],
      ['code', active.kind === 'diff' ? uiText('Патч') : uiText('Код')],
    ]) {
      const button = el('button', `file-mode-btn${active.view === view ? ' on' : ''}`, label);
      button.type = 'button';
      button.setAttribute('aria-pressed', String(active.view === view));
      button.title = view === 'read'
        ? uiText('Читать документом')
        : active.kind === 'diff'
          ? uiText('Показать строки патча')
          : uiText('Показать исходник');
      button.addEventListener('click', () => setFileView(active, view));
      modes.append(button);
    }
  }

  // Раскладка патча — только когда видны его строки: у рисунка их нет вовсе,
  // у Markdown их прячет «Чтение».
  if (
    active &&
    active.kind === 'diff' &&
    !active.image &&
    !(isMarkdownPath(active.path) && active.view === 'read')
  ) {
    for (const [mode, label] of [
      ['unified', 'Unified'],
      ['split', 'Side-by-side'],
    ]) {
      const button = el('button', `file-mode-btn${diffMode === mode ? ' on' : ''}`, label);
      button.type = 'button';
      button.setAttribute('aria-pressed', String(diffMode === mode));
      button.addEventListener('click', () => {
        if (diffMode === mode) return;
        diffMode = mode;
        active.box = null;
        renderFileTabs();
        if (active.id === fileTab) renderFileBody();
      });
      modes.append(button);
    }
  }

  // SVG — и рисунок, и текст: переключатель стоит там же, где вид патча.
  if (active && active.kind !== 'diff' && hasSourceView(active.path)) {
    for (const [shown, label] of [
      [true, uiText('Рисунок')],
      [false, uiText('Исходник')],
    ]) {
      const button = el(
        'button',
        `file-mode-btn${Boolean(active.image) === shown ? ' on' : ''}`,
        label,
      );
      button.type = 'button';
      button.setAttribute('aria-pressed', String(Boolean(active.image) === shown));
      button.addEventListener('click', () => {
        if (Boolean(active.image) === shown) return;
        active.image = shown;
        active.box = null;
        active.error = '';
        renderFileTabs();
        if (active.id === fileTab) renderFileBody();
        loadFileTab(active);
      });
      modes.append(button);
    }
  }
  syncFileFindBar(active);
}

// Вид вкладки меняется на месте: у патча в «Чтении» догружается файл версии.
function setFileView(tab, view) {
  if (tab.view === view) return;
  tab.view = view;
  if (view === 'read' && tab.kind === 'diff' && !tab.readLoaded && !tab.readLoading) loadDocText(tab);
  renderFileTabs();
  if (tab.id === fileTab) renderFileBody();
}

function activateFileTab(id) {
  if (fileTab === id) return;
  fileTab = id;
  renderFileTabs();
  renderFileBody();
  syncFilesLayout();
  refreshFilesMarks();
  renderHeader();
}

// Содержимое вкладки: у файла — путь и размер строкой сверху, у диффа — патч
// с номерами строк (хеш стоит в имени вкладки, отдельной строки нет).
// Разметка каждой вкладки живёт в её собственном узле — переключение вкладок
// не пересобирает её и не теряет место чтения.
function renderFileBody() {
  const tab = findFileTab(fileTab);
  const body = $('file-body');
  const meta = $('file-meta');
  $('file-view').hidden = !tab;
  if (!tab) {
    body.replaceChildren();
    meta.textContent = '';
    meta.hidden = true;
    syncFileFindBar(null);
    return;
  }
  if (tab.kind === 'diff') {
    meta.textContent = '';
    meta.hidden = true;
  } else {
    meta.hidden = false;
    const parts = [tab.path];
    if (tab.image) {
      parts.push(uiText('рисунок'));
    } else if (tab.kind === 'file' && tab.size) {
      parts.push(tab.truncated ? uiFormat`${fmtFileSize(tab.size)}, показано начало` : fmtFileSize(tab.size));
    }
    meta.textContent = parts.join(' · ');
    meta.title = tab.path;
  }

  // «Чтение»: документ из текста вкладки, а у патча — из файла этой версии,
  // который читается отдельным запросом: строк патча для документа мало.
  const doc = isMarkdownPath(tab.path) && tab.view === 'read' && !tab.gotoLine;
  if (doc && (tab.kind === 'diff' || tab.loaded)) {
    if (tab.kind === 'diff' && (!tab.readLoaded || (!tab.loaded && !tab.error))) {
      if (!tab.readLoaded && !tab.readLoading && !tab.readError) loadDocText(tab);
      // Красное и зелёное в документе строятся по строкам патча, поэтому
      // документ ждёт и файл версии, и сам патч.
      const wait = !tab.readLoaded ? tab.readError || uiText('Загрузка документа…') : uiText('Загрузка патча…');
      body.replaceChildren(el('div', 'empty', wait));
      if (!tab.readLoaded && tab.readError) body.lastChild.classList.add('error');
      fileFindState(tab).matches = [];
      syncFileFindBar(tab);
      return;
    }
    if (!tab.readBox) tab.readBox = readBox(tab);
    body.replaceChildren(tab.readBox);
    // Ширину таблицы видно только после вставки в документ.
    renderMarkdown.fitTables(tab.readBox);
    // Патч открывается там же, где правка, а не с начала файла: длинный
    // документ иначе приходится листать до изменённого места.
    if (tab.kind === 'diff' && !tab.readPlaced) {
      tab.readPlaced = true;
      placeReadAtChange(tab);
    } else {
      tab.readBox.scrollTop = tab.readScroll || 0;
    }
    refreshFileFindView(tab);
    return;
  }

  // Готовность у рисунка своя: байты пришли от агента и лежат в object URL.
  const ready = tab.image ? Boolean(tab.imgDone) : tab.loaded;
  if (tab.loading || !ready) {
    const text = tab.image
      ? uiText('Загрузка рисунка…')
      : tab.kind === 'diff'
        ? uiText('Загрузка патча…')
        : tab.kind === 'snapshot'
          ? uiText('Загрузка файла из коммита…')
          : uiText('Загрузка файла…');
    body.replaceChildren(el('div', 'empty', tab.error || text));
    if (tab.error) body.lastChild.classList.add('error');
    fileFindState(tab).matches = [];
    syncFileFindBar(tab);
    return;
  }
  if (!tab.box) {
    if (tab.kind === 'diff') tab.box = tab.image ? imageDiffBox(tab) : diffBox(tab);
    else if (tab.image) tab.box = imageBox(tab);
    else tab.box = fileBox(tab);
    tab.scroll = 0;
  }
  body.replaceChildren(tab.box);
  tab.box.scrollTop = tab.scroll || 0;
  if (tab.kind === 'diff' && !tab.image) {
    applyDiffGoto(tab);
  } else if (tab.gotoLine && !tab.image) {
    scrollTabToLine(tab, tab.gotoLine);
    tab.gotoLine = 0;
  }
  if (tab.fromDiff) {
    tab.fromDiff = false;
    tab.box.classList.add('swap-in');
    setTimeout(() => tab.box.classList.remove('swap-in'), 320);
  }
  refreshFileFindView(tab);
}

// Документ Markdown: та же разметка, что у ленты, но без сжатия сообщения —
// ширину ограничивает страница, чтобы длинная строка оставалась читаемой.
function readBox(tab) {
  const box = el('div', 'file-read');
  const page = el('div', 'file-doc md');
  const text = tab.kind === 'diff' ? tab.readText : tab.text;
  const lines = String(text || '').split('\n');
  const cut = lines.length > MAX_FILE_LINES;
  // Блоки и их строки в исходнике: по ним видно, что изменил патч.
  const blocks = [];
  page.append(renderMarkdown(cut ? lines.slice(0, MAX_FILE_LINES).join('\n') : String(text || ''), {
    ...docOptions(tab),
    onBlock: (node, first, last) => blocks.push({ node, first, last }),
  }));
  if (tab.kind === 'diff') paintDocDiff(page, blocks, tab);
  if (cut) {
    page.append(el('div', 'file-cut', uiFormat`Показаны первые ${MAX_FILE_LINES} строк из ${lines.length}.`));
  } else if (tab.kind === 'diff' ? tab.readTruncated : tab.truncated) {
    page.append(el('div', 'file-cut', uiText('Документ показан не целиком: файл длиннее 512 КБ.')));
  }
  box.append(page);
  box.addEventListener('scroll', () => {
    tab.readScroll = box.scrollTop;
  });
  return box;
}

// Первая правка документа патча — у верха окна чтения, с запасом строк
// контекста: так патч показывает изменённое место, а не файл с начала.
function placeReadAtChange(tab) {
  const box = tab.readBox;
  const first = box && box.querySelector('.doc-del, .doc-add');
  if (!first) return;
  const top = first.getBoundingClientRect().top - box.getBoundingClientRect().top;
  // Четверть окна над правкой — контекст, ради которого читают документ.
  const margin = Math.min(120, Math.round(box.clientHeight / 4));
  box.scrollTop = Math.max(0, box.scrollTop + top - margin);
  tab.readScroll = box.scrollTop;
}

// Изменения документа по строкам патча: номера добавленных строк нового файла
// и удалённые куски. Полный старый файл не нужен — патч уже лежит во вкладке.
function diffDocChanges(rows) {
  const added = new Set();
  const removed = [];
  let run = null;
  // Номер строки нового файла, у которой стоит следующая удалённая строка.
  let at = 0;
  const flush = () => {
    if (run) {
      removed.push(run);
      run = null;
    }
  };
  for (const row of rows) {
    if (row.kind === 'hunk') {
      flush();
      const m = /\+(\d+)/.exec(row.text);
      if (m) at = Number(m[1]);
    } else if (row.kind === 'add') {
      added.add(row.newNo);
      at = row.newNo + 1;
      flush();
    } else if (row.kind === 'del') {
      if (!run) run = { at, lines: [] };
      run.lines.push(row.text);
    } else if (row.kind === 'ctx') {
      at = row.newNo + 1;
      flush();
    } else {
      flush();
    }
  }
  flush();
  return { added, removed };
}

// Таблица блока разметки и её тело — для правок внутри таблицы построчно.
function blockTable(block) {
  if (!block.node.classList.contains('table-wrap')) return null;
  const table = block.node.querySelector('table');
  const tbody = table && table.querySelector('tbody');
  return tbody ? { table, tbody } : null;
}

// Удалённые строки таблицы встают красными строками в ту же таблицу нового
// документа — на своё место по номерам строк, а не абзацем с вертикальными
// чертами перед ней.
function insertRemovedRows(block, run, opts) {
  const found = blockTable(block);
  if (!found) return false;
  const heads = [...found.table.querySelectorAll('thead th')];
  const rows = renderMarkdown.tableRows(run.lines, heads.length, opts);
  if (!rows) return false;
  const labels = heads.map((th) => th.textContent.trim());
  const at = [...found.tbody.rows].find((tr) => tr.srcLine >= run.at) || null;
  for (const row of rows) {
    row.className = 'doc-del';
    [...row.cells].forEach((cell, k) => {
      if (labels[k]) cell.dataset.label = labels[k];
    });
    found.tbody.insertBefore(row, at);
  }
  return true;
}

// Красное и зелёное в документе патча: изменённые блоки нового файла —
// зелёным, удалённые куски — красным на их месте в документе. Уровень —
// блок разметки: абзац, заголовок, список, таблица, блок кода. Исключение —
// таблица: строки в ней помечаются по одной и возвращаются на своё место.
function paintDocDiff(page, blocks, tab) {
  const rows = diffRows(tab.text);
  if (!rows.length) return;
  const changes = diffDocChanges(rows);
  const added = [...changes.added].sort((a, b) => a - b);
  let k = 0;
  for (const block of blocks) {
    while (k < added.length && added[k] < block.first) k += 1;
    const inside = [];
    while (k < added.length && added[k] <= block.last) inside.push(added[k++]);
    if (!inside.length) continue;
    const found = blockTable(block);
    const rowAt = found && new Map([...found.tbody.rows].map((tr) => [tr.srcLine, tr]));
    if (rowAt && inside.every((line) => rowAt.has(line))) {
      for (const line of inside) rowAt.get(line).classList.add('doc-add');
    } else {
      block.node.classList.add('doc-add');
    }
  }
  const opts = docOptions(tab);
  for (const run of changes.removed) {
    const target = blocks.find((block) => block.last >= run.at);
    const table = target && run.at >= target.first && blockTable(target) ? target : blocks.find(
      (block) => blockTable(block) && block.last + 1 === run.at,
    );
    if (table && insertRemovedRows(table, run, opts)) continue;
    const gone = el('div', 'doc-del');
    gone.append(renderMarkdown(run.lines.join('\n'), opts));
    // Удалённое стоит перед блоком, в котором оно было, — так же и в патче.
    if (target) target.node.before(gone);
    else page.append(gone);
  }
}

// Пути к картинкам документа — на машину агента, как в ленте. Картинка
// `img/x.png` в `docs/README.md` лежит рядом с документом, поэтому путь
// склеивается с его каталогом: искать по всему дереву не нужно.
function docOptions(tab) {
  const agent = agents.find((a) => a.name === tab.agent);
  return {
    localImage: (path) =>
      `/api/image?${new URLSearchParams({ agent: tab.agent, session: tab.session, path: docPath(tab.path, path) })}`,
    // На Windows путь с ведущим `/` (`/icon.svg`) — это путь сайта, а не файла.
    windows: !!agent && agent.os === 'windows',
  };
}

function docPath(base, rel) {
  const raw = String(rel || '').replace(/\\/g, '/');
  // Абсолютный путь, адрес сайта и `~` остаются как есть: их разбирает агент.
  if (/^(?:[A-Za-z]:|\/|~|[a-z][a-z0-9+.-]*:)/i.test(raw)) return raw;
  const cut = String(base || '').lastIndexOf('/');
  const parts = (cut > 0 ? base.slice(0, cut) : '').split('/').filter(Boolean);
  for (const part of raw.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') parts.pop();
    else parts.push(part);
  }
  return parts.join('/');
}

// Разметка файла: строка за строкой, с номерами и подсветкой по расширению.
function fileBox(tab) {
  const box = el('div', 'file-code');
  const lines = tab.text.split('\n');
  const shown = lines.length > MAX_FILE_LINES ? lines.slice(0, MAX_FILE_LINES) : lines;
  const width = String(shown.length).length;
  // Колонка номера одной ширины на весь файл: при переходе от 99 к 100 код
  // не сдвигается вправо.
  box.style.setProperty('--code-digits', String(width));
  const lang = Highlight.langOfPath(tab.path);
  const tokens = Highlight.lines(shown.join('\n'), lang);
  for (let i = 0; i < shown.length; i++) {
    const line = el('div', 'code-line');
    const num = el('span', 'code-num', String(i + 1).padStart(width, ' '));
    const text = el('span', 'code-text');
    text.append(tokens[i] || document.createDocumentFragment());
    line.append(num, text);
    box.append(line);
  }
  if (lines.length > MAX_FILE_LINES) {
    box.append(el('div', 'file-cut', uiFormat`Показаны первые ${MAX_FILE_LINES} строк из ${lines.length}.`));
  }
  box.addEventListener('scroll', () => {
    tab.scroll = box.scrollTop;
  });
  return box;
}

// Рисунок открывается целиком: щелчок по нему — тот же просмотр, что у снимка
// экрана (щипок, колесо, панорама), поэтому мелкий текст на схеме читается.
function imageBox(tab) {
  const box = el('div', 'file-image');
  box.append(imagePane(tab.imgUrl, '', tab.error, tab.name));
  box.addEventListener('scroll', () => {
    tab.scroll = box.scrollTop;
  });
  return box;
}

// Дифф рисунка: «Было» и «Стало» рядом, как две колонки патча. Кадр
// открывается тем же просмотром с увеличением, что и снимок экрана.
function imageDiffBox(tab) {
  const box = el('div', 'file-image-diff');
  const panes = [];
  if (tab.status !== 'A') {
    panes.push(imagePane(tab.oldUrl, uiText('Было'), tab.oldError, uiFormat`${tab.name} до правки`));
  }
  if (tab.status !== 'D') {
    panes.push(imagePane(tab.imgUrl, uiText('Стало'), tab.imgError, uiFormat`${tab.name} после правки`));
  }
  // У нового или удалённого файла пара не нужна: один кадр во всю ширину.
  if (panes.length < 2) box.classList.add('one');
  box.append(...panes);
  box.addEventListener('scroll', () => {
    tab.scroll = box.scrollTop;
  });
  return box;
}

// Один кадр: подпись сверху, картинка целиком и просмотр с увеличением по
// щелчку и Enter. Ошибка вместо картинки говорит, почему её нет.
function imagePane(url, label, error, alt) {
  const pane = el('div', 'file-image-pane');
  if (label) pane.append(el('div', 'file-image-label', label));
  if (!url) {
    pane.append(el('div', 'file-image-note', error || uiText('Загрузка рисунка…')));
    return pane;
  }
  const img = el('img', 'file-image-img');
  img.src = url;
  img.alt = alt || label;
  img.decoding = 'async';
  img.referrerPolicy = 'no-referrer';
  img.title = uiText('Открыть на весь экран');
  img.tabIndex = 0;
  const open = () => {
    if (typeof viewImage === 'function') viewImage(url, alt || label);
  };
  img.addEventListener('click', open);
  img.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      open();
    }
  });
  pane.append(img);
  return pane;
}

// ------------------------------------------------------------ дифф коммита

const MAX_DIFF_LINES = 4000;

// Патч в строки с номерами старого и нового файла. Заголовки `diff --git`,
// `index`, `---`/`+++` не нужны: путь и хеш уже стоят в шапке вкладки.
function diffRows(text) {
  const rows = [];
  let oldNo = 0;
  let newNo = 0;
  // Номер изменения: подряд идущие добавленные и удалённые строки — одно
  // изменение, контекст и заголовок хунка начинают следующее.
  let change = -1;
  let inChange = false;
  for (const raw of String(text || '').split('\n')) {
    if (!raw) continue;
    if (raw.startsWith('\\')) {
      inChange = false;
      rows.push({ kind: 'meta', text: raw });
      continue;
    }
    if (
      raw.startsWith('diff --git') ||
      raw.startsWith('index ') ||
      raw.startsWith('--- ') ||
      raw.startsWith('+++ ') ||
      raw.startsWith('new file mode') ||
      raw.startsWith('deleted file mode') ||
      raw.startsWith('old mode') ||
      raw.startsWith('new mode') ||
      raw.startsWith('similarity index') ||
      raw.startsWith('rename from') ||
      raw.startsWith('rename to')
    ) {
      inChange = false;
      continue;
    }
    if (raw.startsWith('@@')) {
      const m = raw.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/);
      const row = { kind: 'hunk', text: raw };
      if (m) {
        oldNo = Number(m[1]);
        newNo = Number(m[3]);
        // Номера и длина хунка нужны, чтобы найти куски, которые git спрятал:
        // в самом патче их содержимого нет.
        row.oldStart = oldNo;
        row.oldCount = m[2] === undefined ? 1 : Number(m[2]);
        row.newStart = newNo;
        row.newCount = m[4] === undefined ? 1 : Number(m[4]);
      }
      rows.push(row);
      inChange = false;
      continue;
    }
    if (raw.startsWith('+')) {
      if (!inChange) {
        change += 1;
        inChange = true;
      }
      rows.push({ kind: 'add', change, newNo, text: raw.slice(1) });
      newNo += 1;
      continue;
    }
    if (raw.startsWith('-')) {
      if (!inChange) {
        change += 1;
        inChange = true;
      }
      rows.push({ kind: 'del', change, oldNo, text: raw.slice(1) });
      oldNo += 1;
      continue;
    }
    if (raw.startsWith(' ')) {
      inChange = false;
      rows.push({ kind: 'ctx', oldNo, newNo, text: raw.slice(1) });
      oldNo += 1;
      newNo += 1;
      continue;
    }
    // Двоичный файл и прочие сообщения git — как есть, без номеров.
    inChange = false;
    rows.push({ kind: 'meta', text: raw });
  }
  return rows;
}

function diffToken(text, lang) {
  return Highlight.lines(text, lang)[0] || document.createTextNode(text);
}

function diffUnifiedRow(row, lang) {
  if (row.kind === 'hunk') return el('div', 'diff-hunk', row.text);
  if (row.kind === 'meta') return el('div', 'diff-meta', row.text);
  const line = el('div', `code-line diff-${row.kind}`);
  // Номер строки в новом файле: по нему клик по имени ищет определение в
  // текущей рабочей копии, а не в патче.
  line.dataset.line = String(row.newNo || row.oldNo || '');
  // Номера старого и нового файла прилипают к левому краю вместе: порознь они
  // при горизонтальной прокрутке наезжали бы друг на друга.
  const nums = el('span', 'diff-nums');
  nums.append(el('span', 'code-num', row.oldNo ? String(row.oldNo) : ''));
  nums.append(el('span', 'code-num', row.newNo ? String(row.newNo) : ''));
  line.append(nums);
  line.append(el('span', 'diff-sign', row.kind === 'add' ? '+' : row.kind === 'del' ? '-' : ' '));
  const text = el('span', 'code-text');
  text.append(diffToken(row.text, lang));
  line.append(text);
  return line;
}

// Пары для side-by-side: удаления и добавления одного блока идут рядом.
function diffPairs(rows) {
  const out = [];
  let i = 0;
  while (i < rows.length) {
    const row = rows[i];
    if (row.kind === 'hunk' || row.kind === 'meta' || row.kind === 'gap') {
      out.push(row);
      i += 1;
      continue;
    }
    if (row.kind === 'del') {
      const dels = [];
      while (i < rows.length && rows[i].kind === 'del') dels.push(rows[i++]);
      const adds = [];
      while (i < rows.length && rows[i].kind === 'add') adds.push(rows[i++]);
      for (let k = 0; k < Math.max(dels.length, adds.length); k++) {
        out.push({ kind: 'pair', left: dels[k] || null, right: adds[k] || null });
      }
      continue;
    }
    if (row.kind === 'add') {
      out.push({ kind: 'pair', left: null, right: row });
      i += 1;
      continue;
    }
    out.push({ kind: 'pair', left: row, right: row });
    i += 1;
  }
  return out;
}

function diffSide(line, lang, right) {
  const side = el('div', line ? `diff-side diff-${line.kind}` : 'diff-side');
  if (line) side.dataset.line = String(line.newNo || line.oldNo || '');
  // Колонка слева — старый файл, справа — новый. У неизменённой строки номера
  // расходятся на число добавленных выше, поэтому номер берётся со своей
  // стороны: иначе правая колонка отстаёт от своих же добавленных строк.
  const no = line ? (right ? line.newNo : line.oldNo) : 0;
  side.append(el('span', 'code-num', no ? String(no) : ''));
  const text = el('span', 'code-text');
  if (line) text.append(diffToken(line.text, lang));
  side.append(text);
  return side;
}

function diffSplitRow(row, lang) {
  if (row.kind === 'hunk') return el('div', 'diff-hunk', row.text);
  if (row.kind === 'meta') return el('div', 'diff-meta', row.text);
  const pair = el('div', 'diff-pair');
  pair.append(diffSide(row.left, lang, false), diffSide(row.right, lang, true));
  return pair;
}

// ------------------------------------------------------------ скрытые куски

// Сколько строк открывает одно нажатие стрелки. Столько же git оставляет
// вокруг правки: раскрытый кусок читается сразу, а не по одной строке.
const DIFF_GAP_STEP = 20;

// Русское число с существительным: «1 строка», «2 строки», «5 строк».
function ruPlural(n, one, few, many) {
  if (uiLocale === 'en') return n === 1 ? one : many;
  const tens = Math.abs(n) % 100;
  const ones = tens % 10;
  if (tens > 10 && tens < 20) return many;
  if (ones === 1) return one;
  if (ones >= 2 && ones <= 4) return few;
  return many;
}

// Сколько строк в тексте: перевод строки в конце новую строку не открывает —
// файл из одной строки с ним остаётся одной строкой, а не двумя.
function textLineCount(text) {
  if (!text) return 0;
  const lines = String(text).split('\n');
  return text.endsWith('\n') ? lines.length - 1 : lines.length;
}

// Куски, которых в патче нет: git оставляет вокруг правки три строки, а
// остальное прячет. Границы видны по заголовкам хунков, содержимое — из файла
// версии (`fill`), когда оно придёт: у разрезанного патча кусков не бывает.
function diffGaps(rows, fill) {
  const gaps = [];
  const spans = [];
  for (let i = 0; i < rows.length; i++) {
    const row = rows[i];
    if (row.kind !== 'hunk') continue;
    // Заголовок не разобранная строка — границ нет: стрелки показали бы не те
    // строки, поэтому их не показываем вовсе.
    if (row.newCount === undefined) return [];
    // Хунк с нулём строк с этой стороны стоит сразу за указанной строкой.
    spans.push({
      at: i,
      oldFirst: row.oldCount > 0 ? row.oldStart : row.oldStart + 1,
      newFirst: row.newCount > 0 ? row.newStart : row.newStart + 1,
      oldEnd: row.oldCount > 0 ? row.oldStart + row.oldCount - 1 : row.oldStart,
      newEnd: row.newCount > 0 ? row.newStart + row.newCount - 1 : row.newStart,
    });
  }
  if (!spans.length) return gaps;
  const first = spans[0];
  // Начало файла прячется, только если оно не менялось: у него номера старого
  // и нового файла совпадают.
  if (first.newFirst > 1 && first.newFirst === first.oldFirst) {
    gaps.push({ key: 'top', before: first.at, oldFrom: 1, newFrom: 1, count: first.newFirst - 1 });
  }
  for (let i = 1; i < spans.length; i++) {
    const prev = spans[i - 1];
    const next = spans[i];
    const count = next.newFirst - prev.newEnd - 1;
    // Между хунками только неизменённые строки: обе стороны в них растут
    // одинаково. Иначе патч собран из разных мест, и прятать нечего.
    if (count > 0 && next.oldFirst - prev.oldEnd - 1 === count) {
      gaps.push({
        key: `mid:${prev.newEnd + 1}`,
        before: next.at,
        oldFrom: prev.oldEnd + 1,
        newFrom: prev.newEnd + 1,
        count,
      });
    }
  }
  // Хвост файла: сколько в нём всего строк, знает только сам файл.
  const last = spans[spans.length - 1];
  if (fill) {
    const count = fill.side === 'old' ? fill.total - last.oldEnd : fill.total - last.newEnd;
    if (count > 0) {
      gaps.push({
        key: 'tail',
        before: rows.length,
        oldFrom: last.oldEnd + 1,
        newFrom: last.newEnd + 1,
        count,
      });
    }
  }
  return gaps;
}

// Что из куска уже раскрыто: состояние лежит во вкладке, чтобы смена вида
// (unified / side-by-side) не сворачивала раскрытое.
function diffGapShown(tab, gap) {
  const state = tab.expand.get(gap.key);
  gap.up = state ? Math.max(0, Math.min(state.up, gap.count)) : 0;
  gap.down = state ? Math.max(0, Math.min(state.down, gap.count - gap.up)) : 0;
  return gap;
}

// Строка скрытого куска: в нём номера старого и нового файла идут вровень,
// поэтому текст берётся из файла по любой из сторон.
function diffGapLine(tab, gap, index) {
  const oldNo = gap.oldFrom + index;
  const newNo = gap.newFrom + index;
  const at = tab.fillSide === 'old' ? oldNo : newNo;
  return { kind: 'ctx', oldNo, newNo, text: tab.fillLines ? tab.fillLines[at - 1] || '' : '' };
}

// Строки куска, которые уже раскрыты: сверху разделителя — начало куска,
// снизу — его конец. Без этого смена вида сворачивала бы раскрытое.
function diffGapParts(gap, tab) {
  const lang = tab.diffLang || Highlight.langOfPath(tab.path);
  const out = [];
  const aside = (line) =>
    diffMode === 'split'
      ? diffSplitRow({ kind: 'pair', left: line, right: line }, lang)
      : diffUnifiedRow(line, lang);
  for (let i = 0; i < gap.up; i++) out.push(aside(diffGapLine(tab, gap, i)));
  const divider = diffGapRow({ gap }, tab);
  if (divider) out.push(divider);
  for (let i = gap.count - gap.down; i < gap.count; i++) {
    out.push(aside(diffGapLine(tab, gap, i)));
  }
  return out;
}

// Разделитель скрытого куска: стрелки стоят в колонке номеров, как в GitLab.
// Вверх — строки ближе к началу файла, вниз — ближе к концу; разделитель
// остаётся между ними.
function diffGapRow(row, tab) {
  const gap = row.gap;
  const hidden = gap.count - gap.up - gap.down;
  if (hidden <= 0) {
    // Кусок раскрыт целиком: разделителя нет, и держать в куске ссылки на
    // прошлую разметку незачем.
    gap.node = null;
    gap.label = null;
    return null;
  }
  const line = el('div', 'code-line diff-gap');
  const nums = el('span', 'diff-nums');
  nums.append(diffGapButton(gap, tab, 'up'), diffGapButton(gap, tab, 'down'));
  line.append(nums);
  const text = el(
    'span',
    'diff-gap-text',
    tab.fillError ? uiText('⋯ строки не прочитать') : diffGapLabel(hidden),
  );
  text.title = tab.fillError || uiFormat`Строки, которые git не показал: ${hidden}`;
  line.append(text);
  gap.node = line;
  gap.label = text;
  return line;
}

function diffGapLabel(hidden) {
  return `⋯ ${hidden} ${ruPlural(hidden, uiText('строка'), uiText('строки'), uiText('строк'))}`;
}

function diffGapButton(gap, tab, dir) {
  const button = el('button', `code-num diff-expand ${dir}`);
  button.type = 'button';
  button.title = dir === 'up' ? uiText('Показать строки выше') : uiText('Показать строки ниже');
  button.setAttribute('aria-label', button.title);
  button.append(icon(dir === 'up' ? ['M3 10l5-5 5 5'] : ['M3 6l5 5 5-5']));
  button.addEventListener('click', (e) => {
    e.preventDefault();
    e.stopPropagation();
    expandDiffGap(tab, gap, dir);
  });
  return button;
}

// Нажатие стрелки: сколько строк открыть и откуда. Счёт помнит вкладка.
function takeDiffGap(tab, gap, dir) {
  const hidden = gap.count - gap.up - gap.down;
  if (hidden <= 0) return null;
  const step = Math.min(DIFF_GAP_STEP, hidden);
  const from = dir === 'up' ? gap.up : gap.count - gap.down - step;
  if (dir === 'up') gap.up += step;
  else gap.down += step;
  tab.expand.set(gap.key, { up: gap.up, down: gap.down });
  return { from, to: from + step };
}

// Раскрыть кусок: строки вставляются рядом с разделителем, поэтому место
// чтения не съезжает, а патч не пересобирается целиком.
function expandDiffGap(tab, gap, dir) {
  if (!tab.fillLines) {
    // Строк файла ещё нет: нажатие не теряется, его исполнит ответ. Прошлый
    // ответ не пришёл — пробуем ещё раз по нажатию, а не на каждой отрисовке.
    tab.fillQueue.push([gap.key, dir]);
    tab.fillAsked = false;
    loadDiffFill(tab);
    return;
  }
  const span = takeDiffGap(tab, gap, dir);
  if (!span) return;
  const lang = tab.diffLang || Highlight.langOfPath(tab.path);
  const frag = document.createDocumentFragment();
  for (let i = span.from; i < span.to; i++) {
    const row = diffGapLine(tab, gap, i);
    frag.append(
      diffMode === 'split'
        ? diffSplitRow({ kind: 'pair', left: row, right: row }, lang)
        : diffUnifiedRow(row, lang),
    );
  }
  if (dir === 'up') gap.node.before(frag);
  else gap.node.after(frag);
  gap.label.textContent = diffGapLabel(gap.count - gap.up - gap.down);
  if (gap.count - gap.up - gap.down <= 0) closeDiffGap(gap);
  if (tab.id === fileTab) refreshFileFindView(tab);
}

// Кусок раскрыт целиком: разделитель и заголовок следующего хунка больше не
// нужны — строки стали непрерывными, как в файле.
function closeDiffGap(gap) {
  if (gap.node) gap.node.remove();
  gap.node = null;
  if (gap.hunk) gap.hunk.hidden = true;
  gap.hunk = null;
}

// Строки файла версии: в патче их нет, поэтому читается тот файл, который в
// коммите есть. У удалённого файла нового нет — берётся версия до правки (у
// диапазона коммитов это его начало, у одного коммита — родитель).
function loadDiffFill(tab) {
  if (tab.kind !== 'diff' || tab.fillAsked || tab.fillLoading) return;
  const side = tab.status === 'D' ? 'old' : 'new';
  const hash = side === 'old' ? tab.base || `${tab.hash}^` : tab.hash;
  const path = side === 'old' ? tab.orig || tab.path : tab.path;
  const id = String(++cmdSeq);
  tab.fillAsked = true;
  tab.fillLoading = true;
  tab.fillSide = side;
  const timer = setTimeout(() => {
    if (!commitFileReqs.has(id)) return;
    commitFileReqs.delete(id);
    tab.fillLoading = false;
    tab.fillError = uiText('Агент не ответил.');
    tab.fillQueue = [];
    if (tab.id === fileTab) renderFileBody();
  }, FILES_TIMEOUT);
  commitFileReqs.set(id, { tab, timer, fill: true });
  if (!send({ t: 'commit_file', id, agent: tab.agent, session: tab.session, hash, path })) {
    commitFileReqs.delete(id);
    clearTimeout(timer);
    tab.fillLoading = false;
    tab.fillError = uiText('Нет соединения с панелью.');
    tab.fillQueue = [];
  }
}

// Ответ пришёл: у патча появляется хвост файла, а нажатия, сделанные до
// ответа, исполняются при пересборке разметки (`diffBox`).
function onDiffFill(tab, msg) {
  tab.fillLoading = false;
  tab.fillError = msg.error || '';
  if (msg.error) {
    tab.fillQueue = [];
  } else {
    const text = String(msg.text || '');
    tab.fillLines = text.split('\n');
    // Разрезанный файл конца не знает: хвост не показываем, иначе он соврёт.
    tab.fillTotal = msg.truncated ? 0 : textLineCount(text);
  }
  rebuildDiff(tab);
}

// Пересобрать строки патча, оставив место чтения: так на экране появляется
// хвост файла, который стал известен только после ответа агента.
function rebuildDiff(tab) {
  if (tab.kind !== 'diff' || !tab.loaded) return;
  if (tab.id !== fileTab) {
    tab.box = null;
    return;
  }
  const scroll = tab.box ? tab.box.scrollTop : tab.scroll || 0;
  tab.box = null;
  tab.scroll = scroll;
  renderFileBody();
}

// Строки патча с разделителями скрытых кусков: кусок встаёт перед хунком,
// после которого он спрятан, а хвост — после последней строки.
function diffItems(rows, gaps) {
  const items = [];
  let next = 0;
  for (let i = 0; i < rows.length; i++) {
    while (next < gaps.length && gaps[next].before <= i) items.push({ kind: 'gap', gap: gaps[next++] });
    items.push(rows[i]);
  }
  while (next < gaps.length) items.push({ kind: 'gap', gap: gaps[next++] });
  return items;
}

// Вкладка диффа: переключатель unified/side-by-side и сам патч. Подсветка —
// тем же hl.js, что у файлов; номера строк — как в просмотре файла.
// Вкладка диффа: строки патча. Вид (unified / side-by-side) переключается
// в полосе вкладок справа, рядом с именем файла и хешем.
function diffBox(tab) {
  const box = el('div', 'file-code diff-code');
  const lang = Highlight.langOfPath(tab.path);
  tab.diffLang = lang;
  const rows = diffRows(tab.text);
  // Строки нужны переходам: по ним видно, попадает ли определение в патч.
  tab.rows = rows;
  if (!rows.length) {
    box.append(el('div', 'file-cut', uiText('В этом коммите файл не изменён.')));
    return box;
  }
  const cut = rows.length > MAX_DIFF_LINES;
  const shown = cut ? rows.slice(0, MAX_DIFF_LINES) : rows;
  // Строки файла нужны стрелкам и для того, чтобы знать, сколько строк в
  // хвосте. У разрезанного патча конец неизвестен — кусков не показываем.
  if (!cut && !tab.truncated && rows.some((row) => row.kind === 'hunk')) loadDiffFill(tab);
  // Хвост файла считается по его длине: у разрезанного патча он бы наврал.
  const fill =
    tab.fillLines && !cut && !tab.truncated
      ? { side: tab.fillSide, total: tab.fillTotal || 0 }
      : null;
  const gaps = cut ? [] : diffGaps(rows, fill).map((gap) => diffGapShown(tab, gap));
  // Нажатия, сделанные до прихода строк файла, исполняются здесь: куски уже
  // посчитаны, и раскрытое сразу попадает в разметку.
  if (tab.fillLines) {
    for (const [key, dir] of tab.fillQueue.splice(0)) {
      const gap = gaps.find((item) => item.key === key);
      if (gap) takeDiffGap(tab, gap, dir);
    }
  }
  tab.gaps = gaps;
  const items = diffItems(shown, gaps);
  // Номера старого и нового файла — две колонки общей ширины на весь патч:
  // иначе пустая колонка в добавленной или удалённой строке уже, чем с
  // числом, и номера соседних строк стоят не друг под другом.
  let maxNo = 1;
  for (const row of rows) {
    maxNo = Math.max(maxNo, row.oldNo || 0, row.newNo || 0);
  }
  for (const gap of gaps) {
    maxNo = Math.max(
      maxNo,
      gap.oldFrom + gap.count - 1,
      gap.newFrom + gap.count - 1,
    );
  }
  if (fill && fill.total > maxNo) maxNo = fill.total;
  box.style.setProperty('--code-digits', String(String(maxNo).length));
  if (diffMode === 'split') box.classList.add('diff-split');
  // Кусок, который ждёт заголовок следующего хунка: у раскрытого целиком
  // заголовок уходит, чтобы строки остались непрерывными.
  let pending = null;
  // Первые строки изменений — по ним стрелки в шапке прыгают между правками.
  const anchors = [];
  let lastChange = -1;
  for (const row of diffMode === 'split' ? diffPairs(items) : items) {
    if (row.kind === 'gap') {
      box.append(...diffGapParts(row.gap, tab));
      pending = row.gap;
      continue;
    }
    const node = diffMode === 'split' ? diffSplitRow(row, lang) : diffUnifiedRow(row, lang);
    const change =
      row.kind === 'pair'
        ? row.left && row.left.change !== undefined
          ? row.left.change
          : row.right && row.right.change
        : row.change;
    if (change !== undefined && change !== lastChange) {
      anchors.push(node);
      lastChange = change;
    }
    if (pending && row.kind === 'hunk') {
      pending.hunk = node;
      if (pending.count - pending.up - pending.down <= 0) node.hidden = true;
      pending = null;
    }
    box.append(node);
  }
  tab.diffAnchors = anchors;
  if (cut) {
    box.append(el('div', 'file-cut', uiFormat`Показаны первые ${MAX_DIFF_LINES} строк патча.`));
  }
  if (tab.truncated) {
    box.append(el('div', 'file-cut', uiText('Патч показан не целиком: он длиннее 512 КБ.')));
  }
  box.addEventListener('scroll', () => {
    tab.scroll = box.scrollTop;
  });
  return box;
}

// Прыжок к предыдущему (-1) или следующему (1) изменению патча. Точка
// отсчёта — верх окна патча: изменение, чей верх уже выше кромки, считается
// текущим, поэтому ручная прокрутка не сбивает порядок.
const DIFF_JUMP_MARGIN = 12;
function jumpDiffChange(tab, dir) {
  if (!tab || tab.kind !== 'diff') return;
  // У патча два вида: строки и документ Markdown с красно-зелёными блоками.
  const read = isMarkdownPath(tab.path) && tab.view === 'read';
  const box = read ? tab.readBox : tab.box;
  if (!box) return;
  const anchors = (read ? [...box.querySelectorAll('.doc-del, .doc-add')] : tab.diffAnchors || []).filter(
    (node) => box.contains(node),
  );
  if (!anchors.length) return;
  const boxTop = box.getBoundingClientRect().top;
  const at = (node) => node.getBoundingClientRect().top - boxTop + box.scrollTop;
  let current = -1;
  for (let i = 0; i < anchors.length && at(anchors[i]) <= box.scrollTop + DIFF_JUMP_MARGIN; i++) {
    current = i;
  }
  const next = current + dir;
  if (next < 0 || next >= anchors.length) return;
  const node = anchors[next];
  const top = Math.max(0, at(node) - DIFF_JUMP_MARGIN);
  box.scrollTop = top;
  if (read) tab.readScroll = top;
  else tab.scroll = top;
  const targets = node.classList.contains('diff-pair')
    ? [...node.querySelectorAll('.diff-add, .diff-del')]
    : [node];
  for (const target of targets) {
    target.classList.remove('diff-jump-flash');
    void target.offsetWidth;
    target.classList.add('diff-jump-flash');
    setTimeout(() => target.classList.remove('diff-jump-flash'), 1400);
  }
}

// ------------------------------------------------------------ поиск по файлу

const FILE_FIND_MAX_MATCHES = 5000;
const FILE_FIND_REMEMBER_DELAY = 600;
// Набор ищется сразу, а в общий список недавних запросов попадает после
// короткой паузы: иначе каждая буква слова оставляла бы в истории свой обрывок.
let fileFindRememberTimer = 0;

function fileFindState(tab) {
  if (!tab.find) {
    tab.find = {
      query: '',
      regex: false,
      caseSensitive: false,
      index: 0,
      matches: [],
    };
  }
  return tab.find;
}

// Где искать: строки файла или патча, либо документ Markdown в «Чтении».
// У рисунка текста нет — поиск по нему не показывается.
function fileFindView(tab) {
  if (!tab || tab.image) return null;
  const read = isMarkdownPath(tab.path) && tab.view === 'read' && !tab.gotoLine;
  if (read) return tab.readBox ? { root: tab.readBox, read: true } : null;
  return tab.box ? { root: tab.box, read: false } : null;
}

// Снять прежние жёлтые пометки, вернув текст в обычные узлы: после этого
// разметка снова такая же, какой её построили для файла или диффа.
function clearFileFindMarks(root) {
  if (!root) return;
  for (const line of root.querySelectorAll('.file-find-line')) {
    line.classList.remove('file-find-line');
  }
  const marks = [...root.querySelectorAll('mark.file-find-mark')];
  if (!marks.length) return;
  const parents = new Set();
  for (const mark of marks) {
    const parent = mark.parentNode;
    if (!parent) continue;
    while (mark.firstChild) parent.insertBefore(mark.firstChild, mark);
    mark.remove();
    parents.add(parent);
  }
  for (const parent of parents) parent.normalize();
}

const FILE_FIND_BLOCKS = new Set([
  'P', 'LI', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6',
  'TD', 'TH', 'PRE', 'BLOCKQUOTE', 'DT', 'DD', 'FIGCAPTION', 'SUMMARY',
]);

// Куски текста, в пределах которых ищется запрос. В строках файла и патча
// это `.code-text` (без номеров и знака `+/-`), в документе — соседние
// текстовые узлы одного блока: запрос находит слово, даже если разметка
// разбила его на несколько элементов.
function fileFindGroups(root, read) {
  const groups = [];
  if (!root) return groups;
  if (read) {
    const blocks = new Map();
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      if (!node.data) continue;
      const parent = node.parentElement;
      if (!parent) continue;
      if (parent.closest('.file-cut, script, style')) continue;
      let block = parent;
      while (block && block !== root && !FILE_FIND_BLOCKS.has(block.tagName)) {
        block = block.parentElement;
      }
      if (!block) block = root;
      let nodes = blocks.get(block);
      if (!nodes) blocks.set(block, (nodes = []));
      nodes.push(node);
    }
    for (const nodes of blocks.values()) groups.push(nodes);
    return groups;
  }
  for (const text of root.querySelectorAll('.code-text')) {
    const nodes = [];
    const walker = document.createTreeWalker(text, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) if (node.data) nodes.push(node);
    if (nodes.length) groups.push(nodes);
  }
  return groups;
}

// Обернуть найденные куски внутри одного текстового узла. Идём с конца:
// тогда разбиение узла не сбивает смещения следующих кусков.
function wrapFileFindSpans(node, spans) {
  if (!node.parentNode) return;
  spans.sort((a, b) => b.start - a.start);
  let cur = node;
  for (const span of spans) {
    cur.splitText(span.end);
    const mid = cur.splitText(span.start);
    const mark = document.createElement('mark');
    mark.className = 'file-find-mark';
    mark.dataset.find = String(span.id);
    mid.parentNode.replaceChild(mark, mid);
    mark.append(mid);
  }
}

// Разметить все совпадения в текущем виде вкладки и запомнить их в порядке
// документа: по этому списку листают стрелки вверх/вниз.
function markFileFind(tab) {
  const state = fileFindState(tab);
  state.matches = [];
  const view = fileFindView(tab);
  if (!view) return;
  const { root, read } = view;
  clearFileFindMarks(root);
  if (!state.query) return;
  let re;
  try {
    re = new RegExp(
      state.regex ? state.query : state.query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'),
      state.caseSensitive ? 'g' : 'gi',
    );
  } catch {
    return;
  }
  let count = 0;
  for (const nodes of fileFindGroups(root, read)) {
    let text = '';
    const offsets = [];
    for (const node of nodes) {
      offsets.push({ node, start: text.length, end: text.length + node.data.length });
      text += node.data;
    }
    if (!text) continue;
    const plans = new Map();
    re.lastIndex = 0;
    let match;
    while ((match = re.exec(text))) {
      if (!match[0]) {
        re.lastIndex += 1;
        if (re.lastIndex > text.length) break;
        continue;
      }
      const id = count++;
      const start = match.index;
      const end = start + match[0].length;
      for (const off of offsets) {
        if (off.end <= start) continue;
        if (off.start >= end) break;
        const s = Math.max(start, off.start) - off.start;
        const e = Math.min(end, off.end) - off.start;
        if (e <= s) continue;
        let spans = plans.get(off.node);
        if (!spans) plans.set(off.node, (spans = []));
        spans.push({ start: s, end: e, id });
      }
      if (count >= FILE_FIND_MAX_MATCHES) break;
    }
    for (const [node, spans] of plans) wrapFileFindSpans(node, spans);
    if (count >= FILE_FIND_MAX_MATCHES) break;
  }
  const byId = new Map();
  for (const mark of root.querySelectorAll('mark.file-find-mark')) {
    const id = Number(mark.dataset.find);
    let list = byId.get(id);
    if (!list) byId.set(id, (list = []));
    list.push(mark);
  }
  state.matches = Array.from({ length: count }, (_, id) => byId.get(id) || []);
}

function scrollToFileFindMatch(tab, mark, center) {
  const view = fileFindView(tab);
  if (!view || !mark) return;
  const root = view.root;
  const rect = mark.getBoundingClientRect();
  const rootRect = root.getBoundingClientRect();
  if (!rect.height && !rect.width) return;
  const inView =
    rect.top >= rootRect.top + 4 &&
    rect.bottom <= rootRect.bottom - 4;
  if (center || !inView) {
    const top =
      root.scrollTop + (rect.top - rootRect.top) - root.clientHeight / 2 + rect.height / 2;
    root.scrollTop = Math.max(0, top);
    if (view.read) tab.readScroll = root.scrollTop;
    else tab.scroll = root.scrollTop;
  }
  // Длинную строку кода подкручиваем и по горизонтали, чтобы найденное
  // не осталось за правым краем.
  if (!view.read) {
    const left = root.scrollLeft + (rect.left - rootRect.left);
    const right = left + rect.width;
    const pad = 16;
    if (right > root.scrollLeft + root.clientWidth - pad) {
      root.scrollLeft = Math.max(0, right - root.clientWidth + pad);
    } else if (left < root.scrollLeft + pad) {
      root.scrollLeft = Math.max(0, left - pad);
    }
  }
}

// Строка или блок, к которому относится найденный кусок: в строках файла и
// патча это строка (в side-by-side — своя колонка), в документе — абзац,
// заголовок, пункт списка или ячейка таблицы.
function fileFindLineOf(mark, view) {
  if (!mark || !view) return null;
  if (view.read) {
    let block = mark.parentElement;
    while (block && block !== view.root && !FILE_FIND_BLOCKS.has(block.tagName)) {
      block = block.parentElement;
    }
    return block && block !== view.root ? block : null;
  }
  return mark.closest('.diff-side, .code-line');
}

// Сделать совпадение `index` текущим: оно выделяется сильнее жёлтого, его
// строка — светло-жёлтым, и строка прокручивается в окно вкладки.
function showFileFindMatch(tab, index, opts = {}) {
  const state = fileFindState(tab);
  const view = fileFindView(tab);
  if (view) {
    for (const mark of view.root.querySelectorAll('mark.file-find-mark.file-find-current')) {
      mark.classList.remove('file-find-current');
    }
    for (const line of view.root.querySelectorAll('.file-find-line')) {
      line.classList.remove('file-find-line');
    }
  }
  const total = state.matches.length;
  if (!total) {
    state.index = 0;
    syncFileFindBar(tab);
    return;
  }
  state.index = ((index % total) + total) % total;
  const marks = state.matches[state.index] || [];
  const lines = new Set();
  for (const mark of marks) {
    mark.classList.add('file-find-current');
    const line = fileFindLineOf(mark, view);
    if (line) lines.add(line);
  }
  for (const line of lines) line.classList.add('file-find-line');
  if (view && marks.length && opts.scroll !== false) {
    scrollToFileFindMatch(tab, marks[0], Boolean(opts.center));
  }
  syncFileFindBar(tab);
}

// Заново разметить совпадения после смены запроса, вида или пересборки
// разметки. `keepIndex` сохраняет выбранное совпадение, когда файл просто
// перерисовали (раскрыли кусок патча, пришёл ответ агента).
function updateFileFind(tab, opts = {}) {
  if (!tab) return;
  const state = fileFindState(tab);
  markFileFind(tab);
  if (!opts.keepIndex) state.index = 0;
  if (!state.matches.length) state.index = 0;
  else if (state.index >= state.matches.length || state.index < 0) state.index = 0;
  showFileFindMatch(tab, state.index, {
    scroll: opts.scroll !== false,
    center: Boolean(opts.center),
  });
}

function refreshFileFindView(tab) {
  if (!tab) return;
  const state = fileFindState(tab);
  if (!state.query) {
    const view = fileFindView(tab);
    if (view) clearFileFindMarks(view.root);
    state.matches = [];
    state.index = 0;
    syncFileFindBar(tab);
    return;
  }
  updateFileFind(tab, { keepIndex: true, scroll: false });
}

function syncFileFindBar(tab) {
  const bar = $('file-find');
  if (!tab) {
    bar.hidden = true;
    $('file-find-input').value = '';
    $('file-find-count').textContent = '';
    $('file-find-count').title = '';
    return;
  }
  // У рисунка ни строк, ни текста: плашка ему не нужна.
  const show = !tab.image;
  bar.hidden = !show;
  if (!show) return;
  const state = fileFindState(tab);
  const input = $('file-find-input');
  if (input.value !== state.query) input.value = state.query;
  const regex = $('file-find-regex');
  regex.classList.toggle('on', state.regex);
  regex.setAttribute('aria-pressed', String(state.regex));
  const cc = $('file-find-case');
  cc.classList.toggle('on', state.caseSensitive);
  cc.setAttribute('aria-pressed', String(state.caseSensitive));
  $('file-find-jumps').hidden = !(tab.kind === 'diff' && !tab.image);
  const total = state.matches.length;
  const count = $('file-find-count');
  if (!state.query) {
    count.textContent = '';
    count.title = '';
  } else if (!total) {
    count.textContent = '0';
    count.title = uiText('Совпадений нет');
  } else {
    count.textContent = uiFormat`${state.index + 1} из ${total}`;
    count.title = uiFormat`Совпадение ${state.index + 1} из ${total}`;
  }
  const prev = $('file-find-prev');
  const next = $('file-find-next');
  prev.disabled = total === 0;
  next.disabled = total === 0;
}

function rememberFileFindQuery() {
  clearTimeout(fileFindRememberTimer);
  fileFindRememberTimer = 0;
  const tab = findFileTab(fileTab);
  const query = tab ? fileFindState(tab).query.trim() : '';
  if (!query) return;
  // Тот же общий список, что у поля поиска в панели Git: он хранится у
  // агента (`git.json`) и виден во всех браузерах и на всех устройствах.
  if (typeof rememberGitQuery === 'function') rememberGitQuery(query);
}

function onFileFindInput() {
  const tab = findFileTab(fileTab);
  if (!tab) return;
  const state = fileFindState(tab);
  state.query = $('file-find-input').value;
  clearTimeout(fileFindRememberTimer);
  fileFindRememberTimer = 0;
  updateFileFind(tab, { scroll: true });
  if (state.query.trim()) {
    const query = state.query.trim();
    fileFindRememberTimer = setTimeout(() => {
      fileFindRememberTimer = 0;
      if (query && typeof rememberGitQuery === 'function') rememberGitQuery(query);
    }, FILE_FIND_REMEMBER_DELAY);
  }
}

function submitFileFind() {
  const tab = findFileTab(fileTab);
  if (!tab) return;
  const state = fileFindState(tab);
  const value = $('file-find-input').value;
  const changed = state.query !== value;
  state.query = value;
  clearTimeout(fileFindRememberTimer);
  fileFindRememberTimer = 0;
  rememberFileFindQuery();
  if (changed) updateFileFind(tab, { scroll: true });
  else showFileFindMatch(tab, state.index, { scroll: true });
}

function stepFileFind(tab, dir) {
  if (!tab) return;
  const state = fileFindState(tab);
  if (!state.matches.length) return;
  showFileFindMatch(tab, state.index + dir, { scroll: true, center: true });
}

function onFileFindKey(e) {
  if (e.key === 'Enter') {
    e.preventDefault();
    const tab = findFileTab(fileTab);
    if (!tab) return;
    const state = fileFindState(tab);
    const value = $('file-find-input').value;
    if (state.query !== value) {
      state.query = value;
      updateFileFind(tab, { scroll: true });
    }
    clearTimeout(fileFindRememberTimer);
    fileFindRememberTimer = 0;
    rememberFileFindQuery();
    stepFileFind(tab, e.shiftKey ? -1 : 1);
  } else if (e.key === 'Escape' && $('file-find-input').value) {
    // Esc в непустом поле очищает поиск, а не закрывает вкладку файла.
    e.preventDefault();
    e.stopPropagation();
    const tab = findFileTab(fileTab);
    if (!tab) return;
    $('file-find-input').value = '';
    fileFindState(tab).query = '';
    clearTimeout(fileFindRememberTimer);
    fileFindRememberTimer = 0;
    updateFileFind(tab, { scroll: false });
  }
}

function toggleFileFindFlag(name) {
  const tab = findFileTab(fileTab);
  if (!tab) return;
  const state = fileFindState(tab);
  state[name] = !state[name];
  const button = name === 'regex' ? $('file-find-regex') : $('file-find-case');
  button.classList.toggle('on', state[name]);
  button.setAttribute('aria-pressed', String(state[name]));
  updateFileFind(tab, { scroll: true });
}

function showFileFindRecent() {
  const tab = findFileTab(fileTab);
  if (!tab) return;
  const input = $('file-find-input');
  showSearchRecent('file-find-recent', input, (query) => {
    const cur = findFileTab(fileTab);
    if (!cur) return;
    const state = fileFindState(cur);
    state.query = query;
    input.value = query;
    rememberFileFindQuery();
    updateFileFind(cur, { scroll: true });
  });
}

// ------------------------------------------------------------ переход к определению

const DEF_TIMEOUT = 30000;
// Род объявления для человека: агент присылает стабильные английские ключи.
const DEF_KINDS = {
  function: uiText('функция'),
  method: uiText('метод'),
  class: uiText('класс'),
  interface: uiText('интерфейс'),
  enum: uiText('перечисление'),
  record: uiText('запись'),
  struct: uiText('структура'),
  trait: uiText('трейт'),
  union: uiText('объединение'),
  type: uiText('тип'),
  constant: uiText('константа'),
  variable: uiText('переменная'),
  field: uiText('поле'),
  parameter: uiText('параметр'),
  module: uiText('модуль'),
  macro: uiText('макрос'),
  variant: uiText('вариант'),
  object: uiText('объект'),
  property: uiText('свойство'),
};

function isWordChar(ch) {
  return Boolean(ch) && /[\p{L}\p{N}_$]/u.test(ch);
}

// Слово под указателем в тексте открытого файла: каретка даёт узел и смещение,
// смещение переводится в позицию в строке, оттуда расширяемся до границ слова.
function fileWordAt(tab, x, y) {
  let node = null;
  let offset = 0;
  if (document.caretPositionFromPoint) {
    const pos = document.caretPositionFromPoint(x, y);
    if (pos) {
      node = pos.offsetNode;
      offset = pos.offset;
    }
  } else if (document.caretRangeFromPoint) {
    const range = document.caretRangeFromPoint(x, y);
    if (range) {
      node = range.startContainer;
      offset = range.startOffset;
    }
  }
  if (!node || node.nodeType !== Node.TEXT_NODE || !tab.box) return null;
  const textEl = node.parentElement && node.parentElement.closest('.code-text');
  if (!textEl || !tab.box.contains(textEl)) return null;
  // В диффе у строки свой номер в новом файле (data-line), в файле — порядок.
  const lineEl = textEl.closest('[data-line]') || textEl.closest('.code-line');
  if (!lineEl) return null;
  const range = document.createRange();
  range.selectNodeContents(textEl);
  try {
    range.setEnd(node, offset);
  } catch {
    return null;
  }
  const text = textEl.textContent || '';
  let start = range.toString().length;
  if (!isWordChar(text[start])) start -= 1;
  if (start < 0 || !isWordChar(text[start])) return null;
  let end = start + 1;
  while (start > 0 && isWordChar(text[start - 1])) start -= 1;
  while (end < text.length && isWordChar(text[end])) end += 1;
  const word = text.slice(start, end);
  if (!/^[\p{L}_$][\p{L}\p{N}_$]*$/u.test(word)) return null;
  // Столбец — в байтах UTF-8: так его считает tree-sitter, и на кириллице
  // в комментариях он не разъезжается с символьным.
  const column = new TextEncoder().encode(text.slice(0, start)).length + 1;
  // После точки имя — поле или метод, а не переменная с тем же именем.
  let before = start - 1;
  while (before >= 0 && /\s/.test(text[before])) before -= 1;
  const member = before >= 0 && text[before] === '.';
  const line = Number(lineEl.dataset && lineEl.dataset.line) || 0;
  if (line) return { word, line, column, member };
  const lines = [...tab.box.querySelectorAll('.code-line')];
  const index = lines.indexOf(lineEl) + 1;
  return index > 0 ? { word, line: index, column, member } : null;
}

function requestDefinition(tab, word, line, column, member, x, y) {
  closeDefMenu();
  const id = String(++cmdSeq);
  const commit = tab.kind === 'file' ? '' : tab.hash || '';
  const label = tab.kind === 'file' ? '' : tab.label || '';
  const req = { tab, word, line, column, member, commit, label, agent: tab.agent, session: tab.session, x, y, slow: 0, timer: 0 };
  req.slow = setTimeout(() => {
    if (defReqs.has(id)) showDefNote(x, y, uiText('Ищем определение…'), 60000);
  }, 250);
  req.timer = setTimeout(() => {
    if (!defReqs.has(id)) return;
    defReqs.delete(id);
    closeDefNote();
    showDefNote(x, y, uiText('Агент не ответил.'));
  }, DEF_TIMEOUT);
  defReqs.set(id, req);
  if (
    !send({
      t: 'definition',
      id,
      agent: tab.agent,
      session: tab.session,
      path: tab.path,
      name: word,
      line,
      column,
      member,
      commit,
    })
  ) {
    defReqs.delete(id);
    clearTimeout(req.slow);
    clearTimeout(req.timer);
    showDefNote(x, y, uiText('Нет соединения с панелью.'));
  }
}

function finishDefRequest(req) {
  clearTimeout(req.slow);
  clearTimeout(req.timer);
  closeDefNote();
}

function onDefinition(msg) {
  const req = defReqs.get(msg.id);
  if (!req) return false;
  defReqs.delete(msg.id);
  finishDefRequest(req);
  if (msg.error) {
    showDefNote(req.x, req.y, msg.error);
    return true;
  }
  const defs = Array.isArray(msg.definitions) ? msg.definitions : [];
  if (!defs.length) {
    showDefNote(req.x, req.y, uiText('Определение не найдено.'));
  } else if (defs.length === 1) {
    gotoDefinition(defs[0], req);
  } else {
    showDefMenu(defs, req);
  }
  return true;
}

function onDefinitionError(id, error) {
  const req = defReqs.get(id);
  if (!req) return false;
  defReqs.delete(id);
  finishDefRequest(req);
  showDefNote(req.x, req.y, error || uiText('Не удалось найти определение.'));
  return true;
}

// Переход: файл открывается вкладкой (или берётся уже открытая) и прокручивается
// к строке объявления. Из диффа: файл этого коммита, который менялся, открывается
// патчем; если строки в патче нет — в той же вкладке подгружается полный файл.
function gotoDefinition(def, req) {
  closeDefMenu();
  if (!def || !def.path) return;
  const path = String(def.path);
  const line = Number(def.line) || 0;
  const commit = req && req.commit ? String(req.commit) : '';
  if (!commit) {
    openFile(path);
    const tab = findFileTab(path);
    if (!tab) return;
    tab.gotoLine = line;
    // Строка — это место в исходнике: документ её не показывает.
    if (line) {
      tab.view = 'code';
      renderFileTabs();
    }
    if (tab.loaded) scrollTabToLine(tab, line);
    return;
  }
  const fromDiff = Boolean(req.tab && req.tab.kind === 'diff');
  if (fromDiff && def.changed) {
    if (req.tab.path === path) {
      if (diffHasLine(req.tab, line)) {
        scrollDiffToLine(req.tab, line);
      } else {
        req.tab.fromDiff = true;
        openFileAtCommit(commit, path, line, req.label, req.agent, req.session);
      }
      return;
    }
    // Другой файл этого коммита открывается патчем — как из панели Git.
    const base = req.tab.base || '';
    openFileDiff({
      hash: commit,
      base,
      short: '',
      label: req.label || '',
      path,
      orig: '',
      agent: req.agent,
      session: req.session,
    });
    const diffTab = findFileTab(diffTabId(commit, path, base));
    if (diffTab) {
      diffTab.gotoLine = line;
      // Переход к строке идёт по строкам патча, а не по документу.
      if (line) diffTab.view = 'code';
      renderFileTabs();
      if (diffTab.loaded && diffTab.kind === 'diff') applyDiffGoto(diffTab);
    }
    return;
  }
  openFileAtCommit(commit, path, line, req.label, req.agent, req.session);
}

function scrollTabToLine(tab, line) {
  if (!tab.box || !line) return;
  const lineEl = tab.box.children[line - 1];
  if (!lineEl || !lineEl.classList || !lineEl.classList.contains('code-line')) return;
  lineEl.scrollIntoView({ block: 'center', behavior: 'smooth' });
  lineEl.classList.remove('goto-flash');
  void lineEl.offsetWidth;
  lineEl.classList.add('goto-flash');
  setTimeout(() => lineEl.classList.remove('goto-flash'), 1600);
}

// Строка есть в патче? Номера — нового файла; удалённых строк в новом нет.
function diffHasLine(tab, line) {
  return (
    Array.isArray(tab.rows) &&
    tab.rows.some((row) => row.newNo === line || row.oldNo === line)
  );
}

// Прокрутка внутри патча: строка видна в диффе, вкладка остаётся диффом.
function scrollDiffToLine(tab, line) {
  if (!tab.box || !line) return false;
  const row = tab.box.querySelector(`[data-line="${line}"]`);
  if (!row) return false;
  row.scrollIntoView({ block: 'center', behavior: 'smooth' });
  row.classList.remove('goto-flash');
  void row.offsetWidth;
  row.classList.add('goto-flash');
  setTimeout(() => row.classList.remove('goto-flash'), 1600);
  return true;
}

// Переход, отложенный до загрузки патча: если строки в диффе нет — в этой же
// вкладке открывается полный файл коммита и прокручивается к ней.
function applyDiffGoto(tab) {
  if (!tab || tab.kind !== 'diff' || !tab.gotoLine) return;
  const line = tab.gotoLine;
  tab.gotoLine = 0;
  // Переход к строке показывает патч: в документе строк исходника нет.
  if (tab.view === 'read') {
    tab.view = 'code';
    renderFileTabs();
  }
  if (diffHasLine(tab, line) && scrollDiffToLine(tab, line)) return;
  tab.fromDiff = true;
  openFileAtCommit(tab.hash, tab.path, line, tab.label, tab.agent, tab.session);
}

function placeDefPopup(node, x, y) {
  const rect = node.getBoundingClientRect();
  const pad = 8;
  const top = y + 12 + rect.height > window.innerHeight - pad
    ? Math.max(pad, y - rect.height - 8)
    : y + 12;
  node.style.left = `${Math.max(pad, Math.min(x, window.innerWidth - rect.width - pad))}px`;
  node.style.top = `${top}px`;
}

function showDefMenu(defs, req) {
  closeDefMenu();
  closeWordMenu();
  const menu = el('div', 'def-menu');
  menu.id = 'def-menu';
  menu.setAttribute('role', 'menu');
  menu.append(el('div', 'def-head', uiFormat`Определение · ${req.word}`));
  for (const def of defs) {
    const item = el('button', 'def-item');
    item.type = 'button';
    item.setAttribute('role', 'menuitem');
    const where = `${def.path || ''}:${def.line || 0}`;
    item.append(
      el('span', 'def-kind', DEF_KINDS[def.kind] || def.kind || ''),
      el('span', 'def-name', def.name || req.word),
      el('span', 'def-where', where),
    );
    item.title = where;
    item.addEventListener('click', () => gotoDefinition(def, req));
    menu.append(item);
  }
  menu.addEventListener('keydown', (e) => {
    const items = [...menu.querySelectorAll('.def-item')];
    const at = items.indexOf(document.activeElement);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const next = items[(at + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length];
      next?.focus();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeDefMenu();
    }
  });
  document.body.append(menu);
  placeDefPopup(menu, req.x, req.y);
  defMenu = menu;
  menu.querySelector('.def-item')?.focus();
}

function closeDefMenu() {
  if (!defMenu) return false;
  defMenu.remove();
  defMenu = null;
  return true;
}

function showDefNote(x, y, text, ms = 2600) {
  closeDefNote();
  const note = el('div', 'def-note', text);
  document.body.append(note);
  placeDefPopup(note, x, y);
  defNoteTimer = setTimeout(() => closeDefNote(), ms);
}

function closeDefNote() {
  if (defNoteTimer) {
    clearTimeout(defNoteTimer);
    defNoteTimer = null;
  }
  for (const note of document.querySelectorAll('.def-note')) note.remove();
}

// ------------------------------------------------------------ события

$('files-btn').addEventListener('click', toggleFilesPanel);
$('files-close').addEventListener('click', () => hideFilesPanel(true));
$('files-back').addEventListener('click', () => hideFilesPanel(true));
$('files-pin').addEventListener('click', toggleFilesPin);
$('files-refresh').addEventListener('click', refreshFilesTree);
// Ширину панели тянут за левый край; двойной щелчок возвращает ширину по
// умолчанию, стрелки на разделителе — по 24 точки.
$('files-resize').addEventListener('pointerdown', startFilesResize);
$('files-resize').addEventListener('keydown', onFilesResizeKey);
$('files-resize').addEventListener('dblclick', () => {
  applyFilesWidth(0);
  saveFilesState();
});
$('file-back').addEventListener('click', () => {
  activateSessionTab();
  // Кнопка вернула к ленте — фокус уходит к вкладке сессии, а не в пустоту.
  $('file-tabs').querySelector('.file-tab-session')?.focus();
});
$('file-close').addEventListener('click', () => closeFileTab(fileTab));
// Плашка вкладки файла: стрелки по изменениям патча, поиск по тексту,
// недавние запросы и листание найденных совпадений.
$('diff-jump-up').addEventListener('click', () => jumpDiffChange(findFileTab(fileTab), -1));
$('diff-jump-down').addEventListener('click', () => jumpDiffChange(findFileTab(fileTab), 1));
$('file-find-input').addEventListener('input', onFileFindInput);
$('file-find-input').addEventListener('keydown', onFileFindKey);
$('file-find-go').addEventListener('click', () => {
  $('file-find-input').focus();
  submitFileFind();
});
$('file-find-box').addEventListener('click', (e) => {
  if (e.target.closest('button')) return;
  $('file-find-input').focus();
});
$('file-find-regex').addEventListener('click', () => toggleFileFindFlag('regex'));
$('file-find-case').addEventListener('click', () => toggleFileFindFlag('caseSensitive'));
$('file-find-recent').addEventListener('click', showFileFindRecent);
$('file-find-prev').addEventListener('click', () => stepFileFind(findFileTab(fileTab), -1));
$('file-find-next').addEventListener('click', () => stepFileFind(findFileTab(fileTab), 1));
// Клик по подсвеченному совпадению в файле тоже делает его текущим: строка
// выделяется светло-жёлтым, как после стрелок поиска.
$('file-body').addEventListener('click', (e) => {
  if (e.ctrlKey || e.metaKey) return;
  const tab = findFileTab(fileTab);
  if (!tab) return;
  const mark = e.target instanceof Element ? e.target.closest('mark.file-find-mark') : null;
  if (!mark || !$('file-body').contains(mark)) return;
  const state = fileFindState(tab);
  const id = Number(mark.dataset.find);
  if (!Number.isInteger(id) || id < 0 || id >= state.matches.length) return;
  showFileFindMatch(tab, id, { scroll: true });
});

// Клик по ленте убирает выезжающую панель: она закрывала чтение, и место
// теперь у ленты. Закреплённая колонка остаётся.
$('feed').addEventListener('pointerdown', () => {
  if (filesPanel.shown && !filesColumn()) hideFilesPanel(true);
});

// Курсор-рука при зажатом Ctrl над словом: по нему можно перейти к
// определению. Позицию указателя помним, чтобы Ctrl, нажатый без движения мыши,
// тоже сразу менял курсор.
let filePointerX = -1;
let filePointerY = -1;
// Длинное нажатие пальцем по слову на телефоне открывает то же меню, что и
// правая кнопка мыши. Держим таймер, пока палец не сдвинулся и не отпущен.
const LONG_PRESS_MS = 500;
const LONG_PRESS_MOVE = 10;
let touchPress = null;

function cancelTouchPress() {
  if (!touchPress) return;
  clearTimeout(touchPress.timer);
  touchPress = null;
}

function clearCtrlLink() {
  $('file-body').classList.remove('ctrl-link');
}

function updateCtrlLink() {
  const body = $('file-body');
  const tab = findFileTab(fileTab);
  const ctrl = document.body.classList.contains('ctrl-down');
  if (!ctrl || !tab || !tab.loaded || filePointerX < 0 || filePointerY < 0) {
    clearCtrlLink();
    return;
  }
  const rect = body.getBoundingClientRect();
  const inside =
    filePointerX >= rect.left &&
    filePointerX <= rect.right &&
    filePointerY >= rect.top &&
    filePointerY <= rect.bottom;
  body.classList.toggle('ctrl-link', inside && Boolean(fileWordAt(tab, filePointerX, filePointerY)));
}

$('file-body').addEventListener('pointermove', (e) => {
  filePointerX = e.clientX;
  filePointerY = e.clientY;
  if (e.ctrlKey || e.metaKey) document.body.classList.add('ctrl-down');
  updateCtrlLink();
});
$('file-body').addEventListener('pointerleave', () => {
  filePointerX = -1;
  filePointerY = -1;
  clearCtrlLink();
});
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Control' && e.key !== 'Meta') return;
  document.body.classList.add('ctrl-down');
  updateCtrlLink();
});
document.addEventListener('keyup', (e) => {
  if (e.key !== 'Control' && e.key !== 'Meta') return;
  document.body.classList.remove('ctrl-down');
  updateCtrlLink();
});
window.addEventListener('blur', () => {
  document.body.classList.remove('ctrl-down');
  clearCtrlLink();
  cancelTouchPress();
});
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) return;
  document.body.classList.remove('ctrl-down');
  clearCtrlLink();
  cancelTouchPress();
});

// Переход к определению — по Ctrl+клику на имени в тексте файла или диффа:
// у локальной переменной — в том же файле, у чужой функции — по всему проекту.
$('file-body').addEventListener('click', (e) => {
  if (!(e.ctrlKey || e.metaKey) || e.button !== 0) return;
  const tab = findFileTab(fileTab);
  if (!tab || !tab.loaded) return;
  const selection = window.getSelection();
  if (selection && !selection.isCollapsed) return;
  const at = fileWordAt(tab, e.clientX, e.clientY);
  if (!at) return;
  e.preventDefault();
  requestDefinition(tab, at.word, at.line, at.column, at.member, e.clientX, e.clientY);
});

// Длинный тап на слове на телефоне: та же логика, что у правой кнопки мыши.
// На Android contextmenu приходит сам, на iOS — нет, поэтому таймер держим
// здесь; сдвиг пальца (прокрутка) или отпускание таймер отменяют.
$('file-body').addEventListener('pointerdown', (e) => {
  if (e.pointerType !== 'touch' || e.button !== 0) return;
  const tab = findFileTab(fileTab);
  if (!tab || !tab.loaded) return;
  cancelTouchPress();
  const pointerId = e.pointerId;
  const x = e.clientX;
  const y = e.clientY;
  const timer = setTimeout(() => {
    if (!touchPress || touchPress.pointerId !== pointerId) return;
    touchPress = null;
    const live = findFileTab(fileTab);
    if (!live || !live.loaded) return;
    const at = fileWordAt(live, x, y);
    if (!at) return;
    const selection = window.getSelection();
    if (selection) selection.removeAllRanges();
    if (navigator.vibrate) {
      try {
        navigator.vibrate(8);
      } catch {}
    }
    showWordMenu(live, at, x, y);
  }, LONG_PRESS_MS);
  touchPress = { timer, x, y, pointerId };
});
$('file-body').addEventListener('pointermove', (e) => {
  if (e.pointerType !== 'touch' || !touchPress || e.pointerId !== touchPress.pointerId) return;
  if (Math.hypot(e.clientX - touchPress.x, e.clientY - touchPress.y) > LONG_PRESS_MOVE) {
    cancelTouchPress();
  }
});
$('file-body').addEventListener('pointerup', (e) => {
  if (e.pointerType === 'touch') cancelTouchPress();
});
$('file-body').addEventListener('pointercancel', cancelTouchPress);

// Правая кнопка на слове открывает меню: переход к определению и поиск
// использований. На пустом месте остаётся обычное меню браузера.
$('file-body').addEventListener('contextmenu', (e) => {
  const tab = findFileTab(fileTab);
  if (!tab || !tab.loaded) return;
  // Длинный тап уже открыл наше меню: системное меню только гасим.
  if (wordMenu) {
    e.preventDefault();
    cancelTouchPress();
    return;
  }
  // На части браузеров contextmenu от касания приходит без координат.
  const x = e.clientX || (touchPress ? touchPress.x : 0);
  const y = e.clientY || (touchPress ? touchPress.y : 0);
  const at = fileWordAt(tab, x, y);
  if (!at) return;
  e.preventDefault();
  cancelTouchPress();
  showWordMenu(tab, at, x, y);
});

// Клик мимо списка объявлений или меню слова его закрывает.
document.addEventListener('pointerdown', (e) => {
  if (defMenu && !defMenu.contains(e.target)) closeDefMenu();
  if (wordMenu && !wordMenu.contains(e.target)) closeWordMenu();
  if (branchMenu && !branchMenu.contains(e.target) && e.target !== $('files-branch')) {
    closeBranchMenu();
  }
});

// Ветка в шапке панели: список веток репозитория сессии.
$('files-branch').addEventListener('click', showBranchMenu);

// Переключение вкладок с клавиатуры: ← и → по полосе, сессия — первая.
$('file-tabs').addEventListener('keydown', (e) => {
  if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
  const ids = fileTabs.length ? ['', ...fileTabs.map((tab) => tab.id)] : [];
  const at = ids.indexOf(fileTab);
  if (at < 0) return;
  const next = ids[at + (e.key === 'ArrowRight' ? 1 : -1)];
  if (next === undefined) return;
  e.preventDefault();
  if (next === '') activateSessionTab();
  else activateFileTab(next);
  $('file-tabs').querySelector(`.file-tab[data-id="${CSS.escape(next)}"]`)?.focus();
});

document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (closeWordMenu()) {
    e.stopImmediatePropagation();
    return;
  }
  if (closeDefMenu()) {
    e.stopImmediatePropagation();
    return;
  }
  if (closeBranchMenu()) {
    e.stopImmediatePropagation();
    return;
  }
  // Диалог и меню закрываются сами: не закрываем за ними ещё и панель.
  if (document.querySelector('dialog[open]')) return;
  if (!$('favorites-menu').hidden || !$('session-menu').hidden || !$('settings-menu').hidden) return;
  // Один Esc закрывает только одно: файл или панель файлов, но не ещё и
  // нижнюю панель заодно.
  if (fileTab) {
    activateSessionTab();
    e.stopImmediatePropagation();
    return;
  }
  if (fileTabs.length) {
    closeFileView();
    e.stopImmediatePropagation();
    return;
  }
  if (filesPanel.shown) {
    hideFilesPanel(true);
    e.stopImmediatePropagation();
  }
});

// Ширина изменилась: закреп на узком экране превращается в выезжающую панель.
window.addEventListener('resize', syncFilesLayout);

// Сессию открыли: панель помнит своё состояние у агента. Закрыли — панель и
// вкладки к ней больше не относятся.
function resetFilesView() {
  filesPanel.stateAgent = '';
  filesPanel.synced = false;
  filesPanel.agent = '';
  filesPanel.session = '';
  filesPanel.root = '';
  filesPanel.focus = '';
  filesPanel.rev = '';
  filesPanel.branches = [];
  filesPanel.remote = '';
  filesPanel.place = '';
  resetFilesTree();
  closeFileView(false);
  hideFilesPanel(false);
  $('files-title').textContent = uiText('Проект');
  $('files-title').removeAttribute('title');
  renderFilesHead();
  $('files-tree').replaceChildren();
  syncFilesButton();
}

// После переподключения дерево могло измениться, а часть папок — исчезнуть.
function reloadFilesOnReconnect() {
  if (!filesPanel.shown) return;
  resetFilesTree();
  renderFilesTree();
  loadBranches();
  loadFilesDir('');
}
