//! Ссылки на просмотр сессии по уникальному адресу `/s/<токен>`.
//!
//! Токен — 32 случайных байта, а не ключ сессии: по ссылке нельзя ни узнать
//! имя агента и сессию, ни открыть обычную панель. Сервер помнит только
//! SHA-256 токена, поэтому таблица ссылок в памяти не содержит готовых ключей.
//! Сама ссылка даёт доступ лишь к чтению переписки выбранной сессии: входящие
//! команды, кроме догрузки ранних сообщений и проверки связи, отбрасываются, а
//! исходящие сообщения проходят через белый список. В ленту попадают только
//! текстовые сообщения человека и ответы агента: размышления (`thinking`),
//! вызовы инструментов, их результаты, диффы, уведомления и ленты подагентов
//! вырезаются. Ни файлы, ни коммиты, ни черновики, ни список сессий, ни
//! состояние агентов в такой браузер не попадают.

use std::collections::HashSet;

use aipanel_proto::{Item, ServerMsg, ShareLink, MAX_SHARE_LINKS};
use rand_core::{OsRng, RngCore};
use serde_json::{json, Value};

use crate::{
    auth::{hex_encode, unix_now},
    ws_agent::safe_id,
    ws_browser::{valid_session, BrowserMsg},
    App, Inner, ShareEntry,
};

/// Сколько живёт ссылка. По истечении срока сервер перестаёт её принимать,
/// даже если агент ещё помнит ключ.
pub(crate) const SHARE_TTL: u64 = 7 * 24 * 60 * 60;
/// Длина токена ссылки в случайных байтах: 256 бит.
pub(crate) const TOKEN_BYTES: usize = 32;
/// Длина токена в hex-символах.
pub(crate) const TOKEN_LEN: usize = TOKEN_BYTES * 2;

/// Что нужно открытому по ссылке браузеру, чтобы работать с лентой.
#[derive(Clone)]
pub(crate) struct ShareBind {
    /// Ключ записи списка ссылок (SHA-256 токена), по нему ссылку отзывают.
    pub(crate) key: String,
    pub(crate) owner: String,
    pub(crate) agent: String,
    pub(crate) session: String,
    /// Секунды с эпохи Unix.
    pub(crate) expires_at: u64,
}

impl ShareBind {
    /// Срок ссылки вышел: соединение пора закрыть.
    pub(crate) fn expired(&self) -> bool {
        unix_now() >= self.expires_at
    }
}

/// Токен ссылки: 64 строчные шестнадцатеричные цифры.
pub(crate) fn valid_token(token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// Ключ записи ссылки: SHA-256 токена в hex. В памяти сервера и на диске
/// агента хранится именно он, а не сам токен.
pub(crate) fn token_key(token: &str) -> String {
    use sha2::{Digest, Sha256};
    hex_encode(<Sha256 as Digest>::digest(token.as_bytes()).as_slice())
}

fn new_token() -> String {
    let mut bytes = [0u8; TOKEN_BYTES];
    OsRng.fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

/// Создать новую ссылку на сессию, заменив прежнюю. Возвращает токен и срок
/// действия в секундах с эпохи Unix.
pub(crate) fn create(
    inner: &mut Inner,
    owner: &str,
    agent: &str,
    session: &str,
) -> Result<(String, u64), String> {
    if !valid_session(session) {
        return Err("некорректная сессия".into());
    }
    // Ссылку хранит агент: без него после перезапуска сервера она бы пропала.
    let online = inner
        .agents
        .get(&(owner.to_owned(), agent.to_owned()))
        .and_then(|a| a.tx.as_ref())
        .is_some();
    if !online {
        return Err("агент не в сети".into());
    }
    prune_expired(inner);
    let mut token = new_token();
    let mut key = token_key(&token);
    while inner.shares.contains_key(&key) {
        token = new_token();
        key = token_key(&token);
    }
    let expires_at = unix_now().saturating_add(SHARE_TTL);
    // Одна активная ссылка на сессию: новая сразу отзывает прежнюю.
    let old: Vec<String> = inner
        .shares
        .iter()
        .filter(|(_, e)| e.owner == owner && e.agent == agent && e.session == session)
        .map(|(k, _)| k.clone())
        .collect();
    if !inner.to_agent(
        owner,
        agent,
        ServerMsg::ShareSet {
            session: session.to_owned(),
            key: key.clone(),
            expires_at: i64::try_from(expires_at).unwrap_or(i64::MAX),
        },
    ) {
        return Err("агент не в сети".into());
    }
    inner
        .share_removals
        .remove(&(owner.to_owned(), agent.to_owned(), session.to_owned()));
    close_browsers(inner, &old);
    for k in old {
        inner.shares.remove(&k);
    }
    // Предел на одного агента: вытесняем самые старые по сроку ссылки только
    // этого же агента, чужие и других пользователей не трогаем.
    let mut own: Vec<(String, u64)> = inner
        .shares
        .iter()
        .filter(|(_, e)| e.owner == owner && e.agent == agent)
        .map(|(k, e)| (k.clone(), e.expires_at))
        .collect();
    while own.len() >= MAX_SHARE_LINKS {
        let Some((oldest, _)) = own.iter().min_by_key(|(_, at)| *at).cloned() else {
            break;
        };
        own.retain(|(k, _)| k != &oldest);
        close_browsers(inner, std::slice::from_ref(&oldest));
        inner.shares.remove(&oldest);
    }
    inner.shares.insert(
        key.clone(),
        ShareEntry {
            owner: owner.to_owned(),
            agent: agent.to_owned(),
            session: session.to_owned(),
            expires_at,
        },
    );
    Ok((token, expires_at))
}

/// Отозвать все ссылки сессии. Существующие соединения по ним закрываются.
pub(crate) fn revoke(
    inner: &mut Inner,
    owner: &str,
    agent: &str,
    session: &str,
) -> Result<(), String> {
    if !valid_session(session) {
        return Err("некорректная сессия".into());
    }
    let online = inner.to_agent(
        owner,
        agent,
        ServerMsg::ShareRemove {
            session: session.to_owned(),
        },
    );
    if !online {
        // Агент был не в сети: отзыв всё равно действует сразу, а при
        // подключении агент получит удаление и не вернёт старую ссылку.
        inner.share_removals.insert((
            owner.to_owned(),
            agent.to_owned(),
            session.to_owned(),
        ));
    }
    remove_session(inner, owner, agent, session);
    Ok(())
}

/// Убрать из памяти сервера ссылки сессии и закрыть открытые по ним вкладки.
pub(crate) fn remove_session(inner: &mut Inner, owner: &str, agent: &str, session: &str) {
    let keys: Vec<String> = inner
        .shares
        .iter()
        .filter(|(_, e)| e.owner == owner && e.agent == agent && e.session == session)
        .map(|(k, _)| k.clone())
        .collect();
    close_browsers(inner, &keys);
    for key in keys {
        inner.shares.remove(&key);
    }
}

/// Есть ли у сессии действующая ссылка на просмотр. Возвращает срок её
/// действия в секундах с эпохи Unix; `None` — ссылки нет или она истекла.
pub(crate) fn active_until(inner: &Inner, owner: &str, agent: &str, session: &str) -> Option<u64> {
    let now = unix_now();
    inner
        .shares
        .values()
        .filter(|e| e.owner == owner && e.agent == agent && e.session == session && e.expires_at > now)
        .map(|e| e.expires_at)
        .max()
}

/// Найти ссылку по токену. Просроченная ссылка удаляется и не принимается.
pub(crate) fn lookup(inner: &mut Inner, token: &str) -> Option<ShareBind> {
    if !valid_token(token) {
        return None;
    }
    let key = token_key(token);
    let entry = inner.shares.get(&key)?;
    if unix_now() >= entry.expires_at {
        inner.shares.remove(&key);
        return None;
    }
    Some(ShareBind {
        key,
        owner: entry.owner.clone(),
        agent: entry.agent.clone(),
        session: entry.session.clone(),
        expires_at: entry.expires_at,
    })
}

/// Список ссылок, пришедший от агента после `Hello`. Заменяет прежние записи
/// этого агента: агент — владелец списка и после перезапуска сервера присылает
/// актуальные ссылки. Соединения по исчезнувшим ссылкам закрываются.
pub(crate) fn sync_from_agent(inner: &mut Inner, owner: &str, agent: &str, links: Vec<ShareLink>) {
    let now = unix_now();
    let previous: Vec<String> = inner
        .shares
        .iter()
        .filter(|(_, e)| e.owner == owner && e.agent == agent)
        .map(|(k, _)| k.clone())
        .collect();
    let incoming_sessions: HashSet<String> = links.iter().map(|l| l.session.clone()).collect();
    let mut keep = HashSet::new();
    for link in links.into_iter().take(MAX_SHARE_LINKS) {
        if !valid_key(&link.key)
            || !valid_session(&link.session)
            || u64::try_from(link.expires_at).map_or(true, |at| at <= now)
            || inner.share_removals.contains(&(
                owner.to_owned(),
                agent.to_owned(),
                link.session.clone(),
            ))
        {
            continue;
        }
        keep.insert(link.key.clone());
        inner.shares.insert(
            link.key,
            ShareEntry {
                owner: owner.to_owned(),
                agent: agent.to_owned(),
                session: link.session,
                expires_at: u64::try_from(link.expires_at).unwrap_or(u64::MAX),
            },
        );
    }
    // Подтверждение от агента пришло: отозванной ссылки в его списке уже нет —
    // пометку можно снять.
    inner.share_removals.retain(|(o, a, session)| {
        !(o == owner && a == agent && !incoming_sessions.contains(session))
    });
    let gone: Vec<String> = previous
        .into_iter()
        .filter(|key| !keep.contains(key))
        .collect();
    close_browsers(inner, &gone);
    for key in gone {
        inner.shares.remove(&key);
    }
}

fn valid_key(key: &str) -> bool {
    key.len() == 64
        && key
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn prune_expired(inner: &mut Inner) {
    let now = unix_now();
    let expired: Vec<String> = inner
        .shares
        .iter()
        .filter(|(_, e)| now >= e.expires_at)
        .map(|(k, _)| k.clone())
        .collect();
    close_browsers(inner, &expired);
    for key in expired {
        inner.shares.remove(&key);
    }
}

/// Закрыть вкладки, открытые по перечисленным ссылкам. Снятая запись браузера
/// роняет отправителя, и цикл соединения закрывает сокет; подписку на ленту у
/// агента снимаем сразу, чтобы не держать её без наблюдателей.
fn close_browsers(inner: &mut Inner, keys: &[String]) {
    if keys.is_empty() {
        return;
    }
    let ids: Vec<u64> = inner
        .share_browsers
        .iter()
        .filter(|(_, key)| keys.iter().any(|k| k == *key))
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        inner.share_browsers.remove(&id);
        inner.unwatch(id);
        inner.browsers.remove(&id);
        inner.browser_sessions.remove(&id);
        inner.mobile_browsers.remove(&id);
    }
}

/// Пропустить входящую команду браузера, открытого по ссылке. Разрешены
/// только догрузка ранней переписки и служебная проверка связи; имена агента
/// и сессии всегда берутся из привязки ссылки, а не из присланного браузером
/// JSON.
pub(crate) fn incoming(bind: &ShareBind, msg: &BrowserMsg) -> Option<BrowserMsg> {
    match msg {
        BrowserMsg::Ping => Some(BrowserMsg::Ping),
        BrowserMsg::Older { .. } => Some(BrowserMsg::Older {
            agent: bind.agent.clone(),
            session: bind.session.clone(),
        }),
        _ => None,
    }
}

/// Пропустить исходящее сообщение сервера в браузер по ссылке. Возвращает
/// `None` для всего, что не относится к просмотру ленты; в разрешённых
/// сообщениях убирает размышления и подменяет имена агента и сессии на
/// нейтральные, чтобы наружу не ушли даже их идентификаторы.
pub(crate) fn outbound(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let kind = value.get("t").and_then(Value::as_str)?;
    match kind {
        "pong" => Some(json!({ "t": "pong" }).to_string()),
        "history" => {
            let items = clean_items(value.get("items"));
            let drop = clean_drop(value.get("drop"));
            Some(
                json!({
                    "t": "history",
                    "agent": "shared",
                    "session": "shared",
                    "reset": value.get("reset").and_then(Value::as_bool).unwrap_or(false),
                    "items": items,
                    "drop": drop,
                    "more": value.get("more").and_then(Value::as_bool).unwrap_or(false),
                })
                .to_string(),
            )
        }
        "older" => {
            let items = clean_items(value.get("items"));
            Some(
                json!({
                    "t": "older",
                    "agent": "shared",
                    "session": "shared",
                    "items": items,
                    "more": value.get("more").and_then(Value::as_bool).unwrap_or(false),
                })
                .to_string(),
            )
        }
        "sub_history" => {
            let sub = value.get("sub").and_then(Value::as_str)?;
            if !safe_id(sub) {
                return None;
            }
            let items = clean_items(value.get("items"));
            Some(
                json!({
                    "t": "sub_history",
                    "agent": "shared",
                    "session": "shared",
                    "sub": sub,
                    "reset": value.get("reset").and_then(Value::as_bool).unwrap_or(false),
                    "items": items,
                    "more": value.get("more").and_then(Value::as_bool).unwrap_or(false),
                })
                .to_string(),
            )
        }
        _ => None,
    }
}

/// Элементы ленты, которые можно показать по ссылке: только текстовые
/// сообщения человека и ответы агента. Размышления, вызовы инструментов, их
/// результаты, диффы и служебные строки содержат внутренние команды и пути и
/// наружу не уходят. Разбираем через `Item`, чтобы в JSON попали только
/// известные поля и ничего лишнего.
fn clean_items(raw: Option<&Value>) -> Vec<Value> {
    raw.and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|value| {
                    let item: Item = serde_json::from_value(value.clone()).ok()?;
                    if !is_visible(&item) {
                        return None;
                    }
                    serde_json::to_value(item).ok()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Видно ли сообщение по общей ссылке: только переписка человека и агента.
fn is_visible(item: &Item) -> bool {
    item.kind == "text" && matches!(item.role.as_str(), "user" | "assistant")
}

fn clean_drop(raw: Option<&Value>) -> Vec<String> {
    raw.and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .filter(|id| !id.is_empty() && id.chars().count() <= aipanel_proto::MAX_ITEM_ID)
                .filter(|id| !id.chars().any(char::is_control))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Страница `/s/<токен>`: если ссылка неизвестна или срок её действия истёк —
/// 404. Страница сама по себе статическая и не содержит данных сессии.
pub(crate) async fn share_page(
    axum::extract::State(app): axum::extract::State<std::sync::Arc<App>>,
    axum::extract::Path(token): axum::extract::Path<String>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let found = {
        let mut inner = app.lock();
        lookup(&mut inner, &token).is_some()
    };
    if !found {
        return (
            axum::http::StatusCode::NOT_FOUND,
            [("content-type", "text/plain; charset=utf-8")],
            "ссылка недействительна или срок её действия истёк",
        )
            .into_response();
    }
    crate::assets::share_page_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentEntry;

    fn online() -> (Inner, tokio::sync::mpsc::Receiver<ServerMsg>) {
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                conn: 1,
                tx: Some(tx),
                os: "linux".into(),
                version: "1".into(),
                tools: None,
                sessions: Vec::new(),
                limits: Vec::new(),
                pins: Vec::new(),
                closed: Vec::new(),
                collapsed: Vec::new(),
                files: aipanel_proto::FilesState::default(),
                git: aipanel_proto::GitState::default(),
                terminal: aipanel_proto::TerminalState::default(),
            },
        );
        (inner, rx)
    }

    fn item(id: &str, kind: &str, text: &str) -> Value {
        json!({
            "id": id, "ts": 1, "role": "assistant", "kind": kind, "text": text,
        })
    }

    #[test]
    fn outbound_strips_thinking_and_only_allows_feed() {
        let history = json!({
            "t": "history", "agent": "alice-pc", "session": "claude:secret",
            "reset": true, "more": true, "page": 40,
            "items": [
                item("u:1", "text", "вопрос"),
                item("a:1", "thinking", "приватные размышления"),
                item("a:2", "tool_use", "ls"),
                item("u:2", "tool_result", "вывод инструмента"),
                item("a:3", "diff", "патч файла"),
                item("a:4", "text", "ответ"),
            ],
            "drop": ["a:1"],
        })
        .to_string();
        let clean = outbound(&history).expect("история разрешена");
        assert!(!clean.contains("размышления"));
        assert!(!clean.contains("вывод инструмента"));
        assert!(!clean.contains("патч файла"));
        assert!(!clean.contains("claude:secret"));
        let parsed: Value = serde_json::from_str(&clean).unwrap();
        assert_eq!(parsed["agent"], "shared");
        assert_eq!(parsed["session"], "shared");
        assert_eq!(parsed["items"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["items"][0]["text"], "вопрос");
        assert_eq!(parsed["items"][1]["text"], "ответ");
        assert_eq!(parsed["reset"], true);
        assert_eq!(parsed["more"], true);
        assert!(parsed.get("page").is_none());

        // Всё, что раскрывает состояние агентов, файлов, коммитов и прочего,
        // наружу по ссылке не уходит.
        for kind in [
            "agents", "prompts", "tasks", "subagents", "favorites", "draft", "folds",
            "schedules", "commands", "models", "search", "files", "branches", "file_text",
            "commits", "commit", "commit_diff", "file_icons", "git_sync", "terminal",
            "scroll", "result", "share_link", "share_revoked", "dirs", "launch_state",
        ] {
            let msg = json!({ "t": kind, "agent": "a", "session": "s" }).to_string();
            assert!(outbound(&msg).is_none(), "{kind} не должен уходить по ссылке");
        }
        assert_eq!(outbound(r#"{"t":"pong"}"#).unwrap(), r#"{"t":"pong"}"#);
    }

    #[test]
    fn outbound_filters_subagent_history_and_keeps_only_sub() {
        let msg = json!({
            "t": "sub_history", "agent": "a", "session": "s", "sub": "sub_1",
            "reset": true, "error": "/home/user/private/path",
            "items": [item("s:1", "thinking", "секрет"), item("s:2", "text", "ответ")],
        })
        .to_string();
        let clean = outbound(&msg).expect("лента подагента разрешена");
        assert!(!clean.contains("секрет"));
        assert!(!clean.contains("/home/user"));
        let parsed: Value = serde_json::from_str(&clean).unwrap();
        assert_eq!(parsed["sub"], "sub_1");
        assert_eq!(parsed["items"].as_array().unwrap().len(), 1);
        let bad = json!({
            "t": "sub_history", "sub": "../escape", "reset": true, "items": [],
        })
        .to_string();
        assert!(outbound(&bad).is_none());
    }

    #[test]
    fn incoming_ignores_everything_except_reading() {
        let bind = ShareBind {
            key: "k".repeat(64),
            owner: "alice".into(),
            agent: "pc".into(),
            session: "claude:s1".into(),
            expires_at: u64::MAX,
        };
        let older = incoming(&bind, &BrowserMsg::Older {
                agent: "other".into(),
                session: "claude:other".into(),
            },
        )
        .expect("догрузка разрешена");
        assert!(matches!(
            older,
            BrowserMsg::Older { ref agent, ref session } if agent == "pc" && session == "claude:s1"
        ));
        assert!(incoming(&bind, &BrowserMsg::Ping).is_some());
        // Любая запись, лента подагента и всё, что не чтение переписки,
        // отбрасывается.
        let forbidden = [
            BrowserMsg::Unwatch,
            BrowserMsg::Watch { agent: "pc".into(), session: "claude:s1".into() },
            BrowserMsg::WatchSub {
                agent: "pc".into(),
                session: "claude:s1".into(),
                sub: "sub_1".into(),
            },
            BrowserMsg::UnwatchSub {
                agent: "pc".into(),
                session: "claude:s1".into(),
                sub: "sub_1".into(),
            },
            BrowserMsg::Send { id: "1".into(), agent: "pc".into(), session: "claude:s1".into(), text: "x".into() },
            BrowserMsg::Interrupt { id: "1".into(), agent: "pc".into(), session: "claude:s1".into() },
            BrowserMsg::ShareCreate { id: "1".into(), agent: "pc".into(), session: "claude:s1".into() },
            BrowserMsg::ShareRevoke { id: "1".into(), agent: "pc".into(), session: "claude:s1".into() },
            BrowserMsg::Delete { id: "1".into(), agent: "pc".into(), session: "claude:s1".into(), close: false },
            BrowserMsg::Files { id: "1".into(), agent: "pc".into(), session: "claude:s1".into(), path: String::new(), rev: String::new() },
            BrowserMsg::Commits { id: "1".into(), agent: "pc".into(), session: "claude:s1".into(), limit: 0, skip: 0, query: String::new(), regex: false, case_sensitive: false, branch: String::new(), user: String::new(), since: 0, until: 0 },
            BrowserMsg::Favorites { agent: "pc".into(), session: "claude:s1".into() },
            BrowserMsg::Draft { agent: "pc".into(), session: "claude:s1".into(), text: "x".into() },
        ];
        for msg in forbidden {
            assert!(incoming(&bind, &msg).is_none());
        }
        // Из исходящей ленты подагента тоже остаётся только переписка.
        let sub_out = json!({
            "t": "sub_history", "agent": "a", "session": "s", "sub": "sub_1",
            "reset": true, "items": [item("s:1", "thinking", "секрет"), item("s:2", "tool_use", "ls"), item("s:3", "text", "ответ")],
        })
        .to_string();
        let parsed: Value = serde_json::from_str(&outbound(&sub_out).unwrap()).unwrap();
        assert_eq!(parsed["items"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["items"][0]["text"], "ответ");
    }

    #[test]
    fn creates_rotates_restores_and_revokes_links() {
        let (mut inner, mut rx) = online();
        let (token, expires_at) = create(&mut inner, "alice", "pc", "claude:s1").unwrap();
        assert!(valid_token(&token));
        assert_eq!(token.len(), TOKEN_LEN);
        assert!(expires_at > unix_now());
        // Агент получает только SHA-256 токена, а не сам токен.
        match rx.try_recv().unwrap() {
            ServerMsg::ShareSet { session, key, expires_at: at } => {
                assert_eq!(session, "claude:s1");
                assert_eq!(key, token_key(&token));
                assert_ne!(key, token);
                assert_eq!(u64::try_from(at).unwrap(), expires_at);
            }
            other => panic!("неожиданное сообщение агенту: {other:?}"),
        }
        assert_eq!(
            active_until(&inner, "alice", "pc", "claude:s1"),
            Some(expires_at)
        );
        assert!(active_until(&inner, "bob", "pc", "claude:s1").is_none());
        assert!(active_until(&inner, "alice", "pc", "claude:other").is_none());
        let bind = lookup(&mut inner, &token).expect("ссылка найдена");
        assert_eq!((bind.owner.as_str(), bind.agent.as_str(), bind.session.as_str()), ("alice", "pc", "claude:s1"));
        assert!(lookup(&mut inner, &"a".repeat(64)).is_none());
        assert!(lookup(&mut inner, &token[..63]).is_none());

        // Новая ссылка той же сессии заменяет прежнюю и закрывает старую вкладку.
        inner.share_browsers.insert(7, token_key(&token));
        let (fresh, _) = create(&mut inner, "alice", "pc", "claude:s1").unwrap();
        assert_ne!(fresh, token);
        assert!(lookup(&mut inner, &token).is_none());
        assert!(lookup(&mut inner, &fresh).is_some());
        assert!(!inner.share_browsers.contains_key(&7));
        let key = token_key(&fresh);
        rx.try_recv().unwrap();

        // После перезапуска сервера ссылки приходят от агента (только хэши).
        let mut restored = Inner::default();
        sync_from_agent(
            &mut restored,
            "alice",
            "pc",
            vec![ShareLink {
                key: key.clone(),
                session: "claude:s1".into(),
                expires_at: i64::try_from(expires_at).unwrap(),
            }],
        );
        assert!(lookup(&mut restored, &fresh).is_some());
        lookup(&mut restored, &fresh).unwrap();
        revoke(&mut restored, "alice", "pc", "claude:s1").unwrap();
        assert!(lookup(&mut restored, &fresh).is_none());
    }

    #[test]
    fn expired_and_foreign_tokens_are_refused() {
        let (mut inner, _rx) = online();
        let (token, _) = create(&mut inner, "alice", "pc", "claude:s1").unwrap();
        let key = token_key(&token);
        inner.shares.get_mut(&key).unwrap().expires_at = unix_now().saturating_sub(1);
        assert!(active_until(&inner, "alice", "pc", "claude:s1").is_none());
        assert!(lookup(&mut inner, &token).is_none());
        assert!(!inner.shares.contains_key(&key));
        // Отозвать или создать от имени чужого агента нельзя и без онлайн-агента.
        assert!(create(&mut inner, "bob", "pc", "claude:s1").is_err());
        assert!(create(&mut inner, "alice", "other", "claude:s1").is_err());
        assert!(create(&mut inner, "alice", "pc", "bad-key").is_err());
        // Отзыв без агента в сети снимает ссылку сразу и помнит отзыв для агента.
        assert!(revoke(&mut inner, "alice", "other", "claude:s1").is_ok());
        assert!(inner.share_removals.contains(&("alice".into(), "other".into(), "claude:s1".into())));
        // Слишком старые/битые ссылки от агента не принимаются.
        let mut fresh = Inner::default();
        sync_from_agent(
            &mut fresh,
            "alice",
            "pc",
            vec![
                ShareLink { key: "bad".into(), session: "claude:s1".into(), expires_at: 9_999_999_999 },
                ShareLink { key: "a".repeat(64), session: "bad".into(), expires_at: 9_999_999_999 },
                ShareLink { key: "b".repeat(64), session: "claude:s1".into(), expires_at: 1 },
            ],
        );
        assert!(fresh.shares.is_empty());
    }
}
