//! Команда терминала от имени администратора без запроса UAC.
//!
//! Windows не даёт поднять процесс с повышенными правами без подтверждения —
//! если агент работает с обычными правами. Поэтому один раз (при настройке)
//! регистрируется задача планировщика `AiPanelAgentAdmin-…` с уровнем
//! `Highest`: подтверждение UAC нужно только тогда, когда её ставят. Дальше
//! агент запускает задачу через `schtasks /run` — планировщик поднимает её
//! повышенной, а окна UAC уже нет.
//!
//! Задача запускает этот же exe в режиме `admin-run <каталог>`: он читает
//! `request.json`, выполняет команду в `cmd.exe`, пишет вывод в `out.bin`, а
//! код возврата — в `code.txt`. Агент следит за файлами и отдаёт вывод в
//! панель порциями. Остановка — файл `stop`: поднятый процесс опрашивает его
//! сам, потому что снять повышенный процесс из обычного агент не может.
//!
//! Если сам агент уже запущен с правами администратора (задача с `Highest`),
//! служебная задача не нужна: команда идёт прямо из агента.

#[cfg(windows)]
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

#[cfg(windows)]
use serde::{Deserialize, Serialize};

#[cfg(windows)]
use aipanel_proto::MAX_TERMINAL_OUTPUT;

/// Сколько вывода служебная задача пишет на диск. Немного больше, чем отдаётся
/// в панель: файл не должен расти вместе с бесконечным потоком команды.
#[cfg(windows)]
const MAX_FILE: usize = MAX_TERMINAL_OUTPUT + (64 << 10);

/// Каталог обмена с повышенным процессом: рядом с остальными файлами копии
/// агента, поэтому у двух копий с `--home` он свой.
#[cfg(windows)]
pub fn dir() -> PathBuf {
    crate::util::aipanel_dir().join("admin")
}

/// Имя задачи планировщика. В него входит путь каталога агента: у второй копии
/// с `--home` своя задача, и они не перетирают друг друга.
#[cfg(windows)]
pub fn task_name() -> String {
    format!(
        "AiPanelAgentAdmin-{:016x}",
        path_hash(&crate::util::aipanel_dir())
    )
}

#[cfg(windows)]
fn path_hash(path: &Path) -> u64 {
    // FNV-1a: устойчив между запусками и не зависит от стандартного хэшера Rust.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.to_string_lossy().to_lowercase().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Файл с командой для повышенного процесса.
#[cfg(windows)]
fn request_path() -> PathBuf {
    dir().join("request.json")
}

#[cfg(windows)]
pub fn output_path() -> PathBuf {
    dir().join("out.bin")
}

#[cfg(windows)]
pub fn stop_path() -> PathBuf {
    dir().join("stop")
}

#[cfg(windows)]
fn started_path() -> PathBuf {
    dir().join("started")
}

#[cfg(windows)]
fn code_path() -> PathBuf {
    dir().join("code.txt")
}

#[cfg(windows)]
#[derive(Serialize, Deserialize)]
struct Request {
    command: String,
    cwd: String,
}

/// Подготовить каталог обмена к новой команде: стереть прошлые файлы и записать
/// запрос. Старые файлы могли остаться от упавшей задачи, и агент принял бы их
/// за новую команду.
#[cfg(windows)]
pub fn prepare(command: &str, cwd: &str) -> Result<(), String> {
    let dir = dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
    for path in [
        output_path(),
        code_path(),
        started_path(),
        stop_path(),
        request_path(),
    ] {
        let _ = std::fs::remove_file(path);
    }
    let request = serde_json::to_vec(&Request {
        command: command.to_owned(),
        cwd: cwd.to_owned(),
    })
    .map_err(|e| e.to_string())?;
    std::fs::write(request_path(), request).map_err(|e| format!("не удалось записать запрос: {e}"))
}

/// Убрать файлы обмена после команды.
#[cfg(windows)]
pub fn cleanup() {
    for path in [
        output_path(),
        code_path(),
        started_path(),
        stop_path(),
        request_path(),
    ] {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(windows)]
pub fn is_started() -> bool {
    started_path().exists()
}

#[cfg(windows)]
pub fn code() -> Option<i32> {
    std::fs::read_to_string(code_path())
        .ok()
        .and_then(|text| text.trim().parse().ok())
}

/// Запустить служебную задачу. Ответ `schtasks` при ошибке объясняет, чего не
/// хватает — обычно задача не установлена.
#[cfg(windows)]
pub async fn launch() -> Result<(), String> {
    let mut cmd = tokio::process::Command::new("schtasks.exe");
    cmd.args(["/Run", "/TN", &task_name()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::no_window(&mut cmd);
    let out = cmd
        .output()
        .await
        .map_err(|e| format!("не удалось запустить schtasks: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = crate::text::decode(&out.stderr, false);
    let text = text.trim();
    Err(format!(
        "запуск от администратора не настроен на машине агента. Выполните там один раз \
         `aipanel-agent install-admin-task --home \"{}\"` (потребуется одно подтверждение UAC)\n{}",
        crate::util::aipanel_dir().display(),
        if text.is_empty() {
            format!(
                "schtasks завершился с кодом {}",
                out.status.code().unwrap_or(1)
            )
        } else {
            text.to_owned()
        }
    ))
}

/// Тело повышенного процесса (`admin-run <каталог>`): выполнить команду из
/// `request.json`, сложить вывод и код возврата в файлы.
#[cfg(windows)]
pub fn helper_main(dir: &Path) -> i32 {
    let request = match std::fs::read(dir.join("request.json")) {
        Ok(bytes) => match serde_json::from_slice::<Request>(&bytes) {
            Ok(request) => request,
            Err(e) => {
                write_plain_error(dir, &format!("не удалось прочитать запрос: {e}"));
                return 2;
            }
        },
        Err(e) => {
            write_plain_error(dir, &format!("нет запроса: {e}"));
            return 2;
        }
    };
    // Остановку могли попросить раньше, чем задача успела стартовать: тогда
    // команду не запускаем вовсе, а сообщаем об остановке тем же путём.
    let stopped_before_start = dir.join("stop").exists();
    let _ = std::fs::remove_file(dir.join("stop"));
    if stopped_before_start {
        let _ = std::fs::write(dir.join("out.bin"), "\n[остановлено]\n".as_bytes());
        let _ = std::fs::write(dir.join("started"), b"");
        let _ = std::fs::write(dir.join("code.txt"), b"130");
        return 130;
    }
    let out = match File::create(dir.join("out.bin")) {
        Ok(file) => file,
        Err(e) => {
            write_plain_error(dir, &format!("не удалось открыть вывод: {e}"));
            return 2;
        }
    };
    let sink = Arc::new(Mutex::new(Sink {
        file: out,
        written: 0,
        cut: false,
    }));
    let _ = std::fs::write(dir.join("started"), b"");

    let mut command = Command::new("cmd.exe");
    command
        .args(["/d", "/s", "/c", &request.command])
        .current_dir(&request.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    no_window(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            sink.lock()
                .unwrap()
                .write(format!("не удалось запустить команду: {e}\n").as_bytes());
            let _ = std::fs::write(dir.join("code.txt"), b"1");
            return 1;
        }
    };

    let mut readers = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let sink = Arc::clone(&sink);
        readers.push(std::thread::spawn(move || pump(stdout, sink)));
    }
    if let Some(stderr) = child.stderr.take() {
        let sink = Arc::clone(&sink);
        readers.push(std::thread::spawn(move || pump(stderr, sink)));
    }

    let mut stopped = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(e) => {
                sink.lock()
                    .unwrap()
                    .write(format!("\n[ошибка ожидания команды: {e}]\n").as_bytes());
                break None;
            }
        }
        if dir.join("stop").exists() {
            stopped = true;
            kill_tree(&mut child);
            break child.wait().ok();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    for reader in readers {
        let _ = reader.join();
    }
    if stopped {
        sink.lock().unwrap().write("\n[остановлено]\n".as_bytes());
    }
    let code = if stopped {
        130
    } else {
        status.and_then(|s| s.code()).unwrap_or(1)
    };
    let _ = std::fs::write(dir.join("code.txt"), code.to_string());
    code
}

#[cfg(windows)]
fn write_plain_error(dir: &Path, text: &str) {
    if std::fs::create_dir_all(dir).is_ok() {
        let _ = std::fs::write(dir.join("out.bin"), text.as_bytes());
        let _ = std::fs::write(dir.join("started"), b"");
        let _ = std::fs::write(dir.join("code.txt"), b"1");
    }
}

/// Приёмник вывода: дописывает байты в файл, а сверх предела — один раз
/// пометку. Пишут его два потока (stdout и stderr), поэтому он под замком.
#[cfg(windows)]
struct Sink {
    file: File,
    written: usize,
    cut: bool,
}

#[cfg(windows)]
impl Sink {
    fn write(&mut self, bytes: &[u8]) {
        if self.cut || bytes.is_empty() {
            return;
        }
        let room = MAX_FILE.saturating_sub(self.written);
        if bytes.len() <= room {
            let _ = self.file.write_all(bytes);
            self.written += bytes.len();
        } else {
            let _ = self.file.write_all(&bytes[..room]);
            self.written += room;
            self.cut = true;
            let _ = self.file.write_all("\n[вывод обрезан]\n".as_bytes());
        }
        let _ = self.file.flush();
    }
}

#[cfg(windows)]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Arc уходит в отдельный поток чтения и там остаётся"
)]
fn pump(mut src: impl Read, sink: Arc<Mutex<Sink>>) {
    let mut buf = [0u8; 16 << 10];
    loop {
        match src.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if let Ok(mut sink) = sink.lock() {
                    sink.write(&buf[..n]);
                }
            }
        }
    }
}

/// Снять процесс с потомками. Служебная задача уже повышенная, поэтому ей это
/// позволено.
#[cfg(windows)]
fn kill_tree(child: &mut Child) {
    let pid = child.id();
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    no_window(&mut cmd);
    let _ = cmd.status();
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(windows)]
fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// Установка и удаление служебной задачи: `install-admin-task`, `uninstall-admin-task`.
#[cfg(windows)]
pub fn cmd(args: &[String], uninstall: bool) -> i32 {
    let script = if uninstall {
        uninstall_script()
    } else {
        install_script()
    };
    // Сухой прогон: напечатать, что будет сделано, и ничего не трогать. Нужен
    // и для проверки, и чтобы человек видел, что именно ставится.
    if args.iter().any(|a| a == "--dry-run") {
        println!("{script}");
        return 0;
    }
    if !crate::platform::is_elevated() {
        return self_elevate(args);
    }
    let result = run_powershell(&script).map(|_| {
        if uninstall {
            "Служебная задача администратора удалена.".to_owned()
        } else {
            format!(
                "Служебная задача установлена: {}. Команды «под админом» теперь не спрашивают UAC.",
                task_name()
            )
        }
    });
    save_result(&result);
    match result {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// Запустить установку с повышенными правами: одно подтверждение UAC, после
/// которого задача остаётся на машине. Результат пишется в файл — повышенный
/// процесс выводит его в своё скрытое окно, а не в терминал человека.
#[cfg(windows)]
fn self_elevate(args: &[String]) -> i32 {
    let _ = std::fs::remove_file(result_path());
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("не удалось найти путь к exe агента");
        return 1;
    };
    let command = if args.iter().any(|a| a == "uninstall-admin-task") {
        "uninstall-admin-task"
    } else {
        "install-admin-task"
    };
    let line = format!(
        "{command} --home \"{}\"",
        crate::util::aipanel_dir().display()
    );
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
         try {{\n\
         $p = Start-Process -FilePath {exe} -ArgumentList {line} -Verb RunAs -WindowStyle Hidden -Wait -PassThru\n\
         exit $p.ExitCode\n\
         }} catch {{\n\
         [Console]::Error.WriteLine($_.Exception.Message)\n\
         exit 1223\n\
         }}\n",
        exe = ps_string(&exe.to_string_lossy()),
        line = ps_string(&line),
    );
    let code = match run_powershell_raw(&script) {
        Ok(status) => status,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if code == 1223 {
        println!("Установка отменена: подтверждение UAC не выдано.");
        return code;
    }
    match std::fs::read_to_string(result_path()) {
        Ok(text) => {
            let text = text.trim();
            if let Some(err) = text.strip_prefix("error: ") {
                eprintln!("{err}");
                return 1;
            }
            if let Some(ok) = text.strip_prefix("ok: ") {
                println!("{ok}");
                return 0;
            }
            println!("{text}");
        }
        Err(_) => eprintln!("Повышенный процесс завершился с кодом {code}."),
    }
    code
}

#[cfg(windows)]
fn result_path() -> PathBuf {
    crate::util::aipanel_dir().join("admin-install.txt")
}

#[cfg(windows)]
fn save_result(result: &Result<String, String>) {
    let text = match result {
        Ok(text) => format!("ok: {text}"),
        Err(e) => format!("error: {e}"),
    };
    let _ = std::fs::write(result_path(), text);
}

/// Скрипт установки задачи. Пути и аргументы — в одинарных кавычках PowerShell.
#[cfg(windows)]
fn install_script() -> String {
    let exe = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let admin = dir().to_string_lossy().into_owned();
    let argument = format!("--headless \"{exe}\" admin-run \"{admin}\"");
    format!(
        "$ErrorActionPreference = 'Stop'\n\
         $name = {name}\n\
         $action = New-ScheduledTaskAction -Execute 'conhost.exe' -Argument {argument}\n\
         $user = \"$env:USERDOMAIN\\$env:USERNAME\"\n\
         $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest\n\
         $settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries \
         -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -ExecutionTimeLimit ([TimeSpan]::Zero)\n\
         Register-ScheduledTask -TaskName $name -Action $action -Principal $principal -Settings $settings -Force | Out-Null\n\
         Write-Output 'ok'\n",
        name = ps_string(&task_name()),
        argument = ps_string(&argument),
    )
}

#[cfg(windows)]
fn uninstall_script() -> String {
    format!(
        "$ErrorActionPreference = 'Stop'\n\
         $name = {name}\n\
         $task = Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue\n\
         if ($null -ne $task) {{ Unregister-ScheduledTask -TaskName $name -Confirm:$false }}\n\
         Write-Output 'ok'\n",
        name = ps_string(&task_name()),
    )
}

/// Строка PowerShell в одинарных кавычках: внутри они удваиваются.
#[cfg(windows)]
fn ps_string(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Выполнить скрипт PowerShell и вернуть его вывод; ошибка — ненулевой код.
#[cfg(windows)]
fn run_powershell(script: &str) -> Result<String, String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        &utf16_b64(script),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    no_window(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("не удалось запустить powershell: {e}"))?;
    if out.status.success() {
        Ok(crate::text::decode(&out.stdout, false).trim().to_owned())
    } else {
        let text = crate::text::decode(&out.stderr, false);
        let text = text.trim();
        Err(if text.is_empty() {
            format!(
                "powershell завершился с кодом {}",
                out.status.code().unwrap_or(1)
            )
        } else {
            text.to_owned()
        })
    }
}

/// Выполнить скрипт PowerShell и вернуть код выхода (для запуска через UAC).
#[cfg(windows)]
fn run_powershell_raw(script: &str) -> Result<i32, String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        &utf16_b64(script),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    no_window(&mut cmd);
    let status = cmd
        .status()
        .map_err(|e| format!("не удалось запустить powershell: {e}"))?;
    Ok(status.code().unwrap_or(1))
}

/// Текст как UTF-16LE в base64 — форма для `-EncodedCommand`.
#[cfg(windows)]
fn utf16_b64(text: &str) -> String {
    let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    aipanel_proto::b64::encode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn project(name: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("aipanel-admin-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Путь с одинарной кавычкой не должен ломать скрипт PowerShell.
    #[cfg(windows)]
    #[test]
    fn powershell_string_escapes_quotes() {
        assert_eq!(ps_string(r"C:\o'brien"), r"'C:\o''brien'");
    }

    /// Скрипт установки содержит всё, без чего задача не поднимется: уровень
    /// Highest, скрытый запуск и режим `admin-run`.
    #[cfg(windows)]
    #[test]
    fn install_script_asks_for_highest_level() {
        let script = install_script();
        assert!(script.contains("-RunLevel Highest"), "{script}");
        assert!(script.contains("'conhost.exe'"), "{script}");
        assert!(script.contains("admin-run"), "{script}");
        assert!(script.contains("Register-ScheduledTask"), "{script}");
    }

    /// Задача и каталог обмена свои у каждой копии агента с `--home`.
    #[cfg(windows)]
    #[test]
    fn task_name_is_stable_and_belongs_to_the_agent_dir() {
        let name = task_name();
        assert!(name.starts_with("AiPanelAgentAdmin-"), "{name}");
        assert_eq!(name, task_name());
    }

    /// Повышенный режим сам выполняет команду и оставляет вывод и код.
    #[cfg(windows)]
    #[test]
    fn helper_runs_a_command_and_writes_its_output() {
        let dir = project("helper");
        let request = serde_json::to_vec(&Request {
            command: "echo aipanel-admin-test".into(),
            cwd: dir.to_string_lossy().into_owned(),
        })
        .unwrap();
        std::fs::write(dir.join("request.json"), request).unwrap();
        let code = helper_main(&dir);
        assert_eq!(code, 0);
        let out = std::fs::read(dir.join("out.bin")).unwrap();
        assert!(String::from_utf8_lossy(&out).contains("aipanel-admin-test"));
        assert_eq!(std::fs::read_to_string(dir.join("code.txt")).unwrap(), "0");
    }

    /// Файл `stop` завершает команду вместе с потомками и оставляет код 130.
    #[cfg(windows)]
    #[test]
    fn stop_file_ends_the_command() {
        let dir = project("stop");
        let request = serde_json::to_vec(&Request {
            command: "ping -n 20 127.0.0.1".into(),
            cwd: dir.to_string_lossy().into_owned(),
        })
        .unwrap();
        std::fs::write(dir.join("request.json"), request).unwrap();
        let dir2 = dir.clone();
        let task = std::thread::spawn(move || helper_main(&dir2));
        std::thread::sleep(Duration::from_millis(400));
        std::fs::write(dir.join("stop"), b"").unwrap();
        assert_eq!(task.join().unwrap(), 130);
        let out = std::fs::read(dir.join("out.bin")).unwrap();
        assert!(String::from_utf8_lossy(&out).contains("остановлено"));
    }
}
