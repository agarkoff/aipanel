//! Объявления символов в коде: агент разбирает файлы tree-sitter, чтобы панель
//! могла перейти от имени к его определению — в том же файле или в другом.
//!
//! Разбор настоящий (AST), а не поиск по тексту: грамматики языков — готовые
//! крейты tree-sitter (`tree-sitter-rust`, `tree-sitter-kotlin-ng`,
//! `tree-sitter-java`, `tree-sitter-javascript`, `tree-sitter-typescript`,
//! `tree-sitter-go`, `tree-sitter-python`, `tree-sitter-c`, `tree-sitter-cpp`),
//! здесь только таблица «узел → род объявления». Версии грамматик закреплены
//! в `Cargo.lock`: новые конструкции языка, которых грамматика ещё не знает,
//! дают узел ERROR, но остальной файл разбирается, поэтому определения в нём
//! всё равно находятся.
//!
//! Импорты файла собираются вместе с объявлениями: найденное объявление из
//! файла, который этот файл импортирует, стоит выше одноимённого из чужого.
//! Разобранное кэшируется в памяти и в `symbols.json` каталога агента, поэтому
//! перезапуск агента не заставляет разбирать проект заново.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use serde::{Deserialize, Serialize};
use tree_sitter::{Language, Node, Parser};

/// Длиннее этого — уже не идентификатор, а мусор из буфера обмена.
const MAX_NAME: usize = 200;
/// Сколько файлов проекта разбирать за один поиск.
const MAX_FILES: usize = 4000;
/// Файлы больше этого не разбираем: объявления в них искать бессмысленно долго.
const MAX_FILE_BYTES: u64 = 1 << 20;
/// Сколько подходящих объявлений собирать до сортировки и обрезки.
const MAX_HITS: usize = 200;
/// Сколько объявлений отдавать панели.
pub const MAX_DEFINITIONS: usize = 30;
/// Сколько использований отдавать панели.
pub const MAX_USAGES: usize = 500;
/// Сколько использований собирать до сортировки: сортировка должна видеть
/// весь проект, но безграничная выдача по частому имени съела бы память.
const MAX_USAGE_HITS: usize = 2000;
/// Версия файла кэша: при несовпадении старый кэш просто отбрасывается.
const STORE_VERSION: u8 = 6;
/// Больше файлов в кэше не держим.
const STORE_FILES: usize = 20_000;

/// Место клика в файле: строка, столбец (байты UTF-8) и признак «имя после
/// точки» — там переменная с тем же именем не подходит.
#[derive(Clone, Copy)]
pub struct Place {
    pub line: u32,
    pub column: u32,
    pub member: bool,
}

/// Объявление, найденное в коде. Путь относительный, с прямыми слешами.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub name: String,
    pub kind: &'static str,
    /// Файл изменён в этом коммите — при переходе из диффа открывается патчем.
    pub changed: bool,
}

/// Использование символа в коде: путь, место, строка исходника и признак
/// объявления.
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub name: String,
    pub text: String,
    pub definition: bool,
    /// Файл изменён в этом коммите — при переходе из диффа открывается патчем.
    pub changed: bool,
    /// Имя стоит после точки (`obj.name`).
    member: bool,
}

#[derive(Debug)]
struct RawDef {
    line: u32,
    column: u32,
    name: String,
    kind: &'static str,
    /// Область видимости объявления: от неё зависит, какое из одноимённых
    /// объявлений относится к нажатому месту.
    scope_line: u32,
    scope_column: u32,
    scope_end_line: u32,
    scope_end_column: u32,
}

/// Что файл импортирует: имена и пути, к которым они относятся. По этому
/// списку объявления из импортированных файлов идут первыми.
#[derive(Default, Clone, Debug)]
struct Imports {
    files: HashSet<String>,
    names: HashSet<String>,
    /// Каталоги импортированных пакетов (Go, Python): объявление из любого
    /// файла внутри такого каталога — своё.
    dirs: HashSet<String>,
}

#[derive(Default, Debug)]
struct FileData {
    defs: Vec<RawDef>,
    imports: Imports,
}

struct Cached {
    mtime: i64,
    size: u64,
    data: Arc<FileData>,
}

/// Кэш разобранных файлов: повторный клик не разбирает проект заново, а
/// изменившийся файл (другой размер или время) разбирается снова. Если задан
/// `store`, кэш переживает перезапуск агента.
pub struct Index {
    files: Mutex<HashMap<PathBuf, Cached>>,
    /// Разбор файлов из коммитов: ключ (хеш, путь). Коммит неизменен, поэтому
    /// записи не устаревают и проверять время не нужно.
    commits: Mutex<HashMap<(String, String), Arc<FileData>>>,
    /// Изменённые файлы коммита: по ним решается, открывать патч или файл.
    changed: Mutex<HashMap<String, Arc<HashSet<String>>>>,
    store: Option<PathBuf>,
    dirty: AtomicBool,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            files: Mutex::new(HashMap::new()),
            commits: Mutex::new(HashMap::new()),
            changed: Mutex::new(HashMap::new()),
            store: None,
            dirty: AtomicBool::new(false),
        }
    }
}

impl Index {
    /// Кэш с сохранением в файл: при старте читает `symbols.json`, после
    /// разбора дописывает его (`flush`).
    pub fn open(store: &Path) -> Self {
        let index = Self {
            files: Mutex::new(HashMap::new()),
            commits: Mutex::new(HashMap::new()),
            changed: Mutex::new(HashMap::new()),
            store: Some(store.to_path_buf()),
            dirty: AtomicBool::new(false),
        };
        index.load(store);
        index
    }

    fn load(&self, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(store) = serde_json::from_str::<StoreFile>(&text) else {
            return;
        };
        if store.version != STORE_VERSION {
            return;
        }
        let mut files = self.files.lock().unwrap();
        for entry in store.files {
            let data = FileData {
                defs: entry
                    .defs
                    .into_iter()
                    .map(|d| RawDef {
                        line: d.line,
                        column: d.column,
                        name: d.name,
                        kind: kind_static(&d.kind),
                        scope_line: d.scope_line,
                        scope_column: d.scope_column,
                        scope_end_line: d.scope_end_line,
                        scope_end_column: d.scope_end_column,
                    })
                    .collect(),
                imports: Imports {
                    files: entry.imports.files.into_iter().collect(),
                    names: entry.imports.names.into_iter().collect(),
                    dirs: entry.imports.dirs.into_iter().collect(),
                },
            };
            files.insert(
                PathBuf::from(entry.path),
                Cached {
                    mtime: entry.mtime,
                    size: entry.size,
                    data: Arc::new(data),
                },
            );
        }
    }

    /// Записывает кэш, если с прошлой записи что-то разобралось.
    pub fn flush(&self) {
        let Some(path) = &self.store else { return };
        if !self.dirty.swap(false, Ordering::Relaxed) {
            return;
        }
        let files = {
            let cache = self.files.lock().unwrap();
            let mut out = Vec::with_capacity(cache.len().min(STORE_FILES));
            for (file, cached) in cache.iter() {
                if out.len() >= STORE_FILES {
                    break;
                }
                out.push(StoredFile {
                    path: file.to_string_lossy().into_owned(),
                    mtime: cached.mtime,
                    size: cached.size,
                    defs: cached
                        .data
                        .defs
                        .iter()
                        .map(|d| StoredDef {
                            line: d.line,
                            column: d.column,
                            name: d.name.clone(),
                            kind: d.kind.to_owned(),
                            scope_line: d.scope_line,
                            scope_column: d.scope_column,
                            scope_end_line: d.scope_end_line,
                            scope_end_column: d.scope_end_column,
                        })
                        .collect(),
                    imports: StoredImports {
                        files: cached.data.imports.files.iter().cloned().collect(),
                        names: cached.data.imports.names.iter().cloned().collect(),
                        dirs: cached.data.imports.dirs.iter().cloned().collect(),
                    },
                });
            }
            out
        };
        let store = StoreFile {
            version: STORE_VERSION,
            files,
        };
        let Ok(text) = serde_json::to_string(&store) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    fn data_for(&self, file: &Path, rel: &str) -> Arc<FileData> {
        let meta = std::fs::metadata(file).ok();
        let mtime = meta.as_ref().map_or(0, mtime_ms);
        let size = meta.as_ref().map_or(0, std::fs::Metadata::len);
        {
            let files = self.files.lock().unwrap();
            if let Some(cached) = files.get(file) {
                if cached.mtime == mtime && cached.size == size {
                    return Arc::clone(&cached.data);
                }
            }
        }
        let data = Arc::new(parse_file(file, rel));
        let mut files = self.files.lock().unwrap();
        if files.len() > STORE_FILES {
            files.clear();
        }
        files.insert(
            file.to_path_buf(),
            Cached {
                mtime,
                size,
                data: Arc::clone(&data),
            },
        );
        self.dirty.store(true, Ordering::Relaxed);
        data
    }

    /// Определения символа `name`, на который нажали в файле `path` на строке
    /// `line`. Сначала ищем в самом файле: так локальная переменная находится
    /// мгновенно. Если там объявления нет — обходим проект и разбираем
    /// поддерживаемые файлы (кэш не даёт делать это на каждый клик).
    pub fn find(
        &self,
        cwd: &str,
        path: &str,
        name: &str,
        place: Place,
    ) -> Result<Vec<Definition>, String> {
        let line = place.line;
        let column = place.column;
        let member = place.member;
        let name = name.trim();
        if !is_ident(name) {
            return Err("некорректное имя символа".into());
        }
        if cwd.trim().is_empty() {
            return Err("у сессии нет каталога".into());
        }
        let root = Path::new(cwd)
            .canonicalize()
            .map_err(|_| "каталог сессии недоступен".to_string())?;
        let rel = path.trim_start_matches(['/', '\\']);
        let file = root
            .join(rel)
            .canonicalize()
            .map_err(|_| "файл не найден".to_string())?;
        if !file.starts_with(&root) {
            return Err("файл вне проекта".into());
        }
        let Some((_, _)) = lang_of(&file) else {
            return Err("язык файла не поддерживается".into());
        };
        let rel = rel_path(&root, &file);
        let data = self.data_for(&file, &rel);

        // Конкретное место важнее имени: у переменной в этом блоке своё
        // объявление, и показывать одноимённые из других файлов незачем.
        if let Some(def) = best_local(&data, name, line, column, member) {
            return Ok(vec![Definition {
                path: rel.clone(),
                line: def.line,
                column: def.column,
                name: def.name.clone(),
                kind: def.kind,
                changed: false,
            }]);
        }
        // Место не попало в область видимости (например, имя в макросе) —
        // отдаём все объявления этого имени из файла, ближайшее первым.
        let mut local: Vec<Definition> = data
            .defs
            .iter()
            .filter(|d| d.name == name)
            .filter(|d| !member || !matches!(d.kind, "variable" | "parameter"))
            .map(|d| Definition {
                path: rel.clone(),
                line: d.line,
                column: d.column,
                name: d.name.clone(),
                kind: d.kind,
                changed: false,
            })
            .collect();
        if !local.is_empty() {
            local.sort_by_key(|d| (d.line > line && line > 0, d.line.abs_diff(line)));
            local.truncate(MAX_DEFINITIONS);
            return Ok(local);
        }

        let mut hits = Vec::new();
        let mut budget = MAX_FILES;
        self.walk(&root, &root, name, &mut hits, &mut budget);
        // Сначала объявления из импортированных файлов, потом из файлов с
        // именем импортированного класса/модуля, потом остальные.
        let imports = &data.imports;
        hits.sort_by(|a, b| {
            rank(&a.path, imports)
                .cmp(&rank(&b.path, imports))
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
        });
        hits.dedup_by(|a, b| a.path == b.path && a.line == b.line);
        if member {
            // После точки не бывает локальной переменной с таким именем.
            hits.retain(|d| !matches!(d.kind, "variable" | "parameter"));
        }
        prefer_imports(&mut hits, imports);
        hits.truncate(MAX_DEFINITIONS);
        Ok(hits)
    }

    /// Определения символа в файле из коммита `hash` — для клика по строке
    /// диффа: объявление ищется в той версии проекта, а не в рабочей копии.
    pub fn find_at(
        &self,
        cwd: &str,
        hash: &str,
        path: &str,
        name: &str,
        place: Place,
    ) -> Result<Vec<Definition>, String> {
        let line = place.line;
        let column = place.column;
        let member = place.member;
        let name = name.trim();
        if !is_ident(name) {
            return Err("некорректное имя символа".into());
        }
        if !aipanel_proto::valid_commit_hash(hash) {
            return Err("некорректный хеш коммита".into());
        }
        let path = path.trim_start_matches('/');
        if !safe_rel_path(path) {
            return Err("некорректный путь файла".into());
        }
        let data = self.blob(cwd, hash, path)?;
        let changed = self.changed_in_commit(cwd, hash);
        if let Some(def) = best_local(&data, name, line, column, member) {
            return Ok(vec![Definition {
                path: path.to_owned(),
                line: def.line,
                column: def.column,
                name: def.name.clone(),
                kind: def.kind,
                changed: changed.contains(path),
            }]);
        }
        let mut local: Vec<Definition> = data
            .defs
            .iter()
            .filter(|d| d.name == name)
            .filter(|d| !member || !matches!(d.kind, "variable" | "parameter"))
            .map(|d| Definition {
                path: path.to_owned(),
                line: d.line,
                column: d.column,
                name: d.name.clone(),
                kind: d.kind,
                changed: changed.contains(path),
            })
            .collect();
        if !local.is_empty() {
            local.sort_by_key(|d| (d.line > line && line > 0, d.line.abs_diff(line)));
            local.truncate(MAX_DEFINITIONS);
            return Ok(local);
        }

        let mut hits = Vec::new();
        for candidate in crate::git::grep_name(cwd, hash, name) {
            if hits.len() >= MAX_HITS {
                break;
            }
            if !safe_rel_path(&candidate) {
                continue;
            }
            let Ok(file) = self.blob(cwd, hash, &candidate) else {
                continue;
            };
            for def in file.defs.iter().filter(|d| d.name == name) {
                hits.push(Definition {
                    path: candidate.clone(),
                    line: def.line,
                    column: def.column,
                    name: def.name.clone(),
                    kind: def.kind,
                    changed: changed.contains(&candidate),
                });
            }
        }
        let imports = &data.imports;
        hits.sort_by(|a, b| {
            rank(&a.path, imports)
                .cmp(&rank(&b.path, imports))
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
        });
        hits.dedup_by(|a, b| a.path == b.path && a.line == b.line);
        if member {
            // После точки не бывает локальной переменной с таким именем.
            hits.retain(|d| !matches!(d.kind, "variable" | "parameter"));
        }
        prefer_imports(&mut hits, imports);
        hits.truncate(MAX_DEFINITIONS);
        Ok(hits)
    }

    /// Все использования символа `name` из файла `path` в рабочей копии: имя
    /// ищется в разобранных файлах проекта. У локальной переменной или параметра
    /// выдача ограничена его областью видимости в том же файле.
    pub fn find_usages(
        &self,
        cwd: &str,
        path: &str,
        name: &str,
        place: Place,
    ) -> Result<Vec<Usage>, String> {
        let name = name.trim();
        if !is_ident(name) {
            return Err("некорректное имя символа".into());
        }
        if cwd.trim().is_empty() {
            return Err("у сессии нет каталога".into());
        }
        let root = Path::new(cwd)
            .canonicalize()
            .map_err(|_| "каталог сессии недоступен".to_string())?;
        let rel = path.trim_start_matches(['/', '\\']);
        let file = root
            .join(rel)
            .canonicalize()
            .map_err(|_| "файл не найден".to_string())?;
        if !file.starts_with(&root) {
            return Err("файл вне проекта".into());
        }
        let Some((_, _)) = lang_of(&file) else {
            return Err("язык файла не поддерживается".into());
        };
        let rel = rel_path(&root, &file);
        let data = self.data_for(&file, &rel);

        if let Some(def) = best_local(&data, name, place.line, place.column, place.member) {
            if matches!(def.kind, "variable" | "parameter") {
                let Ok(src) = std::fs::read_to_string(&file) else {
                    return Ok(Vec::new());
                };
                let mut local: Vec<Usage> = usages_from_source(&src, &file, &rel, name, &data, false)
                    .into_iter()
                    .filter(|u| in_def_scope(u, def))
                    .collect();
                local.sort_by_key(|u| (u.line, u.column));
                local.truncate(MAX_USAGES);
                return Ok(local);
            }
        }

        let mut hits = Vec::new();
        let mut budget = MAX_FILES;
        self.walk_usages(&root, &root, name, &mut hits, &mut budget);
        sort_usages(&mut hits, &rel);
        Ok(hits)
    }

    /// Использования символа в файле из коммита `hash` — для запроса из диффа:
    /// проект читается в той версии, а не в рабочей копии.
    pub fn find_usages_at(
        &self,
        cwd: &str,
        hash: &str,
        path: &str,
        name: &str,
        place: Place,
    ) -> Result<Vec<Usage>, String> {
        let name = name.trim();
        if !is_ident(name) {
            return Err("некорректное имя символа".into());
        }
        if !aipanel_proto::valid_commit_hash(hash) {
            return Err("некорректный хеш коммита".into());
        }
        let path = path.trim_start_matches('/');
        if !safe_rel_path(path) {
            return Err("некорректный путь файла".into());
        }
        let data = self.blob(cwd, hash, path)?;
        let changed = self.changed_in_commit(cwd, hash);
        let clicked_changed = changed.contains(path);
        let clicked = crate::git::file_at(cwd, hash, path)?;
        if let Some(def) = best_local(&data, name, place.line, place.column, place.member) {
            if matches!(def.kind, "variable" | "parameter") {
                let mut local: Vec<Usage> =
                    usages_from_source(&clicked.text, Path::new(path), path, name, &data, clicked_changed)
                        .into_iter()
                        .filter(|u| in_def_scope(u, def))
                        .collect();
                local.sort_by_key(|u| (u.line, u.column));
                local.truncate(MAX_USAGES);
                return Ok(local);
            }
        }

        let mut hits = Vec::new();
        for candidate in crate::git::grep_name(cwd, hash, name) {
            if hits.len() >= MAX_USAGE_HITS {
                break;
            }
            if !safe_rel_path(&candidate) {
                continue;
            }
            let Ok(file) = crate::git::file_at(cwd, hash, &candidate) else {
                continue;
            };
            if file.text.chars().count() > usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX) {
                continue;
            }
            if !file.text.contains(name) {
                continue;
            }
            let Some((lang, language)) = lang_of(Path::new(&candidate)) else {
                continue;
            };
            let candidate_data = parse_source(&file.text, lang, &language, &candidate);
            hits.extend(usages_from_source(
                &file.text,
                Path::new(&candidate),
                &candidate,
                name,
                &candidate_data,
                changed.contains(&candidate),
            ));
            if hits.len() > MAX_USAGE_HITS {
                hits.truncate(MAX_USAGE_HITS);
                break;
            }
        }
        sort_usages(&mut hits, path);
        Ok(hits)
    }

    fn walk_usages(
        &self,
        root: &Path,
        dir: &Path,
        name: &str,
        out: &mut Vec<Usage>,
        budget: &mut usize,
    ) {
        if *budget == 0 || out.len() >= MAX_USAGE_HITS {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if *budget == 0 || out.len() >= MAX_USAGE_HITS {
                return;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let dir_name = entry.file_name().to_string_lossy().into_owned();
                if !skipped_dir(&dir_name) {
                    self.walk_usages(root, &path, name, out, budget);
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let Some((_, _)) = lang_of(&path) else {
                continue;
            };
            let size = entry.metadata().map_or(0, |m| m.len());
            if size == 0 || size > MAX_FILE_BYTES {
                continue;
            }
            *budget = budget.saturating_sub(1);
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            if !text.contains(name) {
                continue;
            }
            let rel = rel_path(root, &path);
            let data = self.data_for(&path, &rel);
            out.extend(usages_from_source(&text, &path, &rel, name, &data, false));
        }
    }

    /// Разобранный файл из коммита: содержимое берётся у git, разбор кэшируется
    /// по (хеш, путь) — коммит не меняется.
    fn blob(&self, cwd: &str, hash: &str, path: &str) -> Result<Arc<FileData>, String> {
        let key = (hash.to_ascii_lowercase(), path.to_owned());
        {
            let commits = self.commits.lock().unwrap();
            if let Some(data) = commits.get(&key) {
                return Ok(Arc::clone(data));
            }
        }
        let file = crate::git::file_at(cwd, hash, path)?;
        if file.text.chars().count() > usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX) {
            return Err("файл слишком большой".into());
        }
        let Some((lang, language)) = lang_of(Path::new(path)) else {
            return Err("язык файла не поддерживается".into());
        };
        let data = Arc::new(parse_source(&file.text, lang, &language, path));
        let mut commits = self.commits.lock().unwrap();
        if commits.len() > 2000 {
            commits.clear();
        }
        commits.insert(key, Arc::clone(&data));
        Ok(data)
    }

    /// Файлы, изменённые коммитом: какие цели открывать патчем, а какие файлом.
    fn changed_in_commit(&self, cwd: &str, hash: &str) -> Arc<HashSet<String>> {
        let key = hash.to_ascii_lowercase();
        {
            let cache = self.changed.lock().unwrap();
            if let Some(paths) = cache.get(&key) {
                return Arc::clone(paths);
            }
        }
        let paths: HashSet<String> = crate::git::changed_files(cwd, &key)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let paths = Arc::new(paths);
        let mut cache = self.changed.lock().unwrap();
        if cache.len() > 500 {
            cache.clear();
        }
        cache.insert(key, Arc::clone(&paths));
        paths
    }

    fn walk(
        &self,
        root: &Path,
        dir: &Path,
        name: &str,
        out: &mut Vec<Definition>,
        budget: &mut usize,
    ) {
        if *budget == 0 || out.len() >= MAX_HITS {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            if *budget == 0 || out.len() >= MAX_HITS {
                return;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                let dir_name = entry.file_name().to_string_lossy().into_owned();
                if !skipped_dir(&dir_name) {
                    self.walk(root, &path, name, out, budget);
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let Some((_, _)) = lang_of(&path) else { continue };
            let size = entry.metadata().map_or(0, |m| m.len());
            if size == 0 || size > MAX_FILE_BYTES {
                continue;
            }
            *budget = budget.saturating_sub(1);
            let rel = rel_path(root, &path);
            let data = self.data_for(&path, &rel);
            for def in data.defs.iter().filter(|d| d.name == name) {
                out.push(Definition {
                    path: rel.clone(),
                    line: def.line,
                    column: def.column,
                    name: def.name.clone(),
                    kind: def.kind,
                    changed: false,
                });
                if out.len() >= MAX_HITS {
                    return;
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lang {
    Rust,
    Kotlin,
    Java,
    Js,
    Ts,
    Tsx,
    Go,
    Python,
    C,
    Cpp,
}

fn lang_of(path: &Path) -> Option<(Lang, Language)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let pair = match ext.as_str() {
        "rs" => (Lang::Rust, tree_sitter_rust::LANGUAGE.into()),
        "kt" | "kts" => (Lang::Kotlin, tree_sitter_kotlin_ng::LANGUAGE.into()),
        "java" => (Lang::Java, tree_sitter_java::LANGUAGE.into()),
        "js" | "mjs" | "cjs" | "jsx" => (Lang::Js, tree_sitter_javascript::LANGUAGE.into()),
        "ts" | "mts" | "cts" => (Lang::Ts, tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "tsx" => (Lang::Tsx, tree_sitter_typescript::LANGUAGE_TSX.into()),
        "go" => (Lang::Go, tree_sitter_go::LANGUAGE.into()),
        "py" | "pyi" => (Lang::Python, tree_sitter_python::LANGUAGE.into()),
        "c" => (Lang::C, tree_sitter_c::LANGUAGE.into()),
        // Заголовок `.h` бывает и у C, и у C++: грамматика C++ понимает
        // объявления C, поэтому общий заголовок разбирается ею.
        "h" | "cpp" | "cc" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "h++" | "ipp" | "tpp"
        | "inl" | "ixx" | "cppm" => (Lang::Cpp, tree_sitter_cpp::LANGUAGE.into()),
        _ => return None,
    };
    Some(pair)
}

/// Идентификатор: буква (в том числе кириллица), `_` или `$`, дальше цифры.
fn is_ident(text: &str) -> bool {
    if text.is_empty() || text.chars().count() > MAX_NAME {
        return false;
    }
    let mut chars = text.chars();
    let first = chars.next().unwrap_or(' ');
    if !(first.is_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

fn is_ident_node(node: Node) -> bool {
    matches!(
        node.kind(),
        "identifier"
            | "type_identifier"
            | "field_identifier"
            | "property_identifier"
            | "simple_identifier"
            | "constant"
    )
}

/// Узлы-имена, которые считаются использованием при поиске ссылок. Шире, чем
/// объявления: сюда попадают сокращённые свойства JS и имена пакетов Go.
fn is_use_node(node: Node) -> bool {
    is_ident_node(node)
        || matches!(
            node.kind(),
            "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
                | "private_property_identifier"
                | "package_identifier"
                | "namespace_identifier"
        )
}

#[derive(Debug)]
struct RawUse {
    line: u32,
    column: u32,
    member: bool,
    text: String,
}

/// Все вхождения имени `name` в разобранном исходнике. Строки и комментарии не
/// разбираются: нужны только узлы-имена AST, поэтому одноимённое слово в
/// комментарии использованием не считается.
fn raw_usages(src: &str, language: &Language, name: &str) -> Vec<RawUse> {
    let mut parser = Parser::new();
    if parser.set_language(language).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(src, None) else {
        return Vec::new();
    };
    let bytes = src.as_bytes();
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if is_use_node(node) {
            if let Ok(text) = node.utf8_text(bytes) {
                if text == name {
                    let start = node.start_position();
                    let line = u32::try_from(start.row)
                        .unwrap_or(u32::MAX)
                        .saturating_add(1);
                    let column = u32::try_from(start.column)
                        .unwrap_or(u32::MAX)
                        .saturating_add(1);
                    let mut before = node.start_byte();
                    while before > 0 && bytes[before - 1].is_ascii_whitespace() {
                        before -= 1;
                    }
                    let member = before > 0 && bytes[before - 1] == b'.';
                    let text_line = lines
                        .get(start.row)
                        .copied()
                        .unwrap_or("")
                        .trim()
                        .chars()
                        .take(400)
                        .collect();
                    out.push(RawUse {
                        line,
                        column,
                        member,
                        text: text_line,
                    });
                }
            }
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    out
}

/// Использования имени в файле с отметкой, где из них объявление.
fn usages_from_source(
    src: &str,
    file: &Path,
    rel: &str,
    name: &str,
    data: &FileData,
    changed: bool,
) -> Vec<Usage> {
    let Some((_, language)) = lang_of(file) else {
        return Vec::new();
    };
    raw_usages(src, &language, name)
        .into_iter()
        .map(|u| Usage {
            path: rel.to_owned(),
            line: u.line,
            column: u.column,
            name: name.to_owned(),
            text: u.text,
            definition: data
                .defs
                .iter()
                .any(|d| d.name == name && d.line == u.line && d.column == u.column),
            changed,
            member: u.member,
        })
        .collect()
}

/// Использование попадает в область видимости локального объявления. После
/// точки имя относится к полю или методу, а не к локальной переменной.
fn in_def_scope(usage: &Usage, def: &RawDef) -> bool {
    if usage.member && !usage.definition {
        return false;
    }
    (usage.line, usage.column) >= (def.scope_line, def.scope_column)
        && (usage.line, usage.column) < (def.scope_end_line, def.scope_end_column)
}

/// Порядок выдачи: файл, из которого спросили, первым, затем по пути, строке и
/// столбцу; повторы отсекаются, лишнее обрезается.
fn sort_usages(hits: &mut Vec<Usage>, clicked: &str) {
    hits.sort_by(|a, b| {
        (a.path != clicked)
            .cmp(&(b.path != clicked))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.column.cmp(&b.column))
    });
    hits.dedup_by(|a, b| a.path == b.path && a.line == b.line && a.column == b.column);
    hits.truncate(MAX_USAGES);
}

fn name_node(node: Node) -> Option<Node> {
    node.child_by_field_name("name")
}

fn first_ident(node: Node) -> Option<Node> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|child| is_ident_node(*child));
    found
}

/// Объявление одного имени в узле, если узел — объявление.
fn definition_of(node: Node, lang: Lang) -> Option<(Node, &'static str)> {
    let kind = node.kind();
    match lang {
        Lang::Rust => match kind {
            "function_item" | "function_signature_item" => name_node(node).map(|n| (n, "function")),
            "struct_item" => name_node(node).map(|n| (n, "struct")),
            "union_item" => name_node(node).map(|n| (n, "union")),
            "enum_item" => name_node(node).map(|n| (n, "enum")),
            "trait_item" => name_node(node).map(|n| (n, "trait")),
            "type_item" => name_node(node).map(|n| (n, "type")),
            "const_item" | "static_item" => name_node(node).map(|n| (n, "constant")),
            "mod_item" => name_node(node).map(|n| (n, "module")),
            "macro_definition" => name_node(node).map(|n| (n, "macro")),
            "enum_variant" => name_node(node).map(|n| (n, "variant")),
            "field_declaration" => name_node(node).map(|n| (n, "field")),
            "parameter" => node
                .child_by_field_name("pattern")
                .filter(|n| is_ident_node(*n))
                .map(|n| (n, "parameter")),
            "let_declaration" => node
                .child_by_field_name("pattern")
                .filter(|n| is_ident_node(*n))
                .map(|n| (n, "variable")),
            _ => None,
        },
        Lang::Kotlin => match kind {
            "function_declaration" => name_node(node).map(|n| (n, "function")),
            "class_declaration" => name_node(node).map(|n| (n, "class")),
            "object_declaration" => name_node(node).map(|n| (n, "object")),
            "type_alias" => node.child_by_field_name("type").map(|n| (n, "type")),
            "enum_entry" => first_ident(node).map(|n| (n, "variant")),
            "parameter" => first_ident(node).map(|n| (n, "parameter")),
            // `val name: String` в конструкторе — свойство класса, а не параметр.
            "class_parameter" => {
                let mut cursor = node.walk();
                let property = node
                    .children(&mut cursor)
                    .any(|child| matches!(child.kind(), "val" | "var"));
                first_ident(node).map(|n| (n, if property { "property" } else { "parameter" }))
            }
            // `val x = …` и `var x = …`: имя лежит во вложенном variable_declaration.
            // В теле класса это свойство (поле), в функции — локальная переменная.
            "property_declaration" => {
                let in_class = node
                    .parent()
                    .is_some_and(|parent| matches!(parent.kind(), "class_body" | "enum_class_body"));
                let mut cursor = node.walk();
                let declaration = node
                    .named_children(&mut cursor)
                    .find(|child| child.kind() == "variable_declaration");
                declaration
                    .and_then(first_ident)
                    .map(|n| (n, if in_class { "property" } else { "variable" }))
            }
            _ => None,
        },
        Lang::Java => match kind {
            "class_declaration" => name_node(node).map(|n| (n, "class")),
            "interface_declaration" | "annotation_type_declaration" => {
                name_node(node).map(|n| (n, "interface"))
            }
            "enum_declaration" => name_node(node).map(|n| (n, "enum")),
            "record_declaration" => name_node(node).map(|n| (n, "record")),
            "method_declaration" | "constructor_declaration" => {
                name_node(node).map(|n| (n, "method"))
            }
            "variable_declarator" => {
                let field = node
                    .parent()
                    .is_some_and(|p| p.kind() == "field_declaration");
                name_node(node).map(|n| (n, if field { "field" } else { "variable" }))
            }
            "formal_parameter" => name_node(node).map(|n| (n, "parameter")),
            "enum_constant" => name_node(node).map(|n| (n, "variant")),
            _ => None,
        },
        Lang::Js | Lang::Ts | Lang::Tsx => match kind {
            "function_declaration" | "generator_function_declaration" => {
                name_node(node).map(|n| (n, "function"))
            }
            "class_declaration" => name_node(node).map(|n| (n, "class")),
            "method_definition" => name_node(node).map(|n| (n, "method")),
            "method_signature" => name_node(node).map(|n| (n, "method")),
            "variable_declarator" => {
                let function = node.child_by_field_name("value").is_some_and(|value| {
                    matches!(
                        value.kind(),
                        "arrow_function" | "function_expression" | "function"
                    )
                });
                name_node(node).map(|n| (n, if function { "function" } else { "variable" }))
            }
            "interface_declaration" => name_node(node).map(|n| (n, "interface")),
            "type_alias_declaration" => name_node(node).map(|n| (n, "type")),
            "enum_declaration" => name_node(node).map(|n| (n, "enum")),
            "public_field_definition" | "field_definition" | "property_signature" => node
                .child_by_field_name("name")
                .or_else(|| node.child_by_field_name("property"))
                .map(|n| (n, "field")),
            "required_parameter" | "optional_parameter" => node
                .child_by_field_name("pattern")
                .filter(|n| is_ident_node(*n))
                .map(|n| (n, "parameter")),
            _ => None,
        },
        Lang::Go => match kind {
            "function_declaration" => name_node(node).map(|n| (n, "function")),
            "method_declaration" => name_node(node).map(|n| (n, "method")),
            "type_spec" => {
                let is_struct = node
                    .child_by_field_name("type")
                    .is_some_and(|t| t.kind() == "struct_type");
                name_node(node).map(|n| (n, if is_struct { "struct" } else { "type" }))
            }
            "type_alias" => name_node(node).map(|n| (n, "type")),
            "const_spec" => name_node(node).map(|n| (n, "constant")),
            "var_spec" => name_node(node).map(|n| (n, "variable")),
            "parameter_declaration" => name_node(node).map(|n| (n, "parameter")),
            "field_declaration" => name_node(node).map(|n| (n, "field")),
            _ => None,
        },
        Lang::Python => match kind {
            "function_definition" => name_node(node).map(|n| (n, "function")),
            "class_definition" => name_node(node).map(|n| (n, "class")),
            _ => None,
        },
        Lang::C | Lang::Cpp => match kind {
            "function_definition" => node
                .child_by_field_name("declarator")
                .and_then(declarator_name)
                .map(|n| (n, c_callable_kind(n))),
            // `struct Foo;` без тела — упоминание типа, а не его объявление.
            "struct_specifier" => c_type_definition(node, "struct"),
            "union_specifier" => c_type_definition(node, "union"),
            "enum_specifier" => c_type_definition(node, "enum"),
            "class_specifier" => c_type_definition(node, "class"),
            "enumerator" => name_node(node).map(|n| (n, "variant")),
            "preproc_def" | "preproc_function_def" => name_node(node).map(|n| (n, "macro")),
            "namespace_definition" => name_node(node).map(|n| (n, "module")),
            "alias_declaration" => name_node(node).map(|n| (n, "type")),
            "type_parameter_declaration" => first_ident(node).map(|n| (n, "type")),
            _ => None,
        },
    }
}

/// Имя типа C/C++ только у объявления с телом: `struct Point { … }` да,
/// `struct Point *p` — нет.
fn c_type_definition<'a>(node: Node<'a>, kind: &'static str) -> Option<(Node<'a>, &'static str)> {
    node.child_by_field_name("body")?;
    name_node(node).map(|n| (n, kind))
}

/// Имя внутри декларатора C/C++: `*p`, `(*cb)(int)`, `Foo::run`, `~Foo`.
fn declarator_name(node: Node) -> Option<Node> {
    match node.kind() {
        "identifier" | "type_identifier" | "field_identifier" => Some(node),
        "qualified_identifier" => node.child_by_field_name("name").and_then(declarator_name),
        "template_function" => node.child_by_field_name("name"),
        "destructor_name" => node.named_child(0),
        "parenthesized_declarator" => node.named_child(0).and_then(declarator_name),
        _ => node.child_by_field_name("declarator").and_then(declarator_name),
    }
}

/// Декларатор описывает функцию, а не переменную. `int (*cb)(int)` — указатель
/// на функцию (скобки вокруг указателя), `int *foo(int)` — функция.
fn declarator_is_function(node: Node) -> bool {
    match node.kind() {
        "function_declarator" => node
            .child_by_field_name("declarator")
            .is_some_and(|inner| !declarator_is_pointer_wrapped(inner)),
        "init_declarator" | "pointer_declarator" | "reference_declarator" | "array_declarator" => {
            node.child_by_field_name("declarator")
                .is_some_and(declarator_is_function)
        }
        _ => false,
    }
}

fn declarator_is_pointer_wrapped(node: Node) -> bool {
    matches!(node.kind(), "parenthesized_declarator" | "pointer_declarator")
}

/// Функция в теле класса или структуры, а также `Foo::bar` — метод.
fn c_callable_kind(name: Node) -> &'static str {
    let mut cur = name.parent();
    while let Some(parent) = cur {
        match parent.kind() {
            "qualified_identifier"
            | "class_specifier"
            | "struct_specifier"
            | "union_specifier" => return "method",
            "translation_unit"
            | "namespace_definition"
            | "declaration_list"
            | "linkage_specification" => return "function",
            _ => {}
        }
        cur = parent.parent();
    }
    "function"
}

fn push_def(out: &mut Vec<RawDef>, node: Node, decl: Node, src: &[u8], kind: &'static str) {
    let Ok(text) = node.utf8_text(src) else {
        return;
    };
    let text = text.trim();
    if !is_ident(text) {
        return;
    }
    let pos = node.start_position();
    let scope = scope_of(decl);
    let start = scope.start_position();
    let end = scope.end_position();
    out.push(RawDef {
        line: u32::try_from(pos.row).unwrap_or(u32::MAX).saturating_add(1),
        column: u32::try_from(pos.column).unwrap_or(u32::MAX).saturating_add(1),
        name: text.to_owned(),
        kind,
        scope_line: u32::try_from(start.row).unwrap_or(u32::MAX).saturating_add(1),
        scope_column: u32::try_from(start.column).unwrap_or(u32::MAX).saturating_add(1),
        scope_end_line: u32::try_from(end.row).unwrap_or(u32::MAX).saturating_add(1),
        scope_end_column: u32::try_from(end.column).unwrap_or(u32::MAX).saturating_add(1),
    });
}

/// Область, в которой объявление видно: ближайший блок, тело функции или класса.
fn scope_of(node: Node) -> Node {
    let mut cur = node.parent();
    while let Some(parent) = cur {
        if is_scope(parent.kind()) {
            return parent;
        }
        cur = parent.parent();
    }
    node
}

fn is_scope(kind: &str) -> bool {
    matches!(
        kind,
        "source_file"
            | "program"
            | "block"
            | "statement_block"
            | "function_body"
            | "class_body"
            | "interface_body"
            | "enum_body"
            | "enum_class_body"
            | "declaration_list"
            | "field_declaration_list"
            | "enum_variant_list"
            | "function_item"
            | "function_declaration"
            | "method_declaration"
            | "constructor_declaration"
            | "arrow_function"
            | "closure_expression"
            | "lambda_expression"
            // C/C++
            | "translation_unit"
            | "compound_statement"
            | "function_definition"
            | "class_specifier"
            | "struct_specifier"
            | "union_specifier"
            | "enum_specifier"
            | "namespace_definition"
            | "linkage_specification"
            | "for_statement"
            | "for_range_loop"
    )
}

fn collect(node: Node, lang: Lang, src: &[u8], rel: &str, out: &mut FileData) {
    if let Some((name, kind)) = definition_of(node, lang) {
        push_def(&mut out.defs, name, node, src, kind);
    }
    // Параметры и деструктуризация JS/TS: у них нет отдельного узла-объявления,
    // имена лежат в шаблоне, поэтому разбираем их здесь.
    if matches!(lang, Lang::Js | Lang::Ts | Lang::Tsx) {
        match node.kind() {
            "formal_parameters" => {                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    match child.kind() {
                        "identifier" => push_def(&mut out.defs, child, node, src, "parameter"),
                        "assignment_pattern" => {
                            if let Some(left) = child
                                .child_by_field_name("left")
                                .filter(|n| n.kind() == "identifier")
                            {
                                push_def(&mut out.defs, left, node, src, "parameter");
                            }
                        }
                        "object_pattern" | "array_pattern" => {
                            js_bindings(child, node, src, "parameter", &mut out.defs);
                        }
                        _ => {}
                    }
                }
            }
            "variable_declarator" => {
                if let Some(pattern) = node.child_by_field_name("name") {
                    if !is_ident_node(pattern) {
                        js_bindings(pattern, node, src, "variable", &mut out.defs);
                    }
                }
            }
            "required_parameter" | "optional_parameter" => {
                if let Some(pattern) = node.child_by_field_name("pattern") {
                    if !is_ident_node(pattern) {
                        js_bindings(pattern, node, src, "parameter", &mut out.defs);
                    }
                }
            }
            // `this.name = …` в конструкторе — поле класса, а не переменная.
            "assignment_expression" => {
                if let Some(left) = node.child_by_field_name("left") {
                    if left.kind() == "member_expression"
                        && left
                            .child_by_field_name("object")
                            .is_some_and(|object| matches!(object.kind(), "this" | "super"))
                    {
                        if let Some(prop) = left.child_by_field_name("property") {
                            push_def(&mut out.defs, prop, node, src, "field");
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if lang == Lang::Java {
        match node.kind() {
            // `for (String s : list)` и `catch (Exception e)`.
            "enhanced_for_statement" => {
                if let Some(name) = name_node(node) {
                    push_def(&mut out.defs, name, node, src, "variable");
                }
            }
            "catch_formal_parameter" => {
                if let Some(name) = name_node(node) {
                    push_def(&mut out.defs, name, node, src, "parameter");
                }
            }
            // Лямбда без типов: `(a, b) -> …`.
            "inferred_parameters" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    if child.kind() == "identifier" {
                        push_def(&mut out.defs, child, node, src, "parameter");
                    }
                }
            }
            _ => {}
        }
    }
    // Kotlin: `for (item in list)` и параметры лямбды — variable_declaration
    // вне объявления свойства.
    if lang == Lang::Kotlin
        && node.kind() == "variable_declaration"
        && node
            .parent()
            .is_none_or(|parent| parent.kind() != "property_declaration")
    {
        if let Some(name) = first_ident(node) {
            push_def(&mut out.defs, name, node, src, "variable");
        }
    }
    if lang == Lang::Go {
        match node.kind() {
            // `total := a + 1` и `for i, v := range items`.
            "short_var_declaration" | "range_clause" => {
                if let Some(left) = node.child_by_field_name("left") {
                    go_bindings(left, node, src, &mut out.defs);
                }
            }
            _ => {}
        }
    }
    if lang == Lang::Python {
        match node.kind() {
            "assignment" | "for_statement" => {
                if let Some(left) = node.child_by_field_name("left") {
                    if node.kind() == "assignment" && left.kind() == "attribute" {
                        // `self.x = …` — поле класса.
                        if let Some(prop) = left.child_by_field_name("attribute") {
                            let class_item = python_class_kind(node, src);
                            if class_item != "variable" {
                                push_def(&mut out.defs, prop, node, src, class_item);
                            }
                        }
                    } else {
                        let kind = if node.kind() == "assignment" {
                            python_scope_kind(node, src)
                        } else {
                            "variable"
                        };
                        python_bindings(left, node, src, &mut out.defs, kind);
                    }
                }
            }
            // `with open(...) as fh`.
            "as_pattern" => {
                if let Some(alias) = node.child_by_field_name("alias") {
                    python_bindings(alias, node, src, &mut out.defs, "variable");
                }
            }
            "parameters" | "lambda_parameters" => {
                python_parameters(node, src, &mut out.defs);
            }
            _ => {}
        }
    }
    if matches!(lang, Lang::C | Lang::Cpp) {
        match node.kind() {
            // `int x, *y;` — деклараторов в объявлении бывает несколько, а имя
            // спрятано в указателях, массивах и скобках.
            "declaration" | "field_declaration" => {
                let field = node.kind() == "field_declaration";
                let mut cursor = node.walk();
                for declarator in node.children_by_field_name("declarator", &mut cursor) {
                    c_bindings(declarator, node, src, field, &mut out.defs);
                }
            }
            "parameter_declaration"
            | "optional_parameter_declaration"
            | "variadic_parameter_declaration" => {
                if let Some(name) = node
                    .child_by_field_name("declarator")
                    .and_then(declarator_name)
                {
                    push_def(&mut out.defs, name, node, src, "parameter");
                }
            }
            // `typedef int A, *B;`
            "type_definition" => {
                let mut cursor = node.walk();
                for declarator in node.children_by_field_name("declarator", &mut cursor) {
                    if let Some(name) = declarator_name(declarator) {
                        push_def(&mut out.defs, name, node, src, "type");
                    }
                }
            }
            // `for (int x : items)`.
            "for_range_loop" => {
                if let Some(name) = node.child_by_field_name("declarator").and_then(declarator_name)
                {
                    push_def(&mut out.defs, name, node, src, "variable");
                }
            }
            _ => {}
        }
    }
    collect_imports(node, lang, src, rel, &mut out.imports);
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect(child, lang, src, rel, out);
    }
}

/// Имена, которые вводятся деструктуризацией: `const { name, age: years } = …`.
fn js_bindings(node: Node, decl: Node, src: &[u8], kind: &'static str, out: &mut Vec<RawDef>) {
    match node.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            push_def(out, node, decl, src, kind);
        }
        "pair" => {
            if let Some(value) = node.child_by_field_name("value") {
                js_bindings(value, decl, src, kind, out);
            }
        }
        "assignment_pattern" | "object_assignment_pattern" => {
            let left = node
                .child_by_field_name("left")
                .or_else(|| node.named_child(0));
            if let Some(left) = left {
                js_bindings(left, decl, src, kind, out);
            }
        }
        "rest_pattern" | "array_pattern" | "object_pattern" | "parenthesized_pattern" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                js_bindings(child, decl, src, kind, out);
            }
        }
        _ => {}
    }
}

/// Имена из `:=` и `for … := range`: список слева — либо identifier, либо
/// expression_list/blank_identifier.
fn go_bindings(node: Node, decl: Node, src: &[u8], out: &mut Vec<RawDef>) {
    match node.kind() {
        "identifier" => push_def(out, node, decl, src, "variable"),
        "expression_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                go_bindings(child, decl, src, out);
            }
        }
        _ => {}
    }
}

/// Объявление C/C++: поле структуры или класса, переменная, прототип функции.
/// Указатель на функцию остаётся переменной, функция в классе — методом.
fn c_bindings(declarator: Node, decl: Node, src: &[u8], field: bool, out: &mut Vec<RawDef>) {
    // `auto [id, name] = row;`
    if declarator.kind() == "structured_binding_declarator" {
        let mut cursor = declarator.walk();
        for child in declarator.named_children(&mut cursor) {
            if child.kind() == "identifier" {
                push_def(out, child, decl, src, "variable");
            }
        }
        return;
    }
    let Some(name) = declarator_name(declarator) else {
        return;
    };
    let kind = if declarator_is_function(declarator) {
        c_callable_kind(name)
    } else if field {
        "field"
    } else {
        "variable"
    };
    push_def(out, name, decl, src, kind);
}

/// Привязки Python: `x = …`, `a, b = …`, `with … as f`, `for x in …`.
fn python_bindings(
    node: Node,
    decl: Node,
    src: &[u8],
    out: &mut Vec<RawDef>,
    kind: &'static str,
) {
    match node.kind() {
        "identifier" => push_def(out, node, decl, src, kind),
        "pattern_list"
        | "tuple_pattern"
        | "list_pattern"
        | "list_splat_pattern"
        | "dictionary_splat_pattern"
        | "as_pattern_target"
        | "parenthesized_expression" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                python_bindings(child, decl, src, out, kind);
            }
        }
        _ => {}
    }
}

/// Параметры Python: `a`, `b=1`, `c: int`, `*args`, `**kwargs`.
fn python_parameters(node: Node, src: &[u8], out: &mut Vec<RawDef>) {    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let name = match child.kind() {
            "identifier" => Some(child),
            "default_parameter" | "typed_default_parameter" => child.child_by_field_name("name"),
            "typed_parameter" | "list_splat_pattern" | "dictionary_splat_pattern" => {
                first_ident(child)
            }
            _ => None,
        };
        if let Some(name) = name {
            push_def(out, name, node, src, "parameter");
        }
    }
}

/// Род привязки Python по месту: в теле класса — поле (или вариант enum),
/// внутри функции — переменная.
fn python_scope_kind(node: Node, src: &[u8]) -> &'static str {
    let mut cur = node.parent();
    while let Some(parent) = cur {
        match parent.kind() {
            "class_definition" => return python_class_item(parent, src),
            "function_definition" | "lambda" => return "variable",
            _ => {}
        }
        cur = parent.parent();
    }
    "variable"
}

/// Ближайший класс, даже через функцию: для `self.x = …`.
fn python_class_kind(node: Node, src: &[u8]) -> &'static str {
    let mut cur = node.parent();
    while let Some(parent) = cur {
        if parent.kind() == "class_definition" {
            return python_class_item(parent, src);
        }
        cur = parent.parent();
    }
    "variable"
}

/// Класс с `Enum`/`Flag` в предках даёт варианты, остальные — поля.
fn python_class_item(class: Node, src: &[u8]) -> &'static str {
    let enumish = class
        .child_by_field_name("superclasses")
        .and_then(|args| args.utf8_text(src).ok())
        .is_some_and(|text| text.contains("Enum") || text.contains("Flag"));
    if enumish {
        "variant"
    } else {
        "field"
    }
}

// ------------------------------------------------------------ импорты

fn collect_imports(node: Node, lang: Lang, src: &[u8], rel: &str, out: &mut Imports) {
    let kind = node.kind();
    let is_import = match lang {
        Lang::Rust => kind == "use_declaration",
        Lang::Kotlin => kind == "import_header",
        Lang::Java => kind == "import_declaration",
        Lang::Js | Lang::Ts | Lang::Tsx => kind == "import_statement",
        Lang::Go => kind == "import_spec",
        Lang::Python => matches!(kind, "import_statement" | "import_from_statement"),
        Lang::C | Lang::Cpp => kind == "preproc_include",
    };
    if !is_import {
        return;
    }
    match lang {
        Lang::Go => {
            go_import(node, src, out);
            return;
        }
        Lang::Python => {
            python_import(node, src, rel, out);
            return;
        }
        Lang::C | Lang::Cpp => {
            c_include(node, src, rel, out);
            return;
        }
        _ => {}
    }
    let Ok(text) = node.utf8_text(src) else {
        return;
    };
    match lang {
        Lang::Rust => rust_use(text, rel, out),
        Lang::Kotlin | Lang::Java => dotted_import(text, out),
        Lang::Js | Lang::Ts | Lang::Tsx => js_import(node, src, rel, out),
        Lang::Go | Lang::Python | Lang::C | Lang::Cpp => {}
    }
}

/// `import ("fmt"; util "example.com/x/util")`: имена пакетов и каталоги.
fn go_import(node: Node, src: &[u8], out: &mut Imports) {
    if let Some(name) = node.child_by_field_name("name") {
        if let Ok(text) = name.utf8_text(src) {
            let text = text.trim();
            if is_ident(text) {
                out.names.insert(text.to_owned());
            }
        }
    }
    let Some(path) = node.child_by_field_name("path") else {
        return;
    };
    let Ok(text) = path.utf8_text(src) else {
        return;
    };
    let path = text.trim_matches(|c| c == '"' || c == '`');
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if let Some(last) = segments.last() {
        if is_ident(last) {
            out.names.insert((*last).to_owned());
        }
    }
    // Модуль может называться как угодно: добавляем все хвосты пути, чтобы
    // каталог `pkg/util` нашёлся и при импорте `example.com/x/pkg/util`.
    for i in 0..segments.len() {
        let dir = segments[i..].join("/");
        if !dir.is_empty() {
            out.dirs.insert(dir);
        }
    }
}

/// `import os`, `from .utils import compute`, `from pkg.mod import thing`.
fn python_import(node: Node, src: &[u8], rel: &str, out: &mut Imports) {
    let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
    if node.kind() == "import_from_statement" {
        if let Some(module) = node.child_by_field_name("module_name") {
            if let Ok(text) = module.utf8_text(src) {
                let base = python_base_dir(dir, text.trim());
                if !base.is_empty() {
                    out.files.insert(format!("{base}.py"));
                    out.files.insert(format!("{base}/__init__.py"));
                    out.dirs.insert(base);
                }
            }
        }
        let mut cursor = node.walk();
        for child in node.children_by_field_name("name", &mut cursor) {
            python_import_name(child, src, out);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        python_import_name(child, src, out);
    }
}

fn python_import_name(node: Node, src: &[u8], out: &mut Imports) {
    let (name, alias) = if node.kind() == "aliased_import" {
        (
            node.child_by_field_name("name"),
            node.child_by_field_name("alias"),
        )
    } else {
        (Some(node), None)
    };
    if let Some(alias) = alias.and_then(|a| a.utf8_text(src).ok()) {
        let alias = alias.trim();
        if is_ident(alias) {
            out.names.insert(alias.to_owned());
        }
    }
    if let Some(name) = name.and_then(|n| n.utf8_text(src).ok()) {
        let first = name.trim().split('.').next().unwrap_or("");
        if is_ident(first) {
            out.names.insert(first.to_owned());
        }
    }
}

/// Каталог модуля Python: `.utils` — рядом с файлом, `..pkg` — на уровень выше,
/// `pkg.mod` — от корня проекта.
fn python_base_dir(dir: &str, module: &str) -> String {
    let mut rest = module;
    let mut dots = 0;
    while let Some(stripped) = rest.strip_prefix('.') {
        dots += 1;
        rest = stripped;
    }
    let mut parts: Vec<String> = Vec::new();
    if dots > 0 {
        parts = dir
            .split('/')
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect();
        for _ in 1..dots {
            parts.pop();
        }
    }
    for segment in rest.split('.') {
        if !segment.is_empty() {
            parts.push(segment.to_owned());
        }
    }
    parts.join("/")
}

/// `use crate::git::{self, diff as d};` → имена `git`, `diff`, `d` и файл
/// `src/git.rs` (или `src/git/mod.rs`).
fn rust_use(text: &str, rel: &str, out: &mut Imports) {
    let text = text
        .trim()
        .trim_end_matches(';')
        .strip_prefix("use ")
        .unwrap_or(text)
        .trim();
    if text.is_empty() {
        return;
    }
    let dir = rel.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut segments = Vec::new();
    for part in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
        if part.is_empty() || part == "use" || part == "as" || part == "pub" {
            continue;
        }
        segments.push(part.to_owned());
    }
    for segment in &segments {
        if segment != "crate" && segment != "super" && segment != "self" {
            out.names.insert(segment.clone());
        }
    }
    if segments.len() >= 2 {
        for candidate in module_candidates(dir, &segments) {
            out.files.insert(candidate);
        }
    }
}

/// `import com.demo.Foo` / `import com.demo.Foo as Bar`: имя класса или псевдоним.
fn dotted_import(text: &str, out: &mut Imports) {
    let cleaned = text
        .trim()
        .trim_end_matches(';')
        .strip_prefix("import ")
        .unwrap_or(text)
        .trim()
        .strip_prefix("static ")
        .unwrap_or(text)
        .trim();
    let mut parts = cleaned.split(" as ");
    let path = parts.next().unwrap_or("").trim();
    for segment in path.split('.') {
        let segment = segment.trim();
        if !segment.is_empty() && segment != "static" {
            // В имена идут все сегменты: так находятся и класс `Foo`, и
            // функция `compute` из `import static com.x.Util.compute`.
            out.names.insert(segment.to_owned());
        }
    }
    if let Some(alias) = parts.next() {
        let alias = alias.trim();
        if is_ident(alias) {
            out.names.insert(alias.to_owned());
        }
    }
}

/// `import { compute } from './lib'`: имена и путь модуля относительно файла.
fn js_import(node: Node, src: &[u8], rel: &str, out: &mut Imports) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "import_clause" => collect_js_names(child, src, out),
            "string" => {
                let Ok(text) = child.utf8_text(src) else {
                    continue;
                };
                let spec = text.trim_matches(|c| c == '\'' || c == '"');
                for candidate in js_candidates(rel, spec) {
                    out.files.insert(candidate);
                }
            }
            _ => {}
        }
    }
}

fn collect_js_names(node: Node, src: &[u8], out: &mut Imports) {
    if node.kind() == "identifier" {
        if let Ok(text) = node.utf8_text(src) {
            let text = text.trim();
            if is_ident(text) {
                out.names.insert(text.to_owned());
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_js_names(child, src, out);
    }
}

/// Кандидаты файла модуля из пути `use`: `crate::a::b` → `src/a/b.rs`,
/// `src/a/b/mod.rs`; `self::x` и `super::x` считаются от каталога файла.
fn module_candidates(dir: &str, segments: &[String]) -> Vec<String> {
    let mut base = String::new();
    let mut start = 0;
    while start < segments.len() {
        match segments[start].as_str() {
            "crate" => {
                base.clear();
                base.push_str("src");
                start += 1;
            }
            "self" => {
                base.clear();
                base.push_str(dir);
                start += 1;
            }
            "super" => {
                if base.is_empty() {
                    base.clear();
                    base.push_str(dir);
                }
                base = base
                    .rsplit_once('/')
                    .map_or(String::new(), |(parent, _)| parent.to_owned());
                start += 1;
            }
            _ => break,
        }
    }
    let rest = &segments[start..];
    let mut out = Vec::new();
    for cut in [rest.len(), rest.len().saturating_sub(1)] {
        let tail = rest[..cut].join("/");
        let path = match (base.is_empty(), tail.is_empty()) {
            (true, true) => continue,
            (true, false) => tail,
            (false, true) => base.clone(),
            (false, false) => format!("{base}/{tail}"),
        };
        out.push(format!("{path}.rs"));
        out.push(format!("{path}/mod.rs"));
    }
    out
}

/// `#include "util.h"`: заголовок рядом с файлом и от корня проекта.
/// Угловые скобки — системный заголовок, в проекте его не ищем.
fn c_include(node: Node, src: &[u8], rel: &str, out: &mut Imports) {
    let Some(path) = node.child_by_field_name("path") else {
        return;
    };
    if path.kind() != "string_literal" {
        return;
    }
    let Ok(raw) = path.utf8_text(src) else {
        return;
    };
    let spec = raw.trim().trim_matches('"').replace('\\', "/");
    if spec.is_empty() {
        return;
    }
    for candidate in include_candidates(rel, &spec) {
        out.files.insert(candidate);
    }
    // `util.h` → `util`: так одноимённые `util.c` и `util.h` идут первыми.
    let file = spec.rsplit('/').next().unwrap_or(&spec);
    let stem = file.split('.').next().unwrap_or("");
    if is_ident(stem) {
        out.names.insert(stem.to_owned());
    }
}

/// Пути заголовка: рядом с файлом (`src/util.h`) и от корня проекта
/// (`#include "src/util.h"`).
fn include_candidates(rel: &str, spec: &str) -> Vec<String> {
    let dir = rel.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut out = Vec::new();
    if let Some(joined) = join_relative(dir, spec) {
        out.push(joined);
    }
    // `../include/util.h` от корня не считается: он ведёт за пределы проекта.
    if !spec.split('/').any(|part| part == "..") {
        let root = spec.strip_prefix("./").unwrap_or(spec);
        if !root.is_empty() {
            out.push(root.to_owned());
        }
    }
    out.sort();
    out.dedup();
    out
}

fn join_relative(dir: &str, spec: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    for segment in spec.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// `'./lib'` рядом с файлом → `src/lib.ts`, `src/lib.tsx`, …, `src/lib/index.ts`.
fn js_candidates(rel: &str, spec: &str) -> Vec<String> {
    if !spec.starts_with('.') {
        return Vec::new();
    }
    let dir = rel.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for segment in spec.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let base = parts.join("/");
    if base.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for ext in ["ts", "tsx", "js", "jsx", "mjs", "cjs"] {
        out.push(format!("{base}.{ext}"));
        out.push(format!("{base}/index.{ext}"));
    }
    out
}

// ------------------------------------------------------------ проект

fn parse_source(src: &str, lang: Lang, language: &Language, rel: &str) -> FileData {
    let mut parser = Parser::new();
    if parser.set_language(language).is_err() {
        return FileData::default();
    }
    let Some(tree) = parser.parse(src, None) else {
        return FileData::default();
    };
    let mut out = FileData::default();
    collect(tree.root_node(), lang, src.as_bytes(), rel, &mut out);
    out
}

fn parse_file(file: &Path, rel: &str) -> FileData {
    let Some((lang, language)) = lang_of(file) else {
        return FileData::default();
    };
    let Ok(meta) = std::fs::metadata(file) else {
        return FileData::default();
    };
    if meta.len() == 0 || meta.len() > MAX_FILE_BYTES {
        return FileData::default();
    }
    let Ok(bytes) = std::fs::read(file) else {
        return FileData::default();
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return FileData::default();
    };
    parse_source(&text, lang, &language, rel)
}

/// Каталоги, где объявлений пользовательского кода не бывает.
fn skipped_dir(name: &str) -> bool {
    matches!(
        name,
        "node_modules"
            | "target"
            | "build"
            | "dist"
            | "out"
            | "bin"
            | "obj"
            | "vendor"
            | "coverage"
            | "venv"
            | "__pycache__"
            | ".next"
    ) || name.starts_with('.')
}

fn rel_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Путь из git grep: относительный, без выхода из репозитория.
fn safe_rel_path(path: &str) -> bool {
    !path.is_empty()
        && path.chars().count() <= 4096
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.split('/').any(|part| part.is_empty() || part == "..")
}

/// Имя файла без каталога и расширения: `src/Foo.java` → `Foo`.
fn stem(path: &str) -> &str {
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .split('.')
        .next()
        .unwrap_or("")
}

/// Самое точное объявление имени для точки (строка, столбец): среди
/// объявлений, в чью область видимости попадает точка, берём самую узкую,
/// при равенстве — ближайшее сверху. Столбец 0 — только по строке.
fn best_local<'a>(
    data: &'a FileData,
    name: &str,
    line: u32,
    column: u32,
    member: bool,
) -> Option<&'a RawDef> {
    let mut best: Option<(&RawDef, (u32, u32))> = None;
    for def in data.defs.iter().filter(|d| d.name == name) {
        // После точки имя — поле или метод: параметр с таким же именем не он.
        if member && matches!(def.kind, "variable" | "parameter") {
            continue;
        }
        let inside = if column > 0 {
            (line, column) >= (def.scope_line, def.scope_column)
                && (line, column) < (def.scope_end_line, def.scope_end_column)
        } else {
            line >= def.scope_line && line <= def.scope_end_line
        };
        if !inside {
            continue;
        }
        let size = (
            def.scope_end_line.saturating_sub(def.scope_line),
            def.scope_end_column.saturating_sub(def.scope_column),
        );
        let better = match best {
            None => true,
            Some((cur, cur_size)) => size < cur_size || (size == cur_size && def.line > cur.line),
        };
        if better {
            best = Some((def, size));
        }
    }
    best.map(|(def, _)| def)
}

/// Если имя пришло из импортированного файла, одноимённые из чужих файлов не
/// показываем: у переменной и класса из импорта адрес один.
fn prefer_imports(hits: &mut Vec<Definition>, imports: &Imports) {
    if hits.iter().any(|d| rank(&d.path, imports) <= 1) {
        hits.retain(|d| rank(&d.path, imports) <= 1);
    }
}

/// Чем раньше — тем более вероятное объявление: 0 — импортированный файл,
/// 1 — файл с именем импортированного класса/модуля, 2 — остальные.
fn rank(path: &str, imports: &Imports) -> u8 {
    let in_dir = imports
        .dirs
        .iter()
        .any(|dir| path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/')));
    if imports.files.contains(path) || in_dir {
        0
    } else if imports.names.contains(stem(path)) {
        1
    } else {
        2
    }
}

fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Род объявления из файла кэша: набор строк фиксирован.
fn kind_static(kind: &str) -> &'static str {
    match kind {
        "function" => "function",
        "method" => "method",
        "class" => "class",
        "interface" => "interface",
        "enum" => "enum",
        "record" => "record",
        "struct" => "struct",
        "trait" => "trait",
        "union" => "union",
        "type" => "type",
        "constant" => "constant",
        "field" => "field",
        "parameter" => "parameter",
        "module" => "module",
        "macro" => "macro",
        "variant" => "variant",
        "object" => "object",
        "property" => "property",
        _ => "variable",
    }
}

// ------------------------------------------------------------ файл кэша

#[derive(Serialize, Deserialize)]
struct StoreFile {
    version: u8,
    files: Vec<StoredFile>,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    path: String,
    mtime: i64,
    size: u64,
    #[serde(default)]
    defs: Vec<StoredDef>,
    #[serde(default)]
    imports: StoredImports,
}

#[derive(Serialize, Deserialize)]
struct StoredDef {
    line: u32,
    column: u32,
    name: String,
    kind: String,
    scope_line: u32,
    scope_column: u32,
    scope_end_line: u32,
    scope_end_column: u32,
}

#[derive(Default, Serialize, Deserialize)]
struct StoredImports {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    dirs: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aipanel-sym-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(defs: &[RawDef]) -> Vec<(String, &'static str, u32)> {
        defs.iter()
            .map(|d| (d.name.clone(), d.kind, d.line))
            .collect()
    }

    fn parse(lang: Lang, code: &str) -> Vec<RawDef> {
        let language = match lang {
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
            Lang::Kotlin => tree_sitter_kotlin_ng::LANGUAGE.into(),
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
            Lang::Js => tree_sitter_javascript::LANGUAGE.into(),
            Lang::Ts => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::C => tree_sitter_c::LANGUAGE.into(),
            Lang::Cpp => tree_sitter_cpp::LANGUAGE.into(),
        };
        let data = parse_source(code, lang, &language, "src/main.rs");
        data.defs
    }

    fn assert_clean(lang: Lang, code: &str) {
        let language = match lang {
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
            Lang::Kotlin => tree_sitter_kotlin_ng::LANGUAGE.into(),
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
            Lang::Js => tree_sitter_javascript::LANGUAGE.into(),
            Lang::Ts => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::C => tree_sitter_c::LANGUAGE.into(),
            Lang::Cpp => tree_sitter_cpp::LANGUAGE.into(),
        };
        let mut parser = Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(code, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "грамматика не разобрала образец: {}",
            tree.root_node().to_sexp()
        );
        let data = parse_source(code, lang, &language, "src/main.rs");
        assert!(!data.defs.is_empty(), "объявлений не нашлось");
    }

    #[test]
    fn rust_definitions_are_found() {
        let got = parse(
            Lang::Rust,
            "struct Point { x: i32 }\nimpl Point { fn len(&self, extra: i32) { let total = extra; } }\nconst MAX: i32 = 3;\nenum Color { Red }\ntrait Shape { fn area(&self); }\ntype Alias = i32;\n",
        );
        let names = names(&got);
        assert!(names.contains(&("Point".into(), "struct", 1)), "{names:?}");
        assert!(names.contains(&("len".into(), "function", 2)), "{names:?}");
        assert!(names.contains(&("extra".into(), "parameter", 2)), "{names:?}");
        assert!(names.contains(&("total".into(), "variable", 2)), "{names:?}");
        assert!(names.contains(&("MAX".into(), "constant", 3)), "{names:?}");
        assert!(names.contains(&("Color".into(), "enum", 4)), "{names:?}");
        assert!(names.contains(&("Shape".into(), "trait", 5)), "{names:?}");
        assert!(names.contains(&("area".into(), "function", 5)), "{names:?}");
        assert!(names.contains(&("Alias".into(), "type", 6)), "{names:?}");
    }

    #[test]
    fn kotlin_definitions_are_found() {
        let got = parse(
            Lang::Kotlin,
            "class Foo(val x: Int) {\n  val y = 1\n  fun bar(arg: Int) { val total = arg }\n}\nobject Single\nfun top(a: Int) = a\nval global = 1\ntypealias Alias = Int\nenum class Color { RED }\n",
        );
        let names = names(&got);
        assert!(names.contains(&("Foo".into(), "class", 1)), "{names:?}");
        assert!(names.contains(&("x".into(), "property", 1)), "{names:?}");
        assert!(names.contains(&("y".into(), "property", 2)), "{names:?}");
        assert!(names.contains(&("bar".into(), "function", 3)), "{names:?}");
        assert!(names.contains(&("arg".into(), "parameter", 3)), "{names:?}");
        assert!(names.contains(&("total".into(), "variable", 3)), "{names:?}");
        assert!(names.contains(&("Single".into(), "object", 5)), "{names:?}");
        assert!(names.contains(&("top".into(), "function", 6)), "{names:?}");
        assert!(names.contains(&("global".into(), "variable", 7)), "{names:?}");
        assert!(names.contains(&("Alias".into(), "type", 8)), "{names:?}");
        assert!(names.contains(&("Color".into(), "class", 9)), "{names:?}");
        assert!(names.contains(&("RED".into(), "variant", 9)), "{names:?}");
    }

    #[test]
    fn java_definitions_are_found() {
        let got = parse(
            Lang::Java,
            "class Foo {\n  private int x = 1;\n  public int bar(int arg) { int total = arg; return total; }\n}\ninterface Shape { int area(); }\nenum Color { RED }\nrecord Point(int x, int y) {}\n",
        );
        let names = names(&got);
        assert!(names.contains(&("Foo".into(), "class", 1)), "{names:?}");
        assert!(names.contains(&("x".into(), "field", 2)), "{names:?}");
        assert!(names.contains(&("bar".into(), "method", 3)), "{names:?}");
        assert!(names.contains(&("arg".into(), "parameter", 3)), "{names:?}");
        assert!(names.contains(&("total".into(), "variable", 3)), "{names:?}");
        assert!(names.contains(&("Shape".into(), "interface", 5)), "{names:?}");
        assert!(names.contains(&("area".into(), "method", 5)), "{names:?}");
        assert!(names.contains(&("Color".into(), "enum", 6)), "{names:?}");
        assert!(names.contains(&("RED".into(), "variant", 6)), "{names:?}");
        assert!(names.contains(&("Point".into(), "record", 7)), "{names:?}");
    }

    #[test]
    fn js_and_ts_definitions_are_found() {
        let js = parse(
            Lang::Js,
            "class Foo {\n  bar(arg) { const total = arg; }\n}\nfunction top(a) { return a; }\nconst global = 1;\nlet arrow = (b) => b;\n",
        );
        let js_names = names(&js);
        assert!(js_names.contains(&("Foo".into(), "class", 1)), "{js_names:?}");
        assert!(js_names.contains(&("bar".into(), "method", 2)), "{js_names:?}");
        assert!(js_names.contains(&("arg".into(), "parameter", 2)), "{js_names:?}");
        assert!(js_names.contains(&("total".into(), "variable", 2)), "{js_names:?}");
        assert!(js_names.contains(&("top".into(), "function", 4)), "{js_names:?}");
        assert!(js_names.contains(&("a".into(), "parameter", 4)), "{js_names:?}");
        assert!(js_names.contains(&("global".into(), "variable", 5)), "{js_names:?}");
        assert!(js_names.contains(&("arrow".into(), "function", 6)), "{js_names:?}");
        assert!(js_names.contains(&("b".into(), "parameter", 6)), "{js_names:?}");

        let ts = parse(
            Lang::Ts,
            "interface Shape { area(): number; }\ntype Alias = number;\nenum Color { Red }\nclass Foo {\n  x: number = 1;\n  area(): number { return 1; }\n}\nfunction top(a: number): number { return a; }\n",
        );
        let ts_names = names(&ts);
        assert!(ts_names.contains(&("Shape".into(), "interface", 1)), "{ts_names:?}");
        assert!(ts_names.contains(&("area".into(), "method", 1)), "{ts_names:?}");
        assert!(ts_names.contains(&("Alias".into(), "type", 2)), "{ts_names:?}");
        assert!(ts_names.contains(&("Color".into(), "enum", 3)), "{ts_names:?}");
        assert!(ts_names.contains(&("Foo".into(), "class", 4)), "{ts_names:?}");
        assert!(ts_names.contains(&("x".into(), "field", 5)), "{ts_names:?}");
        assert!(ts_names.contains(&("top".into(), "function", 8)), "{ts_names:?}");
        assert!(ts_names.contains(&("a".into(), "parameter", 8)), "{ts_names:?}");
    }

    #[test]
    fn go_definitions_are_found() {
        let got = parse(
            Lang::Go,
            "package demo\n\ntype Point struct { X int }\ntype Alias = string\nconst Answer = 42\nvar Global = 1\nfunc (p *Point) Len() int { return p.X }\nfunc Top(a int) int {\n\ttotal := a + 1\n\tfor i := range items { _ = i }\n\treturn total\n}\n",
        );
        let names = names(&got);
        assert!(names.contains(&("Point".into(), "struct", 3)), "{names:?}");
        assert!(names.contains(&("X".into(), "field", 3)), "{names:?}");
        assert!(names.contains(&("Alias".into(), "type", 4)), "{names:?}");
        assert!(names.contains(&("Answer".into(), "constant", 5)), "{names:?}");
        assert!(names.contains(&("Global".into(), "variable", 6)), "{names:?}");
        assert!(names.contains(&("Len".into(), "method", 7)), "{names:?}");
        assert!(names.contains(&("Top".into(), "function", 8)), "{names:?}");
        assert!(names.contains(&("a".into(), "parameter", 8)), "{names:?}");
        assert!(names.contains(&("total".into(), "variable", 9)), "{names:?}");
        assert!(names.contains(&("i".into(), "variable", 10)), "{names:?}");
    }

    #[test]
    fn python_definitions_are_found() {
        let got = parse(
            Lang::Python,
            "class Shape:\n    attr = 0\n    def area(self, scale=1):\n        total = scale * 2\n        return total\n\ndef top(a, b: int = 3, *args, **kwargs):\n    local = a\n    for item in items:\n        pass\n    with open(\"f\") as fh:\n        data = fh.read()\n    return local\n",
        );
        let names = names(&got);
        assert!(names.contains(&("Shape".into(), "class", 1)), "{names:?}");
        assert!(names.contains(&("attr".into(), "field", 2)), "{names:?}");
        assert!(names.contains(&("area".into(), "function", 3)), "{names:?}");
        assert!(names.contains(&("self".into(), "parameter", 3)), "{names:?}");
        assert!(names.contains(&("scale".into(), "parameter", 3)), "{names:?}");
        assert!(names.contains(&("total".into(), "variable", 4)), "{names:?}");
        assert!(names.contains(&("top".into(), "function", 7)), "{names:?}");
        assert!(names.contains(&("a".into(), "parameter", 7)), "{names:?}");
        assert!(names.contains(&("b".into(), "parameter", 7)), "{names:?}");
        assert!(names.contains(&("args".into(), "parameter", 7)), "{names:?}");
        assert!(names.contains(&("kwargs".into(), "parameter", 7)), "{names:?}");
        assert!(names.contains(&("local".into(), "variable", 8)), "{names:?}");
        assert!(names.contains(&("item".into(), "variable", 9)), "{names:?}");
        assert!(names.contains(&("fh".into(), "variable", 11)), "{names:?}");
        assert!(names.contains(&("data".into(), "variable", 12)), "{names:?}");
    }

    #[test]
    fn c_definitions_are_found() {
        let got = parse(
            Lang::C,
            "#include \"util.h\"\n\n#define MAX(a, b) ((a) > (b) ? (a) : (b))\n\ntypedef struct Point { int x; int y; } Point;\ntypedef int (*Callback)(int);\n\nenum Color { RED, GREEN };\n\nstatic int helper(int value) {\n    int total = value * 2;\n    return total;\n}\n\nint main(void) {\n    Point p = { .x = 1, .y = 2 };\n    for (int i = 0; i < 3; i++) { total += i; }\n    return helper(p.x);\n}\n",
        );
        let names = names(&got);
        assert!(names.contains(&("MAX".into(), "macro", 3)), "{names:?}");
        assert!(names.contains(&("Point".into(), "struct", 5)), "{names:?}");
        assert!(names.contains(&("Point".into(), "type", 5)), "{names:?}");
        assert!(names.contains(&("x".into(), "field", 5)), "{names:?}");
        assert!(names.contains(&("y".into(), "field", 5)), "{names:?}");
        assert!(names.contains(&("Callback".into(), "type", 6)), "{names:?}");
        assert!(names.contains(&("Color".into(), "enum", 8)), "{names:?}");
        assert!(names.contains(&("RED".into(), "variant", 8)), "{names:?}");
        assert!(names.contains(&("GREEN".into(), "variant", 8)), "{names:?}");
        assert!(names.contains(&("helper".into(), "function", 10)), "{names:?}");
        assert!(names.contains(&("value".into(), "parameter", 10)), "{names:?}");
        assert!(names.contains(&("total".into(), "variable", 11)), "{names:?}");
        assert!(names.contains(&("main".into(), "function", 15)), "{names:?}");
        assert!(names.contains(&("p".into(), "variable", 16)), "{names:?}");
        assert!(names.contains(&("i".into(), "variable", 17)), "{names:?}");
    }

    #[test]
    fn cpp_definitions_are_found() {
        let got = parse(
            Lang::Cpp,
            "#include \"shape.h\"\n\nnamespace demo {\nclass Shape {\npublic:\n    int sides = 0;\n    virtual double area() const = 0;\n    void reset(int value) { sides = value; }\n};\n\nstruct Point { int x; int y; };\n\nenum class Color { Red, Green };\n\ndouble Shape::measure() const { return area() * 2; }\n\ntemplate <typename T>\nT twice(T value) { return value * 2; }\n\nusing Alias = Point;\n}\n",
        );
        let names = names(&got);
        assert!(names.contains(&("demo".into(), "module", 3)), "{names:?}");
        assert!(names.contains(&("Shape".into(), "class", 4)), "{names:?}");
        assert!(names.contains(&("sides".into(), "field", 6)), "{names:?}");
        assert!(names.contains(&("area".into(), "method", 7)), "{names:?}");
        assert!(names.contains(&("reset".into(), "method", 8)), "{names:?}");
        assert!(names.contains(&("value".into(), "parameter", 8)), "{names:?}");
        assert!(names.contains(&("Point".into(), "struct", 11)), "{names:?}");
        assert!(names.contains(&("x".into(), "field", 11)), "{names:?}");
        assert!(names.contains(&("y".into(), "field", 11)), "{names:?}");
        assert!(names.contains(&("Color".into(), "enum", 13)), "{names:?}");
        assert!(names.contains(&("Red".into(), "variant", 13)), "{names:?}");
        assert!(names.contains(&("Green".into(), "variant", 13)), "{names:?}");
        assert!(names.contains(&("measure".into(), "method", 15)), "{names:?}");
        assert!(names.contains(&("T".into(), "type", 17)), "{names:?}");
        assert!(names.contains(&("twice".into(), "function", 18)), "{names:?}");
        assert!(names.contains(&("value".into(), "parameter", 18)), "{names:?}");
        assert!(names.contains(&("Alias".into(), "type", 20)), "{names:?}");
    }

    #[test]
    fn modern_samples_parse_without_errors() {
        assert_clean(
            Lang::Rust,
            "use std::fmt;\n\n#[derive(Debug)]\npub enum Kind { A(u8), B { x: i32 } }\n\npub async fn run<'a>(name: &'a str) -> Result<(), String> {\n    let value = match name { \"a\" => 1, _ => 2 };\n    if value > 0 { Ok(()) } else { Err(format!(\"{value}\")) }\n}\n",
        );
        assert_clean(
            Lang::Kotlin,
            "import kotlinx.coroutines.*\n\nsuspend fun load(url: String): String {\n    val text = withContext(Dispatchers.IO) { url }\n    return text\n}\n\ndata class User(val id: Int, val name: String = \"\")\n\nfun String.shout(): String = uppercase()\n",
        );
        assert_clean(
            Lang::Java,
            "import java.util.List;\n\npublic sealed interface Shape permits Circle { double area(); }\n\nrecord Circle(double r) implements Shape {\n    public double area() { return Math.PI * r * r; }\n}\n\nclass Box<T> {\n    private final List<T> items;\n    Box(List<T> items) { this.items = items; }\n    T first() { return items.get(0); }\n}\n",
        );
        assert_clean(
            Lang::Js,
            "import { compute } from './lib.js';\n\nclass Store {\n  value = 0;\n  async load(url) {\n    const data = await fetch(url)?.json?.() ?? null;\n    this.value = data?.value ?? 0;\n    return compute(this.value);\n  }\n}\n",
        );
        assert_clean(
            Lang::Ts,
            "import type { Item } from './types';\n\nexport interface Repo<T extends Item> {\n  get(id: string): T | undefined;\n}\n\nexport class MemoryRepo<T extends Item> implements Repo<T> {\n  private items = new Map<string, T>();\n  constructor(private readonly source: T[]) {\n    for (const item of source) this.items.set(item.id, item);\n  }\n  get(id: string): T | undefined { return this.items.get(id); }\n}\n",
        );
        assert_clean(
            Lang::Go,
            "package demo\n\nimport (\n\t\"context\"\n\t\"fmt\"\n)\n\ntype Repo[T any] struct { items []T }\n\nfunc Map[T, U any](src []T, fn func(T) U) []U {\n\tout := make([]U, 0, len(src))\n\tfor _, v := range src { out = append(out, fn(v)) }\n\treturn out\n}\n\nfunc (r *Repo[T]) Run(ctx context.Context) error {\n\tgo func() { fmt.Println(\"x\") }()\n\treturn ctx.Err()\n}\n",
        );
        assert_clean(
            Lang::Python,
            "import asyncio\nfrom typing import Iterable\n\nclass Repo:\n    def __init__(self, items: Iterable[int]) -> None:\n        self.items = list(items)\n\n    async def load(self) -> list[int]:\n        await asyncio.sleep(0)\n        return [x * 2 for x in self.items]\n\n\ndef top(a: int, b: int = 3, *args, **kwargs) -> int:\n    match a:\n        case 1:\n            return b\n        case _:\n            return 0\n",
        );
        assert_clean(
            Lang::C,
            "#include <stdio.h>\n#define MIN(a, b) ((a) < (b) ? (a) : (b))\n\ntypedef struct Point { int x; int y; } Point;\n\nstatic int add(int a, int b) { return a + b; }\n\nint main(void) {\n    Point p = { .x = 1, .y = 2 };\n    int values[] = { 1, 2, 3 };\n    for (int i = 0; i < 3; i++) { p.x = add(p.x, values[i]); }\n    printf(\"%d\\n\", p.x);\n    return 0;\n}\n",
        );
        assert_clean(
            Lang::Cpp,
            "#include <iostream>\n#include <vector>\n\nnamespace demo {\ntemplate <typename T>\nclass Box {\npublic:\n    explicit Box(T value) : value_(value) {}\n    ~Box() = default;\n    T get() const noexcept { return value_; }\nprivate:\n    T value_;\n};\n\nstruct Point { int x = 0; int y = 0; };\n\nenum class Color { Red, Green };\n\ntemplate <typename T>\nT twice(T value) { return value * 2; }\n\nusing Alias = Point;\n\nvoid run(const std::vector<int>& items) {\n    for (const int item : items) { std::cout << item; }\n    auto fn = [](int a, int b) { return a + b; };\n    auto point = Point{ .x = 1, .y = 2 };\n    auto [first, second] = std::pair{1, 2};\n    std::cout << twice(point.x) + fn(first, second);\n}\n}\n",
        );
    }

    #[test]
    fn finds_usages_in_project_and_marks_definition() {
        let dir = temp_dir("usages");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/lib.rs"),
            "pub fn compute() -> i32 { 1 }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() {\n    let value = compute();\n    // compute in comment\n    println!(\"{}\", value);\n    compute();\n}\n",
        )
        .unwrap();
        let index = Index::default();
        let got = index
            .find_usages(
                dir.to_str().unwrap(),
                "src/main.rs",
                "compute",
                Place { line: 2, column: 16, member: false },
            )
            .unwrap();
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0].path, "src/main.rs");
        assert_eq!(got[0].line, 2);
        assert!(!got[0].definition);
        assert_eq!(got[0].text, "let value = compute();");
        assert_eq!(got[1].path, "src/main.rs");
        assert_eq!(got[1].line, 5);
        assert!(!got[1].definition);
        assert_eq!(got[2].path, "src/lib.rs");
        assert_eq!(got[2].line, 1);
        assert!(got[2].definition);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_variable_usages_stay_in_its_scope() {
        let dir = temp_dir("local-usages");
        std::fs::write(
            dir.join("main.rs"),
            "fn a() {\n    let name = 1;\n    name;\n    obj.name;\n}\nfn b() {\n    let name = 2;\n    name;\n}\n",
        )
        .unwrap();
        let index = Index::default();
        let got = index
            .find_usages(
                dir.to_str().unwrap(),
                "main.rs",
                "name",
                Place { line: 3, column: 5, member: false },
            )
            .unwrap();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(
            got.iter().map(|u| u.line).collect::<Vec<_>>(),
            vec![2, 3],
            "{got:?}"
        );
        assert!(got[0].definition);
        assert!(!got[1].definition);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_usages_in_commit_tree() {
        if std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = temp_dir("commit-usages");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/lib.rs"),
            "pub fn compute() -> i32 { 1 }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() { compute(); }\n",
        )
        .unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("HOME", &dir)
                .output()
                .expect("git");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        run(&["init", "-q", "-b", "master"]);
        run(&["add", "-A"]);
        run(&["-c", "user.name=Тест", "-c", "user.email=t@e.ru", "commit", "-q", "-m", "Первый"]);
        let hash = run(&["rev-parse", "HEAD"]);

        // В рабочей копии вызов убрали, а в коммите он остался.
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        let index = Index::default();
        let got = index
            .find_usages_at(
                dir.to_str().unwrap(),
                &hash,
                "src/main.rs",
                "compute",
                Place { line: 1, column: 12, member: false },
            )
            .unwrap();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].path, "src/main.rs");
        assert_eq!(got[0].line, 1);
        assert_eq!(got[1].path, "src/lib.rs");
        assert_eq!(got[1].line, 1);
        assert!(got[1].definition);
        assert!(got.iter().all(|u| u.changed), "{got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_definition_in_same_file_and_skips_project() {
        let dir = temp_dir("same");
        std::fs::write(
            dir.join("main.rs"),
            "fn helper() -> i32 { 1 }\nfn main() { helper(); }\n",
        )
        .unwrap();
        let index = Index::default();
        let got = index
            .find(dir.to_str().unwrap(), "main.rs", "helper", Place { line: 2, column: 0, member: false })
            .unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, "main.rs");
        assert_eq!(got[0].line, 1);
        assert_eq!(got[0].kind, "function");
        assert!(index
            .find(dir.to_str().unwrap(), "main.rs", "missing", Place { line: 2, column: 0, member: false })
            .unwrap()
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_definition_in_another_file() {
        let dir = temp_dir("cross");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "pub fn compute() -> i32 { 42 }\n").unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() { let value = compute(); }\n",
        )
        .unwrap();
        std::fs::write(dir.join("README.md"), "compute\n").unwrap();
        let index = Index::default();
        let got = index
            .find(dir.to_str().unwrap(), "src/main.rs", "compute", Place { line: 1, column: 0, member: false })
            .unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, "src/lib.rs");
        assert_eq!(got[0].line, 1);
        assert_eq!(got[0].kind, "function");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn imported_file_goes_first() {
        let dir = temp_dir("imports");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "pub fn compute() -> i32 { 1 }\n").unwrap();
        std::fs::write(dir.join("src/other.rs"), "pub fn compute() -> i32 { 2 }\n").unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "use crate::lib::compute;\nfn main() { compute(); }\n",
        )
        .unwrap();
        let index = Index::default();
        let got = index
            .find(dir.to_str().unwrap(), "src/main.rs", "compute", Place { line: 2, column: 0, member: false })
            .unwrap();
        assert_eq!(got.len(), 1, "чужое объявление не показываем: {got:?}");
        assert_eq!(got[0].path, "src/lib.rs", "импортированный файл первым: {got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn js_relative_import_goes_first() {
        let dir = temp_dir("jsimports");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/lib.ts"),
            "export function compute(): number { return 1; }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/other.ts"),
            "export function compute(): number { return 2; }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/main.ts"),
            "import { compute } from './lib';\nconsole.log(compute());\n",
        )
        .unwrap();
        let index = Index::default();
        let got = index
            .find(dir.to_str().unwrap(), "src/main.ts", "compute", Place { line: 2, column: 0, member: false })
            .unwrap();
        assert_eq!(got.len(), 1, "чужое объявление не показываем: {got:?}");
        assert_eq!(got[0].path, "src/lib.ts", "импорт первым: {got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn c_include_goes_first() {
        let dir = temp_dir("cinclude");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/util.h"),
            "int compute(int value);\n",
        )
        .unwrap();
        std::fs::write(dir.join("src/util.c"), "int compute(int value) { return value; }\n").unwrap();
        std::fs::write(
            dir.join("src/other.h"),
            "int compute(int value);\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/main.c"),
            "#include \"util.h\"\n\nint main(void) { return compute(1); }\n",
        )
        .unwrap();
        let index = Index::default();
        let got = index
            .find(dir.to_str().unwrap(), "src/main.c", "compute", Place { line: 3, column: 0, member: false })
            .unwrap();
        assert!(got.iter().all(|d| d.path != "src/other.h"), "чужой заголовок не показываем: {got:?}");
        assert_eq!(got[0].path, "src/util.h", "заголовок из include первым: {got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn header_is_parsed_as_cpp() {
        assert!(matches!(lang_of(Path::new("src/a.h")), Some((Lang::Cpp, _))));
        assert!(matches!(lang_of(Path::new("src/a.c")), Some((Lang::C, _))));
        assert!(matches!(lang_of(Path::new("src/a.cpp")), Some((Lang::Cpp, _))));
        assert!(matches!(lang_of(Path::new("src/a.hpp")), Some((Lang::Cpp, _))));
    }

    #[test]
    fn finds_definition_in_commit_tree_not_worktree() {
        if std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_err()
        {
            return; // без git проверять нечего
        }
        let dir = temp_dir("commit");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/lib.rs"),
            "pub fn compute() -> i32 { 1 }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() { compute(); }\n",
        )
        .unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("HOME", &dir)
                .output()
                .expect("git");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        run(&["init", "-q", "-b", "master"]);
        run(&["add", "-A"]);
        run(&["-c", "user.name=Тест", "-c", "user.email=t@e.ru", "commit", "-q", "-m", "Первый"]);
        let hash = run(&["rev-parse", "HEAD"]);

        // Рабочая копия ушла вперёд: в коммите объявление есть, в файле — нет.
        std::fs::write(
            dir.join("src/lib.rs"),
            "pub fn other() -> i32 { 2 }\n",
        )
        .unwrap();

        let index = Index::default();
        let got = index
            .find_at(dir.to_str().unwrap(), &hash, "src/main.rs", "compute", Place { line: 1, column: 0, member: false })
            .unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, "src/lib.rs");
        assert_eq!(got[0].line, 1);
        assert!(got[0].changed, "файл изменён в коммите: {got:?}");
        assert!(index
            .find_at(dir.to_str().unwrap(), &hash, "src/main.rs", "other", Place { line: 1, column: 0, member: false })
            .unwrap()
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_variable_resolves_to_its_own_scope() {
        let dir = temp_dir("scope");
        std::fs::write(
            dir.join("main.rs"),
            "fn a() {\n    let name = 1;\n    name;\n}\nfn b() {\n    let name = 2;\n    name;\n}\n",
        )
        .unwrap();
        let index = Index::default();
        let got = index
            .find(dir.to_str().unwrap(), "main.rs", "name", Place { line: 7, column: 5, member: false })
            .unwrap();
        assert_eq!(got.len(), 1, "одна переменная из своего блока: {got:?}");
        assert_eq!(got[0].line, 6, "{got:?}");
        let first = index
            .find(dir.to_str().unwrap(), "main.rs", "name", Place { line: 3, column: 5, member: false })
            .unwrap();
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0].line, 2, "{first:?}");

        // Деструктуризация: имя вводится шаблоном, но относится к своей функции.
        std::fs::write(
            dir.join("main.js"),
            "function a(props) {\n  const { name } = props;\n  return name;\n}\n",
        )
        .unwrap();
        let destructured = index
            .find(dir.to_str().unwrap(), "main.js", "name", Place { line: 3, column: 10, member: false })
            .unwrap();
        assert_eq!(destructured.len(), 1, "{destructured:?}");
        assert_eq!(destructured[0].line, 2, "{destructured:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn go_and_python_imports_go_first() {
        let dir = temp_dir("imports2");
        std::fs::create_dir_all(dir.join("pkg/util")).unwrap();
        std::fs::create_dir_all(dir.join("pkg/other")).unwrap();
        std::fs::write(
            dir.join("pkg/util/util.go"),
            "package util\n\nfunc Compute() int { return 1 }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("pkg/other/other.go"),
            "package other\n\nfunc Compute() int { return 2 }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("main.go"),
            "package main\n\nimport \"example.com/x/pkg/util\"\n\nfunc main() { util.Compute() }\n",
        )
        .unwrap();
        let index = Index::default();
        let go = index
            .find(dir.to_str().unwrap(), "main.go", "Compute", Place { line: 5, column: 0, member: false })
            .unwrap();
        assert_eq!(go.len(), 1, "импортированный пакет первым: {go:?}");
        assert_eq!(go[0].path, "pkg/util/util.go");

        std::fs::write(
            dir.join("pkg/utils.py"),
            "def compute() -> int:\n    return 1\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("pkg/other.py"),
            "def compute() -> int:\n    return 2\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("pkg/main.py"),
            "from .utils import compute\n\nprint(compute())\n",
        )
        .unwrap();
        let py = index
            .find(dir.to_str().unwrap(), "pkg/main.py", "compute", Place { line: 3, column: 0, member: false })
            .unwrap();
        assert_eq!(py.len(), 1, "относительный импорт первым: {py:?}");
        assert_eq!(py[0].path, "pkg/utils.py");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn member_access_skips_local_parameters() {
        let dir = temp_dir("member");
        std::fs::write(
            dir.join("main.js"),
            "function outer(validate) {\n  return obj.validate(1);\n}\nfunction validate(x) { return x; }\nconst helper = (a) => a;\n",
        )
        .unwrap();
        let index = Index::default();
        // После точки `validate` — метод объекта, а не параметр `validate`.
        let member = index
            .find(dir.to_str().unwrap(), "main.js", "validate", Place { line: 2, column: 14, member: true })
            .unwrap();
        assert_eq!(member.len(), 1, "{member:?}");
        assert_eq!(member[0].line, 4, "{member:?}");
        assert_eq!(member[0].kind, "function", "{member:?}");
        // Без точки параметр действительно затеняет функцию — это его область.
        let local = index
            .find(dir.to_str().unwrap(), "main.js", "validate", Place { line: 2, column: 14, member: false })
            .unwrap();
        assert_eq!(local.len(), 1, "{local:?}");
        assert_eq!(local[0].line, 1, "{local:?}");
        assert_eq!(local[0].kind, "parameter", "{local:?}");
        // Стрелочная функция — не переменная: по имени после точки она найдётся.
        let arrow = index
            .find(dir.to_str().unwrap(), "main.js", "helper", Place { line: 2, column: 14, member: true })
            .unwrap();
        assert_eq!(arrow.len(), 1, "{arrow:?}");
        assert_eq!(arrow[0].kind, "function", "{arrow:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kotlin_members_and_enum_constants() {
        let dir = temp_dir("kotlin-members");
        std::fs::write(
            dir.join("main.kt"),
            "class User(val name: String) {\n    val age = 1\n}\nenum class Color { RED, GREEN }\nfun show(user: User) {\n    println(user.name)\n    println(user.age)\n    println(Color.RED)\n}\n",
        )
        .unwrap();
        let index = Index::default();
        let name = index
            .find(dir.to_str().unwrap(), "main.kt", "name", Place { line: 6, column: 0, member: true })
            .unwrap();
        assert_eq!(name.len(), 1, "{name:?}");
        assert_eq!(name[0].line, 1, "{name:?}");
        let age = index
            .find(dir.to_str().unwrap(), "main.kt", "age", Place { line: 7, column: 0, member: true })
            .unwrap();
        assert_eq!(age.len(), 1, "{age:?}");
        assert_eq!(age[0].line, 2, "{age:?}");
        let red = index
            .find(dir.to_str().unwrap(), "main.kt", "RED", Place { line: 8, column: 0, member: true })
            .unwrap();
        assert_eq!(red.len(), 1, "{red:?}");
        assert_eq!(red[0].line, 4, "{red:?}");
        assert_eq!(red[0].kind, "variant", "{red:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn go_members_and_constants() {
        let dir = temp_dir("go-members");
        std::fs::write(
            dir.join("main.go"),
            "package demo\n\ntype Point struct { X int }\n\nfunc (p Point) Len() int { return p.X }\n\nconst Max = 10\n\nfunc use(p Point) {\n\t_ = p.X\n\t_ = p.Len()\n\t_ = Max\n}\n",
        )
        .unwrap();
        let index = Index::default();
        let field = index
            .find(dir.to_str().unwrap(), "main.go", "X", Place { line: 10, column: 0, member: true })
            .unwrap();
        assert_eq!(field.len(), 1, "{field:?}");
        assert_eq!(field[0].line, 3, "{field:?}");
        assert_eq!(field[0].kind, "field", "{field:?}");
        let method = index
            .find(dir.to_str().unwrap(), "main.go", "Len", Place { line: 11, column: 0, member: true })
            .unwrap();
        assert_eq!(method.len(), 1, "{method:?}");
        assert_eq!(method[0].kind, "method", "{method:?}");
        let constant = index
            .find(dir.to_str().unwrap(), "main.go", "Max", Place { line: 12, column: 0, member: false })
            .unwrap();
        assert_eq!(constant.len(), 1, "{constant:?}");
        assert_eq!(constant[0].kind, "constant", "{constant:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn python_members_and_enum_constants() {
        let dir = temp_dir("py-members");
        std::fs::write(
            dir.join("main.py"),
            "class Point:\n    x = 0\n    def len(self):\n        return self.x\n\nclass Color(Enum):\n    RED = 1\n\ndef use(p):\n    print(p.x)\n    print(Color.RED)\n    print(p.len)\n",
        )
        .unwrap();
        let index = Index::default();
        let field = index
            .find(dir.to_str().unwrap(), "main.py", "x", Place { line: 10, column: 0, member: true })
            .unwrap();
        assert_eq!(field.len(), 1, "{field:?}");
        assert_eq!(field[0].line, 2, "{field:?}");
        let inner = index
            .find(dir.to_str().unwrap(), "main.py", "x", Place { line: 4, column: 0, member: true })
            .unwrap();
        assert_eq!(inner.len(), 1, "{inner:?}");
        assert_eq!(inner[0].line, 2, "{inner:?}");
        let red = index
            .find(dir.to_str().unwrap(), "main.py", "RED", Place { line: 11, column: 0, member: true })
            .unwrap();
        assert_eq!(red.len(), 1, "{red:?}");
        assert_eq!(red[0].line, 7, "{red:?}");
        let method = index
            .find(dir.to_str().unwrap(), "main.py", "len", Place { line: 12, column: 0, member: true })
            .unwrap();
        assert_eq!(method.len(), 1, "{method:?}");
        assert_eq!(method[0].kind, "function", "{method:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn js_members_and_constructor_fields() {
        let dir = temp_dir("js-members");
        std::fs::write(
            dir.join("main.js"),
            "class Point {\n  x = 0;\n  run() { return this.x; }\n  constructor() { this.name = 'a'; }\n}\nconst p = new Point();\np.x;\np.run();\np.name;\n",
        )
        .unwrap();
        let index = Index::default();
        let field = index
            .find(dir.to_str().unwrap(), "main.js", "x", Place { line: 7, column: 0, member: true })
            .unwrap();
        assert_eq!(field.len(), 1, "{field:?}");
        assert_eq!(field[0].line, 2, "{field:?}");
        let inner = index
            .find(dir.to_str().unwrap(), "main.js", "x", Place { line: 3, column: 0, member: true })
            .unwrap();
        assert_eq!(inner.len(), 1, "{inner:?}");
        assert_eq!(inner[0].line, 2, "{inner:?}");
        let method = index
            .find(dir.to_str().unwrap(), "main.js", "run", Place { line: 8, column: 0, member: true })
            .unwrap();
        assert_eq!(method.len(), 1, "{method:?}");
        assert_eq!(method[0].kind, "method", "{method:?}");
        let assigned = index
            .find(dir.to_str().unwrap(), "main.js", "name", Place { line: 9, column: 0, member: true })
            .unwrap();
        assert_eq!(assigned.len(), 1, "{assigned:?}");
        assert_eq!(assigned[0].line, 4, "{assigned:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_survives_restart_and_notices_changes() {
        let dir = temp_dir("cache");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "pub fn compute() -> i32 { 1 }\n").unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() { compute(); }\n",
        )
        .unwrap();
        let store = dir.join("symbols.json");
        let index = Index::open(&store);
        assert_eq!(
            index
                .find(dir.to_str().unwrap(), "src/main.rs", "compute", Place { line: 1, column: 0, member: false })
                .unwrap()
                .len(),
            1
        );
        index.flush();
        assert!(store.exists(), "кэш записан");
        assert!(
            std::fs::read_to_string(&store)
                .unwrap()
                .contains("compute"),
            "в кэше есть имя"
        );

        // Новый агент читает кэш с диска; файл не изменился — ответ тот же.
        let reopened = Index::open(&store);
        assert_eq!(
            reopened
                .find(dir.to_str().unwrap(), "src/main.rs", "compute", Place { line: 1, column: 0, member: false })
                .unwrap()
                .len(),
            1
        );

        // Файл изменился — кэш не должен отдавать старое объявление.
        std::fs::write(
            dir.join("src/lib.rs"),
            "pub fn compute() -> i32 { 1 }\npub fn added() -> i32 { 2 }\n",
        )
        .unwrap();
        assert_eq!(
            reopened
                .find(dir.to_str().unwrap(), "src/main.rs", "added", Place { line: 1, column: 0, member: false })
                .unwrap()
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_garbage_and_missing_files() {
        let dir = temp_dir("bad");
        std::fs::write(dir.join("a.rs"), "fn a() {}\n").unwrap();
        let index = Index::default();
        assert!(index.find(dir.to_str().unwrap(), "a.rs", "", Place { line: 1, column: 0, member: false }).is_err());
        assert!(index.find(dir.to_str().unwrap(), "a.rs", "a b", Place { line: 1, column: 0, member: false }).is_err());
        assert!(index.find(dir.to_str().unwrap(), "../x.rs", "a", Place { line: 1, column: 0, member: false }).is_err());
        assert!(index.find(dir.to_str().unwrap(), "a.txt", "a", Place { line: 1, column: 0, member: false }).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
