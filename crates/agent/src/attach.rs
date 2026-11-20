//! Вложения из панели: файл сохраняется в каталог проекта сессии.
//!
//! Панель присылает имя и содержимое файла, а обратно получает путь — его она
//! вставляет в поле ввода, как будто путь набрали руками. Поэтому файл лежит
//! там, откуда сессия его прочитает: в `.aipanel-uploads` внутри каталога
//! проекта. Каталог скрытый и со своим `.gitignore`: вложения не должны
//! попадать в коммиты и мешать рабочей копии.
//!
//! Имя из браузера — только имя файла: путь строит агент, а всё, что могло бы
//! вывести за пределы каталога вложений (`..`, разделители, управляющие
//! символы), заменяется.

use std::path::{Path, PathBuf};

use aipanel_proto::MAX_ATTACH_BYTES;

/// Каталог вложений внутри проекта сессии. Путь в поле ввода считается от
/// каталога сессии, поэтому он и здесь относительный.
pub const DIR: &str = ".aipanel-uploads";

/// Длиннее имя файла всё равно не нужно, а файловая система может не принять.
const MAX_NAME: usize = 80;
/// Сколько раз пробуем добавить номер к уже занятому имени.
const MAX_TRIES: u32 = 1000;

/// Сохраняет файл `data` с именем `raw_name` в каталог проекта `cwd`.
/// Возвращает путь относительно `cwd` — в том виде, в каком его вставляют в
/// поле ввода: `.aipanel-uploads/имя`.
pub fn save(cwd: Option<&str>, raw_name: &str, data: &[u8]) -> Result<String, String> {
    let cwd = cwd
        .filter(|c| !c.is_empty())
        .ok_or("сессия не найдена: неизвестен её каталог")?;
    if data.len() as u64 > MAX_ATTACH_BYTES {
        return Err(format!("файл больше {} МБ", MAX_ATTACH_BYTES >> 20));
    }
    let root = Path::new(cwd);
    if !root.is_dir() {
        return Err(format!("каталог сессии недоступен: {cwd}"));
    }
    let dir = root.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("не удалось создать {DIR}: {e}"))?;
    // Каталог игнорирует себя сам. Чужой `.gitignore` не трогаем: в нём может
    // быть что-то ещё, а перезапись стёрла бы это.
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "*\n")
            .map_err(|e| format!("не удалось записать {DIR}/.gitignore: {e}"))?;
    }
    let path = unique(&dir, &file_name(raw_name))?;
    std::fs::write(&path, data)
        .map_err(|e| format!("не удалось записать {}: {e}", path.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    // Путь для поля ввода — как в терминале: от каталога сессии, через `/`.
    Ok(format!("{DIR}/{name}"))
}

/// Имя файла без пути и без символов, которые нельзя ждать в имени: буквы и
/// цифры (в том числе нелатинские) остаются, остальное становится дефисом.
fn file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let mut clean = String::with_capacity(base.len());
    let mut dash = false;
    for c in base.chars() {
        if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
            clean.push(c);
            dash = false;
        } else if !dash {
            clean.push('-');
            dash = true;
        }
    }
    let clean = clean.trim_matches(['.', '-', '_']).to_owned();
    let clean = if clean.is_empty() {
        "file".to_owned()
    } else {
        clean
    };
    if clean.chars().count() <= MAX_NAME {
        return clean;
    }
    // Длинное имя подрезаем по основе, оставляя расширение: по нему видно, что
    // за файл и чем его открыть.
    let (stem, ext) = split_name(&clean);
    let keep = MAX_NAME.saturating_sub(ext.chars().count()).max(1);
    let stem: String = stem.chars().take(keep).collect();
    let stem = stem.trim_end_matches(['.', '-', '_']);
    if stem.is_empty() {
        format!("file{ext}")
    } else {
        format!("{stem}{ext}")
    }
}

/// Основная часть и расширение: `план.pdf` → (`план`, `.pdf`). Точка в начале
/// расширением не считается: `.env` остаётся собой.
fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// Свободный путь в каталоге: имя, занятое прошлым вложением, получает номер —
/// `план-2.pdf`. Так второй файл не затирает первый молча.
fn unique(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return Ok(candidate);
    }
    let (stem, ext) = split_name(name);
    for n in 2..=MAX_TRIES {
        let candidate = dir.join(format!("{stem}-{n}{ext}"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err("не удалось подобрать имя файла".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// Пустой каталог проекта для одного теста: свой у каждого прогона.
    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aipanel-attach-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn keeps_names_safe() {
        assert_eq!(file_name("../../etc/passwd"), "passwd");
        assert_eq!(file_name("C:\\Windows\\notepad.exe"), "notepad.exe");
        assert_eq!(file_name("Q3 отчёт.pdf"), "Q3-отчёт.pdf");
        assert_eq!(file_name("   "), "file");
        assert_eq!(file_name(".."), "file");
        assert_eq!(file_name(".env"), "env");
        let long = format!("{}.txt", "я".repeat(200));
        let name = file_name(&long);
        assert!(name.chars().count() <= MAX_NAME, "{name}");
        assert!(name.ends_with(".txt"), "{name}");
    }

    #[test]
    fn saves_inside_project_and_ignores_git() {
        let root = temp();
        let cwd = root.to_str().unwrap();
        let first = save(Some(cwd), "план.txt", b"hello").unwrap();
        assert_eq!(first, ".aipanel-uploads/план.txt");
        assert_eq!(
            std::fs::read(root.join(".aipanel-uploads/план.txt")).unwrap(),
            b"hello"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".aipanel-uploads/.gitignore")).unwrap(),
            "*\n"
        );
        // Второй файл с тем же именем не затирает первый.
        let second = save(Some(cwd), "план.txt", b"two").unwrap();
        assert_eq!(second, ".aipanel-uploads/план-2.txt");
        // Свой `.gitignore` не перезаписывается.
        std::fs::write(root.join(".aipanel-uploads/.gitignore"), "custom\n").unwrap();
        save(Some(cwd), "x.bin", b"x").unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(".aipanel-uploads/.gitignore")).unwrap(),
            "custom\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_bad_input() {
        assert!(save(None, "a.txt", b"a").is_err());
        let root = temp();
        let cwd = root.to_str().unwrap();
        let big = vec![0u8; usize::try_from(MAX_ATTACH_BYTES).unwrap() + 1];
        assert!(save(Some(cwd), "a.txt", &big).is_err());
        let missing = root.join("nope");
        assert!(save(Some(missing.to_str().unwrap()), "a.txt", b"a").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
