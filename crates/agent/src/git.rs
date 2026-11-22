//! История коммитов репозитория сессии для нижней панели Git — то же, что
//! показывает окно Git в IDEA. Читается запуском `git log`: панель просит
//! историю по нажатию, а не на каждом скане сессий, поэтому процесс здесь
//! допустим (в отличие от [`crate::repo`], который читает только файлы).

use std::path::PathBuf;
use std::process::Command;

use aipanel_proto::{CommitInfo, GitState, MAX_COMMITS};
use serde::{Deserialize, Serialize};

/// Поля записи разделены `\x1f`, коммиты — `\x1e`: тема и имя автора могут
/// содержать что угодно, кроме этих символов.
const FIELD: char = '\u{1f}';
const RECORD: char = '\u{1e}';

/// Прочитанная история: ветка, которую показывает HEAD, и коммиты от неё.
#[derive(Debug)]
pub struct Log {
    pub branch: String,
    pub commits: Vec<CommitInfo>,
}

/// История коммитов каталога `cwd` — не больше `limit` (и `MAX_COMMITS`).
pub fn log(cwd: &str, limit: u32) -> Result<Log, String> {
    if cwd.trim().is_empty() {
        return Err("у сессии нет каталога".into());
    }
    let limit = usize::try_from(limit).unwrap_or(MAX_COMMITS).clamp(1, MAX_COMMITS);
    let pretty = format!("%H{FIELD}%h{FIELD}%an{FIELD}%ct{FIELD}%D{FIELD}%s{RECORD}");
    let max = format!("--max-count={limit}");
    let format = format!("--pretty=format:{pretty}");
    let out = git(
        cwd,
        &["log", "--no-color", "--date=unix", &max, &format],
    );
    let branch = git(cwd, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    match out {
        Ok(text) => Ok(Log {
            branch: if branch == "HEAD" { String::new() } else { branch },
            commits: parse(&text),
        }),
        // В репозитории без коммитов `git log` падает — это пустая история, а
        // не ошибка: панель так и скажет.
        Err(e) if empty_repo(&e) => Ok(Log {
            branch: String::new(),
            commits: Vec::new(),
        }),
        Err(e) => Err(friendly(&e, cwd)),
    }
}

/// Запуск git в каталоге `cwd`; на ошибку — то, что написал git.
fn git(cwd: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    // Раньше `-C`, чем подкоманда: так git понимает, чей это репозиторий.
    cmd.arg("-C").arg(cwd).arg("-c").arg("core.quotepath=false");
    cmd.args(args);
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    // Агент живёт в фоне без консоли: без этого флага окно git мигало бы на
    // экране при каждом открытии панели.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "git не установлен на машине агента".to_owned(),
            _ => format!("не удалось запустить git: {e}"),
        })?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
}

/// Репозиторий без единого коммита: `git log` отвечает этим, а списка ещё нет.
fn empty_repo(stderr: &str) -> bool {
    stderr.contains("does not have any commits")
        || stderr.contains("unknown revision")
        || stderr.contains("bad default revision")
}

/// Текст ошибки для панели. Пути и подробности git оставляем: по ним человек
/// понимает, что не так с каталогом.
fn friendly(stderr: &str, cwd: &str) -> String {
    let text = stderr.trim();
    if text.contains("not a git repository") {
        return format!("каталог сессии не git-репозиторий: {cwd}");
    }
    if text.is_empty() {
        return format!("git не смог прочитать историю: {cwd}");
    }
    // `fatal:` перед сообщением в панели лишний: это уже понятная ошибка.
    text.lines()
        .next()
        .unwrap_or(text)
        .trim_start_matches("fatal: ")
        .to_owned()
}

/// Разбор вывода `git log`: запись — поля через `\x1f`, коммиты через `\x1e`.
fn parse(text: &str) -> Vec<CommitInfo> {
    text.split(RECORD)
        .filter_map(|record| {
            let record = record.trim_start_matches(['\n', '\r']);
            if record.is_empty() {
                return None;
            }
            let mut fields = record.split(FIELD);
            let hash = fields.next()?.trim().to_owned();
            let short = fields.next()?.trim().to_owned();
            let author = fields.next()?.trim().to_owned();
            let ts = fields.next()?.trim().parse::<i64>().unwrap_or(0);
            let refs = fields.next()?;
            let subject = fields.next().unwrap_or_default().trim().to_owned();
            if hash.is_empty() {
                return None;
            }
            Some(CommitInfo {
                hash,
                short,
                subject,
                author,
                ts: ts.saturating_mul(1000),
                refs: split_refs(refs),
            })
        })
        .collect()
}

/// Пометки коммита: `HEAD -> master, origin/master, tag: v1.2` → `master`,
/// `origin/master`, `v1.2`. Стрелка HEAD человеку не нужна — ветка и так на
/// своём коммите, а тег показывается без служебного префикса.
fn split_refs(raw: &str) -> Vec<String> {
    raw.split(',')
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                return None;
            }
            let part = part.strip_prefix("tag: ").unwrap_or(part);
            Some(part.strip_prefix("HEAD -> ").unwrap_or(part).to_owned())
        })
        .collect()
}

/// Состояние нижней панели Git. Хранится у агента (`git.json` в каталоге
/// данных), а не в браузере: панель стоит одинаково на всех устройствах.
pub mod state {
    use super::{Deserialize, GitState, PathBuf, Serialize};

    pub fn path() -> PathBuf {
        crate::util::aipanel_dir().join("git.json")
    }

    #[derive(Default, Deserialize, Serialize)]
    struct File {
        #[serde(default)]
        open: bool,
    }

    pub struct Store {
        path: PathBuf,
        file: File,
    }

    impl Store {
        /// Битый или отсутствующий файл — закрытая панель: из-за него агент не
        /// должен перестать запускаться.
        pub fn open() -> Self {
            Self::at(path())
        }

        pub(crate) fn at(path: PathBuf) -> Self {
            let file = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| serde_json::from_str::<File>(&text).ok())
                .unwrap_or_default();
            Self { path, file }
        }

        pub fn state(&self) -> GitState {
            GitState {
                open: self.file.open,
            }
        }

        /// Неизменённое состояние не пишется: панель шлёт его на каждое
        /// нажатие, а диск должен отдыхать.
        pub fn set(&mut self, state: GitState) -> Result<bool, String> {
            if state.open == self.file.open {
                return Ok(false);
            }
            self.file.open = state.open;
            self.save()?;
            Ok(true)
        }

        fn save(&self) -> Result<(), String> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
            }
            let text = serde_json::to_string_pretty(&self.file).map_err(|e| e.to_string())?;
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
            std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("aipanel-git-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Запись `git log` с нашим разделителем: поля через `\x1f`, коммиты через
    /// `\x1e`.
    fn record(fields: &[&str]) -> String {
        format!("{}{RECORD}", fields.join("\u{1f}"))
    }

    #[test]
    fn parse_reads_fields_and_refs() {
        let text = format!(
            "{}{}",
            record(&[
                "9f442cd0123456789abcdef",
                "9f442cd",
                "Стас",
                "1700000000",
                "HEAD -> master, origin/master, tag: v1.2",
                "Панель: коммиты"
            ]),
            record(&["aaaaaaa0123456789", "aaaaaaa", "Ann", "1690000000", "", "Вторая"])
        );
        let commits = parse(&text);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].short, "9f442cd");
        assert_eq!(commits[0].author, "Стас");
        assert_eq!(commits[0].ts, 1_700_000_000_000);
        assert_eq!(commits[0].refs, ["master", "origin/master", "v1.2"]);
        assert_eq!(commits[0].subject, "Панель: коммиты");
        assert!(commits[1].refs.is_empty());
        assert_eq!(commits[1].subject, "Вторая");
    }

    #[test]
    fn parse_skips_empty_records() {
        // `git log` может закончить вывод переводом строки или отдать пустоту.
        assert!(parse("").is_empty());
        assert!(parse("\n").is_empty());
        let text = format!("\n{}", record(&["h", "s", "a", "1", "", "т"]));
        assert_eq!(parse(&text).len(), 1);
    }

    #[test]
    fn empty_repo_and_plain_dir_are_told_apart() {
        assert!(empty_repo(
            "fatal: your current branch 'master' does not have any commits yet"
        ));
        assert!(!empty_repo("fatal: not a git repository (or any of the parent directories): .git"));
        assert_eq!(
            friendly(
                "fatal: not a git repository (or any of the parent directories): .git",
                "C:\\work"
            ),
            "каталог сессии не git-репозиторий: C:\\work"
        );
        assert_eq!(friendly("fatal: bad revision", "x"), "bad revision");
    }

    /// Настоящий репозиторий: коммит, его тема, автор, время и ветка в ответе.
    #[test]
    fn log_reads_a_real_repository() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("real");
        let cwd = base.to_str().unwrap();
        let run = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(cwd)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("HOME", cwd)
                .output()
                .expect("git");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-q", "-b", "master"]);
        std::fs::write(base.join("a.txt"), "x").unwrap();
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "add",
            "a.txt",
        ]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Первый коммит",
        ]);

        let log = log(cwd, 10).unwrap();
        assert_eq!(log.branch, "master");
        assert_eq!(log.commits.len(), 1);
        assert_eq!(log.commits[0].subject, "Первый коммит");
        assert_eq!(log.commits[0].author, "Тест");
        assert_eq!(log.commits[0].refs, ["master"]);
        assert!(log.commits[0].ts > 0);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn state_survives_restart() {
        let path = project("state").join("git.json");
        let mut store = state::Store::at(path.clone());
        assert_eq!(store.state(), GitState::default());
        assert!(store.set(GitState { open: true }).unwrap());
        assert!(!store.set(GitState { open: true }).unwrap());
        assert_eq!(state::Store::at(path.clone()).state(), GitState { open: true });
        store.set(GitState { open: false }).unwrap();
        assert_eq!(state::Store::at(path.clone()).state(), GitState::default());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
