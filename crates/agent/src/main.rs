//! Локальный агент AiPanel: сам подключается к серверу панели (исходящий WebSocket),
//! сообщает о сессиях Claude Code и opencode и выполняет команды из панели.

mod admin;
mod ask;
mod attach;
mod backend;
mod claude;
mod codex;
mod config;
mod dirs;
mod drafts;
mod dsh;
mod favorites;
mod files;
mod folds;
mod forks;
mod git;
mod handoff;
mod icons;
mod image;
mod install;
mod launch;
mod liststate;
mod opencode;
mod pdf;
mod perm;
mod platform;
mod procs;
mod push;
mod remote;
mod repo;
mod scheduled;
mod screen;
mod scroll;
mod search;
mod shares;
mod status;
mod symbols;
mod tasks;
mod terminal;
mod text;
mod util;
mod voice;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use aipanel_proto::{
    AgentMsg, Favorite, FileIcon, Limits, SearchHit, ServerMsg, SessionInfo, MAX_DRAFT_TEXT,
    MAX_ITEM_ID, MAX_PROJECT_KEY, MAX_SEARCH_HITS,
};
use futures_util::{SinkExt, StreamExt};
use tokio::{
    net::TcpStream,
    sync::{mpsc, Notify},
    task::JoinHandle,
};
use tokio_tungstenite::{
    tungstenite::{client::IntoClientRequest, Message},
    MaybeTlsStream, WebSocketStream,
};

use crate::{
    backend::Backend, claude::Claude, codex::Codex, config::Config, dsh::Dsh,
    opencode::OpenCode,
};

struct Agent {
    cfg: Config,
    /// Инструменты, сессии которых показывает агент. Порядок — порядок в
    /// `agent.toml`: он же и в списке сессий.
    backends: Vec<Box<dyn Backend>>,
    out: mpsc::UnboundedSender<AgentMsg>,
    rescan: Arc<Notify>,
    /// Будит проверку лимитов: сразу после подключения к серверу.
    limits_now: Arc<Notify>,
    force_limits: AtomicBool,
    online: AtomicBool,
    force: AtomicBool,
    /// Наблюдение за лентой сессии: ключ — `tool:id`.
    watchers: Mutex<HashMap<String, JoinHandle<()>>>,
    /// Наблюдение за лентой подагента: ключ — (сессия, подагент).
    sub_watchers: Mutex<HashMap<(String, String), JoinHandle<()>>>,
    /// Каталог каждой известной сессии: от него считаются относительные пути картинок.
    cwds: Mutex<HashMap<String, String>>,
    /// Объявления символов в файлах проектов: по ним панель переходит к
    /// определению по клику. Кэш общий на агента, поэтому повторный клик
    /// не разбирает проект заново.
    symbols: Arc<symbols::Index>,
    /// Идущие вложения: id команды -> очередь писателю. Части пишет отдельная
    /// задача, поэтому порядок сохраняется, а диск не задерживает сообщения.
    uploads: Mutex<HashMap<String, mpsc::Sender<attach::Job>>>,
    /// Избранные сообщения сессий: файл `favorites.json` в общем каталоге памяти
    /// панели.
    favorites: Mutex<favorites::Store>,
    /// Недописанные сообщения сессий: файл `drafts.json` в общем каталоге памяти
    /// панели. Хранятся у агента, поэтому черновик общий для всех устройств.
    drafts: Mutex<drafts::Store>,
    /// Родство сессий: файл `forks.json` в общем каталоге памяти. По нему
    /// панель строит дерево — копия или продолжение в другом инструменте под
    /// исходной сессией.
    forks: Mutex<forks::Store>,
    /// Переходы, чья новая сессия ещё не появилась в списке: Claude Code
    /// создаёт её окном и ключ становится известен только со следующего
    /// сканирования. По нему ставится родство с исходной сессией.
    pending_handoffs: Mutex<Vec<PendingHandoff>>,
    /// Параметры окна «Новая сессия» — последний инструмент, модель каждого и
    /// недавние модели: файл `launch.json` в общем каталоге памяти панели. Тоже
    /// общие для всех устройств.
    launch: Mutex<launch::Store>,
    /// Закреплённые сессии и свёрнутые проекты: файл `list.json` в общем
    /// каталоге памяти панели. Тоже общие для всех устройств.
    liststate: Mutex<liststate::Store>,
    /// Отпечаток `list.json` на момент, когда это состояние ушло на сервер: по
    /// нему видно, что закрепы изменила вторая копия агента с той же памятью.
    list_stamp: Mutex<util::Stamp>,
    /// Состояние правой панели файлов: файл `files.json` в общем каталоге памяти
    /// панели. Тоже общее для всех устройств.
    files: Mutex<files::state::Store>,
    /// Состояние нижней панели Git: файл `git.json` в общем каталоге памяти
    /// панели. Тоже общее для всех устройств.
    git: Mutex<git::state::Store>,
    /// Состояние нижней панели терминала: файл `terminal.json` там же.
    terminal: Mutex<terminal::state::Store>,
    /// Идущие команды терминала: id команды -> способ её остановить.
    terminals: Mutex<HashMap<String, terminal::Job>>,
    /// Идёт команда администратора через служебную задачу: она одна, файлы
    /// обмена у неё одни. Вторая команда ждёт или получает отказ.
    admin_busy: AtomicBool,
    /// Системные значки типов файлов: `icons.json` в общем каталоге памяти
    /// панели. Значок зависит от типа, поэтому хранится по ключу и спрашивается
    /// один раз.
    icons: Mutex<icons::Store>,
    /// Подписки устройств на push-уведомления: файл `push.json` в каталоге агента.
    push: Mutex<push::Store>,
    /// Место чтения: положение прокрутки списка сессий и ленты каждой сессии.
    /// Файл `scroll.json` в общем каталоге памяти панели. Тоже общее для всех
    /// устройств.
    scroll: Mutex<scroll::Store>,
    /// Свёрнутые ходы ленты: какие ответы агента человек свернул, чтобы видеть
    /// только свой вопрос и итог. Файл `folds.json` в общем каталоге памяти
    /// панели. Тоже общее для всех устройств.
    folds: Mutex<folds::Store>,
    /// Ссылки на просмотр лент: файл `shares.json` там же. Хранятся только
    /// SHA-256 токенов, сами токены ссылок на диск не попадают.
    shares: Mutex<shares::Store>,
    /// Отложенные сообщения: файл `scheduled.json` в общем каталоге памяти
    /// панели. Их отправляет сам агент — панель и сервер могут быть закрыты.
    schedules: Mutex<scheduled::Store>,
    /// Будит планировщик отложек: список изменили, ответа ждут быстрее тика.
    schedules_now: Arc<Notify>,
    /// Состояние каждой известной сессии по её ключу: по нему планировщик
    /// отложек понимает, что ход закончился и «после конца хода» пора отправлять.
    statuses: Mutex<HashMap<String, String>>,
    /// Имя этой копии агента в метке отправки отложек. Копии у машины две, и
    /// сообщение должен отправить ровно один из них.
    schedule_token: String,
    /// Голосовой ввод: распознавание записи на этой машине.
    voice: voice::Voice,
    // Состояние для команды `status` (см. status.rs).
    started: i64,
    connected_since: AtomicI64,
    sessions: AtomicUsize,
    last_error: Mutex<String>,
}

/// Идентификатор сессии попадает в имя файла, аргумент команды и URL,
/// поэтому от сервера принимаются только безопасные символы.
fn split_key(key: &str) -> Result<(&str, &str), String> {
    match key.split_once(':') {
        Some((tool, id)) if safe_id(id) => Ok((tool, id)),
        _ => Err(format!("некорректный ключ сессии: {key}")),
    }
}

/// Идентификатор попадает в имя файла, аргумент команды и URL,
/// поэтому от сервера принимаются только безопасные символы.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Состояние списка сессий для панели: закрепы, свёрнутые проекты и копии.
fn list_msg(store: &Mutex<liststate::Store>) -> AgentMsg {
    let store = store.lock().unwrap();
    let (pins, closed) = store.list();
    let collapsed = store.collapsed();
    AgentMsg::SessionList {
        pins,
        closed,
        collapsed,
    }
}

/// Что можно положить в избранное: сообщение человека или ответ агента и его
/// идентификатор без управляющих символов. id элемента ленты содержит `:`,
/// поэтому проверяется не как `safe_id`.
fn valid_favorite(id: &str, role: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ITEM_ID
        && !id.chars().any(char::is_control)
        && matches!(role, "user" | "assistant")
}

/// Идентификатор элемента ленты, пришедший из панели: тот же предел и запрет
/// управляющих символов, что у избранного. По нему ищется сообщение в
/// переписке, поэтому пустой или без `:` не годится.
fn valid_item_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ITEM_ID
        && !id.chars().any(char::is_control)
        && id.contains(':')
}

/// Говорящее название копии по выделенному тексту: одна строка не длиннее
/// [`SPAWN_TITLE_MAX`] символов, обрезка по границе слова. Короткий или пустой
/// текст названия не даёт — остаётся то, что поставил инструмент.
fn spawn_title(text: &str) -> Option<String> {
    const SPAWN_TITLE_MAX: usize = 80;
    let mut title = String::new();
    let mut used = 0usize;
    for word in text.split_whitespace() {
        let len = word.chars().count();
        let extra = if title.is_empty() { len } else { len + 1 };
        if used + extra > SPAWN_TITLE_MAX {
            if title.is_empty() {
                let mut cut: String = word.chars().take(SPAWN_TITLE_MAX).collect();
                cut.push('…');
                return Some(cut);
            }
            title.push('…');
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
        used += extra;
    }
    (title.chars().count() >= 3).then_some(title)
}

/// Промт для модели: короткое название копии по выделенному фрагменту. Сам
/// фрагмент обрезается до 1200 символов — названию больше не нужно.
pub(crate) fn title_prompt(text: &str) -> String {
    const CLIP: usize = 1200;
    let mut clip = String::new();
    let mut used = 0usize;
    for word in text.split_whitespace() {
        let len = word.chars().count();
        let extra = if clip.is_empty() { len } else { len + 1 };
        if used + extra > CLIP {
            clip.push('…');
            break;
        }
        if !clip.is_empty() {
            clip.push(' ');
        }
        clip.push_str(word);
        used += extra;
    }
    format!(
        "Придумай короткое название для обсуждения фрагмента переписки: 2–6 слов, до 60 символов, на языке фрагмента, без кавычек и точки в конце. Верни только название.\n\nФрагмент:\n{clip}"
    )
}

/// Ответ модели как название: первая непустая строка, без кавычек, служебного
/// префикса и точки в конце.
fn clean_ai_title(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = line
        .strip_prefix("Название:")
        .or_else(|| line.strip_prefix("Заголовок:"))
        .unwrap_or(line)
        .trim();
    let line = line.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | '«' | '»' | '.' | '!' | ';' | ':'
            )
    });
    spawn_title(line)
}

/// Сколько ждать появления новой сессии после перехода: Claude Code пишет её
/// в реестр через пару секунд, а если окно ждёт доверия к каталогу — дольше.
const HANDOFF_WAIT_MS: i64 = 60_000;

/// Переход в инструмент, который не вернул ключ новой сессии: она появится в
/// следующем сканировании, и её нужно связать с исходной. `keys` — сессии
/// этого инструмента в каталоге до перехода; чего в них нет, то и новое.
struct PendingHandoff {
    tool: String,
    cwd: String,
    parent: String,
    keys: HashSet<String>,
    since: i64,
}

/// Каталоги сессий приходят из разных инструментов и могут отличаться
/// разделителями, а на Windows — ещё и регистром.
fn same_dir(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_owned();
    let (a, b) = (norm(a), norm(b));
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// Связи перехода, которые можно поставить по этому сканированию: первая
/// сессия инструмента в том же каталоге, которой не было до перехода. Запись
/// снимается, когда сессия нашлась или время ожидания вышло.
fn take_handoff_links(
    pending: &mut Vec<PendingHandoff>,
    list: &[SessionInfo],
    now: i64,
) -> Vec<(String, String)> {
    let mut links = Vec::new();
    let mut claimed = HashSet::new();
    pending.retain(|p| {
        if now.saturating_sub(p.since) > HANDOFF_WAIT_MS {
            return false;
        }
        let hit = list.iter().find(|s| {
            s.tool == p.tool
                && !p.keys.contains(&s.key)
                && !claimed.contains(&s.key)
                && same_dir(&s.cwd, &p.cwd)
        });
        match hit {
            Some(s) => {
                claimed.insert(s.key.clone());
                links.push((s.key.clone(), p.parent.clone()));
                false
            }
            None => true,
        }
    });
    links
}

impl Agent {
    /// Сессии инструмента `tool` в каталоге `cwd` до перехода: по этому
    /// набору следующее сканирование узнает новую сессию.
    fn handoff_baseline(&self, tool: &str, cwd: &str) -> HashSet<String> {
        let prefix = format!("{tool}:");
        self.cwds
            .lock()
            .unwrap()
            .iter()
            .filter(|(key, dir)| key.starts_with(&prefix) && same_dir(dir, cwd))
            .map(|(key, _)| key.clone())
            .collect()
    }

    fn handle(self: &Arc<Self>, msg: ServerMsg) {
        match msg {
            ServerMsg::Watch { session, page } => {
                let me = Arc::clone(self);
                let key = session.clone();
                let task = tokio::spawn(async move {
                    let out = me.out.clone();
                    if let Ok((backend, id)) = me.session(&key) {
                        backend.watch(key.clone(), id.to_owned(), page, out).await;
                    }
                });
                if let Some(old) = self.watchers.lock().unwrap().insert(session, task) {
                    old.abort();
                }
            }
            ServerMsg::Unwatch { session } => {
                if let Some(task) = self.watchers.lock().unwrap().remove(&session) {
                    task.abort();
                }
            }
            ServerMsg::WatchSub { session, sub } => {
                if !safe_id(&sub) {
                    return;
                }
                let me = Arc::clone(self);
                let key = session.clone();
                let sub_key = (session, sub.clone());
                let task = tokio::spawn(async move {
                    let out = me.out.clone();
                    if let Ok((backend, id)) = me.session(&key) {
                        backend
                            .watch_sub(key.clone(), id.to_owned(), sub, out)
                            .await;
                    }
                });
                if let Some(old) = self.sub_watchers.lock().unwrap().insert(sub_key, task) {
                    old.abort();
                }
            }
            ServerMsg::UnwatchSub { session, sub } => {
                if let Some(task) = self.sub_watchers.lock().unwrap().remove(&(session, sub)) {
                    task.abort();
                }
            }
            ServerMsg::Older { session, page } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = match me.session(&session) {
                        Ok((backend, id)) => backend.older(id, page).await,
                        Err(e) => Err(e),
                    };
                    let msg = match result {
                        Ok((items, more)) => AgentMsg::Older {
                            session,
                            items,
                            more,
                            error: None,
                        },
                        Err(e) => AgentMsg::Older {
                            session,
                            items: Vec::new(),
                            more: false,
                            error: Some(e),
                        },
                    };
                    let _ = me.out.send(msg);
                });
            }
            ServerMsg::PushSub { sub, on } => {
                let endpoint = sub.endpoint.clone();
                if let Err(e) = self.push.lock().unwrap().set(sub, on) {
                    util::log(&format!("push: {e}"));
                } else {
                    util::log(&format!(
                        "push: подписка {} {endpoint}",
                        if on {
                            "сохранена"
                        } else {
                            "удалена"
                        }
                    ));
                }
            }
            ServerMsg::Favorites { session } => {
                let items = self.favorites.lock().unwrap().list(&session);
                let _ = self.out.send(AgentMsg::Favorites { session, items });
            }
            ServerMsg::Favorite {
                session,
                item,
                on,
                ts,
                role,
                text,
                of,
            } => {
                // В избранном — только сообщения переписки: вызовы инструментов
                // и служебные строки туда не попадают.
                if !valid_favorite(&item, &role) || !(of.is_empty() || valid_favorite(&of, &role)) {
                    util::log(&format!(
                        "favorite: некорректное сообщение «{item}» ({role})"
                    ));
                    return;
                }
                let (items, error) = {
                    let mut store = self.favorites.lock().unwrap();
                    let error = store
                        .set(
                            &session,
                            Favorite {
                                id: item,
                                ts,
                                role,
                                text,
                                of,
                            },
                            on,
                        )
                        .err();
                    (store.list(&session), error)
                };
                if let Some(e) = error {
                    util::log(&format!("favorite: {e}"));
                }
                // Список уходит и при ошибке записи: в памяти он уже изменён, а
                // расходиться с показанными звёздами панели ему нельзя.
                let _ = self.out.send(AgentMsg::Favorites { session, items });
            }
            ServerMsg::Drafts { session } => {
                let text = self.drafts.lock().unwrap().get(&session);
                let _ = self.out.send(AgentMsg::Draft { session, text });
            }
            ServerMsg::Draft { session, text } => {
                // Ключ сессии попадает в файл черновиков: принимаются только
                // известные инструменты и безопасные идентификаторы.
                if split_key(&session).is_err() {
                    util::log(&format!("draft: некорректный ключ сессии {session}"));
                    return;
                }
                let text = if text.chars().count() > MAX_DRAFT_TEXT {
                    text.chars().take(MAX_DRAFT_TEXT).collect()
                } else {
                    text
                };
                let error = self
                    .drafts
                    .lock()
                    .unwrap()
                    .set(&session, text.clone(), util::now_ms())
                    .err();
                if let Some(e) = error {
                    util::log(&format!("draft: {e}"));
                }
                // Текст уходит обратно всем наблюдателям, включая отправителя:
                // так все устройства показывают один и тот же черновик.
                let _ = self.out.send(AgentMsg::Draft { session, text });
            }
            ServerMsg::Schedules { session } => {
                if split_key(&session).is_err() {
                    return;
                }
                let items = self.schedules.lock().unwrap().list(&session);
                let _ = self.out.send(AgentMsg::Schedules { session, items });
            }
            ServerMsg::ScheduleAdd {
                id,
                session,
                text,
                kind,
                at,
            } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = me.add_schedule(&session, text, &kind, at);
                    let ok = result.is_ok();
                    me.finish(id, result.map(|()| None));
                    me.broadcast_schedules(&session);
                    if ok {
                        me.schedules_now.notify_one();
                    }
                });
            }
            ServerMsg::ScheduleDelete {
                id,
                session,
                schedule,
            } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result =
                        me.schedules
                            .lock()
                            .unwrap()
                            .remove(&session, &schedule, util::now_ms());
                    me.finish(id, result.map(|()| None));
                    me.broadcast_schedules(&session);
                });
            }
            ServerMsg::ScheduleNow {
                id,
                session,
                schedule,
            } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = me.send_scheduled_now(&session, &schedule).await;
                    me.finish(id, result.map(|()| None));
                    me.broadcast_schedules(&session);
                });
            }
            ServerMsg::Scrolls { id, session } => {
                // Файл маленький и уже прочитан при запуске: отвечаем сразу,
                // чтобы место чтения пришло раньше самой ленты.
                let pos = self.scroll.lock().unwrap().session(&session);
                let _ = self.out.send(AgentMsg::Scroll { id, session, pos });
            }
            ServerMsg::ScrollSet { session, pos } => {
                // Ключ сессии попадает в файл: принимаются только известные
                // инструменты и безопасные идентификаторы.
                if split_key(&session).is_err() {
                    util::log(&format!("scroll: некорректный ключ сессии {session}"));
                    return;
                }
                let Some(pos) = pos.clean() else {
                    util::log(&format!(
                        "scroll: некорректное место чтения сессии {session}"
                    ));
                    return;
                };
                if let Err(e) =
                    self.scroll
                        .lock()
                        .unwrap()
                        .set_session(&session, pos, util::now_ms())
                {
                    util::log(&format!("scroll: {e}"));
                }
            }
            ServerMsg::ListScroll { pos, ts } => {
                let Some(pos) = pos.clean() else {
                    util::log("scroll: некорректное место списка сессий");
                    return;
                };
                if let Err(e) = self.scroll.lock().unwrap().set_list(pos, ts) {
                    util::log(&format!("scroll: {e}"));
                }
            }
            ServerMsg::Language { language, ts } => {
                let saved = self.liststate.lock().unwrap().set_language(language, ts);
                if let Err(e) = saved {
                    util::log(&format!("list language: {e}"));
                }
            }
            ServerMsg::ListWidth { width, ts } => {
                // Ширина списка одна на пользователя: пишем её в общий файл
                // состояния и никому не пересылаем — остальные агенты получат
                // её от сервера, если их значение оказалось старее.
                let saved = self.liststate.lock().unwrap().set_width(width, ts);
                if let Err(e) = saved {
                    util::log(&format!("list width: {e}"));
                }
            }
            ServerMsg::Folds { session } => {
                let states = self.folds.lock().unwrap().get(&session);
                let _ = self.out.send(AgentMsg::Folds { session, states });
            }
            ServerMsg::FoldsSet { session, states } => {
                // Ключ сессии попадает в файл: принимаются только известные
                // инструменты и безопасные идентификаторы.
                if split_key(&session).is_err() {
                    util::log(&format!("folds: некорректный ключ сессии {session}"));
                    return;
                }
                let error = self
                    .folds
                    .lock()
                    .unwrap()
                    .set(&session, states, util::now_ms())
                    .err();
                if let Some(e) = error {
                    util::log(&format!("folds: {e}"));
                }
                // Список уходит обратно всем наблюдателям, включая отправителя:
                // так все устройства показывают одно и то же состояние.
                let states = self.folds.lock().unwrap().get(&session);
                let _ = self.out.send(AgentMsg::Folds { session, states });
            }
            ServerMsg::SessionList => {
                let _ = self.out.send(list_msg(&self.liststate));
            }
            ServerMsg::PinSession { session, on } => {
                // Ключ сессии попадает в файл состояния: принимаются только
                // известные инструменты и безопасные идентификаторы.
                if split_key(&session).is_err() {
                    util::log(&format!("pin: некорректный ключ сессии {session}"));
                    return;
                }
                if let Err(e) = self.liststate.lock().unwrap().pin(&session, on) {
                    util::log(&format!("pin: {e}"));
                }
                // Состояние уходит сразу: в памяти оно уже изменено, и
                // расходиться с тем, что нажали в панели, ему нельзя.
                let _ = self.out.send(list_msg(&self.liststate));
            }
            ServerMsg::CollapseProject { project, on } => {
                let bad = project.is_empty()
                    || project.chars().count() > MAX_PROJECT_KEY
                    || project.chars().any(char::is_control);
                if bad {
                    util::log(&format!("collapse: некорректный проект {project:?}"));
                    return;
                }
                if let Err(e) = self.liststate.lock().unwrap().collapse(&project, on) {
                    util::log(&format!("collapse: {e}"));
                }
                let _ = self.out.send(list_msg(&self.liststate));
            }
            ServerMsg::CollapseSession { session, on } => {
                // Ключ сессии попадает в файл состояния: принимаются только
                // известные инструменты и безопасные идентификаторы.
                if split_key(&session).is_err() {
                    util::log(&format!("collapse: некорректный ключ сессии {session}"));
                    return;
                }
                if let Err(e) = self
                    .liststate
                    .lock()
                    .unwrap()
                    .collapse_session(&session, on)
                {
                    util::log(&format!("collapse: {e}"));
                }
                let _ = self.out.send(list_msg(&self.liststate));
            }
            ServerMsg::Send { id, session, text } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = me.deliver(&session, &text).await;
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::Commands { session } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let commands = match me.session(&session) {
                        Ok((backend, id)) => backend.commands(id).await,
                        Err(_) => Vec::new(),
                    };
                    let _ = me.out.send(AgentMsg::Commands { session, commands });
                });
            }
            ServerMsg::Models { session } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let models = match me.session(&session) {
                        Ok((backend, id)) => backend.models(id).await,
                        Err(_) => Vec::new(),
                    };
                    let _ = me.out.send(AgentMsg::Models { session, models });
                });
            }
            ServerMsg::Search { id, query } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let (hits, error) = me.search_all(&query).await;
                    let _ = me.out.send(AgentMsg::Search { id, hits, error });
                });
            }
            ServerMsg::SetModel {
                id,
                session,
                provider,
                model,
            } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = match me.session(&session) {
                        Ok((backend, sid)) => backend.set_model(sid, &provider, &model).await,
                        Err(e) => Err(e),
                    };
                    // Модель только что использовали — она должна подняться в
                    // подсказке окна запуска. Инструмент виден в ключе сессии.
                    if result.is_ok() {
                        let tool = session.split(':').next().unwrap_or("");
                        let value = if provider.is_empty() {
                            model.clone()
                        } else {
                            format!("{provider}/{model}")
                        };
                        if let Err(e) = me.launch.lock().unwrap().note(tool, &value) {
                            util::log(&format!("launch: {e}"));
                        }
                    }
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::Interrupt { id, session } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = match me.session(&session) {
                        Ok((backend, sid)) => backend.interrupt(sid).await,
                        Err(e) => Err(e),
                    };
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::ToolModels { id, tool, cwd } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let models = match me.tool(&tool) {
                        Ok(backend) if backend.available() => backend.launch_models(&cwd).await,
                        _ => Vec::new(),
                    };
                    // Недавние берём из своего каталога: подсказка одна на все
                    // устройства, а не своя у каждого браузера.
                    let recents = me.launch.lock().unwrap().recents(&tool);
                    let _ = me.out.send(AgentMsg::ToolModels {
                        id,
                        models,
                        recents,
                    });
                });
            }
            ServerMsg::LaunchState { id } => {
                // Файл маленький и читается с диска: его могла обновить вторая
                // копия агента, поэтому помнить прочитанное в памяти нельзя.
                let store = self.launch.lock().unwrap();
                let _ = self.out.send(AgentMsg::LaunchState {
                    id,
                    tool: store.tool(),
                    claude: store.model("claude"),
                    opencode: store.model("opencode"),
                    codex: store.model("codex"),
                    dsh: store.model("dsh"),
                });
            }
            ServerMsg::Dirs { id, path } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    // Каталог читается с диска: на сетевом диске это может
                    // занять секунды, и ждать этого в общем потоке нельзя.
                    let asked = path.clone();
                    let result =
                        tokio::task::spawn_blocking(move || crate::dirs::list(&asked)).await;
                    let (entries, error) = match result {
                        Ok(Ok(entries)) => (entries, None),
                        Ok(Err(e)) => (Vec::new(), Some(e)),
                        Err(_) => (Vec::new(), Some("не удалось прочитать каталог".into())),
                    };
                    let _ = me.out.send(AgentMsg::Dirs {
                        id,
                        path,
                        entries,
                        error,
                    });
                });
            }
            ServerMsg::FilesStateSet { state } => {
                let saved = {
                    let mut store = self.files.lock().unwrap();
                    store.set(state)
                };
                match saved {
                    Ok(true) => {
                        let state = {
                            let store = self.files.lock().unwrap();
                            store.state()
                        };
                        let _ = self.out.send(AgentMsg::FilesState { state });
                    }
                    Ok(false) => {}
                    Err(e) => util::log(&format!("files: {e}")),
                }
            }
            ServerMsg::GitStateSet {
                session,
                open,
                width,
                height,
                queries,
            } => {
                let saved = {
                    let mut store = self.git.lock().unwrap();
                    store.set(&session, open, width, height, &queries)
                };
                match saved {
                    Ok(true) => {
                        let state = {
                            let store = self.git.lock().unwrap();
                            store.state()
                        };
                        let _ = self.out.send(AgentMsg::GitState { state });
                    }
                    Ok(false) => {}
                    Err(e) => util::log(&format!("git: {e}")),
                }
            }
            ServerMsg::TerminalStateSet {
                session,
                open,
                height,
                admin,
            } => {
                let saved = {
                    let mut store = self.terminal.lock().unwrap();
                    store.set(&session, open, height, admin)
                };
                match saved {
                    Ok(true) => {
                        let state = {
                            let store = self.terminal.lock().unwrap();
                            store.state()
                        };
                        let _ = self.out.send(AgentMsg::TerminalState { state });
                    }
                    Ok(false) => {}
                    Err(e) => util::log(&format!("terminal: {e}")),
                }
            }
            ServerMsg::TerminalRun {
                id,
                session,
                command,
                admin,
            } => {
                if !aipanel_proto::valid_terminal_command(&command) {
                    let _ = self.out.send(AgentMsg::TerminalOutput {
                        id,
                        data: String::new(),
                        done: true,
                        code: 1,
                        error: Some("пустая или слишком длинная команда".into()),
                    });
                    return;
                }
                // Каталог сессии знает только агент: панель его не присылает.
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let Some(cwd) = cwd else {
                    let _ = self.out.send(AgentMsg::TerminalOutput {
                        id,
                        data: String::new(),
                        done: true,
                        code: 1,
                        error: Some("каталог сессии неизвестен".into()),
                    });
                    return;
                };
                // Повышенная команда без UAC идёт через одну служебную задачу:
                // у неё один набор файлов, поэтому две такие команды сразу
                // запускать нельзя. Если агент уже повышен, ограничения нет.
                #[cfg(windows)]
                let task = admin && !platform::is_elevated();
                #[cfg(not(windows))]
                let task = false;
                if task && self.admin_busy.swap(true, Ordering::SeqCst) {
                    let _ = self.out.send(AgentMsg::TerminalOutput {
                        id,
                        data: String::new(),
                        done: true,
                        code: 1,
                        error: Some(
                            "Уже выполняется команда администратора: дождитесь её окончания."
                                .into(),
                        ),
                    });
                    return;
                }
                let (cancel, wait) = tokio::sync::oneshot::channel();
                #[cfg(windows)]
                let cancel = if task {
                    terminal::Cancel::StopFile(admin::stop_path())
                } else {
                    terminal::Cancel::Signal(cancel)
                };
                #[cfg(not(windows))]
                let cancel = terminal::Cancel::Signal(cancel);
                let wait = if task { None } else { Some(wait) };
                let job = terminal::Job {
                    cancel: Some(cancel),
                };
                self.terminals.lock().unwrap().insert(id.clone(), job);
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    terminal::run(id.clone(), cwd, command, admin, me.out.clone(), wait).await;
                    me.terminals.lock().unwrap().remove(&id);
                    if task {
                        me.admin_busy.store(false, Ordering::SeqCst);
                    }
                });
            }
            ServerMsg::TerminalStop { id } => {
                let cancel = {
                    let mut jobs = self.terminals.lock().unwrap();
                    jobs.get_mut(&id).and_then(|job| job.cancel.take())
                };
                match cancel {
                    // Отправитель мог уже уйти: команда только что кончилась.
                    Some(terminal::Cancel::Signal(cancel)) => {
                        let _ = cancel.send(());
                    }
                    // Повышенную команду снимает сама задача: агенту достаточно
                    // оставить файл, который она проверяет.
                    Some(terminal::Cancel::StopFile(path)) => {
                        if let Err(e) = std::fs::write(&path, b"") {
                            util::log(&format!("terminal: не удалось остановить команду: {e}"));
                        }
                    }
                    None => {}
                }
            }
            ServerMsg::Commits {
                id,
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
                // Каталог сессии знает только агент: панель его не присылает.
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                let filter = git::LogFilter {
                    query,
                    regex,
                    case_sensitive,
                    branch,
                    user,
                    since,
                    until,
                };
                tokio::task::spawn_blocking(move || {
                    let msg = match cwd.as_deref() {
                        Some(cwd) => match git::log(cwd, limit, skip, &filter) {
                            Ok(log) => AgentMsg::Commits {
                                id,
                                branch: log.branch,
                                commits: log.commits,
                                error: None,
                            },
                            Err(e) => AgentMsg::Commits {
                                id,
                                branch: String::new(),
                                commits: Vec::new(),
                                error: Some(e),
                            },
                        },
                        None => AgentMsg::Commits {
                            id,
                            branch: String::new(),
                            commits: Vec::new(),
                            error: Some("каталог сессии неизвестен".into()),
                        },
                    };
                    let _ = out.send(msg);
                });
            }
            ServerMsg::CherryPick { id, session, hash } => {
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || {
                    let error = match cwd.as_deref() {
                        Some(cwd) => git::cherry_pick(cwd, &hash).err(),
                        None => Some("каталог сессии неизвестен".into()),
                    };
                    let _ = out.send(AgentMsg::CherryPick { id, error });
                });
            }
            ServerMsg::GitSync {
                id,
                session,
                action,
                force,
            } => {
                // Каталог сессии знает только агент: панель его не присылает.
                // Операция идёт в отдельной задаче, потому что fetch и push
                // могут ждать сети, а цикл сообщений ждать не должен.
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                let rescan = Arc::clone(&self.rescan);
                tokio::task::spawn_blocking(move || {
                    let msg = match cwd.as_deref() {
                        Some(cwd) => {
                            let run = remote::sync(cwd, action, force);
                            let state = run.status.unwrap_or_default();
                            AgentMsg::GitSync {
                                id,
                                branch: state.branch,
                                ahead: state.ahead,
                                behind: state.behind,
                                upstream: state.upstream,
                                dirty: state.dirty,
                                detached: state.detached,
                                empty: state.empty,
                                state: state.state,
                                locked: state.locked,
                                checked_at: state.checked_at,
                                output: run.output,
                                error: run.error,
                            }
                        }
                        None => AgentMsg::GitSync {
                            id,
                            branch: String::new(),
                            ahead: 0,
                            behind: 0,
                            upstream: String::new(),
                            dirty: false,
                            detached: false,
                            empty: false,
                            state: String::new(),
                            locked: false,
                            checked_at: 0,
                            output: String::new(),
                            error: Some("каталог сессии неизвестен".into()),
                        },
                    };
                    let _ = out.send(msg);
                    // Список сессий должен получить новые цифры сразу, не
                    // дожидаясь обычного сканирования: по ним рисуется шапка.
                    rescan.notify_one();
                });
            }
            ServerMsg::Commit {
                id,
                session,
                hash,
                base,
            } => {
                // Каталог сессии знает только агент: панель его не присылает.
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || {
                    let msg = match cwd.as_deref() {
                        // Несколько выбранных коммитов: подробности — общий дифф
                        // диапазона, а подпись, автор и время — от последнего.
                        Some(cwd) => {
                            let shown = if base.is_empty() {
                                git::show(cwd, &hash)
                            } else {
                                git::show_range(cwd, &base, &hash)
                            };
                            match shown {
                                Ok(commit) => AgentMsg::Commit {
                                    id,
                                    commit: Some(Box::new(commit)),
                                    error: None,
                                },
                                Err(e) => AgentMsg::Commit {
                                    id,
                                    commit: None,
                                    error: Some(e),
                                },
                            }
                        }
                        None => AgentMsg::Commit {
                            id,
                            commit: None,
                            error: Some("каталог сессии неизвестен".into()),
                        },
                    };
                    let _ = out.send(msg);
                });
            }
            ServerMsg::CommitDiff {
                id,
                session,
                hash,
                base,
                path,
                orig,
            } => {
                // Каталог сессии знает только агент: панель его не присылает.
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || {
                    let msg = match cwd.as_deref() {
                        Some(cwd) => {
                            let shown = if base.is_empty() {
                                git::diff(cwd, &hash, &path, &orig)
                            } else {
                                git::diff_range(cwd, &base, &hash, &path, &orig)
                            };
                            match shown {
                                Ok(diff) => AgentMsg::CommitDiff {
                                    id,
                                    // Однострочный JSON патч показывает две строки
                                    // целиком; развёрнутый — что именно изменилось.
                                    text: util::pretty_json_patch(&diff.text).unwrap_or(diff.text),
                                    truncated: diff.truncated,
                                    error: None,
                                },
                                Err(e) => AgentMsg::CommitDiff {
                                    id,
                                    text: String::new(),
                                    truncated: false,
                                    error: Some(e),
                                },
                            }
                        }
                        None => AgentMsg::CommitDiff {
                            id,
                            text: String::new(),
                            truncated: false,
                            error: Some("каталог сессии неизвестен".into()),
                        },
                    };
                    let _ = out.send(msg);
                });
            }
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
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                let index = Arc::clone(&self.symbols);
                let place = symbols::Place {
                    line,
                    column,
                    member,
                };
                tokio::task::spawn_blocking(move || {
                    let found = match cwd.as_deref() {
                        Some(cwd) if commit.is_empty() => {
                            index.find_usages(cwd, &path, &name, place)
                        }
                        Some(cwd) => index.find_usages_at(cwd, &commit, &path, &name, place),
                        None => Err("каталог сессии неизвестен".to_string()),
                    };
                    let msg = match found {
                        Ok(usages) => AgentMsg::Usages {
                            id,
                            name,
                            usages: usages
                                .into_iter()
                                .map(|u| aipanel_proto::UsageInfo {
                                    path: u.path,
                                    line: u.line,
                                    column: u.column,
                                    name: u.name,
                                    text: u.text,
                                    definition: u.definition,
                                    changed: u.changed,
                                })
                                .collect(),
                            error: None,
                        },
                        Err(e) => AgentMsg::Usages {
                            id,
                            name,
                            usages: Vec::new(),
                            error: Some(e),
                        },
                    };
                    let _ = out.send(msg);
                    index.flush();
                });
            }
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
                // Разбор файлов — на диске и в дереве, поэтому в отдельной
                // задаче: цикл сообщений агента не должен ждать.
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                let index = Arc::clone(&self.symbols);
                let place = symbols::Place {
                    line,
                    column,
                    member,
                };
                tokio::task::spawn_blocking(move || {
                    let found = match cwd.as_deref() {
                        Some(cwd) if commit.is_empty() => {
                            index.find(cwd, &path, &name, place)
                        }
                        Some(cwd) => index.find_at(cwd, &commit, &path, &name, place),
                        None => Err("каталог сессии неизвестен".to_string()),
                    };
                    let msg = match found {
                        Ok(definitions) => AgentMsg::Definition {
                            id,
                            name,
                            definitions: definitions
                                .into_iter()
                                .map(|d| aipanel_proto::DefinitionInfo {
                                    path: d.path,
                                    line: d.line,
                                    column: d.column,
                                    name: d.name,
                                    kind: d.kind.to_owned(),
                                    changed: d.changed,
                                })
                                .collect(),
                            error: None,
                        },
                        Err(e) => AgentMsg::Definition {
                            id,
                            name,
                            definitions: Vec::new(),
                            error: Some(e),
                        },
                    };
                    let _ = out.send(msg);
                    // Кэш разбора — на диск, но уже после ответа панели.
                    index.flush();
                });
            }
            ServerMsg::CommitFile {
                id,
                session,
                hash,
                path,
            } => {
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || {
                    let msg = match cwd.as_deref() {
                        Some(cwd) => match git::file_at(cwd, &hash, &path) {
                            Ok(file) => AgentMsg::CommitFile {
                                id,
                                // Развёрнутая версия файла — та же, что в
                                // патче: переход из патча по строке попадает
                                // в неё же.
                                text: util::pretty_json(&file.text),
                                truncated: file.truncated,
                                error: None,
                            },
                            Err(e) => AgentMsg::CommitFile {
                                id,
                                text: String::new(),
                                truncated: false,
                                error: Some(e),
                            },
                        },
                        None => AgentMsg::CommitFile {
                            id,
                            text: String::new(),
                            truncated: false,
                            error: Some("каталог сессии неизвестен".into()),
                        },
                    };
                    let _ = out.send(msg);
                });
            }
            ServerMsg::Files {
                id,
                session,
                path,
                rev,
            } => {
                // Каталог известной сессии знает сканер: он же считает пути
                // картинок. Чтение диска — не в цикле сообщений.
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || {
                    let (mut entries, error) = match cwd.as_deref() {
                        Some(cwd) => {
                            let listed = if rev.is_empty() {
                                files::list(cwd, &path)
                            } else {
                                files::list_rev(cwd, &rev, &path)
                            };
                            match listed {
                                Ok(entries) => (entries, None),
                                Err(e) => (Vec::new(), Some(e)),
                            }
                        }
                        None => (Vec::new(), Some("каталог сессии неизвестен".into())),
                    };
                    let truncated = entries.len() > aipanel_proto::MAX_FILE_ENTRIES;
                    entries.truncate(aipanel_proto::MAX_FILE_ENTRIES);
                    let _ = out.send(AgentMsg::Files {
                        id,
                        path,
                        entries,
                        truncated,
                        error,
                    });
                });
            }
            ServerMsg::Branches { id, session } => {
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || {
                    let msg = match cwd.as_deref() {
                        Some(cwd) => {
                            let (remote, branches) = git::list_branches(cwd);
                            AgentMsg::Branches {
                                id,
                                remote,
                                branches,
                                error: None,
                            }
                        }
                        None => AgentMsg::Branches {
                            id,
                            remote: String::new(),
                            branches: Vec::new(),
                            error: Some("каталог сессии неизвестен".into()),
                        },
                    };
                    let _ = out.send(msg);
                });
            }
            ServerMsg::FileIcons { id, keys } => {
                let me = Arc::clone(self);
                tokio::task::spawn_blocking(move || {
                    let mut list = Vec::new();
                    {
                        let mut store = me.icons.lock().unwrap();
                        for key in keys.into_iter().take(aipanel_proto::MAX_FILE_ICONS) {
                            if let Some(data) = store.get(&key) {
                                list.push(FileIcon { key, data });
                            }
                        }
                    }
                    let _ = me.out.send(AgentMsg::FileIcons { id, icons: list });
                });
            }
            ServerMsg::ReadFile { id, session, path } => {
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || {
                    let msg = match cwd.as_deref() {
                        Some(cwd) => match files::read(cwd, &path) {
                            Ok(text) => AgentMsg::FileText {
                                id,
                                path,
                                // Тот же разворот, что у вывода инструментов:
                                // минифицированный JSON в панели не читается.
                                text: util::pretty_json(&text.text),
                                size: text.size,
                                truncated: text.truncated,
                                error: None,
                            },
                            Err(e) => AgentMsg::FileText {
                                id,
                                path,
                                text: String::new(),
                                size: 0,
                                truncated: false,
                                error: Some(e),
                            },
                        },
                        None => AgentMsg::FileText {
                            id,
                            path,
                            text: String::new(),
                            size: 0,
                            truncated: false,
                            error: Some("каталог сессии неизвестен".into()),
                        },
                    };
                    let _ = out.send(msg);
                });
            }
            ServerMsg::Start {
                id,
                tool,
                cwd,
                model,
                create,
            } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    // Каталог проверяем здесь: `create` приходит только после
                    // того, как человек разрешил создать отсутствующий каталог.
                    let result = match crate::util::session_dir_with(&cwd, create) {
                        Err(e) => Err(e),
                        Ok(_) => match me.tool(&tool) {
                            Ok(backend) if backend.available() => {
                                backend.start(&cwd, &model).await
                            }
                            Ok(_) => Err(format!(
                                "инструмент {tool} недоступен на этой машине"
                            )),
                            Err(e) => Err(e),
                        },
                    };
                    // Успешный запуск — это и есть «так запускали в прошлый раз»:
                    // окно на любом устройстве подставит те же инструмент и модель.
                    if result.is_ok() {
                        if let Err(e) = me.launch.lock().unwrap().remember(&tool, &model) {
                            util::log(&format!("launch: {e}"));
                        }
                    }
                    me.finish(id, result);
                });
            }
            ServerMsg::Handoff {
                id,
                session,
                tool,
                model,
            } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = me.handoff(&session, &tool, &model).await;
                    me.finish(id, result);
                });
            }
            ServerMsg::Spawn {
                id,
                session,
                text,
                until,
            } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = me.spawn_session(&session, &text, until.as_deref()).await;
                    me.finish(id, result);
                });
            }
            ServerMsg::CancelQueued { id, session, queue } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = me.cancel_queued(&session, &queue).await;
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::Delete { id, session, close } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = match me.session(&session) {
                        Ok((backend, sid)) => backend.delete(sid, close).await,
                        Err(e) => Err(e),
                    };
                    if result.is_ok() {
                        // Сессии больше нет: её избранное и черновик не к чему относить.
                        me.favorites.lock().unwrap().remove_session(&session);
                        me.drafts.lock().unwrap().remove_session(&session);
                        me.forks.lock().unwrap().remove_session(&session);
                        me.scroll.lock().unwrap().remove_session(&session);
                        me.folds.lock().unwrap().remove_session(&session);
                        // Ссылка на просмотр удалённой сессии тоже больше не нужна.
                        me.shares.lock().unwrap().remove_session(&session);
                        // И открытая панель Git к удалённой сессии не относится.
                        let _ = me.git.lock().unwrap().remove_session(&session);
                        // Панель терминала — тоже.
                        let _ = me.terminal.lock().unwrap().remove_session(&session);
                        // Ширина панели файлов у неё тоже больше не нужна.
                        let _ = me.files.lock().unwrap().remove_session(&session);
                        // Отложки в удалённую сессию отправлять больше некуда, а
                        // открыть их в панели уже негде — календарик живёт в сессии.
                        if me.schedules.lock().unwrap().remove_session(&session) {
                            util::log(&format!(
                                "отложки: удалены вместе с сессией {session}"
                            ));
                        }
                    }
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::Close { id, session } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = match me.session(&session) {
                        Ok((backend, sid)) => backend.close(sid).await,
                        Err(e) => Err(e),
                    };
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::Rename { id, session, title } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = match me.session(&session) {
                        Ok((backend, sid)) => backend.rename(sid, &title).await,
                        Err(e) => Err(e),
                    };
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::Move { id, session, cwd } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    // Каталог проверяем на машине агента: панель знает только
                    // каталоги из списка сессий, и он мог устареть.
                    let result = match crate::util::session_dir_with(&cwd, false) {
                        Err(e) => Err(e),
                        Ok(_) => match me.session(&session) {
                            Ok((backend, sid)) => backend.move_to(sid, &cwd).await,
                            Err(e) => Err(e),
                        },
                    };
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::PromptReply {
                id,
                session,
                prompt,
                kind,
                decision,
                answer,
                message,
                cancel,
            } => {
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let result = me
                        .reply_prompt(
                            &session, &prompt, &kind, &decision, &answer, &message, cancel,
                        )
                        .await;
                    me.finish(id, result.map(|()| None));
                });
            }
            ServerMsg::ReadImage {
                id,
                session,
                path,
                rev,
                exact,
            } => {
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || {
                    let msg = match image::read_at(cwd.as_deref(), &path, &rev, exact) {
                        Ok((mime, data)) => AgentMsg::Image {
                            id,
                            mime: mime.into(),
                            data: aipanel_proto::b64::encode(&data),
                            error: None,
                        },
                        Err(e) => {
                            util::log(&format!("read image failed: {e}"));
                            AgentMsg::Image {
                                id,
                                mime: String::new(),
                                data: String::new(),
                                error: Some(e),
                            }
                        }
                    };
                    let _ = out.send(msg);
                });
            }
            ServerMsg::AttachBegin {
                id,
                session,
                name,
                size,
            } => {
                // Каталог известен по последнему сканированию: по нему же
                // считаются пути картинок. Файл открывает задача-писатель, но
                // каталог и имя проверяются сразу: ошибку панель должна узнать
                // до передачи, а не после.
                let cwd = self.cwds.lock().unwrap().get(&session).cloned();
                let upload = match attach::Upload::begin(cwd.as_deref(), &name, size) {
                    Ok(upload) => upload,
                    Err(e) => {
                        util::log(&format!("attach: {e}"));
                        let _ = self.out.send(AgentMsg::Attached {
                            id,
                            path: String::new(),
                            error: Some(e),
                        });
                        return;
                    }
                };
                // Очередь маленькая: панель держит в пути пару частей и ждёт
                // ответ на каждую.
                let (tx, rx) = mpsc::channel(4);
                if let Some(old) = self.uploads.lock().unwrap().insert(id.clone(), tx.clone()) {
                    // Повтор с тем же id: старый писатель увидит закрытую
                    // очередь и уберёт свой `.part`.
                    drop(old);
                }
                let _ = self.out.send(AgentMsg::AttachReady { id: id.clone() });
                tokio::spawn(attach_writer(Arc::clone(self), id, upload, rx, tx));
            }
            ServerMsg::AttachChunk { id, seq, data } => {
                let Some(bytes) = aipanel_proto::b64::decode(&data) else {
                    self.attach_fail(&id, "повреждённая часть вложения");
                    return;
                };
                let tx = self.uploads.lock().unwrap().get(&id).cloned();
                let Some(tx) = tx else {
                    self.attach_fail(&id, "передача вложения потерялась");
                    return;
                };
                if tx.try_send(attach::Job::Chunk { seq, bytes }).is_err() {
                    self.attach_fail(&id, "агент не успевает за передачей");
                }
            }
            ServerMsg::AttachEnd { id } => {
                let tx = self.uploads.lock().unwrap().get(&id).cloned();
                if let Some(tx) = tx {
                    let _ = tx.try_send(attach::Job::End);
                }
            }
            ServerMsg::AttachCancel { id } => {
                // Закрытая очередь: писатель увидит её конец и удалит `.part`.
                self.uploads.lock().unwrap().remove(&id);
            }
            ServerMsg::Transcribe { id, audio } => {
                // Распознавание занимает секунды (а первый раз — ещё и скачивание
                // модели), поэтому уходит в отдельную задачу: лента и остальные
                // команды панели продолжают работать.
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let msg = match me.voice.transcribe(&audio).await {
                        Ok(text) => AgentMsg::Transcript {
                            id,
                            text,
                            error: None,
                        },
                        Err(e) => {
                            util::log(&format!("voice: {e}"));
                            AgentMsg::Transcript {
                                id,
                                text: String::new(),
                                error: Some(e),
                            }
                        }
                    };
                    let _ = me.out.send(msg);
                });
            }
            ServerMsg::ExportPdf {
                id,
                text,
                title,
                role,
                when,
            } => {
                // pdflatex — отдельный процесс на секунды, иногда десятки:
                // остальные команды панели и лента ждать его не должны.
                let out = self.out.clone();
                tokio::spawn(async move {
                    let msg = match pdf::export(&text, &title, &role, &when).await {
                        Ok(bytes) => AgentMsg::Pdf {
                            id,
                            data: aipanel_proto::b64::encode(&bytes),
                            error: None,
                        },
                        Err(e) => {
                            util::log(&format!("pdf: {e}"));
                            AgentMsg::Pdf {
                                id,
                                data: String::new(),
                                error: Some(e),
                            }
                        }
                    };
                    let _ = out.send(msg);
                });
            }
            ServerMsg::ShareSet {
                session,
                key,
                expires_at,
            } => {
                let now = shares::now_secs();
                if let Err(e) = self
                    .shares
                    .lock()
                    .unwrap()
                    .set(&session, &key, expires_at, now)
                {
                    util::log(&format!("shares: {e}"));
                }
            }
            ServerMsg::ShareRemove { session } => {
                self.shares.lock().unwrap().remove_session(&session);
            }
            ServerMsg::Screens { id } => {
                // Съёмка и сжатие занимают заметное время: держим их вне цикла
                // сообщений, иначе панель не получит ленту, пока идёт снимок.
                let out = self.out.clone();
                tokio::task::spawn_blocking(move || match screen::capture() {
                    Ok(shots) => {
                        for shot in shots {
                            let msg = AgentMsg::Screen {
                                id: id.clone(),
                                index: shot.index,
                                count: shot.count,
                                label: shot.label,
                                width: shot.width,
                                height: shot.height,
                                data: aipanel_proto::b64::encode(&shot.png),
                            };
                            let _ = out.send(msg);
                        }
                        let _ = out.send(AgentMsg::Screens { id, error: None });
                    }
                    Err(e) => {
                        util::log(&format!("screenshot failed: {e}"));
                        let _ = out.send(AgentMsg::Screens { id, error: Some(e) });
                    }
                });
            }
        }
    }

    /// Поиск по всем инструментам сразу. Запрос приводится к нижнему регистру
    /// один раз: инструменты ищут без учёта регистра.
    async fn search_all(&self, query: &str) -> (Vec<SearchHit>, Option<String>) {
        let query = query.to_lowercase();
        if query.trim().chars().count() < 2 {
            return (Vec::new(), None);
        }
        // Новый запрос отменяет прежний: пока человек печатает, старый ответ уже
        // никому не нужен.
        for backend in &self.backends {
            backend.cancel_search();
        }
        // Инструменты ищут параллельно: длинный хвост Claude Code не должен
        // задерживать ответ opencode и наоборот.
        let mut tasks = Vec::new();
        for backend in &self.backends {
            if backend.available() {
                tasks.push(backend.search(&query));
            }
        }
        let mut hits = Vec::new();
        let mut first_error = None;
        for result in futures_util::future::join_all(tasks).await {
            match result {
                Ok(mut found) => hits.append(&mut found),
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.ts));
        hits.truncate(MAX_SEARCH_HITS);
        // Ошибку показываем, только если она и есть весь ответ: иначе часть
        // результатов уже полезна.
        let error = first_error.filter(|_| hits.is_empty());
        (hits, error)
    }

    /// Инструмент сессии по её ключу `tool:id`.
    fn session<'a, 'k>(&'a self, key: &'k str) -> Result<(&'a dyn Backend, &'k str), String> {
        let (tool, id) = split_key(key)?;
        Ok((self.tool(tool)?, id))
    }

    /// Инструмент по имени: так панель обращается к нему и до появления сессии
    /// (модели для окна «Новая сессия», запуск).
    fn tool(&self, tool: &str) -> Result<&dyn Backend, String> {
        self.backends
            .iter()
            .map(AsRef::as_ref)
            .find(|backend| backend.tool() == tool)
            .ok_or_else(|| format!("неизвестный тип сессии: {tool}"))
    }

    /// Отвечает на запрос инструмента: разрешение, форма или её отмена.
    #[allow(clippy::too_many_arguments)]
    async fn reply_prompt(
        &self,
        session: &str,
        prompt: &str,
        kind: &str,
        decision: &str,
        answer: &serde_json::Value,
        message: &str,
        cancel: bool,
    ) -> Result<(), String> {
        if !safe_id(prompt) {
            return Err("некорректный идентификатор запроса".into());
        }
        if message.chars().count() > 4000 {
            return Err("слишком длинное сообщение к запросу".into());
        }
        let (backend, id) = self.session(session)?;
        backend
            .reply_prompt(id, prompt, kind, decision, answer, message, cancel)
            .await
    }

    /// Убирает сообщение из очереди opencode, пока оно не отправлено.
    async fn cancel_queued(&self, session: &str, queue: &str) -> Result<(), String> {
        if !safe_id(queue) {
            return Err("некорректный идентификатор очереди".into());
        }
        let (backend, id) = self.session(session)?;
        backend.cancel_queued(id, queue).await
    }

    /// Продолжает сессию в другом инструменте: собирает выжимку из её переписки
    /// и открывает новую сессию в том же каталоге. Модель выбирают в панели —
    /// она приходит в `model`; пусто — сохранённый выбор агента (`launch.json`).
    async fn handoff(&self, session: &str, tool: &str, model: &str) -> Result<Option<String>, String> {
        let (source, id) = self.session(session)?;
        if source.tool() == tool {
            return Err("сессия уже открыта в этом инструменте".into());
        }
        let (cwd, text) = source.handoff_source(id).await?;
        let target = self.tool(tool)?;
        if !target.available() {
            return Err(format!(
                "инструмент {tool} недоступен на этой машине (выключен или не установлен)"
            ));
        }
        // Явная модель из панели главнее сохранённой. Если её не выбрали, берём
        // ту же, что подставлена в окно «Новая сессия»: сохранённую (`launch.json`)
        // или свежую из недавних. Модель другого инструмента сюда не попадает.
        let model = if model.is_empty() {
            let store = self
                .launch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            store.model_for_new(tool)
        } else {
            model.to_owned()
        };
        // Сессии инструмента в этом каталоге до запуска: появившаяся среди них
        // новая — продолжение. Нужно только Claude Code: остальные возвращают
        // ключ новой сессии сразу.
        let baseline = self.handoff_baseline(tool, &cwd);
        let result = target
            .start_with_prompt(&cwd, Some(&text), model.as_str())
            .await;
        match &result {
            // Ключ известен: панель сразу покажет новую сессию под исходной,
            // а ссылка в её панели вернёт к исходной.
            Ok(Some(child)) => {
                if let Err(e) = self.forks.lock().unwrap().set(child, session) {
                    util::log(&format!("handoff: родство с исходной сессией не сохранено: {e}"));
                }
            }
            // Окно ещё не записало сессию в реестр: свяжем её при следующем
            // сканировании, когда она появится в списке.
            Ok(None) => {
                let mut pending = self.pending_handoffs.lock().unwrap();
                // Второй переход в тот же инструмент и каталог отменяет первый:
                // иначе обе записи могли бы взять одну и ту же новую сессию.
                pending.retain(|p| !(p.tool == tool && same_dir(&p.cwd, &cwd)));
                pending.push(PendingHandoff {
                    tool: tool.to_owned(),
                    cwd: cwd.clone(),
                    parent: session.to_owned(),
                    keys: baseline,
                    since: util::now_ms(),
                });
            }
            Err(_) => {}
        }
        // Удачный переход — это и есть «так запускали в прошлый раз»: окно
        // «Новая сессия» и следующие переходы подставят выбранную модель.
        if result.is_ok() && !model.is_empty() {
            let mut store = self
                .launch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Err(e) = store.remember(tool, &model) {
                crate::util::log(&format!("launch: {e}"));
            }
        }
        result
    }

    /// ИИ-название копии: одна короткая генерация, без новой сессии в списке.
    /// Первым пробуем инструмент самой копии (`preferred`), затем остальные:
    /// у opencode это stateless-запрос, у Codex — эфемерный поток. Не вышло —
    /// `None`, остаётся название из текста. Общий срок — 8 секунд, чтобы
    /// «Обсудить» не ждало дольше.
    async fn ai_title(&self, text: &str, preferred: &str) -> Option<String> {
        if text.chars().count() < 3 {
            return None;
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut order = vec![preferred.to_owned()];
        for tool in ["opencode", "codex"] {
            if !order.iter().any(|t| t == tool) {
                order.push(tool.to_owned());
            }
        }
        for name in order {
            let Some(backend) = self.tool(&name).ok().filter(|b| b.available()) else {
                continue;
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            if let Ok(Ok(raw)) = tokio::time::timeout(left, backend.title(text)).await {
                if let Some(title) = clean_ai_title(&raw) {
                    return Some(title);
                }
            }
        }
        None
    }

    /// Копия сессии с выделенным текстом: инструмент копирует переписку сам, а
    /// текст ложится черновиком копии — его увидят все устройства, как обычный
    /// неотправленный черновик.
    ///
    /// `until` — id элемента ленты, по который включительно нужна переписка:
    /// выделили текст в старом сообщении — копия кончается им, и спросить можно
    /// с того места, а не с конца сессии. Пусто — вся переписка.
    async fn spawn_session(
        self: &Arc<Self>,
        session: &str,
        text: &str,
        until: Option<&str>,
    ) -> Result<Option<String>, String> {
        if until.is_some_and(|id| !valid_item_id(id)) {
            return Err("некорректный идентификатор сообщения".into());
        }
        let (backend, id) = self.session(session)?;
        // Общая строка `finish` называет только текст ошибки: по логу не видно,
        // какая это была копия и по какому сообщению, — а «Обсудить» отвечает
        // ошибкой opencode, причину которой иначе не восстановить.
        let key = match backend.spawn(id, until).await {
            Ok(key) => key,
            Err(e) => {
                util::log(&format!(
                    "копия {session} по сообщению {} не создана: {e}",
                    until.unwrap_or("конец переписки")
                ));
                return Err(e);
            }
        };
        if let Some(key) = &key {
            // Время копирования: переписка копии больше не меняется, а всё, что
            // в ней появится позже, лента покажет под чертой, отдельно от
            // скопированной истории.
            let at = crate::util::now_ms();
            // Родство копии: панель вложит её в список под исходной сессией.
            if let Err(e) = self.forks.lock().unwrap().set_fork(key, session, at) {
                util::log(&format!("spawn: родство копии не сохранено: {e}"));
            }
            // Копию называем по выделенному тексту: в списке видно, о чём она,
            // а не «(копия)» или «(fork #1)».
            if let Some(title) = spawn_title(text) {
                if let Ok((_, sid)) = split_key(key) {
                    if let Err(e) = backend.rename(sid, &title).await {
                        util::log(&format!("spawn: копия не названа: {e}"));
                    }
                }
            }
            // ИИ-название — в фоне: «Обсудить» не должно ждать модель. Копия
            // уже названа выделенным текстом, а модель поправит название, когда
            // ответит; список обновится у панели сам.
            let ai_text = text.to_owned();
            let ai_tool = backend.tool().to_owned();
            let ai_key = key.clone();
            let me = Arc::clone(self);
            tokio::spawn(async move {
                let Some(title) = me.ai_title(&ai_text, &ai_tool).await else {
                    return;
                };
                let Ok((backend, sid)) = me.session(&ai_key) else {
                    return;
                };
                if let Err(e) = backend.rename(sid, &title).await {
                    util::log(&format!("spawn: ИИ-название не поставлено: {e}"));
                    return;
                }
                me.rescan.notify_one();
            });
            let text: String = text.chars().take(MAX_DRAFT_TEXT).collect();
            if let Err(e) = self
                .drafts
                .lock()
                .unwrap()
                .set(key, text.clone(), util::now_ms())
            {
                util::log(&format!("spawn: черновик копии не сохранён: {e}"));
            }
            let _ = self.out.send(AgentMsg::Draft {
                session: key.clone(),
                text,
            });
        }
        Ok(key)
    }

    fn finish(&self, id: String, result: Result<Option<String>, String>) {
        if let Err(e) = &result {
            util::log(&format!("command failed: {e}"));
        }
        let (ok, session, error) = match result {
            Ok(session) => (true, session, None),
            Err(e) => (false, None, Some(e)),
        };
        let _ = self.out.send(AgentMsg::Result {
            id,
            ok,
            error,
            session,
        });
        self.rescan.notify_one();
    }

    /// Отправляет текст в сессию — этим пользуются и сообщение из панели, и
    /// отложка. `Some` от инструмента — сообщение, принятое в очередь opencode:
    /// его показываем сразу, в ленту оно попадёт только после текущего ответа.
    async fn deliver(&self, session: &str, text: &str) -> Result<(), String> {
        let (backend, sid) = self.session(session)?;
        let queued = backend.send(sid, text, &self.out).await?;
        if let Some(item) = queued {
            let item_id = item.id.clone();
            let _ = self.out.send(AgentMsg::History {
                session: session.to_owned(),
                reset: false,
                items: vec![item],
                drop: Vec::new(),
                more: false,
                page: 0,
            });
            // Только после отправки клиенту: иначе наблюдение могло бы убрать
            // сообщение из ленты раньше, чем оно туда попало.
            if let Ok((backend, sid)) = self.session(session) {
                backend.note_optimistic(sid, &item_id);
            }
        }
        Ok(())
    }

    /// Кладёт отложку в файл. `kind` — `time` (в `at`) или `turn` (после конца
    /// текущего хода).
    fn add_schedule(&self, session: &str, text: String, kind: &str, at: i64) -> Result<(), String> {
        split_key(session)?;
        let after_turn = match kind {
            "time" => {
                if at <= util::now_ms() {
                    return Err("время отправки уже прошло".into());
                }
                false
            }
            "turn" => true,
            _ => return Err("неизвестный вид отложки".into()),
        };
        self.schedules
            .lock()
            .unwrap()
            .add(session, text, after_turn, at, util::now_ms())
            .map(|_| ())
    }

    /// Присылает панели полный список отложек сессии: он меняется после каждого
    /// добавления, удаления и отправки.
    fn broadcast_schedules(&self, session: &str) {
        if split_key(session).is_err() {
            return;
        }
        let items = self.schedules.lock().unwrap().list(session);
        let _ = self.out.send(AgentMsg::Schedules {
            session: session.to_owned(),
            items,
        });
    }

    /// Отправляет отложку сейчас, не дожидаясь времени: её выбирают в панели.
    async fn send_scheduled_now(&self, session: &str, id: &str) -> Result<(), String> {
        split_key(session)?;
        let now = util::now_ms();
        let claimed = self
            .schedules
            .lock()
            .unwrap()
            .force_claim(id, &self.schedule_token, now);
        let Some(item) = claimed else {
            return Err("сообщение уже отправляется или его нет".into());
        };
        if item.session != session {
            self.schedules.lock().unwrap().release(
                &item.id,
                &self.schedule_token,
                "сессия не совпала",
                util::now_ms(),
            );
            return Err("сообщение принадлежит другой сессии".into());
        }
        let result = self.deliver(&item.session, &item.text).await;
        match &result {
            Ok(()) => self
                .schedules
                .lock()
                .unwrap()
                .finish(&item.id, &self.schedule_token),
            Err(e) => self.schedules.lock().unwrap().release(
                &item.id,
                &self.schedule_token,
                e,
                util::now_ms(),
            ),
        }
        result
    }

    fn stop_watchers(&self) {
        for (_, task) in self.watchers.lock().unwrap().drain() {
            task.abort();
        }
        for (_, task) in self.sub_watchers.lock().unwrap().drain() {
            task.abort();
        }
    }

    /// Ошибка посреди передачи: панель должна узнать о ней сразу, а не ждать
    /// таймаута. Недописанный файл убирает писатель — очередь закрыта.
    fn attach_fail(&self, id: &str, error: &str) {
        self.uploads.lock().unwrap().remove(id);
        let _ = self.out.send(AgentMsg::Attached {
            id: id.to_owned(),
            path: String::new(),
            error: Some(error.to_owned()),
        });
    }
}

/// Пишет части вложения в файл и отвечает после каждой: по этому ответу панель
/// шлёт следующую. Очередь закрылась (отмена, обрыв) — недописанный файл
/// удаляется, готовое имя не появляется.
async fn attach_writer(
    agent: Arc<Agent>,
    id: String,
    mut upload: attach::Upload,
    mut rx: mpsc::Receiver<attach::Job>,
    tx: mpsc::Sender<attach::Job>,
) {
    // Панель ждёт ответ на каждую часть: минута молчания в очереди — передача
    // встала, и недописанный файл больше не нужен.
    let idle = Duration::from_secs(60);
    loop {
        let job = match tokio::time::timeout(idle, rx.recv()).await {
            Ok(Some(job)) => job,
            // Отмена или закрытая очередь: убираем за собой молча.
            Ok(None) => {
                upload.abort();
                break;
            }
            Err(_) => {
                let e = "передача вложения прервалась".to_owned();
                util::log(&format!("attach: {e}"));
                upload.abort();
                let _ = agent.out.send(AgentMsg::Attached {
                    id: id.clone(),
                    path: String::new(),
                    error: Some(e),
                });
                break;
            }
        };
        match job {
            attach::Job::Chunk { seq, bytes } => match upload.write(&bytes) {
                Ok(got) => {
                    let _ = agent.out.send(AgentMsg::AttachProgress {
                        id: id.clone(),
                        seq,
                        got,
                    });
                }
                Err(e) => {
                    util::log(&format!("attach: {e}"));
                    upload.abort();
                    let _ = agent.out.send(AgentMsg::Attached {
                        id: id.clone(),
                        path: String::new(),
                        error: Some(e),
                    });
                    break;
                }
            },
            attach::Job::End => {
                let msg = match upload.finish() {
                    Ok(path) => AgentMsg::Attached {
                        id: id.clone(),
                        path,
                        error: None,
                    },
                    Err(e) => {
                        util::log(&format!("attach: {e}"));
                        AgentMsg::Attached {
                            id: id.clone(),
                            path: String::new(),
                            error: Some(e),
                        }
                    }
                };
                let _ = agent.out.send(msg);
                break;
            }
        }
    }
    // Снимаем только свою очередь: повтор с тем же id мог завести новую.
    let mut uploads = agent.uploads.lock().unwrap();
    if uploads.get(&id).is_some_and(|t| t.same_channel(&tx)) {
        uploads.remove(&id);
    }
}

async fn scanner(agent: Arc<Agent>) {
    let mut last: Vec<SessionInfo> = Vec::new();
    loop {
        if agent.online.load(Ordering::Relaxed) {
            let mut list = Vec::new();
            for backend in &agent.backends {
                if backend.available() {
                    list.extend(backend.scan().await);
                }
            }
            // Состояние по каждой сессии нужно планировщику отложек: «после конца
            // хода» отправляется, когда сессия перестала быть занятой.
            let statuses: HashMap<String, String> = list
                .iter()
                .map(|s| (s.key.clone(), s.status.clone()))
                .collect();
            *agent.statuses.lock().unwrap() = statuses;
            // Переход в Claude Code: ключ новой сессии появлялся только в этом
            // сканировании. Связываем её с исходной до того, как родство
            // раздаётся списку, — тогда панель увидит связь сразу.
            let links = {
                let mut pending = agent.pending_handoffs.lock().unwrap();
                take_handoff_links(&mut pending, &list, util::now_ms())
            };
            for (child, parent) in links {
                if let Err(e) = agent.forks.lock().unwrap().set(&child, &parent) {
                    util::log(&format!(
                        "handoff: родство с исходной сессией не сохранено: {e}"
                    ));
                }
            }
            // Родство сессий: у Claude Code его знает только агент, у opencode —
            // ещё и API форка. Пустое поле заполняем сохранённым.
            let (parents, points) = {
                let store = agent.forks.lock().unwrap();
                (store.all(), store.points())
            };
            for s in &mut list {
                if s.parent.is_none() {
                    s.parent = parents.get(&s.key).cloned();
                }
                if s.fork_at.is_none() {
                    s.fork_at = points.get(&s.key).copied();
                }
            }
            // Расхождение с remote считается только для открытых сессий: это
            // одна-две ветки, а не весь список. Без открытой сессии шапке оно
            // всё равно не нужно.
            let watched: std::collections::HashSet<String> = {
                let keys = agent.watchers.lock().unwrap().keys().cloned().collect();
                keys
            };
            // Репозитории читаются с диска (`.git` каждого каталога сессии):
            // такая работа уходит в отдельный поток, чтобы медленный диск не
            // останавливал ни пинги серверу, ни файл состояния.
            list = tokio::task::spawn_blocking(move || {
                for s in &mut list {
                    s.repo = repo::info(&s.cwd);
                    // `git status` запускается только для открытой сессии:
                    // список остаётся тем же, что и был.
                    if watched.contains(&s.key) {
                        if let Some(info) = s.repo.as_mut() {
                            remote::apply(info, &s.cwd);
                        }
                    }
                }
                list
            })
            .await
            .unwrap_or_default();
            list.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
            agent.sessions.store(list.len(), Ordering::Relaxed);
            *agent.cwds.lock().unwrap() = list
                .iter()
                .map(|s| (s.key.clone(), s.cwd.clone()))
                .collect();
            if agent.force.swap(false, Ordering::Relaxed) || list != last {
                let _ = agent.out.send(AgentMsg::Sessions {
                    sessions: list.clone(),
                });
                last = list;
            }
            // Память панели на машине общая, и закрепы могла изменить вторая
            // копия агента. Заметить это нужно здесь: сервер и браузеры иначе
            // останутся со старым закрепом до следующего нажатия у нас.
            let stamp = util::Stamp::of(&liststate::path());
            let changed = {
                let mut seen = agent.list_stamp.lock().unwrap();
                let changed = *seen != stamp;
                *seen = stamp;
                changed
            };
            if changed {
                let _ = agent.out.send(list_msg(&agent.liststate));
            }
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(2)) => {}
            () = agent.rescan.notified() => {}
        }
    }
}

/// Как часто планировщик отложек проверяет, не пора ли отправлять.
const SCHEDULES_EVERY: Duration = Duration::from_secs(1);
/// Как часто обновлять состояния сессий, когда агент не подключён к серверу:
/// обычное сканирование идёт только при связи, а «после конца хода» зависит от
/// состояния и без неё.
const STATUSES_OFFLINE_EVERY: Duration = Duration::from_secs(2);

/// Отправляет отложенные сообщения. Работает без панели и без сервера: файл и
/// инструменты — на этой машине, поэтому сообщение уйдёт, даже если браузер
/// закрыт. Метка отправки не даёт двум копиям агента отправить его дважды.
async fn schedule_watcher(agent: Arc<Agent>) {
    let token = agent.schedule_token.clone();
    let mut last_scan: Option<Instant> = None;
    loop {
        tokio::select! {
            () = tokio::time::sleep(SCHEDULES_EVERY) => {}
            () = agent.schedules_now.notified() => {}
        }
        let items = agent.schedules.lock().unwrap().snapshot();
        if items.is_empty() {
            continue;
        }
        // Без связи состояние сессий никто не обновляет, а отложке «после конца
        // хода» оно нужно. Сканируем сами, но не чаще обычного опроса.
        if items.iter().any(|i| i.after_turn)
            && !agent.online.load(Ordering::Relaxed)
            && last_scan.is_none_or(|t: Instant| t.elapsed() >= STATUSES_OFFLINE_EVERY)
        {
            last_scan = Some(Instant::now());
            let mut statuses = HashMap::new();
            for backend in &agent.backends {
                if backend.available() {
                    for session in backend.scan().await {
                        statuses.insert(session.key, session.status);
                    }
                }
            }
            *agent.statuses.lock().unwrap() = statuses;
        }
        let now = util::now_ms();
        let statuses = agent.statuses.lock().unwrap().clone();
        for item in &items {
            if !schedule_due(item, &statuses, now) {
                continue;
            }
            let claimed = agent.schedules.lock().unwrap().claim(&item.id, &token, now);
            let Some(item) = claimed else {
                continue;
            };
            let result = agent.deliver(&item.session, &item.text).await;
            match &result {
                Ok(()) => {
                    agent.schedules.lock().unwrap().finish(&item.id, &token);
                    util::log(&format!("отложка: отправлена в {}", item.session));
                }
                Err(e) => {
                    util::log(&format!("отложка: {}: {e}", item.session));
                    agent
                        .schedules
                        .lock()
                        .unwrap()
                        .release(&item.id, &token, e, util::now_ms());
                }
            }
            agent.broadcast_schedules(&item.session);
        }
    }
}

/// Пора ли отправлять отложку: по времени — когда оно пришло, после хода —
/// когда сессия перестала быть занятой. Неизвестное состояние (сессии ещё нет
/// в списке) — не повод отправлять наугад.
fn schedule_due(item: &scheduled::Item, statuses: &HashMap<String, String>, now: i64) -> bool {
    if item.next_try > now {
        return false;
    }
    if item.after_turn {
        return statuses
            .get(&item.session)
            .is_some_and(|status| !turn_running(status));
    }
    item.at <= now
}

/// Ход ещё идёт: сообщение «после конца хода» ждёт. `waiting` — инструмент
/// задал вопрос или ждёт разрешения, `stalled` — принял сообщение, но не начал
/// ответ; и то и другое значит, что ход не закончен.
fn turn_running(status: &str) -> bool {
    matches!(status, "busy" | "waiting" | "stalled")
}

/// Обычный интервал опроса лимитов.
const LIMITS_EVERY: Duration = Duration::from_secs(180);
/// Предел отступа после неудачных опросов.
const LIMITS_BACKOFF_MAX: Duration = Duration::from_secs(30 * 60);
/// Сколько держать последний удачный ответ, если источник перестал отвечать.
const LIMITS_KEEP_MS: i64 = 3 * 60 * 60 * 1000;

/// Один источник лимитов (Claude или OpenCode Go): последний удачный ответ и
/// когда спрашивать снова.
struct LimitSource {
    last: Option<Limits>,
    next: Instant,
    backoff: Duration,
}

impl LimitSource {
    fn new() -> Self {
        Self {
            last: None,
            next: Instant::now(),
            backoff: LIMITS_EVERY,
        }
    }

    fn due(&self) -> bool {
        Instant::now() >= self.next
    }

    /// Учитывает результат опроса. Эндпоинт лимитов Anthropic часто отвечает
    /// 429, если спрашивать его подряд, поэтому после отказа интервал растёт
    /// вдвое (до получаса), а после успеха возвращается к обычному.
    fn record(&mut self, got: Option<Limits>) {
        match got {
            Some(l) => {
                self.last = Some(l);
                self.backoff = LIMITS_EVERY;
            }
            None => self.backoff = (self.backoff * 2).min(LIMITS_BACKOFF_MAX),
        }
        self.next = Instant::now() + self.backoff;
    }

    /// Что показать сейчас: последний удачный ответ, пока он не слишком стар.
    fn current(&self, now: i64) -> Option<Limits> {
        let l = self
            .last
            .as_ref()
            .filter(|l| now - l.updated_at < LIMITS_KEEP_MS)?;
        Some(refresh_expired(l.clone(), now))
    }
}

/// Окно, чей сброс уже прошёл, снова полное: старый процент для него неверен,
/// а свежего ответа может не быть (источник не отвечает).
fn refresh_expired(mut l: Limits, now: i64) -> Limits {
    for m in &mut l.meters {
        if m.resets_at != 0 && m.resets_at <= now {
            m.left = 100;
            m.resets_at = 0;
        }
    }
    l
}

/// Раз в несколько минут проверяет остаток лимитов подписок на этой машине
/// и отправляет серверу, если он изменился.
///
/// Неудачный опрос не стирает известные лимиты: в панели остаётся последний
/// удачный ответ с его временем (`updated_at`), и панель показывает, что он
/// не свежий. Раньше отказ одного источника (например, 429 от Anthropic)
/// убирал его строку из списка, и панель писала «нет данных».
async fn limits_watcher(agent: Arc<Agent>) {
    // Свой последний удачный ответ и свой отступ — у каждого инструмента.
    let mut sources: HashMap<&'static str, LimitSource> = HashMap::new();
    let mut last: Vec<Limits> = Vec::new();
    loop {
        if agent.online.load(Ordering::Relaxed) {
            for backend in &agent.backends {
                if !backend.available() {
                    continue;
                }
                let source = sources
                    .entry(backend.tool())
                    .or_insert_with(LimitSource::new);
                if source.due() {
                    source.record(backend.limits().await);
                }
            }
            let now = util::now_ms();
            let list: Vec<Limits> = agent
                .backends
                .iter()
                .filter(|backend| backend.available())
                .filter_map(|backend| {
                    sources
                        .get(backend.tool())
                        .and_then(|source| source.current(now))
                })
                .collect();
            // После подключения сервер ничего не знает о лимитах: отправляем
            // список, даже если он не изменился.
            if agent.force_limits.swap(false, Ordering::Relaxed) || list != last {
                let _ = agent.out.send(AgentMsg::Limits {
                    limits: list.clone(),
                });
                last = list;
            }
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
            () = agent.limits_now.notified() => {}
        }
    }
}
type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn connect(cfg: &Config) -> Result<Ws, String> {
    let mut req = cfg
        .server
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let auth = format!("Bearer {}", cfg.token)
        .parse()
        .map_err(|_| "token contains invalid characters".to_owned())?;
    req.headers_mut().insert("Authorization", auth);
    let (ws, _) = tokio::time::timeout(
        Duration::from_secs(20),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| "timeout".to_owned())?
    .map_err(|e| e.to_string())?;
    Ok(ws)
}

fn text_msg<T: serde::Serialize>(value: &T) -> Message {
    Message::Text(serde_json::to_string(value).unwrap_or_default().into())
}

async fn session(agent: &Arc<Agent>, ws: Ws, rx: &mut mpsc::UnboundedReceiver<AgentMsg>) {
    let (mut sink, mut stream) = ws.split();
    let hello = AgentMsg::Hello {
        name: agent.cfg.name.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        os: std::env::consts::OS.into(),
        // Панель показывает в выборе только те инструменты, что включены и
        // установлены на этой машине. Пустой список — ни одного, это не «старый
        // агент»: старое поле вовсе не присылало.
        tools: Some(
            agent
                .backends
                .iter()
                .filter(|backend| backend.available())
                .map(|backend| backend.tool().to_owned())
                .collect(),
        ),
        // Одинаков у всех переподключений этого процесса и разный у двух его
        // копий: сервер не даёт второй копии с тем же именем вытеснять первую.
        instance: Some(agent.schedule_token.clone()),
    };
    if sink.send(text_msg(&hello)).await.is_err() {
        return;
    }
    // Ссылки на просмотр лент: сервер их не хранит на диске и после
    // перезапуска узнаёт от агентов. Сам токен ссылки на диск не попадал.
    let links = AgentMsg::Shares {
        shares: agent.shares.lock().unwrap().list(shares::now_secs()),
    };
    if sink.send(text_msg(&links)).await.is_err() {
        return;
    }
    // Подписки на push-уведомления: сервер их не хранит и после перезапуска
    // узнаёт от агентов.
    let subs = AgentMsg::PushSubs {
        subs: agent.push.lock().unwrap().list(),
    };
    if sink.send(text_msg(&subs)).await.is_err() {
        return;
    }
    // Состояние списка сессий (закреплённые и свёрнутые проекты) тоже живёт
    // у агента: так его видят все браузеры и устройства.
    if sink
        .send(text_msg(&list_msg(&agent.liststate)))
        .await
        .is_err()
    {
        return;
    }
    // Открыта ли правая панель файлов и закреплена ли — тоже помнит агент,
    // чтобы панель стояла одинаково во всех браузерах и на всех устройствах.
    let state = agent.files.lock().unwrap().state();
    if sink
        .send(text_msg(&AgentMsg::FilesState { state }))
        .await
        .is_err()
    {
        return;
    }
    // Открыта ли нижняя панель Git — тоже помнит агент, по тому же правилу.
    let state = agent.git.lock().unwrap().state();
    if sink
        .send(text_msg(&AgentMsg::GitState { state }))
        .await
        .is_err()
    {
        return;
    }
    // Состояние панели терминала: открытость по сессиям, высота и флажок
    // администратора.
    let state = agent.terminal.lock().unwrap().state();
    if sink
        .send(text_msg(&AgentMsg::TerminalState { state }))
        .await
        .is_err()
    {
        return;
    }
    // Место прокрутки списка сессий тоже живёт у агента: после перезапуска
    // сервера он узнаёт его отсюда, а панель открывает список там же, где его
    // оставили.
    // Место прокрутки списка: сначала снимаем значение, и только потом шлём.
    // Держать блокировку через `await` нельзя: пока ответ не ушёл, на ней
    // встанут все задачи, которым нужен тот же мьютекс.
    let list_scroll = agent.scroll.lock().unwrap().list();
    if let Some((pos, ts)) = list_scroll {
        if sink
            .send(text_msg(&AgentMsg::ListScroll { pos, ts }))
            .await
            .is_err()
        {
            return;
        }
    }
    let language = agent.liststate.lock().unwrap().language();
    if language.1 > 0 {
        let (language, ts) = language;
        if sink
            .send(text_msg(&AgentMsg::Language { language, ts }))
            .await
            .is_err()
        {
            return;
        }
    }
    // Ширина списка сессий — тоже состояние агента: без неё после перезапуска
    // сервера список стоял бы по умолчанию, хотя человек его растянул.
    let list_width = agent.liststate.lock().unwrap().width();
    if list_width.1 > 0 {
        let (width, ts) = list_width;
        if sink
            .send(text_msg(&AgentMsg::ListWidth { width, ts }))
            .await
            .is_err()
        {
            return;
        }
    }
    agent.force.store(true, Ordering::Relaxed);
    agent.force_limits.store(true, Ordering::Relaxed);
    agent.online.store(true, Ordering::Relaxed);
    agent
        .connected_since
        .store(util::now_ms(), Ordering::Relaxed);
    agent.rescan.notify_one();
    agent.limits_now.notify_one();

    let mut tick = tokio::time::interval(Duration::from_secs(30));
    let mut last_rx = Instant::now();
    loop {
        tokio::select! {
            m = stream.next() => match m {
                Some(Ok(Message::Text(t))) => {
                    last_rx = Instant::now();
                    match serde_json::from_str::<ServerMsg>(t.as_str()) {
                        Ok(msg) => agent.handle(msg),
                        Err(e) => util::log(&format!("bad message from server: {e}")),
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => last_rx = Instant::now(),
            },
            m = rx.recv() => match m {
                Some(msg) => {
                    if sink.send(text_msg(&msg)).await.is_err() {
                        break;
                    }
                }
                None => break,
            },
            _ = tick.tick() => {
                if last_rx.elapsed() > Duration::from_secs(90) || sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }
    agent.online.store(false, Ordering::Relaxed);
    agent.connected_since.store(0, Ordering::Relaxed);
}

/// Раз в 2 секунды обновляет файл состояния для команд `status` и `stop`.
async fn status_writer(agent: Arc<Agent>) {
    loop {
        // Какие сессии открыты в панели: по этому списку хук разрешений решает,
        // ждать ответа из панели или показать вопрос в окне Claude Code.
        let watching = agent.watchers.lock().unwrap().keys().cloned().collect();
        status::write(&status::Status {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            name: agent.cfg.name.clone(),
            server: agent.cfg.server.clone(),
            started: agent.started,
            connected_since: agent.connected_since.load(Ordering::Relaxed),
            last_error: agent.last_error.lock().unwrap().clone(),
            sessions: agent.sessions.load(Ordering::Relaxed),
            watching,
            updated: util::now_ms(),
        });
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// Отметка жизни рантайма: её раз в секунду увеличивает `heartbeat`.
static HEARTBEAT: AtomicU64 = AtomicU64::new(0);
/// Аргументы запуска: по ним сторож поднимает замену зависшему агенту.
static ARGS: OnceLock<Vec<String>> = OnceLock::new();

/// Отмечается раз в секунду. Если все потоки рантайма встали (например, на
/// залипшем диске или на мьютексе, который держит залипшая задача), отметок не
/// будет — это замечает `watchdog`.
async fn heartbeat() {
    loop {
        HEARTBEAT.fetch_add(1, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Сторож — обычный поток ОС, а не задача рантайма: он продолжает работать и
/// тогда, когда стоят все потоки рантайма. Зависший агент панели всё равно
/// бесполезен, поэтому сторож снимает дамп (по нему видно, на чём именно стоят
/// потоки) и поднимает вместо себя новый экземпляр.
fn watchdog() {
    const CHECK: Duration = Duration::from_secs(5);
    /// Девять проверок по 5 секунд — 45 секунд без отметок.
    const STALLED: u32 = 9;
    let mut seen = HEARTBEAT.load(Ordering::Relaxed);
    let mut stalled = 0u32;
    let mut last_check = Instant::now();
    loop {
        std::thread::sleep(CHECK);
        // Сторож сам не работал — значит, спала машина, а не агент.
        if last_check.elapsed() > CHECK * 3 {
            seen = HEARTBEAT.load(Ordering::Relaxed);
            stalled = 0;
            last_check = Instant::now();
            continue;
        }
        last_check = Instant::now();
        let beats = HEARTBEAT.load(Ordering::Relaxed);
        if beats != seen {
            seen = beats;
            stalled = 0;
            continue;
        }
        stalled += 1;
        if stalled < STALLED {
            continue;
        }
        let path = util::aipanel_dir().join("hang.dmp");
        match platform::dump_self(&path) {
            Ok(()) => util::log(&format!(
                "сторож: агент не отвечал 45 с, дамп {}",
                path.display()
            )),
            Err(e) => util::log(&format!("сторож: агент не отвечал 45 с, дамп не снят: {e}")),
        }
        restart_self();
        std::process::exit(4);
    }
}

/// Запускает новый экземпляр агента с теми же аргументами и выходит. Файл
/// состояния от зависшего процесса выглядит свежим, поэтому его нужно убрать:
/// иначе новый экземпляр решит, что агент уже работает, и завершится.
fn restart_self() {
    let (Ok(exe), Some(args)) = (std::env::current_exe(), ARGS.get()) else {
        return;
    };
    let _ = std::fs::remove_file(util::aipanel_dir().join("agent.json"));
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    platform::detach(&mut cmd);
    if let Err(e) = cmd.spawn() {
        util::log(&format!("сторож: не удалось запустить замену: {e}"));
    }
}

async fn run(cfg: Config) {
    let (out, mut rx) = mpsc::unbounded_channel();
    let rescan = Arc::new(Notify::new());
    let limits_now = Arc::new(Notify::new());
    let schedules_now = Arc::new(Notify::new());
    let claude = Arc::new(Claude::new(cfg.claude.clone(), Arc::clone(&rescan)));
    // Разрешения Claude Code из панели приходят хуком. Ставим его при каждом
    // запуске: путь к exe и каталог данных могли измениться.
    if cfg.claude.enabled && cfg.claude.permission_hook {
        match claude.install_permission_hook() {
            Ok(true) => util::log("Claude Code: хук разрешений установлен"),
            Ok(false) => {}
            Err(e) => util::log(&format!("Claude Code: хук разрешений не установлен: {e}")),
        }
    }
    let agent = Arc::new(Agent {
        backends: vec![
            Box::new(claude) as Box<dyn Backend>,
            Box::new(Arc::new(OpenCode::new(cfg.opencode.clone()))) as Box<dyn Backend>,
            Box::new(Codex::new(cfg.codex.clone())) as Box<dyn Backend>,
            Box::new(Dsh::new(cfg.dsh.clone())) as Box<dyn Backend>,
        ],
        voice: voice::Voice::new(&cfg.voice),
        cfg,
        out,
        rescan,
        limits_now,
        force_limits: AtomicBool::new(false),
        online: AtomicBool::new(false),
        force: AtomicBool::new(false),
        watchers: Mutex::new(HashMap::new()),
        sub_watchers: Mutex::new(HashMap::new()),
        cwds: Mutex::new(HashMap::new()),
        symbols: Arc::new(symbols::Index::open(&util::aipanel_dir().join("symbols.json"))),
        uploads: Mutex::new(HashMap::new()),
        favorites: Mutex::new(favorites::Store::open()),
        drafts: Mutex::new(drafts::Store::open()),
        forks: Mutex::new(forks::Store::open()),
        pending_handoffs: Mutex::new(Vec::new()),
        launch: Mutex::new(launch::Store::open()),
        liststate: Mutex::new(liststate::Store::open()),
        list_stamp: Mutex::new(util::Stamp::of(&liststate::path())),
        files: Mutex::new(files::state::Store::open()),
        git: Mutex::new(git::state::Store::open()),
        terminal: Mutex::new(terminal::state::Store::open()),
        terminals: Mutex::new(HashMap::new()),
        admin_busy: AtomicBool::new(false),
        icons: Mutex::new(icons::Store::open()),
        push: Mutex::new(push::Store::open()),
        scroll: Mutex::new(scroll::Store::open()),
        folds: Mutex::new(folds::Store::open()),
        shares: Mutex::new(shares::Store::open()),
        schedules: Mutex::new(scheduled::Store::open()),
        schedules_now,
        statuses: Mutex::new(HashMap::new()),
        schedule_token: format!("{}-{}", std::process::id(), util::now_ms()),
        started: util::now_ms(),
        connected_since: AtomicI64::new(0),
        sessions: AtomicUsize::new(0),
        last_error: Mutex::new(String::new()),
    });
    tokio::spawn(scanner(Arc::clone(&agent)));
    tokio::spawn(schedule_watcher(Arc::clone(&agent)));
    tokio::spawn(limits_watcher(Arc::clone(&agent)));
    tokio::spawn(status_writer(Arc::clone(&agent)));
    tokio::spawn(heartbeat());

    let mut backoff = 1;
    // Одна и та же ошибка подключения пишется в лог один раз, иначе лог рос бы
    // строкой в 30 секунд, пока сервер недоступен.
    let mut last_failure: Option<String> = None;
    loop {
        match connect(&agent.cfg).await {
            Ok(ws) => {
                util::log(&format!("connected to {}", agent.cfg.server));
                last_failure = None;
                agent.last_error.lock().unwrap().clear();
                while rx.try_recv().is_ok() {} // сообщения прошлого подключения уже неактуальны
                let started = Instant::now();
                session(&agent, ws, &mut rx).await;
                util::log("disconnected");
                // Быстрый обрыв обычно значит, что соединение вытеснила вторая
                // копия агента: отступ растёт, и копии перестают тасовать
                // соединение каждую секунду. Долгая связь сбрасывает отступ.
                backoff = reconnect_wait(backoff, started.elapsed());
            }
            Err(e) => {
                if last_failure.as_deref() != Some(e.as_str()) {
                    util::log(&format!(
                        "connect to {} failed: {e} (повторы не пишутся)",
                        agent.cfg.server
                    ));
                }
                last_failure = Some(e.clone());
                *agent.last_error.lock().unwrap() = e;
            }
        }
        agent.stop_watchers();
        tokio::time::sleep(Duration::from_secs(backoff)).await;
        backoff = (backoff * 2).min(30);
    }
}

/// Сколько ждать перед следующим подключением. Короткая сессия не сбрасывает
/// отступ: иначе две копии агента с одним именем вытесняли бы друг друга
/// бесконечно, каждый раз подключаясь через секунду.
fn reconnect_wait(backoff: u64, lived: Duration) -> u64 {
    if lived >= Duration::from_secs(30) {
        1
    } else {
        backoff
    }
}

/// Значение флага вида `--config <путь>` / `--home <путь>`.
fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// `install-claude-hook` / `uninstall-claude-hook`: хук разрешений в настройках
/// Claude Code. Код выхода — как у консольных команд: 0 — сделано, 1 — ошибка.
fn claude_hook_cmd(cfg: &Config, install: bool) -> i32 {
    let home = cfg
        .claude
        .home
        .clone()
        .unwrap_or_else(|| util::home_dir().join(".claude"));
    let settings = home.join("settings.json");
    let result = if install {
        std::env::current_exe()
            .map_err(|e| format!("не удалось определить путь к программе: {e}"))
            .and_then(|exe| perm::install(&settings, &exe, &util::aipanel_dir()))
    } else {
        perm::uninstall(&settings)
    };
    match result {
        Ok(true) => {
            println!(
                "Хук разрешений {}: {}",
                if install {
                    "установлен"
                } else {
                    "убран"
                },
                settings.display()
            );
            0
        }
        Ok(false) => {
            println!(
                "Хук разрешений {}: {}",
                if install {
                    "уже установлен"
                } else {
                    "не установлен"
                },
                settings.display()
            );
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // Второй экземпляр агента (например, для удалённой панели) живёт в своём
    // каталоге состояния: так его лог, pid-файл и статус не пересекаются с
    // основным. Задаётся флагом `--home` или переменной AIPANEL_HOME.
    if let Some(home) = arg_value(&args, "--home") {
        util::set_aipanel_dir(PathBuf::from(home));
    }

    // Хук Claude Code `PermissionRequest` (см. perm.rs): решение печатается в
    // stdout, поэтому другие сообщения сюда писать нельзя. Проверяется до всего
    // остального: Claude Code ждёт этот процесс на каждом разрешении.
    if args.first().map(String::as_str) == Some("hook")
        && args.get(1).map(String::as_str) == Some("permission")
    {
        std::process::exit(perm::hook_main());
    }

    // Снимок экрана одинаков на всех режимах: координаты и размеры мониторов
    // нужны настоящие, а не уменьшенные масштабом Windows.
    screen::enable_dpi_awareness();

    // Агент запущен без окна: паника уходит в невидимый stderr и пропадает
    // вместе с задачей, которая упала. Пишем её в `agent.log`, иначе причину
    // «выключившегося» агента потом не найти.
    std::panic::set_hook(Box::new(|info| util::log(&format!("panic: {info}"))));

    // Внутренний режим: ввод в консоль другого процесса (см. platform.rs).
    if args.first().map(String::as_str) == Some("inject") {
        let Some(pid) = args.get(1).and_then(|p| p.parse::<u32>().ok()) else {
            eprintln!("usage: aipanel-agent inject <pid> [--esc | --keys]");
            std::process::exit(2);
        };
        let mode = if args.iter().any(|a| a == "--esc") {
            platform::InjectMode::Esc
        } else if args.iter().any(|a| a == "--keys") {
            platform::InjectMode::Keys
        } else {
            platform::InjectMode::Text
        };
        if let Err(e) = platform::inject_main(pid, mode) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }

    // Внутренний режим: обёртка окна терминала (см. platform::run_window).
    if args.first().map(String::as_str) == Some("run-window") {
        let Some(program) = args.get(1) else {
            eprintln!("usage: aipanel-agent run-window <program> [args...]");
            std::process::exit(2);
        };
        std::process::exit(platform::run_window(program, &args[2..]));
    }

    // Команда терминала от администратора без UAC: служебная задача запускает
    // этот же exe в режиме `admin-run <каталог>`, а `install-admin-task` её
    // ставит (одно подтверждение UAC при установке, см. admin.rs).
    #[cfg(windows)]
    match args.first().map(String::as_str) {
        Some("admin-run") => {
            let Some(dir) = args.get(1) else {
                eprintln!("usage: aipanel-agent admin-run <каталог>");
                std::process::exit(2);
            };
            std::process::exit(admin::helper_main(std::path::Path::new(dir)));
        }
        Some("install-admin-task") => std::process::exit(admin::cmd(&args, false)),
        Some("uninstall-admin-task") => std::process::exit(admin::cmd(&args, true)),
        _ => {}
    }
    #[cfg(not(windows))]
    if matches!(
        args.first().map(String::as_str),
        Some("admin-run" | "install-admin-task" | "uninstall-admin-task")
    ) {
        eprintln!("команды администратора через задачу планировщика есть только на Windows");
        std::process::exit(1);
    }

    // Консольные команды управления агентом (см. status.rs).
    match args.first().map(String::as_str) {
        Some("status") => {
            let config = arg_value(&args, "--config");
            let home = arg_value(&args, "--home");
            std::process::exit(status::cmd_status(
                !args.iter().any(|a| a == "--no-start"),
                config.as_deref(),
                home.as_deref(),
            ));
        }
        Some("stop") => std::process::exit(status::cmd_stop()),
        _ => {}
    }

    // Установка и удаление плагина AiPanel для TUI opencode (см. install.rs).
    let plugin_cmd = match args.first().map(String::as_str) {
        Some("install-opencode-plugin") => Some(install::install()),
        Some("uninstall-opencode-plugin") => Some(install::uninstall()),
        _ => None,
    };
    if let Some(result) = plugin_cmd {
        match result {
            Ok(msg) => println!("{msg}"),
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    claude::scrub_env();
    let explicit = args
        .iter()
        .position(|a| a == "--config")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    let cfg = match Config::load(explicit) {
        Ok(cfg) => cfg,
        Err(e) => {
            util::log(&format!("config error: {e}"));
            std::process::exit(2);
        }
    };

    // Хук разрешений Claude Code руками: агент ставит его и сам при запуске,
    // а эти команды нужны, когда ставят заранее или убирают совсем.
    match args.first().map(String::as_str) {
        Some("install-claude-hook") => std::process::exit(claude_hook_cmd(&cfg, true)),
        Some("uninstall-claude-hook") => std::process::exit(claude_hook_cmd(&cfg, false)),
        _ => {}
    }

    // Два агента на одной машине вытесняли бы друг друга на сервере.
    if let Some(other) = status::running() {
        eprintln!(
            "agent is already running (pid {}); use `aipanel-agent status` or `stop`",
            other.pid
        );
        // В лог не пишется: автозапуск вызывает status каждые несколько минут.
        std::process::exit(3);
    }
    platform::set_terminal_profile(&cfg.terminal_profile);
    platform::set_terminal_window(cfg.terminal_new_window());
    if cfg.server.starts_with("ws://")
        && !cfg.server.contains("://localhost")
        && !cfg.server.contains("://127.0.0.1")
    {
        util::log("warning: ws:// is unencrypted, the agent token is sent in clear text; use wss:// outside localhost");
    }

    // Сторож живёт отдельным потоком ОС: задача рантайма зависла бы вместе с ним.
    let _ = ARGS.set(args.clone());
    if let Err(e) = std::thread::Builder::new()
        .name("aipanel-watchdog".into())
        .spawn(watchdog)
    {
        util::log(&format!("сторож не запустился: {e}"));
    }

    // Потоков несколько: агент читает файлы сессий и каталоги репозиториев, а
    // такая работа на одном потоке останавливала и пинги серверу, и файл
    // состояния — сервер считал агента пропавшим через 90 секунд молчания.
    // Восемь — с запасом: наблюдение за каждой открытой лентой тоже читает
    // файлы, и несколько таких чтений не должны занимать все потоки.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(8)
        .thread_name("aipanel-agent")
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(run(cfg));
}

#[cfg(test)]
mod tests {
    use super::*;
    use aipanel_proto::Meter;

    fn limits(updated_at: i64, resets_at: i64) -> Limits {
        Limits {
            tool: "claude".into(),
            title: "Claude Code".into(),
            meters: vec![Meter {
                label: "5 ч".into(),
                left: 0,
                resets_at,
            }],
            updated_at,
        }
    }

    #[test]
    fn spawn_title_is_one_short_line() {
        assert_eq!(
            spawn_title("  Копия\n\nсессии   — название ").as_deref(),
            Some("Копия сессии — название")
        );
        assert_eq!(spawn_title("а"), None);
        assert_eq!(spawn_title("   \n\t "), None);
    }

    #[test]
    fn spawn_title_cuts_at_a_word_boundary() {
        let long = "слово ".repeat(40);
        let title = spawn_title(&long).unwrap();
        assert!(title.chars().count() <= 81, "{title}");
        assert!(title.ends_with('…'), "{title}");
        // Одно длинное слово режется по символам, а не раздувает название.
        let title = spawn_title(&"я".repeat(100)).unwrap();
        assert_eq!(title.chars().count(), 81);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn title_prompt_clips_the_fragment() {
        let prompt = title_prompt(&"слово ".repeat(500));
        assert!(prompt.contains("Фрагмент:"));
        assert!(prompt.contains('…'));
        assert!(prompt.chars().count() < 1500, "{}", prompt.chars().count());
    }

    #[test]
    fn clean_ai_title_strips_decorations() {
        assert_eq!(
            clean_ai_title("  «Говорящее имя копии».  ").as_deref(),
            Some("Говорящее имя копии")
        );
        assert_eq!(
            clean_ai_title("Название: Обсуждение кеша\nпояснение").as_deref(),
            Some("Обсуждение кеша")
        );
        assert_eq!(clean_ai_title("   "), None);
    }

    fn scheduled(after_turn: bool, at: i64) -> scheduled::Item {
        scheduled::Item {
            id: "s1".into(),
            session: "claude:a".into(),
            text: "текст".into(),
            after_turn,
            at,
            created: 0,
            error: String::new(),
            attempts: 0,
            next_try: 0,
            claim: String::new(),
            claim_at: 0,
        }
    }

    #[test]
    fn scheduled_turn_waits_for_the_turn_to_end() {
        let item = scheduled(true, 0);
        let mut statuses = HashMap::new();
        // Сессии ещё нет в списке: наугад не отправляем.
        assert!(!schedule_due(&item, &statuses, 10_000));
        for running in ["busy", "waiting", "stalled"] {
            statuses.insert("claude:a".into(), running.into());
            assert!(!schedule_due(&item, &statuses, 10_000), "{running}");
        }
        // Ход закончился: `shell` — ещё идёт фоновая команда, но человеку можно писать.
        for ended in ["idle", "shell", "stopped", "ready"] {
            statuses.insert("claude:a".into(), ended.into());
            assert!(schedule_due(&item, &statuses, 10_000), "{ended}");
        }
    }

    #[test]
    fn scheduled_time_waits_for_its_time_and_backoff() {
        let item = scheduled(false, 1_000);
        assert!(!schedule_due(&item, &HashMap::new(), 999));
        assert!(schedule_due(&item, &HashMap::new(), 1_000));
        let mut retry = scheduled(false, 1_000);
        retry.next_try = 5_000;
        assert!(!schedule_due(&retry, &HashMap::new(), 4_999));
        assert!(schedule_due(&retry, &HashMap::new(), 5_000));
    }

    #[test]
    fn failed_poll_keeps_last_limits_and_backs_off() {
        let mut s = LimitSource::new();
        s.record(Some(limits(1_000, 0)));
        s.record(None);
        assert_eq!(s.backoff, LIMITS_EVERY * 2);
        s.record(None);
        s.record(None);
        s.record(None);
        assert_eq!(s.backoff, LIMITS_BACKOFF_MAX);
        assert_eq!(s.current(2_000).map(|l| l.meters[0].left), Some(0));
        s.record(Some(limits(3_000, 0)));
        assert_eq!(s.backoff, LIMITS_EVERY);
    }

    #[test]
    fn stale_limits_are_dropped() {
        let mut s = LimitSource::new();
        s.record(Some(limits(0, 0)));
        assert!(s.current(LIMITS_KEEP_MS - 1).is_some());
        assert!(s.current(LIMITS_KEEP_MS).is_none());
    }

    #[test]
    fn passed_reset_shows_full_window() {
        let l = refresh_expired(limits(0, 5_000), 5_000);
        assert_eq!((l.meters[0].left, l.meters[0].resets_at), (100, 0));
        let l = refresh_expired(limits(0, 5_000), 4_999);
        assert_eq!((l.meters[0].left, l.meters[0].resets_at), (0, 5_000));
    }

    fn sess(key: &str, tool: &str, cwd: &str) -> SessionInfo {
        SessionInfo {
            key: key.into(),
            tool: tool.into(),
            title: key.into(),
            cwd: cwd.into(),
            status: "idle".into(),
            live: false,
            updated_at: 0,
            delivery: "api".into(),
            model: String::new(),
            turn: None,
            total: None,
            repo: None,
            parent: None,
            fork_at: None,
        }
    }

    fn pending(tool: &str, cwd: &str, parent: &str, keys: &[&str]) -> PendingHandoff {
        PendingHandoff {
            tool: tool.into(),
            cwd: cwd.into(),
            parent: parent.into(),
            keys: keys.iter().map(|k| (*k).to_owned()).collect(),
            since: 1_000,
        }
    }

    #[test]
    fn handoff_links_only_a_new_session_in_the_same_dir() {
        let mut list = vec![pending("claude", "D:\\p", "opencode:a", &["claude:old"])];
        let sessions = vec![
            sess("claude:old", "claude", "D:\\p"),
            sess("claude:new", "claude", "D:/p/"),
            sess("claude:elsewhere", "claude", "D:\\q"),
            sess("codex:new", "codex", "D:\\p"),
        ];
        assert_eq!(
            take_handoff_links(&mut list, &sessions, 2_000),
            vec![("claude:new".into(), "opencode:a".into())]
        );
        assert!(list.is_empty());
    }

    #[test]
    fn handoff_link_expires_if_the_session_never_appears() {
        let mut list = vec![pending("claude", "D:\\p", "codex:a", &["claude:old"])];
        let sessions = vec![sess("claude:old", "claude", "D:\\p")];
        assert!(take_handoff_links(&mut list, &sessions, 2_000).is_empty());
        assert_eq!(list.len(), 1);
        let late = 1_000 + HANDOFF_WAIT_MS + 1;
        assert!(take_handoff_links(&mut list, &sessions, late).is_empty());
        assert!(list.is_empty());
    }

    #[test]
    fn short_connection_keeps_growing_backoff_until_it_lasts() {
        // Короткие сессии (например, вытеснение второй копией агента) растят
        // паузу, а долгая связь снова возвращает её к секунде.
        assert_eq!(reconnect_wait(8, Duration::from_millis(300)), 8);
        assert_eq!(reconnect_wait(8, Duration::from_secs(30)), 1);
    }
}
