'use strict';

// Лента открытой сессии: шапка, строка хода, лимиты и один элемент ленты —
// сообщение, вызов инструмента, дифф, уведомление.

// ------------------------------------------------------------ шапка и лента

// Строка хода: сколько идёт запрос и сколько токенов записал транскрипт.
// Только записанное агентом: до первого ответа токенов нет, и строка их не показывает.
function fmtTokens(n) {
  if (n < 1000) return String(n);
  return `${(n / 1000).toFixed(n < 10000 ? 2 : 1).replace(/\.?0+$/, '')}k`;
}

// Токены сессии за всё время — числом покрупнее строки хода: сумма за длинную
// переписку уходит в миллионы, и «5931.9k» читалось бы хуже, чем «5.9M».
function fmtTotal(n) {
  if (n < 1000) return String(n);
  const [size, suffix] = n < 1e6 ? [1e3, 'k'] : n < 1e9 ? [1e6, 'M'] : [1e9, 'G'];
  return `${(n / size).toFixed(1).replace(/\.0$/, '')}${suffix}`;
}

// «21 токен», «943 токена», «5.2M токенов»: у сокращённого числа падеж не виден.
function tokensText(n) {
  if (uiLocale === 'en') return n === 1 ? "1 token" : fmtTotal(n) + " tokens";
  if (n >= 1000) return uiFormat`${fmtTotal(n)} токенов`;
  const mod10 = n % 10;
  const mod100 = n % 100;
  if (mod10 === 1 && mod100 !== 11) return uiFormat`${n} токен`;
  if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) return uiFormat`${n} токена`;
  return uiFormat`${n} токенов`;
}

// Длительность короче суток — часами, дальше днями: «500ч» не говорит ничего,
// а «20д 21м» — это тот же срок, записанный так, как его читают.
function fmtElapsed(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return uiFormat`${s}с`;
  const m = Math.floor(s / 60);
  if (m < 60) return uiFormat`${m}м ${String(s % 60).padStart(2, '0')}с`;
  const h = Math.floor(m / 60);
  if (h < 24) return uiFormat`${h}ч ${String(m % 60).padStart(2, '0')}м`;
  return uiFormat`${Math.floor(h / 24)}д ${String(h % 24).padStart(2, '0')}ч`;
}

// Дата и время сообщения для отметки справа от ленты. Секунды в ней лишние:
// в поле у края подпись шире и заметнее, чем стоит быть подсказке.
const whenText = (ts) =>
  new Date(ts).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' });

// Строка хода: время с запроса и токены, записанные в транскрипт. Токены
// подагента показывает его панель: у открытой ленты своя шапка. Справа в этой
// же полосе живёт новость сессии (`#hint`): она видна у самого края и не
// сдвигает ни ленту, ни поле ввода.
function renderTurn() {
  const box = $('turn');
  const main = $('turn-main');
  box.classList.remove('done', 'stalled');
  const cur = current();
  const busy = Boolean(cur && cur.agent.online && BUSY_STATUSES.has(cur.session.status));
  const turn = busy ? cur.session.turn : null;
  // Новость — причина показать полосу даже тогда, когда сессия молчит.
  const hasHint = Boolean($('hint').textContent);
  // Цифры хода бывают неизвестны: запрос к opencode не удался или ответил не то.
  // Прятать из-за этого всю строку нельзя — занятая сессия становится
  // неотличимой от простаивающей. Показываем хотя бы возраст последней
  // активности, как у зависшей.
  if (!turn) {
    if (!busy) {
      main.replaceChildren();
      main.removeAttribute('title');
      box.hidden = !hasHint;
      return;
    }
    const stalled = cur.session.status === 'stalled';
    if (stalled) box.classList.add('stalled');
    const age = cur.session.updated_at ? fmtElapsed(Date.now() - cur.session.updated_at) : '';
    const label = age ? `${stalled ? uiText('висит') : uiText('тихо')} ${age}` : stalled ? uiText('висит') : uiText('работает');
    main.title = stalled
      ? uiText('Сессия приняла запрос, но ничего не выполняет: время с последней активности')
      : uiText('Сессия работает: время с последней активности, токены хода не получены');
    main.replaceChildren(el('span', 'turn-mark', '✻'), el('span', '', label));
    box.hidden = false;
    return;
  }
  const parts = [];
  // Зависшая сессия ход не ведёт, поэтому время с запроса у неё ничего не
  // значит: у брошенной сессии это дни простоя, записанные как работа. Слева
  // стоит возраст простоя — столько сессия молчит, по той же отметке последней
  // активности, что и в списке сессий.
  if (cur.session.status === 'stalled') {
    const since = cur.session.updated_at || turn.started_at;
    box.classList.add('stalled');
    if (since) parts.push(el('span', '', uiFormat`висит ${fmtElapsed(Date.now() - since)}`));
    main.title =
      uiText('Сессия приняла запрос, но ничего не выполняет: время с последней активности и токены хода, ') +
      uiText('↑ контекст последнего ответа, ↓ выход за ход');
  } else {
    parts.push(el('span', '', fmtElapsed(Date.now() - turn.started_at)));
    main.title = uiText('Время с запроса и токены, записанные в транскрипт: ↑ контекст последнего ответа, ↓ выход за ход');
  }
  if (turn.input) parts.push(el('span', '', `↑ ${fmtTokens(turn.input)}`));
  if (turn.output) parts.push(el('span', '', `↓ ${fmtTokens(turn.output)}`));
  if (!parts.length) {
    main.replaceChildren();
    main.removeAttribute('title');
    box.hidden = !hasHint;
    return;
  }
  main.replaceChildren(el('span', 'turn-mark', '✻'), ...parts);
  box.hidden = false;
}
setInterval(() => {
  renderTurn();
  refreshCallTimers();
  refreshSubViews();
}, 1000);

// Короткое имя модели для кнопки в шапке: провайдер в ней лишний, он и так
// виден в списке и в панели. Неизвестный формат показываем как есть.
function shortModel(model) {
  const full = String(model || '');
  const slash = full.indexOf('/');
  return slash >= 0 ? full.slice(slash + 1) : full;
}

function renderHeader() {
  renderTurn();
  refreshCallTimers();
  syncFilesButton();
  syncGitButton();
  syncTerminalButton();
  syncTerminalCwd();
  // Сессию могли убрать из списка, пока правили её имя: поле больше не к чему.
  if (renaming && renaming.place === 'header' && !current()) dropRename();
  const cur = current();
  const editing = renaming && renaming.place === 'header';
  const titleEl = $('title');
  const badge = $('status');
  if (!cur) {
    titleEl.textContent = selected ? selected.session : uiText('Выберите сессию');
    titleEl.classList.remove('editable');
    titleEl.removeAttribute('title');
    titleEl.tabIndex = -1;
    $('subtitle').textContent = '';
    $('subtitle').removeAttribute('title');
    $('sync').hidden = true;
    $('sync').replaceChildren();
    gitSyncSig = '';
    $('sm-total').hidden = true;
    $('session-id').hidden = true;
    $('copy-id').hidden = true;
    badge.hidden = true;
    $('sm-source-row').hidden = true;
    $('sm-handoff-row').hidden = true;
    $('interrupt').hidden = true;
    $('composer').hidden = true;
    $('top-sep-1').hidden = true;
    $('top-sep-2').hidden = true;
    $('model-btn').hidden = true;
    $('favorites').hidden = true;
    setFavoritesMenu(false);
    setSessionMenu(false);
    return;
  }
  const { agent, session } = cur;
  // Пока правится имя, заголовок занят полем: текст вернётся после сохранения.
  if (!editing) {
    titleEl.textContent = session.title || session.key;
    titleEl.classList.add('editable');
    titleEl.title = uiText('Переименовать сессию');
    titleEl.tabIndex = 0;
  }
  $('subtitle').textContent = `${agent.name} · ${session.tool} · ${placeFull(session)}`;
  // Подсказка шапки дополняется расхождением с remote: по ней видно, с чем
  // сравнивают стрелки и когда смотрели.
  $('subtitle').title = [placeHint(session), gitSyncHint(session.repo)]
    .filter(Boolean)
    .join('\n');
  renderGitSync();
  renderTotal(session);
  $('session-id').hidden = false;
  $('session-id').textContent = sessionId(session.key);
  $('copy-id').hidden = false;
  $('favorites').hidden = false;
  badge.hidden = false;
  // Лимит исчерпан — сессия не спрашивает, а ждёт сброса: плашка тёмно-серая,
  // как у почти неактивной, и говорит почему.
  const limit = agent.online && limitOut(agent, session);
  badge.className = `badge ${agent.online ? (limit ? 'limit' : statusLook(session.status)) : ''}`;
  badge.textContent = !agent.online
    ? uiText('агент не в сети')
    : limit
      ? LIMIT_STATUS
      : STATUS[session.status] || session.status;
  badge.title = limit ? limitHint(agent, session) : '';
  const busy = agent.online && ['busy', 'stalled'].includes(session.status);
  $('interrupt').hidden = !busy || session.tool === 'dsh';
  $('top-sep-1').hidden = false;
  renderSource(agent, session);
  renderHandoff(agent, session);
  // Панель сессии открывается нажатием на модель; при смене сессии прячем.
  if (menuKey !== session.key) setSessionMenu(false);
  menuKey = session.key;
  // Модель в шапке — кнопка панели сессии, поэтому видна у любого инструмента.
  // У Claude Code менять модель нельзя, поэтому строка «Модель» в панели гаснет.
  const canModel = agent.online && (session.tool === 'opencode' || session.tool === 'codex' || session.tool === 'dsh');
  const modelName = session.model || '';
  const slash = modelName.indexOf('/');
  const provider = slash > 0 ? modelName.slice(0, slash) : toolName(session.tool);
  $('model-btn').hidden = false;
  $('top-sep-2').hidden = false;
  $('model-btn-name').textContent = shortModel(modelName) || uiText('модель');
  $('model-btn').title = uiFormat`Модель: ${modelName || uiText('неизвестна')}. Нажмите, чтобы открыть панель сессии`;
  $('sm-model').textContent = shortModel(modelName) || uiText('неизвестна');
  $('sm-model-provider').textContent = provider;
  $('sm-model-btn').disabled = !canModel;
  $('sm-model-btn').title = canModel
    ? uiText('Сменить модель сессии')
    : uiText('Смена модели есть только у сессий opencode, Codex и DSH');
  renderLimits(agent, session);
  $('sm-id-text').textContent = sessionId(session.key);
  const canSend = agent.online && session.delivery !== 'none';
  // Поле ввода всегда пишет в саму сессию, какой бы ни была открытая панель:
  // и вкладка файла, и панель подагента смотрят на её работу со стороны и
  // прятаться за них не должны. Прячется поле только без открытой сессии.
  $('composer').hidden = false;
  $('text').disabled = !canSend;
  // Кнопка у поля одна на отправку и на микрофон: гаснет она тоже сама, но
  // причину «сессия не принимает» помнит она же (см. `setSendLocked`).
  setSendLocked(!canSend);
  // Скрепка сохраняет файл на машине агента, поэтому без отправки она не нужна.
  $('attach').disabled = !canSend;
  // Стрелка истории подчиняется тем же правилам, что поле: без отправки не нужна.
  syncHistoryNav();
  if (!$('hint').dataset.sticky) {
    $('hint').classList.remove('error');
    $('hint').textContent = !agent.online
      ? ''
      : session.status === 'stalled'
        ? STALLED_HINT
        : DELIVERY[session.delivery] || '';
    // Текст подсказки сменился — полоса хода решает, показывать ли себя.
    renderTurn();
  }
}

// Исходная сессия: копия или продолжение в другом инструменте помнит её в
// `parent`, а агент хранит это родство в своей памяти — оно общее для всех
// устройств. Если исходной уже нет в списке, ссылку не показываем.
function sessionSource(agent, session) {
  const key = session.parent || '';
  return key ? agent.sessions.find((s) => s.key === key) || null : null;
}

function renderSource(agent, session) {
  const source = sessionSource(agent, session);
  $('sm-source-row').hidden = !source;
  if (!source) return;
  $('sm-source-text').textContent = `${toolName(source.tool)} · ${source.title || source.key}`;
  $('sm-source').title = uiFormat`Открыть исходную сессию: ${source.title || source.key}`;
}

// ------------------------------------------------------------ черта копии

// Агент помнит, когда сессию скопировали при «Обсудить» (`fork_at`): всё, что
// записано в ленте раньше, — скопированная история, новее — уже свой разговор.
// Между ними панель ставит черту, а скопированную часть подкрашивает фоном.
let forkEdgeOn = false; // в ленте есть черта копии
let forkNavStopId = ''; // последнее скопированное сообщение списка сообщений

function forkTime() {
  const cur = current();
  const at = Number(cur && cur.session.fork_at) || 0;
  return at > 0 ? at : 0;
}

// Последний скопированный элемент и первый новый. Лента идёт по времени:
// элемент без отметки времени остаётся на стороне истории.
function forkEdge() {
  const at = forkTime();
  if (!at) return null;
  let stop = null;
  let navStop = null;
  let firstNew = null;
  for (const node of $('feed').querySelectorAll(':scope > .item')) {
    const ts = Number(node.dataset.ts) || 0;
    if (ts > at) {
      firstNew = node;
      break;
    }
    stop = node;
    if (node.matches('.item.text.user, .item.text.assistant')) navStop = node;
  }
  // Нового в загруженной части ещё нет: делить нечего.
  if (!firstNew) return null;
  return { stop, navStop };
}

function forkLabel(source) {
  const title = source ? source.title || source.key : '';
  return title ? uiFormat`Ветка из «${title}»` : uiText('Ветка из исходной сессии');
}

// Черта стоит между скопированными сообщениями и новыми, а фон тянется от
// верхней кромки ленты до неё. Лента дописывается и догружается, поэтому
// положение пересчитывается после каждой её перестройки.
function syncForkLine() {
  const feed = $('feed');
  const edge = forkEdge();
  let line = feed.querySelector(':scope > .fork-line');
  let zone = feed.querySelector(':scope > .fork-zone');
  forkEdgeOn = !!edge;
  forkNavStopId = edge && edge.navStop ? edge.navStop.dataset.id || '' : '';
  if (!edge) {
    if (line) line.remove();
    if (zone) zone.remove();
    return;
  }
  if (!line) {
    line = el('div', 'fork-line');
    line.append(el('span', 'fork-line-label'));
  }
  const cur = current();
  const text = forkLabel(cur && sessionSource(cur.agent, cur.session));
  const label = line.querySelector('.fork-line-label');
  if (label.textContent !== text) label.textContent = text;
  const hint =
    uiText('Выше — переписка, скопированная при обсуждении выделенного; ниже — новый разговор');
  if (line.title !== hint) line.title = hint;
  // Кнопка догрузки — всегда первая строка ленты: черта встаёт после неё, но
  // выше сообщений, пока граница ещё не загружена.
  const anchor = edge.stop || (olderBtn.parentNode === feed ? olderBtn : null);
  const next = anchor
    ? anchor.nextElementSibling
    : zone && zone.parentNode === feed
      ? zone.nextElementSibling
      : feed.firstElementChild;
  if (next !== line) {
    if (anchor) anchor.after(line);
    else if (zone && zone.parentNode === feed) zone.after(line);
    else feed.prepend(line);
  }
  // Фон — от верхней кромки ленты до черты: скопированная часть отличается и
  // тогда, когда до самой черты ещё не дошли прокруткой.
  const top = Math.round(
    line.getBoundingClientRect().top - feed.getBoundingClientRect().top + feed.scrollTop,
  );
  if (top > 8) {
    if (!zone) {
      zone = el('div', 'fork-zone');
      feed.prepend(zone);
    }
    const h = `${top}px`;
    if (zone.style.height !== h) zone.style.height = h;
  } else if (zone) {
    zone.remove();
  }
}

window.addEventListener('resize', syncForkLine);

// Продолжение сессии в другом инструменте: три провайдера списком, у каждого —
// модель. Живёт в панели под стрелкой, рядом со счётчиком токенов: в шапке
// кнопка перехода занимала место у модели и прерывания. Текущий инструмент
// отмечен и не нажимается; нажатие на другого открывает выбор модели, а выбор
// сразу запускает переход — отдельной кнопки «Продолжить» нет.
function handoffModelName(agent, session, tool) {
  if (tool === session.tool) return shortModel(session.model) || uiText('модель неизвестна');
  const prefs = launchPrefs.get(agent.name);
  const saved = prefs && prefs[tool];
  if (saved) return shortModel(saved);
  const recents = launchModelRecents.get(modelCacheKey(agent.name, tool));
  return recents && recents.length ? shortModel(recents[0]) : uiText('выбрать модель');
}

function renderHandoff(agent, session) {
  const row = $('sm-handoff-row');
  const tools = agent.online ? agentTools(agent) : [];
  row.hidden = !agent.online || !tools.length;
  const list = $('sm-providers');
  list.replaceChildren();
  if (!agent.online) return;
  for (const tool of tools) {
    const current = tool === session.tool;
    const btn = el('button', 'sm-provider');
    btn.type = 'button';
    if (current) btn.classList.add('current');
    btn.disabled = current || handoffId !== null;
    btn.title = current
      ? uiFormat`Сессия уже открыта в ${toolName(tool)}: модель — ${session.model || uiText('неизвестна')}`
      : uiFormat`Продолжить в ${toolName(tool)}: выберите модель — в этом каталоге откроется ` +
        uiText('новая сессия и получит выжимку из переписки этой сессии');
    const model = el(
      'span',
      current ? 'sm-provider-model sm-provider-here' : 'sm-provider-model',
      current ? uiText('здесь сейчас') : handoffModelName(agent, session, tool),
    );
    btn.append(
      el('span', 'sm-provider-name', toolName(tool)),
      model,
      current ? icon(['M3.5 8 6.5 11 12.5 4.5']) : icon(['M6 3.5 10.5 8 6 12.5']),
    );
    if (!current) btn.addEventListener('click', () => openHandoffModel(tool));
    list.append(btn);
  }
}

// Токены сессии за всё время: строкой под её идентификатором в панели под
// стрелкой. Кроме суммы стоят вход и выход: панель бывает открыта и на телефоне,
// где подсказки нет. Сессия без ответов — строки нет.
function renderTotal(session) {
  const total = session.total;
  const known =
    total && Number.isFinite(total.input) && Number.isFinite(total.output) && total.input + total.output > 0;
  const line = $('sm-total');
  line.hidden = !known;
  if (!known) return;
  const token = (value, label) => {
    const part = el('span', 'sm-token');
    part.append(el('b', '', value), ` ${label}`);
    return part;
  };
  line.replaceChildren(
    token(`↑ ${fmtTotal(total.input)}`, uiText('вход')),
    ' ',
    token(`↓ ${fmtTotal(total.output)}`, uiText('выход')),
    ' ',
    token(tokensText(total.input + total.output), uiText('всего')),
  );
  line.title = uiText('Токены сессии за всё время, без подагентов: ↑ на входе вместе с кешем, ↓ на выходе');
}

// Время сброса лимита: сегодня — только часы, иначе ещё и дата.
function resetText(ms) {
  if (!ms) return '';
  const d = new Date(ms);
  const now = new Date();
  const hm = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  if (d.toDateString() === now.toDateString()) return hm;
  return `${String(d.getDate()).padStart(2, '0')}.${String(d.getMonth() + 1).padStart(2, '0')} ${hm}`;
}

// Остаток лимитов подписки на машине агента. Показываем только тот инструмент,
// в котором идёт эта сессия: лимит второго в ленте не нужен.
// Проценты — сколько ещё доступно, а не сколько израсходовано.
// Лимиты старше этого считаются не свежими: агент опрашивает раз в 3 минуты.
const LIMITS_STALE_MS = 10 * 60 * 1000;

function renderLimits(agent, session) {
  const box = $('sm-limits');
  const titleEl = $('sm-limits-title');
  const resetEl = $('sm-limits-reset');
  box.replaceChildren();
  titleEl.textContent = uiText('Остаток лимита');
  resetEl.textContent = '';
  // Лимит OpenCode Go относится только к моделям этой подписки: сессия opencode
  // на zai, openai и т.п. его не тратит, поэтому строку скрываем целиком.
  const relevant = limitApplies(session);
  $('sm-limits-row').hidden = !relevant;
  if (!relevant) return;
  const limits = sessionLimits(agent, session);
  if (!limits.length) {
    box.append(el('span', 'sm-limits-empty', agent && agent.online ? uiText('нет данных') : uiText('агент не в сети')));
    return;
  }
  const first = limits[0];
  titleEl.textContent = limits.length === 1
    ? uiFormat`Лимит ${first.title || toolName(first.tool) || first.tool}`
    : uiText('Остаток лимита');
  // Ближайший сброс показываем один раз в заголовке секции: на телефоне
  // подсказка по наведению недоступна.
  let nearest = 0;
  for (const limit of limits) {
    for (const m of limit.meters || []) {
      if (m.resets_at && (!nearest || m.resets_at < nearest)) nearest = m.resets_at;
    }
  }
  const notes = [];
  if (nearest) notes.push(uiFormat`сброс ${resetText(nearest)}`);
  // Агент держит последний удачный ответ, если источник перестал отвечать
  // (Anthropic отвечает 429 на частые запросы): тогда пишем, когда лимиты
  // проверялись, чтобы старые проценты не выглядели свежими.
  const stale = limits.find((limit) => limit.updated_at && Date.now() - limit.updated_at > LIMITS_STALE_MS);
  if (stale) notes.push(uiFormat`данные на ${resetText(stale.updated_at)}`);
  resetEl.textContent = notes.join(' · ');
  for (const limit of limits) {
    const row = el('div', 'sm-limit');
    const meters = limit.meters || [];
    if (meters.some((m) => m.left === 0)) row.classList.add('out');
    const details = [];
    for (const m of meters) {
      const reset = resetText(m.resets_at);
      details.push(uiFormat`${m.label}: осталось ${m.left}%${reset ? uiFormat`, сброс ${reset}` : ''}`);
      const line = el('div', 'sm-limit-row');
      const pct = Math.max(0, Math.min(100, Number(m.left) || 0));
      const bar = el('span', 'sm-limit-bar');
      const fill = el('i');
      fill.style.width = `${pct}%`;
      bar.append(fill);
      line.append(
        el('span', 'sm-limit-label', m.label),
        bar,
        el('span', 'sm-limit-value', `${m.left}%`),
      );
      row.append(line);
    }
    row.title = `${limit.title || limit.tool}: ${details.join(' · ')}${stale && stale === limit ? uiFormat` (проверено ${resetText(limit.updated_at)})` : ''}`;
    box.append(row);
  }
}

// Подсказка к плашке «ждёт сброса лимита»: какое окно кончилось и когда сброс.
function limitHint(agent, session) {
  const parts = [];
  for (const limit of sessionLimits(agent, session)) {
    for (const m of limit.meters || []) {
      if (m.left !== 0) continue;
      const reset = resetText(m.resets_at);
      parts.push(`${limit.title || limit.tool}: ${m.label} — 0%${reset ? uiFormat`, сброс ${reset}` : ''}`);
    }
  }
  return parts.join(' · ');
}

// `isError` — подсказка красным. `opts.list: false` — не повторять её внизу
// списка сессий: так приходят новости одного чата (доставка сообщения), а на
// телефоне копия из списка читалась бы как сообщение о самом списке.
// `opts.action` — нажатие прямо в подсказке («Приложить файлом») вместо совета
// сделать это руками: совет читают, а кнопку нажимают.
function setHint(text, isError, opts) {
  const hint = $('hint');
  hint.textContent = text;
  hint.classList.toggle('error', Boolean(isError));
  if (opts && opts.action) {
    const action = el('button', 'hint-action', opts.action.label);
    action.type = 'button';
    action.addEventListener('click', opts.action.onClick);
    hint.append(' ', action);
  }
  // На телефоне лента (а с ней и #hint) скрыта, пока не выбрана сессия, поэтому
  // сообщение о запуске новой сессии дублируем в список — иначе на экране списка
  // не видно ни «Запускаем…», ни ошибки.
  const listHint = $('hint-list');
  listHint.textContent = opts && opts.list === false ? '' : text;
  listHint.className = isError ? 'hint hint-list error' : 'hint hint-list';
  if (text) {
    hint.dataset.sticky = '1';
    clearTimeout(setHint.timer);
    setHint.timer = setTimeout(() => {
      delete hint.dataset.sticky;
      renderHeader();
    }, isError ? 15000 : 4000);
  } else {
    delete hint.dataset.sticky;
  }
  // Полоса хода показывает новость справа и прячется, когда сказать нечего.
  renderTurn();
}

// Кнопка в шапке (компьютер) и строка в панели под стрелкой (телефон) копируют одно и то же.
async function copySessionId(btn) {
  const cur = current();
  if (!cur) return;
  const ok = await copyToClipboard(sessionId(cur.session.key));
  btn.classList.toggle('copied', ok);
  clearTimeout(copyIdTimer);
  if (ok) copyIdTimer = setTimeout(() => btn.classList.remove('copied'), 1500);
  setHint(ok ? uiText('Идентификатор скопирован.') : uiText('Не удалось скопировать идентификатор.'), !ok);
}
$('copy-id').addEventListener('click', () => copySessionId($('copy-id')));
$('sm-id').addEventListener('click', () => copySessionId($('sm-id')));

async function copyToClipboard(text) {
  try {
    if (navigator.clipboard) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {}
  // Запасной путь: Clipboard API нет на странице без HTTPS (панель в локальной сети).
  const area = document.createElement('textarea');
  area.value = text;
  area.setAttribute('readonly', '');
  area.style.position = 'fixed';
  area.style.opacity = '0';
  document.body.append(area);
  area.select();
  let ok = false;
  try {
    ok = document.execCommand('copy');
  } catch {}
  area.remove();
  return ok;
}

// Кнопка «скопировать текст» в строке под сообщением (рядом со временем).
// Иконка та же, что у идентификатора сессии; копируется исходный текст сообщения.
// После удачного копирования значок на пару секунд сменяется галочкой — как в
// Claude Code; никакого текста внизу панели не появляется.
const copyTextTimers = new WeakMap();
function copyTextButton(text) {
  const btn = el('button', 'copy-text');
  btn.type = 'button';
  btn.title = uiText('Скопировать текст сообщения');
  btn.setAttribute('aria-label', uiText('Скопировать текст сообщения'));
  const copyIcon = icon([
    'M7 5.5h5A1.5 1.5 0 0 1 13.5 7v5a1.5 1.5 0 0 1-1.5 1.5H7A1.5 1.5 0 0 1 5.5 12V7A1.5 1.5 0 0 1 7 5.5Z',
    'M10.5 3.5V3A1.5 1.5 0 0 0 9 1.5H4A1.5 1.5 0 0 0 2.5 3v5A1.5 1.5 0 0 0 4 9.5h.5',
  ]);
  const checkIcon = icon(['M3.5 8.5 6.5 11.5 12.5 5']);
  btn.append(copyIcon);
  btn.addEventListener('click', async () => {
    const ok = await copyToClipboard(text);
    if (!ok) return;
    btn.replaceChildren(checkIcon);
    btn.classList.add('copied');
    clearTimeout(copyTextTimers.get(btn));
    copyTextTimers.set(btn, setTimeout(() => {
      btn.replaceChildren(copyIcon);
      btn.classList.remove('copied');
    }, 2000));
  });
  return btn;
}
function firstLine(text) {
  const line = text.split('\n', 1)[0];
  return line.length > 140 ? `${line.slice(0, 140)}…` : line;
}

// Строка свёрнутого результата. Развёрнутый агентом JSON начинается с `{`
// или `[`, и первая строка — только скобка; вместо неё в подписи вид и объём.
function resultLabel(text) {
  const t = String(text || '');
  if (/^[\[{][^\n]*\n\s+/.test(t.trim())) {
    const lines = t.trim().split('\n').length;
    return uiFormat`Результат: JSON · ${lines} стр.`;
  }
  return uiFormat`Результат: ${firstLine(t)}`;
}

// Строки диффа: заголовки файлов и хунков — отдельными классами, изменения —
// зелёным и красным. Классы задаются по первому символу строки.
function diffLineClass(line) {
  if (line.startsWith('+++') || line.startsWith('---') || line.startsWith('Index:') || line.startsWith('===')) {
    return 'meta';
  }
  if (line.startsWith('@@')) return 'hunk';
  if (line.startsWith('+')) return 'add';
  if (line.startsWith('-')) return 'del';
  return '';
}

function diffInfo(text) {
  let file = '';
  let add = 0;
  let del = 0;
  for (const line of text.split('\n')) {
    if (!file && line.startsWith('+++ ')) file = line.slice(4).replace(/^b\//, '').trim();
    else if (line.startsWith('+') && !line.startsWith('+++')) add++;
    else if (line.startsWith('-') && !line.startsWith('---')) del++;
  }
  return { file: file || uiText('файл'), add, del };
}

// Правка файла: раскрыта сразу, чтобы изменения были видны без клика.
function diffDetails(text) {
  const details = el('details', 'diff');
  details.open = true;
  const info = diffInfo(text);
  const summary = el('summary');
  summary.append(
    el('span', 'diff-name', uiFormat`Изменения: ${info.file}`),
    el('span', 'diff-stat', `+${info.add} −${info.del}`),
  );
  if (info.file !== uiText('файл')) summary.title = info.file;
  const body = el('div', 'diff-body');
  const lines = text.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  // Содержимое строк подсвечивается по языку файла; знак +/−/пробел — как был.
  const code = Highlight.diffLines(lines, info.file);
  lines.forEach((line, k) => {
    const cls = diffLineClass(line);
    const row = el('div', cls ? `diff-line ${cls}` : 'diff-line');
    if (code[k]) row.append(line.slice(0, 1), code[k]);
    else row.textContent = line;
    body.append(row);
  });
  details.append(summary, body);
  return details;
}

// Пути к картинкам в ленте раскрываются через сервер: файл лежит на машине агента.
function mdOptions() {
  const cur = selected;
  if (!cur) return {};
  const agent = agents.find((a) => a.name === cur.agent);
  const session = agent && agent.sessions.find((s) => s.key === cur.session);
  return {
    localImage: (path) =>
      `/api/image?${new URLSearchParams({ agent: cur.agent, session: cur.session, path })}`,
    // На Windows путь с ведущим `/` (`/icon.svg`) — это путь сайта, а не файла.
    windows: !!agent && agent.os === 'windows',
    // Хеш коммита в ответе — ссылка на строку нижней панели Git. В каталоге без
    // репозитория коммитов нет, и хеш остаётся текстом.
    gitHash: session && session.repo ? gitHashLink : null,
  };
}

// Подсветка строится при первом раскрытии: результаты свёрнуты, и в длинной
// ленте большинство из них так и не откроют. До этого в узле — тот же текст,
// так что поиск по странице его находит.
function highlightOnOpen(details, body, build) {
  // Узел могли обновить на месте: обработчик с прежним текстом больше не нужен,
  // иначе он подсветит старое и отменит новое.
  if (details.hlToggle) details.removeEventListener('toggle', details.hlToggle);
  let done = false;
  const run = () => {
    if (done || !details.open) return;
    done = true;
    let view = null;
    try {
      view = build();
    } catch (e) {
      console.error(uiText('подсветка:'), e);
    }
    if (view) {
      // Собранное подсветкой тоже отдаём разбору хешей: ссылка на коммит
      // остаётся и в раскрытом выводе, а не только в свёрнутом тексте.
      renderMarkdown.gitHashes(view, mdOptions());
      body.replaceChildren(view);
      body.classList.add('hl');
    }
  };
  details.addEventListener('toggle', run);
  details.hlToggle = run;
  run();
}

// Вызов инструмента для результата. У opencode id результата — id вызова
// с `:r`. У Claude Code вызов и результат — разные строки транскрипта без
// общего id в ленте, но результаты идут в порядке вызовов.
function callFor(item, isNew) {
  if (resultCalls.has(item.id)) return resultCalls.get(item.id);
  let call = null;
  if (item.id.endsWith(':r') && toolCalls.has(item.id.slice(0, -2))) {
    call = toolCalls.get(item.id.slice(0, -2));
    pendingCalls = pendingCalls.filter((c) => c !== call);
  } else if (isNew) {
    call = pendingCalls.shift() || null;
  }
  resultCalls.set(item.id, call);
  return call;
}

function trackCall(item, isNew) {
  if (item.kind === 'tool_use') {
    toolCalls.set(item.id, item);
    if (isNew) pendingCalls.push(item);
  } else if (item.kind === 'text' && item.role === 'assistant' && isNew) {
    // Ответ модели текстом — результаты вызовов уже пришли: незакрытые
    // вызовы не должны забрать чужой результат. Своё сообщение из очереди
    // может прийти посреди работы инструмента, поэтому оно очередь не трогает.
    pendingCalls = [];
  }
}

// Время команды: начало — отметка строки вызова, конец — отметка её результата.
// Отметки приходят готовыми от агента: у Claude Code это время строки
// транскрипта, у opencode — время части вызова.
function trackCallTime(item) {
  if (item.kind !== 'tool_use' || !item.ts) return;
  let t = callTimes.get(item.id);
  if (!t) callTimes.set(item.id, (t = {}));
  if (!t.start) t.start = item.ts;
}

function endCallTime(id, ts) {
  if (!ts) return;
  let t = callTimes.get(id);
  if (!t) callTimes.set(id, (t = {}));
  if (!t.end) t.end = ts;
}

// Сколько шла команда, мс; null — конец неизвестен.
function callDuration(id) {
  const t = callTimes.get(id);
  if (!t || !t.start || !t.end || t.end <= t.start) return null;
  return t.end - t.start;
}

// Сессия сейчас работает. Вызов без результата считается идущим только тогда:
// незакрытый вызов в простое — прерванный или ещё не разрешённый, и таймер
// показывал бы не работу команды, а ожидание. Зависшая сессия тоже ничего не
// выполняет: её команда стоит с того дня, и таймер у неё не идёт. У `shell` ход
// закончен и ждёт ввода, пусть фоновая команда и работает: если в ленте остался
// вызов без результата, он прерван, а не идёт сейчас.
function callBusy() {
  const cur = current();
  return Boolean(cur && cur.agent.online && cur.session.status === 'busy');
}

// Время на строке вызова: пока команда идёт — таймер под строкой, после конца —
// длительность справа от строки (её показывает наведение, см. style.css).
function refreshCallTime(id, node) {
  node = node || nodes.get(id);
  if (!node || !node.classList.contains('timed')) return;
  const dur = callDuration(id);
  const time = node.querySelector('.call-time');
  if (time) {
    time.textContent = dur === null ? '' : fmtElapsed(dur);
    time.hidden = dur === null;
  }
  let timer = node.querySelector('.call-timer');
  const t = callTimes.get(id);
  if (!(t && t.start && !t.end && callBusy())) {
    if (timer) timer.remove();
    return;
  }
  if (!timer) node.append((timer = el('div', 'call-timer')));
  timer.textContent = fmtElapsed(Date.now() - t.start);
}

// Раз в секунду и при каждой смене состояния сессии: таймеры идущих команд
// двигаются, а закончившиеся и прерванные сразу теряют таймер.
function refreshCallTimers() {
  for (const node of $('feed').querySelectorAll('.item.tool_use.timed')) {
    refreshCallTime(node.dataset.id, node);
  }
}

// Неуспешный статус уведомления (`failed`, `killed` и т.п.): строка плашки красная.
function noticeFailed(text) {
  const m = /<status>([\s\S]*?)<\/status>/.exec(text);
  return !!m && m[1].trim() !== '' && m[1].trim() !== 'completed';
}

// Строка уведомления Claude Code: итог из `<summary>`, иначе первая строка без тегов.
function noticeLabel(text) {
  const tag = (name) => {
    const m = new RegExp(`<${name}>([\\s\\S]*?)</${name}>`).exec(text);
    return m ? m[1].trim() : '';
  };
  // Итог Claude Code пишет сам («Background command … completed»), своё
  // название к нему не добавляем.
  const summary = tag('summary');
  const status = tag('status');
  const failed = status && status !== 'completed';
  const label = summary || uiFormat`Уведомление: ${firstLine(text.replace(/<[^>]+>/g, ' ').trim())}`;
  return `${label}${failed ? ` (${status})` : ''}`;
}

// Аргументы `AskUserQuestion` (JSON) — строка ленты и текст вопросов с вариантами.
// Не разобрались (обрезанный JSON, другой формат) — null, строка покажется как обычный вызов.
function askText(text) {
  let questions;
  try {
    questions = JSON.parse(text).questions;
  } catch {
    return null;
  }
  if (!Array.isArray(questions) || !questions.length) return null;
  const first = questions[0] || {};
  const more = questions.length > 1 ? uiFormat` (и ещё ${questions.length - 1})` : '';
  const blocks = questions.map((q) => {
    const lines = [q.header ? `${q.header}: ${q.question || ''}` : String(q.question || '')];
    if (q.multiSelect) lines.push(uiText('(можно выбрать несколько)'));
    for (const o of Array.isArray(q.options) ? q.options : []) {
      lines.push(`  • ${o.label || ''}${o.description ? ` — ${o.description}` : ''}`);
    }
    return lines.join('\n');
  });
  return { label: uiFormat`Вопрос: ${firstLine(String(first.question || first.header || ''))}${more}`, text: blocks.join('\n\n') };
}

function buildItem(item, call, opts = {}) {
  const node = el('div', `item ${item.role} ${item.kind}`);
  node.dataset.id = item.id;
  // Время нужно фрагменту в избранном: выделенный кусок берёт его у сообщения.
  if (item.ts) node.dataset.ts = String(item.ts);
  if (item.kind === 'text') {
    const body = el('div', 'body md');
    body.append(renderMarkdown(item.text, mdOptions()));
    node.append(body);
  } else if (item.kind === 'error') {
    node.append(el('div', 'body', item.text));
  } else if (item.kind === 'queued') {
    const label = el('div', 'queue-label');
    // Очередь opencode (`queue:`) уходит в ход на границе шага — когда вернётся
    // текущий инструмент — и снимается из панели; очередь Claude Code (`cq:`)
    // модель прочтёт после текущего инструмента, убрать её можно только в консоли.
    const own = item.id.startsWith('queue:');
    label.append(el('span', '', own ? uiText('В очереди — ждёт конца текущего шага') : uiText('В очереди — модель прочтёт после текущего шага')));
    if (own) {
      const cancel = el('button', 'queue-cancel');
      cancel.append(icon(['M5 5l6 6', 'M11 5l-6 6']));
      cancel.type = 'button';
      cancel.title = uiText('Убрать из очереди');
      cancel.setAttribute('aria-label', uiText('Убрать сообщение из очереди'));
      cancel.addEventListener('click', () => cancelQueued(item));
      label.append(cancel);
    }
    const body = el('div', 'body md');
    body.append(renderMarkdown(item.text, mdOptions()));
    node.append(label, body);
  } else if (item.kind === 'notice' && item.tool === 'compact') {
    // Сводка, с которой Claude Code продолжил сессию после сжатия контекста:
    // её прислал не человек, поэтому плашка, а внутри — markdown.
    const details = el('details');
    const body = el('div', 'body md');
    body.append(renderMarkdown(item.text, mdOptions()));
    details.append(el('summary', '', uiText('Контекст сжат: сводка прежней части сессии')), body);
    node.append(details);
  } else if (item.kind === 'notice') {
    // Служебный запрос Claude Code (уведомление о фоновой задаче): не своё
    // сообщение, а плашка, как у вызова инструмента; текст — XML с подсветкой.
    const details = el('details');
    const body = el('div', 'body', item.text);
    details.append(el('summary', noticeFailed(item.text) ? 'failed' : '', noticeLabel(item.text)), body);
    details.hlBuild = () => Highlight.fragment(item.text, 'xml');
    highlightOnOpen(details, body, details.hlBuild);
    node.append(details);
  } else if (item.kind === 'cwd') {
    // Сессия сменила каталог (вошла в worktree или вышла из него): с этого
    // места команды выполняются уже там.
    const line = el('div', 'cwd-switch');
    line.append(el('span', 'cwd-label', uiText('Каталог сменился →')), el('code', 'cwd-path', item.text));
    line.title = item.text;
    node.append(line);
  } else if (item.kind === 'diff') {
    node.append(diffDetails(item.text));
  } else if (item.kind === 'subagent') {
    // Вызов подагента: карточка на своём месте в ленте, из неё открывается
    // лента подагента. Не `<details>`: у карточки своя строка и переход.
    node.append(subagentCard(item));
  } else if (item.kind === 'subagent_result') {
    // Ответ подагента, который получил основной агент: под карточкой, свёрнутый.
    node.append(subagentResult(item));
  } else {
    const details = el('details');
    // Вопрос Claude с вариантами: в ленте — текстом, а не JSON аргументов.
    const ask = item.kind === 'tool_use' && item.tool === 'AskUserQuestion' ? askText(item.text) : null;
    const label =
      item.kind === 'thinking' ? uiText('Размышление')
      : ask ? ask.label
      : item.kind === 'tool_use' ? `${item.tool || uiText('инструмент')}: ${firstLine(item.text)}`
      : resultLabel(item.text);
    // Размышление — текст модели в Markdown: блоки кода в нём подсвечиваются
    // так же, как в ответе.
    let body;
    if (item.kind === 'thinking') {
      body = el('div', 'body md');
      body.append(renderMarkdown(item.text, mdOptions()));
    } else {
      body = el('div', 'body', ask ? ask.text : item.text);
      // Хеш в выводе инструмента (`git log`, `git status`) — такая же ссылка,
      // как в ответе: подсказка при наведении и панель Git по клику.
      if (!ask && (item.kind === 'tool_use' || item.kind === 'tool_result')) {
        renderMarkdown.gitHashes(body, mdOptions());
      }
    }
    // Вызов инструмента: строка — название и аргументы, а время справа от неё
    // при наведении; пока команда идёт, под строкой тикает таймер. Вопрос
    // Claude не измеряем: он ждёт ответа человека, а не работает.
    const timed = item.kind === 'tool_use' && !ask;
    const summary = el('summary', '', label);
    // Свёрнутый вывод часто начинается с хеша (`git log --oneline`): в подписи
    // он тоже ссылка с подсказкой, а не просто текст.
    if (!ask) renderMarkdown.gitHashes(summary, mdOptions());
    if (timed) {
      const time = el('span', 'call-time');
      time.hidden = true;
      summary.append(time);
    }
    details.append(summary, body);
    // Размышления раскрыты по умолчанию; вызовы инструментов и результаты свёрнуты.
    if (item.kind === 'thinking') details.open = true;
    if (item.kind === 'tool_use' && !ask) {
      details.hlBuild = () => Highlight.toolInput(item.text, item.tool);
    } else if (item.kind === 'tool_result') {
      details.hlBuild = () => Highlight.toolResult(item.text, call && call.tool, call && call.text);
    }
    if (details.hlBuild) highlightOnOpen(details, body, details.hlBuild);
    node.append(details);
    if (timed) node.classList.add('timed');
    // Картинки из аргументов и вывода инструмента — под его строкой, их видно
    // и в свёрнутом виде.
    if (item.kind === 'tool_use' || item.kind === 'tool_result') {
      const images = renderMarkdown.imageLinks(item.text, mdOptions());
      if (images) node.append(images);
    }
  }
  if (item.ts && (item.kind === 'text' || item.kind === 'error')) {
    // Строка под сообщением: время слева, избранное и копирование — справа.
    const foot = el('div', 'foot');
    foot.append(el('div', 'time', new Date(item.ts).toLocaleString()));
    const actions = el('div', 'foot-actions');
    // В избранное попадают свои сообщения и ответы агента: у ошибок и
    // служебных строк в списке был бы мусор. У ленты подагента звёзд нет — они
    // относятся к сессии.
    if (!opts.sub && item.kind === 'text' && (item.role === 'user' || item.role === 'assistant')) {
      actions.append(favoriteButton(item));
    }
    if (item.text) {
      if (item.kind === 'text') actions.append(exportButton(item));
      actions.append(copyTextButton(item.text));
    }
    if (actions.childElementCount) foot.append(actions);
    node.append(foot);
  }
  // Отметка времени: справа от блока, в поле ленты, и только пока на блок
  // наведена мышь. У вызова инструмента своё время в строке, поэтому здесь —
  // сообщения и размышления.
  if (item.ts && (item.kind === 'text' || item.kind === 'thinking')) {
    const when = el('span', 'item-when', whenText(item.ts));
    // У сообщения время уже написано в строке под ним — второй раз читать его
    // незачем. У размышления такой строки нет: отметка остаётся его временем.
    if (item.kind === 'text') when.setAttribute('aria-hidden', 'true');
    node.append(when);
  }
  return node;
}

// Классы узла без `hl`: подсветку панель дописывает сама, и устроен блок от
// этого не иначе.
const baseClass = (node) => [...node.classList].filter((c) => c !== 'hl').join(' ');

// Выделение внутри тела, которое перерисовывается на каждом куске текста.
// Узлы старого тела исчезают, и браузер схлопывает выделение на его месте;
// поэтому запоминаем границы как номера символов от начала тела, а после
// пересборки ставим их в новый текст. Смещения не сдвигаются, пока текст
// только дописывают в конец, — выделенный кусок остаётся выделенным.
function textPos(root, node, offset) {
  if (!root.contains(node)) return null;
  const range = document.createRange();
  try {
    range.setStart(root, 0);
    range.setEnd(node, offset);
  } catch (e) {
    return null;
  }
  return range.toString().length;
}

function posInText(root, pos) {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let left = pos;
  let last = null;
  while (walker.nextNode()) {
    const text = walker.currentNode;
    if (left <= text.data.length) return { node: text, offset: left };
    left -= text.data.length;
    last = text;
  }
  if (last) return { node: last, offset: last.data.length };
  return { node: root, offset: 0 };
}

function saveSelection(root) {
  const sel = window.getSelection();
  if (!sel || !sel.rangeCount || sel.isCollapsed) return null;
  if (!root.contains(sel.anchorNode) && !root.contains(sel.focusNode)) return null;
  const point = (node, offset) => {
    const pos = textPos(root, node, offset);
    return pos === null ? { node, offset } : { pos };
  };
  return {
    anchor: point(sel.anchorNode, sel.anchorOffset),
    focus: point(sel.focusNode, sel.focusOffset),
  };
}

function restoreSelection(root, saved) {
  if (!saved) return;
  const sel = window.getSelection();
  if (!sel) return;
  const resolve = (point) => (point.pos === undefined ? point : posInText(root, point.pos));
  const anchor = resolve(saved.anchor);
  const focus = resolve(saved.focus);
  try {
    sel.setBaseAndExtent(anchor.node, anchor.offset, focus.node, focus.offset);
  } catch (e) {
    // Узел снаружи тела могли убрать вместе с элементом ленты — не страшно.
  }
}

// Лента перерисовывает элемент целиком на каждом куске текста (размышление,
// вывод инструмента дописываются). Если устроен он так же, как прежде, меняем
// содержимое старого узла, а сам `<details>` с его полосой прокрутки оставляем:
// на телефоне замена узла обрывает прокрутку под пальцем, а новая полоса
// начинается с верха — читающего длинное размышление выбрасывало бы наверх.
// Возвращает false, если старый узел устроен иначе: тогда его заменяют.
function refillItem(old, node) {
  const was = old.querySelector('details');
  const now = node.querySelector('details');
  if (!was || !now || baseClass(was) !== baseClass(now)) return false;
  const wasBody = was.querySelector('.body, .diff-body');
  const nowBody = now.querySelector('.body, .diff-body');
  if (!wasBody || !nowBody || baseClass(wasBody) !== baseClass(nowBody)) return false;
  // Строка меняется вместе с текстом (у вызова — аргументы), но время вызова
  // панель дописала сама, и оно остаётся справа от новой строки.
  const wasSummary = was.querySelector('summary');
  const nowSummary = now.querySelector('summary');
  if (wasSummary && nowSummary) {
    const time = wasSummary.querySelector('.call-time');
    wasSummary.replaceChildren(...nowSummary.childNodes, ...(time ? [time] : []));
    wasSummary.className = nowSummary.className;
  }
  // Полоса могла быть уже подсвечена: текст пришёл новый, подсветку снимаем
  // и вешаем заново — `highlightOnOpen` сначала убирает прежний обработчик.
  wasBody.classList.remove('hl');
  // Выделение в перерисовываемом теле не должно сбрасываться на каждом куске:
  // запоминаем его до замены детей и возвращаем после. В подсвеченном выводе
  // номера строк сдвигают смещения, поэтому там не возвращаем.
  const selection = now.hlBuild ? null : saveSelection(wasBody);
  // Пока человек у конца блока, дописанное видно сразу; отвёл полосу вверх
  // читать — остаётся там, где читает (как лента за своим концом).
  const followBody = wasBody.scrollHeight - wasBody.scrollTop - wasBody.clientHeight < 24;
  wasBody.replaceChildren(...nowBody.childNodes);
  if (followBody) wasBody.scrollTop = wasBody.scrollHeight;
  if (now.hlBuild) highlightOnOpen(was, wasBody, now.hlBuild);
  restoreSelection(wasBody, selection);
  // Рядом с `<details>` стоит остальное: картинки вывода инструмента, таймер
  // идущей команды и отметка времени. Берём их из нового узла, иначе они
  // остались бы старыми, — но отметку оставляем прежнюю: она не меняется, а
  // новая гасла бы и зажигалась на каждом куске дописываемого текста.
  const wasWhen = old.querySelector(':scope > .item-when');
  // Шеврон хода тоже остаётся прежним: его состояние и подпись обновит
  // `applyTurnFolds` после перерисовки.
  const wasTurn = old.querySelector(':scope > .turn-head');
  for (const child of [...old.children]) {
    if (child !== was && child !== wasWhen && child !== wasTurn) child.remove();
  }
  for (const child of [...node.children]) {
    if (child === now) continue;
    // Время могло появиться у элемента позже — тогда его берут из нового узла.
    if (child.classList.contains('item-when') && wasWhen) continue;
    old.append(child);
  }
  return true;
}

// Место нового элемента. Агент называет элемент, за которым этот стоит
// (`after`): часть могла прийти в опрос позже следующей за ней — поток
// opencode подключается посреди ответа, и его размышление приходит одним
// куском уже после текста. Без подсказки элемент дописывается в конец: в
// потоке всё новое идёт по порядку, а последним там всегда последнее.
// `known` — показанные элементы этой ленты (id -> узел).
function placeAt(item, node, target, known) {
  const prev = item.after ? known.get(item.after) : null;
  if (prev && prev.parentNode === target) prev.after(node);
  else target.append(node);
}

// Уже показанный элемент мог остаться не на месте: поток дописал часть в конец,
// когда места ещё не знал, а опрос потом назвал предыдущий элемент (`after`).
// Тогда переставляем существующий узел, а не оставляем его после ответа.
function placeExisting(item, node, target, known) {
  if (!item.after) return;
  const prev = known.get(item.after);
  if (!prev || prev === node || prev.parentNode !== target) return;
  let next = prev.nextElementSibling;
  while (next && !next.classList.contains('item')) next = next.nextElementSibling;
  if (next !== node) prev.after(node);
}

// Один элемент ленты. `target` — куда его поставить: сама лента для обычных
// обновлений или фрагмент перед ней, когда догружаются ранние сообщения.
function placeItem(item, target) {
  const old = nodes.get(item.id);
  trackCall(item, !old);
  trackCallTime(item);
  // Результат мог прийти раньше, чем вызов попал в ленту: конец вызова
  // записываем сразу, а таймер и время дорисует `refreshCallTime`.
  const call = item.kind === 'tool_result' ? callFor(item, !old) : null;
  if (call) endCallTime(call.id, item.ts);
  const node = buildItem(item, call);
  let placed = node;
  if (old) {
    const oldDetails = old.querySelector('details');
    const newDetails = node.querySelector('details');
    if (oldDetails && newDetails) newDetails.open = oldDetails.open;
    renderMarkdown.keepOpenImages(old, node);
    if (refillItem(old, node)) placed = old;
    else old.replaceWith(node);
    placeExisting(item, placed, target, nodes);
  } else {
    placeAt(item, node, target, nodes);
  }
  if (item.id === flashId) placed.classList.add('flash');
  nodes.set(item.id, placed);
  // Широкая таблица решается по замеру после вставки: до неё ширины у неё нет.
  renderMarkdown.fitTables(placed);
  refreshCallTime(item.id, placed);
  // Конец вызова: его строка могла быть нарисована раньше — снимаем таймер
  // и готовим время к показу при наведении.
  if (call) refreshCallTime(call.id);
}

// ------------------------------------------------------- свёрнутые ходы ленты

// Ход — всё, что агент сделал в ответ на одно сообщение человека: размышления,
// вызовы и результаты инструментов, диффы, промежуточные тексты. Свёрнутый ход
// показывает одну плашку и последний ответ агента, поэтому лента читается как
// «вопрос — ответ». Состояние ходов: ключ ленты (`''` — лента сессии, иначе
// `sub:<id>`) -> Map(ключ хода -> свёрнут ли). У сессии состояния приходят от
// агента и сохраняются у него: они одни на все устройства и переживают
// перезапуск. У ленты подагента они живут только в панели.
const foldedTurns = new Map();
let foldsSent = ''; // что агент уже знает о ходах открытой сессии
let foldsTimer = null;

function foldsOf(key) {
  let turns = foldedTurns.get(key);
  if (!turns) {
    turns = new Map();
    foldedTurns.set(key, turns);
  }
  return turns;
}

// Подпись состояния для сравнения: что именно агент уже знает.
function foldsSig(turns) {
  return [...turns].map(([id, folded]) => `${folded ? 1 : 0}:${id}`).join('\n');
}

// Ходы ленты по порядку. Ключ хода — id сообщения человека, с которого он
// начался: сообщение открывает ход, но само в него не входит. Лента может
// начинаться посреди хода (открыли сессию не с начала) — тогда ключом становится
// первый элемент.
function turnSegments(container) {
  const turns = [];
  let turn = null;
  for (const node of container.children) {
    if (!node.classList.contains('item')) continue;
    if (node.classList.contains('user') && (node.classList.contains('text') || node.classList.contains('queued'))) {
      turn = { key: node.dataset.id, items: [] };
      turns.push(turn);
      continue;
    }
    if (!turn) {
      turn = { key: node.dataset.id, items: [] };
      turns.push(turn);
    }
    turn.items.push(node);
  }
  return turns;
}

// Последний ответ агента в ходе остаётся виден всегда: он и есть ответ на
// вопрос, всё остальное — работа до него.
function turnAnswer(items) {
  for (let i = items.length - 1; i >= 0; i -= 1) {
    const node = items[i];
    if (node.classList.contains('text') && node.classList.contains('assistant')) return node;
  }
  return null;
}

// Склонение по числу: «1 вызов», «2 вызова», «5 вызовов».
function turnPlural(n, one, few, many) {
  if (uiLocale === 'en') return n === 1 ? one : many;
  const m10 = n % 10;
  const m100 = n % 100;
  if (m10 === 1 && m100 !== 11) return one;
  if (m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14)) return few;
  return many;
}

// Что свёрнуто: «3 размышления, 5 вызовов». Результаты и прочее в счёт не идут —
// они и так часть вызовов; если размышлений и вызовов нет, считаются шаги.
function turnLabel(hidden) {
  let thoughts = 0;
  let calls = 0;
  for (const node of hidden) {
    if (node.classList.contains('thinking')) thoughts += 1;
    else if (node.classList.contains('tool_use')) calls += 1;
  }
  const parts = [];
  if (thoughts) parts.push(`${thoughts} ${turnPlural(thoughts, uiText('размышление'), uiText('размышления'), uiText('размышлений'))}`);
  if (calls) parts.push(`${calls} ${turnPlural(calls, uiText('вызов'), uiText('вызова'), uiText('вызовов'))}`);
  if (!parts.length) {
    const steps = hidden.length;
    parts.push(`${steps} ${turnPlural(steps, uiText('шаг'), uiText('шага'), uiText('шагов'))}`);
  }
  return parts.join(', ');
}

// Шеврон хода: вниз — ход раскрыт, вправо — свёрнут (поворот в CSS).
function turnChevron() {
  const chev = el('span', 'turn-chev');
  chev.append(icon(['M4 6l4 4 4-4']));
  return chev;
}

// Приводит ходы ленты в вид по их состоянию. Раскрытый ход держит шеврон в поле
// ленты слева от первого элемента — высоты он не занимает; свёрнутый ставит
// перед ходом плашку со счётчиком, а всё кроме последнего ответа скрывает.
function applyTurnFolds(container, key) {
  if (!container) return;
  const turns = foldsOf(key);
  // Плашки от прошлой разметки: ход мог уехать в догруженное или получить новое
  // начало — лишние убираются.
  const heads = new Map();
  for (const head of container.querySelectorAll('.turn-head')) heads.set(head.dataset.turn, head);
  for (const turn of turnSegments(container)) {
    const answer = turnAnswer(turn.items);
    const hidden = turn.items.filter((node) => node !== answer);
    const fold = turns.get(turn.key) === true;
    for (const node of turn.items) node.classList.remove('turn-hidden');
    if (!hidden.length) continue; // сворачивать нечего: ход — это один ответ
    const head = heads.get(turn.key) || el('button', 'turn-head');
    if (!heads.delete(turn.key)) {
      head.type = 'button';
      head.dataset.turn = turn.key;
      head.append(turnChevron(), el('span', 'turn-head-label'));
    }
    head.classList.toggle('folded', fold);
    const label = turnLabel(hidden);
    head.querySelector('.turn-head-label').textContent = label;
    head.title = fold ? uiText('Развернуть ход') : uiText('Свернуть ход: останется только ответ');
    head.setAttribute('aria-expanded', fold ? 'false' : 'true');
    head.setAttribute('aria-label', fold ? uiFormat`Развернуть ход: ${label}` : uiText('Свернуть ход: останется только ответ'));
    const first = turn.items[0];
    if (fold) {
      if (head.parentNode !== container) container.insertBefore(head, first);
      for (const node of hidden) node.classList.add('turn-hidden');
    } else if (head.parentNode !== first) {
      first.insertBefore(head, first.firstChild);
    }
  }
  for (const head of heads.values()) head.remove();
}

// Щелчок по шеврону хода. Переключение делает панель, а не браузер: так
// состояние запоминается сразу и не спорит с перерисовкой ленты.
function onTurnClick(e, container, key) {
  const head = e.target.closest('.turn-head');
  if (!head || !container.contains(head)) return;
  const turns = foldsOf(key);
  const turn = head.dataset.turn;
  turns.set(turn, !(turns.get(turn) === true));
  applyTurnFolds(container, key);
  // Свёрнутый ход меняет высоту скопированной части: фон копии кончается у её
  // черты, поэтому после сворачивания пересчитываем и её.
  if (container === $('feed')) syncForkLine();
  saveFolds(key);
}

// Состояние ходов открытой сессии пришло от агента: его видят все устройства,
// поэтому показанное заменяется целиком.
function applyFolds(states) {
  const turns = foldsOf('');
  turns.clear();
  for (const state of Array.isArray(states) ? states : []) {
    if (state && typeof state.id === 'string' && state.id) turns.set(state.id, state.folded === true);
  }
  foldsSent = foldsSig(turns);
  applyTurnFolds($('feed'), '');
  syncForkLine();
}

// Свёрнутость хода сохраняется у агента. Пишется не на каждое нажатие, а следом
// за серией: это запись файла на машине агента.
function saveFolds(key) {
  // Лента подагента живёт только в панели: у агента для неё нет ключа.
  if (key) return;
  clearTimeout(foldsTimer);
  foldsTimer = setTimeout(() => {
    foldsTimer = null;
    sendFolds();
  }, 400);
}

// Отправляет состояние ходов открытой сессии, если агент его ещё не знает. Не
// ушло (соединения нет) — отправится при следующей смене.
function sendFolds() {
  if (!selected) return;
  const turns = foldsOf('');
  const sig = foldsSig(turns);
  if (sig === foldsSent) return;
  const states = [...turns].map(([id, folded]) => ({ id, folded }));
  if (send({ t: 'folds_set', agent: selected.agent, session: selected.session, states })) {
    foldsSent = sig;
  }
}

// На телефоне вкладку могут закрыть, не дав сработать отложенной записи.
function flushFolds() {
  if (!foldsTimer) return;
  clearTimeout(foldsTimer);
  foldsTimer = null;
  sendFolds();
}

$('feed').addEventListener('click', (e) => onTurnClick(e, $('feed'), ''));
$('sub-feed').addEventListener('click', (e) => onTurnClick(e, $('sub-feed'), tabKey(subDrawer)));
window.addEventListener('pagehide', flushFolds);
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'hidden') flushFolds();
});

// Открыли другую сессию: её состояние придёт от агента, а от прежней не
// остаётся ни набора, ни недописанного сохранения.
function resetFolds() {
  clearTimeout(foldsTimer);
  foldsTimer = null;
  foldsOf('').clear();
  foldsSent = '';
}

// ------------------------------------------------------------ кэш лент

// Элементы лент: '' — лента сессии, иначе лента подагента (`sub:<id>`).
// Лента сессии и лента подагента показываются одновременно, но собираются из
// разных кэшей: панель подагента можно закрыть и открыть снова без запроса.
const feedItems = new Map(); // ключ ленты -> Map(id -> элемент)
const feedOrder = new Map(); // ключ ленты -> [id] в порядке ленты

function tabKey(id) {
  return id ? `sub:${id}` : '';
}

function cacheOf(key) {
  let items = feedItems.get(key);
  if (!items) {
    items = new Map();
    feedItems.set(key, items);
    feedOrder.set(key, []);
  }
  return items;
}

function cacheReset(key) {
  feedItems.set(key, new Map());
  feedOrder.set(key, []);
}

function cacheDrop(key, id) {
  const items = feedItems.get(key);
  if (!items || !items.delete(id)) return;
  const order = feedOrder.get(key);
  const at = order.indexOf(id);
  if (at >= 0) order.splice(at, 1);
}

function cachePut(key, item) {
  const items = cacheOf(key);
  if (items.has(item.id)) {
    items.set(item.id, item);
    return;
  }
  items.set(item.id, item);
  const order = feedOrder.get(key);
  // Место, названное агентом, нужно и кэшу: по этому порядку лента подагента
  // собирается заново, когда её открывают снова.
  const at = item.after ? order.indexOf(item.after) : -1;
  if (at >= 0) order.splice(at + 1, 0, item.id);
  else order.push(item.id);
}

// Ранние сообщения вставляются в начало ленты пачкой, в порядке ленты.
function cachePrepend(key, list) {
  const items = cacheOf(key);
  const order = feedOrder.get(key);
  const fresh = list.filter((item) => !items.has(item.id));
  for (const item of fresh) items.set(item.id, item);
  order.unshift(...fresh.map((item) => item.id));
}

// Своё сообщение из ленты — оно же история для стрелок в поле ввода.
// `true`, если элемент — запрос из ленты.
function rememberRequest(item) {
  if (item.role !== 'user' || (item.kind !== 'text' && item.kind !== 'queued')) return false;
  feedRequests.set(item.id, item.text);
  return true;
}

// Та же переписка уже на экране? `null` — нет, ленту нужно собрать заново.
// Иначе — список показанных элементов, которых в новой странице больше нет: на
// первой странице агент отдельных удалений не присылает, и без них в ленте
// остался бы, например, элемент очереди, который уже ушёл в ход.
function quietGone(items) {
  if (!items.length) return null;
  // Страница начинается с показанного элемента: перед нами та же переписка, и
  // страница авторитетна для своего куска ленты (всё, что раньше, — догруженная
  // история, её не трогаем).
  const start = nodes.get(items[0].id);
  if (!start) return null;
  const page = new Set(items.map((item) => item.id));
  const ids = new Map();
  for (const [id, node] of nodes) ids.set(node, id);
  const gone = [];
  let inside = false;
  for (const node of $('feed').children) {
    if (node === start) inside = true;
    if (!inside) continue;
    const id = ids.get(node);
    if (id && !page.has(id)) gone.push(id);
  }
  return gone;
}

function applyHistory(msg) {
  // Лента пришла — надпись «Загрузка ленты» больше не понадобится.
  clearTimeout(feedWaitTimer);
  feedWaitTimer = null;
  msg.items = (msg.items || []).map(plainItem);
  // Лента уже на экране, а агент присылает её заново — так бывает при
  // переподключении к серверу и перезапуске агента. Пересобирать её нельзя: она
  // моргает, картинки и подсветка перерисовываются, раскрытые блоки
  // схлопываются, а читающий теряет место. Обновляем на месте: изменившееся
  // перерисуем, новое допишем, исчезнувшее уберём.
  const quiet = msg.reset && !feedRestore && !pendingJump ? quietGone(msg.items) : null;
  if (msg.reset && !quiet) {
    cacheReset('');
    feedRequests.clear();
    // Лента собрана заново: ждать догрузку ради нажатия на старый закреп
    // больше не для чего.
    pinOlderFrom = null;
    // Агент сказал, есть ли перед этой лентой более ранние сообщения: если их
    // нет, кнопки догрузки не будет вовсе.
    olderMore = msg.more === true;
    nodes.clear();
    favButtons.clear();
    toolCalls.clear();
    resultCalls.clear();
    callTimes.clear();
    pendingCalls = [];
  }
  const drop = [...(msg.drop || []), ...(quiet || [])];
  for (const id of drop) cacheDrop('', id);
  const feed = $('feed');
  // Что перерисовывать: в тихом обновлении неизменившиеся элементы не трогаем —
  // сама перерисовка и есть то моргание, которого быть не должно.
  const render = [];
  for (const item of msg.items) {
    const prev = feedItems.has('') ? feedItems.get('').get(item.id) : undefined;
    cachePut('', item);
    // Отправленное из панели уже в ленте: очередь больше не нужна.
    if (rememberRequest(item)) consumeSentRequest(item.text);
    if (quiet && prev && nodes.has(item.id) && JSON.stringify(prev) === JSON.stringify(item)) {
      // Текст не изменился, но место в ленте могло стать известно позже.
      placeExisting(item, nodes.get(item.id), feed, nodes);
      continue;
    }
    render.push(item);
  }
  // Лента следует за концом, только пока человек у низа: «рядом с ним» не в
  // счёт — перечитывающего последние строки новый кусок ответа не двигает.
  const stick = Date.now() > scrollHoldUntil && !feedRestore && followEnd;
  // Ленту собрали заново не по воле человека (агент перечитал транскрипт,
  // переподключение к серверу): возвращаем его на то же место, а не в конец.
  // Тихим обновлением двигать нечего — узлы остались те же; место нужно, только
  // если выше него что-то исчезло, иначе лента под читающим дёрнется.
  const place = msg.reset && !stick && !feedRestore && (!quiet || drop.length) ? feedPlace() : null;
  if (msg.reset && !quiet) {
    feed.replaceChildren();
    if (!msg.items.length) feed.append(el('div', 'empty', uiText('Лента пуста.')));
  } else if (msg.items.length && !nodes.size) {
    feed.replaceChildren();
  }
  for (const id of drop) {
    const node = nodes.get(id);
    if (node) {
      node.remove();
      nodes.delete(id);
    }
    feedRequests.delete(id);
    toolCalls.delete(id);
    resultCalls.delete(id);
    callTimes.delete(id);
    favButtons.delete(id);
  }
  for (const item of render) {
    placeItem(item, feed);
  }
  // Ходы собраны: плашки и свёрнутость — в том числе пришедшая от агента из
  // другой вкладки.
  applyTurnFolds(feed, '');
  // Кнопка догрузки — всегда первая строка ленты; очистка выше её выбросила.
  mountOlder();
  updateOlder();
  // Закреп показываем до прокрутки в конец: полоса закрепа отнимает у ленты
  // высоту, и прокрутка, сделанная раньше, оставила бы низ последнего сообщения
  // скрытым — без единого следующего обновления, которое это исправило бы.
  syncPin();
  syncForkLine();
  syncMessageNav();
  if (msg.reset && continueSearchJump()) {
    // Лента уже на найденном сообщении; сохранённое место чтения здесь не нужно.
  } else if (msg.reset && feedRestore) {
    // Первая лента открытой сессии: место чтения уже пришло от агента или
    // придёт следом — до этого лента стоит наверху, а не прыгает в конец.
    feedRestore.ready = true;
    applyFeedRestore();
  } else if (stick) {
    feed.scrollTop = feed.scrollHeight;
    followEnd = true;
  } else if (place) {
    applyFeedPlace(place);
    followEnd = placeAtEnd();
  }
  updateToEnd();
  // История запросов пришла или очистилась: стрелка у поля должна это знать.
  syncHistoryNav();
}
