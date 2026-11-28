//! Состояние списка сессий: закреплённые сессии и свёрнутые проекты. Хранится на
//! машине агента (`list.json` в общем каталоге памяти панели), а не в браузере,
//! поэтому список выглядит одинаково во всех браузерах и на всех устройствах и
//! переживает перезапуск и панели, и агента.

use std::path::{Path, PathBuf};

use aipanel_proto::{MAX_CLOSED_PROJECTS, MAX_COLLAPSED_SESSIONS, MAX_PINS};
use serde::{Deserialize, Serialize};

/// Файл состояния списка в общем каталоге памяти панели: он один на машину,
/// поэтому у копии агента с `--home` закрепы те же, что у основной.
pub fn path() -> PathBuf {
    crate::util::state_dir().join("list.json")
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    /// Ключи `tool:id` закреплённых сессий в порядке закрепления, свежие сверху.
    #[serde(default)]
    pins: Vec<String>,
    /// Ключи свёрнутых проектов: `repo:<адрес>` или `dir:<путь>`.
    #[serde(default)]
    closed: Vec<String>,
    /// Ключи свёрнутых сессий-родителей: их копии в списке не показаны.
    #[serde(default)]
    collapsed: Vec<String>,
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    /// Готовит состояние списка и, если у копии агента с `--home` остался свой
    /// файл, сливает его с общим: закрепы, сделанные на телефоне и на
    /// компьютере, — это один список. Битый или отсутствующий файл — это пустое
    /// состояние: из-за него агент не должен перестать запускаться.
    pub fn open() -> Self {
        let path = path();
        let own = crate::util::aipanel_dir().join("list.json");
        if own != path {
            if let Some(theirs) = Self::read(&own) {
                let mut file = Self::read(&path).unwrap_or_default();
                merge(&mut file, theirs);
                if Self::save_to(&path, &file).is_ok() {
                    crate::util::retire_own(&own);
                }
            }
        }
        Self { path }
    }

    #[cfg(test)]
    fn at(path: PathBuf) -> Self {
        Self { path }
    }

    fn read(path: &Path) -> Option<File> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<File>(&text).ok())
    }

    /// Состояние читается с диска при каждом обращении: файл общий, и его могла
    /// изменить вторая копия агента, пока эта держала своё в памяти. Файл
    /// маленький, а это единственный способ не затереть чужой закреп.
    fn load(&self) -> File {
        Self::read(&self.path).unwrap_or_default()
    }

    /// Закреплённые сессии и свёрнутые проекты — как они лежат в файле.
    pub fn list(&self) -> (Vec<String>, Vec<String>) {
        let file = self.load();
        (file.pins, file.closed)
    }

    /// Свёрнутые сессии-родители: их копии в списке не показаны.
    pub fn collapsed(&self) -> Vec<String> {
        self.load().collapsed
    }

    /// Закрепляет сессию или открепляет её. Свежий закреп встаёт в начало:
    /// порядок закреплённых — порядок закрепления.
    pub fn pin(&mut self, session: &str, on: bool) -> Result<(), String> {
        let mut file = self.load();
        let at = file.pins.iter().position(|s| s == session);
        match (on, at) {
            // Уже закреплена: снимаем со старого места и ставим в начало.
            (true, Some(i)) => {
                file.pins.remove(i);
                file.pins.insert(0, session.to_owned());
            }
            (true, None) => {
                if file.pins.len() >= MAX_PINS {
                    file.pins.pop();
                }
                file.pins.insert(0, session.to_owned());
            }
            (false, Some(i)) => {
                file.pins.remove(i);
            }
            (false, None) => return Ok(()),
        }
        self.save(&file)
    }

    /// Сворачивает проект или раскрывает его.
    pub fn collapse(&mut self, project: &str, on: bool) -> Result<(), String> {
        let mut file = self.load();
        let at = file.closed.iter().position(|p| p == project);
        match (on, at) {
            // Уже в нужном состоянии — файл не трогаем.
            (true, Some(_)) | (false, None) => return Ok(()),
            (true, None) => {
                if file.closed.len() >= MAX_CLOSED_PROJECTS {
                    file.closed.remove(0);
                }
                file.closed.push(project.to_owned());
            }
            (false, Some(i)) => {
                file.closed.remove(i);
            }
        }
        self.save(&file)
    }

    /// Сворачивает копии сессии или раскрывает их.
    pub fn collapse_session(&mut self, session: &str, on: bool) -> Result<(), String> {
        let mut file = self.load();
        let at = file.collapsed.iter().position(|s| s == session);
        match (on, at) {
            // Уже в нужном состоянии — файл не трогаем.
            (true, Some(_)) | (false, None) => return Ok(()),
            (true, None) => {
                if file.collapsed.len() >= MAX_COLLAPSED_SESSIONS {
                    file.collapsed.remove(0);
                }
                file.collapsed.push(session.to_owned());
            }
            (false, Some(i)) => {
                file.collapsed.remove(i);
            }
        }
        self.save(&file)
    }

    fn save(&self, file: &File) -> Result<(), String> {
        Self::save_to(&self.path, file)
    }

    fn save_to(path: &Path, file: &File) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
        // Через временный файл: оборванная запись не оставит половину состояния.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Дописывает состояние второй копии агента к общему. Закреп из чужого файла не
/// теряется; место в списке — сначала общее, потом пришедшее.
fn merge(file: &mut File, theirs: File) {
    for pin in theirs.pins {
        if !file.pins.contains(&pin) {
            file.pins.push(pin);
        }
    }
    for project in theirs.closed {
        if !file.closed.contains(&project) {
            file.closed.push(project);
        }
    }
    for session in theirs.collapsed {
        if !file.collapsed.contains(&session) {
            file.collapsed.push(session);
        }
    }
    file.pins.truncate(MAX_PINS);
    file.closed.truncate(MAX_CLOSED_PROJECTS);
    file.collapsed.truncate(MAX_COLLAPSED_SESSIONS);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "aipanel-list-{name}-{}-{n}.json",
            std::process::id()
        ))
    }

    #[test]
    fn pins_newest_first_and_survives_restart() {
        let path = tmp("pins");
        let mut store = Store::at(path.clone());
        store.pin("claude:a", true).unwrap();
        store.pin("opencode:b", true).unwrap();
        // Свежий закреп встаёт в начало, повторный — не дублируется.
        assert_eq!(
            store.list().0,
            vec!["opencode:b".to_string(), "claude:a".to_string()]
        );
        store.pin("claude:a", true).unwrap();
        assert_eq!(
            store.list().0,
            vec!["claude:a".to_string(), "opencode:b".to_string()]
        );
        // Файл читается заново: закреп переживает перезапуск агента.
        assert_eq!(Store::at(path.clone()).list().0[0], "claude:a");
        store.pin("claude:a", false).unwrap();
        assert_eq!(
            Store::at(path.clone()).list().0,
            vec!["opencode:b".to_string()]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn keeps_pins_of_both_agent_copies() {
        let path = tmp("merge");
        let mut store = Store::at(path.clone());
        store.pin("claude:a", true).unwrap();
        store.pin("opencode:c", true).unwrap();
        // Файл второй копии агента с `--home`: закрепы общие, но часть из них
        // сделана там. Слияние не должно потерять ни один.
        let mut file = store.load();
        merge(
            &mut file,
            File {
                pins: vec!["opencode:b".into(), "claude:a".into()],
                closed: vec!["dir:d:\\work".into()],
                collapsed: vec!["claude:p".into()],
            },
        );
        store.save(&file).unwrap();
        assert_eq!(
            store.list(),
            (
                vec![
                    "opencode:c".to_string(),
                    "claude:a".to_string(),
                    "opencode:b".to_string()
                ],
                vec!["dir:d:\\work".to_string()]
            )
        );
    }

    #[test]
    fn two_agent_copies_share_one_list() {
        let path = tmp("two");
        // Две копии агента на одной машине: у каждой свой Store, файл общий.
        let mut first = Store::at(path.clone());
        let mut second = Store::at(path.clone());
        first.pin("claude:a", true).unwrap();
        second.pin("opencode:b", true).unwrap();
        first.pin("claude:c", true).unwrap();
        // Ни один закреп не потерян: правка всегда идёт поверх файла, а не
        // поверх того, что копия прочитала при запуске.
        assert_eq!(
            second.list().0,
            vec![
                "claude:c".to_string(),
                "opencode:b".to_string(),
                "claude:a".to_string()
            ]
        );
        first.collapse("dir:d:\\work", true).unwrap();
        assert_eq!(second.list().1, vec!["dir:d:\\work".to_string()]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn collapses_projects_without_duplicates() {
        let path = tmp("closed");
        let mut store = Store::at(path.clone());
        store.collapse("dir:c:\\work\\api", true).unwrap();
        store.collapse("dir:c:\\work\\api", true).unwrap();
        store
            .collapse("repo:git.example.ru/root/ai-panel", true)
            .unwrap();
        assert_eq!(
            Store::at(path.clone()).list().1,
            vec![
                "dir:c:\\work\\api".to_string(),
                "repo:git.example.ru/root/ai-panel".to_string()
            ]
        );
        store.collapse("dir:c:\\work\\api", false).unwrap();
        assert_eq!(
            Store::at(path.clone()).list().1,
            vec!["repo:git.example.ru/root/ai-panel".to_string()]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn collapses_session_copies_without_duplicates() {
        let path = tmp("collapsed");
        let mut store = Store::at(path.clone());
        store.collapse_session("claude:p", true).unwrap();
        store.collapse_session("claude:p", true).unwrap();
        store.collapse_session("opencode:q", true).unwrap();
        assert_eq!(
            Store::at(path.clone()).collapsed(),
            vec!["claude:p".to_string(), "opencode:q".to_string()]
        );
        store.collapse_session("claude:p", false).unwrap();
        assert_eq!(store.collapsed(), vec!["opencode:q".to_string()]);
        for i in 0..MAX_COLLAPSED_SESSIONS + 5 {
            store
                .collapse_session(&format!("claude:{i}"), true)
                .unwrap();
        }
        assert_eq!(store.collapsed().len(), MAX_COLLAPSED_SESSIONS);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn limits_counts() {
        let path = tmp("caps");
        let mut store = Store::at(path.clone());
        for i in 0..MAX_PINS + 5 {
            store.pin(&format!("claude:{i}"), true).unwrap();
        }
        assert_eq!(store.list().0.len(), MAX_PINS);
        for i in 0..MAX_CLOSED_PROJECTS + 5 {
            store.collapse(&format!("dir:{i}"), true).unwrap();
        }
        assert_eq!(store.list().1.len(), MAX_CLOSED_PROJECTS);
        let _ = std::fs::remove_file(&path);
    }
}
