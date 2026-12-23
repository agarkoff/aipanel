'use strict';

// Общее для всех частей панели: поиск элементов, сборка узлов, иконки,
// подписи состояний и всё состояние интерфейса. Остальные части — тоже
// обычные скрипты из `index.html`, поэтому видят его напрямую.


const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
};

// Элемент ленты без служебных последовательностей в тексте: вывод инструментов
// приходит из терминала с цветами и перерисовкой строк, а лента показывает
// текст (что именно снимается — `Highlight.plainText`).
const plainItem = (item) =>
  item && typeof item.text === 'string' ? { ...item, text: Highlight.plainText(item.text) } : item;

// Иконка из путей SVG: текстовый символ вроде «⏻» есть не во всех шрифтах,
// а в кружке ещё и стоит по метрикам шрифта, а не по центру — от шрифта к
// шрифту он съезжает по-разному (телефон и компьютер).
const SVG_NS = 'http://www.w3.org/2000/svg';
// Звезда избранного: залитая применяется и в шапке, и у сообщения.
const STAR = 'M8 2L9.5 6.1L13.9 6.3L10.5 9L11.6 13.2L8 10.8L4.4 13.2L5.5 9L2.1 6.3L6.5 6.1Z';

const icon = (paths) => {
  const svg = document.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', '0 0 16 16');
  svg.setAttribute('width', '15');
  svg.setAttribute('height', '15');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-width', '1.5');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('aria-hidden', 'true');
  for (const d of paths) {
    const path = document.createElementNS(SVG_NS, 'path');
    path.setAttribute('d', d);
    svg.append(path);
  }
  return svg;
};

// Где работает сессия. Путь сам по себе путает: агент может перевести сессию в
// worktree (`.claude/worktrees/…`, `~/.local/share/opencode/worktree/…`), и она
// выглядит как чужой каталог. Поэтому для git-каталога показываем репозиторий
// и ветку, а путь — в подсказке; для обычного каталога — его имя.
const baseName = (path) => String(path || '').replace(/[\\/]+$/, '').split(/[\\/]/).pop() || String(path || '');

// Коротко, для списка сессий: `ai-panel ⎇ refactor-master` или `Баланс`.
function placeLabel(s) {
  const r = s.repo;
  if (!r) return baseName(s.cwd);
  return r.branch ? `${r.name} ⎇ ${r.branch}` : r.name;
}

// Полностью, для шапки сессии: адрес репозитория вместо имени.
function placeFull(s) {
  const r = s.repo;
  if (!r) return s.cwd || '';
  const where = r.url || r.root || r.name;
  return r.branch ? `${where} ⎇ ${r.branch}` : where;
}

// Подсказка: настоящий каталог и, для worktree, основная копия.
function placeHint(s) {
  const r = s.repo;
  const lines = [s.cwd || ''];
  if (r && r.worktree) lines.push(uiFormat`worktree репозитория ${r.root || r.name}`);
  return lines.filter(Boolean).join('\n');
}

const STATUS = {
  busy: uiText('работает'),
  idle: uiText('ждёт ввода'),
  waiting: uiText('ждёт ответа'),
  // Ход закончился, а команда в фоне ещё идёт: Claude Code зовёт это `shell`,
  // но человеку можно писать — новое сообщение начнёт новый ход.
  shell: uiText('ждёт ввода'),
  stalled: uiText('принято, нет ответа'),
  stopped: uiText('не запущена'),
  ready: uiText('не активна'),
};
// Как состояние выглядит в интерфейсе: `shell` — ход закончился, а фоновая
// команда ещё идёт; человеку можно писать, и плашка у неё как у `idle`.
const STATUS_LOOK = { shell: 'idle' };

function statusLook(status) {
  return STATUS_LOOK[status] || status;
}
// Подсказки к состояниям, в которых окно выглядит зависшим, хотя сессия занята.
const STALLED_HINT =
  uiText('opencode принял сообщение, но ещё не начал ответ. «Прервать» остановит ход и растолкает очередь.');
// Подсказки только про необычную доставку. Обычные случаи (открытый терминал,
// API opencode) очевидны по самой сессии и строку не занимают.
const DELIVERY = {
  window: uiText('Сессия не открыта: на компьютере откроется окно консоли с этой сессией, сообщение уйдёт в него первым запросом.'),
  headless: uiText('Сессия не открыта: сообщение выполнит фоновый процесс claude -p --resume в каталоге сессии.'),
  none: uiText('Отправка в эту сессию недоступна на этой платформе.'),
};

// Сессия встала из-за исчерпанного лимита: она тоже «ждёт ответа» в реестре
// инструмента, но вопрос к человеку не в этом — продолжать нечем до сброса.
const LIMIT_STATUS = uiText('ждёт сброса лимита');

// Названия инструментов и порядок переключения при продолжении сессии в
// другом инструменте. Панель показывает только те инструменты, что агент
// назвал в `Hello` доступными на своей машине. Старый агент списка не
// присылает (`tools` нет) — тогда остаётся прежний полный набор.
const TOOL_NAMES = { claude: 'Claude Code', opencode: 'opencode', codex: 'Codex', dsh: 'DSH' };
const TOOL_ORDER = ['claude', 'opencode', 'codex', 'dsh'];

function toolName(tool) {
  return TOOL_NAMES[tool] || tool;
}

function agentTools(agent) {
  if (!agent || !Array.isArray(agent.tools)) return TOOL_ORDER;
  return TOOL_ORDER.filter((tool) => agent.tools.includes(tool));
}

// Тратит ли сессия лимит инструмента: у opencode он относится только к моделям
// подписки OpenCode Go, остальные модели её не расходуют. У Claude Code — всегда.
function limitApplies(session) {
  return session.tool !== 'opencode' || (session.model || '').startsWith('opencode-go/');
}

// Лимиты, которые тратит эта сессия. Пустой список — либо не её лимит, либо
// данных ещё нет.
function sessionLimits(agent, session) {
  if (!limitApplies(session)) return [];
  return (agent && agent.limits ? agent.limits : []).filter((l) => l.tool === session.tool);
}

// Лимит выбран до нуля: сессия стоит не потому, что ждёт ответа, а потому что
// инструменту нечем отвечать до сброса. Окно, чей сброс уже прошёл, агент сам
// показывает полным (`refresh_expired`), поэтому `left === 0` не устаревает.
function limitOut(agent, session) {
  if (!agent || !agent.online) return false;
  // Работающая сессия тратит лимит прямо сейчас, значит, он не выбран до нуля.
  // Данные об остатке могли устареть: аккаунт сменили в консоли инструмента, а
  // агент ещё не успел перепроверить — он опрашивает лимиты раз в три минуты.
  if (session.status === 'busy') return false;
  return sessionLimits(agent, session).some((l) => (l.meters || []).some((m) => m.left === 0));
}

// Минимальная версия агента, которую поддерживает панель: ниже — просим
// обновиться. Из-за этого панель не отказывает в работе целиком: все команды,
// которыми она пользуется, есть у агента 24, поэтому более ранний агент просто
// делает то, что умеет, а не молчит.
const AGENT_MIN = [25, 16];

// Версия агента ниже минимальной: `major.minor` у него старше `AGENT_MIN`.
function agentOutdated(version) {
  const [major, minor] = String(version || '').split('.').map(Number);
  if (!Number.isFinite(major)) return false;
  return major < AGENT_MIN[0] || (major === AGENT_MIN[0] && minor < AGENT_MIN[1]);
}

let ws = null;
let agents = [];
let selected = null; // { agent, session }
let lastViewed = null; // последняя открытая сессия: остаётся подсвеченной в списке после выхода
let cmdSeq = 0;
const nodes = new Map(); // id элемента ленты -> DOM-узел

// Закреп в шапке ленты: показываем последнее своё сообщение, по нажатию переходим
// к нему, а закреп переключается на предыдущее своё — как в Telegram. При обычной
// прокрутке закреп сам следует за лентой.
let pinIdx = -1; // индекс своего сообщения в ленте, на который ведёт закреп
let pinNewestId = ''; // id самого нового своего сообщения при прошлой отрисовке
// Пока закреп везёт ленту к сообщению, прокрутка не должна переключать закреп:
// после нажатия он уже показывает следующее сообщение, как в Telegram.
let pinJumping = false;
let pinJumpTimer = null;
// Нажатие на самый старый закреп догружает ранние сообщения: здесь — узел, до
// которого нажали, и сколько страниц подряд уже запрошено ради этого. Как только
// в догруженном появится предыдущее своё сообщение, лента поедет к нему.
let pinOlderFrom = null;
let pinOlderPages = 0;
let flashId = ''; // id сообщения, к которому сейчас подсвечен переход
let flashTimer = null;
// Пока идёт переход по закрепу, авто-прилипание к концу ленты выключено:
// иначе первый же ответ агента вернул бы ленту вниз, не дав дочитать сообщение.
let scrollHoldUntil = 0;
// Следует ли лента за концом: новый текст прилипает к низу, только пока человек
// там и сам не отвёл ленту. Включается и выключается прокруткой самого читателя
// (см. `placeAtEnd` в app.paging.js) — иначе небольшой прокрутки вверх, чтобы
// перечитать последние строки, хватало, чтобы следующий кусок ответа вернул
// ленту в самый конец.
let followEnd = true;

// Место чтения хранится у агента (`scroll.json`), а не в браузере: сессия
// открывается там, где её читали, — по ссылке, после перезапуска панели и с
// другого устройства. Здесь — то, что панель ждёт от агента и не успела
// отправить ему обратно.
let feedRestore = null; // { key, pos, ready, tries, timer } — ставим место чтения
let feedSaveTimer = null;
// Надпись «Загрузка ленты» показывается не сразу: лента обычно приходит за доли
// секунды, и надпись успевала только мелькнуть при входе в сессию.
let feedWaitTimer = null;
const FEED_WAIT = 300;
let feedSentPlace = ''; // подпись последнего отправленного положения
let listRestore = null; // место списка от агента, ещё не применённое
let listPlaceTs = 0; // время записи этого места: более старое не возвращаем
// Список уже двигал сам читатель: с этого момента его место главнее записи,
// которую присылают агенты (она всегда отстаёт на время сохранения).
let listTouched = false;
let listSaveTimer = null;
let listSentPlace = '';

// Ранние сообщения: агент присылает только последние, остальные — по кнопке в
// начале ленты. Здесь её состояние: запрос отправлен, ответа ещё нет; есть ли
// что грузить дальше; страховка на случай, если агент не ответил.
let olderPending = false;
let olderMore = true;
let olderTimer = null;
// Ссылку на кнопку держим сами: очистка ленты выбрасывает её из документа, и
// поиск по id после этого её уже не находит.
const olderBtn = $('older');

// Запуск новой сессии: id команды, её параметры и ожидаемая сессия.
let launchId = null;
let launchRequest = null;
let pendingLaunch = null;
// Начало ошибки агента «такого каталога нет» (`crates/agent/src/util.rs`,
// `DIR_MISSING`): по нему панель предлагает создать каталог и повторить запуск.
const DIR_MISSING = 'каталог не найден: ';
// Запуск, который ждёт ответа на вопрос о создании каталога.
let mkdirRequest = null;
// Модели для окна «Новая сессия» и выбора модели при переходе: список по
// «компьютер + инструмент».
const launchModelCache = new Map();
const launchModelAsks = new Map(); // id команды -> пара «компьютер + инструмент»
// Недавние модели для подсказки, по той же паре: их помнит агент (`launch.json`),
// поэтому подсказка одинакова во всех браузерах и на телефоне.
const launchModelRecents = new Map();
// Параметры окна «Новая сессия», сохранённые на машине агента: последний
// инструмент и модель каждого. Ключ — имя компьютера, значение — { tool,
// claude, opencode }. В браузере их нет: на телефоне открытой сессии не бывает,
// и взять инструмент было бы неоткуда.
const launchPrefs = new Map();
const launchPrefsAsks = new Map(); // id команды -> компьютер: ждём ответ агента
// Продолжение сессии в другом инструменте: id команды и её параметры.
let handoffId = null;
let handoffRequest = null;
// Копия сессии из выделенного текста: id команды, её параметры и копия,
// которой ещё нет в списке сессий.
let spawnId = null;
let spawnRequest = null;
let pendingSpawn = null;
// Сессия, для которой открыта панель под стрелкой: при переходе к другой панель закрывается.
let menuKey = null;
let copyIdTimer = null;
// Избранное открытой сессии. Список хранит агент (`favorites.json` в его
// каталоге), поэтому звёзды и плашка в шапке одинаковы во всех браузерах.
let favorites = []; // [{ id, ts, role, text }] в порядке времени сообщения
const favButtons = new Map(); // id элемента ленты -> звезда в его строке
let cancelQueuedId = null;
// Удаление сессии: id команды и удаляемая сессия. Диалог остаётся открытым,
// пока агент не ответит, чтобы ошибку было видно.
let deleteId = null;
let deleteRequest = null;
// Закрытие консоли сессии без подтверждения: id команд, ожидающих ответа.
const closeIds = new Set();
// Переименование сессии: id команд, ожидающих ответа агента.
const renameIds = new Set();
// Прерывание хода: id команды, чтобы показать результат именно для неё.
let interruptId = null;
// Отправленные сообщения: id команды -> «агент\nсессия». Ответ агента —
// «Доставлено агенту.» — относится к своему чату и в списке сессий не нужен.
const sendIds = new Map();
// Картинки из буфера обмена, ещё не отправленные: миниатюры над полем ввода.
// Сами байты уже на сервере (см. app.composer.js), здесь — только состояние
// миниатюры и ключ, по которому сервер её знает.
let pendingImages = [];
// Запросы opencode, ожидающие ответа: разрешения и формы с вариантами.
let promptSig = '';
let promptUid = 0;
const promptState = new Map(); // id запроса -> значения полей
const promptControls = new Map(); // id запроса -> Map(ключ поля -> элемент)
const promptTabs = new Map(); // id запроса -> вкладки формы с вопросами
const promptCards = new Map(); // id запроса -> карточка в DOM
const promptSending = new Set(); // id запросов, ответ на которые отправляется
const promptReplyIds = new Map(); // id команды -> id запроса
// Каталоги, показанные в подсказках для текущего выбранного компьютера.
let launchDirCache = { agent: '', dirs: [] };

// Команды сессий (`/init`, `/clear`) для списка, который открывается по `/`:
// ключ — «агент\nсессия». Список присылает агент, он же выполняет команду.
const sessionCommands = new Map();
// Когда команды уже запрошены: чтобы не спрашивать агента на каждое нажатие.
const commandsAsked = new Map();
// Модели сессий opencode для окна выбора в `/models`.
const sessionModels = new Map();
const modelsAsked = new Map();
// Для какой сессии открыто окно выбора модели и что в нём показано.
let modelsSession = null; // { agent, session, current }
// Окно моделей в режиме продолжения: { agent, tool, cwd, session }. Выбранная
// модель сразу запускает переход, поэтому два режима не открываются вместе.
let modelsHandoff = null;
// Отправленная смена модели: id команды и подпись выбранной модели.
let modelSet = null;

// История запросов для стрелок вверх/вниз в поле ввода.
// Основной источник — лента сессии, поэтому в историю попадают и сообщения,
// отправленные из окна консоли или с другого устройства.
const feedRequests = new Map(); // id элемента ленты -> текст запроса
// Вызов инструмента, к которому относится результат: по нему видно, что за
// вывод (файл из Read, команда Bash) и как его подсветить.
const toolCalls = new Map(); // id вызова -> элемент ленты tool_use
const resultCalls = new Map(); // id результата -> элемент ленты tool_use
let pendingCalls = []; // вызовы Claude Code, результата которых ещё не было
// Время вызова инструмента: начало — отметка строки вызова, конец — отметка
// строки результата. По ним лента считает, сколько шла команда.
const callTimes = new Map(); // id вызова -> { start, end }

// Подагенты открытой сессии. Их вызовы — карточки в ленте (`kind: "subagent"`),
// а лента выбранного подагента открывается панелью поверх ленты сессии.
let subagents = []; // [{ id, title, agent, running, started_at, ended_at, turn }]
let subDrawer = ''; // id подагента в открытой панели, '' — панель закрыта
// Прокрутка и раскрытые вызовы по подагентам: панель собирается заново из кэша,
// и место чтения должно сохраниться. Ключ — id подагента.
const subScroll = new Map();
const subOpen = new Map();
const subNodes = new Map(); // id элемента ленты подагента -> DOM-узел
// Карточки ленты: по id элемента находит сам элемент, чтобы обновлять статус,
// не пересобирая ленту.
const cardItems = new Map();
// Отправленные из этого браузера, но ещё не пришедшие в ленту.
const sentRequests = new Map(); // "агент\nсессия" -> [текст, ...]
// Недописанный текст по сессиям: у каждой свой черновик, поэтому переключение
// между сессиями его не теряет и не показывает чужой текст. Хранится у агента,
// поэтому черновик общий для всех устройств.
const drafts = new Map(); // "агент\nсессия" -> текст в поле
// Что уже сохранено у агента: по нему не отправляется повторно то же самое и
// узнаётся наше же эхо. Ключ тот же.
const draftSaved = new Map();
let histPos = 0; // 0 — черновик, 1 — последний запрос, 2 — предыдущий…
let histDraft = ''; // что было в поле до начала просмотра истории
