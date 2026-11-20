//! Разрешения Claude Code: ответ из панели через хук `PermissionRequest`.
//!
//! Хук — отдельный процесс: Claude Code запускает его, когда собирается спросить
//! разрешение на вызов инструмента, и ждёт ответа. Ответить он может сам, но
//! связи с агентом у него нет — панель работает через WebSocket агента. Поэтому
//! обмен идёт файлами в каталоге данных агента:
//!
//! - `permission/req-<id>.json` пишет хук: вход хука и время запроса;
//! - `permission/res-<id>.json` пишет агент, когда человек нажал кнопку в панели.
//!
//! Агент показывает ожидающие запросы карточками в ленте сессии. Пока сессию
//! никто не смотрит, хук ждёт недолго: без панели человек ответит в окне
//! Claude Code, как обычно. Если агент не запущен, хук сразу молчит — решение
//! остаётся за окном.
//!
//! Хук в `~/.claude/settings.json` ставит сам агент при запуске
//! (`Claude::install_permission_hook`), команды `install-claude-hook` и
//! `uninstall-claude-hook` делают то же вручную.

use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use aipanel_proto::Prompt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::util::{now_ms, truncate};

/// Каталог обмена внутри данных агента.
const DIR: &str = "permission";
/// Сколько ждём ответа из панели, пока сессия в ней открыта. Меньше таймаута
/// хука в настройках: иначе Claude Code снимет процесс раньше, чем мы вернём
/// «нет решения».
const WAIT: Duration = Duration::from_secs(580);
/// Таймаут хука в настройках Claude Code — с запасом на запись ответа.
const TIMEOUT_SECS: u64 = 600;
/// Сколько ждём, пока сессию откроют в панели: без панели вопрос должен
/// появиться в окне Claude Code, а не висеть. Время с запасом на телефон:
/// уведомление о сессии, которая ждёт ответа, приходит сразу, но открыть
/// панель и дождаться ленты нужно успеть.
const WATCH_WAIT: Duration = Duration::from_secs(45);
/// Сколько ждём соединения агента с сервером панели: он мог переподключаться.
const CONNECT_WAIT: Duration = Duration::from_secs(20);
/// Как часто смотрим ответ панели.
const POLL: Duration = Duration::from_millis(100);
/// Как часто перечитываем состояние агента: файл состояния меняется раз в 2 с.
const STATUS_EVERY: Duration = Duration::from_secs(1);
/// Запрос старше этого срока уже никто не ждёт: хук завершился по таймауту.
const TTL_MS: i64 = 15 * 60 * 1000;

/// Что хук положил в `req-<id>.json`.
#[derive(Serialize, Deserialize)]
struct Request {
    id: String,
    /// Время запроса, мс с эпохи Unix.
    created: i64,
    /// Вход хука целиком: `session_id`, `tool_name`, `tool_input`,
    /// `permission_suggestions` и прочее.
    input: Value,
}

/// Что агент положил в `res-<id>.json`.
#[derive(Serialize, Deserialize)]
struct Reply {
    /// `once`, `always` или `reject`.
    decision: String,
    #[serde(default)]
    message: String,
}

fn dir() -> PathBuf {
    crate::util::aipanel_dir().join(DIR)
}

/// Каталоги обмена: свой (каталог агента) и все работающие копии агента на этой
/// машине. Их бывает две — локальная и удалённая панели, и у каждой свой каталог
/// данных (`~/.aipanel` или каталог копии с `--home`). Запрос должен увидеть
/// каждый, чтобы ответила та панель, где сессию открыли. Копии ищутся по файлу
/// состояния в каталогах `~/.aipanel*`: неработающие не нужны, а свой каталог
/// может лежать и не под домашним.
fn agents() -> Vec<PathBuf> {
    let own = crate::util::aipanel_dir();
    let mut out = vec![own];
    if let Ok(entries) = fs::read_dir(crate::util::home_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().starts_with(".aipanel") {
                continue;
            }
            let dir = entry.path();
            if dir.is_dir() && !out.contains(&dir) && crate::status::running_in(&dir).is_some() {
                out.push(dir);
            }
        }
    }
    out
}

fn dirs() -> Vec<PathBuf> {
    agents().into_iter().map(|dir| dir.join(DIR)).collect()
}

/// Идентификатор попадает в имя файла, поэтому — только безопасные символы.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn write_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_request(path: &Path) -> Option<Request> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Запросы разрешения сессии `session` для панели, от старых к новым. Заодно
/// убирает брошенные файлы: хук, который уже никто не ждёт.
pub fn scan(session: &str) -> Vec<Prompt> {
    scan_in(&dir(), session)
}

/// Сессии, которые сейчас ждут разрешения. По этому списку список сессий
/// помечает их «ждёт ответа» — так же, как вопрос opencode: по красной точке
/// видно, что ход стоит, и уходит уведомление на телефон.
pub fn pending_sessions() -> HashSet<String> {
    pending_in(&dir())
}

fn pending_in(dir: &Path) -> HashSet<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return HashSet::new();
    };
    let now = now_ms();
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let id = name.to_str()?.strip_prefix("req-")?.strip_suffix(".json")?;
            let req = read_request(&entry.path()).filter(|r| r.id == id)?;
            if now.saturating_sub(req.created) > TTL_MS {
                return None;
            }
            Some(req.input["session_id"].as_str()?.to_owned())
        })
        .collect()
}

fn scan_in(dir: &Path, session: &str) -> Vec<Prompt> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let now = now_ms();
    let mut found: Vec<(i64, Prompt)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(id) = name
            .strip_prefix("req-")
            .and_then(|n| n.strip_suffix(".json"))
            .filter(|id| valid_id(id))
        {
            let Some(req) = read_request(&entry.path()).filter(|r| r.id == id) else {
                let _ = fs::remove_file(entry.path());
                continue;
            };
            if now.saturating_sub(req.created) > TTL_MS {
                let _ = fs::remove_file(entry.path());
                continue;
            }
            if req.input["session_id"].as_str() == Some(session) {
                found.push((req.created, prompt(id, &req.input)));
            }
        } else if name.starts_with("res-") && stale(&entry, now) {
            // Ответ не забрал хук: он завершился раньше, чем агент ответил.
            let _ = fs::remove_file(entry.path());
        }
    }
    found.sort_by_key(|(created, _)| *created);
    found.into_iter().map(|(_, prompt)| prompt).collect()
}

fn stale(entry: &fs::DirEntry, now: i64) -> bool {
    entry
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
        .is_some_and(|m| {
            now.saturating_sub(i64::try_from(m.as_millis()).unwrap_or(i64::MAX)) > TTL_MS
        })
}

/// Ответ на разрешение из панели: агент пишет его файлом, хук читает и
/// возвращает Claude Code. `id` — идентификатор запроса из карточки.
pub fn answer(session: &str, id: &str, decision: &str, message: &str) -> Result<(), String> {
    answer_in(&dir(), session, id, decision, message)
}

fn answer_in(
    dir: &Path,
    session: &str,
    id: &str,
    decision: &str,
    message: &str,
) -> Result<(), String> {
    if !valid_id(id) {
        return Err("некорректный идентификатор запроса".into());
    }
    if !matches!(decision, "once" | "always" | "reject") {
        return Err(format!("неизвестный ответ на разрешение: {decision}"));
    }
    let path = dir.join(format!("req-{id}.json"));
    let Some(req) = read_request(&path) else {
        return Err("запрос уже закрыт".into());
    };
    if req.input["session_id"].as_str() != Some(session) {
        return Err("запрос уже закрыт".into());
    }
    let message = if decision == "reject" {
        match message.trim() {
            "" => "Отклонено в панели AiPanel".to_owned(),
            text => truncate(text, 1000),
        }
    } else {
        String::new()
    };
    write_atomic(
        &dir.join(format!("res-{id}.json")),
        &json!({ "decision": decision, "message": message }),
    )?;
    // Ответ готов — карточка в панели больше не ждёт.
    let _ = fs::remove_file(&path);
    Ok(())
}

/// Карточка разрешения для панели.
fn prompt(id: &str, input: &Value) -> Prompt {
    let plan = input["tool_name"].as_str() == Some("ExitPlanMode");
    Prompt {
        id: id.to_owned(),
        kind: "permission".into(),
        title: if plan {
            "Claude Code ждёт утверждения плана"
        } else {
            "Claude Code просит разрешение"
        }
        .into(),
        text: describe(input),
        fields: Vec::new(),
        save: save_rules(input),
    }
}

/// Что именно разрешают: команда, файл, страница или вызов инструмента.
fn describe(input: &Value) -> String {
    let tool = input["tool_name"].as_str().unwrap_or_default();
    let args = &input["tool_input"];
    let arg = |key: &str| args[key].as_str().unwrap_or_default();
    let mut text = match tool {
        "Bash" | "PowerShell" => format!("Выполнить команду:\n{}", arg("command")),
        "Read" => format!("Прочитать файл:\n{}", arg("file_path")),
        "Write" => {
            let path = arg("file_path");
            let content = arg("content");
            if content.is_empty() {
                format!("Записать файл:\n{path}")
            } else {
                format!("Записать файл:\n{path}\n\n{content}")
            }
        }
        "Edit" => format!(
            "Изменить файл:\n{}\n\nБыло:\n{}\n\nСтанет:\n{}",
            arg("file_path"),
            arg("old_string"),
            arg("new_string")
        ),
        "MultiEdit" | "NotebookEdit" => format!("Изменить файл:\n{}", arg("file_path")),
        "WebFetch" => format!("Открыть страницу:\n{}", arg("url")),
        "WebSearch" => format!("Поиск в интернете:\n{}", arg("query")),
        "Task" | "Agent" => {
            let description = arg("description");
            format!(
                "Запустить подагента:\n{}",
                if description.is_empty() {
                    arg("prompt")
                } else {
                    description
                }
            )
        }
        "ExitPlanMode" => format!("План:\n{}", arg("plan")),
        "AskUserQuestion" => "Задать вопрос".to_owned(),
        _ if tool.starts_with("mcp__") => {
            format!("Вызов {tool}:\n{}", crate::util::tool_input(args))
        }
        _ => format!("{tool}:\n{}", crate::util::tool_input(args)),
    };
    // У Bash и похожих инструментов есть пояснение человека: оно помогает
    // понять команду, которую видно на экране.
    if !matches!(tool, "Task" | "Agent") {
        if let Some(description) = args["description"].as_str().filter(|d| !d.is_empty()) {
            text.push_str(&format!("\n{description}"));
        }
    }
    if let Some(agent) = input["agent_type"].as_str().filter(|a| !a.is_empty()) {
        text.push_str(&format!("\nПодагент: {agent}"));
    }
    truncate(&text, 4000)
}

/// Правила, которые разрешит «Разрешить всегда»: те, что предлагает сам Claude
/// Code. Пусто — кнопки «всегда» не будет.
fn save_rules(input: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for suggestion in input["permission_suggestions"]
        .as_array()
        .into_iter()
        .flatten()
    {
        match suggestion["type"].as_str().unwrap_or_default() {
            "addRules" | "replaceRules" | "removeRules" => {
                for rule in suggestion["rules"].as_array().into_iter().flatten() {
                    let Some(tool) = rule["toolName"].as_str().filter(|t| !t.is_empty()) else {
                        continue;
                    };
                    let text = match rule["ruleContent"].as_str().filter(|c| !c.is_empty()) {
                        Some(content) => format!("{tool}({content})"),
                        None => tool.to_owned(),
                    };
                    out.push(truncate(&text, 500));
                }
            }
            "setMode" => {
                if let Some(mode) = suggestion["mode"].as_str() {
                    out.push(format!("режим {mode}"));
                }
            }
            "addDirectories" => {
                for dir in suggestion["directories"].as_array().into_iter().flatten() {
                    if let Some(dir) = dir.as_str() {
                        out.push(format!("каталог {dir}"));
                    }
                }
            }
            _ => {}
        }
    }
    out.dedup();
    out.truncate(20);
    out
}

/// Внутренняя команда `hook permission`: stdin — вход хука, stdout — решение.
/// Ничего не печатает, если решать нечего: тогда Claude Code спрашивает как
/// обычно. Код выхода всегда 0: ошибка хука не должна отменять вызов.
pub fn hook_main() -> i32 {
    let mut raw = String::new();
    if std::io::stdin().read_to_string(&mut raw).is_err() {
        return 0;
    }
    let Ok(input) = serde_json::from_str::<Value>(&raw) else {
        return 0;
    };
    let Some(session) = input["session_id"].as_str().filter(|s| !s.is_empty()) else {
        return 0;
    };
    let tool = input["tool_name"].as_str().unwrap_or("инструмент");
    crate::util::log(&format!("разрешение: {tool} ({session})"));
    let agents = agents();
    // Без работающего агента панели ответить некому — лишней задержки не будет.
    if agents
        .iter()
        .all(|dir| crate::status::running_in(dir).is_none())
    {
        crate::util::log("разрешение: агент не запущен — спрашивает окно Claude Code");
        return 0;
    }
    let dirs = dirs();
    let id = new_id(&dirs);
    let request = json!({ "id": id, "created": now_ms(), "input": input });
    let mut written = 0;
    for dir in &dirs {
        match write_atomic(&dir.join(format!("req-{id}.json")), &request) {
            Ok(()) => written += 1,
            Err(e) => crate::util::log(&format!("разрешение: {e}")),
        }
    }
    if written == 0 {
        return 0;
    }

    let key = format!("claude:{session}");
    let start = Instant::now();
    let mut checked = Instant::now();
    // Никто не смотрит сессию в панели — ждём открытия недолго.
    let mut unwatched = Some(Instant::now());
    // Агент запущен, но ещё не подключился к серверу панели.
    let mut offline = Some(Instant::now());
    loop {
        // Ответ мог прийти в любой из каталогов: отвечает та панель, где сессию
        // открыли, и её агент пишет ответ у себя.
        for dir in &dirs {
            let Ok(text) = fs::read_to_string(dir.join(format!("res-{id}.json"))) else {
                continue;
            };
            let decision = serde_json::from_str::<Reply>(&text).ok().and_then(|reply| {
                matches!(reply.decision.as_str(), "once" | "always" | "reject")
                    .then_some((reply.decision, reply.message))
            });
            // Ответ не разобрали — считаем, что его нет: пусть спросят в окне.
            let Some((decision, message)) = decision else {
                cleanup(&dirs, &id);
                return 0;
            };
            let out = hook_output(&request["input"], &decision, &message);
            if let Ok(text) = serde_json::to_string(&out) {
                println!("{text}");
            }
            crate::util::log(&format!("разрешение: ответ из панели — {decision}"));
            cleanup(&dirs, &id);
            return 0;
        }
        if checked.elapsed() >= STATUS_EVERY {
            checked = Instant::now();
            let running: Vec<_> = agents
                .iter()
                .filter_map(|dir| crate::status::running_in(dir))
                .collect();
            if running.is_empty() {
                cleanup(&dirs, &id);
                return 0;
            }
            if running.iter().any(|status| status.connected_since > 0) {
                offline = None;
            } else if offline.is_none() {
                offline = Some(Instant::now());
            }
            if running
                .iter()
                .any(|status| status.watching.iter().any(|s| s == &key))
            {
                unwatched = None;
            } else if unwatched.is_none() {
                unwatched = Some(Instant::now());
            }
        }
        if offline.is_some_and(|t| t.elapsed() >= CONNECT_WAIT)
            || unwatched.is_some_and(|t| t.elapsed() >= WATCH_WAIT)
            || start.elapsed() >= WAIT
        {
            // Панель не открыла сессию или не ответила: вопрос покажет окно.
            crate::util::log("разрешение: панель не ответила — спрашивает окно Claude Code");
            cleanup(&dirs, &id);
            return 0;
        }
        std::thread::sleep(POLL);
    }
}

fn new_id(dirs: &[PathBuf]) -> String {
    let base = format!("p{:x}{:x}", now_ms(), std::process::id());
    let mut id = base.clone();
    let mut n = 0;
    while dirs.iter().any(|dir| {
        dir.join(format!("req-{id}.json")).exists() || dir.join(format!("res-{id}.json")).exists()
    }) {
        n += 1;
        id = format!("{base}-{n}");
    }
    id
}

fn cleanup(dirs: &[PathBuf], id: &str) {
    for dir in dirs {
        let _ = fs::remove_file(dir.join(format!("req-{id}.json")));
        let _ = fs::remove_file(dir.join(format!("res-{id}.json")));
    }
}

/// Ответ хука Claude Code: `allow` (в том числе с правилами «всегда») или `deny`.
fn hook_output(input: &Value, decision: &str, message: &str) -> Value {
    let mut decision_obj = serde_json::Map::new();
    if decision == "reject" {
        decision_obj.insert("behavior".into(), json!("deny"));
        decision_obj.insert("message".into(), json!(message));
    } else {
        decision_obj.insert("behavior".into(), json!("allow"));
        if decision == "always" {
            // Предложения Claude Code — уже готовые записи updatedPermissions.
            if let Some(rules) = input["permission_suggestions"]
                .as_array()
                .filter(|rules| !rules.is_empty())
            {
                decision_obj.insert("updatedPermissions".into(), Value::Array(rules.clone()));
            }
        }
        // Эти два инструмента без updatedInput разрешить нельзя: Claude Code
        // ждёт в нём вход вызова, который мы не меняли.
        let tool = input["tool_name"].as_str().unwrap_or_default();
        if matches!(tool, "AskUserQuestion" | "ExitPlanMode") {
            if let Some(args) = input.get("tool_input") {
                decision_obj.insert("updatedInput".into(), args.clone());
            }
        }
    }
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": Value::Object(decision_obj),
        }
    })
}

// ---------------------------------------------------------------- установка

/// Ставит хук в `settings.json` Claude Code; `true` — файл изменился.
/// Существующие настройки и чужие хуки сохраняются.
pub fn install(settings: &Path, exe: &Path, home: &Path) -> Result<bool, String> {
    let mut cfg = read_settings(settings)?.unwrap_or_else(|| json!({}));
    let handler = json!({
        "type": "command",
        "command": exe.to_string_lossy(),
        "args": ["hook", "permission", "--home", home.to_string_lossy()],
        "timeout": TIMEOUT_SECS,
        "statusMessage": "AiPanel: ждём ответа в панели",
    });
    let before = cfg.clone();
    edit(&mut cfg, Some(handler))?;
    if cfg == before {
        return Ok(false);
    }
    write_settings(settings, &cfg)?;
    Ok(true)
}

/// Убирает наш хук из `settings.json`; `true` — файл изменился.
pub fn uninstall(settings: &Path) -> Result<bool, String> {
    let Some(mut cfg) = read_settings(settings)? else {
        return Ok(false);
    };
    let before = cfg.clone();
    edit(&mut cfg, None)?;
    if cfg == before {
        return Ok(false);
    }
    write_settings(settings, &cfg)?;
    Ok(true)
}

fn read_settings(path: &Path) -> Result<Option<Value>, String> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn write_settings(path: &Path, cfg: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    // Через временный файл: у Claude Code открыто несколько окон, и он пишет
    // свои настройки сам — обрывок файла сломал бы ему запуск.
    let tmp = path.with_extension("aipanel-tmp");
    fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Правит `hooks.PermissionRequest`: убирает все наши обработчики (их могло
/// остаться несколько от прежних запусков) и, если передан, ставит новый.
fn edit(cfg: &mut Value, handler: Option<Value>) -> Result<(), String> {
    let root = cfg
        .as_object_mut()
        .ok_or("настройки Claude Code: ожидался объект JSON")?;
    // Убирать нечего: не заводим ради этого пустые `hooks` и `PermissionRequest`.
    if handler.is_none()
        && root
            .get("hooks")
            .and_then(|hooks| hooks.get("PermissionRequest"))
            .is_none()
    {
        return Ok(());
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("настройки Claude Code: hooks — не объект")?;
    let groups = hooks
        .entry("PermissionRequest")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("настройки Claude Code: PermissionRequest — не список")?;
    for group in groups.iter_mut() {
        if let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) {
            list.retain(|hook| !is_ours(hook));
        }
    }
    groups.retain(|group| {
        group
            .get("hooks")
            .and_then(Value::as_array)
            .is_none_or(|list| !list.is_empty())
    });
    if let Some(handler) = handler {
        // Разрешение спрашивается для любого инструмента, поэтому matcher пуст.
        let group = groups.iter_mut().find(|group| {
            group
                .get("hooks")
                .and_then(Value::as_array)
                .is_some_and(|_| {
                    matches!(
                        group.get("matcher").and_then(Value::as_str),
                        None | Some("" | "*")
                    )
                })
        });
        match group
            .and_then(|group| group.get_mut("hooks"))
            .and_then(Value::as_array_mut)
        {
            Some(list) => list.push(handler),
            None => groups.push(json!({ "matcher": "", "hooks": [handler] })),
        }
    }
    if groups.is_empty() {
        hooks.remove("PermissionRequest");
    }
    Ok(())
}

/// Наш обработчик узнаётся по аргументам, а не по пути к exe: путь меняется
/// при обновлении агента, и его запись нужно править, а не добавлять вторую.
fn is_ours(hook: &Value) -> bool {
    hook["type"].as_str() == Some("command")
        && hook["args"].as_array().is_some_and(|args| {
            args.first().and_then(Value::as_str) == Some("hook")
                && args.get(1).and_then(Value::as_str) == Some("permission")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aipanel-perm-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn request(dir: &Path, id: &str, input: &Value) {
        write_atomic(
            &dir.join(format!("req-{id}.json")),
            &json!({ "id": id, "created": now_ms(), "input": input }),
        )
        .unwrap();
    }

    #[test]
    fn shows_only_requests_of_the_session() {
        let dir = temp("scan");
        request(
            &dir,
            "p1",
            &json!({"session_id": "s1", "tool_name": "Bash",
                   "tool_input": {"command": "cargo test", "description": "прогнать тесты"}}),
        );
        request(
            &dir,
            "p2",
            &json!({"session_id": "s2", "tool_name": "Read",
                   "tool_input": {"file_path": "D:/x/y.txt"}}),
        );
        let shown = scan_in(&dir, "s1");
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id, "p1");
        assert_eq!(shown[0].kind, "permission");
        assert_eq!(shown[0].title, "Claude Code просит разрешение");
        assert!(shown[0].text.contains("cargo test"));
        assert!(shown[0].text.contains("прогнать тесты"));
        assert!(shown[0].save.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lists_sessions_waiting_for_permission() {
        let dir = temp("pending");
        request(
            &dir,
            "p1",
            &json!({"session_id": "s1", "tool_name": "Bash", "tool_input": {"command": "ls"}}),
        );
        request(
            &dir,
            "p2",
            &json!({"session_id": "s2", "tool_name": "Read", "tool_input": {"file_path": "x"}}),
        );
        // Просроченный запрос уже никто не ждёт.
        write_atomic(
            &dir.join("req-old.json"),
            &json!({ "id": "old", "created": now_ms() - TTL_MS - 1,
                     "input": {"session_id": "s3"} }),
        )
        .unwrap();
        let pending = pending_in(&dir);
        assert!(pending.contains("s1"));
        assert!(pending.contains("s2"));
        assert!(!pending.contains("s3"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn describes_plan_and_saving_rules() {
        let input = json!({
            "session_id": "s1",
            "tool_name": "ExitPlanMode",
            "tool_input": {"plan": "1. Сделать"},
            "permission_suggestions": [
                {"type": "addRules", "behavior": "allow",
                 "rules": [{"toolName": "Bash", "ruleContent": "cargo test"}],
                 "destination": "localSettings"},
                {"type": "setMode", "mode": "acceptEdits", "destination": "session"}
            ]
        });
        let p = prompt("p1", &input);
        assert_eq!(p.title, "Claude Code ждёт утверждения плана");
        assert!(p.text.contains("1. Сделать"));
        assert_eq!(p.save, ["Bash(cargo test)", "режим acceptEdits"]);
    }

    #[test]
    fn answers_once_and_removes_the_request() {
        let dir = temp("answer");
        request(
            &dir,
            "p1",
            &json!({"session_id": "s1", "tool_name": "Bash", "tool_input": {"command": "ls"}}),
        );
        answer_in(&dir, "s1", "p1", "once", "").unwrap();
        let reply: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("res-p1.json")).unwrap()).unwrap();
        assert_eq!(reply["decision"], "once");
        assert!(!dir.join("req-p1.json").exists());
        assert!(answer_in(&dir, "s1", "p1", "once", "").is_err());
        // Чужая сессия ответить не может.
        request(
            &dir,
            "p2",
            &json!({"session_id": "s2", "tool_name": "Bash", "tool_input": {"command": "ls"}}),
        );
        assert!(answer_in(&dir, "s1", "p2", "once", "").is_err());
        assert!(answer_in(&dir, "s2", "p2", "maybe", "").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deny_keeps_the_reason() {
        let dir = temp("deny");
        request(
            &dir,
            "p1",
            &json!({"session_id": "s1", "tool_name": "Bash", "tool_input": {"command": "ls"}}),
        );
        answer_in(&dir, "s1", "p1", "reject", "").unwrap();
        let reply: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("res-p1.json")).unwrap()).unwrap();
        assert_eq!(reply["message"], "Отклонено в панели AiPanel");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hook_output_allows_and_denies() {
        let input = json!({
            "tool_name": "Bash",
            "tool_input": {"command": "ls"},
            "permission_suggestions": [
                {"type": "addRules", "rules": [{"toolName": "Bash"}], "behavior": "allow",
                 "destination": "localSettings"}
            ]
        });
        let allow = hook_output(&input, "once", "");
        assert_eq!(
            allow["hookSpecificOutput"]["decision"]["behavior"],
            Value::String("allow".into())
        );
        assert!(allow["hookSpecificOutput"]["decision"]["updatedPermissions"].is_null());
        let always = hook_output(&input, "always", "");
        assert_eq!(
            always["hookSpecificOutput"]["decision"]["updatedPermissions"][0]["type"],
            "addRules"
        );
        let deny = hook_output(&input, "reject", "Нет");
        assert_eq!(deny["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(deny["hookSpecificOutput"]["decision"]["message"], "Нет");
        let plan = hook_output(
            &json!({"tool_name": "ExitPlanMode", "tool_input": {"plan": "x"}}),
            "once",
            "",
        );
        assert_eq!(
            plan["hookSpecificOutput"]["decision"]["updatedInput"]["plan"],
            "x"
        );
    }

    #[test]
    fn installs_hook_into_settings_without_touching_the_rest() {
        let dir = temp("install");
        let settings = dir.join("settings.json");
        fs::write(
            &settings,
            r#"{"model":"opus","hooks":{"SessionStart":[{"matcher":"startup",
               "hooks":[{"type":"command","command":"powershell -File x.ps1"}]}]}}"#,
        )
        .unwrap();
        let exe = dir.join("aipanel-agent.exe");
        let home = dir.join("data");
        assert!(install(&settings, &exe, &home).unwrap());
        // Повторная установка ничего не меняет: хук уже на месте.
        assert!(!install(&settings, &exe, &home).unwrap());

        let saved: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved["model"], "opus");
        assert_eq!(saved["hooks"]["SessionStart"][0]["matcher"], "startup");
        let groups = saved["hooks"]["PermissionRequest"].as_array().unwrap();
        assert_eq!(groups.len(), 1);
        let hook = &groups[0]["hooks"][0];
        assert_eq!(hook["args"][0], "hook");
        assert_eq!(hook["args"][1], "permission");
        assert_eq!(hook["command"], exe.to_string_lossy().as_ref());
        assert_eq!(hook["timeout"], TIMEOUT_SECS);

        assert!(uninstall(&settings).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        assert!(saved["hooks"].get("PermissionRequest").is_none());
        assert_eq!(saved["hooks"]["SessionStart"][0]["matcher"], "startup");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_moves_stale_handler_instead_of_adding_another() {
        let dir = temp("stale");
        let settings = dir.join("settings.json");
        fs::write(
            &settings,
            r#"{"hooks":{"PermissionRequest":[{"matcher":"","hooks":[
                 {"type":"command","command":"D:/old/aipanel-agent.exe",
                  "args":["hook","permission","--home","D:/old"]}]}]}}"#,
        )
        .unwrap();
        let exe = dir.join("aipanel-agent.exe");
        assert!(install(&settings, &exe, &dir.join("data")).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        let groups = saved["hooks"]["PermissionRequest"].as_array().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["hooks"].as_array().unwrap().len(), 1);
        assert_eq!(
            groups[0]["hooks"][0]["command"],
            exe.to_string_lossy().as_ref()
        );
        assert!(!dir.join("settings.aipanel-tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn creates_settings_when_missing_and_keeps_foreign_handlers() {
        let dir = temp("create");
        let settings = dir.join(".claude/settings.json");
        let exe = dir.join("aipanel-agent.exe");
        assert!(install(&settings, &exe, &dir.join("data")).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved["hooks"]["PermissionRequest"][0]["matcher"], "");

        // Чужой обработчик в той же группе не трогаем.
        let mut cfg = saved;
        cfg["hooks"]["PermissionRequest"][0]["hooks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type": "command", "command": "other.ps1"}));
        write_settings(&settings, &cfg).unwrap();
        assert!(install(&settings, &exe, &dir.join("data")).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        let list = saved["hooks"]["PermissionRequest"][0]["hooks"]
            .as_array()
            .unwrap();
        assert_eq!(list.len(), 2);
        assert!(list.iter().any(|h| h["command"] == "other.ps1"));
        assert!(uninstall(&settings).unwrap());
        let saved: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        let list = saved["hooks"]["PermissionRequest"][0]["hooks"]
            .as_array()
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["command"], "other.ps1");
        let _ = fs::remove_dir_all(&dir);
    }
}
