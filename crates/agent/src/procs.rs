//! Потомки процесса Claude Code: по ним видно, идёт ли ещё фоновая команда.
//!
//! Claude Code запускает каждую команду отдельным процессом-оболочкой, и у
//! фоновой (`run_in_background`) этот процесс переживает конец хода. В
//! транскрипт пишутся только события задачи, а конец — только когда уведомление
//! `<task-notification>` попадёт в переписку. Пока сессия ждёт ввода, такое
//! уведомление может лежать в очереди, и полоска фоновых задач показывала бы
//! давно закрытую команду. Живой процесс — прямое доказательство: команда идёт.
//!
//! Возвращается время старта потомков, мс с эпохи Unix: транскрипт знает, когда
//! задача запустилась (`started_at`), и по нему задача сопоставляется со своей
//! оболочкой (см. `crate::tasks`). `None` — перечислить процессы не удалось
//! (не Windows); тогда остаётся только транскрипт.

#[cfg(windows)]
pub use imp::descendants;

/// На других системах перечисления процессов нет: у агента там нет и ввода в
/// консоль (см. [`crate::platform`]), а список задач остаётся по транскрипту.
#[cfg(not(windows))]
pub fn descendants(_pid: u32) -> Option<Vec<i64>> {
    None
}

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, HashSet};

    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };

    /// Сдвиг между началом счёта `FILETIME` (1601 год) и эпохой Unix в его
    /// единицах — по 100 нс.
    const EPOCH_100NS: u64 = 116_444_736_000_000_000;

    /// Потомки процесса `pid` (дети, внуки и глубже) — время их старта, мс с
    /// эпохи Unix. `None` — снимок процессов не получился.
    pub fn descendants(pid: u32) -> Option<Vec<i64>> {
        let entries = snapshot()?;
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for e in entries {
            children.entry(e.ppid).or_default().push(e.pid);
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![pid];
        while let Some(parent) = stack.pop() {
            for &child in children.get(&parent).into_iter().flatten() {
                // Пид мог достаться другому процессу между снимком и чтением —
                // дерево обходим без повторов, иначе цикл.
                if !seen.insert(child) {
                    continue;
                }
                stack.push(child);
                out.extend(started_at(child));
            }
        }
        Some(out)
    }

    struct Entry {
        pid: u32,
        ppid: u32,
    }

    /// Снимок таблицы процессов: кто чей потомок.
    fn snapshot() -> Option<Vec<Entry>> {
        // SAFETY: снимок — обычный HANDLE, его закрываем; PROCESSENTRY32W
        // заполняется API и читается после успешного вызова.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut entry = std::mem::zeroed::<PROCESSENTRY32W>();
            entry.dwSize = crate::platform::win32_size::<PROCESSENTRY32W>();
            let mut out = Vec::new();
            let mut ok = Process32FirstW(snap, &raw mut entry);
            while ok != 0 {
                out.push(Entry {
                    pid: entry.th32ProcessID,
                    ppid: entry.th32ParentProcessID,
                });
                ok = Process32NextW(snap, &raw mut entry);
            }
            CloseHandle(snap);
            Some(out)
        }
    }

    /// Время старта процесса, мс с эпохи Unix; `None` — процесс уже закрылся
    /// или недоступен.
    fn started_at(pid: u32) -> Option<i64> {
        // SAFETY: процесс открыт только на чтение сведений, HANDLE закрываем.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let (mut created, mut exited, mut kernel, mut user) = (
                std::mem::zeroed::<FILETIME>(),
                std::mem::zeroed::<FILETIME>(),
                std::mem::zeroed::<FILETIME>(),
                std::mem::zeroed::<FILETIME>(),
            );
            let ok = GetProcessTimes(
                h,
                &raw mut created,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            );
            CloseHandle(h);
            (ok != 0).then(|| unix_ms(created)).flatten()
        }
    }

    /// `FILETIME` (100 нс с 1601 года) → мс с эпохи Unix.
    fn unix_ms(ft: FILETIME) -> Option<i64> {
        let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        if ticks < EPOCH_100NS {
            return None;
        }
        i64::try_from((ticks - EPOCH_100NS) / 10_000).ok()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::os::windows::process::CommandExt as _;

    use super::descendants;

    /// Снимок процессов видит собственного потомка и его время старта.
    #[test]
    fn finds_its_own_children() {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let started = crate::util::now_ms();
        let mut child = std::process::Command::new("ping")
            .args(["-n", "20", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("дочерний процесс");
        std::thread::sleep(std::time::Duration::from_millis(500));
        let times = descendants(std::process::id()).expect("снимок процессов");
        let _ = child.kill();
        let _ = child.wait();
        let now = crate::util::now_ms();
        assert!(
            times
                .iter()
                .any(|&at| (started - 5_000..=now).contains(&at)),
            "потомок с временем старта {started}..{now} не найден: {times:?}"
        );
    }
}
