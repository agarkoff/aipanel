//! Сессии opencode через HTTP API его фонового сервиса.
//!
//! Адрес и пароль сервиса opencode хранит в `~/.local/state/opencode/service.json`.

mod convert;
mod subagents;
mod tasks;

use std::{
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use aipanel_proto::{
    AgentMsg, BgTask, Command, Item, Limits, ModelInfo, Prompt, SearchHit, SessionInfo, Subagent,
    TurnUsage, MAX_SEARCH_HITS, MAX_TITLE,
};
use serde_json::{json, Value};
use tokio::sync::mpsc::{self, UnboundedSender};

use crate::{
    backend::{Backend, Fut},
    config::OpenCodeCfg,
    handoff,
    util::{basename, meter, truncate},
};

use convert::{
    convert, form_prompt, last_context, models_from, older_page, page_query, permission_prompt,
    prompt_session_ids, prompts_hash, queued_from_prompt, queued_items, repair_surrogates,
    session_model, split_model, text_hash, total_from_session, turn_from_messages,
};

/// Сколько последних сообщений читается, чтобы собрать токены текущего хода.
/// Ход длиннее страницы считается неизвестным (о таком случае пишется строка в
/// лог, см. `note_turn_limit`): видно, насколько предел мешает на самом деле.
/// Больше 200 сервис opencode (2.2.7) за раз не отдаёт: на больший `limit` он
/// отвечает 400, и токены не считаются вовсе.
const TURN_PAGE: usize = 200;
/// Сколько последних сообщений подагента читается ради контекста его последнего
/// ответа: сам ответ лежит в начале страницы, глубже искать нечего.
const SUB_CONTEXT_PAGE: usize = 20;
/// Ограничения на запросы выбора из окна opencode: форма приходит из локального
/// сервиса, но её поля попадают в браузер, поэтому размеры ограничены.
const PROMPT_FIELDS: usize = 20;
const PROMPT_OPTIONS: usize = 50;
/// Сколько сообщений opencode отдаёт за один запрос: столько же догружается
/// кнопкой «Загрузить ранние сообщения».
const PAGE: usize = 100;
/// Сколько страниц переписки просматривает копия сессии, пока ищет границу
/// форка: у очень длинной сессии лучше ошибка, чем листание до конца.
const FORK_PAGES: usize = 50;
/// Сколько сессий opencode запрашивается, когда нужны дочерние (подагенты):
/// подпись и id подагента есть только в списке сессий.
const SUBAGENT_SESSIONS: usize = 100;
/// Сколько совпадений берётся из одной сессии: остальные вытесняются
/// совпадениями из других, иначе одна длинная переписка заняла бы весь список.
const SEARCH_PER_SESSION: usize = 8;
/// Сколько страниц сообщений просматривает поиск в одной сессии и сколько
/// времени тратит на все. Страницы идут по курсору; предел нужен, чтобы одна
/// огромная сессия не задерживала ответ.
const SEARCH_PAGES: usize = 40;
const SEARCH_TIME: Duration = Duration::from_secs(8);
/// Пока окно запускается, повторное сообщение в ту же сессию не открывает второе окно.
const LAUNCH_GUARD: Duration = Duration::from_secs(25);

/// Отменяет задачу чтения событий, когда наблюдение за сессией прекращается.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Файл в каталоге состояния opencode (`~/.local/state/opencode`).
fn state_file(name: &str) -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map_or_else(
            || crate::util::home_dir().join(".local").join("state"),
            PathBuf::from,
        )
        .join("opencode")
        .join(name)
}

fn endpoint(cfg: &OpenCodeCfg) -> Result<Endpoint, String> {
    if let (Some(url), Some(password)) = (&cfg.url, &cfg.password) {
        return Ok(Endpoint {
            url: url.trim_end_matches('/').to_owned(),
            password: password.clone(),
        });
    }
    let path = state_file("service.json");
    let text =
        std::fs::read_to_string(&path).map_err(|_| "сервис opencode не запущен".to_owned())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    match (v["url"].as_str(), v["password"].as_str()) {
        (Some(url), Some(password)) => Ok(Endpoint {
            url: cfg
                .url
                .as_deref()
                .unwrap_or(url)
                .trim_end_matches('/')
                .to_owned(),
            password: cfg.password.clone().unwrap_or_else(|| password.to_owned()),
        }),
        _ => Err("в service.json opencode нет url или password".into()),
    }
}

/// Команды из ответа `/api/command`: имя, под которым opencode ждёт `/имя`.
fn command_list(v: &Value) -> Vec<Command> {
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c["name"].as_str().filter(|n| !n.is_empty())?;
            Some(Command {
                name: name.to_owned(),
                description: short_text(&c["description"]),
                mention: false,
            })
        })
        .collect()
}

/// Навыки из ответа `/api/skill`. В панели навык называется по `id`: именно его
/// opencode загружает упоминанием `@id`, а `name` из заголовка — только подпись.
fn skill_list(v: &Value) -> Vec<Command> {
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let name = s["id"].as_str().filter(|n| !n.is_empty())?;
            Some(Command {
                name: name.to_owned(),
                description: short_text(&s["description"]),
                mention: true,
            })
        })
        .collect()
}

/// Навыки дополняют список команд. Одноимённую команду навык не перекрывает:
/// команда выполняется слэшем и знает свои аргументы.
fn append_skills(out: &mut Vec<Command>, v: &Value) {
    let known: HashSet<String> = out.iter().map(|c| c.name.clone()).collect();
    out.extend(
        skill_list(v)
            .into_iter()
            .filter(|c| !known.contains(&c.name)),
    );
}

/// Описание одной строкой и умеренной длины, чтобы список в панели не раздувался.
fn short_text(v: &Value) -> String {
    v.as_str().unwrap_or_default().chars().take(200).collect()
}

/// Состояние ленты: хэши доставленного и буферы потоковых частей.
#[derive(Default)]
struct Feed {
    sent: HashMap<String, u64>,
    reasoning: HashMap<(String, i64), String>,
    text: HashMap<(String, i64), String>,
}

impl Feed {
    fn item_hash(item: &Item) -> u64 {
        let mut h = DefaultHasher::new();
        // Место в ленте тоже часть элемента: если опрос узнал `after` позже,
        // панель должна получить обновление и переставить уже показанную часть.
        (&item.kind, &item.text, &item.tool, &item.sub, &item.after).hash(&mut h);
        h.finish()
    }

    /// true, если элемент новый или его текст изменился.
    fn changed(&mut self, item: &Item) -> bool {
        let hash = Self::item_hash(item);
        self.sent.insert(item.id.clone(), hash) != Some(hash)
    }

    /// Элемент из потока событий opencode: накапливает дельту и отдаёт
    /// обновлённую часть с тем же id, что будет у итогового элемента ленты.
    fn event(&mut self, ev: &Value) -> Option<Item> {
        let kind = ev["type"].as_str()?;
        let (prefix, item_kind, buffers) = if kind.starts_with("session.reasoning.") {
            ("reasoning", "thinking", &mut self.reasoning)
        } else if kind.starts_with("session.text.") {
            ("text", "text", &mut self.text)
        } else {
            return None;
        };
        let data = &ev["data"];
        let message = data["assistantMessageID"]
            .as_str()
            .filter(|m| !m.is_empty())?;
        let ordinal = data["ordinal"].as_i64().unwrap_or(0);
        let key = (message.to_owned(), ordinal);
        let text = if kind.ends_with(".ended") {
            data["text"].as_str().unwrap_or_default().to_owned()
        } else if kind.ends_with(".delta") {
            let buf = buffers.entry(key.clone()).or_default();
            buf.push_str(data["delta"].as_str().unwrap_or_default());
            buf.clone()
        } else {
            return None;
        };
        if kind.ends_with(".ended") {
            buffers.remove(&key);
        }
        if text.trim().is_empty() {
            return None;
        }
        let item = Item {
            id: format!("{message}:{prefix}:{ordinal}"),
            ts: ev["created"].as_i64().unwrap_or_else(crate::util::now_ms),
            role: "assistant".into(),
            kind: item_kind.into(),
            text,
            tool: None,
            sub: None,
            after: None,
        };
        // Кусок пришёл целиком, а ни одного куска мы не видели: поток
        // подключился посреди хода или оборвался. Место этой части знает
        // опрос — он пришлёт её вместе с `after`. Здесь она встала бы после
        // следующей за ней части: размышление — после ответа.
        if kind.ends_with(".ended") && !self.sent.contains_key(&item.id) {
            return None;
        }
        self.changed(&item).then_some(item)
    }
}

/// Место элементов в ленте: каждый стоит за предыдущим. По этому признаку
/// панель ставит часть, пришедшую позже следующей за ней (опрос принёс
/// размышление уже после ответа), на её место, а не в конец ленты.
fn link_after(items: &mut [Item]) {
    let mut prev: Option<String> = None;
    for item in items {
        item.after = prev.take();
        prev = Some(item.id.clone());
    }
}

/// Список фоновых задач уходит в панель, только когда меняется: как и лента,
/// он приходит целиком и заменяет показанный.
fn send_tasks(
    out: &UnboundedSender<AgentMsg>,
    key: &str,
    tasks: &tasks::Tracker,
    shown: &mut Option<Vec<BgTask>>,
) {
    let now = tasks.running();
    if shown.as_ref() != Some(&now) {
        let _ = out.send(AgentMsg::Tasks {
            session: key.to_owned(),
            tasks: now.clone(),
        });
        *shown = Some(now);
    }
}

/// То же для подагентов: полный список уходит, только когда он изменился.
fn send_subagents(
    out: &UnboundedSender<AgentMsg>,
    key: &str,
    now: Vec<Subagent>,
    shown: &mut Option<Vec<Subagent>>,
) {
    if shown.as_ref() != Some(&now) {
        let _ = out.send(AgentMsg::Subagents {
            session: key.to_owned(),
            subagents: now.clone(),
        });
        *shown = Some(now);
    }
}

/// Контекст последнего ответа подагента: выход уже посчитан счётчиками его
/// сессии, здесь только вход. Если счётчиков не было, `turn` создаётся с
/// нулевым выходом — вход всё равно полезен.
fn set_sub_input(sub: &mut Subagent, input: Option<u64>) {
    let Some(input) = input else { return };
    match &mut sub.turn {
        Some(turn) => turn.input = input,
        None => {
            sub.turn = Some(TurnUsage {
                started_at: sub.started_at,
                input,
                output: 0,
            });
        }
    }
}

/// Сессии, чьи запросы показывает наблюдение за `root`: сама сессия и все её
/// потомки-подагенты. Значение — подпись подагента для карточки запроса; у
/// основной сессии подписи нет.
fn prompt_owners(sessions: &Value, root: &str) -> HashMap<String, Option<String>> {
    let mut children: HashMap<&str, Vec<&Value>> = HashMap::new();
    for s in sessions["data"].as_array().into_iter().flatten() {
        let (Some(id), Some(parent)) = (s["id"].as_str(), s["parentID"].as_str()) else {
            continue;
        };
        if !id.is_empty() && !parent.is_empty() {
            children.entry(parent).or_default().push(s);
        }
    }
    let mut out = HashMap::new();
    out.insert(root.to_owned(), None);
    let mut queue = vec![root.to_owned()];
    while let Some(parent) = queue.pop() {
        for s in children.get(parent.as_str()).into_iter().flatten() {
            let Some(id) = s["id"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            if out.contains_key(id) {
                continue;
            }
            let title = s["title"].as_str().unwrap_or_default();
            let agent = s["agent"].as_str().unwrap_or_default();
            out.insert(id.to_owned(), Some(subagent_label(title, agent, id)));
            queue.push(id.to_owned());
        }
    }
    out
}

/// Подпись подагента в карточке запроса: тип, название задачи и id как запасной.
fn subagent_label(title: &str, agent: &str, id: &str) -> String {
    let title = title.trim();
    let agent = agent.trim();
    let name = if title.is_empty() {
        id.to_owned()
    } else {
        truncate(title, 80)
    };
    if agent.is_empty() {
        name
    } else {
        format!("{agent}: {name}")
    }
}

/// Запросы opencode для панели. При общем списке сессий (`owners`) чужие
/// сессии того же каталога отбрасываются, а запросы подагентов подписываются;
/// без него (запрос по одной сессии) берутся все записи как есть.
fn prompt_list(
    perms: &Value,
    forms: &Value,
    owners: Option<&HashMap<String, Option<String>>>,
) -> Vec<Prompt> {
    let mut out = Vec::new();
    let mut add = |mut prompt: Prompt, owner: Option<&str>| {
        if let Some(owners) = owners {
            let Some(label) = owner.and_then(|o| owners.get(o)) else {
                return;
            };
            if let Some(label) = label {
                prompt.title = format!("{} (подагент: {label})", prompt.title);
            }
        }
        out.push(prompt);
    };
    for p in perms["data"].as_array().into_iter().flatten() {
        if let Some(prompt) = permission_prompt(p) {
            add(prompt, p["sessionID"].as_str());
        }
    }
    for f in forms["data"].as_array().into_iter().flatten() {
        if let Some(prompt) = form_prompt(f) {
            add(prompt, f["sessionID"].as_str());
        }
    }
    out
}

/// Пересылает части рассуждений и текста этой сессии из потока событий opencode.
async fn watch_events(
    cfg: OpenCodeCfg,
    client: reqwest::Client,
    session: String,
    tx: mpsc::Sender<Value>,
) {
    loop {
        if let Ok(ep) = endpoint(&cfg) {
            let req = client
                .get(format!("{}/api/event", ep.url))
                .basic_auth("opencode", Some(ep.password))
                .header("Accept", "text/event-stream");
            if let Ok(mut resp) = req.send().await {
                if resp.status().is_success() {
                    let mut buf = Vec::new();
                    while let Some(line) = next_line(&mut resp, &mut buf).await {
                        let Some(data) = line.strip_prefix("data:") else {
                            continue;
                        };
                        let Ok(v) = serde_json::from_str::<Value>(data.trim()) else {
                            continue;
                        };
                        let kind = v["type"].as_str().unwrap_or_default();
                        // Концы фоновых команд: по ним задача уходит из списка.
                        // Запуск берётся из сообщений, поэтому `shell.created` тут
                        // не нужен — по нему не отличить фоновую команду от обычной.
                        let ended = kind == "shell.exited" || kind == "shell.deleted";
                        if !ended {
                            if !(kind.starts_with("session.reasoning.")
                                || kind.starts_with("session.text."))
                            {
                                continue;
                            }
                            if !(kind.ends_with(".delta") || kind.ends_with(".ended")) {
                                continue;
                            }
                            if v["data"]["sessionID"].as_str() != Some(session.as_str()) {
                                continue;
                            }
                        }
                        if tx.send(v).await.is_err() {
                            return;
                        }
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

/// Читает из потока одну строку SSE. `None` — поток закрылся.
async fn next_line(resp: &mut reqwest::Response, buf: &mut Vec<u8>) -> Option<String> {
    loop {
        if let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1]);
            return Some(line.trim_end_matches('\r').to_owned());
        }
        match resp.chunk().await {
            Ok(Some(chunk)) => buf.extend_from_slice(&chunk),
            _ => return None,
        }
    }
}

pub struct OpenCode {
    cfg: OpenCodeCfg,
    http: reqwest::Client,
    /// Клиент без общего таймаута: поток событий живёт часами.
    stream: reqwest::Client,
    launched: Mutex<HashMap<String, Instant>>,
    /// Сообщения, показанные сразу после отправки, но ещё не замеченные наблюдением.
    /// Когда наблюдение их увидит (или не найдёт в очереди), оно уберёт их из ленты.
    optimistic: Mutex<HashMap<String, HashSet<String>>>,
    /// Догрузка ранних сообщений: сессия -> курсор на страницу до показанной.
    pages: Mutex<HashMap<String, Page>>,
    /// Контекст последних ответов подагентов: id дочерней сессии ->
    /// (время её изменения, вход последнего ответа). Выход и границы приходят
    /// счётчиками сессии, а контекст читается из сообщений.
    sub_inputs: Mutex<HashMap<String, (i64, Option<u64>)>>,
    /// Когда последний раз писали в лог, что ход не поместился в страницу:
    /// сессия -> время. Иначе журнал забивался бы опросом каждые две секунды.
    turn_limit_logged: Mutex<HashMap<String, Instant>>,
    /// Накопленная стоимость страницы хода за текущее окно.
    turn_cost: Mutex<TurnCost>,
    /// Номер поиска: новый запрос отменяет прежний, чтобы старый не дочитывал
    /// страницы впустую.
    search_gen: AtomicU64,
    /// Программа opencode найдена на этой машине.
    installed: bool,
}

/// Место, с которого продолжается догрузка ранних сообщений сессии.
#[derive(Default)]
struct Page {
    /// Курсор opencode на более старые сообщения; `None` — старых больше нет.
    cursor: Option<String>,
    /// Догрузка уже идёт: вторую страницу по тому же курсору не просим.
    loading: bool,
}

/// Стоимость запросов страницы хода: размер и время ответа, число сообщений.
/// Копится между опросами и раз в 10 минут уходит в лог одной строкой — по ней
/// видно, стало ли тяжелее после увеличения страницы.
#[derive(Default)]
struct TurnCost {
    /// Начало окна; `None` — окно ещё не открыто.
    since: Option<Instant>,
    calls: u64,
    bytes: u64,
    max_bytes: usize,
    msgs: u64,
    max_msgs: usize,
    /// Сколько раз страница пришла заполненной целиком.
    full: u64,
    millis: u128,
    max_millis: u128,
    /// Сколько раз токены не посчитались: ход длиннее страницы.
    unknown: u64,
}

struct Endpoint {
    url: String,
    password: String,
}

impl OpenCode {
    pub fn new(cfg: OpenCodeCfg) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        let stream = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        let installed = crate::util::find_opencode_exe(&cfg.bin).is_some();
        Self {
            cfg,
            http,
            stream,
            installed,
            launched: Mutex::new(HashMap::new()),
            optimistic: Mutex::new(HashMap::new()),
            pages: Mutex::new(HashMap::new()),
            sub_inputs: Mutex::new(HashMap::new()),
            turn_limit_logged: Mutex::new(HashMap::new()),
            turn_cost: Mutex::new(TurnCost::default()),
            search_gen: AtomicU64::new(0),
        }
    }

    /// Сессии, открытые сейчас в окнах opencode, по отчётам плагина AiPanel
    /// (`~/.aipanel/opencode/<pid>.json`). Отчёты мёртвых процессов удаляются.
    fn windowed_sessions() -> HashSet<String> {
        let mut out = HashSet::new();
        let now = crate::util::now_ms();
        for dir in crate::util::window_reports_dirs() {
            collect_windowed(&dir, now, &mut out);
        }
        out
    }

    /// Отвечает ли сервис opencode (в `service.json` может лежать адрес мёртвого сервиса).
    async fn service_up(&self) -> bool {
        self.get("/api/session/active").await.is_ok()
    }

    /// Поднимает фоновый сервис opencode, если он не запущен: `opencode service start`
    /// без окна. Вызывается только по действию человека (новая сессия, сообщение),
    /// а не опросом: остановленный намеренно сервис сам не оживает. Явный `url` в
    /// `agent.toml` — чужой сервис, его не запускаем.
    async fn ensure_service(&self) -> Result<(), String> {
        // Одновременные запросы ждут один запуск, а не стартуют сервис по нескольку раз.
        static START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        if self.service_up().await {
            return Ok(());
        }
        if self.cfg.url.is_some() {
            return Err("сервис opencode по адресу из agent.toml не отвечает".into());
        }
        let _guard = START.lock().await;
        if self.service_up().await {
            return Ok(());
        }
        let bin = crate::util::resolve_exe(&self.cfg.bin);
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(["service", "start"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        crate::platform::no_window(&mut cmd);
        match tokio::time::timeout(Duration::from_secs(30), cmd.status()).await {
            Ok(Ok(s)) if s.success() => {}
            Ok(Ok(s)) => {
                return Err(format!(
                    "сервис opencode не запустился: {bin} service start вернул {s}"
                ))
            }
            Ok(Err(e)) => return Err(format!("сервис opencode не запустился: {bin}: {e}")),
            Err(_) => return Err("сервис opencode не запустился за 30 секунд".into()),
        }
        for _ in 0..20 {
            if self.service_up().await {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err("сервис opencode запущен, но не отвечает".into())
    }

    fn recently_launched(&self, id: &str) -> bool {
        let mut map = self
            .launched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.retain(|_, t| t.elapsed() < LAUNCH_GUARD);
        map.contains_key(id)
    }

    fn endpoint(&self) -> Result<Endpoint, String> {
        endpoint(&self.cfg)
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        self.call_with(method, path, &[], body).await
    }

    /// Запрос с параметрами строки запроса: списку команд нужен каталог сессии,
    /// а он приходит в виде `location[directory]`.
    async fn call_with(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value, String> {
        self.call_text(method, path, query, body)
            .await
            .map(|(v, _)| v)
    }

    /// То же, но с размером ответа в байтах: по нему видно, насколько тяжёл
    /// запрос страницы хода.
    async fn call_text(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<(Value, usize), String> {
        let ep = self.endpoint()?;
        let mut req = self
            .http
            .request(method, format!("{}{path}", ep.url))
            .basic_auth("opencode", Some(ep.password))
            .query(query);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req.send().await.map_err(|e| format!("opencode: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!("opencode: HTTP {status}: {}", truncate(&text, 300)));
        }
        let bytes = text.len();
        // Одиночная половина суррогата (`\ud835` из обрезанного эмодзи)
        // не даёт serde_json прочитать ответ целиком; чиним её и пробуем
        // снова, иначе одна битая пара прячет всю ленту сессии.
        // Прочие ошибки разбора, как и раньше, отдаём пустым ответом:
        // по нему `service_up` решает, живой ли сервис opencode.
        let value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => serde_json::from_str(&repair_surrogates(&text)).unwrap_or(Value::Null),
        };
        Ok((value, bytes))
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        self.call(reqwest::Method::GET, path, None).await
    }

    /// GET с размером тела ответа: мониторинг страницы хода.
    async fn get_sized(&self, path: &str) -> Result<(Value, usize), String> {
        self.call_text(reqwest::Method::GET, path, &[], None).await
    }

    /// Команды, доступные сессии (`/init`, `/review`, пользовательские из
    /// настроек opencode). Их отдаёт сам opencode — для каталога сессии,
    /// поэтому список у каждого проекта свой. Отдельно opencode отдаёт навыки
    /// (`/api/skill`): это не слэш-команды, а упоминания `@имя`, поэтому в
    /// панели они стоят в том же списке, но с флагом `mention`.
    pub async fn commands(&self, id: &str) -> Vec<Command> {
        let cwd = self.session_dir(id).await;
        // Каталог сессии уточняет список (команды и навыки проекта), но без него
        // opencode отдаёт хотя бы пользовательские.
        let query: &[(&str, &str)] = if cwd.is_empty() {
            &[]
        } else {
            &[("location[directory]", cwd.as_str())]
        };
        let mut out = match self
            .call_with(reqwest::Method::GET, "/api/command", query, None)
            .await
        {
            Ok(v) => command_list(&v),
            Err(_) => Vec::new(),
        };
        // Навыки дополняют список: одноимённая команда важнее, потому что
        // выполняется слэшем и знает свои аргументы.
        let Ok(v) = self
            .call_with(reqwest::Method::GET, "/api/skill", query, None)
            .await
        else {
            return out;
        };
        append_skills(&mut out, &v);
        out
    }

    /// Модели, которые можно выбрать в сессии: их отдаёт opencode для её каталога.
    pub async fn models(&self, id: &str) -> Vec<ModelInfo> {
        let cwd = self.session_dir(id).await;
        self.models_at(&cwd).await
    }

    /// Модели для каталога: нужны и сессии, и окну «Новая сессия», где сессии
    /// ещё нет. Список большой (все подключённые провайдеры), поэтому в панель
    /// уходят только провайдер, id и название.
    pub async fn models_at(&self, cwd: &str) -> Vec<ModelInfo> {
        let cwd = cwd.trim();
        let query: &[(&str, &str)] = if cwd.is_empty() {
            &[]
        } else {
            &[("location[directory]", cwd)]
        };
        let Ok(v) = self
            .call_with(reqwest::Method::GET, "/api/model", query, None)
            .await
        else {
            return Vec::new();
        };
        models_from(&v)
    }

    /// Переключает модель сессии и запоминает выбор там же, откуда его берёт
    /// `model = "auto"`: иначе следующее сообщение из панели вернуло бы прежнюю.
    pub async fn set_model(&self, id: &str, provider: &str, model: &str) -> Result<(), String> {
        if provider.is_empty() || model.is_empty() || provider.len() > 200 || model.len() > 200 {
            return Err("некорректная модель".into());
        }
        let body = json!({ "model": { "providerID": provider, "id": model } });
        self.call(
            reqwest::Method::POST,
            &format!("/api/session/{id}/model"),
            Some(body),
        )
        .await?;
        remember_model(provider, model);
        Ok(())
    }

    /// Каталог сессии: от него зависят и команды, и список моделей opencode.
    async fn session_dir(&self, id: &str) -> String {
        let info = self
            .get(&format!("/api/session/{id}"))
            .await
            .unwrap_or(Value::Null);
        info["data"]["location"]["directory"]
            .as_str()
            .or(info["location"]["directory"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    /// Разрешения и формы, которые сейчас ждут ответа у сессии `id` и её
    /// подагентов. Когда каталог известен, спрашиваем общий список opencode по
    /// каталогу и отбираем только свои сессии (`owners`): так запросы подагента
    /// видны без отдельного опроса каждой дочерней сессии. Без каталога —
    /// прежний запрос по одной сессии.
    async fn session_prompts(
        &self,
        id: &str,
        dir: &str,
        owners: &HashMap<String, Option<String>>,
    ) -> Option<Vec<Prompt>> {
        let (perms, forms) = if dir.is_empty() {
            let perms_path = format!("/api/session/{id}/permission");
            let forms_path = format!("/api/session/{id}/form");
            tokio::join!(self.get(&perms_path), self.get(&forms_path))
        } else {
            let query = [("location[directory]", dir)];
            tokio::join!(
                self.call_with(
                    reqwest::Method::GET,
                    "/api/permission/request",
                    &query,
                    None
                ),
                self.call_with(reqwest::Method::GET, "/api/form", &query, None)
            )
        };
        if perms.is_err() && forms.is_err() {
            return None;
        }
        let empty = Value::Null;
        let perms = perms.as_ref().unwrap_or(&empty);
        let forms = forms.as_ref().unwrap_or(&empty);
        let owners = (!dir.is_empty()).then_some(owners);
        Some(prompt_list(perms, forms, owners))
    }

    /// Сессия, которой принадлежит запрос `prompt`: у подагента это дочерняя
    /// сессия, а панель отвечает из основной. Ищем запрос среди ожидающих в
    /// каталоге сессии; не нашли — отвечаем по переданной сессии, как раньше.
    async fn prompt_owner(&self, id: &str, prompt: &str, kind: &str) -> String {
        let dir = self.session_dir(id).await;
        if dir.is_empty() {
            return id.to_owned();
        }
        let path = if kind == "permission" {
            "/api/permission/request"
        } else {
            "/api/form"
        };
        let query = [("location[directory]", dir.as_str())];
        let Ok(v) = self
            .call_with(reqwest::Method::GET, path, &query, None)
            .await
        else {
            return id.to_owned();
        };
        v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["id"].as_str() == Some(prompt))
            .and_then(|r| r["sessionID"].as_str())
            .filter(|s| !s.is_empty())
            .map_or_else(|| id.to_owned(), str::to_owned)
    }

    /// Токены текущего хода по последним сообщениям сессии. Заодно копится
    /// стоимость страницы: её размер, время ответа и число сообщений.
    async fn turn(&self, id: &str) -> Option<TurnUsage> {
        let started = Instant::now();
        let path = format!("/api/session/{id}/message?limit={TURN_PAGE}&order=desc");
        let Ok((v, bytes)) = self.get_sized(&path).await else {
            return None;
        };
        let msgs = v["data"].as_array()?;
        let read = turn_from_messages(msgs);
        if read.beyond_page {
            self.note_turn_limit(id);
        }
        self.note_turn_cost(bytes, msgs.len(), read.beyond_page, started.elapsed());
        read.usage
    }

    /// Копит стоимость страницы хода и раз в 10 минут пишет сводку в лог:
    /// средний и максимальный размер ответа, число сообщений, время, сколько раз
    /// страница была полной и сколько раз токены не посчитались.
    fn note_turn_cost(&self, bytes: usize, msgs: usize, beyond: bool, took: Duration) {
        const WINDOW: Duration = Duration::from_secs(10 * 60);
        let mut c = self
            .turn_cost
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let since = *c.since.get_or_insert_with(Instant::now);
        c.calls += 1;
        c.bytes += bytes as u64;
        c.max_bytes = c.max_bytes.max(bytes);
        c.msgs += msgs as u64;
        c.max_msgs = c.max_msgs.max(msgs);
        c.full += u64::from(msgs >= TURN_PAGE);
        c.millis += took.as_millis();
        c.max_millis = c.max_millis.max(took.as_millis());
        c.unknown += u64::from(beyond);
        if since.elapsed() < WINDOW {
            return;
        }
        let calls = c.calls.max(1);
        crate::util::log(&format!(
            "opencode: страница хода {TURN_PAGE} — за {} мин {calls} опросов: {} КБ в среднем, {} КБ максимум; \
             сообщений {} в среднем, {} максимум, полная страница {} раз; {} мс в среднем, {} мс максимум; \
             токены не посчитаны {} раз",
            WINDOW.as_secs() / 60,
            c.bytes / 1024 / calls,
            c.max_bytes / 1024,
            c.msgs / calls,
            c.max_msgs,
            c.full,
            c.millis / u128::from(calls),
            c.max_millis,
            c.unknown
        ));
        *c = TurnCost::default();
    }

    /// Ход длиннее страницы: токены не показаны. Пишем в лог не чаще раза в час
    /// на сессию: по этим строкам видно, насколько предел `TURN_PAGE` мешает в жизни.
    fn note_turn_limit(&self, id: &str) {
        const EVERY: Duration = Duration::from_secs(60 * 60);
        let mut map = self
            .turn_limit_logged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.get(id).is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        map.retain(|_, t| t.elapsed() < EVERY);
        map.insert(id.to_owned(), Instant::now());
        crate::util::log(&format!(
            "opencode: ход сессии {id} длиннее {TURN_PAGE} сообщений — токены не показаны"
        ));
    }

    /// Контекст последнего ответа подагента: выход и границы приходят
    /// счётчиками сессии прямо в списке, а контекст есть только в её последнем
    /// ответе — он лежит в начале первой страницы. Перечитывается, только
    /// когда `time.updated` сессии сдвинулся.
    async fn with_sub_inputs(&self, subs: &mut [Subagent], stamps: &HashMap<String, i64>) {
        let mut missing = Vec::new();
        for (i, sub) in subs.iter_mut().enumerate() {
            let stamp = stamps.get(&sub.id).copied().unwrap_or(0);
            let cached = {
                let cache = self
                    .sub_inputs
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                cache
                    .get(&sub.id)
                    .filter(|(at, _)| *at == stamp)
                    .map(|(_, input)| *input)
            };
            match cached {
                Some(input) => set_sub_input(sub, input),
                None => missing.push((i, sub.id.clone())),
            }
        }
        let loaded =
            futures_util::future::join_all(missing.into_iter().map(|(i, id)| async move {
                let path = format!("/api/session/{id}/message?limit={SUB_CONTEXT_PAGE}&order=desc");
                let input = self
                    .get(&path)
                    .await
                    .ok()
                    .and_then(|v| last_context(v["data"].as_array()?));
                (i, id, input)
            }))
            .await;
        for (i, id, input) in loaded {
            set_sub_input(&mut subs[i], input);
            let stamp = stamps.get(&id).copied().unwrap_or(0);
            self.sub_inputs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(id, (stamp, input));
        }
        // Кеш живёт, пока подагент есть в списке сессии.
        self.sub_inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|id, _| subs.iter().any(|s| &s.id == id));
    }

    pub async fn scan(&self) -> Vec<SessionInfo> {
        let Ok(list) = self
            .get(&format!("/api/session?limit={}", self.cfg.max_sessions))
            .await
        else {
            return Vec::new();
        };
        // Пустой список активных — не то же самое, что неполученный: без него
        // нельзя отличить принятую сессию от работающей, и ни одна не объявляется
        // зависшей (см. `session_status`).
        let active: Option<HashSet<String>> = self
            .get("/api/session/active")
            .await
            .ok()
            .and_then(|v| v["data"].as_object().map(|o| o.keys().cloned().collect()));
        let active_ids = active.clone().unwrap_or_default();
        let waiting = self.waiting_sessions(&list, &active_ids).await;
        let waiting = waiting_with_parents(&list, &waiting);
        // Без окон отчёты плагина не нужны: открытость сессии ни на что не влияет.
        let windowed = if self.cfg.windows {
            Self::windowed_sessions()
        } else {
            HashSet::new()
        };
        let mut out = Vec::new();
        for s in list["data"].as_array().into_iter().flatten() {
            let Some(id) = s["id"].as_str() else { continue };
            // Дочерняя сессия — подагент: у неё своя лента в панели, а в списке
            // сессий ей делать нечего.
            if s["parentID"].as_str().is_some_and(|p| !p.is_empty()) {
                continue;
            }
            let cwd = s["location"]["directory"].as_str().unwrap_or_default();
            let title = s["title"]
                .as_str()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| basename(cwd));
            let status = session_status(
                waiting.contains(id),
                active
                    .as_ref()
                    .map(|a| a.contains(id) || self.recently_launched(id)),
                windowed.contains(id),
                self.cfg.windows,
                &s["time"],
            );
            let turn = if matches!(status, "busy" | "stalled") {
                self.turn(id).await
            } else {
                None
            };
            out.push(SessionInfo {
                key: format!("opencode:{id}"),
                tool: "opencode".into(),
                title: title.to_owned(),
                cwd: cwd.to_owned(),
                status: status.into(),
                // Без окон закрывать нечего: кнопка закрытия консоли не нужна.
                live: self.cfg.windows && status != "ready",
                updated_at: s["time"]["updated"].as_i64().unwrap_or(0),
                delivery: if status == "ready" && cfg!(windows) && self.cfg.windows {
                    "window"
                } else {
                    "api"
                }
                .into(),
                model: session_model(&s["model"]),
                turn,
                total: total_from_session(s),
                repo: None,
                parent: s["fork"]["sessionID"]
                    .as_str()
                    .filter(|p| !p.is_empty())
                    .map(|p| format!("opencode:{p}")),
                fork_at: None,
            });
        }
        out
    }

    /// Поиск по тексту переписки всех сессий opencode. Страницы сообщений идут
    /// по курсору от новых к старым; предел времени и числа страниц не даёт
    /// одной длинной сессии задержать ответ.
    pub async fn search_sessions(&self, query_lower: &str) -> Result<Vec<SearchHit>, String> {
        if query_lower.trim().is_empty() {
            return Ok(Vec::new());
        }
        let gen = self.search_gen.load(Ordering::Relaxed);
        let list = self
            .get(&format!("/api/session?limit={}", self.cfg.max_sessions))
            .await?;
        let mut sessions: Vec<(String, i64)> = list["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["parentID"].as_str().is_none_or(str::is_empty))
            .filter_map(|s| {
                let id = s["id"].as_str()?.to_owned();
                Some((id, s["time"]["updated"].as_i64().unwrap_or(0)))
            })
            .collect();
        sessions.sort_by_key(|(_, ts)| std::cmp::Reverse(*ts));
        let deadline = Instant::now() + SEARCH_TIME;
        let mut hits = Vec::new();
        let mut first_error: Option<String> = None;
        for (id, _) in sessions {
            if self.search_gen.load(Ordering::Relaxed) != gen
                || hits.len() >= MAX_SEARCH_HITS
                || Instant::now() >= deadline
            {
                break;
            }
            let key = format!("opencode:{id}");
            let mut cursor: Option<String> = None;
            let mut own = 0usize;
            for _ in 0..SEARCH_PAGES {
                if self.search_gen.load(Ordering::Relaxed) != gen
                    || hits.len() >= MAX_SEARCH_HITS
                    || own >= SEARCH_PER_SESSION
                    || Instant::now() >= deadline
                {
                    break;
                }
                let limit = PAGE.to_string();
                let path = format!("/api/session/{id}/message");
                let query = page_query(&limit, "desc", cursor.as_deref());
                let result = self
                    .call_with(reqwest::Method::GET, &path, &query, None)
                    .await;
                let v = match result {
                    Ok(v) => v,
                    Err(e) => {
                        first_error.get_or_insert(e);
                        break;
                    }
                };
                let data = v["data"].as_array().map_or(&[][..], Vec::as_slice);
                for m in data.iter().rev() {
                    let mut items = Vec::new();
                    convert(m, &mut items);
                    for item in &items {
                        if let Some(hit) = crate::search::hit(&key, item, query_lower) {
                            hits.push(hit);
                            own += 1;
                            if own >= SEARCH_PER_SESSION || hits.len() >= MAX_SEARCH_HITS {
                                break;
                            }
                        }
                    }
                    if own >= SEARCH_PER_SESSION || hits.len() >= MAX_SEARCH_HITS {
                        break;
                    }
                }
                // Неполная страница — конец переписки. Курсора может не быть
                // вовсе: тогда старые версии opencode догрузку не предлагают.
                let full = data.len() >= PAGE;
                cursor = v["cursor"]["next"]
                    .as_str()
                    .filter(|c| !c.is_empty())
                    .filter(|_| full)
                    .map(str::to_owned);
                if cursor.is_none() {
                    break;
                }
            }
        }
        if hits.is_empty() {
            if let Some(e) = first_error {
                return Err(e);
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.ts));
        hits.truncate(MAX_SEARCH_HITS);
        Ok(hits)
    }

    /// Сессии, которые ждут ответа пользователя: разрешение на действие или
    /// форму с вариантами ответа. Оба списка opencode отдаёт по каталогу, а без
    /// него берёт каталог своего процесса; поэтому спрашиваем каталог каждой
    /// сессии, которая выглядела бы занятой. Иначе ожидание выбора показывалось
    /// бы жёлтым «работает» вместо «ждёт ответа». Каталогов столько же, сколько
    /// проектов у таких сессий, обычно один-два.
    async fn waiting_sessions(&self, list: &Value, active: &HashSet<String>) -> HashSet<String> {
        let mut dirs: Vec<&str> = Vec::new();
        for s in list["data"].as_array().into_iter().flatten() {
            let Some(id) = s["id"].as_str() else { continue };
            // Выполняется или принята, но ход ещё не начат — как в `session_status`.
            let accepted =
                s["time"]["busy"].as_i64().unwrap_or(0) > s["time"]["idle"].as_i64().unwrap_or(0);
            if !active.contains(id) && !accepted {
                continue;
            }
            let dir = s["location"]["directory"].as_str().unwrap_or_default();
            if !dir.is_empty() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        let mut out = HashSet::new();
        for dir in dirs {
            let query = [("location[directory]", dir)];
            let (perms, forms) = tokio::join!(
                self.call_with(
                    reqwest::Method::GET,
                    "/api/permission/request",
                    &query,
                    None
                ),
                self.call_with(reqwest::Method::GET, "/api/form", &query, None),
            );
            for v in [perms, forms].into_iter().flatten() {
                out.extend(prompt_session_ids(&v).map(str::to_owned));
            }
        }
        out
    }

    /// Опрашивает ленту сессии и отправляет только изменившиеся элементы.
    ///
    /// Кроме самой ленты читается очередь сессии (`/inbox`): занятый opencode не
    /// показывает отправленные ему сообщения, пока не закончит текущий ответ, и они
    /// лежат в очереди. Без этого панель показывала бы только начало переписки.
    ///
    /// Параллельно читается поток событий opencode: рассуждения и текст приходят
    /// туда по мере генерации, а не только после завершения шага. Запросы выбора
    /// (разрешения и формы) опрашиваются вместе с лентой и приходят в панель, где
    /// на них можно ответить, не переключаясь в окно opencode.
    pub async fn watch(
        &self,
        key: String,
        id: String,
        page: usize,
        out: UnboundedSender<AgentMsg>,
    ) {
        let mut feed = Feed::default();
        let mut queued: HashSet<String> = HashSet::new();
        let mut first = true;
        let mut prompts_sig: Option<u64> = None;
        // Фоновые задачи: команды с `background: true` и подагенты.
        let mut tasks = tasks::Tracker::default();
        let mut shown_tasks: Option<Vec<BgTask>> = None;
        // Подагенты: дочерние сессии. Их вызовы в ленту не попадают, панель
        // показывает список.
        let mut shown_subs: Option<Vec<Subagent>> = None;
        // Каталог сессии и её сессии для запросов: обновляются по списку сессий.
        let mut dir = String::new();
        let mut owners: HashMap<String, Option<String>> = HashMap::new();
        owners.insert(id.clone(), None);
        let (tx, mut events) = mpsc::channel(256);
        let _events = AbortOnDrop(tokio::spawn(watch_events(
            self.cfg.clone(),
            self.stream.clone(),
            id.clone(),
            tx,
        )));
        let mut tick = tokio::time::interval(Duration::from_millis(1500));
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let limit = if first {
                        crate::util::feed_page(page, PAGE)
                    } else {
                        20
                    };
                    let mut items = Vec::new();
                    let mut drop = Vec::new();
                    // Есть ли перед первой лентой более ранние сообщения: по этому
                    // признаку панель показывает кнопку догрузки.
                    let mut more = false;
                    // Хэши уже доставленных сообщений: очередь может ещё содержать
                    // сообщение, которое уже попало в ленту.
                    let mut delivered: HashSet<u64> = HashSet::new();
                    match self.get(&format!("/api/session/{id}/message?limit={limit}&order=desc")).await {
                        Ok(v) => {
                            for m in v["data"].as_array().into_iter().flatten().rev() {
                                if m["type"].as_str() == Some("user") {
                                    if let Some(text) = m["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                        delivered.insert(text_hash(text));
                                    }
                                }
                                convert(m, &mut items);
                                tasks.message(m);
                            }
                            // Место в ленте нужно до отбора изменённых: панель
                            // поставит новый элемент за названным, даже если
                            // рядом с ним ничего не изменилось.
                            link_after(&mut items);
                            items.retain(|it| feed.changed(it));
                            // Первая страница — та, что панель показала сразу:
                            // её курсор начинает догрузку ранних сообщений. Курсор
                            // opencode отдаёт и на последней странице (за концом),
                            // поэтому о конце говорит неполная страница.
                            if first {
                                // О конце говорит неполная страница, а не
                                // обычные 100: телефон просит меньше.
                                let full = v["data"].as_array().map_or(0, Vec::len) >= limit;
                                let cursor = v["cursor"]["next"].as_str().filter(|c| !c.is_empty()).filter(|_| full);
                                self.remember_page(&id, cursor);
                                more = cursor.is_some();
                            }
                        }
                        Err(e) => {
                            if first {
                                items.push(Item {
                                    id: "err-load".into(),
                                    ts: crate::util::now_ms(),
                                    role: "system".into(),
                                    kind: "error".into(),
                                    text: e,
                                    tool: None,
                                    sub: None,
                                    after: None,
                                });
                            }
                        }
                    }

                    // Сообщения, показанные сразу после отправки: наблюдение должно
                    // знать их id, чтобы убрать из ленты, если opencode успел
                    // доставить их до первого опроса.
                    if let Some(extra) = self
                        .optimistic
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&id)
                    {
                        queued.extend(extra);
                    }

                    let mut current: HashSet<String> = HashSet::new();
                    if let Ok(v) = self.get(&format!("/api/session/{id}/inbox")).await {
                        for item in queued_items(&v, &delivered) {
                            current.insert(item.id.clone());
                            // При первой отправке клиент очищает ленту, поэтому очередь
                            // нужно прислать заново, даже если её элементы уже
                            // показывались сразу после отправки.
                            if first || !queued.contains(&item.id) {
                                items.push(item);
                            }
                        }
                    }
                    for old in queued.difference(&current) {
                        drop.push(old.clone());
                    }
                    queued = current;
                    if first {
                        // reset уже очищает ленту, отдельные удаления не нужны.
                        drop.clear();
                    }

                    // Список сессий нужен и подагентам, и запросам: по нему видно,
                    // какие дочерние сессии принадлежат этой, и где она лежит.
                    let list_path = format!("/api/session?limit={SUBAGENT_SESSIONS}");
                    let (session_list, active) =
                        tokio::join!(self.get(&list_path), self.get("/api/session/active"));
                    let active = active.unwrap_or(Value::Null);
                    let session_list = session_list.ok();
                    if let Some(list) = &session_list {
                        if let Some(found) = list["data"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|s| s["id"].as_str() == Some(id.as_str()))
                            .and_then(|s| s["location"]["directory"].as_str())
                            .filter(|d| !d.is_empty())
                        {
                            dir = found.to_owned();
                        }
                        owners = prompt_owners(list, &id);
                    }
                    if dir.is_empty() {
                        dir = self.session_dir(&id).await;
                    }

                    // Разрешения и формы сессии и её подагентов. Если сервис не
                    // ответил, показанные запросы не трогаем: временный сбой не
                    // должен их скрывать.
                    if let Some(prompts) = self.session_prompts(&id, &dir, &owners).await {
                        let sig = prompts_hash(&prompts);
                        if prompts_sig != Some(sig) {
                            let _ = out.send(AgentMsg::Prompts { session: key.clone(), prompts });
                            prompts_sig = Some(sig);
                        }
                    }

                    if first || !items.is_empty() || !drop.is_empty() {
                        let _ = out.send(AgentMsg::History {
                            session: key.clone(),
                            reset: first,
                            items,
                            drop,
                            more,
                            // По этому числу сервер различает кэш телефона и
                            // компьютера; дополнениям страница не нужна.
                            page: if first { page } else { 0 },
                        });
                        first = false;
                    }
                    send_tasks(&out, &key, &tasks, &mut shown_tasks);
                    // Подагенты — дочерние сессии opencode: id, подпись и тип
                    // агента есть в списке сессий, работа — в списке активных.
                    // Сам вызов инструмента для этого не годится: у синхронного
                    // `subagent` в нём нет ни id сессии, ни статуса.
                    if let Some(session_list) = session_list {
                        let mut now = subagents::list(&session_list, &active, &id);
                        let stamps = subagents::updated(&session_list, &id);
                        self.with_sub_inputs(&mut now, &stamps).await;
                        send_subagents(&out, &key, now, &mut shown_subs);
                    }
                }
                event = events.recv() => {
                    let Some(event) = event else { break };
                    // Концы фоновых команд нужны и до первой ленты: сама лента
                    // ещё не отправлена, а список задач уже собирается.
                    tasks.event(&event);
                    // До первой ленты браузер ещё не получил reset: пропускаем.
                    if first {
                        continue;
                    }
                    if let Some(item) = feed.event(&event) {
                        let _ = out.send(AgentMsg::History {
                            session: key.clone(),
                            reset: false,
                            items: vec![item],
                            drop: Vec::new(),
                            more: false,
                            page: 0,
                        });
                    }
                }
            }
        }
    }

    /// Следит за лентой подагента `sub` — дочерней сессии opencode: её сообщения
    /// лежат по тому же адресу, что и у обычной сессии. Очередь и задачи
    /// подагента панели не нужны, а его разрешения и формы показывает наблюдение
    /// основной сессии, поэтому здесь только сама лента.
    pub async fn watch_sub(
        &self,
        key: String,
        _id: String,
        sub: String,
        out: UnboundedSender<AgentMsg>,
    ) {
        let mut feed = Feed::default();
        let mut first = true;
        // Ошибку сервиса повторяем, только когда она меняется: иначе подсказка
        // в панели обновлялась бы каждые полторы секунды.
        let mut shown_error: Option<String> = None;
        let mut tick = tokio::time::interval(Duration::from_millis(1500));
        loop {
            tick.tick().await;
            let mut items = Vec::new();
            let error = match self
                .get(&format!(
                    "/api/session/{sub}/message?limit={PAGE}&order=desc"
                ))
                .await
            {
                Ok(v) => {
                    for m in v["data"].as_array().into_iter().flatten().rev() {
                        convert(m, &mut items);
                    }
                    link_after(&mut items);
                    items.retain(|it| feed.changed(it));
                    None
                }
                Err(e) => Some(e),
            };
            let error_changed = error != shown_error;
            if first || !items.is_empty() || error_changed {
                let _ = out.send(AgentMsg::SubHistory {
                    session: key.clone(),
                    sub: sub.clone(),
                    reset: first,
                    items,
                    more: false,
                    error: error.clone(),
                });
                shown_error = error;
                first = false;
            }
        }
    }

    /// Запоминает, откуда продолжится догрузка ранних сообщений. Её начинает
    /// курсор первой страницы, а дальше — курсор каждой следующей.
    fn remember_page(&self, id: &str, cursor: Option<&str>) {
        let cursor = cursor.filter(|c| !c.is_empty()).map(str::to_owned);
        self.pages
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                id.to_owned(),
                Page {
                    cursor,
                    loading: false,
                },
            );
    }

    /// Страница ранних сообщений ленты — следующая за уже показанной. `more` —
    /// остались ли за ней ещё более старые.
    ///
    /// Страницы идут по курсору (`cursor.next` из ответа `order=desc`), поэтому не
    /// пересекаются с показанным: повторно те же сообщения не придут. Курсор
    /// появился не во всех версиях opencode; там, где его нет, `more` сразу false
    /// и панель не предлагает догрузку.
    pub async fn older(&self, id: &str, page: usize) -> Result<(Vec<Item>, bool), String> {
        let cursor = {
            let mut pages = self
                .pages
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let page = pages.get_mut(id).ok_or("лента сессии ещё не загружена")?;
            // Второй запрос по тому же курсору вернул бы ту же страницу: пока
            // первая в пути, второй отвечает «пока ничего».
            if page.loading {
                return Ok((Vec::new(), true));
            }
            match page.cursor.clone() {
                Some(cursor) => {
                    page.loading = true;
                    cursor
                }
                None => return Ok((Vec::new(), false)),
            }
        };
        let limit = crate::util::feed_page(page, PAGE);
        let limit_str = limit.to_string();
        let result = self
            .call_with(
                reqwest::Method::GET,
                &format!("/api/session/{id}/message"),
                &[("limit", limit_str.as_str()), ("cursor", cursor.as_str())],
                None,
            )
            .await;
        let mut pages = self
            .pages
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let page = pages.entry(id.to_owned()).or_default();
        page.loading = false;
        let v = result?;
        let (items, more) = older_page(&v, limit);
        // Дальше ведёт курсор этой страницы; если она последняя, он уже не нужен.
        page.cursor = if more {
            v["cursor"]["next"]
                .as_str()
                .filter(|c| !c.is_empty())
                .map(str::to_owned)
        } else {
            None
        };
        Ok((items, more))
    }

    /// Каталог и выжимка из ленты для продолжения в другом инструменте.
    pub async fn handoff_source(&self, id: &str) -> Result<(String, String), String> {
        let info = self.get(&format!("/api/session/{id}")).await?;
        let cwd = info["data"]["location"]["directory"]
            .as_str()
            .or(info["location"]["directory"].as_str())
            .unwrap_or_default()
            .to_owned();
        if cwd.is_empty() {
            return Err("каталог сессии неизвестен".into());
        }
        let v = self
            .get(&format!("/api/session/{id}/message?limit=100&order=desc"))
            .await?;
        let mut messages: Vec<(String, String)> = Vec::new();
        for m in v["data"].as_array().into_iter().flatten().rev() {
            match m["type"].as_str() {
                Some("user") => messages.push((
                    "user".into(),
                    m["text"].as_str().unwrap_or_default().to_owned(),
                )),
                Some("assistant") => {
                    for c in m["content"].as_array().into_iter().flatten() {
                        if c["type"].as_str() == Some("text") {
                            messages.push((
                                "assistant".into(),
                                c["text"].as_str().unwrap_or_default().to_owned(),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        if messages.iter().all(|(_, text)| text.trim().is_empty()) {
            return Err("в сессии нет текста для переноса".into());
        }
        Ok((cwd.clone(), handoff::build("opencode", &cwd, &messages)))
    }

    /// Копия сессии: opencode создаёт её своим API (`session.fork`), поэтому
    /// история, модель и вложения остаются согласованными. Это не ответ
    /// подагента, а обычная сессия в списке — со своей веткой ленты.
    ///
    /// `until` — id элемента ленты: копия кончается этим сообщением, чтобы
    /// спросить с него, а не с конца сессии.
    pub async fn spawn(&self, id: &str, until: Option<&str>) -> Result<Option<String>, String> {
        self.ensure_service().await?;
        let before = match until {
            Some(item) => self.fork_boundary(id, item).await?,
            None => None,
        };
        let v = self
            .call(
                reqwest::Method::POST,
                &format!("/api/session/{id}/fork"),
                Some(json!({ "before": before })),
            )
            .await?;
        let new = v["data"]["id"]
            .as_str()
            .or_else(|| v["id"].as_str())
            .ok_or("opencode не вернул идентификатор копии")?;
        Ok(Some(format!("opencode:{new}")))
    }

    /// Граница форка: `before` у opencode — сообщение, *перед* которым
    /// обрывается история, поэтому по выбранному сообщению нужен следующий за
    /// ним. `None` — выбранное последнее, и копируется вся переписка.
    ///
    /// Список идёт от старых к новым (`order=asc`), курсором — пока сообщение не
    /// найдётся. Число страниц ограничено: у очень длинной сессии лучше ответить
    /// ошибкой, чем листать её всю.
    async fn fork_boundary(&self, id: &str, item: &str) -> Result<Option<String>, String> {
        let message = item
            .split_once(':')
            .map(|(m, _)| m)
            .filter(|m| !m.is_empty())
            .ok_or_else(|| format!("некорректный идентификатор сообщения: {item}"))?;
        let mut cursor: Option<String> = None;
        for _ in 0..FORK_PAGES {
            let limit = PAGE.to_string();
            let query = page_query(&limit, "asc", cursor.as_deref());
            let v = self
                .call_with(
                    reqwest::Method::GET,
                    &format!("/api/session/{id}/message"),
                    &query,
                    None,
                )
                .await?;
            let data = v["data"].as_array().cloned().unwrap_or_default();
            if let Some(i) = data.iter().position(|m| m["id"].as_str() == Some(message)) {
                return Ok(data
                    .get(i + 1)
                    .and_then(|m| m["id"].as_str())
                    .map(str::to_owned));
            }
            cursor = v["cursor"]["next"]
                .as_str()
                .filter(|c| !c.is_empty())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Err(format!("сообщение не найдено в переписке: {item}"))
    }

    /// Создаёт новую сессию opencode в каталоге `cwd`; окно открывается, только если
    /// это включено в `[opencode] windows`. Сессию создаёт API, поэтому она сразу
    /// известна панели даже без окна.
    pub async fn start(&self, cwd: &str, model: &str) -> Result<Option<String>, String> {
        self.start_with_prompt(cwd, None, model).await
    }

    /// Открывает новую сессию; `prompt` уходит её первым сообщением, `model` —
    /// `провайдер/модель` для новой сессии (пусто — модель окна). В режиме окон
    /// текст передаётся аргументом окна, иначе — через API.
    pub async fn start_with_prompt(
        &self,
        cwd: &str,
        prompt: Option<&str>,
        model: &str,
    ) -> Result<Option<String>, String> {
        crate::util::session_dir(cwd)?;
        self.ensure_service().await?;
        if let Some(text) = prompt {
            // Ограничение командной строки нужно только окну: через API уходит сам текст.
            if cfg!(windows)
                && self.cfg.windows
                && text.encode_utf16().count() > crate::claude::MAX_ARG_UTF16
            {
                return Err(format!(
                    "сообщение слишком длинное для запуска окна (до {} символов)",
                    crate::claude::MAX_ARG_UTF16
                ));
            }
        }
        let chosen = split_model(model)?;
        let v = self
            .call(
                reqwest::Method::POST,
                "/api/session",
                Some(json!({ "location": { "directory": cwd } })),
            )
            .await?;
        let id = v["data"]["id"]
            .as_str()
            .or_else(|| v["id"].as_str())
            .ok_or("opencode не вернул идентификатор сессии")?
            .to_owned();
        // Модель ставим до окна: оно показывает сессию уже с выбранной моделью.
        if let Some((provider, model)) = chosen {
            if let Err(e) = self.set_model(&id, provider, model).await {
                let _ = self
                    .call(reqwest::Method::DELETE, &format!("/api/session/{id}"), None)
                    .await;
                return Err(e);
            }
        }
        if cfg!(windows) && self.cfg.windows {
            let bin = crate::util::resolve_exe(&self.cfg.bin);
            self.launched
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(id.clone(), Instant::now());
            let mut args = vec!["-s".to_owned(), id.clone()];
            // Форма `--prompt=<текст>` не даёт принять текст, начинающийся с «-», за параметр.
            if let Some(text) = prompt {
                args.push(format!("--prompt={text}"));
            }
            if let Err(e) = crate::platform::spawn_window(&bin, &args, cwd) {
                self.launched
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&id);
                // Сессия, которую не удалось показать окном, пользователю не нужна.
                let _ = self
                    .call(reqwest::Method::DELETE, &format!("/api/session/{id}"), None)
                    .await;
                return Err(e);
            }
        } else if let Some(text) = prompt {
            // Явно выбранную модель не перебиваем моделью окна.
            if chosen.is_none() {
                self.apply_model(&id).await;
            }
            self.call(
                reqwest::Method::POST,
                &format!("/api/session/{id}/prompt"),
                Some(json!({ "text": text })),
            )
            .await?;
        }
        Ok(Some(format!("opencode:{id}")))
    }

    /// Окно открывается, если сессия ничего не выполняет и её окна ещё нет. Окно ищется
    /// по `-s <id>` в командной строке `opencode.exe`: окно, в котором сессию выбрали
    /// уже внутри программы, так не найти и будет открыто ещё одно. В режиме без окон
    /// (`[opencode] windows = false`) сообщение всегда уходит через API.
    async fn should_open_window(&self, id: &str, active: bool) -> bool {
        if !cfg!(windows) || !self.cfg.windows || self.recently_launched(id) {
            return false;
        }
        if active || Self::windowed_sessions().contains(id) {
            return false;
        }
        // Окна, открытые до установки плагина, видны только по командной строке.
        !crate::platform::process_cmdline_contains("opencode.exe", id).await
    }

    /// Открывает окно Windows Terminal с сессией; сообщение уходит первым запросом.
    async fn open_window(&self, id: &str, text: &str) -> Result<(), String> {
        if text.encode_utf16().count() > crate::claude::MAX_ARG_UTF16 {
            return Err(format!(
                "сообщение слишком длинное для запуска окна (до {} символов)",
                crate::claude::MAX_ARG_UTF16
            ));
        }
        let info = self.get(&format!("/api/session/{id}")).await?;
        let cwd = info["data"]["location"]["directory"]
            .as_str()
            .or(info["location"]["directory"].as_str())
            .unwrap_or_default()
            .to_owned();
        if cwd.is_empty() || !Path::new(&cwd).is_dir() {
            return Err(format!("каталог сессии недоступен: {cwd}"));
        }
        self.launched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), Instant::now());
        // Форма `--prompt=<текст>` не даёт принять текст, начинающийся с «-», за параметр.
        let args = vec!["-s".to_owned(), id.to_owned(), format!("--prompt={text}")];
        let bin = crate::util::resolve_exe(&self.cfg.bin);
        // `CreateProcess` (`wt.exe` и сама программа) — синхронный вызов, и он
        // бывает небыстрым: в отдельном потоке запуск окна не останавливает
        // ни пинги серверу, ни остальные сессии.
        tokio::task::spawn_blocking(move || crate::platform::spawn_window(&bin, &args, &cwd))
            .await
            .map_err(|e| format!("окно сессии не открылось: {e}"))?
            .map(|_| ())
            .inspect_err(|_| {
                self.launched
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(id);
            })
    }

    /// Модель, на которой должны идти сообщения из панели: `(провайдер, модель)`.
    fn target_model(&self) -> Option<(String, String)> {
        match self.cfg.model.trim() {
            "" | "session" => None,
            // Без окон следить не за чем: model.json обновляет только окно opencode,
            // а у сессии уже стоит модель, выбранная при запуске или через /models.
            "auto" if !self.cfg.windows => None,
            "auto" => {
                // Последняя модель, выбранная в окне opencode: именно она видна в строке состояния.
                let text = std::fs::read_to_string(state_file("model.json")).ok()?;
                let v: Value = serde_json::from_str(&text).ok()?;
                let first = v["recent"].as_array()?.first()?;
                Some((
                    first["providerID"].as_str()?.to_owned(),
                    first["modelID"].as_str()?.to_owned(),
                ))
            }
            explicit => explicit
                .split_once('/')
                .map(|(p, m)| (p.to_owned(), m.to_owned())),
        }
    }

    /// Переключает сессию на целевую модель. Сообщение, отправленное без этого, уходит на
    /// модель, сохранённую в сессии (или на умолчание сервера), а не на ту, что видна в окне.
    async fn apply_model(&self, id: &str) {
        let Some((provider, model)) = self.target_model() else {
            return;
        };
        let Ok(info) = self.get(&format!("/api/session/{id}")).await else {
            return;
        };
        let cur = if info["data"].is_object() {
            &info["data"]["model"]
        } else {
            &info["model"]
        };
        if cur["providerID"].as_str() == Some(&provider) && cur["id"].as_str() == Some(&model) {
            return;
        }
        let body = json!({ "model": { "providerID": provider, "id": model } });
        if let Err(e) = self
            .call(
                reqwest::Method::POST,
                &format!("/api/session/{id}/model"),
                Some(body),
            )
            .await
        {
            crate::util::log(&format!(
                "opencode: не удалось переключить модель {provider}/{model}: {e}"
            ));
        }
    }

    /// Отправляет сообщение. Возвращает элемент очереди, если opencode принял
    /// сообщение, но ещё не отдал его в ленту (сессия занята).
    pub async fn send(&self, id: &str, text: &str) -> Result<Option<Item>, String> {
        self.ensure_service().await?;
        // Слэш-команду opencode выполняет не как текст сообщения, а отдельным
        // запросом: только он разворачивает шаблон команды. Имя сверяется со
        // списком команд, поэтому сообщение «/путь/к/файлу» остаётся сообщением.
        if let Some((name, args)) = crate::util::slash_command(text) {
            if self.commands(id).await.iter().any(|c| c.name == name) {
                self.call(
                    reqwest::Method::POST,
                    &format!("/api/session/{id}/command"),
                    Some(json!({ "name": name, "text": args })),
                )
                .await?;
                return Ok(None);
            }
        }
        let active = self
            .get("/api/session/active")
            .await
            .is_ok_and(|v| v["data"].get(id).is_some());
        // Модель меняется только у сессии, которая сейчас ничего не выполняет.
        if !active {
            self.apply_model(id).await;
        }
        if self.should_open_window(id, active).await {
            self.open_window(id, text).await?;
            return Ok(None);
        }
        let v = self
            .call(
                reqwest::Method::POST,
                &format!("/api/session/{id}/prompt"),
                Some(json!({ "text": text })),
            )
            .await?;
        Ok(queued_from_prompt(&v, text))
    }

    /// Запоминает сообщение, уже показанное клиенту: наблюдение уберёт его из ленты,
    /// когда opencode доставит сообщение или если его больше нет в очереди.
    pub fn note_optimistic(&self, id: &str, item: &str) {
        self.optimistic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(id.to_owned())
            .or_default()
            .insert(item.to_owned());
    }

    /// Убирает сообщение из очереди, пока opencode его не отправил.
    pub async fn cancel_queued(&self, id: &str, queue: &str) -> Result<(), String> {
        self.call(
            reqwest::Method::DELETE,
            &format!("/api/session/{id}/inbox/{queue}"),
            None,
        )
        .await
        .map(|_| ())
    }

    /// Переименовывает сессию: заголовок в списке сессий opencode меняется через
    /// его API. Само окно opencode получает новое имя при следующем обновлении.
    pub async fn rename(&self, id: &str, title: &str) -> Result<(), String> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE {
            return Err(format!("название сессии — от 1 до {MAX_TITLE} символов"));
        }
        if title.chars().any(char::is_control) {
            return Err("в названии есть управляющие символы".into());
        }
        self.call(
            reqwest::Method::PATCH,
            &format!("/api/session/{id}"),
            Some(json!({ "title": title })),
        )
        .await
        .map(|_| ())
    }

    /// Короткое название по выделенному фрагменту: один stateless-запрос к
    /// модели opencode — без сессии, истории и записи в список. Пробуем
    /// последние модели из `model.json`: первая может быть бесплатной и
    /// упереться в лимит, тогда следующая, уже платная, ответит.
    pub async fn title(&self, text: &str) -> Result<String, String> {
        self.ensure_service().await?;
        let prompt = crate::title_prompt(text);
        let models = recent_models();
        if models.is_empty() {
            return Err("нет недавней модели opencode для названия".into());
        }
        let mut last = String::new();
        for (provider, model) in models {
            let body = json!({
                "prompt": prompt,
                "model": { "providerID": provider, "id": model },
            });
            match self
                .call(
                    reqwest::Method::POST,
                    "/api/experimental/generate/text",
                    Some(body),
                )
                .await
            {
                Ok(v) => {
                    let title = v["data"]["text"]
                        .as_str()
                        .or_else(|| v["text"].as_str())
                        .unwrap_or_default();
                    if !title.trim().is_empty() {
                        return Ok(title.to_owned());
                    }
                    last = "модель вернула пустое название".into();
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Перемещает сессию в другой каталог: opencode меняет её `location`, и
    /// переписка переезжает вместе с ней. `delivery: steer` — на границе шага,
    /// поэтому у занятой сессии каталог не меняется посреди шага, а у свободной
    /// переезд происходит сразу (с `queue` он ждал бы следующего сообщения).
    pub async fn move_to(&self, id: &str, cwd: &str) -> Result<(), String> {
        let body = json!({ "directory": cwd, "delivery": "steer" });
        self.call(
            reqwest::Method::POST,
            &format!("/api/session/{id}/move"),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// Удаляет сессию через API opencode. Занятую или открытую в окне сессию
    /// без `close` не трогаем: opencode мог бы продолжить писать в неё после
    /// удаления. С `close` сначала закрываем окна с ней и прерываем ход.
    pub async fn delete(&self, id: &str, close: bool) -> Result<(), String> {
        if close {
            self.close(id).await?;
        }
        if Self::windowed_sessions().contains(id) || self.recently_launched(id) {
            return Err("сессия открыта в окне opencode — закройте её перед удалением".into());
        }
        if self.is_active(id).await {
            return Err("сессия выполняется — дождитесь завершения или прервите её".into());
        }
        self.call(reqwest::Method::DELETE, &format!("/api/session/{id}"), None)
            .await?;
        self.pages
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
        Ok(())
    }

    async fn is_active(&self, id: &str) -> bool {
        self.get("/api/session/active")
            .await
            .is_ok_and(|v| v["data"].get(id).is_some())
    }

    /// Закрывает окна opencode с сессией `id` и прерывает её ход, затем ждёт,
    /// пока окна завершатся и сессия перестанет выполняться.
    pub(crate) async fn close(&self, id: &str) -> Result<(), String> {
        let pids = window_pids(id);
        for &pid in &pids {
            crate::platform::kill_pid(pid);
        }
        if self.is_active(id).await {
            let path = format!("/api/session/{id}/interrupt");
            let _ = self.call(reqwest::Method::POST, &path, None).await;
        }
        let deadline = std::time::Instant::now() + crate::claude::CLOSE_WAIT;
        loop {
            let alive = pids.iter().any(|&p| crate::platform::pid_alive(p));
            if !alive && !self.is_active(id).await {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err(if alive {
                    "не удалось закрыть окно opencode"
                } else {
                    "сессия не прервалась"
                }
                .into());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// Остаток лимитов подписки OpenCode Go. Ключ хранится в базе opencode;
    /// берём его через её же API, чтобы не открывать базу напрямую.
    pub async fn limits(&self) -> Option<Limits> {
        let creds = self.get("/api/credential").await.ok()?;
        let key = creds["data"]
            .as_array()?
            .iter()
            .filter(|c| c["integrationID"].as_str() == Some("opencode-go"))
            .filter(|c| c["active"].as_bool().unwrap_or(true))
            .find_map(|c| c["value"]["key"].as_str())
            .filter(|k| !k.is_empty())?;
        let resp = self
            .http
            .get("https://opencode.ai/zen/go/v1/usage")
            .bearer_auth(key)
            .header(
                "user-agent",
                format!("aipanel-agent/{}", env!("CARGO_PKG_VERSION")),
            )
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let v: Value = resp.json().await.ok()?;
        let mut meters = Vec::new();
        for (key, label) in [
            ("rolling", "5 ч"),
            ("weekly", "неделя"),
            ("monthly", "месяц"),
        ] {
            let Some(used) = v["usage"][key]["percent"].as_f64() else {
                continue;
            };
            let mut m = meter(label, used, v["usage"][key]["resetsAt"].as_str());
            // Исчерпанный лимит API помечает отдельно: процент мог остаться прежним.
            if v["usage"][key]["status"].as_str() == Some("rate-limited") {
                m.left = 0;
            }
            meters.push(m);
        }
        if meters.is_empty() {
            return None;
        }
        Some(Limits {
            tool: "opencode".into(),
            title: "OpenCode Go".into(),
            meters,
            updated_at: crate::util::now_ms(),
        })
    }

    /// Отвечает на запрос разрешения или на форму с вариантами.
    #[allow(clippy::too_many_arguments)]
    pub async fn reply_prompt(
        &self,
        id: &str,
        prompt: &str,
        kind: &str,
        decision: &str,
        answer: &Value,
        message: &str,
        cancel: bool,
    ) -> Result<(), String> {
        if !matches!(kind, "permission" | "form") {
            return Err("неизвестный тип запроса opencode".into());
        }
        // Запрос подагента открыт в его дочерней сессии, а панель отвечает из
        // основной: отправляем ответ в ту сессию, которой он принадлежит.
        let owner = self.prompt_owner(id, prompt, kind).await;
        match kind {
            "permission" => {
                if !matches!(decision, "once" | "always" | "reject") {
                    return Err(format!("неизвестный ответ на разрешение: {decision}"));
                }
                let mut body = json!({ "decision": decision });
                if !message.is_empty() {
                    body["message"] = json!(message);
                }
                self.call(
                    reqwest::Method::POST,
                    &format!("/api/session/{owner}/permission/{prompt}/reply"),
                    Some(body),
                )
                .await
                .map(|_| ())
            }
            "form" => {
                if cancel {
                    return self
                        .call(
                            reqwest::Method::DELETE,
                            &format!("/api/session/{owner}/form/{prompt}"),
                            None,
                        )
                        .await
                        .map(|_| ());
                }
                let answer = answer
                    .as_object()
                    .ok_or("ответ формы должен быть объектом с полями")?;
                self.call(
                    reqwest::Method::POST,
                    &format!("/api/session/{owner}/form/{prompt}/reply"),
                    Some(json!({ "answer": answer })),
                )
                .await
                .map(|_| ())
            }
            _ => Err("неизвестный тип запроса opencode".into()),
        }
    }

    /// Прерывает выполнение сессии.
    ///
    /// Если прерывать нечего (`interrupted: false`), просит opencode возобновить
    /// отложенный ввод: «залипший» ход часто выглядит именно так — сообщение
    /// принято, но выполнение ещё не запущено, и обычный interrupt ничего не делает.
    pub async fn interrupt(&self, id: &str) -> Result<(), String> {
        let path = format!("/api/session/{id}/interrupt");
        if self.call(reqwest::Method::POST, &path, None).await?["interrupted"].as_bool()
            == Some(true)
        {
            return Ok(());
        }
        self.call(reqwest::Method::POST, &format!("{path}?resume=true"), None)
            .await
            .map(|_| ())
    }
}

/// Сессии с ожидающим запросом и все их родители: пока подагент ждёт
/// разрешения, основная сессия тоже стоит и должна показываться «ждёт ответа».
fn waiting_with_parents(sessions: &Value, waiting: &HashSet<String>) -> HashSet<String> {
    let parents: HashMap<&str, &str> = sessions["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = s["id"].as_str().filter(|id| !id.is_empty())?;
            let parent = s["parentID"].as_str().filter(|p| !p.is_empty())?;
            Some((id, parent))
        })
        .collect();
    let mut out = waiting.clone();
    for id in waiting {
        let mut cur = id.as_str();
        while let Some(&parent) = parents.get(cur) {
            if !out.insert(parent.to_owned()) {
                break;
            }
            cur = parent;
        }
    }
    out
}

/// Статус сессии opencode для панели.
///
/// `stalled` — сообщение принято, но opencode ещё не выполняет ход: сессии нет
/// в списке активных, а отметка занятости новее отметки простоя. Так выглядит
/// «залипшее» окно: запрос уже в сессии, ответа нет, и обычный `busy` не виден.
///
/// `running` — что об этой сессии сказал `/api/session/active`; `None` — список
/// не получен. Тогда принятую сессию нельзя назвать зависшей: она может
/// работать, просто проверить нечем, — и она считается занятой.
///
/// `windows: false` — окна не открываются вовсе. Тогда «открыта ли сессия» не
/// спрашивается: свободная сессия готова принять сообщение, и это и есть «ждёт ввода».
fn session_status(
    waiting: bool,
    running: Option<bool>,
    windowed: bool,
    windows: bool,
    time: &Value,
) -> &'static str {
    let accepted = time["busy"].as_i64().unwrap_or(0) > time["idle"].as_i64().unwrap_or(0);
    if waiting {
        "waiting"
    } else if running == Some(true) || (running.is_none() && accepted) {
        "busy"
    } else if accepted {
        "stalled"
    } else if windowed || !windows {
        "idle"
    } else {
        // Сервис opencode хранит все сессии и примет сообщение в любую из них,
        // но открыта ли сессия в каком-то окне, он не сообщает. Поэтому при
        // включённых окнах неактивная сессия показывается как «не активна»,
        // а не «ждёт ввода».
        "ready"
    }
}

/// Добавляет в `out` сессии, чьи окна живы и чей отчёт свежий.
fn collect_windowed(dir: &Path, now: i64, out: &mut HashSet<String>) {
    each_window(dir, now, |id, _| {
        out.insert(id.to_owned());
    });
}

/// Процессы окон opencode, в которых сейчас открыта сессия `id`.
fn window_pids(id: &str) -> Vec<u32> {
    let now = crate::util::now_ms();
    let mut out = Vec::new();
    for dir in crate::util::window_reports_dirs() {
        each_window(&dir, now, |sid, pid| {
            if sid == id {
                out.push(pid);
            }
        });
    }
    out
}

/// Обходит живые окна opencode со свежим отчётом: `f(id сессии, pid окна)`.
fn each_window(dir: &Path, now: i64, mut f: impl FnMut(&str, u32)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(v) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            continue;
        };
        let pid = v["pid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(0);
        if pid == 0 || !crate::platform::pid_alive(pid) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        // Запись обновляется, пока окно живо; старые отчёты не учитываются.
        let fresh = v["updated"].as_i64().is_some_and(|u| now - u < 60_000);
        if let (true, Some(id)) = (fresh, v["sessionID"].as_str()) {
            f(id, pid);
        }
    }
}

/// Запоминает модель как последнюю выбранную в окне opencode: при `model = "auto"`
/// агент берёт её для следующих сообщений, и без этого выбор из панели откатился бы
/// на модель из окна.
fn remember_model(provider: &str, model: &str) {
    let path = state_file("model.json");
    let mut v = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({ "recent": [] }));
    insert_recent(&mut v, provider, model);
    if let Err(e) = write_json(&path, &v) {
        crate::util::log(&format!(
            "opencode: не удалось запомнить модель {provider}/{model}: {e}"
        ));
    }
}

/// Ставит модель первой в `recent` и убирает прежние вхождения. Остальные поля
/// файла opencode (избранное, варианты) не трогаем.
fn insert_recent(v: &mut Value, provider: &str, model: &str) {
    let mut recent: Vec<Value> = v["recent"].as_array().cloned().unwrap_or_default();
    recent.retain(|m| {
        !(m["providerID"].as_str() == Some(provider) && m["modelID"].as_str() == Some(model))
    });
    recent.insert(0, json!({ "providerID": provider, "modelID": model }));
    recent.truncate(10);
    v["recent"] = Value::Array(recent);
}

/// Последние модели окна opencode, свежие первыми: по ним выбирается модель для
/// названия копии. Первая может быть бесплатной и упереться в лимит, поэтому
/// берём несколько — платная ответит следом.
fn recent_models() -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(state_file("model.json")) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in v["recent"].as_array().into_iter().flatten() {
        if let (Some(provider), Some(model)) = (m["providerID"].as_str(), m["modelID"].as_str()) {
            out.push((provider.to_owned(), model.to_owned()));
        }
        if out.len() >= 3 {
            break;
        }
    }
    out
}

/// Перезапись небольших файлов состояния opencode: сначала во временный файл,
/// иначе окно opencode могло бы прочитать половину.
fn write_json(path: &Path, v: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let text = serde_json::to_string(v).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// `Backend` для opencode: агент не разбирает ключ сессии в каждом
/// обработчике, а зовёт эти методы (см. `crate::backend`).
impl Backend for Arc<OpenCode> {
    fn tool(&self) -> &'static str {
        "opencode"
    }

    fn enabled(&self) -> bool {
        self.cfg.enabled
    }

    fn installed(&self) -> bool {
        self.installed
    }

    fn scan(&self) -> Fut<'_, Vec<SessionInfo>> {
        Box::pin(async move { OpenCode::scan(self).await })
    }

    fn limits(&self) -> Fut<'_, Option<Limits>> {
        Box::pin(async move { OpenCode::limits(self).await })
    }

    fn watch(
        &self,
        key: String,
        id: String,
        page: usize,
        out: UnboundedSender<AgentMsg>,
    ) -> Fut<'_, ()> {
        Box::pin(async move { OpenCode::watch(self, key, id, page, out).await })
    }

    fn watch_sub(
        &self,
        key: String,
        id: String,
        sub: String,
        out: UnboundedSender<AgentMsg>,
    ) -> Fut<'_, ()> {
        Box::pin(async move { OpenCode::watch_sub(self, key, id, sub, out).await })
    }

    fn older<'a>(
        &'a self,
        id: &'a str,
        page: usize,
    ) -> Fut<'a, Result<(Vec<Item>, bool), String>> {
        Box::pin(async move { OpenCode::older(self, id, page).await })
    }

    fn send<'a>(
        &'a self,
        id: &'a str,
        text: &'a str,
        _out: &'a UnboundedSender<AgentMsg>,
    ) -> Fut<'a, Result<Option<Item>, String>> {
        // opencode держит принятое сообщение в очереди до конца текущего ответа:
        // его элемент возвращается, чтобы панель показала сообщение сразу.
        Box::pin(async move { OpenCode::send(self, id, text).await })
    }

    fn commands<'a>(&'a self, id: &'a str) -> Fut<'a, Vec<Command>> {
        Box::pin(async move { OpenCode::commands(self, id).await })
    }

    fn models<'a>(&'a self, id: &'a str) -> Fut<'a, Vec<ModelInfo>> {
        Box::pin(async move { OpenCode::models(self, id).await })
    }

    fn search<'a>(&'a self, query: &'a str) -> Fut<'a, Result<Vec<SearchHit>, String>> {
        let me = Arc::clone(self);
        let query = query.to_owned();
        Box::pin(async move { me.search_sessions(&query).await })
    }

    fn cancel_search(&self) {
        self.search_gen.fetch_add(1, Ordering::Relaxed);
    }

    fn launch_models<'a>(&'a self, cwd: &'a str) -> Fut<'a, Vec<ModelInfo>> {
        Box::pin(async move { OpenCode::models_at(self, cwd).await })
    }

    fn set_model<'a>(
        &'a self,
        id: &'a str,
        provider: &'a str,
        model: &'a str,
    ) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { OpenCode::set_model(self, id, provider, model).await })
    }

    fn interrupt<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { OpenCode::interrupt(self, id).await })
    }

    fn rename<'a>(&'a self, id: &'a str, title: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { OpenCode::rename(self, id, title).await })
    }

    fn title<'a>(&'a self, text: &'a str) -> Fut<'a, Result<String, String>> {
        Box::pin(async move { OpenCode::title(self, text).await })
    }

    fn move_to<'a>(&'a self, id: &'a str, cwd: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { OpenCode::move_to(self, id, cwd).await })
    }

    fn delete<'a>(&'a self, id: &'a str, close: bool) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { OpenCode::delete(self, id, close).await })
    }

    fn close<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { OpenCode::close(self, id).await })
    }

    fn start<'a>(
        &'a self,
        cwd: &'a str,
        model: &'a str,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async move { OpenCode::start(self, cwd, model).await })
    }

    fn start_with_prompt<'a>(
        &'a self,
        cwd: &'a str,
        prompt: Option<&'a str>,
        model: &'a str,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async move { OpenCode::start_with_prompt(self, cwd, prompt, model).await })
    }

    fn handoff_source<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(String, String), String>> {
        Box::pin(async move { OpenCode::handoff_source(self, id).await })
    }

    fn spawn<'a>(
        &'a self,
        id: &'a str,
        until: Option<&'a str>,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async move { OpenCode::spawn(self, id, until).await })
    }

    #[allow(clippy::too_many_arguments)]
    fn reply_prompt<'a>(
        &'a self,
        id: &'a str,
        prompt: &'a str,
        kind: &'a str,
        decision: &'a str,
        answer: &'a Value,
        message: &'a str,
        cancel: bool,
    ) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            OpenCode::reply_prompt(self, id, prompt, kind, decision, answer, message, cancel).await
        })
    }

    fn cancel_queued<'a>(&'a self, id: &'a str, queue: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { OpenCode::cancel_queued(self, id, queue).await })
    }

    fn note_optimistic(&self, id: &str, item: &str) {
        OpenCode::note_optimistic(self, id, item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_remembers_models() {
        let v = json!({"data": [
            {"providerID": "openai", "id": "gpt-6", "name": "GPT 6"},
            {"providerID": "opencode-go", "id": "deepseek", "name": "DeepSeek"},
            {"providerID": "broken"},
        ]});
        let got: Vec<_> = models_from(&v)
            .into_iter()
            .map(|m| (m.provider, m.id, m.name))
            .collect();
        assert_eq!(
            got,
            [
                ("openai".to_owned(), "gpt-6".to_owned(), "GPT 6".to_owned()),
                (
                    "opencode-go".to_owned(),
                    "deepseek".to_owned(),
                    "DeepSeek".to_owned()
                ),
            ]
        );

        let mut doc = json!({
            "recent": [{"providerID": "a", "modelID": "m"}, {"providerID": "p", "modelID": "x"}],
            "favorite": ["z"],
        });
        insert_recent(&mut doc, "p", "x");
        assert_eq!(doc["recent"][0], json!({"providerID": "p", "modelID": "x"}));
        assert_eq!(doc["recent"].as_array().unwrap().len(), 2);
        assert_eq!(doc["favorite"][0], "z");
        insert_recent(&mut doc, "n", "y");
        assert_eq!(doc["recent"][0], json!({"providerID": "n", "modelID": "y"}));
        assert_eq!(doc["recent"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn splits_model() {
        assert_eq!(split_model(""), Ok(None));
        assert_eq!(
            split_model(" opencode-go/deepseek-v4.1-flash "),
            Ok(Some(("opencode-go", "deepseek-v4.1-flash")))
        );
        assert_eq!(
            split_model("openrouter/deepseek/x"),
            Ok(Some(("openrouter", "deepseek/x")))
        );
        assert!(split_model("deepseek").is_err());
        assert!(split_model("/x").is_err());
        assert!(split_model("a/b c").is_err());
    }

    #[test]
    fn formats_session_model() {
        assert_eq!(
            session_model(&json!({"id":"m","providerID":"p","variant":"default"})),
            "p/m"
        );
        assert_eq!(session_model(&json!({"id":"m"})), "m");
        assert_eq!(session_model(&Value::Null), "");
    }

    #[test]
    fn location_switch_becomes_cwd_mark() {
        let mut items = Vec::new();
        convert(
            &json!({"id":"m9","type":"location-switched","time":{"created":9},
                "location":{"directory":"C:\\wt\\refactor-split"},
                "previous":{"location":{"directory":"D:\\Projects\\demo"}}}),
            &mut items,
        );
        let got: Vec<_> = items
            .iter()
            .map(|i| {
                (
                    i.id.as_str(),
                    i.role.as_str(),
                    i.kind.as_str(),
                    i.text.as_str(),
                )
            })
            .collect();
        assert_eq!(got, [("m9:0", "system", "cwd", "C:\\wt\\refactor-split")]);
    }

    #[test]
    fn converts_messages() {
        let mut items = Vec::new();
        convert(
            &json!({"id":"m1","type":"user","time":{"created":5},"text":"hi"}),
            &mut items,
        );
        convert(
            &json!({"id":"m2","type":"assistant","time":{"created":6},"content":[
                {"type":"reasoning","text":"hm"},
                {"type":"tool","name":"shell","state":{"status":"completed","input":{"command":"ls"},"content":[{"type":"text","text":"a\nb"}]}},
                {"type":"text","text":"done"}
            ]}),
            &mut items,
        );
        convert(
            &json!({"id":"m3","type":"idle","time":{"created":7},"outcome":"succeeded"}),
            &mut items,
        );
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.id.as_str(), i.kind.as_str(), i.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("m1:0", "text", "hi"),
                ("m2:reasoning:0", "thinking", "hm"),
                ("m2:1", "tool_use", "ls"),
                ("m2:1:r", "tool_result", "a\nb"),
                ("m2:text:0", "text", "done"),
            ]
        );
    }

    #[test]
    fn subagent_call_becomes_card_and_result() {
        let mut items = Vec::new();
        convert(
            &json!({"id":"m1","type":"assistant","time":{"created":100},"content":[
                {"type":"tool","name":"subagent","state":{"status":"completed",
                    "input":{"agent":"explore","description":"Найти причину"},
                    "metadata":{"sessionID":"ses_child"},
                    "content":[{"type":"text","text":"готово"}],
                    "time":{"created":150,"completed":900}}}]}),
            &mut items,
        );
        let got: Vec<_> = items
            .iter()
            .map(|i| {
                (
                    i.id.as_str(),
                    i.kind.as_str(),
                    i.text.as_str(),
                    i.tool.as_deref(),
                    i.sub.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    "m1:0",
                    "subagent",
                    "Найти причину",
                    Some("explore"),
                    Some("ses_child")
                ),
                (
                    "m1:0:r",
                    "subagent_result",
                    "готово",
                    None,
                    Some("ses_child")
                ),
            ]
        );

        // Синхронный вызов: id ребёнка в вызове нет, итог лежит в самом вызове.
        let mut items = Vec::new();
        convert(
            &json!({"id":"m2","type":"assistant","time":{"created":100},"content":[
                {"type":"tool","name":"subagent","state":{"status":"completed",
                    "input":{"agent":"general","description":"Проверить"},"content":"итог"}}]}),
            &mut items,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(
            (items[0].kind.as_str(), items[0].sub.as_deref()),
            ("subagent", None)
        );
        assert_eq!(
            (items[1].kind.as_str(), items[1].text.as_str()),
            ("subagent_result", "итог")
        );

        // Фоновый вызов: его ответ приходит отдельным synthetic-сообщением, а
        // содержимое самого вызова — не итог.
        let mut items = Vec::new();
        convert(
            &json!({"id":"m3","type":"assistant","time":{"created":100},"content":[
                {"type":"tool","name":"subagent","state":{"status":"completed",
                    "input":{"agent":"general","background":true,"description":"В фоне"},
                    "metadata":{"sessionID":"ses_child"},"content":"запущен"}}]}),
            &mut items,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, "subagent");

        // Итог фонового подагента — synthetic-сообщение с обёрткой `<subagent>`.
        let mut items = Vec::new();
        convert(
            &json!({"type":"synthetic","time":{"created":2000},
                "metadata":{"source":"subagent","childID":"ses_child"},
                "text":"<subagent sessionID=\"ses_child\" state=\"completed\">итог</subagent>"}),
            &mut items,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(
            (
                items[0].kind.as_str(),
                items[0].text.as_str(),
                items[0].sub.as_deref()
            ),
            ("subagent_result", "итог", Some("ses_child"))
        );
    }

    #[test]
    fn tool_keeps_own_time() {
        // У вызова и результата свои отметки: по ним панель считает, сколько
        // шла команда, а не по времени всего сообщения.
        let mut items = Vec::new();
        convert(
            &json!({"id":"m1","type":"assistant","time":{"created":100,"completed":9000},"content":[
                {"type":"tool","name":"shell","state":{"status":"completed","input":{"command":"sleep 3"},
                    "content":[{"type":"text","text":"ok"}],"time":{"created":150,"completed":3150}}}
            ]}),
            &mut items,
        );
        let got: Vec<_> = items.iter().map(|i| (i.id.as_str(), i.ts)).collect();
        assert_eq!(got, [("m1:0", 150), ("m1:0:r", 3150)]);
        // Своих отметок нет: результат получает время конца шага, а без него —
        // просто неизвестен (0), и панель время команды не показывает.
        let mut items = Vec::new();
        convert(
            &json!({"id":"m2","type":"assistant","time":{"created":100,"completed":9000},"content":[
                {"type":"tool","name":"shell","state":{"status":"completed","input":{"command":"ls"},"content":"ok"}}
            ]}),
            &mut items,
        );
        let got: Vec<_> = items.iter().map(|i| (i.id.as_str(), i.ts)).collect();
        assert_eq!(got, [("m2:0", 100), ("m2:0:r", 9000)]);
    }

    fn step(input: u64, output: u64, reasoning: u64, cache_read: u64) -> Value {
        json!({"type":"assistant","time":{"created":1},
            "tokens":{"input":input,"output":output,"reasoning":reasoning,"cache":{"read":cache_read,"write":0}}})
    }

    #[test]
    fn turn_sums_steps_after_last_idle() {
        // Новые первыми: недописанный шаг, два завершённых, запрос, конец прошлого хода и его шаг.
        let msgs = vec![
            json!({"type":"assistant","time":{"created":9}}),
            step(100, 20, 5, 1000),
            step(90, 10, 0, 800),
            json!({"type":"user","time":{"created":1000},"text":"сделай"}),
            json!({"type":"idle","time":{"created":900},"outcome":"succeeded"}),
            step(5000, 999, 999, 5000),
        ];
        let turn = turn_from_messages(&msgs).usage.unwrap();
        assert_eq!(turn.started_at, 1000);
        // Контекст — по последнему завершённому шагу, выход — по всем шагам хода.
        assert_eq!(turn.input, 1100);
        assert_eq!(turn.output, 35);
    }

    #[test]
    fn turn_cost_counts_page_weight() {
        let oc = OpenCode::new(OpenCodeCfg::default());
        oc.note_turn_cost(1024, 3, false, Duration::from_millis(5));
        oc.note_turn_cost(2048, TURN_PAGE, true, Duration::from_millis(7));
        let c = oc.turn_cost.lock().unwrap();
        assert_eq!((c.calls, c.bytes, c.max_bytes), (2, 3072, 2048));
        assert_eq!((c.msgs, c.max_msgs), (3 + TURN_PAGE as u64, TURN_PAGE));
        assert_eq!((c.full, c.unknown), (1, 1));
        assert_eq!((c.millis, c.max_millis), (12, 7));
    }

    #[test]
    fn last_context_takes_the_newest_answer() {
        let msgs = vec![
            json!({"type":"user","time":{"created":9}}),
            step(100, 20, 5, 1000),
            step(90, 10, 0, 800),
        ];
        assert_eq!(last_context(&msgs), Some(1100));
        // Ответов ещё нет — контекста тоже.
        assert_eq!(last_context(&[json!({"type":"user"})]), None);
    }

    /// Счётчики сессии в списке кумулятивные: вход с кешем, выход с размышлением.
    #[test]
    fn session_total_comes_from_counters() {
        let total = total_from_session(&json!({"tokens":{"input":100,"output":40,"reasoning":10,"cache":{"read":500,"write":7}}}))
            .unwrap();
        assert_eq!((total.input, total.output), (607, 50));
        // Счётчиков нет — суммы нет, а не ноль.
        assert!(total_from_session(&json!({"title":"без ответов"})).is_none());
        assert!(total_from_session(&json!({"tokens":null})).is_none());
    }

    #[test]
    fn turn_keeps_start_when_user_writes_mid_turn() {
        let msgs = vec![
            step(10, 1, 0, 0),
            json!({"type":"user","time":{"created":3000},"text":"ещё"}),
            step(10, 2, 0, 0),
            json!({"type":"user","time":{"created":1000},"text":"раз"}),
            json!({"type":"idle","time":{"created":500}}),
        ];
        let turn = turn_from_messages(&msgs).usage.unwrap();
        assert_eq!(turn.started_at, 1000);
        assert_eq!(turn.output, 3);
    }

    #[test]
    fn turn_unknown_without_prompt_or_beyond_page() {
        // Ход только начался: запрос есть, завершённых шагов нет.
        let fresh = vec![
            json!({"type":"user","time":{"created":7}}),
            json!({"type":"idle","time":{"created":1}}),
        ];
        let read = turn_from_messages(&fresh);
        let turn = read.usage.unwrap();
        assert_eq!((turn.started_at, turn.input, turn.output), (7, 0, 0));
        assert!(!read.beyond_page);
        // Отметка конца хода есть, а запроса после неё нет.
        assert!(turn_from_messages(&[
            step(1, 1, 0, 0),
            json!({"type":"idle","time":{"created":1}})
        ])
        .usage
        .is_none());
        // Страница заполнена, и конца прошлого хода в ней не видно.
        let long: Vec<Value> = (0..TURN_PAGE).map(|_| step(1, 1, 0, 0)).collect();
        let read = turn_from_messages(&long);
        assert!(read.usage.is_none());
        assert!(read.beyond_page);
    }

    #[test]
    fn collects_live_window_reports() {
        let dir = std::env::temp_dir().join(format!("aipanel-windows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = crate::util::now_ms();
        let report = |pid: u32, sid: &str, updated: i64| {
            serde_json::json!({"pid": pid, "sessionID": sid, "updated": updated}).to_string()
        };
        std::fs::write(
            dir.join("live.json"),
            report(std::process::id(), "ses_live", now),
        )
        .unwrap();
        // Просроченный отчёт: окно молчит дольше минуты.
        std::fs::write(
            dir.join("stale.json"),
            report(std::process::id(), "ses_stale", now - 120_000),
        )
        .unwrap();
        // Отчёт убитого процесса.
        std::fs::write(
            dir.join("dead.json"),
            report(4_294_967_295, "ses_dead", now),
        )
        .unwrap();
        std::fs::write(dir.join("not-a-report.txt"), "{}").unwrap();

        let mut out = HashSet::new();
        collect_windowed(&dir, now, &mut out);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(out.into_iter().collect::<Vec<_>>(), ["ses_live"]);
    }

    #[test]
    fn marks_accepted_but_not_running_session() {
        // Ход принят в 200, простой был в 100: сессия занята, но не выполняется.
        let accepted = serde_json::json!({"busy": 200, "idle": 100});
        assert_eq!(
            session_status(false, Some(false), true, true, &accepted),
            "stalled"
        );
        assert_eq!(
            session_status(false, Some(true), true, true, &accepted),
            "busy"
        );
        assert_eq!(
            session_status(true, Some(false), true, true, &accepted),
            "waiting"
        );
        // Списка активных сессий нет: принятая считается занятой, а не зависшей —
        // она может работать, и объявлять её зависшей нечем.
        assert_eq!(session_status(false, None, true, true, &accepted), "busy");
        // Ход завершён: простой новее занятости.
        let finished = serde_json::json!({"busy": 100, "idle": 200});
        assert_eq!(
            session_status(false, Some(false), true, true, &finished),
            "idle"
        );
        assert_eq!(
            session_status(false, Some(false), false, true, &finished),
            "ready"
        );
        assert_eq!(session_status(false, None, false, true, &finished), "ready");
        // Без окон «не активна» не бывает: свободная сессия готова принять сообщение.
        assert_eq!(
            session_status(false, Some(false), false, false, &finished),
            "idle"
        );
        assert_eq!(
            session_status(true, Some(true), false, false, &accepted),
            "waiting"
        );
        assert_eq!(
            session_status(false, Some(true), false, false, &accepted),
            "busy"
        );
        assert_eq!(
            session_status(false, Some(false), false, false, &accepted),
            "stalled"
        );
    }

    #[test]
    fn reads_pending_request_sessions() {
        // Список запросов opencode: берём сессии, у которых есть неотвеченный
        // запрос; записи без sessionID пропускаются.
        let v = json!({
            "location": {"directory": "D:\\Projects\\demo"},
            "data": [
                {"id": "per_1", "sessionID": "ses_a"},
                {"id": "frm_2", "sessionID": "ses_b"},
                {"id": "per_3"},
            ],
        });
        assert_eq!(
            prompt_session_ids(&v).collect::<Vec<_>>(),
            ["ses_a", "ses_b"]
        );
        // Пустой список и ответ без данных — не ошибка, просто никто не ждёт.
        assert_eq!(prompt_session_ids(&json!({"data": []})).count(), 0);
        assert_eq!(prompt_session_ids(&json!({})).count(), 0);
    }

    #[test]
    fn prompt_owners_include_subagent_sessions() {
        let sessions = json!({"data": [
            {"id": "root", "title": "Основная"},
            {"id": "c1", "parentID": "root", "title": "Найти причину", "agent": "explore"},
            {"id": "c2", "parentID": "c1", "title": "", "agent": "general"},
            {"id": "other", "parentID": "root2", "title": "Чужой", "agent": "build"},
        ]});
        let owners = prompt_owners(&sessions, "root");
        assert_eq!(owners.get("root"), Some(&None));
        assert_eq!(
            owners.get("c1"),
            Some(&Some("explore: Найти причину".to_owned()))
        );
        assert_eq!(owners.get("c2"), Some(&Some("general: c2".to_owned())));
        assert!(!owners.contains_key("other"));
    }

    #[test]
    fn prompt_list_shows_subagent_requests() {
        let sessions = json!({"data": [
            {"id": "root", "title": "Основная"},
            {"id": "child", "parentID": "root", "title": "Найти причину", "agent": "explore"},
            {"id": "foreign", "parentID": "other", "title": "Чужая"},
        ]});
        let owners = prompt_owners(&sessions, "root");
        let perms = json!({"data": [
            {"id": "per_root", "sessionID": "root", "action": "read", "resources": ["a"]},
            {"id": "per_child", "sessionID": "child", "action": "read", "resources": ["b"]},
            {"id": "per_foreign", "sessionID": "foreign", "action": "read", "resources": ["c"]},
            {"id": "per_unknown", "action": "read", "resources": ["d"]},
        ]});
        let forms = json!({"data": [
            {"id": "frm_child", "sessionID": "child", "title": "Вопрос",
             "fields": [{"key": "q0", "type": "string", "title": "Как?"}]},
        ]});
        let prompts = prompt_list(&perms, &forms, Some(&owners));
        let got: Vec<_> = prompts
            .iter()
            .map(|p| (p.id.as_str(), p.title.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("per_root", "opencode просит разрешение"),
                (
                    "per_child",
                    "opencode просит разрешение (подагент: explore: Найти причину)"
                ),
                (
                    "frm_child",
                    "Вопрос (подагент: explore: Найти причину)"
                ),
            ]
        );
        // Запрос по одной сессии (каталог неизвестен) берём без фильтра.
        let local = prompt_list(
            &json!({"data": [{"id": "per_local", "action": "read", "resources": ["x"]}]}),
            &json!({"data": []}),
            None,
        );
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].id, "per_local");
    }

    #[test]
    fn waiting_spreads_to_parent_sessions() {
        let sessions = json!({"data": [
            {"id": "root"},
            {"id": "child", "parentID": "root"},
            {"id": "grand", "parentID": "child"},
            {"id": "other", "parentID": "other_root"},
        ]});
        let waiting: HashSet<String> = ["grand".to_owned()].into_iter().collect();
        let got = waiting_with_parents(&sessions, &waiting);
        assert!(got.contains("grand"));
        assert!(got.contains("child"));
        assert!(got.contains("root"));
        assert!(!got.contains("other"));
    }

    #[test]
    fn converts_edits_to_diffs() {
        let mut items = Vec::new();
        convert(
            &json!({"id":"m4","type":"assistant","time":{"created":8},"content":[
                {"type":"tool","name":"edit","state":{"status":"completed",
                    "input":{"path":"C:\\p\\a.rs","oldString":"old","newString":"new"},
                    "metadata":{"files":[{"file":"C:/p/a.rs","patch":"--- a/C:/p/a.rs\n+++ b/C:/p/a.rs\n@@ -1 +1 @@\n-old\n+new\n"}]}}},
                {"type":"tool","name":"write","state":{"status":"completed",
                    "input":{"path":"C:\\p\\b.txt","content":"x\ny"},
                    "metadata":{"truncated":false}}}
            ]}),
            &mut items,
        );
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.id.as_str(), i.kind.as_str(), i.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("m4:0", "tool_use", "C:\\p\\a.rs"),
                (
                    "m4:0:diff0",
                    "diff",
                    "--- a/C:/p/a.rs\n+++ b/C:/p/a.rs\n@@ -1 +1 @@\n-old\n+new\n"
                ),
                ("m4:1", "tool_use", "C:\\p\\b.txt"),
                (
                    "m4:1:diff",
                    "diff",
                    "--- /dev/null\n+++ b/C:/p/b.txt\n@@ -0,0 +1,2 @@\n+x\n+y\n"
                ),
            ]
        );
    }

    #[test]
    fn streams_reasoning_and_text() {
        let mut feed = Feed::default();
        let ev = |ty: &str, delta: &str| {
            json!({"type": ty, "created": 10, "data": {
                "sessionID": "s", "assistantMessageID": "m", "ordinal": 0, "delta": delta
            }})
        };
        let a = feed.event(&ev("session.reasoning.delta", "раз ")).unwrap();
        assert_eq!(a.id, "m:reasoning:0");
        assert_eq!(a.kind, "thinking");
        assert_eq!(a.text, "раз ");
        let b = feed.event(&ev("session.reasoning.delta", "два")).unwrap();
        assert_eq!(b.text, "раз два");
        // Пустая дельта не меняет текст — повторно не отправляется.
        assert!(feed.event(&ev("session.reasoning.delta", "")).is_none());

        let end = json!({"type":"session.reasoning.ended","created":12,"data":{
            "sessionID":"s","assistantMessageID":"m","ordinal":0,"text":"итог"
        }});
        let c = feed.event(&end).unwrap();
        assert_eq!(c.text, "итог");
        assert!(!feed.reasoning.contains_key(&("m".to_owned(), 0)));

        // Текст — отдельный вид, ordinal считается внутри своего вида.
        let t = feed.event(&ev("session.text.delta", "ответ")).unwrap();
        assert_eq!(t.id, "m:text:0");
        assert_eq!(t.kind, "text");
        assert_eq!(t.text, "ответ");
    }

    /// Поток подключился посреди хода: кусков размышления мы не видели, а
    /// пришёл один конец. Отдавать его здесь нельзя — он встал бы после уже
    /// показанного ответа. Место части знает опрос, он её и пришлёт.
    #[test]
    fn unseen_part_waits_for_the_poll() {
        let mut feed = Feed::default();
        let end = |text: &str| {
            json!({"type":"session.reasoning.ended","created":12,"data":{
                "sessionID":"s","assistantMessageID":"m","ordinal":0,"text":text
            }})
        };
        assert!(feed.event(&end("итог")).is_none());
        // Кусок уже показан: конец дописывает его целиком, как и прежде.
        let delta = json!({"type":"session.reasoning.delta","created":10,"data":{
            "sessionID":"s","assistantMessageID":"m","ordinal":0,"delta":"ит"
        }});
        assert_eq!(feed.event(&delta).unwrap().text, "ит");
        assert_eq!(feed.event(&end("итог")).unwrap().text, "итог");
    }

    #[test]
    fn links_items_to_place_late_parts() {
        let mut items: Vec<Item> = ["m:0", "m:reasoning:0", "m:text:0"]
            .iter()
            .map(|id| Item {
                id: (*id).to_owned(),
                ts: 0,
                role: "assistant".into(),
                kind: "text".into(),
                text: String::new(),
                tool: None,
                sub: None,
                after: None,
            })
            .collect();
        link_after(&mut items);
        let got: Vec<_> = items.iter().map(|i| i.after.as_deref()).collect();
        assert_eq!(got, [None, Some("m:0"), Some("m:reasoning:0")]);
    }

    /// Опрос узнал место уже показанной части позже потока: смена `after`
    /// должна дойти до панели, даже если текст не изменился.
    #[test]
    fn changed_when_place_becomes_known() {
        let mut feed = Feed::default();
        let mut item = Item {
            id: "m:reasoning:0".into(),
            ts: 0,
            role: "assistant".into(),
            kind: "thinking".into(),
            text: "итог".into(),
            tool: None,
            sub: None,
            after: None,
        };
        assert!(feed.changed(&item));
        item.after = Some("m:0".into());
        assert!(feed.changed(&item));
        assert!(!feed.changed(&item));
    }

    #[test]
    fn reads_queue_from_prompt_response() {
        let v = json!({"data":{
            "id":"msg_1","type":"user","delivery":"steer","time":{"created":5},
            "payload":{"text":"привет"}
        }});
        let item = queued_from_prompt(&v, "запасной").unwrap();
        assert_eq!(item.id, "queue:msg_1");
        assert_eq!(item.kind, "queued");
        assert_eq!(item.text, "привет");
        assert_eq!(item.ts, 5);
        assert!(queued_from_prompt(&json!({}), "x").is_none());
    }

    #[test]
    fn converts_queue() {
        let inbox = json!({"data":[
            {"id":"q1","type":"user","time":{"created":5},"payload":{"text":"раз"}},
            {"id":"q2","type":"user","time":{"created":6},"payload":{"text":"два"}},
            {"id":"q3","type":"assistant","time":{"created":7},"payload":{}},
            {"id":"q4","type":"user","time":{"created":8},"payload":{"text":"  "}},
        ]});
        let mut delivered = HashSet::new();
        delivered.insert(text_hash("раз"));
        let items = queued_items(&inbox, &delivered);
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.id.as_str(), i.kind.as_str(), i.text.as_str()))
            .collect();
        assert_eq!(got, [("queue:q2", "queued", "два")]);
    }

    #[test]
    fn converts_permission_request() {
        let p = permission_prompt(&json!({
            "id":"per_1", "sessionID":"s", "action":"read",
            "resources":["C:\\p\\.env"], "save":["*.env"]
        }))
        .unwrap();
        assert_eq!(p.id, "per_1");
        assert_eq!(p.kind, "permission");
        assert_eq!(p.text, "Прочитать файл: C:\\p\\.env");
        assert_eq!(p.save, ["*.env"]);
        assert!(p.fields.is_empty());
        // Несколько ресурсов — списком.
        let p = permission_prompt(&json!({"id":"per_2","action":"bash","resources":["a","b"]}))
            .unwrap();
        assert_eq!(p.text, "Выполнить команду:\n• a\n• b");
        assert!(p.save.is_empty());
    }

    #[test]
    fn converts_form_with_options() {
        let f = form_prompt(&json!({
            "id":"frm_1", "sessionID":"s", "title":"Выберите вариант",
            "fields":[
                {"key":"q0","type":"string","title":"Какой?","required":true,"custom":true,
                 "default":"A","options":[{"value":"A","label":"Вариант A","description":"первый"},
                                          {"value":"B","label":"Вариант B"}]},
                {"key":"q1","type":"multiselect","title":"Несколько","options":[
                    {"value":"x","label":"X"}],"minItems":1},
                {"key":"q2","type":"boolean","title":"Согласны?","default":false},
                {"key":"q3","type":"string","title":"Зависимое",
                 "when":[{"key":"q0","op":"eq","value":"B"}]},
                {"key":"q4","type":"unknown","title":"Неизвестное поле"}
            ]
        }))
        .unwrap();
        assert_eq!(f.kind, "form");
        assert_eq!(f.title, "Выберите вариант");
        let keys: Vec<_> = f.fields.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys, ["q0", "q1", "q2", "q3"]);
        let q0 = &f.fields[0];
        assert_eq!(q0.kind, "string");
        assert!(q0.required && q0.custom);
        assert_eq!(q0.default, Some(json!("A")));
        assert_eq!(q0.options[0].label, "Вариант A");
        assert_eq!(q0.options[0].description, "первый");
        assert_eq!(f.fields[1].min_items, Some(1));
        assert_eq!(f.fields[2].default, Some(json!(false)));
        assert_eq!(f.fields[3].when[0].key, "q0");
        assert_eq!(f.fields[3].when[0].op, "eq");
    }

    #[test]
    fn ignores_empty_forms() {
        let f = form_prompt(&json!({
            "id":"frm_2", "fields":[{"key":"q0","type":"unknown"}]
        }));
        assert!(f.is_none());
        assert!(form_prompt(&json!({"id":"frm_3","fields":[]})).is_none());
    }

    #[test]
    fn merges_commands_and_skills() {
        // Команды приходят из `/api/command`, навыки — из `/api/skill`; в панели
        // это один список, но навык подставляется упоминанием `@id`.
        let mut out = command_list(&json!({"data": [
            {"name": "init", "description": "guided setup"},
            {"name": "", "description": "мусор"},
        ]}));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "init");
        assert!(!out[0].mention);

        append_skills(
            &mut out,
            &json!({"data": [
                {"id": "daily-report", "name": "Отчёт", "description": "собрать отчёт"},
                {"id": "init", "name": "дубль", "description": ""},
                {"id": "", "description": "мусор"},
            ]}),
        );
        let names: Vec<_> = out.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["init", "daily-report"]);
        assert!(out[1].mention);
        assert_eq!(out[1].description, "собрать отчёт");
    }

    #[test]
    fn page_query_drops_order_with_cursor() {
        // Порядок и курсор вместе opencode не принимает (400, InvalidCursorError):
        // направление задаёт первая страница, курсор лишь продолжает её.
        assert_eq!(
            page_query("100", "asc", None),
            [("limit", "100"), ("order", "asc")]
        );
        assert_eq!(
            page_query("100", "asc", Some("cur")),
            [("limit", "100"), ("cursor", "cur")]
        );
    }

    #[test]
    fn pages_older_messages() {
        // Страница приходит новыми сообщениями вперёд, а в ленту идёт обратный
        // порядок. Неполная страница — последняя: дальше ранних нет.
        let v = json!({
            "data": [
                {"id":"m3","type":"user","time":{"created":30},"text":"третий"},
                {"id":"m2","type":"assistant","time":{"created":20},"content":[{"type":"text","text":"ответ"}]},
                {"id":"m1","type":"user","time":{"created":10},"text":"первый"},
            ],
            "cursor": {"next": "cur", "previous": null},
        });
        let (items, more) = older_page(&v, PAGE);
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.id.as_str(), i.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("m1:0", "первый"),
                ("m2:text:0", "ответ"),
                ("m3:0", "третий")
            ]
        );
        assert!(!more, "страница короче предела — ранних больше нет");

        // Полная страница: opencode мог отдать ровно столько, сколько просили.
        let full: Vec<Value> = (0..PAGE)
            .map(|i| json!({"id":format!("m{i}"),"type":"user","time":{"created":i},"text":"x"}))
            .collect();
        assert!(older_page(&json!({"data": full, "cursor": {"next": "cur"}}), PAGE).1);
        // Телефон просит меньше: полная для него страница — сорок, не сто.
        assert!(older_page(&json!({"data": full[..40], "cursor": {"next": "cur"}}), 40).1);

        // Курсор есть, а страница пустая: это конец переписки.
        assert!(!older_page(&json!({"data": [], "cursor": {"next": "cur"}}), PAGE).1);
        // Старый opencode курсоров не знает — догрузку не предлагаем.
        assert!(!older_page(&json!({"data": []}), PAGE).1);
    }

    /// Длинный текст приходит в ленту целиком: его показывает блок с прокруткой,
    /// обрезки по пределу больше нет — ни у сообщений, ни у вывода инструментов,
    /// ни у итогов подагентов.
    #[test]
    fn long_feed_text_is_not_cut() {
        let long = format!("{}конец", "слово ".repeat(6_000));
        let mut items = Vec::new();
        convert(
            &json!({"id":"m1","type":"assistant","time":{"created":1,"completed":2},
            "content":[
                {"type":"text","text": &long},
                {"type":"tool","name":"bash","state":{"status":"completed",
                    "input":{"command":"printenv"},
                    "content":[{"type":"text","text": &long}],
                    "time":{"start":1,"end":2}}}
            ]}),
            &mut items,
        );
        let kinds: Vec<_> = items.iter().map(|i| i.kind.as_str()).collect();
        assert_eq!(kinds, ["text", "tool_use", "tool_result"]);
        assert_eq!(items[0].text, long, "сообщение целиком");
        assert_eq!(items[2].text, long, "результат целиком");

        // Итог фонового подагента — synthetic-сообщение, а не часть ответа.
        items.clear();
        convert(
            &json!({"id":"m2","type":"synthetic","time":{"created":3},
                "text": format!("<subagent id=\"c1\">\n{long}\n</subagent>"),
                "metadata":{"source":"subagent","childID":"c1"}}),
            &mut items,
        );
        assert_eq!(items[0].kind, "subagent_result");
        assert_eq!(items[0].text, long);
    }
}
