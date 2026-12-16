//! Сессии Codex CLI через его `app-server`.
//!
//! У Codex нет ни файла-реестра, как у Claude Code, ни HTTP-сервиса, как у
//! opencode: есть один процесс `codex app-server --stdio` и JSON-RPC поверх его
//! stdin/stdout. Поток (thread) — это сессия; сообщения — `turn/start`; лента,
//! разрешения и токены приходят уведомлениями и запросами сервера.
//!
//! Отдельного процесса на сессию нет, поэтому «закрыть» сессию нечего: закрытие
//! только прерывает текущий ход. Поток, созданный панелью, до первого хода не
//! попадает в список Codex (тот заводит запись после завершённого хода), поэтому
//! такие потоки помнятся здесь и добавляются к списку сами.

mod convert;
mod rpc;

use std::{
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    env, fs,
    hash::{Hash, Hasher},
    io::BufRead,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};

use aipanel_proto::{
    AgentMsg, Command, Item, Limits, ModelInfo, Prompt, SearchHit, SessionInfo, TotalUsage,
    TurnUsage, MAX_SEARCH_HITS, MAX_SEARCH_TEXT,
};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc::UnboundedSender, Mutex as AsyncMutex, Notify};

use crate::{
    backend::{Backend, Fut},
    config::CodexCfg,
    handoff,
    util::{self, basename, now_ms, truncate},
};

use convert::{
    entries_items, form, limits, models, permission, session, stream_item, subagents,
    thread_turns, total_usage, turn_usage,
};

/// Сколько элементов считаем одной страницей ленты: по этому решается, грузить
/// ли ранние ходы кнопкой.
const PAGE_ITEMS: usize = 200;
/// Сколько ходов догружается за одно нажатие «Загрузить ранние».
const OLDER_TURNS: usize = 10;
/// Пока ход идёт, лента сверяется часто: текст приходит дельтами, но часть
/// событий могла потеряться.
const LIVE_TICK: Duration = Duration::from_millis(1500);
/// В покое — редко: поток мог изменить другой процесс (TUI Codex).
const IDLE_TICK: Duration = Duration::from_secs(5);
/// Запросы управления: ответ приходит из локального процесса, ждать дольше
/// незачем.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Запуск потока и первый ход иногда ждут загрузки конфигурации Codex.
const START_TIMEOUT: Duration = Duration::from_secs(120);
/// Сколько ждём ответа панели на разрешение, прежде чем отказать.
const APPROVAL_TTL: Duration = Duration::from_secs(600);
/// Сколько потоков просматривает поиск и сколько времени ему даётся.
const SEARCH_THREADS: usize = 30;
const SEARCH_DEADLINE: Duration = Duration::from_secs(15);
/// Сколько страниц ходов листаем, разыскивая место для догрузки.
const TURN_PAGES: usize = 10;
/// Насколько глубоко убираем копии копий: вложенность у Codex любая, а обход
/// без предела — способ повеситься на порченом родстве.
const COPIES_DEPTH: usize = 8;

/// Поток, созданный панелью и ещё не попавший в список Codex.
struct Known {
    cwd: String,
    title: String,
    model: String,
    created_at: i64,
    /// Оригинал, если это копия: Codex не удаляет оригинал, пока копия есть,
    /// а без этой записи копию без первого хода не назвать в сообщении.
    from: Option<String>,
}

/// Место догрузки ранних сообщений: самый старый показанный ход.
#[derive(Default)]
struct Older {
    oldest: Option<String>,
}

/// Разрешение или вопрос Codex, ожидающий ответа панели.
struct Pending {
    thread: String,
    prompt: Prompt,
    params: Value,
}

#[derive(Default)]
struct State {
    known: HashMap<String, Known>,
    /// Модель, выбранная в панели: применяется к следующему ходу.
    models: HashMap<String, String>,
    /// Потоки, загруженные в этом процессе: их не нужно поднимать `resume`.
    loaded: HashSet<String>,
    older: HashMap<String, Older>,
    requests: HashMap<u64, Pending>,
    by_prompt: HashMap<String, u64>,
    /// Токены хода и потока из уведомлений Codex: в `thread/list` их нет, а
    /// панели они нужны в списке сессий.
    usage: HashMap<String, (Option<TurnUsage>, Option<TotalUsage>)>,
    /// Последняя показанная ошибка запуска: одна и та же строка не должна
    /// повторяться в логе каждые две секунды.
    logged: Option<String>,
}

pub struct Codex {
    cfg: CodexCfg,
    st: Arc<Mutex<State>>,
    server: AsyncMutex<Option<Arc<rpc::Rpc>>>,
    /// Каталожная модель по умолчанию: её не надо спрашивать каждый раз.
    default_model: Mutex<Option<String>>,
    search_gen: AtomicU64,
    /// Полный путь к программе, найденный при запуске агента.
    bin: String,
    /// Будит наблюдателей после отправки сообщения: лента должна показать
    /// сообщение пользователя сразу, а не после конца ответа.
    wake: Arc<Notify>,
}

impl Codex {
    pub fn new(cfg: CodexCfg) -> Self {
        let bin = resolve_bin(&cfg.bin);
        Self {
            cfg,
            st: Arc::new(Mutex::new(State::default())),
            server: AsyncMutex::new(None),
            default_model: Mutex::new(None),
            search_gen: AtomicU64::new(0),
            bin,
            wake: Arc::new(Notify::new()),
        }
    }

    /// Клиент к `app-server`: запускает процесс при первом обращении и после
    /// падения. Ответ на разрешение приходит в событие, поэтому его разбор
    /// запускается здесь же, один раз на процесс.
    async fn client(&self) -> Result<Arc<rpc::Rpc>, String> {
        if !self.cfg.enabled {
            return Err("Codex выключен в [codex] agent.toml".into());
        }
        let mut slot = self.server.lock().await;
        if let Some(rpc) = slot.as_ref().filter(|rpc| rpc.alive()) {
            return Ok(Arc::clone(rpc));
        }
        let rpc = rpc::Rpc::start(&self.bin, self.cfg.home.as_deref())?;
        // Без рукопожатия сервер отклоняет остальные методы («Not initialized»).
        let hello = json!({
            "clientInfo": {
                "name": "aipanel-agent",
                "title": "AiPanel",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "capabilities": { "experimentalApi": true },
        });
        if let Err(e) = rpc
            .request("initialize", hello, START_TIMEOUT)
            .await
        {
            rpc.shutdown();
            return Err(e);
        }
        self.spawn_requests(Arc::clone(&rpc));
        *slot = Some(Arc::clone(&rpc));
        Ok(rpc)
    }

    /// Разбирает встречные запросы Codex: разрешения и вопросы превращаются в
    /// карточки панели, остальные запросы отклоняются, чтобы ход не завис.
    fn spawn_requests(&self, rpc: Arc<rpc::Rpc>) {
        let mut events = rpc.subscribe();
        let st = Arc::clone(&self.st);
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(ev) => {
                        if ev.method == "server/exited" {
                            break;
                        }
                        let Some(id) = ev.id else { continue };
                        let prompt = permission(id, &ev.method, &ev.params)
                            .or_else(|| form(id, &ev.params));
                        let Some(prompt) = prompt else {
                            rpc.respond_error(id, "AiPanel не поддерживает этот запрос Codex");
                            continue;
                        };
                        let thread = ev.params["threadId"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        let prompt_id = prompt.id.clone();
                        {
                            let mut state = st.lock().unwrap();
                            state.requests.insert(
                                id,
                                Pending {
                                    thread,
                                    prompt,
                                    params: ev.params,
                                },
                            );
                            state.by_prompt.insert(prompt_id, id);
                        }
                        // Панель может не ответить: без ответа ход висел бы
                        // вечно, а так Codex получит отказ и продолжит.
                        let rpc = Arc::clone(&rpc);
                        let st = Arc::clone(&st);
                        tokio::spawn(async move {
                            tokio::time::sleep(APPROVAL_TTL).await;
                            let stale = {
                                let mut state = st.lock().unwrap();
                                let stale = state.requests.remove(&id);
                                if let Some(p) = &stale {
                                    state.by_prompt.remove(&p.prompt.id);
                                }
                                stale
                            };
                            if stale.is_some() {
                                rpc.respond(id, json!({ "decision": "decline" }));
                            }
                        });
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    /// Модель для нового хода: выбранная в панели, затем из `agent.toml`, затем
    /// модель по умолчанию из каталога. Модель из `config.toml` Codex не годится:
    /// там бывает модель, недоступная аккаунту.
    async fn resolve_model(&self, client: &rpc::Rpc, wanted: &str) -> String {
        let wanted = strip_provider(wanted);
        if !wanted.is_empty() {
            return wanted;
        }
        if !self.cfg.model.is_empty() {
            return strip_provider(&self.cfg.model);
        }
        if let Some(model) = self.default_model.lock().unwrap().clone() {
            return model;
        }
        let Ok(v) = client
            .request("model/list", json!({ "limit": 100 }), REQUEST_TIMEOUT)
            .await
        else {
            return String::new();
        };
        let model = convert::default_model(&v);
        if !model.is_empty() {
            *self.default_model.lock().unwrap() = Some(model.clone());
        }
        model
    }

    /// Создаёт поток и сохраняет его на диске. Без первого хода Codex не пишет
    /// роллаут, и после перезапуска агента поток было бы не поднять: служебная
    /// запись в истории модели (в ленте её не видно) это исправляет.
    async fn create(&self, cwd: &str, model: &str) -> Result<String, String> {
        let client = self.client().await?;
        let model = self.resolve_model(&client, model).await;
        let mut params = json!({
            "cwd": cwd,
            "approvalPolicy": self.cfg.approval,
            "sandbox": self.cfg.sandbox,
        });
        if !model.is_empty() {
            params["model"] = json!(model);
        }
        let v = client
            .request("thread/start", params, START_TIMEOUT)
            .await?;
        let id = v["thread"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Codex не вернул идентификатор потока")?
            .to_owned();
        let inject = json!({
            "threadId": id,
            "items": [{
                "type": "message",
                "role": "developer",
                "content": [{ "type": "input_text", "text": "Сессия открыта из панели AiPanel." }],
            }],
        });
        if let Err(e) = client
            .request("thread/inject_items", inject, REQUEST_TIMEOUT)
            .await
        {
            util::log(&format!("codex: поток {id} не сохранён: {e}"));
        }
        {
            let mut st = self.st.lock().unwrap();
            st.loaded.insert(id.clone());
            if !model.is_empty() {
                st.models.insert(id.clone(), model.clone());
            }
            st.known.insert(
                id.clone(),
                Known {
                    cwd: cwd.to_owned(),
                    title: basename(cwd).to_owned(),
                    model,
                    created_at: now_ms(),
                    from: None,
                },
            );
        }
        Ok(id)
    }

    pub async fn scan(&self) -> Vec<SessionInfo> {
        let mut out = Vec::new();
        let mut listed = HashSet::new();
        let usage = self.st.lock().unwrap().usage.clone();
        let waiting: HashSet<String> = {
            let st = self.st.lock().unwrap();
            st.requests.values().map(|p| p.thread.clone()).collect()
        };
        match self.client().await {
            Ok(client) => {
                let params = json!({
                    "limit": self.cfg.max_sessions,
                    "sortKey": "updated_at",
                    "sortDirection": "desc",
                });
                match client.request("thread/list", params, REQUEST_TIMEOUT).await {
                    Ok(v) => {
                        for thread in v["data"].as_array().into_iter().flatten() {
                            // Подагенты — отдельные потоки: их место в карточке
                            // вызова, а не в списке сессий.
                            if thread["parentThreadId"].as_str().is_some() {
                                continue;
                            }
                            if let Some(mut info) = session(thread) {
                                if let Some(id) = info.key.strip_prefix("codex:") {
                                    listed.insert(id.to_owned());
                                    if let Some((turn, total)) = usage.get(id) {
                                        info.turn = turn.clone();
                                        info.total = *total;
                                    }
                                    // Неотвеченное разрешение — это «ждёт ответа»,
                                    // как у opencode: ход стоит и ждёт человека.
                                    if waiting.contains(id) {
                                        info.status = "waiting".into();
                                    }
                                }
                                out.push(info);
                            }
                        }
                    }
                    Err(e) => self.note_error(&e),
                }
            }
            Err(e) => self.note_error(&e),
        }
        // Потоки панели, которых Codex ещё не знает: без хода их в списке нет.
        let mut st = self.st.lock().unwrap();
        st.known.retain(|id, _| !listed.contains(id));
        for (id, known) in &st.known {
            out.push(SessionInfo {
                key: format!("codex:{id}"),
                tool: "codex".into(),
                title: known.title.clone(),
                cwd: known.cwd.clone(),
                status: "idle".into(),
                live: false,
                updated_at: known.created_at,
                delivery: "api".into(),
                model: known.model.clone(),
                turn: None,
                total: None,
                repo: None,
                parent: known.from.as_ref().map(|from| format!("codex:{from}")),
                fork_at: None,
            });
        }
        out
    }

    /// Ошибку запуска пишем в лог, только когда она меняется.
    fn note_error(&self, e: &str) {
        let mut st = self.st.lock().unwrap();
        if st.logged.as_deref() != Some(e) {
            util::log(&format!("codex: {e}"));
            st.logged = Some(e.to_owned());
        }
    }

    pub async fn limits(&self) -> Option<Limits> {
        let client = self.client().await.ok()?;
        let v = client
            .request("account/rateLimits/read", json!({}), REQUEST_TIMEOUT)
            .await
            .ok()?;
        limits(&v)
    }

    /// Следит за лентой потока: первая страница из `thread/read`, дальше —
    /// события (дельты текста, вызовы, конец хода) и сверка раз в несколько
    /// секунд, потому что поток мог изменить другой процесс Codex.
    pub async fn watch(
        &self,
        key: String,
        id: String,
        page: usize,
        out: UnboundedSender<AgentMsg>,
    ) {
        let mut feed = WatchFeed::default();
        let mut error_shown = false;
        loop {
            let client = match self.client().await {
                Ok(client) => client,
                Err(e) => {
                    self.note_error(&e);
                    let _ = out.send(history(
                        &key,
                        vec![error_item("codex:down", &e)],
                        !error_shown && !feed.loaded,
                        false,
                        0,
                    ));
                    error_shown = true;
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            };
            error_shown = false;
            self.watch_on(&key, &id, &client, &out, &mut feed, page)
                .await;
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    async fn watch_on(
        &self,
        key: &str,
        id: &str,
        client: &Arc<rpc::Rpc>,
        out: &UnboundedSender<AgentMsg>,
        feed: &mut WatchFeed,
        page: usize,
    ) {
        let mut events = client.subscribe();
        let mut streams: HashMap<String, String> = HashMap::new();
        let mut prompts_sig: Option<u64> = None;
        let mut subs_sig: Option<u64> = None;
        let mut status = String::new();
        let mut need_read = true;
        let mut reported = String::new();
        loop {
            if need_read {
                need_read = false;
                let params = json!({ "threadId": id, "includeTurns": true });
                match client
                    .request("thread/read", params, START_TIMEOUT)
                    .await
                {
                    Ok(v) => {
                        reported.clear();
                        v["thread"]["status"]["type"]
                            .as_str()
                            .unwrap_or_default()
                            .clone_into(&mut status);
                        let turns = thread_turns(&v["thread"]);
                        // Телефон просит меньшее: элементов на странице тоже
                        // меньше (у Codex предел в элементах, поэтому вдвое).
                        let first = !feed.loaded;
                        let (changed, more, oldest) = feed.read(
                            turns,
                            if page == 0 {
                                PAGE_ITEMS
                            } else {
                                crate::util::feed_page(page.saturating_mul(2), PAGE_ITEMS)
                            },
                        );
                        if first {
                            self.remember_oldest(id, oldest);
                        }
                        if first || !changed.is_empty() {
                            let _ = out.send(history(
                                key,
                                changed,
                                first,
                                more,
                                if first { page } else { 0 },
                            ));
                        }
                        // Подагенты: их вызовы и отметки в истории потока.
                        let subs = subagents(&v["thread"]);
                        let mut hasher = DefaultHasher::new();
                        serde_json::to_string(&subs).unwrap_or_default().hash(&mut hasher);
                        let sig = hasher.finish();
                        if subs_sig != Some(sig) {
                            let _ = out.send(AgentMsg::Subagents {
                                session: key.to_owned(),
                                subagents: subs,
                            });
                            subs_sig = Some(sig);
                        }
                    }
                    Err(e) => {
                        // Одна и та же ошибка не должна повторяться каждые
                        // полторы секунды: панель заменит элемент по id.
                        if reported != e {
                            let _ = out.send(history(
                                key,
                                vec![error_item("codex:load", &e)],
                                false,
                                false,
                                0,
                            ));
                            reported = e;
                        }
                    }
                }
            }

            // Разрешения и вопросы, ожидающие ответа в этой сессии.
            let prompts = self.thread_prompts(id);
            let sig = prompts_hash(&prompts);
            if prompts_sig != Some(sig) {
                if prompts_sig.is_some() || !prompts.is_empty() {
                    let _ = out.send(AgentMsg::Prompts {
                        session: key.to_owned(),
                        prompts,
                    });
                }
                prompts_sig = Some(sig);
            }

            let delay = if status == "active" {
                LIVE_TICK
            } else {
                IDLE_TICK
            };
            tokio::select! {
                event = events.recv() => {
                    match event {
                        Ok(event) => {
                            if event.method == "server/exited" {
                                return;
                            }
                            if let Some(items) = delta_items(&event, id, &mut streams) {
                                let changed: Vec<Item> = items
                                    .into_iter()
                                    .filter(|item| feed.hashes.changed(item))
                                    .collect();
                                if !changed.is_empty() {
                                    let _ = out.send(history(key, changed, false, false, 0));
                                }
                            }
                            if event.method == "thread/tokenUsage/updated" {
                                let usage = &event.params["tokenUsage"];
                                let turn = turn_usage(usage);
                                let total = total_usage(usage);
                                if turn.is_some() || total.is_some() {
                                    self.st
                                        .lock()
                                        .unwrap()
                                        .usage
                                        .insert(id.to_owned(), (turn, total));
                                }
                            }
                            if matches!(
                                event.method.as_str(),
                                "turn/completed" | "turn/started" | "thread/status/changed"
                            ) {
                                if event.method == "turn/completed" {
                                    streams.clear();
                                }
                                need_read = true;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            need_read = true;
                        }
                        Err(broadcast::error::RecvError::Closed) => return,
                    }
                }
                () = tokio::time::sleep(delay) => {
                    need_read = true;
                }
                () = self.wake.notified() => {
                    // `turn/start` уже вернулся, но запись сообщения в поток
                    // могла ещё не дойти до диска: даём ей мгновение.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    need_read = true;
                }
            }
        }
    }

    /// Запоминает самый старый ход первой страницы: с него начинается догрузка.
    fn remember_oldest(&self, id: &str, oldest: Option<String>) {
        let Some(oldest) = oldest else { return };
        let mut st = self.st.lock().unwrap();
        let entry = st.older.entry(id.to_owned()).or_default();
        if entry.oldest.is_none() {
            entry.oldest = Some(oldest);
        }
    }

    /// Разрешения и вопросы этой сессии в виде карточек панели.
    fn thread_prompts(&self, id: &str) -> Vec<Prompt> {
        let st = self.st.lock().unwrap();
        let mut out: Vec<Prompt> = st
            .requests
            .values()
            .filter(|p| p.thread == id)
            .map(|p| p.prompt.clone())
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Догружает ходы, которые старше показанных.
    pub async fn older(&self, id: &str, page: usize) -> Result<(Vec<Item>, bool), String> {
        let client = self.client().await?;
        let oldest = self
            .st
            .lock()
            .unwrap()
            .older
            .get(id)
            .and_then(|o| o.oldest.clone());
        let Some(oldest) = oldest else {
            return Ok((Vec::new(), false));
        };
        // Телефону и ранних страниц меньше: листаем вдвое меньше ходов.
        let pages = if page == 0 {
            TURN_PAGES
        } else {
            (TURN_PAGES / 2).max(1)
        };
        let (turns, more) = older_turns(&client, id, &oldest, pages).await?;
        let mut items = Vec::new();
        for (_, mut turn_items) in turns {
            items.append(&mut turn_items);
        }
        Ok((items, more))
    }

    pub async fn send(&self, id: &str, text: &str) -> Result<Option<Item>, String> {
        let client = self.client().await?;
        let model = self
            .st
            .lock()
            .unwrap()
            .models
            .get(id)
            .cloned()
            .unwrap_or_default();
        let mut params = json!({
            "threadId": id,
            "input": [{ "type": "text", "text": text }],
        });
        if !model.is_empty() {
            params["model"] = json!(model);
        }
        // Поток мог быть создан прошлым запуском агента: тогда его нужно
        // поднять. `no rollout` — поток без хода и без записи, его создать заново
        // уже нельзя; остальные ошибки resume показываем как есть.
        let loaded = self.st.lock().unwrap().loaded.contains(id);
        if !loaded {
            match client
                .request("thread/resume", json!({ "threadId": id }), START_TIMEOUT)
                .await
            {
                Ok(_) => {
                    self.st.lock().unwrap().loaded.insert(id.to_owned());
                }
                Err(e) if e.contains("no rollout") => {}
                Err(e) => return Err(explain(e)),
            }
        }
        client
            .request("turn/start", params, START_TIMEOUT)
            .await
            .map(|_| {
                // Наблюдатель перечитает ленту и покажет сообщение пользователя,
                // не дожидаясь конца ответа.
                self.wake.notify_waiters();
                None
            })
            .map_err(explain)
    }

    pub async fn interrupt(&self, id: &str) -> Result<(), String> {
        let client = self.client().await?;
        client
            .request("turn/interrupt", json!({ "threadId": id }), REQUEST_TIMEOUT)
            .await
            .map(|_| ())
    }

    pub async fn rename(&self, id: &str, title: &str) -> Result<(), String> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > aipanel_proto::MAX_TITLE {
            return Err(format!(
                "название сессии — от 1 до {} символов",
                aipanel_proto::MAX_TITLE
            ));
        }
        if title.chars().any(char::is_control) {
            return Err("в названии есть управляющие символы".into());
        }
        let client = self.client().await?;
        client
            .request(
                "thread/name/set",
                json!({ "threadId": id, "name": title }),
                REQUEST_TIMEOUT,
            )
            .await?;
        if let Some(known) = self.st.lock().unwrap().known.get_mut(id) {
            title.clone_into(&mut known.title);
        }
        Ok(())
    }

    pub async fn delete(&self, id: &str, close: bool) -> Result<(), String> {
        let client = self.client().await?;
        if close {
            let _ = self.interrupt(id).await;
        }
        self.remove_thread(&client, id, 0).await
    }

    /// Удаляет поток вместе с копиями. Копии Codex в списке не показывает, но
    /// и оригинал, пока они есть, удалять не даёт: сначала убираем копии, потом
    /// сам поток. Копия копии тоже бывает, поэтому спуск рекурсивный.
    fn remove_thread<'a>(
        &'a self,
        client: &'a rpc::Rpc,
        id: &'a str,
        depth: usize,
    ) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            match client
                .request("thread/delete", json!({ "threadId": id }), REQUEST_TIMEOUT)
                .await
            {
                Ok(_) => {}
                Err(e)
                    if e.contains("forked history still references it") && depth < COPIES_DEPTH =>
                {
                    let copies = self.copies(id);
                    if copies.is_empty() {
                        util::log(&format!("codex: копии потока {id} не найдены: {e}"));
                        return Err(NO_COPIES.into());
                    }
                    for copy in copies {
                        self.remove_thread(client, &copy, depth + 1).await?;
                    }
                    client
                        .request("thread/delete", json!({ "threadId": id }), REQUEST_TIMEOUT)
                        .await
                        .map_err(explain)?;
                }
                Err(e) => {
                    // Поток панели без первого хода Codex не знает: удалять
                    // нечего, и это не ошибка — просто убираем его из памяти.
                    let empty = self.st.lock().unwrap().known.contains_key(id);
                    if !(empty && (e.contains("not found") || e.contains("no rollout"))) {
                        if e.contains("forked history still references it") {
                            util::log(&format!("codex: копии потока {id} не найдены: {e}"));
                            return Err(NO_COPIES.into());
                        }
                        return Err(explain(e));
                    }
                }
            }
            self.forget(id);
            Ok(())
        })
    }

    /// Идентификаторы копий потока. В `thread/list` копий не бывает — Codex
    /// показывает только оригиналы, — поэтому ищем их по роллаутам Codex, а
    /// свежие, ещё не записанные на диск, помнит агент.
    fn copies(&self, id: &str) -> Vec<String> {
        let mut out = fork_ids(&self.codex_home(), id);
        {
            let st = self.st.lock().unwrap();
            for (copy, known) in &st.known {
                if known.from.as_deref() == Some(id) {
                    out.push(copy.clone());
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Каталог данных Codex: `[codex] home` из `agent.toml` или `~/.codex`.
    fn codex_home(&self) -> PathBuf {
        self.cfg
            .home
            .clone()
            .unwrap_or_else(|| util::home_dir().join(".codex"))
    }

    /// Убирает память об удалённом потоке: загрузку, модель, место догрузки,
    /// токены и ожидающие разрешения.
    fn forget(&self, id: &str) {
        let mut st = self.st.lock().unwrap();
        st.known.remove(id);
        st.loaded.remove(id);
        st.models.remove(id);
        st.older.remove(id);
        st.usage.remove(id);
        st.requests.retain(|_, p| p.thread != id);
        let alive: HashSet<u64> = st.requests.keys().copied().collect();
        st.by_prompt.retain(|_, request| alive.contains(request));
    }

    pub async fn close(&self, id: &str) -> Result<(), String> {
        // Процесса у сессии нет: закрывать нечего, но идущий ход стоит прервать.
        let _ = self.interrupt(id).await;
        Ok(())
    }

    pub async fn models(&self) -> Vec<ModelInfo> {
        let client = match self.client().await {
            Ok(client) => client,
            Err(e) => {
                self.note_error(&e);
                return Vec::new();
            }
        };
        let v = match client
            .request("model/list", json!({ "limit": 100 }), REQUEST_TIMEOUT)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                self.note_error(&e);
                return Vec::new();
            }
        };
        models(&v)
    }

    pub fn set_model(&self, id: &str, provider: &str, model: &str) -> Result<(), String> {
        let model = if model.is_empty() {
            provider.to_owned()
        } else if provider.is_empty() {
            model.to_owned()
        } else {
            format!("{provider}/{model}")
        };
        let model = strip_provider(&model);
        if model.is_empty() {
            return Err("пустая модель".into());
        }
        self.st
            .lock()
            .unwrap()
            .models
            .insert(id.to_owned(), model);
        Ok(())
    }

    /// Короткое название копии по выделенному тексту: отдельный эфемерный поток
    /// в Codex, который в список не попадает. Модель — каталожная по умолчанию,
    /// усилие — самое быстрое (`low`), потому что ждать название дольше
    /// нескольких секунд незачем: не успело — останется название из текста.
    pub async fn title(&self, text: &str) -> Result<String, String> {
        let client = self.client().await?;
        let (model, effort) = self.title_model(&client).await;
        let mut params = json!({
            "ephemeral": true,
            "approvalPolicy": "never",
            "sandbox": "read-only",
        });
        if !model.is_empty() {
            params["model"] = json!(model);
        }
        let started = client
            .request("thread/start", params, REQUEST_TIMEOUT)
            .await?;
        let id = started["thread"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Codex не вернул поток для названия")?
            .to_owned();
        let mut events = client.subscribe();
        let mut turn = json!({
            "threadId": id,
            "input": [{ "type": "text", "text": crate::title_prompt(text) }],
        });
        if let Some(effort) = effort {
            turn["effort"] = json!(effort);
        }
        client
            .request("turn/start", turn, REQUEST_TIMEOUT)
            .await?;
        let mut streamed = String::new();
        let mut final_text = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                break;
            }
            match tokio::time::timeout(left, events.recv()).await {
                Ok(Ok(event)) => {
                    if event.params["threadId"].as_str() != Some(id.as_str()) {
                        continue;
                    }
                    match event.method.as_str() {
                        "item/agentMessage/delta" => streamed
                            .push_str(event.params["delta"].as_str().unwrap_or_default()),
                        "item/completed" => {
                            if event.params["item"]["type"].as_str() == Some("agentMessage") {
                                event.params["item"]["text"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .clone_into(&mut final_text);
                            }
                        }
                        "turn/completed" => break,
                        "error" => {
                            return Err(event.params["error"]["message"]
                                .as_str()
                                .unwrap_or("Codex не придумал название")
                                .to_owned());
                        }
                        _ => {}
                    }
                }
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let title = if final_text.trim().is_empty() {
            streamed
        } else {
            final_text
        };
        if title.trim().is_empty() {
            return Err("Codex вернул пустое название".into());
        }
        Ok(title)
    }

    /// Модель для служебной генерации: из `agent.toml` или каталожная по
    /// умолчанию, вместе с самым быстрым усилием.
    async fn title_model(&self, client: &rpc::Rpc) -> (String, Option<String>) {
        if !self.cfg.model.is_empty() {
            return (strip_provider(&self.cfg.model), None);
        }
        match client
            .request("model/list", json!({ "limit": 100 }), REQUEST_TIMEOUT)
            .await
        {
            Ok(v) => {
                let (model, effort) = convert::title_model(&v);
                if !model.is_empty() {
                    *self.default_model.lock().unwrap() = Some(model.clone());
                }
                (model, effort)
            }
            Err(_) => (
                self.default_model
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_default(),
                None,
            ),
        }
    }

    pub async fn handoff_source(&self, id: &str) -> Result<(String, String), String> {
        let client = self.client().await?;
        let v = client
            .request(
                "thread/read",
                json!({ "threadId": id, "includeTurns": true }),
                START_TIMEOUT,
            )
            .await?;
        let cwd = v["thread"]["cwd"]
            .as_str()
            .filter(|c| !c.is_empty())
            .ok_or("каталог сессии неизвестен")?
            .to_owned();
        let mut messages: Vec<(String, String)> = Vec::new();
        for item in convert::thread_items(&v["thread"]) {
            match (item.role.as_str(), item.kind.as_str()) {
                ("user", "text") => messages.push(("user".into(), item.text)),
                ("assistant", "text") => messages.push(("assistant".into(), item.text)),
                _ => {}
            }
        }
        if messages.iter().all(|(_, text)| text.trim().is_empty()) {
            return Err("в сессии нет текста для переноса".into());
        }
        Ok((cwd.clone(), handoff::build("Codex", &cwd, &messages)))
    }

    /// Копия потока: Codex умеет форкать поток по ход, до которого нужна
    /// переписка. `until` — id элемента ленты панели.
    pub async fn spawn(&self, id: &str, until: Option<&str>) -> Result<Option<String>, String> {
        let client = self.client().await?;
        let mut params = json!({ "threadId": id });
        if let Some(until) = until {
            let item = until.split(':').next().unwrap_or(until);
            let v = client
                .request(
                    "thread/read",
                    json!({ "threadId": id, "includeTurns": true }),
                    START_TIMEOUT,
                )
                .await?;
            let turn = v["thread"]["turns"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|turn| {
                    turn["items"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|i| i["id"].as_str() == Some(item))
                })
                .and_then(|turn| turn["id"].as_str())
                .ok_or("сообщение не найдено в истории")?;
            params["lastTurnId"] = json!(turn);
        }
        let v = client
            .request("thread/fork", params, START_TIMEOUT)
            .await?;
        let new_id = v["thread"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Codex не вернул идентификатор копии")?
            .to_owned();
        // Копия, как и поток без хода, до первого своего хода не попадает в
        // список Codex: держим её у себя, иначе «Обсудить» открывает копию,
        // которой нет в списке.
        let cwd = v["thread"]["cwd"].as_str().unwrap_or_default().to_owned();
        let model = v["thread"]["model"].as_str().unwrap_or_default().to_owned();
        {
            let mut st = self.st.lock().unwrap();
            st.loaded.insert(new_id.clone());
            st.known.insert(
                new_id.clone(),
                Known {
                    title: basename(&cwd).to_owned(),
                    cwd,
                    model,
                    created_at: now_ms(),
                    from: Some(id.to_owned()),
                },
            );
        }
        Ok(Some(format!("codex:{new_id}")))
    }

    /// Поиск по тексту потоков Codex. Ходы читаются по одному, поэтому у поиска
    /// есть предел по числу потоков и по времени.
    pub async fn search_sessions(&self, query_lower: &str) -> Result<Vec<SearchHit>, String> {
        let generation = self.search_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let client = self.client().await?;
        let v = client
            .request(
                "thread/list",
                json!({
                    "limit": SEARCH_THREADS,
                    "sortKey": "updated_at",
                    "sortDirection": "desc",
                }),
                REQUEST_TIMEOUT,
            )
            .await?;
        let deadline = Instant::now() + SEARCH_DEADLINE;
        let mut hits = Vec::new();
        for thread in v["data"].as_array().into_iter().flatten() {
            if hits.len() >= MAX_SEARCH_HITS
                || Instant::now() > deadline
                || self.search_gen.load(Ordering::Relaxed) != generation
            {
                break;
            }
            let Some(id) = thread["id"].as_str() else {
                continue;
            };
            let Ok(read) = client
                .request(
                    "thread/read",
                    json!({ "threadId": id, "includeTurns": true }),
                    START_TIMEOUT,
                )
                .await
            else {
                continue;
            };
            for item in convert::thread_items(&read["thread"]) {
                if item.role == "system" || item.kind == "thinking" {
                    continue;
                }
                let lower = item.text.to_lowercase();
                let Some(byte) = lower.find(query_lower) else {
                    continue;
                };
                // Смещение считаем в символах: регистр иногда меняет длину
                // строки в байтах, и резать текст по байтам было бы опасно.
                let at = lower[..byte].chars().count();
                let text = snippet(&item.text, at, query_lower.chars().count());
                hits.push(SearchHit {
                    session: format!("codex:{id}"),
                    item: item.id,
                    ts: item.ts,
                    role: item.role,
                    kind: item.kind,
                    text,
                });
                if hits.len() >= MAX_SEARCH_HITS {
                    break;
                }
            }
        }
        Ok(hits)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn reply_prompt(
        &self,
        _id: &str,
        prompt: &str,
        kind: &str,
        decision: &str,
        answer: &Value,
        _message: &str,
        cancel: bool,
    ) -> Result<(), String> {
        let client = self.client().await?;
        let request_id = self
            .st
            .lock()
            .unwrap()
            .by_prompt
            .get(prompt)
            .copied()
            .ok_or("запрос уже закрыт")?;
        let pending = {
            let mut st = self.st.lock().unwrap();
            let pending = st.requests.remove(&request_id);
            st.by_prompt.remove(prompt);
            pending
        };
        let Some(pending) = pending else {
            return Err("запрос уже закрыт".into());
        };
        match kind {
            "permission" => {
                let result = permission_reply(&pending, decision, cancel)?;
                client.respond(request_id, result);
                Ok(())
            }
            "form" => {
                let answers = if cancel {
                    json!({ "answers": {} })
                } else {
                    form_reply(&pending, answer)?
                };
                client.respond(request_id, answers);
                Ok(())
            }
            _ => Err("неизвестный тип запроса Codex".into()),
        }
    }
}

/// Форма ответа на разрешение. Codex ждёт `{decision: ...}`; панель знает три
/// ответа — один раз, до конца сессии и отказ.
fn permission_reply(
    pending: &Pending,
    decision: &str,
    cancel: bool,
) -> Result<Value, String> {
    if cancel {
        return Ok(json!({ "decision": "cancel" }));
    }
    let session_wide = pending.params["availableDecisions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|d| d.as_str() == Some("acceptForSession"));
    let amendment = pending.params["availableDecisions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d.get("acceptWithExecpolicyAmendment").is_some());
    match decision {
        "once" => Ok(json!({ "decision": "accept" })),
        "always" if session_wide => Ok(json!({ "decision": "acceptForSession" })),
        "always" => {
            if let Some(amendment) = amendment {
                Ok(json!({ "decision": amendment }))
            } else {
                Ok(json!({ "decision": "accept" }))
            }
        }
        "reject" => Ok(json!({ "decision": "decline" })),
        other => Err(format!("неизвестный ответ на разрешение: {other}")),
    }
}

/// Ответ на форму Codex: `answers` — объект «id вопроса → массив строк».
fn form_reply(pending: &Pending, answer: &Value) -> Result<Value, String> {
    let fields: Vec<Value> = pending.params["questions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let object = answer
        .as_object()
        .ok_or("ответ формы должен быть объектом с полями")?;
    let mut answers = serde_json::Map::new();
    for field in fields {
        let Some(key) = field["id"].as_str() else {
            continue;
        };
        let Some(value) = object.get(key) else {
            continue;
        };
        let values: Vec<String> = match value {
            Value::Array(items) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Value::String(text) => vec![text.clone()],
            Value::Null => Vec::new(),
            other => vec![other.to_string()],
        };
        answers.insert(key.to_owned(), json!({ "answers": values }));
    }
    Ok(json!({ "answers": answers }))
}

/// Одна подписка сохраняет хэши и при переподключении к app-server.
#[derive(Default)]
struct WatchFeed {
    loaded: bool,
    hashes: HashMap<String, u64>,
}

impl WatchFeed {
    fn read(
        &mut self,
        turns: Vec<(String, Vec<Item>)>,
        limit: usize,
    ) -> (Vec<Item>, bool, Option<String>) {
        // Показываем последние целые ходы, но запоминаем хэши всей истории.
        // Иначе следующий опрос допишет скрытые старые сообщения в конец.
        let first = !self.loaded;
        let mut start = 0;
        if first {
            let mut count = 0;
            for (index, (_, items)) in turns.iter().enumerate().rev() {
                count += items.len();
                if count >= limit {
                    start = index;
                    break;
                }
            }
        }
        let oldest = if first {
            turns.get(start).map(|(id, _)| id.clone())
        } else {
            None
        };
        let mut changed = Vec::new();
        for (index, (_, items)) in turns.into_iter().enumerate() {
            for item in items {
                let fresh = self.hashes.changed(&item);
                if index >= start && (first || fresh) {
                    changed.push(item);
                }
            }
        }
        self.loaded = true;
        (changed, start > 0, oldest)
    }
}

/// Догрузка ранних ходов: листаем список ходов по убыванию, находим показанный
/// самый старый и берём следующие за ним.
async fn older_turns(
    client: &rpc::Rpc,
    id: &str,
    oldest: &str,
    pages: usize,
) -> Result<(Vec<(String, Vec<Item>)>, bool), String> {
    let mut cursor: Option<String> = None;
    let mut found = false;
    let mut ids: Vec<String> = Vec::new();
    for _ in 0..pages {
        let mut params = json!({
            "threadId": id,
            "limit": 100,
            "sortDirection": "desc",
        });
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let v = client
            .request("thread/turns/list", params, START_TIMEOUT)
            .await?;
        for turn in v["data"].as_array().into_iter().flatten() {
            let Some(turn_id) = turn["id"].as_str() else {
                continue;
            };
            if !found {
                found = turn_id == oldest;
                continue;
            }
            ids.push(turn_id.to_owned());
            // На один ход больше, чем нужно: по нему видно, есть ли ещё.
            if ids.len() > OLDER_TURNS {
                break;
            }
        }
        if ids.len() > OLDER_TURNS {
            break;
        }
        cursor = v["nextCursor"]
            .as_str()
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    if !found {
        return Err("не удалось найти начало истории в Codex".into());
    }
    let more = ids.len() > OLDER_TURNS;
    ids.truncate(OLDER_TURNS);
    let mut taken = Vec::new();
    for turn_id in ids {
        let items = turn_items(client, id, &turn_id).await?;
        taken.push((turn_id, items));
    }
    // Ходы пришли от новых к старым; в ленте они идут наоборот.
    taken.reverse();
    Ok((taken, more))
}

/// Элементы одного хода по его id.
async fn turn_items(
    client: &rpc::Rpc,
    id: &str,
    turn: &str,
) -> Result<Vec<Item>, String> {
    let v = client
        .request(
            "thread/items/list",
            json!({ "threadId": id, "turnId": turn, "limit": 500 }),
            START_TIMEOUT,
        )
        .await?;
    Ok(entries_items(
        v["data"].as_array().map_or(&[][..], Vec::as_slice),
    ))
}

/// Потоковые события превращаются в элементы ленты. Текст дорастает до
/// итогового элемента, который придёт в `item/completed` с тем же id.
fn delta_items(
    event: &rpc::Event,
    thread: &str,
    streams: &mut HashMap<String, String>,
) -> Option<Vec<Item>> {
    if event.params["threadId"].as_str() != Some(thread) {
        return None;
    }
    let delta = event.params["delta"].as_str().unwrap_or_default();
    let item = event.params["itemId"]
        .as_str()
        .filter(|id| !id.is_empty())?;
    let (suffix, role, kind, tool) = match event.method.as_str() {
        "item/agentMessage/delta" => (":a", "assistant", "text", None),
        "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
            (":t", "assistant", "thinking", None)
        }
        "item/commandExecution/outputDelta" => (":r", "tool", "tool_result", None),
        "item/plan/delta" => (":p", "assistant", "thinking", None),
        _ => return None,
    };
    let text = streams
        .entry(format!("{item}{suffix}"))
        .or_default();
    text.push_str(delta);
    Some(vec![stream_item(
        format!("{item}{suffix}"),
        role,
        kind,
        text,
        tool.map(str::to_owned),
    )])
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

fn error_item(id: &str, text: &str) -> Item {
    Item {
        id: id.into(),
        ts: now_ms(),
        role: "system".into(),
        kind: "error".into(),
        text: text.to_owned(),
        tool: None,
        sub: None,
        after: None,
    }
}

fn prompts_hash(prompts: &[Prompt]) -> u64 {
    let mut h = DefaultHasher::new();
    serde_json::to_string(prompts).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// `openai/gpt-6.2-sol` → `gpt-6.2-sol`: у Codex модель без провайдера.
fn strip_provider(model: &str) -> String {
    model
        .trim()
        .rsplit_once('/')
        .map_or_else(|| model.trim().to_owned(), |(_, id)| id.trim().to_owned())
}

/// Ошибки Codex, которые видит человек: английскую строку он не поймёт, а
/// подсказка панели — единственное место, где можно объяснить, что случилось.
fn explain(e: String) -> String {
    if e.contains("already has an active writer") {
        "в сессию уже пишет другой процесс Codex — другая копия панели, приложение \
         или TUI. Codex разрешает одну запись на поток: закройте сессию там или \
         перезапустите тот процесс и повторите"
            .into()
    } else {
        e
    }
}

/// Что сказать, когда копии не нашлись: без их идентификаторов оригинал не
/// удалить, а в списке Codex копий нет вовсе.
const NO_COPIES: &str = "Codex не удаляет сессию, из которой сделаны копии, а найти копии в его \
                         каталоге сессий не удалось: укажите каталог данных Codex в [codex] home \
                         agent.toml и повторите";

/// Идентификаторы копий потока: их Codex хранит в роллаутах
/// (`session_meta.forked_from_id`), а в `thread/list` не отдаёт вовсе — поэтому
/// ищем по каталогу сессий.
fn fork_ids(home: &Path, id: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut dirs = vec![home.join("sessions")];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if !(name.starts_with("rollout-") && name.ends_with(".jsonl")) {
                continue;
            }
            if let Some(copy) = fork_of(&path, id) {
                out.push(copy);
            }
        }
    }
    out
}

/// Копия ли это потока `id`: первая строка роллаута — `session_meta` с id копии
/// и id оригинала. Читаем только её: сам роллаут с историей бывает большим.
fn fork_of(path: &Path, id: &str) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut line = String::new();
    std::io::BufReader::new(file).read_line(&mut line).ok()?;
    let meta: Value = serde_json::from_str(&line).ok()?;
    let payload = &meta["payload"];
    if payload["forked_from_id"].as_str() != Some(id) {
        return None;
    }
    payload["id"]
        .as_str()
        .filter(|copy| !copy.is_empty())
        .map(str::to_owned)
}

/// Кусок текста вокруг совпадения для результата поиска. `at` и `len` — в
/// символах: байтовое смещение после приведения регистра могло бы попасть в
/// середину символа.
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

/// Полный путь к Codex: PATH, затем каталог десктопного приложения. Агент
/// часто запущен с урезанным PATH, а приложение ставит CLI в своё место.
fn resolve_bin(bin: &str) -> String {
    if bin.contains(['/', '\\']) {
        return bin.to_owned();
    }
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            for name in [format!("{bin}.exe"), bin.to_owned()] {
                let path = dir.join(name);
                if path.is_file() {
                    return path.to_string_lossy().into_owned();
                }
            }
        }
    }
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        let root = PathBuf::from(local)
            .join("OpenAI")
            .join("Codex")
            .join("bin");
        let mut best: Option<(SystemTime, PathBuf)> = None;
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let path = entry.path().join(format!("{bin}.exe"));
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                let time = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                if best.as_ref().is_none_or(|(seen, _)| *seen < time) {
                    best = Some((time, path));
                }
            }
        }
        if let Some((_, path)) = best {
            return path.to_string_lossy().into_owned();
        }
    }
    bin.to_owned()
}

/// Подагент Codex — отдельный поток. Панель просит его ленту по id из карточки.
impl Codex {
    pub async fn watch_sub(
        &self,
        key: String,
        _id: String,
        sub: String,
        out: UnboundedSender<AgentMsg>,
    ) {
        let mut feed: HashMap<String, u64> = HashMap::new();
        let mut first = true;
        let mut reported = String::new();
        loop {
            let client = match self.client().await {
                Ok(client) => client,
                Err(e) => {
                    self.note_error(&e);
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            };
            let params = json!({ "threadId": sub, "includeTurns": true });
            match client.request("thread/read", params, START_TIMEOUT).await {
                Ok(v) => {
                    reported.clear();
                    let items = convert::thread_items(&v["thread"]);
                    let changed: Vec<Item> = items
                        .into_iter()
                        .filter(|item| feed.changed(item))
                        .collect();
                    if first || !changed.is_empty() {
                        let _ = out.send(AgentMsg::SubHistory {
                            session: key.clone(),
                            sub: sub.clone(),
                            reset: first,
                            items: changed,
                            more: false,
                            error: None,
                        });
                        first = false;
                    }
                }
                Err(e) => {
                    if reported != e {
                        let _ = out.send(AgentMsg::SubHistory {
                            session: key.clone(),
                            sub: sub.clone(),
                            reset: false,
                            items: Vec::new(),
                            more: false,
                            error: Some(e.clone()),
                        });
                        reported = e;
                    }
                }
            }
            tokio::time::sleep(LIVE_TICK).await;
        }
    }
}

/// Хэши элементов: панели уходят только изменившиеся.
trait Feed {
    fn changed(&mut self, item: &Item) -> bool;
}

impl Feed for HashMap<String, u64> {
    fn changed(&mut self, item: &Item) -> bool {
        let mut h = DefaultHasher::new();
        (&item.role, &item.kind, &item.text, &item.tool, &item.sub).hash(&mut h);
        let hash = h.finish();
        self.insert(item.id.clone(), hash) != Some(hash)
    }
}

// Заготовки для будущих полей: подагенты в списке и токены хода сейчас не
// заполняются, но разбор готов (см. `convert`).
impl Backend for Codex {
    fn tool(&self) -> &'static str {
        "codex"
    }

    fn enabled(&self) -> bool {
        self.cfg.enabled
    }

    fn scan(&self) -> Fut<'_, Vec<SessionInfo>> {
        Box::pin(async move { Codex::scan(self).await })
    }

    fn limits(&self) -> Fut<'_, Option<Limits>> {
        Box::pin(async move { Codex::limits(self).await })
    }

    fn watch(
        &self,
        key: String,
        id: String,
        page: usize,
        out: UnboundedSender<AgentMsg>,
    ) -> Fut<'_, ()> {
        Box::pin(async move { Codex::watch(self, key, id, page, out).await })
    }

    fn watch_sub(
        &self,
        key: String,
        id: String,
        sub: String,
        out: UnboundedSender<AgentMsg>,
    ) -> Fut<'_, ()> {
        Box::pin(async move { Codex::watch_sub(self, key, id, sub, out).await })
    }

    fn older<'a>(
        &'a self,
        id: &'a str,
        page: usize,
    ) -> Fut<'a, Result<(Vec<Item>, bool), String>> {
        Box::pin(async move { Codex::older(self, id, page).await })
    }

    fn send<'a>(
        &'a self,
        id: &'a str,
        text: &'a str,
        _out: &'a UnboundedSender<AgentMsg>,
    ) -> Fut<'a, Result<Option<Item>, String>> {
        Box::pin(async move { Codex::send(self, id, text).await })
    }

    fn commands<'a>(&'a self, _id: &'a str) -> Fut<'a, Vec<Command>> {
        // Слэш-команды Codex живут в его TUI, а не в app-server: если отправить
        // их текстом, модель получит обычное сообщение. Пустой список честнее.
        Box::pin(async move { Vec::new() })
    }

    fn models<'a>(&'a self, _id: &'a str) -> Fut<'a, Vec<ModelInfo>> {
        Box::pin(async move { Codex::models(self).await })
    }

    fn search<'a>(&'a self, query: &'a str) -> Fut<'a, Result<Vec<SearchHit>, String>> {
        Box::pin(async move { Codex::search_sessions(self, query).await })
    }

    fn cancel_search(&self) {
        self.search_gen.fetch_add(1, Ordering::Relaxed);
    }

    fn launch_models<'a>(&'a self, _cwd: &'a str) -> Fut<'a, Vec<ModelInfo>> {
        Box::pin(async move { Codex::models(self).await })
    }

    fn set_model<'a>(
        &'a self,
        id: &'a str,
        provider: &'a str,
        model: &'a str,
    ) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { Codex::set_model(self, id, provider, model) })
    }

    fn interrupt<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { Codex::interrupt(self, id).await })
    }

    fn rename<'a>(&'a self, id: &'a str, title: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { Codex::rename(self, id, title).await })
    }

    fn title<'a>(&'a self, text: &'a str) -> Fut<'a, Result<String, String>> {
        Box::pin(async move { Codex::title(self, text).await })
    }

    fn move_to<'a>(&'a self, _id: &'a str, _cwd: &'a str) -> Fut<'a, Result<(), String>> {
        // Поток Codex привязан к каталогу проекта: сменить его нельзя.
        Box::pin(async move { Err("перемещение сессий Codex не поддерживается".into()) })
    }

    fn delete<'a>(&'a self, id: &'a str, close: bool) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { Codex::delete(self, id, close).await })
    }

    fn close<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { Codex::close(self, id).await })
    }

    fn start<'a>(
        &'a self,
        cwd: &'a str,
        model: &'a str,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async move {
            let id = self.create(cwd, model).await?;
            Ok(Some(format!("codex:{id}")))
        })
    }

    fn start_with_prompt<'a>(
        &'a self,
        cwd: &'a str,
        prompt: Option<&'a str>,
        model: &'a str,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async move {
            let id = self.create(cwd, model).await?;
            if let Some(text) = prompt {
                Codex::send(self, &id, text).await?;
            }
            Ok(Some(format!("codex:{id}")))
        })
    }

    fn handoff_source<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(String, String), String>> {
        Box::pin(async move { Codex::handoff_source(self, id).await })
    }

    fn spawn<'a>(
        &'a self,
        id: &'a str,
        until: Option<&'a str>,
    ) -> Fut<'a, Result<Option<String>, String>> {
        Box::pin(async move { Codex::spawn(self, id, until).await })
    }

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
            Codex::reply_prompt(self, id, prompt, kind, decision, answer, message, cancel).await
        })
    }

    fn cancel_queued<'a>(&'a self, _id: &'a str, _queue: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { Err("у Codex нет очереди сообщений".into()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_item(id: &str, text: &str) -> Item {
        Item {
            id: id.into(),
            ts: 0,
            role: "assistant".into(),
            kind: "text".into(),
            text: text.into(),
            tool: None,
            sub: None,
            after: None,
        }
    }

    #[test]
    fn provider_prefix_is_stripped() {
        assert_eq!(strip_provider("openai/gpt-6.2-sol"), "gpt-6.2-sol");
        assert_eq!(strip_provider("gpt-6.2-sol"), "gpt-6.2-sol");
        assert_eq!(strip_provider("  "), "");
    }

    #[test]
    fn first_page_keeps_whole_turns_and_remembers_oldest() {
        let turns = vec![
            ("t1".into(), vec![text_item("a", "1"), text_item("b", "2")]),
            ("t2".into(), vec![text_item("c", "3")]),
            ("t3".into(), vec![text_item("d", "4")]),
        ];
        let mut feed = WatchFeed::default();
        let (items, more, oldest) = feed.read(turns, 3);
        assert!(!more);
        assert_eq!(items.len(), 4);
        assert_eq!(oldest.as_deref(), Some("t1"));
    }

    #[test]
    fn poll_does_not_append_older_turns_to_mobile_page() {
        let mut turns = vec![
            ("old".into(), vec![text_item("a", "old")]),
            ("visible".into(), vec![text_item("b", "start"), text_item("c", "end")]),
        ];
        let mut feed = WatchFeed::default();
        let (items, more, oldest) = feed.read(turns.clone(), 1);
        assert!(more);
        assert_eq!(oldest.as_deref(), Some("visible"));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "b");
        assert!(feed.read(turns.clone(), 1).0.is_empty());
        turns[1].1[1].text = "updated".into();
        turns.push(("new".into(), vec![text_item("d", "new")]));
        let (delta, more, oldest) = feed.read(turns, 1);
        let ids: Vec<_> = delta.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["c", "d"]);
        assert!(!more);
        assert_eq!(oldest, None);
    }

    #[test]
    fn permission_replies_map_to_codex_decisions() {
        let pending = |decisions: Value| Pending {
            thread: "t".into(),
            prompt: Prompt {
                id: "r1".into(),
                kind: "permission".into(),
                title: String::new(),
                text: String::new(),
                fields: Vec::new(),
                save: Vec::new(),
            },
            params: json!({ "availableDecisions": decisions }),
        };
        let wide = pending(json!(["accept", "acceptForSession", "decline"]));
        assert_eq!(
            permission_reply(&wide, "once", false).unwrap(),
            json!({ "decision": "accept" })
        );
        assert_eq!(
            permission_reply(&wide, "always", false).unwrap(),
            json!({ "decision": "acceptForSession" })
        );
        assert_eq!(
            permission_reply(&wide, "reject", false).unwrap(),
            json!({ "decision": "decline" })
        );
        assert_eq!(
            permission_reply(&wide, "once", true).unwrap(),
            json!({ "decision": "cancel" })
        );
        // Без «до конца сессии» ответ «всегда» — обычное разрешение.
        let narrow = pending(json!(["accept", "cancel"]));
        assert_eq!(
            permission_reply(&narrow, "always", false).unwrap(),
            json!({ "decision": "accept" })
        );
        assert!(permission_reply(&narrow, "sometimes", false).is_err());
    }

    #[test]
    fn form_answer_becomes_codex_answers() {
        let pending = Pending {
            thread: "t".into(),
            prompt: Prompt {
                id: "r1".into(),
                kind: "form".into(),
                title: String::new(),
                text: String::new(),
                fields: Vec::new(),
                save: Vec::new(),
            },
            params: json!({
                "questions": [
                    { "id": "q1", "header": "Ветка", "question": "Куда?" },
                    { "id": "q2", "header": "Проверки", "question": "Какие?" }
                ],
            }),
        };
        let answer = json!({ "q1": "master", "q2": ["тесты", "линт"] });
        assert_eq!(
            form_reply(&pending, &answer).unwrap(),
            json!({
                "answers": {
                    "q1": { "answers": ["master"] },
                    "q2": { "answers": ["тесты", "линт"] },
                }
            })
        );
        assert!(form_reply(&pending, &json!("не объект")).is_err());
    }

    #[test]
    fn deltas_grow_one_item() {
        let mut streams = HashMap::new();
        let event = |delta: &str| rpc::Event {
            method: "item/agentMessage/delta".into(),
            params: json!({ "threadId": "t", "itemId": "m1", "delta": delta }),
            id: None,
        };
        let first = delta_items(&event("при"), "t", &mut streams).unwrap();
        assert_eq!(first[0].id, "m1:a");
        assert_eq!(first[0].text, "при");
        let second = delta_items(&event("вет"), "t", &mut streams).unwrap();
        assert_eq!(second[0].text, "привет");
        // Чужой поток не отдаёт ничего.
        assert!(delta_items(&event("!"), "other", &mut streams).is_none());
    }

    #[test]
    fn snippet_keeps_the_match() {
        let text = format!("начало {}искомое тут", "слово ".repeat(30));
        let at = text[..text.find("искомое").unwrap()].chars().count();
        let out = snippet(&text, at, "искомое".chars().count());
        assert!(out.contains("искомое"));
        assert!(out.chars().count() <= 100);
    }

    #[test]
    fn copies_are_found_by_rollout() {
        let root = std::env::temp_dir().join(format!("aipanel-codex-forks-{}", now_ms()));
        let day = root.join("sessions").join("2026").join("12").join("01");
        fs::create_dir_all(&day).unwrap();
        let write = |name: &str, body: &str| fs::write(day.join(name), body).unwrap();
        write(
            "rollout-2026-12-01T10-00-00-01a2297a-copy.jsonl",
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"copy-1\",\"forked_from_id\":\"orig\"}}\n",
        );
        // Роллаут другого потока и файл не той формы копиями не считаются.
        write(
            "rollout-2026-12-01T10-00-01-01a2297a-other.jsonl",
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"other\",\"forked_from_id\":null}}\n",
        );
        write("notes.txt", "не роллаут\n");
        assert_eq!(fork_ids(&root, "orig"), vec!["copy-1".to_owned()]);
        assert!(fork_ids(&root, "нет-такого").is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_bin_keeps_an_explicit_path() {
        let path = if cfg!(windows) {
            "C:\\tools\\codex.exe"
        } else {
            "/opt/codex"
        };
        assert_eq!(resolve_bin(path), path);
    }

    /// Живая проба: `CODEX_BIN` задан — запускаем настоящий `codex app-server`,
    /// создаём поток и проверяем, что он виден списку и удаляется. Без
    /// переменной тест пропускается: на машинах без Codex сборка не падает.
    #[tokio::test]
    async fn live_app_server_smoke() {
        let Ok(bin) = std::env::var("CODEX_BIN") else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("aipanel-codex-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let codex = Codex::new(CodexCfg {
            bin,
            max_sessions: 10,
            ..CodexCfg::default()
        });
        let models = codex.models().await;
        assert!(!models.is_empty(), "каталог моделей Codex пуст");
        let cwd = dir.to_string_lossy().into_owned();
        let key = codex
            .start(&cwd, &models[0].id)
            .await
            .expect("поток не создан")
            .expect("нет ключа потока");
        let sessions = codex.scan().await;
        assert!(
            sessions.iter().any(|s| s.key == key),
            "новый поток не виден в списке: {key}"
        );
        let id = key.strip_prefix("codex:").unwrap().to_owned();
        let (older, _more) = codex.older(&id, 0).await.expect("страница ранних");
        assert!(older.is_empty());
        codex.delete(&id, true).await.expect("поток не удалён");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Живой ход: `CODEX_BIN` задан — создаём поток, шлём сообщение и ждём его в
    /// ленте. По умолчанию пропускается (тратит квоту аккаунта), запуск:
    /// `CODEX_BIN=... cargo test -p aipanel-agent live_turn -- --ignored --nocapture`
    #[ignore = "тратит квоту Codex"]
    #[tokio::test]
    async fn live_turn_reaches_the_feed() {
        let Ok(bin) = std::env::var("CODEX_BIN") else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("aipanel-codex-turn-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let codex = Codex::new(CodexCfg {
            bin,
            approval: "never".into(),
            sandbox: "read-only".into(),
            ..CodexCfg::default()
        });
        let models = codex.models().await;
        assert!(!models.is_empty());
        let cwd = dir.to_string_lossy().into_owned();
        let key = codex
            .start(&cwd, &models[0].id)
            .await
            .expect("поток не создан")
            .unwrap();
        let id = key.strip_prefix("codex:").unwrap().to_owned();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let codex = std::sync::Arc::new(codex);
        let watch_task = tokio::spawn({
            let codex = std::sync::Arc::clone(&codex);
            let key = key.clone();
            let id = id.clone();
            async move { codex.watch(key, id, 0, tx).await }
        });
        codex
            .send(&id, "Ответь одним словом: ок")
            .await
            .expect("сообщение не отправлено");

        let mut answer = String::new();
        let mut saw_user = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        while tokio::time::Instant::now() < deadline {
            let left = deadline - tokio::time::Instant::now();
            let Ok(Some(msg)) = tokio::time::timeout(left, rx.recv()).await else {
                break;
            };
            if let AgentMsg::History { items, .. } = msg {
                for item in items {
                    if item.role == "user" && !item.text.trim().is_empty() {
                        saw_user = true;
                    }
                    if item.role == "assistant" && item.kind == "text" {
                        answer = item.text;
                    }
                }
                if saw_user && !answer.is_empty() {
                    break;
                }
            }
        }
        watch_task.abort();
        assert!(saw_user, "сообщение пользователя не появилось в ленте");
        assert!(!answer.is_empty(), "ответ не пришёл в ленту");
        codex.delete(&id, true).await.expect("поток не удалён");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Удаление сессии, из которой сделана копия: копию Codex в списке не
    /// показывает, а оригинал без её удаления не отдаёт. `CODEX_BIN` задан —
    /// проверяем на живом Codex, что сессия уходит вместе с копией.
    #[ignore = "тратит квоту Codex"]
    #[tokio::test]
    async fn live_session_is_deleted_with_its_copies() {
        let Ok(bin) = std::env::var("CODEX_BIN") else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("aipanel-codex-copies-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let codex = Codex::new(CodexCfg {
            bin,
            approval: "never".into(),
            sandbox: "read-only".into(),
            ..CodexCfg::default()
        });
        let models = codex.models().await;
        assert!(!models.is_empty());
        let cwd = dir.to_string_lossy().into_owned();
        let key = codex
            .start(&cwd, &models[0].id)
            .await
            .expect("поток не создан")
            .expect("нет ключа потока");
        let id = key.strip_prefix("codex:").unwrap().to_owned();
        let client = codex.client().await.expect("Codex не запустился");
        let mut events = client.subscribe();
        codex
            .send(&id, "Ответь одним словом: ок")
            .await
            .expect("сообщение не отправлено");
        // Копию Codex делает только с законченного хода.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!left.is_zero(), "ход не закончился за две минуты");
            match tokio::time::timeout(left, events.recv()).await {
                Ok(Ok(event)) if event.method == "turn/completed" => break,
                Ok(_) => {}
                Err(e) => panic!("ход не закончился за две минуты: {e}"),
            }
        }
        let copy = codex
            .spawn(&id, None)
            .await
            .expect("копия не создана")
            .expect("нет ключа копии");
        let copy_id = copy.strip_prefix("codex:").unwrap().to_owned();
        assert_eq!(fork_ids(&codex.codex_home(), &id), vec![copy_id]);
        codex
            .delete(&id, true)
            .await
            .expect("сессия с копией не удалена");
        // Ушли обе: оригинал пропал из списка, копия — с диска.
        assert!(codex.scan().await.iter().all(|s| !s.key.contains(&id)));
        assert!(fork_ids(&codex.codex_home(), &id).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Живое название копии: `CODEX_BIN` задан — отдельный эфемерный поток
    /// Codex придумывает заголовок. По умолчанию пропускается (квота).
    #[ignore = "тратит квоту Codex"]
    #[tokio::test]
    async fn live_title_comes_from_codex() {
        let Ok(bin) = std::env::var("CODEX_BIN") else {
            return;
        };
        let codex = Codex::new(CodexCfg {
            bin,
            ..CodexCfg::default()
        });
        let title = codex
            .title("Обсуждение кэширования ответов в сервисе: почему TTL истекает раньше времени")
            .await
            .expect("Codex не придумал название");
        assert!(!title.trim().is_empty());
        assert!(title.chars().count() <= 200, "{title}");
        println!("title: {title}");
    }
}
