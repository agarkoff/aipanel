//! Состояние ходов ленты: какие ответы агента человек свернул, а какие оставил
//! развёрнутыми. Хранится в общем каталоге памяти панели (`folds.json`), а не в
//! браузере, поэтому состояние одно на все устройства и переживает перезапуск и
//! агента, и сервера. Ключ — `tool:id` сессии, значение — состояния ходов (ключ
//! хода и свёрнут ли он): их присылает панель, а не выводит агент.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use aipanel_proto::{clean_folds, FoldState, MAX_FOLD_SESSIONS};
use serde::{Deserialize, Serialize};

/// Файл состояний ходов в общем каталоге памяти панели.
pub fn path() -> PathBuf {
    crate::util::state_file("folds.json")
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    /// Ключ — `tool:id` сессии.
    #[serde(default)]
    sessions: BTreeMap<String, Folded>,
}

#[derive(Default, Deserialize, Serialize)]
struct Folded {
    /// Ключ хода -> свёрнут ли он. Развёрнутые ходы тоже записаны: человек мог
    /// раскрыть уже свёрнутый, и это его решение.
    #[serde(default)]
    turns: BTreeMap<String, bool>,
    /// Когда список последний раз меняли: по нему вытесняются давние сессии.
    #[serde(default)]
    ts: i64,
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn open() -> Self {
        Self::at(path())
    }

    pub(crate) fn at(path: PathBuf) -> Self {
        Self { path }
    }

    fn read(path: &Path) -> Option<File> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<File>(&text).ok())
    }

    /// Файл читается с диска при каждом обращении: он общий, и его могла
    /// изменить вторая копия агента, пока эта держала своё в памяти.
    fn load(&self) -> File {
        let mut file = Self::read(&self.path).unwrap_or_default();
        file.sessions.retain(|_, f| !f.turns.is_empty());
        file
    }

    /// Состояние ходов сессии; пусто — панель ничего о них не знает.
    pub fn get(&self, session: &str) -> Vec<FoldState> {
        self.load()
            .sessions
            .get(session)
            .map(|f| {
                f.turns
                    .iter()
                    .map(|(id, folded)| FoldState {
                        id: id.clone(),
                        folded: *folded,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Запоминает состояние ходов сессии (пустой список стирает запись).
    /// `ts` — время правки, мс с эпохи Unix.
    pub fn set(&mut self, session: &str, states: Vec<FoldState>, ts: i64) -> Result<(), String> {
        let states = clean_folds(states);
        let mut file = self.load();
        if states.is_empty() {
            if file.sessions.remove(session).is_none() {
                return Ok(());
            }
            return self.save(&file);
        }
        file.sessions.insert(
            session.to_owned(),
            Folded {
                turns: states.into_iter().map(|s| (s.id, s.folded)).collect(),
                ts: ts.max(0),
            },
        );
        // Давно не тронутые сессии вытесняются: панель открывает всё новые, а
        // файл не должен расти бесконечно.
        while file.sessions.len() > MAX_FOLD_SESSIONS {
            let Some(oldest) = file
                .sessions
                .iter()
                .min_by_key(|(_, f)| f.ts)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            file.sessions.remove(&oldest);
        }
        self.save(&file)
    }

    /// Сессию удалили: её свёрнутым ходам больше некуда возвращаться.
    pub fn remove_session(&mut self, session: &str) {
        let mut file = self.load();
        if file.sessions.remove(session).is_some() {
            let _ = self.save(&file);
        }
    }

    fn save(&self, file: &File) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
        // Через временный файл: оборванная запись не оставит половину списков.
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aipanel_proto::MAX_FOLDS;

    /// Своё имя каждому тесту: общий путь двух параллельных тестов означал бы,
    /// что один удаляет файл другого.
    fn tmp(name: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "aipanel-folds-{name}-{}-{n}.json",
            std::process::id()
        ))
    }

    fn state(id: &str, folded: bool) -> FoldState {
        FoldState {
            id: id.into(),
            folded,
        }
    }

    #[test]
    fn keeps_per_session_and_survives_restart() {
        let path = tmp("perm");
        let mut store = Store::at(path.clone());
        assert!(store.get("claude:a").is_empty());
        store
            .set("claude:a", vec![state("a:0", true), state("a:2", false)], 1)
            .unwrap();
        store.set("opencode:b", vec![state("b:1", true)], 2).unwrap();
        // Состояния сессий не смешиваются, развёрнутый ход тоже помнится.
        assert_eq!(store.get("claude:a"), vec![state("a:0", true), state("a:2", false)]);
        assert_eq!(store.get("opencode:b"), vec![state("b:1", true)]);
        // Файл читается заново: состояние переживает перезапуск агента.
        assert_eq!(
            Store::at(path.clone()).get("claude:a"),
            vec![state("a:0", true), state("a:2", false)]
        );
        // Пустой список стирает запись.
        let mut again = Store::at(path.clone());
        again.set("claude:a", Vec::new(), 3).unwrap();
        assert!(Store::at(path.clone()).get("claude:a").is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn removes_session() {
        let path = tmp("remove");
        let mut store = Store::at(path.clone());
        store.set("claude:a", vec![state("a:0", true)], 1).unwrap();
        store.remove_session("claude:a");
        assert!(Store::at(path.clone()).get("claude:a").is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn two_agent_copies_share_folds() {
        let path = tmp("two");
        let mut first = Store::at(path.clone());
        let mut second = Store::at(path.clone());
        first.set("claude:a", vec![state("a:0", true)], 10).unwrap();
        second.set("claude:b", vec![state("b:0", false)], 20).unwrap();
        // Правка второй копии не затёрла первую: перед записью файл перечитан.
        assert_eq!(second.get("claude:a"), vec![state("a:0", true)]);
        assert_eq!(first.get("claude:b"), vec![state("b:0", false)]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn drops_missing_sessions_and_cleans_ids() {
        let path = tmp("caps");
        let mut store = Store::at(path.clone());
        // Мусор из браузера в файл не попадает.
        store
            .set(
                "claude:a",
                vec![
                    state("a:0", true),
                    state("a\t1", true),
                    state("", true),
                    state("a:0", false),
                ],
                1,
            )
            .unwrap();
        assert_eq!(store.get("claude:a"), vec![state("a:0", false)]);
        // Больше, чем помещается, не хранится: вытесняются давние сессии.
        for i in 0..MAX_FOLD_SESSIONS + 5 {
            store
                .set(
                    &format!("claude:{i}"),
                    vec![state(&format!("{i}:0"), true)],
                    i64::try_from(i + 10).unwrap(),
                )
                .unwrap();
        }
        assert!(store.get("claude:a").is_empty());
        let newest = format!("claude:{}", MAX_FOLD_SESSIONS + 4);
        assert_eq!(
            store.get(&newest),
            vec![state(&format!("{}:0", MAX_FOLD_SESSIONS + 4), true)]
        );
        // Список на сессию тоже подрезается.
        let many: Vec<FoldState> = (0..MAX_FOLDS + 3).map(|i| state(&format!("m:{i}"), true)).collect();
        store.set("claude:long", many, 10_000).unwrap();
        assert_eq!(store.get("claude:long").len(), MAX_FOLDS);
        let _ = std::fs::remove_file(&path);
    }
}
