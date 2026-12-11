//! Расхождение ветки сессии с её upstream и четыре операции над ней: fetch,
//! pull (fast-forward, rebase, merge) и push.
//!
//! Считается `git status --porcelain=v2 --branch -uno`: одна команда отдаёт
//! ветку, upstream, числа `+N -M` и строки незакоммиченного. Ответ кешируется
//! на [`TTL`], а кеш сбрасывается, когда меняется `HEAD` или `refs` — быстрый
//! путь без запуска git на каждом опросе.
//!
//! Всё выполняется от каталога сессии (`git -C <cwd>`): у worktree свои `HEAD`,
//! индекс и рабочая копия, поэтому его `pull` не трогает основную копию.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use aipanel_proto::{GitSyncAction, RepoInfo};

use crate::{git, repo, util};

const TTL: Duration = Duration::from_secs(15);

/// Шаг автоматического fetch на каталог: чаще трёх минут сеть не дёргают.
const FETCH_EVERY: Duration = Duration::from_secs(180);

/// Сколько живёт запись кеша, которую больше не спрашивают.
const KEEP: Duration = Duration::from_secs(300);

/// Предел одного действия: fetch и push на плохой сети не должны держать
/// очередь каталога вечно.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Предел вывода и stderr. Панель показывает ошибку git как есть, но канал не
/// должен раздуваться от `git pull` с огромным списком файлов.
const OUTPUT_LIMIT: usize = 8 << 10;

/// Состояние ветки: ветка, upstream, расхождение и рабочая копия.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
// Флаги приходят из `git status` порознь: работа, отсоединённый HEAD, пустой
// репозиторий и замок индекса. Перечисление их не заменяет.
#[allow(clippy::struct_excessive_bools)]
pub struct Status {
    pub branch: String,
    pub upstream: String,
    pub ahead: u32,
    pub behind: u32,
    pub dirty: bool,
    pub detached: bool,
    pub empty: bool,
    /// `merge`, `rebase`, `cherry-pick` или `revert`; пусто — обычное состояние.
    pub state: String,
    pub locked: bool,
    /// Когда снято, мс с эпохи Unix.
    pub checked_at: i64,
}

pub struct Sync {
    pub status: Option<Status>,
    pub output: String,
    pub error: Option<String>,
}

/// Отпечаток мест, которые меняются при коммите, переключении ветки и fetch.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Probe {
    head: util::Stamp,
    refs: util::Stamp,
    common_refs: util::Stamp,
    packed: util::Stamp,
}

struct Entry {
    at: Instant,
    probe: Probe,
    /// Файл ссылки своей ветки: коммит переписывает именно его.
    branch: Option<PathBuf>,
    branch_stamp: util::Stamp,
    /// Файл ссылки upstream: fetch обновляет именно его.
    upstream: Option<PathBuf>,
    upstream_stamp: util::Stamp,
    status: Option<Status>,
}

static CACHE: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

/// Очередь операций по каталогу: две сессии в одном каталоге — один репозиторий,
/// и два git одновременно получили бы `index.lock`.
static QUEUES: Mutex<Option<HashMap<PathBuf, Arc<Mutex<()>>>>> = Mutex::new(None);

/// Когда каталог последний раз ходил в origin: несколько браузеров и телефон
/// не должны устраивать fetch на каждое открытие сессии.
static FETCHED: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);

/// Состояние ветки каталога `cwd`; `None` — это не рабочая копия git (или git
/// не смог её прочитать).
pub fn status(cwd: &str) -> Option<Status> {
    if cwd.trim().is_empty() {
        return None;
    }
    let dirs = repo::git_dirs(Path::new(cwd));
    let probe = dirs.as_ref().map_or(Probe::default(), |(g, c)| probe(g, c));
    if let Cached::Hit(status) = cached(cwd, dirs.as_ref(), probe) {
        return status;
    }
    let status = detect(cwd, dirs.as_ref());
    remember(cwd, dirs.as_ref(), probe, status.clone());
    status
}

/// То же, но мимо кеша: после своего fetch/pull/push цифры могли измениться
/// сразу, а ждать 15 секунд незачем.
fn fresh(cwd: &str) -> Option<Status> {
    let dirs = repo::git_dirs(Path::new(cwd));
    let probe = dirs.as_ref().map_or(Probe::default(), |(g, c)| probe(g, c));
    let status = detect(cwd, dirs.as_ref());
    remember(cwd, dirs.as_ref(), probe, status.clone());
    status
}

/// Дополнить репозиторий сессии состоянием ветки: шапка ленты по этим полям
/// рисует `↑N ↓N ·`.
pub fn apply(info: &mut RepoInfo, cwd: &str) {
    let Some(status) = status(cwd) else { return };
    if !status.branch.is_empty() {
        info.branch = status.branch;
    }
    info.ahead = status.ahead;
    info.behind = status.behind;
    info.upstream = status.upstream;
    info.dirty = status.dirty;
    info.detached = status.detached;
    info.empty = status.empty;
    info.state = status.state;
    info.locked = status.locked;
    info.checked_at = status.checked_at;
}

/// Выполнить `action` в каталоге `cwd`. Пустой `error` — операция прошла.
/// `force` снимает трёхминутный шаг у `fetch` (нажатие кнопки).
pub fn sync(cwd: &str, action: GitSyncAction, force: bool) -> Sync {
    if cwd.trim().is_empty() {
        return Sync {
            status: None,
            output: String::new(),
            error: Some("у сессии нет каталога".into()),
        };
    }
    // Одна операция на каталог: пока идёт pull, второй push ждёт здесь, а не
    // падает на `index.lock`.
    let queue = queue(cwd);
    let _held = queue.lock().unwrap_or_else(PoisonError::into_inner);
    // Автоматический fetch — не чаще шага на каталог. Проверка внутри очереди:
    // второй браузер, дождавшийся первого, уже не ходит в сеть повторно.
    if action == GitSyncAction::Fetch && !force && fetched_recently(cwd) {
        return Sync {
            status: fresh(cwd),
            output: String::new(),
            error: None,
        };
    }
    let args: Vec<&str> = match action {
        GitSyncAction::Fetch => vec!["fetch", "--prune", "--no-tags", "origin"],
        GitSyncAction::PullFf => vec!["pull", "--ff-only", "--no-rebase"],
        GitSyncAction::PullRebase => vec!["pull", "--rebase"],
        GitSyncAction::PullMerge => vec!["pull", "--no-rebase"],
        // Без upstream первый push сразу и настраивает его: иначе следующий
        // `git push` снова спросил бы, куда отправлять.
        GitSyncAction::Push if upstream_of(cwd).is_empty() => vec!["push", "-u", "origin", "HEAD"],
        GitSyncAction::Push => vec!["push"],
    };
    let run = run_git(cwd, &args);
    if action == GitSyncAction::Fetch {
        mark_fetched(cwd);
    }
    let status = fresh(cwd);
    Sync {
        status,
        output: run.output,
        error: run.error,
    }
}

/// Ответ кеша: попадание (в том числе «здесь нет репозитория») или промах.
enum Cached {
    Hit(Option<Status>),
    Miss,
}

fn cached(cwd: &str, dirs: Option<&(PathBuf, PathBuf)>, probe: Probe) -> Cached {
    let mut guard = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    let Some(entry) = map.get(cwd) else {
        return Cached::Miss;
    };
    if entry.at.elapsed() >= TTL || !dirs.is_some_and(|_| entry.probe == probe) {
        return Cached::Miss;
    }
    if let Some(path) = &entry.branch {
        if util::Stamp::of(path) != entry.branch_stamp {
            return Cached::Miss;
        }
    }
    if let Some(path) = &entry.upstream {
        if util::Stamp::of(path) != entry.upstream_stamp {
            return Cached::Miss;
        }
    }
    Cached::Hit(entry.status.clone())
}

fn remember(cwd: &str, dirs: Option<&(PathBuf, PathBuf)>, probe: Probe, status: Option<Status>) {
    let branch = status
        .as_ref()
        .filter(|s| !s.detached && !s.empty)
        .and_then(|s| dirs.map(|(_, common)| branch_ref(common, &s.branch)))
        .filter(|p| !p.as_os_str().is_empty());
    let branch_stamp = branch
        .as_ref()
        .map_or_else(util::Stamp::default, |p| util::Stamp::of(p));
    let upstream = status
        .as_ref()
        .and_then(|s| dirs.map(|(_, common)| upstream_ref(common, &s.upstream)))
        .filter(|p| !p.as_os_str().is_empty());
    let upstream_stamp = upstream
        .as_ref()
        .map_or_else(util::Stamp::default, |p| util::Stamp::of(p));
    let entry = Entry {
        at: Instant::now(),
        probe,
        branch,
        branch_stamp,
        upstream,
        upstream_stamp,
        status,
    };
    let mut guard = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    map.retain(|_, e| e.at.elapsed() < KEEP);
    map.insert(cwd.to_owned(), entry);
}

fn probe(gitdir: &Path, common: &Path) -> Probe {
    Probe {
        head: util::Stamp::of(&gitdir.join("HEAD")),
        refs: util::Stamp::of(&gitdir.join("refs")),
        common_refs: util::Stamp::of(&common.join("refs")),
        packed: util::Stamp::of(&common.join("packed-refs")),
    }
}

fn branch_ref(common: &Path, branch: &str) -> PathBuf {
    if branch.is_empty() {
        return PathBuf::new();
    }
    let mut path = common.join("refs").join("heads");
    for part in branch.split('/') {
        path.push(part);
    }
    path
}

fn upstream_ref(common: &Path, upstream: &str) -> PathBuf {
    if upstream.is_empty() {
        return PathBuf::new();
    }
    let mut path = common.join("refs").join("remotes");
    for part in upstream.split('/') {
        path.push(part);
    }
    path
}

fn detect(cwd: &str, dirs: Option<&(PathBuf, PathBuf)>) -> Option<Status> {
    let (gitdir, _common) = dirs?;
    // Голый репозиторий и каталог не с рабочей копией git чтением статуса не
    // отвечают — стрелок у них нет.
    let text = run_status(cwd).ok()?;
    let parsed = parse(&text);
    Some(Status {
        branch: parsed.branch,
        upstream: parsed.upstream,
        ahead: parsed.ahead,
        behind: parsed.behind,
        dirty: parsed.dirty,
        detached: parsed.detached,
        empty: parsed.empty,
        state: state_of(gitdir),
        locked: gitdir.join("index.lock").exists(),
        checked_at: util::now_ms(),
    })
}

fn run_status(cwd: &str) -> Result<String, String> {
    let mut cmd = git::git_cmd(cwd);
    cmd.args([
        "status",
        "--porcelain=v2",
        "--branch",
        "--untracked-files=no",
    ]);
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

fn upstream_of(cwd: &str) -> String {
    let mut cmd = git::git_cmd(cwd);
    cmd.args([
        "rev-parse",
        "--abbrev-ref",
        "--symbolic-full-name",
        "@{u}",
    ]);
    let Ok(out) = cmd.output() else {
        return String::new();
    };
    if out.status.success() {
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    } else {
        String::new()
    }
}

fn state_of(gitdir: &Path) -> String {
    let has = |name: &str| gitdir.join(name).exists();
    if has("rebase-merge") || has("rebase-apply") {
        "rebase".into()
    } else if has("MERGE_HEAD") {
        "merge".into()
    } else if has("CHERRY_PICK_HEAD") {
        "cherry-pick".into()
    } else if has("REVERT_HEAD") {
        "revert".into()
    } else {
        String::new()
    }
}

fn queue(cwd: &str) -> Arc<Mutex<()>> {
    let key = fs::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd));
    let mut guard = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    Arc::clone(map.entry(key).or_default())
}

fn fetched_recently(cwd: &str) -> bool {
    let key = fs::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd));
    let mut guard = FETCHED.lock().unwrap_or_else(PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    map.retain(|_, at| at.elapsed() < FETCH_EVERY);
    map.get(&key).is_some_and(|at| at.elapsed() < FETCH_EVERY)
}

fn mark_fetched(cwd: &str) {
    let key = fs::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd));
    let mut guard = FETCHED.lock().unwrap_or_else(PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    map.insert(key, Instant::now());
}

struct Run {
    output: String,
    error: Option<String>,
}

fn run_git(cwd: &str, args: &[&str]) -> Run {
    let mut cmd = git::git_cmd(cwd);
    cmd.args(args);
    // Без этого pull на машине без сохранённых учётных данных висит на запросе
    // пароля и держит очередь до таймаута.
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_ASKPASS", "");
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Run {
                output: String::new(),
                error: Some(match e.kind() {
                    std::io::ErrorKind::NotFound => "git не установлен на машине агента".into(),
                    _ => format!("не удалось запустить git: {e}"),
                }),
            };
        }
    };
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let out_reader = std::thread::spawn(move || git::read_limited(stdout, OUTPUT_LIMIT));
    let err_reader = std::thread::spawn(move || git::read_limited(stderr, OUTPUT_LIMIT));
    let finished = wait(&mut child);
    let out = out_reader
        .join()
        .ok()
        .and_then(Result::ok)
        .map(|(bytes, _)| bytes)
        .unwrap_or_default();
    let err = err_reader
        .join()
        .ok()
        .and_then(Result::ok)
        .map(|(bytes, _)| bytes)
        .unwrap_or_default();
    let output = text(&out);
    let stderr = text(&err);
    let timed_out = matches!(finished, Finish::Timeout);
    let success = matches!(finished, Finish::Code(true));
    if timed_out {
        return Run {
            output,
            error: Some(format!(
                "git {} не завершилась за {} с: {stderr}",
                args.first().copied().unwrap_or(""),
                TIMEOUT.as_secs()
            )),
        };
    }
    Run {
        error: if success {
            None
        } else if stderr.is_empty() {
            Some(format!(
                "git {} завершилась с ошибкой",
                args.first().copied().unwrap_or("")
            ))
        } else {
            Some(stderr)
        },
        output,
    }
}

enum Finish {
    Code(bool),
    Timeout,
    Error,
}

fn wait(child: &mut Child) -> Finish {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Finish::Code(status.success()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Finish::Timeout;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return Finish::Error,
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

/// Разбор `git status --porcelain=v2 --branch`: ветка, upstream, `+N -M` и
/// строки незакоммиченного. `-uno` передан командой, поэтому неотслеживаемые
/// файлы сюда не попадают и `dirty` означает изменённые и добавленные.
#[derive(Debug, Default, PartialEq, Eq)]
struct Parsed {
    branch: String,
    upstream: String,
    ahead: u32,
    behind: u32,
    dirty: bool,
    detached: bool,
    empty: bool,
}

fn parse(text: &str) -> Parsed {
    let mut parsed = Parsed::default();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            let head = head.trim();
            if head == "(detached)" {
                parsed.detached = true;
            } else {
                head.clone_into(&mut parsed.branch);
            }
        } else if let Some(upstream) = line.strip_prefix("# branch.upstream ") {
            upstream.trim().clone_into(&mut parsed.upstream);
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            let mut parts = ab.split_whitespace();
            parsed.ahead = parts
                .next()
                .and_then(|s| s.strip_prefix('+'))
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            parsed.behind = parts
                .next()
                .and_then(|s| s.strip_prefix('-'))
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        } else if let Some(oid) = line.strip_prefix("# branch.oid ") {
            if oid.trim() == "(initial)" {
                parsed.empty = true;
            }
        } else if line.starts_with("1 ")
            || line.starts_with("2 ")
            || line.starts_with("u ")
        {
            parsed.dirty = true;
        }
    }
    parsed
}

#[cfg(test)]
mod tests {
    use std::{process::Command, sync::mpsc, thread};

    use super::*;

    fn project(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("aipanel-remote-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", dir)
            .output()
            .expect("git")
    }

    fn ok(dir: &Path, args: &[&str]) {
        let out = git(dir, args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn has_git() -> bool {
        Command::new("git").arg("--version").output().is_ok()
    }

    fn setup(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = project(name);
        let origin = base.join("origin.git");
        let work = base.join("work");
        ok(&base, &["init", "--bare", "-q", origin.to_str().unwrap()]);
        ok(&base, &["init", "-q", "-b", "master", work.to_str().unwrap()]);
        ok(&work, &["config", "user.name", "Тест"]);
        ok(&work, &["config", "user.email", "t@example.ru"]);
        ok(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
        fs::write(work.join("a.txt"), "one").unwrap();
        ok(&work, &["add", "a.txt"]);
        ok(&work, &["commit", "-q", "-m", "Первый"]);
        ok(&work, &["push", "-q", "-u", "origin", "master"]);
        (base, origin, work)
    }

    #[test]
    fn parse_clean_branch() {
        let text = "# branch.oid 9f442cd0123456789\n# branch.head master\n# branch.upstream origin/master\n# branch.ab +0 -0\n";
        assert_eq!(
            parse(text),
            Parsed {
                branch: "master".into(),
                upstream: "origin/master".into(),
                ..Parsed::default()
            }
        );
    }

    #[test]
    fn parse_ahead_behind_and_dirty() {
        let text = "# branch.oid abc\n# branch.head feature\n# branch.upstream origin/feature\n# branch.ab +2 -3\n1 .M N... 100644 100644 100644 abc def src/main.rs\n1 .A N... 100644 0 100644 abc def src/new.rs\n";
        let parsed = parse(text);
        assert_eq!((parsed.ahead, parsed.behind), (2, 3));
        assert!(parsed.dirty);
        assert_eq!(parsed.upstream, "origin/feature");
    }

    #[test]
    fn parse_detached_without_upstream() {
        let text = "# branch.oid 9f442cd0123456789\n# branch.head (detached)\n";
        let parsed = parse(text);
        assert!(parsed.detached);
        assert!(parsed.branch.is_empty());
        assert!(parsed.upstream.is_empty());
    }

    #[test]
    fn parse_initial_commit() {
        let text = "# branch.oid (initial)\n# branch.head master\n";
        let parsed = parse(text);
        assert!(parsed.empty);
        assert_eq!(parsed.branch, "master");
    }

    /// Настоящий репозиторий с origin: ветка, upstream, свои коммиты и
    /// незакоммиченное считаются из `git status`.
    #[test]
    fn status_reads_a_real_repository() {
        if !has_git() {
            return;
        }
        let (base, _origin, work) = setup("status");
        let cwd = work.to_str().unwrap();
        let clean = status(cwd).expect("status");
        assert_eq!(clean.branch, "master");
        assert_eq!(clean.upstream, "origin/master");
        assert_eq!((clean.ahead, clean.behind), (0, 0));
        assert!(!clean.dirty);
        assert!(!clean.detached);

        fs::write(work.join("b.txt"), "two").unwrap();
        ok(&work, &["add", "b.txt"]);
        ok(&work, &["commit", "-q", "-m", "Второй"]);
        let ahead = status(cwd).expect("status");
        assert_eq!(ahead.ahead, 1);

        fs::write(work.join("a.txt"), "changed").unwrap();
        let dirty = fresh(cwd).expect("status");
        assert!(dirty.dirty);

        ok(&work, &["checkout", "-q", "--detach", "HEAD"]);
        let detached = status(cwd).expect("status");
        assert!(detached.detached);
        assert!(detached.branch.is_empty());

        let plain = base.join("plain");
        fs::create_dir_all(&plain).unwrap();
        ok(&plain, &["init", "-q", "-b", "master"]);
        ok(&plain, &["config", "user.name", "Тест"]);
        ok(&plain, &["config", "user.email", "t@example.ru"]);
        fs::write(plain.join("x"), "x").unwrap();
        ok(&plain, &["add", "x"]);
        ok(&plain, &["commit", "-q", "-m", "Без remote"]);
        let lonely = status(plain.to_str().unwrap()).expect("status");
        assert!(lonely.upstream.is_empty());
        assert_eq!(lonely.ahead, 0);
    }

    /// Два worktree одного репозитория: у каждого своя ветка и свой upstream, а
    /// pull в одном не двигает HEAD другого. Главный тест раздела 4.
    #[test]
    fn worktrees_pull_their_own_branch() {
        if !has_git() {
            return;
        }
        let (base, _origin, main) = setup("worktree");
        let wt = base.join("wt");
        let main_cwd = main.to_str().unwrap();
        let wt_cwd = wt.to_str().unwrap();
        ok(&main, &["branch", "feature"]);
        ok(
            &main,
            &["worktree", "add", "-q", wt_cwd, "feature"],
        );
        ok(&wt, &["push", "-q", "-u", "origin", "feature"]);

        let m = status(main_cwd).expect("status main");
        let w = status(wt_cwd).expect("status wt");
        assert_eq!(
            (m.branch.as_str(), m.upstream.as_str()),
            ("master", "origin/master")
        );
        assert_eq!(
            (w.branch.as_str(), w.upstream.as_str()),
            ("feature", "origin/feature")
        );

        // Основная копия уходит вперёд и отправляет свой коммит ещё и в
        // origin/feature: worktree теперь отстаёт на один коммит.
        fs::write(main.join("b.txt"), "two").unwrap();
        ok(&main, &["add", "b.txt"]);
        ok(&main, &["commit", "-q", "-m", "Второй"]);
        ok(&main, &["push", "-q", "origin", "master"]);
        ok(&main, &["push", "-q", "origin", "master:feature"]);
        let behind = status(wt_cwd).expect("status wt");
        assert_eq!(behind.behind, 1);

        let main_head = String::from_utf8_lossy(&git(&main, &["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_owned();
        let result = sync(wt_cwd, aipanel_proto::GitSyncAction::PullFf, false);
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(result.status.as_ref().map(|s| s.behind), Some(0));
        let main_after = String::from_utf8_lossy(&git(&main, &["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_owned();
        assert_eq!(main_head, main_after, "pull в worktree не двигает основную копию");
        assert!(wt.join("b.txt").exists(), "pull принёс файл в worktree");
    }

    /// Одна операция на каталог: второй поток ждёт, а не лезет в тот же индекс.
    #[test]
    fn one_operation_at_a_time_per_directory() {
        let dir = project("queue");
        let cwd = dir.to_str().unwrap();
        let first = queue(cwd);
        let held = first.lock().unwrap();
        let path = dir.clone();
        let (tx, rx) = mpsc::channel();
        let waiter = thread::spawn(move || {
            let second = queue(path.to_str().unwrap());
            let _done = second.lock().unwrap();
            tx.send(()).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "второй захват не ждал"
        );
        drop(held);
        rx.recv_timeout(Duration::from_secs(5))
            .expect("второй захват дождался");
        waiter.join().unwrap();
    }
}
