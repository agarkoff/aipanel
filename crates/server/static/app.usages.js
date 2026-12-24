'use strict';

// Нижняя панель результатов поиска использований и общая полоса вкладок
// нижних панелей (Git, терминал, использования), как окно инструментов в IDEA.
// Само слово ищет агент по разобранным файлам проекта; панель показывает
// найденное, сгруппированное по файлам, и открывает файл на строке нажатия.

const USAGES_TIMEOUT = 30000;

const usagesPanel = {
  agent: '',
  session: '',
  shown: false, // панель открыта
  everShown: false, // поиск уже запускали: вкладка остаётся в полосе
  loading: false,
  error: '',
  name: '',
  usages: [],
  reqId: '',
  // Последний запрос: по нему работает кнопка «Обновить».
  last: null,
  // Откуда пришли результаты: по этим полям открывается строка результата.
  reqMeta: null,
  height: 0, // высота панели; 0 — по умолчанию из стилей
  heightDragging: false,
};

const usagesReqs = new Map(); // id команды -> { last, timer }
let bottomTab = ''; // активная вкладка нижней панели: git | term | usages | ''
let wordMenu = null; // контекстное меню слова в файле

// ------------------------------------------------------------ вкладки нижней панели

function bottomPanelOpen(tab) {
  if (tab === 'git') return typeof gitPanel !== 'undefined' && gitPanel.shown;
  if (tab === 'term') return typeof termPanel !== 'undefined' && termPanel.shown;
  if (tab === 'usages') return usagesPanel.shown;
  return false;
}

function bottomTabCount() {
  const badge = $('bottom-tab-usages-count');
  if (usagesPanel.loading) {
    badge.hidden = false;
    badge.textContent = '…';
    return;
  }
  const n = usagesPanel.usages.length;
  badge.hidden = !n;
  badge.textContent = n ? String(n) : '';
}

// Показать ровно ту нижнюю панель, которая выбрана вкладкой. Открытость Git и
// терминала хранится отдельно (её помнит агент), а здесь решается, какая из
// открытых панелей сейчас видна.
function syncBottomPanels() {
  const gitOpen = typeof gitPanel !== 'undefined' && gitPanel.shown;
  const termOpen = typeof termPanel !== 'undefined' && termPanel.shown;
  const usagesOpen = usagesPanel.shown;
  if (!bottomPanelOpen(bottomTab)) {
    bottomTab = gitOpen ? 'git' : termOpen ? 'term' : usagesOpen ? 'usages' : '';
  }
  $('git-view').hidden = !(bottomTab === 'git' && gitOpen);
  $('term-view').hidden = !(bottomTab === 'term' && termOpen);
  $('usages-view').hidden = !(bottomTab === 'usages' && usagesOpen);
  const any = gitOpen || termOpen || usagesOpen;
  $('bottom-tabs').hidden = !any;
  const cur = current();
  const available = {
    git: Boolean(cur && cur.session.repo),
    term: Boolean(cur),
    usages: usagesPanel.everShown,
  };
  for (const [name, id] of [
    ['git', 'bottom-tab-git'],
    ['term', 'bottom-tab-term'],
    ['usages', 'bottom-tab-usages'],
  ]) {
    const button = $(id);
    button.hidden = !available[name];
    const on = any && bottomTab === name;
    button.classList.toggle('on', on);
    button.setAttribute('aria-selected', String(on));
  }
  bottomTabCount();
  syncUsagesResize();
  if (typeof syncGitResize === 'function') syncGitResize();
  if (typeof syncTerminalResize === 'function') syncTerminalResize();
}

function selectBottomPanelTab(tab) {
  if (!bottomPanelOpen(tab)) {
    if (tab === 'git') {
      showGitPanel(true);
      return;
    }
    if (tab === 'term') {
      showTerminalPanel(true);
      return;
    }
    if (tab === 'usages') {
      showUsagesPanel();
      return;
    }
  }
  bottomTab = tab;
  syncBottomPanels();
  if (typeof syncGitButton === 'function') syncGitButton();
  if (typeof syncTerminalButton === 'function') syncTerminalButton();
}

// ------------------------------------------------------------ высота панели

function usagesHeightBounds() {
  const max = Math.max(140, Math.min(640, window.innerHeight - 240));
  return { min: 140, max };
}

function applyUsagesHeight(height) {
  let value = Number(height) > 0 ? Math.min(Math.round(Number(height)), 2000) : 0;
  const box = $('usages-view');
  const phone = window.matchMedia('(max-width: 760px)').matches;
  if (value && !box.hidden) {
    const { min, max } = usagesHeightBounds();
    value = Math.min(max, Math.max(min, value));
  }
  usagesPanel.height = value;
  if (value && !phone) box.style.height = `${value}px`;
  else box.style.height = '';
  syncUsagesResize();
}

function syncUsagesResize() {
  const split = $('usages-resize');
  const shown = !$('usages-view').hidden && !window.matchMedia('(max-width: 760px)').matches;
  split.hidden = !shown;
  if (shown) {
    split.setAttribute(
      'aria-valuenow',
      String(Math.round($('usages-view').getBoundingClientRect().height)),
    );
  }
}

function setUsagesHeight(height) {
  const { min, max } = usagesHeightBounds();
  usagesPanel.height = Math.round(Math.min(max, Math.max(min, height)));
  $('usages-view').style.height = `${usagesPanel.height}px`;
  syncUsagesResize();
}

function startUsagesResize(e) {
  if (e.button !== 0) return;
  const box = $('usages-view');
  if (box.hidden) return;
  e.preventDefault();
  usagesPanel.heightDragging = true;
  $('usages-resize').classList.add('dragging');
  document.body.classList.add('usages-height-resizing');
  const startY = e.clientY;
  const startHeight = box.getBoundingClientRect().height;
  const move = (ev) => setUsagesHeight(startHeight - (ev.clientY - startY));
  const done = () => {
    usagesPanel.heightDragging = false;
    $('usages-resize').classList.remove('dragging');
    document.body.classList.remove('usages-height-resizing');
    document.removeEventListener('pointermove', move);
    document.removeEventListener('pointerup', done);
    document.removeEventListener('pointercancel', done);
  };
  document.addEventListener('pointermove', move);
  document.addEventListener('pointerup', done);
  document.addEventListener('pointercancel', done);
}

function onUsagesResizeKey(e) {
  if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
  e.preventDefault();
  const height = $('usages-view').getBoundingClientRect().height;
  setUsagesHeight(height + (e.key === 'ArrowUp' ? 24 : -24));
}

// ------------------------------------------------------------ запрос и панель

function showUsagesPanel() {
  if (!selected) return;
  usagesPanel.shown = true;
  usagesPanel.everShown = true;
  bottomTab = 'usages';
  if (usagesPanel.height) applyUsagesHeight(usagesPanel.height);
  syncBottomPanels();
  if (typeof syncGitButton === 'function') syncGitButton();
  if (typeof syncTerminalButton === 'function') syncTerminalButton();
}

function hideUsagesPanel() {
  if (!usagesPanel.shown) return;
  usagesPanel.shown = false;
  syncBottomPanels();
  if (typeof syncGitButton === 'function') syncGitButton();
  if (typeof syncTerminalButton === 'function') syncTerminalButton();
}

function requestUsages(tab, word, line, column, member) {
  if (!tab || !selected) return;
  const commit = tab.kind === 'file' ? '' : tab.hash || '';
  const label = tab.kind === 'file' ? '' : tab.label || '';
  sendUsagesRequest({
    tab,
    path: tab.path,
    name: word,
    line,
    column,
    member: Boolean(member),
    commit,
    label,
    agent: tab.agent,
    session: tab.session,
  });
}

function sendUsagesRequest(last) {
  closeDefMenu?.();
  closeWordMenu();
  const id = String(++cmdSeq);
  const timer = setTimeout(() => {
    if (!usagesReqs.has(id)) return;
    usagesReqs.delete(id);
    if (usagesPanel.reqId !== id) return;
    usagesPanel.loading = false;
    usagesPanel.usages = [];
    usagesPanel.error = uiText('Агент не ответил.');
    renderUsagesPanel();
    syncBottomPanels();
  }, USAGES_TIMEOUT);
  usagesReqs.set(id, { last, timer });
  usagesPanel.last = last;
  usagesPanel.agent = last.agent;
  usagesPanel.session = last.session;
  usagesPanel.name = last.name;
  usagesPanel.usages = [];
  usagesPanel.error = '';
  usagesPanel.loading = true;
  usagesPanel.reqId = id;
  usagesPanel.reqMeta = {
    tab: last.tab,
    commit: last.commit,
    label: last.label,
    agent: last.agent,
    session: last.session,
  };
  showUsagesPanel();
  renderUsagesPanel();
  if (
    !send({
      t: 'usages',
      id,
      agent: last.agent,
      session: last.session,
      path: last.path,
      name: last.name,
      line: last.line,
      column: last.column,
      member: last.member,
      commit: last.commit,
    })
  ) {
    clearTimeout(timer);
    usagesReqs.delete(id);
    usagesPanel.loading = false;
    usagesPanel.error = uiText('Нет соединения с панелью.');
    renderUsagesPanel();
    syncBottomPanels();
  }
}

function onUsages(msg) {
  const req = usagesReqs.get(msg.id);
  if (!req) return false;
  usagesReqs.delete(msg.id);
  clearTimeout(req.timer);
  if (usagesPanel.reqId !== msg.id) return true;
  usagesPanel.loading = false;
  if (msg.error) {
    usagesPanel.error = String(msg.error);
    usagesPanel.usages = [];
  } else {
    usagesPanel.error = '';
    usagesPanel.name = msg.name ? String(msg.name) : usagesPanel.name;
    usagesPanel.usages = Array.isArray(msg.usages) ? msg.usages : [];
  }
  renderUsagesPanel();
  syncBottomPanels();
  return true;
}

function onUsagesError(id, error) {
  const req = usagesReqs.get(id);
  if (!req) return false;
  usagesReqs.delete(id);
  clearTimeout(req.timer);
  if (usagesPanel.reqId === id) {
    usagesPanel.loading = false;
    usagesPanel.usages = [];
    usagesPanel.error = error || uiText('Не удалось найти использования.');
    renderUsagesPanel();
    syncBottomPanels();
  }
  return true;
}

function usageLineText(text, name) {
  const node = document.createDocumentFragment();
  const raw = String(text || '');
  if (!name) {
    node.append(document.createTextNode(raw));
    return node;
  }
  let pos = 0;
  while (pos < raw.length) {
    const at = raw.indexOf(name, pos);
    if (at < 0) {
      node.append(document.createTextNode(raw.slice(pos)));
      break;
    }
    const before = at > 0 ? raw[at - 1] : '';
    const after = raw[at + name.length] || '';
    const boundary =
      (at === 0 || !isWordChar(before)) &&
      (at + name.length >= raw.length || !isWordChar(after));
    if (!boundary) {
      node.append(document.createTextNode(raw.slice(pos, at + 1)));
      pos = at + 1;
      continue;
    }
    if (at > pos) node.append(document.createTextNode(raw.slice(pos, at)));
    node.append(el('mark', 'usage-word', name));
    pos = at + name.length;
  }
  return node;
}

function pluralRu(n, one, few, many) {
  if (uiLocale === 'en') return n === 1 ? one : many;
  const mod10 = n % 10;
  const mod100 = n % 100;
  if (mod10 === 1 && mod100 !== 11) return one;
  if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) return few;
  return many;
}

function renderUsagesPanel() {
  const body = $('usages-body');
  const nameEl = $('usages-name');
  const metaEl = $('usages-meta');
  const refresh = $('usages-refresh');
  nameEl.textContent = usagesPanel.name || '';
  nameEl.title = usagesPanel.name || '';
  body.replaceChildren();
  refresh.hidden = !usagesPanel.last;
  if (usagesPanel.loading) {
    metaEl.textContent = '';
    body.append(el('div', 'empty', uiText('Ищем использования…')));
    bottomTabCount();
    return;
  }
  if (usagesPanel.error) {
    metaEl.textContent = '';
    const box = el('div', 'empty error', usagesPanel.error);
    body.append(box);
    bottomTabCount();
    return;
  }
  const list = usagesPanel.usages;
  if (!list.length) {
    metaEl.textContent = '0';
    body.append(
      el(
        'div',
        'empty',
        usagesPanel.name
          ? uiFormat`Использования «${usagesPanel.name}» не найдены.`
          : uiText('Здесь появятся использования символа.'),
      ),
    );
    bottomTabCount();
    return;
  }
  const files = new Set(list.map((u) => u.path)).size;
  metaEl.textContent = `${list.length} ${pluralRu(list.length, uiText('использование'), uiText('использования'), uiText('использований'))} · ${files} ${pluralRu(files, uiText('файл'), uiText('файла'), uiText('файлов'))}`;
  let currentPath = '';
  let groupList = null;
  for (const usage of list) {
    if (usage.path !== currentPath) {
      currentPath = usage.path;
      const group = el('div', 'usage-group');
      const head = el('div', 'usage-file-head');
      const pathEl = el('span', 'usage-file-path', usage.path);
      pathEl.title = usage.path;
      head.append(pathEl);
      group.append(head);
      groupList = el('div', 'usage-list');
      group.append(groupList);
      body.append(group);
    }
    const row = el('button', `usage-row${usage.definition ? ' is-def' : ''}`);
    row.type = 'button';
    row.dataset.path = usage.path;
    row.dataset.line = String(usage.line || 0);
    row.dataset.column = String(usage.column || 0);
    const lineNo = el('span', 'usage-line', String(usage.line || 0));
    const textEl = el('span', 'usage-text');
    textEl.append(usageLineText(usage.text, usage.name || usagesPanel.name));
    row.append(lineNo, textEl);
    if (usage.definition) row.append(el('span', 'usage-badge', uiText('объявление')));
    row.addEventListener('click', () => openUsage(usage));
    groupList.append(row);
  }
  for (const group of body.querySelectorAll('.usage-group')) {
    const count = group.querySelectorAll('.usage-row').length;
    group
      .querySelector('.usage-file-head')
      ?.append(el('span', 'usage-file-count', `${count} ${pluralRu(count, uiText('место'), uiText('места'), uiText('мест'))}`));
  }
  bottomTabCount();
}

function openUsage(usage) {
  if (!usage || !usage.path) return;
  const meta = usagesPanel.reqMeta || {
    commit: '',
    label: '',
    agent: usagesPanel.agent,
    session: usagesPanel.session,
  };
  gotoDefinition(
    {
      path: usage.path,
      line: Number(usage.line) || 0,
      column: Number(usage.column) || 0,
      name: usage.name || usagesPanel.name,
      changed: Boolean(usage.changed),
    },
    { ...meta },
  );
}

function resetUsagesView() {
  for (const req of usagesReqs.values()) clearTimeout(req.timer);
  usagesReqs.clear();
  usagesPanel.agent = '';
  usagesPanel.session = '';
  usagesPanel.shown = false;
  usagesPanel.everShown = false;
  usagesPanel.loading = false;
  usagesPanel.error = '';
  usagesPanel.name = '';
  usagesPanel.usages = [];
  usagesPanel.reqId = '';
  usagesPanel.last = null;
  usagesPanel.reqMeta = null;
  usagesPanel.height = 0;
  $('usages-view').style.height = '';
  $('usages-body').replaceChildren();
  $('usages-name').textContent = '';
  $('usages-meta').textContent = '';
  syncBottomPanels();
}

// ------------------------------------------------------------ контекстное меню слова

function closeWordMenu() {
  if (!wordMenu) return false;
  wordMenu.remove();
  wordMenu = null;
  return true;
}

function showWordMenu(tab, at, x, y) {
  closeWordMenu();
  closeDefMenu();
  const menu = el('div', 'def-menu word-menu');
  menu.id = 'word-menu';
  menu.setAttribute('role', 'menu');
  menu.append(el('div', 'def-head', at.word));
  const defItem = el('button', 'def-item word-item');
  defItem.type = 'button';
  defItem.setAttribute('role', 'menuitem');
  defItem.append(el('span', 'def-name', uiText('Перейти к определению')));
  defItem.addEventListener('click', () => {
    closeWordMenu();
    requestDefinition(tab, at.word, at.line, at.column, at.member, x, y);
  });
  const useItem = el('button', 'def-item word-item');
  useItem.type = 'button';
  useItem.setAttribute('role', 'menuitem');
  useItem.append(el('span', 'def-name', uiText('Где используется')));
  useItem.addEventListener('click', () => {
    closeWordMenu();
    requestUsages(tab, at.word, at.line, at.column, at.member);
  });
  menu.append(defItem, useItem);
  menu.addEventListener('keydown', (e) => {
    const items = [...menu.querySelectorAll('.def-item')];
    const atIndex = items.indexOf(document.activeElement);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const next =
        items[(atIndex + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length];
      next?.focus();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeWordMenu();
    }
  });
  document.body.append(menu);
  placeDefPopup(menu, x, y);
  wordMenu = menu;
  menu.querySelector('.def-item')?.focus();
}

// ------------------------------------------------------------ события

for (const button of document.querySelectorAll('.bottom-tab')) {
  button.addEventListener('click', () => selectBottomPanelTab(button.dataset.tab));
}
$('usages-close').addEventListener('click', hideUsagesPanel);
$('usages-refresh').addEventListener('click', () => {
  if (usagesPanel.last) sendUsagesRequest({ ...usagesPanel.last });
});
$('usages-resize').addEventListener('pointerdown', startUsagesResize);
$('usages-resize').addEventListener('keydown', onUsagesResizeKey);
$('usages-resize').addEventListener('dblclick', () => applyUsagesHeight(0));

window.addEventListener('resize', () => {
  if (!usagesPanel.shown) return;
  if (usagesPanel.height) applyUsagesHeight(usagesPanel.height);
  syncUsagesResize();
});

document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (!usagesPanel.shown || bottomTab !== 'usages') return;
  if (document.querySelector('dialog[open]')) return;
  if (!$('favorites-menu').hidden || !$('session-menu').hidden || !$('settings-menu').hidden) return;
  if (fileTab || filesPanel.shown) return;
  hideUsagesPanel();
});
