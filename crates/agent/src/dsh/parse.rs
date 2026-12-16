//! Разбор логов сессий DSH (`session.v4.jsonl.zstd`) и настроек профиля.

use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use aipanel_proto::{Item, ModelInfo, TotalUsage, TurnUsage};
use serde_json::Value;

use crate::util::{self, basename, truncate};

const TEXT_LIMIT: usize = 20_000;
const RESULT_LIMIT: usize = 20_000;

#[derive(Clone, Default)]
pub(super) struct Parsed {
    pub id: String,
    pub cwd: String,
    pub title: String,
    pub provider: String,
    pub model: String,
    pub effort: Option<String>,
    pub updated_at: i64,
    pub parent: Option<String>,
    pub is_subagent: bool,
    pub fork_at: Option<i64>,
    pub total: Option<TotalUsage>,
    pub turn: Option<TurnUsage>,
    pub has_open_turn: bool,
    pub items: Vec<Item>,
}

struct TurnWork {
    started_at: i64,
    last_input: u64,
    output: u64,
    has_usage: bool,
    saw_usage: bool,
}

#[derive(Default)]
struct CallMeta {
    name: String,
    path: String,
    content: String,
}

#[derive(Default)]
pub(super) struct SessionParser {
    parsed: Parsed,
    items: Vec<Item>,
    pending: HashMap<String, CallMeta>,
    total_input: u64,
    total_output: u64,
    current_turn: Option<TurnWork>,
    last_turn: Option<TurnUsage>,
    first_user: Option<String>,
}

impl SessionParser {
    pub fn new(header: &Value) -> Self {
        let id = header["id"].as_str().unwrap_or_default().to_owned();
        let cwd = header["cwd"].as_str().unwrap_or_default().to_owned();
        let created_at = header["createdAt"].as_i64().unwrap_or(0);
        let parent = header["parentSession"]
            .as_str()
            .filter(|p| !p.is_empty())
            .map(str::to_owned);
        let origin = header["origin"].as_str();
        let mut p = Self {
            parsed: Parsed {
                id,
                cwd,
                updated_at: created_at,
                parent,
                is_subagent: origin == Some("subagent"),
                ..Parsed::default()
            },
            ..Self::default()
        };
        if p.parsed.is_subagent {
            p.parsed.parent = None;
        }
        p
    }

    pub fn push(&mut self, event: &Value) {
        let Some(kind) = event["type"].as_str() else {
            return;
        };
        let data = &event["data"];
        let seq = event["seq"].as_i64().unwrap_or(0);
        let time = event["time"].as_i64().unwrap_or(0);
        if time > self.parsed.updated_at {
            self.parsed.updated_at = time;
        }
        match kind {
            "session/title" => {
                if let Some(title) = data["title"].as_str().filter(|t| !t.trim().is_empty()) {
                    title.trim().clone_into(&mut self.parsed.title);
                }
            }
            "working-directory/change" | "workspace-root/change" => {
                if let Some(cwd) = data["cwd"]
                    .as_str()
                    .or_else(|| data["path"].as_str())
                    .or_else(|| data["directory"].as_str())
                {
                    if !cwd.is_empty() {
                        cwd.clone_into(&mut self.parsed.cwd);
                    }
                }
            }
            "request/context" => self.read_model(data),
            "request/header" => {
                if let Some(config) = data["header"].get("config") {
                    self.read_model(config);
                }
            }
            "model/selection" => {
                if let Some(selection) = data.get("selection") {
                    self.read_model(selection);
                } else {
                    self.read_model(data);
                }
            }
            "turn/start" => {
                self.parsed.has_open_turn = true;
                self.current_turn = Some(TurnWork {
                    started_at: time,
                    last_input: 0,
                    output: 0,
                    has_usage: false,
                    saw_usage: false,
                });
            }
            "turn/end" => {
                self.parsed.has_open_turn = false;
                if let Some(turn) = self.current_turn.take() {
                    if turn.has_usage {
                        self.last_turn = Some(TurnUsage {
                            started_at: turn.started_at,
                            input: turn.last_input,
                            output: turn.output,
                        });
                    }
                }
                let reason = data["reason"].get("kind").and_then(Value::as_str);
                if reason == Some("error") {
                    let error = &data["reason"]["error"];
                    let text = error["message"]
                        .as_str()
                        .or_else(|| error.as_str())
                        .unwrap_or("ход завершился ошибкой");
                    self.items.push(Item {
                        id: format!("s{seq}:err"),
                        ts: time,
                        role: "system".into(),
                        kind: "error".into(),
                        text: truncate(text, TEXT_LIMIT),
                        tool: None,
                        sub: None,
                        after: None,
                    });
                }
            }
            "user/message" => {
                if is_replacement(event) {
                    return;
                }
                if data["source"]["kind"].as_str() != Some("user") {
                    return;
                }
                let text = message_text(&data["content"]);
                if text.trim().is_empty() {
                    return;
                }
                if self.first_user.is_none() {
                    self.first_user = Some(text.clone());
                }
                if let Some(turn) = &mut self.current_turn {
                    if !turn.saw_usage {
                        turn.started_at = time;
                    }
                }
                self.items.push(Item {
                    id: format!("s{seq}:u"),
                    ts: time,
                    role: "user".into(),
                    kind: "text".into(),
                    text: truncate(&text, TEXT_LIMIT),
                    tool: None,
                    sub: None,
                    after: None,
                });
            }
            "assistant/message" => {
                if is_replacement(event) {
                    return;
                }
                let mut texts = Vec::new();
                let mut thoughts = Vec::new();
                for block in data["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    match block["type"].as_str().unwrap_or_default() {
                        "text" => {
                            if let Some(t) = block["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                texts.push(t.to_owned());
                            }
                        }
                        "reasoning" => {
                            if let Some(t) = block["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                thoughts.push(t.to_owned());
                            }
                        }
                        _ => {}
                    }
                }
                if !thoughts.is_empty() {
                    self.items.push(Item {
                        id: format!("s{seq}:t"),
                        ts: time,
                        role: "assistant".into(),
                        kind: "thinking".into(),
                        text: truncate(&thoughts.join("\n\n"), TEXT_LIMIT),
                        tool: None,
                        sub: None,
                        after: None,
                    });
                }
                if !texts.is_empty() {
                    let mut text = texts.join("\n");
                    if data["interrupted"].as_bool() == Some(true) {
                        text.push_str("\n\n[ответ прерван]");
                    }
                    self.items.push(Item {
                        id: format!("s{seq}:a"),
                        ts: time,
                        role: "assistant".into(),
                        kind: "text".into(),
                        text: truncate(&text, TEXT_LIMIT),
                        tool: None,
                        sub: None,
                        after: None,
                    });
                }
                if let Some(usage) = data.get("usage").filter(|u| u.is_object()) {
                    let input = count(usage, "inputTokens")
                        + count(usage, "cacheReadTokens")
                        + count(usage, "cacheWriteTokens");
                    let output = count(usage, "outputTokens");
                    if input > 0 || output > 0 {
                        self.total_input += input;
                        self.total_output += output;
                        let turn = self.current_turn.get_or_insert(TurnWork {
                            started_at: time,
                            last_input: 0,
                            output: 0,
                            has_usage: false,
                            saw_usage: false,
                        });
                        turn.last_input = input;
                        turn.output += output;
                        turn.has_usage = true;
                        turn.saw_usage = true;
                    }
                }
            }
            "tool/call" => {
                let call_id = data["callId"].as_str().unwrap_or_default().to_owned();
                if call_id.is_empty() {
                    return;
                }
                let name = data["name"].as_str().unwrap_or_default().to_owned();
                let raw = data["arguments"].as_str().unwrap_or_default();
                let args: Option<Value> = serde_json::from_str(raw).ok();
                let path = args
                    .as_ref()
                    .and_then(|a| a["file_path"].as_str().or_else(|| a["path"].as_str()))
                    .unwrap_or_default()
                    .to_owned();
                let content = args
                    .as_ref()
                    .and_then(|a| a["content"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                self.pending.insert(
                    call_id.clone(),
                    CallMeta {
                        name: name.clone(),
                        path,
                        content,
                    },
                );
                self.items.push(Item {
                    id: call_id,
                    ts: time,
                    role: "assistant".into(),
                    kind: "tool_use".into(),
                    text: truncate(&tool_input(&name, raw, args.as_ref()), TEXT_LIMIT),
                    tool: Some(name),
                    sub: None,
                    after: None,
                });
            }
            "tool/result" => {
                let message = &data["message"];
                let call_id = message["toolCallId"]
                    .as_str()
                    .or_else(|| data["callId"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                if call_id.is_empty() {
                    return;
                }
                let mut diff_no = 0usize;
                if let Some(diffs) = data["meta"]["diffs"].as_array() {
                    for diff in diffs {
                        let path = diff["path"].as_str().unwrap_or_default();
                        let old = diff["oldText"].as_str().unwrap_or_default();
                        let new = diff["newText"].as_str().unwrap_or_default();
                        if old.is_empty() && new.is_empty() {
                            continue;
                        }
                        let text = if old.is_empty() {
                            util::create_diff(path, new)
                        } else {
                            util::edit_diff(path, old, new)
                        };
                        self.items.push(diff_item(&call_id, diff_no, time, &text));
                        diff_no += 1;
                    }
                }
                if let Some(meta) = self.pending.get(&call_id) {
                    let create = data["meta"]["operation"].as_str() == Some("create");
                    if diff_no == 0
                        && create
                        && meta.name == "write"
                        && !meta.path.is_empty()
                        && !meta.content.is_empty()
                    {
                        let text = util::create_diff(&meta.path, &meta.content);
                        self.items.push(diff_item(&call_id, 0, time, &text));
                    }
                }
                let mut text = message_text(&message["content"]);
                if text.trim().is_empty() && message["isError"].as_bool() == Some(true) {
                    data["error"]["reason"]
                        .as_str()
                        .unwrap_or("вызов завершился ошибкой")
                        .clone_into(&mut text);
                }
                self.items.push(Item {
                    id: format!("{call_id}:r"),
                    ts: time,
                    role: "tool".into(),
                    kind: "tool_result".into(),
                    text: truncate(&text, RESULT_LIMIT),
                    tool: None,
                    sub: None,
                    after: None,
                });
            }
            "session/end-seed" if data["inherited"].as_bool() == Some(true) => {
                self.parsed.fork_at = Some(time);
            }
            _ => {}
        }
    }

    fn read_model(&mut self, data: &Value) {
        if let Some(provider) = data["provider"].as_str().filter(|p| !p.is_empty()) {
            provider.clone_into(&mut self.parsed.provider);
        }
        if let Some(model) = data["model"].as_str().filter(|m| !m.is_empty()) {
            model.clone_into(&mut self.parsed.model);
        }
        if let Some(effort) = data["reasoningEffort"].as_str().filter(|e| !e.is_empty()) {
            self.parsed.effort = Some(effort.to_owned());
        }
    }

    pub fn finish(mut self) -> Parsed {
        if let Some(turn) = self.current_turn.take() {
            if turn.has_usage {
                self.last_turn = Some(TurnUsage {
                    started_at: turn.started_at,
                    input: turn.last_input,
                    output: turn.output,
                });
            }
        }
        self.parsed.turn = self.last_turn;
        self.parsed.total =
            (self.total_input > 0 || self.total_output > 0).then_some(TotalUsage {
                input: self.total_input,
                output: self.total_output,
            });
        if self.parsed.title.is_empty() {
            self.parsed.title = self
                .first_user
                .as_deref()
                .map(|t| {
                    let line = t.lines().find(|l| !l.trim().is_empty()).unwrap_or(t).trim();
                    truncate(line, 80)
                })
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| basename(&self.parsed.cwd).to_owned());
        }
        self.parsed.items = self.items;
        self.parsed
    }
}

fn is_replacement(event: &Value) -> bool {
    event["surfaceOp"].is_object()
}

fn diff_item(call_id: &str, n: usize, ts: i64, text: &str) -> Item {
    Item {
        id: format!("{call_id}:d{n}"),
        ts,
        role: "assistant".into(),
        kind: "diff".into(),
        text: text.to_owned(),
        tool: None,
        sub: None,
        after: None,
    }
}

fn count(usage: &Value, key: &str) -> u64 {
    usage[key].as_u64().unwrap_or(0)
}

fn message_text(content: &Value) -> String {
    let mut parts = Vec::new();
    for block in content.as_array().into_iter().flatten() {
        match block["type"].as_str().unwrap_or_default() {
            "text" => {
                if let Some(text) = block["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    parts.push(text.to_owned());
                }
            }
            "image" => parts.push("[изображение]".into()),
            "audio" => parts.push("[запись]".into()),
            _ => {}
        }
    }
    parts.join("\n")
}

fn tool_input(name: &str, raw: &str, args: Option<&Value>) -> String {
    let arg = |key: &str| args.and_then(|a| a[key].as_str()).unwrap_or_default();
    match name {
        "pwsh" | "bash" => {
            let command = arg("command");
            if command.is_empty() {
                raw.to_owned()
            } else {
                command.to_owned()
            }
        }
        "write" | "edit" | "read" => {
            let path = arg("file_path");
            if path.is_empty() {
                raw.to_owned()
            } else {
                path.to_owned()
            }
        }
        "web_fetch" => {
            let url = arg("url");
            if url.is_empty() {
                raw.to_owned()
            } else {
                url.to_owned()
            }
        }
        "web_search" => {
            let query = arg("query");
            if query.is_empty() {
                raw.to_owned()
            } else {
                query.to_owned()
            }
        }
        "subagent" => {
            let text = arg("description");
            if text.is_empty() {
                let prompt = arg("prompt");
                if prompt.is_empty() {
                    raw.to_owned()
                } else {
                    truncate(prompt, 400)
                }
            } else {
                text.to_owned()
            }
        }
        _ => util::pretty_json(raw),
    }
}

/// Разжимает zstd-лог; оборванный хвост сжатого потока не теряет уже
/// прочитанные события.
fn decompress(bytes: &[u8]) -> Result<Vec<u8>, String> {
    const MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
    if !bytes.starts_with(&MAGIC) {
        return Ok(bytes.to_vec());
    }
    let mut decoder = zstd::stream::read::Decoder::new(bytes).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match decoder.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) => {
                if out.is_empty() {
                    return Err(e.to_string());
                }
                break;
            }
        }
    }
    Ok(out)
}

pub(super) fn parse_session(path: &Path) -> Result<Parsed, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let raw = decompress(&bytes)?;
    let text = String::from_utf8_lossy(&raw);
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(first) = lines.next() else {
        return Err("пустой лог сессии".into());
    };
    let header: Value = serde_json::from_str(first).map_err(|e| e.to_string())?;
    let mut parser = SessionParser::new(&header);
    for line in lines {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        parser.push(&event);
    }
    Ok(parser.finish())
}

pub(super) fn session_file(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(u32, PathBuf)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let base = name.strip_suffix(".zstd").unwrap_or(&name);
        if !(base.ends_with(".jsonl") && base.starts_with("session")) {
            continue;
        }
        let version = base
            .strip_prefix("session.v")
            .and_then(|s| s.strip_suffix(".jsonl"))
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        if best.as_ref().is_none_or(|(seen, _)| *seen < version) {
            best = Some((version, entry.path()));
        }
    }
    best.map(|(_, path)| path)
}

#[derive(Default)]
struct PatchEntry {
    id: String,
    name: String,
    scalars: HashMap<String, String>,
    models: Vec<(String, String)>,
    overrides: Vec<String>,
}

fn strip_yaml_scalar(raw: &str) -> String {
    let mut s = raw.trim();
    // Комментарий после значения; внутри кавычек решётка остаётся частью строки.
    if !(s.starts_with('"') || s.starts_with('\'')) {
        if let Some((head, _)) = s.split_once(" #") {
            s = head.trim();
        }
    }
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s = &s[1..s.len() - 1];
    }
    s.trim().to_owned()
}

fn split_kv(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') || t == "-" {
        return None;
    }
    let t = t.strip_prefix("- ").unwrap_or(t);
    let (k, v) = t.split_once(':')?;
    Some((k.trim(), v.trim()))
}

fn parse_patch(text: &str) -> Vec<PatchEntry> {
    let lines: Vec<&str> = text.lines().collect();
    let mut entries = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let indent = line.len() - line.trim_start().len();
        if indent != 0 || !line.trim_start().starts_with("- ") {
            i += 1;
            continue;
        }
        let mut block: Vec<(usize, &str)> = Vec::new();
        let first = &line[2..];
        block.push((2, first));
        i += 1;
        while i < lines.len() {
            let next = lines[i];
            let next_indent = next.len() - next.trim_start().len();
            if next_indent == 0 && next.trim_start().starts_with("- ") {
                break;
            }
            if !next.trim().is_empty() && !next.trim_start().starts_with('#') {
                block.push((next_indent, next));
            }
            i += 1;
        }
        if let Some(entry) = parse_entry(&block) {
            entries.push(entry);
        }
    }
    entries
}

fn parse_entry(block: &[(usize, &str)]) -> Option<PatchEntry> {
    let mut entry = PatchEntry::default();
    for &(indent, line) in block {
        if indent != 2 {
            continue;
        }
        if let Some((k, v)) = split_kv(line) {
            match k {
                "id" => entry.id = strip_yaml_scalar(v),
                "name" => entry.name = strip_yaml_scalar(v),
                _ => {}
            }
        }
    }
    if entry.id.is_empty() && entry.name.is_empty() {
        return None;
    }
    let mut config_indent: Option<usize> = None;
    let mut mode = String::new();
    let mut list_indent = 0usize;
    let mut item_id = String::new();
    let mut item_name = String::new();
    let mut item_active = false;
    let flush_model = |entry: &mut PatchEntry,
                       item_id: &mut String,
                       item_name: &mut String,
                       item_active: &mut bool| {
        if *item_active && !item_id.is_empty() {
            entry.models.push((std::mem::take(item_id), std::mem::take(item_name)));
        } else {
            item_id.clear();
            item_name.clear();
        }
        *item_active = false;
    };
    for &(indent, line) in block {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if config_indent.is_none() {
            if indent == 2 && split_kv(line).is_some_and(|(k, _)| k == "config") {
                config_indent = Some(indent);
            }
            continue;
        }
        let cfg = config_indent.unwrap_or(2);
        if indent <= cfg {
            if item_active {
                flush_model(&mut entry, &mut item_id, &mut item_name, &mut item_active);
            }
            mode.clear();
            config_indent = None;
            continue;
        }
        let Some((key, value)) = split_kv(line) else {
            continue;
        };
        if !mode.is_empty() && indent <= list_indent {
            if item_active {
                flush_model(&mut entry, &mut item_id, &mut item_name, &mut item_active);
            }
            mode.clear();
        }
        if !mode.is_empty() {
            if mode == "models" {
                if let Some(rest) = trimmed.strip_prefix("- ") {
                    flush_model(&mut entry, &mut item_id, &mut item_name, &mut item_active);
                    item_active = true;
                    if let Some((k, v)) = split_kv(rest) {
                        match k {
                            "id" => item_id = strip_yaml_scalar(v),
                            "name" => item_name = strip_yaml_scalar(v),
                            _ => {}
                        }
                    }
                } else if item_active && indent > list_indent {
                    match key {
                        "id" => item_id = strip_yaml_scalar(value),
                        "name" => item_name = strip_yaml_scalar(value),
                        _ => {}
                    }
                }
                continue;
            }
            if mode == "overrides" {
                if indent == list_indent + 2 && !value.starts_with("!!js") {
                    entry.overrides.push(strip_yaml_scalar(key));
                }
                continue;
            }
        }
        if indent != cfg + 2 {
            continue;
        }
        match key {
            "models" if value.is_empty() => {
                mode = "models".into();
                list_indent = indent;
            }
            "modelOverrides" if value.is_empty() => {
                mode = "overrides".into();
                list_indent = indent;
            }
            "models" | "modelOverrides" => {}
            _ if !value.starts_with("!!js") => {
                entry.scalars.insert(key.to_owned(), strip_yaml_scalar(value));
            }
            _ => {}
        }
    }
    if item_active {
        flush_model(&mut entry, &mut item_id, &mut item_name, &mut item_active);
    }
    Some(entry)
}

#[derive(Clone, Default)]
pub(super) struct Settings {
    pub provider: String,
    pub model: String,
    pub effort: Option<String>,
    pub models: Vec<ModelInfo>,
}

const BUILTIN_MODELS: [(&str, &str); 2] = [
    ("deepseek-flash", "DeepSeek-V4.1-Flash"),
    ("deepseek-v4-pro", "DeepSeek-V4-Pro"),
];

fn builtin_name(id: &str) -> Option<&'static str> {
    BUILTIN_MODELS
        .iter()
        .find(|(model, _)| *model == id)
        .map(|(_, name)| *name)
}

/// Модели и выбор по умолчанию из настроек DSH: берём `profiles/<profile>/
/// cordis.patch.yml` и общий `cordis.patch.yml` (общий главнее).
pub(super) fn load_settings(home: &Path, profile: &str) -> Settings {
    let files = [
        home.join("profiles").join(profile).join("cordis.patch.yml"),
        home.join("cordis.patch.yml"),
    ];
    let mut entries: Vec<PatchEntry> = Vec::new();
    for file in files {
        let Ok(mut f) = File::open(&file) else {
            continue;
        };
        let mut text = String::new();
        if f.read_to_string(&mut text).is_ok() {
            for entry in parse_patch(&text) {
                // Более поздний слой заменяет тот же элемент целиком.
                let same = |e: &PatchEntry| {
                    (!entry.id.is_empty() && e.id == entry.id)
                        || (!entry.name.is_empty() && e.name == entry.name)
                };
                entries.retain(|e| !same(e));
                entries.push(entry);
            }
        }
    }
    let mut settings = Settings::default();
    for entry in &entries {
        let is_default = entry.id == "agent-default-model"
            || entry.name.ends_with("dsh-agent-default-model");
        if is_default {
            if let Some(v) = entry.scalars.get("provider").filter(|v| !v.is_empty()) {
                settings.provider.clone_from(v);
            }
            if let Some(v) = entry.scalars.get("model").filter(|v| !v.is_empty()) {
                settings.model.clone_from(v);
            }
            if let Some(v) = entry.scalars.get("reasoningEffort").filter(|v| !v.is_empty()) {
                settings.effort = Some(v.clone());
            }
        }
    }
    if settings.provider.is_empty() {
        settings.provider = "deepseek-official".into();
    }
    if settings.model.is_empty() {
        settings.model = "deepseek-flash".into();
    }
    let default_provider = settings.provider.clone();
    let mut models: Vec<ModelInfo> = Vec::new();
    // Пользовательские каталоги из настроек провайдеров.
    for entry in &entries {
        let provider = if entry.name.contains("llm-deepseek-api-key")
            || entry.id == "llm-deepseek-api-key"
        {
            "deepseek-official"
        } else if entry.name.contains("llm-deepseek-account")
            || entry.id == "llm-deepseek-account"
        {
            "deepseek-account"
        } else {
            continue;
        };
        if entry.models.is_empty() {
            for (id, name) in BUILTIN_MODELS {
                add_model(&mut models, provider, id, Some(name));
            }
        } else {
            for (id, name) in &entry.models {
                add_model(&mut models, provider, id, Some(name));
            }
        }
        for id in &entry.overrides {
            add_model(&mut models, provider, id, None);
        }
    }
    if models.is_empty() || models.iter().all(|m| m.provider != default_provider) {
        for (id, name) in BUILTIN_MODELS {
            add_model(&mut models, &default_provider, id, Some(name));
        }
    }
    add_model(&mut models, &default_provider, &settings.model, None);
    // Выбранная по умолчанию модель — первой в списке.
    if let Some(pos) = models
        .iter()
        .position(|m| m.provider == default_provider && m.id == settings.model)
    {
        if pos > 0 {
            let first = models.remove(pos);
            models.insert(0, first);
        }
    }
    settings.models = models;
    settings
}

fn add_model(models: &mut Vec<ModelInfo>, provider: &str, id: &str, name: Option<&str>) {
    if id.is_empty() || models.iter().any(|m| m.provider == provider && m.id == id) {
        return;
    }
    let name = name
        .filter(|n| !n.is_empty())
        .or_else(|| builtin_name(id))
        .unwrap_or(id);
    models.push(ModelInfo {
        provider: provider.to_owned(),
        id: id.to_owned(),
        name: name.to_owned(),
    });
}

/// Все возможные каталоги сессий: `$DSH_HOME/sessions/<workspace>/<id>/`.
pub(super) fn session_dirs(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(roots) = std::fs::read_dir(home.join("sessions")) else {
        return out;
    };
    for ws in roots.flatten() {
        let Ok(sessions) = std::fs::read_dir(ws.path()) else {
            continue;
        };
        for dir in sessions.flatten() {
            if dir.path().is_dir() {
                out.push(dir.path());
            }
        }
    }
    out
}

/// Ищет файл сессии с указанным id в `$DSH_HOME/sessions`.
pub(super) fn find_session_file(home: &Path, id: &str) -> Option<PathBuf> {
    let roots = std::fs::read_dir(home.join("sessions")).ok()?;
    for ws in roots.flatten() {
        let dir = ws.path().join(id);
        if let Some(file) = session_file(&dir) {
            return Some(file);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_user_assistant_tools_and_usage() {
        let header = serde_json::json!({
            "type": "session", "version": 4, "id": "session-1",
            "createdAt": 1000, "cwd": "D:\\p", "isSeeded": false
        });
        let mut p = SessionParser::new(&header);
        for event in [
            serde_json::json!({"type":"user/message","seq":1,"time":1100,"data":{"content":[{"type":"text","text":"привет"}],"source":{"kind":"user"}},"surfaceOp":"append"}),
            serde_json::json!({"type":"turn/start","seq":2,"time":1100,"data":{"turn":1}}),
            serde_json::json!({"type":"assistant/message","seq":3,"time":1200,"data":{"message":{"role":"assistant","content":[{"type":"reasoning","text":"думаю"},{"type":"text","text":"готово"}]},"usage":{"inputTokens":10,"cacheReadTokens":5,"outputTokens":7}}}),
            serde_json::json!({"type":"tool/call","seq":4,"time":1300,"data":{"callId":"c1","name":"pwsh","arguments":"{\"command\":\"echo ok\"}"}}),
            serde_json::json!({"type":"tool/result","seq":5,"time":1400,"data":{"message":{"toolCallId":"c1","content":[{"type":"text","text":"ok"}]}}}),
            serde_json::json!({"type":"tool/call","seq":6,"time":1500,"data":{"callId":"c2","name":"edit","arguments":"{\"file_path\":\"a.rs\"}"}}),
            serde_json::json!({"type":"tool/result","seq":7,"time":1600,"data":{"message":{"toolCallId":"c2","content":[{"type":"text","text":"ok"}]},"meta":{"diffs":[{"path":"a.rs","oldText":"x = 1","newText":"x = 2"}]}}}),
            serde_json::json!({"type":"turn/end","seq":8,"time":1700,"data":{"reason":{"kind":"completed"}}}),
        ] {
            p.push(&event);
        }
        let parsed = p.finish();
        assert_eq!(parsed.title, "привет");
        assert_eq!(parsed.total.as_ref().unwrap().input, 15);
        assert_eq!(parsed.total.as_ref().unwrap().output, 7);
        let turn = parsed.turn.unwrap();
        assert_eq!(turn.input, 15);
        assert_eq!(turn.output, 7);
        let kinds: Vec<(&str, &str)> = parsed
            .items
            .iter()
            .map(|i| (i.role.as_str(), i.kind.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("user", "text"),
                ("assistant", "thinking"),
                ("assistant", "text"),
                ("assistant", "tool_use"),
                ("tool", "tool_result"),
                ("assistant", "tool_use"),
                ("assistant", "diff"),
                ("tool", "tool_result"),
            ]
        );
        assert_eq!(parsed.items[4].id, "c1:r");
        assert!(parsed.items[6].text.contains("--- a/a.rs"));
    }

    #[test]
    fn skips_context_messages_and_surface_replacements() {
        let header = serde_json::json!({"id":"s","cwd":"D:\\p","createdAt":1});
        let mut p = SessionParser::new(&header);
        p.push(&serde_json::json!({"type":"user/message","seq":1,"time":2,"data":{"content":[{"type":"text","text":"context"}],"source":{"kind":"runtime-context"}},"surfaceOp":"append"}));
        p.push(&serde_json::json!({"type":"user/message","seq":2,"time":3,"data":{"content":[{"type":"text","text":"old"}],"source":{"kind":"user"}},"surfaceOp":"append"}));
        p.push(&serde_json::json!({"type":"user/message","seq":3,"time":4,"data":{"content":[{"type":"text","text":"compacted"}],"source":{"kind":"user"}},"surfaceOp":{"op":"replace","startSeq":1,"endSeq":2}}));
        let parsed = p.finish();
        assert_eq!(parsed.items.len(), 1);
        assert_eq!(parsed.items[0].text, "old");
    }

    #[test]
    fn parses_profile_settings_models_and_default() {
        let text = r#"
- id: agent-default-model
  name: "@deepseek-ai/dsh-agent-default-model"
  config:
    provider: deepseek-account
    model: deepseek-flash
    reasoningEffort: high
- id: llm-deepseek-api-key
  name: "@deepseek-ai/dsh-llm-deepseek-api-key"
  config:
    models:
      - id: deepseek-chat
        name: DeepSeek Chat
    modelOverrides:
      deepseek-reasoner:
        name: Reasoner
"#;
        let entries = parse_patch(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].scalars.get("provider").map(String::as_str), Some("deepseek-account"));
        assert_eq!(entries[1].models, vec![("deepseek-chat".into(), "DeepSeek Chat".into())]);
        assert_eq!(entries[1].overrides, vec!["deepseek-reasoner"]);
    }
}
