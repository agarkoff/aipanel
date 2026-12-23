'use strict';

// Слэш-команды сессии (`/init`, `/clear`) и переключение модели через
// `/models`: список присылает агент, он же выполняет выбор.

// ------------------------------------------------------------ команды

// Слэш-команды сессии (`/init`, `/clear`) — как в терминале Claude Code и
// opencode: набираешь `/` в начале сообщения, открывается список с описаниями.
// Список присылает агент; он же выполняет команду, когда сообщение отправлено.
// Модуль подсказок работает в режиме слова: выбор заменяет только `/имя`, а не
// весь текст поля, и не трогает Enter, если ничего не выбрано стрелками.
const slash = Suggest.attach($('text'), {
  minChars: 0,
  limit: 0,
  openOnFocus: false,
  emptyOnQueryless: true,
  emptyText: slashEmptyText,
  token: slashToken,
  items: slashItems,
  // Команда подставляется слэшем, навык opencode — упоминанием: так его
  // загружает сам opencode, слэш для навыка остался бы обычным текстом.
  text: (item) => (item.mention ? `@${item.value} ` : `/${item.value} `),
  // Совпадение с начала имени — выше совпадения в середине.
  rank: (item, q) => (q && item.value.toLowerCase().startsWith(q) ? 0 : 1),
  // `models` — не текстовая команда, а действие панели: окно выбора модели.
  onSelect: (item) => {
    if (item.action !== 'models') return;
    $('text').value = '';
    resetHistoryNav();
    autoGrow();
    updateSendButton();
    openModels();
    return false;
  },
});

function commandKey(agent, session) {
  return `${agent}\n${session}`;
}

// Команды из панели выполняются только там, где агент может их передать:
// у Claude Code — набором в консоль открытой сессии (закрытая получила бы текст
// первым сообщением), у opencode — запросом к его API.
function slashAllowed(cur) {
  if (!cur || !cur.agent.online) return false;
  if (cur.session.tool === 'claude') return cur.session.delivery === 'console';
  return cur.session.delivery !== 'none';
}

function slashItems() {
  const cur = current();
  if (!cur || !slashAllowed(cur)) return [];
  const key = commandKey(cur.agent.name, cur.session.key);
  const list = sessionCommands.get(key);
  if (!list) {
    askCommands(cur.agent.name, cur.session.key);
    return [];
  }
  const items = list.map((c) => ({
    value: c.name,
    label: c.name,
    hint: c.description || '',
    mention: !!c.mention,
  }));
  // Модель можно менять у opencode, Codex и DSH: `/models` — действие панели, а не
  // команда инструмента, поэтому пункт добавляем сами.
  if ((cur.session.tool === 'opencode' || cur.session.tool === 'codex' || cur.session.tool === 'dsh') && !items.some((i) => i.value === 'models')) {
    items.push({ value: 'models', label: 'models', hint: uiText('Сменить модель сессии'), action: 'models' });
    items.sort((a, b) => a.value.localeCompare(b.value));
  }
  return items;
}

// Слово после `/` в начале сообщения: только там список и открывается —
// «/» посреди текста это просто текст. Возвращает запрос без слэша и границы
// слова, чтобы выбор заменил именно его.
function slashToken(input) {
  const value = input.value;
  const at = input.selectionStart == null ? value.length : input.selectionStart;
  const m = /^\/\S*/.exec(value);
  if (!m || at < 1 || at > m[0].length) return null;
  return { query: value.slice(1, at), start: 0, end: m[0].length };
}

function askCommands(agent, session) {
  const key = commandKey(agent, session);
  const asked = commandsAsked.get(key);
  // Если ответ не пришёл (агент перезапустился), через время спросим снова.
  if (asked && Date.now() - asked < 10000) return;
  if (!send({ t: 'commands', agent, session })) return;
  commandsAsked.set(key, Date.now());
}

function slashEmptyText() {
  const cur = current();
  if (!cur) return '';
  const key = commandKey(cur.agent.name, cur.session.key);
  if (!slashAllowed(cur)) {
    if (!cur.agent.online) return uiText('Агент не в сети.');
    return cur.session.tool === 'claude'
      ? uiText('Команды Claude Code есть только у открытой в терминале сессии.')
      : uiText('В эту сессию команды отправить нельзя.');
  }
  const list = sessionCommands.get(key);
  if (list) return list.length ? uiText('Ничего не найдено') : uiText('Команд нет');
  if (!connUp()) return uiText('Нет соединения с сервером.');
  const asked = commandsAsked.get(key);
  // Ответа нет дольше шести секунд: агент отключился или не ответил.
  if (asked && Date.now() - asked > 6000) return uiText('Список не пришёл: агент не ответил.');
  return uiText('Загружаем команды…');
}

// ------------------------------------------------------------ модель сессии

// `/models` — не команда инструмента, а действие панели: список моделей приходит
// от агента, выбор уходит обратно и агент переключает сессию.
function askModels(agent, session) {
  const key = commandKey(agent, session);
  const asked = modelsAsked.get(key);
  if (asked && Date.now() - asked < 10000) return;
  if (!send({ t: 'models', agent, session })) return;
  modelsAsked.set(key, Date.now());
}

function openModels() {
  const cur = current();
  if (!cur || (cur.session.tool !== 'opencode' && cur.session.tool !== 'codex' && cur.session.tool !== 'dsh') || !cur.agent.online) return;
  modelsHandoff = null;
  modelsSession = { agent: cur.agent.name, session: cur.session.key, current: cur.session.model || '' };
  prepareModels(uiText('Модель сессии'), '');
  askModels(modelsSession.agent, modelsSession.session);
}

// Общее открытие окна: смена модели сессии и переход в другой инструмент
// пользуются одним списком, но подпись и пояснение у режимов разные.
function prepareModels(title, note) {
  $('models-title').textContent = title;
  $('models-note').hidden = !note;
  $('models-note').textContent = note;
  $('models-filter').value = '';
  setModelsHint('');
  renderModels();
  if (!$('models').open) $('models').showModal();
  $('models-filter').focus();
}

// Выбор модели при переходе: тот же список, что в окне «Новая сессия», но
// открывается из панели сессии. Выбранная модель сразу запускает переход,
// отдельной кнопки «Продолжить» нет.
function openHandoffModel(tool) {
  const cur = current();
  if (!cur || !cur.agent.online || handoffId !== null || tool === cur.session.tool) return;
  setSessionMenu(false);
  modelsSession = null;
  modelsHandoff = { agent: cur.agent.name, tool, cwd: cur.session.cwd, session: cur.session.key };
  const name = toolName(tool);
  prepareModels(
    uiFormat`Продолжить в ${name}`,
    uiFormat`В этом каталоге откроется новая сессия ${name} и получит выжимку из переписки этой сессии.`,
  );
  requestToolModels(modelsHandoff.agent, tool, modelsHandoff.cwd);
}

function setModelsHint(text, isError) {
  const hint = $('models-hint');
  hint.textContent = text;
  hint.className = isError ? 'hint error' : 'hint';
}

function modelsTarget() {
  return modelsHandoff || modelsSession;
}

// Список моделей открытого окна: при переходе — модели инструмента из общего
// кэша окна запуска, при смене модели — модели самой сессии.
function modelsList(req) {
  if (!req) return null;
  return req.tool
    ? launchModelCache.get(modelCacheKey(req.agent, req.tool))
    : sessionModels.get(commandKey(req.agent, req.session));
}

// Текущая модель для перехода: сохранённая у агента (`launch.json`), а если её
// нет — самая свежая из недавних. Пусто — ни одна ещё не отмечена.
function handoffCurrent(req) {
  const prefs = launchPrefs.get(req.agent);
  const saved = prefs && prefs[req.tool];
  if (saved) return saved;
  const recents = launchModelRecents.get(modelCacheKey(req.agent, req.tool));
  return recents && recents.length ? recents[0] : '';
}

function renderModels() {
  const req = modelsTarget();
  const list = $('models-list');
  list.replaceChildren();
  if (!req) return;
  const all = modelsList(req);
  if (!all) {
    list.append(el('div', 'models-empty', uiText('Загружаем модели…')));
    return;
  }
  const q = $('models-filter').value.trim().toLowerCase();
  const rows = all.filter((m) => !q || `${m.name} ${m.provider} ${m.id}`.toLowerCase().includes(q));
  if (!rows.length) {
    list.append(el('div', 'models-empty', all.length ? uiText('Ничего не найдено.') : uiText('Список моделей пуст.')));
    return;
  }
  const current = req.tool ? handoffCurrent(req) : req.current;
  for (const m of rows) {
    // У opencode модель — «провайдер/модель», у Claude Code и Codex — идентификатор.
    const full = req.tool ? launchModelValue(req.tool, m) : `${m.provider}/${m.id}`;
    const btn = el('button', 'model');
    btn.type = 'button';
    if (full === current) btn.classList.add('current');
    btn.title = full;
    btn.append(el('span', 'model-name', m.name || m.id), el('span', 'model-meta', full));
    btn.addEventListener('click', () => {
      if (modelsHandoff) pickHandoffModel(m);
      else setSessionModel(m);
    });
    list.append(btn);
  }
}

// Модель выбрана для перехода: окно закрывается, и переход начинается сразу.
function pickHandoffModel(m) {
  const req = modelsHandoff;
  if (!req || handoffId !== null) return;
  const value = launchModelValue(req.tool, m);
  $('models').close();
  startHandoff(req.tool, value);
}

function setSessionModel(m) {
  if (!modelsSession || modelSet) return;
  const id = String(++cmdSeq);
  const label = m.name || m.id;
  const ok = send({
    t: 'set_model',
    id,
    agent: modelsSession.agent,
    session: modelsSession.session,
    provider: m.provider,
    model: m.id,
  });
  if (!ok) {
    setModelsHint(uiText('Нет соединения с сервером.'), true);
    return;
  }
  modelSet = {
    id,
    label,
    value: `${m.provider}/${m.id}`,
    agent: modelsSession.agent,
    session: modelsSession.session,
  };
  setModelsHint(uiFormat`Переключаем на ${label}…`);
  for (const b of $('models-list').querySelectorAll('.model')) b.disabled = true;
}

function onModelResult(msg) {
  const done = modelSet;
  modelSet = null;
  for (const b of $('models-list').querySelectorAll('.model')) b.disabled = false;
  if (!msg.ok) {
    setModelsHint(uiFormat`Ошибка: ${msg.error || uiText('неизвестная')}`, true);
    return;
  }
  // Модель использована — агент запомнил её в недавних (`launch.json`), так что
  // в окне запуска она поднимется сама при следующем запросе подсказки.
  $('models').close();
  // Шапка и панель показывают новую модель сразу, не дожидаясь списка сессий.
  // Если человек успел уйти в другую сессию, её шапку не трогаем.
  const cur = current();
  if (done && done.value && cur && cur.agent.name === done.agent && cur.session.key === done.session) {
    cur.session.model = done.value;
    // Шапка и панель показывают новую модель сразу: renderHeader обновит и
    // короткое имя в кнопке, и строку «Модель», и текущего провайдера.
    renderHeader();
  }
  setHint(done && done.label ? uiFormat`Модель: ${done.label}` : uiText('Модель переключена.'));
}

// Строка «Модель» в панели сессии (и команда `/models`) открывает список
// моделей, тот же, что и раньше.
function openModelsFromHeader() {
  const cur = current();
  if (!cur || (cur.session.tool !== 'opencode' && cur.session.tool !== 'codex' && cur.session.tool !== 'dsh') || !cur.agent.online) return;
  setSessionMenu(false);
  openModels();
}

$('sm-model-btn').addEventListener('click', openModelsFromHeader);

// Enter на набранном `/models` открывает окно, а не отправляет текст: команда
// живёт в панели, и выбирать пункт списка стрелками не нужно. Список подсказок
// на этом Enter ничего не выбрал, иначе он уже занялся бы клавишей.
$('text').addEventListener('keydown', (e) => {
  if (e.key !== 'Enter' || e.defaultPrevented || e.isComposing || e.shiftKey) return;
  if ($('text').value.trim().toLowerCase() !== '/models') return;
  e.preventDefault();
  $('text').value = '';
  resetHistoryNav();
  autoGrow();
  updateSendButton();
  openModelsFromHeader();
});

$('models-filter').addEventListener('input', () => {
  if (modelsTarget()) renderModels();
});
// Enter в фильтре выбирает первую подходящую модель — как в списке команд.
$('models-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const first = $('models-list').querySelector('.model');
  if (first) first.click();
});
$('models-cancel').addEventListener('click', () => $('models').close());
$('models').addEventListener('close', () => {
  // Событие `close` браузер шлёт отложенно: если окно успели открыть снова,
  // оно относится к прошлому разу, и обнулять сессию нового списка нельзя.
  if ($('models').open) return;
  modelsSession = null;
  modelsHandoff = null;
  setModelsHint('');
});
