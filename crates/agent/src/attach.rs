//! Вложения из панели: файл пишется в каталог проекта сессии по частям.
//!
//! Панель присылает имя и полный размер (`AttachBegin`), потом части
//! (`AttachChunk`), потом `AttachEnd`. Агент дописывает части в файл `.part` и
//! только в конце даёт итоговое имя: недописанный файл не выглядит готовым
//! вложением и не занимает имя, которое панель уже показывает в поле ввода.
//!
//! Части нужны не только ради памяти: пока файл шёл одним сообщением, сервер
//! видел передачу только целиком и держал таймаут молчания большим. Часть —
//! отдельное сообщение, поэтому соединение замечает движение всё время.
//!
//! Имя из браузера — только имя файла: путь строит агент, а всё, что могло бы
//! вывести за пределы каталога вложений (`..`, разделители, управляющие
//! символы), заменяется.

use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use aipanel_proto::{MAX_ATTACH_BYTES, MAX_ATTACH_CHUNK_BYTES};

/// Каталог вложений внутри проекта сессии. Путь в поле ввода считается от
/// каталога сессии, поэтому он и здесь относительный.
pub const DIR: &str = ".aipanel-uploads";

/// Длиннее имя файла всё равно не нужно, а файловая система может не принять.
const MAX_NAME: usize = 80;
/// Сколько раз пробуем добавить номер к уже занятому имени.
const MAX_TRIES: u32 = 1000;
/// Недописанное вложение, которое не трогали сутки, — мусор от упавшего агента
/// или потерянной связи: `AttachEnd` по нему уже не придёт.
const STALE_PART: Duration = Duration::from_secs(24 * 60 * 60);

/// Что агенту делать с уже открытым вложением. Идёт отдельной задаче, поэтому
/// порядок частей сохраняется, а диск не задерживает сообщения сервера.
pub enum Job {
    /// Очередная часть: номер и байты (base64 уже раскодирован).
    Chunk { seq: u64, bytes: Vec<u8> },
    /// Частей больше не будет.
    End,
}

/// Вложение, которое сейчас пишется.
pub struct Upload {
    part: PathBuf,
    fin: PathBuf,
    file: File,
    size: u64,
    got: u64,
}

impl Upload {
    /// Начинает вложение: каталог вложений, свободное имя и файл `.part`.
    pub fn begin(cwd: Option<&str>, raw_name: &str, size: u64) -> Result<Self, String> {
        if size == 0 {
            return Err("пустой файл".into());
        }
        if size > MAX_ATTACH_BYTES {
            return Err(format!("файл больше {} МБ", MAX_ATTACH_BYTES >> 20));
        }
        let cwd = cwd
            .filter(|c| !c.is_empty())
            .ok_or("сессия не найдена: неизвестен её каталог")?;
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
        sweep(&dir);
        let (fin, part) = unique(&dir, &file_name(raw_name))?;
        let file = File::create(&part)
            .map_err(|e| format!("не удалось создать {}: {e}", part.display()))?;
        Ok(Upload {
            part,
            fin,
            file,
            size,
            got: 0,
        })
    }

    /// Дописывает часть и возвращает, сколько байт файла уже на диске.
    pub fn write(&mut self, bytes: &[u8]) -> Result<u64, String> {
        if bytes.is_empty() {
            return Err("пустая часть".into());
        }
        if bytes.len() > MAX_ATTACH_CHUNK_BYTES {
            return Err("часть больше предела".into());
        }
        if self.got + bytes.len() as u64 > self.size {
            return Err(format!(
                "частей пришло больше, чем размер файла ({} байт)",
                self.size
            ));
        }
        self.file
            .write_all(bytes)
            .map_err(|e| format!("не удалось записать {}: {e}", self.part.display()))?;
        self.got += bytes.len() as u64;
        Ok(self.got)
    }

    /// Заканчивает: проверяет, что пришло ровно обещанное, и даёт файлу итоговое
    /// имя. Возвращает путь для поля ввода — относительно каталога сессии.
    pub fn finish(mut self) -> Result<String, String> {
        if self.got != self.size {
            let (got, size) = (self.got, self.size);
            self.abort();
            return Err(format!("пришло {got} из {size} байт"));
        }
        self.file
            .flush()
            .map_err(|e| format!("не удалось дописать {}: {e}", self.part.display()))?;
        // На Windows открытый файл не переименовать: закрываем до этого.
        drop(self.file);
        if let Err(e) = std::fs::rename(&self.part, &self.fin) {
            // Итоговое имя мог занять кто-то другой, пока шла передача: без
            // готового файла `.part` больше не нужен.
            let _ = std::fs::remove_file(&self.part);
            return Err(format!("не удалось переименовать {}: {e}", self.fin.display()));
        }
        let name = self.fin.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        // Путь для поля ввода — как в терминале: от каталога сессии, через `/`.
        Ok(format!("{DIR}/{name}"))
    }

    /// Удаляет недописанный файл: передачу отменили или она сорвалась.
    pub fn abort(self) {
        drop(self.file);
        let _ = std::fs::remove_file(&self.part);
    }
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

/// Свободные имена: файл не занят готовым вложением и не осталось `.part` от
/// такой же попытки — иначе переименование в конце затрёт чужой файл.
fn unique(dir: &Path, name: &str) -> Result<(PathBuf, PathBuf), String> {
    let (stem, ext) = split_name(name);
    for n in 1..=MAX_TRIES {
        let fin = if n == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{stem}-{n}{ext}"))
        };
        let part = part_path(&fin);
        if !fin.exists() && !part.exists() {
            return Ok((fin, part));
        }
    }
    Err("не удалось подобрать имя файла".into())
}

/// `<имя>.part` рядом с итоговым файлом: обе половины попытки лежат в одном
/// компоненте пути, и `unique` считает их одной попыткой.
fn part_path(fin: &Path) -> PathBuf {
    let mut name = fin.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Убирает недописанные файлы, оставшиеся от упавшего агента: иначе `.part`
/// копились бы в каталоге вложений навсегда.
fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("part") {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > STALE_PART);
        if stale {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Убирает недописанные файлы, оставшиеся от упавшего агента: иначе `.part`
/// копились бы в каталоге вложений навсегда.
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
    fn writes_parts_and_renames_at_the_end() {
        let root = temp();
        let cwd = root.to_str().unwrap();
        let mut up = Upload::begin(Some(cwd), "план.txt", 6).unwrap();
        assert_eq!(up.write(b"hel").unwrap(), 3);
        assert_eq!(up.write(b"lo!").unwrap(), 6);
        // Пока файл не закончен, готового имени нет: панели нечего показать.
        assert!(!root.join(".aipanel-uploads/план.txt").exists());
        let path = up.finish().unwrap();
        assert_eq!(path, ".aipanel-uploads/план.txt");
        assert_eq!(
            std::fs::read(root.join(".aipanel-uploads/план.txt")).unwrap(),
            b"hello!"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".aipanel-uploads/.gitignore")).unwrap(),
            "*\n"
        );
        // Второй файл с тем же именем не затирает первый.
        let mut up = Upload::begin(Some(cwd), "план.txt", 3).unwrap();
        up.write(b"two").unwrap();
        assert_eq!(up.finish().unwrap(), ".aipanel-uploads/план-2.txt");
        // Свой `.gitignore` не перезаписывается.
        std::fs::write(root.join(".aipanel-uploads/.gitignore"), "custom\n").unwrap();
        let up = Upload::begin(Some(cwd), "x.bin", 1).unwrap();
        up.abort();
        assert_eq!(
            std::fs::read_to_string(root.join(".aipanel-uploads/.gitignore")).unwrap(),
            "custom\n"
        );
    }

    #[test]
    fn abort_leaves_nothing() {
        let root = temp();
        let mut up = Upload::begin(Some(root.to_str().unwrap()), "a.bin", 4).unwrap();
        up.write(b"ab").unwrap();
        up.abort();
        assert!(!root.join(".aipanel-uploads/a.bin").exists());
        assert!(!root.join(".aipanel-uploads/a.bin.part").exists());
        // Имя освободилось: следующее вложение займёт то же.
        let up = Upload::begin(Some(root.to_str().unwrap()), "a.bin", 4).unwrap();
        up.abort();
    }

    #[test]
    fn refuses_bad_input() {
        assert!(Upload::begin(None, "a.txt", 1).is_err());
        let root = temp();
        let cwd = root.to_str().unwrap();
        assert!(Upload::begin(Some(cwd), "a.txt", 0).is_err(), "пустой файл");
        assert!(
            Upload::begin(Some(cwd), "a.txt", MAX_ATTACH_BYTES + 1).is_err(),
            "больше предела"
        );
        let missing = root.join("nope");
        assert!(Upload::begin(Some(missing.to_str().unwrap()), "a.txt", 1).is_err());
        let mut up = Upload::begin(Some(cwd), "a.txt", 2).unwrap();
        assert!(up.write(&[0u8; 3]).is_err(), "больше заявленного размера");
        let big = vec![0u8; MAX_ATTACH_CHUNK_BYTES + 1];
        assert!(up.write(&big).is_err(), "часть больше предела");
        // Незаконченное вложение убирает за собой сам `finish`.
        assert!(up.finish().is_err());
        assert!(!root.join(".aipanel-uploads/a.txt").exists());
        assert!(!root.join(".aipanel-uploads/a.txt.part").exists());
    }

    #[test]
    fn fresh_part_files_survive_sweep() {
        let root = temp();
        let dir = root.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.bin.part"), b"x").unwrap();
        std::fs::write(dir.join("old.bin"), b"x").unwrap();
        sweep(&dir);
        assert!(dir.join("old.bin.part").exists(), "свежий .part не мусор");
        assert!(dir.join("old.bin").exists());
    }
}
