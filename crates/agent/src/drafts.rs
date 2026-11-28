//! Черновики сообщений: недописанный текст, который панель сохраняет на машине
//! агента, а не в браузере. Поэтому черновик один на все устройства — набрали
//! на компьютере, открыли на телефоне и продолжили. Файл `drafts.json` лежит в
//! общем каталоге памяти панели (`~/.aipanel`) и переживает перезапуск и агента,
//! и сервера.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use aipanel_proto::{MAX_DRAFTS, MAX_DRAFT_TEXT};
use serde::{Deserialize, Serialize};

/// Файл черновиков в общем каталоге памяти панели: он один на машину, поэтому
/// черновик, начатый на компьютере, виден на телефоне.
pub fn path() -> PathBuf {
    crate::util::state_dir().join("drafts.json")
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    /// Ключ — `tool:id` сессии.
    #[serde(default)]
    sessions: BTreeMap<String, Draft>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Draft {
    text: String,
    /// Когда черновик последний раз меняли: по нему вытесняются давние.
    #[serde(default)]
    ts: i64,
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    /// Готовит черновики и, если у копии агента с `--home` остался свой файл,
    /// сливает его с общим: более свежая правка побеждает. Битый или
    /// отсутствующий файл — это пустые черновики: из-за него агент не должен
    /// перестать запускаться.
    pub fn open() -> Self {
        let path = path();
        let own = crate::util::aipanel_dir().join("drafts.json");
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

    /// Черновики читаются с диска при каждом обращении: файл общий, и его могла
    /// изменить вторая копия агента, пока эта держала своё в памяти.
    fn load(&self) -> File {
        let mut file = Self::read(&self.path).unwrap_or_default();
        // Пустой черновик в файле — это отсутствие черновика.
        file.sessions.retain(|_, d| !d.text.is_empty());
        file
    }

    /// Текст черновика сессии; пустая строка — черновика нет.
    pub fn get(&self, session: &str) -> String {
        self.load()
            .sessions
            .get(session)
            .map(|d| d.text.clone())
            .unwrap_or_default()
    }

    /// Запоминает черновик сессии (пустой текст стирает его) и сохраняет файл.
    /// `ts` — время правки, мс с эпохи Unix.
    pub fn set(&mut self, session: &str, text: String, ts: i64) -> Result<(), String> {
        let mut file = self.load();
        if text.is_empty() {
            if file.sessions.remove(session).is_none() {
                return Ok(());
            }
            return self.save(&file);
        }
        let text = limit(text);
        file.sessions.insert(
            session.to_owned(),
            Draft {
                text,
                ts: ts.max(0),
            },
        );
        // Давно не тронутые черновики вытесняются: панель открывает всё новые
        // сессии, а файл не должен расти бесконечно.
        while file.sessions.len() > MAX_DRAFTS {
            let Some(oldest) = file
                .sessions
                .iter()
                .min_by_key(|(_, d)| d.ts)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            file.sessions.remove(&oldest);
        }
        self.save(&file)
    }

    /// Сессию удалили: её черновику больше некуда возвращаться.
    pub fn remove_session(&mut self, session: &str) {
        let mut file = self.load();
        if file.sessions.remove(session).is_some() {
            let _ = self.save(&file);
        }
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
        // Через временный файл: оборванная запись не оставит половину черновиков.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Оставляет по каждому черновику более позднюю правку: текст с телефона не
/// должен затирать то, что дописали на компьютере, и наоборот.
fn merge(file: &mut File, theirs: File) {
    for (session, draft) in theirs.sessions {
        if draft.text.is_empty() {
            continue;
        }
        match file.sessions.get(&session) {
            Some(own) if own.ts >= draft.ts => {}
            _ => {
                file.sessions.insert(session, draft);
            }
        }
    }
}

/// Слишком длинный черновик обрезается по символам, а не по байтам, чтобы не
/// разрезать UTF-8.
fn limit(text: String) -> String {
    if text.chars().count() <= MAX_DRAFT_TEXT {
        text
    } else {
        text.chars().take(MAX_DRAFT_TEXT).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Своё имя каждому тесту: общий путь двух параллельных тестов означал бы,
    /// что один удаляет файл другого.
    fn tmp(name: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "aipanel-draft-{name}-{}-{n}.json",
            std::process::id()
        ))
    }

    #[test]
    fn keeps_per_session_and_survives_restart() {
        let path = tmp("perm");
        let mut store = Store::at(path.clone());
        assert_eq!(store.get("claude:a"), "");
        store.set("claude:a", "черновик".into(), 1).unwrap();
        store.set("opencode:b", "другой".into(), 2).unwrap();
        // Черновики сессий не смешиваются.
        assert_eq!(store.get("claude:a"), "черновик");
        assert_eq!(store.get("opencode:b"), "другой");
        // Файл читается заново: черновик переживает перезапуск агента.
        assert_eq!(Store::at(path.clone()).get("claude:a"), "черновик");
        // Пустой текст стирает черновик.
        let mut again = Store::at(path.clone());
        again.set("claude:a", String::new(), 3).unwrap();
        assert_eq!(Store::at(path.clone()).get("claude:a"), "");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn removes_session() {
        let path = tmp("remove");
        let mut store = Store::at(path.clone());
        store.set("claude:a", "текст".into(), 1).unwrap();
        store.remove_session("claude:a");
        assert_eq!(Store::at(path.clone()).get("claude:a"), "");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn two_agent_copies_share_drafts() {
        let path = tmp("two");
        let mut first = Store::at(path.clone());
        let mut second = Store::at(path.clone());
        first.set("claude:a", "с компьютера".into(), 10).unwrap();
        second.set("claude:b", "с телефона".into(), 20).unwrap();
        first.set("claude:c", "ещё".into(), 30).unwrap();
        // Правка второй копии не затёрла первую: перед записью файл перечитан.
        assert_eq!(second.get("claude:a"), "с компьютера");
        assert_eq!(first.get("claude:b"), "с телефона");
        assert_eq!(second.get("claude:c"), "ещё");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn limits_text_and_count() {
        let path = tmp("caps");
        let mut store = Store::at(path.clone());
        let long = "я".repeat(MAX_DRAFT_TEXT + 10);
        store.set("s", long, 1).unwrap();
        assert_eq!(store.get("s").chars().count(), MAX_DRAFT_TEXT);
        // Больше MAX_DRAFTS сессий не хранится: вытесняются те, что правили раньше.
        for i in 0..MAX_DRAFTS + 5 {
            store
                .set(
                    &format!("claude:{i}"),
                    "x".into(),
                    i64::try_from(i + 10).unwrap(),
                )
                .unwrap();
        }
        assert_eq!(store.get("s"), "");
        assert_eq!(store.get(&format!("claude:{}", MAX_DRAFTS + 4)), "x");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn merge_keeps_the_later_edit_of_each_draft() {
        let path = tmp("merge");
        let mut store = Store::at(path.clone());
        store.set("claude:a", "общий".into(), 20).unwrap();
        // У копии с `--home` правка в сессии `a` старше, а в сессии `b` — новая.
        let mut file = store.load();
        merge(
            &mut file,
            File {
                sessions: [
                    (
                        "claude:a".to_string(),
                        Draft {
                            text: "старая".into(),
                            ts: 10,
                        },
                    ),
                    (
                        "claude:b".to_string(),
                        Draft {
                            text: "с телефона".into(),
                            ts: 30,
                        },
                    ),
                ]
                .into(),
            },
        );
        store.save(&file).unwrap();
        assert_eq!(store.get("claude:a"), "общий");
        assert_eq!(store.get("claude:b"), "с телефона");
        let _ = std::fs::remove_file(&path);
    }
}
