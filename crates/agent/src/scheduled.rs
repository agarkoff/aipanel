//! Отложенные сообщения: человек пишет заранее, а агент отправляет сам — по
//! времени или после конца текущего хода. Файл `scheduled.json` лежит в общем
//! каталоге памяти панели (`~/.aipanel`), поэтому отложки видны всем браузерам и
//! устройствам, а отправляет их агент: он живёт и без открытой панели, тогда как
//! сервер перезапускается и диска не имеет.
//!
//! У машины бывает две копии агента с общей памятью, и обе видят один файл.
//! Чтобы сообщение не ушло дважды, перед отправкой копия ставит на него метку
//! со своим именем (`claim`). Метка живёт [`CLAIM_TTL_MS`]: если копия упала
//! посреди отправки, вторая подхватит сообщение после этого срока.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use aipanel_proto::{ScheduledMessage, MAX_SCHEDULES, MAX_SCHEDULE_TEXT, MAX_SCHEDULE_TOTAL};
use serde::{Deserialize, Serialize};

/// Сколько метка отправки держится за копией агента. Дольше любой отправки,
/// поэтому живая копия не отдаст сообщение второй; упавшая — отпустит его.
pub const CLAIM_TTL_MS: i64 = 5 * 60 * 1000;

/// Паузы перед повторной попыткой после ошибки: первая короткая — сообщение
/// могли отправить в сессию, которая ещё не поднялась после перезапуска агента.
const RETRY_DELAYS: [i64; 8] = [
    10_000, 30_000, 60_000, 120_000, 300_000, 600_000, 900_000, 900_000,
];

/// После стольких неудач сообщение остаётся в списке, но само уже не
/// отправляется: причину видно в панели, и человек решает, повторить или убрать.
const MAX_ATTEMPTS: usize = RETRY_DELAYS.len();

/// Файл отложенных сообщений в общем каталоге памяти панели.
pub fn path() -> PathBuf {
    crate::util::state_dir().join("scheduled.json")
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    #[serde(default)]
    items: Vec<Item>,
}

/// Отложка на диске. Поля `claim`, `attempts` и `next_try` — служебные: панель
/// их не видит (см. [`Item::view`]).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Item {
    pub id: String,
    pub session: String,
    pub text: String,
    #[serde(default)]
    pub after_turn: bool,
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub created: i64,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub attempts: usize,
    /// Раньше этого времени не пытаться отправить, мс с эпохи Unix.
    #[serde(default)]
    pub next_try: i64,
    /// Копия агента, которая сейчас отправляет сообщение.
    #[serde(default)]
    pub claim: String,
    #[serde(default)]
    pub claim_at: i64,
}

impl Item {
    fn view(&self) -> ScheduledMessage {
        ScheduledMessage {
            id: self.id.clone(),
            session: self.session.clone(),
            text: self.text.clone(),
            after_turn: self.after_turn,
            at: self.at,
            created: self.created,
            error: self.error.clone(),
        }
    }
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn open() -> Self {
        Self { path: path() }
    }

    #[cfg(test)]
    fn at(path: PathBuf) -> Self {
        Self { path }
    }

    // Отдельный постоянный файл: scheduled.json заменяется при записи. Удалять
    // lock-файл нельзя, иначе процессы заблокируют разные файлы.
    fn lock_file(&self) -> Result<std::fs::File, String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let path = self.path.with_extension("json.lock");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        fs2::FileExt::lock_exclusive(&file).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(file)
    }

    fn read(path: &Path) -> Option<File> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<File>(&text).ok())
    }

    /// Файл читается с диска при каждом обращении: память панели на машине
    /// общая, и её могла изменить вторая копия агента.
    fn load(&self) -> File {
        let mut file = Self::read(&self.path).unwrap_or_default();
        // Пустой текст — это уже не сообщение.
        file.items.retain(|i| !i.text.is_empty());
        file
    }

    /// Отложенные сообщения сессии в порядке показа: сначала ожидающие конца
    /// хода (они пойдут раньше), затем по времени.
    pub fn list(&self, session: &str) -> Vec<ScheduledMessage> {
        let mut items: Vec<Item> = self
            .load()
            .items
            .into_iter()
            .filter(|i| i.session == session)
            .collect();
        sort(&mut items);
        items.iter().map(Item::view).collect()
    }

    /// Все отложки — для планировщика: он сам решает, что уже пора отправлять.
    pub fn snapshot(&self) -> Vec<Item> {
        let mut items = self.load().items;
        sort(&mut items);
        items
    }

    /// Добавляет отложку и возвращает её в том виде, в каком её увидит панель.
    pub fn add(
        &mut self,
        session: &str,
        text: String,
        after_turn: bool,
        at: i64,
        now: i64,
    ) -> Result<ScheduledMessage, String> {
        if text.trim().is_empty() {
            return Err("пустое сообщение".into());
        }
        if text.chars().count() > MAX_SCHEDULE_TEXT {
            return Err(format!(
                "сообщение длиннее {MAX_SCHEDULE_TEXT} символов"
            ));
        }
        let _guard = self.lock_file()?;
        let mut file = self.load();
        let here = file.items.iter().filter(|i| i.session == session).count();
        if here >= MAX_SCHEDULES {
            return Err(format!(
                "в этой сессии уже {MAX_SCHEDULES} отложенных сообщений"
            ));
        }
        if file.items.len() >= MAX_SCHEDULE_TOTAL {
            return Err("слишком много отложенных сообщений".into());
        }
        let item = Item {
            id: new_id(now),
            session: session.to_owned(),
            text,
            after_turn,
            at: if after_turn { 0 } else { at.max(0) },
            created: now,
            error: String::new(),
            attempts: 0,
            next_try: 0,
            claim: String::new(),
            claim_at: 0,
        };
        let view = item.view();
        file.items.push(item);
        self.save(&file)?;
        Ok(view)
    }

    /// Убирает отложку. Отправляемую прямо сейчас убрать нельзя: сообщение уже
    /// уходит в сессию, и «отмена» была бы ложью.
    pub fn remove(&mut self, session: &str, id: &str, now: i64) -> Result<(), String> {
        let _guard = self.lock_file()?;
        let mut file = self.load();
        let Some(pos) = file
            .items
            .iter()
            .position(|i| i.id == id && i.session == session)
        else {
            return Err("отложенное сообщение не найдено".into());
        };
        let item = &file.items[pos];
        if busy(item, now) {
            return Err("сообщение уже отправляется".into());
        }
        file.items.remove(pos);
        self.save(&file)
    }

    /// Сессию удалили: её отложки отправлять больше некуда, а в панели их уже не
    /// открыть — календарик живёт в сессии. `true` — что-то удалено.
    pub fn remove_session(&mut self, session: &str) -> bool {
        let Ok(_guard) = self.lock_file() else {
            return false;
        };
        let mut file = self.load();
        let before = file.items.len();
        file.items.retain(|i| i.session != session);
        if file.items.len() == before {
            return false;
        }
        self.save(&file).is_ok()
    }

    /// Забирает отложку на отправку, если время пришло и её не забрала другая
    /// копия агента. `after_turn` проверяет планировщик по состоянию сессии.
    pub fn claim(&mut self, id: &str, token: &str, now: i64) -> Option<Item> {
        self.take(id, token, now, false)
    }

    /// Забирает отложку для отправки сейчас, не глядя на время и прошлые ошибки.
    pub fn force_claim(&mut self, id: &str, token: &str, now: i64) -> Option<Item> {
        self.take(id, token, now, true)
    }

    fn take(&mut self, id: &str, token: &str, now: i64, force: bool) -> Option<Item> {
        let _guard = self.lock_file().ok()?;
        let mut file = self.load();
        let item = file.items.iter_mut().find(|i| i.id == id)?;
        if busy(item, now) {
            return None;
        }
        if !force && (item.next_try > now || (!item.after_turn && item.at > now)) {
            return None;
        }
        if force {
            item.error.clear();
            item.attempts = 0;
            item.next_try = 0;
        }
        token.clone_into(&mut item.claim);
        item.claim_at = now;
        let out = item.clone();
        self.save(&file).ok()?;
        Some(out)
    }

    /// Отправка не удалась: возвращает отложку в список с причиной и паузой до
    /// следующей попытки. После [`MAX_ATTEMPTS`] сам агент её уже не трогает.
    pub fn release(&mut self, id: &str, token: &str, error: &str, now: i64) {
        let Ok(_guard) = self.lock_file() else {
            return;
        };
        let mut file = self.load();
        let Some(item) = file
            .items
            .iter_mut()
            .find(|i| i.id == id && i.claim == token)
        else {
            return;
        };
        item.claim.clear();
        item.claim_at = 0;
        item.error = error.chars().take(500).collect();
        item.attempts = item.attempts.saturating_add(1);
        item.next_try = if item.attempts >= MAX_ATTEMPTS {
            i64::MAX
        } else {
            now + RETRY_DELAYS[item.attempts - 1]
        };
        let _ = self.save(&file);
    }

    /// Сообщение ушло: убирает его из файла. Метка сверяется, чтобы опоздавшая
    /// копия не убрала чужую отложку.
    pub fn finish(&mut self, id: &str, token: &str) {
        let Ok(_guard) = self.lock_file() else {
            return;
        };
        let mut file = self.load();
        let before = file.items.len();
        file.items.retain(|i| !(i.id == id && i.claim == token));
        if file.items.len() != before {
            let _ = self.save(&file);
        }
    }

    fn save(&self, file: &File) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
        // Через временный файл: оборванная запись не оставит половину списка.
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

/// Метка отправки ещё действует: сообщение забрала живая копия агента.
fn busy(item: &Item, now: i64) -> bool {
    !item.claim.is_empty() && item.claim_at + CLAIM_TTL_MS > now
}

/// Порядок показа и отправки: сначала ждущие конца хода, затем по времени.
fn sort(items: &mut [Item]) {
    items.sort_by(|a, b| {
        b.after_turn
            .cmp(&a.after_turn)
            .then_with(|| a.at.cmp(&b.at))
            .then_with(|| a.created.cmp(&b.created))
    });
}

/// Идентификатор отложки: его проверяет сервер как безопасный, поэтому только
/// цифры, буквы и дефисы. Время и номер процесса не дают совпасть двум копиям.
fn new_id(now: i64) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("s{now:x}-{n:x}-{}", std::process::id())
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
            "aipanel-scheduled-{name}-{}-{n}.json",
            std::process::id()
        ))
    }

    fn add(store: &mut Store, session: &str, text: &str, after_turn: bool, at: i64) {
        store.add(session, text.into(), after_turn, at, 1).unwrap();
    }

    #[test]
    fn keeps_per_session_and_survives_restart() {
        let path = tmp("perm");
        let mut store = Store::at(path.clone());
        add(&mut store, "claude:a", "раз", false, 100);
        add(&mut store, "opencode:b", "два", false, 200);
        assert_eq!(store.list("claude:a").len(), 1);
        assert_eq!(store.list("opencode:b").len(), 1);
        // Файл читается заново: отложка переживает перезапуск агента.
        let again = Store::at(path.clone());
        assert_eq!(again.list("claude:a")[0].text, "раз");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn turn_messages_come_first_then_time_order() {
        let path = tmp("order");
        let mut store = Store::at(path.clone());
        add(&mut store, "s", "позже", false, 300);
        add(&mut store, "s", "после хода", true, 0);
        add(&mut store, "s", "раньше", false, 100);
        let items = store.list("s");
        let got: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(got, ["после хода", "раньше", "позже"]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn claim_waits_for_time_and_one_copy_only() {
        let path = tmp("claim");
        let mut store = Store::at(path.clone());
        let item = store.add("s", "текст".into(), false, 1000, 0).unwrap();
        // Время ещё не пришло.
        assert!(store.claim(&item.id, "a", 999).is_none());
        // Забрала одна копия — вторая не трогает.
        assert!(store.claim(&item.id, "a", 1000).is_some());
        assert!(store.claim(&item.id, "b", 1000).is_none());
        // Метка протухла — сообщение можно подхватить (копия упала).
        let late = 1000 + CLAIM_TTL_MS + 1;
        assert!(store.claim(&item.id, "b", late).is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn turn_claim_ignores_time() {
        let path = tmp("turn");
        let mut store = Store::at(path.clone());
        let item = store.add("s", "текст".into(), true, 0, 0).unwrap();
        assert!(store.claim(&item.id, "a", 0).is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn failed_send_backs_off_and_finishes() {
        let path = tmp("retry");
        let mut store = Store::at(path.clone());
        let item = store.add("s", "текст".into(), false, 0, 0).unwrap();
        assert!(store.claim(&item.id, "a", 0).is_some());
        store.release(&item.id, "a", "нет сессии", 0);
        let view = &store.list("s")[0];
        assert_eq!(view.error, "нет сессии");
        // Сразу повторно не забирается: пауза после ошибки.
        assert!(store.claim(&item.id, "a", 1).is_none());
        assert!(store.claim(&item.id, "a", RETRY_DELAYS[0]).is_some());
        store.finish(&item.id, "a");
        assert!(store.list("s").is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn send_now_resets_attempts() {
        let path = tmp("now");
        let mut store = Store::at(path.clone());
        let item = store.add("s", "текст".into(), false, 0, 0).unwrap();
        let mut now = 0;
        for _ in 0..MAX_ATTEMPTS {
            assert!(store.claim(&item.id, "a", now).is_some());
            store.release(&item.id, "a", "ошибка", now);
            // Двигаем время дальше самой длинной паузы, чтобы следующая попытка прошла.
            now += RETRY_DELAYS[MAX_ATTEMPTS - 1];
        }
        // После предела сообщение само не отправляется.
        assert!(store.claim(&item.id, "a", i64::MAX - 1).is_none());
        // «Отправить сейчас» сбрасывает и ошибку, и счётчик попыток.
        assert!(store.force_claim(&item.id, "b", 5).is_some());
        assert_eq!(store.list("s")[0].error, "");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn claimed_message_is_not_removed() {
        let path = tmp("remove");
        let mut store = Store::at(path.clone());
        let item = store.add("s", "текст".into(), false, 0, 0).unwrap();
        assert!(store.claim(&item.id, "a", 0).is_some());
        assert!(store.remove("s", &item.id, 0).is_err());
        // Метка протухла — убрать можно.
        assert!(store.remove("s", &item.id, CLAIM_TTL_MS + 1).is_ok());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn removing_session_takes_its_schedules() {
        let path = tmp("session");
        let mut store = Store::at(path.clone());
        add(&mut store, "claude:a", "раз", false, 100);
        add(&mut store, "claude:b", "два", false, 200);
        assert!(store.remove_session("claude:a"));
        assert!(store.list("claude:a").is_empty());
        assert_eq!(store.list("claude:b").len(), 1);
        // Повторное удаление ничего не находит и не трогает чужое.
        assert!(!store.remove_session("claude:a"));
        assert_eq!(store.list("claude:b")[0].text, "два");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn caps_count_and_text() {
        let path = tmp("caps");
        let mut store = Store::at(path.clone());
        for i in 0..MAX_SCHEDULES {
            add(&mut store, "s", &format!("{i}"), false, 0);
        }
        assert!(store.add("s", "лишнее".into(), false, 0, 0).is_err());
        // Другая сессия не упирается в предел первой.
        assert!(store.add("other", "можно".into(), false, 0, 0).is_ok());
        let long = "я".repeat(MAX_SCHEDULE_TEXT + 10);
        assert!(store.add("long", long, false, 0, 0).is_err());
        let _ = std::fs::remove_file(&path);
    }
}
