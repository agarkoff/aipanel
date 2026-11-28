//! Место чтения: где остановилась прокрутка списка сессий и ленты каждой
//! сессии. Хранится в общем каталоге памяти панели (`scroll.json`), а не в
//! браузере: тогда сессия открывается там, где её читали, и по ссылке, и после
//! перезапуска панели, и с другого устройства.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use aipanel_proto::{ScrollPos, MAX_SCROLLS};
use serde::{Deserialize, Serialize};

/// Файл в общем каталоге памяти панели: он один на машину, поэтому место чтения
/// одинаково на телефоне и на компьютере.
pub fn path() -> PathBuf {
    crate::util::state_dir().join("scroll.json")
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    /// Место в списке сессий; `ts` — когда его записали.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    list: Option<Saved>,
    /// Ключ — `tool:id` сессии.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sessions: BTreeMap<String, Saved>,
}

/// Положение и время записи. В JSON лежат плоско, рядом с полями `ScrollPos`.
#[derive(Clone, Default, Deserialize, Serialize)]
struct Saved {
    #[serde(flatten)]
    pos: ScrollPos,
    #[serde(default)]
    ts: i64,
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    /// Готовит место чтения и, если у копии агента с `--home` остался свой файл,
    /// сливает его с общим по времени: где читали позже, там и остановились.
    /// Битый или отсутствующий файл — это пустое место чтения: из-за него агент
    /// не должен перестать запускаться, а сессия — открываться.
    pub fn open() -> Self {
        let path = path();
        let own = crate::util::aipanel_dir().join("scroll.json");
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

    /// Место чтения читается с диска при каждом обращении: файл общий, и его
    /// могла изменить вторая копия агента, пока эта держала своё в памяти.
    fn load(&self) -> File {
        Self::read(&self.path).unwrap_or_default()
    }

    /// Место в списке сессий и время его записи.
    pub fn list(&self) -> Option<(ScrollPos, i64)> {
        self.load().list.map(|s| (s.pos, s.ts))
    }

    /// Место чтения ленты сессии; `None` — сессию ещё не читали.
    pub fn session(&self, session: &str) -> Option<ScrollPos> {
        self.load().sessions.get(session).map(|s| s.pos.clone())
    }

    /// Запоминает место в списке и сохраняет файл. Более старое место
    /// игнорируется: его мог прислать агент, который был не в сети, пока список
    /// прокручивали на другом устройстве.
    pub fn set_list(&mut self, pos: ScrollPos, ts: i64) -> Result<(), String> {
        let mut file = self.load();
        if file.list.as_ref().is_some_and(|s| s.ts > ts) {
            return Ok(());
        }
        file.list = Some(Saved { pos, ts });
        self.save(&file)
    }

    /// Запоминает место чтения ленты сессии и сохраняет файл.
    pub fn set_session(&mut self, session: &str, pos: ScrollPos, ts: i64) -> Result<(), String> {
        let mut file = self.load();
        file.sessions.insert(session.to_owned(), Saved { pos, ts });
        // Давно не тронутые места вытесняются: панель открывает всё новые
        // сессии, а файл не должен расти бесконечно.
        while file.sessions.len() > MAX_SCROLLS {
            let Some(oldest) = file
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.ts)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            file.sessions.remove(&oldest);
        }
        self.save(&file)
    }

    /// Сессию удалили: её место чтения больше некуда возвращать.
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
        // Через временный файл: оборванная запись не оставит половину состояния.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Оставляет более позднее место чтения — и у списка, и у каждой сессии.
fn merge(file: &mut File, theirs: File) {
    if let Some(saved) = theirs.list {
        if file.list.as_ref().is_none_or(|own| own.ts <= saved.ts) {
            file.list = Some(saved);
        }
    }
    for (session, saved) in theirs.sessions {
        if file
            .sessions
            .get(&session)
            .is_none_or(|own| own.ts <= saved.ts)
        {
            file.sessions.insert(session, saved);
        }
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
            "aipanel-scroll-{name}-{}-{n}.json",
            std::process::id()
        ))
    }

    fn pos(id: &str, off: f64, top: f64) -> ScrollPos {
        ScrollPos {
            id: id.into(),
            off,
            top,
            end: false,
        }
    }

    #[test]
    fn keeps_places_per_session_and_survives_restart() {
        let path = tmp("sessions");
        let mut store = Store::at(path.clone());
        assert!(store.session("claude:a").is_none());
        store
            .set_session("claude:a", pos("m3", -12.5, 340.0), 1)
            .unwrap();
        store
            .set_session(
                "opencode:b",
                ScrollPos {
                    end: true,
                    ..Default::default()
                },
                2,
            )
            .unwrap();
        // Места сессий не смешиваются и переживают перезапуск агента.
        assert_eq!(store.session("claude:a"), Some(pos("m3", -12.5, 340.0)));
        let again = Store::at(path.clone());
        assert_eq!(again.session("claude:a"), Some(pos("m3", -12.5, 340.0)));
        assert!(again.session("opencode:b").unwrap().end);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn keeps_newer_list_place() {
        let path = tmp("list");
        let mut store = Store::at(path.clone());
        store
            .set_list(pos("row:claude\nclaude:a", 8.0, 120.0), 100)
            .unwrap();
        // Более старое место от агента, который был не в сети, ничего не меняет.
        store.set_list(pos("", 0.0, 0.0), 50).unwrap();
        assert_eq!(Store::at(path.clone()).list().unwrap().1, 100);
        store
            .set_list(pos("row:opencode\nopencode:b", 0.0, 40.0), 200)
            .unwrap();
        let (p, ts) = Store::at(path.clone()).list().unwrap();
        assert_eq!((p.id.as_str(), ts), ("row:opencode\nopencode:b", 200));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn removes_session_and_limits_count() {
        let path = tmp("caps");
        let mut store = Store::at(path.clone());
        store.set_session("claude:a", pos("", 0.0, 1.0), 1).unwrap();
        store.remove_session("claude:a");
        assert!(Store::at(path.clone()).session("claude:a").is_none());
        for i in 0..MAX_SCROLLS + 5 {
            store
                .set_session(
                    &format!("claude:{i}"),
                    pos("", 0.0, i as f64),
                    i64::try_from(i + 10).unwrap(),
                )
                .unwrap();
        }
        assert_eq!(Store::at(path.clone()).session("claude:0"), None);
        assert!(Store::at(path.clone())
            .session(&format!("claude:{}", MAX_SCROLLS + 4))
            .is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn merge_keeps_the_place_read_later() {
        let path = tmp("merge");
        let mut store = Store::at(path.clone());
        store
            .set_session("claude:a", pos("own-a", 0.0, 10.0), 100)
            .unwrap();
        let mut file = store.load();
        merge(
            &mut file,
            File {
                list: Some(Saved {
                    pos: pos("list-copy", 0.0, 5.0),
                    ts: 50,
                }),
                sessions: [
                    (
                        "claude:a".into(),
                        Saved {
                            pos: pos("their-a", 0.0, 99.0),
                            ts: 60,
                        },
                    ),
                    (
                        "claude:b".into(),
                        Saved {
                            pos: pos("their-b", 0.0, 7.0),
                            ts: 60,
                        },
                    ),
                ]
                .into(),
            },
        );
        store.save(&file).unwrap();
        // У списка общего места не было — берём место копии; у сессии `a`
        // позднее место уже в общем файле, и оно остаётся.
        assert_eq!(store.list().unwrap().0.id, "list-copy");
        assert_eq!(store.session("claude:a").unwrap().id, "own-a");
        assert_eq!(store.session("claude:b").unwrap().id, "their-b");
        let _ = std::fs::remove_file(&path);
    }
}
