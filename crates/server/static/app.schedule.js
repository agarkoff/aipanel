'use strict';

// Отложенные сообщения: меню по правой кнопке на кнопке отправки, отдельная
// вкладка со списком и календарик с красной точкой у поля ввода. Сами сообщения
// хранит и отправляет агент (`scheduled.json` у него на машине), поэтому они
// уходят и после закрытия панели, и с телефона, и с компьютера — отправитель у
// них один.

// Список открытой сессии. Порядок — как у агента: сначала ожидающие конца хода,
// затем по времени.
let scheduled = [];
// Команды, ответа на которые ждём: id -> { kind, agent, session, text, afterTurn, timer }.
const scheduleReqs = new Map();
// Старый агент не знает команды отложек и молчит: без срока ожидания подсказка
// «Откладываю…» висела бы вечно, а поле — с уже отправленным текстом.
const SCHEDULE_TIMEOUT = 8000;
// Долгое нажатие на кнопку отправки: меню открылось, а клик после него —
// часть жеста, а не отправка.
let scheduleMenuHeld = false;
let schedulePressTimer = null;
// Когда меню открылось по `contextmenu`: на телефоне этот же жест заканчивается
// кликом по кнопке, и его нужно погасить, иначе сообщение уйдёт сразу.
let scheduleContextAt = 0;

const schedulesShown = () => $('app').classList.contains('schedules');

function schedulePad(n) {
  return String(n).padStart(2, '0');
}

// Значение для `datetime-local` — местное время без секунд.
function scheduleInputValue(ts) {
  const d = new Date(ts);
  return `${d.getFullYear()}-${schedulePad(d.getMonth() + 1)}-${schedulePad(d.getDate())}T${schedulePad(d.getHours())}:${schedulePad(d.getMinutes())}`;
}

function scheduleTime(d) {
  return `${schedulePad(d.getHours())}:${schedulePad(d.getMinutes())}`;
}

function scheduleSameDay(a, b) {
  return a.getFullYear() === b.getFullYear()
    && a.getMonth() === b.getMonth()
    && a.getDate() === b.getDate();
}

// Подпись отложки: «После конца хода», «Сегодня, 18:30», «Завтра, 09:00» или
// дата. Время показываем местное, как и в выборе времени.
function scheduleWhen(item) {
  if (item.after_turn) return uiText('После конца хода');
  const at = new Date(item.at);
  if (!Number.isFinite(at.getTime())) return uiText('Время не выбрано');
  const now = new Date();
  const tomorrow = new Date(now);
  tomorrow.setDate(now.getDate() + 1);
  if (scheduleSameDay(at, now)) return uiFormat`Сегодня, ${scheduleTime(at)}`;
  if (scheduleSameDay(at, tomorrow)) return uiFormat`Завтра, ${scheduleTime(at)}`;
  const opts = { day: 'numeric', month: 'short' };
  if (at.getFullYear() !== now.getFullYear()) opts.year = 'numeric';
  return `${at.toLocaleDateString(uiLocale, opts)}, ${scheduleTime(at)}`;
}

function sortSchedules(list) {
  return list.slice().sort((a, b) => {
    const ta = Boolean(a.after_turn);
    const tb = Boolean(b.after_turn);
    if (ta !== tb) return ta ? -1 : 1;
    return (a.at || 0) - (b.at || 0) || (a.created || 0) - (b.created || 0);
  });
}

// ------------------------------------------------------------ кнопка и вкладка

// Календарик появляется только когда есть что показывать: у пустой сессии он
// отнимал бы место у поля ввода.
function syncScheduleButton() {
  const show = Boolean(selected) && scheduled.length > 0;
  const btn = $('schedule-btn');
  btn.hidden = !show;
  btn.title = show ? uiFormat`Отложенные: ${scheduled.length}` : uiText('Отложенные сообщения');
  btn.setAttribute('aria-label', btn.title);
}

function showScheduled(show) {
  $('app').classList.toggle('schedules', show);
  $('scheduled').hidden = !show;
  if (show) {
    renderScheduled();
    $('scheduled-body').scrollTop = 0;
  }
}

function openScheduled() {
  if (!selected) return;
  setScheduleMenu(false);
  showScheduled(true);
  $('scheduled-back').focus();
}

function closeScheduled() {
  if (!schedulesShown()) return;
  showScheduled(false);
  // Возврат к полю ввода: человек, скорее всего, продолжит писать.
  $('text').focus();
}

// Ушли из сессии или открыли другую: её отложки к новой не относятся, а список
// придёт от агента заново.
function resetScheduleView() {
  scheduled = [];
  showScheduled(false);
  schedHint('');
  syncScheduleButton();
}

function applySchedules(agent, session, items) {
  if (!selected || selected.agent !== agent || selected.session !== session) return;
  scheduled = sortSchedules(Array.isArray(items) ? items : []);
  syncScheduleButton();
  if (schedulesShown()) renderScheduled();
}

function schedHint(text, isError) {
  const hint = $('scheduled-hint');
  hint.textContent = text || '';
  hint.classList.toggle('error', Boolean(isError));
}

// ------------------------------------------------------------ список

function scheduleAction(iconPaths, title, onPress) {
  const btn = el('button', 'sched-action');
  btn.type = 'button';
  btn.title = title;
  btn.setAttribute('aria-label', title);
  btn.append(icon(iconPaths));
  btn.addEventListener('click', onPress);
  return btn;
}

function scheduleRow(item) {
  const row = el('div', item.error ? 'sched-row failed' : 'sched-row');
  row.dataset.id = item.id;
  const head = el('div', 'sched-head');
  head.append(el('span', item.after_turn ? 'sched-when after-turn' : 'sched-when', scheduleWhen(item)));
  row.append(head, el('div', 'sched-text', item.text));
  const foot = el('div', 'sched-foot');
  if (item.error) foot.append(el('span', 'sched-error', item.error));
  const actions = el('div', 'sched-actions');
  actions.append(
    scheduleAction(
      ['M3.2 8h8.6', 'M8.6 4.6 12 8l-3.4 3.4'],
      item.error ? uiText('Повторить отправку') : uiText('Отправить сейчас'),
      () => sendScheduleCommand('now', item),
    ),
    scheduleAction(
      ['M4.5 4.5l7 7', 'M11.5 4.5l-7 7'],
      uiText('Убрать из отложенных'),
      () => sendScheduleCommand('delete', item),
    ),
  );
  foot.append(actions);
  row.append(foot);
  return row;
}

function scheduleGroup(title, items) {
  const group = el('section', 'sched-group');
  const head = el('h3', 'sched-group-title');
  head.textContent = title;
  head.append(el('span', 'sched-count', String(items.length)));
  const list = el('div', 'sched-list');
  list.append(...items.map(scheduleRow));
  group.append(head, list);
  return group;
}

function renderScheduled() {
  const body = $('scheduled-body');
  const cur = current();
  $('scheduled-subtitle').textContent = cur
    ? uiFormat`${cur.session.title} · отложено: ${scheduled.length}`
    : '';
  if (!scheduled.length) {
    body.replaceChildren(
      el('p', 'sched-empty', uiText('Отложенных сообщений нет. Напишите текст и нажмите правой кнопкой на кнопку отправки.')),
    );
    return;
  }
  const turn = scheduled.filter((item) => item.after_turn);
  const timed = scheduled.filter((item) => !item.after_turn);
  const groups = [];
  if (turn.length) groups.push(scheduleGroup(uiText('После конца хода'), turn));
  if (timed.length) groups.push(scheduleGroup(uiText('По времени'), timed));
  body.replaceChildren(...groups);
}

// ------------------------------------------------------------ отправка отложки

function scheduleCurrent() {
  const cur = current();
  if (!cur) return null;
  return { agent: cur.agent.name, session: cur.session.key, element: cur };
}

// Запоминает ожидание ответа агента и снимает его по сроку: молчание старого
// агента не должно оставлять кнопки погашенными навсегда.
function rememberScheduleReq(id, req) {
  req.timer = setTimeout(() => {
    if (!scheduleReqs.has(id)) return;
    scheduleReqs.delete(id);
    const text = uiText('Отложка: агент не ответил. Возможно, его нужно обновить.');
    if (schedulesShown()) schedHint(text, true);
    else setHint(text, true);
  }, SCHEDULE_TIMEOUT);
  scheduleReqs.set(id, req);
}

function sendScheduleCommand(kind, item) {
  const cur = scheduleCurrent();
  if (!cur) return;
  const id = String(++cmdSeq);
  const msg = {
    t: kind === 'delete' ? 'schedule_delete' : 'schedule_now',
    id,
    agent: cur.agent,
    session: cur.session,
    schedule: item.id,
  };
  if (!send(msg)) {
    schedHint(uiText('Нет соединения с сервером.'), true);
    return;
  }
  rememberScheduleReq(id, { kind, agent: cur.agent, session: cur.session });
  // Кнопки строки гаснут до ответа: второй раз нажать «отправить сейчас» незачем.
  const row = $('scheduled-body').querySelector(`.sched-row[data-id="${CSS.escape(item.id)}"]`);
  if (row) for (const btn of row.querySelectorAll('.sched-action')) btn.disabled = true;
  schedHint(kind === 'delete' ? uiText('Убираю…') : uiText('Отправляю…'));
}

// ------------------------------------------------------------ меню у кнопки

function setScheduleMenu(open) {
  $('send-menu').hidden = !open;
  $('send').setAttribute('aria-expanded', String(open));
  if (!open) {
    clearTimeout(schedulePressTimer);
    schedulePressTimer = null;
  }
}

// Что мешает отложить: пустое сообщение откладывать незачем. Картинки можно:
// при откладывании они, как и при обычной отправке, сначала сохраняются в
// каталог проекта, а в сообщение попадают их пути — дальше это обычный текст.
function scheduleBlocked() {
  if (!selected) return uiText('Сессия не открыта.');
  if (!$('text').value.trim() && !pendingImages.length) return uiText('Напишите сообщение, чтобы отложить его.');
  return '';
}

function openScheduleMenu() {
  if ($('composer').hidden) return;
  setScheduleMenu(true);
}

function openScheduleDialog() {
  setScheduleMenu(false);
  const blocked = scheduleBlocked();
  if (blocked) {
    setHint(blocked, true);
    return;
  }
  const at = Date.now() + 60 * 60 * 1000;
  $('schedule-at').value = scheduleInputValue(Math.ceil(at / 300_000) * 300_000);
  const text = $('text').value.trim();
  $('schedule-preview').textContent = text ? firstLine(text) : uiText('Сообщение с картинками');
  $('schedule-hint').textContent = '';
  $('schedule-dialog').showModal();
}

// Убирает из поля только те картинки, которые ушли в отложку: если человек
// успел вставить новую, пока шёл ответ агента, её трогать нельзя.
function forgetScheduledImages(entries) {
  if (!entries.length) return;
  const keep = [];
  for (const entry of pendingImages) {
    if (entries.includes(entry)) {
      URL.revokeObjectURL(entry.url);
      continue;
    }
    keep.push(entry);
  }
  pendingImages = keep;
  renderAttachments();
}

// Добавляет отложку. Время проверяет диалог, «после конца хода» его не требует.
// Картинки до отправки живут на сервере в памяти, поэтому сначала сохраняем их
// в проект — так же, как при обычной отправке, — и откладываем уже пути к ним.
async function addScheduled(kind, at) {
  if (imageSending) return;
  const blocked = scheduleBlocked();
  if (blocked) {
    setHint(blocked, true);
    return;
  }
  const cur = scheduleCurrent();
  if (!cur) return;
  const agent = cur.agent;
  const session = cur.session;
  const images = pendingImages.slice();
  let paths = [];
  if (images.length) {
    imageSending = true;
    const wasDisabled = $('send').disabled;
    $('send').disabled = true;
    try {
      paths = await saveImagesForSend(agent, session);
    } catch (err) {
      setHint(err.message || uiText('Картинки не сохранились.'), true);
      return;
    } finally {
      imageSending = false;
      $('send').disabled = wasDisabled;
      updateSendButton();
    }
    if (!selected || selected.agent !== agent || selected.session !== session) {
      setHint(uiText('Картинки сохранены в проект, но открыта другая сессия — сообщение не отложено.'), true);
      return;
    }
  }
  // Текст читаем после сохранения картинок: пока шла передача, его могли
  // дополнить, и терять напечатанное нельзя.
  const text = $('text').value;
  const outgoing = composeOutgoing(text, paths);
  const id = String(++cmdSeq);
  const msg = {
    t: 'schedule_add',
    id,
    agent,
    session,
    text: outgoing,
    kind,
  };
  if (kind === 'time') msg.at = at;
  if (!send(msg)) {
    setHint(uiText('Нет соединения с сервером.'), true);
    return;
  }
  rememberScheduleReq(id, {
    kind: 'add',
    agent,
    session,
    text,
    images,
    afterTurn: kind === 'turn',
  });
  setHint(kind === 'turn' ? uiText('Уйдёт после конца хода.') : uiText('Откладываю…'));
}

// Ответ агента на добавление, отмену или отправку отложки.
function onScheduleResult(msg) {
  const req = scheduleReqs.get(msg.id);
  if (!req) return;
  scheduleReqs.delete(msg.id);
  clearTimeout(req.timer);
  if (!msg.ok) {
    const text = uiFormat`Отложка: ${msg.error || uiText('агент не ответил')}`;
    if (schedulesShown()) schedHint(text, true);
    else setHint(text, true);
    return;
  }
  if (req.kind !== 'add') {
    if (schedulesShown()) schedHint(req.kind === 'delete' ? uiText('Отложенное сообщение убрано.') : uiText('Отправлено.'));
    return;
  }
  // Поле очищаем, только если это всё ещё та сессия и тот же текст: пока шёл
  // ответ, человек мог уйти в другую или продолжить печатать.
  if (selected && selected.agent === req.agent && selected.session === req.session) {
    if ($('text').value === req.text) {
      $('text').value = '';
      resetHistoryNav();
      autoGrow();
      updateSendButton();
      // Отправленный текст черновиком больше не считается — как при обычной отправке.
      saveDraft();
      flushDraft();
    }
    // Картинки, которые ушли в отложку, из поля убираем: они уже в проекте, а
    // повторно в следующем сообщении не нужны.
    forgetScheduledImages(req.images || []);
  }
  setHint(req.afterTurn ? uiText('Отложено: уйдёт после конца хода.') : uiText('Сообщение отложено.'));
}

// ------------------------------------------------------------ обработчики

$('schedule-btn').addEventListener('click', openScheduled);
$('scheduled-back').addEventListener('click', closeScheduled);

$('send-later').addEventListener('click', openScheduleDialog);
$('send-after-turn').addEventListener('click', () => {
  setScheduleMenu(false);
  addScheduled('turn', 0).catch((err) => setHint(err.message || uiText('Не удалось отложить.'), true));
});

// Правая кнопка на кнопке отправки — меню, как в Telegram. На телефоне то же
// меню открывает долгое нажатие: правой кнопки там нет.
$('send').addEventListener('contextmenu', (e) => {
  e.preventDefault();
  scheduleContextAt = Date.now() + 800;
  openScheduleMenu();
});
$('send').addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return;
  clearTimeout(schedulePressTimer);
  schedulePressTimer = setTimeout(() => {
    schedulePressTimer = null;
    scheduleMenuHeld = true;
    openScheduleMenu();
  }, 500);
});
for (const type of ['pointerup', 'pointercancel', 'pointerleave']) {
  $('send').addEventListener(type, () => {
    clearTimeout(schedulePressTimer);
    schedulePressTimer = null;
  });
}
// Клик после долгого нажатия — часть жеста: меню остаётся, отправки нет. Так же
// закрывается меню, если человек нажал кнопку отправки при открытом меню.
$('send').addEventListener(
  'click',
  (e) => {
    if (Date.now() < scheduleContextAt) {
      // Клик, которым закончился долгий жест: меню уже открыто, отправлять нечего.
      scheduleContextAt = 0;
      scheduleMenuHeld = false;
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (scheduleMenuHeld) {
      // Клик после долгого нажатия — часть жеста: меню остаётся открытым,
      // отправки нет.
      scheduleMenuHeld = false;
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if ($('send-menu').hidden) return;
    // Нажали кнопку отправки при открытом меню: закрываем его, не отправляя.
    e.preventDefault();
    e.stopPropagation();
    setScheduleMenu(false);
  },
  true,
);

document.addEventListener('pointerdown', (e) => {
  if ($('send-menu').hidden) return;
  if ($('send-menu').contains(e.target) || $('send').contains(e.target)) return;
  setScheduleMenu(false);
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !$('send-menu').hidden) setScheduleMenu(false);
});

$('schedule-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const at = new Date($('schedule-at').value).getTime();
  if (!Number.isFinite(at)) {
    $('schedule-hint').textContent = uiText('Укажите дату и время.');
    return;
  }
  if (at <= Date.now() + 5000) {
    $('schedule-hint').textContent = uiText('Это время уже прошло — выберите будущее.');
    return;
  }
  $('schedule-dialog').close();
  addScheduled('time', at).catch((err) => setHint(err.message || uiText('Не удалось отложить.'), true));
});
$('schedule-cancel').addEventListener('click', () => $('schedule-dialog').close());

// Быстрый выбор: час, сегодняшний вечер или завтрашнее утро. Если время уже
// прошло, берём следующий день.
function setScheduleQuick(ts) {
  $('schedule-at').value = scheduleInputValue(ts);
  $('schedule-hint').textContent = '';
}

function scheduleAt(hours, minutes) {
  const d = new Date();
  d.setHours(hours, minutes, 0, 0);
  if (d.getTime() <= Date.now() + 5000) d.setDate(d.getDate() + 1);
  return d.getTime();
}

$('schedule-in-hour').addEventListener('click', () => setScheduleQuick(Date.now() + 60 * 60 * 1000));
$('schedule-evening').addEventListener('click', () => setScheduleQuick(scheduleAt(19, 0)));
$('schedule-morning').addEventListener('click', () => setScheduleQuick(scheduleAt(9, 0)));
