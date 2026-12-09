//! Родство сессий: копия или продолжение в другом инструменте помнит, из какой
//! сессии её сделали, и панель показывает её деревом под исходной (а в панели
//! сессии — ссылку на исходную). У opencode родство копии знает сам API (у
//! форка есть `fork.sessionID`), а у Claude Code копия — обычный транскрипт,
//! поэтому связь хранит агент в `forks.json` общего каталога памяти панели.
//! Файл один на машину, как и остальное состояние списка.

use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};

/// Файл родства в общем каталоге памяти панели.
pub fn path() -> PathBuf {
    crate::util::state_dir().join("forks.json")
}

/// Сколько копий агент помнит. Удалённые сессии из файла вычищаются, а этот
/// предел страхует от долгой истории: старые записи просто станут корнями.
const MAX_FORKS: usize = 2000;

#[derive(Default, Deserialize, Serialize)]
struct File {
    /// Ключ копии (`tool:id`) -> ключ сессии, из которой её сделали.
    #[serde(default)]
    children: BTreeMap<String, String>,
    /// Ключ копии -> время копирования, мс с эпохи Unix. По нему лента копии
    /// отделяет скопированную историю от того, что появилось в ней потом.
    #[serde(default)]
    points: BTreeMap<String, i64>,
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn open() -> Self {
        Self::at(path())
    }

    fn at(path: PathBuf) -> Self {
        Self { path }
    }

    fn read(path: &std::path::Path) -> Option<File> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<File>(&text).ok())
    }

    /// Файл читается с диска при каждом обращении: он общий, и его могла
    /// изменить вторая копия агента, пока эта держала своё в памяти.
    fn load(&self) -> File {
        Self::read(&self.path).unwrap_or_default()
    }

    /// Из какой сессии сделана копия; `None` — обычная сессия.
    #[cfg(test)]
    pub fn parent(&self, child: &str) -> Option<String> {
        self.load().children.get(child).cloned()
    }

    /// Всё родство разом: сканирование заполняет им сессии списка.
    pub fn all(&self) -> BTreeMap<String, String> {
        self.load().children
    }

    /// Когда сделаны копии: сканирование отдаёт это ленте сессии.
    pub fn points(&self) -> BTreeMap<String, i64> {
        self.load().points
    }

    /// Запоминает, что `child` — копия `parent`.
    pub fn set(&mut self, child: &str, parent: &str) -> Result<(), String> {
        self.put(child, parent, None)
    }

    /// То же для копии, сделанной панелью: вместе с родством запоминается время
    /// копирования — по нему лента рисует границу между историей и новым.
    pub fn set_fork(&mut self, child: &str, parent: &str, at: i64) -> Result<(), String> {
        self.put(child, parent, Some(at))
    }

    fn put(&mut self, child: &str, parent: &str, at: Option<i64>) -> Result<(), String> {
        let mut file = self.load();
        let known = file.children.get(child).is_some_and(|p| p == parent)
            && at.is_none_or(|at| file.points.get(child) == Some(&at));
        if known {
            return Ok(());
        }
        file.children
            .insert(child.to_owned(), parent.to_owned());
        if let Some(at) = at {
            file.points.insert(child.to_owned(), at);
        }
        while file.children.len() > MAX_FORKS {
            let Some(oldest) = file.children.keys().next().cloned() else {
                break;
            };
            file.children.remove(&oldest);
            file.points.remove(&oldest);
        }
        self.save(&file)
    }

    /// Сессию удалили: её запись больше не нужна, а её копии становятся
    /// корнями — родителя, под которым они стояли, больше нет.
    pub fn remove_session(&mut self, session: &str) {
        let mut file = self.load();
        let own = file.children.remove(session).is_some();
        let point = file.points.remove(session).is_some();
        let before = file.children.len();
        file.children.retain(|_, parent| parent != session);
        if !own && !point && file.children.len() == before {
            return;
        }
        let _ = self.save(&file);
    }

    fn save(&self, file: &File) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
        // Через временный файл: оборванная запись не оставит половину родства.
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "aipanel-forks-{name}-{}-{n}.json",
            std::process::id()
        ))
    }

    #[test]
    fn remembers_parent_and_survives_restart() {
        let path = tmp("parent");
        let mut store = Store::at(path.clone());
        assert_eq!(store.parent("claude:b"), None);
        store.set("claude:b", "claude:a").unwrap();
        store.set("claude:c", "claude:b").unwrap();
        assert_eq!(store.parent("claude:b").as_deref(), Some("claude:a"));
        assert_eq!(store.parent("claude:c").as_deref(), Some("claude:b"));
        // Файл читается заново: родство переживает перезапуск агента.
        let again = Store::at(path.clone());
        assert_eq!(again.all().len(), 2);
        assert_eq!(again.parent("claude:c").as_deref(), Some("claude:b"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn removing_session_orphans_its_copies() {
        let path = tmp("remove");
        let mut store = Store::at(path.clone());
        store.set("claude:b", "claude:a").unwrap();
        store.set("claude:c", "claude:b").unwrap();
        store.remove_session("claude:b");
        // Копия удалённой сессии осталась, но уже без родителя.
        assert_eq!(store.parent("claude:b"), None);
        assert_eq!(store.parent("claude:c"), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn remembers_when_a_copy_was_made_and_survives_restart() {
        let path = tmp("point");
        let mut store = Store::at(path.clone());
        store.set_fork("claude:b", "claude:a", 1_000).unwrap();
        // Повтор с тем же временем ничего не меняет, а новое время важнее.
        store.set_fork("claude:b", "claude:a", 1_000).unwrap();
        assert_eq!(store.points().get("claude:b"), Some(&1_000));
        store.set_fork("claude:b", "claude:a", 2_000).unwrap();
        let mut again = Store::at(path.clone());
        assert_eq!(again.points().get("claude:b"), Some(&2_000));
        // Удалённая копия уносит с собой и время: новой сессии оно не принадлежит.
        again.remove_session("claude:b");
        assert_eq!(Store::at(path.clone()).points().get("claude:b"), None);
        let _ = std::fs::remove_file(&path);
    }
}
