//! Параметры окна «Новая сессия»: последний выбранный инструмент, модель каждого
//! инструмента и недавние модели для подсказки. Хранятся в общем каталоге памяти
//! панели (`launch.json`), а не в браузере: список opencode зависит от машины и
//! провайдеров, у Claude Code это алиасы CLI, и на телефоне должно подставляться
//! то же, что на компьютере, — открытой сессии, от которой можно взять
//! инструмент, там обычно нет. Модель запуска берёт и продолжение сессии в другом
//! инструменте: это тот же выбор, что человек видит в окне, а не умолчание
//! инструмента.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use aipanel_proto::MAX_MODEL_RECENTS;
use serde::{Deserialize, Serialize};

/// Файл в общем каталоге памяти панели: он один на машину, поэтому окно запуска
/// открывается с тем же выбором на телефоне и на компьютере.
pub fn path() -> PathBuf {
    crate::util::state_dir().join("launch.json")
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    /// Последний выбранный инструмент: `claude` или `opencode`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    tool: String,
    /// Модель, которой запускали сессии этого инструмента: ключ — инструмент.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    models: BTreeMap<String, String>,
    /// Недавние модели: ключ — инструмент (`claude` или `opencode`), свежие
    /// впереди.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    recents: BTreeMap<String, Vec<String>>,
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    /// Читает параметры запуска из общего каталога и, если у копии агента с
    /// `--home` остался свой файл, сливает его с общим. Битый или отсутствующий —
    /// это пустые недавние: из-за него агент не должен перестать запускаться, а
    /// окно — открываться.
    pub fn open() -> Self {
        let path = path();
        let own = crate::util::aipanel_dir().join("launch.json");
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

    /// Выбор читается с диска при каждом обращении: файл общий, и его могла
    /// изменить вторая копия агента, пока эта держала своё в памяти.
    fn load(&self) -> File {
        Self::read(&self.path).unwrap_or_default()
    }

    /// Недавние модели инструмента, свежие впереди.
    pub fn recents(&self, tool: &str) -> Vec<String> {
        self.load().recents.get(tool).cloned().unwrap_or_default()
    }

    /// Последний выбранный инструмент; пусто — новых сессий ещё не запускали.
    pub fn tool(&self) -> String {
        self.load().tool
    }

    /// Модель, которой последний раз запускали сессию `tool`.
    pub fn model(&self, tool: &str) -> String {
        self.load()
            .models
            .get(tool)
            .cloned()
            .unwrap_or_default()
    }

    /// Модель для новой сессии `tool`: последняя, которой запускали сессию этого
    /// инструмента, а если запусков ещё не было — свежая из недавних (её
    /// выбирали у открытой сессии). Пусто — панель моделей этого инструмента ещё
    /// не видела, и выбор остаётся за самим инструментом.
    ///
    /// Модели хранятся по инструменту, поэтому последняя модель Claude никогда не
    /// уйдёт в opencode: у каждого свой ключ, и подстановка из другого не берётся.
    pub fn model_for_new(&self, tool: &str) -> String {
        let file = self.load();
        if let Some(model) = file.models.get(tool) {
            return model.clone();
        }
        file.recents
            .get(tool)
            .and_then(|list| list.first())
            .cloned()
            .unwrap_or_default()
    }

    /// Запоминает, чем запустили новую сессию: инструмент, его модель и место
    /// модели в недавних. Именно это окно подставит в следующий раз на любом
    /// устройстве. Модель без инструмента смысла не имеет, поэтому не пишется.
    pub fn remember(&mut self, tool: &str, model: &str) -> Result<(), String> {
        if tool.is_empty() {
            return Ok(());
        }
        let mut file = self.load();
        tool.clone_into(&mut file.tool);
        if !model.is_empty() {
            file.models.insert(tool.to_owned(), model.to_owned());
            note_recent(&mut file, tool, model);
        }
        self.save(&file)
    }

    /// Модель использовали, но сессию не запускали — переключили у открытой.
    /// «Так запускали» это не меняет, а в подсказке модель поднимается.
    pub fn note(&mut self, tool: &str, model: &str) -> Result<(), String> {
        if tool.is_empty() || model.is_empty() {
            return Ok(());
        }
        let mut file = self.load();
        note_recent(&mut file, tool, model);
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
        // Через временный файл: оборванная запись не оставит половину файла.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Дописывает выбор второй копии агента: модели и недавние обеих копий — один
/// список, а инструмент остаётся тем, что выбран в общем файле.
fn merge(file: &mut File, theirs: File) {
    if file.tool.is_empty() {
        file.tool = theirs.tool;
    }
    for (tool, model) in theirs.models {
        file.models.entry(tool).or_insert(model);
    }
    for (tool, recents) in theirs.recents {
        let list = file.recents.entry(tool).or_default();
        for model in recents {
            if !list.contains(&model) {
                list.push(model);
            }
        }
        list.truncate(MAX_MODEL_RECENTS);
    }
}

/// Свежая модель встаёт в начало, повтор не дублируется, хвост обрезается:
/// это подсказка, а не история.
fn note_recent(file: &mut File, tool: &str, model: &str) {
    let list = file.recents.entry(tool.to_owned()).or_default();
    list.retain(|v| v != model);
    list.insert(0, model.to_owned());
    list.truncate(MAX_MODEL_RECENTS);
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
            "aipanel-launch-{name}-{}-{n}.json",
            std::process::id()
        ))
    }

    #[test]
    fn empty_when_nothing_launched() {
        let store = Store::at(tmp("empty"));
        assert!(store.recents("opencode").is_empty());
        assert!(store.recents("claude").is_empty());
        assert_eq!(store.tool(), "");
        assert_eq!(store.model("claude"), "");
    }

    #[test]
    fn remembers_tool_and_model_per_tool() {
        let path = tmp("remembers");
        let mut store = Store::at(path.clone());
        store.remember("opencode", "openai/gpt-6").unwrap();
        store.remember("claude", "sonnet").unwrap();
        // Инструмент — последний запущенный, модели — свои у каждого.
        assert_eq!(store.tool(), "claude");
        assert_eq!(store.model("claude"), "sonnet");
        assert_eq!(store.model("opencode"), "openai/gpt-6");
        // Переживает перезапуск агента.
        let again = Store::at(path.clone());
        assert_eq!(
            (again.tool(), again.model("opencode")),
            ("claude".to_string(), "openai/gpt-6".to_string())
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"openai/gpt-6\""), "{text}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn launch_without_model_keeps_previous_one() {
        let path = tmp("no-model");
        let mut store = Store::at(path.clone());
        store.remember("claude", "opus").unwrap();
        store.remember("claude", "").unwrap();
        assert_eq!(store.model("claude"), "opus");
        // Пустой инструмент ничего не меняет.
        store.remember("", "haiku").unwrap();
        assert_eq!(
            (store.tool(), store.model("claude")),
            ("claude".to_string(), "opus".to_string())
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn new_session_model_prefers_launch_and_keeps_tools_apart() {
        let path = tmp("new-model");
        let mut store = Store::at(path.clone());
        store.remember("claude", "sonnet").unwrap();
        store.note("opencode", "openai/gpt-6").unwrap();
        // У opencode запусков не было — берётся свежая из его недавних, а
        // модель Claude в opencode не подставляется.
        assert_eq!(store.model_for_new("opencode"), "openai/gpt-6");
        assert_eq!(store.model_for_new("claude"), "sonnet");
        // Запуск перебивает недавние.
        store.remember("opencode", "openai/gpt-5").unwrap();
        assert_eq!(store.model_for_new("opencode"), "openai/gpt-5");
        // Ни запусков, ни недавних — выбор остаётся за инструментом.
        assert_eq!(store.model_for_new("codex"), "");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn used_model_does_not_change_last_launch() {
        let path = tmp("used");
        let mut store = Store::at(path.clone());
        store.remember("opencode", "openai/gpt-6").unwrap();
        store.note("opencode", "openai/gpt-6-mini").unwrap();
        // Переключение у сессии — подсказка, а не «так запускали».
        assert_eq!(store.model("opencode"), "openai/gpt-6");
        assert_eq!(
            store.recents("opencode"),
            vec!["openai/gpt-6-mini", "openai/gpt-6"]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn fresh_first_without_duplicates() {
        let path = tmp("recents");
        let mut store = Store::at(path.clone());
        store.note("opencode", "openai/gpt-6").unwrap();
        store.note("opencode", "openai/gpt-5").unwrap();
        // Повтор поднимает модель, а не добавляет вторую строку.
        store.note("opencode", "openai/gpt-6").unwrap();
        assert_eq!(
            store.recents("opencode"),
            vec!["openai/gpt-6", "openai/gpt-5"]
        );
        // У каждого инструмента свои недавние.
        assert!(store.recents("claude").is_empty());
        // Переживают перезапуск агента.
        assert_eq!(
            Store::at(path.clone()).recents("opencode"),
            store.recents("opencode")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"openai/gpt-6\""), "{text}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn stops_at_limit() {
        let path = tmp("limit");
        let mut store = Store::at(path.clone());
        for i in 0..MAX_MODEL_RECENTS + 3 {
            store.note("claude", &format!("model-{i}")).unwrap();
        }
        let list = store.recents("claude");
        assert_eq!(list.len(), MAX_MODEL_RECENTS);
        assert_eq!(list[0], format!("model-{}", MAX_MODEL_RECENTS + 2));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn empty_values_change_nothing() {
        let path = tmp("empty-values");
        let mut store = Store::at(path.clone());
        store.note("opencode", "openai/gpt-6").unwrap();
        store.note("", "openai/gpt-5").unwrap();
        store.note("opencode", "").unwrap();
        assert_eq!(store.recents("opencode"), vec!["openai/gpt-6"]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn merge_keeps_models_of_both_copies() {
        let path = tmp("merge");
        let mut store = Store::at(path.clone());
        store.note("claude", "model-a").unwrap();
        // У копии с `--home` свой выбор инструмента и свои недавние модели:
        // общий выбор сильнее, а недавние складываются.
        let mut file = store.load();
        merge(
            &mut file,
            File {
                tool: "opencode".into(),
                models: [("opencode".to_string(), "openai/gpt-6".to_string())].into(),
                recents: [(
                    "claude".to_string(),
                    vec!["model-a".to_string(), "model-b".to_string()],
                )]
                .into(),
            },
        );
        store.save(&file).unwrap();
        assert_eq!(store.recents("claude"), vec!["model-a", "model-b"]);
        assert_eq!(store.model("opencode"), "openai/gpt-6");
        let _ = std::fs::remove_file(&path);
    }
}
