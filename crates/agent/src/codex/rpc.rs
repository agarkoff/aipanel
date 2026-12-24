//! JSON-RPC 2.0 поверх stdio процесса `codex app-server`.
//!
//! Один сервер на агента: сессии Codex — это потоки внутри него, а не процессы
//! на каждую сессию. Сервер запускается при первом обращении и перезапускается,
//! если процесс завершился. Уведомления и встречные запросы сервера (разрешения,
//! вопросы) расходятся подписчикам широковещательного канала: за лентой следят
//! наблюдатели сессий, ответы на разрешения собирает сам бэкенд.

use std::{
    collections::{HashMap, HashSet},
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

use crate::util;

/// Размер очереди событий. Наблюдателей немного, но события идут пачками:
/// поток мыслей и вывод команды приходят кусками по несколько в секунду.
const EVENTS: usize = 4096;

/// Событие сервера: уведомление (`id` пуст) или встречный запрос, на который
/// нужно ответить тем же `id`.
#[derive(Clone, Debug)]
pub struct Event {
    pub method: String,
    pub params: Value,
    pub id: Option<u64>,
}

struct Pending {
    tx: oneshot::Sender<Result<Value, String>>,
}

/// Клиент к одному процессу `codex app-server`.
pub struct Rpc {
    /// Загруженные потоки принадлежат конкретному процессу app-server.
    pub(super) loaded: Mutex<HashSet<String>>,
    // Ход появляется в уведомлении раньше, чем в истории на диске.
    active_turns: Mutex<HashMap<String, String>>,
    tx: mpsc::UnboundedSender<String>,
    pending: Mutex<HashMap<u64, Pending>>,
    events: broadcast::Sender<Event>,
    next: AtomicU64,
    alive: AtomicBool,
    /// Последние строки stderr: по ним видно, почему сервер не поднялся.
    stderr: Mutex<String>,
    /// Процесс живёт, пока живёт клиент: у `Child` включён `kill_on_drop`.
    child: Mutex<Option<Child>>,
}

impl Rpc {
    pub(super) async fn interrupt(&self, thread: &str) -> Result<(), String> {
        let turn = self.active_turns.lock().unwrap().get(thread).cloned();
        let turn = turn.ok_or("В этой сессии Codex нет активного хода у агента")?;
        self.request(
            "turn/interrupt",
            json!({"threadId": thread, "turnId": turn}),
            super::REQUEST_TIMEOUT,
        )
        .await?;
        Ok(())
    }

    async fn resume(&self, id: &str) -> Result<(), String> {
        self.request(
            "thread/resume",
            json!({ "threadId": id }),
            super::START_TIMEOUT,
        )
        .await?;
        self.loaded.lock().unwrap().insert(id.to_owned());
        Ok(())
    }

    pub(super) async fn start_turn(&self, id: &str, params: Value) -> Result<(), String> {
        let loaded = self.loaded.lock().unwrap().contains(id);
        if !loaded {
            // До первого хода у потока может ещё не быть записи.
            if let Err(e) = self.resume(id).await {
                if !e.contains("no rollout") {
                    return Err(e);
                }
            }
        }
        // Только явный отказ для этого потока гарантирует, что ход не начался.
        let missing = format!("thread not found: {id}");
        let mut retried = false;
        loop {
            match self
                .request("turn/start", params.clone(), super::START_TIMEOUT)
                .await
            {
                Err(e) if e == missing => {
                    self.loaded.lock().unwrap().remove(id);
                    if retried {
                        return Err(e);
                    }
                    self.resume(id).await?;
                    retried = true;
                }
                Err(e) => return Err(e),
                Ok(_) => return Ok(()),
            }
        }
    }

    /// Запускает `codex app-server --stdio`. Ошибка запуска — текст для панели:
    /// чаще всего это «не найден codex», и его надо показать человеку.
    pub fn start(bin: &str, home: Option<&Path>) -> Result<Arc<Self>, String> {
        let mut cmd = Command::new(bin);
        cmd.arg("app-server")
            .arg("--stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(home) = home {
            cmd.env("CODEX_HOME", home);
        }
        crate::platform::no_window(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("codex не запустился ({bin}): {e}"))?;
        let stdin = child.stdin.take().ok_or("codex: нет stdin")?;
        let stdout = child.stdout.take().ok_or("codex: нет stdout")?;
        let stderr = child.stderr.take().ok_or("codex: нет stderr")?;
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        let (events, _) = broadcast::channel(EVENTS);
        let rpc = Arc::new(Self {
            tx,
            loaded: Mutex::default(),
            active_turns: Mutex::default(),
            pending: Mutex::new(HashMap::new()),
            events,
            next: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            stderr: Mutex::new(String::new()),
            child: Mutex::new(Some(child)),
        });

        // Писатель: одна строка JSON на сообщение.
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

        // Читатель: ответы по id, остальное — подписчикам.
        let reader = Arc::clone(&rpc);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                reader.dispatch(&line);
            }
            reader.finish("codex app-server завершился");
        });

        // stderr — только в лог: сервер пишет туда версию, адреса и ошибки.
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
            // Ответ на наш запрос.
            (Some(id), None) => {
                let Some(id) = id.as_u64() else { return };
                let result = if let Some(error) = obj.get("error") {
                    Err(error_text(error))
                } else {
                    Ok(obj.get("result").cloned().unwrap_or(Value::Null))
                };
                let pending = self.pending.lock().unwrap().remove(&id);
                if let Some(pending) = pending {
                    let _ = pending.tx.send(result);
                }
            }
            // Уведомление или встречный запрос.
            (id, Some(method)) => {
                let method = method.as_str().unwrap_or_default().to_owned();
                if method.is_empty() {
                    return;
                }
                let params = obj.get("params").cloned().unwrap_or(Value::Null);
                if matches!(method.as_str(), "turn/started" | "turn/completed") {
                    if let (Some(thread), Some(turn)) =
                        (params["threadId"].as_str(), params["turn"]["id"].as_str())
                    {
                        let mut active = self.active_turns.lock().unwrap();
                        if method == "turn/started" {
                            active.insert(thread.to_owned(), turn.to_owned());
                        } else if active.get(thread).is_some_and(|id| id == turn) {
                            active.remove(thread);
                        }
                    }
                }
                let _ = self.events.send(Event {
                    method,
                    params,
                    id: id.and_then(Value::as_u64),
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
        // Держим хвост: по нему объясняем, почему сервер не поднялся.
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

    /// Останавливает сервер: неудачное рукопожатие не должно оставлять
    /// работающий процесс, который никто не использует.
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

    /// Запрос с ответом. `timeout` — не дольше, чем разумно ждать инструмент:
    /// `turn/start` отвечает сразу, а `thread/read` читает историю с диска.
    pub async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if !self.alive() {
            return Err(self.dead_reason(method));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, Pending { tx });
        let msg = json!({ "id": id, "method": method, "params": params });
        if self.tx.send(msg.to_string()).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return Err(self.dead_reason(method));
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(self.dead_reason(method)),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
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
            format!("codex app-server не работает ({method})")
        } else {
            format!("codex app-server не работает ({method}): {detail}")
        }
    }

    /// Ответ на встречный запрос сервера. `json!` сериализует значение по
    /// ссылке, поэтому `clippy::needless_pass_by_value` здесь не про экономию.
    #[allow(clippy::needless_pass_by_value)]
    pub fn respond(&self, id: u64, result: Value) {
        self.send(json!({ "id": id, "result": result }));
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn respond_error(&self, id: u64, message: &str) {
        self.send(json!({
            "id": id,
            "error": { "code": -32601, "message": message },
        }));
    }

    #[allow(clippy::needless_pass_by_value)]
    fn send(&self, msg: Value) {
        let _ = self.tx.send(msg.to_string());
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        util::log("codex: app-server остановлен");
    }
}

/// Текст ошибки JSON-RPC: `message` и, если есть, `data`.
fn error_text(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("ошибка Codex");
    match error.get("data") {
        Some(data) if !data.is_null() => format!("{message}: {data}"),
        _ => message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock() -> (Rpc, mpsc::UnboundedReceiver<String>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(EVENTS);
        let rpc = Rpc {
            tx,
            loaded: Mutex::default(),
            active_turns: Mutex::default(),
            pending: Mutex::new(HashMap::new()),
            events,
            next: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            stderr: Mutex::new(String::new()),
            child: Mutex::new(None),
        };

        (rpc, rx)
    }

    #[tokio::test]
    async fn interrupt_targets_only_current_turn_of_requested_thread() {
        let (rpc, mut rx) = mock();
        let event = |method: &str, thread: &str, turn: &str| {
            rpc.dispatch(
                &json!({
                    "method": method, "params": {"threadId":thread,"turn":{"id":turn}}
                })
                .to_string(),
            );
        };
        event("turn/started", "t", "current");
        event("turn/started", "other", "another");
        event("turn/completed", "t", "previous");
        let server = async {
            let msg: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
            assert_eq!(msg["method"], "turn/interrupt");
            assert_eq!(msg["params"], json!({"threadId":"t","turnId":"current"}));
            rpc.dispatch(&json!({"id":msg["id"],"result":{}}).to_string());
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            let (result, ()) = tokio::join!(rpc.interrupt("t"), server);
            result.unwrap();
            event("turn/completed", "t", "current");
            assert!(rpc.interrupt("t").await.is_err());
        })
        .await
        .unwrap();
    }

    async fn send(
        rpc: &Rpc,
        rx: &mut mpsc::UnboundedReceiver<String>,
        replies: &[(&str, &str)],
    ) -> Result<(), String> {
        let params = json!({"threadId":"t","input":[{"type":"text","text":"hello"}],"model":"m"});
        let server = async {
            for &(method, error) in replies {
                let msg: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
                assert_eq!(msg["method"], method);
                if method == "turn/start" {
                    assert_eq!(msg["params"], params);
                } else {
                    assert_eq!(msg["params"], json!({"threadId":"t"}));
                }
                let mut reply = json!({"id":msg["id"]});
                if !error.is_empty() {
                    reply["error"] = json!({"message":error});
                }
                rpc.dispatch(&reply.to_string());
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(rpc.start_turn("t", params.clone()), server)
        })
        .await
        .unwrap();
        result
    }

    #[tokio::test]
    async fn restart_requires_resume_before_next_turn() {
        let (old, mut rx) = mock();
        old.loaded.lock().unwrap().insert("t".into());
        send(&old, &mut rx, &[("turn/start", "")]).await.unwrap();
        old.finish("stopped");
        let (new, mut rx) = mock();
        send(&new, &mut rx, &[("thread/resume", ""), ("turn/start", "")])
            .await
            .unwrap();
        send(&new, &mut rx, &[("turn/start", "")]).await.unwrap();
    }

    #[tokio::test]
    async fn retry_only_once_on_explicit_missing_thread() {
        let (rpc, mut rx) = mock();
        rpc.loaded.lock().unwrap().insert("t".into());
        let missing = "thread not found: t";
        for error in ["timeout", "disconnected", "thread not found: two"] {
            assert_eq!(
                send(&rpc, &mut rx, &[("turn/start", error)])
                    .await
                    .unwrap_err(),
                error
            );
        }
        for last in ["", missing] {
            let result = send(
                &rpc,
                &mut rx,
                &[
                    ("turn/start", missing),
                    ("thread/resume", ""),
                    ("turn/start", last),
                ],
            )
            .await;
            assert_eq!(result.is_ok(), last.is_empty());
        }
        assert!(!rpc.loaded.lock().unwrap().contains("t"));
    }

    #[test]
    fn stderr_tail_preserves_utf8_and_remains_readable() {
        let (rpc, _) = mock();
        for symbol in ["x", "я", "界", "😀"] {
            rpc.stderr.lock().unwrap().clear();
            let line = symbol.repeat(4000);
            rpc.note_stderr(&line);
            assert_eq!(
                rpc.stderr(),
                format!("{}\n", symbol.repeat(3999 / symbol.len()))
            );
            assert!(rpc.stderr().len() <= 4000);

            rpc.note_stderr("следующая ошибка");
            assert!(rpc.stderr().len() <= 4000);
            assert!(rpc.stderr().ends_with("следующая ошибка\n"));
            assert!(rpc.dead_reason("initialize").ends_with("следующая ошибка"));
        }
    }
}
