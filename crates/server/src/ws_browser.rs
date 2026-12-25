//! Подключение браузера: команды панели уходят агенту, ответы агента
//! возвращаются тому браузеру, который их ждёт.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use aipanel_proto::{
    FoldState, PushSub, ScrollPos, ServerMsg, MAX_ATTACH_BYTES, MAX_ATTACH_CHUNK_BYTES,
    MAX_AUDIO_BYTES, MAX_DRAFT_TEXT, MAX_FAVORITE_TEXT, MAX_ITEM_ID, MAX_PASTE_BYTES,
    MAX_PROJECT_KEY, MAX_PUSH_SUBS, MAX_SCHEDULE_TEXT, MAX_SEARCH_QUERY, MAX_TEXT,
};
use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;

use crate::{
    auth::{header_str, origin_ok},
    push,
    ws_agent::{safe_id, valid_name},
    App, BrowserEntry, CachedPlace, Inner, Pending, StagedSend, TerminalWait, Upload, DEAD_AFTER,
    PING_EVERY,
};

pub(crate) const MAX_PROMPTS: usize = 50;
pub(crate) const MAX_COMMANDS: usize = 200;
pub(crate) const MAX_MODELS: usize = 600;
pub(crate) const MAX_DIRS: usize = 2000;
pub(crate) const MAX_ANSWER: usize = 64_000;
/// Наибольшая длина имени вложения: имя файла в системе и так короче, а путь
/// агент всё равно строит сам по безопасным символам.
pub(crate) const MAX_ATTACH_NAME: usize = 255;
// ---------------------------------------------------------------- браузер

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(crate) enum BrowserMsg {
    Watch {
        agent: String,
        session: String,
    },
    Unwatch,
    /// Проверка, что соединение живо: сервер отвечает `pong`. Панель спрашивает
    /// после возврата в окно — пока вкладка была в фоне, сокет мог умереть без
    /// ведома браузера (см. `probeConn` в `app.boot.js`).
    Ping,
    /// Догрузить более ранние сообщения ленты: агент ответит `older`.
    Older {
        agent: String,
        session: String,
    },
    /// Открыть ленту подагента `sub` вместо основной ленты сессии; агент будет
    /// присылать её, пока вкладка открыта.
    WatchSub {
        agent: String,
        session: String,
        sub: String,
    },
    /// Лента подагента больше не нужна: ушли в основную ленту или закрыли вкладку.
    UnwatchSub {
        agent: String,
        session: String,
        sub: String,
    },
    Send {
        id: String,
        agent: String,
        session: String,
        text: String,
    },
    Interrupt {
        id: String,
        agent: String,
        session: String,
    },
    Start {
        id: String,
        agent: String,
        tool: String,
        cwd: String,
        #[serde(default)]
        model: String,
        /// Разрешение создать каталог, которого ещё нет на машине агента.
        #[serde(default)]
        create: bool,
    },
    Handoff {
        id: String,
        agent: String,
        session: String,
        tool: String,
        /// Модель, выбранная в панели; пусто — модель инструмента по умолчанию.
        #[serde(default)]
        model: String,
    },
    /// Копия сессии с выделенным текстом в поле ввода. `until` — id элемента
    /// ленты, по который включительно нужна переписка; пусто — вся сессия.
    Spawn {
        id: String,
        agent: String,
        session: String,
        text: String,
        #[serde(default)]
        until: Option<String>,
    },
    CancelQueued {
        id: String,
        agent: String,
        session: String,
        queue: String,
    },
    Delete {
        id: String,
        agent: String,
        session: String,
        #[serde(default)]
        close: bool,
    },
    /// Закрыть окно консоли сессии, ничего не удаляя.
    Close {
        id: String,
        agent: String,
        session: String,
    },
    /// Переименовать сессию: имя меняется у самого инструмента, а не только в панели.
    Rename {
        id: String,
        agent: String,
        session: String,
        title: String,
    },
    /// Переместить сессию в другой каталог: у opencode меняется её проект и
    /// `location.directory`, Claude Code ответит ошибкой.
    Move {
        id: String,
        agent: String,
        session: String,
        cwd: String,
    },
    /// Попросить у агента команды сессии для списка, который открывается по `/`.
    Commands {
        agent: String,
        session: String,
    },
    /// Найти `q` в тексте всех сессий агента. Ответ приходит тому браузеру,
    /// который спросил: `search` с совпадениями.
    Search {
        id: String,
        agent: String,
        q: String,
    },
    /// Попросить у агента модели для окна «Новая сессия».
    ToolModels {
        id: String,
        agent: String,
        tool: String,
        cwd: String,
    },
    /// Попросить у агента сохранённые параметры окна «Новая сессия»:
    /// последний инструмент и модель каждого инструмента.
    LaunchState {
        id: String,
        agent: String,
    },
    /// Попросить у агента содержимое каталога для окна «Новая сессия».
    /// Пустой `path` — корни дерева.
    Dirs {
        id: String,
        agent: String,
        path: String,
    },
    /// Попросить у агента модели сессии для окна выбора в `/models`.
    Models {
        agent: String,
        session: String,
    },
    /// Переключить сессию на модель `provider`/`model`.
    SetModel {
        id: String,
        agent: String,
        session: String,
        provider: String,
        model: String,
    },
    PromptReply {
        id: String,
        agent: String,
        session: String,
        prompt: String,
        kind: String,
        #[serde(default)]
        decision: String,
        #[serde(default)]
        answer: serde_json::Value,
        #[serde(default)]
        message: String,
        #[serde(default)]
        cancel: bool,
    },
    /// Снять экраны машины агента: в ответ придут `screen` на каждый экран и
    /// `screens` в конце.
    Screens {
        id: String,
        agent: String,
    },
    /// Попросить у агента избранные сообщения сессии: они хранятся у него.
    Favorites {
        agent: String,
        session: String,
    },
    /// Добавить сообщение `item` в избранное сессии (`on`) или убрать оттуда.
    Favorite {
        agent: String,
        session: String,
        item: String,
        on: bool,
        #[serde(default)]
        ts: i64,
        role: String,
        #[serde(default)]
        text: String,
        /// Фрагмент: из какого сообщения выделен текст.
        #[serde(default)]
        of: String,
    },
    /// Подписать это устройство на push-уведомления: подписка из браузера.
    PushSubscribe {
        id: String,
        sub: PushSub,
    },
    /// Отписать устройство с адресом подписки `endpoint`.
    PushUnsubscribe {
        id: String,
        endpoint: String,
    },
    /// Сохранить недописанный текст сессии: он живёт у агента, поэтому черновик
    /// один на все устройства. Пустой `text` — черновика нет.
    Draft {
        agent: String,
        session: String,
        text: String,
    },
    /// Попросить отложенные сообщения сессии: они живут у агента и приходят
    /// ответом `AgentMsg::Schedules`.
    Schedules {
        agent: String,
        session: String,
    },
    /// Отложить сообщение `text` в сессию `session`: `kind` — `time` (отправить
    /// в `at`, мс с эпохи Unix) или `turn` (после конца текущего хода).
    ScheduleAdd {
        id: String,
        agent: String,
        session: String,
        text: String,
        kind: String,
        #[serde(default)]
        at: i64,
    },
    /// Убрать отложенное сообщение `schedule` сессии `session`.
    ScheduleDelete {
        id: String,
        agent: String,
        session: String,
        schedule: String,
    },
    /// Отправить отложенное сообщение `schedule` сессии `session` сейчас.
    ScheduleNow {
        id: String,
        agent: String,
        session: String,
        schedule: String,
    },
    /// Прислать сохранённое место чтения ленты сессии: оно хранится у агента,
    /// чтобы по ссылке открывалось то место, где её читали.
    Scroll {
        id: String,
        agent: String,
        session: String,
    },
    /// Запомнить место чтения ленты сессии на машине агента.
    ScrollSet {
        agent: String,
        session: String,
        pos: ScrollPos,
    },
    /// Запомнить свёрнутые размышления ленты сессии на машине агента: они
    /// хранятся у него, поэтому свёрнутость одна на все устройства.
    FoldsSet {
        agent: String,
        session: String,
        #[serde(default)]
        states: Vec<FoldState>,
    },
    /// Запомнить место прокрутки списка сессий. Списка нет ни у одной сессии,
    /// поэтому сообщение уходит всем агентам пользователя: последнее место
    /// должно пережить перезапуск сервера, а диск есть только у них.
    ListScroll {
        pos: ScrollPos,
    },
    /// Запомнить ширину списка сессий. Списка нет ни у одной сессии, и он один
    /// на всех агентов пользователя, поэтому ширина уходит всем им: диск есть
    /// только у агентов, и после перезапуска сервера её должен отдать любой из
    /// них. `width` 0 — ширина по умолчанию.
    ListWidth {
        width: u32,
    },
    Language { language: aipanel_proto::UiLanguage },
    /// Закрепить сессию (`on`) или открепить её. Список хранится у агента.
    PinSession {
        agent: String,
        session: String,
        on: bool,
    },
    /// Свернуть проект (`on`) или раскрыть его. Ключ проекта считает панель:
    /// `repo:<адрес>` или `dir:<путь>`.
    CollapseProject {
        agent: String,
        project: String,
        on: bool,
    },
    /// Свернуть копии сессии (`on`) или раскрыть их.
    CollapseSession {
        agent: String,
        session: String,
        on: bool,
    },
    /// Распознать голосовую запись `audio` (base64). Распознаёт агент на машине,
    /// где идёт сессия: сервер только передаёт запись, ничего не считая.
    Transcribe {
        id: String,
        agent: String,
        audio: String,
    },
    /// Собрать PDF одного сообщения через LaTeX на машине агента. Сервер только
    /// передаёт исходный Markdown и возвращает готовый файл тому же браузеру.
    ExportPdf {
        id: String,
        agent: String,
        text: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        role: String,
        #[serde(default)]
        when: String,
    },
    /// Сохранить вложение в каталог сессии `session`: файл `name` размером
    /// `size` байт идёт частями — `AttachChunk`, пока не придёт `AttachEnd`.
    /// Сохраняет агент на машине сессии, а панель получает обратно
    /// относительный путь и вставляет его в поле ввода.
    AttachBegin {
        id: String,
        agent: String,
        session: String,
        name: String,
        size: u64,
    },
    /// Очередная часть вложения: `seq` с нуля, `data` — base64.
    AttachChunk {
        id: String,
        seq: u64,
        data: String,
    },
    /// Частей больше не будет.
    AttachEnd {
        id: String,
    },
    /// Вложение отменено: браузер закрыли или передача сорвалась.
    AttachCancel {
        id: String,
    },
    /// Картинка из буфера обмена: `data` — байты в base64. Сервер хранит их в
    /// памяти и отвечает `paste_uploaded` с ключом `staged`. Файл в каталоге
    /// проекта появится только при отправке (`attach_staged`), а до этого
    /// панель показывает миниатюру.
    Paste {
        id: String,
        agent: String,
        session: String,
        name: String,
        data: String,
    },
    /// Картинку убрали из поля ввода: её байты в памяти сервера больше не нужны.
    PasteDrop {
        staged: String,
    },
    /// Записать загруженную картинку `staged` в каталог проекта. Части к агенту
    /// шлёт сервер: байты уже здесь, повторно их гонять через браузер незачем.
    AttachStaged {
        id: String,
        agent: String,
        session: String,
        staged: String,
    },
    /// Открыть (`open`) или закрыть правую панель файлов, закрепить её
    /// (`pinned`) и задать ширину у сессии `session` (`width`, 0 — по
    /// умолчанию). Состояние хранится у агента: его видят все браузеры.
    FilesStateSet {
        open: bool,
        pinned: bool,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        session: String,
    },
    /// Содержимое папки `path` проекта сессии `session`: и папки, и файлы.
    /// Ответ — `files` с записями дерева.
    Files {
        id: String,
        agent: String,
        session: String,
        path: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        rev: String,
    },
    /// Ветки репозитория сессии и адрес `origin` для выбора ветки в панели
    /// файлов. Ответ — `branches`.
    Branches {
        id: String,
        agent: String,
        session: String,
    },
    /// Текст файла `path` проекта сессии `session` для вкладки панели.
    /// Ответ — `file_text`.
    ReadFile {
        id: String,
        agent: String,
        session: String,
        path: String,
    },
    /// Системные значки типов файлов `keys` с машины агента. Ответ — `file_icons`;
    /// панель кеширует их и повторно не спрашивает.
    FileIcons {
        id: String,
        agent: String,
        keys: Vec<String>,
    },
    /// История коммитов репозитория сессии `session` для нижней панели Git.
    /// `limit` — сколько за раз, `skip` — сколько новых пропустить: так панель
    /// докручивает историю порциями. `query`, `branch`, `user` и `since`/`until`
    /// — фильтры поиска. Ответ — `commits`.
    Commits {
        id: String,
        agent: String,
        session: String,
        #[serde(default)]
        limit: u32,
        #[serde(default)]
        skip: u32,
        #[serde(default)]
        query: String,
        #[serde(default)]
        regex: bool,
        #[serde(default)]
        case_sensitive: bool,
        #[serde(default)]
        branch: String,
        #[serde(default)]
        user: String,
        #[serde(default)]
        since: i64,
        #[serde(default)]
        until: i64,
    },
    /// Перенести коммит `hash` в текущую ветку (cherry-pick). Ответ — `result`.
    CherryPick {
        id: String,
        agent: String,
        session: String,
        hash: String,
    },
    /// Сверить ветку сессии с upstream и выполнить `action`. Ответ — `git_sync`
    /// с новыми `ahead`/`behind`/`dirty`.
    GitSync {
        id: String,
        agent: String,
        session: String,
        action: aipanel_proto::GitSyncAction,
        /// `fetch` по кнопке: не ждать трёхминутного шага.
        #[serde(default)]
        force: bool,
    },
    /// Подробности коммита `hash` для панели справа от истории. `base` —
    /// родитель самого старого коммита, когда выбрано несколько: тогда `hash` —
    /// последний по дате из них, а подробности — общий дифф выбора. Ответ —
    /// `commit`.
    Commit {
        id: String,
        agent: String,
        session: String,
        hash: String,
        #[serde(default)]
        base: String,
    },
    /// Патч файла `path` (и прежнего `orig` у переименования) из коммита `hash`
    /// для вкладки диффа; `base` — начало диапазона у общего диффа нескольких
    /// коммитов. Ответ — `commit_diff`.
    CommitDiff {
        id: String,
        agent: String,
        session: String,
        hash: String,
        #[serde(default)]
        base: String,
        path: String,
        #[serde(default)]
        orig: String,
    },
    /// Найти определение символа `name`, на который нажали в файле `path` —
    /// для перехода к объявлению. `commit` — версия файла (клик по диффу), пусто
    /// — рабочая копия. Ответ — `definition`.
    Definition {
        id: String,
        agent: String,
        session: String,
        path: String,
        name: String,
        #[serde(default)]
        line: u32,
        #[serde(default)]
        column: u32,
        #[serde(default)]
        member: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        commit: String,
    },
    /// Найти все использования символа `name` из файла `path` — для панели
    /// результатов поиска. `commit` — версия файла (запрос из диффа), пусто —
    /// рабочая копия. Ответ — `usages`.
    Usages {
        id: String,
        agent: String,
        session: String,
        path: String,
        name: String,
        #[serde(default)]
        line: u32,
        #[serde(default)]
        column: u32,
        #[serde(default)]
        member: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        commit: String,
    },
    /// Содержимое файла `path` в коммите `hash` — для вкладки файла из диффа.
    /// Ответ — `commit_file`.
    CommitFile {
        id: String,
        agent: String,
        session: String,
        hash: String,
        path: String,
    },
    /// Открыть (`open`) или закрыть нижнюю панель Git у сессии `session`,
    /// задать ширину панели подробностей (`width`, 0 — по умолчанию) и высоту
    /// самой панели (`height`, 0 — по умолчанию). Размер запоминается за
    /// сессией. Состояние хранится у агента, поэтому у каждой сессии своя
    /// панель во всех браузерах.
    GitStateSet {
        session: String,
        open: bool,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        #[serde(default)]
        queries: Vec<String>,
    },
    /// Открыть (`open`) или закрыть нижнюю панель терминала у сессии `session`,
    /// задать её высоту (`height`, 0 — по умолчанию) и флажок «под
    /// администратором». Состояние хранится у агента.
    TerminalStateSet {
        session: String,
        open: bool,
        #[serde(default)]
        height: u32,
        #[serde(default)]
        admin: bool,
    },
    /// Выполнить команду `command` в каталоге сессии `session`, `admin` — от
    /// имени администратора. Вывод придёт несколькими сообщениями `terminal`.
    TerminalRun {
        id: String,
        agent: String,
        session: String,
        command: String,
        #[serde(default)]
        admin: bool,
    },
    /// Остановить команду `id`, запущенную ранее в браузере.
    TerminalStop {
        agent: String,
        id: String,
    },
    /// Создать новую ссылку только для чтения на ленту сессии `session`.
    /// Прежняя ссылка этой сессии перестаёт работать. Ответ — `share_link`.
    ShareCreate {
        id: String,
        agent: String,
        session: String,
    },
    /// Отозвать все ссылки на просмотр сессии `session`.
    /// Ответ — `share_revoked`.
    ShareRevoke {
        id: String,
        agent: String,
        session: String,
    },
    /// Спросить, есть ли у сессии `session` действующая ссылка на просмотр.
    /// Ответ — `share_status`: по нему панель показывает «Отозвать» только
    /// тогда, когда отзывать действительно есть что.
    ShareStatus {
        id: String,
        agent: String,
        session: String,
    },
}

/// Сколько сообщений просить для первой страницы: телефону — меньше.
fn feed_page(mobile: bool) -> usize {
    if mobile {
        aipanel_proto::PHONE_FEED_PAGE
    } else {
        0
    }
}

/// Телефон ли это — по User-Agent. Планшет с «Mobile» тоже считается: страница
/// поменьше ему не мешает.
fn is_mobile(ua: &str) -> bool {
    let ua = ua.to_ascii_lowercase();
    ua.contains("mobile") || ua.contains("android") || ua.contains("iphone")
}

#[derive(Deserialize)]
pub(crate) struct WsQuery {
    /// Токен ссылки на просмотр: вход без cookie, только чтение одной сессии.
    #[serde(default)]
    share: Option<String>,
}

pub(crate) async fn browser_ws(
    State(app): State<Arc<App>>,
    Query(query): Query<WsQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let (owner, session, bind) = if let Some(token) = query.share.as_deref() {
        if !origin_ok(&headers) {
            return StatusCode::FORBIDDEN.into_response();
        }
        let bind = {
            let mut inner = app.lock();
            crate::share::lookup(&mut inner, token)
        };
        let Some(bind) = bind else {
            return (
                StatusCode::NOT_FOUND,
                "ссылка недействительна или срок её действия истёк",
            )
                .into_response();
        };
        (bind.owner.clone(), String::new(), Some(bind))
    } else {
        let Some((owner, session)) = app.authed_session(&headers) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if !origin_ok(&headers) {
            return StatusCode::FORBIDDEN.into_response();
        }
        // Адрес панели — контакт VAPID по умолчанию: Apple требует настоящий.
        // Браузер по ссылке состояние сервера менять не должен.
        if let Some(origin) =
            header_str(&headers, "origin").filter(|o| o.starts_with("https://") && o.len() <= 200)
        {
            app.lock().origin = Some(origin.to_owned());
        }
        (owner, session, None)
    };
    // Устройство нужно в логе: по нему видно, с телефона или с компьютера
    // оборвалась связь (см. `client disconnected`).
    let mobile = header_str(&headers, "user-agent").is_some_and(is_mobile);
    let device = header_str(&headers, "user-agent")
        .map(|ua| ua.chars().take(80).collect::<String>().trim().to_owned())
        .filter(|ua| !ua.is_empty())
        .unwrap_or_else(|| "unknown".into());
    // Голосовая запись и части вложения приходят в base64: 1,2 МБ звука — это
    // 1,6 МБ строки, часть вложения — 1,4 МБ. Вложение идёт частями, поэтому
    // предел сообщения остаётся прежним. Остальные команды браузера много
    // меньше, свой предел у каждой из них есть в обработчике. Браузеру по
    // ссылке входящие команды вовсе не нужны больше пары сотен байт.
    let share = bind.is_some();
    ws.max_message_size(if share { 4 << 10 } else { 8 << 20 })
        .on_upgrade(move |socket| browser_conn(app, owner, session, device, mobile, bind, socket))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn browser_conn(
    app: Arc<App>,
    owner: String,
    session: String,
    device: String,
    mobile: bool,
    bind: Option<crate::share::ShareBind>,
    socket: WebSocket,
) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::channel::<String>(512);
    let started = Instant::now();
    let log_who = if bind.is_some() {
        "guest".to_owned()
    } else {
        owner.clone()
    };
    eprintln!("client connected: {log_who} ({device})");
    let id = {
        let mut inner = app.lock();
        let id = inner.id();
        if let Some(bind) = &bind {
            // Ссылка открывает только одну ленту: подписку на неё оформляем
            // сразу, а список агентов и остальное состояние не отправляем.
            let page = feed_page(mobile);
            if let Some(cached) = inner.cached_feed(&bind.owner, &bind.agent, &bind.session, page) {
                let _ = tx.try_send(cached);
            }
            inner.browsers.insert(
                id,
                BrowserEntry {
                    tx,
                    owner: bind.owner.clone(),
                    watching: Some((bind.agent.clone(), bind.session.clone())),
                    sub: None,
                },
            );
            inner.share_browsers.insert(id, bind.key.clone());
            if mobile {
                inner.mobile_browsers.insert(id);
            }
            inner.to_agent(
                &bind.owner,
                &bind.agent,
                ServerMsg::Watch {
                    session: bind.session.clone(),
                    page,
                },
            );
        } else {
            let _ = tx.try_send(inner.agents_json(&owner));
            inner.browsers.insert(
                id,
                BrowserEntry {
                    tx,
                    // Имя владельца остаётся и для строк лога о подключении.
                    owner: owner.clone(),
                    watching: None,
                    sub: None,
                },
            );
            inner.browser_sessions.insert(id, session);
            if mobile {
                inner.mobile_browsers.insert(id);
            }
        }
        id
    };

    let mut ping = tokio::time::interval(PING_EVERY);
    let mut last_rx = Instant::now();
    // Ограничение темпа команд браузера по ссылке: открытый всем, кто знает
    // ссылку, сокет не должен заставлять агента перечитывать ленту в цикле.
    let mut share_budget = 8u32;
    let mut share_window = Instant::now();
    // Почему закрылось соединение: без этого в логе не отличить телефон,
    // потерявший сеть, от перезапуска панели.
    let reason = loop {
        tokio::select! {
            m = stream.next() => match m {
                Some(Ok(Message::Text(t))) => {
                    last_rx = Instant::now();
                    let accept = if bind.is_some() {
                        if share_window.elapsed() >= Duration::from_secs(1) {
                            share_window = Instant::now();
                            share_budget = 8;
                        }
                        if share_budget == 0 {
                            false
                        } else {
                            share_budget -= 1;
                            true
                        }
                    } else {
                        true
                    };
                    if accept {
                        if let Ok(msg) = serde_json::from_str::<BrowserMsg>(t.as_str()) {
                            match &bind {
                                Some(bind) => {
                                    if let Some(msg) = crate::share::incoming(bind, &msg) {
                                        on_browser_msg(&app, id, msg);
                                    }
                                }
                                None => on_browser_msg(&app, id, msg),
                            }
                        }
                    }
                }
                Some(Ok(Message::Close(_))) => break "браузер закрыл",
                Some(Ok(_)) => last_rx = Instant::now(),
                Some(Err(_)) => break "ошибка соединения",
                None => break "поток закрыт",
            },
            m = rx.recv() => match m {
                Some(text) => {
                    let text = match &bind {
                        Some(_) => match crate::share::outbound(&text) {
                            Some(clean) => clean,
                            None => continue,
                        },
                        None => text,
                    };
                    if sink.send(Message::Text(text.into())).await.is_err() {
                        break "ошибка отправки";
                    }
                }
                None => break "сервер закрыл",
            },
            _ = ping.tick() => {
                if bind.as_ref().is_some_and(crate::share::ShareBind::expired) {
                    break "срок ссылки истёк";
                }
                if last_rx.elapsed() > DEAD_AFTER {
                    break "нет ответа 90 с";
                }
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break "ошибка отправки";
                }
            }
        }
    };
    eprintln!(
        "client disconnected: {log_who} ({device}) через {} — {reason}",
        human_span(started.elapsed())
    );

    let mut inner = app.lock();
    inner.share_browsers.remove(&id);
    inner.unwatch(id);
    inner.browsers.remove(&id);
    inner.browser_sessions.remove(&id);
    inner.mobile_browsers.remove(&id);
    inner.pending.retain(|_, p| p.browser != id);
    // Команды терминала этого браузера показывать больше некому: их процесс
    // останавливаем, ожидание вывода снимаем.
    let running: Vec<(String, String, String)> = inner
        .terminals
        .iter()
        .filter(|(_, t)| t.browser == id)
        .map(|(cmd, t)| (cmd.clone(), t.owner.clone(), t.agent.clone()))
        .collect();
    for (cmd, owner, agent) in running {
        inner.to_agent(&owner, &agent, ServerMsg::TerminalStop { id: cmd });
    }
    inner.terminals.retain(|_, t| t.browser != id);
    // Недописанные вложения: агент должен убрать за ними `.part`, иначе файл
    // останется в каталоге проекта навсегда.
    let keys: Vec<(u64, String)> = inner
        .uploads
        .keys()
        .filter(|(b, _)| *b == id)
        .cloned()
        .collect();
    for key in keys {
        if let Some(up) = inner.uploads.remove(&key) {
            inner.to_agent(&up.owner, &up.agent, ServerMsg::AttachCancel { id: up.cmd });
        }
    }
    // Картинки из буфера обмена, уже едущие к агенту: дописывать их некому,
    // поэтому передача отменяется. Сами загруженные картинки остаются в памяти
    // до отправки: страницу могли просто перезагрузить, и переподключившийся
    // браузер ещё может их отправить.
    let cmds: Vec<String> = inner
        .staged_out
        .iter()
        .filter(|(_, s)| s.browser == id)
        .map(|(cmd, _)| cmd.clone())
        .collect();
    for cmd in cmds {
        if let Some(s) = inner.staged_out.remove(&cmd) {
            inner.pending.remove(&cmd);
            inner.to_agent(&s.owner, &s.agent, ServerMsg::AttachCancel { id: cmd });
        }
    }
}

/// Длительность для лога: `40 с`, `14 мин`, `2 ч 5 мин`.
fn human_span(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} с"),
        60..=3599 => format!("{} мин", s / 60),
        _ => format!("{} ч {} мин", s / 3600, s % 3600 / 60),
    }
}

pub(crate) fn on_browser_msg(app: &App, browser: u64, msg: BrowserMsg) {
    let mut inner = app.lock();
    match msg {
        BrowserMsg::Watch { agent, session } => {
            // Агент может быть ещё не подключён: после перезапуска панели браузер
            // возвращается раньше него. Запрос всё равно запоминаем — при
            // подключении агента сервер повторит его (см. `ws_agent::agent_conn`).
            if !valid_name(&agent) {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            inner.unwatch(browser);
            if let Some(b) = inner.browsers.get_mut(&browser) {
                b.watching = Some((agent.clone(), session.clone()));
            }
            // Телефон просит первую страницу короче: на узком экране те же
            // элементы занимают в разы больше места, и открытие тормозит.
            let page = feed_page(inner.mobile_browsers.contains(&browser));
            // Ленту открыли повторно: страница и место чтения уже есть у
            // сервера — отдаём их сразу, не дожидаясь агента. Свежая страница
            // потом тихо заменит показанное, а место не сдвинется.
            let tx = inner.browsers.get(&browser).map(|b| b.tx.clone());
            let cached = inner.cached_feed(&owner, &agent, &session, page);
            let place = inner.cached_place(&owner, &agent, &session);
            if let Some(tx) = tx {
                if let Some(place) = place {
                    let pos = match place {
                        CachedPlace::None => None,
                        CachedPlace::At(pos) => Some(pos),
                    };
                    let _ = tx.try_send(
                        json!({
                            "t": "scroll", "agent": &agent, "session": &session, "pos": pos,
                        })
                        .to_string(),
                    );
                }
                if let Some(cached) = cached {
                    let _ = tx.try_send(cached);
                }
            }
            // Отправляем всегда: агент в ответ пришлёт свежую ленту целиком.
            inner.to_agent(
                &owner,
                &agent,
                ServerMsg::Watch {
                    session: session.clone(),
                    page,
                },
            );
            // Черновик хранится у агента: при открытии сессии он приходит оттуда,
            // поэтому набранное на другом устройстве видно сразу.
            inner.to_agent(
                &owner,
                &agent,
                ServerMsg::Drafts {
                    session: session.clone(),
                },
            );
            // Свёрнутые размышления тоже хранятся у агента: открытая сессия
            // показывает ту же свёрнутость, что и на другом устройстве.
            inner.to_agent(
                &owner,
                &agent,
                ServerMsg::Folds {
                    session: session.clone(),
                },
            );
            // Отложенные сообщения тоже живут у агента: без них календарик у
            // поля ввода не узнал бы, что в этой сессии что-то отложено.
            inner.to_agent(
                &owner,
                &agent,
                ServerMsg::Schedules {
                    session: session.clone(),
                },
            );
            // Сессию открыли — с остальных устройств её уведомление пора убрать:
            // плашка в шторке телефона про уже прочитанное только мешает.
            if inner.take_notified(&owner, &agent, &session) {
                let subs = inner.push.get(&owner).cloned().unwrap_or_default();
                let contact = app.vapid_contact.clone().or_else(|| inner.origin.clone());
                push::dismiss(app.vapid.clone(), subs, contact, &agent, &session);
            }
        }
        BrowserMsg::Unwatch => inner.unwatch(browser),
        // Проверка связи: ответ уходит только этому браузеру и никого больше не
        // касается — ни агента, ни другие вкладки.
        BrowserMsg::Ping => {
            if let Some(b) = inner.browsers.get(&browser) {
                let _ = b.tx.try_send(json!({"t": "pong"}).to_string());
            }
        }
        BrowserMsg::Older { agent, session } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Старые сообщения одинаковы для всех, кто смотрит сессию: ответ
            // агента уходит всем наблюдателям, как и лента.
            // Телефон просит страницу поменьше — ему и ранние приходят короче.
            let page = feed_page(inner.mobile_browsers.contains(&browser));
            inner.to_agent(&owner, &agent, ServerMsg::Older { session, page });
        }
        BrowserMsg::WatchSub {
            agent,
            session,
            sub,
        } => {
            // Как и `Watch`: агента может ещё не быть в таблице, запрос запоминаем.
            if !valid_name(&agent) || !safe_id(&sub) {
                return;
            }
            // Подагента открывают у той сессии, лента которой показана.
            let watching_now = inner.browsers.get(&browser).is_some_and(
                |b| matches!(&b.watching, Some((a, s)) if a == &agent && s == &session),
            );
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            if !watching_now {
                return;
            }
            // У браузера открыт один подагент: прежний закрывается вместе с вкладкой.
            let old = inner
                .browsers
                .get_mut(&browser)
                .and_then(|b| b.sub.replace(sub.clone()));
            if let Some(old) = old.filter(|o| *o != sub) {
                if inner.sub_watchers(&owner, &agent, &session, &old) == 0 {
                    inner.to_agent(
                        &owner,
                        &agent,
                        ServerMsg::UnwatchSub {
                            session: session.clone(),
                            sub: old,
                        },
                    );
                }
            }
            inner.to_agent(&owner, &agent, ServerMsg::WatchSub { session, sub });
        }
        BrowserMsg::UnwatchSub {
            agent,
            session,
            sub,
        } => {
            if !valid_name(&agent) {
                return;
            }
            // Отмена относится только к той ленте, которая сейчас открыта: вкладку
            // могли сменить раньше, чем пришло это сообщение.
            let current = inner.browsers.get(&browser).is_some_and(|b| {
                matches!(&b.watching, Some((a, s)) if a == &agent && s == &session)
                    && b.sub.as_deref() == Some(sub.as_str())
            });
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            if !current {
                return;
            }
            if let Some(b) = inner.browsers.get_mut(&browser) {
                b.sub = None;
            }
            if inner.sub_watchers(&owner, &agent, &session, &sub) == 0 {
                inner.to_agent(&owner, &agent, ServerMsg::UnwatchSub { session, sub });
            }
        }
        BrowserMsg::Commands { agent, session } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Ответ агент присылает всем, кто смотрит эту сессию: список общий.
            inner.to_agent(&owner, &agent, ServerMsg::Commands { session });
        }
        BrowserMsg::Models { agent, session } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            inner.to_agent(&owner, &agent, ServerMsg::Models { session });
        }
        BrowserMsg::Search { id, agent, q } => {
            let q = q.trim().to_owned();
            let len = q.chars().count();
            if !(2..=MAX_SEARCH_QUERY).contains(&len) {
                reply(
                    &inner,
                    browser,
                    &id,
                    "поисковый запрос пуст или слишком длинный",
                );
                return;
            }
            // Пока человек печатает, запросов уходит несколько; ответы на
            // прежние уже никому не нужны. Убираем их ожидание, иначе старый
            // агент, который команду не знает, оставлял бы его навсегда.
            // Запросы к разным агентам одного поиска идут с одним id и ждут
            // ответа каждый: удаляются только прежние.
            inner.pending.retain(|_, p| {
                !(p.browser == browser && p.id.starts_with("search:") && p.id != id)
            });
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Search { id: cmd, query: q },
            );
        }
        BrowserMsg::SetModel {
            id,
            agent,
            session,
            provider,
            model,
        } => {
            let provider = provider.trim().to_owned();
            let model = model.trim().to_owned();
            if provider.is_empty() || model.is_empty() || provider.len() > 200 || model.len() > 200
            {
                reply(&inner, browser, &id, "некорректная модель");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::SetModel {
                    id: cmd,
                    session,
                    provider,
                    model,
                },
            );
        }
        BrowserMsg::Send {
            id,
            agent,
            session,
            text,
        } => {
            // Причины разные, и человеку нужно знать, какая именно: пустое поле
            // он поправит сам, а слишком длинное — сохранит файлом и приложит.
            if text.trim().is_empty() {
                reply(&inner, browser, &id, "пустое сообщение");
                return;
            }
            if text.len() > MAX_TEXT {
                reply(
                    &inner,
                    browser,
                    &id,
                    &format!("сообщение длиннее {} МБ", MAX_TEXT >> 20),
                );
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Send {
                    id: cmd,
                    session,
                    text,
                },
            );
        }
        BrowserMsg::Interrupt { id, agent, session } => {
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Interrupt { id: cmd, session },
            );
        }
        BrowserMsg::Start {
            id,
            agent,
            tool,
            cwd,
            model,
            create,
        } => {
            let cwd = cwd.trim().to_owned();
            if !matches!(tool.as_str(), "claude" | "opencode" | "codex" | "dsh") {
                reply(&inner, browser, &id, "неизвестный тип сессии");
                return;
            }
            if cwd.is_empty() || cwd.len() > 4096 || cwd.chars().any(char::is_control) {
                reply(&inner, browser, &id, "некорректный каталог");
                return;
            }
            let model = model.trim().to_owned();
            if model.len() > 200 || model.chars().any(char::is_control) {
                reply(&inner, browser, &id, "некорректная модель");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Start {
                    id: cmd,
                    tool,
                    cwd,
                    model,
                    create,
                },
            );
        }
        BrowserMsg::ToolModels {
            id,
            agent,
            tool,
            cwd,
        } => {
            if !matches!(tool.as_str(), "claude" | "opencode" | "codex" | "dsh") {
                reply(&inner, browser, &id, "неизвестный тип сессии");
                return;
            }
            let cwd = cwd.trim().to_owned();
            if cwd.len() > 4096 || cwd.chars().any(char::is_control) {
                reply(&inner, browser, &id, "некорректный каталог");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::ToolModels { id: cmd, tool, cwd },
            );
        }
        BrowserMsg::LaunchState { id, agent } => {
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::LaunchState { id: cmd },
            );
        }
        BrowserMsg::Dirs { id, agent, path } => {
            let path = path.trim().to_owned();
            if path.len() > 4096 || path.chars().any(char::is_control) {
                reply(&inner, browser, &id, "некорректный каталог");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Dirs { id: cmd, path },
            );
        }
        BrowserMsg::Files {
            id,
            agent,
            session,
            path,
            rev,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            let path = path.trim().to_owned();
            if !valid_file_path(&path) {
                reply(&inner, browser, &id, "некорректный путь");
                return;
            }
            if !rev.is_empty() && !aipanel_proto::valid_rev(&rev) {
                reply(&inner, browser, &id, "некорректная ветка");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Files {
                    id: cmd,
                    session,
                    path,
                    rev,
                },
            );
        }
        BrowserMsg::Branches {
            id,
            agent,
            session,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Branches { id: cmd, session },
            );
        }
        BrowserMsg::ReadFile {
            id,
            agent,
            session,
            path,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            let path = path.trim().to_owned();
            if !valid_file_path(&path) {
                reply(&inner, browser, &id, "некорректный путь");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::ReadFile {
                    id: cmd,
                    session,
                    path,
                },
            );
        }
        BrowserMsg::FileIcons { id, agent, keys } => {
            // Значков за один раз немного: дерево показывает их горстку, а
            // остальные придут, когда откроют папку с другими расширениями.
            let mut keys: Vec<String> = keys
                .into_iter()
                .filter(|k| aipanel_proto::valid_file_icon_key(k))
                .take(aipanel_proto::MAX_FILE_ICONS)
                .collect();
            keys.sort();
            keys.dedup();
            if keys.is_empty() {
                reply(&inner, browser, &id, "некорректные значки");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::FileIcons { id: cmd, keys },
            );
        }
        BrowserMsg::Commits {
            id,
            agent,
            session,
            limit,
            skip,
            query,
            regex,
            case_sensitive,
            branch,
            user,
            since,
            until,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            // Панель просит порцию; больше MAX_COMMITS за раз всё равно не надо.
            let max = u32::try_from(aipanel_proto::MAX_COMMITS).unwrap_or(u32::MAX);
            let limit = if limit == 0 { max } else { limit.min(max) };
            // Поля фильтра пришли из браузера: длину ограничиваем, чтобы канал
            // и файл состояния не раздувались от случайной строки.
            let take =
                |text: String, len: usize| -> String { text.trim().chars().take(len).collect() };
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Commits {
                    id: cmd,
                    session,
                    limit,
                    skip,
                    query: take(query, aipanel_proto::MAX_GIT_QUERY),
                    regex,
                    case_sensitive,
                    branch: take(branch, 300),
                    user: take(user, aipanel_proto::MAX_GIT_QUERY),
                    since: since.max(0),
                    until: until.max(0),
                },
            );
        }
        BrowserMsg::CherryPick {
            id,
            agent,
            session,
            hash,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            // Хеш пойдёт в командную строку git на машине агента.
            if !aipanel_proto::valid_commit_hash(&hash) {
                reply(&inner, browser, &id, "некорректный хеш коммита");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::CherryPick {
                    id: cmd,
                    session,
                    hash,
                },
            );
        }
        BrowserMsg::GitSync {
            id,
            agent,
            session,
            action,
            force,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::GitSync {
                    id: cmd,
                    session,
                    action,
                    force,
                },
            );
        }
        BrowserMsg::Commit {
            id,
            agent,
            session,
            hash,
            base,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            // Хеши пойдут в командную строку git на машине агента: проверяем здесь.
            if !aipanel_proto::valid_commit_hash(&hash)
                || (!base.is_empty() && !aipanel_proto::valid_commit_hash(&base))
            {
                reply(&inner, browser, &id, "некорректный хеш коммита");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Commit {
                    id: cmd,
                    session,
                    hash,
                    base,
                },
            );
        }
        BrowserMsg::CommitDiff {
            id,
            agent,
            session,
            hash,
            base,
            path,
            orig,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            if !aipanel_proto::valid_commit_hash(&hash)
                || (!base.is_empty() && !aipanel_proto::valid_commit_hash(&base))
            {
                reply(&inner, browser, &id, "некорректный хеш коммита");
                return;
            }
            // Путь уйдёт в git на машине агента: без переводов строк и мусора.
            if !valid_diff_path(&path) || (!orig.is_empty() && !valid_diff_path(&orig)) {
                reply(&inner, browser, &id, "некорректный путь файла");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::CommitDiff {
                    id: cmd,
                    session,
                    hash,
                    base,
                    path,
                    orig,
                },
            );
        }
        BrowserMsg::Definition {
            id,
            agent,
            session,
            path,
            name,
            line,
            column,
            member,
            commit,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            // Путь и имя уходят агенту, который читает файл с диска.
            if !valid_file_path(&path) || !valid_symbol_name(&name) {
                reply(&inner, browser, &id, "некорректное имя или путь");
                return;
            }
            if !commit.is_empty() && !aipanel_proto::valid_commit_hash(&commit) {
                reply(&inner, browser, &id, "некорректный хеш коммита");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Definition {
                    id: cmd,
                    session,
                    path,
                    name,
                    line,
                    column,
                    member,
                    commit,
                },
            );
        }
        BrowserMsg::Usages {
            id,
            agent,
            session,
            path,
            name,
            line,
            column,
            member,
            commit,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            if !valid_file_path(&path) || !valid_symbol_name(&name) {
                reply(&inner, browser, &id, "некорректное имя или путь");
                return;
            }
            if !commit.is_empty() && !aipanel_proto::valid_commit_hash(&commit) {
                reply(&inner, browser, &id, "некорректный хеш коммита");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Usages {
                    id: cmd,
                    session,
                    path,
                    name,
                    line,
                    column,
                    member,
                    commit,
                },
            );
        }
        BrowserMsg::CommitFile {
            id,
            agent,
            session,
            hash,
            path,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            if !aipanel_proto::valid_commit_hash(&hash) {
                reply(&inner, browser, &id, "некорректный хеш коммита");
                return;
            }
            if !valid_diff_path(&path) {
                reply(&inner, browser, &id, "некорректный путь файла");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::CommitFile {
                    id: cmd,
                    session,
                    hash,
                    path,
                },
            );
        }
        BrowserMsg::Handoff {
            id,
            agent,
            session,
            tool,
            model,
        } => {
            if !matches!(tool.as_str(), "claude" | "opencode" | "codex" | "dsh") {
                reply(&inner, browser, &id, "неизвестный тип сессии");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Handoff {
                    id: cmd,
                    session,
                    tool,
                    model,
                },
            );
        }
        BrowserMsg::Spawn {
            id,
            agent,
            session,
            text,
            until,
        } => {
            if text.trim().is_empty() || text.chars().count() > MAX_DRAFT_TEXT {
                reply(&inner, browser, &id, "пустой или слишком длинный текст");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Spawn {
                    id: cmd,
                    session,
                    text,
                    until,
                },
            );
        }
        BrowserMsg::CancelQueued {
            id,
            agent,
            session,
            queue,
        } => {
            if !safe_id(&queue) {
                reply(&inner, browser, &id, "некорректный идентификатор очереди");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::CancelQueued {
                    id: cmd,
                    session,
                    queue,
                },
            );
        }
        BrowserMsg::Delete {
            id,
            agent,
            session,
            close,
        } => {
            // Удалённую сессию больше нельзя смотреть по ссылке: закрываем
            // открытые вкладки и забываем её ссылки сразу, не дожидаясь ответа.
            if let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) {
                let _ = crate::share::revoke(&mut inner, &owner, &agent, &session);
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Delete {
                    id: cmd,
                    session,
                    close,
                },
            );
        }
        BrowserMsg::Close { id, agent, session } => {
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Close { id: cmd, session },
            );
        }
        BrowserMsg::Rename {
            id,
            agent,
            session,
            title,
        } => {
            let title = title.trim().to_owned();
            if title.is_empty() || title.chars().count() > aipanel_proto::MAX_TITLE {
                reply(
                    &inner,
                    browser,
                    &id,
                    "название сессии пустое или слишком длинное",
                );
                return;
            }
            if title.chars().any(char::is_control) {
                reply(&inner, browser, &id, "в названии есть управляющие символы");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Rename {
                    id: cmd,
                    session,
                    title,
                },
            );
        }
        BrowserMsg::Move {
            id,
            agent,
            session,
            cwd,
        } => {
            let cwd = cwd.trim().to_owned();
            if cwd.is_empty() || cwd.len() > 4096 || cwd.chars().any(char::is_control) {
                reply(&inner, browser, &id, "некорректный каталог");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Move {
                    id: cmd,
                    session,
                    cwd,
                },
            );
        }
        BrowserMsg::Screens { id, agent } => {
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Screens { id: cmd },
            );
        }
        BrowserMsg::Favorites { agent, session } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Список общий для всех, кто смотрит сессию: ответ агент рассылает.
            inner.to_agent(&owner, &agent, ServerMsg::Favorites { session });
        }
        BrowserMsg::Favorite {
            agent,
            session,
            item,
            on,
            ts,
            role,
            text,
            of,
        } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            let bad_id = |id: &str| {
                id.is_empty()
                    || id.chars().count() > MAX_ITEM_ID
                    || id.chars().any(char::is_control)
            };
            if bad_id(&item)
                || (!of.is_empty() && bad_id(&of))
                || !matches!(role.as_str(), "user" | "assistant")
            {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            let text = truncate(text, MAX_FAVORITE_TEXT);
            inner.to_agent(
                &owner,
                &agent,
                ServerMsg::Favorite {
                    session,
                    item,
                    on,
                    ts: ts.max(0),
                    role,
                    text,
                    of,
                },
            );
        }
        BrowserMsg::Draft {
            agent,
            session,
            text,
        } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            // Черновик не больше самого сообщения; обрезаем до отправки агенту,
            // чтобы длинный текст не раздувал его файл.
            let text = truncate(text, MAX_DRAFT_TEXT);
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            inner.to_agent(&owner, &agent, ServerMsg::Draft { session, text });
        }
        BrowserMsg::Schedules { agent, session } => {
            if !inner.browser_owns(browser, &agent) || !valid_session(&session) {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Список отложек общий для всех, кто смотрит сессию: ответ агент
            // рассылает сам, как черновик и избранное.
            inner.to_agent(&owner, &agent, ServerMsg::Schedules { session });
        }
        BrowserMsg::ScheduleAdd {
            id,
            agent,
            session,
            text,
            kind,
            at,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректный ключ сессии");
                return;
            }
            if !matches!(kind.as_str(), "time" | "turn") {
                reply(&inner, browser, &id, "неизвестный вид отложки");
                return;
            }
            // Отложка — это текст, который уйдёт в сессию позже. Список отложек
            // уходит в панель целиком, поэтому слишком длинное сообщение лучше
            // отклонить, чем молча обрезать.
            if text.chars().count() > MAX_SCHEDULE_TEXT {
                reply(
                    &inner,
                    browser,
                    &id,
                    &format!("сообщение длиннее {MAX_SCHEDULE_TEXT} символов"),
                );
                return;
            }
            if text.trim().is_empty() {
                reply(&inner, browser, &id, "пустое сообщение");
                return;
            }
            if kind == "time" && at <= 0 {
                reply(&inner, browser, &id, "не выбрано время отправки");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::ScheduleAdd {
                    id: cmd,
                    session,
                    text,
                    kind,
                    at,
                },
            );
        }
        BrowserMsg::ScheduleDelete {
            id,
            agent,
            session,
            schedule,
        } => {
            if !valid_session(&session) || !safe_id(&schedule) {
                reply(&inner, browser, &id, "некорректное отложенное сообщение");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::ScheduleDelete {
                    id: cmd,
                    session,
                    schedule,
                },
            );
        }
        BrowserMsg::ScheduleNow {
            id,
            agent,
            session,
            schedule,
        } => {
            if !valid_session(&session) || !safe_id(&schedule) {
                reply(&inner, browser, &id, "некорректное отложенное сообщение");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::ScheduleNow {
                    id: cmd,
                    session,
                    schedule,
                },
            );
        }
        BrowserMsg::Scroll { id, agent, session } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректный ключ сессии");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Scrolls { id: cmd, session },
            );
        }
        BrowserMsg::ScrollSet {
            agent,
            session,
            pos,
        } => {
            if !inner.browser_owns(browser, &agent) || !valid_session(&session) {
                return;
            }
            let Some(pos) = pos.clean() else {
                return;
            };
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Место запоминаем и у себя: следующее открытие сессии встанет на
            // него сразу, не дожидаясь ответа агента на `scroll`.
            inner.cache_place(&owner, &agent, &session, Some(pos.clone()));
            inner.to_agent(&owner, &agent, ServerMsg::ScrollSet { session, pos });
        }
        BrowserMsg::FoldsSet {
            agent,
            session,
            states,
        } => {
            // Состояние ходов хранит агент: как и состояние панелей, оно одно
            // на все устройства. Мусор из браузера подрезается, чтобы файл
            // состояния не рос от случайного списка.
            if !inner.browser_owns(browser, &agent) || !valid_session(&session) {
                return;
            }
            let states = aipanel_proto::clean_folds(states);
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            inner.to_agent(&owner, &agent, ServerMsg::FoldsSet { session, states });
        }
        BrowserMsg::ListScroll { pos } => {
            let Some(pos) = pos.clean() else {
                return;
            };
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Время ставит сервер: часы телефона и компьютера могут расходиться,
            // а сравнивать места будут и он, и агенты.
            let now = crate::unix_ms();
            let ts = match inner.list_scroll.get(&owner) {
                Some((was, _)) => now.max(was + 1),
                None => now,
            };
            inner.list_scroll.insert(owner.clone(), (ts, pos.clone()));
            inner.to_all_agents(&owner, &ServerMsg::ListScroll { pos, ts });
        }
        BrowserMsg::Language { language } => {
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            let now = crate::unix_ms();
            let ts = match inner.language.get(&owner) {
                Some((was, _)) => now.max(was.saturating_add(1)),
                None => now,
            };
            inner.language.insert(owner.clone(), (ts, language));
            inner.broadcast_agents(&owner);
            inner.to_all_agents(&owner, &ServerMsg::Language { language, ts });
        }
        BrowserMsg::ListWidth { width } => {
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Ширина приходит из браузера: предел, чтобы файл состояния у агента
            // не рос от случайного числа.
            let width = width.min(aipanel_proto::MAX_LIST_WIDTH);
            // Время ставит сервер: часы телефона и компьютера могут расходиться,
            // а сравнивать значения будут и он, и агенты. Ширину применяем сразу:
            // следующее обновление списка агентов иначе откатило бы нажатие до
            // ответа агента.
            let now = crate::unix_ms();
            let ts = match inner.list_width.get(&owner) {
                Some((was, _)) => now.max(was + 1),
                None => now,
            };
            inner.list_width.insert(owner.clone(), (ts, width));
            inner.broadcast_agents(&owner);
            inner.to_all_agents(&owner, &ServerMsg::ListWidth { width, ts });
        }
        BrowserMsg::FilesStateSet {
            open,
            pinned,
            width,
            session,
        } => {
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Ширина приходит из браузера: предел, чтобы файл состояния не рос
            // от случайного числа.
            let width = width.min(aipanel_proto::MAX_FILES_WIDTH);
            // Размер запоминается за сессией: у каждой он свой.
            let per_session = !session.is_empty() && valid_session(&session);
            // Как и закреп списка, состояние панели меняем сразу: иначе следующее
            // обновление списка агентов откатило бы нажатие до ответа агента.
            let mut merged = aipanel_proto::FilesState {
                open,
                pinned,
                widths: Vec::new(),
            };
            for ((o, _), entry) in &mut inner.agents {
                if *o == owner {
                    entry.files.open = open;
                    entry.files.pinned = pinned;
                    if per_session {
                        if width == 0 {
                            entry.files.widths.retain(|w| w.session != session);
                        } else {
                            match entry.files.widths.iter_mut().find(|w| w.session == session) {
                                Some(w) => w.width = width,
                                None => entry.files.widths.push(aipanel_proto::FilesSessionWidth {
                                    session: session.clone(),
                                    width,
                                }),
                            }
                        }
                        if entry.files.widths.len() > aipanel_proto::MAX_PANEL_SIZES {
                            let extra =
                                entry.files.widths.len() - aipanel_proto::MAX_PANEL_SIZES;
                            entry.files.widths.drain(0..extra);
                        }
                    }
                    merged = entry.files.clone();
                }
            }
            inner.broadcast_agents(&owner);
            // Диск есть только у агентов: состояние нужно сохранить у всех, чтобы
            // после перезапуска сервера его отдал любой из них.
            inner.to_all_agents(&owner, &ServerMsg::FilesStateSet { state: merged });
        }
        BrowserMsg::GitStateSet {
            session,
            open,
            width,
            height,
            queries,
        } => {
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            if !valid_session(&session) {
                return;
            }
            // Ширина и высота приходят из браузера: предел, чтобы файл состояния
            // не рос от случайного числа.
            let width = width.min(aipanel_proto::MAX_GIT_WIDTH);
            let height = height.min(aipanel_proto::MAX_GIT_HEIGHT);
            // Недавние запросы — подсказка поиска: обрезаем, убираем повторы и
            // держим только свежие.
            let queries = aipanel_proto::clean_git_queries(&queries);
            // Как и состояние панели файлов, меняем сразу: иначе следующее
            // обновление списка агентов откатило бы нажатие до ответа агента.
            // Открытость — своя у каждой сессии.
            for ((o, _), entry) in &mut inner.agents {
                if *o == owner {
                    entry.git.sessions.retain(|s| s != &session);
                    if open {
                        entry.git.sessions.push(session.clone());
                    }
                    if entry.git.sessions.len() > aipanel_proto::MAX_GIT_SESSIONS {
                        let extra = entry.git.sessions.len() - aipanel_proto::MAX_GIT_SESSIONS;
                        entry.git.sessions.drain(0..extra);
                    }
                    entry.git.queries.clone_from(&queries);
                    // Размер запоминается за сессией: у каждой он свой. Размер
                    // по умолчанию (нули) записи не заводит.
                    if width == 0 && height == 0 {
                        entry.git.sizes.retain(|s| s.session != session);
                    } else {
                        match entry.git.sizes.iter_mut().find(|s| s.session == session) {
                            Some(s) => {
                                s.width = width;
                                s.height = height;
                            }
                            None => entry.git.sizes.push(aipanel_proto::GitSessionSize {
                                session: session.clone(),
                                width,
                                height,
                            }),
                        }
                    }
                    if entry.git.sizes.len() > aipanel_proto::MAX_PANEL_SIZES {
                        let extra = entry.git.sizes.len() - aipanel_proto::MAX_PANEL_SIZES;
                        entry.git.sizes.drain(0..extra);
                    }
                }
            }
            inner.broadcast_agents(&owner);
            // Диск есть только у агентов: состояние нужно сохранить у всех,
            // чтобы после перезапуска сервера его отдал любой из них.
            inner.to_all_agents(
                &owner,
                &ServerMsg::GitStateSet {
                    session,
                    open,
                    width,
                    height,
                    queries,
                },
            );
        }
        BrowserMsg::TerminalStateSet {
            session,
            open,
            height,
            admin,
        } => {
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            if !valid_session(&session) {
                return;
            }
            let height = height.min(aipanel_proto::MAX_TERMINAL_HEIGHT);
            // Как и у панели Git, состояние меняем сразу: иначе следующее
            // обновление списка агентов откатило бы нажатие до ответа агента.
            for ((o, _), entry) in &mut inner.agents {
                if *o == owner {
                    entry.terminal.sessions.retain(|s| s != &session);
                    if open {
                        entry.terminal.sessions.push(session.clone());
                    }
                    if entry.terminal.sessions.len() > aipanel_proto::MAX_TERMINAL_SESSIONS {
                        let extra =
                            entry.terminal.sessions.len() - aipanel_proto::MAX_TERMINAL_SESSIONS;
                        entry.terminal.sessions.drain(0..extra);
                    }
                    entry.terminal.admin = admin;
                    if height == 0 {
                        entry.terminal.sizes.retain(|s| s.session != session);
                    } else {
                        match entry.terminal.sizes.iter_mut().find(|s| s.session == session) {
                            Some(s) => s.height = height,
                            None => entry
                                .terminal
                                .sizes
                                .push(aipanel_proto::TerminalSessionSize {
                                    session: session.clone(),
                                    height,
                                }),
                        }
                    }
                    if entry.terminal.sizes.len() > aipanel_proto::MAX_PANEL_SIZES {
                        let extra = entry.terminal.sizes.len() - aipanel_proto::MAX_PANEL_SIZES;
                        entry.terminal.sizes.drain(0..extra);
                    }
                }
            }
            inner.broadcast_agents(&owner);
            inner.to_all_agents(
                &owner,
                &ServerMsg::TerminalStateSet {
                    session,
                    open,
                    height,
                    admin,
                },
            );
        }
        BrowserMsg::TerminalRun {
            id,
            agent,
            session,
            command,
            admin,
        } => {
            if !valid_session(&session) {
                reply(&inner, browser, &id, "некорректная сессия");
                return;
            }
            if !aipanel_proto::valid_terminal_command(&command) {
                reply(&inner, browser, &id, "пустая или слишком длинная команда");
                return;
            }
            if !inner.browser_owns(browser, &agent) {
                reply(&inner, browser, &id, "нет доступа к этому агенту");
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                reply(&inner, browser, &id, "соединение с браузером потеряно");
                return;
            };
            let cmd = format!("{browser}:{}", inner.id());
            if !inner.to_agent(
                &owner,
                &agent,
                ServerMsg::TerminalRun {
                    id: cmd.clone(),
                    session,
                    command,
                    admin,
                },
            ) {
                reply(&inner, browser, &id, "агент не в сети");
                return;
            }
            inner.terminals.insert(
                cmd,
                TerminalWait {
                    browser,
                    id,
                    owner,
                    agent,
                },
            );
        }
        BrowserMsg::TerminalStop { agent, id } => {
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Команда браузера ищется среди идущих: сервер знает её по своему id.
            let cmd = inner
                .terminals
                .iter()
                .find(|(_, t)| t.browser == browser && t.id == id && t.agent == agent)
                .map(|(cmd, _)| cmd.clone());
            if let Some(cmd) = cmd {
                inner.to_agent(&owner, &agent, ServerMsg::TerminalStop { id: cmd });
            }
        }
        BrowserMsg::PinSession { agent, session, on } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            if session.is_empty() {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Список у сервера меняем сразу: сканы агента (каждые две секунды)
            // рассылают состояние всем браузерам, и без этого нажатие откатывалось
            // бы следующим же обновлением — со стороны это выглядело так, будто
            // новый закреп снимает прежний. Ответ агента придёт следом и поправит
            // сервер, если записать закреп не удалось.
            {
                let key = (owner.clone(), agent.clone());
                if let Some(entry) = inner.agents.get_mut(&key) {
                    let at = entry.pins.iter().position(|s| s == &session);
                    if on {
                        if let Some(i) = at {
                            entry.pins.remove(i);
                        }
                        entry.pins.insert(0, session.clone());
                    } else if let Some(i) = at {
                        entry.pins.remove(i);
                    }
                }
            }
            inner.broadcast_agents(&owner);
            // Ответ — состояние списка от агента, его получат все браузеры.
            inner.to_agent(&owner, &agent, ServerMsg::PinSession { session, on });
        }
        BrowserMsg::CollapseProject { agent, project, on } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            if project.is_empty()
                || project.chars().count() > MAX_PROJECT_KEY
                || project.chars().any(char::is_control)
            {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Свёрнутость тоже применяем сразу — по той же причине, что и закреп.
            {
                let key = (owner.clone(), agent.clone());
                if let Some(entry) = inner.agents.get_mut(&key) {
                    let at = entry.closed.iter().position(|p| p == &project);
                    if on {
                        if at.is_none() {
                            entry.closed.push(project.clone());
                        }
                    } else if let Some(i) = at {
                        entry.closed.remove(i);
                    }
                }
            }
            inner.broadcast_agents(&owner);
            inner.to_agent(&owner, &agent, ServerMsg::CollapseProject { project, on });
        }
        BrowserMsg::CollapseSession { agent, session, on } => {
            if !inner.browser_owns(browser, &agent) {
                return;
            }
            if session.is_empty() {
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            // Свёрнутость применяем сразу — по той же причине, что и закреп:
            // следующий скан агента иначе откатил бы нажатие.
            {
                let key = (owner.clone(), agent.clone());
                if let Some(entry) = inner.agents.get_mut(&key) {
                    let at = entry.collapsed.iter().position(|s| s == &session);
                    if on {
                        if at.is_none() {
                            entry.collapsed.push(session.clone());
                        }
                    } else if let Some(i) = at {
                        entry.collapsed.remove(i);
                    }
                }
            }
            inner.broadcast_agents(&owner);
            inner.to_agent(&owner, &agent, ServerMsg::CollapseSession { session, on });
        }
        BrowserMsg::PromptReply {
            id,
            agent,
            session,
            prompt,
            kind,
            decision,
            answer,
            message,
            cancel,
        } => {
            if !safe_id(&prompt) {
                reply(&inner, browser, &id, "некорректный идентификатор запроса");
                return;
            }
            if !matches!(kind.as_str(), "permission" | "form") {
                reply(&inner, browser, &id, "неизвестный тип запроса");
                return;
            }
            if kind == "permission" && !matches!(decision.as_str(), "once" | "always" | "reject") {
                reply(&inner, browser, &id, "неизвестный ответ на разрешение");
                return;
            }
            if kind == "form" && !cancel && !answer.is_object() {
                reply(&inner, browser, &id, "ответ формы должен быть объектом");
                return;
            }
            if serde_json::to_string(&answer).map_or(0, |s| s.len()) > MAX_ANSWER {
                reply(&inner, browser, &id, "слишком большой ответ формы");
                return;
            }
            if message.chars().count() > 4000 {
                reply(&inner, browser, &id, "слишком длинное сообщение к запросу");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::PromptReply {
                    id: cmd,
                    session,
                    prompt,
                    kind,
                    decision,
                    answer,
                    message,
                    cancel,
                },
            );
        }
        BrowserMsg::Transcribe { id, agent, audio } => {
            // В base64 запись вырастает на треть: больше предела — это уже не
            // диктовка, а что-то, чего агент не ждёт.
            if audio.len() > MAX_AUDIO_BYTES * 4 / 3 + 8 {
                reply(&inner, browser, &id, "запись слишком длинная");
                return;
            }
            if audio.is_empty() {
                reply(&inner, browser, &id, "пустая запись");
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::Transcribe { id: cmd, audio },
            );
        }
        BrowserMsg::ExportPdf {
            id,
            agent,
            text,
            title,
            role,
            when,
        } => {
            if text.trim().is_empty() {
                reply(&inner, browser, &id, "пустое сообщение");
                return;
            }
            if text.len() > MAX_TEXT {
                reply(
                    &inner,
                    browser,
                    &id,
                    &format!("сообщение длиннее {} МБ", MAX_TEXT >> 20),
                );
                return;
            }
            let cmd = format!("{browser}:{}", inner.id());
            let role = if role == "user" { "user" } else { "assistant" };
            command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::ExportPdf {
                    id: cmd,
                    text,
                    title: truncate(title, 200),
                    role: role.to_owned(),
                    when: truncate(when, 100),
                },
            );
        }
        BrowserMsg::AttachBegin {
            id,
            agent,
            session,
            name,
            size,
        } => {
            // Имя из браузера — только имя файла: путь агент строит сам в
            // каталоге сессии, поэтому разделители и управляющие символы сюда
            // не проходят.
            if name.is_empty()
                || name.chars().count() > MAX_ATTACH_NAME
                || name.chars().any(char::is_control)
                || name.contains(['/', '\\'])
            {
                reply(&inner, browser, &id, "некорректное имя файла");
                return;
            }
            if size == 0 {
                reply(&inner, browser, &id, "пустой файл");
                return;
            }
            if size > MAX_ATTACH_BYTES {
                reply(
                    &inner,
                    browser,
                    &id,
                    &format!("файл больше {} МБ", MAX_ATTACH_BYTES >> 20),
                );
                return;
            }
            let key = (browser, id.clone());
            if inner.uploads.contains_key(&key) {
                reply(&inner, browser, &id, "вложение уже идёт");
                return;
            }
            let owner = inner
                .browsers
                .get(&browser)
                .map(|b| b.owner.clone())
                .unwrap_or_default();
            let cmd = format!("{browser}:{}", inner.id());
            let sent = command(
                &mut inner,
                browser,
                id,
                &agent,
                cmd.clone(),
                ServerMsg::AttachBegin {
                    id: cmd.clone(),
                    session,
                    name,
                    size,
                },
            );
            if sent {
                inner.uploads.insert(
                    key,
                    Upload {
                        cmd,
                        owner,
                        agent,
                        size,
                        got: 0,
                        next_seq: 0,
                    },
                );
            }
        }
        BrowserMsg::AttachChunk { id, seq, data } => {
            let key = (browser, id.clone());
            let Some(up) = inner.uploads.get(&key) else {
                reply(&inner, browser, &id, "неизвестное вложение");
                return;
            };
            let (cmd, owner, agent, size, got, next_seq) = (
                up.cmd.clone(),
                up.owner.clone(),
                up.agent.clone(),
                up.size,
                up.got,
                up.next_seq,
            );
            if seq != next_seq {
                abort_upload(&mut inner, &key, "части пришли не по порядку");
                return;
            }
            // Часть распаковываем здесь же: битые данные дальше не идут, а размер
            // проверяется по файлу, а не по строке base64.
            let Some(bytes) = aipanel_proto::b64::decode(&data) else {
                abort_upload(&mut inner, &key, "повреждённая часть вложения");
                return;
            };
            if bytes.is_empty() || bytes.len() > MAX_ATTACH_CHUNK_BYTES {
                abort_upload(&mut inner, &key, "часть вложения не того размера");
                return;
            }
            let got = got + bytes.len() as u64;
            if got > size {
                abort_upload(&mut inner, &key, "частей пришло больше, чем размер файла");
                return;
            }
            if !inner.to_agent(
                &owner,
                &agent,
                ServerMsg::AttachChunk {
                    id: cmd.clone(),
                    seq,
                    data,
                },
            ) {
                inner.pending.remove(&cmd);
                inner.uploads.remove(&key);
                reply(&inner, browser, &id, "агент не в сети");
                return;
            }
            if let Some(up) = inner.uploads.get_mut(&key) {
                up.got = got;
                up.next_seq = seq + 1;
            }
        }
        BrowserMsg::AttachEnd { id } => {
            let Some(up) = inner.uploads.remove(&(browser, id.clone())) else {
                reply(&inner, browser, &id, "неизвестное вложение");
                return;
            };
            if up.got != up.size {
                inner.pending.remove(&up.cmd);
                inner.to_agent(&up.owner, &up.agent, ServerMsg::AttachCancel { id: up.cmd });
                reply(
                    &inner,
                    browser,
                    &id,
                    &format!("пришло {} из {} байт", up.got, up.size),
                );
                return;
            }
            // Ожидание ответа остаётся: агент допишет файл и пришлёт `Attached`.
            if !inner.to_agent(
                &up.owner,
                &up.agent,
                ServerMsg::AttachEnd { id: up.cmd.clone() },
            ) {
                inner.pending.remove(&up.cmd);
                reply(&inner, browser, &id, "агент не в сети");
            }
        }
        BrowserMsg::AttachCancel { id } => {
            if let Some(up) = inner.uploads.remove(&(browser, id.clone())) {
                inner.pending.remove(&up.cmd);
                inner.to_agent(&up.owner, &up.agent, ServerMsg::AttachCancel { id: up.cmd });
            }
            // Картинку из буфера обмена тоже можно отменить: тогда передача к
            // агенту обрывается, а недописанный файл он убирает сам.
            let cmd = inner
                .staged_out
                .iter()
                .find(|(_, s)| s.browser == browser && s.id == id)
                .map(|(cmd, _)| cmd.clone());
            if let Some(cmd) = cmd {
                if let Some(s) = inner.staged_out.remove(&cmd) {
                    inner.pending.remove(&cmd);
                    inner.to_agent(&s.owner, &s.agent, ServerMsg::AttachCancel { id: cmd });
                }
            }
        }
        BrowserMsg::Paste {
            id,
            agent,
            session,
            name,
            data,
        } => {
            if !inner.browser_owns(browser, &agent) {
                reply(&inner, browser, &id, "нет доступа к этому агенту");
                return;
            }
            if name.is_empty()
                || name.chars().count() > MAX_ATTACH_NAME
                || name.chars().any(char::is_control)
                || name.contains(['/', '\\'])
            {
                reply(&inner, browser, &id, "некорректное имя файла");
                return;
            }
            // В base64 картинка вырастает на треть: больше предела — это уже не
            // скриншот, а что-то, чего панель не ждёт.
            if data.len() > MAX_PASTE_BYTES * 4 / 3 + 8 {
                reply(
                    &inner,
                    browser,
                    &id,
                    &format!("картинка больше {} МБ", MAX_PASTE_BYTES >> 20),
                );
                return;
            }
            let Some(bytes) = aipanel_proto::b64::decode(&data) else {
                reply(&inner, browser, &id, "повреждённые данные картинки");
                return;
            };
            if bytes.is_empty() {
                reply(&inner, browser, &id, "пустая картинка");
                return;
            }
            if bytes.len() > MAX_PASTE_BYTES {
                reply(
                    &inner,
                    browser,
                    &id,
                    &format!("картинка больше {} МБ", MAX_PASTE_BYTES >> 20),
                );
                return;
            }
            // Тип определяем по содержимому, а не по имени от браузера: имя и
            // расширение в памяти сервера всё равно не доверенные.
            let Some(ext) = image_extension(&bytes) else {
                reply(&inner, browser, &id, "это не картинка");
                return;
            };
            let owner = inner
                .browsers
                .get(&browser)
                .map(|b| b.owner.clone())
                .unwrap_or_default();
            let name = with_extension(&name, ext);
            let staged = inner.stage_image(owner, agent, session, name, bytes);
            if let Some(b) = inner.browsers.get(&browser) {
                let _ = b.tx.try_send(
                    json!({ "t": "paste_uploaded", "id": id, "staged": staged }).to_string(),
                );
            }
        }
        BrowserMsg::PasteDrop { staged } => {
            // Чужую картинку убрать нельзя: ключ не привязан к соединению, а
            // владелец у него один.
            let owner = inner.browsers.get(&browser).map(|b| b.owner.clone());
            let mine = inner
                .staged
                .get(&staged)
                .is_some_and(|s| Some(&s.owner) == owner.as_ref());
            if mine {
                inner.staged.remove(&staged);
            }
        }
        BrowserMsg::AttachStaged {
            id,
            agent,
            session,
            staged,
        } => {
            if !inner.browser_owns(browser, &agent) {
                reply(&inner, browser, &id, "нет доступа к этому агенту");
                return;
            }
            let owner = inner
                .browsers
                .get(&browser)
                .map(|b| b.owner.clone())
                .unwrap_or_default();
            let cmd = format!("{browser}:{}", inner.id());
            let Some(image) = inner.staged.get(&staged) else {
                reply(
                    &inner,
                    browser,
                    &id,
                    "картинка не найдена или уже отправлена",
                );
                return;
            };
            if image.owner != owner || image.agent != agent || image.session != session {
                reply(
                    &inner,
                    browser,
                    &id,
                    "картинка загружена для другой сессии — вставьте её заново",
                );
                return;
            }
            let bytes = image.bytes.clone();
            let size = bytes.len() as u64;
            if size == 0 {
                reply(&inner, browser, &id, "пустая картинка");
                return;
            }
            if !inner.to_agent(
                &owner,
                &agent,
                ServerMsg::AttachBegin {
                    id: cmd.clone(),
                    session,
                    name: image.name.clone(),
                    size,
                },
            ) {
                // Байты остаются в памяти: связь бывает недолгой, и терять
                // картинку из-за одного неудачного нажатия незачем.
                reply(&inner, browser, &id, "агент не в сети");
                return;
            }
            let Some(image) = inner.staged.remove(&staged) else {
                return;
            };
            inner.pending.insert(
                cmd.clone(),
                Pending {
                    browser,
                    id: id.clone(),
                    owner: owner.clone(),
                    agent: agent.clone(),
                },
            );
            inner.staged_out.insert(
                cmd.clone(),
                StagedSend {
                    browser,
                    id,
                    owner,
                    agent,
                    cmd: cmd.clone(),
                    bytes: image.bytes,
                    sent: 0,
                    acked: 0,
                    ready: false,
                    ended: false,
                },
            );
        }
        BrowserMsg::PushSubscribe { id, sub } => {
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            if app.vapid.is_none() {
                reply(
                    &inner,
                    browser,
                    &id,
                    "уведомления не настроены на сервере (нет PANEL_VAPID_KEY)",
                );
                return;
            }
            if !sub.valid() {
                reply(&inner, browser, &id, "подписка не от известной push-службы");
                return;
            }
            // Подписку хранит агент: без агента в сети она пропала бы при перезапуске сервера.
            if inner.push_to_agents(&owner, &sub, true) == 0 {
                reply(
                    &inner,
                    browser,
                    &id,
                    "нет агента в сети: подписку негде сохранить",
                );
                return;
            }
            let list = inner.push.entry(owner).or_default();
            match list.iter_mut().find(|s| s.endpoint == sub.endpoint) {
                Some(s) => *s = sub,
                None => list.push(sub),
            }
            if list.len() > MAX_PUSH_SUBS {
                let extra = list.len() - MAX_PUSH_SUBS;
                list.drain(..extra);
            }
            reply_ok(&inner, browser, &id);
        }
        BrowserMsg::PushUnsubscribe { id, endpoint } => {
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            if let Some(list) = inner.push.get_mut(&owner) {
                list.retain(|s| s.endpoint != endpoint);
            }
            // Ключи для удаления не нужны: агент узнаёт подписку по адресу.
            let sub = PushSub {
                endpoint,
                p256dh: String::new(),
                auth: String::new(),
            };
            inner.push_to_agents(&owner, &sub, false);
            reply_ok(&inner, browser, &id);
        }
        BrowserMsg::ShareCreate {
            id,
            agent,
            session,
        } => {
            if !inner.browser_owns(browser, &agent) || !valid_session(&session) {
                reply(&inner, browser, &id, "нет доступа к этой сессии");
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            let result = crate::share::create(&mut inner, &owner, &agent, &session);
            let tx = inner.browsers.get(&browser).map(|b| b.tx.clone());
            if let Some(tx) = tx {
                let msg = match result {
                    Ok((token, expires_at)) => json!({
                        "t": "share_link", "id": id, "ok": true,
                        "token": token, "expires_at": expires_at,
                    }),
                    Err(error) => json!({
                        "t": "share_link", "id": id, "ok": false, "error": error,
                    }),
                };
                let _ = tx.try_send(msg.to_string());
            }
        }
        BrowserMsg::ShareRevoke {
            id,
            agent,
            session,
        } => {
            if !inner.browser_owns(browser, &agent) || !valid_session(&session) {
                reply(&inner, browser, &id, "нет доступа к этой сессии");
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            let result = crate::share::revoke(&mut inner, &owner, &agent, &session);
            let tx = inner.browsers.get(&browser).map(|b| b.tx.clone());
            if let Some(tx) = tx {
                let msg = match result {
                    Ok(()) => json!({ "t": "share_revoked", "id": id, "ok": true }),
                    Err(error) => json!({
                        "t": "share_revoked", "id": id, "ok": false, "error": error,
                    }),
                };
                let _ = tx.try_send(msg.to_string());
            }
        }
        BrowserMsg::ShareStatus {
            id,
            agent,
            session,
        } => {
            let tx = inner.browsers.get(&browser).map(|b| b.tx.clone());
            let Some(tx) = tx else {
                return;
            };
            if !inner.browser_owns(browser, &agent) || !valid_session(&session) {
                let _ = tx.try_send(
                    json!({ "t": "share_status", "id": id, "ok": false }).to_string(),
                );
                return;
            }
            let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
                return;
            };
            let expires_at = crate::share::active_until(&inner, &owner, &agent, &session);
            let _ = tx.try_send(
                json!({
                    "t": "share_status", "id": id, "ok": true,
                    "active": expires_at.is_some(),
                    "expires_at": expires_at.unwrap_or(0),
                })
                .to_string(),
            );
        }
    }
}

/// Ключ сессии — `tool:id`: он попадает в файл состояния агента, поэтому
/// длина и управляющие символы проверяются и здесь, до отправки агенту.
pub(crate) fn valid_session(session: &str) -> bool {
    let mut parts = session.splitn(2, ':');
    let tool = parts.next().unwrap_or("");
    let id = parts.next().unwrap_or("");
    matches!(tool, "claude" | "opencode" | "codex" | "dsh")
        && !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Путь внутри проекта: длина и управляющие символы проверяются здесь, а выход
/// за каталог сессии — у агента, который знает этот каталог.
pub(crate) fn valid_file_path(path: &str) -> bool {
    path.chars().count() <= 4096 && !path.chars().any(char::is_control)
}

/// Путь файла из коммита для диффа: пустой путь git понял бы как «весь коммит».
fn valid_diff_path(path: &str) -> bool {
    !path.is_empty() && valid_file_path(path)
}

/// Имя символа для перехода к определению: одно слово без пробелов и мусора.
fn valid_symbol_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 200
        && !name.chars().any(char::is_control)
        && !name.chars().any(char::is_whitespace)
}

fn reply_ok(inner: &Inner, browser: u64, id: &str) {
    if let Some(b) = inner.browsers.get(&browser) {
        let _ =
            b.tx.try_send(json!({ "t": "result", "id": id, "ok": true }).to_string());
    }
}

/// Отправляет команду браузера агенту и запоминает ожидание ответа. `false` —
/// команда не ушла (нет доступа или агент не в сети): браузеру уже отправлена
/// причина.
pub(crate) fn command(
    inner: &mut Inner,
    browser: u64,
    orig_id: String,
    agent: &str,
    cmd: String,
    msg: ServerMsg,
) -> bool {
    if !inner.browser_owns(browser, agent) {
        reply(inner, browser, &orig_id, "нет доступа к этому агенту");
        return false;
    }
    let Some(owner) = inner.browsers.get(&browser).map(|b| b.owner.clone()) else {
        reply(inner, browser, &orig_id, "соединение с браузером потеряно");
        return false;
    };
    if inner.to_agent(&owner, agent, msg) {
        inner.pending.insert(
            cmd,
            Pending {
                browser,
                id: orig_id,
                owner,
                agent: agent.to_owned(),
            },
        );
        true
    } else {
        reply(inner, browser, &orig_id, "агент не в сети");
        false
    }
}

/// Бросает начатое вложение: агент убирает недописанный файл, ожидание ответа
/// снимается, браузер получает причину.
fn abort_upload(inner: &mut Inner, key: &(u64, String), error: &str) {
    if let Some(up) = inner.uploads.remove(key) {
        inner.pending.remove(&up.cmd);
        inner.to_agent(&up.owner, &up.agent, ServerMsg::AttachCancel { id: up.cmd });
    }
    reply(inner, key.0, &key.1, error);
}

pub(crate) fn reply(inner: &Inner, browser: u64, id: &str, error: &str) {
    if let Some(b) = inner.browsers.get(&browser) {
        let _ = b
            .tx
            .try_send(json!({ "t": "result", "id": id, "ok": false, "error": error }).to_string());
    }
}

/// Расширение картинки по её первым байтам. Имени от браузера сервер не
/// доверяет: по содержимому видно, что это действительно картинка, и какое у
/// неё расширение — иначе файл в проекте открывался бы как чужие байты.
fn image_extension(data: &[u8]) -> Option<&'static str> {
    let at = |off: usize, sig: &[u8]| data.get(off..off + sig.len()) == Some(sig);
    if at(0, b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if at(0, b"\xff\xd8\xff") {
        Some("jpg")
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        Some("gif")
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        Some("webp")
    } else if at(4, b"ftypavif") || at(4, b"ftypavis") {
        Some("avif")
    } else if at(0, b"BM") {
        Some("bmp")
    } else if at(0, b"\0\0\x01\0") {
        Some("ico")
    } else {
        None
    }
}

/// Имя файла с расширением по содержимому: `Снимок экрана.png` от браузера
/// может оказаться JPEG, и в проекте он должен называться честно. Остальное
/// (недопустимые символы, повторы) приводит в порядок агент при сохранении.
fn with_extension(name: &str, ext: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("image");
    let stem = base.rsplit_once('.').map_or(base, |(stem, _)| stem);
    let stem = stem.trim_matches(['.', ' ', '-', '_']);
    let stem = if stem.is_empty() { "image" } else { stem };
    let stem: String = stem.chars().take(120).collect();
    format!("{stem}.{ext}")
}

/// Строка от агента не должна занимать сообщение целиком: подпись экрана
/// обрезается по числу символов, а не байтов, чтобы не разрезать UTF-8.
pub(crate) fn truncate(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        text
    } else {
        text.chars().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::is_mobile;

    /// Телефон узнаём по User-Agent (S23+ и iPhone), компьютер — нет.
    #[test]
    fn mobile_user_agent_is_recognized() {
        assert!(is_mobile(
            "Mozilla/5.0 (Linux; Android 14; SM-S916B) AppleWebKit/537.36 \
             (KHTML, like Gecko) Chrome/120.0 Mobile Safari/537.36"
        ));
        assert!(is_mobile(
            "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) \
             AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148"
        ));
        assert!(!is_mobile(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
             (KHTML, like Gecko) Chrome/120.0 Safari/537.36"
        ));
        assert!(!is_mobile(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
             AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15"
        ));
    }
}
