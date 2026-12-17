//! Общий интерфейс инструмента: агент и панель работают с сессией, не зная,
//! чья она — Claude Code или opencode. Каждый инструмент реализует трейт у себя,
//! поэтому третий добавляется одной строкой в сборке бэкендов (`run`).
//!
//! Методы возвращают `Fut`, а не `async fn`: трейт должен быть пригоден для
//! `dyn Backend`, а асинхронный метод в трейте объектным не является. Работы
//! это не добавляет — команда из панели и так идёт через `await`.

use std::{future::Future, pin::Pin};

use aipanel_proto::{AgentMsg, Command, Item, Limits, ModelInfo, SearchHit, SessionInfo};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

/// Будущее метода инструмента. Живёт не дольше аргументов.
pub type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait Backend: Send + Sync {
    /// Имя инструмента в ключе сессии (`tool:id`) и в `agent.toml`.
    fn tool(&self) -> &'static str;
    /// Включён ли инструмент в `agent.toml`.
    fn enabled(&self) -> bool;
    /// Установлен ли инструмент на этой машине: его программа найдена.
    fn installed(&self) -> bool;
    /// Доступен ли инструмент панели: включён и установлен.
    fn available(&self) -> bool {
        self.enabled() && self.installed()
    }

    /// Сессии этой машины для списка в панели.
    fn scan(&self) -> Fut<'_, Vec<SessionInfo>>;
    /// Остаток лимитов подписки, если инструмент умеет его узнавать.
    fn limits(&self) -> Fut<'_, Option<Limits>>;

    /// Следит за лентой сессии, пока задачу наблюдения не отменят. `page` —
    /// сколько сообщений просить для первой страницы (`0` — обычная): телефон
    /// просит меньше, чтобы лента открывалась быстрее.
    fn watch(
        &self,
        key: String,
        id: String,
        page: usize,
        out: UnboundedSender<AgentMsg>,
    ) -> Fut<'_, ()>;
    /// Следит за лентой подагента `sub` сессии `id`; `key` — ключ сессии.
    fn watch_sub(
        &self,
        key: String,
        id: String,
        sub: String,
        out: UnboundedSender<AgentMsg>,
    ) -> Fut<'_, ()>;
    /// Страница ранних сообщений; `more` — остались ли ещё более старые.
    /// `page` — сколько сообщений просить (`0` — обычная страница).
    fn older<'a>(
        &'a self,
        id: &'a str,
        page: usize,
    ) -> Fut<'a, Result<(Vec<Item>, bool), String>>;
    /// Сообщение в сессию. `Some` возвращает элемент, который панель показывает
    /// сразу: opencode принимает сообщение в очередь, и в ленте оно появится
    /// только после текущего ответа.
    fn send<'a>(
        &'a self,
        id: &'a str,
        text: &'a str,
        out: &'a UnboundedSender<AgentMsg>,
    ) -> Fut<'a, Result<Option<Item>, String>>;
    fn commands<'a>(&'a self, id: &'a str) -> Fut<'a, Vec<Command>>;
    fn models<'a>(&'a self, id: &'a str) -> Fut<'a, Vec<ModelInfo>>;
    /// Найти `query` в тексте всех сессий этого инструмента. Совпадения идут
    /// от новых к старым; `Err` — инструмент не смог искать вовсе.
    fn search<'a>(&'a self, query: &'a str) -> Fut<'a, Result<Vec<SearchHit>, String>>;
    /// Отменить прежний поиск: его результаты опоздали, а новый запрос важнее.
    fn cancel_search(&self) {}
    /// Модели для окна новой сессии: сессии ещё нет, но каталог уже известен.
    fn launch_models<'a>(&'a self, cwd: &'a str) -> Fut<'a, Vec<ModelInfo>>;
    fn set_model<'a>(
        &'a self,
        id: &'a str,
        provider: &'a str,
        model: &'a str,
    ) -> Fut<'a, Result<(), String>>;
    fn interrupt<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(), String>>;
    fn rename<'a>(&'a self, id: &'a str, title: &'a str) -> Fut<'a, Result<(), String>>;
    /// Короткое название копии по выделенному тексту: его придумывает модель
    /// инструмента. `Err` — инструмент так не умеет или модель недоступна; тогда
    /// остаётся название из самого текста.
    fn title<'a>(&'a self, _text: &'a str) -> Fut<'a, Result<String, String>> {
        Box::pin(async { Err("название через модель не поддерживается".into()) })
    }
    /// Переместить сессию в каталог `cwd`: сменить её проект. Умеют не все
    /// инструменты: у Claude Code транскрипт привязан к каталогу проекта.
    fn move_to<'a>(&'a self, id: &'a str, cwd: &'a str) -> Fut<'a, Result<(), String>>;
    fn delete<'a>(&'a self, id: &'a str, close: bool) -> Fut<'a, Result<(), String>>;
    fn close<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(), String>>;
    fn start<'a>(&'a self, cwd: &'a str, model: &'a str)
        -> Fut<'a, Result<Option<String>, String>>;
    fn start_with_prompt<'a>(
        &'a self,
        cwd: &'a str,
        prompt: Option<&'a str>,
        model: &'a str,
    ) -> Fut<'a, Result<Option<String>, String>>;
    /// Каталог и выжимка из переписки: с ними сессия продолжается в другом инструменте.
    fn handoff_source<'a>(&'a self, id: &'a str) -> Fut<'a, Result<(String, String), String>>;
    /// Копия сессии: ключ новой сессии (`tool:id`). `until` — id элемента ленты,
    /// по который включительно нужна переписка; пусто — вся переписка. `Err` —
    /// инструмент не умеет копировать или копия не удалась.
    fn spawn<'a>(
        &'a self,
        id: &'a str,
        until: Option<&'a str>,
    ) -> Fut<'a, Result<Option<String>, String>>;
    /// Ответ на запрос инструмента: разрешение, форма или её отмена.
    #[allow(clippy::too_many_arguments)]
    fn reply_prompt<'a>(
        &'a self,
        id: &'a str,
        prompt: &'a str,
        kind: &'a str,
        decision: &'a str,
        answer: &'a Value,
        message: &'a str,
        cancel: bool,
    ) -> Fut<'a, Result<(), String>>;
    /// Убирает сообщение из очереди, пока оно не отправлено.
    fn cancel_queued<'a>(&'a self, id: &'a str, queue: &'a str) -> Fut<'a, Result<(), String>>;
    /// Сообщение принято в очередь: панель показывает его, не дожидаясь ленты.
    fn note_optimistic(&self, _id: &str, _item: &str) {}
}
