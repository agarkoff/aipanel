//! Подключение агента: один WebSocket на машину, сообщения от агента
//! раздаются браузерам, которые смотрят эти сессии.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use aipanel_proto::{
    AgentMsg, PushSub, ServerMsg, IMAGE_MIMES, MAX_CLOSED_PROJECTS, MAX_COLLAPSED_SESSIONS,
    MAX_FAVORITES, MAX_FILE_BYTES, MAX_FILE_ENTRIES, MAX_IMAGE_BYTES, MAX_ITEM_ID,
    MAX_MODEL_RECENTS, MAX_PDF_BYTES, MAX_PINS, MAX_PUSH_SUBS, MAX_SCHEDULES, MAX_SCREENS,
    MAX_SCREEN_BYTES, MAX_SEARCH_HITS, MAX_SEARCH_TEXT, MAX_TERMINAL_CHUNK,
};
use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::mpsc;

use crate::{
    auth::header_str,
    push,
    ws_browser::{truncate, MAX_COMMANDS, MAX_DIRS, MAX_MODELS, MAX_PROMPTS},
    AgentEntry, App, DEAD_AFTER, PING_EVERY,
};

/// Сколько объявлений отдавать браузеру: больше человек всё равно не выберет.
const MAX_DEFINITIONS: usize = 30;
/// Сколько использований отдавать браузеру: длинную выдачу человек всё равно
/// листать не будет, а сообщение WebSocket должно остаться компактным.
const MAX_USAGES: usize = 500;

pub(crate) const MAX_SESSIONS_PER_AGENT: usize = 500;
/// Предел длины распознанного текста: диктовка в поле ввода не бывает длиннее,
/// а разросшийся ответ агента не должен занимать сообщение WebSocket целиком.
pub(crate) const MAX_TRANSCRIPT: usize = 20_000;
/// Предел длины пути вложения: путь строится агентом в каталоге сессии и короче,
/// но панель вставляет его в поле ввода — длиннее ей не нужно.
pub(crate) const MAX_ATTACH_PATH: usize = 4096;
// ---------------------------------------------------------------- агент

pub(crate) async fn agent_ws(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let owner = header_str(&headers, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|t| app.user_for_token(t));
    let Some(owner) = owner else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    // Картинку из ленты агент шлёт целиком в base64: 10 МБ файла — это 13,4 МБ
    // строки, поэтому в 8 МБ сообщение уже не влезает.
    ws.max_message_size(16 << 20)
        .max_frame_size(16 << 20)
        .on_upgrade(move |socket| agent_conn(app, owner, socket))
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.chars().any(char::is_control)
}

/// Список инструментов из `Hello`: только известные панели и без повторов,
/// чтобы чужой агент не мог раздуть сообщение браузерам.
fn normalize_tools(tools: Option<Vec<String>>) -> Option<Vec<String>> {
    tools.map(|list| {
        let mut out = Vec::new();
        for tool in list {
            if matches!(tool.as_str(), "claude" | "opencode" | "codex" | "dsh")
                && !out.contains(&tool)
            {
                out.push(tool);
            }
        }
        out
    })
}

/// Идентификатор попадает в URL API opencode, поэтому принимаются только безопасные символы.
pub(crate) fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Ставит агента на новое соединение, сохраняя последнее известное состояние:
/// сессии, лимиты, закрепы, свёрнутые проекты и панели. Свежее придёт от агента
/// сразу после `Hello`; если очистить поля здесь, на каждом переподключении
/// свёрнутые проекты на миг раскрывались бы, а открытые панели закрывались.
fn attach_agent(
    inner: &mut crate::Inner,
    key: (String, String),
    conn: u64,
    tx: mpsc::Sender<ServerMsg>,
    os: String,
    version: String,
    tools: Option<Vec<String>>,
) {
    let (sessions, limits, pins, closed, collapsed, files, git, terminal) =
        match inner.agents.remove(&key) {
            Some(a) => (
                a.sessions,
                a.limits,
                a.pins,
                a.closed,
                a.collapsed,
                a.files,
                a.git,
                a.terminal,
            ),
            None => (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                aipanel_proto::FilesState::default(),
                aipanel_proto::GitState::default(),
                aipanel_proto::TerminalState::default(),
            ),
        };
    inner.agents.insert(
        key,
        AgentEntry {
            conn,
            tx: Some(tx),
            os,
            version,
            tools,
            sessions,
            limits,
            pins,
            closed,
            collapsed,
            files,
            git,
            terminal,
        },
    );
}

pub(crate) async fn agent_conn(app: Arc<App>, owner: String, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();

    let hello = tokio::time::timeout(Duration::from_secs(15), stream.next()).await;
    let (name, version, os, tools, instance) = match hello {
        Ok(Some(Ok(Message::Text(t)))) => match serde_json::from_str::<AgentMsg>(t.as_str()) {
            Ok(AgentMsg::Hello {
                name,
                version,
                os,
                tools,
                instance,
            }) if valid_name(&name) => {
                let instance = instance
                    .filter(|s| {
                        !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
                    })
                    .unwrap_or_default();
                (name, version, os, normalize_tools(tools), instance)
            }
            _ => return,
        },
        _ => return,
    };

    let (tx, mut rx) = mpsc::channel::<ServerMsg>(256);
    let key = (owner.clone(), name.clone());
    let (conn, restored) = {
        let mut inner = app.lock();
        if !inner.accept_agent_attach(&key, &instance) {
            return;
        }
        let conn = inner.id();
        // Браузеры могли открыть ленту, пока агент был не в сети: возобновляем
        // подписки. Запрос мог прийти и раньше первого подключения агента —
        // сервер помнит его с самого начала (см. `BrowserMsg::Watch`).
        let watched = inner.watched_sessions(&owner, &name);
        for session in &watched {
            // Панель могла открыть сессию, пока агент был не в сети: избранное
            // она тогда не получила, поэтому список берём при подключении.
            let _ = tx.try_send(ServerMsg::Favorites {
                session: session.clone(),
            });
            // Черновик тоже живёт у агента: без него поле осталось бы пустым,
            // хотя на другом устройстве текст уже набран.
            let _ = tx.try_send(ServerMsg::Drafts {
                session: session.clone(),
            });
            // Свёрнутые размышления ленты — там же: после перезапуска агента
            // открытая сессия должна показать ту же свёрнутость.
            let _ = tx.try_send(ServerMsg::Folds {
                session: session.clone(),
            });
            // Отложенные сообщения: без них календарик у поля ввода не узнал
            // бы, что в сессии что-то ждёт отправки.
            let _ = tx.try_send(ServerMsg::Schedules {
                session: session.clone(),
            });
            let _ = tx.try_send(ServerMsg::Watch {
                session: session.clone(),
                // После переподключения агента обычная страница: умение
                // телефона просить меньше живёт в браузере, а не здесь.
                page: 0,
            });
        }
        // Открытые вкладки подагентов: их лента тоже должна прийти заново.
        for (session, sub) in inner.watched_subs(&owner, &name) {
            let _ = tx.try_send(ServerMsg::WatchSub { session, sub });
        }
        let restored = watched.len();
        attach_agent(&mut inner, key.clone(), conn, tx, os, version, tools);
        if instance.is_empty() {
            inner.agent_instances.remove(&key);
        } else {
            inner.agent_instances.insert(key.clone(), instance);
        }
        // Отзывы, сделанные, пока агент был не в сети, доставляем сразу.
        let removals: Vec<String> = inner
            .share_removals
            .iter()
            .filter(|(o, a, _)| o == &owner && a == &name)
            .map(|(_, _, session)| session.clone())
            .collect();
        for session in removals {
            inner.to_agent(&owner, &name, ServerMsg::ShareRemove { session });
        }
        inner.broadcast_agents(&owner);
        (conn, restored)
    };
    if restored > 0 {
        eprintln!("agent connected: {name} ({owner}), restored feeds: {restored}");
    } else {
        eprintln!("agent connected: {name} ({owner})");
    }

    let mut ping = tokio::time::interval(PING_EVERY);
    let mut last_rx = Instant::now();
    loop {
        tokio::select! {
            m = stream.next() => match m {
                Some(Ok(Message::Text(t))) => {
                    last_rx = Instant::now();
                    if let Ok(msg) = serde_json::from_str::<AgentMsg>(t.as_str()) {
                        if let Some(job) = on_agent_msg(&app, &owner, &name, msg) {
                            push::dispatch(&app, job);
                        }
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => last_rx = Instant::now(),
            },
            m = rx.recv() => match m {
                Some(msg) => {
                    let text = serde_json::to_string(&msg).unwrap_or_default();
                    if sink.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                None => break, // подключение заменено новым с тем же именем
            },
            _ = ping.tick() => {
                if last_rx.elapsed() > DEAD_AFTER || sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }

    let mut inner = app.lock();
    let detached = inner.agents.get_mut(&key).is_some_and(|a| {
        if a.conn != conn {
            return false;
        }
        a.tx = None;
        true
    });
    if detached {
        // Команды терминала этого агента больше некому продолжить: вывод
        // не придёт, и ожидание не должно висеть.
        inner
            .terminals
            .retain(|_, t| !(t.owner == owner && t.agent == name));
        inner.agent_instances.remove(&key);
        inner.agent_takeovers.remove(&key);
        inner.agent_cooldowns.remove(&key);
        inner.broadcast_agents(&owner);
        eprintln!("agent disconnected: {name} ({owner})");
    }
}

/// Разбирает сообщение агента. Если оно требует push-уведомлений, возвращает
/// их: рассылку запускает вызывающий (`push::dispatch`), уже без блокировки.
pub(crate) fn on_agent_msg(
    app: &App,
    owner: &str,
    agent: &str,
    msg: AgentMsg,
) -> Option<push::Job> {
    let mut inner = app.lock();
    match msg {
        AgentMsg::Hello { .. } => {}
        AgentMsg::Shares { shares } => {
            crate::share::sync_from_agent(&mut inner, owner, agent, shares);
        }
        AgentMsg::Sessions { mut sessions } => {
            sessions.truncate(MAX_SESSIONS_PER_AGENT);
            let mut events = Vec::new();
            if let Some(a) = inner.agents.get_mut(&(owner.to_owned(), agent.to_owned())) {
                events = push::status_events(&a.sessions, &sessions);
                a.sessions = sessions;
            }
            inner.broadcast_agents(owner);
            let subs = inner.push.get(owner).cloned().unwrap_or_default();
            if !events.is_empty() && !subs.is_empty() && app.vapid.is_some() {
                // Плашки этих уведомлений снимут с устройств, когда сессию откроют.
                for e in &events {
                    inner.mark_notified(owner, agent, &e.session);
                }
                return Some(push::Job {
                    owner: owner.to_owned(),
                    agent: agent.to_owned(),
                    events,
                    subs,
                    contact: app.vapid_contact.clone().or_else(|| inner.origin.clone()),
                });
            }
        }
        AgentMsg::SessionList {
            mut pins,
            mut closed,
            mut collapsed,
        } => {
            pins.truncate(MAX_PINS);
            closed.truncate(MAX_CLOSED_PROJECTS);
            collapsed.truncate(MAX_COLLAPSED_SESSIONS);
            if let Some(a) = inner.agents.get_mut(&(owner.to_owned(), agent.to_owned())) {
                a.pins = pins;
                a.closed = closed;
                a.collapsed = collapsed;
            }
            inner.broadcast_agents(owner);
        }
        AgentMsg::FilesState { state } => {
            if let Some(a) = inner.agents.get_mut(&(owner.to_owned(), agent.to_owned())) {
                a.files = state;
            }
            inner.broadcast_agents(owner);
        }
        AgentMsg::GitState { state } => {
            if let Some(a) = inner.agents.get_mut(&(owner.to_owned(), agent.to_owned())) {
                a.git = state;
            }
            inner.broadcast_agents(owner);
        }
        AgentMsg::TerminalState { state } => {
            if let Some(a) = inner.agents.get_mut(&(owner.to_owned(), agent.to_owned())) {
                a.terminal = state;
            }
            inner.broadcast_agents(owner);
        }
        AgentMsg::TerminalOutput {
            id,
            data,
            done,
            code,
            error,
        } => {
            // Порция вывода — только тому браузеру, который запустил команду:
            // к рассылке состояния она не относится.
            let wait = inner.terminals.get(&id)?;
            if wait.owner != owner || wait.agent != agent {
                return None;
            }
            let browser = wait.browser;
            let browser_id = wait.id.clone();
            if done {
                inner.terminals.remove(&id);
            }
            if let Some(b) = inner.browsers.get(&browser) {
                let _ = b.tx.try_send(
                    json!({
                        "t": "terminal", "id": browser_id,
                        "data": truncate(data, MAX_TERMINAL_CHUNK),
                        "done": done, "code": code, "error": error,
                    })
                    .to_string(),
                );
            }
        }
        AgentMsg::PushSubs { subs } => {
            let known = inner.push.entry(owner.to_owned()).or_default();
            for sub in subs.iter().filter(|s| s.valid()) {
                match known.iter_mut().find(|k| k.endpoint == sub.endpoint) {
                    Some(k) => *k = sub.clone(),
                    None => known.push(sub.clone()),
                }
            }
            if known.len() > MAX_PUSH_SUBS {
                let extra = known.len() - MAX_PUSH_SUBS;
                known.drain(..extra);
            }
            // Подписки, сделанные, пока этот агент был не в сети, — ему на хранение.
            let missing: Vec<PushSub> = known
                .iter()
                .filter(|k| !subs.iter().any(|s| s.endpoint == k.endpoint))
                .cloned()
                .collect();
            for sub in missing {
                inner.to_agent(owner, agent, ServerMsg::PushSub { sub, on: true });
            }
        }
        AgentMsg::Limits { mut limits } => {
            limits.truncate(4);
            if let Some(a) = inner.agents.get_mut(&(owner.to_owned(), agent.to_owned())) {
                a.limits = limits;
            }
            inner.broadcast_agents(owner);
        }
        AgentMsg::History {
            session,
            reset,
            items,
            drop,
            more,
            page,
        } => {
            let text = json!({
                "t": "history", "agent": agent, "session": session, "reset": reset,
                "items": items, "drop": drop, "more": more,
            })
            .to_string();
            // Первую страницу сервер запоминает: следующее открытие этой сессии
            // покажет её сразу, не дожидаясь агента и его канала. Страница
            // телефона хранится отдельно от страницы компьютера.
            if reset {
                inner.cache_feed(owner, agent, &session, page, &text);
            }
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Older {
            session,
            items,
            more,
            error,
        } => {
            let text = json!({
                "t": "older", "agent": agent, "session": session,
                "items": items, "more": more, "error": error,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Favorites { session, mut items } => {
            items.truncate(MAX_FAVORITES);
            let text = json!({
                "t": "favorites", "agent": agent, "session": session, "items": items,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Draft { session, text } => {
            // Черновик нужен всем, у кого открыта эта сессия: он общий, как лента.
            let text = json!({
                "t": "draft", "agent": agent, "session": session, "text": text,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Folds { session, states } => {
            // Состояние ходов нужно всем, у кого открыта эта сессия: оно общее,
            // как черновик.
            let states = aipanel_proto::clean_folds(states);
            let text = json!({
                "t": "folds", "agent": agent, "session": session, "states": states,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Schedules { session, mut items } => {
            // Список отложек общий для всех, у кого открыта эта сессия: его
            // меняют и с телефона, и с компьютера.
            items.truncate(MAX_SCHEDULES);
            let text = json!({
                "t": "schedules", "agent": agent, "session": session, "items": items,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Scroll { id, session, pos } => {
            // Ответ на конкретный запрос браузера: место нужно тому, кто открыл
            // сессию, а не всем, кто её смотрит.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if !allowed {
                return None;
            }
            // Место чтения тоже запоминаем: с ним кэшированная лента сразу
            // встанет туда, где человек остановился, а не сверху.
            inner.cache_place(owner, agent, &session, pos.clone());
            if let Some(p) = inner.pending.remove(&id) {
                if let Some(b) = inner.browsers.get(&p.browser) {
                    let _ = b.tx.try_send(
                        json!({
                            "t": "scroll", "id": p.id, "agent": agent, "session": session, "pos": pos,
                        })
                        .to_string(),
                    );
                }
            }
        }
        AgentMsg::ListScroll { pos, ts } => {
            // Место списка приходит от агента после `Hello`: сервер не хранит
            // диск и после перезапуска узнаёт его отсюда. Более старое место от
            // агента, который был не в сети, ничего не меняет.
            let pos = pos.clean()?;
            if inner
                .list_scroll
                .get(owner)
                .is_some_and(|(was, _)| *was >= ts)
            {
                return None;
            }
            inner.list_scroll.insert(owner.to_owned(), (ts, pos));
            inner.broadcast_agents(owner);
        }
        AgentMsg::Language { language, ts } => {
            if ts <= 0 || ts == i64::MAX {
                return None;
            }
            let stale = inner
                .language
                .get(owner)
                .is_some_and(|(was, _)| *was >= ts);
            if !stale {
                inner.language.insert(owner.to_owned(), (ts, language));
                inner.broadcast_agents(owner);
            }
            let (ts, language) = inner.language[owner];
            inner.to_all_agents(owner, &ServerMsg::Language { language, ts });
        }
        AgentMsg::ListWidth { width, ts } => {
            // Ширина списка — тот же случай, что и место прокрутки: она одна на
            // пользователя и хранится у агентов. Значение от агента, который был
            // не в сети, ничего не меняет, но свежее — заодно уходит браузерам.
            let width = width.min(aipanel_proto::MAX_LIST_WIDTH);
            let stale = inner
                .list_width
                .get(owner)
                .is_some_and(|(was, _)| *was >= ts);
            if !stale {
                inner.list_width.insert(owner.to_owned(), (ts, width));
                inner.broadcast_agents(owner);
            }
            // Текущая ширина уходит всем агентам пользователя: у кого на диске
            // значение старее, тот запишет себе это и после перезапуска сервера
            // отдаст именно его.
            let (ts, width) = inner.list_width[owner];
            inner.to_all_agents(owner, &ServerMsg::ListWidth { width, ts });
        }
        AgentMsg::Prompts {
            session,
            mut prompts,
        } => {
            prompts.truncate(MAX_PROMPTS);
            let text = json!({
                "t": "prompts", "agent": agent, "session": session, "prompts": prompts,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Tasks { session, mut tasks } => {
            tasks.truncate(aipanel_proto::MAX_TASKS);
            let text = json!({
                "t": "tasks", "agent": agent, "session": session, "tasks": tasks,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Subagents {
            session,
            mut subagents,
        } => {
            subagents.truncate(aipanel_proto::MAX_SUBAGENTS);
            let text = json!({
                "t": "subagents", "agent": agent, "session": session, "subagents": subagents,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::SubHistory {
            session,
            sub,
            reset,
            items,
            more,
            error,
        } => {
            let text = json!({
                "t": "sub_history", "agent": agent, "session": session, "sub": sub,
                "reset": reset, "items": items, "more": more, "error": error,
            })
            .to_string();
            // Лента подагента нужна только тем, у кого открыта его вкладка.
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                    && b.sub.as_deref() == Some(sub.as_str())
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Commands {
            session,
            mut commands,
        } => {
            commands.truncate(MAX_COMMANDS);
            let text = json!({
                "t": "commands", "agent": agent, "session": session, "commands": commands,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Models {
            session,
            mut models,
        } => {
            models.truncate(MAX_MODELS);
            let text = json!({
                "t": "models", "agent": agent, "session": session, "models": models,
            })
            .to_string();
            for b in inner.browsers.values() {
                if b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && *s == session)
                {
                    let _ = b.tx.try_send(text.clone());
                }
            }
        }
        AgentMsg::Search {
            id,
            mut hits,
            error,
        } => {
            hits.truncate(MAX_SEARCH_HITS);
            hits.retain(|h| {
                crate::ws_browser::valid_session(&h.session)
                    && !h.item.is_empty()
                    && h.item.chars().count() <= MAX_ITEM_ID
                    && !h.item.chars().any(char::is_control)
                    && matches!(h.role.as_str(), "user" | "assistant" | "system")
            });
            for h in &mut hits {
                h.text = truncate(std::mem::take(&mut h.text), MAX_SEARCH_TEXT);
            }
            // Ответ на конкретный запрос браузера: поиск не привязан к открытой
            // сессии, поэтому рассылать его всем незачем.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "search", "id": p.id, "agent": agent,
                                "hits": hits, "error": error.map(|e| truncate(e, 300)),
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::ToolModels {
            id,
            mut models,
            mut recents,
        } => {
            models.truncate(MAX_MODELS);
            recents.truncate(MAX_MODEL_RECENTS);
            // Ответ на конкретный запрос браузера, а не рассылка наблюдателям:
            // окно «Новая сессия» не связано ни с одной сессией.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b
                            .tx
                            .try_send(json!({ "t": "tool_models", "id": p.id, "models": models, "recents": recents }).to_string());
                    }
                }
            }
        }
        AgentMsg::LaunchState {
            id,
            tool,
            claude,
            opencode,
            codex,
            dsh,
        } => {
            // Ответ на конкретный запрос браузера: окно «Новая сессия» не
            // связано ни с одной сессией.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "launch_state", "id": p.id,
                                "tool": tool, "claude": claude, "opencode": opencode,
                                "codex": codex, "dsh": dsh,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Dirs {
            id,
            path,
            mut entries,
            error,
        } => {
            entries.truncate(MAX_DIRS);
            // Ответ только тому браузеру, который открыл окно выбора папки.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "dirs", "id": p.id, "path": path,
                                "entries": entries, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Files {
            id,
            path,
            mut entries,
            truncated,
            error,
        } => {
            let truncated = truncated || entries.len() > MAX_FILE_ENTRIES;
            entries.truncate(MAX_FILE_ENTRIES);
            // Ответ только тому браузеру, который раскрыл папку: дерево проекта
            // ни к какой рассылке не относится.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "files", "id": p.id, "path": path,
                                "entries": entries, "truncated": truncated, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Branches {
            id,
            remote,
            mut branches,
            error,
        } => {
            branches.truncate(aipanel_proto::MAX_BRANCHES);
            // Список веток — только тому браузеру, который открыл панель.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let branches: Vec<serde_json::Value> = branches
                            .into_iter()
                            .map(|branch| {
                                json!({
                                    "name": truncate(branch.name, 300),
                                    "hash": truncate(branch.hash, 64),
                                    "current": branch.current,
                                    "remote": branch.remote,
                                })
                            })
                            .collect();
                        let _ = b.tx.try_send(
                            json!({
                                "t": "branches", "id": p.id,
                                "remote": truncate(remote, 500),
                                "branches": branches, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::FileText {
            id,
            path,
            text,
            size,
            truncated,
            error,
        } => {
            let text = truncate(text, usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX));
            // Текст файла — только тому браузеру, который открыл вкладку.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "file_text", "id": p.id, "path": path, "text": text,
                                "size": size, "truncated": truncated, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::FileIcons { id, mut icons } => {
            icons.truncate(aipanel_proto::MAX_FILE_ICONS);
            // Только известные ключи и картинки разумного размера: остальное —
            // испорченное сообщение, а не значок.
            icons.retain(|i| {
                aipanel_proto::valid_file_icon_key(&i.key)
                    && !i.data.is_empty()
                    && i.data.len() <= aipanel_proto::MAX_ICON_DATA
            });
            // Ответ только тому браузеру, который попросил значки.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({ "t": "file_icons", "id": p.id, "icons": icons }).to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Commits {
            id,
            branch,
            commits,
            error,
        } => {
            // Сообщение из истории git уходит в JSON браузера: поля обрезаем,
            // чтобы одно сообщение не заняло канал целиком.
            let commits: Vec<_> = commits
                .into_iter()
                .take(aipanel_proto::MAX_COMMITS)
                .map(|c| aipanel_proto::CommitInfo {
                    hash: truncate(c.hash, 64),
                    short: truncate(c.short, 40),
                    subject: truncate(c.subject, 500),
                    author: truncate(c.author, 200),
                    ts: c.ts,
                    refs: c
                        .refs
                        .into_iter()
                        .take(16)
                        .map(|r| truncate(r, 200))
                        .collect(),
                    tags: c
                        .tags
                        .into_iter()
                        .take(16)
                        .map(|t| truncate(t, 200))
                        .collect(),
                    parents: c
                        .parents
                        .into_iter()
                        .take(8)
                        .map(|p| truncate(p, 64))
                        .collect(),
                    snippet: truncate(c.snippet, 400),
                })
                .collect();
            // История — только тому браузеру, который открыл панель Git.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "commits", "id": p.id,
                                "branch": truncate(branch, 300),
                                "commits": commits, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Commit {
            id,
            commit,
            error,
        } => {
            // Подробности — только тому браузеру, который открыл панель Git, и
            // в тех же пределах, что история: текст из репозитория не должен
            // занимать канал целиком.
            let commit = commit.map(|c| aipanel_proto::CommitDetail {
                hash: truncate(c.hash, 64),
                short: truncate(c.short, 40),
                subject: truncate(c.subject, 500),
                body: truncate(c.body, aipanel_proto::MAX_COMMIT_BODY),
                author: truncate(c.author, 200),
                email: truncate(c.email, 200),
                ts: c.ts,
                tags: c
                    .tags
                    .into_iter()
                    .take(16)
                    .map(|t| truncate(t, 200))
                    .collect(),
                files: c
                    .files
                    .into_iter()
                    .take(aipanel_proto::MAX_COMMIT_FILES)
                    .map(|f| aipanel_proto::CommitFile {
                        path: truncate(f.path, 500),
                        orig: truncate(f.orig, 500),
                        status: truncate(f.status, 4),
                        additions: f.additions,
                        deletions: f.deletions,
                        binary: f.binary,
                    })
                    .collect(),
                additions: c.additions,
                deletions: c.deletions,
                files_truncated: c.files_truncated,
                signature: c.signature.map(|s| aipanel_proto::CommitSignature {
                    state: truncate(s.state, 20),
                    signer: truncate(s.signer, 200),
                    key: truncate(s.key, 200),
                    detail: truncate(s.detail, 500),
                }),
                branches: c
                    .branches
                    .into_iter()
                    .take(aipanel_proto::MAX_COMMIT_BRANCHES)
                    .map(|b| aipanel_proto::CommitBranch {
                        name: truncate(b.name, 200),
                        current: b.current,
                        remote: b.remote,
                    })
                    .collect(),
            });
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "commit", "id": p.id,
                                "commit": commit, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::CherryPick { id, error } => {
            // Результат переноса — только тому браузеру, который нажал кнопку.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "cherry_pick", "id": p.id,
                                "error": error.map(|e| truncate(e, 2000)),
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::GitSync {
            id,
            branch,
            ahead,
            behind,
            upstream,
            dirty,
            detached,
            empty,
            state,
            locked,
            checked_at,
            output,
            error,
        } => {
            // Итог операции и новые цифры — только тому браузеру, который её
            // запустил: он один обновит по ним шапку и панель Git.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "git_sync", "id": p.id,
                                "branch": truncate(branch, 300),
                                "ahead": ahead,
                                "behind": behind,
                                "upstream": truncate(upstream, 300),
                                "dirty": dirty,
                                "detached": detached,
                                "empty": empty,
                                "state": truncate(state, 40),
                                "locked": locked,
                                "checked_at": checked_at,
                                "output": truncate(output, 8000),
                                "error": error.map(|e| truncate(e, 8000)),
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::CommitDiff {
            id,
            text,
            truncated,
            error,
        } => {
            // Патч файла — только тому браузеру, который открыл вкладку диффа.
            let text = truncate(text, usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX));
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "commit_diff", "id": p.id,
                                "text": text, "truncated": truncated, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::CommitFile {
            id,
            text,
            truncated,
            error,
        } => {
            // Файл из коммита — только тому браузеру, который открыл вкладку.
            let text = truncate(text, usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX));
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "commit_file", "id": p.id,
                                "text": text, "truncated": truncated, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Definition {
            id,
            name,
            definitions,
            error,
        } => {
            // Объявления символа — только тому браузеру, который нажал на имя.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    let definitions: Vec<serde_json::Value> = definitions
                        .into_iter()
                        .take(MAX_DEFINITIONS)
                        .map(|d| {
                            json!({
                                "path": truncate(d.path, 4096),
                                "line": d.line,
                                "column": d.column,
                                "name": truncate(d.name, 200),
                                "kind": truncate(d.kind, 40),
                                "changed": d.changed,
                            })
                        })
                        .collect();
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "definition", "id": p.id,
                                "name": truncate(name, 200),
                                "definitions": definitions, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Usages {
            id,
            name,
            usages,
            error,
        } => {
            // Использования символа — только тому браузеру, который попросил.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    let usages: Vec<serde_json::Value> = usages
                        .into_iter()
                        .take(MAX_USAGES)
                        .map(|u| {
                            json!({
                                "path": truncate(u.path, 4096),
                                "line": u.line,
                                "column": u.column,
                                "name": truncate(u.name, 200),
                                "text": truncate(u.text, 600),
                                "definition": u.definition,
                                "changed": u.changed,
                            })
                        })
                        .collect();
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({
                                "t": "usages", "id": p.id,
                                "name": truncate(name, 200),
                                "usages": usages, "error": error,
                            })
                            .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Result {
            id,
            ok,
            error,
            session,
        } => {
            // Отвечать на команду может только тот агент, которому она отправлена.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if allowed {
                if let Some(p) = inner.pending.remove(&id) {
                    if let Some(b) = inner.browsers.get(&p.browser) {
                        let _ = b.tx.try_send(
                            json!({ "t": "result", "id": p.id, "ok": ok, "error": error, "session": session })
                                .to_string(),
                        );
                    }
                }
            }
        }
        AgentMsg::Image {
            id,
            mime,
            data,
            error,
        } => {
            // Картинку принимаем только от того агента, у которого её просили.
            let allowed = inner
                .images
                .get(&id)
                .is_some_and(|w| w.owner == owner && w.agent == agent);
            if !allowed {
                return None;
            }
            let wait = inner.images.remove(&id)?;
            let result = match error {
                Some(e) => Err(e),
                None if !IMAGE_MIMES.contains(&mime.as_str()) => {
                    Err("неизвестный тип картинки".into())
                }
                None => match aipanel_proto::b64::decode(&data) {
                    Some(bytes) if bytes.len() as u64 <= MAX_IMAGE_BYTES => Ok((mime, bytes)),
                    Some(_) => Err("картинка слишком большая".into()),
                    None => Err("агент прислал повреждённые данные".into()),
                },
            };
            let _ = wait.tx.send(result);
        }
        AgentMsg::AttachReady { id } => {
            // «Файл открыт» — тому же браузеру, что и итоговый путь, и только от
            // того агента, которому команда ушла.
            let p = inner
                .pending
                .get(&id)
                .filter(|p| p.owner == owner && p.agent == agent)?;
            if let Some(b) = inner.browsers.get(&p.browser) {
                let _ =
                    b.tx.try_send(json!({ "t": "attach_ready", "id": p.id }).to_string());
            }
            // Картинку из буфера обмена сервер шлёт сам: файл открыт — можно
            // отправлять первые части.
            if let Some(s) = inner.staged_out.get_mut(&id) {
                s.ready = true;
            }
            inner.pump_staged(&id);
        }
        AgentMsg::AttachProgress { id, seq, got } => {
            let p = inner
                .pending
                .get(&id)
                .filter(|p| p.owner == owner && p.agent == agent)?;
            if let Some(b) = inner.browsers.get(&p.browser) {
                let _ = b.tx.try_send(
                    json!({ "t": "attach_progress", "id": p.id, "seq": seq, "got": got })
                        .to_string(),
                );
            }
            // Часть записана — можно отправить следующую.
            if let Some(s) = inner.staged_out.get_mut(&id) {
                s.acked = s.acked.max(seq + 1);
            }
            inner.pump_staged(&id);
        }
        AgentMsg::Attached { id, path, error } => {
            // Путь — только тому браузеру, который прикрепил файл, и только от
            // того агента, которому команда была отправлена.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if !allowed {
                return None;
            }
            if let Some(p) = inner.pending.remove(&id) {
                // Передача могла сорваться до конца: снимаем её с учёта, иначе
                // часть, пришедшая следом, уйдёт агенту в никуда.
                inner.uploads.retain(|_, up| up.cmd != id);
                // Картинка из буфера обмена доехала (или сорвалась): её байты
                // больше не нужны.
                inner.staged_out.remove(&id);
                if let Some(b) = inner.browsers.get(&p.browser) {
                    let path = truncate(path, MAX_ATTACH_PATH);
                    let _ = b.tx.try_send(
                        json!({ "t": "attached", "id": p.id, "path": path, "error": error })
                            .to_string(),
                    );
                }
            }
        }
        AgentMsg::Transcript { id, text, error } => {
            // Текст — только тому браузеру, который попросил распознать, и только
            // от того агента, которому запись отправлена.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if !allowed {
                return None;
            }
            if let Some(p) = inner.pending.remove(&id) {
                if let Some(b) = inner.browsers.get(&p.browser) {
                    let text = truncate(text, MAX_TRANSCRIPT);
                    let _ = b.tx.try_send(
                        json!({ "t": "transcript", "id": p.id, "text": text, "error": error })
                            .to_string(),
                    );
                }
            }
        }
        AgentMsg::Pdf { id, data, error } => {
            // PDF — только тому браузеру, который попросил экспорт, и только от
            // того агента, которому задание отправлено.
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if !allowed {
                return None;
            }
            if let Some(p) = inner.pending.remove(&id) {
                let (data, error) = match error {
                    Some(e) => (String::new(), Some(truncate(e, 1000))),
                    None => match aipanel_proto::b64::decode(&data) {
                        Some(bytes)
                            if bytes.len() as u64 <= MAX_PDF_BYTES
                                && bytes.starts_with(b"%PDF-") =>
                        {
                            (data, None)
                        }
                        Some(_) => (
                            String::new(),
                            Some("агент прислал повреждённый или слишком большой PDF".into()),
                        ),
                        None => (
                            String::new(),
                            Some("агент прислал повреждённые данные PDF".into()),
                        ),
                    },
                };
                if let Some(b) = inner.browsers.get(&p.browser) {
                    let _ = b.tx.try_send(
                        json!({ "t": "export_pdf", "id": p.id, "data": data, "error": error })
                            .to_string(),
                    );
                }
            }
        }
        AgentMsg::Screen {
            id,
            index,
            count,
            label,
            width,
            height,
            data,
        } => {
            // Снимок идёт тому браузеру, который его попросил, и только от того
            // агента, которому команда была отправлена.
            let p = inner.pending.get(&id)?;
            if p.owner != owner || p.agent != agent {
                return None;
            }
            // Кривой ответ агента не пересылаем: панель по нему строит страницы.
            if count == 0 || count > MAX_SCREENS || index >= count || width == 0 || height == 0 {
                return None;
            }
            // В base64 картинка вырастает на треть; больше сообщения WebSocket
            // агент всё равно отправить не смог бы.
            if data.len() > MAX_SCREEN_BYTES * 4 / 3 + 8 {
                return None;
            }
            let (browser, orig_id, label) = (p.browser, p.id.clone(), truncate(label, 64));
            if let Some(b) = inner.browsers.get(&browser) {
                let _ = b.tx.try_send(
                    json!({
                        "t": "screen", "id": orig_id, "index": index, "count": count,
                        "label": label, "width": width, "height": height, "data": data,
                    })
                    .to_string(),
                );
            }
        }
        AgentMsg::Screens { id, error } => {
            let allowed = inner
                .pending
                .get(&id)
                .is_some_and(|p| p.owner == owner && p.agent == agent);
            if !allowed {
                return None;
            }
            if let Some(p) = inner.pending.remove(&id) {
                if let Some(b) = inner.browsers.get(&p.browser) {
                    let text = json!({ "t": "screens", "id": p.id, "error": error }).to_string();
                    let _ = b.tx.try_send(text);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use aipanel_proto::{FilesState, GitState, TerminalState};

    #[test]
    fn reconnect_keeps_known_list_and_panel_state() {
        let mut inner = crate::Inner::default();
        let key = ("alice".to_string(), "pc".to_string());
        inner.agents.insert(
            key.clone(),
            AgentEntry {
                conn: 1,
                tx: None,
                os: "windows".into(),
                version: "25.58".into(),
                tools: None,
                sessions: Vec::new(),
                limits: Vec::new(),
                pins: vec!["claude:a".into()],
                closed: vec!["dir:c:\\api".into()],
                collapsed: vec!["claude:p".into()],
                files: FilesState::default(),
                git: GitState::default(),
                terminal: TerminalState::default(),
            },
        );
        let (tx, _rx) = mpsc::channel(4);
        attach_agent(&mut inner, key.clone(), 2, tx, "windows".into(), "25.58".into(), None);
        let a = &inner.agents[&key];
        assert_eq!(a.conn, 2);
        assert_eq!(a.pins, ["claude:a"]);
        assert_eq!(a.closed, ["dir:c:\\api"]);
        assert_eq!(a.collapsed, ["claude:p"]);
    }
}
