//! Файлы проекта открытой сессии: дерево папок и текст файла для правой панели
//! и её вкладок. Пути приходят от панели относительными — от каталога сессии, —
//! и агент не выпускает их за его пределы: ни через `..`, ни через ссылку.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use aipanel_proto::{FileEntry, FilesSessionWidth, FilesState, MAX_FILE_BYTES};
use serde::{Deserialize, Serialize};

/// Служебные папки, которые в дереве проекта только мешают: в `.git` тысячи
/// объектов, а вложения панели к проекту не относятся. Остальные скрытые
/// папки и файлы (`.env`, `.github`, `.claude`) видны — как в IDEA.
fn skip_dir(name: &str) -> bool {
    matches!(name, ".git" | ".aipanel-uploads")
}

/// Есть ли в папке хоть что-то, что дерево покажет. Читаем до первой видимой
/// записи: целиком папку с тысячами файлов ради одного признака не читаем.
/// Ошибка чтения — не повод прятать треугольник: пусть панель попробует
/// раскрыть и покажет причину.
fn has_entries(dir: &Path) -> bool {
    let Ok(read) = std::fs::read_dir(dir) else { return true };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !skip_dir(&name) {
            return true;
        }
    }
    false
}

/// Содержимое папки `rel` каталога проекта `cwd`. Сортируем весь каталог:
/// ограничение ответа применяется после сортировки при отправке в панель.
pub fn list(cwd: &str, rel: &str) -> Result<Vec<FileEntry>, String> {
    let (_, target) = resolve(cwd, rel)?;
    if !target.is_dir() {
        return Err(format!("это не папка: {}", display(rel)));
    }
    let read = std::fs::read_dir(&target).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("папка не найдена: {}", display(rel)),
        std::io::ErrorKind::PermissionDenied => format!("нет доступа: {}", display(rel)),
        _ => format!("не удалось прочитать папку {}: {e}", display(rel)),
    })?;

    let mut entries = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // metadata идёт по ссылке: ярлык на папку раскрывается как папка, а
        // битая ссылка просто не попадает в дерево.
        let Ok(meta) = entry.metadata() else { continue };
        let dir = meta.is_dir();
        if dir && skip_dir(&name) {
            continue;
        }
        entries.push(FileEntry {
            path: join(rel, &name),
            icon: crate::icons::key(&name, dir),
            empty: dir && !has_entries(&entry.path()),
            name,
            dir,
            size: if dir { 0 } else { meta.len() },
        });
    }
    // Сначала папки, затем файлы, внутри — как в проводнике, с числами по
    // величине. Путь корня для порядка не важен.
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| crate::dirs::natural_cmp(&a.name, &b.name))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

/// Содержимое папки `rel` в ветке `rev`: дерево читается у git, а не с диска,
/// поэтому файлы соответствуют той ветке, а не рабочей копии.
pub fn list_rev(cwd: &str, rev: &str, rel: &str) -> Result<Vec<FileEntry>, String> {
    if !aipanel_proto::valid_rev(rev) {
        return Err("некорректная ветка".into());
    }
    let spec = if rel.is_empty() {
        rev.to_owned()
    } else {
        format!("{rev}:{rel}")
    };
    let out = crate::git::ls_tree(cwd, &spec)?;
    let mut entries = Vec::new();
    for line in out.lines() {
        let Some((meta, name)) = line.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split_whitespace();
        let _mode = parts.next();
        let kind = parts.next().unwrap_or("");
        let _hash = parts.next();
        let size = parts
            .next()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        let name = name.trim_end_matches('\r');
        if name.is_empty() {
            continue;
        }
        // Подмодуль — тоже папка, но внутрь него дерево не раскрывается.
        let dir = kind == "tree" || kind == "commit";
        entries.push(FileEntry {
            path: join(rel, name),
            icon: crate::icons::key(name, dir),
            // В дереве git пустоту папки заранее не узнать без чтения её
            // дерева; панель спрячет треугольник после раскрытия.
            empty: false,
            name: name.to_owned(),
            dir,
            size: if dir { 0 } else { size },
        });
    }
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| crate::dirs::natural_cmp(&a.name, &b.name))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

/// Текст файла `rel` каталога проекта `cwd`.
#[derive(Debug)]
pub struct Content {
    pub text: String,
    /// Размер файла целиком, байт.
    pub size: u64,
    /// Файл длиннее предела показа: `text` — его начало.
    pub truncated: bool,
}

pub fn read(cwd: &str, rel: &str) -> Result<Content, String> {
    let (_root, target) = resolve(cwd, rel)?;
    let meta = std::fs::metadata(&target)
        .map_err(|e| format!("не удалось прочитать {}: {e}", display(rel)))?;
    if meta.is_dir() {
        return Err("это папка".into());
    }
    let size = meta.len();
    let mut bytes = Vec::new();
    std::fs::File::open(&target)
        .and_then(|file| file.take(MAX_FILE_BYTES).read_to_end(&mut bytes))
        .map_err(|e| format!("не удалось прочитать {}: {e}", display(rel)))?;
    let truncated = size > MAX_FILE_BYTES;
    if bytes.contains(&0) {
        return Err("файл двоичный: в нём нет текста".into());
    }
    // Кодировку определяем здесь, на машине файла: в браузер уходит строка,
    // поэтому панель показывает и UTF-8, и windows-1251.
    let text = crate::text::decode(&bytes, truncated);
    Ok(Content {
        text,
        size,
        truncated,
    })
}

/// Путь для показа: пустой — сам каталог проекта.
fn display(rel: &str) -> &str {
    if rel.is_empty() {
        "каталог проекта"
    } else {
        rel
    }
}

/// Путь внутри проекта: `root` — настоящий каталог сессии, `target` — то, что
/// просили. `..`, абсолютные пути и ссылки наружу отклоняются.
pub(crate) fn resolve(cwd: &str, rel: &str) -> Result<(PathBuf, PathBuf), String> {
    let root =
        std::fs::canonicalize(cwd).map_err(|_| format!("каталог проекта не найден: {cwd}"))?;
    let mut target = root.clone();
    for part in Path::new(rel).components() {
        match part {
            Component::Normal(name) => target.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("путь вне проекта: {rel}"));
            }
        }
    }
    let target = std::fs::canonicalize(&target).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("не найдено: {}", display(rel)),
        std::io::ErrorKind::PermissionDenied => format!("нет доступа: {}", display(rel)),
        _ => format!("не удалось открыть {}: {e}", display(rel)),
    })?;
    // Ссылка внутри проекта может вести наружу: сравниваем уже настоящие пути.
    if !target.starts_with(&root) {
        return Err(format!("путь вне проекта: {rel}"));
    }
    Ok((root, target))
}

/// Путь записи от каталога проекта: у дерева разделитель всегда `/`.
fn join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

/// Состояние правой панели файлов. Хранится у агента (`files.json` в общем
/// каталоге памяти панели), а не в браузере, поэтому панель выглядит одинаково
/// во всех браузерах и на всех устройствах и переживает перезапуск.
pub mod state {
    use super::{Deserialize, FilesSessionWidth, FilesState, PathBuf, Serialize};

    pub fn path() -> PathBuf {
        crate::util::state_file("files.json")
    }

    #[derive(Default, Deserialize, Serialize)]
    struct File {
        #[serde(default)]
        open: bool,
        #[serde(default)]
        pinned: bool,
        /// Ширина панели; 0 — по умолчанию. Старые файлы без поля читаются
        /// как 0.
        #[serde(default)]
        width: u32,
        /// Ширина по сессиям: у каждой своя. Старые файлы без списка читаются
        /// с общей шириной из `width`.
        #[serde(default)]
        widths: Vec<FilesSessionWidth>,
    }

    pub struct Store {
        path: PathBuf,
    }

    impl Store {
        /// Читает состояние панели. Битый или отсутствующий файл — закрытая
        /// панель: из-за него агент не должен перестать запускаться.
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

        pub fn state(&self) -> FilesState {
            let file = self.read();
            FilesState {
                open: file.open,
                pinned: file.pinned,
                width: file.width,
                widths: file.widths,
            }
        }

        /// Сохраняет состояние. Неизменённое не пишется: панель шлёт состояние
        /// на каждое нажатие, а диск должен отдыхать.
        pub fn set(&mut self, state: FilesState) -> Result<bool, String> {
            let mut file = self.read();
            let width = state.width.min(aipanel_proto::MAX_FILES_WIDTH);
            // Ширина по сессиям: мусор из чужого браузера не должен раздуть
            // файл состояния, а старые сессии не держатся вечно.
            let mut widths: Vec<FilesSessionWidth> = state
                .widths
                .into_iter()
                .filter(|w| !w.session.is_empty() && w.width > 0)
                .map(|w| FilesSessionWidth {
                    session: w.session,
                    width: w.width.min(aipanel_proto::MAX_FILES_WIDTH),
                })
                .collect();
            if widths.len() > aipanel_proto::MAX_PANEL_SIZES {
                let extra = widths.len() - aipanel_proto::MAX_PANEL_SIZES;
                widths.drain(0..extra);
            }
            if state.open == file.open
                && state.pinned == file.pinned
                && width == file.width
                && widths == file.widths
            {
                return Ok(false);
            }
            file.open = state.open;
            file.pinned = state.pinned;
            file.width = width;
            file.widths = widths;
            self.save(&file)?;
            Ok(true)
        }

        /// Удалённая сессия не должна оставлять в файле свою ширину.
        pub fn remove_session(&mut self, session: &str) -> Result<bool, String> {
            let mut file = self.read();
            if !file.widths.iter().any(|w| w.session == session) {
                return Ok(false);
            }
            file.widths.retain(|w| w.session != session);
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
        let dir =
            std::env::temp_dir().join(format!("aipanel-files-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn list_puts_dirs_first_and_keeps_paths_relative() {
        let base = project("list");
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::create_dir_all(base.join("docs")).unwrap();
        std::fs::write(base.join("docs/a.md"), "x").unwrap();
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::create_dir_all(base.join(".github")).unwrap();
        std::fs::write(base.join("папка10"), "x").unwrap();
        std::fs::write(base.join("папка2"), "abc").unwrap();
        std::fs::write(base.join("README.md"), "привет").unwrap();

        let names: Vec<String> = list(base.to_str().unwrap(), "")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, [".github", "docs", "src", "README.md", "папка2", "папка10"]);

        let entries = list(base.to_str().unwrap(), "").unwrap();
        let readme = entries.iter().find(|e| e.name == "README.md").unwrap();
        assert!(!readme.dir);
        assert_eq!(readme.path, "README.md");
        assert_eq!(readme.size, "привет".len() as u64);
        // Пустота папки известна сразу: панель не покажет ей треугольник.
        let src = entries.iter().find(|e| e.name == "src").unwrap();
        assert!(src.dir && src.empty);
        let docs = entries.iter().find(|e| e.name == "docs").unwrap();
        assert!(docs.dir && !docs.empty);
        // Вложенный путь начинается с папки и не содержит диска.
        let nested = list(base.to_str().unwrap(), "src").unwrap();
        assert!(nested.is_empty());
        let inner = list(base.to_str().unwrap(), "").unwrap();
        assert!(inner
            .iter()
            .filter(|e| e.dir)
            .all(|e| !e.path.contains(':') && !e.path.contains('\\')));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn large_directory_is_sorted_before_the_response_limit() {
        let base = project("large-list");
        for n in (0..=aipanel_proto::MAX_FILE_ENTRIES).rev() {
            std::fs::write(base.join(format!("file{n}.txt")), "").unwrap();
        }
        std::fs::create_dir(base.join("z-folder")).unwrap();
        let entries = list(base.to_str().unwrap(), "").unwrap();
        assert_eq!(entries.len(), aipanel_proto::MAX_FILE_ENTRIES + 2);
        assert_eq!(entries[0].name, "z-folder");
        assert_eq!(entries[1].name, "file0.txt");
        assert_eq!(entries[11].name, "file10.txt");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn read_returns_text_and_rejects_binary() {
        let base = project("read");
        std::fs::write(base.join("a.txt"), "строка\nвторая").unwrap();
        std::fs::write(base.join("bin"), [0u8, 1, 2]).unwrap();
        let text = read(base.to_str().unwrap(), "a.txt").unwrap();
        assert_eq!(text.text, "строка\nвторая");
        assert_eq!(text.size, "строка\nвторая".len() as u64);
        assert!(!text.truncated);
        assert!(read(base.to_str().unwrap(), "bin")
            .unwrap_err()
            .contains("двоичный"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn read_decodes_windows_1251() {
        let base = project("win1251");
        // «Привет» в windows-1251 — не UTF-8, но и не двоичный файл.
        std::fs::write(base.join("a.txt"), [0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]).unwrap();
        let text = read(base.to_str().unwrap(), "a.txt").unwrap();
        assert_eq!(text.text, "Привет");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn read_cuts_long_file_at_the_show_limit() {
        let base = project("long");
        let path = base.join("long.txt");
        let limit = usize::try_from(MAX_FILE_BYTES).unwrap();
        std::fs::write(&path, "я".repeat(limit)).unwrap();
        let text = read(base.to_str().unwrap(), "long.txt").unwrap();
        assert!(text.truncated);
        // «я» — два байта, поэтому файл вдвое длиннее предела показа.
        assert_eq!(text.size, MAX_FILE_BYTES * 2);
        // Предел разрезал символ посередине: текст — целые символы до обрезки.
        assert!(text.text.chars().all(|c| c == 'я'));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_does_not_leave_the_project() {
        let base = project("escape");
        let outside = project("outside");
        std::fs::write(outside.join("secret"), "x").unwrap();
        let cwd = base.to_str().unwrap();
        assert!(list(cwd, "..").unwrap_err().contains("вне проекта"));
        assert!(read(cwd, "../aipanel-files-outside").is_err());
        // Абсолютный путь тоже не считается путём проекта.
        let abs = outside.join("secret");
        assert!(read(cwd, abs.to_str().unwrap()).is_err());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret"), base.join("link")).unwrap();
            assert!(read(cwd, "link").unwrap_err().contains("вне проекта"));
        }
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn list_rev_reads_a_branch_tree() {
        if std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_err()
        {
            return; // без git проверять нечего
        }
        let base = project("rev");
        let cwd = base.to_str().unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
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
        run(&["checkout", "-q", "-b", "feature"]);
        for n in 0..=aipanel_proto::MAX_FILE_ENTRIES {
            std::fs::write(base.join(format!("file{n}.txt")), "x").unwrap();
        }
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("src/only.txt"), "в ветке\n").unwrap();
        run(&["add", "-A"]);
        run(&[
            "-c",
            "user.name=Тест",
            "-c",
            "user.email=t@example.ru",
            "commit",
            "-q",
            "-m",
            "Ветка",
        ]);
        run(&["checkout", "-q", "master"]);

        let feature = list_rev(cwd, "feature", "").unwrap();
        assert!(feature.len() > aipanel_proto::MAX_FILE_ENTRIES);
        assert_eq!(feature[0].name, "src");
        assert_eq!(feature[4].name, "file2.txt");
        let names: Vec<&str> = feature.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"src"), "{names:?}");
        assert!(feature.iter().any(|e| e.dir && e.path == "src"));
        let nested = list_rev(cwd, "feature", "src").unwrap();
        assert_eq!(nested.len(), 1, "{nested:?}");
        assert_eq!(nested[0].name, "only.txt");
        assert!(!nested[0].dir);
        // В рабочей копии ветки этого файла нет.
        let master = list_rev(cwd, "master", "").unwrap();
        assert!(!master.iter().any(|e| e.name == "src"));
        assert!(list_rev(cwd, "..", "").is_err());
        assert!(list_rev(cwd, "feature", "нет-такой").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn state_survives_restart() {
        let path = project("state").join("files.json");
        let mut store = state::Store::at(path.clone());
        assert_eq!(store.state(), FilesState::default());
        let first = FilesState {
            open: true,
            pinned: true,
            width: 360,
            widths: vec![
                FilesSessionWidth {
                    session: "opencode:a".into(),
                    width: 300,
                },
                FilesSessionWidth {
                    session: "opencode:b".into(),
                    width: 420,
                },
            ],
        };
        assert!(store.set(first.clone()).unwrap());
        // Ничего не изменилось — файл повторно не пишется.
        assert!(!store.set(first.clone()).unwrap());
        assert_eq!(state::Store::at(path.clone()).state(), first);
        // Закреп снимается, ширины сессий остаются.
        store
            .set(FilesState {
                open: true,
                pinned: false,
                width: 360,
                widths: first.widths.clone(),
            })
            .unwrap();
        assert_eq!(
            state::Store::at(path.clone()).state(),
            FilesState {
                open: true,
                pinned: false,
                width: 360,
                widths: first.widths.clone(),
            }
        );
        // Мусор из чужого браузера не раздувает файл состояния.
        store
            .set(FilesState {
                open: true,
                pinned: false,
                width: u32::MAX,
                widths: vec![FilesSessionWidth {
                    session: "opencode:a".into(),
                    width: u32::MAX,
                }],
            })
            .unwrap();
        let got = store.state();
        assert_eq!(got.width, aipanel_proto::MAX_FILES_WIDTH);
        assert_eq!(got.widths[0].width, aipanel_proto::MAX_FILES_WIDTH);
        // Удалённая сессия уходит из состояния, соседняя остаётся.
        store.set(first.clone()).unwrap();
        assert!(store.remove_session("opencode:a").unwrap());
        assert_eq!(
            store.state().widths,
            vec![FilesSessionWidth {
                session: "opencode:b".into(),
                width: 420,
            }]
        );
        // Ширина без открытости тоже сохраняется, 0 — снова по умолчанию.
        store.set(FilesState::default()).unwrap();
        assert_eq!(state::Store::at(path.clone()).state(), FilesState::default());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
