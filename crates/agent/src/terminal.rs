//! Панель терминала: команда, набранная в панели, выполняется в каталоге
//! сессии на машине агента.
//!
//! Вывод читается построчно и уходит в панель порциями: команда может писать
//! долго, и ждать её конца, чтобы показать первые строки, незачем. Всего вывода
//! отдаётся не больше [`aipanel_proto::MAX_TERMINAL_OUTPUT`]; дальше он уже
//! бесполезен для человека, а канал браузера занимал бы целиком.
//!
//! Команда «под администратором» на Windows идёт без запроса UAC: агент
//! запускает заранее установленную задачу планировщика (см. `crate::admin`),
//! которая поднимает команду повышенной, а вывод и код возврата кладёт в файлы.
//! Остановить её тоже можно: агенту достаточно создать файл `stop`, и задача
//! сама снимет процесс. Если агент уже запущен с правами администратора,
//! команда идёт прямо из него.

use std::{path::PathBuf, process::Stdio, time::Duration};

#[cfg(windows)]
use std::io::{Read, Seek, SeekFrom};

use aipanel_proto::{AgentMsg, TerminalSessionSize, TerminalState, MAX_TERMINAL_OUTPUT};
use serde::{Deserialize, Serialize};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::{mpsc, oneshot},
};

/// Как остановить команду: обычную — сигналом, повышенную — файлом, который
/// сама задача проверяет.
pub enum Cancel {
    Signal(oneshot::Sender<()>),
    StopFile(PathBuf),
}

/// Запущенная команда панели.
pub struct Job {
    pub cancel: Option<Cancel>,
}

/// Выполнить команду `command` в каталоге `cwd` и слать вывод в `out`.
pub async fn run(
    id: String,
    cwd: String,
    command: String,
    admin: bool,
    out: mpsc::UnboundedSender<AgentMsg>,
    cancel: Option<oneshot::Receiver<()>>,
) {
    #[cfg(windows)]
    if admin && !crate::platform::is_elevated() {
        run_task(id, cwd, command, out).await;
        return;
    }
    run_plain(id, cwd, command, admin, out, cancel).await;
}

/// Куда складывать вывод, пока он не ушёл в панель: строки копятся и уходят
/// одним сообщением, чтобы частый вывод не занимал канал построчно.
struct Output {
    out: mpsc::UnboundedSender<AgentMsg>,
    id: String,
    buf: String,
    total: usize,
    cut: bool,
}

impl Output {
    fn new(out: mpsc::UnboundedSender<AgentMsg>, id: String) -> Self {
        Self {
            out,
            id,
            buf: String::new(),
            total: 0,
            cut: false,
        }
    }

    /// Добавить текст. Сверх общего предела вывод отбрасывается, а в конец
    /// один раз дописывается пометка об этом.
    fn add(&mut self, text: &str) {
        if self.cut || text.is_empty() {
            return;
        }
        let room = MAX_TERMINAL_OUTPUT.saturating_sub(self.total);
        if room == 0 {
            self.mark_cut();
            return;
        }
        if text.len() <= room {
            self.buf.push_str(text);
            self.total += text.len();
            if self.buf.len() >= aipanel_proto::MAX_TERMINAL_CHUNK {
                self.flush();
            }
        } else {
            let end = floor_char_boundary(text, room);
            self.buf.push_str(&text[..end]);
            self.total += end;
            self.mark_cut();
            self.flush();
        }
    }

    fn mark_cut(&mut self) {
        if self.cut {
            return;
        }
        self.cut = true;
        self.buf.push_str(&format!(
            "\n[вывод обрезан: показано {} КиБ]",
            MAX_TERMINAL_OUTPUT >> 10
        ));
    }

    fn flush(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let data = std::mem::take(&mut self.buf);
        let _ = self.out.send(AgentMsg::TerminalOutput {
            id: self.id.clone(),
            data,
            done: false,
            code: 0,
            error: None,
        });
    }

    /// Последняя порция: `code` — код возврата, `error` — почему команда не
    /// запустилась вовсе.
    fn finish(mut self, code: i32, error: Option<String>) {
        self.flush();
        let _ = self.out.send(AgentMsg::TerminalOutput {
            id: self.id,
            data: String::new(),
            done: true,
            code,
            error,
        });
    }
}

/// Граница символа не дальше `index`: режем вывод по ней, чтобы не разорвать
/// многобайтный символ.
fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Текст вывода команды: UTF-8, а если не он — консольная кодировка Windows
/// (по умолчанию 866). Вывод `cmd` на русской Windows приходит именно в ней, и
/// windows-1251 для файлов проекта здесь не подходит.
fn decode_output(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(e) if e.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()
        }
        Err(_) => {
            #[cfg(windows)]
            {
                let (text, _, _) = encoding_rs::IBM866.decode(bytes);
                text.into_owned()
            }
            #[cfg(not(windows))]
            {
                crate::text::decode(bytes, false)
            }
        }
    }
}

/// Неполные строки одного потока. Текст декодируется целыми строками: UTF-8
/// многобайтный символ не разрежется между двумя чтениями.
#[derive(Default)]
struct Reader {
    pending: Vec<u8>,
}

impl Reader {
    fn feed(&mut self, bytes: &[u8], out: &mut Output) {
        for &byte in bytes {
            if byte == b'\n' {
                let mut line = std::mem::take(&mut self.pending);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                out.add(&decode_output(&line));
                out.add("\n");
            } else {
                self.pending.push(byte);
            }
        }
        // Прогресс-бар пишет `\r` без перевода строки: такой хвост не должен
        // копиться в памяти до конца команды.
        if self.pending.len() >= 8 << 10 {
            out.add(&decode_output(&self.pending));
            self.pending.clear();
        }
    }

    fn finish(&mut self, out: &mut Output) {
        if !self.pending.is_empty() {
            out.add(&decode_output(&self.pending));
            self.pending.clear();
        }
    }
}

/// Обычная команда: оболочка запускается агентом, вывод читается потоком.
async fn run_plain(
    id: String,
    cwd: String,
    command: String,
    admin: bool,
    out: mpsc::UnboundedSender<AgentMsg>,
    cancel: Option<oneshot::Receiver<()>>,
) {
    let mut output = Output::new(out, id);
    let mut cmd = shell(admin, &command);
    cmd.current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    no_window(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            output.finish(1, Some(format!("не удалось запустить оболочку: {e}")));
            return;
        }
    };
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut err_reader = Reader::default();
    let mut out_reader = Reader::default();
    let mut stdout_done = stdout.is_none();
    let mut stderr_done = stderr.is_none();
    let mut cancelled = false;
    let mut stdout_buf = vec![0u8; 16 << 10];
    let mut stderr_buf = vec![0u8; 16 << 10];
    let mut tick = tokio::time::interval(Duration::from_millis(80));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut cancel = cancel;
    let cancel_fut = async {
        match cancel.as_mut() {
            Some(rx) => {
                let _ = rx.await;
            }
            None => std::future::pending().await,
        }
    };
    tokio::pin!(cancel_fut);

    loop {
        tokio::select! {
            biased;
            () = &mut cancel_fut => {
                cancelled = true;
                break;
            }
            read = async { stdout.as_mut().unwrap().read(&mut stdout_buf).await }, if !stdout_done => {
                match read {
                    Ok(0) => stdout_done = true,
                    Ok(n) => out_reader.feed(&stdout_buf[..n], &mut output),
                    Err(e) => {
                        out_reader.feed(format!("[ошибка чтения вывода: {e}]\n").as_bytes(), &mut output);
                        stdout_done = true;
                    }
                }
            }
            read = async { stderr.as_mut().unwrap().read(&mut stderr_buf).await }, if !stderr_done => {
                match read {
                    Ok(0) => stderr_done = true,
                    Ok(n) => err_reader.feed(&stderr_buf[..n], &mut output),
                    Err(e) => {
                        err_reader.feed(format!("[ошибка чтения вывода: {e}]\n").as_bytes(), &mut output);
                        stderr_done = true;
                    }
                }
            }
            _ = tick.tick() => output.flush(),
        }
        if stdout_done && stderr_done {
            break;
        }
        // Второй поток уже закрылся, а первый ещё пишет: `select!` без условий
        // крутился бы вхолостую на закрытом потоке, поэтому закрытые убираем.
        if stdout_done {
            stdout = None;
        }
        if stderr_done {
            stderr = None;
        }
    }

    if cancelled {
        kill_tree(&mut child).await;
    }
    let status = child.wait().await;
    out_reader.finish(&mut output);
    err_reader.finish(&mut output);
    let (code, error) = if cancelled {
        (130, None)
    } else {
        match status {
            Ok(status) => (status.code().unwrap_or(1), None),
            Err(e) => (1, Some(format!("команда завершилась с ошибкой: {e}"))),
        }
    };
    if cancelled {
        output.add("\n[остановлено]\n");
    }
    output.finish(code, error);
}

/// Оболочка команды: `cmd` на Windows, `sh` на остальных системах. От имени
/// администратора на Unix команда идёт через `sudo -n`: пароль спросить негде,
/// поэтому без настроенного sudo она сразу ответит ошибкой.
fn shell(admin: bool, command: &str) -> Command {
    #[cfg(windows)]
    {
        let _ = admin;
        let mut cmd = Command::new("cmd");
        cmd.args(["/d", "/s", "/c", command]);
        cmd
    }
    #[cfg(not(windows))]
    {
        if admin {
            let mut cmd = Command::new("sudo");
            cmd.args(["-n", "sh", "-c", command]);
            cmd
        } else {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", command]);
            cmd
        }
    }
}

/// Завершает процесс вместе с потомками: `npm run dev` оставляет `node`,
/// который сам по себе не закрылся бы.
async fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_window(&mut cmd);
        let _ = cmd.status().await;
    }
    let _ = child.kill().await;
}

#[cfg(windows)]
fn no_window(cmd: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// Команда администратора на Windows без UAC: запускается служебная задача
/// планировщика (см. `crate::admin`), а вывод читается из файла, пока команда
/// идёт. Остановка — файл `stop`, который задача проверяет сама.
#[cfg(windows)]
async fn run_task(id: String, cwd: String, command: String, out: mpsc::UnboundedSender<AgentMsg>) {
    let mut output = Output::new(out, id);
    if let Err(e) = crate::admin::prepare(&command, &cwd) {
        output.finish(1, Some(e));
        return;
    }
    if let Err(e) = crate::admin::launch().await {
        crate::admin::cleanup();
        output.finish(1, Some(e));
        return;
    }
    let mut reader = Reader::default();
    let mut offset = 0u64;
    let start = std::time::Instant::now();
    let mut seen_started = false;
    loop {
        read_task_output(&mut reader, &mut offset, &mut output);
        seen_started = seen_started || crate::admin::is_started();
        if let Some(code) = crate::admin::code() {
            // Код пишется последним: после него дописывать нечего, но читаем
            // ещё раз, чтобы не потерять последнюю порцию из-за гонки.
            read_task_output(&mut reader, &mut offset, &mut output);
            reader.finish(&mut output);
            crate::admin::cleanup();
            output.finish(code, None);
            return;
        }
        if !seen_started && start.elapsed() > Duration::from_secs(20) {
            crate::admin::cleanup();
            output.finish(
                1,
                Some(
                    "служебная задача администратора не запустилась: переустановите её командой \
                     `aipanel-agent install-admin-task`"
                        .into(),
                ),
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
}

/// Дочитать новые байты вывода повышенной команды. Пишет их задача в `out.bin`;
/// агент помнит, сколько уже прочитал, и читает только продолжение.
#[cfg(windows)]
fn read_task_output(reader: &mut Reader, offset: &mut u64, output: &mut Output) {
    let Ok(mut file) = std::fs::File::open(crate::admin::output_path()) else {
        return;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return;
    };
    if len <= *offset {
        return;
    }
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(*offset)).is_err()
        || file.take(len - *offset).read_to_end(&mut bytes).is_err()
    {
        return;
    }
    *offset += bytes.len() as u64;
    reader.feed(&bytes, output);
}

/// Состояние нижней панели терминала. Хранится у агента (`terminal.json` в
/// общем каталоге памяти панели), поэтому панель стоит одинаково на всех
/// устройствах.
pub mod state {
    use super::{Deserialize, PathBuf, Serialize, TerminalSessionSize, TerminalState};

    pub fn path() -> PathBuf {
        crate::util::state_file("terminal.json")
    }

    #[derive(Default, Deserialize, Serialize)]
    struct File {
        /// Высота панели; 0 — по умолчанию.
        #[serde(default)]
        height: u32,
        /// Ключи сессий, у которых панель терминала открыта.
        #[serde(default)]
        sessions: Vec<String>,
        /// Высота панели по сессиям: у каждой своя.
        #[serde(default)]
        sizes: Vec<TerminalSessionSize>,
        /// Флажок «под администратором» — общий для машины.
        #[serde(default)]
        admin: bool,
    }

    pub struct Store {
        path: PathBuf,
    }

    impl Store {
        /// Битый или отсутствующий файл — закрытая панель: из-за него агент не
        /// должен перестать запускаться.
        pub fn open() -> Self {
            Self::at(path())
        }

        pub(crate) fn at(path: PathBuf) -> Self {
            Self { path }
        }

        /// Состояние читается с диска при каждом обращении: файл общий, и его
        /// могла изменить вторая копия агента, пока эта держала своё в памяти.
        fn read(&self) -> File {
            std::fs::read_to_string(&self.path)
                .ok()
                .and_then(|text| serde_json::from_str::<File>(&text).ok())
                .unwrap_or_default()
        }

        pub fn state(&self) -> TerminalState {
            let file = self.read();
            TerminalState {
                height: file.height,
                sizes: file.sizes,
                sessions: file.sessions,
                admin: file.admin,
            }
        }

        /// Открыть или закрыть панель у сессии `session`, запомнить её высоту и
        /// флажок администратора. Неизменённое состояние не пишется.
        pub fn set(
            &mut self,
            session: &str,
            open: bool,
            height: u32,
            admin: bool,
        ) -> Result<bool, String> {
            let height = height.min(aipanel_proto::MAX_TERMINAL_HEIGHT);
            let mut file = self.read();
            let mut sessions = file.sessions.clone();
            sessions.retain(|s| s != session);
            if open && !session.is_empty() {
                sessions.push(session.to_owned());
            }
            if sessions.len() > aipanel_proto::MAX_TERMINAL_SESSIONS {
                let extra = sessions.len() - aipanel_proto::MAX_TERMINAL_SESSIONS;
                sessions.drain(0..extra);
            }
            let mut sizes = file.sizes.clone();
            if !session.is_empty() {
                if height == 0 {
                    sizes.retain(|s| s.session != session);
                } else {
                    match sizes.iter_mut().find(|s| s.session == session) {
                        Some(s) => s.height = height,
                        None => sizes.push(TerminalSessionSize {
                            session: session.to_owned(),
                            height,
                        }),
                    }
                }
                if sizes.len() > aipanel_proto::MAX_PANEL_SIZES {
                    let extra = sizes.len() - aipanel_proto::MAX_PANEL_SIZES;
                    sizes.drain(0..extra);
                }
            }
            if sessions == file.sessions
                && sizes == file.sizes
                && height == file.height
                && admin == file.admin
            {
                return Ok(false);
            }
            file.sessions = sessions;
            file.sizes = sizes;
            file.height = height;
            file.admin = admin;
            self.save(&file)?;
            Ok(true)
        }

        /// Удалённая сессия не должна оставаться в состоянии открытой, и её
        /// высота панели больше не нужна.
        pub fn remove_session(&mut self, session: &str) -> Result<bool, String> {
            let mut file = self.read();
            let had_session = file.sessions.iter().any(|s| s == session);
            let had_size = file.sizes.iter().any(|s| s.session == session);
            if !had_session && !had_size {
                return Ok(false);
            }
            file.sessions.retain(|s| s != session);
            file.sizes.retain(|s| s.session != session);
            self.save(&file)?;
            Ok(true)
        }

        fn save(&self, file: &File) -> Result<(), String> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
            }
            let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
            std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aipanel-terminal-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sink() -> (Output, mpsc::UnboundedReceiver<AgentMsg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Output::new(tx, "cmd".into()), rx)
    }

    #[test]
    fn lines_keep_utf8_and_drop_carriage_return() {
        let (mut out, mut rx) = sink();
        let mut reader = Reader::default();
        // Строка разрезана на два чтения посередине слова.
        reader.feed("Привет, ".as_bytes(), &mut out);
        reader.feed("мир\r\nвторая\n".as_bytes(), &mut out);
        out.flush();
        let msg = rx.try_recv().unwrap();
        match msg {
            AgentMsg::TerminalOutput { data, done, .. } => {
                assert_eq!(data, "Привет, мир\nвторая\n");
                assert!(!done);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn output_is_cut_at_the_limit() {
        let (mut out, mut rx) = sink();
        out.add(&"x".repeat(MAX_TERMINAL_OUTPUT + 100));
        out.flush();
        let mut text = String::new();
        while let Ok(AgentMsg::TerminalOutput { data, .. }) = rx.try_recv() {
            text.push_str(&data);
        }
        assert!(text.len() <= MAX_TERMINAL_OUTPUT + 200, "{}", text.len());
        assert!(text.contains("вывод обрезан"), "{text}");
    }

    #[test]
    fn floor_boundary_does_not_split_a_character() {
        let text = "яя";
        assert_eq!(floor_char_boundary(text, 1), 0);
        assert_eq!(floor_char_boundary(text, 2), 2);
        assert_eq!(floor_char_boundary(text, 99), 4);
    }

    #[cfg(windows)]
    #[test]
    fn cp866_console_text_is_decoded() {
        // «привет» в кодировке консоли русской Windows (866).
        assert_eq!(
            decode_output(&[0xAF, 0xE0, 0xA8, 0xA2, 0xA5, 0xE2]),
            "привет"
        );
    }

    #[tokio::test]
    async fn a_command_prints_its_output_and_exit_code() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let cwd = std::env::temp_dir().to_string_lossy().into_owned();
        run(
            "cmd".into(),
            cwd,
            "echo aipanel-test".into(),
            false,
            tx,
            None,
        )
        .await;
        let mut text = String::new();
        let mut done = None;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                AgentMsg::TerminalOutput {
                    data,
                    done: finished,
                    code,
                    error,
                    ..
                } => {
                    text.push_str(&data);
                    if finished {
                        done = Some((code, error));
                    }
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(text.contains("aipanel-test"), "{text}");
        assert_eq!(done, Some((0, None)));
    }

    #[test]
    fn panel_state_is_kept_per_session() {
        let dir = project("state");
        let path = dir.join("terminal.json");
        let mut store = state::Store::at(path.clone());
        assert_eq!(store.state(), TerminalState::default());

        assert!(store.set("claude:a", true, 260, true).unwrap());
        assert!(store.set("opencode:b", true, 320, true).unwrap());
        let state = store.state();
        assert_eq!(state.sessions, vec!["claude:a", "opencode:b"]);
        assert_eq!(state.sizes.len(), 2);
        assert!(state.admin);
        assert_eq!(state.sizes[0].height, 260);

        // Вторая копия агента читает тот же файл и видит свежее состояние.
        let other = state::Store::at(path);
        assert_eq!(other.state(), state);
        assert_eq!(
            state::Store::at(dir.join("none.json")).state(),
            TerminalState::default()
        );
    }

    #[test]
    fn closed_session_forgets_its_size() {
        let dir = project("remove");
        let mut store = state::Store::at(dir.join("terminal.json"));
        store.set("claude:a", true, 260, false).unwrap();
        assert!(store.remove_session("claude:a").unwrap());
        let state = store.state();
        assert!(state.sessions.is_empty());
        assert!(state.sizes.is_empty());
        // Высота по умолчанию записи в списке размеров не заводит.
        store.set("claude:b", true, 0, false).unwrap();
        assert!(store.state().sizes.is_empty());
    }
}
