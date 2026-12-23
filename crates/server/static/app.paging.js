'use strict';

// Прокрутка ленты: догрузка ранних сообщений, закреп за своим сообщением
// и кнопка «в конец».

// ------------------------------------------------------------ ранние сообщения

// Сколько страниц подряд нажатие на закреп просит, пока не дойдёт до
// предыдущего своего сообщения. Обычно хватает одной; предел — страховка от
// бесконечной догрузки, если своих сообщений в ранних нет вовсе.
const PIN_OLDER_MAX = 20;

// Кнопка догрузки живёт первой строкой ленты: очистка ленты выбрасывает её из
// DOM, поэтому возвращаем на место перед каждым новым элементом.
function mountOlder() {
  const feed = $('feed');
  if (feed.firstChild !== olderBtn) feed.prepend(olderBtn);
}

function updateOlder() {
  olderBtn.hidden = !olderMore || !nodes.size;
  olderBtn.disabled = olderPending;
  olderBtn.textContent = olderPending ? uiText('Загрузка…') : uiText('Загрузить ранние сообщения');
  // Ждём ранние — в открытом списке наверху крутится строка ожидания.
  setNavLoading(olderPending);
}

function resetOlder() {
  clearTimeout(olderTimer);
  olderPending = false;
  pinOlderFrom = null;
  pinOlderPages = 0;
  // Пока агент не сказал, что перед лентой что-то есть, кнопки не показываем.
  olderMore = false;
  mountOlder();
  updateOlder();
}

// `true` — запрос ушёл (или ответ на такой же уже ждём); `false` — грузить
// нечего или соединения нет. По этому ответу нажатие закрепа понимает,
// дождётся ли оно догрузки, или идти обычным путём.
function askOlder() {
  if (!selected || !olderMore || !nodes.size) return false;
  if (olderPending) return true;
  if (!send({ t: 'older', agent: selected.agent, session: selected.session })) return false;
  olderPending = true;
  updateOlder();
  // Догрузка — запрос агенту: ответа может не быть, если он отключился, поэтому
  // не оставляем кнопку навсегда в «Загрузке».
  clearTimeout(olderTimer);
  olderTimer = setTimeout(() => {
    olderPending = false;
    // Ждать догрузку больше некому: нажатие на закреп идёт обычным путём.
    pinOlderFrom = null;
    updateOlder();
    setHint(uiText('Ранние сообщения не загрузились: агент не ответил.'), true);
  }, 10_000);
  return true;
}

// Прокрутка до верхней кромки сама просит более ранние сообщения: доводить до
// них отдельным нажатием кнопки не нужно. Кнопка остаётся для тех случаев,
// когда догрузку не вышло запустить прокруткой.
function askOlderAtTop() {
  if (!olderMore || olderPending || !nodes.size) return;
  if ($('feed').scrollTop > 0) return;
  askOlder();
}

olderBtn.addEventListener('click', askOlder);

// Ранние сообщения пришли: ставим их в начало ленты, не сдвигая то место,
// которое человек читает.
function applyOlder(msg) {
  clearTimeout(olderTimer);
  olderPending = false;
  if (msg.error) {
    pinOlderFrom = null;
    updateOlder();
    setHint(uiFormat`Ранние сообщения не загрузились: ${msg.error}`, true);
    return;
  }
  olderMore = msg.more !== false;
  msg.items = (msg.items || []).map(plainItem);
  cachePrepend('', msg.items || []);  mountOlder();
  const feed = $('feed');
  const pinned = myMessages()[pinIdx] || null;
  // Держимся за первый элемент ленты: после вставки выше он же должен остаться
  // на том же месте экрана. Браузер сам подтягивает прокрутку (scroll anchoring),
  // но не везде и не всегда — остаток доводим вручную. Черта копии и её фон —
  // не сообщения: они могут переехать в догруженное, и якорем служит то, что
  // стоит за ними.
  let anchor = olderBtn.nextElementSibling;
  while (anchor && (anchor.classList.contains('fork-line') || anchor.classList.contains('fork-zone'))) {
    anchor = anchor.nextElementSibling;
  }
  const anchorTop = anchor ? anchor.getBoundingClientRect().top : 0;
  const frag = document.createDocumentFragment();
  // Результаты вызовов сопоставляются между собой внутри старой части ленты:
  // очередь вызовов новой части им не достаётся.
  const savedCalls = pendingCalls;
  pendingCalls = [];
  for (const item of msg.items || []) {
    // Такое сообщение уже показано: страницы не пересекаются, но агент может
    // ответить повторно на второй запрос.
    if (nodes.has(item.id)) continue;
    rememberRequest(item);
    placeItem(item, frag);
  }
  pendingCalls = savedCalls;
  olderBtn.after(frag);
  // Догруженное могло начать новый ход или продолжить прежний: плашки и
  // свёрнутость ходов теперь считаются от новых элементов.
  applyTurnFolds(feed, '');
  renderMarkdown.fitTables(feed);
  if (anchor) {
    const shift = anchor.getBoundingClientRect().top - anchorTop;
    if (shift) feed.scrollTop += shift;
  }
  // Закреп остаётся на том же сообщении, но его номер среди своих сдвинулся.
  const list = myMessages();
  pinIdx = pinned ? list.indexOf(pinned) : list.length - 1;
  updateOlder();
  syncPin();
  syncForkLine();
  syncMessageNav();
  // Открытый список показывает догруженное сразу, не дожидаясь паузы: строки
  // появляются с короткой анимацией, а не «прыгают» через четверть секунды.
  if (msgNavOpen) buildMsgNav();
  updateToEnd();
  // Продолжение нажатия на самый старый закреп: догруженное могло принести
  // предыдущее своё сообщение.
  if (pinOlderFrom) continuePinOlder(list);
  // Прокрутка открытой сессии ждёт более ранние сообщения: без этого шага она
  // осталась бы наверху, не дойдя до сохранённого места.
  if (feedRestore) applyFeedRestore();
  else if (pendingJump) continueSearchJump();
}

// Нажатие на самый старый закреп догружает ранние сообщения до предыдущего
// своего и везёт к нему ленту. Страницы без своих сообщений (одни ответы)
// пропускаем и просим следующую.
function continuePinOlder(list) {
  const at = list.indexOf(pinOlderFrom);
  if (at > 0) {
    pinOlderFrom = null;
    pinOlderPages = 0;
    // Дальше закреп, как и при обычном нажатии, показывает следующее своё —
    // но если раньше него в догруженном ничего нет, остаётся на том, к
    // которому едем: следующего ещё нет в ленте, и его текст показать неоткуда.
    pinIdx = Math.max(0, at - 2);
    renderPin(list);
    jumpToNode(list[at - 1]);
    return;
  }
  if (at === 0 && pinOlderPages < PIN_OLDER_MAX && askOlder()) {
    pinOlderPages += 1;
    return;
  }
  // Раньше своих сообщений нет: нажатие идёт обычным путём — к самому старому
  // и по кругу к последнему.
  pinOlderFrom = null;
  jumpToPin();
}

// ------------------------------------------------------------ закреп и конец ленты

// Свои сообщения в ленте по порядку: отправленные и ещё стоящие в очереди.
// Порядок берём из DOM: ранние сообщения вставляются в начало ленты, а не в
// конец, и порядок вставки в `nodes` этому уже не соответствует.
function myMessages() {
  return [...$('feed').querySelectorAll('.item.user')];
}

function messageText(node) {
  const body = node.querySelector('.body');
  return ((body ? body.textContent : node.textContent) || '').replace(/\s+/g, ' ').trim();
}

function renderPin(list) {
  $('pin-preview').textContent = messageText(list[pinIdx]) || uiText('Сообщение');
  const count = $('pin-count');
  // Счётчик нужен, только когда закрепов несколько: по нему видно, где мы.
  count.hidden = list.length < 2;
  count.textContent = `${pinIdx + 1} / ${list.length}`;
}

// Полоса нужна, только когда в ней есть что показать: список сообщений или
// своё сообщение. Иначе это пустая строка, отнимающая у ленты высоту.
function syncFeedBar() {
  $('feed-bar').hidden = $('pin').hidden && $('msg-nav').hidden;
}

// Лента изменилась: новое своё сообщение снова становится закрепом, а если
// закреплённое пропало (сообщение ушло из очереди), индекс подтягиваем к концу.
function syncPin() {
  const list = myMessages();
  if (!list.length) {
    resetPin();
    return;
  }
  const newest = list[list.length - 1].dataset.id || '';
  if (newest !== pinNewestId) {
    pinNewestId = newest;
    pinIdx = list.length - 1;
  }
  if (pinIdx < 0 || pinIdx >= list.length) pinIdx = list.length - 1;
  $('pin').hidden = false;
  renderPin(list);
  syncFeedBar();
}

function resetPin() {
  clearFlash();
  clearTimeout(pinJumpTimer);
  pinJumping = false;
  scrollHoldUntil = 0;
  $('pin').hidden = true;
  $('pin-preview').textContent = '';
  $('pin-count').hidden = true;
  $('to-end').hidden = true;
  pinIdx = -1;
  pinNewestId = '';
  pinOlderFrom = null;
  pinOlderPages = 0;
  syncFeedBar();
}

function clearFlash() {
  clearTimeout(flashTimer);
  flashId = '';
  for (const node of nodes.values()) node.classList.remove('flash');
}

// Прокрутка к сообщению с подсветкой. Нужна и закрепу, и переходу из избранного:
// сообщение ставим ближе к верху ленты, чтобы был виден и ответ на него.
function jumpToNode(node) {
  const feed = $('feed');
  const box = feed.getBoundingClientRect();
  const item = node.getBoundingClientRect();
  const top = feed.scrollTop + item.top - box.top - Math.min(120, feed.clientHeight * 0.25);
  // Авто-прилипание к концу на время перехода выключено: иначе первый же ответ
  // агента вернул бы ленту вниз, не дав дочитать найденное сообщение.
  scrollHoldUntil = Date.now() + 600;
  // Переход — это чтение найденного, а не просьба остаться в конце: новый текст
  // не должен возвращать ленту вниз. Остановка ровно в конце (последнее своё
  // сообщение) снова включит следование сама.
  followEnd = false;
  feed.scrollTo({ top: Math.max(0, top), behavior: 'smooth' });
  clearFlash();
  flashId = node.dataset.id || '';
  node.classList.add('flash');
  flashTimer = setTimeout(clearFlash, 1600);
  // Сообщение стоит ниже кромки, чтобы был виден ответ; пока лента едет,
  // закреп и список сообщений не должны пересчитывать выбор по кромке — иначе
  // подсветится предыдущее сообщение, а не выбранное.
  holdPinJump();
}

// Пока лента едет к сообщению, закреп не пересчитываем по положению: он уже
// показывает следующее. Следующая ручная прокрутка снова включит следование.
function holdPinJump() {
  pinJumping = true;
  clearTimeout(pinJumpTimer);
  pinJumpTimer = setTimeout(() => {
    pinJumping = false;
  }, 1500);
}

// Переход по закрепу: к сообщению, на котором он стоит, и закреп — на
// предыдущее своё (после самого старого — по кругу к последнему).
function jumpToPin() {
  const list = myMessages();
  if (!list.length) return;
  if (pinIdx < 0 || pinIdx >= list.length) pinIdx = list.length - 1;
  const node = list[pinIdx];
  jumpToNode(node);
  pinIdx = pinIdx === 0 ? list.length - 1 : pinIdx - 1;
  renderPin(list);
}

$('pin').addEventListener('click', () => {
  // Прошлое нажатие ещё ждёт ранние сообщения: повторное ничего не добавляет,
  // ответ вот-вот придёт.
  if (pinOlderFrom) return;
  const list = myMessages();
  if (!list.length) return;
  if (pinIdx < 0 || pinIdx >= list.length) pinIdx = list.length - 1;
  // На самом старом закрепе за лентой может быть ещё что-то: нажатие сначала
  // догружает ранние сообщения до предыдущего своего и везёт к нему, а не
  // перескакивает к последнему. Переход продолжит applyOlder, когда страница
  // придёт.
  if (pinIdx === 0 && olderMore) {
    pinOlderFrom = list[0];
    pinOlderPages = 0;
    if (askOlder()) return;
    pinOlderFrom = null;
  }
  jumpToPin();
});

// ------------------------------------------------------------ список сообщений

// Полоса в левом верхнем углу ленты: под закрепом и левее сообщений. Свёрнутая
// занимает одну строку, по наведению раскрывается списком своих сообщений и
// ответов агента, нажатие на строку везёт ленту к выбранному сообщению.
// Список собирается из ленты, а не из данных агента: в нём ровно то, что уже
// показано, и ни одного сообщения, к которому некуда перейти.
const MSG_NAV_ROLE = { user: uiText('Вы'), assistant: uiText('Агент') };
const MSG_NAV_HOVER = window.matchMedia('(hover: hover)');

let msgNavOpen = false;
let msgNavPinned = false;
let msgNavHover = false;
let msgNavTimer = null;
let msgNavHoverTimer = null;
let msgNavCloseTimer = null;
let msgNavActive = '';
// Что сейчас собрано в списке: его элементы и место черты копии. По этой подписи
// видно, нужно ли пересобирать строки или достаточно обновить подписи.
let msgNavKey = '';

// Только свои сообщения и ответы агента: вызовы инструментов и размышления —
// не то, к чему возвращаются списком.
function navMessages() {
  return [...$('feed').querySelectorAll('.item.text.user, .item.text.assistant')];
}

// Какое сообщение стоит у верхней кромки ленты — та же логика, что у закрепа:
// у самого низа это последнее, выше — ближайшее к кромке.
function currentMsgId() {
  const list = navMessages();
  if (!list.length) return '';
  if (nearEnd()) return list[list.length - 1].dataset.id || '';
  const edge = $('feed').getBoundingClientRect().top + 1;
  let id = list[0].dataset.id || '';
  for (const node of list) {
    if (node.getBoundingClientRect().top <= edge) id = node.dataset.id || '';
    else break;
  }
  return id;
}

function markMsgNav() {
  for (const row of $('msg-nav-list').children) {
    row.classList.toggle('active', msgNavOpen && row.dataset.id === msgNavActive);
  }
}

// Подсказка строки: начало сообщения, но не всё сообщение — иначе подсказка
// закрывала бы собой ленту.
function navTitle(text) {
  return text.length > 300 ? `${text.slice(0, 300).trimEnd()}…` : text;
}

// Дата и время у правого края строки — когда сообщение пришло. Время есть не у
// всех: у сообщения, дописанного лентой, отметка появляется позже, поэтому
// подпись дополняем и при обновлении строки на месте.
function appendNavWhen(row, node) {
  const ts = Number(node.dataset.ts);
  const when = row.querySelector('.msg-nav-when');
  if (!ts) return;
  const text = whenText(ts);
  if (!when) row.append(el('span', 'msg-nav-when', text));
  else if (when.textContent !== text) when.textContent = text;
}

function navRow(node) {
  const role = node.classList.contains('user') ? 'user' : 'assistant';
  const text = messageText(node);
  const row = el('button', `msg-nav-row ${role}`);
  row.type = 'button';
  row.dataset.id = node.dataset.id || '';
  row.title = navTitle(text);
  row.append(el('span', 'msg-nav-mark', MSG_NAV_ROLE[role]), el('span', 'msg-nav-text', text || '…'));
  appendNavWhen(row, node);
  row.addEventListener('click', () => {
    // Узел ищем по id: пока список открыт, лента могла заменить элемент.
    const target = nodes.get(row.dataset.id);
    if (!target) {
      buildMsgNav();
      return;
    }
    jumpToNode(target);
    msgNavActive = row.dataset.id;
    markMsgNav();
    // Список не должен закрывать сообщение, к которому только что перешли.
    if (!msgNavPinned) setMsgNavOpen(false);
  });
  return row;
}

// Черта в списке сообщений: ниже неё — сообщения, появившиеся уже в копии,
// выше — скопированная история. В ленте на этом же месте стоит её сестра.
function navSeparator() {
  const sep = el('div', 'msg-nav-sep');
  sep.append(el('span', 'msg-nav-sep-label', uiText('Ветка')));
  sep.title = uiText('Ниже — сообщения, появившиеся уже в этой копии; выше — скопированная переписка');
  return sep;
}

// Строка ожидания в открытом списке: догрузка ранних — это запрос агенту, и
// без неё список молчал бы до ответа.
function setNavLoading(on) {
  const list = $('msg-nav-list');
  if (!list) return;
  const here = list.querySelector('.msg-nav-loading');
  if (on && !here) {
    const row = el('div', 'msg-nav-loading');
    row.append(el('span', 'msg-nav-spinner'), el('span', '', uiText('Загрузка…')));
    list.prepend(row);
  } else if (!on && here) {
    here.remove();
  }
}

function buildMsgNav() {
  clearTimeout(msgNavTimer);
  msgNavTimer = null;
  const list = $('msg-nav-list');
  const items = navMessages();
  if (!items.length) {
    list.replaceChildren(el('div', 'msg-nav-empty', uiText('Сообщений пока нет.')));
    msgNavKey = '';
    return;
  }
  // Черта копии в списке: после последнего скопированного сообщения (-1 —
  // перед первым, если скопированное ещё не догружено; -2 — черты нет).
  const after = !forkEdgeOn ? -2 : forkNavStopId
    ? items.findIndex((node) => (node.dataset.id || '') === forkNavStopId)
    : -1;
  const key = `${after}\n${items.map((node) => node.dataset.id || '').join('\n')}`;
  if (key === msgNavKey) {
    // Лента дописывает текст в уже показанные сообщения: меняем подписи на
    // месте, иначе прокрутка списка под мышью сбивалась бы на каждом куске.
    let i = 0;
    for (const row of list.children) {
      if (row.classList.contains('msg-nav-sep') || row.classList.contains('msg-nav-loading')) continue;
      const text = messageText(items[i]);
      const span = row.querySelector('.msg-nav-text');
      if (span && span.textContent !== (text || '…')) span.textContent = text || '…';
      appendNavWhen(row, items[i]);
      const hint = navTitle(text);
      if (row.title !== hint) row.title = hint;
      i += 1;
    }
  } else {
    const at = list.scrollTop;
    const prev = new Set();
    for (const row of list.children) if (row.dataset.id) prev.add(row.dataset.id);
    const rows = [];
    items.forEach((node, i) => {
      rows.push(navRow(node));
      if (i === after) rows.push(navSeparator());
    });
    if (after === -1) rows.unshift(navSeparator());
    // Догруженные ранние встают над прочитанным: без анимации это выглядело
    // как рывок списка, поэтому новые строки появляются мягко.
    if (prev.size) {
      for (const row of rows) {
        if (row.dataset.id && !prev.has(row.dataset.id)) row.classList.add('msg-nav-new');
      }
    }
    list.replaceChildren(...rows);
    setNavLoading(olderPending);
    list.scrollTop = at;
    msgNavKey = key;
  }
  markMsgNav();
}

// Открытый список показывает, где человек сейчас: его сообщение — в поле
// зрения списка, а не за прокруткой. При обновлении ленты не повторяем: список
// уехал бы под мышью.
function revealMsgNav() {
  const row = [...$('msg-nav-list').children].find((r) => r.dataset.id === msgNavActive);
  if (row) row.scrollIntoView({ block: 'center' });
}

// Размер списка считаем от самой ленты: справа может стоять панель файлов, и
// окно тут не мера. Высота — не больше трети ленты, ширина — в полтора раза
// больше прежней колонки: в строке рядом с началом сообщения стоит дата.
function sizeMsgNav() {
  const feed = $('feed');
  const list = $('msg-nav-list');
  const room = Math.max(160, feed.clientWidth - 20);
  const width = Math.min(room, Math.min(320, room) * 1.5);
  list.style.width = `${Math.round(width)}px`;
  list.style.maxHeight = `${Math.max(120, Math.round(feed.clientHeight / 3))}px`;
}

function setMsgNavOpen(open) {
  const nav = $('msg-nav');
  open = open && !nav.hidden;
  if (open === msgNavOpen) return;
  msgNavOpen = open;
  nav.classList.toggle('open', open);
  $('msg-nav-toggle').setAttribute('aria-expanded', open ? 'true' : 'false');
  if (open) {
    msgNavActive = currentMsgId();
    sizeMsgNav();
    buildMsgNav();
    revealMsgNav();
  } else {
    clearTimeout(msgNavTimer);
    msgNavTimer = null;
  }
}

// Лента стала другой ширины или высоты (панель файлов, поворот телефона) —
// список под полосой должен уместиться так же.
window.addEventListener('resize', sizeMsgNav);

function syncMsgNavOpen() {
  setMsgNavOpen(msgNavHover || msgNavPinned);
}

// Лента изменилась: счётчик обновляем сразу, а открытый список — с задержкой,
// чтобы поток текста не пересобирал его на каждый кусок ответа.
function syncMessageNav() {
  const count = navMessages().length;
  $('msg-nav').hidden = count === 0;
  $('msg-nav-count').textContent = count ? String(count) : '';
  syncFeedBar();
  if (!count) {
    msgNavActive = '';
    if (msgNavOpen) setMsgNavOpen(false);
    return;
  }
  if (!msgNavOpen) return;
  clearTimeout(msgNavTimer);
  msgNavTimer = setTimeout(buildMsgNav, 250);
}

// Пока список открыт, подсветка и прокрутка списка идут за лентой.
function followMsgNav() {
  if (!msgNavOpen) return;
  const id = currentMsgId();
  if (id === msgNavActive) return;
  msgNavActive = id;
  markMsgNav();
  const row = [...$('msg-nav-list').children].find((r) => r.dataset.id === id);
  if (row) row.scrollIntoView({ block: 'nearest' });
}

const msgNav = $('msg-nav');
msgNav.addEventListener('pointerenter', (e) => {
  if (e.pointerType !== 'mouse') return;
  clearTimeout(msgNavCloseTimer);
  // Небольшая задержка: мышь, проезжающая через угол ленты, не должна
  // раскрывать список поверх сообщений.
  clearTimeout(msgNavHoverTimer);
  msgNavHoverTimer = setTimeout(() => {
    msgNavHover = true;
    syncMsgNavOpen();
  }, 120);
});
msgNav.addEventListener('pointerleave', (e) => {
  if (e.pointerType !== 'mouse') return;
  clearTimeout(msgNavHoverTimer);
  // Между полосой и списком есть зазор в несколько пикселей, и курсор проходит
  // его мгновенно: закрываем не сразу, а дав мышке перейти в список — иначе он
  // пропадал на полпути к любому сообщению.
  clearTimeout(msgNavCloseTimer);
  msgNavCloseTimer = setTimeout(() => {
    msgNavHover = false;
    if (!msgNavPinned) syncMsgNavOpen();
  }, 220);
});
// Где нет мыши (телефон, клавиатура), список открывает нажатие на подпись.
$('msg-nav-toggle').addEventListener('click', () => {
  if (MSG_NAV_HOVER.matches && msgNavHover) return;
  setMsgNavOpen(!msgNavOpen);
});
msgNav.addEventListener('focusin', (e) => {
  // Тап по кнопке тоже ставит фокус. Если открывать на любой focusin, первый же
  // тап открывает список и тут же закрывает его кликом: на телефоне «нажатие»
  // не срабатывает, а список появляется только со второго раза. По фокусу
  // открываем только клавиатуру — у неё :focus-visible, у мыши и пальца нет.
  if (e.target instanceof Element && e.target.matches(':focus-visible')) setMsgNavOpen(true);
});
msgNav.addEventListener('focusout', () => {
  requestAnimationFrame(() => {
    if (msgNav.contains(document.activeElement)) return;
    clearTimeout(msgNavCloseTimer);
    msgNavHover = false;
    syncMsgNavOpen();
  });
});
$('msg-nav-pin').addEventListener('click', () => {
  msgNavPinned = !msgNavPinned;
  const pin = $('msg-nav-pin');
  pin.setAttribute('aria-pressed', msgNavPinned ? 'true' : 'false');
  pin.setAttribute('aria-label', msgNavPinned ? uiText('Открепить список') : uiText('Закрепить список'));
  pin.title = msgNavPinned ? uiText('Открепить список') : uiText('Закрепить список');
  syncMsgNavOpen();
});
msgNav.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  msgNavPinned = false;
  $('msg-nav-pin').setAttribute('aria-pressed', 'false');
  $('msg-nav-pin').setAttribute('aria-label', uiText('Закрепить список'));
  $('msg-nav-pin').title = uiText('Закрепить список');
  clearTimeout(msgNavCloseTimer);
  msgNavHover = false;
  setMsgNavOpen(false);
  $('msg-nav-toggle').focus();
});
// Нажатие мимо открытого списка закрывает его: на телефоне наведения нет, и
// без этого список остался бы поверх ленты.
document.addEventListener(
  'pointerdown',
  (e) => {
    if (!msgNavOpen || msgNavPinned || msgNav.contains(e.target)) return;
    clearTimeout(msgNavCloseTimer);
    msgNavHover = false;
    setMsgNavOpen(false);
  },
  true,
);

// Прокрутка списка к самому верху просит более ранние сообщения — так же, как
// прокрутка ленты. Догруженные строки встают выше, а место чтения не съезжает:
// за него отвечает navAnchor в buildMsgNav.
const navList = $('msg-nav-list');

function askOlderFromNav() {
  const list = navList;
  if (!msgNavOpen || list.scrollTop > 0 || !olderMore || olderPending) return;
  askOlder();
}

navList.addEventListener('scroll', askOlderFromNav, { passive: true });
// Короткий список не прокручивается, но жест «тяну вверх» на нём всё равно
// должен просить ранние: колесо и палец идут мимо события прокрутки.
navList.addEventListener(
  'wheel',
  (e) => {
    if (e.deltaY < 0) askOlderFromNav();
  },
  { passive: true },
);
let navTouchY = null;
navList.addEventListener(
  'touchstart',
  (e) => {
    navTouchY = e.touches[0] ? e.touches[0].clientY : null;
  },
  { passive: true },
);
navList.addEventListener(
  'touchmove',
  (e) => {
    if (navTouchY === null || !e.touches[0]) return;
    if (e.touches[0].clientY - navTouchY > 16) askOlderFromNav();
  },
  { passive: true },
);

function nearEnd() {
  const feed = $('feed');
  return feed.scrollHeight - feed.scrollTop - feed.clientHeight < 80;
}

// Закреп следует за прокруткой: показывает своё сообщение, ближайшее выше верхней
// кромки ленты, а у самого низа — последнее своё. Как в Telegram, где закреп
// меняется синхронно с движением ленты.
function followPin() {
  const list = myMessages();
  if (!list.length) return;
  let idx = list.length - 1;
  if (!nearEnd()) {
    const edge = $('feed').getBoundingClientRect().top + 1;
    idx = 0;
    for (let i = 0; i < list.length; i++) {
      if (list[i].getBoundingClientRect().top <= edge) idx = i;
      else break;
    }
  }
  if (idx !== pinIdx) {
    pinIdx = idx;
    renderPin(list);
  }
}

// Кнопка «в конец» — только когда лента прокручена вверх: внизу она не нужна.
function updateToEnd() {
  $('to-end').hidden = nodes.size === 0 || nearEnd();
}

$('to-end').addEventListener('click', () => {
  scrollHoldUntil = 0;
  // Нажатие — это и есть просьба вернуться в конец: дальше лента снова следует
  // за новым текстом.
  followEnd = true;
  const feed = $('feed');
  feed.scrollTo({ top: feed.scrollHeight, behavior: 'smooth' });
});

// ------------------------------------------------------------ место чтения

// Сколько пикселей от низа считается «в конце»: меньше двух строк запаса, чтобы
// дрожь пальца и округление прокрутки не превращали чтение середины в «я в
// конце». По тому же признаку лента следует за новым текстом (`followEnd`):
// «рядом с концом» — ещё не «у конца».
const PLACE_END = 24;

function placeAtEnd() {
  const feed = $('feed');
  return feed.scrollHeight - feed.scrollTop - feed.clientHeight <= PLACE_END;
}

// Лента стала ниже не по воле читателя: появилась строка хода с временем и
// токенами, полоса закрепа или список запросов агента. Прокрутка при этом стоит
// на месте, и низ последнего сообщения уезжает под кромку: лента перестаёт быть
// «в конце», хотя человек ничего не трогал. Стоит это дороже, чем та высота,
// которую отняли: сохранённое место чтения записывается как середина ленты, и,
// вернувшись в ту же сессию, панель уже не следует за новым текстом — новые
// слова агента ленту не двигают. Поэтому, если человек был в конце, после
// изменения высоты ставим ленту туда же. В обратную сторону (полоса исчезла,
// лента выросла) браузер подтягивает прокрутку сам, но и это здесь проверяется:
// прокрутка ставится, только когда до низа действительно не хватает.
new ResizeObserver(() => {
  if (!followEnd || feedRestore) return;
  const feed = $('feed');
  if (feed.scrollHeight - feed.scrollTop - feed.clientHeight > PLACE_END) feed.scrollTop = feed.scrollHeight;
}).observe($('feed'));

// Где остановилась прокрутка ленты: элемент у верхней кромки и его смещение.
// В конец лента возвращается не пикселями, а признаком `end`: новый ответ
// делает прежний низ уже не концом. Пиксели нужны запасным вариантом — если
// сохранённого сообщения в загруженной части ленты уже нет.
function feedPlace() {
  const feed = $('feed');
  if (!nodes.size) return null;
  if (placeAtEnd()) return { end: true, id: '', off: 0, top: 0 };
  const box = feed.getBoundingClientRect();
  for (const node of feed.querySelectorAll('.item')) {
    const b = node.getBoundingClientRect();
    if (b.bottom > box.top + 1) {
      return {
        id: node.dataset.id || '',
        off: +(b.top - box.top).toFixed(1),
        top: Math.round(feed.scrollTop),
        end: false,
      };
    }
  }
  return { id: '', off: 0, top: Math.round(feed.scrollTop), end: false };
}

// Ставит ленту на сохранённое место. Сообщение из сохранённого места может быть
// в ещё не догруженной части: тогда встаём на то же место по пикселям, а
// applyOlder попробует найти его после каждой страницы.
function applyFeedPlace(pos) {
  const feed = $('feed');
  if (!pos || pos.end) {
    feed.scrollTop = feed.scrollHeight;
    return;
  }
  const node = pos.id ? nodes.get(pos.id) : null;
  if (node) {
    const box = feed.getBoundingClientRect();
    const want = feed.scrollTop + node.getBoundingClientRect().top - box.top - (pos.off || 0);
    feed.scrollTop = Math.max(0, want);
    return;
  }
  if (pos.top > 0) {
    feed.scrollTop = Math.min(pos.top, feed.scrollHeight);
    return;
  }
  feed.scrollTop = feed.scrollHeight;
}

// Место пришло от агента: лента уже собрана — ставим сразу, ещё нет — применит
// applyHistory, когда лента придёт. Ответа нет вовсе — через полторы секунды
// открываем с конца.
function onFeedPlace(msg) {
  const rest = feedRestore;
  if (!rest || rest.key !== `${msg.agent}\n${msg.session}`) return;
  clearTimeout(rest.timer);
  rest.timer = null;
  rest.pos = msg.pos || null;
  applyFeedRestore();
}

function applyFeedRestore() {
  const rest = feedRestore;
  if (!rest || !rest.ready || rest.pos === undefined) return;
  const pos = rest.pos;
  const feed = $('feed');
  // Сохранённое сообщение в загруженной части ленты отсутствует, а прокрутка
  // была выше неё: значит, место в ещё не догруженных ранних сообщениях.
  // Просим страницу за страницей, пока не дойдём или они не кончатся.
  const max = Math.max(0, feed.scrollHeight - feed.clientHeight);
  if (pos && !pos.end && !nodes.has(pos.id || '') && pos.top > max + 1 && olderMore && rest.tries < PIN_OLDER_MAX) {
    rest.tries += 1;
    if (askOlder()) return;
  }
  feedRestore = null;
  applyFeedPlace(pos);
  // Куда встала лента, то и решает, следует ли она теперь за новым текстом:
  // место в середине — не следует, место в конце — следует.
  followEnd = placeAtEnd();
  updateToEnd();
}

function askFeedPlace(agent, session) {
  const rest = feedRestore;
  if (!send({ t: 'scroll', id: String(++cmdSeq), agent, session })) {
    // Соединения нет: сохранённое место не узнать, лента откроется с конца.
    if (rest) rest.pos = null;
    return;
  }
  if (!rest) return;
  clearTimeout(rest.timer);
  rest.timer = setTimeout(() => {
    if (feedRestore !== rest || rest.pos !== undefined) return;
    // Ответа так и нет: место чтения останется неизвестным.
    rest.pos = null;
    applyFeedRestore();
  }, 1500);
}

// Прокрутку сохраняем после остановки, а не на каждое движение: агенту это
// запись файла, и делать её на каждый пиксель незачем.
function noteFeedPlace() {
  if (!selected) return;
  // Пока сохранённое место ещё не пришло, нынешняя (ещё не поставленная)
  // прокрутка не должна его затереть.
  if (feedRestore && feedRestore.pos === undefined) return;
  clearTimeout(feedSaveTimer);
  feedSaveTimer = setTimeout(sendFeedPlace, 700);
}

function flushFeedPlace() {
  clearTimeout(feedSaveTimer);
  feedSaveTimer = null;
  sendFeedPlace();
}

function sendFeedPlace() {
  if (!selected) return;
  // Сохранённое место ещё не пришло: то, что видно сейчас, — ещё не чтение.
  if (feedRestore && feedRestore.pos === undefined) return;
  const pos = feedPlace();
  if (!pos) return;
  const sig = `${pos.end ? 1 : 0}|${pos.id}|${Math.round(pos.off)}|${Math.round(pos.top)}`;
  if (sig === feedSentPlace) return;
  if (send({ t: 'scroll_set', agent: selected.agent, session: selected.session, pos })) feedSentPlace = sig;
}

$('feed').addEventListener(
  'scroll',
  () => {
    updateToEnd();
    if (pinJumping) {
      // Ждём, пока плавная прокрутка к закрепу перестанет присылать события.
      clearTimeout(pinJumpTimer);
      pinJumpTimer = setTimeout(() => {
        pinJumping = false;
      }, 150);
      // Проезд к сообщению намерения читателя не выражает, но остановка ровно
      // в конце — это уже его место чтения.
      if (placeAtEnd()) followEnd = true;
      return;
    }
    // Следование за концом — только по прокрутке самого читателя: отвёл ленту
    // вверх, чтобы перечитать, — и новый текст больше её не тянет.
    followEnd = placeAtEnd();
    followPin();
    followMsgNav();
    askOlderAtTop();
    noteFeedPlace();
  },
  { passive: true },
);

// Место чтения сохраняем и тогда, когда страницу уводят в фон: на телефоне
// вкладку могут закрыть, не дав сработать отложенной записи.
window.addEventListener('pagehide', flushFeedPlace);
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'hidden') flushFeedPlace();
});
