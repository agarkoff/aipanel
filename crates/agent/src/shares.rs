//! Ссылки на просмотр ленты сессии: сервер не хранит диск, поэтому пары
//! «сессия — хэш токена» лежат у агента (`shares.json` в общем каталоге памяти
//! панели). Сам токен сюда не попадает — только его SHA-256, так что файл
//! состояния не даёт готовой ссылки.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use aipanel_proto::{ShareLink, MAX_SHARE_LINKS};
use serde::{Deserialize, Serialize};

/// Файл ссылок в общем каталоге памяти панели.
pub fn path() -> PathBuf {
    crate::util::aipanel_dir().join("shares.json")
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    /// Ключ сессии `tool:id` -> ссылка на неё.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sessions: BTreeMap<String, ShareLink>,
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

    /// Хэш токена — 64 строчные шестнадцатеричные цифры.
    fn valid_key(key: &str) -> bool {
        key.len() == 64
            && key
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    }

    fn read(path: &Path) -> Option<File> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<File>(&text).ok())
    }

    fn load(&self, now: i64) -> File {
        let mut file = Self::read(&self.path).unwrap_or_default();
        file.sessions.retain(|session, link| {
            Self::valid_key(&link.key)
                && link.session == *session
                && link.expires_at > now
                && session.contains(':')
        });
        file
    }

    /// Живые ссылки для отправки серверу после подключения.
    pub fn list(&self, now: i64) -> Vec<ShareLink> {
        self.load(now).sessions.into_values().collect()
    }

    /// Запомнить ссылку сессии `session`, заменив прежнюю. `expires_at` —
    /// секунды с эпохи Unix.
    pub fn set(
        &mut self,
        session: &str,
        key: &str,
        expires_at: i64,
        now: i64,
    ) -> Result<(), String> {
        if !Self::valid_key(key) || !session.contains(':') || expires_at <= now {
            return Err("некорректная ссылка на просмотр".into());
        }
        let mut file = self.load(now);
        file.sessions.insert(
            session.to_owned(),
            ShareLink {
                key: key.to_owned(),
                session: session.to_owned(),
                expires_at,
            },
        );
        while file.sessions.len() > MAX_SHARE_LINKS {
            let Some(oldest) = file
                .sessions
                .iter()
                .min_by_key(|(_, link)| link.expires_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            file.sessions.remove(&oldest);
        }
        self.save(&file)
    }

    /// Убрать ссылки удалённой сессии.
    pub fn remove_session(&mut self, session: &str) {
        let now = now_secs();
        let mut file = self.load(now);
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
        // Запись временного файла: оборванная запись не оставит битый список.
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

/// Текущее время в секундах с эпохи Unix.
pub fn now_secs() -> i64 {
    crate::util::now_ms() / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "aipanel-shares-{name}-{}-{n}.json",
            std::process::id()
        ))
    }

    fn key(ch: char) -> String {
        std::iter::repeat_n(ch, 64).collect()
    }

    #[test]
    fn keeps_one_per_session_and_survives_restart() {
        let path = tmp("perm");
        let base = now_secs();
        let mut store = Store::at(path.clone());
        store.set("claude:a", &key('a'), base + 1000, base).unwrap();
        store.set("claude:b", &key('b'), base + 1000, base).unwrap();
        // Новая ссылка той же сессии заменяет прежнюю.
        store.set("claude:a", &key('c'), base + 2000, base).unwrap();
        let list = Store::at(path.clone()).list(base);
        assert_eq!(list.len(), 2);
        let a = list.iter().find(|l| l.session == "claude:a").unwrap();
        assert_eq!(a.key, key('c'));
        assert_eq!(a.expires_at, base + 2000);
        // Просроченные не отдаются, удаление сессии убирает её ссылку.
        assert_eq!(Store::at(path.clone()).list(base + 1500).len(), 1);
        let mut again = Store::at(path.clone());
        again.remove_session("claude:b");
        let list = Store::at(path.clone()).list(base);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].session, "claude:a");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rejects_bad_key_and_drops_expired_file_entries() {
        let path = tmp("bad");
        let mut store = Store::at(path.clone());
        assert!(store.set("claude:a", "short", 1000, 10).is_err());
        assert!(store.set("claude:a", &key('a'), 5, 10).is_err());
        store.set("claude:a", &key('a'), 100, 10).unwrap();
        let list = Store::at(path.clone()).list(100);
        assert!(list.is_empty());
        let _ = std::fs::remove_file(&path);
    }
}
