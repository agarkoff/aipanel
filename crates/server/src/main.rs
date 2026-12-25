//! Сервер панели: принимает исходящие подключения агентов, отдаёт веб-интерфейс
//! и пересылает сообщения между браузерами и агентами. Диск не нужен: в памяти
//! только списки сессий, активные подключения и последняя первая страница каждой
//! ленты — чтобы открытие сессии не ждало агента.

mod assets;
mod auth;
mod image;
mod push;
mod share;
mod ws_agent;
mod ws_browser;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use aipanel_proto::{Limits, PushSub, ScrollPos, ServerMsg, SessionInfo, MAX_ATTACH_CHUNK_BYTES};
use axum::{
    http::HeaderMap,
    routing::{get, post},
    Router,
};
use rand_core::{OsRng, RngCore};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};

use crate::auth::{
    cookie, ct_eq, hex_decode, session_cookie, session_id, unix_now, COOKIE, SESSION_LIFETIME,
    SESSION_SKEW,
};

const PING_EVERY: Duration = Duration::from_secs(25);
const DEAD_AFTER: Duration = Duration::from_secs(90);
/// Сколько памяти сервер держит под последние первые страницы лент. Панель
/// живёт на небольшом VPS, поэтому предел скромный: вытесняется самая старая.
const FEED_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Страница больше этого не запоминается: одна тяжёлая сессия не должна
/// вытеснить все остальные.
const FEED_CACHE_PAGE: usize = 8 * 1024 * 1024;
/// Сколько страница считается свежей. Старше — не отдаётся вовсе: лучше
/// подождать агента, чем показать ленту, отставшую на часы.
const FEED_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
/// Сколько мест чтения помнить. Они крошечные, но и им нужен предел.
const FEED_PLACES: usize = 512;
/// Сколько картинка, загруженная в память сервера, считается свежей. Старше
/// этой отметки она вытесняется при следующей загрузке: не отправили — значит,
/// она больше не нужна.
const STAGED_TTL: Duration = Duration::from_secs(30 * 60);
/// Сколько памяти сервер держит под такие картинки. Вытесняется самая старая:
/// предел нужен, чтобы пачка вставок не съела память VPS.
const STAGED_BYTES: usize = 64 * 1024 * 1024;
/// Сколько частей картинки держим в пути к агенту. Очередь агента маленькая
/// (четыре части), поэтому в пути две — как у браузера при обычном вложении.
const STAGED_WINDOW: u64 = 2;

/// Время в миллисекундах с эпохи Unix: по нему сравниваются место прокрутки
/// списка, записанное разными устройствами и агентами.
fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

struct AgentEntry {
    conn: u64,
    tx: Option<mpsc::Sender<ServerMsg>>,
    os: String,
    version: String,
    /// Инструменты, доступные на машине агента (включены и установлены).
    /// `None` — старый агент без списка.
    tools: Option<Vec<String>>,
    sessions: Vec<SessionInfo>,
    /// Последние проверенные лимиты подписок на машине агента.
    limits: Vec<Limits>,
    /// Закреплённые сессии и свёрнутые проекты: состояние списка хранится у
    /// агента, сервер только передаёт его браузерам.
    pins: Vec<String>,
    closed: Vec<String>,
    /// Сессии-родители, копии которых свёрнуты в списке.
    collapsed: Vec<String>,
    /// Открыта ли правая панель файлов и закреплена ли она: тоже состояние
    /// агента, сервер только передаёт его браузерам.
    files: aipanel_proto::FilesState,
    /// Открыта ли нижняя панель Git: тоже состояние агента.
    git: aipanel_proto::GitState,
    /// Открыта ли нижняя панель терминала: тоже состояние агента.
    terminal: aipanel_proto::TerminalState,
}

struct BrowserEntry {
    tx: mpsc::Sender<String>,
    /// Пользователь, вошедший в этом браузере.
    owner: String,
    /// (агент, сессия), ленту которой сейчас смотрит браузер.
    watching: Option<(String, String)>,
    /// Подагент, лента которого открыта вкладкой; `None` — показана основная.
    sub: Option<String>,
}

/// Ссылка на просмотр сессии, которую сервер держит в памяти. Ключ таблицы —
/// SHA-256 токена: сам токен ни в памяти, ни на диске агента не хранится.
struct ShareEntry {
    owner: String,
    agent: String,
    session: String,
    /// Секунды с эпохи Unix.
    expires_at: u64,
}

/// Первая страница ленты, которую сервер запомнил: готовая строка сообщения
/// `history` (та же, что уходит браузеру) и время записи для вытеснения.
struct CachedFeed {
    text: String,
    at: Instant,
}

/// Место чтения, которое помнит сервер. Отсутствие записи в `feed_places`
/// значит «не знаем»; `None` — знаем, что места нет (сессию ещё не читали).
#[derive(Clone)]
enum CachedPlace {
    None,
    At(ScrollPos),
}

/// Команда браузера, ожидающая ответа агента.
struct Pending {
    browser: u64,
    /// id команды в браузере.
    id: String,
    owner: String,
    agent: String,
}

/// Вложение, которое сейчас идёт от браузера агенту. Сами части не хранятся:
/// сервер проверяет их и сразу передаёт дальше, поэтому память не растёт с
/// размером файла.
struct Upload {
    /// id команды на сервере — по нему агент отвечает `AttachReady`,
    /// `AttachProgress` и `Attached`.
    cmd: String,
    owner: String,
    agent: String,
    /// Размер файла, который назвала панель: больше него частей не примем.
    size: u64,
    /// Сколько байт уже передано и какой номер части ждём следующим.
    got: u64,
    next_seq: u64,
}

/// Картинка из буфера обмена, загруженная в память сервера. Файл в каталоге
/// проекта появится только при отправке запроса (`BrowserMsg::AttachStaged`):
/// до этого панель показывает миниатюру, а сервер хранит байты.
struct StagedImage {
    owner: String,
    agent: String,
    session: String,
    name: String,
    bytes: Arc<Vec<u8>>,
    at: Instant,
}

/// Картинка, которая уже едет к агенту частями: сервер сам шлёт их и ждёт
/// `AttachProgress`, чтобы держать в пути `STAGED_WINDOW` частей.
struct StagedSend {
    browser: u64,
    /// id команды в браузере — по нему он узнаёт `attach_ready`, прогресс и путь.
    id: String,
    owner: String,
    agent: String,
    /// id команды на сервере — по нему агент отвечает.
    cmd: String,
    bytes: Arc<Vec<u8>>,
    /// Сколько частей отправлено и подтверждено агентом.
    sent: u64,
    acked: u64,
    /// Агент открыл файл: только после этого можно слать части.
    ready: bool,
    /// `AttachEnd` уже ушёл.
    ended: bool,
}

/// Идущая команда терминала: кому отдавать её вывод. Живёт до последней
/// порции, потому что вывод приходит многими сообщениями.
struct TerminalWait {
    browser: u64,
    /// id команды в браузере.
    id: String,
    owner: String,
    agent: String,
}

/// Картинка, которую HTTP-запрос браузера ждёт от агента.
struct ImageWait {
    owner: String,
    agent: String,
    tx: oneshot::Sender<Result<(String, Vec<u8>), String>>,
}

#[derive(Default)]
struct Inner {
    /// id запроса картинки -> HTTP-запрос, который её ждёт.
    images: HashMap<String, ImageWait>,
    /// Ключ — (пользователь, имя агента): одинаковые имена у разных пользователей не пересекаются.
    agents: BTreeMap<(String, String), AgentEntry>,
    /// Идентификатор запуска, присланный подключённым агентом. По нему сервер
    /// отличает переподключение той же копии от второй копии с тем же именем.
    agent_instances: HashMap<(String, String), String>,
    /// Недавние замены живого соединения старыми агентами без идентификатора:
    /// после частой серии сервер перестаёт заменять его, иначе копии так и
    /// тасуют соединение друг у друга.
    agent_takeovers: HashMap<(String, String), Vec<Instant>>,
    agent_cooldowns: HashMap<(String, String), Instant>,
    browsers: HashMap<u64, BrowserEntry>,
    /// id команды на сервере -> ожидающая её команда браузера.
    pending: HashMap<String, Pending>,
    /// (браузер, id вложения в браузере) -> идущая передача файла.
    uploads: HashMap<(u64, String), Upload>,
    /// id загруженной картинки из буфера обмена -> её байты в памяти сервера.
    /// Ключ не привязан к соединению: переподключение не теряет неотправленное.
    staged: HashMap<String, StagedImage>,
    /// id команды агенту -> картинка, которую сервер шлёт частями.
    staged_out: HashMap<String, StagedSend>,
    /// id команды терминала на сервере -> браузер, который её запустил.
    /// Ожидание живёт до последней порции вывода: `pending` снимается уже
    /// после первой.
    terminals: HashMap<String, TerminalWait>,
    next_id: u64,
    /// Ограничение входа: счётчик неудач у каждого адреса свой, поэтому
    /// перебор с одного адреса не закрывает вход остальным.
    login: auth::LoginLimiter,
    /// Подписки устройств на push-уведомления по пользователям. Хранят их
    /// агенты, сервер собирает их при подключении агентов.
    push: HashMap<String, Vec<PushSub>>,
    /// Место прокрутки списка сессий по пользователям: (время записи, положение).
    /// Хранится у агентов; сервер помнит последнее, чтобы отдать его браузеру,
    /// который только что открыл панель.
    list_scroll: HashMap<String, (i64, ScrollPos)>,
    /// Ширина списка сессий по пользователям: (время записи, ширина). Список
    /// показывает сессии всех агентов сразу, поэтому ширина у него одна, а
    /// хранится у агентов — сервер помнит последнее значение, чтобы отдать его
    /// браузеру и агентам после перезапуска.
    language: HashMap<String, (i64, aipanel_proto::UiLanguage)>,
    list_width: HashMap<String, (i64, u32)>,
    /// Последний разосланный список агентов по пользователям: повторно тот же
    /// JSON не шлётся, иначе переподключения агента дёргали бы вкладки без
    /// изменений в списке.
    agents_sent: HashMap<String, String>,
    /// (пользователь, агент, сессия), о которых устройствам уже отправлено
    /// уведомление: когда сессию откроют, эти плашки нужно убрать.
    notified: HashSet<(String, String, String)>,
    /// Последняя первая страница каждой ленты: открытие сессии отдаёт её сразу,
    /// не дожидаясь агента. Свежая страница потом тихо заменяет показанное.
    /// Ключ включает размер страницы: у телефона и компьютера она разная.
    feeds: HashMap<(String, String, String, usize), CachedFeed>,
    /// Сколько байт занимают страницы в `feeds`.
    feed_bytes: usize,
    /// Последнее место чтения каждой сессии: без него кэш открывал бы ленту
    /// сверху и дёргал её, когда придёт настоящее место от агента.
    feed_places: HashMap<(String, String, String), (Instant, CachedPlace)>,
    /// Браузеры телефонов: на узком экране они просят первую страницу короче.
    mobile_browsers: HashSet<u64>,
    /// Адрес панели (`https://…`) по заголовку Origin браузера: контакт для
    /// VAPID, если `PANEL_VAPID_SUB` не задан.
    origin: Option<String>,
    /// Входы, отозванные кнопкой «Выйти»: хэш значения cookie -> до какого
    /// времени (Unix, сек) его ещё нельзя принимать. Обычные входы здесь не
    /// хранятся: подпись проверяется по учётным данным, поэтому перезапуск и
    /// передеплой их не сбрасывают. Список живёт в памяти процесса.
    revoked: HashMap<String, u64>,
    /// Сессия входа, с которой открыта вкладка: id браузера -> хэш cookie.
    /// По ней `logout` находит и закрывает открытые вкладки этого входа.
    browser_sessions: HashMap<u64, String>,
    /// Ссылки на просмотр сессий: ключ — SHA-256 токена ссылки.
    shares: HashMap<String, ShareEntry>,
    /// Браузер по ссылке: id браузера -> ключ ссылки. По нему отзыв и истечение
    /// ссылки закрывают открытые по ней вкладки.
    share_browsers: HashMap<u64, String>,
    /// Отозванные сессии (пользователь, агент, сессия), пока агент не подтвердил
    /// удаление ссылки: если агент был не в сети, его старая копия не вернёт ссылку.
    share_removals: HashSet<(String, String, String)>,
}

impl Inner {
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn agents_json(&self, owner: &str) -> String {
        let agents: Vec<_> = self
            .agents
            .iter()
            .filter(|((o, _), _)| o == owner)
            .map(|((_, name), a)| {
                json!({
                    "name": name,
                    "online": a.tx.is_some(),
                    "os": a.os,
                    "version": a.version,
                    "tools": a.tools,
                    "sessions": a.sessions,
                    "limits": a.limits,
                    "pins": a.pins,
                    "closed": a.closed,
                    "collapsed": a.collapsed,
                    "files": a.files,
                    "git": a.git,
                    "terminal": a.terminal,
                })
            })
            .collect();
        let scroll = self.list_scroll.get(owner).map(|(ts, pos)| {
            json!({ "id": pos.id, "off": pos.off, "top": pos.top, "end": pos.end, "ts": ts })
        });
        // Ширина списка сессий: одна на пользователя, а не у каждого агента —
        // сессии всех агентов видны в одном списке.
        let list_width = self.list_width.get(owner).map_or(0, |(_, width)| *width);
        json!({
            "t": "agents", "agents": agents, "scroll": scroll, "list_width": list_width, "language": self.language.get(owner).map(|v| v.1),
        })
        .to_string()
    }

    /// Можно ли принять подключение агента `key` с идентификатором запуска
    /// `instance`. Занятое соединение заменяется, только если подключается та же
    /// копия агента. Вторая копия с тем же именем и токеном получает отказ,
    /// пока первая в сети. Старые агенты без идентификатора могут заменить
    /// соединение, но не чаще ограниченного числа раз подряд.
    fn accept_agent_attach(&mut self, key: &(String, String), instance: &str) -> bool {
        let online = self.agents.get(key).is_some_and(|a| a.tx.is_some());
        if !online {
            return true;
        }
        let current = self.agent_instances.get(key).map_or("", String::as_str);
        if !current.is_empty() {
            return instance == current;
        }
        if !instance.is_empty() {
            // Живое соединение старого агента уступает новой версии с id.
            return true;
        }
        let now = Instant::now();
        if self.agent_cooldowns.get(key).is_some_and(|until| now < *until) {
            return false;
        }
        let recent = {
            let takeovers = self.agent_takeovers.entry(key.clone()).or_default();
            takeovers.retain(|t| now.duration_since(*t) < Duration::from_secs(10));
            takeovers.len()
        };
        if recent >= 3 {
            self.agent_takeovers.remove(key);
            self.agent_cooldowns
                .insert(key.clone(), now + Duration::from_secs(30));
            return false;
        }
        self.agent_takeovers.entry(key.clone()).or_default().push(now);
        true
    }

    /// Рассылает список агентов только браузерам одного пользователя:
    /// переподключение чужого агента не должно пересобирать список в других
    /// вкладках. Список у каждого пользователя свой, поэтому JSON собирается
    /// один раз на владельца и не повторяется, если состояние не изменилось.
    fn broadcast_agents(&mut self, owner: &str) {
        let msg = self.agents_json(owner);
        if self.agents_sent.get(owner).is_some_and(|last| last == &msg) {
            return;
        }
        self.agents_sent.insert(owner.to_owned(), msg.clone());
        for b in self.browsers.values() {
            if b.owner == owner {
                let _ = b.tx.try_send(msg.clone());
            }
        }
    }

    fn watchers(&self, owner: &str, agent: &str, session: &str) -> usize {
        self.browsers
            .values()
            .filter(|b| {
                b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && s == session)
            })
            .count()
    }

    /// Сколько браузеров смотрят ленту одного подагента.
    fn sub_watchers(&self, owner: &str, agent: &str, session: &str, sub: &str) -> usize {
        self.browsers
            .values()
            .filter(|b| {
                b.owner == owner
                    && matches!(&b.watching, Some((a, s)) if a == agent && s == session)
                    && b.sub.as_deref() == Some(sub)
            })
            .count()
    }

    /// Ленты, которые смотрят браузеры пользователя: их подписки сервер
    /// повторяет агенту при подключении. Список нужен и тогда, когда агента ещё
    /// нет в таблице: после перезапуска панели браузер возвращается раньше него.
    fn watched_sessions(&self, owner: &str, agent: &str) -> Vec<String> {
        let mut list: Vec<String> = self
            .browsers
            .values()
            .filter(|b| b.owner == owner)
            .filter_map(|b| b.watching.as_ref())
            .filter(|(a, _)| a == agent)
            .map(|(_, session)| session.clone())
            .collect();
        list.sort();
        list.dedup();
        list
    }

    /// Открытые вкладки подагентов у браузеров пользователя: `(сессия, подагент)`.
    fn watched_subs(&self, owner: &str, agent: &str) -> Vec<(String, String)> {
        let mut list: Vec<(String, String)> = self
            .browsers
            .values()
            .filter(|b| b.owner == owner)
            .filter_map(|b| match (&b.watching, &b.sub) {
                (Some((a, session)), Some(sub)) if a == agent => Some((session.clone(), sub.clone())),
                _ => None,
            })
            .collect();
        list.sort();
        list.dedup();
        list
    }

    /// Браузеру можно работать только с агентами своего пользователя.
    fn browser_owns(&self, browser: u64, agent: &str) -> bool {
        self.browsers.get(&browser).is_some_and(|b| {
            self.agents
                .contains_key(&(b.owner.clone(), agent.to_owned()))
        })
    }

    fn to_agent(&self, owner: &str, agent: &str, msg: ServerMsg) -> bool {
        match self
            .agents
            .get(&(owner.to_owned(), agent.to_owned()))
            .and_then(|a| a.tx.as_ref())
        {
            Some(tx) => tx.try_send(msg).is_ok(),
            None => false,
        }
    }

    /// Положить картинку из буфера обмена в память сервера. Старые картинки
    /// вытесняются: и по времени (их так и не отправили), и по объёму (пачка
    /// вставок не должна занять всю память VPS).
    fn stage_image(
        &mut self,
        owner: String,
        agent: String,
        session: String,
        name: String,
        bytes: Vec<u8>,
    ) -> String {
        let now = Instant::now();
        self.staged
            .retain(|_, s| now.duration_since(s.at) <= STAGED_TTL);
        let bytes = Arc::new(bytes);
        while self.staged_bytes() + bytes.len() > STAGED_BYTES {
            let Some(oldest) = self
                .staged
                .iter()
                .min_by_key(|(_, s)| s.at)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.staged.remove(&oldest);
        }
        let key = format!("paste:{}", self.id());
        self.staged.insert(
            key.clone(),
            StagedImage {
                owner,
                agent,
                session,
                name,
                bytes,
                at: now,
            },
        );
        key
    }

    /// Сколько памяти занимают ещё не отправленные картинки.
    fn staged_bytes(&self) -> usize {
        self.staged.values().map(|s| s.bytes.len()).sum()
    }

    /// Отправить картинку агенту частями. Вызывается после `AttachReady` и
    /// после каждого `AttachProgress`: в пути не больше `STAGED_WINDOW` частей,
    /// иначе очередь агента переполнится и передача сорвётся.
    fn pump_staged(&mut self, cmd: &str) {
        loop {
            let Some(s) = self.staged_out.get(cmd) else {
                return;
            };
            if !s.ready || s.ended {
                return;
            }
            let total = (s.bytes.len() as u64).div_ceil(MAX_ATTACH_CHUNK_BYTES as u64);
            let (owner, agent, cmd_id) = (s.owner.clone(), s.agent.clone(), s.cmd.clone());
            if s.sent >= total {
                if !self.to_agent(&owner, &agent, ServerMsg::AttachEnd { id: cmd_id }) {
                    self.abort_staged(cmd, "агент не в сети");
                    return;
                }
                if let Some(s) = self.staged_out.get_mut(cmd) {
                    s.ended = true;
                }
                return;
            }
            if s.sent - s.acked >= STAGED_WINDOW {
                return;
            }
            let seq = s.sent;
            let Ok(start) = usize::try_from(seq) else {
                self.abort_staged(cmd, "часть вложения вне файла");
                return;
            };
            let start = start.saturating_mul(MAX_ATTACH_CHUNK_BYTES);
            let end = start
                .saturating_add(MAX_ATTACH_CHUNK_BYTES)
                .min(s.bytes.len());
            if start >= end {
                self.abort_staged(cmd, "часть вложения вне файла");
                return;
            }
            let data = aipanel_proto::b64::encode(&s.bytes[start..end]);
            if !self.to_agent(
                &owner,
                &agent,
                ServerMsg::AttachChunk {
                    id: cmd_id,
                    seq,
                    data,
                },
            ) {
                self.abort_staged(cmd, "агент не в сети");
                return;
            }
            if let Some(s) = self.staged_out.get_mut(cmd) {
                s.sent += 1;
            }
        }
    }

    /// Передача картинки сорвалась: агент убирает недописанный файл, браузер
    /// получает причину, ожидание снимается.
    fn abort_staged(&mut self, cmd: &str, error: &str) {
        if let Some(s) = self.staged_out.remove(cmd) {
            self.pending.remove(cmd);
            self.to_agent(
                &s.owner,
                &s.agent,
                ServerMsg::AttachCancel { id: s.cmd.clone() },
            );
            if let Some(b) = self.browsers.get(&s.browser) {
                let _ = b.tx.try_send(
                    json!({ "t": "attached", "id": s.id, "path": "", "error": error }).to_string(),
                );
            }
        }
    }

    /// Разослать сообщение всем агентам пользователя в сети: состояние,
    /// которое хранится у них (место прокрутки списка), должно быть у каждого.
    fn to_all_agents(&self, owner: &str, msg: &ServerMsg) {
        let names: Vec<String> = self
            .agents
            .iter()
            .filter(|((o, _), a)| o == owner && a.tx.is_some())
            .map(|((_, name), _)| name.clone())
            .collect();
        for name in names {
            self.to_agent(owner, &name, msg.clone());
        }
    }

    /// Сохранить или удалить подписку у всех агентов пользователя в сети.
    fn push_to_agents(&self, owner: &str, sub: &PushSub, on: bool) -> usize {
        let names: Vec<String> = self
            .agents
            .iter()
            .filter(|((o, _), a)| o == owner && a.tx.is_some())
            .map(|((_, name), _)| name.clone())
            .collect();
        names
            .iter()
            .filter(|name| {
                self.to_agent(
                    owner,
                    name,
                    ServerMsg::PushSub {
                        sub: sub.clone(),
                        on,
                    },
                )
            })
            .count()
    }

    /// Забыть подписки, которых больше нет у push-службы.
    fn drop_push(&mut self, owner: &str, endpoints: &[String]) {
        let gone: Vec<PushSub> = match self.push.get_mut(owner) {
            Some(list) => {
                let (gone, keep) = list
                    .drain(..)
                    .partition(|s| endpoints.contains(&s.endpoint));
                *list = keep;
                gone
            }
            None => return,
        };
        for sub in gone {
            self.push_to_agents(owner, &sub, false);
        }
    }

    /// Запомнить, что об уведомлении сессии устройствам уже сообщили.
    fn mark_notified(&mut self, owner: &str, agent: &str, session: &str) {
        self.notified
            .insert((owner.to_owned(), agent.to_owned(), session.to_owned()));
    }

    /// Сессию открыли: `true`, если её уведомление ещё висит на устройствах и
    /// его пора убрать. Повторно та же сессия отметки уже не даст.
    fn take_notified(&mut self, owner: &str, agent: &str, session: &str) -> bool {
        self.notified
            .remove(&(owner.to_owned(), agent.to_owned(), session.to_owned()))
    }

    fn unwatch(&mut self, browser: u64) {
        let Some(b) = self.browsers.get_mut(&browser) else {
            return;
        };
        let owner = b.owner.clone();
        let sub = b.sub.take();
        let Some((agent, session)) = b.watching.take() else {
            return;
        };
        // Вкладку подагента закрыли (или ушли из сессии): слежение за его лентой
        // больше не нужно, если её не смотрит никто другой.
        if let Some(sub) = sub {
            if self.sub_watchers(&owner, &agent, &session, &sub) == 0 {
                self.to_agent(
                    &owner,
                    &agent,
                    ServerMsg::UnwatchSub {
                        session: session.clone(),
                        sub,
                    },
                );
            }
        }
        if self.watchers(&owner, &agent, &session) == 0 {
            self.to_agent(&owner, &agent, ServerMsg::Unwatch { session });
        }
    }

    /// Запомнить первую страницу ленты. Кэшируется только `reset`-страница:
    /// дополнения приходят маленькими, а при следующем открытии лента всё равно
    /// перечитывается целиком.
    fn cache_feed(&mut self, owner: &str, agent: &str, session: &str, page: usize, text: &str) {
        let key = (owner.to_owned(), agent.to_owned(), session.to_owned(), page);
        if text.len() > FEED_CACHE_PAGE {
            // Старую страницу этой сессии тоже убираем: она уже не та.
            if let Some(old) = self.feeds.remove(&key) {
                self.feed_bytes = self.feed_bytes.saturating_sub(old.text.len());
            }
            return;
        }
        if let Some(old) = self.feeds.remove(&key) {
            self.feed_bytes = self.feed_bytes.saturating_sub(old.text.len());
        }
        self.feed_bytes += text.len();
        self.feeds.insert(
            key,
            CachedFeed {
                text: text.to_owned(),
                at: Instant::now(),
            },
        );
        while self.feed_bytes > FEED_CACHE_BYTES {
            let Some(oldest) = self
                .feeds
                .iter()
                .min_by_key(|(_, f)| f.at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(old) = self.feeds.remove(&oldest) {
                self.feed_bytes = self.feed_bytes.saturating_sub(old.text.len());
            }
        }
    }

    /// Запомненная первая страница, если она ещё свежая. Обращение обновляет
    /// время: вытесняется то, чем давно не пользовались.
    fn cached_feed(
        &mut self,
        owner: &str,
        agent: &str,
        session: &str,
        page: usize,
    ) -> Option<String> {
        let key = (owner.to_owned(), agent.to_owned(), session.to_owned(), page);
        let feed = self.feeds.get_mut(&key)?;
        if feed.at.elapsed() > FEED_CACHE_TTL {
            return None;
        }
        feed.at = Instant::now();
        Some(feed.text.clone())
    }

    /// Запомнить место чтения сессии. `None` — место известно и его нет.
    fn cache_place(
        &mut self,
        owner: &str,
        agent: &str,
        session: &str,
        pos: Option<ScrollPos>,
    ) {
        let key = (owner.to_owned(), agent.to_owned(), session.to_owned());
        let place = match pos {
            Some(pos) => CachedPlace::At(pos),
            None => CachedPlace::None,
        };
        self.feed_places.insert(key, (Instant::now(), place));
        while self.feed_places.len() > FEED_PLACES {
            let Some(oldest) = self
                .feed_places
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.feed_places.remove(&oldest);
        }
    }

    /// Запомненное место чтения сессии. `None` — сервер его не знает.
    fn cached_place(&self, owner: &str, agent: &str, session: &str) -> Option<CachedPlace> {
        self.feed_places
            .get(&(owner.to_owned(), agent.to_owned(), session.to_owned()))
            .map(|(_, pos)| pos.clone())
    }
}

struct User {
    password: String,
    /// Токен, с которым подключаются агенты этого пользователя.
    token: String,
}

struct App {
    inner: Mutex<Inner>,
    users: BTreeMap<String, User>,
    /// Ключ VAPID из `PANEL_VAPID_KEY`; без него push-уведомлений нет.
    vapid: Option<push::Vapid>,
    /// Контакт для VAPID из `PANEL_VAPID_SUB` (`mailto:…` или `https://…`).
    vapid_contact: Option<String>,
    /// Пауза ответа на неверный пароль; в тестах нулевая.
    login_delay: Duration,
}

impl App {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Пользователь по cookie браузера.
    fn authed(&self, headers: &HeaderMap) -> Option<String> {
        self.user_for_session(cookie(headers, COOKIE)?)
    }

    /// Пользователь и хэш cookie (ключ входа в памяти сервера).
    fn authed_session(&self, headers: &HeaderMap) -> Option<(String, String)> {
        let value = cookie(headers, COOKIE)?;
        let user = self.user_for_session(value)?;
        Some((user, session_id(value)))
    }

    /// Выдаёт новый подписанный cookie. Сервер его не запоминает: вход
    /// проверяется по подписи и времени выдачи, поэтому переживает перезапуск.
    fn issue_session(&self, name: &str) -> Option<String> {
        self.issue_session_at(name, unix_now())
    }

    /// Как `issue_session`, но со временем выдачи `issued` (для тестов).
    fn issue_session_at(&self, name: &str, issued: u64) -> Option<String> {
        let user = self.users.get(name)?;
        let mut bytes = [0u8; 8];
        OsRng.fill_bytes(&mut bytes);
        let nonce = u64::from_le_bytes(bytes);
        Some(session_cookie(user, name, issued, nonce))
    }

    /// Проверяет подпись cookie и время выдачи, не заглядывая в таблицу входов.
    fn verify_session(&self, value: &str) -> Option<String> {
        let mut parts = value.split('.');
        let name_hex = parts.next()?;
        let issued = parts.next()?.parse::<u64>().ok()?;
        let nonce = parts.next()?.parse::<u64>().ok()?;
        parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let now = unix_now();
        if issued > now.saturating_add(SESSION_SKEW)
            || now.saturating_sub(issued) > SESSION_LIFETIME
        {
            return None;
        }
        let name = String::from_utf8(hex_decode(name_hex)?).ok()?;
        let expected = session_cookie(self.users.get(&name)?, &name, issued, nonce);
        ct_eq(expected.as_bytes(), value.as_bytes()).then_some(name)
    }

    /// Пользователь по значению cookie: подпись сходится с текущими
    /// `PANEL_USERS`, срок не истёк и вход не отозван (`logout`).
    fn user_for_session(&self, value: &str) -> Option<String> {
        let name = self.verify_session(value)?;
        let id = session_id(value);
        let now = unix_now();
        let mut inner = self.lock();
        if let Some(&until) = inner.revoked.get(&id) {
            if until > now {
                return None;
            }
            inner.revoked.remove(&id);
        }
        Some(name)
    }

    /// Отзывает вход по значению cookie и закрывает его открытые вкладки.
    fn revoke_session(&self, value: &str) {
        if self.verify_session(value).is_none() {
            return;
        }
        let id = session_id(value);
        let now = unix_now();
        let mut inner = self.lock();
        // Просроченные отметки не копим: отозванных входов может быть много.
        inner.revoked.retain(|_, until| *until > now);
        inner
            .revoked
            .insert(id.clone(), now.saturating_add(SESSION_LIFETIME));
        let browsers: Vec<u64> = inner
            .browser_sessions
            .iter()
            .filter(|(_, s)| s.as_str() == id)
            .map(|(b, _)| *b)
            .collect();
        for browser in browsers {
            // Снятая запись роняет отправителя, и цикл вкладки закрывает сокет.
            inner.browsers.remove(&browser);
        }
    }

    /// Пользователь по токену агента.
    fn user_for_token(&self, token: &str) -> Option<String> {
        let mut found = None;
        for (name, user) in &self.users {
            if ct_eq(user.token.as_bytes(), token.as_bytes()) {
                found = Some(name.clone());
            }
        }
        found
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = term.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// `aipanel-server healthcheck` — проверка для Docker: в образе нет ни shell, ни curl.
fn healthcheck(bind: &str) -> bool {
    use std::io::{Read, Write};
    let port = bind.rsplit(':').next().unwrap_or("8080");
    let Ok(mut conn) = std::net::TcpStream::connect(format!("127.0.0.1:{port}")) else {
        return false;
    };
    let _ = conn.set_read_timeout(Some(Duration::from_secs(3)));
    let mut resp = [0u8; 12];
    conn.write_all(b"GET /healthz HTTP/1.0\r\n\r\n").is_ok()
        && conn.read_exact(&mut resp).is_ok()
        && resp.starts_with(b"HTTP/1.")
        && resp.ends_with(b" 200")
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
        std::process::exit(i32::from(!healthcheck(&bind)));
    }
    // `aipanel-server vapid-key` — новый ключ для PANEL_VAPID_KEY.
    if std::env::args().nth(1).as_deref() == Some("vapid-key") {
        let (private, public) = push::Vapid::generate();
        println!("PANEL_VAPID_KEY={private}");
        eprintln!("public key: {public}");
        return;
    }
    let app = Arc::new(App {
        inner: Mutex::new(Inner::default()),
        users: auth::load_users(),
        vapid: push::load_vapid(),
        vapid_contact: std::env::var("PANEL_VAPID_SUB")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        login_delay: auth::LOGIN_DELAY,
    });
    let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());

    let router = Router::new()
        .merge(assets::router())
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/login", post(auth::login))
        .route("/api/logout", post(auth::logout))
        .route("/api/me", get(auth::me))
        .route("/api/image", get(image::image))
        .route("/s/{token}", get(share::share_page))
        .route("/ws", get(ws_browser::browser_ws))
        .route("/agent", get(ws_agent::agent_ws))
        .with_state(app);

    let listener = match tokio::net::TcpListener::bind(&bind).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot bind {bind}: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("aipanel-server listening on {bind}");
    tokio::select! {
        r = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        ) => {
            if let Err(e) = r {
                eprintln!("server error: {e}");
            }
        }
        () = shutdown_signal() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::net::{IpAddr, Ipv4Addr};

    use aipanel_proto::{AgentMsg, FoldState, ServerMsg, MAX_FAVORITE_TEXT};
    use axum::http::{HeaderValue, StatusCode};
    use axum::Json;

    use crate::auth::{
        client_ip, hex_decode, hex_encode, parse_users, release_version, session_cookie, LoginLimiter,
        LOGIN_BLOCK, LOGIN_LIMIT, LOGIN_WINDOW,
    };
    use crate::ws_agent::on_agent_msg;
    use crate::ws_browser::{on_browser_msg, BrowserMsg};

    #[test]
    fn release_version_is_major_minor() {
        assert_eq!(release_version("1.0.0"), "1.0");
        assert_eq!(release_version("2.13.0"), "2.13");
        assert_eq!(release_version("3"), "3");
    }

    #[test]
    fn parses_users() {
        let raw = r#"{
            "alice": {"password": "alice-pass", "token": "alice-token"},
            "bob": {"password": "bob-pass", "token": "bob-token"}
        }"#;
        let users = parse_users(raw).unwrap();
        assert_eq!(users.len(), 2);
        assert_eq!(users["alice"].password, "alice-pass");
        assert_eq!(users["bob"].token, "bob-token");
    }

    #[test]
    fn rejects_invalid_config() {
        assert!(parse_users("").is_err());
        assert!(parse_users("[]").is_err());
        assert!(parse_users("{}").is_err());
        assert!(
            parse_users(r#"{"": {"password": "long-enough", "token": "0123456789"}}"#).is_err()
        );
        assert!(parse_users(r#"{"a": {"password": "short", "token": "0123456789"}}"#).is_err());
        assert!(parse_users(r#"{"a": {"password": "long-enough", "token": "short"}}"#).is_err());
    }

    #[test]
    fn rejects_duplicate_password_or_token() {
        let same_password = r#"{
            "alice": {"password": "same-pass", "token": "alice-token"},
            "bob": {"password": "same-pass", "token": "bob-token"}
        }"#;
        assert!(parse_users(same_password).is_err());

        let same_token = r#"{
            "alice": {"password": "alice-pass", "token": "same-token"},
            "bob": {"password": "bob-pass", "token": "same-token"}
        }"#;
        assert!(parse_users(same_token).is_err());
    }

    #[test]
    fn hex_roundtrip() {
        for s in ["alice", "имя", "a.b-c_d"] {
            assert_eq!(hex_decode(&hex_encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(hex_decode("abc"), None);
        assert_eq!(hex_decode("zz"), None);
    }

    const SESSION_USERS: &str = r#"{
        "alice": {"password": "alice-pass", "token": "alice-token"},
        "bob": {"password": "bob-pass", "token": "bob-token"}
    }"#;

    fn app_with(raw: &str) -> App {
        App {
            inner: Mutex::new(Inner::default()),
            users: parse_users(raw).unwrap(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        }
    }

    fn shared_app(raw: &str) -> Arc<App> {
        Arc::new(app_with(raw))
    }

    fn ip4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(a, b, c, d))
    }

    /// Вход от имени конкретного адреса; за прокси адрес берётся из заголовка.
    async fn login_from(
        app: &Arc<App>,
        ip: [u8; 4],
        forwarded: Option<&str>,
        password: &str,
    ) -> StatusCode {
        let mut headers = HeaderMap::new();
        if let Some(value) = forwarded {
            headers.insert("x-forwarded-for", HeaderValue::from_str(value).unwrap());
        }
        auth::login(
            axum::extract::State(Arc::clone(app)),
            axum::extract::ConnectInfo(SocketAddr::from((ip, 40000))),
            headers,
            Json(auth::Login {
                password: password.to_owned(),
            }),
        )
        .await
        .status()
    }

    /// Вход от имени конкретного адреса; возвращает полный ответ (нужен Set-Cookie).
    async fn login_response(app: &Arc<App>, password: &str) -> axum::response::Response {
        auth::login(
            axum::extract::State(Arc::clone(app)),
            axum::extract::ConnectInfo(SocketAddr::from(([10, 0, 0, 9], 40000))),
            HeaderMap::new(),
            Json(auth::Login {
                password: password.to_owned(),
            }),
        )
        .await
    }

    /// Блокировка одного адреса не должна закрывать вход остальным: раньше
    /// счётчик был общий, и десять неверных паролей закрывали вход всем.
    #[tokio::test]
    async fn login_lockout_is_per_client() {
        let app = shared_app(SESSION_USERS);
        let attacker = [10, 0, 0, 1];
        let neighbor = [10, 0, 0, 2];
        for _ in 0..LOGIN_LIMIT {
            assert_eq!(
                login_from(&app, attacker, None, "wrong-pass").await,
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            login_from(&app, attacker, None, "alice-pass").await,
            StatusCode::TOO_MANY_REQUESTS,
            "адрес, исчерпавший попытки, должен ждать"
        );
        assert_eq!(
            login_from(&app, neighbor, None, "bob-pass").await,
            StatusCode::NO_CONTENT,
            "соседний адрес не должен страдать от чужого перебора"
        );
    }

    #[tokio::test]
    async fn login_success_forgets_failures() {
        let app = shared_app(SESSION_USERS);
        let ip = [10, 0, 0, 3];
        for _ in 0..LOGIN_LIMIT - 1 {
            assert_eq!(
                login_from(&app, ip, None, "wrong-pass").await,
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            login_from(&app, ip, None, "alice-pass").await,
            StatusCode::NO_CONTENT
        );
        for _ in 0..LOGIN_LIMIT - 1 {
            assert_eq!(
                login_from(&app, ip, None, "wrong-pass").await,
                StatusCode::UNAUTHORIZED,
                "после успешного входа счётчик начинается заново"
            );
        }
        assert_eq!(
            login_from(&app, ip, None, "alice-pass").await,
            StatusCode::NO_CONTENT
        );
    }

    /// За прокси адреса различаются по X-Forwarded-For: перебор с одного
    /// клиентского адреса блокирует только его.
    #[tokio::test]
    async fn login_limits_each_forwarded_address() {
        let app = shared_app(SESSION_USERS);
        // Клиент подставляет свой адрес слева; прокси дописывает настоящий справа.
        for i in 0..LOGIN_LIMIT {
            let forwarded = format!("198.51.100.{i}, 203.0.113.7");
            assert_eq!(
                login_from(&app, [10, 0, 0, 1], Some(&forwarded), "wrong-pass").await,
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            login_from(&app, [10, 0, 0, 1], Some("198.51.100.99, 203.0.113.7"), "alice-pass").await,
            StatusCode::TOO_MANY_REQUESTS,
            "подставленный слева адрес не создаёт новый счётчик"
        );
        assert_eq!(
            login_from(&app, [10, 0, 0, 1], Some("198.51.100.99, 203.0.113.8"), "bob-pass").await,
            StatusCode::NO_CONTENT,
            "другой клиент за тем же прокси входит"
        );
    }

    #[test]
    fn client_ip_is_the_address_the_proxy_added() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.66, 203.0.113.7"),
        );
        let peer = ip4(127, 0, 0, 1);
        assert_eq!(
            client_ip(&headers, peer),
            ip4(203, 0, 113, 7),
            "берём последний адрес: его дописал прокси, левый клиент подставил сам"
        );
        assert_eq!(client_ip(&HeaderMap::new(), peer), peer);
        headers.insert("x-forwarded-for", HeaderValue::from_static("not-an-ip"));
        assert_eq!(client_ip(&headers, peer), peer, "неразобранный заголовок — адрес соединения");
    }

    #[test]
    fn login_limiter_block_grows_and_window_expires() {
        let mut limiter = LoginLimiter::default();
        let ip = ip4(10, 0, 0, 1);
        let t0 = Instant::now();
        for _ in 0..LOGIN_LIMIT - 1 {
            limiter.failure(ip, t0);
        }
        assert_eq!(limiter.check(ip, t0), Ok(()), "предел ещё не исчерпан");
        limiter.failure(ip, t0);
        assert_eq!(limiter.check(ip, t0), Err(LOGIN_BLOCK));
        // Пауза кончилась, но окно ещё идёт: вторая серия подряд даёт паузу вдвое длиннее.
        let t1 = t0 + LOGIN_BLOCK;
        assert_eq!(limiter.check(ip, t1), Ok(()));
        for _ in 0..LOGIN_LIMIT {
            limiter.failure(ip, t1);
        }
        assert_eq!(limiter.check(ip, t1), Err(LOGIN_BLOCK * 2));

        // Окно истекло — старые неудачи не считаются, пауза снова первая.
        let later = t1 + LOGIN_WINDOW + Duration::from_secs(1);
        limiter.success(ip);
        for _ in 0..LOGIN_LIMIT - 1 {
            limiter.failure(ip, later);
        }
        assert_eq!(limiter.check(ip, later), Ok(()), "старые неудачи не в счёт");
        limiter.failure(ip, later);
        assert_eq!(limiter.check(ip, later), Err(LOGIN_BLOCK));
    }

    /// Вход привязан к подписи, а не к памяти процесса: после перезапуска
    /// (новый экземпляр приложения) старый cookie продолжает действовать.
    #[test]
    fn session_survives_restart() {
        let cookie = app_with(SESSION_USERS)
            .issue_session("alice")
            .expect("alice есть в списке пользователей");
        let restarted = app_with(SESSION_USERS);
        assert_eq!(
            restarted.user_for_session(&cookie).as_deref(),
            Some("alice"),
            "вход слетел при перезапуске сервера"
        );
    }

    #[test]
    fn session_rejects_forgery_and_expiry() {
        let app = app_with(SESSION_USERS);
        let now = unix_now();
        let good = app.issue_session_at("alice", now).expect("alice");
        assert_eq!(app.user_for_session(&good).as_deref(), Some("alice"));

        // Имя подменили, подпись осталась от alice.
        let forged = good.replacen(&hex_encode(b"alice"), &hex_encode(b"bob"), 1);
        assert_eq!(
            app.user_for_session(&forged),
            None,
            "принята подпись от другого имени"
        );
        assert_eq!(
            app.user_for_session(&format!("{good}0")),
            None,
            "принята подправленная подпись"
        );
        assert_eq!(app.user_for_session("мусор"), None);
        assert_eq!(
            app.user_for_session(&session_cookie(&app.users["alice"], "ghost", now, 1)),
            None,
            "принят вход неизвестного пользователя"
        );
        let parts: Vec<&str> = good.split('.').collect();
        let other_nonce = format!(
            "{}.{}.{}.{}",
            parts[0],
            parts[1],
            parts[2].parse::<u64>().unwrap() ^ 1,
            parts[3]
        );
        assert_eq!(
            app.user_for_session(&other_nonce),
            None,
            "принят вход с подправленным номером"
        );

        let old = app
            .issue_session_at("alice", now - SESSION_LIFETIME - 1)
            .expect("alice");
        assert_eq!(app.user_for_session(&old), None, "принят просроченный вход");
        let future = session_cookie(&app.users["alice"], "alice", now + SESSION_SKEW + 60, 1);
        assert_eq!(
            app.user_for_session(&future),
            None,
            "принят вход из будущего"
        );
    }

    #[test]
    fn session_dies_with_rotated_credentials() {
        let now = unix_now();
        let cookie = app_with(SESSION_USERS)
            .issue_session_at("alice", now)
            .expect("alice");
        let changed = SESSION_USERS.replace("alice-pass", "alice-pass-2");
        assert_eq!(
            app_with(&changed).user_for_session(&cookie),
            None,
            "вход пережил смену пароля"
        );
        let changed = SESSION_USERS.replace("alice-token", "alice-token-2");
        assert_eq!(
            app_with(&changed).user_for_session(&cookie),
            None,
            "вход пережил смену токена"
        );
    }

    /// Выход отзывает только свой вход: старый cookie перестаёт действовать,
    /// открытая им вкладка закрывается, а второй браузер того же пользователя
    /// остаётся в панели.
    #[tokio::test]
    async fn logout_revokes_only_its_session() {
        let app = shared_app(SESSION_USERS);
        let cookie_of = |resp: &axum::response::Response| {
            resp.headers()
                .get(axum::http::header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .split_once('=')
                .unwrap()
                .1
                .to_owned()
        };
        let first_resp = login_response(&app, "alice-pass").await;
        let second_resp = login_response(&app, "alice-pass").await;
        let first = cookie_of(&first_resp);
        let second = cookie_of(&second_resp);
        assert_ne!(first, second, "два входа подряд получили один cookie");
        assert_eq!(app.user_for_session(&first).as_deref(), Some("alice"));
        assert_eq!(app.user_for_session(&second).as_deref(), Some("alice"));

        // У каждого входа открыта своя вкладка (WebSocket).
        {
            let mut inner = app.lock();
            for (id, value) in [(1u64, &first), (2, &second)] {
                let (tx, _rx) = mpsc::channel::<String>(4);
                inner.browsers.insert(
                    id,
                    BrowserEntry {
                        tx,
                        owner: "alice".into(),
                        watching: None,
                        sub: None,
                    },
                );
                inner.browser_sessions.insert(id, session_id(value));
            }
        }

        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_str(&format!("{COOKIE}={first}")).unwrap(),
        );
        let resp = auth::logout(axum::extract::State(Arc::clone(&app)), headers).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            app.user_for_session(&first),
            None,
            "старый cookie действует после выхода"
        );
        assert_eq!(
            app.user_for_session(&second).as_deref(),
            Some("alice"),
            "выход закрыл другой вход того же пользователя"
        );
        let inner = app.lock();
        assert!(
            !inner.browsers.contains_key(&1),
            "вкладка отозванного входа осталась открыта"
        );
        assert!(
            inner.browsers.contains_key(&2),
            "закрыта вкладка другого входа"
        );
    }

    fn entry() -> AgentEntry {
        AgentEntry {
            conn: 1,
            tx: None,
            os: "linux".into(),
            version: "0.1".into(),
            tools: None,
            sessions: Vec::new(),
            limits: Vec::new(),
            pins: Vec::new(),
            closed: Vec::new(),
            collapsed: Vec::new(),
            files: aipanel_proto::FilesState::default(),
            git: aipanel_proto::GitState::default(),
            terminal: aipanel_proto::TerminalState::default(),
        }
    }

    #[test]
    fn agents_json_is_scoped_to_owner() {
        let mut inner = Inner::default();
        inner.agents.insert(("alice".into(), "pc".into()), entry());
        inner.agents.insert(("bob".into(), "pc".into()), entry());

        let json: serde_json::Value = serde_json::from_str(&inner.agents_json("alice")).unwrap();
        let agents = json["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0]["name"], "pc");
    }

    #[test]
    fn agent_tools_reach_browsers() {
        let mut inner = Inner::default();
        let mut pc = entry();
        pc.tools = Some(vec!["claude".into(), "opencode".into()]);
        inner.agents.insert(("alice".into(), "pc".into()), pc);

        let json: serde_json::Value = serde_json::from_str(&inner.agents_json("alice")).unwrap();
        assert_eq!(
            json["agents"][0]["tools"],
            serde_json::json!(["claude", "opencode"])
        );
    }

    #[test]
    fn session_list_state_reaches_browsers() {
        let mut inner = Inner::default();
        inner.agents.insert(("alice".into(), "pc".into()), entry());
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::SessionList {
                pins: vec!["claude:a".into()],
                closed: vec!["dir:c:\\api".into()],
                collapsed: vec!["claude:p".into()],
            },
        );
        let json: serde_json::Value =
            serde_json::from_str(&app.lock().agents_json("alice")).unwrap();
        assert_eq!(json["agents"][0]["pins"][0], "claude:a");
        assert_eq!(json["agents"][0]["closed"][0], "dir:c:\\api");
        assert_eq!(json["agents"][0]["collapsed"][0], "claude:p");
    }

    #[test]
    fn files_state_reaches_browsers_and_agents() {
        let (btx, mut brx) = mpsc::channel::<String>(8);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(8);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::FilesStateSet {
                open: true,
                pinned: true,
                width: 360,
                session: "opencode:s1".into(),
            },
        );
        // Панель видит своё состояние сразу: следующее обновление списка агентов
        // не должно откатить нажатие до ответа агента.
        let sent = brx.try_recv().expect("нет рассылки браузерам");
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(json["agents"][0]["files"]["open"], true);
        assert_eq!(json["agents"][0]["files"]["pinned"], true);
        assert_eq!(
            json["agents"][0]["files"]["widths"][0]["session"],
            "opencode:s1"
        );
        // Диск есть только у агента: состояние уходит ему на хранение.
        match arx.try_recv().unwrap() {
            ServerMsg::FilesStateSet { state } => {
                assert!(state.open && state.pinned);
                assert_eq!(state.widths.len(), 1);
                assert_eq!(state.widths[0].width, 360);
            }
            other => panic!("{other:?}"),
        }

        // Ширина запоминается за сессией: вторая не трогает первую.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::FilesStateSet {
                open: true,
                pinned: true,
                width: 420,
                session: "opencode:s2".into(),
            },
        );
        let sent = brx.try_recv().unwrap();
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(
            json["agents"][0]["files"]["widths"],
            serde_json::json!([
                { "session": "opencode:s1", "width": 360 },
                { "session": "opencode:s2", "width": 420 }
            ])
        );
        match arx.try_recv().unwrap() {
            ServerMsg::FilesStateSet { state } => assert_eq!(state.widths.len(), 2),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn git_state_reaches_browsers_and_agents() {
        let (btx, mut brx) = mpsc::channel::<String>(8);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(8);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::GitStateSet {
                session: "claude:s1".into(),
                open: true,
                width: 320,
                height: 260,
                queries: vec!["панель".into(), "панель".into(), "  ".into()],
            },
        );
        // Панель видит своё состояние сразу: следующее обновление списка
        // агентов не должно откатить нажатие до ответа агента.
        let sent = brx.try_recv().expect("нет рассылки браузерам");
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(json["agents"][0]["git"]["sessions"][0], "claude:s1");
        assert_eq!(
            json["agents"][0]["git"]["queries"],
            serde_json::json!(["панель"])
        );
        assert_eq!(
            json["agents"][0]["git"]["sizes"][0],
            serde_json::json!({ "session": "claude:s1", "width": 320, "height": 260 })
        );
        // Диск есть только у агента: состояние уходит ему на хранение.
        match arx.try_recv().unwrap() {
            ServerMsg::GitStateSet {
                session,
                open,
                width,
                height,
                queries,
            } => {
                assert_eq!(session, "claude:s1");
                assert!(open);
                assert_eq!(width, 320);
                assert_eq!(height, 260);
                assert_eq!(queries, ["панель"]);
            }
            other => panic!("{other:?}"),
        }

        // У каждой сессии своя панель: открытие второй не закрывает первую,
        // а закрытие первой не трогает вторую. Размер у каждой свой.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::GitStateSet {
                session: "claude:s2".into(),
                open: true,
                width: 420,
                height: 300,
                queries: Vec::new(),
            },
        );
        let sent = brx.try_recv().unwrap();
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(
            json["agents"][0]["git"]["sizes"],
            serde_json::json!([
                { "session": "claude:s1", "width": 320, "height": 260 },
                { "session": "claude:s2", "width": 420, "height": 300 }
            ])
        );
        let _ = arx.try_recv();
        on_browser_msg(
            &app,
            1,
            BrowserMsg::GitStateSet {
                session: "claude:s1".into(),
                open: false,
                width: 320,
                height: 260,
                queries: Vec::new(),
            },
        );
        let sent = brx.try_recv().unwrap();
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(
            json["agents"][0]["git"]["sessions"],
            serde_json::json!(["claude:s2"])
        );
        // Закрытие панели у сессии её размер не теряет.
        assert_eq!(json["agents"][0]["git"]["sizes"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn folded_thoughts_go_to_the_agent() {
        // Браузер свернул размышления: список хранит агент. Мусор из браузера
        // подрезается до того, как попасть ему в файл.
        let (btx, _brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::FoldsSet {
                agent: "pc".into(),
                session: "opencode:s1".into(),
                states: vec![
                    FoldState {
                        id: "m2".into(),
                        folded: true,
                    },
                    FoldState {
                        id: "m\t3".into(),
                        folded: false,
                    },
                    FoldState {
                        id: String::new(),
                        folded: true,
                    },
                    FoldState {
                        id: "m2".into(),
                        folded: false,
                    },
                ],
            },
        );
        match arx.try_recv().unwrap() {
            ServerMsg::FoldsSet { session, states } => {
                assert_eq!(session, "opencode:s1");
                // Мусор отброшен, повтор взял последнее состояние.
                assert_eq!(
                    states,
                    vec![FoldState {
                        id: "m2".into(),
                        folded: false,
                    }]
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn watch_asks_the_agent_for_folded_thoughts() {
        // Открытие сессии: свёрнутость приходит от агента вместе с черновиком.
        let (btx, _brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Watch {
                agent: "pc".into(),
                session: "opencode:s1".into(),
            },
        );
        let mut folds = false;
        while let Ok(msg) = arx.try_recv() {
            if matches!(&msg, ServerMsg::Folds { session } if session == "opencode:s1") {
                folds = true;
            }
        }
        assert!(folds, "агент не спрошен о свёрнутых размышлениях");
    }

    #[test]
    fn commits_go_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Commits {
                id: "commits:1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                limit: 200,
                skip: 0,
                query: "панель".into(),
                regex: false,
                case_sensitive: true,
                branch: "master".into(),
                user: "Стас".into(),
                since: 1_700_000_000_000,
                until: 1_800_000_000_000,
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::Commits {
                id,
                session,
                limit,
                skip,
                query,
                branch,
                user,
                since,
                case_sensitive,
                ..
            } => {
                assert_eq!(session, "claude:s1");
                assert_eq!(limit, 200);
                assert_eq!(skip, 0);
                assert_eq!(query, "панель");
                assert_eq!(branch, "master");
                assert_eq!(user, "Стас");
                assert_eq!(since, 1_700_000_000_000);
                assert!(case_sensitive);
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Commits {
                id: cmd,
                branch: "master".into(),
                commits: vec![aipanel_proto::CommitInfo {
                    hash: "9f442cd0123456789".into(),
                    short: "9f442cd".into(),
                    subject: "Панель: коммиты".into(),
                    author: "Стас".into(),
                    ts: 1_700_000_000_000,
                    refs: vec!["master".into()],
                    tags: vec!["v1.0".into()],
                    parents: Vec::new(),
                    snippet: String::new(),
                }],
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"commits\""));
        assert!(out.contains("\"id\":\"commits:1\""));
        assert!(out.contains("9f442cd"));
        assert!(out.contains("\"branch\":\"master\""));
        assert!(out.contains("\"tags\":[\"v1.0\"]"));
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn terminal_state_reaches_browsers_and_agents() {
        let (btx, mut brx) = mpsc::channel::<String>(8);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(8);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::TerminalStateSet {
                session: "claude:s1".into(),
                open: true,
                height: 280,
                admin: true,
            },
        );
        // Панель видит своё состояние сразу: следующее обновление списка
        // агентов не должно откатить нажатие до ответа агента.
        let sent = brx.try_recv().expect("нет рассылки браузерам");
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(json["agents"][0]["terminal"]["sessions"][0], "claude:s1");
        assert_eq!(
            json["agents"][0]["terminal"]["sizes"][0],
            serde_json::json!({ "session": "claude:s1", "height": 280 })
        );
        assert_eq!(json["agents"][0]["terminal"]["admin"], true);
        match arx.try_recv().unwrap() {
            ServerMsg::TerminalStateSet {
                session,
                open,
                height,
                admin,
            } => {
                assert_eq!(session, "claude:s1");
                assert!(open);
                assert_eq!(height, 280);
                assert!(admin);
            }
            other => panic!("{other:?}"),
        }

        // У каждой сессии своя панель и своя высота.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::TerminalStateSet {
                session: "claude:s2".into(),
                open: true,
                height: 320,
                admin: true,
            },
        );
        let sent = brx.try_recv().unwrap();
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(
            json["agents"][0]["terminal"]["sizes"],
            serde_json::json!([
                { "session": "claude:s1", "height": 280 },
                { "session": "claude:s2", "height": 320 }
            ])
        );
        let _ = arx.try_recv();
        on_browser_msg(
            &app,
            1,
            BrowserMsg::TerminalStateSet {
                session: "claude:s1".into(),
                open: false,
                height: 280,
                admin: false,
            },
        );
        let sent = brx.try_recv().unwrap();
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(
            json["agents"][0]["terminal"]["sessions"],
            serde_json::json!(["claude:s2"])
        );
        assert!(json["agents"][0]["terminal"]["admin"].is_null());
        // Закрытие панели у сессии её высоту не теряет.
        assert_eq!(
            json["agents"][0]["terminal"]["sizes"].as_array().unwrap().len(),
            2
        );
    }

    #[test]
    fn terminal_output_goes_to_the_browser_that_ran_it() {
        let (btx, mut brx) = mpsc::channel::<String>(8);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(8);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::TerminalRun {
                id: "term:1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                command: "git status".into(),
                admin: true,
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::TerminalRun {
                id,
                session,
                command,
                admin,
            } => {
                assert_eq!(session, "claude:s1");
                assert_eq!(command, "git status");
                assert!(admin);
                id
            }
            other => panic!("{other:?}"),
        };
        assert!(app.lock().terminals.contains_key(&cmd));

        // Порция вывода приходит тому браузеру, а ожидание живёт до конца.
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::TerminalOutput {
                id: cmd.clone(),
                data: "On branch master\n".into(),
                done: false,
                code: 0,
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"terminal\""));
        assert!(out.contains("\"id\":\"term:1\""));
        assert!(out.contains("On branch master"));
        assert!(app.lock().terminals.contains_key(&cmd));

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::TerminalOutput {
                id: cmd.clone(),
                data: String::new(),
                done: true,
                code: 0,
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"done\":true"));
        // Последняя порция сняла ожидание: повторов и висящих задач нет.
        assert!(app.lock().terminals.is_empty());

        // Команда с недопустимой строкой до агента не доходит, а браузеру
        // приходит причина.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::TerminalRun {
                id: "term:2".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                command: "  ".into(),
                admin: false,
            },
        );
        assert!(arx.try_recv().is_err());
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"id\":\"term:2\""));
        assert!(out.contains("\"ok\":false"));
    }

    #[test]
    fn commit_details_go_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Commit {
                id: "commit:1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                hash: "9f442cd".into(),
                base: String::new(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::Commit {
                id,
                session,
                hash,
                base,
            } => {
                assert_eq!(session, "claude:s1");
                assert_eq!(hash, "9f442cd");
                assert!(base.is_empty());
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Commit {
                id: cmd,
                commit: Some(Box::new(aipanel_proto::CommitDetail {
                    hash: "9f442cd0123456789".into(),
                    short: "9f442cd".into(),
                    subject: "Панель: коммиты".into(),
                    body: "Тело сообщения".into(),
                    author: "Стас".into(),
                    email: "stas@example.ru".into(),
                    ts: 1_700_000_000_000,
                    tags: vec!["v1.0".into()],
                    files: vec![aipanel_proto::CommitFile {
                        path: "src/main.rs".into(),
                        orig: String::new(),
                        status: "M".into(),
                        additions: 2,
                        deletions: 1,
                        binary: false,
                    }],
                    additions: 2,
                    deletions: 1,
                    files_truncated: false,
                    signature: Some(aipanel_proto::CommitSignature {
                        state: "verified".into(),
                        signer: "agarkov.s2@rwb.ru".into(),
                        key: "SHA256:QQAw".into(),
                        detail: "Good \"git\" signature".into(),
                    }),
                    branches: vec![aipanel_proto::CommitBranch {
                        name: "master".into(),
                        current: true,
                        remote: false,
                    }],
                })),
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"commit\""));
        assert!(out.contains("\"id\":\"commit:1\""));
        assert!(out.contains("Тело сообщения"));
        assert!(out.contains("src/main.rs"));
        assert!(out.contains("\"state\":\"verified\""));
        assert!(out.contains("agarkov.s2@rwb.ru"));
        assert!(out.contains("\"branches\""));
        assert!(out.contains("\"current\":true"));
        assert!(app.lock().pending.is_empty());

        // Не хеш, а ревизия: до агента такая строка не доходит.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Commit {
                id: "commit:2".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                hash: "HEAD~1".into(),
                base: String::new(),
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("некорректный хеш"));
        assert!(arx.try_recv().is_err());

        // Начало диапазона у общего диффа нескольких коммитов доходит до агента.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Commit {
                id: "commit:3".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                hash: "9f442cd".into(),
                base: "aaaaaaa".into(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::Commit { id, base, .. } => {
                assert_eq!(base, "aaaaaaa");
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Commit {
                id: cmd,
                commit: None,
                error: Some("коммит не найден в репозитории".into()),
            },
        );
        let _ = brx.try_recv().unwrap();
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn commit_diff_goes_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::CommitDiff {
                id: "diff:1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                hash: "9f442cd".into(),
                base: String::new(),
                path: "src/main.rs".into(),
                orig: String::new(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::CommitDiff {
                id,
                session,
                hash,
                base,
                path,
                orig,
            } => {
                assert_eq!(session, "claude:s1");
                assert_eq!(hash, "9f442cd");
                assert!(base.is_empty());
                assert_eq!(path, "src/main.rs");
                assert!(orig.is_empty());
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::CommitDiff {
                id: cmd,
                text: "@@ -1 +1 @@\n-a\n+b\n".into(),
                truncated: false,
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"commit_diff\""));
        assert!(out.contains("+b"));
        assert!(app.lock().pending.is_empty());

        // Путь с переводом строки до агента не доходит.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::CommitDiff {
                id: "diff:2".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                hash: "9f442cd".into(),
                base: String::new(),
                path: "a\nb".into(),
                orig: String::new(),
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("некорректный путь"));
        assert!(arx.try_recv().is_err());

        // Начало диапазона у общего диффа доходит до агента.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::CommitDiff {
                id: "diff:3".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                hash: "9f442cd".into(),
                base: "aaaaaaa".into(),
                path: "src/main.rs".into(),
                orig: String::new(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::CommitDiff { id, base, .. } => {
                assert_eq!(base, "aaaaaaa");
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::CommitDiff {
                id: cmd,
                text: String::new(),
                truncated: false,
                error: Some("коммит не найден в репозитории".into()),
            },
        );
        let _ = brx.try_recv().unwrap();
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn definition_goes_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Definition {
                id: "def:1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                path: "src/main.rs".into(),
                name: "compute".into(),
                line: 12,
                column: 0,
                member: false,
                commit: String::new(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::Definition {
                id,
                session,
                path,
                name,
                line,
                column,
                member,
                commit,
            } => {
                assert_eq!(session, "claude:s1");
                assert_eq!(path, "src/main.rs");
                assert_eq!(name, "compute");
                assert_eq!(line, 12);
                assert_eq!(column, 0);
                assert!(!member);
                assert!(commit.is_empty());
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Definition {
                id: cmd,
                name: "compute".into(),
                definitions: vec![aipanel_proto::DefinitionInfo {
                    path: "src/lib.rs".into(),
                    line: 3,
                    column: 8,
                    name: "compute".into(),
                    kind: "function".into(),
                    changed: false,
                }],
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"definition\""));
        assert!(out.contains("src/lib.rs"));
        assert!(out.contains("function"));
        assert!(app.lock().pending.is_empty());

        // Имя с пробелом до агента не доходит.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Definition {
                id: "def:2".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                path: "src/main.rs".into(),
                name: "a b".into(),
                line: 1,
                column: 0,
                member: false,
                commit: String::new(),
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("некорректное имя"));
        assert!(arx.try_recv().is_err());
    }

    #[test]
    fn usages_go_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Usages {
                id: "use:1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                path: "src/main.rs".into(),
                name: "compute".into(),
                line: 12,
                column: 8,
                member: true,
                commit: String::new(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::Usages {
                id,
                session,
                path,
                name,
                line,
                column,
                member,
                commit,
            } => {
                assert_eq!(session, "claude:s1");
                assert_eq!(path, "src/main.rs");
                assert_eq!(name, "compute");
                assert_eq!(line, 12);
                assert_eq!(column, 8);
                assert!(member);
                assert!(commit.is_empty());
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Usages {
                id: cmd,
                name: "compute".into(),
                usages: vec![aipanel_proto::UsageInfo {
                    path: "src/lib.rs".into(),
                    line: 3,
                    column: 8,
                    name: "compute".into(),
                    text: "pub fn compute() {}".into(),
                    definition: true,
                    changed: false,
                }],
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"usages\""));
        assert!(out.contains("src/lib.rs"));
        assert!(out.contains("pub fn compute() {}"));
        assert!(out.contains("\"definition\":true"));
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn commit_file_goes_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::CommitFile {
                id: "file:1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                hash: "9f442cd".into(),
                path: "src/lib.rs".into(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::CommitFile {
                id,
                session,
                hash,
                path,
            } => {
                assert_eq!(session, "claude:s1");
                assert_eq!(hash, "9f442cd");
                assert_eq!(path, "src/lib.rs");
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::CommitFile {
                id: cmd,
                text: "fn old() {}\n".into(),
                truncated: false,
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"commit_file\""));
        assert!(out.contains("fn old"));
        assert!(app.lock().pending.is_empty());

        // Без хеша коммита файл не запрашивается.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::CommitFile {
                id: "file:2".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                hash: String::new(),
                path: "src/lib.rs".into(),
            },
        );
        assert!(brx.try_recv().unwrap().contains("некорректный хеш"));
        assert!(arx.try_recv().is_err());
    }

    #[test]
    fn branches_go_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Branches {
                id: "branches:1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::Branches { id, session } => {
                assert_eq!(session, "claude:s1");
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Branches {
                id: cmd,
                remote: "git@example.com:demo.git".into(),
                branches: vec![aipanel_proto::BranchInfo {
                    name: "feature".into(),
                    hash: "9f442cd".into(),
                    current: false,
                    remote: false,
                }],
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"branches\""));
        assert!(out.contains("feature"));
        assert!(out.contains("git@example.com"));
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn files_rev_is_validated() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Files {
                id: "files:rev".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                path: String::new(),
                rev: "a..b".into(),
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("некорректная ветка"));
        assert!(arx.try_recv().is_err());
    }

    #[test]
    fn files_tree_goes_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Files {
                id: "files:1".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                path: "src".into(),
                rev: String::new(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::Files {
                id,
                session,
                path,
                rev,
            } => {
                assert_eq!(session, "opencode:s1");
                assert_eq!(path, "src");
                assert!(rev.is_empty());
                id
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(app.lock().pending.len(), 1);
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Files {
                id: cmd,
                path: "src".into(),
                truncated: true,
                entries: vec![aipanel_proto::FileEntry {
                    name: "main.rs".into(),
                    path: "src/main.rs".into(),
                    dir: false,
                    size: 12,
                    icon: "ext:rs".into(),
                    empty: false,
                }],
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"files\""));
        assert!(out.contains("\"id\":\"files:1\""));
        assert!(out.contains("src/main.rs"));
        assert!(out.contains("\"truncated\":true"));
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn file_icons_go_to_the_browser_that_asked() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(atx),
                ..entry()
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::FileIcons {
                id: "icons:1".into(),
                agent: "pc".into(),
                keys: vec![
                    "ext:rs".into(),
                    "ext:rs".into(),
                    "dir".into(),
                    "ext:a/b".into(),
                ],
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::FileIcons { id, keys } => {
                assert_eq!(keys, ["dir", "ext:rs"]);
                id
            }
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::FileIcons {
                id: cmd,
                icons: vec![
                    aipanel_proto::FileIcon {
                        key: "ext:rs".into(),
                        data: "iVBORw0KGgo=".into(),
                    },
                    // Чужой ключ и огромные данные до браузера не доходят.
                    aipanel_proto::FileIcon {
                        key: "ext:a/b".into(),
                        data: "iVBORw0KGgo=".into(),
                    },
                    aipanel_proto::FileIcon {
                        key: "dir".into(),
                        data: "x".repeat(aipanel_proto::MAX_ICON_DATA + 1),
                    },
                ],
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"file_icons\""));
        assert!(out.contains("\"id\":\"icons:1\""));
        assert!(out.contains("ext:rs"));
        assert!(!out.contains("ext:a/b"));
        assert!(!out.contains("dir"));
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn pin_and_collapse_apply_before_agent_answers() {
        let (tx, mut rx) = mpsc::channel::<String>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: None,
                ..entry()
            },
        );
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };
        let key = ("alice".to_string(), "pc".to_string());

        on_browser_msg(
            &app,
            1,
            BrowserMsg::PinSession {
                agent: "pc".into(),
                session: "claude:s1".into(),
                on: true,
            },
        );
        // Панель видит закреп сразу: рассылка ушла раньше, чем ответил агент,
        // иначе следующий скан со старым состоянием снял бы закреп на глазах.
        let sent = rx.try_recv().expect("нет рассылки браузерам");
        assert!(sent.contains("claude:s1"), "{sent}");
        assert_eq!(app.lock().agents[&key].pins, ["claude:s1"]);

        on_browser_msg(
            &app,
            1,
            BrowserMsg::PinSession {
                agent: "pc".into(),
                session: "claude:s1".into(),
                on: false,
            },
        );
        assert!(app.lock().agents[&key].pins.is_empty());

        on_browser_msg(
            &app,
            1,
            BrowserMsg::CollapseProject {
                agent: "pc".into(),
                project: "dir:c:\\api".into(),
                on: true,
            },
        );
        assert_eq!(app.lock().agents[&key].closed, ["dir:c:\\api"]);
        on_browser_msg(
            &app,
            1,
            BrowserMsg::CollapseProject {
                agent: "pc".into(),
                project: "dir:c:\\api".into(),
                on: false,
            },
        );
        assert!(app.lock().agents[&key].closed.is_empty());

        on_browser_msg(
            &app,
            1,
            BrowserMsg::CollapseSession {
                agent: "pc".into(),
                session: "claude:p".into(),
                on: true,
            },
        );
        assert_eq!(app.lock().agents[&key].collapsed, ["claude:p"]);
        on_browser_msg(
            &app,
            1,
            BrowserMsg::CollapseSession {
                agent: "pc".into(),
                session: "claude:p".into(),
                on: false,
            },
        );
        assert!(app.lock().agents[&key].collapsed.is_empty());
    }

    #[test]
    fn browser_owns_only_its_agents() {
        let mut inner = Inner::default();
        inner
            .agents
            .insert(("alice".into(), "alice-pc".into()), entry());
        inner
            .agents
            .insert(("bob".into(), "bob-pc".into()), entry());
        let (tx, _rx) = mpsc::channel::<String>(1);
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );

        assert!(inner.browser_owns(1, "alice-pc"));
        assert!(!inner.browser_owns(1, "bob-pc"));
        assert!(!inner.browser_owns(2, "alice-pc"));
        // Одинаковое имя агента у разных пользователей не считается чужим.
        inner
            .agents
            .insert(("bob".into(), "alice-pc".into()), entry());
        assert!(inner.browser_owns(1, "alice-pc"));
    }

    #[test]
    fn watch_is_remembered_before_the_agent_connects() {
        let (tx, _rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        // Панель только что перезапустилась, агента в таблице ещё нет: браузер
        // возвращается раньше него и просит ленту — запрос не должен потеряться.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Watch {
                agent: "pc".into(),
                session: "opencode:s1".into(),
            },
        );
        assert_eq!(app.lock().watched_sessions("alice", "pc"), ["opencode:s1"]);
        // Чужому агенту подписка не достанется: владелец — этот браузер.
        assert!(app.lock().watched_sessions("bob", "pc").is_empty());

        // Вкладку подагента открывают в том же окне — она тоже не теряется.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::WatchSub {
                agent: "pc".into(),
                session: "opencode:s1".into(),
                sub: "ses_1".into(),
            },
        );
        assert_eq!(
            app.lock().watched_subs("alice", "pc"),
            vec![("opencode:s1".to_string(), "ses_1".to_string())]
        );

        // Имя агента проверяется тем же правилом, что при его подключении.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Watch {
                agent: "pc\n2".into(),
                session: "opencode:s2".into(),
            },
        );
        assert_eq!(app.lock().watched_sessions("alice", "pc"), ["opencode:s1"]);
    }

    #[test]
    fn ping_answers_only_the_browser_that_asked() {
        let (tx1, mut rx1) = mpsc::channel::<String>(1);
        let (tx2, mut rx2) = mpsc::channel::<String>(1);
        let mut inner = Inner::default();
        for (id, tx) in [(1, tx1), (2, tx2)] {
            inner.browsers.insert(
                id,
                BrowserEntry {
                    tx,
                    owner: "alice".into(),
                    watching: None,
                    sub: None,
                },
            );
        }
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        // Панель вернулась в окно и спрашивает, жива ли связь: ответ нужен
        // только ей, соседняя вкладка о проверке ничего не знает.
        on_browser_msg(&app, 1, BrowserMsg::Ping);
        assert_eq!(rx1.try_recv().unwrap(), "{\"t\":\"pong\"}");
        assert!(rx2.try_recv().is_err());
    }

    fn session(key: &str, status: &str) -> SessionInfo {
        serde_json::from_value(json!({
            "key": key, "tool": "claude", "title": format!("t-{key}"), "cwd": "/p",
            "status": status, "live": true, "updated_at": 0, "delivery": "console",
        }))
        .unwrap()
    }

    #[test]
    fn push_events_on_waiting_and_turn_end() {
        let old = [
            session("a", "busy"),
            session("b", "idle"),
            session("c", "busy"),
            session("d", "busy"),
            session("f", "busy"),
            session("g", "shell"),
        ];
        let new = [
            session("a", "idle"),    // ход кончился
            session("b", "waiting"), // просит выбор
            session("c", "busy"),    // без изменений
            session("d", "stopped"), // окно закрыли — не повод звать
            session("e", "waiting"), // новая сессия: прошлого статуса нет
            session("f", "shell"),   // ход кончился, команда в фоне ещё идёт
            session("g", "idle"),    // фоновая команда кончилась — не второй раз
        ];
        let got: Vec<_> = crate::push::status_events(&old, &new)
            .into_iter()
            .map(|e| (e.session, e.waiting))
            .collect();
        assert_eq!(
            got,
            [
                ("a".to_string(), false),
                ("b".to_string(), true),
                ("f".to_string(), false)
            ]
        );
        let payload: serde_json::Value = serde_json::from_str(&crate::push::payload(
            "pc",
            &crate::push::status_events(&old, &new)[1],
        ))
        .unwrap();
        assert_eq!(payload["title"], "t-b");
        assert_eq!(payload["body"], "pc · сессия ждёт ответа");
        assert_eq!(payload["tag"], "aipanel:pc:b");
        assert_eq!(payload["session"], "b");
    }

    /// Открытие сессии снимает её уведомление с устройств ровно один раз:
    /// повторный `watch` той же сессии (переподключение, вторая вкладка) молчит.
    #[test]
    fn opening_a_session_takes_its_notice_once() {
        let mut inner = Inner::default();
        inner.mark_notified("alice", "pc", "opencode:s1");
        assert!(inner.take_notified("alice", "pc", "opencode:s1"));
        assert!(!inner.take_notified("alice", "pc", "opencode:s1"));
        // Чужая сессия и чужой пользователь отметку не снимают.
        inner.mark_notified("alice", "pc", "opencode:s1");
        assert!(!inner.take_notified("bob", "pc", "opencode:s1"));
        assert!(!inner.take_notified("alice", "pc", "opencode:s2"));
        assert!(inner.take_notified("alice", "pc", "opencode:s1"));
    }

    /// Просьба убрать плашку адресована тому же уведомлению: тег совпадает.
    #[test]
    fn dismiss_names_the_same_notice() {
        let e = crate::push::status_events(
            &[session("opencode:s1", "busy")],
            &[session("opencode:s1", "idle")],
        )
        .remove(0);
        let shown: serde_json::Value =
            serde_json::from_str(&crate::push::payload("pc", &e)).unwrap();
        let closed: serde_json::Value =
            serde_json::from_str(&crate::push::dismiss_payload("pc", "opencode:s1")).unwrap();
        assert_eq!(shown["tag"], closed["tag"]);
        assert_eq!(closed["close"], true);
    }

    fn push_sub(id: &str) -> PushSub {
        let mut key = vec![4u8];
        key.extend([5u8; 64]);
        PushSub {
            endpoint: format!("https://fcm.googleapis.com/fcm/send/{id}"),
            p256dh: aipanel_proto::b64url::encode(&key),
            auth: aipanel_proto::b64url::encode(&[3u8; 16]),
        }
    }

    /// Подписки собираются от всех агентов, а агенту, который был не в сети,
    /// уходят те, которых у него нет.
    #[test]
    fn push_subs_merge_across_agents() {
        let (tx, mut rx) = mpsc::channel::<ServerMsg>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(tx),
                ..entry()
            },
        );
        inner.push.insert("alice".into(), vec![push_sub("phone")]);
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        let mut bad = push_sub("evil");
        bad.endpoint = "https://example.com/x".into();
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::PushSubs {
                subs: vec![push_sub("laptop"), bad],
            },
        );
        let endpoints: Vec<_> = app.lock().push["alice"]
            .iter()
            .map(|s| s.endpoint.clone())
            .collect();
        assert_eq!(
            endpoints,
            [push_sub("phone").endpoint, push_sub("laptop").endpoint]
        );
        match rx.try_recv().unwrap() {
            ServerMsg::PushSub { sub, on } => assert!(on && sub == push_sub("phone")),
            other => panic!("{other:?}"),
        }
        assert!(rx.try_recv().is_err());
        // Без ключа VAPID смена статуса уведомлений не порождает.
        assert!(on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Sessions {
                sessions: vec![session("a", "busy")]
            }
        )
        .is_none());
        assert!(on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Sessions {
                sessions: vec![session("a", "idle")]
            }
        )
        .is_none());
    }

    #[test]
    fn dead_push_subs_are_dropped_everywhere() {
        let (tx, mut rx) = mpsc::channel::<ServerMsg>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(tx),
                ..entry()
            },
        );
        inner
            .push
            .insert("alice".into(), vec![push_sub("phone"), push_sub("old")]);
        inner.drop_push("alice", &[push_sub("old").endpoint]);
        assert_eq!(inner.push["alice"], [push_sub("phone")]);
        match rx.try_recv().unwrap() {
            ServerMsg::PushSub { sub, on } => {
                assert!(!on && sub.endpoint == push_sub("old").endpoint);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn commands_reach_only_watchers_of_that_session() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let (other, mut other_rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s1".into())),
                sub: None,
            },
        );
        inner.browsers.insert(
            2,
            BrowserEntry {
                tx: other,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s2".into())),
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Commands {
                session: "opencode:s1".into(),
                commands: vec![aipanel_proto::Command {
                    name: "init".into(),
                    description: "guided setup".into(),
                    mention: false,
                }],
            },
        );
        let msg = rx.try_recv().unwrap();
        assert!(
            msg.contains("\"t\":\"commands\"") && msg.contains("init"),
            "{msg}"
        );
        assert!(other_rx.try_recv().is_err(), "список ушёл в чужую сессию");
    }

    #[test]
    fn favorites_reach_only_watchers_of_that_session() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let (other, mut other_rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s1".into())),
                sub: None,
            },
        );
        inner.browsers.insert(
            2,
            BrowserEntry {
                tx: other,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s2".into())),
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Favorites {
                session: "opencode:s1".into(),
                items: vec![aipanel_proto::Favorite {
                    id: "m1:part:0".into(),
                    ts: 5,
                    role: "assistant".into(),
                    text: "ответ в избранном".into(),
                    of: String::new(),
                }],
            },
        );
        let msg = rx.try_recv().unwrap();
        assert!(
            msg.contains("\"t\":\"favorites\"") && msg.contains("ответ в избранном"),
            "{msg}"
        );
        assert!(
            other_rx.try_recv().is_err(),
            "избранное ушло в чужую сессию"
        );
    }

    #[test]
    fn scroll_place_goes_only_to_the_browser_that_asked() {
        let (agent_tx, mut agent_rx) = mpsc::channel::<ServerMsg>(4);
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (other, mut other_rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        let mut agent = entry();
        agent.tx = Some(agent_tx);
        inner.agents.insert(("alice".into(), "pc".into()), agent);
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s1".into())),
                sub: None,
            },
        );
        inner.browsers.insert(
            2,
            BrowserEntry {
                tx: other,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s1".into())),
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Scroll {
                id: "1".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
            },
        );
        let ServerMsg::Scrolls { id, session } = agent_rx.try_recv().unwrap() else {
            panic!("агенту ушёл не запрос места чтения");
        };
        assert_eq!(session, "opencode:s1");
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Scroll {
                id,
                session,
                pos: Some(ScrollPos {
                    id: "m7".into(),
                    off: -12.0,
                    top: 640.0,
                    end: false,
                }),
            },
        );
        let msg = brx.try_recv().unwrap();
        assert!(
            msg.contains("\"t\":\"scroll\"") && msg.contains("\"id\":\"m7\""),
            "{msg}"
        );
        assert!(
            other_rx.try_recv().is_err(),
            "место чтения получил чужой браузер"
        );
    }

    #[test]
    fn list_scroll_is_kept_for_all_agents_of_the_owner() {
        let (a1, mut r1) = mpsc::channel::<ServerMsg>(4);
        let (a2, mut r2) = mpsc::channel::<ServerMsg>(4);
        let (btx, _brx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        let mut first = entry();
        first.tx = Some(a1);
        let mut second = entry();
        second.conn = 2;
        second.tx = Some(a2);
        inner.agents.insert(("alice".into(), "pc".into()), first);
        inner.agents.insert(("alice".into(), "pc2".into()), second);
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::ListScroll {
                pos: ScrollPos {
                    id: "row:pc\nopencode:s1".into(),
                    off: 4.0,
                    top: 900.0,
                    end: false,
                },
            },
        );
        for rx in [&mut r1, &mut r2] {
            let ServerMsg::ListScroll { pos, ts } = rx.try_recv().unwrap() else {
                panic!("агенту ушло не место списка");
            };
            assert_eq!(pos.id, "row:pc\nopencode:s1");
            assert!(ts > 0);
        }
        // Новый браузер получает место списка вместе со списком агентов.
        let json: serde_json::Value =
            serde_json::from_str(&app.lock().agents_json("alice")).unwrap();
        assert_eq!(json["scroll"]["id"], "row:pc\nopencode:s1");
        assert_eq!(json["scroll"]["top"], 900.0);
    }

    #[test]
    fn language_is_kept_for_all_agents_of_the_owner() {
        use aipanel_proto::UiLanguage::{En, Ru};
        let (a1, mut r1) = mpsc::channel::<ServerMsg>(4);
        let (a2, mut r2) = mpsc::channel::<ServerMsg>(4);
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        let mut first = entry();
        first.tx = Some(a1);
        let mut second = entry();
        second.conn = 2;
        second.tx = Some(a2);
        inner.agents.insert(("alice".into(), "pc".into()), first);
        inner.agents.insert(("alice".into(), "pc2".into()), second);
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(&app, 1, BrowserMsg::Language { language: En });
        for rx in [&mut r1, &mut r2] {
            assert!(matches!(rx.try_recv(), Ok(ServerMsg::Language { language: En, .. })));
        }
        let json: serde_json::Value = serde_json::from_str(&brx.try_recv().unwrap()).unwrap();
        assert_eq!(json["language"], "en");
        on_agent_msg(&app, "alice", "pc", AgentMsg::Language { language: Ru, ts: 1 });
        assert!(matches!(r1.try_recv(), Ok(ServerMsg::Language { language: En, .. })));
    }

    #[test]
    fn list_width_is_kept_for_all_agents_of_the_owner() {
        let (a1, mut r1) = mpsc::channel::<ServerMsg>(4);
        let (a2, mut r2) = mpsc::channel::<ServerMsg>(4);
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        let mut first = entry();
        first.tx = Some(a1);
        let mut second = entry();
        second.conn = 2;
        second.tx = Some(a2);
        inner.agents.insert(("alice".into(), "pc".into()), first);
        inner.agents.insert(("alice".into(), "pc2".into()), second);
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(&app, 1, BrowserMsg::ListWidth { width: 420 });
        // Список один на пользователя, поэтому ширина уходит всем его агентам:
        // хранится она у них, а не на сервере.
        for rx in [&mut r1, &mut r2] {
            let ServerMsg::ListWidth { width, ts } = rx.try_recv().unwrap() else {
                panic!("агенту ушла не ширина списка");
            };
            assert_eq!(width, 420);
            assert!(ts > 0);
        }
        // Браузер видит ширину сразу: следующее обновление списка агентов её не
        // откатит, а новый браузер получит её вместе со списком агентов.
        let sent = brx.try_recv().expect("нет рассылки браузерам");
        let json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(json["list_width"], 420);
        let json: serde_json::Value =
            serde_json::from_str(&app.lock().agents_json("alice")).unwrap();
        assert_eq!(json["list_width"], 420);

        // Значение от агента принимается только свежее: старое ничего не меняет,
        // а нулевая ширина (по умолчанию) возвращает список к исходному виду.
        on_agent_msg(&app, "alice", "pc", AgentMsg::ListWidth { width: 300, ts: 1 });
        let kept = app.lock().list_width["alice"];
        assert_eq!(kept.1, 420);
        // Агенту со старым значением сервер присылает свежее: иначе он так и
        // отдавал бы своё после каждого перезапуска.
        let ServerMsg::ListWidth { width, ts } = r1.try_recv().unwrap() else {
            panic!("агенту ушла не ширина списка");
        };
        assert_eq!((width, ts), (420, kept.0));
        let fresh = kept.0 + 1;
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::ListWidth {
                width: 0,
                ts: fresh,
            },
        );
        let json: serde_json::Value =
            serde_json::from_str(&app.lock().agents_json("alice")).unwrap();
        assert_eq!(json["list_width"], 0);
    }

    #[test]
    fn favorite_toggle_checks_role_and_truncates_text() {
        let (agent_tx, mut agent_rx) = mpsc::channel::<ServerMsg>(4);
        let (btx, _brx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        let mut agent = entry();
        agent.tx = Some(agent_tx);
        inner.agents.insert(("alice".into(), "pc".into()), agent);
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s1".into())),
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        let toggle = |role: &str, text: &str| BrowserMsg::Favorite {
            agent: "pc".into(),
            session: "opencode:s1".into(),
            item: "m1".into(),
            on: true,
            ts: -5,
            role: role.into(),
            text: text.into(),
            of: String::new(),
        };
        // Служебная строка ленты в избранное не попадает: агенту ничего не уходит.
        on_browser_msg(&app, 1, toggle("tool_use", "вызов"));
        assert!(
            agent_rx.try_recv().is_err(),
            "служебное сообщение ушло агенту"
        );
        // Фрагмент со ссылкой на сообщение с управляющими символами — тоже нет.
        let mut part = toggle("user", "кусок");
        if let BrowserMsg::Favorite { of, .. } = &mut part {
            *of = "m\n1".into();
        }
        on_browser_msg(&app, 1, part);
        assert!(
            agent_rx.try_recv().is_err(),
            "фрагмент с плохой ссылкой ушёл агенту"
        );
        let mut part = toggle("assistant", "кусок");
        if let BrowserMsg::Favorite { of, .. } = &mut part {
            *of = "m1".into();
        }
        on_browser_msg(&app, 1, part);
        match agent_rx.try_recv().unwrap() {
            ServerMsg::Favorite { of, text, .. } => {
                assert_eq!((of.as_str(), text.as_str()), ("m1", "кусок"));
            }
            other => panic!("агенту ушло не избранное: {other:?}"),
        }

        on_browser_msg(&app, 1, toggle("user", &"я".repeat(MAX_FAVORITE_TEXT + 50)));
        match agent_rx.try_recv().unwrap() {
            ServerMsg::Favorite {
                item,
                on,
                ts,
                role,
                text,
                ..
            } => {
                assert_eq!(item, "m1");
                assert!(on);
                assert_eq!(ts, 0, "время раньше эпохи");
                assert_eq!(role, "user");
                assert_eq!(text.chars().count(), MAX_FAVORITE_TEXT);
            }
            other => panic!("агенту ушло не избранное: {other:?}"),
        }
    }

    #[test]
    fn older_messages_reach_only_watchers_of_that_session() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let (other, mut other_rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s1".into())),
                sub: None,
            },
        );
        inner.browsers.insert(
            2,
            BrowserEntry {
                tx: other,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s2".into())),
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Older {
                session: "opencode:s1".into(),
                items: vec![aipanel_proto::Item {
                    id: "m1:0".into(),
                    ts: 1,
                    role: "user".into(),
                    kind: "text".into(),
                    text: "первый".into(),
                    tool: None,
                    sub: None,
                    after: None,
                }],
                more: true,
                error: None,
            },
        );
        let msg = rx.try_recv().unwrap();
        assert!(
            msg.contains("\"t\":\"older\"") && msg.contains("\"more\":true"),
            "{msg}"
        );
        assert!(msg.contains("первый"), "{msg}");
        assert!(
            other_rx.try_recv().is_err(),
            "ранние сообщения ушли в чужую сессию"
        );
    }

    #[test]
    fn sub_history_reaches_only_the_open_subagent_panel() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let (main, mut main_rx) = mpsc::channel::<String>(4);
        let (other, mut other_rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: Some(("pc".into(), "claude:s1".into())),
                sub: Some("a1".into()),
            },
        );
        // Та же сессия, но панель подагента закрыта: чужая лента сюда не идёт.
        inner.browsers.insert(
            2,
            BrowserEntry {
                tx: main,
                owner: "alice".into(),
                watching: Some(("pc".into(), "claude:s1".into())),
                sub: None,
            },
        );
        // Тот же id подагента, но другая сессия.
        inner.browsers.insert(
            3,
            BrowserEntry {
                tx: other,
                owner: "alice".into(),
                watching: Some(("pc".into(), "claude:s2".into())),
                sub: Some("a1".into()),
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::SubHistory {
                session: "claude:s1".into(),
                sub: "a1".into(),
                reset: true,
                items: vec![aipanel_proto::Item {
                    id: "s1:0".into(),
                    ts: 1,
                    role: "assistant".into(),
                    kind: "text".into(),
                    text: "итог подагента".into(),
                    tool: None,
                    sub: None,
                    after: None,
                }],
                more: false,
                error: None,
            },
        );
        let msg = rx.try_recv().unwrap();
        assert!(
            msg.contains("\"t\":\"sub_history\"") && msg.contains("итог подагента"),
            "{msg}"
        );
        assert!(msg.contains("\"sub\":\"a1\""), "{msg}");
        assert!(
            main_rx.try_recv().is_err(),
            "лента подагента ушла в основную вкладку"
        );
        assert!(
            other_rx.try_recv().is_err(),
            "лента подагента ушла в чужую сессию"
        );
    }

    /// Открытие сессии повторно не ждёт агента: сервер отдаёт запомненную
    /// первую страницу и место чтения сразу, а агенту по-прежнему шлёт `Watch`
    /// за свежей лентой.
    #[test]
    fn cached_feed_and_place_are_sent_on_watch() {
        let (agent_tx, mut agent_rx) = mpsc::channel::<ServerMsg>(8);
        let (tx1, mut rx1) = mpsc::channel::<String>(8);
        let (tx2, mut rx2) = mpsc::channel::<String>(8);
        let (tx3, mut rx3) = mpsc::channel::<String>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(agent_tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: tx1,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        // Агент прислал первую страницу — сервер её запомнил.
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::History {
                session: "opencode:s1".into(),
                reset: true,
                items: vec![aipanel_proto::Item {
                    id: "m1:0".into(),
                    ts: 1,
                    role: "assistant".into(),
                    kind: "text".into(),
                    text: "запомненное".into(),
                    tool: None,
                    sub: None,
                    after: None,
                }],
                drop: Vec::new(),
                more: false,
                page: 0,
            },
        );
        // Место чтения сервер тоже видел — запоминаем, как приходит от агента.
        app.lock().cache_place(
            "alice",
            "pc",
            "opencode:s1",
            Some(ScrollPos {
                id: "m1:0".into(),
                off: -10.0,
                top: 120.0,
                end: false,
            }),
        );

        // Другой браузер того же пользователя открывает ту же сессию.
        app.lock().browsers.insert(
            2,
            BrowserEntry {
                tx: tx2,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        on_browser_msg(
            &app,
            2,
            BrowserMsg::Watch {
                agent: "pc".into(),
                session: "opencode:s1".into(),
            },
        );

        // Сначала место, потом страница — и оба сразу, без ответа агента.
        let first = rx2.try_recv().unwrap();
        assert!(
            first.contains("\"t\":\"scroll\"") && first.contains("\"pos\":{"),
            "{first}"
        );
        let second = rx2.try_recv().unwrap();
        assert!(
            second.contains("\"t\":\"history\"") && second.contains("запомненное"),
            "{second}"
        );
        // Агенту по-прежнему ушёл запрос свежей ленты.
        assert!(
            matches!(agent_rx.try_recv().unwrap(), ServerMsg::Watch { session, .. } if session == "opencode:s1"),
            "агенту не ушёл Watch"
        );
        // Первому браузеру кэш не дублируется: он уже смотрит сессию.
        assert!(rx1.try_recv().is_err());

        // Чужому пользователю кэш не достаётся.
        app.lock().browsers.insert(
            3,
            BrowserEntry {
                tx: tx3,
                owner: "bob".into(),
                watching: None,
                sub: None,
            },
        );
        on_browser_msg(
            &app,
            3,
            BrowserMsg::Watch {
                agent: "pc".into(),
                session: "opencode:s1".into(),
            },
        );
        assert!(rx3.try_recv().is_err(), "чужому пользователю ушла лента");
    }

    /// Телефон просит первую страницу короче, и в кэше она лежит отдельно от
    /// компьютерной: телефон не получает сотню сообщений, а компьютер — сорок.
    #[test]
    fn mobile_browser_asks_a_shorter_first_page() {
        let (agent_tx, mut agent_rx) = mpsc::channel::<ServerMsg>(8);
        let (tx1, mut rx1) = mpsc::channel::<String>(8);
        let (tx2, mut rx2) = mpsc::channel::<String>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(agent_tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: tx1,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.browsers.insert(
            2,
            BrowserEntry {
                tx: tx2,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.mobile_browsers.insert(1);
        inner.cache_feed(
            "alice",
            "pc",
            "opencode:s1",
            0,
            r#"{"t":"history","agent":"pc","session":"opencode:s1","reset":true,"items":[{"id":"desk","text":"сто"}],"drop":[],"more":false}"#,
        );
        inner.cache_feed(
            "alice",
            "pc",
            "opencode:s1",
            aipanel_proto::PHONE_FEED_PAGE,
            r#"{"t":"history","agent":"pc","session":"opencode:s1","reset":true,"items":[{"id":"phone","text":"сорок"}],"drop":[],"more":true}"#,
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Watch {
                agent: "pc".into(),
                session: "opencode:s1".into(),
            },
        );
        on_browser_msg(
            &app,
            2,
            BrowserMsg::Watch {
                agent: "pc".into(),
                session: "opencode:s1".into(),
            },
        );

        // Телефон получил короткую страницу, компьютер — обычную.
        let phone = rx1.try_recv().unwrap();
        assert!(phone.contains("сорок"), "{phone}");
        let desk = rx2.try_recv().unwrap();
        assert!(desk.contains("сто"), "{desk}");

        // И агенту ушли разные пределы страницы.
        let mut pages = Vec::new();
        while pages.len() < 2 {
            if let ServerMsg::Watch { page, .. } = agent_rx.try_recv().unwrap() {
                pages.push(page);
            }
        }
        assert_eq!(pages, [aipanel_proto::PHONE_FEED_PAGE, 0]);
    }

    #[test]
    fn watch_sub_is_forwarded_and_replaces_the_previous_panel() {
        let (tx, mut rx) = mpsc::channel::<ServerMsg>(4);
        let (browser, _browser_rx) = mpsc::channel::<String>(1);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: browser,
                owner: "alice".into(),
                watching: Some(("pc".into(), "claude:s1".into())),
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::WatchSub {
                agent: "pc".into(),
                session: "claude:s1".into(),
                sub: "a1".into(),
            },
        );
        assert!(
            matches!(rx.try_recv().unwrap(), ServerMsg::WatchSub { sub, .. } if sub == "a1"),
            "агент не получил подписку на ленту подагента"
        );
        assert_eq!(
            app.lock()
                .browsers
                .get(&1)
                .and_then(|b| b.sub.clone())
                .as_deref(),
            Some("a1")
        );

        // Панель сменили: прежняя отписка уходит агенту до новой подписки.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::WatchSub {
                agent: "pc".into(),
                session: "claude:s1".into(),
                sub: "a2".into(),
            },
        );
        assert!(matches!(rx.try_recv().unwrap(), ServerMsg::UnwatchSub { sub, .. } if sub == "a1"));
        assert!(matches!(rx.try_recv().unwrap(), ServerMsg::WatchSub { sub, .. } if sub == "a2"));

        // Отмена вкладки, которая уже не открыта, ничего не трогает.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::UnwatchSub {
                agent: "pc".into(),
                session: "claude:s1".into(),
                sub: "a1".into(),
            },
        );
        assert!(rx.try_recv().is_err());

        // Ложная отмена текущей вкладки снимает подписку.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::UnwatchSub {
                agent: "pc".into(),
                session: "claude:s1".into(),
                sub: "a2".into(),
            },
        );
        assert!(matches!(rx.try_recv().unwrap(), ServerMsg::UnwatchSub { sub, .. } if sub == "a2"));
        assert!(app.lock().browsers.get(&1).is_some_and(|b| b.sub.is_none()));
    }

    #[test]
    fn older_request_goes_to_the_agent() {
        let (tx, mut rx) = mpsc::channel::<ServerMsg>(4);
        let (browser, _browser_rx) = mpsc::channel::<String>(1);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: browser,
                owner: "alice".into(),
                watching: Some(("pc".into(), "opencode:s1".into())),
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Older {
                agent: "pc".into(),
                session: "opencode:s1".into(),
            },
        );
        let msg = rx.try_recv().unwrap();
        assert!(
            matches!(msg, ServerMsg::Older { session, .. } if session == "opencode:s1"),
            "агент не получил запрос"
        );
    }

    #[test]
    fn move_is_forwarded_and_checks_cwd() {
        let (tx, mut rx) = mpsc::channel::<ServerMsg>(4);
        let (browser, mut browser_rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: browser,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        // Пустой каталог до агента не доходит: панель сразу получает ошибку.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Move {
                id: "c1".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                cwd: "  ".into(),
            },
        );
        assert!(rx.try_recv().is_err(), "пустой каталог ушёл агенту");
        let answer = browser_rx.try_recv().unwrap();
        assert!(
            answer.contains("\"ok\":false") && answer.contains("некорректный каталог"),
            "{answer}"
        );

        // Каталог доходит до агента без пробелов вокруг: он его и проверяет на диске.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Move {
                id: "c2".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                cwd: "  C:\\work\\docs  ".into(),
            },
        );
        match rx.try_recv().unwrap() {
            ServerMsg::Move { session, cwd, .. } => {
                assert_eq!(
                    (session.as_str(), cwd.as_str()),
                    ("opencode:s1", "C:\\work\\docs")
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn spawn_is_forwarded_and_checks_text() {
        let (tx, mut rx) = mpsc::channel::<ServerMsg>(4);
        let (browser, mut browser_rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: browser,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        // Пустой текст до агента не доходит: панель сразу получает ошибку.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Spawn {
                id: "c1".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                text: "   ".into(),
                until: None,
            },
        );
        assert!(rx.try_recv().is_err(), "пустой текст ушёл агенту");
        let answer = browser_rx.try_recv().unwrap();
        assert!(
            answer.contains("\"ok\":false") && answer.contains("пустой"),
            "{answer}"
        );

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Spawn {
                id: "c2".into(),
                agent: "pc".into(),
                session: "claude:s1".into(),
                text: "выделенное".into(),
                until: Some("u1:0".into()),
            },
        );
        match rx.try_recv().unwrap() {
            ServerMsg::Spawn {
                session,
                text,
                until,
                ..
            } => {
                assert_eq!(
                    (session.as_str(), text.as_str()),
                    ("claude:s1", "выделенное")
                );
                assert_eq!(until.as_deref(), Some("u1:0"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn agent_cannot_answer_foreign_command() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.pending.insert(
            "srv:1".into(),
            Pending {
                browser: 1,
                id: "x".into(),
                owner: "alice".into(),
                agent: "pc".into(),
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_agent_msg(
            &app,
            "bob",
            "pc",
            AgentMsg::Result {
                id: "srv:1".into(),
                ok: true,
                error: None,
                session: None,
            },
        );
        assert!(rx.try_recv().is_err(), "чужой агент получил ответ браузеру");
        assert_eq!(
            app.lock().pending.len(),
            1,
            "ответ чужого агента снял ожидание"
        );

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Result {
                id: "srv:1".into(),
                ok: true,
                error: None,
                session: None,
            },
        );
        assert!(rx.try_recv().unwrap().contains("\"id\":\"x\""));
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn search_goes_to_agent_and_answer_to_browser() {
        let (btx, mut brx) = mpsc::channel::<String>(4);
        let (atx, mut arx) = mpsc::channel::<ServerMsg>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: btx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let mut agent = entry();
        agent.tx = Some(atx);
        inner.agents.insert(("alice".into(), "pc".into()), agent);
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            1,
            BrowserMsg::Search {
                id: "search:1".into(),
                agent: "pc".into(),
                q: "иголка".into(),
            },
        );
        let cmd = match arx.try_recv().unwrap() {
            ServerMsg::Search { id, query } => {
                assert_eq!(query, "иголка");
                id
            }
            other => panic!("{other:?}"),
        };
        assert!(cmd.starts_with("1:"), "не тот ключ ответа: {cmd}");
        assert_eq!(app.lock().pending.len(), 1);

        // Новый запрос снимает ожидание прежнего: ответ на него уже не нужен.
        on_browser_msg(
            &app,
            1,
            BrowserMsg::Search {
                id: "search:2".into(),
                agent: "pc".into(),
                q: "иголка".into(),
            },
        );
        assert_eq!(
            app.lock().pending.len(),
            1,
            "прежний поиск остался ждать ответа"
        );
        let second = match arx.try_recv().unwrap() {
            ServerMsg::Search { id, .. } => id,
            other => panic!("{other:?}"),
        };
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Search {
                id: second,
                hits: vec![aipanel_proto::SearchHit {
                    session: "claude:s1".into(),
                    item: "m:0".into(),
                    ts: 1,
                    role: "user".into(),
                    kind: "text".into(),
                    text: "здесь иголка".into(),
                }],
                error: None,
            },
        );
        let out = brx.try_recv().unwrap();
        assert!(out.contains("\"t\":\"search\""));
        assert!(out.contains("\"id\":\"search:2\""));
        assert!(out.contains("здесь иголка"));
        assert!(app.lock().pending.is_empty());
    }

    #[test]
    fn image_answer_only_from_asked_agent_and_known_type() {
        let (tx, mut rx) = oneshot::channel();
        let mut inner = Inner::default();
        inner.images.insert(
            "img:1".into(),
            ImageWait {
                owner: "alice".into(),
                agent: "pc".into(),
                tx,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };
        let png = AgentMsg::Image {
            id: "img:1".into(),
            mime: "image/png".into(),
            data: aipanel_proto::b64::encode(b"\x89PNG"),
            error: None,
        };

        on_agent_msg(&app, "bob", "pc", png.clone());
        assert!(rx.try_recv().is_err(), "картинку принял чужой агент");
        on_agent_msg(&app, "alice", "pc", png);
        assert_eq!(
            rx.try_recv().unwrap(),
            Ok(("image/png".to_string(), b"\x89PNG".to_vec()))
        );

        let (tx, mut rx) = oneshot::channel();
        app.lock().images.insert(
            "img:2".into(),
            ImageWait {
                owner: "alice".into(),
                agent: "pc".into(),
                tx,
            },
        );
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Image {
                id: "img:2".into(),
                mime: "text/html".into(),
                data: "PGI+".into(),
                error: None,
            },
        );
        assert!(
            rx.try_recv().unwrap().is_err(),
            "пропущен не-картиночный тип"
        );

        // Фотография iPhone, которую агент не смог пережать в JPEG, уходит как
        // есть: Safari такие показывает сам.
        let (tx, mut rx) = oneshot::channel();
        app.lock().images.insert(
            "img:3".into(),
            ImageWait {
                owner: "alice".into(),
                agent: "pc".into(),
                tx,
            },
        );
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Image {
                id: "img:3".into(),
                mime: "image/heic".into(),
                data: "AAAA".into(),
                error: None,
            },
        );
        assert_eq!(
            rx.try_recv().unwrap().map(|(mime, _)| mime),
            Ok("image/heic".to_string())
        );
    }

    /// Распознанный текст — ответ на команду одного браузера: другому агенту и
    /// другому браузеру он достаться не должен, иначе диктовка одного человека
    /// оказалась бы в поле ввода другого.
    #[test]
    fn transcript_reaches_only_the_browser_that_asked() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.pending.insert(
            "srv:7".into(),
            Pending {
                browser: 1,
                id: "v".into(),
                owner: "alice".into(),
                agent: "pc".into(),
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        // Тот же владелец, но не та машина: текст не пересылается.
        on_agent_msg(
            &app,
            "alice",
            "laptop",
            AgentMsg::Transcript {
                id: "srv:7".into(),
                text: "привет".into(),
                error: None,
            },
        );
        assert!(
            rx.try_recv().is_err(),
            "текст от другого агента не пересылается"
        );
        assert_eq!(
            app.lock().pending.len(),
            1,
            "ответ другого агента не снимает ожидание"
        );

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Transcript {
                id: "srv:7".into(),
                text: "запусти карго тест".into(),
                error: None,
            },
        );
        let sent = rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"transcript\""), "{sent}");
        assert!(sent.contains("\"id\":\"v\""), "{sent}");
        assert!(sent.contains("запусти карго тест"), "{sent}");
        assert!(
            app.lock().pending.is_empty(),
            "ожидание снято ответом агента"
        );
    }

    /// PDF на экспорт — ответ на команду одного браузера: чужой агент его не
    /// пересылает, а мусор вместо PDF не принимается.
    #[test]
    fn pdf_reaches_only_the_browser_that_asked() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.pending.insert(
            "srv:9".into(),
            Pending {
                browser: 1,
                id: "e".into(),
                owner: "alice".into(),
                agent: "pc".into(),
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_agent_msg(
            &app,
            "alice",
            "laptop",
            AgentMsg::Pdf {
                id: "srv:9".into(),
                data: aipanel_proto::b64::encode(b"%PDF-1.4 test"),
                error: None,
            },
        );
        assert!(rx.try_recv().is_err(), "PDF от другого агента не пересылается");
        assert_eq!(app.lock().pending.len(), 1);

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Pdf {
                id: "srv:9".into(),
                data: aipanel_proto::b64::encode(b"not a pdf"),
                error: None,
            },
        );
        let sent = rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"export_pdf\""), "{sent}");
        assert!(sent.contains("\"error\":\""), "{sent}");
        assert!(app.lock().pending.is_empty());

        inner = Inner::default();
        let (tx, mut rx) = mpsc::channel::<String>(4);
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.pending.insert(
            "srv:10".into(),
            Pending {
                browser: 1,
                id: "e2".into(),
                owner: "alice".into(),
                agent: "pc".into(),
            },
        );
        *app.lock() = inner;
        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Pdf {
                id: "srv:10".into(),
                data: aipanel_proto::b64::encode(b"%PDF-1.4 test"),
                error: None,
            },
        );
        let sent = rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"export_pdf\""), "{sent}");
        assert!(sent.contains("\"id\":\"e2\""), "{sent}");
        assert!(sent.contains("\"error\":null"), "{sent}");
        assert!(app.lock().pending.is_empty());
    }

    /// Путь сохранённого вложения — ответ на команду одного браузера: другой
    /// агент его не пересылает и ожидание не снимает. Иначе путь от чужого
    /// файла встал бы в поле ввода другого человека.
    #[test]
    fn attach_path_reaches_only_the_browser_that_asked() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.pending.insert(
            "srv:8".into(),
            Pending {
                browser: 1,
                id: "a".into(),
                owner: "alice".into(),
                agent: "pc".into(),
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        // Та же машина, но чужой владелец: путь не пересылается.
        on_agent_msg(
            &app,
            "bob",
            "pc",
            AgentMsg::Attached {
                id: "srv:8".into(),
                path: ".aipanel-uploads/план.txt".into(),
                error: None,
            },
        );
        assert!(rx.try_recv().is_err(), "путь принял чужой владелец");
        assert_eq!(
            app.lock().pending.len(),
            1,
            "ответ чужого владельца снял ожидание"
        );

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::AttachReady {
                id: "srv:8".into(),
            },
        );
        let sent = rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"attach_ready\""), "{sent}");
        assert!(sent.contains("\"id\":\"a\""), "{sent}");

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::AttachProgress {
                id: "srv:8".into(),
                seq: 0,
                got: 1024,
            },
        );
        let sent = rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"attach_progress\""), "{sent}");
        assert!(sent.contains("\"got\":1024"), "{sent}");
        assert!(
            !app.lock().pending.is_empty(),
            "ход передачи не снимает ожидание пути"
        );

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Attached {
                id: "srv:8".into(),
                path: ".aipanel-uploads/план.txt".into(),
                error: None,
            },
        );
        let sent = rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"attached\""), "{sent}");
        assert!(sent.contains("\"id\":\"a\""), "{sent}");
        assert!(sent.contains(".aipanel-uploads/план.txt"), "{sent}");
        assert!(
            app.lock().pending.is_empty(),
            "ожидание снято ответом агента"
        );
    }

    /// Части вложения идут агенту по порядку, а сервер проверяет номера и
    /// размер: так он может отменить передачу, не дожидаясь ответа агента.
    #[test]
    fn attach_chunks_go_to_the_agent_in_order() {
        let (agent_tx, mut agent_rx) = mpsc::channel::<ServerMsg>(8);
        let (browser_tx, mut browser_rx) = mpsc::channel::<String>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(agent_tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            7,
            BrowserEntry {
                tx: browser_tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            7,
            BrowserMsg::AttachBegin {
                id: "a".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                name: "x.bin".into(),
                size: 2048,
            },
        );
        let cmd = match agent_rx.try_recv().unwrap() {
            ServerMsg::AttachBegin { id, name, size, .. } => {
                assert_eq!((name.as_str(), size), ("x.bin", 2048));
                id
            }
            other => panic!("не начало вложения: {other:?}"),
        };

        let data = aipanel_proto::b64::encode(&[7u8; 1024]);
        for seq in 0..2 {
            on_browser_msg(
                &app,
                7,
                BrowserMsg::AttachChunk {
                    id: "a".into(),
                    seq,
                    data: data.clone(),
                },
            );
            match agent_rx.try_recv().unwrap() {
                ServerMsg::AttachChunk { id, seq: got, .. } => {
                    assert_eq!((id.as_str(), got), (cmd.as_str(), seq));
                }
                other => panic!("не часть вложения: {other:?}"),
            }
        }

        on_browser_msg(&app, 7, BrowserMsg::AttachEnd { id: "a".into() });
        match agent_rx.try_recv().unwrap() {
            ServerMsg::AttachEnd { id } => assert_eq!(id, cmd),
            other => panic!("не конец вложения: {other:?}"),
        }
        assert_eq!(
            app.lock().pending.len(),
            1,
            "путь от агента ещё ждём"
        );
        assert!(app.lock().uploads.is_empty(), "передача снята с учёта");
        assert!(
            browser_rx.try_recv().is_err(),
            "до пути панели нечего получать"
        );
    }

    /// Часть не по порядку или больше заявленного размера — передача
    /// отменяется: агент убирает недописанный файл, панель получает причину.
    #[test]
    fn attach_bad_chunk_cancels_the_upload() {
        let (agent_tx, mut agent_rx) = mpsc::channel::<ServerMsg>(8);
        let (browser_tx, mut browser_rx) = mpsc::channel::<String>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(agent_tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            7,
            BrowserEntry {
                tx: browser_tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        on_browser_msg(
            &app,
            7,
            BrowserMsg::AttachBegin {
                id: "a".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                name: "x.bin".into(),
                size: 1024,
            },
        );
        let cmd = match agent_rx.try_recv().unwrap() {
            ServerMsg::AttachBegin { id, .. } => id,
            other => panic!("не начало вложения: {other:?}"),
        };

        // Первая часть — сразу вторая по счёту.
        let data = aipanel_proto::b64::encode(&[7u8; 512]);
        on_browser_msg(
            &app,
            7,
            BrowserMsg::AttachChunk {
                id: "a".into(),
                seq: 1,
                data: data.clone(),
            },
        );
        match agent_rx.try_recv().unwrap() {
            ServerMsg::AttachCancel { id } => assert_eq!(id, cmd),
            other => panic!("не отмена вложения: {other:?}"),
        }
        let error = browser_rx.try_recv().unwrap();
        assert!(error.contains("\"ok\":false"), "{error}");
        assert!(error.contains("не по порядку"), "{error}");
        assert!(app.lock().uploads.is_empty(), "передача снята с учёта");
        assert!(app.lock().pending.is_empty(), "ожидание пути снято");

        // А теперь части больше, чем заявлено в размере.
        on_browser_msg(
            &app,
            7,
            BrowserMsg::AttachBegin {
                id: "b".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                name: "y.bin".into(),
                size: 1024,
            },
        );
        let _ = agent_rx.try_recv().unwrap();
        on_browser_msg(
            &app,
            7,
            BrowserMsg::AttachChunk {
                id: "b".into(),
                seq: 0,
                data: data.clone(),
            },
        );
        let _ = agent_rx.try_recv().unwrap(); // часть ушла агенту
        on_browser_msg(
            &app,
            7,
            BrowserMsg::AttachChunk {
                id: "b".into(),
                seq: 1,
                data: data.clone(),
            },
        );
        let _ = agent_rx.try_recv().unwrap(); // и эта тоже
        on_browser_msg(
            &app,
            7,
            BrowserMsg::AttachChunk {
                id: "b".into(),
                seq: 2,
                data,
            },
        );
        match agent_rx.try_recv().unwrap() {
            ServerMsg::AttachCancel { .. } => {}
            other => panic!("не отмена вложения: {other:?}"),
        }
        let error = browser_rx.try_recv().unwrap();
        assert!(error.contains("больше, чем размер"), "{error}");
    }

    /// Параметры окна «Новая сессия» — тоже ответ на команду одного браузера:
    /// другой агент их не пересылает и ожидание не снимает.
    /// Вставленная картинка лежит в памяти сервера и не трогает каталог
    /// проекта, пока сообщение не отправили. Убрать её может только владелец.
    #[test]
    fn pasted_image_waits_on_the_server_until_sent() {
        let (agent_tx, mut agent_rx) = mpsc::channel::<ServerMsg>(8);
        let (browser_tx, mut browser_rx) = mpsc::channel::<String>(8);
        let (other_tx, _other_rx) = mpsc::channel::<String>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(agent_tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            7,
            BrowserEntry {
                tx: browser_tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.browsers.insert(
            8,
            BrowserEntry {
                tx: other_tx,
                owner: "bob".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[0u8; 32]].concat();
        on_browser_msg(
            &app,
            7,
            BrowserMsg::Paste {
                id: "p".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                name: "Снимок экрана.png".into(),
                data: aipanel_proto::b64::encode(&png),
            },
        );
        let sent = browser_rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"paste_uploaded\""), "{sent}");
        let staged: Vec<String> = app.lock().staged.keys().cloned().collect();
        assert_eq!(staged.len(), 1, "картинка ждёт отправки");
        assert!(
            app.lock()
                .staged
                .values()
                .all(|s| s.name == "Снимок экрана.png"),
            "имя картинки сохранено"
        );
        assert!(
            agent_rx.try_recv().is_err(),
            "до отправки агенту нечего слать"
        );

        // Чужой браузер не может выбросить картинку по её ключу.
        let key = staged[0].clone();
        on_browser_msg(
            &app,
            8,
            BrowserMsg::PasteDrop {
                staged: key.clone(),
            },
        );
        assert_eq!(app.lock().staged.len(), 1, "чужую картинку не убрали");
        on_browser_msg(&app, 7, BrowserMsg::PasteDrop { staged: key });
        assert!(app.lock().staged.is_empty(), "свою картинку убрали");
    }

    /// При отправке сервер сам шлёт картинку агенту частями: две в пути, конец
    /// — после последней. Путь и очистка — как у обычного вложения.
    #[test]
    fn staged_image_is_sent_to_the_agent_in_chunks() {
        let (agent_tx, mut agent_rx) = mpsc::channel::<ServerMsg>(32);
        let (browser_tx, mut browser_rx) = mpsc::channel::<String>(8);
        let mut inner = Inner::default();
        inner.agents.insert(
            ("alice".into(), "pc".into()),
            AgentEntry {
                tx: Some(agent_tx),
                ..entry()
            },
        );
        inner.browsers.insert(
            7,
            BrowserEntry {
                tx: browser_tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        // Три части: две уйдут сразу, третья — после подтверждения первой.
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(MAX_ATTACH_CHUNK_BYTES * 2 + 10, 0);
        on_browser_msg(
            &app,
            7,
            BrowserMsg::Paste {
                id: "p".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                name: "shot.png".into(),
                data: aipanel_proto::b64::encode(&png),
            },
        );
        let sent = browser_rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"paste_uploaded\""), "{sent}");
        let staged = app.lock().staged.keys().next().cloned().unwrap();

        on_browser_msg(
            &app,
            7,
            BrowserMsg::AttachStaged {
                id: "s".into(),
                agent: "pc".into(),
                session: "opencode:s1".into(),
                staged,
            },
        );
        let cmd = match agent_rx.try_recv().unwrap() {
            ServerMsg::AttachBegin { id, name, size, .. } => {
                assert_eq!(name, "shot.png");
                assert_eq!(size, png.len() as u64);
                id
            }
            other => panic!("не начало картинки: {other:?}"),
        };
        assert!(
            app.lock().staged.is_empty(),
            "байты перешли в передачу и не хранятся дважды"
        );
        assert!(
            agent_rx.try_recv().is_err(),
            "части ждут, пока агент откроет файл"
        );

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::AttachReady { id: cmd.clone() },
        );
        for seq in 0..2 {
            match agent_rx.try_recv().unwrap() {
                ServerMsg::AttachChunk { seq: got, .. } => assert_eq!(got, seq),
                other => panic!("не часть картинки: {other:?}"),
            }
        }
        assert!(
            agent_rx.try_recv().is_err(),
            "в пути ровно две части, третья ждёт подтверждения"
        );

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::AttachProgress {
                id: cmd.clone(),
                seq: 0,
                got: MAX_ATTACH_CHUNK_BYTES as u64,
            },
        );
        match agent_rx.try_recv().unwrap() {
            ServerMsg::AttachChunk { seq, .. } => assert_eq!(seq, 2),
            other => panic!("не последняя часть: {other:?}"),
        }
        match agent_rx.try_recv().unwrap() {
            ServerMsg::AttachEnd { id } => assert_eq!(id, cmd),
            other => panic!("не конец картинки: {other:?}"),
        }
        assert!(app.lock().pending.len() == 1, "путь ещё ждём");

        on_agent_msg(
            &app,
            "alice",
            "pc",
            AgentMsg::Attached {
                id: cmd.clone(),
                path: ".aipanel-uploads/shot.png".into(),
                error: None,
            },
        );
        // Браузер получал и «файл открыт», и прогресс; путь — последним.
        let mut sent = String::new();
        while let Ok(msg) = browser_rx.try_recv() {
            if msg.contains("\"t\":\"attached\"") {
                sent = msg;
            }
        }
        assert!(sent.contains(".aipanel-uploads/shot.png"), "{sent}");
        assert!(app.lock().pending.is_empty(), "ожидание снято");
        assert!(app.lock().staged_out.is_empty(), "передача снята с учёта");
    }

    #[test]
    fn launch_state_reaches_only_the_browser_that_asked() {
        let (tx, mut rx) = mpsc::channel::<String>(4);
        let mut inner = Inner::default();
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.pending.insert(
            "srv:9".into(),
            Pending {
                browser: 1,
                id: "l".into(),
                owner: "alice".into(),
                agent: "pc".into(),
            },
        );
        let app = App {
            inner: Mutex::new(inner),
            users: BTreeMap::new(),
            vapid: None,
            vapid_contact: None,
            login_delay: Duration::ZERO,
        };

        let prefs = AgentMsg::LaunchState {
            id: "srv:9".into(),
            tool: "opencode".into(),
            claude: "sonnet".into(),
            opencode: "prov/model".into(),
            codex: "gpt-6".into(),
            dsh: "deepseek-account/deepseek-flash".into(),
        };
        on_agent_msg(&app, "alice", "laptop", prefs.clone());
        assert!(
            rx.try_recv().is_err(),
            "параметры другого агента не пересылаются"
        );
        assert_eq!(
            app.lock().pending.len(),
            1,
            "ответ другого агента не снимает ожидание"
        );

        on_agent_msg(&app, "alice", "pc", prefs);
        let sent = rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"launch_state\""), "{sent}");
        assert!(sent.contains("\"id\":\"l\""), "{sent}");
        assert!(sent.contains("\"opencode\":\"prov/model\""), "{sent}");
        assert!(
            app.lock().pending.is_empty(),
            "ожидание снято ответом агента"
        );
    }

    /// Переподключение или изменение состояния агента одного пользователя
    /// не должно пересобирать список у браузеров других пользователей: иначе
    /// чужой агент, ушедший в цикл переподключений, нагружает все вкладки.
    #[test]
    fn broadcast_agents_only_reaches_owner_browsers() {
        let mut inner = Inner::default();
        let (alice_tx, mut alice_rx) = mpsc::channel::<String>(4);
        let (bob_tx, mut bob_rx) = mpsc::channel::<String>(4);
        inner.browsers.insert(
            1,
            BrowserEntry {
                tx: alice_tx,
                owner: "alice".into(),
                watching: None,
                sub: None,
            },
        );
        inner.browsers.insert(
            2,
            BrowserEntry {
                tx: bob_tx,
                owner: "bob".into(),
                watching: None,
                sub: None,
            },
        );

        inner.broadcast_agents("alice");
        let sent = alice_rx.try_recv().unwrap();
        assert!(sent.contains("\"t\":\"agents\""), "{sent}");
        assert!(
            bob_rx.try_recv().is_err(),
            "браузер другого пользователя не получает чужой список"
        );
        inner.broadcast_agents("alice");
        assert!(
            alice_rx.try_recv().is_err(),
            "тот же список повторно не рассылается"
        );
        inner.list_width.insert("alice".into(), (1, 420));
        inner.broadcast_agents("alice");
        let sent = alice_rx.try_recv().unwrap();
        assert!(sent.contains("\"list_width\":420"), "{sent}");
        assert!(
            bob_rx.try_recv().is_err(),
            "изменение у alice не уходит браузеру bob"
        );
    }

    #[test]
    fn duplicate_agent_instance_cannot_replace_live_connection() {
        let mut inner = Inner::default();
        let key = ("alice".to_string(), "pc".to_string());
        let mut pc = entry();
        let (tx, _rx) = mpsc::channel(4);
        pc.tx = Some(tx);
        inner.agents.insert(key.clone(), pc);
        inner.agent_instances.insert(key.clone(), "run-a".into());

        assert!(
            inner.accept_agent_attach(&key, "run-a"),
            "та же копия переподключается"
        );
        assert!(
            !inner.accept_agent_attach(&key, "run-b"),
            "вторая копия с тем же именем получает отказ"
        );
        assert!(
            !inner.accept_agent_attach(&key, ""),
            "старый агент не вытесняет новое живое соединение"
        );
    }

    #[test]
    fn legacy_agent_takeover_churn_is_limited() {
        let mut inner = Inner::default();
        let key = ("alice".to_string(), "pc".to_string());
        let mut pc = entry();
        let (tx, _rx) = mpsc::channel(4);
        pc.tx = Some(tx);
        inner.agents.insert(key.clone(), pc);

        for _ in 0..3 {
            assert!(inner.accept_agent_attach(&key, ""));
        }
        assert!(
            !inner.accept_agent_attach(&key, ""),
            "частые перехваты старого агента вызывают паузу"
        );
        // Если живое соединение всё же упало, агента принимаем снова.
        inner.agents.get_mut(&key).unwrap().tx = None;
        assert!(inner.accept_agent_attach(&key, ""));
    }
}
