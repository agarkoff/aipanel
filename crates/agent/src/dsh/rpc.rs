//! JSON-RPC 2.0 поверх stdio процесса `dsh --profile sdk`.
//!
//! Транспорт тот же, что у `codex app-server`, но DSH чаще присылает запросы
//! с произвольными id (строки `req_…` и числа), поэтому id в событиях хранится
//! как `serde_json::Value`.

use std::{
    collections::HashMap,
    path::Path,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{broadcast, mpsc, oneshot},
};

const EVENTS: usize = 4096;

#[derive(Clone, Debug)]
pub struct Event {
    pub method: String,
    pub params: Value,
    pub id: Option<Value>,
}

struct Pending {
    tx: oneshot::Sender<Result<Value, String>>,
}

/// Клиент к одному процессу `dsh`.
pub struct Rpc {
    tx: mpsc::UnboundedSender<String>,
    pending: Mutex<HashMap<String, Pending>>,
    events: broadcast::Sender<Event>,
    next: AtomicU64,
    alive: AtomicBool,
    stderr: Mutex<String>,
    child: Mutex<Option<Child>>,
}

fn id_key(id: &Value) -> Option<String> {
    match id {
        Value::Number(n) => Some(format!("n:{n}")),
        Value::String(s) => Some(format!("s:{s}")),
        _ => None,
    }
}

impl Rpc {
    pub fn start(bin: &str, args: &[String], home: Option<&Path>) -> Result<Arc<Self>, String> {
        let mut cmd = build_command(bin, args, home);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        crate::platform::no_window(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("DSH не запустился ({bin}): {e}"))?;
        let stdin = child.stdin.take().ok_or("dsh: нет stdin")?;
        let stdout = child.stdout.take().ok_or("dsh: нет stdout")?;
        let stderr = child.stderr.take().ok_or("dsh: нет stderr")?;
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        let (events, _) = broadcast::channel(EVENTS);
        let rpc = Arc::new(Self {
            tx,
            pending: Mutex::new(HashMap::new()),
            events,
            next: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            stderr: Mutex::new(String::new()),
            child: Mutex::new(Some(child)),
        });

        tokio::spawn(async move {
            let mut stdin = stdin;
            let mut rx = rx;
            while let Some(line) = rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
        });

        let reader = Arc::clone(&rpc);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                reader.dispatch(&line);
            }
            reader.finish("процесс DSH завершился");
        });

        let logger = Arc::clone(&rpc);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                logger.note_stderr(&line);
            }
        });

        Ok(rpc)
    }

    fn dispatch(&self, line: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(obj) = msg.as_object() else {
            return;
        };
        match (obj.get("id"), obj.get("method")) {
            (Some(id), None) => {
                let Some(key) = id_key(id) else { return };
                let result = if let Some(error) = obj.get("error") {
                    Err(error_text(error))
                } else {
                    Ok(obj.get("result").cloned().unwrap_or(Value::Null))
                };
                let pending = self.pending.lock().unwrap().remove(&key);
                if let Some(pending) = pending {
                    let _ = pending.tx.send(result);
                }
            }
            (id, Some(method)) => {
                let method = method.as_str().unwrap_or_default().to_owned();
                if method.is_empty() {
                    return;
                }
                let params = obj.get("params").cloned().unwrap_or(Value::Null);
                let _ = self.events.send(Event {
                    method,
                    params,
                    id: id.cloned(),
                });
            }
            _ => {}
        }
    }

    fn finish(&self, reason: &str) {
        self.alive.store(false, Ordering::Relaxed);
        let mut pending = self.pending.lock().unwrap();
        for (_, p) in pending.drain() {
            let _ = p.tx.send(Err(reason.to_owned()));
        }
        let _ = self.events.send(Event {
            method: "server/exited".into(),
            params: json!({ "reason": reason }),
            id: None,
        });
    }

    fn note_stderr(&self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let mut tail = self.stderr.lock().unwrap();
        tail.push_str(line);
        tail.push('\n');
        if tail.len() > 4000 {
            let mut cut = tail.len() - 4000;
            while !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail.drain(..cut);
        }
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    pub fn stderr(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn shutdown(&self) {
        self.alive.store(false, Ordering::Relaxed);
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.start_kill();
        }
        let _ = self.events.send(Event {
            method: "server/exited".into(),
            params: json!({ "reason": "остановлен" }),
            id: None,
        });
    }

    pub async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        if !self.alive() {
            return Err(self.dead_reason(method));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let key = format!("n:{id}");
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(key.clone(), Pending { tx });
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if self.tx.send(msg.to_string()).is_err() {
            self.pending.lock().unwrap().remove(&key);
            return Err(self.dead_reason(method));
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(self.dead_reason(method)),
            Err(_) => {
                self.pending.lock().unwrap().remove(&key);
                Err(format!(
                    "{method}: нет ответа за {} с",
                    timeout.as_secs().max(1)
                ))
            }
        }
    }

    fn dead_reason(&self, method: &str) -> String {
        let tail = self.stderr();
        let detail = tail.lines().last().unwrap_or_default();
        if detail.is_empty() {
            format!("процесс DSH не работает ({method})")
        } else {
            format!("процесс DSH не работает ({method}): {detail}")
        }
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn respond(&self, id: Value, result: Value) {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn respond_error(&self, id: Value, code: i64, message: &str) {
        self.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }));
    }

    #[allow(clippy::needless_pass_by_value)]
    fn send(&self, msg: Value) {
        let _ = self.tx.send(msg.to_string());
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        crate::util::log("dsh: процесс остановлен");
    }
}

fn build_command(bin: &str, args: &[String], home: Option<&Path>) -> Command {
    #[cfg(windows)]
    let mut cmd = {
        let lower = bin.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let path = std::path::Path::new(bin);
            let desktop = path
                .ancestors()
                .nth(5)
                .filter(|root| {
                    root.join("DeepSeek Harness.exe").is_file()
                        && root.join("resources").join("app.asar").is_file()
                });
            // Установка десктопного приложения: запускаем его же Electron в
            // режиме Node напрямую, без cmd.exe (меньше проблем с кавычками
            // в пути `Program Files` и дочерними процессами).
            if let Some(root) = desktop {
                let mut c = Command::new(root.join("DeepSeek Harness.exe"));
                c.env("ELECTRON_RUN_AS_NODE", "1");
                c.arg("--expose-internals");
                c.arg(
                    root.join("resources")
                        .join("app.asar")
                        .join("dsh/node_modules/@deepseek-ai/dsh-desktop-host/lib/cli.js"),
                );
                c.args(args);
                c
            } else {
                let mut raw = format!("\"{}\"", bin.replace('"', "\\\""));
                for arg in args {
                    raw.push(' ');
                    raw.push_str(&quote_cmd(arg));
                }
                let mut c = Command::new("cmd.exe");
                c.arg("/D").arg("/S").arg("/C");
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    c.as_std_mut().raw_arg(raw);
                }
                c
            }
        } else {
            let mut c = Command::new(bin);
            c.args(args);
            c
        }
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new(bin);
        c.args(args);
        c
    };
    if let Some(home) = home {
        cmd.env("DSH_HOME", home);
    }
    cmd
}

#[cfg(windows)]
fn quote_cmd(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".into();
    }
    if arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '\\'))
    {
        return arg.to_owned();
    }
    format!("\"{}\"", arg.replace('"', "\\\""))
}

fn error_text(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("ошибка DSH");
    match error.get("data") {
        Some(data) if !data.is_null() => format!("{message}: {data}"),
        _ => message.to_owned(),
    }
}
