use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::Value;

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// `2026-11-05 10:06:22Z` по мс с эпохи Unix (UTC).
pub fn iso_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil_from_days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Предел размера лога: при превышении старое содержимое удаляется, лог начинается заново.
const LOG_MAX_BYTES: u64 = 512 * 1024;

/// Пишет строку в stderr и в `~/.aipanel/agent.log` с временем.
pub fn log(message: &str) {
    use std::io::Write;
    eprintln!("{message}");
    let dir = aipanel_dir();
    let path = dir.join("agent.log");
    let _ = std::fs::create_dir_all(&dir);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
        let _ = std::fs::remove_file(&path);
    }
    // Файл прежней схемы ротации больше не нужен.
    let _ = std::fs::remove_file(dir.join("agent.log.1"));
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{} {message}", iso_utc(now_ms()));
    }
}

/// Каталог данных AiPanel (`~/.aipanel`): сюда плагины окон пишут свои отчёты.
pub fn aipanel_dir() -> PathBuf {
    if let Some(dir) = HOME_OVERRIDE.get() {
        return dir.clone();
    }
    std::env::var_os("AIPANEL_HOME").map_or_else(|| home_dir().join(".aipanel"), PathBuf::from)
}

static HOME_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Каталоги, где плагин opencode оставляет отчёты об открытых окнах.
///
/// Плагин берёт `AIPANEL_HOME` из окружения процесса opencode, а там его обычно
/// нет даже у второго экземпляра агента с `--home`: отчёты уходят в `~/.aipanel`.
/// Поэтому смотрим оба места — профильное и общее, иначе второй агент считает,
/// что окон нет, и открывает дубли вместо того, чтобы писать в уже открытую сессию.
pub fn window_reports_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![aipanel_dir().join("opencode")];
    let shared = home_dir().join(".aipanel").join("opencode");
    if !dirs.contains(&shared) {
        dirs.push(shared);
    }
    dirs
}

/// Каталог памяти панели (`~/.aipanel`): закрепы и свёрнутые проекты, избранное,
/// черновики, место чтения, параметры запуска, состояние панелей файлов и Git.
///
/// Он один на пользователя и машину и не зависит от `--home`: вторая копия
/// агента видит те же сессии того же компьютера, и телефон с компьютером должны
/// показывать одно и то же. Своими у копии остаются конфиг, лог, pid и модель
/// голоса — то, что относится к её собственной работе, а не к панели.
pub fn state_dir() -> PathBuf {
    // Отдельный каталог памяти панели — для проверок и для второй копии, которой
    // нужна своя память: `AIPANEL_STATE`.
    if let Some(dir) = std::env::var_os("AIPANEL_STATE") {
        return PathBuf::from(dir);
    }
    let home = home_dir();
    if home.as_os_str().is_empty() {
        // Домашнего каталога не знаем — общего места нет, живём в своём.
        return aipanel_dir();
    }
    home.join(".aipanel")
}

/// Файл памяти панели в общем каталоге. Если в общем его ещё нет, а у копии с
/// `--home` он есть, файл переезжает туда: при первом запуске после обновления
/// память остаётся прежней, а копии больше не расходятся.
pub fn state_file(name: &str) -> PathBuf {
    let shared = state_dir().join(name);
    let own = aipanel_dir().join(name);
    if own != shared && !shared.exists() && own.exists() {
        // Каталог общего файла может быть ещё не создан: `rename` через границу
        // томов не работает, тогда копируем.
        if let Some(dir) = shared.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::rename(&own, &shared).or_else(|_| std::fs::copy(&own, &shared).map(|_| ()));
    }
    shared
}

/// Откладывает файл копии, содержимое которого уже слито с общим: повторно он
/// читаться не должен, но и терять его незачем — рядом остаётся `.old`.
pub fn retire_own(path: &std::path::Path) {
    let _ = std::fs::rename(path, path.with_extension("json.old"));
}

/// Отпечаток файла: время изменения и размер. По нему видно, что файл переписали
/// снаружи, не читая его целиком: память панели на машине общая, и её меняет не
/// только этот агент.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Stamp(Option<(SystemTime, u64)>);

impl Stamp {
    /// Отпечаток файла; у отсутствующего он пустой.
    pub fn of(path: &Path) -> Self {
        let Ok(meta) = std::fs::metadata(path) else {
            return Self(None);
        };
        Self(meta.modified().ok().map(|time| (time, meta.len())))
    }
}

/// Переопределяет каталог данных (флаг `--home`). Нужен второму экземпляру
/// агента, чтобы его конфиг, лог и pid не пересекались с основным; память
/// панели у копий общая (см. `state_dir`).
pub fn set_aipanel_dir(dir: PathBuf) {
    let _ = HOME_OVERRIDE.set(dir);
}

/// Ищет программу: явный путь проверяется как файл, имя — по `PATH` (на Windows
/// с расширениями `.exe`, `.cmd`, `.bat`). Агент может быть запущен с урезанным
/// `PATH`, поэтому у инструментов есть свои запасные каталоги установки.
pub fn find_program(bin: &str) -> Option<PathBuf> {
    if bin.contains(['/', '\\']) {
        let path = PathBuf::from(bin);
        return path.is_file().then_some(path);
    }
    let paths = std::env::var_os("PATH")?;
    let mut names = vec![format!("{bin}.exe"), bin.to_owned()];
    if cfg!(windows) {
        names.push(format!("{bin}.cmd"));
        names.push(format!("{bin}.bat"));
    }
    for dir in std::env::split_paths(&paths) {
        for name in &names {
            let path = dir.join(name);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Программа opencode: по `PATH`, затем в `~/.opencode/bin`.
pub fn find_opencode_exe(bin: &str) -> Option<PathBuf> {
    if let Some(path) = find_program(bin) {
        return Some(path);
    }
    if bin.contains(['/', '\\']) {
        return None;
    }
    let names = if cfg!(windows) {
        vec![format!("{bin}.exe"), bin.to_owned()]
    } else {
        vec![bin.to_owned()]
    };
    let dir = home_dir().join(".opencode").join("bin");
    names
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

/// Полный путь к программе: по PATH, затем в `~/.opencode/bin`. Агент может быть
/// запущен с урезанным PATH, в котором нет каталога установки opencode.
pub fn resolve_exe(bin: &str) -> String {
    find_opencode_exe(bin).map_or_else(|| bin.to_owned(), |p| p.to_string_lossy().into_owned())
}

pub fn now_ms() -> i64 {
    to_ms(SystemTime::now())
}

/// Начало ошибки агента «такого каталога нет». По этому началу панель
/// (`crates/server/static/app.js`, `DIR_MISSING`) предлагает создать каталог
/// и повторяет запуск с флагом `create`.
pub const DIR_MISSING: &str = "каталог не найден: ";

/// Каталог для новой сессии должен быть существующим абсолютным путём:
/// относительный путь зависел бы от каталога, из которого запущен агент.
pub fn session_dir(cwd: &str) -> Result<&Path, String> {
    session_dir_with(cwd, false)
}

/// Как `session_dir`, но `create` разрешает создать отсутствующий каталог:
/// панель спрашивает об этом у человека и повторяет запуск.
pub fn session_dir_with(cwd: &str, create: bool) -> Result<&Path, String> {
    let dir = Path::new(cwd);
    if !dir.is_absolute() {
        return Err(format!("укажите абсолютный путь к каталогу: {cwd}"));
    }
    if !dir.is_dir() {
        if !create {
            return Err(format!("{DIR_MISSING}{cwd}"));
        }
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("не удалось создать каталог {cwd}: {e}"))?;
    }
    Ok(dir)
}

pub fn to_ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Обрезает строку до `max` символов, не разрывая символ UTF-8.
pub fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((idx, _)) => format!(
            "{}…\n[обрезано, всего {} симв.]",
            &s[..idx],
            s.chars().count()
        ),
        None => s.to_owned(),
    }
}

/// Последний компонент пути с любым разделителем.
pub fn basename(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// Текст входа инструмента: команда или путь, иначе JSON. В ленте он
/// показывается целиком — у блока инструмента своя прокрутка.
pub fn tool_input(input: &Value) -> String {
    for key in [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "prompt",
    ] {
        if let Some(s) = input.get(key).and_then(Value::as_str) {
            let rest = input.as_object().map_or(1, serde_json::Map::len);
            if rest == 1 || key == "command" {
                return s.to_owned();
            }
            break;
        }
    }
    serde_json::to_string_pretty(input).unwrap_or_default()
}

/// Инструменты, которые меняют файлы: их содержимое показывается диффом.
pub fn is_edit_tool(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "edit" | "multiedit" | "write" | "notebookedit" | "patch" | "apply_patch"
    )
}

/// Инструменты, которые запускают подагента: `Agent` у Claude Code (раньше
/// `Task`) и `subagent` у opencode (в старых версиях `task`). Панель показывает
/// их вызов карточкой в ленте, а ленту подагента открывает из неё.
pub fn is_subagent_tool(name: &str) -> bool {
    matches!(name, "Agent" | "Task" | "subagent" | "task")
}

pub fn tool_path(input: &Value) -> Option<&str> {
    input
        .get("file_path")
        .or_else(|| input.get("path"))
        .and_then(Value::as_str)
}

/// Текст вызова инструмента: для правок файлов достаточно пути, содержимое
/// приходит отдельным элементом ленты с диффом.
pub fn tool_text(name: Option<&str>, input: &Value) -> String {
    match name
        .filter(|n| is_edit_tool(n))
        .and_then(|_| tool_path(input))
    {
        Some(path) => path.to_owned(),
        None => tool_input(input),
    }
}

/// С какой длины однострочный JSON разворачивается: короткая запись вроде
/// `{"ok":true}` в несколько строк читается хуже, чем в одну.
const INLINE_JSON_CHARS: usize = 80;

/// Дальше этого JSON не разворачивается: такой вывод в ленте всё равно не
/// читают целиком, а разворот заметно увеличивает передачу.
const MAX_JSON_BYTES: usize = 512 * 1024;

/// Развёрнутая запись JSON-объекта или массива, если `text` — ровно одна
/// такая запись в одну строку: многострочный JSON уже развёрнут, а не-JSON
/// разбирать нельзя. `None` — разворачивать нечего.
fn expanded_value(text: &str) -> Option<String> {
    let t = text.trim();
    if t.len() > MAX_JSON_BYTES
        || t.contains('\n')
        || !(t.starts_with('{') || t.starts_with('['))
    {
        return None;
    }
    match serde_json::from_str::<Value>(t) {
        Ok(v @ (Value::Object(_) | Value::Array(_))) => serde_json::to_string_pretty(&v).ok(),
        _ => None,
    }
}

/// То же, но только для длинной записи: короткая и в одну строку читается
/// нормально, а разворот делает её длиннее.
fn long_json(text: &str) -> Option<String> {
    if text.trim().chars().count() <= INLINE_JSON_CHARS {
        return None;
    }
    expanded_value(text)
}

/// Однострочный JSON в выводе инструмента — развёрнутым. Длинную строку в
/// ленте не читают, а горизонтальная прокрутка прячет её конец. Строку ломает
/// агент: панель только подсвечивает готовый текст и не меняет его.
///
/// Многострочный JSON уже развёрнут, короткий не мешает, а не-JSON разбирать
/// нельзя — они остаются как есть.
pub fn pretty_json(text: &str) -> String {
    long_json(text).unwrap_or_else(|| text.to_owned())
}

/// Сколько сообщений читать для страницы ленты: `0` — обычная страница, иначе
/// просимое число, но не больше [`aipanel_proto::MAX_FEED_PAGE`] — больше
/// opencode за раз не отдаёт.
pub fn feed_page(page: usize, default: usize) -> usize {
    if page == 0 {
        default
    } else {
        page.clamp(1, aipanel_proto::MAX_FEED_PAGE)
    }
}

/// Патч коммита для однострочного JSON — по развёрнутым версиям: обе стороны
/// файла в git — одна строка, и обычный патч показывает её удалённой и
/// добавленной целиком. Пересобираются только патчи, где каждая сторона —
/// одна строка: у файла, уже разбитого на строки, патч читается как есть.
/// `None` — патч оставить от git.
pub fn pretty_json_patch(patch: &str) -> Option<String> {
    let lines: Vec<&str> = patch.trim_end_matches('\n').split('\n').collect();
    let hunk = lines.iter().position(|l| l.starts_with("@@ "))?;
    if lines[hunk + 1..].iter().any(|l| l.starts_with("@@ ")) {
        return None;
    }
    // Стороны файла: по одной строке на сторону, плюс отметки git о конце
    // файла без перевода строки. Всё остальное — контекст, его не пересобрать.
    let (mut old, mut new) = (None, None);
    for line in &lines[hunk + 1..] {
        if line.starts_with('\\') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('-') {
            if old.replace(rest).is_some() {
                return None;
            }
        } else {
            let rest = line.strip_prefix('+')?;
            if new.replace(rest).is_some() {
                return None;
            }
        }
    }
    let old_pretty = match old {
        Some(text) => Some(expanded_value(text)?),
        None => None,
    };
    let new_pretty = match new {
        Some(text) => Some(expanded_value(text)?),
        None => None,
    };
    // Развёрнутые версии совпали: менялось только форматирование, и патч git
    // покажет это лучше, чем одинаковая пара строк.
    if old_pretty.is_some() && old_pretty == new_pretty {
        return None;
    }
    let long = [&old, &new]
        .into_iter()
        .flatten()
        .any(|s| s.chars().count() > INLINE_JSON_CHARS);
    if !long {
        return None;
    }
    let count = |text: &Option<String>| text.as_deref().map_or(0, |s| s.lines().count());
    let (old_count, new_count) = (count(&old_pretty), count(&new_pretty));
    let from = |count: usize| i32::from(count > 0);
    // Номера строк у развёрнутого патча — от развёрнутой версии: у мини-
    // фицированного файла они всё равно не значили ничего, кроме «строка 1».
    let mut out = lines[..hunk].join("\n");
    out.push_str(&format!(
        "\n@@ -{},{} +{},{} @@\n",
        from(old_count),
        old_count,
        from(new_count),
        new_count
    ));
    for (sign, text) in [('-', old_pretty), ('+', new_pretty)] {
        if let Some(text) = text {
            for line in text.lines() {
                out.push(sign);
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    Some(out)
}

/// Дифф старого и нового фрагмента без готового патча. Общие строки в начале
/// и конце показываются контекстом, между ними — удалённое и добавленное.
pub fn edit_diff(path: &str, old: &str, new: &str) -> String {
    let old = lines(old);
    let new = lines(new);
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len().saturating_sub(prefix)
        && suffix < new.len().saturating_sub(prefix)
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let path = slash_path(path);
    let mut out = format!(
        "--- a/{path}\n+++ b/{path}\n@@ -1,{} +1,{} @@\n",
        old.len(),
        new.len()
    );
    for line in &old[..prefix] {
        push_line(&mut out, ' ', line);
    }
    for line in &old[prefix..old.len() - suffix] {
        push_line(&mut out, '-', line);
    }
    for line in &new[prefix..new.len() - suffix] {
        push_line(&mut out, '+', line);
    }
    for line in &old[old.len() - suffix..] {
        push_line(&mut out, ' ', line);
    }
    out
}

/// Дифф нового файла: все строки добавленные.
pub fn create_diff(path: &str, content: &str) -> String {
    let lines = lines(content);
    let mut out = format!(
        "--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{} @@\n",
        slash_path(path),
        lines.len()
    );
    for line in &lines {
        push_line(&mut out, '+', line);
    }
    out
}

fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

fn slash_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn push_line(out: &mut String, sign: char, line: &str) {
    out.push(sign);
    out.push_str(line);
    out.push('\n');
}

/// `2026-11-05T10:06:22.084Z` -> миллисекунды с эпохи Unix. 0 при ошибке разбора.
#[allow(
    clippy::many_single_char_names,
    reason = "имена из алгоритма days_from_civil"
)]
pub fn parse_iso_ms(s: &str) -> i64 {
    let b = s.as_bytes();
    if b.len() < 19 {
        return 0;
    }
    let num = |from: usize, to: usize| s.get(from..to).and_then(|p| p.parse::<i64>().ok());
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(sec)) = (
        num(0, 4),
        num(5, 7),
        num(8, 10),
        num(11, 13),
        num(14, 16),
        num(17, 19),
    ) else {
        return 0;
    };
    let ms = if b.get(19) == Some(&b'.') {
        num(20, 23).unwrap_or(0)
    } else {
        0
    };
    // Алгоритм days_from_civil (Howard Hinnant).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    ((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + ms
}

/// Остаток окна лимита: API отдаёт процент использования, панель показывает
/// противоположное — сколько ещё доступно. `resets_at` — ISO-время сброса (UTC).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "процент обрезан до 0..=100 и округлён"
)]
pub fn meter(label: &str, used: f64, resets_at: Option<&str>) -> aipanel_proto::Meter {
    aipanel_proto::Meter {
        label: label.to_owned(),
        left: (100.0 - used).clamp(0.0, 100.0).round() as u8,
        resets_at: resets_at.map_or(0, parse_iso_ms),
    }
}

/// Разбирает текст, который начинается с команды `/имя`: возвращает имя без
/// слэша и остаток строки как аргументы. `None`, если команда не в начале или
/// вместо имени путь (`/home/user/…`): такой текст — обычное сообщение.
pub fn slash_command(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim_start().strip_prefix('/')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return None;
    }
    Some((name, rest[end..].trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00.000Z"), 0);
        assert_eq!(parse_iso_ms("2026-11-05T10:06:22.084Z"), 1_793_873_182_084);
        assert_eq!(parse_iso_ms("garbage"), 0);
    }

    #[test]
    fn iso_output() {
        assert_eq!(iso_utc(0), "1970-01-01 00:00:00Z");
        assert_eq!(iso_utc(1_793_873_182_084), "2026-11-05 10:06:22Z");
        assert_eq!(
            iso_utc(parse_iso_ms("2024-02-29T23:59:59.000Z")),
            "2024-02-29 23:59:59Z"
        );
    }

    #[test]
    fn names() {
        assert_eq!(basename("D:\\Projects\\demo"), "demo");
        assert_eq!(basename("/home/u/proj/"), "proj");
        assert_eq!(
            truncate("привет", 3).chars().take(3).collect::<String>(),
            "при"
        );
        assert_eq!(truncate("abc", 3), "abc");
    }

    #[test]
    fn session_dirs() {
        let base = std::env::temp_dir().join(format!("aipanel-util-{}", now_ms()));
        let dir = base.join("нет-ещё");
        let path = dir.to_string_lossy().to_string();
        assert!(session_dir(&path).unwrap_err().starts_with(DIR_MISSING));
        assert!(!dir.exists());
        // Без разрешения каталог не создаётся, с разрешением — создаётся.
        assert!(session_dir_with(&path, false).is_err());
        assert!(!dir.exists());
        assert!(session_dir_with(&path, true).is_ok());
        assert!(dir.is_dir());
        assert!(session_dir(&path).is_ok());
        let rel = session_dir_with("относительный/путь", true).unwrap_err();
        assert!(rel.contains("абсолютный"), "{rel}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn one_line_json_is_expanded() {
        // Длинная однострочная запись разворачивается — её читают построчно.
        let line =
            r#"{"name":"aipanel","visibility":"PUBLIC","topics":["panel","agent","sessions"],"count":42}"#;
        let out = pretty_json(line);
        assert!(out.starts_with("{\n  \"count\": 42,"), "{out}");
        assert!(out.contains("\n  \"topics\": [\n"), "{out}");
        assert!(out.contains("\n    \"sessions\"\n"), "{out}");
        // Уже развёрнутое повторно не трогаем: в коротком вызове — как было.
        assert_eq!(pretty_json(&out), out);
        assert_eq!(pretty_json(r#"{"ok":true}"#), r#"{"ok":true}"#);
        assert_eq!(pretty_json("plain text"), "plain text");
        let multi = "{\"a\": 1,\n \"b\": 2}";
        assert_eq!(pretty_json(multi), multi);
        // Массив скаляров и строка — не повод разворачивать.
        assert_eq!(pretty_json(r#""just a string""#), r#""just a string""#);
    }

    #[test]
    fn one_line_json_patch_is_expanded() {
        let old =
            r#"[{"name":"aipanel","visibility":"PUBLIC","topics":["panel","agent","sessions"],"count":1}]"#;
        let new = old.replace("\"count\":1", "\"count\":2");
        let patch = format!(
            "diff --git a/app.json b/app.json\nindex 1111111..2222222 100644\n--- a/app.json\n+++ b/app.json\n@@ -1 +1 @@\n-{old}\n+{new}\n"
        );
        let out = pretty_json_patch(&patch).expect("патч разворачивается");
        // Заголовки файла остаются, хунк пересчитан по развёрнутым строкам.
        assert!(out.starts_with("diff --git a/app.json b/app.json\n"), "{out}");
        assert!(out.contains("@@ -1,12 +1,12 @@"), "{out}");
        assert!(out.contains("\n-[\n-  {\n"), "{out}");
        assert!(out.contains("\n+[\n+  {\n"), "{out}");
        assert!(out.contains("\n-    \"count\": 1,\n"), "{out}");
        assert!(out.contains("\n+    \"count\": 2,\n"), "{out}");
    }

    #[test]
    fn json_patch_of_new_file_is_expanded() {
        let text =
            r#"[{"name":"aipanel","visibility":"PUBLIC","topics":["panel","agent","sessions"],"count":1}]"#;
        let patch = format!(
            "diff --git a/new.json b/new.json\nnew file mode 100644\n--- /dev/null\n+++ b/new.json\n@@ -0,0 +1 @@\n+{text}\n"
        );
        let out = pretty_json_patch(&patch).expect("патч нового файла разворачивается");
        assert!(out.contains("@@ -0,0 +1,12 @@"), "{out}");
        // Старой стороны нет — только добавленные развёрнутые строки.
        assert!(!out.contains("\n-["), "{out}");
    }

    #[test]
    fn readable_patches_are_left_to_git() {
        // Контекстные строки: файл уже разбит на строки, патч читается как есть.
        let patch = "--- a/p.json\n+++ b/p.json\n@@ -1,3 +1,3 @@\n {\n-  \"a\": 1,\n+  \"a\": 2,\n }\n";
        assert_eq!(pretty_json_patch(patch), None);
        // Одна строка, но не JSON.
        let text = "старая строка, которая длиннее восьмидесяти символов и потому могла бы разворачиваться, но это не JSON";
        let patch = format!("--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-{text}\n+{text}!\n");
        assert_eq!(pretty_json_patch(&patch), None);
        // Короткий JSON в одну строку в развороте не нуждается.
        let patch = "--- a/a.json\n+++ b/a.json\n@@ -1 +1 @@\n-{\"a\":1}\n+{\"a\":2}\n";
        assert_eq!(pretty_json_patch(patch), None);
        // Менялось только форматирование: развёрнутые версии совпали, патч
        // остаётся от git.
        let spaced = r#"[ { "name": "aipanel", "visibility": "PUBLIC", "topics": ["panel","agent","sessions"], "count": 1 } ]"#;
        let compact = r#"[{"name":"aipanel","visibility":"PUBLIC","topics":["panel","agent","sessions"],"count":1}]"#;
        let patch = format!("--- a/a.json\n+++ b/a.json\n@@ -1 +1 @@\n-{spaced}\n+{compact}\n");
        assert_eq!(pretty_json_patch(&patch), None);
    }

    #[test]
    fn diffs() {
        assert_eq!(
            edit_diff("D:\\p\\a.rs", "one\ntwo\nthree", "one\n2\nthree"),
            "--- a/D:/p/a.rs\n+++ b/D:/p/a.rs\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n"
        );
        assert_eq!(
            create_diff("n.txt", "x\ny\n"),
            "--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+x\n+y\n"
        );
        // Вставка и удаление без общих строк.
        assert_eq!(
            edit_diff("a", "", "new"),
            "--- a/a\n+++ b/a\n@@ -1,0 +1,1 @@\n+new\n"
        );
    }

    #[test]
    fn slash_commands() {
        assert_eq!(slash_command("/init"), Some(("init", "")));
        assert_eq!(slash_command("/review main"), Some(("review", "main")));
        assert_eq!(
            slash_command("  /rea:trace_crash файл"),
            Some(("rea:trace_crash", "файл"))
        );
        assert_eq!(slash_command("/init\nчто-то"), Some(("init", "что-то")));
        // Путь или обычный текст командой не считается.
        assert_eq!(slash_command("/home/user/файл"), None);
        assert_eq!(slash_command("/"), None);
        assert_eq!(slash_command("текст"), None);
        assert_eq!(slash_command("смотри /init"), None);
    }

    #[test]
    fn edit_tools() {
        assert!(is_edit_tool("Edit"));
        assert!(is_edit_tool("write"));
        assert!(!is_edit_tool("Read"));
        let input =
            serde_json::json!({"file_path":"D:\\p\\a.rs","old_string":"a","new_string":"b"});
        assert_eq!(tool_text(Some("Edit"), &input), "D:\\p\\a.rs");
        assert_eq!(
            tool_text(
                Some("Read"),
                &serde_json::json!({"file_path":"D:\\p\\a.rs"})
            ),
            "D:\\p\\a.rs"
        );
    }

    #[test]
    fn find_program_checks_explicit_file() {
        let dir = std::env::temp_dir().join(format!("aipanel-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let name = if cfg!(windows) { "tool.exe" } else { "tool" };
        let path = dir.join(name);
        std::fs::write(&path, "").unwrap();
        assert_eq!(find_program(&path.to_string_lossy()), Some(path.clone()));
        let missing = dir.join("missing");
        assert_eq!(find_program(&missing.to_string_lossy()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
