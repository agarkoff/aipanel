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
  expanded: new Set(),
  nodes: new Map(), // путь -> { entries, error, loading, timer }
  reqs: new Map(), // id команды -> { path, timer }
  focus: '',
};

// Открытые файлы: по вкладке на путь. Текст и готовая разметка остаются в
// вкладке, поэтому переключение не читает файл заново и не теряет прокрутку.
const fileTabs = [];
let fileTab = ''; // путь активной вкладки, '' — файлы не открыты
const fileReqs = new Map(); // id команды -> { path, agent, session, tab, timer }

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

function filesStateOf(agentName) {
  const agent = agents.find((a) => a.name === agentName);
  return agent && agent.files ? agent.files : null;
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
  });
}

function renderFilesPin() {
  const pin = $('files-pin');
  pin.setAttribute('aria-pressed', String(filesPanel.pinned));
  pin.title = filesPanel.pinned ? 'Открепить панель' : 'Закрепить панель';
  pin.setAttribute('aria-label', pin.title);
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
}

// Сессия открыта или сменилась: у неё свой каталог и своё дерево.
function syncFilesSession() {
  if (!selected) return false;
  if (filesPanel.agent === selected.agent && filesPanel.session === selected.session) return false;
  resetFilesTree();
  filesPanel.agent = selected.agent;
  filesPanel.session = selected.session;
  const cur = current();
  const cwd = cur ? cur.session.cwd : '';
  filesPanel.root = cwd;
  $('files-title').textContent = cwd ? baseName(cwd) : 'Проект';
  $('files-title').title = cwd;
  $('files-meta').textContent = cur ? placeFull(cur.session) : '';
  $('files-meta').title = cur ? placeHint(cur.session) : '';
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
    state.error = 'Агент не ответил.';
    renderFilesTree();
  }, FILES_TIMEOUT);
  filesPanel.reqs.set(id, { path, timer });
  if (!send({ t: 'files', id, agent, session, path })) {
    filesPanel.reqs.delete(id);
    clearTimeout(timer);
    node.loading = false;
    node.error = 'Нет соединения с панелью.';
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
    node.error = error || 'Не удалось прочитать папку.';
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
  return fileTabs.some((tab) => tab.path === path);
}

function fmtFileSize(bytes) {
  if (!bytes) return '';
  if (bytes < 1024) return `${bytes} Б`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} КБ`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} МБ`;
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
    // Старый агент присылает записи без ключа: рисованный значок остаётся.
    if (!entry.icon) continue;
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
  const current = entry.path === fileTab;
  const focus = entry.path === (filesPanel.focus || fileTab);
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

  const twist = el('span', state && state.entries && !state.entries.length ? 'tree-twist empty' : 'tree-twist');
  twist.setAttribute('aria-hidden', 'true');
  if (entry.dir) {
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
    else openFile(entry.path);
  });
  row.addEventListener('keydown', onFilesKey);
  nodeEl.append(row);

  if (open) {
    const children = el('div', 'tree-children');
    if (!state || (state.loading && !state.entries && !state.error)) {
      children.append(filesNote('Загрузка…', depth + 1));
    } else if (state.error) {
      children.append(filesNote(state.error, depth + 1, true));
    } else if (state.entries) {
      for (const child of state.entries) children.append(renderFilesEntry(child, depth + 1));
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
  const focusPath = filesPanel.focus || fileTab;
  box.replaceChildren();

  const root = filesPanel.nodes.get('');
  if (!root || (root.loading && !root.entries && !root.error)) {
    box.append(filesNote('Загрузка…', 0));
  } else if (root.error) {
    box.append(filesNote(root.error, 0, true));
  } else if (!root.entries) {
    box.append(filesNote('Загрузка…', 0));
  } else if (!root.entries.length) {
    box.append(filesNote('В проекте нет файлов.', 0));
  } else {
    for (const entry of root.entries) box.append(renderFilesEntry(entry, 0));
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
    row.classList.toggle('current', path === fileTab);
    row.classList.toggle('opened', isFileOpened(path));
    if (path === fileTab) row.setAttribute('aria-selected', 'true');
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
    else openFile(path);
  }
}

// ------------------------------------------------------------ вкладки файлов

function findFileTab(path) {
  return fileTabs.find((tab) => tab.path === path) || null;
}

function openFile(path) {
  if (!selected || !filesPanel.session) return;
  // Лента подагента и файл занимают одно и то же место: одну панель закрываем.
  if (subDrawer) closeSubDrawer();
  let tab = findFileTab(path);
  if (!tab) {
    tab = {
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
    };
    fileTabs.push(tab);
  }
  fileTab = path;
  showFileView();
  renderFileTabs();
  renderFileBody();
  refreshFilesMarks();
  if (!tab.loaded && !tab.loading) loadFileText(tab);
  // Без закрепа панель уезжает: файл открыт, и место теперь у него.
  if (filesPanel.shown && !filesColumn()) hideFilesPanel(true);
}

function loadFileText(tab) {
  const id = String(++cmdSeq);
  tab.loading = true;
  tab.error = '';
  const timer = setTimeout(() => {
    if (!fileReqs.has(id)) return;
    fileReqs.delete(id);
    tab.loading = false;
    tab.error = 'Агент не ответил.';
    if (tab.path === fileTab) renderFileBody();
  }, FILES_TIMEOUT);
  fileReqs.set(id, { path: tab.path, agent: tab.agent, session: tab.session, tab, timer });
  if (!send({ t: 'read_file', id, agent: tab.agent, session: tab.session, path: tab.path })) {
    fileReqs.delete(id);
    clearTimeout(timer);
    tab.loading = false;
    tab.error = 'Нет соединения с панелью.';
    if (tab.path === fileTab) renderFileBody();
    return;
  }
  if (tab.path === fileTab) renderFileBody();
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
  if (tab.path === fileTab) renderFileBody();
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
  tab.error = error || 'Не удалось прочитать файл.';
  if (tab.path === fileTab) renderFileBody();
  return true;
}

function showFileView() {
  $('file-view').hidden = false;
  syncFilesLayout();
  renderHeader();
}

// Закрывает все вкладки: файлы относятся к сессии, как и её панель подагентов.
function closeFileView(sync) {
  clearFileRequests();
  fileTabs.length = 0;
  fileTab = '';
  $('file-tabs').replaceChildren();
  $('file-body').replaceChildren();
  $('file-meta').textContent = '';
  $('file-view').hidden = true;
  syncFilesLayout();
  if (sync !== false) renderHeader();
  refreshFilesMarks();
}

function clearFileRequests() {
  for (const req of fileReqs.values()) clearTimeout(req.timer);
  fileReqs.clear();
}

// Вкладку закрыли: соседняя становится активной, а последняя закрывает панель.
function closeFileTab(path) {
  const at = fileTabs.findIndex((tab) => tab.path === path);
  if (at < 0) return;
  for (const [id, req] of fileReqs) {
    if (req.path !== path || req.agent !== filesPanel.agent || req.session !== filesPanel.session) continue;
    clearTimeout(req.timer);
    fileReqs.delete(id);
  }
  fileTabs.splice(at, 1);
  if (fileTab === path) {
    const next = fileTabs[Math.min(at, fileTabs.length - 1)];
    fileTab = next ? next.path : '';
  }
  if (!fileTab) {
    // Файл открывали из дерева. У выезжающей панели (и на телефоне) вкладка
    // его скрывала, поэтому закрытие последней возвращает туда, откуда пришли:
    // к дереву, а не к ленте. К переписке ведёт «К сессии». У закреплённой
    // колонки дерево и так на месте — там закрытие вкладки открывает ленту.
    const toTree = !filesColumn();
    closeFileView();
    if (toTree) showFilesPanel(true);
  } else {
    renderFileTabs();
    renderFileBody();
    syncFilesLayout();
  }
  refreshFilesMarks();
}

function renderFileTabs() {
  const box = $('file-tabs');
  box.replaceChildren();
  for (const tab of fileTabs) {
    const active = tab.path === fileTab;
    const row = el('div', active ? 'file-tab active' : 'file-tab');
    row.setAttribute('role', 'tab');
    row.setAttribute('aria-selected', String(active));
    row.tabIndex = active ? 0 : -1;
    row.title = tab.path;
    row.dataset.path = tab.path;
    row.append(el('span', 'file-tab-name', tab.name));
    const close = el('button', 'file-tab-x');
    close.type = 'button';
    close.setAttribute('aria-label', `Закрыть ${tab.name}`);
    close.title = 'Закрыть вкладку';
    close.append(icon(['M4.5 4.5l5 5', 'M9.5 4.5l-5 5']));
    close.addEventListener('click', (e) => {
      e.stopPropagation();
      closeFileTab(tab.path);
    });
    row.append(close);
    row.addEventListener('click', () => activateFileTab(tab.path));
    row.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        activateFileTab(tab.path);
      } else if (e.key === 'Delete' || e.key === 'Backspace') {
        e.preventDefault();
        closeFileTab(tab.path);
      }
    });
    box.append(row);
  }
}

function activateFileTab(path) {
  if (fileTab === path) return;
  fileTab = path;
  renderFileTabs();
  renderFileBody();
  refreshFilesMarks();
}

// Содержимое вкладки: путь и размер строкой сверху, текст с номерами строк.
// Разметка каждой вкладки живёт в её собственном узле — переключение вкладок
// не пересобирает её и не теряет место чтения.
function renderFileBody() {
  const tab = findFileTab(fileTab);
  const body = $('file-body');
  if (!tab) {
    body.replaceChildren();
    $('file-meta').textContent = '';
    return;
  }
  const parts = [tab.path];
  if (tab.size) parts.push(tab.truncated ? `${fmtFileSize(tab.size)}, показано начало` : fmtFileSize(tab.size));
  $('file-meta').textContent = parts.join(' · ');
  $('file-meta').title = tab.path;

  if (tab.loading || !tab.loaded) {
    body.replaceChildren(el('div', 'empty', tab.error || 'Загрузка файла…'));
    if (tab.error) body.lastChild.classList.add('error');
    return;
  }
  if (!tab.box) {
    tab.box = fileBox(tab);
    tab.scroll = 0;
  }
  body.replaceChildren(tab.box);
  tab.box.scrollTop = tab.scroll || 0;
}

// Разметка файла: строка за строкой, с номерами и подсветкой по расширению.
function fileBox(tab) {
  const box = el('div', 'file-code');
  const lines = tab.text.split('\n');
  const shown = lines.length > MAX_FILE_LINES ? lines.slice(0, MAX_FILE_LINES) : lines;
  const width = String(shown.length).length;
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
    box.append(el('div', 'file-cut', `Показаны первые ${MAX_FILE_LINES} строк из ${lines.length}.`));
  }
  box.addEventListener('scroll', () => {
    tab.scroll = box.scrollTop;
  });
  return box;
}

// ------------------------------------------------------------ события

$('files-btn').addEventListener('click', toggleFilesPanel);
$('files-close').addEventListener('click', () => hideFilesPanel(true));
$('files-back').addEventListener('click', () => hideFilesPanel(true));
$('files-pin').addEventListener('click', toggleFilesPin);
$('files-refresh').addEventListener('click', refreshFilesTree);
$('file-back').addEventListener('click', () => {
  closeFileView();
  // Кнопка вернула к ленте — фокус уходит к панели, а не в пустоту.
  $('files-btn').focus();
});
$('file-close').addEventListener('click', () => closeFileTab(fileTab));

// Клик по ленте убирает выезжающую панель: она закрывала чтение, и место
// теперь у ленты. Закреплённая колонка остаётся.
$('feed').addEventListener('pointerdown', () => {
  if (filesPanel.shown && !filesColumn()) hideFilesPanel(true);
});

// Переключение вкладок с клавиатуры: ← и → по полосе вкладок.
$('file-tabs').addEventListener('keydown', (e) => {
  if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
  const at = fileTabs.findIndex((tab) => tab.path === fileTab);
  if (at < 0) return;
  const next = fileTabs[at + (e.key === 'ArrowRight' ? 1 : -1)];
  if (!next) return;
  e.preventDefault();
  activateFileTab(next.path);
  renderFileTabs();
  $('file-tabs').querySelector(`.file-tab[data-path="${CSS.escape(next.path)}"]`)?.focus();
});

document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  // Диалог и меню закрываются сами: не закрываем за ними ещё и панель.
  if (document.querySelector('dialog[open]')) return;
  if (!$('favorites-menu').hidden || !$('session-menu').hidden) return;
  if (fileTab) {
    closeFileView();
    return;
  }
  if (filesPanel.shown) hideFilesPanel(true);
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
  resetFilesTree();
  closeFileView(false);
  hideFilesPanel(false);
  $('files-title').textContent = 'Проект';
  $('files-title').removeAttribute('title');
  $('files-meta').textContent = '';
  $('files-tree').replaceChildren();
  syncFilesButton();
}

// После переподключения дерево могло измениться, а часть папок — исчезнуть.
function reloadFilesOnReconnect() {
  if (!filesPanel.shown) return;
  resetFilesTree();
  renderFilesTree();
  loadFilesDir('');
}
