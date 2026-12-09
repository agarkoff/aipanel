//! Разбор ответов `codex app-server`: элементы ленты, разрешения, модели,
//! лимиты и описание потока для списка сессий. Здесь нет запросов и состояния —
//! только JSON в структуры панели.

use aipanel_proto::{
    Item, Limits, Meter, ModelInfo, Prompt, PromptField, PromptOption, SessionInfo, Subagent,
    TotalUsage, TurnUsage,
};
use serde_json::Value;

use crate::util::{basename, now_ms, pretty_json, truncate};

/// Сколько текста результата команды отдаём панели: остальное она не покажет,
/// а трафик между агентом и сервером — общий на все сессии.
const RESULT_LIMIT: usize = 20_000;

/// Верхняя граница текста одного элемента ленты.
const TEXT_LIMIT: usize = 20_000;

/// Описание потока для списка сессий.
pub(super) fn session(thread: &Value) -> Option<SessionInfo> {
    let id = thread["id"].as_str().filter(|id| !id.is_empty())?;
    let cwd = thread["cwd"].as_str().unwrap_or_default();
    let title = thread["name"]
        .as_str()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| thread["preview"].as_str().filter(|p| !p.trim().is_empty()))
        .map_or_else(|| basename(cwd).to_owned(), str::to_owned);
    let parent = thread["forkedFromId"]
        .as_str()
        .filter(|p| !p.is_empty())
        .map(|p| format!("codex:{p}"));
    Some(SessionInfo {
        key: format!("codex:{id}"),
        tool: "codex".into(),
        title: truncate(&title, 200),
        cwd: cwd.to_owned(),
        status: status(thread).into(),
        // Отдельного процесса у сессии нет: закрывать нечего, окна тоже нет.
        live: false,
        updated_at: thread["updatedAt"].as_i64().unwrap_or(0) * 1000,
        delivery: "api".into(),
        model: thread["model"].as_str().unwrap_or_default().to_owned(),
        turn: None,
        total: None,
        repo: None,
        parent,
        fork_at: None,
    })
}

/// Состояние потока для панели: `busy`, `idle` или `stopped`.
fn status(thread: &Value) -> &'static str {
    let kind = thread["status"]["type"]
        .as_str()
        .or_else(|| thread["status"].as_str())
        .unwrap_or_default();
    match kind {
        "active" => "busy",
        "systemError" => "stopped",
        _ => "idle",
    }
}

/// Элементы всей истории потока: ходы идут по порядку, элементы внутри хода —
/// тоже, так что лента получается сразу в хронологическом порядке.
pub(super) fn thread_items(thread: &Value) -> Vec<Item> {
    let mut out = Vec::new();
    for turn in thread["turns"].as_array().into_iter().flatten() {
        append_turn(turn, &mut out);
    }
    out
}

/// Ходы потока по отдельности: по ним собирается первая страница ленты и
/// догрузка ранних сообщений. Пустой id хода — служебный случай, панели он не
/// нужен, но ходы с ним всё равно отдаём.
pub(super) fn thread_turns(thread: &Value) -> Vec<(String, Vec<Item>)> {
    let mut out = Vec::new();
    for turn in thread["turns"].as_array().into_iter().flatten() {
        let mut items = Vec::new();
        append_turn(turn, &mut items);
        out.push((
            turn["id"].as_str().unwrap_or_default().to_owned(),
            items,
        ));
    }
    out
}

/// Элементы страницы `thread/items/list`: у каждой записи свой ход и время.
pub(super) fn entries_items(entries: &[Value]) -> Vec<Item> {
    let mut out = Vec::new();
    for entry in entries {
        let ts = entry["startedAtMs"]
            .as_i64()
            .or_else(|| entry["completedAtMs"].as_i64())
            .unwrap_or(0);
        push_item(&entry["item"], ts, &mut out);
    }
    out
}

/// Модель по умолчанию из каталога Codex; пусто — каталог не сказал.
pub(super) fn default_model(v: &Value) -> String {
    let data = v["data"].as_array();
    data.and_then(|models| {
        models
            .iter()
            .find(|m| m["isDefault"].as_bool() == Some(true))
            .or_else(|| models.first())
    })
    .and_then(|m| m["model"].as_str())
    .unwrap_or_default()
    .to_owned()
}

/// Элементы одного хода (ответ `thread/turns/list` и `thread/read`).
pub(super) fn append_turn(turn: &Value, out: &mut Vec<Item>) {
    let started = turn["startedAt"].as_i64().unwrap_or(0) * 1000;
    for item in turn["items"].as_array().into_iter().flatten() {
        let ts = item["startedAtMs"]
            .as_i64()
            .or_else(|| item["completedAtMs"].as_i64())
            .unwrap_or(started);
        push_item(item, ts, out);
    }
    if let Some(error) = turn.get("error").filter(|e| !e.is_null()) {
        let text = error["message"]
            .as_str()
            .or_else(|| error.as_str())
            .unwrap_or("ход завершился ошибкой");
        out.push(item(
            format!("{}:err", turn["id"].as_str().unwrap_or("turn")),
            started,
            "system",
            "error",
            text.to_owned(),
            None,
            None,
        ));
    }
}

/// Один элемент потока Codex превращается в один или два элемента ленты:
/// вызов инструмента и его результат — разные строки панели.
fn push_item(source: &Value, ts: i64, out: &mut Vec<Item>) {
    let id = source["id"].as_str().filter(|id| !id.is_empty()).unwrap_or("");
    if id.is_empty() {
        return;
    }
    let mut push = |suffix: &str, role: &str, kind: &str, text: String, tool: Option<String>, sub: Option<String>| {
        let empty = text.trim().is_empty();
        if empty && kind != "tool_use" && kind != "subagent" && kind != "diff" {
            return;
        }
        out.push(item(
            format!("{id}{suffix}"),
            ts,
            role,
            kind,
            text,
            tool,
            sub,
        ));
    };
    match source["type"].as_str().unwrap_or_default() {
        "userMessage" => push(
            ":u",
            "user",
            "text",
            user_text(&source["content"]),
            None,
            None,
        ),
        "agentMessage" => push(
            ":a",
            "assistant",
            "text",
            truncate(source["text"].as_str().unwrap_or_default(), TEXT_LIMIT),
            None,
            None,
        ),
        "reasoning" => {
            let mut text = join(&source["summary"]);
            if text.trim().is_empty() {
                text = join(&source["content"]);
            }
            push(":t", "assistant", "thinking", text, None, None);
        }
        "plan" => push(
            ":p",
            "assistant",
            "thinking",
            format!("План:\n{}", source["text"].as_str().unwrap_or_default()),
            None,
            None,
        ),
        "commandExecution" => {
            let command = source["command"].as_str().unwrap_or_default().to_owned();
            push(
                "",
                "assistant",
                "tool_use",
                command,
                Some("shell".into()),
                None,
            );
            let running = source["status"].as_str() == Some("inProgress");
            let output = source["aggregatedOutput"].as_str().unwrap_or_default();
            let failed = source["status"].as_str() == Some("failed");
            if !running || !output.trim().is_empty() || failed {
                let mut text = output.to_owned();
                if text.trim().is_empty() {
                    text = match (failed, source["exitCode"].as_i64()) {
                        (_, Some(code)) => format!("Код выхода: {code}"),
                        (true, None) => "Команда не выполнилась".into(),
                        _ => String::new(),
                    };
                }
                push(
                    ":r",
                    "tool",
                    "tool_result",
                    truncate(&text, RESULT_LIMIT),
                    None,
                    None,
                );
            }
        }
        "fileChange" => {
            let changes = source["changes"].as_array();
            let paths: Vec<String> = changes
                .into_iter()
                .flatten()
                .filter_map(|c| c["path"].as_str())
                .map(str::to_owned)
                .collect();
            let mut text = String::new();
            if !paths.is_empty() {
                text = format!("Изменить файлы:\n{}", paths.join("\n"));
            }
            push(
                "",
                "assistant",
                "tool_use",
                text,
                Some("apply_patch".into()),
                None,
            );
            for (n, change) in changes.into_iter().flatten().enumerate() {
                let diff = change["diff"].as_str().unwrap_or_default();
                if diff.trim().is_empty() {
                    continue;
                }
                let path = change["path"].as_str().unwrap_or_default();
                push(
                    &format!(":d{n}"),
                    "assistant",
                    "diff",
                    with_headers(diff, path),
                    None,
                    None,
                );
            }
            if source["status"].as_str() == Some("failed") {
                push(
                    ":r",
                    "tool",
                    "tool_result",
                    "Изменения не применились".into(),
                    None,
                    None,
                );
            }
        }
        "mcpToolCall" => {
            let server = source["server"].as_str().unwrap_or("mcp");
            let tool = source["tool"].as_str().unwrap_or_default();
            push(
                "",
                "assistant",
                "tool_use",
                pretty_json(&source["arguments"].to_string()),
                Some(format!("{server}:{tool}")),
                None,
            );
            let mut text = mcp_result(&source["result"]);
            if text.trim().is_empty() {
                source["error"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .clone_into(&mut text);
            }
            push(
                ":r",
                "tool",
                "tool_result",
                truncate(&text, RESULT_LIMIT),
                None,
                None,
            );
        }
        "dynamicToolCall" => {
            let tool = source["tool"].as_str().unwrap_or_default();
            push(
                "",
                "assistant",
                "tool_use",
                pretty_json(&source["arguments"].to_string()),
                Some(tool.to_owned()),
                None,
            );
            let text = content_items(&source["contentItems"]);
            push(
                ":r",
                "tool",
                "tool_result",
                truncate(&text, RESULT_LIMIT),
                None,
                None,
            );
        }
        "webSearch" => {
            let query = source["query"].as_str().unwrap_or_default();
            push(
                "",
                "assistant",
                "tool_use",
                format!("Поиск: {query}"),
                Some("web_search".into()),
                None,
            );
            if let Some(results) = source["results"].as_array().filter(|r| !r.is_empty()) {
                push(
                    ":r",
                    "tool",
                    "tool_result",
                    format!("Результатов: {}", results.len()),
                    None,
                    None,
                );
            }
        }
        "imageView" => push(
            "",
            "assistant",
            "tool_use",
            source["path"].as_str().unwrap_or_default().to_owned(),
            Some("view_image".into()),
            None,
        ),
        "collabAgentToolCall" => {
            let sub = source["receiverThreadIds"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let text = source["prompt"]
                .as_str()
                .filter(|p| !p.trim().is_empty())
                .unwrap_or_else(|| source["tool"].as_str().unwrap_or("Подагент"));
            push(
                ":s",
                "assistant",
                "subagent",
                truncate(text, 400),
                source["tool"].as_str().map(str::to_owned),
                sub.clone(),
            );
            if source["status"].as_str() == Some("completed") {
                push(
                    ":sr",
                    "tool",
                    "subagent_result",
                    "Подагент завершил работу".into(),
                    None,
                    sub,
                );
            }
        }
        "enteredReviewMode" => push(
            ":rev",
            "system",
            "text",
            format!("Режим ревью: {}", source["review"].as_str().unwrap_or_default()),
            None,
            None,
        ),
        "exitedReviewMode" => push(
            ":rev-end",
            "system",
            "text",
            "Ревью закончено".into(),
            None,
            None,
        ),
        "contextCompaction" => push(
            ":compact",
            "system",
            "text",
            "Контекст сжат".into(),
            None,
            None,
        ),
        "imageGeneration" => {
            let path = source["savedPath"].as_str().unwrap_or_default();
            if !path.is_empty() {
                push(
                    "",
                    "assistant",
                    "tool_use",
                    path.to_owned(),
                    Some("image_generation".into()),
                    None,
                );
            }
        }
        // `subAgentActivity` уже выражен карточкой `collabAgentToolCall`, а
        // `hookPrompt`, `functionCallOutput` и `sleep` панели ничего не дают.
        _ => {}
    }
}

/// Элемент ленты из потоковой дельты: текст дорастает до итогового элемента,
/// который придёт в `item/completed` с тем же id.
pub(super) fn stream_item(
    id: String,
    role: &str,
    kind: &str,
    text: &str,
    tool: Option<String>,
) -> Item {
    item(
        id,
        now_ms(),
        role,
        kind,
        truncate(text, TEXT_LIMIT),
        tool,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn item(
    id: String,
    ts: i64,
    role: &str,
    kind: &str,
    text: String,
    tool: Option<String>,
    sub: Option<String>,
) -> Item {
    Item {
        id,
        ts,
        role: role.into(),
        kind: kind.into(),
        text,
        tool,
        sub,
        after: None,
    }
}

/// Текст сообщения пользователя: он бывает из нескольких частей (текст,
/// картинки, упоминания файлов и навыков).
fn user_text(content: &Value) -> String {
    let mut parts = Vec::new();
    for part in content.as_array().into_iter().flatten() {
        let text = match part["type"].as_str().unwrap_or_default() {
            "text" => part["text"].as_str().unwrap_or_default().to_owned(),
            "image" | "localImage" => "[изображение]".into(),
            "audio" | "localAudio" => "[запись]".into(),
            "skill" => format!("[навык {}]", part["name"].as_str().unwrap_or_default()),
            "mention" => format!("@{}", part["name"].as_str().unwrap_or_default()),
            _ => continue,
        };
        if !text.trim().is_empty() {
            parts.push(text);
        }
    }
    truncate(&parts.join("\n"), TEXT_LIMIT)
}

fn join(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Результат вызова MCP: его `content` — массив частей с текстом.
fn mcp_result(result: &Value) -> String {
    let parts = result["content"].as_array().into_iter().flatten();
    let mut texts = Vec::new();
    for part in parts {
        if let Some(text) = part["text"].as_str() {
            texts.push(text.to_owned());
        }
    }
    if texts.is_empty() {
        return pretty_json(&result.to_string());
    }
    texts.join("\n")
}

/// Содержимое ответа динамического инструмента: текст или картинки.
fn content_items(items: &Value) -> String {
    let mut texts = Vec::new();
    for part in items.as_array().into_iter().flatten() {
        match part["type"].as_str().unwrap_or_default() {
            "inputText" => texts.push(part["text"].as_str().unwrap_or_default().to_owned()),
            "inputImage" => texts.push("[изображение]".into()),
            "inputAudio" => texts.push("[запись]".into()),
            _ => {}
        }
    }
    texts.join("\n")
}

/// Патч без заголовков файлов панель не покажет: она берёт имя из `+++`.
fn with_headers(diff: &str, path: &str) -> String {
    if diff.contains("+++ ") || path.is_empty() {
        return diff.to_owned();
    }
    format!("--- a/{path}\n+++ b/{path}\n{diff}")
}

/// Подагенты потока: вызовы `collabAgentToolCall` и отметки `subAgentActivity`.
/// Панель показывает их карточками в ленте и списком над полем ввода.
pub(super) fn subagents(thread: &Value) -> Vec<Subagent> {
    use std::collections::HashMap;
    let mut map: HashMap<String, Subagent> = HashMap::new();
    for turn in thread["turns"].as_array().into_iter().flatten() {
        let turn_ts = turn["startedAt"].as_i64().unwrap_or(0) * 1000;
        for item in turn["items"].as_array().into_iter().flatten() {
            match item["type"].as_str().unwrap_or_default() {
                "collabAgentToolCall" => {
                    let started = item["startedAtMs"].as_i64().unwrap_or(turn_ts);
                    let done = item["completedAtMs"].as_i64().unwrap_or(0);
                    let active = item["status"].as_str() == Some("inProgress");
                    for id in item["receiverThreadIds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        let entry = map.entry(id.to_owned()).or_insert_with(|| Subagent {
                            id: id.to_owned(),
                            title: String::new(),
                            agent: String::new(),
                            running: false,
                            started_at: 0,
                            ended_at: 0,
                            turn: None,
                        });
                        entry.title = truncate(item["prompt"].as_str().unwrap_or_default(), 400);
                        item["tool"]
                            .as_str()
                            .unwrap_or_default()
                            .clone_into(&mut entry.agent);
                        entry.running = active;                        entry.started_at = started;
                        entry.ended_at = if active { 0 } else { done };
                    }
                }
                "subAgentActivity" => {
                    let Some(id) = item["agentThreadId"].as_str().filter(|id| !id.is_empty()) else {
                        continue;
                    };
                    let entry = map.entry(id.to_owned()).or_insert_with(|| Subagent {
                        id: id.to_owned(),
                        title: String::new(),
                        agent: String::new(),
                        running: false,
                        started_at: 0,
                        ended_at: 0,
                        turn: None,
                    });
                    let ts = item["startedAtMs"].as_i64().unwrap_or(turn_ts);
                    match item["kind"].as_str() {
                        Some("started") => {
                            entry.running = true;
                            if entry.started_at == 0 {
                                entry.started_at = ts;
                            }
                        }
                        Some("completed" | "interrupted") => {
                            entry.running = false;
                            entry.ended_at = ts;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    let mut out: Vec<Subagent> = map.into_values().collect();
    out.sort_by_key(|s| s.started_at);
    out
}

/// Модель и самое быстрое усилие для служебной генерации (название копии):
/// каталожная модель по умолчанию и `low`, если модель его поддерживает.
pub(super) fn title_model(v: &Value) -> (String, Option<String>) {
    let data = v["data"].as_array();
    let Some(model) = data.and_then(|models| {
        models
            .iter()
            .find(|m| m["isDefault"].as_bool() == Some(true))
            .or_else(|| models.first())
    }) else {
        return (String::new(), None);
    };
    let id = model["model"].as_str().unwrap_or_default().to_owned();
    let efforts: Vec<&str> = model["supportedReasoningEfforts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["reasoningEffort"].as_str())
        .collect();
    let effort = efforts
        .iter()
        .find(|e| **e == "low")
        .or_else(|| efforts.first())
        .map(|e| (*e).to_owned());
    (id, effort)
}

/// Модели из `model/list`. Провайдер у Codex один — тот, на который подписан
/// аккаунт; в панели он нужен для подписи `провайдер/модель`.
pub(super) fn models(v: &Value) -> Vec<ModelInfo> {
    let mut out = Vec::new();
    for m in v["data"].as_array().into_iter().flatten() {
        let Some(id) = m["model"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let name = m["displayName"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(id);
        out.push(ModelInfo {
            provider: "openai".into(),
            id: id.to_owned(),
            name: name.to_owned(),
        });
    }
    out
}

/// Остаток лимитов подписки: окна `primary` (5 часов) и `secondary` (неделя).
pub(super) fn limits(v: &Value) -> Option<Limits> {
    let limits = &v["rateLimits"];
    let mut meters = Vec::new();
    for (key, fallback) in [("primary", "5 ч"), ("secondary", "неделя")] {
        let window = &limits[key];
        let Some(used) = window["usedPercent"].as_f64() else {
            continue;
        };
        let label = window["windowDurationMins"]
            .as_i64()
            .map_or(fallback, |mins| match mins {
                0..=360 => "5 ч",
                361..=1440 => "сутки",
                _ => "неделя",
            });
        meters.push(Meter {
            label: label.to_owned(),
            // Процент уже приведён к 0–100, поэтому приведение безопасно.
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "процент после clamp лежит в 0–100"
            )]
            left: (100.0 - used).clamp(0.0, 100.0) as u8,
            resets_at: window["resetsAt"]
                .as_i64()
                .filter(|t| *t > 0)
                .map_or(0, |t| t * 1000),
        });
    }
    if meters.is_empty() {
        return None;
    }
    Some(Limits {
        tool: "codex".into(),
        title: "Codex".into(),
        meters,
        updated_at: now_ms(),
    })
}

/// Токены хода из `thread/tokenUsage/updated`.
pub(super) fn turn_usage(v: &Value) -> Option<TurnUsage> {
    let last = &v["last"];
    let count = |key: &str| last[key].as_u64().unwrap_or(0);
    let input = count("inputTokens") + count("cachedInputTokens") + count("cacheWriteInputTokens");
    let output = count("outputTokens") + count("reasoningOutputTokens");
    (input > 0 || output > 0).then_some(TurnUsage {
        started_at: now_ms(),
        input,
        output,
    })
}

/// Суммарные токены потока из того же уведомления.
pub(super) fn total_usage(v: &Value) -> Option<TotalUsage> {
    let total = &v["total"];
    let count = |key: &str| total[key].as_u64().unwrap_or(0);
    let usage = TotalUsage {
        input: count("inputTokens") + count("cachedInputTokens") + count("cacheWriteInputTokens"),
        output: count("outputTokens") + count("reasoningOutputTokens"),
    };
    (usage.input > 0 || usage.output > 0).then_some(usage)
}

/// Разрешение Codex — карточка для панели. `kind` решает, как ответить:
/// `once` — этот вызов, `always` — до конца сессии, `reject` — отказ.
pub(super) fn permission(id: u64, method: &str, params: &Value) -> Option<Prompt> {
    let (title, text) = match method {
        "item/commandExecution/requestApproval" => {
            let reason = params["reason"].as_str().unwrap_or_default().trim();
            let command = params["command"].as_str().unwrap_or_default();
            let cwd = params["cwd"].as_str().unwrap_or_default();
            let mut text = String::new();
            if !reason.is_empty() {
                text.push_str(reason);
                text.push_str("\n\n");
            }
            text.push_str(command);
            if !cwd.is_empty() {
                text.push_str(&format!("\n\nКаталог: {cwd}"));
            }
            ("Codex просит разрешение", text)
        }
        "item/fileChange/requestApproval" => {
            let reason = params["reason"].as_str().unwrap_or_default().trim();
            let root = params["grantRoot"].as_str().unwrap_or_default();
            let mut text = String::from("Изменить файлы проекта");
            if !reason.is_empty() {
                text.push_str(":\n");
                text.push_str(reason);
            }
            if !root.is_empty() {
                text.push_str(&format!("\n\nЗапись разрешена в: {root}"));
            }
            ("Codex хочет изменить файлы", text)
        }
        _ => return None,
    };
    let session_wide = params["availableDecisions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|d| d.as_str() == Some("acceptForSession") || d.get("acceptWithExecpolicyAmendment").is_some());
    Some(Prompt {
        id: format!("r{id}"),
        kind: "permission".into(),
        title: title.into(),
        text,
        fields: Vec::new(),
        save: if session_wide {
            vec!["до конца сессии".into()]
        } else {
            Vec::new()
        },
    })
}

/// Вопрос Codex (`request_user_input`) — форма с вариантами. Ответ панели —
/// объект «id вопроса → выбранное»; Codex ждёт массив строк на каждый вопрос.
pub(super) fn form(id: u64, params: &Value) -> Option<Prompt> {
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
        let custom = question["isOther"].as_bool().unwrap_or(false);
        // Несколько вариантов выбирают только там, где их действительно
        // несколько; один вопрос с вариантами — это выбор одного.
        let kind = if options.len() > 1 && !custom {
            "multiselect"
        } else {
            "string"
        };
        fields.push(PromptField {
            key: key.to_owned(),
            kind: kind.into(),
            title: question["question"].as_str().unwrap_or_default().to_owned(),
            tab: question["header"].as_str().unwrap_or_default().to_owned(),
            description: String::new(),
            required: true,
            hidden: false,
            custom,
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
        id: format!("r{id}"),
        kind: "form".into(),
        title: "Codex спрашивает".into(),
        text: String::new(),
        fields,
        save: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_items_follow_turns_and_tools() {
        let thread = serde_json::json!({
            "turns": [{
                "id": "t1",
                "startedAt": 1_700_000_000,
                "items": [
                    {
                        "type": "userMessage",
                        "id": "u1",
                        "content": [{ "type": "text", "text": "привет" }],
                    },
                    {
                        "type": "reasoning",
                        "id": "r1",
                        "summary": ["думаю"],
                    },
                    {
                        "type": "commandExecution",
                        "id": "c1",
                        "command": "cargo test",
                        "cwd": "C:/p",
                        "status": "completed",
                        "exitCode": 0,
                        "aggregatedOutput": "ok",
                        "commandActions": [],
                    },
                    {
                        "type": "agentMessage",
                        "id": "a1",
                        "text": "готово",
                    },
                ],
            }],
        });
        let items = thread_items(&thread);
        let kinds: Vec<(&str, &str)> = items
            .iter()
            .map(|i| (i.role.as_str(), i.kind.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("user", "text"),
                ("assistant", "thinking"),
                ("assistant", "tool_use"),
                ("tool", "tool_result"),
                ("assistant", "text"),
            ]
        );
        // Вызов и результат инструмента связаны суффиксом `:r`.
        assert_eq!(items[2].id, "c1");
        assert_eq!(items[3].id, "c1:r");
        assert_eq!(items[2].tool.as_deref(), Some("shell"));
        // Время хода в секундах превращается в миллисекунды.
        assert_eq!(items[0].ts, 1_700_000_000_000);
    }

    #[test]
    fn diffs_get_file_headers() {
        let thread = serde_json::json!({
            "turns": [{
                "id": "t1",
                "startedAt": 0,
                "items": [{
                    "type": "fileChange",
                    "id": "f1",
                    "status": "completed",
                    "changes": [{
                        "path": "src/lib.rs",
                        "kind": { "type": "update" },
                        "diff": "@@ -1 +1 @@\n-old\n+new\n",
                    }],
                }],
            }],
        });
        let items = thread_items(&thread);
        let diff = items.iter().find(|i| i.kind == "diff").expect("дифф");
        assert!(diff.text.contains("+++ b/src/lib.rs"), "{}", diff.text);
    }

    #[test]
    fn approval_prompt_offers_session_wide_answer() {
        let params = serde_json::json!({
            "threadId": "t",
            "command": "rm -rf build",
            "cwd": "C:/p",
            "reason": "нужно почистить",
            "availableDecisions": ["accept", "acceptForSession", "decline"],
        });
        let prompt = permission(7, "item/commandExecution/requestApproval", &params).unwrap();
        assert_eq!(prompt.id, "r7");
        assert_eq!(prompt.kind, "permission");
        assert!(prompt.text.contains("rm -rf build"));
        assert_eq!(prompt.save, vec!["до конца сессии"]);
        // Без `acceptForSession` кнопки «всегда» быть не должно.
        let params = serde_json::json!({ "command": "ls", "availableDecisions": ["accept", "cancel"] });
        let prompt = permission(8, "item/commandExecution/requestApproval", &params).unwrap();
        assert!(prompt.save.is_empty());
    }

    #[test]
    fn user_input_becomes_form() {
        let params = serde_json::json!({
            "questions": [{
                "id": "q1",
                "header": "Ветка",
                "question": "Куда коммитить?",
                "isOther": true,
                "options": [
                    { "label": "master", "description": "основная" },
                    { "label": "dev", "description": "" }
                ],
            }],
        });
        let prompt = form(3, &params).unwrap();
        assert_eq!(prompt.id, "r3");
        assert_eq!(prompt.kind, "form");
        assert_eq!(prompt.fields.len(), 1);
        assert_eq!(prompt.fields[0].tab, "Ветка");
        assert_eq!(prompt.fields[0].options.len(), 2);
        assert!(prompt.fields[0].custom);
        // Своё значение при вариантах — строковое поле, а не множественный выбор.
        assert_eq!(prompt.fields[0].kind, "string");
    }

    #[test]
    fn limits_become_meters() {
        let v = serde_json::json!({
            "rateLimits": {
                "primary": { "usedPercent": 40.0, "windowDurationMins": 300, "resetsAt": 1_700_000_000 },
                "secondary": { "usedPercent": 0.0, "windowDurationMins": 10080, "resetsAt": 1_700_600_000 }
            }
        });
        let limits = limits(&v).unwrap();
        assert_eq!(limits.tool, "codex");
        assert_eq!(limits.meters.len(), 2);
        assert_eq!(limits.meters[0].label, "5 ч");
        assert_eq!(limits.meters[0].left, 60);
        assert_eq!(limits.meters[0].resets_at, 1_700_000_000_000);
        assert_eq!(limits.meters[1].label, "неделя");
        assert_eq!(limits.meters[1].left, 100);
    }

    #[test]
    fn models_and_default_model() {
        let v = serde_json::json!({
            "data": [
                { "model": "gpt-a", "displayName": "GPT A" },
                { "model": "gpt-b", "displayName": "GPT B", "isDefault": true }
            ]
        });
        let models = models(&v);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].provider, "openai");
        assert_eq!(models[0].id, "gpt-a");
        assert_eq!(default_model(&v), "gpt-b");
    }

    #[test]
    fn subagents_collect_calls_and_activities() {
        let thread = serde_json::json!({
            "turns": [{
                "id": "t1",
                "startedAt": 1_700_000_000,
                "items": [
                    {
                        "type": "collabAgentToolCall",
                        "id": "c1",
                        "tool": "spawn_agent",
                        "prompt": "проверь тесты",
                        "status": "completed",
                        "receiverThreadIds": ["sub1"],
                        "senderThreadId": "main",
                        "agentsStates": {}
                    },
                    {
                        "type": "subAgentActivity",
                        "id": "s1",
                        "agentThreadId": "sub2",
                        "agentPath": "/root",
                        "kind": "started",
                        "startedAtMs": 1_700_000_001_000_i64
                    }
                ]
            }]
        });
        let subs = subagents(&thread);
        assert_eq!(subs.len(), 2);
        let by_id = |id: &str| subs.iter().find(|s| s.id == id).unwrap();
        assert_eq!(by_id("sub1").title, "проверь тесты");
        assert_eq!(by_id("sub1").agent, "spawn_agent");
        assert!(!by_id("sub1").running);
        assert_eq!(by_id("sub1").started_at, 1_700_000_000_000);
        assert!(by_id("sub2").running);
        assert_eq!(by_id("sub2").started_at, 1_700_000_001_000);
    }

    #[test]
    fn title_model_takes_the_fastest_effort() {
        let v = serde_json::json!({
            "data": [
                { "model": "gpt-a", "supportedReasoningEfforts": [{ "reasoningEffort": "high" }] },
                {
                    "model": "gpt-b",
                    "isDefault": true,
                    "supportedReasoningEfforts": [
                        { "reasoningEffort": "high" },
                        { "reasoningEffort": "low" }
                    ]
                }
            ]
        });
        assert_eq!(title_model(&v), ("gpt-b".to_owned(), Some("low".to_owned())));
        let v = serde_json::json!({
            "data": [{ "model": "gpt-a", "supportedReasoningEfforts": [{ "reasoningEffort": "medium" }] }]
        });
        assert_eq!(
            title_model(&v),
            ("gpt-a".to_owned(), Some("medium".to_owned()))
        );
        assert_eq!(
            title_model(&serde_json::json!({ "data": [] })),
            (String::new(), None)
        );
    }

    #[test]
    fn session_status_and_title() {
        let thread = serde_json::json!({
            "id": "abc",
            "cwd": "C:/work/demo",
            "preview": "первый вопрос",
            "updatedAt": 1_700_000_000,
            "status": { "type": "active" },
            "model": "gpt-6",
            "forkedFromId": null,
        });
        let info = session(&thread).unwrap();
        assert_eq!(info.key, "codex:abc");
        assert_eq!(info.status, "busy");
        assert_eq!(info.title, "первый вопрос");
        assert_eq!(info.updated_at, 1_700_000_000_000);
        assert!(!info.live);
        assert_eq!(info.delivery, "api");
    }
}
