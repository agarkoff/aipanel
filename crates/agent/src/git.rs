//! История коммитов репозитория сессии для нижней панели Git — то же, что
//! показывает окно Git в IDEA. Читается запуском `git log`: панель просит
//! историю по нажатию, а не на каждом скане сессий, поэтому процесс здесь
//! допустим (в отличие от [`crate::repo`], который читает только файлы).

use std::io::Read;
use std::path::PathBuf;
use std::process::Command;

use aipanel_proto::{
    valid_commit_hash, valid_image_rev, BranchInfo, CommitBranch, CommitDetail, CommitFile,
    CommitInfo, CommitSignature, GitSessionSize, GitState, MAX_COMMIT_BRANCHES, MAX_COMMIT_FILES,
    MAX_COMMITS,
};
use serde::{Deserialize, Serialize};

/// Поля записи разделены `\x1f`, коммиты — `\x1e`: тема и имя автора могут
/// содержать что угодно, кроме этих символов.
const FIELD: char = '\u{1f}';
const RECORD: char = '\u{1e}';
/// Запись с телом сообщения для поиска. Тело — последнее поле, поэтому вместо
/// `\x1e` запись разделяет NUL: в теле коммита его не бывает.
const BODY_RECORD: char = '\0';

/// Прочитанная история: ветка, которую показывает HEAD, и коммиты от неё.
#[derive(Debug)]
pub struct Log {
    pub branch: String,
    pub commits: Vec<CommitInfo>,
}

/// Фильтры истории из поля поиска и выпадающих фильтров панели Git.
#[derive(Debug, Default, Clone)]
pub struct LogFilter {
    /// Текст или хеш: `git log --grep` ищет по сообщению, а разрешимый хеш
    /// показывает сам коммит.
    pub query: String,
    /// `query` — расширенное регулярное выражение.
    pub regex: bool,
    /// Учитывать регистр в `query`.
    pub case_sensitive: bool,
    /// Ветка; пусто — все ветки.
    pub branch: String,
    /// Автор коммита; пусто — все.
    pub user: String,
    /// Начало периода в миллисекундах с Unix; 0 — без ограничения.
    pub since: i64,
    /// Конец периода в миллисекундах с Unix; 0 — без ограничения.
    pub until: i64,
}

/// История коммитов каталога `cwd` — не больше `limit` (и `MAX_COMMITS`),
/// пропустив `skip` новых: панель докручивает историю порциями. `filter`
/// сужает историю поиском, веткой, автором и периодом.
pub fn log(cwd: &str, limit: u32, skip: u32, filter: &LogFilter) -> Result<Log, String> {
    if cwd.trim().is_empty() {
        return Err("у сессии нет каталога".into());
    }
    let limit = usize::try_from(limit).unwrap_or(MAX_COMMITS).clamp(1, MAX_COMMITS);
    let pretty = format!("%H{FIELD}%h{FIELD}%an{FIELD}%ct{FIELD}%D{FIELD}%P{FIELD}%s{RECORD}");
    // Для поиска по тексту нужен и сам текст сообщения: по нему видно, почему
    // коммит попал в выдачу, если совпадение не в теме. Регулярку в теле ищем
    // средствами git, а строку для показа выбираем литерально.
    let text_search = !filter.query.trim().is_empty() && !filter.regex;
    let body_pretty = format!(
        "%H{FIELD}%h{FIELD}%an{FIELD}%ct{FIELD}%D{FIELD}%P{FIELD}%s{FIELD}%b%x00"
    );
    let branch = git(cwd, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let branch = if branch == "HEAD" { String::new() } else { branch };
    // Хеш (даже сокращённый) — это поиск коммита, а не текста: `git log --grep`
    // хеши не ищет. Если строка не разрешается в коммит, она остаётся текстом.
    if let Some(hash) = hash_query(cwd, &filter.query) {
        let text = git(
            cwd,
            &[
                "show",
                "-s",
                "--no-color",
                "--date=unix",
                "--decorate-refs-exclude=refs/remotes/*/HEAD",
                &format!("--pretty=format:{pretty}"),
                &hash,
            ],
        )
        .map_err(|e| friendly(&e, cwd))?;
        let mut commits = parse(&text);
        commits.retain(|commit| hash_matches(cwd, commit, filter));
        // Одна строка и есть вся страница: следующая порция уже пуста.
        if skip > 0 {
            commits.clear();
        }
        return Ok(Log { branch, commits });
    }
    let mut args: Vec<String> = vec![
        "log".into(),
        "--no-color".into(),
        "--date=unix".into(),
        "--decorate-refs-exclude=refs/remotes/*/HEAD".into(),
    ];
    if filter.branch.trim().is_empty() {
        // `--all` — история всех веток (и тегов), как «All branches» в IDEA: в
        // списке видно и то, что ещё не влито в текущую ветку.
        args.push("--all".into());
    } else {
        let branch = filter.branch.trim();
        if !valid_ref(branch) {
            return Err("некорректное имя ветки".into());
        }
        args.push(branch.to_owned());
    }
    let query = filter.query.trim();
    if !query.is_empty() {
        if filter.regex {
            args.push("--extended-regexp".into());
        } else {
            args.push("--fixed-strings".into());
        }
        if !filter.case_sensitive {
            args.push("-i".into());
        }
        args.push(format!("--grep={query}"));
    }
    let user = filter.user.trim();
    if !user.is_empty() {
        // `--author` сравнивает шаблон со строкой «Имя <почта>». `<` после имени
        // не даёт «Ивану» находить «Иванова», а экранирование спасает имена с
        // символами регулярного выражения.
        let pattern = if filter.regex {
            format!("^{} <", escape_regex(user))
        } else {
            format!("{user} <")
        };
        args.push(format!("--author={pattern}"));
    }
    // Период приходит в миллисекундах, git ждёт секунды от Unix.
    if filter.since > 0 {
        args.push(format!("--since=@{}", filter.since / 1000));
    }
    if filter.until > 0 {
        args.push(format!("--until=@{}", filter.until / 1000));
    }
    args.push(format!("--max-count={limit}"));
    args.push(format!("--skip={skip}"));
    args.push(format!(
        "--pretty=format:{}",
        if text_search { &body_pretty } else { &pretty }
    ));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = git(cwd, &refs);
    match out {
        Ok(text) => Ok(Log {
            branch,
            commits: if text_search {
                parse_with_body(&text, filter)
            } else {
                parse(&text)
            },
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

/// Хеш из поля поиска, если строка — существующий коммит (полный или
/// сокращённый). Всё остальное — текст.
fn hash_query(cwd: &str, query: &str) -> Option<String> {
    let query = query.trim();
    if !(4..=40).contains(&query.len()) || !query.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let spec = format!("{query}^{{commit}}");
    git(cwd, &["rev-parse", "--verify", "--quiet", &spec])
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|hash| !hash.is_empty())
}

/// Коммит из поиска по хешу должен пройти остальные фильтры: автора, период и
/// ветку. Иначе непонятно, почему поиск показывает коммит вне выбранного среза.
fn hash_matches(cwd: &str, commit: &CommitInfo, filter: &LogFilter) -> bool {
    let user = filter.user.trim();
    if !user.is_empty() && commit.author != user {
        return false;
    }
    if filter.since > 0 && commit.ts > 0 && commit.ts < filter.since {
        return false;
    }
    if filter.until > 0 && commit.ts > 0 && commit.ts > filter.until {
        return false;
    }
    let branch = filter.branch.trim();
    if !branch.is_empty() {
        if !valid_ref(branch) {
            return false;
        }
        if git(cwd, &["merge-base", "--is-ancestor", &commit.hash, branch]).is_err() {
            return false;
        }
    }
    true
}

/// Имя ссылки из браузера уходит в командную строку git: не разрешаем то, что
/// git считает диапазоном ревизий или ключом команды.
fn valid_ref(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.len() <= 300
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '/' | '@' | '+' | '-'))
}

/// Экранирование имени автора для расширенного регулярного выражения git.
fn escape_regex(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Перенести коммит `hash` в текущую ветку (cherry-pick). При конфликте
/// изменения отменяются, рабочая копия остаётся как была, а панель получает
/// ошибку: полуслияние в репозитории хуже, чем отказ.
pub fn cherry_pick(cwd: &str, hash: &str) -> Result<(), String> {
    if cwd.trim().is_empty() {
        return Err("у сессии нет каталога".into());
    }
    // Хеш пришёл из браузера и идёт в командную строку git: только цифры a–f.
    if !valid_commit_hash(hash) {
        return Err("некорректный хеш коммита".into());
    }
    let hash = hash.to_ascii_lowercase();
    match git(cwd, &["cherry-pick", "--no-edit", &hash]) {
        Ok(_) => Ok(()),
        Err(e) => {
            // Конфликт или чужие незакоммиченные правки оставляют репозиторий в
            // состоянии переноса: откатываем, чтобы рабочая копия была прежней.
            let _ = git(cwd, &["cherry-pick", "--abort"]);
            Err(cherry_pick_error(&e))
        }
    }
}

fn cherry_pick_error(stderr: &str) -> String {
    let text = stderr.trim();
    if text.contains("could not apply") || text.contains("CONFLICT") || text.contains("conflict") {
        return "конфликт при переносе коммита: изменения отменены".into();
    }
    if text.contains("your local changes") || text.contains("Your local changes") {
        return "в рабочей копии есть незакоммиченные изменения".into();
    }
    if text.contains("is a merge but no -m option") {
        return "merge-коммит нельзя перенести без выбора родителя".into();
    }
    if text.is_empty() {
        return "не удалось перенести коммит".into();
    }
    text.lines()
        .next()
        .unwrap_or(text)
        .trim_start_matches("fatal: ")
        .to_owned()
}

/// сообщение целиком, автор, дата, пометки и изменённые файлы со статистикой.
/// Читается тремя запусками git по нажатию на строку истории, не при опросе.
pub fn show(cwd: &str, hash: &str) -> Result<CommitDetail, String> {
    detail(cwd, None, hash)
}

/// Общий дифф нескольких выбранных коммитов: `base` — родитель самого старого
/// из них, `hash` — последний по дате. Текст, автор, время и подпись — от
/// `hash`, файлы — всё, что изменилось от `base` до `hash`. Пустой `base` —
/// в выборе есть корневой коммит: диапазон начинается с пустого дерева.
pub fn show_range(cwd: &str, base: &str, hash: &str) -> Result<CommitDetail, String> {
    detail(cwd, Some(base), hash)
}

fn detail(cwd: &str, base: Option<&str>, hash: &str) -> Result<CommitDetail, String> {
    if cwd.trim().is_empty() {
        return Err("у сессии нет каталога".into());
    }
    // Хеш пришёл из браузера и идёт в командную строку git: только цифры a–f.
    if !valid_commit_hash(hash) {
        return Err("некорректный хеш коммита".into());
    }
    let hash = hash.to_ascii_lowercase();
    let base = range_base(cwd, base)?;
    // Поля разделены `\x1f`, сообщение начинается после `\x1e`: в теле коммита
    // может быть почти любой текст, поэтому оно идёт последним.
    let meta = git(
        cwd,
        &[
            "show",
            "-s",
            "--no-color",
            "--date=unix",
            &format!(
                "--pretty=format:%H{FIELD}%h{FIELD}%an{FIELD}%ae{FIELD}%ct{FIELD}%D{FIELD}%s{RECORD}%B{RECORD}%G?{FIELD}%GS{FIELD}%GF{FIELD}%GG"
            ),
            &hash,
        ],
    )
    .map_err(|e| detail_error(&e, cwd))?;
    let mut parts = meta.split(RECORD);
    let fields = parts.next().unwrap_or_default();
    let message = parts.next().unwrap_or_default();
    // Подпись идёт последней: `%GG` — свободный текст git/gpg, разделители в
    // нём не встречаются, но порядок полей от этого не зависит.
    let signature = signature_of(parts.next().unwrap_or_default());
    let mut fields = fields.split(FIELD);
    let full = fields.next().unwrap_or_default().trim().to_owned();
    let short = fields.next().unwrap_or_default().trim().to_owned();
    let author = fields.next().unwrap_or_default().trim().to_owned();
    let email = fields.next().unwrap_or_default().trim().to_owned();
    let ts = fields
        .next()
        .unwrap_or_default()
        .trim()
        .parse::<i64>()
        .unwrap_or(0);
    // Для подробностей из пометок нужны только теги: ветки приходят отдельным
    // списком `git branch --contains`, а `refs` у строки истории остаются её.
    let tags = tags_of(fields.next().unwrap_or_default());
    let subject = fields.next().unwrap_or_default().trim().to_owned();
    let body = body_of(message);

    // Список файлов и статистика — два вывода одного diff: git перечисляет
    // файлы в одном порядке, поэтому строки сопоставляются по номеру. У выбора
    // из нескольких коммитов вместо одного коммита сравниваются два дерева.
    let names = diff_stat(cwd, base.as_deref(), &hash, "--name-status")
        .map_err(|e| detail_error(&e, cwd))?;
    let numstat =
        diff_stat(cwd, base.as_deref(), &hash, "--numstat").map_err(|e| detail_error(&e, cwd))?;
    let statuses = parse_name_status(&names);
    let mut found = parse_numstat(&numstat);
    let additions = found.iter().map(|s| s.additions).sum();
    let deletions = found.iter().map(|s| s.deletions).sum();
    let files_truncated = found.len() > MAX_COMMIT_FILES;
    found.truncate(MAX_COMMIT_FILES);
    let files = found
        .into_iter()
        .enumerate()
        .map(|(i, stat)| {
            let (status, path, orig) = match statuses.get(i) {
                // Путь берём из name-status: у переименования там новый путь.
                Some((path, orig, status)) => (
                    status.clone(),
                    if path.is_empty() { stat.path.clone() } else { path.clone() },
                    if orig.is_empty() { stat.orig.clone() } else { orig.clone() },
                ),
                None => ("M".to_owned(), stat.path.clone(), stat.orig.clone()),
            };
            CommitFile {
                path,
                orig,
                status,
                additions: stat.additions,
                deletions: stat.deletions,
                binary: stat.binary,
            }
        })
        .collect();

    Ok(CommitDetail {
        hash: full,
        short,
        subject,
        body,
        author,
        email,
        ts: ts.saturating_mul(1000),
        tags,
        files,
        additions,
        deletions,
        files_truncated,
        signature,
        branches: branches(cwd, &hash),
    })
}

/// Патч одного файла из коммита: `git show` с путями, чтобы не тащить весь
/// коммит. Для переименования передаются оба пути — иначе git покажет файл как
/// новый. Текст ограничен `MAX_FILE_BYTES`.
#[derive(Debug)]
pub struct Diff {
    pub text: String,
    pub truncated: bool,
}
pub fn diff(cwd: &str, hash: &str, path: &str, orig: &str) -> Result<Diff, String> {
    diff_paths(cwd, None, hash, path, orig)
}

/// Патч файла за диапазон `base`..`hash` — для вкладки общего диффа нескольких
/// выбранных коммитов. Пустой `base` — диапазон начинается с пустого дерева.
pub fn diff_range(
    cwd: &str,
    base: &str,
    hash: &str,
    path: &str,
    orig: &str,
) -> Result<Diff, String> {
    diff_paths(cwd, Some(base), hash, path, orig)
}

fn diff_paths(
    cwd: &str,
    base: Option<&str>,
    hash: &str,
    path: &str,
    orig: &str,
) -> Result<Diff, String> {
    if cwd.trim().is_empty() {
        return Err("у сессии нет каталога".into());
    }
    if !valid_commit_hash(hash) {
        return Err("некорректный хеш коммита".into());
    }
    if path.trim().is_empty() {
        return Err("не указан файл".into());
    }
    let hash = hash.to_ascii_lowercase();
    let base = range_base(cwd, base)?;
    let mut args = match base.as_deref() {
        Some(base) => vec!["diff", "--no-color", "-M", base, hash.as_str(), "--", path],
        None => vec![
            "show",
            "--no-color",
            "--format=",
            "-M",
            hash.as_str(),
            "--",
            path,
        ],
    };
    if !orig.is_empty() && orig != path {
        args.push(orig);
    }
    // Читаем не больше предела показа: патч большого файла иначе занял бы
    // память целиком, прежде чем его обрежут.
    let (bytes, truncated) = git_bytes_limited(cwd, &args, max_bytes(aipanel_proto::MAX_FILE_BYTES))
        .map_err(|e| detail_error(&e, cwd))?;
    // Патч почти весь ASCII, а строки файла — в его кодировке: определяем её
    // по прочитанному началу, и windows-1251 открывается читаемым текстом.
    // Разрезанный пределом символ UTF-8 отбрасывается декодером.
    let text = crate::text::decode(&bytes, truncated);
    Ok(Diff { text, truncated })
}

/// Начало диапазона для общего диффа: хеш из браузера проверяется, как любой
/// другой, а пустой заменяется деревом без файлов — так сравнивается выбор,
/// в котором есть корневой коммит.
fn range_base(cwd: &str, base: Option<&str>) -> Result<Option<String>, String> {
    match base {
        None => Ok(None),
        Some("") => Ok(Some(empty_tree(cwd)?)),
        Some(base) => {
            if !valid_commit_hash(base) {
                return Err("некорректный хеш коммита".into());
            }
            Ok(Some(base.to_ascii_lowercase()))
        }
    }
}

/// Вывод `--name-status` или `--numstat`: у одного коммита его сравнивает
/// `git show`, у выбора из нескольких — `git diff` двух деревьев.
fn diff_stat(cwd: &str, base: Option<&str>, hash: &str, mode: &str) -> Result<String, String> {
    match base {
        Some(base) => git(
            cwd,
            &["diff", "--no-color", mode, "-z", "-M", "-C", base, hash],
        ),
        None => git(
            cwd,
            &[
                "show",
                "--no-color",
                mode,
                "-z",
                "--format=",
                "-M",
                "-C",
                hash,
            ],
        ),
    }
}

/// Байты файла `path` из дерева коммита `rev` — для картинок в панели Git:
/// показывать надо версию того коммита, а не рабочую копию. `rev` с `^` в конце
/// — версия до правки, то есть родитель коммита. Размер ограничен
/// `MAX_IMAGE_BYTES`: больше панель всё равно не покажет.
pub fn blob(cwd: &str, rev: &str, path: &str) -> Result<Vec<u8>, String> {
    if cwd.trim().is_empty() {
        return Err("у сессии нет каталога".into());
    }
    if !aipanel_proto::valid_image_rev(rev) {
        return Err("некорректный хеш коммита".into());
    }
    if !valid_blob_path(path) {
        return Err("некорректный путь".into());
    }
    let spec = format!("{}:{}", rev.to_ascii_lowercase(), path);
    let too_large = || {
        format!(
            "картинка больше {} МБ",
            aipanel_proto::MAX_IMAGE_BYTES >> 20
        )
    };
    // Сначала размер: `cat-file -s` отдаёт число, не поднимая в память сам
    // объект, поэтому большой файл из истории не занимает её до проверки.
    let Ok((size, _)) = git_bytes_limited(cwd, &["cat-file", "-s", &spec], 128) else {
        return Err(format!("файла {path} нет в этой версии коммита"));
    };
    let Ok(size) = String::from_utf8_lossy(&size).trim().parse::<u64>() else {
        return Err("не удалось определить размер файла".to_owned());
    };
    if size > aipanel_proto::MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    // Обычный случай ошибки — файла в этой версии нет: он добавлен или удалён
    // именно этим коммитом, а у корневого коммита нет и родителя.
    let Ok((bytes, truncated)) = git_bytes_limited(
        cwd,
        &["cat-file", "blob", &spec],
        max_bytes(aipanel_proto::MAX_IMAGE_BYTES),
    ) else {
        return Err(format!("файла {path} нет в этой версии коммита"));
    };
    if truncated {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Путь файла в дереве git: относительный, через `/`, без `..` и управляющих
/// символов. Строка приходит из браузера, поэтому дальше неё git не пускаем.
fn valid_blob_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.chars().any(char::is_control)
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Содержимое файла `path` в коммите `hash` — для перехода из диффа: показывать
/// надо файл той ветки, а не рабочую копию. `hash` с `^` в конце — версия до
/// правки: по ней патч раскрывает строки, которых в самом патче нет. Текст
/// ограничен `MAX_FILE_BYTES`.
pub fn file_at(cwd: &str, hash: &str, path: &str) -> Result<Diff, String> {
    if cwd.trim().is_empty() {
        return Err("у сессии нет каталога".into());
    }
    if !valid_image_rev(hash) {
        return Err("некорректный хеш коммита".into());
    }
    if path.trim().is_empty() {
        return Err("не указан файл".into());
    }
    let spec = format!("{}:{}", hash.to_ascii_lowercase(), path);
    let (bytes, truncated) = git_bytes_limited(
        cwd,
        &["cat-file", "blob", &spec],
        max_bytes(aipanel_proto::MAX_FILE_BYTES),
    )?;
    let text = crate::text::decode(&bytes, truncated);
    Ok(Diff { text, truncated })
}

/// Файлы коммита `hash`, где встречается слово `name` (git grep по дереву):
/// кандидаты для поиска объявления в той версии, а не в рабочей копии.
pub fn grep_name(cwd: &str, hash: &str, name: &str) -> Vec<String> {    if cwd.trim().is_empty() || !valid_commit_hash(hash) || name.trim().is_empty() {
        return Vec::new();
    }
    let lowercase = hash.to_ascii_lowercase();
    let out = git(
        cwd,
        &[
            "grep",
            "--name-only",
            "-w",
            "-F",
            name,
            &lowercase,
            "--",
            "*.rs",
            "*.kt",
            "*.kts",
            "*.java",
            "*.js",
            "*.mjs",
            "*.cjs",
            "*.jsx",
            "*.ts",
            "*.mts",
            "*.cts",
            "*.tsx",
            "*.go",
            "*.py",
            "*.pyi",
            "*.c",
            "*.h",
            "*.cpp",
            "*.cc",
            "*.cxx",
            "*.hpp",
            "*.hh",
            "*.hxx",
            "*.ipp",
            "*.tpp",
            "*.inl",
            "*.ixx",
            "*.cppm",
        ],
    );
    match out {
        // Ничего не нашлось — git grep завершается с кодом 1, это не ошибка.
        Ok(text) => {
            let prefix = format!("{lowercase}:");
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                // С деревом git печатает `<rev>:<путь>`; путь — без префикса.
                .map(|line| line.strip_prefix(&prefix).unwrap_or(line))
                .map(str::to_owned)
                .collect()
        }
        Err(_) => Vec::new(),
    }
}

/// Адрес `origin`, а без него — первого удалённого: remote в репозитории может
/// зваться иначе (`upstream`), и адрес в шапке панели не должен пропадать.
/// Имя в командную строку приходит из `git remote`, поэтому в кавычки не берётся.
fn remote_url(cwd: &str) -> String {
    let list = git(cwd, &["remote"]).unwrap_or_default();
    let names: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    let chosen = names
        .iter()
        .copied()
        .find(|name| *name == "origin")
        .or_else(|| names.first().copied());
    let Some(name) = chosen else {
        return String::new();
    };
    git(cwd, &["remote", "get-url", name])
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}

/// Ветки репозитория и адрес (`origin`, а без него первого): имя, кончик,
/// текущая ли и удалённая.
pub fn list_branches(cwd: &str) -> (String, Vec<BranchInfo>) {
    if cwd.trim().is_empty() {
        return (String::new(), Vec::new());
    }
    let remote = remote_url(cwd);
    let out = git(
        cwd,
        &[
            "for-each-ref",
            "--format=%(refname)%1f%(refname:short)%1f%(HEAD)%1f%(objectname)",
            "refs/heads",
            "refs/remotes",
        ],
    )
    .unwrap_or_default();
    let mut branches = Vec::new();
    for line in out.lines() {
        let mut parts = line.split('\u{1f}');
        let full = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("").trim();
        let head = parts.next().unwrap_or("").trim();
        let hash = parts.next().unwrap_or("").trim();
        // `origin/HEAD` — символическая ссылка, а не ветка.
        if name.is_empty() || name.ends_with("/HEAD") || hash.is_empty() {
            continue;
        }
        branches.push(BranchInfo {
            name: name.to_owned(),
            hash: hash.to_owned(),
            current: head == "*",
            remote: full.starts_with("refs/remotes/"),
        });
    }
    // Текущая первой, затем локальные, затем удалённые; внутри — по имени.
    branches.sort_by(|a, b| {
        b.current
            .cmp(&a.current)
            .then_with(|| a.remote.cmp(&b.remote))
            .then_with(|| a.name.cmp(&b.name))
    });
    branches.truncate(aipanel_proto::MAX_BRANCHES);
    (remote, branches)
}

/// Содержимое дерева `spec` (`HEAD`, `master`, `master:src`): строки `git
/// ls-tree -l`, которые разбирает панель файлов.
pub fn ls_tree(cwd: &str, spec: &str) -> Result<String, String> {
    git(cwd, &["ls-tree", "-l", spec])
}

/// Файлы, изменённые коммитом `hash` (включая корневой): для перехода из
/// диффа — открывать патчем или полным файлом.
pub fn changed_files(cwd: &str, hash: &str) -> Result<Vec<String>, String> {
    if cwd.trim().is_empty() || !valid_commit_hash(hash) {
        return Ok(Vec::new());
    }
    let out = git(
        cwd,
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            "--root",
            "-z",
            &hash.to_ascii_lowercase(),
        ],
    )?;
    Ok(out
        .split('\0')
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Запуск git в каталоге `cwd`; на ошибку — то, что написал git.
fn git(cwd: &str, args: &[&str]) -> Result<String, String> {
    git_bytes(cwd, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// Вывод git как есть, байтами: текст файла может быть в windows-1251, и
/// терять его при разборе UTF-8 нельзя — кодировку определит `text::decode`.
fn git_bytes(cwd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = git_cmd(cwd);
    cmd.args(args);
    run_git(cmd)
}

/// Команда git в каталоге `cwd` с общими ключами. Раньше `-C`, чем подкоманда:
/// так git понимает, чей это репозиторий.
pub(crate) fn git_cmd(cwd: &str) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).arg("-c").arg("core.quotepath=false");
    // Агент живёт в фоне без консоли: без этого флага окно git мигало бы на
    // экране при каждом открытии панели.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Запуск подготовленной команды с перехватом вывода; на ошибку — stderr git.
fn run_git(mut cmd: Command) -> Result<Vec<u8>, String> {
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let out = cmd.output().map_err(|e| git_spawn_error(&e))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
}

/// Запуск git с пределом вывода: сверх `limit` байты отбрасываются, а не
/// копятся в памяти. Второе значение — ответ был обрезан.
fn git_bytes_limited(cwd: &str, args: &[&str], limit: usize) -> Result<(Vec<u8>, bool), String> {
    let mut cmd = git_cmd(cwd);
    cmd.args(args);
    run_git_limited(cmd, limit)
}

/// Предел в байтах для константы протокола: на 32-битной машине она может не
/// поместиться в `usize`, тогда предела нет.
fn max_bytes(limit: u64) -> usize {
    usize::try_from(limit).unwrap_or(usize::MAX)
}

/// Оба потока дочитываются одновременно: заполненный stderr не останавливает
/// git на середине вывода. Код завершения и сообщение об ошибке сохраняются,
/// даже когда превышен предел и лишние байты выброшены.
fn run_git_limited(mut cmd: Command, limit: usize) -> Result<(Vec<u8>, bool), String> {
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| git_spawn_error(&e))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (output, errors) = std::thread::scope(|scope| {
        let errors = scope.spawn(|| read_limited(stderr, 64 << 10));
        let output = read_limited(stdout, limit);
        (output, errors.join().expect("stderr reader"))
    });
    let status = child.wait().map_err(|e| e.to_string())?;
    let (errors, _) = errors.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(String::from_utf8_lossy(&errors).trim().to_owned());
    }
    output.map_err(|e| e.to_string())
}

/// Чтение потока блоками: память ограничена `limit`, всё лишнее только
/// дочитывается и выбрасывается. Второе значение — предел был достигнут.
pub(crate) fn read_limited(mut reader: impl Read, limit: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut buffer = [0u8; 8192];
    loop {
        let count = match reader.read(&mut buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 {
            return Ok((bytes, truncated));
        }
        let keep = count.min(limit.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&buffer[..keep]);
        truncated |= keep < count;
    }
}

fn git_spawn_error(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "git не установлен на машине агента".to_owned(),
        _ => format!("не удалось запустить git: {error}"),
    }
}

/// OID пустого дерева в формате репозитория (SHA-1 или SHA-256): с ним
/// сравнивается диапазон, который начинается с корневого коммита. Пустой вход
/// `hash-object` как раз и означает дерево без файлов.
fn empty_tree(cwd: &str) -> Result<String, String> {
    let mut cmd = git_cmd(cwd);
    cmd.args(["hash-object", "-t", "tree", "--stdin"]);
    // Без `-w` объект только вычисляется: репозиторий не меняется.
    cmd.stdin(std::process::Stdio::null());
    run_git(cmd).map(|out| String::from_utf8_lossy(&out).trim().to_owned())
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
            let (refs, tags) = split_refs_and_tags(fields.next()?);
            let parents = fields
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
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
                refs,
                tags,
                parents,
                snippet: String::new(),
            })
        })
        .collect()
}

/// Разбор вывода с телом сообщения: поля прежние, восьмым идёт тело, записи
/// разделены NUL. Для каждого коммита выбирается строка тела с найденным
/// текстом — она показывается под темой, если в теме совпадения нет.
fn parse_with_body(text: &str, filter: &LogFilter) -> Vec<CommitInfo> {
    text.split(BODY_RECORD)
        .filter_map(|record| {
            let record = record.trim_start_matches(['\n', '\r']);
            if record.is_empty() {
                return None;
            }
            let mut fields = record.splitn(8, FIELD);
            let hash = fields.next()?.trim().to_owned();
            let short = fields.next()?.trim().to_owned();
            let author = fields.next()?.trim().to_owned();
            let ts = fields.next()?.trim().parse::<i64>().unwrap_or(0);
            let (refs, tags) = split_refs_and_tags(fields.next()?);
            let parents = fields
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let subject = fields.next().unwrap_or_default().trim().to_owned();
            let body = fields.next().unwrap_or_default();
            if hash.is_empty() {
                return None;
            }
            let snippet = body_snippet(&subject, body, filter);
            Some(CommitInfo {
                hash,
                short,
                subject,
                author,
                ts: ts.saturating_mul(1000),
                refs,
                tags,
                parents,
                snippet,
            })
        })
        .collect()
}

/// Строка тела, в которой нашёлся запрос; пусто — совпадение в теме или его нет.
/// Регулярные выражения git ищет сам, а для показа берём первое тело без
/// совпадения: у регулярки может не быть буквального текста.
fn body_snippet(subject: &str, body: &str, filter: &LogFilter) -> String {
    // Слишком длинная строка — не подсказка, а полотно: обрезаем.
    const MAX: usize = 240;
    let query = filter.query.trim();
    if query.is_empty() || filter.regex {
        return String::new();
    }
    let hit = |line: &str| {
        if filter.case_sensitive {
            line.contains(query)
        } else {
            line.to_lowercase().contains(&query.to_lowercase())
        }
    };
    if hit(subject) {
        return String::new();
    }
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || !hit(line) {
            continue;
        }
        // Слишком длинная строка — не подсказка, а полотно: обрезаем.
        let mut chars = line.chars();
        let short: String = chars.by_ref().take(MAX).collect();
        return if chars.next().is_some() {
            format!("{short}…")
        } else {
            short
        };
    }
    String::new()
}

/// Пометки коммита: `HEAD -> master, origin/master, tag: v1.2` → ветки
/// `master`, `origin/master` и теги `v1.2`. Стрелка HEAD человеку не нужна —
/// ветка и так на своём коммите, а тег показывается без служебного префикса.
fn split_refs_and_tags(raw: &str) -> (Vec<String>, Vec<String>) {
    let mut refs = Vec::new();
    let mut tags = Vec::new();
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(tag) = part.strip_prefix("tag: ") {
            tags.push(tag.to_owned());
        } else {
            refs.push(part.strip_prefix("HEAD -> ").unwrap_or(part).to_owned());
        }
    }
    (refs, tags)
}

/// Теги из пометок `%D`: `HEAD -> master, tag: v1.2` → `v1.2`. Служебный
/// префикс отбрасывается, ветки сюда не попадают — они в `branches`.
fn tags_of(raw: &str) -> Vec<String> {
    split_refs_and_tags(raw).1
}

/// Тело сообщения без первой строки: в панели тема стоит отдельно, а ниже —
/// остальное. Пустые строки между ними не нужны, отступы текста сохраняются.
fn body_of(message: &str) -> String {
    let text = message.trim_end_matches(['\n', '\r']);
    match text.split_once('\n') {
        Some((_, rest)) => rest.trim_start_matches(['\n', '\r']).to_owned(),
        None => String::new(),
    }
}

/// Подпись коммита по полям `%G?`, `%GS`, `%GF`, `%GG`: код git превращается в
/// понятное состояние, остальное — в подпись, ключ и подсказку. `None` —
/// коммит не подписан, метку в панели показывать нечего.
fn signature_of(raw: &str) -> Option<CommitSignature> {
    let mut parts = raw.splitn(4, FIELD);
    let code = parts.next().unwrap_or_default().trim();
    let state = match code {
        "G" => "verified",
        // Подпись верна, но доверие ключу не подтверждено (у GPG — `U`).
        "U" => "unverified",
        "B" => "bad",
        "X" | "Y" => "expired",
        "R" => "revoked",
        // Ключа нет: проверить нечем.
        "E" => "missing",
        _ => return None,
    };
    Some(CommitSignature {
        state: state.to_owned(),
        signer: parts.next().unwrap_or_default().trim().to_owned(),
        key: parts.next().unwrap_or_default().trim().to_owned(),
        detail: parts.next().unwrap_or_default().trim().to_owned(),
    })
}

/// Ветки, в которых есть коммит: `git branch --all --contains`. Ошибку не
/// показываем — без веток подробности коммита всё равно полезны.
fn branches(cwd: &str, hash: &str) -> Vec<CommitBranch> {
    // `%(HEAD)` — `*` у текущей; `%(refname)` — полное имя ссылки, по нему
    // однозначно видно, локальная ветка (`refs/heads/`) или удалённая
    // (`refs/remotes/`); `%(refname:short)` — имя для показа.
    let format = "--format=%(HEAD)%00%(refname)%00%(refname:short)";
    match git(cwd, &["branch", "--all", "--contains", hash, format]) {
        Ok(text) => parse_branches(&text),
        Err(_) => Vec::new(),
    }
}

/// Разбор `git branch --all --contains` с форматом выше. Строки разделены
/// переводом строки, поля — NUL, поэтому имена веток с пробелами и слешами
/// читаются однозначно.
///
/// Порядок — по актуальности: текущая, затем локальные, затем удалённые; внутри
/// группы по имени. `remote` берётся из `refs/remotes/`, а не из наличия `/` в
/// имени: локальные ветки тоже бывают с путём (`task/1`). Сортируем до обрезки:
/// текущая ветка может оказаться далеко в выводе git.
fn parse_branches(text: &str) -> Vec<CommitBranch> {
    let mut branches: Vec<CommitBranch> = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\0');
            let head = fields.next().unwrap_or_default();
            let refname = fields.next().unwrap_or_default().trim();
            let name = fields.next().unwrap_or_default().trim();
            if name.is_empty() {
                return None;
            }
            let local = refname.starts_with("refs/heads/");
            let remote = refname.starts_with("refs/remotes/");
            if !local && !remote {
                return None;
            }
            // `refs/remotes/origin/HEAD` — символическая ссылка на ветку по
            // умолчанию, а не ветка: рядом уже стоит сама ветка.
            if remote && refname.ends_with("/HEAD") {
                return None;
            }
            Some(CommitBranch {
                name: name.to_owned(),
                current: head.starts_with('*'),
                remote,
            })
        })
        .collect();
    branches.sort_by(|a, b| {
        b.current
            .cmp(&a.current)
            .then_with(|| a.remote.cmp(&b.remote))
            .then_with(|| a.name.cmp(&b.name))
    });
    branches.truncate(MAX_COMMIT_BRANCHES);
    branches
}

/// Статистика изменений одного файла из `--numstat`.
struct Stat {
    additions: u64,
    deletions: u64,
    binary: bool,
    path: String,
    /// Прежний путь у переименования.
    orig: String,
}

/// `--name-status -z`: `M\0path\0`, у переименования `R100\0old\0new\0`.
/// Возвращает (путь, прежний путь, букву статуса) в порядке git.
fn parse_name_status(text: &str) -> Vec<(String, String, String)> {
    let tokens: Vec<&str> = text.split('\0').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let code = tokens[i].trim().chars().next();
        i += 1;
        let Some(code) = code else { continue };
        let status = code.to_string();
        if matches!(code, 'R' | 'C') {
            let Some(orig) = tokens.get(i) else { break };
            let Some(path) = tokens.get(i + 1) else { break };
            i += 2;
            out.push(((*path).to_owned(), (*orig).to_owned(), status));
        } else {
            let Some(path) = tokens.get(i) else { break };
            i += 1;
            out.push(((*path).to_owned(), String::new(), status));
        }
    }
    out
}

/// `--numstat -z`: `добавлено\tудалено\tpath\0`; у переименования путь пуст, а
/// в следующих двух токенах — прежний и новый. У двоичного файла вместо чисел
/// стоят прочерки.
fn parse_numstat(text: &str) -> Vec<Stat> {
    let tokens: Vec<&str> = text.split('\0').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        i += 1;
        if token.is_empty() {
            continue;
        }
        let mut parts = token.splitn(3, '\t');
        let add = parts.next().unwrap_or_default();
        let del = parts.next().unwrap_or_default();
        let path = parts.next().unwrap_or_default();
        let mut stat = Stat {
            additions: add.parse().unwrap_or(0),
            deletions: del.parse().unwrap_or(0),
            binary: add == "-" || del == "-",
            path: path.to_owned(),
            orig: String::new(),
        };
        if path.is_empty() && i + 1 < tokens.len() {
            tokens[i].clone_into(&mut stat.orig);
            tokens[i + 1].clone_into(&mut stat.path);
            i += 2;
        }
        out.push(stat);
    }
    out
}

/// Ошибка чтения коммита: несуществующий хеш git называет по-своему, а всё
/// остальное — как в истории.
fn detail_error(stderr: &str, cwd: &str) -> String {
    if stderr.contains("bad object")
        || stderr.contains("unknown revision")
        || stderr.contains("not a valid object name")
    {
        return "коммит не найден в репозитории".to_owned();
    }
    friendly(stderr, cwd)
}

/// Состояние нижней панели Git. Хранится у агента (`git.json` в общем каталоге
/// памяти панели), а не в браузере: панель стоит одинаково на всех устройствах.
pub mod state {
    use super::{Deserialize, GitSessionSize, GitState, PathBuf, Serialize};

    pub fn path() -> PathBuf {
        crate::util::state_file("git.json")
    }

    #[derive(Default, Deserialize, Serialize)]
    struct File {
        /// Ключи сессий, у которых панель Git открыта. У каждой сессии своя
        /// панель: переключение не тащит её на соседнюю.
        #[serde(default)]
        sessions: Vec<String>,
        /// Размер панели по сессиям: высота и ширина подробностей у каждой свои.
        #[serde(default)]
        sizes: Vec<GitSessionSize>,
        /// Недавние запросы поиска по истории, новые в начале.
        #[serde(default)]
        queries: Vec<String>,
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

        pub fn state(&self) -> GitState {
            let file = self.read();
            GitState {
                sizes: file.sizes,
                sessions: file.sessions,
                queries: file.queries,
            }
        }

        /// Открыть или закрыть панель у сессии `session`, запомнить размер
        /// панели именно у неё: ширину подробностей и высоту, и недавние
        /// запросы поиска. Неизменённое состояние не пишется: панель шлёт его
        /// на каждое нажатие, а диск должен отдыхать.
        pub fn set(
            &mut self,
            session: &str,
            open: bool,
            width: u32,
            height: u32,
            queries: &[String],
        ) -> Result<bool, String> {
            let width = width.min(aipanel_proto::MAX_GIT_WIDTH);
            let height = height.min(aipanel_proto::MAX_GIT_HEIGHT);
            let queries = aipanel_proto::clean_git_queries(queries);
            let mut file = self.read();
            let mut sessions = file.sessions.clone();
            sessions.retain(|s| s != session);
            if open && !session.is_empty() {
                sessions.push(session.to_owned());
            }
            // Открытых сессий не должно быть бесконечно много: держим свежие.
            if sessions.len() > aipanel_proto::MAX_GIT_SESSIONS {
                let extra = sessions.len() - aipanel_proto::MAX_GIT_SESSIONS;
                sessions.drain(0..extra);
            }
            // Размер панели — свой у каждой сессии. Размер по умолчанию
            // (нули) записи не заводит.
            let mut sizes = file.sizes.clone();
            if !session.is_empty() {
                if width == 0 && height == 0 {
                    sizes.retain(|s| s.session != session);
                } else {
                    match sizes.iter_mut().find(|s| s.session == session) {
                        Some(s) => {
                            s.width = width;
                            s.height = height;
                        }
                        None => sizes.push(GitSessionSize {
                            session: session.to_owned(),
                            width,
                            height,
                        }),
                    }
                }
                if sizes.len() > aipanel_proto::MAX_PANEL_SIZES {
                    let extra = sizes.len() - aipanel_proto::MAX_PANEL_SIZES;
                    sizes.drain(0..extra);
                }
            }
            if sessions == file.sessions && sizes == file.sizes && queries == file.queries {
                return Ok(false);
            }
            file.sessions = sessions;
            file.sizes = sizes;
            file.queries = queries;
            self.save(&file)?;
            Ok(true)
        }

        /// Удалённая сессия не должна оставаться в состоянии открытой, и её
        /// размер панели больше не нужен.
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
                "1111111aaaa 2222222bbbb",
                "Панель: коммиты"
            ]),
            record(&["aaaaaaa0123456789", "aaaaaaa", "Ann", "1690000000", "", "", "Вторая"])
        );
        let commits = parse(&text);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].short, "9f442cd");
        assert_eq!(commits[0].author, "Стас");
        assert_eq!(commits[0].ts, 1_700_000_000_000);
        assert_eq!(commits[0].refs, ["master", "origin/master"]);
        assert_eq!(commits[0].tags, ["v1.2"]);
        assert_eq!(commits[0].parents, ["1111111aaaa", "2222222bbbb"]);
        assert_eq!(commits[0].subject, "Панель: коммиты");
        assert!(commits[1].refs.is_empty());
        assert!(commits[1].tags.is_empty());
        assert!(commits[1].parents.is_empty());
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
        // Картинка в том же коммите: байты из дерева коммита приходят как есть.
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n rest";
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
        std::fs::write(base.join("logo.png"), PNG).unwrap();
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "add",
            "a.txt",
            "logo.png",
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

        let mut history = log(cwd, 10, 0, &LogFilter::default()).unwrap();
        assert_eq!(history.branch, "master");
        assert_eq!(history.commits.len(), 1);
        assert_eq!(history.commits[0].subject, "Первый коммит");
        assert_eq!(history.commits[0].author, "Тест");
        assert_eq!(history.commits[0].refs, ["master"]);
        assert!(history.commits[0].parents.is_empty());
        assert!(history.commits[0].ts > 0);

        // Картинка из коммита — байтами, а не текстом: панель показывает версию
        // того коммита, а не рабочую копию.
        let first = history.commits[0].hash.clone();
        assert_eq!(blob(cwd, &first, "logo.png").unwrap(), PNG);
        assert!(blob(cwd, &first, "nope.png")
            .unwrap_err()
            .contains("нет в этой версии"));
        assert_eq!(blob(cwd, &first, "../a.txt").unwrap_err(), "некорректный путь");
        assert!(blob(cwd, "не-хеш", "logo.png").is_err());
        assert!(blob(cwd, &format!("{first}^^"), "logo.png").is_err());

        // Коммит на другой ветке тоже виден: история читается по всем веткам,
        // как «All branches» в IDEA.
        run(&["checkout", "-q", "-b", "side"]);
        std::fs::write(base.join("b.txt"), "y").unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Боковой",
        ]);
        history = log(cwd, 10, 0, &LogFilter::default()).unwrap();
        assert_eq!(history.branch, "side");
        assert_eq!(history.commits.len(), 2);
        let side = history.commits.iter().find(|c| c.subject == "Боковой").unwrap();
        assert_eq!(side.parents.len(), 1);
        // Родитель — коммит master, он тоже в истории (порядок при равных
        // секундах не гарантирован, поэтому ищем по хешу).
        assert!(history.commits.iter().any(|c| c.hash == side.parents[0]));
        // Порция со сдвигом: вторая страница истории — один старый коммит.
        let older = log(cwd, 10, 1, &LogFilter::default()).unwrap();
        assert_eq!(older.commits.len(), 1);
        assert_ne!(older.commits[0].hash, history.commits[0].hash);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Поиск и фильтры истории: текст, регулярка, регистр, автор, ветка, хеш и
    /// период. Cherry-pick переносит коммит в текущую ветку.
    #[test]
    fn log_filters_and_cherry_pick() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("filters");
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
        let commit = |name: &str, subject: &str| {
            run(&[
                "-c",
                &format!("user.name={name}"),
                "-c",
                "user.email=t@example.ru",
                "commit",
                "-q",
                "-m",
                subject,
            ]);
        };
        run(&["init", "-q", "-b", "master"]);
        std::fs::write(base.join("a.txt"), "1").unwrap();
        run(&["add", "-A"]);
        commit("Стас", "Первый коммит");
        // Секунды у коммитов должны различаться: иначе период не проверить.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(base.join("a.txt"), "2").unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Анна",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Панель Git: поиск",
            "-m",
            "Запрашивает данные о процессах и показывает их в окне.",
        ]);
        let all = log(cwd, 10, 0, &LogFilter::default()).unwrap();
        assert_eq!(all.commits.len(), 2);
        assert_eq!(all.commits[0].subject, "Панель Git: поиск");

        let text = LogFilter {
            query: "поиск".into(),
            ..LogFilter::default()
        };
        let by_subject = log(cwd, 10, 0, &text).unwrap();
        assert_eq!(by_subject.commits.len(), 1);
        // Совпадение в теме — отдельная строка тела не нужна.
        assert!(by_subject.commits[0].snippet.is_empty());
        // Совпадение только в теле — показываем строку, в которой оно есть.
        let by_body = LogFilter {
            query: "данные о процессах".into(),
            ..LogFilter::default()
        };
        let by_body = log(cwd, 10, 0, &by_body).unwrap();
        assert_eq!(by_body.commits.len(), 1);
        assert!(by_body.commits[0].snippet.contains("Запрашивает данные"));
        // Без учёта регистра «ПОИСК» тоже находится, с учётом — нет.
        let loose = LogFilter {
            query: "ПОИСК".into(),
            ..LogFilter::default()
        };
        assert_eq!(log(cwd, 10, 0, &loose).unwrap().commits.len(), 1);
        let exact = LogFilter {
            query: "ПОИСК".into(),
            case_sensitive: true,
            ..LogFilter::default()
        };
        assert!(log(cwd, 10, 0, &exact).unwrap().commits.is_empty());
        let regex = LogFilter {
            query: "^Панель.*поиск$".into(),
            regex: true,
            ..LogFilter::default()
        };
        assert_eq!(log(cwd, 10, 0, &regex).unwrap().commits.len(), 1);

        // Автор и период: вторая страница отсекается началом периода.
        let author = LogFilter {
            user: "Анна".into(),
            ..LogFilter::default()
        };
        assert_eq!(log(cwd, 10, 0, &author).unwrap().commits.len(), 1);
        let since = LogFilter {
            since: all.commits[0].ts,
            ..LogFilter::default()
        };
        assert_eq!(log(cwd, 10, 0, &since).unwrap().commits.len(), 1);
        let until = LogFilter {
            until: all.commits[0].ts.saturating_sub(1),
            ..LogFilter::default()
        };
        assert_eq!(log(cwd, 10, 0, &until).unwrap().commits.len(), 1);
        let branch = LogFilter {
            branch: "master".into(),
            ..LogFilter::default()
        };
        assert_eq!(log(cwd, 10, 0, &branch).unwrap().commits.len(), 2);
        // Поиск по сокращённому хешу показывает сам коммит.
        let head = all.commits[0].short.clone();
        let by_hash = LogFilter {
            query: head,
            ..LogFilter::default()
        };
        let found = log(cwd, 10, 0, &by_hash).unwrap();
        assert_eq!(found.commits.len(), 1);
        assert_eq!(found.commits[0].hash, all.commits[0].hash);

        // Cherry-pick: боковой коммит переносится в master.
        run(&["checkout", "-q", "-b", "side", "HEAD~1"]);
        std::fs::write(base.join("b.txt"), "side").unwrap();
        run(&["add", "-A"]);
        commit("Стас", "Боковой");
        let side = log(cwd, 10, 0, &LogFilter::default()).unwrap();
        let pick = side
            .commits
            .iter()
            .find(|c| c.subject == "Боковой")
            .unwrap()
            .hash
            .clone();
        run(&["checkout", "-q", "master"]);
        cherry_pick(cwd, &pick).unwrap();
        let after = log(cwd, 10, 0, &LogFilter::default()).unwrap();
        assert_eq!(after.branch, "master");
        assert!(after.commits.iter().any(|c| c.subject == "Боковой"));
        assert!(cherry_pick(cwd, "не-хеш").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// рабочая копия и не сам коммит.
    #[test]
    fn blob_reads_the_version_before_the_change() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("blob-parent");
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
        let old: &[u8] = b"\x89PNG\r\n\x1a\n old";
        let new: &[u8] = b"\x89PNG\r\n\x1a\n new";
        run(&["init", "-q", "-b", "master"]);
        std::fs::write(base.join("shot.png"), old).unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Было",
        ]);
        std::fs::write(base.join("shot.png"), new).unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Стало",
        ]);

        let history = log(cwd, 5, 0, &LogFilter::default()).unwrap();
        let head = history.commits[0].hash.clone();
        let root = history.commits[1].hash.clone();
        assert_eq!(blob(cwd, &head, "shot.png").unwrap(), new);
        assert_eq!(blob(cwd, &format!("{head}^"), "shot.png").unwrap(), old);
        // У корневого коммита родителя нет: версия до правки не находится.
        assert!(blob(cwd, &format!("{root}^"), "shot.png").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Большие объекты из истории читаются в пределах показа: картинка сверх
    /// `MAX_IMAGE_BYTES` отклоняется по размеру, а текст и патч обрезаются на
    /// лету, не занимая память целиком.
    #[test]
    fn large_git_objects_are_bounded() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("bounded");
        let cwd = base.to_str().unwrap();
        let limit = max_bytes(aipanel_proto::MAX_FILE_BYTES);
        git(cwd, &["init", "-q", "-b", "master"]).unwrap();
        // Последний символ разрезан пределом: он не должен попасть в текст.
        std::fs::write(base.join("large.txt"), format!("{}я\n", "x".repeat(limit - 1))).unwrap();
        std::fs::write(base.join("exact.txt"), "x".repeat(limit)).unwrap();
        std::fs::write(base.join("small.bin"), [0, 1, 2, 255]).unwrap();
        let large = std::fs::File::create(base.join("large.bin")).unwrap();
        large.set_len(aipanel_proto::MAX_IMAGE_BYTES + 1).unwrap();
        drop(large);
        git(cwd, &["add", "--", "large.txt", "exact.txt", "small.bin", "large.bin"]).unwrap();
        git(
            cwd,
            &[
                "-c",
                "user.name=Тест",
                "-c",
                "user.email=t@example.ru",
                "commit",
                "-q",
                "-m",
                "Пределы",
            ],
        )
        .unwrap();
        let hash = git(cwd, &["rev-parse", "HEAD"]).unwrap();
        let hash = hash.trim();

        let file = file_at(cwd, hash, "large.txt").unwrap();
        assert!(file.truncated);
        assert_eq!(file.text, "x".repeat(limit - 1));
        let exact = file_at(cwd, hash, "exact.txt").unwrap();
        assert!(!exact.truncated);
        assert_eq!(exact.text.len(), limit);
        let patch = diff(cwd, hash, "large.txt", "").unwrap();
        assert!(patch.truncated);
        assert!(patch.text.len() <= limit);
        assert_eq!(blob(cwd, hash, "small.bin").unwrap(), [0, 1, 2, 255]);
        assert!(blob(cwd, hash, "large.bin")
            .unwrap_err()
            .contains("картинка больше"));
        assert!(file_at(cwd, hash, "missing.txt").is_err());
        assert!(blob(cwd, hash, "missing.bin").is_err());
        // Предел буфера соблюдается и тогда, когда поток намного длиннее него.
        let (bytes, truncated) = read_limited(std::io::repeat(42).take(1 << 20), 17).unwrap();
        assert_eq!(bytes, vec![42; 17]);
        assert!(truncated);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn state_survives_restart() {
        let path = project("state").join("git.json");
        let mut store = state::Store::at(path.clone());
        assert_eq!(store.state(), GitState::default());
        assert!(store.set("claude:a", true, 320, 260, &[]).unwrap());
        // Повтор того же — диск не трогаем.
        assert!(!store.set("claude:a", true, 320, 260, &[]).unwrap());
        assert_eq!(
            state::Store::at(path.clone()).state(),
            GitState {
                sizes: vec![GitSessionSize {
                    session: "claude:a".into(),
                    width: 320,
                    height: 260,
                }],
                sessions: vec!["claude:a".into()],
                queries: Vec::new(),
            }
        );
        // Размер у каждой сессии свой: размер второй не трогает первую.
        assert!(store.set("claude:b", true, 420, 300, &[]).unwrap());
        let sizes = store.state().sizes;
        assert_eq!(sizes.len(), 2, "{sizes:?}");
        assert!(sizes
            .iter()
            .any(|s| s.session == "claude:a" && s.width == 320 && s.height == 260));
        assert!(sizes
            .iter()
            .any(|s| s.session == "claude:b" && s.width == 420 && s.height == 300));
        assert_eq!(store.state().sessions, ["claude:a", "claude:b"]);
        // Закрыли у первой — у второй панель остаётся открытой.
        assert!(store.set("claude:a", false, 320, 260, &[]).unwrap());
        assert_eq!(store.state().sessions, ["claude:b"]);
        // Удалённая сессия уходит из состояния вместе со своим размером.
        assert!(store.remove_session("claude:b").unwrap());
        assert!(store.state().sessions.is_empty());
        assert_eq!(store.state().sizes.len(), 1);
        // Мусор из чужого браузера не раздувает файл состояния.
        assert!(store.set("claude:a", true, u32::MAX, u32::MAX, &[]).unwrap());
        let state = store.state();
        assert_eq!(state.sizes[0].width, aipanel_proto::MAX_GIT_WIDTH);
        assert_eq!(state.sizes[0].height, aipanel_proto::MAX_GIT_HEIGHT);
        // Размер по умолчанию (0) запись в файле не оставляет.
        assert!(store.set("claude:a", false, 0, 0, &[]).unwrap());
        assert_eq!(state::Store::at(path.clone()).state(), GitState::default());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn body_skips_the_subject_line() {
        assert_eq!(body_of("Тема"), "");
        assert_eq!(body_of("Тема\n\nТело\nещё\n"), "Тело\nещё");
        // Отступы самого тела — часть текста, их не трогаем.
        assert_eq!(body_of("Тема\n\n  код\n"), "  код");
    }

    #[test]
    fn parse_name_status_reads_rename_and_status() {
        let got = parse_name_status("M\0a.rs\0R100\0old.rs\0new.rs\0D\0gone.rs\0");
        assert_eq!(
            got,
            [
                ("a.rs".to_owned(), String::new(), "M".to_owned()),
                ("new.rs".to_owned(), "old.rs".to_owned(), "R".to_owned()),
                ("gone.rs".to_owned(), String::new(), "D".to_owned()),
            ]
        );
    }

    /// Ветки коммита: текущая помечена и стоит первой, локальные выше
    /// удалённых; признак удалённой — `refs/remotes/`, а не слеш в имени;
    /// удалённый HEAD в список не попадает; внутри группы — по имени.
    #[test]
    fn parse_branches_marks_current_and_strips_remotes() {
        let got = parse_branches(
            " \u{0}refs/remotes/origin/zebra\u{0}origin/zebra\n\
             *\u{0}refs/heads/master\u{0}master\n\
             \u{0}refs/heads/feature\u{0}feature\n\
             \u{0}refs/heads/task/1\u{0}task/1\n\
             +\u{0}refs/heads/worktree-branch\u{0}worktree-branch\n\
             \u{0}refs/remotes/origin/alpha\u{0}origin/alpha\n\
             \u{0}refs/remotes/origin/HEAD\u{0}origin/HEAD\n",
        );
        let names: Vec<&str> = got.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "master",
                "feature",
                "task/1",
                "worktree-branch",
                "origin/alpha",
                "origin/zebra",
            ]
        );
        assert!(got[0].current);
        assert!(!got[1].current);
        assert!(!got[2].remote, "локальная ветка со слешем не удалённая");
        assert!(!got[3].remote);
        assert!(got[4].remote);
        assert!(got[5].remote);
        assert_eq!(parse_branches(""), Vec::new());
    }

    /// Теги берутся только из `tag:`, ветки из `%D` сюда не попадают.
    #[test]
    fn tags_are_split_from_branches() {
        assert_eq!(tags_of("HEAD -> master, tag: v1.2, origin/master"), ["v1.2"]);
        assert_eq!(tags_of("tag: a, tag: b"), ["a", "b"]);
        assert!(tags_of("HEAD -> master, origin/master").is_empty());
        assert!(tags_of("").is_empty());
    }

    /// Подпись: коды `%G?` превращаются в состояния, а `%GS`/`%GF`/`%GG` — в
    /// подписанта, ключ и подсказку.
    #[test]
    fn signature_states_are_read() {
        let f = FIELD;
        let raw = |code: &str, who: &str, key: &str, why: &str| format!("{code}{f}{who}{f}{key}{f}{why}");
        let good = signature_of(&raw(
            "G",
            "agarkov.s2@rwb.ru",
            "SHA256:QQAwEquc",
            "Good \"git\" signature",
        ))
        .unwrap();
        assert_eq!(good.state, "verified");
        assert_eq!(good.signer, "agarkov.s2@rwb.ru");
        assert_eq!(good.key, "SHA256:QQAwEquc");
        assert!(good.detail.contains("Good"));
        // Без подписи метки нет, даже если git ответил «N».
        assert!(signature_of(&raw("N", "", "", "")).is_none());
        assert!(signature_of("").is_none());
        for (code, state) in [
            ("U", "unverified"),
            ("B", "bad"),
            ("X", "expired"),
            ("Y", "expired"),
            ("R", "revoked"),
            ("E", "missing"),
        ] {
            let sig = signature_of(&raw(code, "кто-то", "ключ", "почему")).unwrap();
            assert_eq!(sig.state, state);
        }
        // Сообщение git может быть в несколько строк — оно уходит в подсказку.
        let many = signature_of(&format!("G{f}who{f}key{f}первая\nвторая")).unwrap();
        assert!(many.detail.contains("вторая"));
    }

    #[test]
    fn parse_numstat_reads_paths_rename_and_binary() {
        let got = parse_numstat("1\t2\ta.rs\0-\t-\timg.png\0");
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].path.as_str(), got[0].additions, got[0].deletions),
            ("a.rs", 1, 2)
        );
        assert!(got[1].binary);
        // Переименование: путь пуст, дальше два токена.
        let got = parse_numstat("0\t0\t\0old.rs\0new.rs\0");
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].orig.as_str(), got[0].path.as_str()), ("old.rs", "new.rs"));
    }

    /// Настоящий репозиторий: сообщение, автор, файлы и переименование.
    #[test]
    fn show_reads_message_files_and_rename() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("show");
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
        std::fs::write(base.join("old.txt"), "one\ntwo\n").unwrap();
        std::fs::write(base.join("gone.txt"), "bye\n").unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Первый",
        ]);
        std::fs::rename(base.join("old.txt"), base.join("new.txt")).unwrap();
        std::fs::remove_file(base.join("gone.txt")).unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Второй: переименование",
            "-m",
            "Тело сообщения\nвторая строка",
        ]);
        let hash = git(cwd, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();
        run(&["tag", "v1.0"]);

        let commit = show(cwd, &hash).unwrap();
        assert_eq!(commit.subject, "Второй: переименование");
        assert_eq!(commit.body, "Тело сообщения\nвторая строка");
        assert_eq!(commit.author, "Тест");
        assert_eq!(commit.email, "t@example.ru");
        assert!(commit.ts > 0);
        assert_eq!(commit.files.len(), 2);
        let renamed = commit.files.iter().find(|f| f.status == "R").unwrap();
        assert_eq!(
            (renamed.orig.as_str(), renamed.path.as_str()),
            ("old.txt", "new.txt")
        );
        let gone = commit.files.iter().find(|f| f.path == "gone.txt").unwrap();
        assert_eq!(gone.status, "D");
        assert_eq!(gone.deletions, 1);
        assert!(!commit.files_truncated);
        // Коммит без подписи: метки в панели нет.
        assert!(commit.signature.is_none());
        // В тестовом репозитории одна ветка — текущая master, и на коммите тег.
        assert_eq!(commit.branches.len(), 1);
        assert_eq!(commit.branches[0].name, "master");
        assert!(commit.branches[0].current);
        assert_eq!(commit.tags, ["v1.0"]);

        assert_eq!(
            show(cwd, "abc1234").unwrap_err(),
            "коммит не найден в репозитории"
        );
        // Не хеш, а ревизия: в git она не уходит.
        assert_eq!(show(cwd, "HEAD").unwrap_err(), "некорректный хеш коммита");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Несколько выбранных коммитов: заголовок, автор и время — от последнего по
    /// дате, а файлы и строки — всё, что изменилось от родителя самого старого.
    #[test]
    fn show_range_reads_the_diff_of_the_selection() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("range");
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
        let commit = |message: &str| {
            run(&["add", "-A"]);
            run(&[
                "-c",
                "user.name=Тест",
                "-c",
                "user.email=t@example.ru",
                "commit",
                "-q",
                "-m",
                message,
            ]);
            git(cwd, &["rev-parse", "HEAD"]).unwrap().trim().to_owned()
        };
        run(&["init", "-q", "-b", "master"]);
        std::fs::write(base.join("keep.txt"), "keep\n").unwrap();
        std::fs::write(base.join("a.txt"), "one\n").unwrap();
        let first = commit("Первый");
        std::fs::write(base.join("a.txt"), "one\ntwo\n").unwrap();
        let _second = commit("Второй: правка a");
        std::fs::write(base.join("b.txt"), "new\n").unwrap();
        let third_hash = commit("Третий: новый b");

        // Выбраны второй и третий: начало диапазона — первый коммит.
        let range = show_range(cwd, &first, &third_hash).unwrap();
        assert_eq!(range.subject, "Третий: новый b");
        assert_eq!(range.author, "Тест");
        assert_eq!(range.hash, third_hash);
        let paths: Vec<&str> = range.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"a.txt"), "{paths:?}");
        assert!(paths.contains(&"b.txt"), "{paths:?}");
        // keep.txt в диапазоне не менялся — его в списке нет.
        assert!(!paths.contains(&"keep.txt"), "{paths:?}");
        // +1 в a.txt и +1 в b.txt, ни одной удалённой строки.
        assert_eq!(range.additions, 2);
        assert_eq!(range.deletions, 0);

        // В выборе корневой коммит: диапазон начинается с пустого дерева, поэтому
        // в нём видны все файлы — как новые.
        let root = show_range(cwd, "", &third_hash).unwrap();
        let root_paths: Vec<&str> = root.files.iter().map(|f| f.path.as_str()).collect();
        assert!(root_paths.contains(&"keep.txt"), "{root_paths:?}");
        assert!(root_paths.contains(&"a.txt"), "{root_paths:?}");
        assert!(root_paths.contains(&"b.txt"), "{root_paths:?}");
        assert!(root.files.iter().all(|f| f.status == "A"), "{:?}", root.files);

        // Патч файла за диапазон — от начала до последнего коммита выбора.
        let patch = diff_range(cwd, &first, &third_hash, "a.txt", "").unwrap();
        assert!(patch.text.contains("+two"), "{}", patch.text);
        // Начало диапазона тоже проверяется: ревизия в git не уходит.
        assert_eq!(
            show_range(cwd, "HEAD", &third_hash).unwrap_err(),
            "некорректный хеш коммита"
        );
        assert_eq!(
            diff_range(cwd, "HEAD", &third_hash, "a.txt", "").unwrap_err(),
            "некорректный хеш коммита"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Файл в windows-1251 читается и из коммита, и в его патче: кодировку
    /// определяет агент, а не браузер.
    #[test]
    fn file_at_and_diff_read_windows_1251() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("win1251");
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
        // «Привет» в windows-1251.
        std::fs::write(base.join("a.txt"), [0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]).unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Первый",
        ]);
        let hash = git(cwd, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();

        let file = file_at(cwd, &hash, "a.txt").unwrap();
        assert_eq!(file.text, "Привет");
        let patch = diff(cwd, &hash, "a.txt", "").unwrap();
        assert!(patch.text.contains("+Привет"), "{}", patch.text);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Версия файла до правки — по хешу с `^`: из неё патч раскрывает строки
    /// между хунками, которых в самом патче нет.
    #[test]
    fn file_at_reads_parent_of_commit() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("file-parent");
        let cwd = base.to_str().unwrap();
        let commit = |message: &str| {
            git(cwd, &["add", "-A"]).unwrap();
            git(
                cwd,
                &[
                    "-c",
                    "user.name=Тест",
                    "-c",
                    "user.email=t@example.ru",
                    "commit",
                    "-q",
                    "-m",
                    message,
                ],
            )
            .unwrap();
        };
        git(cwd, &["init", "-q", "-b", "master"]).unwrap();
        std::fs::write(base.join("a.txt"), "было\n").unwrap();
        commit("Первый");
        std::fs::write(base.join("a.txt"), "стало\n").unwrap();
        commit("Второй");
        let hash = git(cwd, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();

        assert_eq!(file_at(cwd, &hash, "a.txt").unwrap().text, "стало\n");
        let parent = format!("{hash}^");
        assert_eq!(file_at(cwd, &parent, "a.txt").unwrap().text, "было\n");
        // Дальше родителя ревизия не идёт: в хеше допустим только один `^`.
        assert!(file_at(cwd, &format!("{hash}^^"), "a.txt").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Настоящая проверка подписи: git сам сверяет одноразовый SSH-ключ.
    #[test]
    fn show_reads_a_signed_commit() {
        if Command::new("ssh-keygen").arg("-V").output().is_err() {
            return; // без OpenSSH подписывать нечем
        }
        let base = project("signed");
        let cwd = base.to_str().unwrap();
        let key = base.join("id_ed25519");
        let generated = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .output()
            .expect("ssh-keygen");
        if !generated.status.success() {
            return; // в этой среде ключ не создать
        }
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        let allowed = base.join("allowed_signers");
        std::fs::write(&allowed, format!("t@example.ru {}\n", public.trim())).unwrap();
        let slash = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/");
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
        run(&["config", "gpg.format", "ssh"]);
        run(&["config", "user.name", "Тест"]);
        run(&["config", "user.email", "t@example.ru"]);
        run(&["config", "user.signingkey", &slash(&key)]);
        run(&["config", "gpg.ssh.allowedSignersFile", &slash(&allowed)]);
        std::fs::write(base.join("a.txt"), "x").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-S", "-m", "Подписанный"]);

        let hash = git(cwd, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();
        let commit = show(cwd, &hash).unwrap();
        let signature = commit.signature.expect("git не увидел подпись");
        assert_eq!(signature.state, "verified");
        assert_eq!(signature.signer, "t@example.ru");
        assert!(signature.key.starts_with("SHA256:"), "{}", signature.key);
        assert!(!signature.detail.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Патч одного файла: только его изменения, без остальных файлов коммита.
    #[test]
    fn diff_reads_one_file_from_commit() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("diff");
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
        std::fs::write(base.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(base.join("b.txt"), "stay\n").unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Первый",
        ]);
        std::fs::write(base.join("a.txt"), "one\nthree\n").unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Второй",
        ]);
        let hash = git(cwd, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();

        let patch = diff(cwd, &hash, "a.txt", "").unwrap();
        assert!(patch.text.contains("-two"), "{}", patch.text);
        assert!(patch.text.contains("+three"), "{}", patch.text);
        assert!(!patch.text.contains("b.txt"), "{}", patch.text);
        assert!(!patch.truncated);
        // Файл не менялся — патча нет, но это не ошибка.
        assert!(diff(cwd, &hash, "b.txt", "").unwrap().text.is_empty());
        assert_eq!(diff(cwd, &hash, "", "").unwrap_err(), "не указан файл");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn branches_mark_the_current_one() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("branches");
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
        std::fs::write(base.join("a.txt"), "x\n").unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Первый",
        ]);
        run(&["branch", "feature"]);

        let (_remote, branches) = list_branches(cwd);
        let names: Vec<&str> = branches.iter().map(|b| b.name.as_str()).collect();
        assert!(names.contains(&"master"), "{names:?}");
        assert!(names.contains(&"feature"), "{names:?}");
        let current = branches.iter().find(|b| b.current).expect("текущая");
        assert_eq!(current.name, "master");
        assert!(current.hash.len() >= 7, "{current:?}");
        let feature = branches.iter().find(|b| b.name == "feature").unwrap();
        assert!(!feature.current);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Remote может зваться не `origin` (`upstream`): адрес в шапке панели
    /// берётся у первого из `git remote`, а `origin` остаётся в приоритете.
    #[test]
    fn remote_url_falls_back_to_first_remote() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("remote-first");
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
        run(&["remote", "add", "upstream", "https://example.com/up.git"]);
        assert_eq!(remote_url(cwd), "https://example.com/up.git");
        assert_eq!(list_branches(cwd).0, "https://example.com/up.git");
        run(&["remote", "add", "origin", "https://example.com/me.git"]);
        assert_eq!(remote_url(cwd), "https://example.com/me.git");
        run(&["remote", "remove", "origin"]);
        assert_eq!(remote_url(cwd), "https://example.com/up.git");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `origin/HEAD` — символическая ссылка на ветку по умолчанию: в пометках
    /// коммита она не нужна, рядом уже стоит сама ветка.
    #[test]
    fn log_hides_remote_head() {
        if Command::new("git").arg("--version").output().is_err() {
            return; // без git проверять нечего
        }
        let base = project("remote-head");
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
        std::fs::write(base.join("a.txt"), "x\n").unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Первый",
        ]);
        run(&["update-ref", "refs/remotes/origin/master", "HEAD"]);
        run(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/master",
        ]);

        let history = log(cwd, 10, 0, &LogFilter::default()).unwrap();
        let refs = &history.commits[0].refs;
        assert!(refs.contains(&"master".to_owned()), "{refs:?}");
        assert!(refs.contains(&"origin/master".to_owned()), "{refs:?}");
        assert!(!refs.iter().any(|r| r.ends_with("/HEAD")), "{refs:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
