'use strict';

// Поле ввода: отправка, рост по тексту, история стрелками и остановка хода.

// ------------------------------------------------------------ история запросов

function historyKey() {
  return selected ? `${selected.agent}\n${selected.session}` : '';
}

function historyEntries() {
  // Сначала запросы из ленты (в хронологическом порядке), затем отправленные
  // из этого браузера, которые агент ещё не успел показать в ленте.
  return [...feedRequests.values(), ...(sentRequests.get(historyKey()) || [])];
}

// Возврат к обычному вводу: текущее содержимое поля становится черновиком.
function resetHistoryNav() {
  histPos = 0;
  histDraft = $('text').value;
}

// ------------------------------------------------------------ черновики сессий

// Черновик живёт у агента (как избранное), поэтому он один на все устройства:
// набрали на компьютере — открыли на телефоне и продолжили. Здесь — кэш
// последнего известного текста и отложенная отправка правок агенту.
//
// Пока листается история стрелками, в поле лежит чужой запрос, а черновик
// сессии — тот, что был до листания (histDraft): сохранять нужно именно его.

const DRAFT_DELAY = 400; // мс без нажатий — и черновик уходит агенту
let draftTimer = 0;
let draftQueued = null; // { key, agent, session, text } — последнее, что нужно отправить
// Правки, отправленные агенту, но ещё не подтверждённые его эхом. Пока ответа
// нет, пришедший черновик может быть снимком, прочитанным до нашей правки: он
// старше поля. Ключ тот же, значение — отправленный текст.
const draftAwait = new Map();
// После переподключения первый пришедший черновик может быть снимком, который
// агент прочитал до нашей правки. Если в поле уже есть текст, он новее.
const draftHold = new Set();

function draftKeyOf(agent, session) {
  return `${agent}\n${session}`;
}

// Правка в поле или уход из сессии: запоминаем локально и просим агента сохранить.
function saveDraft() {
  if (!selected) return;
  const key = historyKey();
  const text = histPos ? histDraft : $('text').value;
  if (text) drafts.set(key, text);
  else drafts.delete(key);
  queueDraft(selected.agent, selected.session, text);
}

// Отправка откладывается: агенту незачем получать сообщение на каждую букву.
function queueDraft(agent, session, text) {
  draftQueued = { key: draftKeyOf(agent, session), agent, session, text };
  clearTimeout(draftTimer);
  draftTimer = setTimeout(flushDraft, DRAFT_DELAY);
}

function flushDraft() {
  clearTimeout(draftTimer);
  const queued = draftQueued;
  draftQueued = null;
  if (!queued) return;
  // Уже сохранено (например, это наше же эхо) — повторять не нужно.
  if (draftSaved.get(queued.key) === queued.text) return;
  if (send({ t: 'draft', agent: queued.agent, session: queued.session, text: queued.text })) {
    draftSaved.set(queued.key, queued.text);
    // Ждём эхо именно этого текста: до него чужие черновики могут быть старше.
    draftAwait.set(queued.key, queued.text);
  }
}

// Переподключение: эхо прошлых правок потерялось вместе с соединением, ждать
// его больше нечего. Недописанное отправляем заново — оно ещё не уходило, — а
// первый снимок черновика поле с текстом не затирает: неизвестно, новее он
// правки или старше, а человек смотрит на свой текст.
function resyncDraft() {
  draftAwait.clear();
  draftHold.clear();
  if (!selected) return;
  if (draftQueued) flushDraft();
  draftHold.add(historyKey());
}

// Черновик пришёл от агента: его сохранило это или другое устройство.
function onRemoteDraft(agent, session, text) {
  const key = draftKeyOf(agent, session);
  const held = draftHold.delete(key);
  // Своё эхо подтверждает сохранение, но поле не трогает: за время пути его
  // могли отправить (и очистить), продолжить печатать или листать историю.
  if (draftAwait.has(key)) {
    if (draftAwait.get(key) === text) {
      draftAwait.delete(key);
      draftSaved.set(key, text);
    }
    // Всё, что пришло раньше нашего эха, — снимок, прочитанный агентом до
    // правки. Он старше того, что уже в поле, и отменять это не должен.
    return;
  }
  const open = selected && selected.agent === agent && selected.session === session;
  // Снимок после переподключения: поле с текстом не трогаем (см. resyncDraft).
  if (held && open && $('text').value) return;
  // Незаконченная правка ещё не ушла агенту: она новее любого снимка.
  if (draftQueued && draftQueued.key === key) return;
  // Листают историю: в поле запрос, а черновик сессии ждёт в histDraft.
  if (open && histPos) return;
  // Поле правили после последней сверки (вставили текст, отправили сообщение):
  // местный текст новее чужого, и затирать его нельзя.
  if (open && $('text').value !== (draftSaved.get(key) || '')) return;
  draftSaved.set(key, text);
  if (text) drafts.set(key, text);
  else drafts.delete(key);
  if (!open || $('text').value === text) return;
  $('text').value = text;
  resetHistoryNav();
  autoGrow();
  updateSendButton();
}

function loadDraft() {
  const area = $('text');
  area.value = selected ? drafts.get(historyKey()) || '' : '';
  resetHistoryNav();
  autoGrow();
  updateSendButton();
}

// Отправленный запрос — в историю, пока он не пришёл в ленту. Имя не должно
// совпадать с `rememberRequest` ленты: второе объявление функции затирает первое.
function rememberSent(text) {
  const key = historyKey();
  if (!key) return;
  let list = sentRequests.get(key);
  if (!list) sentRequests.set(key, (list = []));
  list.push(text);
}

// Запрос дошёл до ленты: убираем его временную копию, иначе в истории был бы дубль.
function consumeSentRequest(text) {
  const key = historyKey();
  const list = sentRequests.get(key);
  if (!list) return;
  const i = list.indexOf(text);
  if (i < 0) return;
  list.splice(i, 1);
  if (!list.length) sentRequests.delete(key);
}

// step = 1 — к более старому запросу, -1 — к более новому.
// false означает, что событие не наше: стрелка должна двигать каретку как обычно.
function navigateHistory(step) {
  const list = historyEntries();
  const area = $('text');
  if (step > 0) {
    if (!list.length || histPos >= list.length) return false;
    // Просмотр начинаем только с начала поля, иначе Up листает строки текста.
    // В однострочном черновике двигать каретку вверх некуда, поэтому там Up
    // всегда вызывает историю — как в оболочке.
    // Дальше Up продолжает листать, даже если каретка в конце: текст не менялся.
    if (histPos === 0) {
      const atStart = area.selectionStart === 0 && area.selectionEnd === 0;
      if (!atStart && area.value.includes('\n')) return false;
      histDraft = area.value;
    }
    histPos += 1;
    area.value = list[list.length - histPos];
  } else {
    if (histPos === 0) return false;
    histPos -= 1;
    area.value = histPos === 0 ? histDraft : list[list.length - histPos];
  }
  // Каретка в конец, чтобы сразу править запрос.
  area.setSelectionRange(area.value.length, area.value.length);
  autoGrow();
  updateSendButton();
  return true;
}

// ------------------------------------------------------------ стрелка истории

// На телефоне стрелок нет, Enter переносит строку, и до истории запросов не
// добраться: листает кнопка у правого края поля. Она нужна только когда листать
// есть что и это не мешает: поле пустое или в нём уже запрос из истории. Пока в
// поле свой текст, кнопка спрятана — она закрывала бы конец строк и отнимала
// ширину у многострочного черновика.
function historyNavVisible() {
  if (!touchInput || !selected || $('composer').hidden) return false;
  if ($('text').disabled) return false;
  if (histPos > 0) return true;
  return !$('text').value && historyEntries().length > 0;
}

function syncHistoryNav() {
  const show = historyNavVisible();
  $('history-nav').hidden = !show;
  $('text').classList.toggle('has-history-nav', show);
}

// Тап по стрелке — к более старому запросу, как ArrowUp на компьютере. С самого
// старого — обратно к черновику: иначе кнопка перестала бы отвечать, а вернуть
// набранное было бы нечем.
function stepHistory() {
  const area = $('text');
  if (navigateHistory(1)) {
    // Клавиатура должна остаться: дальше правят восстановленный запрос.
    area.focus();
    return;
  }
  if (!histPos) return;
  histPos = 0;
  area.value = histDraft;
  area.setSelectionRange(area.value.length, area.value.length);
  autoGrow();
  updateSendButton();
  area.focus();
}

// pointerdown без preventDefault увёл бы фокус из поля, и клавиатура закрывалась
// бы на каждом тапе.
$('history-nav').addEventListener('pointerdown', (e) => e.preventDefault());
$('history-nav').addEventListener('click', stepHistory);

$('composer').addEventListener('submit', (e) => {
  e.preventDefault();
  // Кнопка у поля одна, как в Telegram: на пустом поле это микрофон. Микрофон
  // включает только нажатие на саму кнопку — Enter в пустом поле ничего не
  // делает, иначе запись начиналась бы случайно.
  const tapped = voiceTap;
  voiceTap = false;
  if (voiceRec) {
    stopVoice();
    return;
  }
  const text = $('text').value;
  if (!selected) return;
  if (!text.trim()) {
    if (tapped) startVoice();
    return;
  }
  const msg = { t: 'send', id: String(++cmdSeq), agent: selected.agent, session: selected.session, text };
  if (send(msg)) {
    // Ответ на отправку узнаём по id: он относится к этому чату, а не к списку.
    sendIds.set(msg.id, commandKey(msg.agent, msg.session));
    rememberSent(text);
    $('text').value = '';
    resetHistoryNav();
    // Отправленный текст черновиком больше не считается: агент стирает его у
    // себя, и на других устройствах поле тоже очищается.
    saveDraft();
    flushDraft();
    autoGrow();
    updateSendButton();
    setHint('Отправляется…');
  } else {
    setHint('Нет соединения с сервером.', true);
  }
});

// Ответ агента на отправленное сообщение. Доставка — новость самого чата: если
// он уже закрыт (человек ушёл в список сессий) или открыт другой, подсказку не
// показываем — иначе на телефоне «Доставлено агенту.» висело бы внизу списка.
function onSendResult(msg) {
  const key = sendIds.get(msg.id);
  sendIds.delete(msg.id);
  if (msg.ok) {
    if (key && selected && key === commandKey(selected.agent, selected.session)) {
      setHint('Доставлено агенту.', false, { list: false });
    }
    return;
  }
  setHint(`Ошибка: ${msg.error || 'неизвестная'}`, true);
}

// ------------------------------------------------------------ вставка текста

// Файл в base64: сервер и агент принимают вложение строкой, как голосовую
// запись. Один помощник на двоих — вложения и распознавание речи.
function blobToBase64(blob) {
  return new Promise((done) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result || '');
      done(url.slice(url.indexOf(',') + 1));
    };
    reader.onerror = () => done('');
    reader.readAsDataURL(blob);
  });
}

// Текст встаёт туда, где стояла каретка. Пробелы по краям — чтобы слова не
// склеивались, если каретка была посреди фразы. Так же вставляется
// распознанная речь и путь сохранённого вложения.
function insertAtCaret(text) {
  const area = $('text');
  const start = area.selectionStart ?? area.value.length;
  const end = area.selectionEnd ?? area.value.length;
  const before = area.value.slice(0, start);
  const after = area.value.slice(end);
  const lead = before && !/\s$/.test(before) ? ' ' : '';
  const tail = after && !/^\s/.test(after) ? ' ' : '';
  const inserted = lead + text + tail;
  area.value = before + inserted + after;
  const caret = start + inserted.length;
  area.setSelectionRange(caret, caret);
  resetHistoryNav();
  autoGrow();
  // Подсказка команд открыта по `/` в начале поля: вставленный текст её меняет.
  if (slash.isOpen()) slash.refresh();
  updateSendButton();
  // Вставленный текст — такой же черновик, как набранный руками: он должен
  // дойти до других устройств и пережить перезапуск панели.
  saveDraft();
  if (!touchInput) area.focus();
}

// ------------------------------------------------------------ вложения

// Предел файла — как у сервера и агента (`MAX_ATTACH_BYTES` в протоколе).
const ATTACH_MAX_BYTES = 50 * 1024 * 1024;
// Файл идёт частями, каждая — отдельное сообщение. Одним сообщением передача
// молчала бы всю дорогу: сервер видит сообщение только целиком и не отличил бы
// медленный канал от оборванного.
const ATTACH_CHUNK_BYTES = 1024 * 1024;
// Сколько частей в пути: следующая уходит, когда агент подтвердил прошлую. Две
// держат канал занятым и при этом не заполняют очередь агента и память.
const ATTACH_WINDOW = 2;
// Столько ждём, что агент откроет файл. Ответ маленький и идёт в обход данных,
// поэтому молчание здесь — это агент старой версии, который команду не знает.
const ATTACH_READY_MS = 20000;
// Столько ждём ответ на одну часть: 1 МБ файла — это ~1,4 МБ строки, значит
// канал должен быть не медленнее ~23 КБ/с. Медленнее — уже не передача.
const ATTACH_CHUNK_MS = 60000;

// Файл сохраняет агент на машине сессии — там же, где работает инструмент.
// Панель получает относительный путь и вставляет его в поле ввода, как будто
// путь набрали руками: дальше он уходит в консоль вместе с вопросом.
//   id, file, name, agent, session — что и куда передаём;
//   sent, acked, total — сколько частей отослано, подтверждено и всего;
//   timer — сторож ответа; ended — `attach_end` уже отправлен.
let attachWait = null;
// Файлы, ожидающие отправки: выбранные пачкой уходят по одному, чтобы пути
// вставали в поле в том же порядке, в каком выбраны файлы.
let attachQueue = [];

$('attach').addEventListener('mousedown', (e) => e.preventDefault());
$('attach').addEventListener('click', () => {
  if (!selected || $('attach').disabled) return;
  $('attach-file').click();
});

$('attach-file').addEventListener('change', () => {
  const files = [...($('attach-file').files || [])];
  // Поле очищается сразу: иначе повторный выбор того же файла не даст события.
  $('attach-file').value = '';
  if (!selected) return;
  for (const file of files) {
    if (!file.size) {
      setHint(`Вложение: «${file.name}» пустой.`, true);
    } else if (file.size > ATTACH_MAX_BYTES) {
      setHint(`Вложение: «${file.name}» больше ${ATTACH_MAX_BYTES >> 20} МБ.`, true);
    } else {
      attachQueue.push({ file, agent: selected.agent, session: selected.session });
    }
  }
  sendNextAttach();
});

function sendNextAttach() {
  if (attachWait) return;
  const next = attachQueue.shift();
  if (!next) return;
  const wait = {
    id: String(++cmdSeq),
    file: next.file,
    name: next.file.name,
    agent: next.agent,
    session: next.session,
    sent: 0,
    acked: 0,
    total: Math.max(1, Math.ceil(next.file.size / ATTACH_CHUNK_BYTES)),
    ended: false,
    sending: false,
    timer: 0,
  };
  attachWait = wait;
  const left = attachQueue.length ? `, ещё ${attachQueue.length}` : '';
  setHint(`Сохраняю «${wait.name}»${left}…`);
  armAttachTimer(
    ATTACH_READY_MS,
    'Вложение: агент не ответил. Возможно, он версии без вложений — проверьте, что он обновлён.',
  );
  if (
    !send({
      t: 'attach_begin',
      id: wait.id,
      agent: wait.agent,
      session: wait.session,
      name: wait.name,
      size: next.file.size,
    })
  ) {
    attachQueue = [];
    endAttachWait('Вложение: нет соединения с сервером.', true);
  }
}

// Сторож ответа: пока он не истёк, передача считается живой. Сработал —
// отменяем вложение (агент уберёт недописанный файл) и говорим причину.
function armAttachTimer(ms, text) {
  const wait = attachWait;
  if (!wait) return;
  clearTimeout(wait.timer);
  wait.timer = setTimeout(() => {
    if (attachWait !== wait) return;
    cancelAttach(wait.id);
    attachQueue = [];
    endAttachWait(text, true);
  }, ms);
}

function cancelAttach(id) {
  send({ t: 'attach_cancel', id });
}

// Агент открыл файл: передачу можно начинать.
function onAttachReady(msg) {
  const wait = attachWait;
  if (!wait || msg.id !== wait.id) return;
  armAttachTimer(
    ATTACH_CHUNK_MS,
    `Вложение «${wait.name}»: передача прервалась.`,
  );
  pumpAttach();
}

// Шлёт части, пока в пути меньше `ATTACH_WINDOW`. Читается ровно один кусок:
// держать в памяти 50 МБ в base64 больше не нужно.
async function pumpAttach() {
  const wait = attachWait;
  if (!wait || wait.sending) return;
  wait.sending = true;
  try {
    while (attachWait === wait && wait.sent - wait.acked < ATTACH_WINDOW && wait.sent < wait.total) {
      const seq = wait.sent;
      const start = seq * ATTACH_CHUNK_BYTES;
      const end = Math.min(start + ATTACH_CHUNK_BYTES, wait.file.size);
      const data = await blobToBase64(wait.file.slice(start, end));
      // Пока читали, передачу могли отменить или начать другую.
      if (attachWait !== wait) return;
      if (!data) {
        cancelAttach(wait.id);
        attachQueue = [];
        endAttachWait(`Вложение: не удалось прочитать «${wait.name}».`, true);
        return;
      }
      if (!send({ t: 'attach_chunk', id: wait.id, seq, data })) {
        attachQueue = [];
        endAttachWait('Вложение: нет соединения с сервером.', true);
        return;
      }
      wait.sent += 1;
    }
  } finally {
    wait.sending = false;
  }
  // Части уходят по порядку, поэтому «конец» можно слать сразу за последней:
  // агент допишет файл и ответит путём.
  if (attachWait === wait && wait.sent === wait.total && !wait.ended) {
    wait.ended = true;
    if (!send({ t: 'attach_end', id: wait.id })) {
      attachQueue = [];
      endAttachWait('Вложение: нет соединения с сервером.', true);
    }
  }
}

// Агент записал часть: показываем, сколько прошло, и шлём следующую.
function onAttachProgress(msg) {
  const wait = attachWait;
  if (!wait || msg.id !== wait.id) return;
  if (msg.seq < wait.acked) return;
  wait.acked = msg.seq + 1;
  const got = Math.min(Number(msg.got) || 0, wait.file.size);
  const left = attachQueue.length ? `, ещё ${attachQueue.length}` : '';
  setHint(`Сохраняю «${wait.name}» — ${fileSize(got)} из ${fileSize(wait.file.size)}${left}…`);
  armAttachTimer(
    ATTACH_CHUNK_MS,
    `Вложение «${wait.name}»: передача прервалась.`,
  );
  pumpAttach();
}

// Ответ агента: он сохранил файл в каталог проекта и вернул путь. Ошибку
// показывает подсказка, а следующий файл из пачки отправляется в любом случае.
function onAttached(msg) {
  if (!attachWait || msg.id !== attachWait.id) return;
  const { name, agent, session } = attachWait;
  endAttachWait();
  if (msg.error) {
    setHint(`Вложение «${name}»: ${msg.error}`, true);
  } else if (!msg.path) {
    setHint(`Вложение «${name}»: агент не вернул путь.`, true);
  } else if (!selected || selected.agent !== agent || selected.session !== session) {
    // Пока файл сохранялся, открыли другую сессию: вставлять путь некуда, но и
    // терять его молча нельзя.
    setHint(`Вложение сохранено: ${msg.path} — открыта другая сессия, путь не вставлен.`, true);
  } else {
    insertAtCaret(msg.path);
    setHint('');
  }
  sendNextAttach();
}

// Сколько уже передано — по-человечески: килобайты у маленького, мегабайты у
// большого.
function fileSize(bytes) {
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(bytes >= 10 * 1024 * 1024 ? 0 : 1)} МБ`;
  }
  return `${Math.max(1, Math.round(bytes / 1024))} КБ`;
}

function endAttachWait(error, isError) {
  if (attachWait) {
    clearTimeout(attachWait.timer);
    attachWait = null;
  }
  if (error) setHint(error, Boolean(isError));
}

// Поле ввода растёт вместе с текстом, до 40% высоты экрана.
function autoGrow() {
  // Стрелка истории прячется и показывается вместе с содержимым поля, а
  // вызывается autoGrow после каждой правки — другого места для сверки нет.
  syncHistoryNav();
  const text = $('text');
  // Скрытое поле измерить нельзя: scrollHeight у него 0, и высота 2px оставляет
  // у правого края полосу прокрутки, пока в поле не начнут печатать. Пусть тогда
  // действует min-height, а настоящий размер посчитаем, когда поле покажут.
  if ($('composer').hidden) {
    text.style.height = '';
    return;
  }
  text.style.height = 'auto';
  text.style.height = `${Math.min(text.scrollHeight + 2, window.innerHeight * 0.4)}px`;
}
$('text').addEventListener('input', () => {
  // Правка текста завершает просмотр истории: восстановленный запрос становится
  // черновиком, и следующая стрелка вверх начинает с последнего запроса.
  resetHistoryNav();
  autoGrow();
  // Недописанное уходит агенту с небольшой задержкой: черновик общий для всех
  // устройств, поэтому его видно и на телефоне.
  if (selected) queueDraft(selected.agent, selected.session, $('text').value);
});
// Ушли из поля — черновик сохраняем сразу, не дожидаясь паузы: иначе
// последние буквы могли бы не дойти до агента.
$('text').addEventListener('blur', () => {
  if (!selected) return;
  saveDraft();
  flushDraft();
});
// На компьютере Enter отправляет, Shift+Enter переносит строку (как в Claude Code и opencode).
// На телефоне Enter переносит строку, а отправляет кнопка рядом с полем.
const touchInput = matchMedia('(pointer: coarse)').matches;
if (!touchInput) $('text').placeholder += '. Enter — отправить, Shift+Enter — новая строка, / — команды';

// Курсор в поле ввода: сессию выбирают, чтобы сразу писать, и искать поле мышью
// после этого незачем. На телефоне курсор не ставим — клавиатура открылась бы
// поверх ленты, которую только что открыли читать.
function focusComposer() {
  if (touchInput) return;
  const area = $('text');
  // Панель подагента поле прячет, а у сессии без связи писать некуда.
  if ($('composer').hidden || area.disabled) return;
  // preventScroll: список бывает прокручен так, что браузер подтянул бы к полю
  // всю страницу и сбил место, с которого человек читает ленту.
  area.focus({ preventScroll: true });
}

$('text').addEventListener('keydown', (e) => {
  // Список команд обрабатывает стрелки, Enter и Escape раньше нас: если он уже
  // занялся клавишей, полю остаётся только всё остальное.
  if (e.defaultPrevented) return;
  // isComposing: Enter при выборе слова в IME не должен ни отправлять сообщение,
  // ни листать историю.
  if (e.isComposing) return;
  if (e.key === 'Enter') {
    if (e.shiftKey || touchInput) return;
    // Enter без выбранного стрелками пункта остаётся отправкой: список просто
    // закрывается, а набранный текст уходит как есть.
    if (slash.isOpen()) slash.close();
    e.preventDefault();
    $('composer').requestSubmit();
    return;
  }
  // Вверх/вниз — предыдущие запросы. Shift+стрелки оставляем выделению текста,
  // Ctrl/Alt/Meta — системным и браузерным сочетаниям.
  if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
  if (e.shiftKey || e.altKey || e.ctrlKey || e.metaKey) return;
  if (navigateHistory(e.key === 'ArrowUp' ? 1 : -1)) e.preventDefault();
});

$('interrupt').addEventListener('click', () => {
  if (!selected) return;
  interruptId = String(++cmdSeq);
  send({ t: 'interrupt', id: interruptId, agent: selected.agent, session: selected.session });
  setHint('Прерываю…');
});

function onInterruptResult(msg) {
  interruptId = null;
  if (!msg.ok) {
    setHint(`Не удалось прервать: ${msg.error || 'неизвестная ошибка'}`, true);
    return;
  }
  setHint('Ход остановлен. Если запрос был отложен, opencode продолжит его выполнять.');
}
