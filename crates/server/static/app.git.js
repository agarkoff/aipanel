'use strict';

// Нижняя панель Git открытой сессии — как окно Git в IDEA: история коммитов
// текущей ветки. Читает её агент на машине сессии, когда панель открывают:
// история в частый опрос сессий не входит. Открытость панели помнит агент
// (`git.json`), поэтому она стоит одинаково во всех браузерах и на всех
// устройствах.

const GIT_TIMEOUT = 15000;

const pad2 = (n) => String(n).padStart(2, '0');

// Дата коммита в списке: сегодня и вчера — словами, дальше `дд.мм.гггг`; время
// всегда `чч:мм`. Полная дата с секундами остаётся в подсказке строки.
function gitWhen(ts) {
  if (!ts) return { text: '', title: '' };
  const d = new Date(ts);
  const now = new Date();
  const day = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  // Разница полуночей, округлённая до дней: перевод часов не должен
  // превращать «вчера» в два дня, а «сегодня» — в сутки.
  const days = Math.round((today - day) / 86_400_000);
  const time = `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  const date = `${pad2(d.getDate())}.${pad2(d.getMonth() + 1)}.${d.getFullYear()}`;
  const text = days === 0 ? `today ${time}` : days === 1 ? `yesterday ${time}` : `${date} ${time}`;
  return { text, title: d.toLocaleString() };
}

// Дата в подробностях: всегда `дд.мм.гггг чч:мм`, без «сегодня» — по ней
// сверяют, а не узнают, как давно это было.
function gitStamp(ts) {
  if (!ts) return '';
  const d = new Date(ts);
  return `${pad2(d.getDate())}.${pad2(d.getMonth() + 1)}.${d.getFullYear()} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

const gitPanel = {
  agent: '', // агент открытой сессии
  session: '',
  shown: false,
  loading: false,
  loaded: false,
  branch: '',
  commits: [],
  error: '',
  req: '', // id текущего запроса истории
  reqMode: '', // 'replace' — история заново, 'more' — догрузка порции
  timer: null,
  focus: '',
  // Выделение строк истории: обычное нажатие — один коммит, Ctrl — добавить
  // или убрать, Shift — диапазон от прошлого нажатия. Два и более выбранных
  // коммита показывают справа общий дифф, как в RustRover.
  selected: new Set(),
  anchor: '', // строка, от которой тянется диапазон Shift
  // История грузится порциями: сколько уже загружено, какая порция и есть ли
  // ещё. При прокрутке к низу панель просит следующую заранее.
  page: 200,
  skip: 0,
  hasMore: true,
  more: false,
  moreError: '',
  // Открытость только что переключили: пока сервер не подтвердил, старое
  // состояние из списка агентов не должно закрыть панель обратно.
  pending: null,
  // Подробности выбранного коммита: панель справа от истории, как в IDEA.
  detail: null,
  detailHash: '',
  detailBase: '', // начало диапазона, если выбран не один коммит
  detailReq: '',
  detailTimer: null,
  detailLoading: false,
  detailError: '',
  detailOpen: false, // на телефоне панель накрывает список — открыта ли она
  detailWidth: 0, // ширина панели подробностей; 0 — по умолчанию
  // Загруженные заранее подробности соседних коммитов: клик по строке не ждёт
  // агента. `detailPending` — запросы в пути (id → хеш).
  detailCache: new Map(),
  detailPending: new Map(),
  prefetchTimer: null,
  dragging: false, // тянут разделитель ширины
  panelHeight: 0, // высота панели; 0 — по умолчанию
  heightDragging: false, // тянут верхний край панели
  collapsed: new Set(), // свёрнутые папки дерева файлов (полные пути)
  fileSelected: '', // выделенный файл в дереве подробностей (путь)
  jump: '', // хеш, к строке которого нужно перейти (короткий или полный)
  reveal: '', // строку с этим хешем прокрутить и выделить после отрисовки
  // Фильтры истории, как в окне Git в IDEA: поиск по хешу или тексту, ветка,
  // автор и период. Всё это уходит агенту, а не отсеивает уже загруженное:
  // поиск должен видеть всю историю, а не первую порцию.
  query: '', // текст поля поиска
  regex: false, // `.*` — искать регулярное выражение
  caseSensitive: false, // `Cc` — учитывать регистр
  branchFilter: '', // выбранная ветка; пусто — все ветки
  userFilter: '', // выбранный автор; пусто — все
  since: 0, // начало периода, мс; 0 — без ограничения
  until: 0, // конец периода, мс; 0 — без ограничения
  datePreset: 'all', // 'all' | '24h' | '7d' | 'custom' — что выбрано в Date
  searchTimer: null, // задержка поиска на ввод
  branches: [], // ветки репозитория для фильтра
  branchReq: '', // id запроса веток
  authors: [], // авторы, встреченные в загруженной истории
  recent: [], // недавние запросы поиска, новые в начале
  cherryReq: '', // id запроса cherry-pick
  cherryTimer: null, // ожидание ответа агента на cherry-pick
  menuAnchor: '', // id открытого меню фильтра (для перерисовки)
};

// ------------------------------------------------------------ хеши в ленте

// Ссылка на коммит прямо в ответе агента: подчёркивание чёрточками, подсказка
// с подробностями при наведении и переход к строке нижней панели Git по клику.
// Подробности берём тем же запросом `commit`, что и панель, и запоминаем: одно
// наведение не должно превращаться в чтение git при каждом движении мыши.
const GIT_HASH_CACHE = 80;
const gitHashInfo = new Map(); // `агент\0сессия\0хеш` → CommitDetail
const gitHashMissing = new Set(); // того же вида: коммита в репозитории нет
const gitHashAsks = new Map(); // id запроса → { key, hash, agent, session, links }
const gitHashTimers = new Map(); // id запроса → таймер

function gitHashKey(agent, session, hash) {
  return `${agent}\u0000${session}\u0000${String(hash || '').toLowerCase()}`;
}

function rememberGitHash(agent, session, hash, commit) {
  if (!commit) return;
  const keys = [gitHashKey(agent, session, hash)];
  if (commit.hash) keys.push(gitHashKey(agent, session, commit.hash));
  for (const key of keys) {
    gitHashInfo.set(key, commit);
    gitHashMissing.delete(key);
  }
  while (gitHashInfo.size > GIT_HASH_CACHE) {
    gitHashInfo.delete(gitHashInfo.keys().next().value);
  }
}

// Помнить, что коммита в репозитории сессии нет: второй раз агента не
// спрашиваем, а при наведении показываем, почему подсказки с подробностями нет.
function forgetGitHash(key) {
  gitHashMissing.add(key);
  while (gitHashMissing.size > GIT_HASH_CACHE * 4) {
    gitHashMissing.delete(gitHashMissing.values().next().value);
  }
}

// Подсказка к хешу — своя плашка, в стиле «Обсудить / Копировать» у выделенного
// текста: крупнее системной подсказки, с отдельными строками для описания,
// автора, веток и тегов. Ветки идут столбиком в порядке актуальности — его
// готовит агент вместе с подробностями коммита.
const gitPop = { box: null, link: null, showTimer: 0, closeTimer: 0, watch: 0, hover: false };

function gitPopRow(label, value) {
  const row = el('div', 'git-pop-row');
  row.append(el('span', 'git-pop-label', label), value);
  return row;
}

function gitPopBox() {
  if (gitPop.box) return gitPop.box;
  const box = el('div', 'git-pop');
  box.hidden = true;
  box.setAttribute('role', 'tooltip');
  // На плашку наводят мышью: так её текст можно дочитать и выделить, не
  // торопясь. Пока курсор на ней, уход с хеша её не закрывает.
  box.addEventListener('mouseenter', () => {
    gitPop.hover = true;
    clearTimeout(gitPop.closeTimer);
    gitPop.closeTimer = 0;
  });
  box.addEventListener('mouseleave', () => {
    gitPop.hover = false;
    closeGitHashPopSoon();
  });
  document.body.append(box);
  gitPop.box = box;
  return box;
}

function fillGitHashPop(link, commit) {
  if (!commit) return;
  const box = gitPopBox();
  const parts = [];
  if (commit.ts) parts.push(el('div', 'git-pop-when', gitStamp(commit.ts)));
  parts.push(el('div', 'git-pop-subject', commit.subject || uiText('(без темы)')));
  const body = String(commit.body || '').trim();
  if (body) parts.push(el('div', 'git-pop-body', body.length > 600 ? `${body.slice(0, 599)}…` : body));

  const rows = el('div', 'git-pop-rows');
  if (commit.author) rows.append(gitPopRow(uiText('Автор'), el('span', 'git-pop-value', commit.author)));
  const branches = Array.isArray(commit.branches) ? commit.branches : [];
  if (branches.length) {
    const list = el('span', 'git-pop-branches');
    // Сотня веток в подсказке не нужна: показываем первые, остальное — числом.
    for (const branch of branches.slice(0, 12)) {
      list.append(
        el('span', branch.current ? 'git-pop-branch current' : 'git-pop-branch', String(branch.name || '')),
      );
    }
    if (branches.length > 12) list.append(el('span', 'git-pop-more', uiFormat`ещё ${branches.length - 12}`));
    rows.append(gitPopRow(uiText('Ветки'), list));
  }
  const tags = Array.isArray(commit.tags) ? commit.tags : [];
  if (tags.length) {
    const list = el('span', 'git-pop-tags');
    for (const tag of tags.slice(0, 8)) list.append(el('span', 'git-pop-tag', String(tag)));
    if (tags.length > 8) list.append(el('span', 'git-pop-more', uiFormat`ещё ${tags.length - 8}`));
    rows.append(gitPopRow(uiText('Теги'), list));
  }
  if (rows.childElementCount) parts.push(rows);
  box.replaceChildren(...parts);
}

function fillGitHashMissingPop(link) {
  const box = gitPopBox();
  const hash = String(link.dataset.hash || link.textContent || '');
  box.replaceChildren(
    el('div', 'git-pop-subject', uiFormat`Коммит ${hash} не найден в репозитории сессии`),
    el('div', 'git-pop-body', uiText('Такого коммита нет в репозитории, открытом для этой сессии.')),
  );
}

const GIT_POP_GAP = 6;
const GIT_POP_MARGIN = 8;

function placeGitHashPop(link) {
  const box = gitPop.box;
  if (!box || box.hidden) return;
  // Размер считаем по всему содержимому: прошлое размещение могло урезать
  // высоту под короткий экран, и без сброса плашка так и осталась бы низкой.
  box.style.maxHeight = '';
  box.style.overflowY = '';
  const rect = link.getBoundingClientRect();
  const w = box.offsetWidth;
  const h = box.offsetHeight;
  const left = Math.max(
    GIT_POP_MARGIN,
    Math.min(rect.left, window.innerWidth - w - GIT_POP_MARGIN),
  );
  const below = window.innerHeight - GIT_POP_MARGIN - rect.bottom - GIT_POP_GAP;
  const above = rect.top - GIT_POP_GAP - GIT_POP_MARGIN;
  let top;
  let limit = 0;
  if (h <= below) {
    top = rect.bottom + GIT_POP_GAP;
  } else if (h <= above) {
    top = rect.top - GIT_POP_GAP - h;
  } else if (below >= above) {
    // Места с обеих сторон не хватает на всю плашку. Берём сторону, где его
    // больше, и урезаем высоту по ней: иначе прижатая к краю экрана плашка
    // накрыла бы сам хеш — курсор с него пропал бы, а клик не дошёл бы до
    // ссылки.
    limit = Math.max(0, Math.floor(below));
    top = rect.bottom + GIT_POP_GAP;
  } else {
    limit = Math.max(0, Math.floor(above));
    top = rect.top - GIT_POP_GAP - limit;
  }
  if (limit > 0) {
    box.style.maxHeight = `${limit}px`;
    box.style.overflowY = 'auto';
  }
  box.style.left = `${Math.round(left)}px`;
  box.style.top = `${Math.round(Math.max(GIT_POP_MARGIN, top))}px`;
}

function hideGitHashPop() {
  clearTimeout(gitPop.showTimer);
  clearTimeout(gitPop.closeTimer);
  clearInterval(gitPop.watch);
  gitPop.showTimer = 0;
  gitPop.closeTimer = 0;
  gitPop.watch = 0;
  gitPop.hover = false;
  gitPop.link = null;
  if (gitPop.box) gitPop.box.hidden = true;
}

// Между хешем и плашкой зазор в несколько пикселей, и курсор проходит его
// мгновенно. Не закрываем сразу: пока мышь переходит зазор, даём ей время
// добраться до плашки, иначе она пропадала на полпути — ни дочитать описание,
// ни выделить его было нельзя.
function closeGitHashPopSoon() {
  if (gitPop.hover) return;
  clearTimeout(gitPop.closeTimer);
  gitPop.closeTimer = setTimeout(() => {
    gitPop.closeTimer = 0;
    if (!gitPop.hover) hideGitHashPop();
  }, 220);
}

function watchGitHashPop() {
  // Сообщение могло перерисоваться под мышью — тогда плашку убираем.
  clearInterval(gitPop.watch);
  gitPop.watch = setInterval(() => {
    if (!gitPop.link || !gitPop.link.isConnected) hideGitHashPop();
  }, 250);
}

// Открыть плашку с уже пришедшими подробностями. Размер считается один раз, по
// готовому содержимому, поэтому она не появляется маленькой внизу и потом не
// переезжает выше хеша.
function openGitHashPop(link) {
  if (!link.gitCommit) return;
  gitPop.link = link;
  fillGitHashPop(link, link.gitCommit);
  const box = gitPopBox();
  box.hidden = false;
  placeGitHashPop(link);
  watchGitHashPop();
}

function openGitHashMissingPop(link) {
  gitPop.link = link;
  fillGitHashMissingPop(link);
  const box = gitPopBox();
  box.hidden = false;
  placeGitHashPop(link);
  watchGitHashPop();
}

function showGitHashPop(link) {
  clearTimeout(gitPop.showTimer);
  clearTimeout(gitPop.closeTimer);
  gitPop.showTimer = 0;
  gitPop.closeTimer = 0;
  // Перешли на другую ссылку — прежняя плашка больше не нужна.
  if (gitPop.link && gitPop.link !== link) {
    clearInterval(gitPop.watch);
    gitPop.watch = 0;
    if (gitPop.box) gitPop.box.hidden = true;
  }
  gitPop.link = link;
  // Без подробностей плашку не показываем: сначала придёт ответ агента, и
  // только потом она появится в окончательном размере и на своём месте.
  if (!link.gitCommit && !link.gitMissing) return;
  // Небольшая задержка: проезжающая мимо мышь не должна оставлять плашки.
  gitPop.showTimer = setTimeout(() => {
    gitPop.showTimer = 0;
    if (gitPop.link !== link || !link.isConnected) return;
    if (link.gitMissing) openGitHashMissingPop(link);
    else openGitHashPop(link);
  }, 120);
}

function applyGitHashInfo(link, commit) {
  if (!link) return;
  link.gitCommit = commit;
  link.gitMissing = false;
  if (commit.hash) link.dataset.full = commit.hash;
  // Ссылка всё ещё под мышью — показываем плашку уже с подробностями.
  if (gitPop.link === link) {
    clearTimeout(gitPop.showTimer);
    gitPop.showTimer = 0;
    openGitHashPop(link);
  }
}

// Коммита в репозитории сессии нет: ссылку не убираем — иначе она пропадала
// прямо под курсором, да и перерисовка меняла бы текст. Помечаем и при
// наведении показываем короткую плашку с причиной.
function markGitHashMissing(link) {
  if (!link) return;
  const first = !link.gitMissing;
  link.gitMissing = true;
  if (!first) return;
  if (gitPop.link === link && (link.matches(':hover') || document.activeElement === link || !gitPop.closeTimer)) {
    clearTimeout(gitPop.showTimer);
    gitPop.showTimer = 0;
    openGitHashMissingPop(link);
  }
}

// Подробности могли уже загрузиться для панели — тогда агента не спрашиваем.
function cachedGitCommit(agent, session, hash) {
  if (gitPanel.agent !== agent || gitPanel.session !== session) return null;
  const want = String(hash || '').toLowerCase();
  if (!want) return null;
  for (const commit of gitPanel.detailCache.values()) {
    const full = String(commit.hash || '').toLowerCase();
    if (full === want || full.startsWith(want)) return commit;
  }
  return null;
}

function loadGitHashInfo(link, agent, session, hash) {
  const want = String(hash || '').toLowerCase();
  if (!want || !agent || !session) return;
  const key = gitHashKey(agent, session, want);
  const known = gitHashInfo.get(key);
  if (known) {
    applyGitHashInfo(link, known);
    return;
  }
  if (gitHashMissing.has(key)) {
    markGitHashMissing(link);
    return;
  }
  const cached = cachedGitCommit(agent, session, want);
  if (cached) {
    rememberGitHash(agent, session, want, cached);
    applyGitHashInfo(link, cached);
    return;
  }
  // Такой запрос уже в пути: подсказку получит и эта ссылка.
  for (const ask of gitHashAsks.values()) {
    if (ask.key !== key) continue;
    if (link) ask.links.add(link);
    return;
  }
  const id = String(++cmdSeq);
  const ask = { key, hash: want, agent, session, links: new Set(link ? [link] : []) };
  gitHashAsks.set(id, ask);
  gitHashTimers.set(
    id,
    setTimeout(() => {
      if (!gitHashAsks.delete(id)) return;
      gitHashTimers.delete(id);
    }, GIT_TIMEOUT),
  );
  if (!send({ t: 'commit', id, agent, session, hash: want })) {
    clearTimeout(gitHashTimers.get(id));
    gitHashTimers.delete(id);
    gitHashAsks.delete(id);
  }
}

// Ошибка значит, что такого коммита нет. Остальные ошибки (агент не в сети,
// каталог недоступен) — временные: ссылку оставляем, наведение повторит запрос.
function gitHashMissingError(error) {
  if (!error) return true;
  return /не найден|bad object|unknown revision|not a valid object name|некорректный хеш/i.test(error);
}

// Ответ на подсказку. true — запрос был наш, дальше его разбирать не нужно.
function settleGitHashAsk(id, commit, error) {
  const ask = gitHashAsks.get(id);
  if (!ask) return false;
  clearTimeout(gitHashTimers.get(id));
  gitHashTimers.delete(id);
  gitHashAsks.delete(id);
  if (commit && !error) {
    rememberGitHash(ask.agent, ask.session, ask.hash, commit);
    for (const link of ask.links) applyGitHashInfo(link, commit);
  } else if (gitHashMissingError(error)) {
    forgetGitHash(ask.key);
    for (const link of ask.links) markGitHashMissing(link);
  }
  return true;
}

function gitHashLink(hash) {
  if (!selected) return null;
  const agent = selected.agent;
  const session = selected.session;
  const want = String(hash || '').toLowerCase();
  if (!want) return null;
  const key = gitHashKey(agent, session, want);
  const link = el('a', 'git-hash', hash);
  if (gitHashMissing.has(key)) link.gitMissing = true;
  link.href = '#';
  link.dataset.hash = want;
  link.dataset.agent = agent;
  link.dataset.session = session;
  link.setAttribute('aria-label', uiFormat`Коммит ${hash}: открыть в панели Git`);
  const known = gitHashInfo.get(key);
  if (known) {
    link.gitCommit = known;
    if (known.hash) link.dataset.full = known.hash;
  }
  const enter = () => {
    showGitHashPop(link);
    loadGitHashInfo(link, agent, session, want);
  };
  link.addEventListener('mouseenter', enter);
  link.addEventListener('focus', enter);
  link.addEventListener('mouseleave', () => {
    if (gitPop.link === link) closeGitHashPopSoon();
  });
  link.addEventListener('blur', () => {
    if (gitPop.link === link) closeGitHashPopSoon();
  });
  link.addEventListener('click', (e) => {
    e.preventDefault();
    hideGitHashPop();
    if (link.gitMissing || gitHashMissing.has(key)) {
      link.gitMissing = true;
      openGitHashMissingPop(link);
      return;
    }
    openGitCommit(agent, session, want);
  });
  return link;
}

// Клик по хешу: открыть панель и показать строку этого коммита. История грузится
// порциями, поэтому короткий хеш ищем по началу полного, а если коммит ниже
// загруженного — дочитываем порции, пока строка не появится.
function openGitCommit(agent, session, hash) {
  if (!selected || selected.agent !== agent || selected.session !== session) return;
  const cur = current();
  if (!cur || !cur.session.repo) return;
  const want = String(hash || '').toLowerCase();
  if (!want) return;
  const known = gitHashInfo.get(gitHashKey(agent, session, want));
  const jump = known && known.hash ? String(known.hash) : want;
  if (!gitPanel.shown) {
    showGitPanel(true);
  } else if (gitPanel.agent !== agent || gitPanel.session !== session) {
    syncGitSession();
    loadCommits();
  }
  // Ставим цель после открытия: `showGitPanel` заново начинает историю.
  gitPanel.jump = jump;
  const row = gitRowByHash(jump);
  if (row) {
    gitPanel.jump = '';
    revealGitRow(row.dataset.hash);
    return;
  }
  // Ответа о коммите ещё нет — он даст полный хеш, по которому искать строку.
  loadGitHashInfo(null, agent, session, want);
  if (gitPanel.loading) return;
  if (!gitPanel.loaded) loadCommits();
  else if (gitPanel.hasMore) loadMoreCommits();
  else loadCommits();
}

function gitStateOf(agentName) {
  const agent = agents.find((a) => a.name === agentName);
  return agent && agent.git ? agent.git : null;
}

// Размер панели у сессии: у каждой он свой.
function gitSizeOf(state, session) {
  const sizes = Array.isArray(state.sizes) ? state.sizes : [];
  const own = sizes.find((size) => size.session === session);
  return own || { width: 0, height: 0 };
}

// Кнопка в шапке: есть только у открытой сессии в git-репозитории. В обычном
// каталоге истории нет, и кнопка не появляется — как в IDEA без репозитория.
function syncGitButton() {
  const cur = current();
  const on = Boolean(cur && cur.session.repo);
  const active = on && gitPanel.shown && bottomTab === 'git';
  $('git-btn').hidden = !on;
  $('git-btn').setAttribute('aria-expanded', String(active));
  $('git-btn').classList.toggle('on', active);
  if (!on && gitPanel.shown) hideGitPanel(false);
}

// Состояние панели из списка агентов: открытость у каждой сессии своя, ширина
// общая на машину. Панель, открытую у прежней сессии, на новую не переносим.
function applyGitAgents() {
  syncGitButton();
  if (!selected) {
    renderGitSync(true);
    renderGitSyncButtons();
    return;
  }
  const state = gitStateOf(selected.agent);
  if (!state) {
    renderGitSync();
    renderGitSyncButtons();
    return;
  }
  // Недавние запросы поиска — часть состояния у агента, одна на машину.
  // Список общий для поиска по истории Git и поиска по открытому файлу.
  if (Array.isArray(state.queries)) {
    gitPanel.recent = state.queries.map((q) => String(q)).filter(Boolean).slice(0, 20);
  }
  // Размер панели помнит агент, причём у каждой сессии свой. Пока тянут край,
  // чужим значением её не перебиваем.
  const size = gitSizeOf(state, selected.session);
  if (!gitPanel.dragging) applyGitWidth(size.width);
  if (!gitPanel.heightDragging) applyGitHeight(size.height);
  const cur = current();
  const repo = Boolean(cur && cur.session.repo);
  const sessions = Array.isArray(state.sessions) ? state.sessions : [];
  let open = repo && sessions.includes(selected.session);
  // Только что нажали: сервер мог ещё не разослать новое состояние.
  const pending = gitPanel.pending;
  if (pending && pending.session === selected.session && Date.now() < pending.until) {
    if (open === pending.open) gitPanel.pending = null;
    else open = gitPanel.shown;
  }
  if (open && !gitPanel.shown) {
    // На телефоне панель не открывается сама: место ленты там дороже.
    if (wideScreen()) showGitPanel(false);
  } else if (!open && gitPanel.shown) {
    hideGitPanel(false);
  }
  renderGitSync();
  renderGitSyncButtons();
  // Открылась сессия — поинтересоваться origin. Время fetch помнит `gitSync`:
  // частые обновления списка не превращаются в запросы к сети.
  syncMaybeFetch();
}

function saveGitState() {
  if (!selected) return;
  gitPanel.pending = { session: selected.session, open: gitPanel.shown, until: Date.now() + 3000 };
  send({
    t: 'git_state_set',
    open: gitPanel.shown,
    width: gitPanel.detailWidth,
    height: gitPanel.panelHeight,
    session: selected.session,
    queries: gitPanel.recent,
  });
}

// Ширина панели подробностей: 0 — по умолчанию из стилей. Предел тот же, что
// у сервера, чтобы чужое число не растянуло панель.
function applyGitWidth(width) {
  let value = Number(width) > 0 ? Math.min(Math.round(Number(width)), 2000) : 0;
  // Сохранённая на широком экране ширина не должна оставить список без места.
  const view = $('git-view');
  if (value && view && !view.hidden) {
    const { min, max } = gitWidthBounds();
    value = Math.min(max, Math.max(min, value));
  }
  gitPanel.detailWidth = value;
  const box = $('git-detail');
  // На телефоне подробности накрывают список целиком: своя ширина им не нужна.
  const phone = window.matchMedia('(max-width: 760px)').matches;
  if (value && !phone) box.style.width = `${value}px`;
  else box.style.width = '';
  syncGitSplit();
}

// Разделитель ширины виден только там, где подробности стоят сбоку: на телефоне
// панель накрывает список и своей ширины не имеет.
function syncGitSplit() {
  const split = $('git-split');
  const shown = !$('git-detail').hidden && wideScreen();
  split.hidden = !shown;
  if (shown) {
    split.setAttribute(
      'aria-valuenow',
      String(Math.round($('git-detail').getBoundingClientRect().width)),
    );
  }
}

// Границы ширины: список должен остаться рабочим (не уже ~420 точек), а
// панель — читаемой.
function gitWidthBounds() {
  const main = document.querySelector('.git-main');
  const room = Math.max(0, main.clientWidth - 420);
  return { min: 200, max: Math.max(200, Math.min(720, room)) };
}

// Высота панели: 0 — по умолчанию из стилей. Сохранённая высота не должна
// оставить ленте меньше ~240 точек, а самой панели — место для шапки и строки.
function gitHeightBounds() {
  const max = Math.max(140, Math.min(640, window.innerHeight - 240));
  return { min: 140, max };
}

function applyGitHeight(height) {
  let value = Number(height) > 0 ? Math.min(Math.round(Number(height)), 2000) : 0;
  const box = $('git-view');
  const phone = window.matchMedia('(max-width: 760px)').matches;
  if (value && !box.hidden) {
    const { min, max } = gitHeightBounds();
    value = Math.min(max, Math.max(min, value));
  }
  gitPanel.panelHeight = value;
  if (value && !phone) box.style.height = `${value}px`;
  else box.style.height = '';
  syncGitResize();
}

// Разделитель высоты виден только на компьютере: на телефоне панель занимает
// свою долю экрана и край не тянется.
function syncGitResize() {
  const split = $('git-resize');
  const shown = !$('git-view').hidden && !window.matchMedia('(max-width: 760px)').matches;
  split.hidden = !shown;
  if (shown) split.setAttribute('aria-valuenow', String(Math.round($('git-view').getBoundingClientRect().height)));
}

function setGitHeight(height, save) {
  const { min, max } = gitHeightBounds();
  gitPanel.panelHeight = Math.round(Math.min(max, Math.max(min, height)));
  $('git-view').style.height = `${gitPanel.panelHeight}px`;
  syncGitResize();
  if (save) saveGitState();
}

// Высота тянется мышью за верхний край: тянем вверх — панель выше.
function startGitPanelResize(e) {
  if (e.button !== 0) return;
  const box = $('git-view');
  if (box.hidden) return;
  e.preventDefault();
  gitPanel.heightDragging = true;
  $('git-resize').classList.add('dragging');
  document.body.classList.add('git-height-resizing');
  const startY = e.clientY;
  const startHeight = box.getBoundingClientRect().height;
  const move = (ev) => setGitHeight(startHeight - (ev.clientY - startY), false);
  const done = () => {
    gitPanel.heightDragging = false;
    $('git-resize').classList.remove('dragging');
    document.body.classList.remove('git-height-resizing');
    document.removeEventListener('pointermove', move);
    document.removeEventListener('pointerup', done);
    document.removeEventListener('pointercancel', done);
    saveGitState();
  };
  document.addEventListener('pointermove', move);
  document.addEventListener('pointerup', done);
  document.addEventListener('pointercancel', done);
}

// С клавиатуры то же самое: стрелка вверх — выше, вниз — ниже.
function onGitResizeKey(e) {
  if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
  e.preventDefault();
  const height = $('git-view').getBoundingClientRect().height;
  setGitHeight(height + (e.key === 'ArrowUp' ? 24 : -24), true);
}

function setGitWidth(width, save) {
  const { min, max } = gitWidthBounds();
  gitPanel.detailWidth = Math.round(Math.min(max, Math.max(min, width)));
  const phone = window.matchMedia('(max-width: 760px)').matches;
  $('git-detail').style.width = phone ? '' : `${gitPanel.detailWidth}px`;
  syncGitSplit();
  if (save) saveGitState();
}

// Ширина тянется мышью за разделитель, как в IDEA: тянем влево — панель шире.
function startGitResize(e) {
  if (e.button !== 0) return;
  const box = $('git-detail');
  if (box.hidden) return;
  e.preventDefault();
  gitPanel.dragging = true;
  $('git-split').classList.add('dragging');
  document.body.classList.add('git-resizing');
  const startX = e.clientX;
  const startWidth = box.getBoundingClientRect().width;
  const move = (ev) => setGitWidth(startWidth - (ev.clientX - startX), false);
  const done = () => {
    gitPanel.dragging = false;
    $('git-split').classList.remove('dragging');
    document.body.classList.remove('git-resizing');
    document.removeEventListener('pointermove', move);
    document.removeEventListener('pointerup', done);
    document.removeEventListener('pointercancel', done);
    saveGitState();
  };
  document.addEventListener('pointermove', move);
  document.addEventListener('pointerup', done);
  document.addEventListener('pointercancel', done);
}

// С клавиатуры то же самое: стрелка влево — шире, вправо — уже.
function onGitSplitKey(e) {
  if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
  e.preventDefault();
  const width = $('git-detail').getBoundingClientRect().width;
  setGitWidth(width + (e.key === 'ArrowLeft' ? 24 : -24), true);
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
  gitPanel.selected.clear();
  gitPanel.anchor = '';
  gitPanel.jump = '';
  gitPanel.reveal = '';
  gitPanel.collapsed.clear();
  gitPanel.reqMode = '';
  gitPanel.skip = 0;
  gitPanel.hasMore = true;
  gitPanel.more = false;
  gitPanel.moreError = '';
  // Другая сессия — другой репозиторий: фильтры прошлой к ней не относятся.
  clearTimeout(gitPanel.searchTimer);
  gitPanel.searchTimer = null;
  gitPanel.query = '';
  gitPanel.regex = false;
  gitPanel.caseSensitive = false;
  gitPanel.branchFilter = '';
  gitPanel.userFilter = '';
  gitPanel.since = 0;
  gitPanel.until = 0;
  gitPanel.datePreset = 'all';
  gitPanel.branches = [];
  gitPanel.branchReq = '';
  gitPanel.authors = [];
  clearTimeout(gitPanel.cherryTimer);
  gitPanel.cherryTimer = null;
  gitPanel.cherryReq = '';
  closeGitMenu();
  $('git-search').value = '';
  $('git-regex').classList.remove('on');
  $('git-regex').setAttribute('aria-pressed', 'false');
  $('git-case').classList.remove('on');
  $('git-case').setAttribute('aria-pressed', 'false');
  clearTimeout(gitPanel.prefetchTimer);
  gitPanel.prefetchTimer = null;
  gitPanel.detailCache.clear();
  gitPanel.detailPending.clear();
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
  bottomTab = 'git';
  syncBottomPanels();
  syncGitButton();
  if (typeof syncTerminalButton === 'function') syncTerminalButton();
  // Ширину могли сохранить на широком экране: здесь она не должна оставить
  // списку ноль места. То же с высотой: на узком экране лента не должна
  // остаться без места.
  if (gitPanel.detailWidth) setGitWidth(gitPanel.detailWidth, false);
  if (gitPanel.panelHeight) setGitHeight(gitPanel.panelHeight, false);
  syncGitResize();
  syncGitButton();
  // Открытие панели — повод прочитать историю заново: пока её не показывали,
  // в репозитории могли появиться коммиты. Ветки нужны выпадающему фильтру.
  loadCommits();
  loadGitBranches();
  renderGitSyncButtons();
  syncMaybeFetch();
  if (sync) saveGitState();
}

function hideGitPanel(sync) {
  if (!gitPanel.shown) return;
  gitPanel.shown = false;
  // На телефоне панель при следующем открытии снова показывает список, а не
  // подробности прошлого коммита.
  gitPanel.detailOpen = false;
  renderGitDetail();
  syncBottomPanels();
  syncGitResize();
  syncGitButton();
  if (typeof syncTerminalButton === 'function') syncTerminalButton();
  renderGitSyncButtons();
  if (sync) saveGitState();
}

function toggleGitPanel() {
  if (gitPanel.shown && bottomTab === 'git') hideGitPanel(true);
  else if (gitPanel.shown) {
    bottomTab = 'git';
    syncBottomPanels();
    syncGitButton();
    if (typeof syncTerminalButton === 'function') syncTerminalButton();
  } else showGitPanel(true);
}

// Фильтры панели в виде полей команды агенту. Пустые поля не отправляем:
// команда остаётся короткой, а старый агент их просто не увидит.
function gitFilter() {
  const filter = {};
  if (gitPanel.query) filter.query = gitPanel.query;
  if (gitPanel.regex) filter.regex = true;
  if (gitPanel.caseSensitive) filter.case_sensitive = true;
  if (gitPanel.branchFilter) filter.branch = gitPanel.branchFilter;
  if (gitPanel.userFilter) filter.user = gitPanel.userFilter;
  if (gitPanel.since) filter.since = gitPanel.since;
  if (gitPanel.until) filter.until = gitPanel.until;
  return filter;
}

// ------------------------------------------------------------ поиск и фильтры

const GIT_RECENT_MAX = 20;

// Авторы, встреченные в истории, — пункты фильтра User. Список копится, пока
// открыта сессия: сужение фильтра не должно выкидывать из него остальных.
function rememberGitAuthors(commits) {
  let added = false;
  for (const commit of commits) {
    const author = String(commit.author || '').trim();
    if (!author || gitPanel.authors.includes(author)) continue;
    gitPanel.authors.push(author);
    added = true;
  }
  if (added) gitPanel.authors.sort((a, b) => a.localeCompare(b, uiLocale, { sensitivity: 'base' }));
}

function rememberGitQuery(text) {
  const query = String(text || '').trim();
  if (!query) return;
  gitPanel.recent = [query, ...gitPanel.recent.filter((q) => q !== query)].slice(0, GIT_RECENT_MAX);
  saveGitState();
}

// Фильтр поменяли: история перечитывается с начала. Искать в уже загруженной
// порции — значит не найти то, что ещё не доехало.
function applyGitFilters() {
  closeGitMenu();
  clearTimeout(gitPanel.searchTimer);
  gitPanel.searchTimer = null;
  renderGitTitle();
  loadCommits();
}

function onGitSearchInput() {
  const text = $('git-search').value;
  clearTimeout(gitPanel.searchTimer);
  gitPanel.searchTimer = null;
  // Пустое поле — сразу весь список: ждать нечего.
  if (!text.trim()) {
    if (gitPanel.query) {
      gitPanel.query = '';
      applyGitFilters();
    } else {
      renderGitTitle();
    }
    return;
  }
  // Набор с задержкой: каждый символ не должен запускать git.
  gitPanel.searchTimer = setTimeout(() => {
    gitPanel.searchTimer = null;
    const value = $('git-search').value.trim();
    if (value === gitPanel.query) return;
    gitPanel.query = value;
    applyGitFilters();
  }, 350);
}

function onGitSearchKey(e) {
  if (e.key === 'Enter') {
    e.preventDefault();
    submitGitSearch();
  } else if (e.key === 'Escape' && $('git-search').value) {
    // Esc в непустом поле очищает поиск, а не закрывает панель.
    e.preventDefault();
    e.stopPropagation();
    $('git-search').value = '';
    submitGitSearch();
  }
}

// Поиск запускается Enter, лупой и сам — после паузы в наборе.
function submitGitSearch() {
  clearTimeout(gitPanel.searchTimer);
  gitPanel.searchTimer = null;
  gitPanel.query = $('git-search').value.trim();
  rememberGitQuery(gitPanel.query);
  applyGitFilters();
}

// Сброс всех фильтров из пустой выдачи: список возвращается к истории всех
// веток, а поиск и выпадающие значения — к исходным.
function resetGitFilters() {
  gitPanel.query = '';
  gitPanel.regex = false;
  gitPanel.caseSensitive = false;
  gitPanel.branchFilter = '';
  gitPanel.userFilter = '';
  gitPanel.since = 0;
  gitPanel.until = 0;
  gitPanel.datePreset = 'all';
  $('git-search').value = '';
  $('git-regex').classList.remove('on');
  $('git-regex').setAttribute('aria-pressed', 'false');
  $('git-case').classList.remove('on');
  $('git-case').setAttribute('aria-pressed', 'false');
  applyGitFilters();
}

// Текст темы с подсветкой найденного: видно, почему строка в выдаче. Если
// запрос попал только в тело коммита, тема остаётся без подсветки.
function gitSubjectNode(subject, cls = 'git-subject') {
  const text = String(subject || '');
  const span = el('span', cls, text);
  const query = gitPanel.query;
  if (!query) return span;
  let re;
  try {
    re = new RegExp(
      gitPanel.regex ? query : query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'),
      gitPanel.caseSensitive ? 'g' : 'gi',
    );
  } catch {
    return span;
  }
  span.textContent = '';
  let last = 0;
  for (const match of text.matchAll(re)) {
    if (!match[0]) continue;
    if (match.index > last) span.append(text.slice(last, match.index));
    span.append(el('mark', 'git-mark', match[0]));
    last = match.index + match[0].length;
  }
  if (last < text.length) span.append(text.slice(last));
  if (!span.childNodes.length) span.textContent = text;
  return span;
}

function toggleGitSearchFlag(name) {
  // В поле мог быть текст, который ещё ждёт задержки: берём его как есть.
  gitPanel.query = $('git-search').value.trim();
  gitPanel[name] = !gitPanel[name];
  const on = gitPanel[name];
  const button = name === 'regex' ? $('git-regex') : $('git-case');
  button.classList.toggle('on', on);
  button.setAttribute('aria-pressed', String(on));
  if (gitPanel.query) applyGitFilters();
  else renderGitTitle();
}

function loadGitBranches() {
  if (!gitPanel.agent || !gitPanel.session) return;
  const id = String(++cmdSeq);
  gitPanel.branchReq = id;
  if (!send({ t: 'branches', id, agent: gitPanel.agent, session: gitPanel.session })) {
    gitPanel.branchReq = '';
  }
}

// Ветки приходят тем же ответом `branches`, что и в панели файлов: у каждого
// запроса свой id, поэтому панели друг другу не мешают.
function onGitBranches(msg) {
  if (!gitPanel.branchReq || msg.id !== gitPanel.branchReq) return false;
  gitPanel.branchReq = '';
  if (!msg.error) {
    gitPanel.branches = Array.isArray(msg.branches) ? msg.branches : [];
    if (gitPanel.menuAnchor === 'git-branch-filter') showGitBranchMenu(true);
  }
  return true;
}

function onGitBranchesError(id) {
  if (!gitPanel.branchReq || id !== gitPanel.branchReq) return false;
  gitPanel.branchReq = '';
  return true;
}

// ------------------------------------------------------------ выпадающие меню

const gitMenu = { box: null, anchor: null };

function gitMenuBox() {
  if (gitMenu.box) return gitMenu.box;
  const box = el('div', 'git-menu');
  box.hidden = true;
  box.setAttribute('role', 'menu');
  document.body.append(box);
  gitMenu.box = box;
  return box;
}

function closeGitMenu() {
  gitPanel.menuAnchor = '';
  gitMenu.anchor = null;
  if (gitMenu.box) gitMenu.box.hidden = true;
  for (const id of ['git-branch-filter', 'git-user-filter', 'git-date-filter', 'git-search-recent', 'file-find-recent']) {
    const button = $(id);
    if (button) button.setAttribute('aria-expanded', 'false');
  }
}

function placeGitMenu(anchor) {
  const box = gitMenu.box;
  if (!box) return;
  const rect = anchor.getBoundingClientRect();
  const w = box.offsetWidth;
  const h = box.offsetHeight;
  const left = Math.max(8, Math.min(rect.left, window.innerWidth - w - 8));
  let top = rect.bottom + 4;
  if (top + h > window.innerHeight - 8) top = Math.max(8, rect.top - h - 4);
  box.style.left = `${Math.round(left)}px`;
  box.style.top = `${Math.round(top)}px`;
}

// Общее меню фильтров: пункт с галочкой, разделителем или подсказкой справа.
// `keep` перерисовывает уже открытое меню (пришли ветки), а не закрывает его.
function showGitMenu(anchorId, items, keep) {
  const anchor = $(anchorId);
  if (!anchor) return;
  const box = gitMenuBox();
  if (!keep && gitPanel.menuAnchor === anchorId && !box.hidden) {
    closeGitMenu();
    return;
  }
  closeGitMenu();
  gitPanel.menuAnchor = anchorId;
  gitMenu.anchor = anchor;
  box.replaceChildren();
  for (const item of items) {
    if (item.sep) {
      box.append(el('div', 'git-menu-sep'));
      continue;
    }
    const button = el('button', 'git-menu-item');
    button.type = 'button';
    button.setAttribute('role', 'menuitem');
    if (item.checked) button.classList.add('checked');
    button.append(el('span', 'git-menu-check', item.checked ? '✓' : ''));
    button.append(el('span', 'git-menu-text', item.label));
    if (item.hint) button.append(el('span', 'git-menu-hint', item.hint));
    if (item.action) button.addEventListener('click', () => {
      closeGitMenu();
      item.action();
    });
    else button.disabled = true;
    box.append(button);
  }
  anchor.setAttribute('aria-expanded', 'true');
  box.hidden = false;
  placeGitMenu(anchor);
}

// Общее меню недавних запросов: им пользуются и поиск по истории Git, и
// поиск по открытому файлу. Список один на машину — что искали в одном месте,
// подсказывается и в другом.
function showSearchRecent(anchorId, input, apply) {
  const items = gitPanel.recent.map((query) => ({
    label: query,
    action: () => {
      input.value = query;
      apply(query);
    },
  }));
  if (gitPanel.recent.length) {
    items.push({ sep: true });
    items.push({
      label: uiText('Очистить недавние'),
      action: () => {
        gitPanel.recent = [];
        saveGitState();
      },
    });
  } else {
    items.push({ label: uiText('Недавних запросов нет') });
  }
  showGitMenu(anchorId, items);
}

function showGitSearchRecent() {
  showSearchRecent('git-search-recent', $('git-search'), (query) => {
    gitPanel.query = query;
    rememberGitQuery(query);
    applyGitFilters();
  });
}

function showGitBranchMenu(keep) {
  const items = [{
    label: uiText('Все ветки'),
    checked: !gitPanel.branchFilter,
    action: () => {
      gitPanel.branchFilter = '';
      applyGitFilters();
    },
  }];
  const add = (branch) => items.push({
    label: branch.name,
    hint: branch.current ? uiText('текущая') : '',
    checked: gitPanel.branchFilter === branch.name,
    action: () => {
      gitPanel.branchFilter = branch.name;
      applyGitFilters();
    },
  });
  for (const branch of gitPanel.branches.filter((b) => !b.remote)) add(branch);
  const remotes = gitPanel.branches.filter((b) => b.remote);
  if (remotes.length) {
    items.push({ sep: true });
    for (const branch of remotes) add(branch);
  }
  showGitMenu('git-branch-filter', items, keep);
  if (!keep) loadGitBranches();
}

function showGitUserMenu() {
  const items = [{
    label: uiText('Все пользователи'),
    checked: !gitPanel.userFilter,
    action: () => {
      gitPanel.userFilter = '';
      applyGitFilters();
    },
  }];
  for (const author of gitPanel.authors) {
    items.push({
      label: author,
      checked: gitPanel.userFilter === author,
      action: () => {
        gitPanel.userFilter = author;
        applyGitFilters();
      },
    });
  }
  if (!gitPanel.authors.length) items.push({ label: uiText('Авторов пока нет') });
  showGitMenu('git-user-filter', items);
}

function gitDateLabel() {
  if (gitPanel.datePreset === '24h') return uiText('24 часа');
  if (gitPanel.datePreset === '7d') return uiText('7 дней');
  if (gitPanel.datePreset === 'custom') {
    const day = (ts) => {
      const d = new Date(ts);
      return `${pad2(d.getDate())}.${pad2(d.getMonth() + 1)}.${d.getFullYear()}`;
    };
    return `${day(gitPanel.since)} – ${day(gitPanel.until)}`;
  }
  return uiText('Все время');
}

function showGitDateMenu() {
  const now = Date.now();
  const set = (preset, since, until) => {
    gitPanel.datePreset = preset;
    gitPanel.since = since;
    gitPanel.until = until;
    applyGitFilters();
  };
  showGitMenu('git-date-filter', [
    {
      label: uiText('Все время'),
      checked: gitPanel.datePreset === 'all',
      action: () => set('all', 0, 0),
    },
    {
      label: uiText('Последние 24 часа'),
      checked: gitPanel.datePreset === '24h',
      action: () => set('24h', now - 86_400_000, 0),
    },
    {
      label: uiText('Последние 7 дней'),
      checked: gitPanel.datePreset === '7d',
      action: () => set('7d', now - 7 * 86_400_000, 0),
    },
    { sep: true },
    {
      label: uiText('Свой период…'),
      checked: gitPanel.datePreset === 'custom',
      action: () => openGitDateDialog(),
    },
  ]);
}

// Значение для `datetime-local` — местное время без секунд.
function gitDateInput(ts) {
  const d = new Date(ts);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}T${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function openGitDateDialog() {
  closeGitMenu();
  const now = Date.now();
  $('git-date-from').value = gitDateInput(gitPanel.since || now - 7 * 86_400_000);
  $('git-date-to').value = gitDateInput(gitPanel.until || now);
  $('git-date-hint').textContent = '';
  $('git-date-dialog').showModal();
}

function onGitDateSubmit(e) {
  e.preventDefault();
  const from = new Date($('git-date-from').value).getTime();
  const to = new Date($('git-date-to').value).getTime();
  if (!Number.isFinite(from) || !Number.isFinite(to)) {
    $('git-date-hint').textContent = uiText('Укажите начало и конец периода.');
    return;
  }
  if (from > to) {
    $('git-date-hint').textContent = uiText('Начало периода позже конца.');
    return;
  }
  $('git-date-dialog').close();
  gitPanel.datePreset = 'custom';
  gitPanel.since = from;
  gitPanel.until = to;
  applyGitFilters();
}

// ------------------------------------------------------------ cherry-pick

function gitFocusCommit() {
  return gitPanel.commits.find((commit) => commit.hash === gitPanel.focus) || null;
}

function syncGitCherry() {
  const button = $('git-cherry-pick');
  const commit = gitFocusCommit();
  // Переносить в текущую ветку можно только один коммит: у выбора из
  // нескольких кнопка молчит, чтобы не угадывать, какой из них имелся в виду.
  const many = gitPanel.selected.size > 1;
  button.disabled = !commit || many || Boolean(gitPanel.cherryReq);
  button.title = many
    ? uiText('Cherry-pick: выберите один коммит')
    : commit
      ? uiFormat`Cherry-pick ${commit.short || ''} в текущую ветку`
      : uiText('Cherry-pick: выберите коммит');
}

function openGitCherry() {
  const commit = gitFocusCommit();
  if (!commit || gitPanel.cherryReq) return;
  $('git-cherry-text').textContent = `${commit.short || commit.hash} · ${commit.subject || uiText('(без темы)')}`;
  $('git-cherry').showModal();
}

function onGitCherrySubmit(e) {
  e.preventDefault();
  const commit = gitFocusCommit();
  $('git-cherry').close();
  if (!commit) return;
  const id = String(++cmdSeq);
  gitPanel.cherryReq = id;
  clearTimeout(gitPanel.cherryTimer);
  gitPanel.cherryTimer = setTimeout(() => {
    if (gitPanel.cherryReq !== id) return;
    gitPanel.cherryReq = '';
    gitPanel.cherryTimer = null;
    syncGitCherry();
    setHint(uiText('Cherry-pick: агент не ответил.'), true);
  }, GIT_TIMEOUT);
  syncGitCherry();
  setHint(uiText('Переношу коммит в текущую ветку…'));
  if (!send({
    t: 'cherry_pick',
    id,
    agent: gitPanel.agent,
    session: gitPanel.session,
    hash: commit.hash,
  })) {
    clearTimeout(gitPanel.cherryTimer);
    gitPanel.cherryTimer = null;
    gitPanel.cherryReq = '';
    syncGitCherry();
    setHint(uiText('Нет соединения с панелью.'), true);
  }
}

function onCherryPick(msg) {
  if (!gitPanel.cherryReq || msg.id !== gitPanel.cherryReq) return false;
  clearTimeout(gitPanel.cherryTimer);
  gitPanel.cherryTimer = null;
  gitPanel.cherryReq = '';
  syncGitCherry();
  if (msg.error) {
    setHint(`Cherry-pick: ${msg.error}`, true);
  } else {
    setHint(uiText('Коммит перенесён в текущую ветку.'));
    loadCommits();
    loadGitBranches();
  }
  return true;
}

function onCherryPickError(id, error) {
  if (!gitPanel.cherryReq || id !== gitPanel.cherryReq) return false;
  clearTimeout(gitPanel.cherryTimer);
  gitPanel.cherryTimer = null;
  gitPanel.cherryReq = '';
  syncGitCherry();
  setHint(`Cherry-pick: ${error || uiText('агент не ответил')}`, true);
  return true;
}

function loadCommits() {
  if (!gitPanel.agent || !gitPanel.session) return;
  const id = String(++cmdSeq);
  clearTimeout(gitPanel.timer);
  gitPanel.req = id;
  gitPanel.reqMode = 'replace';
  gitPanel.loading = true;
  gitPanel.error = '';
  gitPanel.more = false;
  gitPanel.moreError = '';
  gitPanel.skip = 0;
  gitPanel.hasMore = true;
  gitPanel.timer = setTimeout(() => {
    if (gitPanel.req !== id) return;
    gitPanel.req = '';
    gitPanel.reqMode = '';
    gitPanel.loading = false;
    gitPanel.error = uiText('Агент не ответил.');
    renderGitList();
  }, GIT_TIMEOUT);
  if (
    !send({
      t: 'commits',
      id,
      agent: gitPanel.agent,
      session: gitPanel.session,
      limit: gitPanel.page,
      skip: 0,
      ...gitFilter(),
    })
  ) {
    clearTimeout(gitPanel.timer);
    gitPanel.timer = null;
    gitPanel.req = '';
    gitPanel.reqMode = '';
    gitPanel.loading = false;
    gitPanel.error = uiText('Нет соединения с панелью.');
  }
  renderGitList();
}

// Следующая порция истории: панель просит её при прокрутке к низу, заранее, а
// не когда список уже кончился на экране.
function loadMoreCommits() {
  if (!gitPanel.agent || !gitPanel.session) return;
  if (gitPanel.loading || gitPanel.more || !gitPanel.hasMore) return;
  const id = String(++cmdSeq);
  clearTimeout(gitPanel.timer);
  gitPanel.req = id;
  gitPanel.reqMode = 'more';
  gitPanel.more = true;
  gitPanel.moreError = '';
  gitPanel.timer = setTimeout(() => {
    if (gitPanel.req !== id) return;
    gitPanel.req = '';
    gitPanel.reqMode = '';
    gitPanel.more = false;
    gitPanel.hasMore = false;
    gitPanel.moreError = uiText('Агент не ответил.');
    renderGitList();
  }, GIT_TIMEOUT);
  if (
    !send({
      t: 'commits',
      id,
      agent: gitPanel.agent,
      session: gitPanel.session,
      limit: gitPanel.page,
      skip: gitPanel.commits.length,
      ...gitFilter(),
    })
  ) {
    clearTimeout(gitPanel.timer);
    gitPanel.timer = null;
    gitPanel.req = '';
    gitPanel.reqMode = '';
    gitPanel.more = false;
    gitPanel.hasMore = false;
    gitPanel.moreError = uiText('Нет соединения с панелью.');
  }
  renderGitList();
}

function onCommits(msg) {
  if (!gitPanel.req || msg.id !== gitPanel.req) return false;
  const mode = gitPanel.reqMode;
  clearTimeout(gitPanel.timer);
  gitPanel.timer = null;
  gitPanel.req = '';
  gitPanel.reqMode = '';
  gitPanel.loading = false;
  gitPanel.more = false;
  const list = Array.isArray(msg.commits) ? msg.commits : [];
  // Авторы истории — пункты фильтра User: список копится по мере чтения.
  rememberGitAuthors(list);
  // Догрузка: старое не трогаем, новое дописываем без повторов (за время
  // чтения в репозитории могли появиться коммиты, и страницы сдвинулись).
  if (mode === 'more') {
    if (msg.error) {
      gitPanel.hasMore = false;
      gitPanel.moreError = msg.error;
      gitPanel.jump = '';
    } else {
      const seen = new Set(gitPanel.commits.map((c) => String(c.hash || '')));
      for (const commit of list) {
        const hash = String(commit.hash || '');
        if (!hash || seen.has(hash)) continue;
        seen.add(hash);
        gitPanel.commits.push(commit);
      }
      gitPanel.hasMore = list.length >= gitPanel.page;
      gitPanel.skip = gitPanel.commits.length;
    }
    // Переход из ленты: коммит мог оказаться в этой порции.
    const target = gitJumpTarget();
    if (target) {
      gitPanel.jump = '';
      gitPanel.focus = String(target.hash);
      gitPanel.selected = new Set([gitPanel.focus]);
      gitPanel.anchor = gitPanel.focus;
      gitPanel.reveal = gitPanel.focus;
      loadGitDetail(gitPanel.focus);
    } else if (gitPanel.jump && gitPanel.hasMore) {
      renderGitList();
      loadMoreCommits();
      return true;
    } else {
      gitPanel.jump = '';
    }
    renderGitList();
    return true;
  }
  gitPanel.error = msg.error || '';
  gitPanel.loaded = !msg.error;
  gitPanel.commits = list;
  gitPanel.skip = gitPanel.commits.length;
  gitPanel.hasMore = !msg.error && list.length >= gitPanel.page;
  if (msg.branch) gitPanel.branch = msg.branch;
  if (gitPanel.error) {
    // Историю не прочитали: и подробностям прежнего коммита места нет.
    gitPanel.focus = '';
    gitPanel.selected.clear();
    gitPanel.anchor = '';
    gitPanel.jump = '';
    clearGitDetail();
  } else {
    // Переход из ленты: нужный коммит мог не попасть в первую порцию — тогда
    // дочитываем историю до него, а не выбираем HEAD.
    const target = gitJumpTarget();
    if (target) {
      gitPanel.jump = '';
      gitPanel.focus = String(target.hash);
      gitPanel.selected = new Set([gitPanel.focus]);
      gitPanel.anchor = gitPanel.focus;
      gitPanel.reveal = gitPanel.focus;
      loadGitDetail(gitPanel.focus);
    } else if (gitPanel.jump && gitPanel.hasMore) {
      renderGitList();
      loadMoreCommits();
      return true;
    } else {
      gitPanel.jump = '';
      // Выбор переживает обновление, если коммиты на месте; иначе — HEAD, как в
      // IDEA: справа сразу видно подробности верхнего коммита. Выпавшие из
      // истории строки (фильтр, обновление) из выбора убираем.
      const hashes = new Set(gitPanel.commits.map((c) => String(c.hash)));
      gitPanel.selected = new Set([...gitPanel.selected].filter((hash) => hashes.has(hash)));
      const known = gitPanel.focus && hashes.has(gitPanel.focus);
      gitPanel.focus = known ? gitPanel.focus : String((gitPanel.commits[0] || {}).hash || '');
      if (gitPanel.focus) {
        if (!gitPanel.selected.size) gitPanel.selected.add(gitPanel.focus);
        gitPanel.anchor = gitPanel.focus;
        syncGitDetail();
      } else {
        gitPanel.selected.clear();
        gitPanel.anchor = '';
        clearGitDetail();
      }
    }
  }
  renderGitList();
  return true;
}

// Команда не дошла до агента (нет в сети): ответ приходит как ошибка сервера.
function onCommitsError(id, error) {
  if (!gitPanel.req || id !== gitPanel.req) return false;
  const mode = gitPanel.reqMode;
  clearTimeout(gitPanel.timer);
  gitPanel.timer = null;
  gitPanel.req = '';
  gitPanel.reqMode = '';
  gitPanel.loading = false;
  gitPanel.more = false;
  if (mode === 'more') {
    gitPanel.hasMore = false;
    gitPanel.moreError = error || uiText('Не удалось догрузить историю.');
    gitPanel.jump = '';
    renderGitList();
    return true;
  }
  gitPanel.error = error || uiText('Не удалось прочитать историю.');
  gitPanel.focus = '';
  gitPanel.jump = '';
  clearGitDetail();
  renderGitList();
  return true;
}

// ------------------------------------------------------------ подробности

const GIT_DETAIL_CACHE = 60;
const GIT_PREFETCH_AHEAD = 4;

// Ключ подробностей: кеш хранит и отдельные коммиты, и общие диффы диапазона.
function gitDetailKey(base, hash) {
  return base ? `${base}..${hash}` : hash;
}

function cacheGitDetail(key, commit) {
  if (!key || !commit) return;
  gitPanel.detailCache.set(key, commit);
  // Кеш не растёт бесконечно: вытесняем самые старые, кроме выбранного.
  while (gitPanel.detailCache.size > GIT_DETAIL_CACHE) {
    const oldest = gitPanel.detailCache.keys().next().value;
    if (oldest === gitDetailKey(gitPanel.detailBase, gitPanel.detailHash)) break;
    gitPanel.detailCache.delete(oldest);
  }
}

// Подробности следующих коммитов от выбранного просим заранее: переход вниз по
// списку не ждёт агента. Не больше четырёх за раз, ошибки — молча.
function prefetchGitDetails() {
  if (!gitPanel.shown || !gitPanel.agent || !gitPanel.session) return;
  if (!gitPanel.detailHash) return;
  // Общий дифф выбора грузится своим запросом: соседние одиночные коммиты
  // всё равно пригодятся, когда выбор снова станет одним.
  const rows = gitRows();
  if (!rows.length) return;
  let start = rows.findIndex((row) => row.dataset.hash === gitPanel.focus);
  if (start < 0) start = 0;
  const pending = new Set(gitPanel.detailPending.values());
  let left = GIT_PREFETCH_AHEAD;
  for (let i = start + 1; i < rows.length && left > 0; i++) {
    const hash = rows[i].dataset.hash;
    if (!hash || hash === gitPanel.detailHash) continue;
    if (gitPanel.detailCache.has(gitDetailKey('', hash)) || pending.has(hash)) continue;
    const id = String(++cmdSeq);
    gitPanel.detailPending.set(id, hash);
    pending.add(hash);
    if (!send({ t: 'commit', id, agent: gitPanel.agent, session: gitPanel.session, hash })) {
      gitPanel.detailPending.delete(id);
      break;
    }
    left -= 1;
  }
}

function scheduleGitPrefetch() {
  clearTimeout(gitPanel.prefetchTimer);
  gitPanel.prefetchTimer = setTimeout(() => {
    gitPanel.prefetchTimer = null;
    prefetchGitDetails();
  }, 120);
}

// Подробности выбранного коммита просим у агента: он читает их тем же git в
// каталоге сессии. Выбор строки — это и есть «показать коммит». `base` —
// начало диапазона, когда выбрано несколько коммитов: тогда подробности —
// общий дифф выбора.
function loadGitDetail(hash, base = '') {
  if (!hash || !gitPanel.agent || !gitPanel.session) return;
  const key = gitDetailKey(base, hash);
  // Подробности уже загружены заранее — показываем сразу, без запроса.
  const cached = gitPanel.detailCache.get(key);
  if (cached) {
    clearTimeout(gitPanel.detailTimer);
    gitPanel.detailTimer = null;
    gitPanel.detailReq = '';
    gitPanel.detailHash = hash;
    gitPanel.detailBase = base;
    gitPanel.detail = cached;
    gitPanel.detailError = '';
    gitPanel.detailLoading = false;
    gitPanel.fileSelected = '';
    renderGitDetail();
    scheduleGitPrefetch();
    return;
  }
  const id = String(++cmdSeq);
  clearTimeout(gitPanel.detailTimer);
  gitPanel.detailReq = id;
  gitPanel.detailHash = hash;
  gitPanel.detailBase = base;
  gitPanel.detail = null;
  // Дерево другого коммита — другое выделение.
  gitPanel.fileSelected = '';
  gitPanel.detailError = '';
  gitPanel.detailLoading = true;
  gitPanel.detailTimer = setTimeout(() => {
    if (gitPanel.detailReq !== id) return;
    gitPanel.detailReq = '';
    gitPanel.detailLoading = false;
    gitPanel.detailError = uiText('Агент не ответил.');
    renderGitDetail();
  }, GIT_TIMEOUT);
  if (!send({ t: 'commit', id, agent: gitPanel.agent, session: gitPanel.session, hash, base })) {
    clearTimeout(gitPanel.detailTimer);
    gitPanel.detailTimer = null;
    gitPanel.detailReq = '';
    gitPanel.detailLoading = false;
    gitPanel.detailError = uiText('Нет соединения с панелью.');
  }
  renderGitDetail();
  // Выбранный коммит сменился — заранее готовим следующие.
  scheduleGitPrefetch();
}

function onCommit(msg) {
  // Ответ на подсказку хеша из ленты: в панель он не идёт.
  if (settleGitHashAsk(msg.id, msg.commit, msg.error)) return true;
  // Ответ на предзагрузку: в панель не идёт, кладём в кеш до клика.
  const prefetchHash = gitPanel.detailPending.get(msg.id);
  if (prefetchHash) {
    gitPanel.detailPending.delete(msg.id);
    if (msg.commit && String(msg.commit.hash) === prefetchHash) {
      cacheGitDetail(gitDetailKey('', prefetchHash), msg.commit);
    }
    return true;
  }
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
    if (!gitPanel.detailError) gitPanel.detailError = uiText('Ответ пришёл на другой коммит.');
  }
  if (gitPanel.detail && !gitPanel.detailError) {
    cacheGitDetail(gitDetailKey(gitPanel.detailBase, gitPanel.detailHash), gitPanel.detail);
  }
  renderGitDetail();
  return true;
}

function onCommitError(id, error) {
  // Подсказка хеша из ленты: ошибку не показываем, хеш остаётся текстом.
  if (settleGitHashAsk(id, null, error)) return true;
  // Ошибку предзагрузки не показываем: это фон, клик повторит запрос сам.
  if (gitPanel.detailPending.delete(id)) return true;
  if (!gitPanel.detailReq || id !== gitPanel.detailReq) return false;
  clearTimeout(gitPanel.detailTimer);
  gitPanel.detailTimer = null;
  gitPanel.detailReq = '';
  gitPanel.detailLoading = false;
  gitPanel.detailError = error || uiText('Не удалось прочитать коммит.');
  renderGitDetail();
  return true;
}

function clearGitDetail() {
  clearTimeout(gitPanel.detailTimer);
  gitPanel.detailTimer = null;
  gitPanel.detailReq = '';
  gitPanel.detailHash = '';
  gitPanel.detailBase = '';
  gitPanel.detail = null;
  gitPanel.detailError = '';
  gitPanel.detailLoading = false;
  gitPanel.detailOpen = false;
  gitPanel.fileSelected = '';
  renderGitDetail();
}

// ------------------------------------------------------------ отрисовка

function commitWord(n) {
  if (uiLocale === 'en') return n === 1 ? 'commit' : 'commits';
  const tail = n % 100;
  if (tail >= 11 && tail <= 14) return uiText('коммитов');
  if (n % 10 === 1) return uiText('коммит');
  if (n % 10 >= 2 && n % 10 <= 4) return uiText('коммита');
  return uiText('коммитов');
}

function gitFiltered() {
  return Boolean(gitPanel.query || gitPanel.branchFilter || gitPanel.userFilter || gitPanel.since || gitPanel.until);
}

function renderGitTitle() {
  const branch = gitPanel.branchFilter;
  $('git-branch').textContent = branch || uiText('Все ветки');
  $('git-branch').title = branch || uiText('Все ветки');
  $('git-user').textContent = gitPanel.userFilter || uiText('Все');
  $('git-user').title = gitPanel.userFilter || uiText('Все пользователи');
  $('git-date').textContent = gitDateLabel();
  $('git-date').title = gitDateLabel();
  $('git-regex').classList.toggle('on', gitPanel.regex);
  $('git-regex').setAttribute('aria-pressed', String(gitPanel.regex));
  $('git-case').classList.toggle('on', gitPanel.caseSensitive);
  $('git-case').setAttribute('aria-pressed', String(gitPanel.caseSensitive));
  const parts = [];
  if (!gitPanel.loading && !gitPanel.error && gitPanel.commits.length) {
    parts.push(`${gitPanel.commits.length} ${commitWord(gitPanel.commits.length)}`);
    parts.push(gitFiltered() ? uiText('по фильтру') : uiText('все ветки'));
  }
  $('git-meta').textContent = parts.join(' · ');
  syncGitCherry();
}

function gitRows() {
  return [...$('git-body').querySelectorAll('.git-commit')];
}

// Выбор нескольких коммитов: последний по дате даёт текст, автора и время
// общего диффа, самый старый — начало диапазона (его родителя). Один выбранный
// коммит общего диффа не требует — это обычные подробности.
function gitRangeInfo() {
  if (gitPanel.selected.size < 2) return null;
  const list = gitPanel.commits.filter((commit) => gitPanel.selected.has(String(commit.hash)));
  if (list.length < 2) return null;
  let newest = list[0];
  let oldest = list[0];
  for (const commit of list) {
    if (Number(commit.ts) > Number(newest.ts)) newest = commit;
    if (Number(commit.ts) < Number(oldest.ts)) oldest = commit;
  }
  const parents = Array.isArray(oldest.parents) ? oldest.parents.map(String) : [];
  return { newest, oldest, base: parents[0] || '', count: list.length };
}

// Выделение строки: обычное нажатие — один коммит, Ctrl — добавить или убрать,
// Shift — диапазон от прошлого нажатия до этой строки.
function selectGitRows(hash, e) {
  const hashes = gitRows().map((row) => row.dataset.hash);
  const multi = Boolean(e && (e.ctrlKey || e.metaKey));
  const range = Boolean(e && e.shiftKey);
  if (range && gitPanel.anchor) {
    const from = hashes.indexOf(gitPanel.anchor);
    const to = hashes.indexOf(hash);
    if (from >= 0 && to >= 0) {
      const [start, end] = from <= to ? [from, to] : [to, from];
      gitPanel.selected = new Set(hashes.slice(start, end + 1));
    } else {
      gitPanel.selected = new Set([hash]);
    }
  } else if (multi) {
    if (gitPanel.selected.has(hash)) gitPanel.selected.delete(hash);
    else gitPanel.selected.add(hash);
    // Снять последнюю строку нельзя: выбор всегда содержит хотя бы одну.
    if (!gitPanel.selected.size) gitPanel.selected.add(hash);
    gitPanel.anchor = hash;
  } else {
    gitPanel.selected = new Set([hash]);
    gitPanel.anchor = hash;
  }
  // Последнее нажатие остаётся строкой фокуса: с неё ходят стрелками.
  gitPanel.focus = hash;
  gitPanel.detailOpen = true;
  markGitFocus();
  syncGitDetail();
}

// Подробности по текущему выделению: один коммит — его дифф, несколько — общий
// дифф выбора.
function syncGitDetail() {
  const info = gitRangeInfo();
  if (info) loadGitDetail(String(info.newest.hash), info.base);
  else if (gitPanel.focus) loadGitDetail(gitPanel.focus);
  else clearGitDetail();
}

function gitRow(hash) {
  return gitRows().find((row) => row.dataset.hash === hash) || null;
}

// Строка по полному или короткому хешу: из ленты приходит и тот, и другой.
function gitRowByHash(hash) {
  const want = String(hash || '').toLowerCase();
  if (!want) return null;
  return gitRows().find((row) => row.dataset.hash === want || row.dataset.hash.startsWith(want)) || null;
}

// Коммит, до которого просят доскроллить историю, если он уже в загруженной
// порции. Короткий хеш сравниваем по началу полного.
function gitJumpTarget() {
  const want = String(gitPanel.jump || '').toLowerCase();
  if (!want) return null;
  return gitPanel.commits.find((commit) => String(commit.hash || '').toLowerCase().startsWith(want)) || null;
}

// Показываем найденную строку: выделяем, прокручиваем и раскрываем подробности.
function revealGitRow(hash) {
  const row = gitRow(hash);
  if (!row) return false;
  gitPanel.focus = row.dataset.hash;
  gitPanel.selected = new Set([gitPanel.focus]);
  gitPanel.anchor = gitPanel.focus;
  gitPanel.detailOpen = true;
  markGitFocus();
  syncGitDetail();
  row.scrollIntoView({ block: 'center' });
  row.focus();
  return true;
}

// ------------------------------------------------------------ граф

const GIT_LANE = 12; // ширина одной дорожки на компьютере
const GIT_LANE_PHONE = 9; // на телефоне дорожки уже: место дороже
// Больше дорожек — уже не граф, а частокол: тема, автор и время уезжают за
// правый край. При истории всех веток дорожек бывают сотни, поэтому граф
// сжимается по ширине до этого предела.
const GIT_LANES_MAX = 16;
const GIT_GRAPH_H = 24; // высота строки в координатах графа
const GIT_LANE_COLORS = ['#2f6fde', '#2e9d5b', '#c7402d', '#b58900', '#7b61ff', '#0e8a9b', '#c2185b', '#6d4c41'];

// Ширина дорожки — та же, что у колонки графа: по ней считаются координаты.
function gitLaneWidth() {
  return window.matchMedia('(max-width: 760px)').matches ? GIT_LANE_PHONE : GIT_LANE;
}

function gitLaneColor(i) {
  return GIT_LANE_COLORS[i % GIT_LANE_COLORS.length];
}

// Ширина колонки графа и шаг дорожки: длинную историю сжимаем по горизонтали,
// чтобы сотни веток не вытолкнули тему коммита из списка.
function fitGitGraph(lanes, lane) {
  const raw = Math.max(lane, lanes * lane);
  const cap = GIT_LANES_MAX * lane;
  const scale = raw > cap ? cap / raw : 1;
  const step = lane * scale;
  return { width: Math.round(Math.max(step, lanes * step) * 100) / 100, lane: step };
}

// Дорожки графа, как в IDEA: каждая дорожка ждёт свой коммит, merge сводит
// дорожки в точку и разводит родителей обратно. Идём сверху вниз — в том
// порядке, в каком коммиты пришли от git.
function layoutGitGraph(commits) {
  const present = new Set(commits.map((commit) => String(commit.hash || '')));
  const laneHashes = []; // ожидаемый коммит дорожки; null — свободна
  const rows = [];
  let lanes = 0;
  for (const commit of commits) {
    const hash = String(commit.hash || '');
    const parents = (Array.isArray(commit.parents) ? commit.parents : [])
      .map(String)
      .filter(Boolean);
    const incoming = [];
    for (let i = 0; i < laneHashes.length; i++) if (laneHashes[i] === hash) incoming.push(i);
    let lane = incoming.length ? incoming[0] : laneHashes.indexOf(null);
    if (lane < 0) lane = laneHashes.length;
    const before = laneHashes.slice();
    const fromAbove = before[lane] === hash;
    // Дорожки, которые ждали этот коммит помимо его собственной, впадают в
    // точку и дальше не идут: их ветка здесь закончилась.
    const mergesIn = incoming.filter((i) => i !== lane);
    laneHashes[lane] = null;
    // Первый родитель остаётся в дорожке, остальные получают свободные. Но
    // только если родитель вообще есть в показанной истории: при фильтре
    // родитель часто остаётся за его пределами, и держать для него дорожку
    // значит копить сотни пустых колонок и выдавливать тему из списка.
    const parentLanes = [];
    parents.forEach((parent, idx) => {
      if (!present.has(parent)) return;
      let target;
      if (idx === 0) {
        target = lane;
      } else {
        const free = laneHashes.indexOf(null);
        target = free >= 0 ? free : laneHashes.length;
      }
      laneHashes[target] = parent;
      parentLanes.push(target);
    });
    for (const i of mergesIn) laneHashes[i] = null;
    const through = [];
    for (let i = 0; i < Math.max(before.length, laneHashes.length); i++) {
      if (i !== lane && before[i] && before[i] === laneHashes[i]) through.push(i);
    }
    lanes = Math.max(
      lanes,
      lane + 1,
      ...parentLanes.map((i) => i + 1),
      ...mergesIn.map((i) => i + 1),
      ...through.map((i) => i + 1),
    );
    rows.push({ lane, fromAbove, mergesIn, parentLanes, through });
  }
  return { rows, lanes };
}

// Рисунок одной строки: вертикали проходящих дорожек, кривые слияний и точка
// коммита. Высота — 100% строки, поэтому она тянется под текст.
function renderGitGraph(row, width, lane = GIT_LANE) {
  const svg = document.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', `0 0 ${width} ${GIT_GRAPH_H}`);
  svg.setAttribute('preserveAspectRatio', 'none');
  svg.setAttribute('aria-hidden', 'true');
  const x = (i) => i * lane + lane / 2;
  const mid = GIT_GRAPH_H / 2;
  const line = (d, i) => {
    const path = document.createElementNS(SVG_NS, 'path');
    path.setAttribute('d', d);
    path.setAttribute('fill', 'none');
    path.setAttribute('stroke', gitLaneColor(i));
    path.setAttribute('stroke-width', '1.6');
    path.setAttribute('vector-effect', 'non-scaling-stroke');
    svg.append(path);
  };
  for (const i of row.through) line(`M ${x(i)} 0 L ${x(i)} ${GIT_GRAPH_H}`, i);
  if (row.fromAbove) line(`M ${x(row.lane)} 0 L ${x(row.lane)} ${mid}`, row.lane);
  for (const i of row.mergesIn) {
    line(`M ${x(i)} 0 C ${x(i)} 9, ${x(row.lane)} 5, ${x(row.lane)} ${mid}`, i);
  }
  if (row.parentLanes.length) {
    line(`M ${x(row.lane)} ${mid} L ${x(row.parentLanes[0])} ${GIT_GRAPH_H}`, row.lane);
    for (const k of row.parentLanes.slice(1)) {
      line(`M ${x(row.lane)} ${mid} C ${x(row.lane)} 20, ${x(k)} 16, ${x(k)} ${GIT_GRAPH_H}`, k);
    }
  }
  return svg;
}

function renderGitList() {
  if (!gitPanel.shown) return;
  renderGitTitle();
  const box = $('git-body');
  const list = box.parentElement;
  const hadFocus = box.contains(document.activeElement);
  const focusHash = gitPanel.focus;
  // Пересборка не должна возвращать список к началу: при догрузке порции
  // человек остаётся там, где читал.
  const scrollTop = box.scrollTop;
  box.replaceChildren();
  // Ширину колонки графа задаёт самая длинная цепочка дорожек в истории.
  if (list) list.style.setProperty('--git-graph', '0px');

  if (gitPanel.loading && !gitPanel.commits.length) {
    box.append(el('div', 'git-note', uiText('Загрузка истории…')));
  } else if (gitPanel.error) {
    box.append(el('div', 'git-note error', gitPanel.error));
  } else if (!gitPanel.commits.length) {
    if (gitFiltered()) {
      const query = gitPanel.query.length > 80 ? `${gitPanel.query.slice(0, 79)}…` : gitPanel.query;
      box.append(el('div', 'git-note', query ? uiFormat`Ничего не найдено по запросу «${query}».` : uiText('Ничего не найдено.')));
      const reset = el('button', 'git-note-reset', uiText('Сбросить фильтры'));
      reset.type = 'button';
      reset.addEventListener('click', resetGitFilters);
      box.append(reset);
    } else {
      box.append(el('div', 'git-note', gitPanel.loaded ? uiText('В репозитории нет коммитов.') : uiText('Загрузка истории…')));
    }
  } else {
    const graph = layoutGitGraph(gitPanel.commits);
    const fitted = fitGitGraph(graph.lanes, gitLaneWidth());
    const lane = fitted.lane;
    const width = fitted.width;
    if (list) list.style.setProperty('--git-graph', `${width}px`);
    gitPanel.commits.forEach((commit, i) =>
      box.append(renderGitCommit(commit, i, graph.rows[i], width, lane)),
    );
    fitGitAuthor(box);
    if (gitPanel.more) box.append(el('div', 'git-note', uiText('Загрузка…')));
    else if (gitPanel.moreError) box.append(el('div', 'git-note error', gitPanel.moreError));
  }

  if (!box.querySelector('.git-commit[tabindex="0"]')) {
    const first = box.querySelector('.git-commit');
    if (first) first.tabIndex = 0;
  }
  if (hadFocus) gitRow(focusHash)?.focus();
  markGitFocus();
  box.scrollTop = scrollTop;
  // Переход из ленты: строку показываем уже по готовой раскладке, иначе
  // прокрутка к ней уедет вместе со старым списком.
  if (gitPanel.reveal) {
    const reveal = gitPanel.reveal;
    gitPanel.reveal = '';
    revealGitRow(reveal);
  }
  // Следующие коммиты готовим заранее.
  scheduleGitPrefetch();
  syncGitCherry();
}

// Пометки веток для строки истории — как в IDEA. Локальная ветка и её копия
// в remote на том же коммите — одна пометка `origin & master`: две одинаковые
// строки рядом читались бы как две разные ветки. Удалённая без локальной
// показывается со своим remote (`origin/master`), ветка без remote — именем.
// Пометки — только этого коммита: каждая ветка стоит там, куда указывает.
function gitBranchLabels(refs) {
  const names = [
    ...new Set(
      refs
        .map(String)
        .map((name) => name.trim())
        .filter(Boolean),
    ),
  ];
  const used = new Set();
  const labels = [];
  // Своя копия — имя remote как есть; у ветки из другого remote — его префикс.
  const pair = (remote, local) => `${remote.slice(0, remote.indexOf('/'))} & ${local}`;
  for (const name of names) {
    if (used.has(name)) continue;
    // Имя remote — первый сегмент и только он: слеша в имени remote git не
    // разрешает, а у локальной ветки он бывает (`task/DEPOSIT-1`).
    const cut = name.indexOf('/');
    if (cut > 0) {
      const local = name.slice(cut + 1);
      if (names.includes(local) && !used.has(local)) {
        used.add(name).add(local);
        labels.push(pair(name, local));
        continue;
      }
    }
    // Локальная ветка, у которой копия в remote пришла раньше (`master` идёт
    // перед `origin/master`, но порядок пометок задаёт git, а не мы).
    const twin = cut < 0 ? names.find((other) => !used.has(other) && other.endsWith(`/${name}`) && other.includes('/')) : '';
    if (twin) {
      used.add(twin).add(name);
      labels.push(pair(twin, name));
      continue;
    }
    used.add(name);
    labels.push(name);
  }
  return labels;
}

// Колонка автора — общая для всех строк, как в IDEA: по ней правый край пометок
// веток совпадает у всех строк, а не гуляет на ширину имени автора. Ширина — по
// самому длинному имени в списке; длиннее `GIT_AUTHOR_MAX` имя укорачивается.
const GIT_AUTHOR_MAX = 132;
function fitGitAuthor(box) {
  const authors = [...box.querySelectorAll('.git-author')];
  const list = box.parentElement;
  if (!authors.length || !list) return;
  // Сначала колонка по содержимому — так каждая ячейка шириной по своему имени.
  list.style.setProperty('--git-author', 'max-content');
  let widest = 0;
  for (const author of authors) widest = Math.max(widest, Math.ceil(author.getBoundingClientRect().width));
  list.style.setProperty('--git-author', `${Math.min(widest, GIT_AUTHOR_MAX)}px`);
}

function renderGitCommit(commit, index, laneRow, graphWidth, lane = GIT_LANE) {
  const row = el('div', 'git-commit');
  const hash = String(commit.hash || '');
  const focus = hash === gitPanel.focus || (!gitPanel.focus && index === 0);
  row.dataset.hash = hash;
  row.tabIndex = focus ? 0 : -1;
  row.setAttribute('role', 'option');
  const full = commit.ts ? new Date(commit.ts).toLocaleString() : '';
  row.title = [hash, commit.subject, commit.author, full].filter(Boolean).join('\n');

  // Граф — колонкой слева, как в логе IDEA. Строка истории растягивает его по
  // своей высоте.
  const graph = el('span', 'git-graph');
  if (laneRow && graphWidth) {
    graph.append(renderGitGraph(laneRow, graphWidth, lane));
    // Точка коммита — отдельный элемент поверх SVG: сам SVG растягивается по
    // высоте строки, и круг внутри него на телефоне выходил овалом.
    const dot = el('i', 'git-dot');
    dot.style.left = `${laneRow.lane * lane + lane / 2}px`;
    dot.style.background = gitLaneColor(laneRow.lane);
    dot.setAttribute('aria-hidden', 'true');
    graph.append(dot);
  }
  row.append(graph);

  // Строка — как в списке коммитов IDEA: в одну строку несколько колонок.
  // Тема с пометками веток занимает остаток ширины, автор и время стоят
  // колонками с постоянной шириной, поэтому строки выровнены друг под другом.
  const cell = el('span', 'git-subject-cell');
  const main = el('span', 'git-subject-main');
  main.append(gitSubjectNode(commit.subject || uiText('(без темы)')));
  // Поиск нашёл текст только в теле сообщения: показываем строку с ним, иначе
  // кажется, что коммит попал в выдачу без совпадения.
  if (commit.snippet) main.append(gitSubjectNode(commit.snippet, 'git-match'));
  cell.append(main);
  // Ветки — простыми именами, теги — овальными метками: по виду сразу видно,
  // что где, как в IDEA. Пометки стоят у правого края темы, а не вплотную к
  // ней: правые края строк совпадают, и столбец читается одним взглядом.
  const refs = Array.isArray(commit.refs) ? commit.refs : [];
  const tags = Array.isArray(commit.tags) ? commit.tags : [];
  if (refs.length || tags.length) {
    const marks = el('span', 'git-refs');
    for (const ref of gitBranchLabels(refs)) marks.append(el('span', 'git-branch-ref', ref));
    for (const tag of tags) marks.append(el('span', 'git-ref', String(tag)));
    cell.append(marks);
  }
  row.append(cell);

  const author = el('span', 'git-author', commit.author || '');
  row.append(author);
  if (commit.ts) {
    const when = gitWhen(commit.ts);
    const time = el('time', 'git-when', when.text);
    time.dateTime = new Date(commit.ts).toISOString();
    time.title = when.title;
    row.append(time);
  } else {
    row.append(el('span', 'git-when'));
  }

  row.addEventListener('keydown', onGitKey);
  row.addEventListener('click', (e) => {
    selectGitRows(hash, e);
    // На телефоне нажатие раскрывает подробности поверх списка.
    row.focus();
  });
  // Отдельного обработчика фокуса нет: браузер ставит фокус на строку ещё до
  // click (по нажатию кнопки мыши), и смена выбора там съедала Ctrl-выбор —
  // строка успевала стать единственной выбранной до того, как приходил клик.
  return row;
}

// ------------------------------------------------------------ панель коммита

function fileWord(n) {
  if (uiLocale === 'en') return n === 1 ? 'file' : 'files';
  const tail = n % 100;
  if (tail >= 11 && tail <= 14) return uiText('файлов');
  if (n % 10 === 1) return uiText('файл');
  if (n % 10 >= 2 && n % 10 <= 4) return uiText('файла');
  return uiText('файлов');
}

const GIT_STATUS_WORDS = {
  A: uiText('добавлен'),
  M: uiText('изменён'),
  D: uiText('удалён'),
  R: uiText('переименован'),
  C: uiText('скопирован'),
  T: uiText('сменился тип'),
  U: uiText('конфликт'),
};

// Цвет имени файла вместо буквы статуса: новый — зелёный, изменённый — синий,
// удалённый — серый, конфликт — красный.
function gitFileTone(status) {
  if (status === 'A') return 'new';
  if (status === 'D') return 'deleted';
  if (status === 'U') return 'conflict';
  return 'modified';
}

// Значки типов в духе IDEA: цветная плашка с буквой или фигурой. Нарисованы
// здесь, а не взяты из IDEA: её значки — чужая графика, в публичный репозиторий
// их не положить. Цвета и буквы подобраны так, чтобы типы различались с одного
// взгляда: K — Kotlin, {} — JSON, M — Markdown, папка — папка.
const GIT_TYPE_ICONS = {
  kt: ['K', '#A97BFF'],
  kts: ['K', '#A97BFF'],
  java: ['C', '#2F74C0'],
  xml: ['<>', '#9C6ADE'],
  xsd: ['<>', '#9C6ADE'],
  wsdl: ['<>', '#9C6ADE'],
  json: ['{}', '#C9A227', '#3B3000'],
  yaml: ['Y', '#6E8B3D'],
  yml: ['Y', '#6E8B3D'],
  md: ['M', '#4A90D9'],
  markdown: ['M', '#4A90D9'],
  properties: ['P', '#6B7A8F'],
  gradle: ['G', '#3C8C4A'],
  rs: ['R', '#C2410C'],
  toml: ['T', '#6B7280'],
  js: ['JS', '#E6C200', '#3B3000'],
  mjs: ['JS', '#E6C200', '#3B3000'],
  cjs: ['JS', '#E6C200', '#3B3000'],
  jsx: ['JS', '#E6C200', '#3B3000'],
  ts: ['TS', '#2F74C0'],
  tsx: ['TS', '#2F74C0'],
  html: ['<>', '#D9491F'],
  htm: ['<>', '#D9491F'],
  css: ['#', '#2B6CB0'],
  scss: ['S', '#C6538C'],
  sass: ['S', '#C6538C'],
  less: ['L', '#2B6CB0'],
  sql: ['S', '#336791'],
  sh: ['>_', '#4B5563'],
  bash: ['>_', '#4B5563'],
  zsh: ['>_', '#4B5563'],
  ps1: ['>_', '#2F74C0'],
  bat: ['>_', '#4B5563'],
  cmd: ['>_', '#4B5563'],
  py: ['P', '#3572A5'],
  go: ['G', '#00ADD8', '#04323F'],
  c: ['C', '#5C6BC0'],
  h: ['C', '#5C6BC0'],
  cc: ['C', '#5C6BC0'],
  cpp: ['C', '#5C6BC0'],
  hpp: ['C', '#5C6BC0'],
  cs: ['C', '#7B4FBF'],
  rb: ['R', '#B02A37'],
  swift: ['S', '#E06C00'],
  php: ['P', '#6C5FA8'],
  lua: ['L', '#2C5F8D'],
  dockerfile: ['D', '#2496ED'],
  txt: ['T', '#8A94A6'],
  log: ['T', '#8A94A6'],
  conf: ['C', '#6B7280'],
  cfg: ['C', '#6B7280'],
  ini: ['C', '#6B7280'],
  lock: ['L', '#8A94A6'],
};
const GIT_IMAGE_EXT = new Set(['png', 'jpg', 'jpeg', 'gif', 'svg', 'ico', 'webp', 'bmp']);
const GIT_ARCHIVE_EXT = new Set(['zip', 'jar', 'gz', 'tgz', 'tar', '7z', 'rar']);

function svgNode(tag, attrs) {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, String(value));
  return node;
}

// Значок файла или папки для дерева коммита. `data-type` — для тестов и подсказки.
function gitTypeIcon(name, dir) {
  const svg = svgNode('svg', { viewBox: '0 0 16 16', class: 'git-type-icon', 'aria-hidden': 'true' });
  if (dir) {
    svg.dataset.type = 'dir';
    svg.append(
      svgNode('path', {
        d: 'M1.5 4.4c0-.4.3-.7.7-.7h3.5l1.5 1.5h6.1c.4 0 .7.3.7.7v6.3c0 .4-.3.7-.7.7H2.2a.7.7 0 0 1-.7-.7z',
        fill: '#8C9AAD',
      }),
      svgNode('path', {
        d: 'M1.5 6.3h13v5.9c0 .4-.3.7-.7.7H2.2a.7.7 0 0 1-.7-.7z',
        fill: '#A9B6C6',
      }),
    );
    return svg;
  }
  const lower = String(name || '').toLowerCase();
  let ext = '';
  const dot = lower.lastIndexOf('.');
  if (dot > 0 && dot < lower.length - 1) ext = lower.slice(dot + 1);
  if (lower === 'dockerfile') ext = 'dockerfile';
  if (GIT_IMAGE_EXT.has(ext)) {
    svg.dataset.type = 'image';
    svg.append(
      svgNode('rect', { x: 1.5, y: 1.5, width: 13, height: 13, rx: 3, fill: '#2E8B57' }),
      svgNode('circle', { cx: 5.6, cy: 5.6, r: 1.3, fill: '#FFFFFF' }),
      svgNode('path', { d: 'M2.6 12.2 6.2 7.9l2 2.4 1.7-2.1 3.1 4z', fill: '#FFFFFF' }),
    );
    return svg;
  }
  if (GIT_ARCHIVE_EXT.has(ext)) {
    svg.dataset.type = 'archive';
    svg.append(
      svgNode('rect', { x: 1.5, y: 1.5, width: 13, height: 13, rx: 3, fill: '#B07D3A' }),
      svgNode('rect', { x: 5, y: 4, width: 6, height: 8, rx: 1, fill: 'none', stroke: '#FFFFFF', 'stroke-width': 1.2 }),
      svgNode('path', { d: 'M8 4v3.2M8 8.8v3.2', stroke: '#FFFFFF', 'stroke-width': 1.2, 'stroke-linecap': 'round' }),
    );
    return svg;
  }
  const icon = GIT_TYPE_ICONS[ext];
  if (!icon) {
    // Неизвестный тип — лист с текстом, как у IDEA для обычных файлов.
    svg.dataset.type = 'file';
    svg.append(
      svgNode('rect', { x: 1.5, y: 1.5, width: 13, height: 13, rx: 3, fill: '#8A94A6' }),
      svgNode('path', { d: 'M5 5.6h6M5 8h6M5 10.4h4', stroke: '#FFFFFF', 'stroke-width': 1.2, 'stroke-linecap': 'round' }),
    );
    return svg;
  }
  const [glyph, background, foreground] = icon;
  svg.dataset.type = ext;
  const rect = svgNode('rect', { x: 1.5, y: 1.5, width: 13, height: 13, rx: 3, fill: background });
  const text = svgNode('text', {
    x: 8,
    y: 8.6,
    'text-anchor': 'middle',
    'dominant-baseline': 'middle',
    'font-family': 'ui-sans-serif, system-ui, sans-serif',
    'font-weight': '700',
    'font-size': glyph.length > 1 ? 6.4 : 9,
    fill: foreground || '#FFFFFF',
  });
  text.textContent = glyph;
  svg.append(rect, text);
  return svg;
}

// Метка проверки подписи коммита — те же состояния, что у GitHub и Gitea.
const GIT_SIGNATURE_WORDS = {
  verified: uiText('Подпись проверена'),
  unverified: uiText('Ключ не подтверждён'),
  bad: uiText('Подпись неверна'),
  expired: uiText('Срок ключа истёк'),
  revoked: uiText('Ключ отозван'),
  missing: uiText('Подпись не проверена'),
};

function signatureTone(state) {
  if (state === 'verified') return 'ok';
  if (state === 'bad' || state === 'expired' || state === 'revoked') return 'bad';
  return 'warn';
}

function signatureIcon(state) {
  if (state === 'verified') return icon(['M3.5 8.5l3 3 6-6']);
  if (state === 'bad' || state === 'expired' || state === 'revoked') {
    return icon(['M5 5l6 6', 'M11 5l-6 6']);
  }
  return icon(['M8 4.5v4.5', 'M8 11.5v.5']);
}

// Панель справа от истории. На компьютере она занимает своё место, пока выбран
// коммит; на телефоне накрывает список и открывается нажатием на строку.
function renderGitDetail() {
  const box = $('git-detail');
  // Заголовок общего диффа — от последнего по дате из выбранных, поэтому и
  // панель показывается, когда подробности пришли именно для него.
  const info = gitRangeInfo();
  const shownHash = info ? String(info.newest.hash) : gitPanel.focus;
  const on = Boolean(gitPanel.detailHash) && shownHash === gitPanel.detailHash;
  const shown = on && (wideScreen() || gitPanel.detailOpen);
  box.hidden = !shown;
  syncGitSplit();
  if (!shown) return;
  const commit = gitPanel.detail;
  const body = $('git-detail-body');
  if (gitPanel.detailLoading) {
    body.replaceChildren(el('div', 'git-note', uiText('Загрузка коммита…')));
    return;
  }
  if (gitPanel.detailError) {
    body.replaceChildren(el('div', 'git-note error', gitPanel.detailError));
    return;
  }
  if (!commit) {
    body.replaceChildren(el('div', 'git-note', uiText('Выберите коммит.')));
    return;
  }
  body.replaceChildren(renderCommitDetail(commit, info));
}

function renderCommitDetail(commit, info) {
  const box = el('div', 'git-detail-inner');
  box.append(el('h3', 'git-detail-subject', commit.subject || uiText('(без темы)')));

  // Общий дифф нескольких коммитов: текст, автор и время — от последнего по
  // дате, а строкой ниже видно, сколько коммитов в выборке и какой она охват.
  if (info) {
    const line = el('div', 'git-detail-range');
    line.append(
      el('span', 'git-detail-range-text', uiFormat`Общий дифф ${info.count} ${commitWord(info.count)}`),
    );
    line.append(
      el(
        'code',
        'git-detail-range-hash',
        `${info.oldest.short || info.oldest.hash}..${commit.short || commit.hash}`,
      ),
    );
    box.append(line);
  }

  // Подпись коммита — метка как «Verified» в GitHub и Gitea. У коммита без
  // подписи метки нет: показывать «не подписан» в каждом втором незачем.
  if (commit.signature) {
    const sig = commit.signature;
    const state = String(sig.state || 'unverified');
    const line = el('div', `git-signature ${signatureTone(state)}`);
    line.title = sig.detail || GIT_SIGNATURE_WORDS[state] || '';
    const badge = el('span', 'git-signature-badge');
    badge.append(signatureIcon(state));
    badge.append(el('span', 'git-signature-text', GIT_SIGNATURE_WORDS[state] || state));
    line.append(badge);
    if (sig.signer) line.append(el('span', 'git-signature-signer', String(sig.signer)));
    box.append(line);
  }

  // Ветки, в которых есть коммит (`git branch --contains`): простые имена, без
  // овальных меток, чтобы их не путали с тегами; текущая выделена цветом.
  // Порядок — по актуальности, его присылает агент вместе с подробностями.
  if (Array.isArray(commit.branches) && commit.branches.length) {
    const line = el('div', 'git-branches');
    line.append(el('span', 'git-branches-label', commit.branches.length === 1 ? uiText('Ветка') : uiText('Ветки')));
    const list = el('span', 'git-branches-list');
    for (const branch of commit.branches) {
      const name = String((branch && branch.name) || '');
      if (!name) continue;
      const label = el('span', `git-branch-name${branch.current ? ' current' : ''}`, name);
      if (branch.current) label.title = uiText('Текущая ветка');
      list.append(label);
    }
    line.append(list);
    if (list.childElementCount) box.append(line);
  }

  // Теги указывают ровно на этот коммит и рисуются овальными метками — так их
  // видно за версту и не спутать с именами веток.
  if (Array.isArray(commit.tags) && commit.tags.length) {
    const line = el('div', 'git-tags');
    line.append(el('span', 'git-tags-label', commit.tags.length === 1 ? uiText('Тег') : uiText('Теги')));
    const list = el('span', 'git-tags-list');
    for (const tag of commit.tags) {
      const name = String(tag || '');
      if (name) list.append(el('span', 'git-tag', name));
    }
    line.append(list);
    if (list.childElementCount) box.append(line);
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
  if (author) meta.append(row(uiText('Автор'), author));
  if (commit.ts) meta.append(row(uiText('Дата'), gitStamp(commit.ts)));
  meta.append(row(uiText('Хеш'), commit.hash || '', true));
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
    box.append(el('div', 'git-note', uiText('В коммите нет изменённых файлов.')));
  } else {
    // Файлы — деревом каталогов, как в окне коммита IDEA: папки сворачиваются,
    // порядок — папки раньше файлов, внутри по имени.
    const tree = el('div', 'git-tree');
    tree.setAttribute('role', 'tree');
    for (const node of gitTreeNodes(buildGitTree(files), 0)) tree.append(node);
    box.append(tree);
  }
  if (commit.files_truncated) box.append(el('div', 'git-note', uiText('Показаны не все файлы.')));
  return box;
}

// Дерево путей коммита: узлы-папки с детьми и листья-файлы. Пути в git всегда
// через `/`, поэтому и режем по нему, а не по разделителю системы.
function buildGitTree(files) {
  const root = { path: '', children: new Map() };
  for (const file of files) {
    const full = String((file && file.path) || '');
    const parts = full.split('/').filter(Boolean);
    if (!parts.length) continue;
    let node = root;
    for (let i = 0; i < parts.length - 1; i++) {
      const dirPath = node.path ? `${node.path}/${parts[i]}` : parts[i];
      let child = node.children.get(parts[i]);
      if (!child) {
        child = { path: dirPath, children: new Map() };
        node.children.set(parts[i], child);
      }
      node = child;
    }
    const name = parts[parts.length - 1];
    node.children.set(name, { path: full, file });
  }
  return root;
}

function gitTreeNodes(node, depth) {
  const out = [];
  const kids = [...node.children.values()].sort((a, b) => {
    if (Boolean(a.file) !== Boolean(b.file)) return a.file ? 1 : -1;
    return a.path.localeCompare(b.path, uiLocale, { sensitivity: 'base' });
  });
  for (const child of kids) {
    if (child.file) {
      out.push(renderCommitFile(child.file, depth));
      continue;
    }
    // Цепочка каталогов без своих файлов показывается одной строкой, как
    // Compact Middle Packages в IDEA: `crates/server/static`.
    const compact = compactGitDir(child);
    const collapsed = gitPanel.collapsed.has(compact.node.path);
    const dir = el('div', `git-dir${collapsed ? ' collapsed' : ''}`);
    dir.setAttribute('role', 'treeitem');
    dir.setAttribute('aria-expanded', String(!collapsed));
    const row = el('div', 'git-dir-row');
    row.style.setProperty('--depth', String(depth));
    const twist = el('button', 'git-dir-twist');
    twist.type = 'button';
    twist.setAttribute('aria-label', collapsed ? uiText('Развернуть папку') : uiText('Свернуть папку'));
    twist.append(icon(['M6 3l5 5-5 5']));
    twist.addEventListener('click', (e) => {
      e.stopPropagation();
      if (gitPanel.collapsed.has(compact.node.path)) gitPanel.collapsed.delete(compact.node.path);
      else gitPanel.collapsed.add(compact.node.path);
      renderGitDetail();
    });
    const name = el('span', 'git-dir-name', compact.name);
    name.title = compact.node.path;
    row.append(twist, gitTypeIcon(compact.name, true), name);
    dir.append(row);
    const kidsBox = el('div', 'git-dir-kids');
    for (const item of gitTreeNodes(compact.node, depth + 1)) kidsBox.append(item);
    dir.append(kidsBox);
    out.push(dir);
  }
  return out;
}

// Схлопывание середины пути: если в каталоге нет своих файлов и внутри ровно
// один подкаталог, они сливаются в одну строку. Останавливаемся на каталоге,
// где уже есть файл или несколько детей: их прятать нельзя.
function compactGitDir(node) {
  let name = baseName(node.path);
  let cur = node;
  while (cur.children.size === 1) {
    const only = cur.children.values().next().value;
    if (only.file) break;
    name += `/${baseName(only.path)}`;
    cur = only;
  }
  return { name, node: cur };
}

function renderCommitFile(file, depth) {
  const status = String(file.status || '?');
  const row = el('div', 'git-file');
  row.setAttribute('role', 'treeitem');
  row.style.setProperty('--depth', String(depth || 0));

  const where = el('span', 'git-file-path');
  const name = baseName(file.path) || String(file.path || '');
  // Значок типа — как в IDEA: цветная плашка типа, нарисованная на месте.
  where.append(gitTypeIcon(name, false));
  const label = el('span', `git-file-name tone-${gitFileTone(status)}`, name);
  where.append(label);
  let title = file.path || '';
  if (file.orig && file.orig !== file.path) {
    // Переименование: новое имя в дереве, прежнее — рядом зачёркнутым.
    where.append(el('span', 'git-file-orig', baseName(file.orig)));
    title = `${file.orig} → ${file.path}`;
  }
  // Буквы статуса на экране нет, цвет её заменяет; словами статус — в подсказке.
  row.title = `${GIT_STATUS_WORDS[status] || status}: ${title}`;
  row.append(where);

  const stat = el('span', 'git-file-stat');
  // У картинки git не считает строки: в столбце изменений — её вид. У SVG
  // строки есть, поэтому там остаются счётчики, как у текста.
  if (isImagePath(file.path) && file.binary) {
    stat.append(el('span', 'git-file-bin', uiText('рисунок')));
  } else if (file.binary) {
    stat.append(el('span', 'git-file-bin', uiText('двоичный')));
  } else {
    if (file.additions) stat.append(el('span', 'add', `+${file.additions}`));
    if (file.deletions) stat.append(el('span', 'del', `−${file.deletions}`));
    if (!file.additions && !file.deletions) stat.append(el('span', 'git-file-bin', '0'));
  }
  row.append(stat);
  row.dataset.path = file.path || '';
  row.setAttribute('aria-selected', String(file.path === gitPanel.fileSelected));
  if (file.path === gitPanel.fileSelected) row.classList.add('selected');
  row.addEventListener('click', (e) => {
    e.stopPropagation();
    selectGitFile(file.path);
    const commit = gitPanel.detail;
    if (!commit || !commit.hash) return;
    // У выбора из нескольких коммитов вкладка подписана диапазоном, а патч
    // берётся от начала диапазона до последнего по дате коммита.
    const range = gitRangeInfo();
    const label = range
      ? `${range.oldest.short || range.oldest.hash}..${commit.short || commit.hash}`
      : diffTabLabel(commit);
    // Вкладка диффа этого файла в коммите — как редактор в IDEA. У рисунка
    // патча нет: вкладка показывает версию до правки и после, рядом.
    openFileDiff({
      hash: commit.hash,
      base: gitPanel.detailBase || '',
      short: commit.short || '',
      label,
      path: file.path,
      orig: file.orig || '',
      status,
      image: isImagePath(file.path) && Boolean(file.binary),
      agent: gitPanel.agent,
      session: gitPanel.session,
    });
  });
  return row;
}

// Подпись коммита во вкладке диффа: у кончика текущей ветки — HEAD, у коммита,
// которого нет на текущей ветке, — имя ветки, где он есть; иначе короткий хеш.
function diffTabLabel(commit) {
  const row = gitPanel.commits.find((c) => c.hash === commit.hash);
  const refs = row && Array.isArray(row.refs) ? row.refs : [];
  const current = gitPanel.branch || '';
  // Кончик текущей ветки, а в detached HEAD — сам HEAD.
  if (refs.includes('HEAD') || (current && refs.includes(current))) return 'HEAD';
  const branches = Array.isArray(commit.branches) ? commit.branches : [];
  // Ветки, в которых коммит есть, и ни одна из них не текущая: он лежит в
  // другой ветке. Первая — локальная: git перечисляет их раньше удалённых.
  if (branches.length && !branches.some((branch) => branch.current)) return branches[0].name;
  return commit.short || '';
}

// Выделение файла: вся строка на всю ширину дерева, светло-сиреневая — как в
// IDEA. Перерисовывать дерево не нужно, поэтому прокрутка и свёрнутость целы.
function selectGitFile(path) {
  gitPanel.fileSelected = String(path || '');
  for (const row of $('git-detail').querySelectorAll('.git-file')) {
    const on = row.dataset.path === gitPanel.fileSelected;
    row.classList.toggle('selected', on);
    row.setAttribute('aria-selected', String(on));
  }
}

// Выделение строки: у списка нет выбора элемента, но фокус должен быть виден
// и не теряться при обновлении истории. `current` — строка фокуса, `picked` —
// все строки выбора; при Ctrl-выборе они разные.
function markGitFocus() {
  for (const row of gitRows()) {
    const hash = row.dataset.hash;
    const on = hash === gitPanel.focus;
    row.classList.toggle('current', on);
    row.classList.toggle('picked', gitPanel.selected.has(hash));
    row.setAttribute('aria-selected', String(gitPanel.selected.has(hash)));
    row.tabIndex = on ? 0 : -1;
    if (on) row.setAttribute('aria-current', 'true');
    else row.removeAttribute('aria-current');
  }
  syncGitCherry();
}

function moveGitFocus(from, delta) {
  const rows = gitRows();
  const at = rows.findIndex((row) => row.dataset.hash === from);
  if (at < 0) return;
  const next = rows[Math.max(0, Math.min(rows.length - 1, at + delta))];
  if (!next) return;
  gitPanel.focus = next.dataset.hash;
  // Стрелки — обычный выбор одного коммита: диапазон и Ctrl-выбор сбрасываются.
  gitPanel.selected = new Set([gitPanel.focus]);
  gitPanel.anchor = gitPanel.focus;
  markGitFocus();
  next.focus();
  syncGitDetail();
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
    gitPanel.selected = new Set([gitPanel.focus]);
    gitPanel.anchor = gitPanel.focus;
    markGitFocus();
    next.focus();
    syncGitDetail();
  }
}

// ------------------------------------------------------------ remote
//
// Расхождение ветки с origin и четыре операции над ней. Цифры приходят от
// агента в `repo` открытой сессии: `git status --porcelain=v2 --branch -uno`
// считается только для неё. Состояние одно на сессию, поэтому стрелки в шапке
// ленты и три кнопки панели Git включаются и гасятся вместе.

const GIT_SYNC_EVERY = 3 * 60 * 1000;
const GIT_SYNC_WAIT = 75 * 1000;
const GIT_SYNC_LABEL = {
  fetch: 'Fetch',
  pull_ff: 'Pull',
  pull_rebase: 'Pull (rebase)',
  pull_merge: 'Pull (merge)',
  push: 'Push',
};
const GIT_SYNC_BUSY = {
  fetch: uiText('обновляем…'),
  pull_ff: uiText('подтягиваем…'),
  pull_rebase: uiText('подтягиваем…'),
  pull_merge: uiText('подтягиваем…'),
  push: uiText('отправляем…'),
};

const gitSync = {
  pending: '', // id команды, ответа на которую ждём
  action: '', // что именно выполняется
  agent: '',
  session: '',
  key: '', // «компьютер\nкаталог»: очередь одной операции на каталог
  before: null, // цифры до операции: по ним видно `↑2 → 0`
  timer: null,
  lastFetch: new Map(), // «компьютер\nкаталог» -> время последнего fetch
  busy: new Map(), // тот же ключ -> сколько операций в пути
};
let gitSyncAsk = null;
let gitSyncSig = '';

// Сессия по сохранённым при отправке имени компьютера и ключу: человек мог
// переключиться на другую, пока fetch ждал сети.
function gitSyncSession(agentName, sessionKey) {
  const agent = agents.find((a) => a.name === agentName);
  return agent ? agent.sessions.find((s) => s.key === sessionKey) || null : null;
}

function gitSyncKey(agent, session) {
  return `${agent}\n${session || ''}`;
}

// Состояние ветки есть только у нового агента: старый полей не присылает, и
// выдумывать по ним `✎` или стрелки нельзя.
function gitSyncReady(repo) {
  return Boolean(repo && Number(repo.checked_at) > 0);
}

function gitSyncSelected() {
  const cur = current();
  return cur && cur.session.repo ? cur.session.repo : null;
}

function gitSyncAge(ts) {
  const at = Number(ts) || 0;
  if (!at) return uiText('состояние ещё не считали');
  const min = Math.max(0, Math.floor((Date.now() - at) / 60_000));
  if (min < 1) return uiText('обновлено только что');
  if (min < 60) return uiFormat`обновлено ${min} мин назад`;
  return uiFormat`обновлено ${Math.floor(min / 60)} ч назад`;
}

// Подсказка шапки: с чем сравниваем, что делаем и когда смотрели.
function gitSyncHint(repo) {
  if (!repo) return '';
  const parts = [];
  if (repo.detached) parts.push(uiText('HEAD отсоединён — выберите ветку'));
  else if (repo.upstream) parts.push(repo.upstream);
  else if (repo.url) parts.push(uiText('upstream не настроен'));
  if (repo.empty) parts.push(uiText('в репозитории нет коммитов'));
  if (repo.state) parts.push(uiFormat`${repo.state} идёт`);
  if (repo.locked) parts.push(uiText('идёт операция git в другом окне'));
  if (gitSyncReady(repo)) parts.push(gitSyncAge(repo.checked_at));
  return parts.join(' · ');
}

// Стрелки в шапке: `↑2 ↓3 ·`. Нули не рисуются; отсоединённый HEAD и отсутствие
// upstream показываются подсказкой и ✎, а не выдуманными нулями.
function renderGitSync(force) {
  const box = $('sync');
  if (!box) return;
  const repo = gitSyncSelected();
  const age = gitSyncReady(repo) ? Math.floor(Math.max(0, Date.now() - repo.checked_at) / 60_000) : -1;
  const sig = [
    selected ? selected.session.key : '',
    repo ? `${repo.ahead || 0}/${repo.behind || 0}/${repo.dirty ? 1 : 0}/${repo.upstream || ''}/${repo.detached ? 1 : 0}/${repo.empty ? 1 : 0}/${repo.state || ''}/${repo.locked ? 1 : 0}` : '',
    gitSync.pending ? `${gitSync.pending}:${gitSync.action}` : '',
    age,
  ].join('|');
  if (!force && sig === gitSyncSig) return;
  gitSyncSig = sig;
  box.replaceChildren();
  if (!repo || !gitSyncReady(repo)) {
    box.hidden = true;
    return;
  }
  box.hidden = false;
  box.title = gitSyncHint(repo);
  if (gitSync.pending) {
    box.append(el('span', 'sync-busy', GIT_SYNC_BUSY[gitSync.action] || uiText('выполняем…')));
    return;
  }
  if (repo.state) box.append(el('span', 'sync-state', uiFormat`${repo.state} идёт`));
  if (Number(repo.ahead) > 0) {
    const ahead = el('button', 'sync-push sync-ahead', `↑${repo.ahead}`);
    ahead.type = 'button';
    ahead.title = uiFormat`Отправить ${repo.ahead} ${commitWord(repo.ahead)} в ${repo.upstream || 'origin'}`;
    ahead.addEventListener('click', confirmGitSyncPush);
    box.append(ahead);
  }
  if (Number(repo.behind) > 0) {
    const behind = el('button', 'sync-pull sync-behind', `↓${repo.behind}`);
    behind.type = 'button';
    behind.id = 'sync-behind';
    behind.title = repo.upstream
      ? uiFormat`Подтянуть ${repo.behind} ${commitWord(repo.behind)} из ${repo.upstream}`
      : uiText('Upstream не настроен');
    behind.addEventListener('click', () => onGitSyncPull('sync-behind'));
    box.append(behind);
  }
  if (repo.dirty) {
    const dirty = el('button', 'sync-dirty', '·');
    dirty.type = 'button';
    dirty.title = uiText('Есть незакоммиченные изменения: открыть панель Git');
    dirty.addEventListener('click', () => showGitPanel(true));
    box.append(dirty);
  }
  if (!repo.detached && !repo.upstream && repo.url) {
    const up = el('button', 'sync-up', '✎');
    up.type = 'button';
    up.id = 'sync-up';
    up.title = repo.empty
      ? uiText('Upstream не настроен; отправлять пока нечего')
      : uiText('Upstream не настроен: Push (-u origin HEAD)');
    // Меню из одного пункта, как в ТЗ: у ✎ нет второй трактовки, но нажатие
    // сначала показывает, что именно уйдёт в origin.
    up.addEventListener('click', () => {
      showGitMenu('sync-up', [
        repo.empty
          ? { label: uiText('Отправлять нечего: в репозитории нет коммитов') }
          : { label: 'Push (-u origin HEAD)', action: confirmGitSyncPush },
      ]);
    });
    box.append(up);
  }
}

// Кнопки панели Git. Причина в подсказке кнопки — та же, что не даёт нажать.
function renderGitSyncButtons() {
  const repo = gitSyncSelected();
  const pending = Boolean(gitSync.pending);
  const set = (id, disabled, title) => {
    const button = $(id);
    if (!button) return;
    button.disabled = disabled;
    button.title = title;
  };
  const fetch = $('git-fetch');
  const push = $('git-push');
  if (!repo) {
    if (fetch) fetch.hidden = true;
    if (push) push.hidden = true;
    set('git-pull', true, uiText('Нет репозитория'));
    return;
  }
  if (fetch) fetch.hidden = !repo.url;
  if (push) push.hidden = !repo.url;
  const base = !gitSyncReady(repo)
    ? uiText('Агент не умеет синхронизацию: обновите агента')
    : pending
      ? uiText('Идёт операция…')
      : repo.locked
        ? uiText('Идёт операция git в другом окне')
        : '';
  let fetchReason = base;
  if (!fetchReason && !repo.url) fetchReason = uiText('Нет remote');
  if (!fetchReason && !repo.upstream) fetchReason = uiText('Upstream не настроен');
  set('git-fetch', Boolean(fetchReason), fetchReason || uiFormat`Fetch: обновить ${repo.url}`);
  let pullReason = base;
  if (!pullReason && !repo.url) pullReason = uiText('Нет remote');
  if (!pullReason && repo.detached) pullReason = uiText('HEAD отсоединён — выберите ветку');
  if (!pullReason && repo.empty) pullReason = uiText('В репозитории нет коммитов');
  if (!pullReason && !repo.upstream) pullReason = uiText('Upstream не настроен');
  if (!pullReason && repo.state) pullReason = uiFormat`Идёт ${repo.state}`;
  if (!pullReason && Number(repo.behind) === 0) pullReason = uiText('Нечего подтягивать');
  if (!pullReason && Number(repo.ahead) > 0 && repo.dirty) {
    pullReason = uiText('Сначала закоммитьте или спрячьте изменения');
  }
  set('git-pull', Boolean(pullReason), pullReason || uiFormat`Pull: ${repo.behind} из ${repo.upstream}`);
  let pushReason = base;
  if (!pushReason && !repo.url) pushReason = uiText('Нет remote');
  if (!pushReason && repo.detached) pushReason = uiText('HEAD отсоединён — выберите ветку');
  if (!pushReason && repo.empty) pushReason = uiText('В репозитории нет коммитов');
  if (!pushReason && repo.upstream && Number(repo.ahead) === 0) {
    pushReason = repo.dirty
      ? uiText('Нечего отправлять: изменения не закоммичены')
      : uiText('Нечего отправлять: своих коммитов нет');
  }
  set(
    'git-push',
    Boolean(pushReason),
    pushReason || (repo.upstream ? uiFormat`Push: ${repo.ahead} в ${repo.upstream}` : 'Push (-u origin HEAD)'),
  );
}

function showGitSyncDialog(title, text, hint, label, action) {
  gitSyncAsk = action;
  $('git-sync-title').textContent = title;
  $('git-sync-text').textContent = text;
  $('git-sync-hint').textContent = hint;
  $('git-sync-ok').textContent = label;
  $('git-sync').showModal();
}

function confirmGitSyncPush() {
  const repo = gitSyncSelected();
  if (!repo || gitSync.pending) return;
  if (!gitSyncReady(repo)) {
    setHint(uiText('Агент не умеет синхронизацию: обновите агента.'), true);
    return;
  }
  if (repo.locked) {
    setHint(uiText('Идёт операция git в другом окне: дождитесь её конца.'), true);
    return;
  }
  if (repo.empty) {
    setHint(uiText('В репозитории ещё нет коммитов: отправлять нечего.'), true);
    return;
  }
  const where = repo.upstream || 'origin';
  if (repo.upstream) {
    const ahead = Number(repo.ahead) || 0;
    if (ahead === 0) {
      setHint(
        repo.dirty
          ? uiText('Нечего отправлять: изменения не закоммичены.')
          : uiText('Нечего отправлять: своих коммитов нет.'),
        true,
      );
      return;
    }
    showGitSyncDialog(
      uiText('Отправить коммиты?'),
      uiFormat`Отправить ${ahead} ${commitWord(ahead)} в ${where}?`,
      repo.dirty ? uiText('Уйдут только коммиты, незакоммиченные изменения останутся локально.') : '',
      'Push',
      'push',
    );
    return;
  }
  showGitSyncDialog(
    uiText('Отправить ветку?'),
    uiFormat`Upstream не настроен. Ветка ${repo.branch || uiText('сессии')} уйдёт в origin и станет отслеживать его.`,
    uiText('Команда: git push -u origin HEAD. Незакоммиченные изменения останутся локально.'),
    'Push (-u origin HEAD)',
    'push',
  );
}

function confirmGitSyncPull(action) {
  const repo = gitSyncSelected();
  if (!repo || gitSync.pending) return;
  const rebase = action === 'pull_rebase';
  showGitSyncDialog(
    rebase ? uiText('Подтянуть с перебазированием?') : uiText('Подтянуть слиянием?'),
    uiFormat`Ветка ${repo.branch || uiText('сессии')} разошлась с ${repo.upstream}: ${repo.ahead} ${commitWord(repo.ahead)} своих и ${repo.behind} ${commitWord(repo.behind)} чужих.`,
    rebase
      ? uiText('Свои коммиты будут перенесены поверх чужих. Рабочая копия должна быть чистой.')
      : uiText('Останется коммит слияния. Рабочая копия должна быть чистой.'),
    rebase ? 'Pull (rebase)' : 'Pull (merge)',
    action,
  );
}

// Клик по ↓N: fast-forward без подтверждения; разошедшаяся ветка — меню из
// rebase и merge, как решил владелец.
function onGitSyncPull(anchorId) {
  const repo = gitSyncSelected();
  if (!repo || gitSync.pending) return;
  if (!gitSyncReady(repo)) {
    setHint(uiText('Агент не умеет синхронизацию: обновите агента.'), true);
    return;
  }
  if (repo.locked) {
    setHint(uiText('Идёт операция git в другом окне: дождитесь её конца.'), true);
    return;
  }
  if (!repo.upstream) {
    setHint(uiText('Upstream не настроен: сначала Push (-u origin HEAD).'), true);
    return;
  }
  if (repo.state) {
    setHint(uiFormat`${repo.state} идёт: pull не предлагается, закончите его в терминале.`, true);
    return;
  }
  if (Number(repo.behind) === 0) {
    setHint(uiText('Подтягивать нечего: ветка не отстаёт.'), true);
    return;
  }
  if (Number(repo.ahead) > 0) {
    if (repo.dirty) {
      setHint(uiText('Ветка разошлась, а в рабочей копии есть незакоммиченное: сначала закоммитьте или спрячьте изменения.'), true);
      return;
    }
    showGitMenu(anchorId, [
      { label: 'Pull (rebase)', action: () => confirmGitSyncPull('pull_rebase') },
      { label: 'Pull (merge)', action: () => confirmGitSyncPull('pull_merge') },
    ]);
    return;
  }
  startGitSync('pull_ff');
}

function startGitSync(action, force = true) {
  const cur = current();
  if (!cur) return false;
  const repo = cur.session.repo;
  if (!repo) return false;
  if (!gitSyncReady(repo)) {
    setHint(uiText('Агент не умеет синхронизацию: обновите агента.'), true);
    return false;
  }
  if (gitSync.pending) return false;
  const agent = cur.agent.name;
  const key = gitSyncKey(agent, cur.session.cwd || '');
  const busy = gitSync.busy.get(key) || 0;
  if (busy > 0) setHint(uiText('Идёт операция в другой сессии этого каталога: ждём её конца…'));
  const id = String(++cmdSeq);
  gitSync.pending = id;
  gitSync.action = action;
  gitSync.agent = agent;
  gitSync.session = cur.session.key;
  gitSync.key = key;
  gitSync.before = { ahead: Number(repo.ahead) || 0, behind: Number(repo.behind) || 0 };
  gitSync.busy.set(key, busy + 1);
  if (action === 'fetch') gitSync.lastFetch.set(key, Date.now());
  clearTimeout(gitSync.timer);
  gitSync.timer = setTimeout(() => {
    if (gitSync.pending !== id) return;
    finishGitSync();
    setHint(uiFormat`${GIT_SYNC_LABEL[action] || uiText('Синхронизация')}: агент не ответил.`, true);
  }, GIT_SYNC_WAIT);
  renderGitSync(true);
  renderGitSyncButtons();
  if (
    !send({
      t: 'git_sync',
      id,
      agent,
      session: cur.session.key,
      action,
      force,
    })
  ) {
    finishGitSync();
    setHint(uiText('Нет соединения с панелью.'), true);
    return false;
  }
  return true;
}

// Очередь каталога считается по каждой операции: снимаем одну и не трогаем
// чужую, которая ещё идёт.
function finishGitSync() {
  clearTimeout(gitSync.timer);
  gitSync.timer = null;
  const key = gitSync.key;
  if (key) {
    const busy = gitSync.busy.get(key) || 0;
    if (busy <= 1) gitSync.busy.delete(key);
    else gitSync.busy.set(key, busy - 1);
  }
  gitSync.pending = '';
  gitSync.action = '';
  gitSync.agent = '';
  gitSync.session = '';
  gitSync.key = '';
  gitSync.before = null;
  renderGitSync(true);
  renderGitSyncButtons();
}

function applyGitSyncRepo(repo, msg) {
  if (!repo || !msg) return;
  const checked = Number(msg.checked_at) || 0;
  if (checked > 0) {
    repo.ahead = Number(msg.ahead) || 0;
    repo.behind = Number(msg.behind) || 0;
    repo.upstream = msg.upstream || '';
    repo.dirty = Boolean(msg.dirty);
    repo.detached = Boolean(msg.detached);
    repo.empty = Boolean(msg.empty);
    repo.state = msg.state || '';
    repo.locked = Boolean(msg.locked);
    repo.checked_at = checked;
  }
  if (msg.branch) repo.branch = msg.branch;
}

function gitSyncError(text) {
  const lines = String(text || '')
    .trim()
    .split(/\r?\n/)
    .slice(0, 3);
  return lines.join('\n') || uiText('git не смог выполнить операцию');
}

function gitSyncDone(action, before, msg) {
  const ahead = Number(msg.ahead) || 0;
  const behind = Number(msg.behind) || 0;
  if (action === 'push') return `Push: ↑${(before && before.ahead) || 0} → ${ahead}`;
  if (action === 'fetch') return `Fetch: ${msg.upstream || 'origin'} · ↑${ahead} ↓${behind}`;
  return `Pull: ↓${(before && before.behind) || 0} → ${behind}`;
}

function onGitSync(msg) {
  if (!gitSync.pending || msg.id !== gitSync.pending) return false;
  const action = gitSync.action;
  const before = gitSync.before;
  const agent = gitSync.agent;
  const sessionKey = gitSync.session;
  finishGitSync();
  const session = gitSyncSession(agent, sessionKey);
  if (session) applyGitSyncRepo(session.repo, msg);
  const cur = current();
  if (cur && cur.agent.name === agent && cur.session.key === sessionKey) {
    renderGitSync(true);
    renderGitSyncButtons();
    if (msg.error) setHint(`${GIT_SYNC_LABEL[action] || uiText('Синхронизация')}: ${gitSyncError(msg.error)}`, true);
    else setHint(gitSyncDone(action, before, msg));
  }
  if (gitPanel.shown && gitPanel.agent === agent && gitPanel.session === sessionKey) {
    loadCommits();
    loadGitBranches();
  }
  return true;
}

function onGitSyncError(id, error) {
  if (!gitSync.pending || id !== gitSync.pending) return false;
  const action = gitSync.action;
  finishGitSync();
  setHint(`${GIT_SYNC_LABEL[action] || uiText('Синхронизация')}: ${error || uiText('агент не ответил')}`, true);
  return true;
}

// Fetch на открытии сессии и раз в три минуты при открытой панели Git. Ответ
// на fetch, pull и push сбрасывает кеш у агента, поэтому сразу после операции
// повторный fetch не нужен: время запоминается и здесь.
function syncMaybeFetch() {
  const cur = current();
  if (!cur) return;
  const repo = cur.session.repo;
  if (!repo || !gitSyncReady(repo)) return;
  if (gitSync.pending) return;
  if (!repo.url || !repo.upstream || repo.detached || repo.empty) return;
  const key = gitSyncKey(cur.agent.name, cur.session.cwd || '');
  const last = gitSync.lastFetch.get(key) || 0;
  if (Date.now() - last < GIT_SYNC_EVERY) return;
  startGitSync('fetch', false);
}

// ------------------------------------------------------------ события

// Список коммитов — выбираемое поле, а не просто список: выбранных бывает
// несколько (Ctrl и Shift), и это должно быть видно не только глазами.
$('git-body').setAttribute('role', 'listbox');
$('git-body').setAttribute('aria-multiselectable', 'true');
$('git-btn').addEventListener('click', toggleGitPanel);
// Обновить — значит и сходить в origin: цифры стрелок устаревают так же, как
// история. Если fetch отсюда начать нельзя, хотя бы перечитываем коммиты.
$('git-refresh').addEventListener('click', () => {
  if (!startGitSync('fetch')) loadCommits();
});
$('git-fetch').addEventListener('click', () => startGitSync('fetch'));
$('git-pull').addEventListener('click', () => onGitSyncPull('git-pull'));
$('git-push').addEventListener('click', confirmGitSyncPush);
$('git-close').addEventListener('click', () => hideGitPanel(true));
// Поиск и фильтры истории: поле с лупой, `.*`, `Cc`, недавние запросы и
// выпадающие Branch / User / Date — как в окне Git в IDEA.
$('git-search').addEventListener('input', onGitSearchInput);
$('git-search').addEventListener('keydown', onGitSearchKey);
$('git-search-go').addEventListener('click', () => {
  $('git-search').focus();
  submitGitSearch();
});
// Клик по лупе или пустому месту поля ставит курсор в ввод, а не проходит мимо.
$('git-search-box').addEventListener('click', (e) => {
  if (e.target.closest('button')) return;
  $('git-search').focus();
});
$('git-regex').addEventListener('click', () => toggleGitSearchFlag('regex'));
$('git-case').addEventListener('click', () => toggleGitSearchFlag('caseSensitive'));
$('git-search-recent').addEventListener('click', showGitSearchRecent);
$('git-branch-filter').addEventListener('click', () => showGitBranchMenu());
$('git-user-filter').addEventListener('click', showGitUserMenu);
$('git-date-filter').addEventListener('click', showGitDateMenu);
// Клик мимо меню, прокрутка и смена размера закрывают его: оно висит поверх
// панели, а не привязано к кнопке в потоке страницы.
document.addEventListener(
  'pointerdown',
  (e) => {
    if (!gitMenu.box || gitMenu.box.hidden) return;
    if (gitMenu.box.contains(e.target)) return;
    if (gitMenu.anchor && gitMenu.anchor.contains(e.target)) return;
    closeGitMenu();
  },
  true,
);
document.addEventListener(
  'scroll',
  (e) => {
    if (!gitMenu.box || gitMenu.box.hidden) return;
    // Прокрутка самого списка в меню не закрывает его: высокий список веток
    // или авторов листают на месте, а меню закрывается только при прокрутке
    // страницы или панели под ним.
    if (gitMenu.box.contains(e.target)) return;
    closeGitMenu();
  },
  true,
);
window.addEventListener('resize', closeGitMenu);
document.addEventListener(
  'keydown',
  (e) => {
    if (e.key !== 'Escape' || !gitMenu.box || gitMenu.box.hidden) return;
    closeGitMenu();
    e.stopImmediatePropagation();
  },
  true,
);
// Свой период для Date и подтверждение cherry-pick — модальные окна панели.
$('git-date-form').addEventListener('submit', onGitDateSubmit);
$('git-date-cancel').addEventListener('click', () => $('git-date-dialog').close());
$('git-date-reset').addEventListener('click', () => {
  $('git-date-dialog').close();
  gitPanel.datePreset = 'all';
  gitPanel.since = 0;
  gitPanel.until = 0;
  applyGitFilters();
});
$('git-cherry-pick').addEventListener('click', openGitCherry);
$('git-cherry-form').addEventListener('submit', onGitCherrySubmit);
$('git-cherry-cancel').addEventListener('click', () => $('git-cherry').close());
// Подтверждение push и pull: одно окно на все операции, текст и кнопка свои.
$('git-sync-form').addEventListener('submit', (e) => {
  e.preventDefault();
  $('git-sync').close();
  const action = gitSyncAsk;
  gitSyncAsk = null;
  if (action) startGitSync(action);
});
$('git-sync-cancel').addEventListener('click', () => {
  gitSyncAsk = null;
  $('git-sync').close();
});
$('git-sync').addEventListener('cancel', () => {
  gitSyncAsk = null;
});
// Относительное «обновлено N назад» и fetch раз в три минуты, пока панель Git
// открыта: сеть молчит, когда на цифры не смотрят.
setInterval(() => {
  renderGitSync();
  if (gitPanel.shown) syncMaybeFetch();
}, 15000);
// Догрузка истории: у нижнего края просим следующую порцию заранее, чтобы к
// моменту прокрутки коммиты уже были на месте.
$('git-body').addEventListener('scroll', () => {
  scheduleGitPrefetch();
  if (!gitPanel.shown || gitPanel.loading || gitPanel.more || !gitPanel.hasMore) return;
  const box = $('git-body');
  if (box.scrollTop + box.clientHeight >= box.scrollHeight - 160) loadMoreCommits();
});
// Ширину панели подробностей тянут мышью или меняют стрелками с клавиатуры;
// двойной щелчок возвращает ширину по умолчанию.
$('git-split').addEventListener('pointerdown', startGitResize);
$('git-split').addEventListener('keydown', onGitSplitKey);
$('git-split').addEventListener('dblclick', () => {
  applyGitWidth(0);
  saveGitState();
});
// Высоту панели тянут за верхний край; двойной щелчок возвращает высоту по
// умолчанию.
$('git-resize').addEventListener('pointerdown', startGitPanelResize);
$('git-resize').addEventListener('keydown', onGitResizeKey);
$('git-resize').addEventListener('dblclick', () => {
  applyGitHeight(0);
  saveGitState();
});
// На телефоне подробности накрывают список: сначала возврат к истории.
$('git-detail-back').addEventListener('click', () => {
  gitPanel.detailOpen = false;
  renderGitDetail();
});
// Ширина окна решает, стоит панель подробностей рядом со списком или накрывает
// его: при повороте телефона её видимость пересчитывается.
window.addEventListener('resize', () => {
  if (!gitPanel.shown) return;
  if (gitPanel.detailWidth) setGitWidth(gitPanel.detailWidth, false);
  if (gitPanel.panelHeight) setGitHeight(gitPanel.panelHeight, false);
  syncGitResize();
  renderGitDetail();
});
// Подсказка к хешу привязана к месту ссылки: при прокрутке и смене ширины её
// место устаревает, проще спрятать — наведение повторится.
document.addEventListener('scroll', hideGitHashPop, true);
window.addEventListener('resize', hideGitHashPop);
document.addEventListener(
  'keydown',
  (e) => {
    if (e.key !== 'Escape' || !gitPop.box || gitPop.box.hidden) return;
    hideGitHashPop();
    e.stopImmediatePropagation();
  },
  true,
);
// Дорожки графа на телефоне уже: при переходе через границу перерисовываем
// список, чтобы ширина колонки и координаты совпали.
window.matchMedia('(max-width: 760px)').addEventListener('change', () => {
  if (gitPanel.shown) renderGitList();
});

// Esc закрывает панель, если её не закрывает что-то другое: диалог, меню,
// лента подагента или панель файлов.
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (document.querySelector('dialog[open]')) return;
  if (!$('favorites-menu').hidden || !$('session-menu').hidden || !$('settings-menu').hidden) return;
  if (fileTab || filesPanel.shown) return;
  // Нижнюю панель закрывает обработчик её активной вкладки: терминал или
  // использования закрываются раньше Git.
  if (gitPanel.shown && bottomTab !== 'git') return;
  // Несколько выбранных коммитов Esc сначала схлопывает до одного.
  if (gitPanel.shown && gitPanel.selected.size > 1) {
    const keep = gitPanel.focus || String((gitPanel.commits[0] || {}).hash || '');
    gitPanel.selected = new Set(keep ? [keep] : []);
    gitPanel.anchor = keep;
    markGitFocus();
    syncGitDetail();
    return;
  }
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
  gitPanel.pending = null;
  gitPanel.agent = '';
  gitPanel.session = '';
  gitPanel.branch = '';
  gitPanel.commits = [];
  gitPanel.error = '';
  gitPanel.loading = false;
  gitPanel.loaded = false;
  gitPanel.focus = '';
  gitPanel.selected.clear();
  gitPanel.anchor = '';
  gitPanel.jump = '';
  gitPanel.reveal = '';
  gitPanel.collapsed.clear();
  gitPanel.reqMode = '';
  gitPanel.skip = 0;
  gitPanel.hasMore = true;
  gitPanel.more = false;
  gitPanel.moreError = '';
  clearTimeout(gitPanel.searchTimer);
  gitPanel.searchTimer = null;
  gitPanel.branchReq = '';
  gitPanel.query = '';
  gitPanel.regex = false;
  gitPanel.caseSensitive = false;
  gitPanel.branchFilter = '';
  gitPanel.userFilter = '';
  gitPanel.since = 0;
  gitPanel.until = 0;
  gitPanel.datePreset = 'all';
  gitPanel.branches = [];
  gitPanel.authors = [];
  gitPanel.cherryReq = '';
  clearTimeout(gitPanel.cherryTimer);
  gitPanel.cherryTimer = null;
  closeGitMenu();
  $('git-search').value = '';
  clearTimeout(gitPanel.prefetchTimer);
  gitPanel.prefetchTimer = null;
  gitPanel.detailCache.clear();
  gitPanel.detailPending.clear();
  clearGitDetail();
  $('git-body').replaceChildren();
  $('git-branch').textContent = uiText('Все ветки');
  $('git-meta').textContent = '';
  renderGitTitle();
  gitPanel.shown = false;
  syncBottomPanels();
  syncGitButton();
}

// После переподключения история могла измениться, а запрос — потеряться.
function reloadGitOnReconnect() {
  if (!gitPanel.shown) return;
  loadCommits();
}
