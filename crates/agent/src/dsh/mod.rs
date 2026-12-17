//! Сессии DeepSeek Harness (DSH): лента и список читаются из `$DSH_HOME`,
//! сообщения и разрешения идут через `dsh --profile sdk` по JSON-RPC stdio.

mod parse;
mod rpc;

use std::{
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    env, fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant, SystemTime},
};

use aipanel_proto::{
    AgentMsg, Item, ModelInfo, Prompt, PromptField, PromptOption, SearchHit, SessionInfo,
    MAX_SEARCH_HITS, MAX_SEARCH_TEXT,
};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc::UnboundedSender, Mutex as AsyncMutex};

use crate::{
    backend::{Backend, Fut},
    config::DshCfg,
    handoff,
    util::{self, basename, now_ms, truncate},
};

use parse::{Parsed, Settings};

const PAGE_ITEMS: usize = 200;
const OLDER_ITEMS: usize = 100;
const START_TIMEOUT: Duration = Duration::from_secs(120);
const APPROVAL_TTL: Duration = Duration::from_secs(600);
const SEARCH_SESSIONS: usize = 30;
const SEARCH_DEADLINE: Duration = Duration::from_secs(15);
const POLL_ACTIVE: Duration = Duration::from_millis(500);
const POLL_IDLE: Duration = Duration::from_millis(1200);
const OPEN_TURN_RECENT_MS: i64 = 90_000;

struct Known {
    cwd: String,
    title: String,
    model: String,
    created_at: i64,
    from: Option<String>,
}

struct Pending {
    rpc: Weak<rpc::Rpc>,
    raw_id: Value,
    session: String,
    prompt: Prompt,
    params: Value,
    question_request: Option<String>,
}

struct Cached {
    len: u64,
    mtime: Option<SystemTime>,
    parsed: Arc<Parsed>,
}

#[derive(Default)]
struct State {
    known: HashMap<String, Known>,
    /// Выбранная в панели модель сессии (`провайдер/модель`).
    models: HashMap<String, String>,
    /// Самый старый показанный элемент ленты: с него начинается догрузка.
    older: HashMap<String, String>,
    live_status: HashMap<String, String>,
    requests: HashMap<String, Pending>,
    next_prompt: u64,
    by_question: HashMap<String, String>,
    cache: HashMap<PathBuf, Cached>,
    paths: HashMap<String, PathBuf>,
    logged: Option<String>,
}

#[derive(Clone)]
struct FeedEvent {
    session: String,
    method: String,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct RouteKey {
    cwd: String,
    provider: String,
    model: String,
    effort: Option<String>,
}

struct Runtime {
    rpc: Arc<rpc::Rpc>,
    key: RouteKey,
    open: Arc<Mutex<HashSet<String>>>,
}

struct ScanState {
    live: HashMap<String, String>,
    waiting: HashSet<String>,
    overrides: HashMap<String, String>,
    known: Vec<(String, Known)>,
}

pub struct Dsh {
    cfg: DshCfg,
    st: Arc<Mutex<State>>,
    rpcs: AsyncMutex<HashMap<RouteKey, Arc<Runtime>>>,
    events: broadcast::Sender<FeedEvent>,
    search_gen: AtomicU64,
    bin: String,
    /// Программа DSH найдена на этой машине.
    installed: bool,
    home: PathBuf,
}

impl Dsh {
    pub fn new(cfg: DshCfg) -> Self {
        let home = cfg
            .home
            .clone()
            .unwrap_or_else(|| util::home_dir().join(".dsh"));
        let bin = resolve_bin(&cfg.bin);
        let installed = find_bin(&cfg.bin).is_some();
        let (events, _) = broadcast::channel(4096);
        Self {
            cfg,
            st: Arc::new(Mutex::new(State::default())),
            rpcs: AsyncMutex::new(HashMap::new()),
            events,
            search_gen: AtomicU64::new(0),
            bin,
            installed,
            home,
        }
    }

    fn settings(&self) -> Settings {
        parse::load_settings(&self.home, &self.cfg.profile)
    }

    fn note_error(&self, e: &str) {
        let mut st = self.st.lock().unwrap();
        if st.logged.as_deref() != Some(e) {
            util::log(&format!("dsh: {e}"));
            st.logged = Some(e.to_owned());
        }
    }

    fn read_parsed(&self, path: &Path) -> Result<Arc<Parsed>, String> {
        let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let len = meta.len();
        let mtime = meta.modified().ok();
        {
            let st = self.st.lock().unwrap();
            if let Some(cached) = st.cache.get(path) {
                if cached.len == len && cached.mtime == mtime {
                    return Ok(Arc::clone(&cached.parsed));
                }
            }
        }
        let parsed = Arc::new(parse::parse_session(path)?);
        {
            let mut st = self.st.lock().unwrap();
            st.cache.insert(
                path.to_path_buf(),
                Cached {
                    len,
                    mtime,
                    parsed: Arc::clone(&parsed),
                },
            );
        }
        Ok(parsed)
    }

    fn session_parsed(&self, id: &str) -> Option<Arc<Parsed>> {
        let path = {
            let st = self.st.lock().unwrap();
            st.paths.get(id).cloned()
        };
        let path = match path {
            Some(path) if path.is_file() => Some(path),
            _ => parse::find_session_file(&self.home, id),
        }?;
        match self.read_parsed(&path) {
            Ok(parsed) => {
                let mut st = self.st.lock().unwrap();
                st.paths.insert(id.to_owned(), path);
                Some(parsed)
            }
            Err(e) => {
                self.note_error(&e);
                None
            }
        }
    }

    fn collect_parsed(&self) -> Vec<Arc<Parsed>> {
        let mut paths = HashMap::new();
        let mut out = Vec::new();
        for dir in parse::session_dirs(&self.home) {
            let Some(file) = parse::session_file(&dir) else {
                continue;
            };
            let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            match self.read_parsed(&file) {
                Ok(parsed) => {
                    paths.insert(parsed.id.clone(), file);
                    out.push(parsed);
                }
                Err(e) => {
                    if name.is_empty() {
                        continue;
                    }
                    self.note_error(&e);
                }
            }
        }
        {
            let mut st = self.st.lock().unwrap();
            let valid: HashSet<PathBuf> = paths.values().cloned().collect();
            st.cache.retain(|p, _| valid.contains(p));
            st.paths = paths;
        }
        out
    }

    fn prompts_for(&self, id: &str) -> Vec<Prompt> {
        let st = self.st.lock().unwrap();
        let mut out: Vec<Prompt> = st
            .requests
            .values()
            .filter(|p| p.session == id)
            .map(|p| p.prompt.clone())
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    async fn runtime_for(&self, cwd: &str, route: &RouteKey) -> Result<Arc<Runtime>, String> {
        let init_cwd = if Path::new(cwd).is_dir() {
            cwd.to_owned()
        } else {
            self.home.to_string_lossy().into_owned()
        };
        let key = RouteKey {
            cwd: init_cwd.clone(),
            provider: route.provider.clone(),
            model: route.model.clone(),
            effort: route.effort.clone(),
        };
        let mut map = self.rpcs.lock().await;
        if let Some(runtime) = map.get(&key) {
            if runtime.rpc.alive() {
                return Ok(Arc::clone(runtime));
            }
            map.remove(&key);
        }
        let args = vec![
            "--profile".to_owned(),
            self.cfg.sdk_profile.clone(),
        ];
        let rpc = rpc::Rpc::start(&self.bin, &args, Some(&self.home))?;
        let mut init = json!({
            "cwd": init_cwd,
            "provider": key.provider,
            "model": key.model,
            "approvalRequests": true,
            "capabilities": { "userQuestions": true },
        });
        if let Some(effort) = &key.effort {
            init["reasoningEffort"] = json!(effort);
        }
        if let Err(e) = rpc.request("initialize", init, START_TIMEOUT).await {
            rpc.shutdown();
            return Err(format!("DSH SDK не инициализировался: {e}"));
        }
        let open = Arc::new(Mutex::new(HashSet::new()));
        spawn_handler(
            Arc::clone(&rpc),
            Arc::clone(&open),
            Arc::clone(&self.st),
            self.events.clone(),
        );
        let runtime = Arc::new(Runtime {
            rpc,
            key: key.clone(),
            open,
        });
        map.insert(key, Arc::clone(&runtime));
        Ok(runtime)
    }

    fn parse_model(settings: &Settings, value: &str) -> (String, String) {
        let value = value.trim();
        if let Some((provider, model)) = value.split_once('/') {
            if !provider.is_empty() && !model.is_empty() {
                return (provider.to_owned(), model.to_owned());
            }
        }
        if !value.is_empty() {
            return (settings.provider.clone(), value.to_owned());
        }
        (settings.provider.clone(), settings.model.clone())
    }

    fn session_route(&self, id: &str, parsed: Option<&Parsed>) -> RouteKey {
        let settings = self.settings();
        let chosen = {
            let st = self.st.lock().unwrap();
            st.models.get(id).cloned()
        };
        let default_route = format!("{}/{}", settings.provider, settings.model);
        if let Some(chosen) = chosen {
            let (provider, model) = Self::parse_model(&settings, &chosen);
            let effort = if parsed.is_some_and(|p| p.provider == provider && p.model == model) {
                parsed.and_then(|p| p.effort.clone())
            } else if format!("{provider}/{model}") == default_route {
                settings.effort.clone()
            } else {
                None
            };
            return RouteKey {
                cwd: parsed.map(|p| p.cwd.clone()).unwrap_or_default(),
                provider,
                model,
                effort,
            };
        }
        if let Some(parsed) = parsed.filter(|p| !p.provider.is_empty() && !p.model.is_empty()) {
            return RouteKey {
                cwd: parsed.cwd.clone(),
                provider: parsed.provider.clone(),
                model: parsed.model.clone(),
                effort: parsed.effort.clone(),
            };
        }
        RouteKey {
            cwd: parsed.map(|p| p.cwd.clone()).unwrap_or_default(),
            provider: settings.provider,
            model: settings.model,
            effort: settings.effort,
        }
    }

    fn live_busy(&self, id: &str) -> bool {
        let st = self.st.lock().unwrap();
        st.requests.values().any(|p| p.session == id)
            || matches!(
                st.live_status.get(id).map(String::as_str),
                Some("busy" | "running" | "waiting")
            )
    }

    pub async fn send(&self, id: &str, text: &str) -> Result<(), String> {
        if !self.cfg.enabled {
            return Err("DSH выключен в [dsh] agent.toml".into());
        }
        let parsed = self.session_parsed(id);
        let cwd = parsed
            .as_ref()
            .map(|p| p.cwd.clone())
            .or_else(|| {
                let st = self.st.lock().unwrap();
                st.known.get(id).map(|k| k.cwd.clone())
            })
            .filter(|c| !c.is_empty())
            .ok_or("каталог сессии DSH неизвестен")?;
        let route = self.session_route(id, parsed.as_deref());
        let runtime = self.runtime_for(&cwd, &route).await?;
        let open = {
            let open = runtime.open.lock().unwrap();
            open.contains(id)
        };
        if !open {
            if parsed.is_some() {
                runtime
                    .rpc
                    .request(
                        "session/resume",
                        json!({ "sessionId": id }),
                        START_TIMEOUT,
                    )
                    .await
                    .map_err(explain)?;
            }
            runtime.open.lock().unwrap().insert(id.to_owned());
        }
        let params = json!({
            "sessionId": id,
            "contentBlocks": [{ "type": "text", "text": text }],
        });
        runtime
            .rpc
            .request("session/query", params, START_TIMEOUT)
            .await
            .map_err(explain)?;
        {
            let mut st = self.st.lock().unwrap();
            st.live_status.insert(id.to_owned(), "busy".into());
        }
        let _ = self.events.send(FeedEvent {
            session: id.to_owned(),
            method: "status".into(),
        });
        Ok(())
    }

    pub fn scan(&self) -> Vec<SessionInfo> {
        let now = now_ms();
        let parsed_list = self.collect_parsed();
        let snapshot = {
            let st = self.st.lock().unwrap();
            ScanState {
                live: st.live_status.clone(),
                waiting: st.requests.values().map(|p| p.session.clone()).collect(),
                overrides: st.models.clone(),
                known: st
                    .known
                    .iter()
                    .map(|(id, k)| {
                        (
                            id.clone(),
                            Known {
                                cwd: k.cwd.clone(),
                                title: k.title.clone(),
                                model: k.model.clone(),
                                created_at: k.created_at,
                                from: k.from.clone(),
                            },
                        )
                    })
                    .collect(),
            }
        };
        let ScanState {
            live,
            waiting,
            overrides,
            known,
        } = snapshot;
        let mut out = Vec::new();
        let mut listed = HashSet::new();
        for parsed in &parsed_list {
            if parsed.is_subagent || parsed.id.is_empty() {
                continue;
            }
            listed.insert(parsed.id.clone());
            let model = overrides.get(&parsed.id).cloned().unwrap_or_else(|| {
                if parsed.provider.is_empty() {
                    parsed.model.clone()
                } else if parsed.model.is_empty() {
                    parsed.provider.clone()
                } else {
                    format!("{}/{}", parsed.provider, parsed.model)
                }
            });
            let status = if waiting.contains(&parsed.id) {
                "waiting".to_owned()
            } else if let Some(s) = live.get(&parsed.id) {
                s.clone()
            } else if parsed.has_open_turn
                && now.saturating_sub(parsed.updated_at) < OPEN_TURN_RECENT_MS
            {
                "busy".to_owned()
            } else {
                "idle".to_owned()
            };
            out.push(SessionInfo {
                key: format!("dsh:{}", parsed.id),
                tool: "dsh".into(),
                title: truncate(&parsed.title, 200),
                cwd: parsed.cwd.clone(),
                status,
                live: false,
                updated_at: parsed.updated_at,
                delivery: "api".into(),
                model,
                turn: parsed.turn.clone(),
                total: parsed.total,
                repo: None,
                parent: parsed.parent.as_ref().map(|p| format!("dsh:{p}")),
                fork_at: parsed.fork_at,
            });
        }
        for (id, k) in known {
            if listed.contains(&id) {
                continue;
            }
            let model = overrides.get(&id).cloned().unwrap_or(k.model);
            out.push(SessionInfo {
                key: format!("dsh:{id}"),
                tool: "dsh".into(),
                title: k.title,
                cwd: k.cwd,
                status: if waiting.contains(&id) {
                    "waiting".into()
                } else {
                    "idle".into()
                },
                live: false,
                updated_at: k.created_at,
                delivery: "api".into(),
                model,
                turn: None,
                total: None,
                repo: None,
                parent: k.from.as_ref().map(|p| format!("dsh:{p}")),
                fork_at: None,
            });
        }
        {
            let mut st = self.st.lock().unwrap();
            st.known.retain(|id, _| !listed.contains(id));
        }
        out.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
        out.truncate(self.cfg.max_sessions);
        out
    }

    pub async fn watch(
        &self,
        key: String,
        id: String,
        page: usize,
        out: UnboundedSender<AgentMsg>,
    ) {
        let mut feed = WatchFeed::default();
        let mut prompts_sig: Option<u64> = None;
        let mut events = self.events.subscribe();
        let mut reset_sent = false;
        let limit = if page == 0 { PAGE_ITEMS } else { page.max(1) };
        loop {
            let parsed = self.session_parsed(&id);
            let items: &[Item] = parsed.as_ref().map_or(&[], |p| p.items.as_slice());
            let busy = parsed.as_ref().is_some_and(|p| {
                p.has_open_turn
                    && now_ms().saturating_sub(p.updated_at) < OPEN_TURN_RECENT_MS
            }) || self.live_busy(&id);
            let first = !feed.loaded;
            let (changed, more, oldest) = feed.read(items, limit);
            if first && !items.is_empty() {
                let mut st = self.st.lock().unwrap();
                match &oldest {
                    Some(oldest) => {
                        st.older.insert(id.clone(), oldest.clone());
                    }
                    None => {
                        st.older.remove(&id);
                    }
                }
            }
            if !reset_sent {
                reset_sent = true;
                let _ = out.send(history(
                    &key,
                    changed,
                    true,
                    more,
                    page,
                ));
            } else if first && !items.is_empty() {
                // Первая страница пришла после пустого stub-состояния: сбрасываем ленту.
                let _ = out.send(history(&key, changed, true, more, page));
            } else if !changed.is_empty() {
                let _ = out.send(history(&key, changed, false, false, 0));
            }
            let prompts = self.prompts_for(&id);
            let has_prompts = !prompts.is_empty();
            let sig = prompts_hash(&prompts);
            if prompts_sig != Some(sig) {
                if prompts_sig.is_some() || has_prompts {
                    let _ = out.send(AgentMsg::Prompts {
                        session: key.clone(),
                        prompts,
                    });
                }
                prompts_sig = Some(sig);
            }
            let delay = if busy || has_prompts {
                POLL_ACTIVE
            } else {
                POLL_IDLE
            };
            tokio::select! {
                event = events.recv() => {
                    match event {
                        Ok(event) => {
                            if event.session != id {
                                continue;
                            }
                            if event.method == "session.event" {
                                // DSH пишет события на диск пачками до 200 мс; даём
                                // им лечь и читаем ленту из файла, чтобы порядок
                                // элементов всегда совпадал с логом.
                                tokio::time::sleep(Duration::from_millis(250)).await;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => return,
                    }
                }
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    pub fn older(&self, id: &str, page: usize) -> (Vec<Item>, bool) {
        let Some(parsed) = self.session_parsed(id) else {
            return (Vec::new(), false);
        };
        let anchor = {
            let st = self.st.lock().unwrap();
            st.older.get(id).cloned()
        };
        let Some(anchor) = anchor else {
            return (Vec::new(), false);
        };
        let Some(pos) = parsed.items.iter().position(|i| i.id == anchor) else {
            return (Vec::new(), false);
        };
        let count = if page == 0 {
            OLDER_ITEMS
        } else {
            (OLDER_ITEMS / 2).max(1)
        };
        let start = pos.saturating_sub(count);
        let items = parsed.items[start..pos].to_vec();
        let more = start > 0;
        if let Some(oldest) = parsed.items.get(start) {
            let mut st = self.st.lock().unwrap();
            st.older.insert(id.to_owned(), oldest.id.clone());
        }
        (items, more)
    }

    pub async fn set_model(&self, id: &str, provider: &str, model: &str) -> Result<(), String> {
        let settings = self.settings();
        let provider = provider.trim();
        let model = model.trim();
        if model.is_empty() && provider.is_empty() {
            return Err("пустая модель".into());
        }
        let (provider, model) = if let Some((p, m)) = model.split_once('/') {
            if provider.is_empty() {
                (p.to_owned(), m.to_owned())
            } else {
                (provider.to_owned(), model.to_owned())
            }
        } else if provider.is_empty() {
            (settings.provider.clone(), model.to_owned())
        } else {
            (provider.to_owned(), model.to_owned())
        };
        if model.is_empty() {
            return Err("пустая модель".into());
        }
        if self.live_busy(id) {
            return Err("нельзя сменить модель, пока идёт ход".into());
        }
        if let Some(parsed) = self.session_parsed(id) {
            if parsed.has_open_turn
                && now_ms().saturating_sub(parsed.updated_at) < OPEN_TURN_RECENT_MS
            {
                return Err("нельзя сменить модель, пока идёт ход".into());
            }
        }
        let full = format!("{provider}/{model}");
        let mut map = self.rpcs.lock().await;
        let mut to_stop: Option<Arc<Runtime>> = None;
        for runtime in map.values() {
            let owns = {
                let open = runtime.open.lock().unwrap();
                open.contains(id)
            };
            if owns
                && (runtime.key.provider != provider || runtime.key.model != model)
            {
                let opened: Vec<String> = {
                    let open = runtime.open.lock().unwrap();
                    open.iter().cloned().collect()
                };
                let st = self.st.lock().unwrap();
                let other_busy = opened.iter().any(|s| {
                    s != id
                        && matches!(
                            st.live_status.get(s).map(String::as_str),
                            Some("busy" | "running" | "waiting")
                        )
                });
                drop(st);
                if other_busy {
                    return Err(
                        "нельзя сменить модель: в этом процессе DSH идёт другой ход".into(),
                    );
                }
                to_stop = Some(Arc::clone(runtime));
                break;
            }
        }
        if let Some(runtime) = &to_stop {
            runtime.rpc.shutdown();
            map.retain(|_, r| !Arc::ptr_eq(r, runtime));
        }
        drop(map);
        {
            let mut st = self.st.lock().unwrap();
            st.models.insert(id.to_owned(), full);
        }
        Ok(())
    }

    pub async fn delete(&self, id: &str) -> Result<(), String> {
        if self.live_busy(id) {
            return Err("сессия выполняется: удалить её нельзя".into());
        }
        let mut map = self.rpcs.lock().await;
        let mut to_stop: Option<Arc<Runtime>> = None;
        for runtime in map.values() {
            let opened: Vec<String> = {
                let open = runtime.open.lock().unwrap();
                if open.contains(id) {
                    open.iter().cloned().collect()
                } else {
                    Vec::new()
                }
            };
            if opened.is_empty() {
                continue;
            }
            let other_busy = {
                let st = self.st.lock().unwrap();
                opened.iter().any(|s| {
                    s != id
                        && matches!(
                            st.live_status.get(s).map(String::as_str),
                            Some("busy" | "running" | "waiting")
                        )
                })
            };
            if other_busy {
                return Err(
                    "нельзя удалить сессию: в этом процессе DSH идёт другой ход".into(),
                );
            }
            to_stop = Some(Arc::clone(runtime));
            break;
        }
        if let Some(runtime) = &to_stop {
            runtime.rpc.shutdown();
            map.retain(|_, r| !Arc::ptr_eq(r, runtime));
        }
        drop(map);
        let path = {
            let st = self.st.lock().unwrap();
            st.paths
                .get(id)
                .cloned()
                .or_else(|| parse::find_session_file(&self.home, id))
        };
        let Some(file) = path else {
            return Err("сессия DSH не найдена".into());
        };
        if let Some(dir) = file.parent() {
            fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let proj = self
            .home
            .join("storages")
            .join("session_projcache")
            .join("sessions")
            .join(format!("{id}.json"));
        let _ = fs::remove_file(proj);
        {
            let mut st = self.st.lock().unwrap();
            st.known.remove(id);
            st.models.remove(id);
            st.older.remove(id);
            st.live_status.remove(id);
            st.paths.remove(id);
            st.cache.retain(|p, _| !p.starts_with(file.parent().unwrap_or(Path::new(""))));
        }
        Ok(())
    }

    pub fn handoff_source(&self, id: &str) -> Result<(String, String), String> {
        let parsed = self
            .session_parsed(id)
            .ok_or("сессия DSH не найдена")?;
        let mut messages: Vec<(String, String)> = Vec::new();
        for item in &parsed.items {
            match (item.role.as_str(), item.kind.as_str()) {
                ("user", "text") => messages.push(("user".into(), item.text.clone())),
                ("assistant", "text") => messages.push(("assistant".into(), item.text.clone())),
                _ => {}
            }
        }
        if messages.iter().all(|(_, text)| text.trim().is_empty()) {
            return Err("в сессии нет текста для переноса".into());
        }
        Ok((
            parsed.cwd.clone(),
            handoff::build("DSH", &parsed.cwd, &messages),
        ))
    }

    pub fn search_sessions(&self, query_lower: &str) -> Vec<SearchHit> {
        let generation = self.search_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let deadline = Instant::now() + SEARCH_DEADLINE;
        let mut parsed = self.collect_parsed();
        parsed.retain(|p| !p.is_subagent);
        parsed.sort_by_key(|p| std::cmp::Reverse(p.updated_at));
        let mut hits = Vec::new();
        for session in parsed.into_iter().take(SEARCH_SESSIONS) {
            if hits.len() >= MAX_SEARCH_HITS
                || Instant::now() > deadline
                || self.search_gen.load(Ordering::Relaxed) != generation
            {
                break;
            }
            for item in &session.items {
                if item.role == "system" || item.kind == "thinking" || item.kind == "diff" {
                    continue;
                }
                let lower = item.text.to_lowercase();
                let Some(byte) = lower.find(query_lower) else {
                    continue;
                };
                let at = lower[..byte].chars().count();
                hits.push(SearchHit {
                    session: format!("dsh:{}", session.id),
                    item: item.id.clone(),
                    ts: item.ts,
                    role: item.role.clone(),
                    kind: item.kind.clone(),
                    text: snippet(&item.text, at, query_lower.chars().count()),
                });
                if hits.len() >= MAX_SEARCH_HITS {
                    break;
                }
            }
        }
        hits
    }

    pub fn create(&self, cwd: &str, model: &str) -> String {
        let settings = self.settings();
        let (provider, model_id) = Self::parse_model(&settings, model);
        let id = format!("session-{}", uuid::Uuid::new_v4());
        let full = format!("{provider}/{model_id}");
        {
            let mut st = self.st.lock().unwrap();
            st.models.insert(id.clone(), full.clone());
            st.known.insert(
                id.clone(),
                Known {
                    cwd: cwd.to_owned(),
                    title: basename(cwd).to_owned(),
                    model: full,
                    created_at: now_ms(),
                    from: None,
                },
            );
        }
        id
    }

    pub fn reply_prompt(
        &self,
        prompt_id: &str,
        kind: &str,
        decision: &str,
        answer: &Value,
        cancel: bool,
    ) -> Result<(), String> {
        let pending = {
            let mut st = self.st.lock().unwrap();
            let pending = st.requests.remove(prompt_id);
            if let Some(p) = &pending {
                if let Some(req) = &p.question_request {
                    st.by_question.remove(req);
                }
            }
            pending
        };
        let Some(pending) = pending else {
            return Err("запрос уже закрыт".into());
        };
        let result = match kind {
            "permission" => {
                if cancel {
                    json!({ "outcome": "cancelled" })
                } else {
                    match decision {
                        "once" | "always" => json!({ "outcome": "allowed-once" }),
                        "reject" => json!({ "outcome": "rejected" }),
                        other => return Err(format!("неизвестный ответ на разрешение: {other}")),
                    }
                }
            }
            "form" => {
                if cancel {
                    json!({ "cancelled": true })
                } else {
                    json!({ "answers": question_answers(&pending.params, answer)? })
                }
            }
            _ => return Err("неизвестный тип запроса DSH".into()),
        };
        let Some(rpc) = pending.rpc.upgrade() else {
            return Err("процесс DSH уже завершился".into());
        };
        if !rpc.alive() {
            return Err("процесс DSH уже завершился".into());
        }
        rpc.respond(pending.raw_id, result);
        let _ = self.events.send(FeedEvent {
            session: pending.session,
            method: "prompts".into(),
        });
        Ok(())
    }
}

#[derive(Default)]
struct WatchFeed {
    loaded: bool,
    hashes: HashMap<String, u64>,
}

impl WatchFeed {
    fn read(&mut self, items: &[Item], limit: usize) -> (Vec<Item>, bool, Option<String>) {
        if !self.loaded && items.is_empty() {
            return (Vec::new(), false, None);
        }
        let first = !self.loaded;
        let start = if first {
            items.len().saturating_sub(limit)
        } else {
            0
        };
        let oldest = if first {
            items.get(start).map(|i| i.id.clone())
        } else {
            None
        };
        let mut changed = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let hash = item_hash(item);
            let fresh = self.hashes.insert(item.id.clone(), hash) != Some(hash);
            if index >= start && (first || fresh) {
                changed.push(item.clone());
            }
        }
        self.loaded = true;
        (changed, start > 0, oldest)
    }
}

fn item_hash(item: &Item) -> u64 {
    let mut h = DefaultHasher::new();
    (&item.role, &item.kind, &item.text, &item.tool, &item.sub).hash(&mut h);
    h.finish()
}

fn history(
    session: &str,
    items: Vec<Item>,
    reset: bool,
    more: bool,
    page: usize,
) -> AgentMsg {
    AgentMsg::History {
        session: session.to_owned(),
        reset,
        items,
        drop: Vec::new(),
        more,
        page,
    }
}

fn prompts_hash(prompts: &[Prompt]) -> u64 {
    let mut h = DefaultHasher::new();
    serde_json::to_string(prompts).unwrap_or_default().hash(&mut h);
    h.finish()
}

fn approval_prompt(params: &Value) -> Prompt {
    let tool = params["toolName"].as_str().unwrap_or("инструмент");
    let reason = params["reason"].as_str().unwrap_or_default().trim();
    let mut text = String::new();
    if !reason.is_empty() {
        text.push_str(reason);
        text.push_str("\n\n");
    }
    text.push_str(&format!("DSH просит разрешить: {tool}"));
    if let Some(call) = params["callId"].as_str().filter(|c| !c.is_empty()) {
        text.push_str(&format!("\nВызов: {call}"));
    }
    Prompt {
        id: String::new(),
        kind: "permission".into(),
        title: "DSH просит разрешение".into(),
        text,
        fields: Vec::new(),
        save: Vec::new(),
    }
}

fn question_prompt(params: &Value) -> Option<Prompt> {
    let questions = params["questions"].as_array()?;
    let mut fields = Vec::new();
    for question in questions {
        let Some(key) = question["id"].as_str().filter(|k| !k.is_empty()) else {
            continue;
        };
        let options: Vec<PromptOption> = question["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let label = o["label"].as_str().filter(|l| !l.is_empty())?;
                Some(PromptOption {
                    value: label.to_owned(),
                    label: label.to_owned(),
                    description: o["description"].as_str().unwrap_or_default().to_owned(),
                })
            })
            .collect();
        let multi = question["multiSelect"].as_bool().unwrap_or(false);
        let kind = if multi && options.len() > 1 {
            "multiselect"
        } else {
            "string"
        };
        let detail = question["detail"].as_str().unwrap_or_default();
        fields.push(PromptField {
            key: key.to_owned(),
            kind: kind.into(),
            title: question["question"].as_str().unwrap_or_default().to_owned(),
            tab: question["header"].as_str().unwrap_or_default().to_owned(),
            description: detail.to_owned(),
            required: true,
            hidden: false,
            custom: true,
            options,
            default: None,
            min: None,
            max: None,
            min_items: None,
            max_items: None,
            min_length: None,
            max_length: None,
            pattern: String::new(),
            placeholder: String::new(),
            format: String::new(),
            url: String::new(),
            when: Vec::new(),
        });
    }
    if fields.is_empty() {
        return None;
    }
    Some(Prompt {
        id: String::new(),
        kind: "form".into(),
        title: "DSH спрашивает".into(),
        text: String::new(),
        fields,
        save: Vec::new(),
    })
}

fn question_answers(params: &Value, answer: &Value) -> Result<Value, String> {
    let object = answer
        .as_object()
        .ok_or("ответ формы должен быть объектом с полями")?;
    let questions = params["questions"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let mut answers = Vec::new();
    for question in questions {
        let Some(id) = question["id"].as_str().filter(|k| !k.is_empty()) else {
            continue;
        };
        let offered: HashSet<&str> = question["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| o["label"].as_str())
            .collect();
        let multi = question["multiSelect"].as_bool().unwrap_or(false);
        let values: Vec<String> = match object.get(id) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Some(Value::String(text)) if !text.is_empty() => vec![text.clone()],
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![other.to_string()],
        };
        let mut selected = Vec::new();
        let mut custom = Vec::new();
        for value in values {
            if offered.contains(value.as_str()) {
                selected.push(value);
            } else {
                custom.push(value);
            }
        }
        if !multi {
            if let Some(first) = selected.first().cloned() {
                selected = vec![first];
                custom.clear();
            } else {
                selected.clear();
                if custom.len() > 1 {
                    custom = vec![custom.join(", ")];
                }
            }
        }
        let mut entry = serde_json::Map::new();
        entry.insert("id".into(), json!(id));
        entry.insert("selected".into(), json!(selected));
        if !custom.is_empty() {
            entry.insert("custom".into(), json!(custom.join(", ")));
        }
        answers.push(Value::Object(entry));
    }
    Ok(Value::Array(answers))
}

fn spawn_handler(
    rpc: Arc<rpc::Rpc>,
    open: Arc<Mutex<HashSet<String>>>,
    st: Arc<Mutex<State>>,
    events: broadcast::Sender<FeedEvent>,
) {
    let mut rx = rpc.subscribe();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if ev.method == "server/exited" {
                        break;
                    }
                    if let Some(id) = ev.id.clone() {
                        handle_request(&rpc, &st, &events, id, &ev.method, &ev.params);
                        continue;
                    }
                    match ev.method.as_str() {
                        "session.event" => {
                            let Some(session) = ev.params["sessionId"].as_str() else {
                                continue;
                            };
                            let _ = events.send(FeedEvent {
                                session: session.to_owned(),
                                method: "session.event".into(),
                            });
                        }
                        "session.status" => {
                            let Some(session) = ev.params["sessionId"].as_str() else {
                                continue;
                            };
                            let status = if ev.params["status"].as_str() == Some("running") {
                                "busy"
                            } else {
                                "idle"
                            };
                            {
                                let mut state = st.lock().unwrap();
                                state.live_status.insert(session.to_owned(), status.into());
                            }
                            let _ = events.send(FeedEvent {
                                session: session.to_owned(),
                                method: "status".into(),
                            });
                        }
                        "user-question.cancelled" => {
                            let Some(request_id) = ev.params["requestId"].as_str() else {
                                continue;
                            };
                            let removed = {
                                let mut state = st.lock().unwrap();
                                let prompt_id = state.by_question.remove(request_id);
                                prompt_id.and_then(|id| state.requests.remove(&id))
                            };
                            if let Some(p) = removed {
                                let _ = events.send(FeedEvent {
                                    session: p.session,
                                    method: "prompts".into(),
                                });
                            }
                        }
                        _ => {}
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
        let mut dropped_sessions = Vec::new();
        {
            let mut state = st.lock().unwrap();
            let dead: Vec<String> = state
                .requests
                .iter()
                .filter(|(_, p)| {
                    p.rpc
                        .upgrade()
                        .is_none_or(|r| Arc::ptr_eq(&r, &rpc))
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in dead {
                if let Some(p) = state.requests.remove(&id) {
                    if let Some(req) = &p.question_request {
                        state.by_question.remove(req);
                    }
                    dropped_sessions.push(p.session);
                }
            }
        }
        let sessions: Vec<String> = {
            let open = open.lock().unwrap();
            open.iter().cloned().collect()
        };
        {
            let mut state = st.lock().unwrap();
            for session in &sessions {
                state.live_status.remove(session);
            }
        }
        for session in sessions.into_iter().chain(dropped_sessions) {
            let _ = events.send(FeedEvent {
                session,
                method: "prompts".into(),
            });
        }
    });
}

fn handle_request(
    rpc: &Arc<rpc::Rpc>,
    st: &Arc<Mutex<State>>,
    events: &broadcast::Sender<FeedEvent>,
    raw_id: Value,
    method: &str,
    params: &Value,
) {
    let session = params["sessionId"].as_str().unwrap_or_default().to_owned();
    let (prompt, question_request) = match method {
        "approval/request" => (approval_prompt(params), None),
        "user-question/ask" => {
            if let Some(prompt) = question_prompt(params) {
                (prompt, params["requestId"].as_str().map(str::to_owned))
            } else {
                rpc.respond_error(raw_id, -32603, "в запросе DSH нет вопросов");
                return;
            }
        }
        other => {
            rpc.respond_error(raw_id, -32601, &format!("AiPanel не поддерживает {other}"));
            return;
        }
    };
    let prompt_id = {
        let mut state = st.lock().unwrap();
        let n = state.next_prompt;
        state.next_prompt += 1;
        let mut prompt = prompt;
        let id = format!("d{n}");
        prompt.id.clone_from(&id);
        state.requests.insert(
            id.clone(),
            Pending {
                rpc: Arc::downgrade(rpc),
                raw_id,
                session: session.clone(),
                prompt,
                params: params.clone(),
                question_request: question_request.clone(),
            },
        );
        if let Some(req) = question_request {
            state.by_question.insert(req, id.clone());
        }
        id
    };
    let _ = events.send(FeedEvent {
        session: session.clone(),
        method: "prompts".into(),
    });
    let rpc = Arc::clone(rpc);
    let st = Arc::clone(st);
    let events = events.clone();
    tokio::spawn(async move {
        tokio::time::sleep(APPROVAL_TTL).await;
        let removed = {
            let mut state = st.lock().unwrap();
            let removed = state.requests.remove(&prompt_id);
            if let Some(p) = &removed {
                if let Some(req) = &p.question_request {
                    state.by_question.remove(req);
                }
            }
            removed
        };
        if let Some(p) = removed {
            let result = if p.prompt.kind == "permission" {
                json!({ "outcome": "cancelled" })
            } else {
                json!({ "cancelled": true })
            };
            rpc.respond(p.raw_id, result);
            let _ = events.send(FeedEvent {
                session: p.session,
                method: "prompts".into(),
            });
        }
    });
}

fn explain(e: String) -> String {
    if e.contains("already open or opening") {
        "сессия уже открыта другим процессом DSH (приложением или другой копией панели)"
            .into()
    } else {
        e
    }
}

fn snippet(text: &str, at: usize, len: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let from = at.saturating_sub(40);
    let to = (at + len + 40).min(chars.len());
    let mut out: String = chars[from..to].iter().collect();
    if from > 0 {
        out.insert(0, '…');
    }
    if to < chars.len() {
        out.push('…');
    }
    truncate(&out, MAX_SEARCH_TEXT)
}

/// Полный путь к DSH: PATH, затем установка десктопного приложения.
fn find_bin(bin: &str) -> Option<PathBuf> {
    if bin.contains(['/', '\\']) {
        let path = PathBuf::from(bin);
        return path.is_file().then_some(path);
    }
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            for name in [
                format!("{bin}.exe"),
                format!("{bin}.cmd"),
                bin.to_owned(),
            ] {
                let path = dir.join(name);
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            let path = PathBuf::from(local)
                .join("Programs")
                .join("DeepSeek Harness")
                .join("resources")
                .join("runtime")
                .join("cli")
                .join("bin")
                .join(format!("{bin}.cmd"));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn resolve_bin(bin: &str) -> String {
    find_bin(bin).map_or_else(|| bin.to_owned(), |p| p.to_string_lossy().into_owned())
}

impl Backend for Dsh {
    fn tool(&self) -> &'static str {
        "dsh"
    }

    fn enabled(&self) -> bool {
        self.cfg.enabled
    }

    fn installed(&self) -> bool {
        self.installed
    }

    fn scan(&self) -> Fut<'_, Vec<SessionInfo>> {
        Box::pin(async move { Dsh::scan(self) })
    }

    fn limits(&self) -> Fut<'_, Option<aipanel_proto::Limits>> {
        Box::pin(async { None })
    }

    fn watch(
        &self,
        key: String,
        id: String,
        page: usize,
        out: UnboundedSender<AgentMsg>,
    ) -> Fut<'_, ()> {
        Box::pin(async move { Dsh::watch(self, key, id, page, out).await })
    }

    fn watch_sub(
        &self,
        _key: String,
        _id: String,
        _sub: String,
        _out: UnboundedSender<AgentMsg>,
    ) -> Fut<'_, ()> {
        Box::pin(async {})
    }

    fn older<'a>(
        &'a self,
        id: &'a str,
        page: usize,
    ) -> Fut<'a, Result<(Vec<Item>, bool), String>> {
        Box::pin(async move { Ok(Dsh::older(self, id, page)) })
    }

    fn send<'a>(
        &'a self,
        id: &'a str,
        text: &'a str,
        _out: &'a UnboundedSender<AgentMsg>,
    ) -> Fut<'a, Result<Option<Item>, String>> {
        Box::pin(async move {
            Dsh::send(self, id, text).await?;
            Ok(None)
        })
    }

    fn commands<'a>(&'a self, _id: &'a str) -> Fut<'a, Vec<aipanel_proto::Command>> {
        Box::pin(async { Vec::new() })
    }

    fn models<'a>(&'a self, _id: &'a str) -> Fut<'a, Vec<ModelInfo>> {
        Box::pin(async move { self.settings().models })
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
    ) -> Fut<'a, Result<Vec<SearchHit>, String>> {
        Box::pin(async move { Ok(Dsh::search_sessions(self, query)) })
    }

    fn cancel_search(&self) {
        self.search_gen.fetch_add(1, Ordering::Relaxed);
    }

    fn launch_models<'a>(&'a self, _cwd: &'a str) -> Fut<'a, Vec<ModelInfo>> {
        Box::pin(async move { self.settings().models })
    }

    fn set_model<'a>(
        &'a self,
        id: &'a str,
        provider: &'a str,
        model: &'a str,
    ) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { Dsh::set_model(self, id, provider, model).await })
    }

    fn interrupt<'a>(&'a self, _id: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async {
            Err("прерывание сессий DSH пока не поддерживается".into())
        })
    }

    fn rename<'a>(&'a self, _id: &'a str, _title: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async {
            Err("переименование сессий DSH пока не поддерживается".into())
        })
    }

    fn move_to<'a>(&'a self, _id: &'a str, _cwd: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async {
            Err("перемещение сессий DSH не поддерживается".into())
        })
    }

    fn delete<'a>(&'a self, id: &'a str, close: bool) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            if close {
                let _ = self.interrupt(id).await;
            }
            Dsh::delete(self, id).await
        })
    }

    fn close<'a>(&'a self, _id: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn start<'a>(
        &'a self,
        cwd: &'a str,
        model: &'a str,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async move {
            if !self.cfg.enabled {
                return Err("DSH выключен в [dsh] agent.toml".into());
            }
            let id = self.create(cwd, model);
            Ok(Some(format!("dsh:{id}")))
        })
    }

    fn start_with_prompt<'a>(
        &'a self,
        cwd: &'a str,
        prompt: Option<&'a str>,
        model: &'a str,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async move {
            if !self.cfg.enabled {
                return Err("DSH выключен в [dsh] agent.toml".into());
            }
            let id = self.create(cwd, model);
            if let Some(text) = prompt {
                if let Err(e) = Dsh::send(self, &id, text).await {
                    let mut st = self.st.lock().unwrap();
                    st.known.remove(&id);
                    st.models.remove(&id);
                    return Err(e);
                }
            }
            Ok(Some(format!("dsh:{id}")))
        })
    }

    fn handoff_source<'a>(
        &'a self,
        id: &'a str,
    ) -> Fut<'a, Result<(String, String), String>> {
        Box::pin(async move { Dsh::handoff_source(self, id) })
    }

    fn spawn<'a>(
        &'a self,
        _id: &'a str,
        _until: Option<&'a str>,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async {
            Err("копии сессий DSH пока не поддерживаются".into())
        })
    }

    fn reply_prompt<'a>(
        &'a self,
        _id: &'a str,
        prompt: &'a str,
        kind: &'a str,
        decision: &'a str,
        answer: &'a Value,
        _message: &'a str,
        cancel: bool,
    ) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { Dsh::reply_prompt(self, prompt, kind, decision, answer, cancel) })
    }

    fn cancel_queued<'a>(
        &'a self,
        _id: &'a str,
        _queue: &'a str,
    ) -> Fut<'a, Result<(), String>> {
        Box::pin(async { Err("у DSH нет очереди сообщений".into()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_answers_keep_selected_and_custom() {
        let params = json!({
            "questions": [
                {"id": "q1", "question": "Ветка?", "options": [{"label": "master"}, {"label": "dev"}]},
                {"id": "q2", "question": "Своё?", "options": []}
            ]
        });
        let answer = json!({"q1": "master", "q2": "текст"});
        let result = question_answers(&params, &answer).unwrap();
        assert_eq!(
            result,
            json!([
                {"id": "q1", "selected": ["master"]},
                {"id": "q2", "selected": [], "custom": "текст"}
            ])
        );
    }

    #[test]
    fn approval_and_question_prompts_have_safe_ids() {
        let prompt = approval_prompt(&json!({
            "sessionId": "s", "toolName": "pwsh", "callId": "c1", "reason": "нужно"
        }));
        assert_eq!(prompt.kind, "permission");
        assert!(prompt.text.contains("pwsh"));
        assert!(prompt.save.is_empty());
        let prompt = question_prompt(&json!({
            "questions": [{
                "id": "q1", "question": "Куда?", "header": "Ветка",
                "multiSelect": false, "options": [{"label": "master"}]
            }]
        }))
        .unwrap();
        assert_eq!(prompt.kind, "form");
        assert_eq!(prompt.fields[0].key, "q1");
        assert_eq!(prompt.fields[0].kind, "string");
        assert!(prompt.fields[0].custom);
    }
}
