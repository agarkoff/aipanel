//! Вход в панель: пользователи из `PANEL_USERS`, cookie с подписью и
//! проверка, что WebSocket пришёл со своей страницы.

use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{ws_agent::valid_name, App, User};

pub(crate) const COOKIE: &str = "aipanel_session";
/// Сколько живёт вход в браузере. Столько же стоит Max-Age cookie.
pub(crate) const SESSION_LIFETIME: u64 = 30 * 24 * 60 * 60;
/// Допустимый разбег часов при проверке времени выдачи входа.
pub(crate) const SESSION_SKEW: u64 = 300;
/// Сравнение без раннего выхода, чтобы время ответа не выдавало совпавший префикс.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub(crate) fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

pub(crate) fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// WebSocket из браузера принимается только со своей страницы.
pub(crate) fn origin_ok(headers: &HeaderMap) -> bool {
    let Some(origin) = header_str(headers, "origin") else {
        return true; // не браузер; cookie всё равно обязательна
    };
    let origin_host = origin.split_once("://").map_or(origin, |(_, h)| h);
    [
        header_str(headers, "host"),
        header_str(headers, "x-forwarded-host"),
    ]
    .into_iter()
    .flatten()
    .any(|h| h.eq_ignore_ascii_case(origin_host))
}

/// Ключ подписи входа: пароль и токен агента этого пользователя. Подпись
/// привязывает cookie к текущим учётным данным, поэтому смена любого из двух
/// завершает прежние входы пользователя.
pub(crate) fn session_key(user: &User) -> Vec<u8> {
    let mut key = Vec::with_capacity(user.password.len() + user.token.len() + 24);
    key.extend_from_slice(b"aipanel-session-v1\0");
    key.extend_from_slice(user.password.as_bytes());
    key.push(0);
    key.extend_from_slice(user.token.as_bytes());
    key
}

/// Значение cookie входа: `<hex(имя)>.<время выдачи>.<номер>.<подпись>`.
/// Случайный номер различает входы одного пользователя, вошедшие в одну
/// секунду (и вход после перезапуска), чтобы выход из одного браузера не
/// закрывал остальные. Подпись проверяется по текущим учётным данным, поэтому
/// cookie переживает перезапуск и передеплой. Отозванные `logout` входы сервер
/// помнит в памяти процесса (`Inner::revoked`).
pub(crate) fn session_cookie(user: &User, name: &str, issued: u64, nonce: u64) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&session_key(user)).expect("HMAC accepts keys of any size");
    mac.update(name.as_bytes());
    mac.update(b"\0");
    mac.update(issued.to_string().as_bytes());
    mac.update(b"\0");
    mac.update(nonce.to_string().as_bytes());
    format!(
        "{}.{issued}.{nonce}.{}",
        hex_encode(name.as_bytes()),
        hex_encode(&mac.finalize().into_bytes())
    )
}

/// Ключ записи об отозванном входе: хэш значения cookie. Сам cookie в
/// таблице не хранится — утечка дампа памяти не даёт готовых ключей входа.
pub(crate) fn session_id(value: &str) -> String {
    hex_encode(&Sha256::digest(value.as_bytes()))
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        // Запись в String не ошибается.
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(crate) fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}
#[derive(Deserialize)]
pub(crate) struct Login {
    pub(crate) password: String,
}

/// Сколько неудачных попыток с одного адреса закрывают вход на время.
pub(crate) const LOGIN_LIMIT: u32 = 10;
/// Окно, за которое считаются неудачные попытки.
pub(crate) const LOGIN_WINDOW: Duration = Duration::from_secs(60);
/// Первая пауза после исчерпания попыток; каждая следующая вдвое длиннее.
pub(crate) const LOGIN_BLOCK: Duration = Duration::from_secs(30);
/// Предел роста паузы.
pub(crate) const LOGIN_BLOCK_MAX: Duration = Duration::from_secs(15 * 60);
/// Пауза ответа на неверный пароль: перебор с одного адреса почти бесполезен.
pub(crate) const LOGIN_DELAY: Duration = Duration::from_millis(700);
/// Запись об адресе, который давно не пытался войти, забывается.
const LOGIN_IDLE: Duration = Duration::from_secs(15 * 60);
/// Сколько адресов помним одновременно: за прокси адрес приходит заголовком,
/// поэтому число адресов ничем не ограничено.
const LOGIN_CLIENTS: usize = 4096;

#[derive(Clone, Copy)]
struct Attempt {
    /// Неудачных попыток в текущем окне.
    fails: u32,
    /// Начало окна подсчёта.
    window: Instant,
    /// Сколько раз адрес подряд упирался в предел: от этого растёт пауза.
    blocks: u32,
    /// До какого времени вход с этого адреса закрыт.
    blocked_until: Option<Instant>,
    /// Когда адрес последний раз пытался войти.
    seen: Instant,
}

/// Ограничение входа по адресу клиента. Счётчик свой у каждого адреса:
/// неудачные попытки одного клиента не закрывают вход остальным. Раньше
/// счётчик был один на сервер, и десять неверных паролей от кого угодно
/// закрывали вход всем — это и было отказом в обслуживании.
#[derive(Default)]
pub(crate) struct LoginLimiter {
    clients: HashMap<IpAddr, Attempt>,
}

impl LoginLimiter {
    /// Можно ли сейчас пробовать войти; `Err` — сколько ещё ждать.
    pub(crate) fn check(&mut self, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        let Some(attempt) = self.clients.get(&ip) else {
            return Ok(());
        };
        match attempt.blocked_until {
            Some(until) if until > now => Err(until.duration_since(now)),
            _ => Ok(()),
        }
    }

    /// Пароль верный: адрес снова чист.
    pub(crate) fn success(&mut self, ip: IpAddr) {
        self.clients.remove(&ip);
    }

    /// Пароль неверный: считаем попытку и, если предел исчерпан, закрываем
    /// вход с этого адреса. Каждая следующая серия неудач даёт паузу длиннее.
    pub(crate) fn failure(&mut self, ip: IpAddr, now: Instant) {
        self.prune(now);
        let attempt = self.clients.entry(ip).or_insert(Attempt {
            fails: 0,
            window: now,
            blocks: 0,
            blocked_until: None,
            seen: now,
        });
        attempt.seen = now;
        if now.saturating_duration_since(attempt.window) > LOGIN_WINDOW {
            attempt.window = now;
            attempt.fails = 0;
            attempt.blocks = 0;
        }
        attempt.fails += 1;
        if attempt.fails >= LOGIN_LIMIT {
            attempt.blocks += 1;
            let factor = 1u32 << attempt.blocks.saturating_sub(1).min(5);
            let block = LOGIN_BLOCK.saturating_mul(factor).min(LOGIN_BLOCK_MAX);
            attempt.blocked_until = Some(now + block);
            attempt.fails = 0;
            attempt.window = now;
        }
    }

    /// Не даём карте расти без предела: при доверии прокси адреса приходят
    /// из заголовка, то есть их может быть сколько угодно.
    fn prune(&mut self, now: Instant) {
        if self.clients.len() < LOGIN_CLIENTS {
            return;
        }
        self.clients.retain(|_, attempt| {
            now.saturating_duration_since(attempt.seen) < LOGIN_IDLE
                || attempt.blocked_until.is_some_and(|until| until > now)
        });
        while self.clients.len() >= LOGIN_CLIENTS {
            let oldest = self
                .clients
                .iter()
                .min_by_key(|(_, attempt)| attempt.seen)
                .map(|(ip, _)| *ip);
            let Some(oldest) = oldest else { break };
            self.clients.remove(&oldest);
        }
    }
}

/// Адрес, с которого пришёл вход. Панель стоит за прокси, и настоящий адрес
/// клиента — последний в `X-Forwarded-For`: его дописывает ближайший прокси, а
/// всё, что клиент прислал сам, остаётся левее. Без прокси заголовок подделывается,
/// поэтому панель должна быть доступна только через него.
pub(crate) fn client_ip(headers: &HeaderMap, peer: IpAddr) -> IpAddr {
    header_str(headers, "x-forwarded-for")
        .and_then(|value| {
            value
                .split(',')
                .rev()
                .map(str::trim)
                .find_map(|part| part.parse().ok())
        })
        .unwrap_or(peer)
}

pub(crate) async fn login(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> Response {
    let ip = client_ip(&headers, peer.ip());
    let blocked = {
        let mut inner = app.lock();
        inner.login.check(ip, Instant::now())
    };
    if let Err(wait) = blocked {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            "слишком много попыток, подождите",
        )
            .into_response();
        if let Ok(secs) = HeaderValue::from_str(&wait.as_secs().max(1).to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, secs);
        }
        return resp;
    }
    // Вход по одному полю: пользователь определяется по паролю. Перебираем всех,
    // чтобы время ответа не зависело от порядка пользователей в конфиге.
    let mut user = None;
    for (name, u) in &app.users {
        if ct_eq(body.password.as_bytes(), u.password.as_bytes()) {
            user = Some(name.clone());
        }
    }
    let Some(user) = user else {
        {
            let mut inner = app.lock();
            inner.login.failure(ip, Instant::now());
        }
        if !app.login_delay.is_zero() {
            tokio::time::sleep(app.login_delay).await;
        }
        return (StatusCode::UNAUTHORIZED, "неверный пароль").into_response();
    };
    {
        let mut inner = app.lock();
        inner.login.success(ip);
    }
    let Some(token) = app.issue_session(&user) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let secure =
        header_str(&headers, "x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https"));
    let cookie = format!(
        "{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_LIFETIME}{}",
        if secure { "; Secure" } else { "" }
    );
    let mut resp = StatusCode::NO_CONTENT.into_response();
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

/// Выход: вход отзывается на сервере (старый cookie больше не действует, а
/// открытые вкладки этой сессии закрываются), браузеру cookie очищается.
pub(crate) async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(value) = cookie(&headers, COOKIE) {
        app.revoke_session(value);
    }
    (
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"),
        )],
    )
        .into_response()
}

/// Версия выпуска для показа в панели: `major.minor` из версии воркспейса
/// (`Cargo.toml`, `[workspace.package]`). Патч-разряд не используется и не показывается.
pub(crate) fn release_version(full: &str) -> String {
    let mut parts = full.split('.');
    match (parts.next(), parts.next()) {
        (Some(major), Some(minor)) => format!("{major}.{minor}"),
        _ => full.to_string(),
    }
}

pub(crate) async fn me(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    match app.authed(&headers) {
        Some(user) => Json(json!({
            "user": user,
            "version": release_version(env!("CARGO_PKG_VERSION")),
            // Открытый ключ VAPID для подписки устройства; null — уведомления не настроены.
            "push_key": app.vapid.as_ref().map(super::push::Vapid::public_key),
        }))
        .into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}
#[derive(Deserialize)]
pub(crate) struct UserConfig {
    password: String,
    token: String,
}

/// Разбирает `PANEL_USERS`: JSON-объект «имя -> пароль и токен агента».
pub(crate) fn parse_users(raw: &str) -> Result<BTreeMap<String, User>, String> {
    if raw.trim().is_empty() {
        return Err("PANEL_USERS is not set; expecting JSON like \
             {\"alice\":{\"password\":\"...\",\"token\":\"...\"}}"
            .into());
    }
    let parsed: BTreeMap<String, UserConfig> =
        serde_json::from_str(raw).map_err(|e| format!("PANEL_USERS is not valid JSON: {e}"))?;
    if parsed.is_empty() {
        return Err("PANEL_USERS has no users".into());
    }
    let mut users: BTreeMap<String, User> = BTreeMap::new();
    let mut tokens: HashMap<String, String> = HashMap::new();
    for (name, cfg) in parsed {
        if !valid_name(&name) {
            return Err(format!("PANEL_USERS: invalid user name {name:?}"));
        }
        let password = cfg.password.trim().to_owned();
        let token = cfg.token.trim().to_owned();
        if password.len() < 8 {
            return Err(format!(
                "PANEL_USERS: password of {name} is shorter than 8 characters"
            ));
        }
        if token.len() < 8 {
            return Err(format!(
                "PANEL_USERS: token of {name} is shorter than 8 characters"
            ));
        }
        // Вход идёт по одному паролю, поэтому по нему должен находиться ровно один пользователь.
        if let Some((other, _)) = users.iter().find(|(_, u)| u.password == password) {
            return Err(format!(
                "PANEL_USERS: {name} and {other} have the same password"
            ));
        }
        if let Some(other) = tokens.insert(token.clone(), name.clone()) {
            return Err(format!(
                "PANEL_USERS: {name} and {other} have the same agent token"
            ));
        }
        users.insert(name, User { password, token });
    }
    Ok(users)
}

pub(crate) fn load_users() -> BTreeMap<String, User> {
    match parse_users(&std::env::var("PANEL_USERS").unwrap_or_default()) {
        Ok(users) => users,
        Err(e) => {
            eprintln!("{e}; refusing to start");
            std::process::exit(2);
        }
    }
}
