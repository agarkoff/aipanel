'use strict';

// Вход в панель и соединение с сервером: адрес, переподключение и разбор
// сообщений агентов, которые дальше расходятся по своим участкам.

// ------------------------------------------------------------ вход

async function boot() {
  const res = await fetch('/api/me');
  if (!res.ok) {
    $('login').hidden = false;
    return;
  }
  const me = await res.json().catch(() => ({}));
  if (me.user) {
    who = me;
    renderWho();
    $('user').hidden = false;
  }
  // Панель открыли нажатием на уведомление: сессия — в адресе.
  takeOpenFromHash();
  // Ссылка на заметки: открываем их сразу, вместо чата.
  if (location.hash === NOTES_HASH) openNotes(true);
  start();
  initPush();
}

// Вошедший пользователь и версия панели из /api/me.
let who = null;

// `9.14.0` → `9.14`: в панели версия показывается как major.minor.
function shortVersion(v) {
  const [major, minor] = String(v || '').split('.');
  return minor === undefined ? String(v || '') : `${major}.${minor}`;
}

// «имя · ПАНЕЛЬ / АГЕНТ»: после версии панели через слеш — версия агентов в сети.
// Если версии у агентов разные, они перечисляются через запятую; какая у какого
// агента — в подсказке. Восклицательный знак у версии — агент ниже минимальной:
// в подсказке написано, что его пора обновить.
function renderWho() {
  if (!who) return;
  const online = agents.filter((a) => a.online && a.version);
  const shown = (a) => shortVersion(a.version) + (agentOutdated(a.version) ? '!' : '');
  const versions = [...new Set(online.map(shown))];
  let text = who.user;
  if (who.version) text += ` · ${who.version}`;
  if (versions.length) text += ` / ${versions.join(', ')}`;
  const tip = [];
  if (who.version) tip.push(uiFormat`Версия панели ${who.version}`);
  for (const a of online) {
    const out = agentOutdated(a.version) ? uiText(' — устарел, обновите') : '';
    tip.push(uiFormat`Агент ${a.name}: ${shortVersion(a.version)}${out}`);
  }
  $('user').textContent = text;
  $('user').title = tip.join('\n');
}

// Агенты ниже минимальной версии уже названы: подсказываем один раз за заход, а
// не на каждое обновление списка, которое приходит раз в две секунды.
const outdatedNoticed = new Set();

// Сказать один раз, что агент ниже минимальной версии. Работать он не перестаёт:
// панель просит обновить, а команды, которых у него нет, остаются без ответа, и
// их сторож скажет своё.
function noticeOutdatedAgent() {
  const old = agents.find(
    (a) => a.online && agentOutdated(a.version) && !outdatedNoticed.has(a.name),
  );
  if (!old) return;
  outdatedNoticed.add(old.name);
  setHint(
    uiFormat`Агент ${old.name} версии ${old.version} устарел — обновите до ${AGENT_MIN.join('.')} или новее.`,
    true,
  );
}

$('login').addEventListener('submit', async (e) => {
  e.preventDefault();
  $('login-error').textContent = '';
  const res = await fetch('/api/login', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ password: $('password').value }),
  });
  if (res.ok) {
    $('password').value = '';
    $('login').hidden = true;
    boot();
  } else {
    $('login-error').textContent = (await res.text()) || uiText('Ошибка входа');
  }
});

$('logout').addEventListener('click', async () => {
  await fetch('/api/logout', { method: 'POST' });
  location.reload();
});

// ------------------------------------------------------------ соединение

function start() {
  $('app').hidden = false;
  connect();
  setInterval(renderSessions, 30000); // обновляет «N мин назад»
  setInterval(() => {
    checkPendingLaunch();
    checkPendingSpawn();
  }, 3000); // на случай, если список сессий не изменился
}

// Версия панели, которую сервер отдал после обрыва: если она отличается от
// открытой в странице, после переподключения скажем об обновлении.
let panelUpdatedTo = '';
// Когда пропала связь: по этому времени считается подсказка серого значка.
let connLostAt = 0;
let connTimer = null;
// Когда страница ушла в фон: окно свернули, вкладку переключили или погасили
// экран телефона. 0 — страницу видно.
let awaySince = document.visibilityState === 'hidden' ? Date.now() : 0;
// Отложенное переподключение и ожидание ответа на проверку связи.
let retryTimer = null;
let probeTimer = null;
// Сколько ждём ответ на проверку: сервер отвечает сразу, а молчание дольше
// значит, что соединения уже нет.
const PROBE_WAIT = 1500;

// Серый значок: связь пропала. Подсказку обновляем раз в секунду — по ней видно,
// сколько панель уже без сервера (на телефоне значок маленький, но заметный).
function markConnOffline() {
  // Время первой потери не сдвигаем: пока страница была в фоне, оно тоже шло.
  if (!connLostAt) connLostAt = Date.now();
  clearInterval(connTimer);
  const tick = () => {
    const secs = Math.max(1, Math.round((Date.now() - connLostAt) / 1000));
    $('conn').title = uiFormat`Нет связи с панелью: ${secs} с, переподключаюсь…`;
    // Обычный перезапуск браузер переживает за пару секунд: тревожить человека
    // стоит, только если связи нет дольше.
    if (secs === 4) setHint(uiText('Нет связи с панелью, переподключаюсь…'), true);
  };
  tick();
  connTimer = setInterval(tick, 1000);
}

// Связь вернулась: снимаем подсказку и говорим, если панель успела обновиться.
function markConnOnline() {
  clearInterval(connTimer);
  connTimer = null;
  connLostAt = 0;
  $('conn').title = uiText('Соединение с сервером');
  if ($('hint').textContent.startsWith(uiText('Нет связи с панелью'))) setHint('');
  if (panelUpdatedTo) {
    setHint(uiFormat`Панель обновилась до ${panelUpdatedTo}`);
    // Версию в шапке обновляем вместе с подсказкой: сервер уже новый, и
    // повторять сообщение на следующем обрыве незачем.
    if (who) who.version = panelUpdatedTo;
    renderWho();
    panelUpdatedTo = '';
  }
}

// Страница ушла в фон — окно свернули, вкладку переключили, экран телефона
// погас. Такую страницу браузер замораживает, и сокет умирает без закрытия:
// в логе сервера это «ошибка соединения». Пока страницы не видно, о связи не
// тревожим и не переподключаемся — на телефоне это будило бы сеть каждые две
// секунды, а человек всё равно ничего не видит. Вернувшись, панель сама
// проверит, жива ли связь.
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'hidden') {
    awaySince = Date.now();
    // Подсказку «нет связи N с» в фоне не обновляем: её всё равно не видно.
    clearInterval(connTimer);
    connTimer = null;
    clearTimeout(retryTimer);
    retryTimer = null;
    return;
  }
  const away = awaySince ? Date.now() - awaySince : 0;
  awaySince = 0;
  // Сокета уже нет — подключаемся сразу, а не через две секунды, как при
  // обычном обрыве: человек уже смотрит на панель.
  if (!ws || ws.readyState !== WebSocket.OPEN) {
    connect();
    return;
  }
  // Сокет «открыт», но пока вкладка была в фоне, он мог умереть без ведома
  // браузера: панель выглядела бы живой, а команды уходили бы в никуда.
  // Короткий переход в другую вкладку проверять незачем.
  if (away > 1000) probeConn();
});

// Проверка связи после возврата в окно: сервер отвечает `pong`. Не ответил —
// соединение мёртвое, подключаемся заново.
function probeConn() {
  const sock = ws;
  if (!sock) return;
  clearTimeout(probeTimer);
  probeTimer = setTimeout(() => {
    probeTimer = null;
    if (ws !== sock) return;
    // Старое соединение больше не наше: его `onclose` ничего не переподключит.
    ws = null;
    try {
      sock.close();
    } catch {}
    connect();
  }, PROBE_WAIT);
  send({ t: 'ping' });
}

// Ответ на проверку пришёл: связь жива, соединение оставляем как есть.
function probeDone() {
  clearTimeout(probeTimer);
  probeTimer = null;
}

function connect() {
  clearTimeout(retryTimer);
  retryTimer = null;
  const proto = location.protocol === 'https:' ? 'wss' : 'ws';
  const sock = new WebSocket(`${proto}://${location.host}/ws`);
  ws = sock;
  // Сокет ещё подключается: до открытия отправлять некуда — кнопка серая.
  updateSendButton();
  sock.onopen = () => {
    // Соединение успели заменить (не прошла проверка связи): это старое.
    if (sock !== ws) return;
    $('conn').classList.add('on');
    markConnOnline();
    updateSendButton();
    // После переподключения агент мог перезапуститься: списки команд берём заново.
    sessionCommands.clear();
    commandsAsked.clear();
    sessionModels.clear();
    modelsAsked.clear();
    launchModelCache.clear();
    launchModelRecents.clear();
    launchModelAsks.clear();
    // Параметры запуска тоже могли измениться: их помнит агент.
    launchPrefs.clear();
    launchPrefsAsks.clear();
    // Дерево файлов проекта могло измениться, пока панель была без связи.
    reloadFilesOnReconnect();
    // История Git открытой панели — тоже.
    reloadGitOnReconnect();
    // Панель терминала: прежняя команда вместе с соединением потеряна.
    reloadTerminalOnReconnect();
    if (selected) {
      send({ t: 'watch', agent: selected.agent, session: selected.session });
      // Открыта панель подагента: её ленту тоже просим заново.
      if (subDrawer) send({ t: 'watch_sub', agent: selected.agent, session: selected.session, sub: subDrawer });
      // Избранное живёт у агента: после переподключения берём его заново.
      send({ t: 'favorites', agent: selected.agent, session: selected.session });
      // Правка могла не дойти до агента: на `watch` придёт старый снимок
      // черновика, а он не должен стирать то, что уже в поле.
      resyncDraft();
    }
    // Сервер мог перезапуститься без агентов в сети: напоминаем свою подписку.
    if (pushSub) sendPush({ t: 'push_subscribe', sub: pushSubJson(pushSub) });
  };
  sock.onmessage = (e) => {
    // Сообщения старого соединения, которое мы уже заменили, не нужны.
    if (sock !== ws) return;
    onMessage(JSON.parse(e.data));
  };
  sock.onclose = async () => {
    // Закрылся сокет, который мы уже заменили: его обрыв никого не касается.
    if (sock !== ws) return;
    ws = null;
    $('conn').classList.remove('on');
    // Вставленные картинки ждут ответа сервера: без соединения его не будет.
    abortPasteWaits(uiText('нет соединения с сервером'));
    // В фоне не тревожим и не переподключаемся: вернёмся — подключимся сразу.
    if (awaySince) return;
    markConnOffline();
    updateSendButton();
    const res = await fetch('/api/me').catch(() => null);
    if (res && res.status === 401) {
      location.reload();
      return;
    }
    // Панель могла перезапуститься уже на новой версии: запоминаем её, чтобы
    // после переподключения сказать об обновлении, а не молча ждать F5.
    const me = res && res.ok ? await res.json().catch(() => null) : null;
    if (me && me.version && who && who.version && shortVersion(me.version) !== shortVersion(who.version)) {
      panelUpdatedTo = shortVersion(me.version);
    }
    // Пока ждали ответ, страницу могли вернуть и панель уже подключилась сама.
    if (ws || awaySince) return;
    retryTimer = setTimeout(connect, 2000);
  };
}

// Связь с панелью жива. Без неё не уходит ни сообщение, ни запись на
// распознавание, поэтому кнопка у поля ввода гаснет (см. `updateSendButton`).
function connUp() {
  return Boolean(ws && ws.readyState === WebSocket.OPEN);
}

function send(msg) {
  if (connUp()) {
    ws.send(JSON.stringify(msg));
    return true;
  }
  return false;
}

function onMessage(msg) {
  // Ответ на проверку связи после возврата в окно (см. `probeConn`).
  if (msg.t === 'pong') {
    probeDone();
  } else if (msg.t === 'agents') {
    if (applyAgentLanguage(msg.language)) return;
    agents = msg.agents;
    noteListPlace(msg.scroll);
    // Ширина списка — одна на пользователя и живёт у агентов: сервер отдаёт
    // последнюю её копию сверху того же сообщения.
    applyListWidthAgents(msg.list_width || 0);
    noteSessions(agents);
    refreshSearchAgents();
    renderSessions();
    restoreListPlace();
    renderHeader();
    renderWho();
    noticeOutdatedAgent();
    applyFilesAgents();
    applyGitAgents();
    applyTerminalAgents();
    // Сессию могли удалить в другой вкладке: её ленты больше нет.
    const open = selected && agents.find((a) => a.name === selected.agent);
    if (open && !open.sessions.some((s) => s.key === selected.session)) closeView();
    checkPendingLaunch();
    checkPendingSpawn();
    tryPendingOpen();
  } else if (msg.t === 'history') {
    if (!selected || msg.agent !== selected.agent || msg.session !== selected.session) return;
    applyHistory(msg);
  } else if (msg.t === 'older') {
    if (!selected || msg.agent !== selected.agent || msg.session !== selected.session) return;
    applyOlder(msg);
  } else if (msg.t === 'prompts') {
    if (!selected || msg.agent !== selected.agent || msg.session !== selected.session) return;
    applyPrompts(msg.prompts || []);
  } else if (msg.t === 'tasks') {
    if (!selected || msg.agent !== selected.agent || msg.session !== selected.session) return;
    applyTasks(msg.tasks);
  } else if (msg.t === 'subagents') {
    if (!selected || msg.agent !== selected.agent || msg.session !== selected.session) return;
    applySubagents(msg.subagents);
  } else if (msg.t === 'sub_history') {
    if (!selected || msg.agent !== selected.agent || msg.session !== selected.session) return;
    applySubHistory(msg);
  } else if (msg.t === 'favorites') {
    if (!selected || msg.agent !== selected.agent || msg.session !== selected.session) return;
    favorites = sortFavorites(Array.isArray(msg.items) ? msg.items : []);
    applyFavorites();
  } else if (msg.t === 'draft') {
    onRemoteDraft(msg.agent, msg.session, typeof msg.text === 'string' ? msg.text : '');
  } else if (msg.t === 'scroll') {
    onFeedPlace(msg);
  } else if (msg.t === 'folds') {
    if (!selected || msg.agent !== selected.agent || msg.session !== selected.session) return;
    applyFolds(msg.states);
  } else if (msg.t === 'schedules') {
    applySchedules(msg.agent, msg.session, msg.items);
  } else if (msg.t === 'commands') {
    const key = commandKey(msg.agent, msg.session);
    commandsAsked.delete(key);
    sessionCommands.set(key, Array.isArray(msg.commands) ? msg.commands : []);
    // Список уже открыт на «/»: подставляем пришедшие команды на место заглушки.
    if (selected && msg.agent === selected.agent && msg.session === selected.session) slash.refresh();
  } else if (msg.t === 'models') {
    const key = commandKey(msg.agent, msg.session);
    modelsAsked.delete(key);
    sessionModels.set(key, Array.isArray(msg.models) ? msg.models : []);
    // Окно выбора уже открыто и ждёт список.
    if (modelsSession && msg.agent === modelsSession.agent && msg.session === modelsSession.session) {
      renderModels();
    }
  } else if (msg.t === 'search') {
    onSearchResult(msg);
  } else if (msg.t === 'export_pdf') {
    onExportPdf(msg);
  } else if (msg.t === 'tool_models') {
    const key = launchModelAsks.get(msg.id);
    if (!key) return;
    launchModelAsks.delete(msg.id);
    launchModelCache.set(key, Array.isArray(msg.models) ? msg.models : []);
    // Недавние — тоже от агента: в подсказке они идут первыми.
    launchModelRecents.set(key, Array.isArray(msg.recents) ? msg.recents : []);
    // Окно запуска открыто на этой же паре компьютер + инструмент.
    if ($('launch').open && launchModelKey() === key) {
      // Подставленная из параметров модель могла исчезнуть из свежего списка.
      dropStaleLaunchModel();
      launchModelSuggest.refresh();
    }
    // Окно выбора модели открыто для перехода в этот инструмент.
    if (modelsHandoff && modelCacheKey(modelsHandoff.agent, modelsHandoff.tool) === key) {
      renderModels();
    }
    // Панель сессии подписывает провайдеров моделью из недавних.
    if (!$('session-menu').hidden) renderHeader();
  } else if (msg.t === 'launch_state') {
    const agent = launchPrefsAsks.get(msg.id);
    if (!agent) return;
    launchPrefsAsks.delete(msg.id);
    launchPrefs.set(agent, {
      tool: msg.tool || '',
      claude: msg.claude || '',
      opencode: msg.opencode || '',
      codex: msg.codex || '',
      dsh: msg.dsh || '',
    });
    onLaunchPrefs(agent);
  } else if (msg.t === 'dirs') {
    onDirsResult(msg);
  } else if (msg.t === 'files') {
    onFilesResult(msg);
  } else if (msg.t === 'branches') {
    onBranches(msg);
    onGitBranches(msg);
  } else if (msg.t === 'file_text') {
    onFileText(msg);
  } else if (msg.t === 'file_icons') {
    onFileIcons(msg);
  } else if (msg.t === 'commits') {
    onCommits(msg);
  } else if (msg.t === 'commit') {
    onCommit(msg);
  } else if (msg.t === 'cherry_pick') {
    onCherryPick(msg);
  } else if (msg.t === 'git_sync') {
    onGitSync(msg);
  } else if (msg.t === 'commit_diff') {
    onCommitDiff(msg);
  } else if (msg.t === 'terminal') {
    onTerminalOutput(msg);
  } else if (msg.t === 'commit_file') {
    onCommitFile(msg);
  } else if (msg.t === 'definition') {
    onDefinition(msg);
  } else if (msg.t === 'usages') {
    onUsages(msg);
  } else if (msg.t === 'result') {
    if (onPushResult(msg)) return;
    if (exportWaits.has(msg.id)) onExportPdf({ id: msg.id, error: msg.error || uiText('агент не ответил') });
    else if (launchId && msg.id === launchId) onLaunchResult(msg);
    else if (handoffId && msg.id === handoffId) onHandoffResult(msg);
    else if (spawnId && msg.id === spawnId) onSpawnResult(msg);
    else if (cancelQueuedId && msg.id === cancelQueuedId) onCancelQueuedResult(msg);
    else if (deleteId && msg.id === deleteId) onDeleteResult(msg);
    else if (closeIds.has(msg.id)) onCloseResult(msg);
    else if (renameIds.has(msg.id)) onRenameResult(msg);
    else if (moveIds.has(msg.id)) onMoveResult(msg);
    else if (interruptId && msg.id === interruptId) onInterruptResult(msg);
    else if (modelSet && msg.id === modelSet.id) onModelResult(msg);
    else if (promptReplyIds.has(msg.id)) onPromptResult(msg);
    else if (shot && msg.id === shot.id) shotError(msg.error || uiText('агент не ответил'));
    else if (voiceWait && msg.id === voiceWait.id) {
      endVoiceWait(uiFormat`Голосовой ввод: ${msg.error || uiText('агент не ответил')}`, true);
    }
    else if (attachWait && msg.id === attachWait.id) {
      attachQueue = [];
      endAttachWait(uiFormat`Вложение: ${msg.error || uiText('агент не ответил')}`, true);
    }
    else if (stagedSaves.has(msg.id)) stagedSaveError(msg.id, msg.error);
    else if (pasteWaits.has(msg.id)) {
      onPasteUploaded({ id: msg.id, error: msg.error || uiText('сервер не принял картинку') });
    }
    else if (sendIds.has(msg.id)) onSendResult(msg);
    else if (scheduleReqs.has(msg.id)) onScheduleResult(msg);
    else if (onTerminalError(msg.id, msg.error || uiText('агент не ответил'))) return;
    // Остальные ответы никто не ждёт: так приходит тихая подписка на push,
    // которую панель повторяет при каждом запуске. Подсказку на них не
    // показываем — раньше здесь стояло «Доставлено агенту.», и на телефоне
    // оно всплывало внизу списка сессий при старте.
    else if (!onFileTextError(msg.id, msg.error) && !onFilesError(msg.id, msg.error)) {
      if (!onBranchesError(msg.id) && !onGitBranchesError(msg.id)) {
        if (!onFileIconsError(msg.id)) {
          if (!onCommitsError(msg.id, msg.error)) {
            if (!onCommitError(msg.id, msg.error)) {
              if (!onCommitDiffError(msg.id, msg.error)) {
                if (!onCommitFileError(msg.id, msg.error)) {
                  if (!onDefinitionError(msg.id, msg.error)) {
                    if (!onUsagesError(msg.id, msg.error)) {
                      if (!onCherryPickError(msg.id, msg.error)) {
                        if (!onGitSyncError(msg.id, msg.error)) onDirsError(msg.id, msg.error);
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  } else if (msg.t === 'attach_ready') {
    onAttachReady(msg);
  } else if (msg.t === 'attach_progress') {
    onAttachProgress(msg);
  } else if (msg.t === 'attached') {
    onAttached(msg);
  } else if (msg.t === 'paste_uploaded') {
    onPasteUploaded(msg);
  } else if (msg.t === 'transcript') {
    onTranscript(msg);
  } else if (msg.t === 'screen') {
    onScreen(msg);
  } else if (msg.t === 'screens') {
    onScreens(msg);
  } else if (msg.t === 'share_link') {
    onShareLink(msg);
  } else if (msg.t === 'share_revoked') {
    onShareRevoked(msg);
  } else if (msg.t === 'share_status') {
    onShareStatus(msg);
  }
}
