//! Протокол между агентом и сервером панели (JSON поверх WebSocket).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Описание одной сессии Claude Code, opencode, Codex или DSH.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// Уникальный ключ в пределах агента: `claude:<id>`, `opencode:<id>`, `codex:<id>` или `dsh:<id>`.
    pub key: String,
    /// `claude`, `opencode`, `codex` или `dsh`.
    pub tool: String,
    pub title: String,
    pub cwd: String,
    /// `busy`, `idle`, `waiting`, `stopped` и т.п.
    pub status: String,
    /// Сессия сейчас открыта (есть живой процесс или сервис).
    pub live: bool,
    /// Время последнего изменения, мс с эпохи Unix.
    pub updated_at: i64,
    /// Как будет доставлено сообщение: `console`, `headless`, `api`, `none`.
    pub delivery: String,
    /// Модель последнего ответа (`claude-opus-…`, `anthropic/claude-sonnet-…`); пусто, если неизвестна.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// Токены текущего хода по данным транскрипта; нет, если их нечем подтвердить.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnUsage>,
    /// Токены сессии за всё время; нет, если их нечем подтвердить — ответов ещё
    /// не было или транскрипт прочитан не до конца.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<TotalUsage>,
    /// Git-репозиторий, в котором лежит `cwd`; нет — обычный каталог.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<RepoInfo>,
    /// Сессия, из которой сделана эта копия (`tool:id`); нет — обычная сессия.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Когда сделана копия, мс с эпохи Unix: всё, что записано в её переписке
    /// раньше, — скопированная история, новее — уже свой разговор. Панель по
    /// этой отметке рисует границу в ленте. Нет у обычной сессии.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_at: Option<i64>,
}

/// Репозиторий каталога сессии. Панель показывает его вместо пути: worktree
/// (`.claude/worktrees/…`, `~/.local/share/opencode/worktree/…`) иначе выглядит
/// как посторонний каталог.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
// Поля — зеркало `git status`: работа, отсоединённый HEAD, пустой репозиторий,
// незакоммиченное и замок индекса. Собирать их в перечисление пришлось бы
// вместе с `state`, а панели они нужны порознь.
#[allow(clippy::struct_excessive_bools)]
pub struct RepoInfo {
    /// Короткое имя: последний сегмент адреса `origin`, без него — имя основного каталога.
    pub name: String,
    /// Адрес `origin` без схемы, логина и `.git`: `git.example.ru/owner/repo`. Пусто, если удалённого нет.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// Ветка; у отсоединённого HEAD — короткий хеш.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// Каталог — дополнительный worktree, а не основная рабочая копия.
    #[serde(default, skip_serializing_if = "is_false")]
    pub worktree: bool,
    /// Основная рабочая копия репозитория.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub root: String,
    /// Свои коммиты, которых нет на upstream. 0 — стрелка не рисуется.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub ahead: u32,
    /// Коммиты upstream, которых нет у нас. 0 — стрелка не рисуется.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub behind: u32,
    /// Upstream ветки: `origin/main`. Пусто — upstream не настроен.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub upstream: String,
    /// В рабочей копии есть незакоммиченные изменения.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dirty: bool,
    /// HEAD отсоединён: ветки нет, сравнивать не с чем.
    #[serde(default, skip_serializing_if = "is_false")]
    pub detached: bool,
    /// В репозитории ещё нет ни одного коммита.
    #[serde(default, skip_serializing_if = "is_false")]
    pub empty: bool,
    /// Идущая операция git: `merge`, `rebase`, `cherry-pick` или `revert`. Пусто —
    /// репозиторий в обычном состоянии.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
    /// В `.git` лежит `index.lock`: операцию не начать, пока её не отпустят.
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    /// Когда состояние снято, мс с эпохи Unix: по нему панель считает
    /// «обновлено N назад». 0 — ещё не считали.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub checked_at: i64,
}

/// Что сделать с веткой в её удалённой копией (`ServerMsg::GitSync`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitSyncAction {
    /// Обновить удалённые ссылки, не трогая рабочую копию.
    Fetch,
    /// Подтянуть, только если это fast-forward.
    PullFf,
    /// Подтянуть с перебазированием своих коммитов.
    PullRebase,
    /// Подтянуть слиянием.
    PullMerge,
    /// Отправить свои коммиты; без upstream — первым `push -u origin HEAD`.
    Push,
}

/// Что транскрипт сообщает о текущем ходе: от последнего запроса пользователя
/// до конца записанного. Только записанное, без оценок: часть ещё не дописанного
/// ответа сюда не попадает.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnUsage {
    /// Время запроса пользователя, мс с эпохи Unix.
    pub started_at: i64,
    /// Контекст последнего ответа: входные токены вместе с кешем; 0 — ответов ещё нет.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub input: u64,
    /// Выходные токены всех ответов хода; 0 — ответов ещё нет.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub output: u64,
}

/// Токены сессии за всё время — сумма по всем её запросам. У Claude Code это
/// все ответы её транскрипта, у opencode — счётчики сессии. Токены подагентов не
/// входят: у каждого из них свой счёт.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TotalUsage {
    /// Сумма входных токенов всех запросов вместе с кешем.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub input: u64,
    /// Сумма выходных токенов всех ответов.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub output: u64,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

/// Элемент ленты сессии. Элемент с уже известным `id` заменяет прежний.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    /// мс с эпохи Unix, 0 если неизвестно.
    pub ts: i64,
    /// `user`, `assistant`, `system`.
    pub role: String,
    /// `text`, `thinking`, `tool_use`, `tool_result`, `diff`, `error`,
    /// `subagent` (карточка вызова подагента) и `subagent_result` (его итог);
    /// `cwd` — сессия перешла в другой каталог (`text` — новый путь).
    pub kind: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Подагент, к которому относится элемент: карточка его вызова
    /// (`kind = "subagent"`) и его итог (`kind = "subagent_result"`). По нему
    /// панель открывает ленту подагента. Пусто, если связь неизвестна.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub: Option<String>,
    /// Элемент, за которым этот стоит в ленте. Место нужно элементу, который
    /// пришёл в опрос позже следующего за ним: поток opencode мог начаться
    /// посреди ответа, и его размышление приходит одним куском уже после текста.
    /// Панель ставит такой элемент за названным, а не в конец ленты. Пусто —
    /// место неизвестно, элемент дописывается в конец.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// Сообщение сессии, в котором нашёлся текст поиска. По `item` панель открывает
/// сессию на найденном сообщении.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    /// Ключ сессии `tool:id`.
    pub session: String,
    /// id элемента ленты: по нему панель переходит к сообщению.
    pub item: String,
    /// мс с эпохи Unix, 0 если неизвестно.
    pub ts: i64,
    /// `user`, `assistant` или `system`.
    pub role: String,
    /// `text`, `thinking`, `tool_use`, `tool_result`, `diff` и т.п.
    pub kind: String,
    /// Кусок текста вокруг совпадения.
    pub text: String,
}

/// Наибольшая длина поискового запроса в символах.
pub const MAX_SEARCH_QUERY: usize = 200;

/// Сколько совпадений агент присылает на один запрос: в списке видны последние.
pub const MAX_SEARCH_HITS: usize = 100;

/// Наибольшая длина куска сообщения в результате поиска.
pub const MAX_SEARCH_TEXT: usize = 300;

/// Остаток одного окна лимита подписки (сессия, неделя, месяц).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Meter {
    /// Подпись окна для панели: `5 ч`, `неделя`, `месяц`, `Fable`.
    pub label: String,
    /// Сколько процентов лимита ещё доступно, 0–100.
    pub left: u8,
    /// Время сброса, мс с эпохи Unix; 0 — неизвестно.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub resets_at: i64,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Лимиты подписки, которые агент проверяет на своей машине.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    /// `claude`, `opencode` или `codex`.
    pub tool: String,
    /// Заголовок для панели: `Claude Code`, `OpenCode Go` или `Codex`.
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meters: Vec<Meter>,
    /// Когда лимиты проверены последний раз, мс с эпохи Unix.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub updated_at: i64,
}

/// Команда, которую принимает сессия (`/init`, `/clear`). Панель показывает их
/// списком, когда в поле ввода набирают `/`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Command {
    /// Имя без слэша: `init`, `review`, `rea:trace_crash`.
    pub name: String,
    /// Что делает команда; пусто, если инструмент не сообщил описание.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Загружается упоминанием `@имя`, а не слэшем: так opencode принимает
    /// навыки, и панель подставляет его иначе.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mention: bool,
}

/// Каталог в дереве выбора папки: имя для показа и полный путь на машине агента.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    /// Подкаталогов, которые дерево показало бы, нет: треугольник раскрытия
    /// такому каталогу не нужен. Поле необязательное: без него считаем, что
    /// подкаталоги есть, и прячем треугольник только после раскрытия.
    #[serde(default, skip_serializing_if = "is_false")]
    pub empty: bool,
}

/// Файл или папка в дереве проекта открытой сессии. Путь относительный: агент
/// считает его от каталога сессии и не выпускает за его пределы, поэтому в
/// сообщении нет ни диска, ни домашнего каталога.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    /// Путь от каталога сессии, разделитель — `/`.
    pub path: String,
    /// Папка (раскрывается) или файл (открывается вкладкой).
    pub dir: bool,
    /// Размер файла в байтах; у папки — 0.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub size: u64,
    /// Ключ системного значка: `dir`, `file` или `ext:<расширение>`. Сам
    /// значок приходит отдельно (`FileIcons`) и кешируется, поэтому в каждом
    /// списке каталога едет только ключ.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// У папки внутри ничего нет: раскрывать нечего, треугольник не нужен.
    /// Поле необязательное: без него считаем, что внутри что-то есть, и прячем
    /// треугольник только после раскрытия.
    #[serde(default, skip_serializing_if = "is_false")]
    pub empty: bool,
}

/// Системный значок файла или папки, который агент отдал по ключу.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileIcon {
    /// Ключ из `FileEntry::icon`.
    pub key: String,
    /// PNG в base64.
    pub data: String,
}

/// Ширина правой панели файлов, запомненная для одной сессии.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesSessionWidth {
    pub session: String,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub width: u32,
}

/// Состояние правой панели файлов проекта: открыта ли она, закреплена ли и
/// какая ширина у каждой сессии. Хранится у агента (`files.json`), поэтому
/// панель стоит одинаково во всех браузерах и на всех устройствах и переживает
/// перезапуск.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesState {
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub pinned: bool,
    /// Ширина панели по сессиям: у каждой своя.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widths: Vec<FilesSessionWidth>,
}

/// Один коммит истории репозитория сессии — строка нижней панели Git, как в
/// окне Git в IDEA.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommitInfo {
    /// Полный хеш: по нему панель узнаёт коммит, не сверяя тему.
    pub hash: String,
    /// Короткий хеш для показа: `9f442cd`.
    pub short: String,
    /// Первая строка сообщения коммита.
    pub subject: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author: String,
    /// Время коммита в миллисекундах с Unix.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ts: i64,
    /// Ветки, указывающие ровно на коммит (`master`, `origin/master`); в панели
    /// они стоят простыми именами, а не овальными метками. `HEAD -> master`
    /// приходит как `master`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    /// Теги на коммите (`v1.2`): их панель рисует овальными метками, чтобы не
    /// путать с ветками.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Родители коммита (полные хеши): по ним панель рисует граф. У корневого
    /// коммита пусто, у merge-коммита — два и больше.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
    /// Строка из тела сообщения, в которой нашёлся поиск, если в теме её нет:
    /// по ней видно, почему коммит попал в выдачу. Пусто — совпадение в теме
    /// или поиска нет.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub snippet: String,
}

/// Ветка репозитория сессии — пункт списка в панели файлов. `hash` — кончик
/// ветки: файлы из неё читаются как файлы этого коммита.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BranchInfo {
    pub name: String,
    pub hash: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub remote: bool,
}

/// Объявление символа в коде — куда ведёт клик по имени: файл, строка и род
/// (функция, класс, переменная…). Путь относительный, с прямыми слешами.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DefinitionInfo {
    pub path: String,
    /// Строка объявления, с единицы.
    pub line: u32,
    /// Столбец имени, с единицы.
    pub column: u32,
    pub name: String,
    /// Род объявления: `function`, `class`, `variable`, `parameter`, …
    pub kind: String,
    /// Файл изменён в этом коммите: при переходе из диффа его надо открыть
    /// патчем, а не полным файлом.
    #[serde(default, skip_serializing_if = "is_false")]
    pub changed: bool,
}

/// Использование символа в коде — строка панели результатов поиска. Путь
/// относительный, с прямыми слешами; `text` — строка исходника, где встретилось
/// имя, без отступов по краям.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageInfo {
    pub path: String,
    /// Строка использования, с единицы.
    pub line: u32,
    /// Столбец имени, с единицы (байты UTF-8).
    pub column: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Это место объявления символа, а не обращение к нему.
    #[serde(default, skip_serializing_if = "is_false")]
    pub definition: bool,
    /// Файл изменён в этом коммите: при переходе из диффа его надо открыть
    /// патчем, а не полным файлом.
    #[serde(default, skip_serializing_if = "is_false")]
    pub changed: bool,
}

/// Изменённый файл коммита — строка списка файлов в панели информации о коммите.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommitFile {
    /// Путь файла после переименования (у остальных — сам путь).
    pub path: String,
    /// Прежний путь у переименования или копии; у остальных пусто.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub orig: String,
    /// Статус git одной буквой: `A` — добавлен, `M` — изменён, `D` — удалён,
    /// `R` — переименован, `C` — скопирован, `T` — сменился тип, `U` — конфликт.
    pub status: String,
    /// Добавленные строки; у двоичного файла — 0.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub additions: u64,
    /// Удалённые строки; у двоичного файла — 0.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub deletions: u64,
    /// Двоичный файл: строки git не считает, вместо чисел в списке прочерк.
    #[serde(default, skip_serializing_if = "is_false")]
    pub binary: bool,
}

/// Проверка подписи коммита — как значок «Verified» у GitHub и Gitea. Считает
/// её git на машине агента (`%G?`), поэтому у неё есть ключ подписи и
/// настроенный `allowedSignersFile`/GPG-набор.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommitSignature {
    /// `verified` — подпись верна и ключ подтверждён, `unverified` — подпись
    /// верна, но доверие ключу не подтверждено, `bad` — подпись не сходится,
    /// `expired` — срок ключа истёк, `revoked` — ключ отозван, `missing` —
    /// ключа нет, проверить нечем.
    pub state: String,
    /// Кто подписал: почта или `Имя <почта>`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub signer: String,
    /// Отпечаток ключа: `SHA256:…` у SSH, идентификатор у GPG.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// Что сказал git (`%GG`): в панели это подсказка метки.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// Ветка, в которой есть коммит. В отличие от `refs` (пометок, указывающих
/// ровно на коммит), это ответ `git branch --contains`: старый коммит бывает
/// в нескольких ветках сразу.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommitBranch {
    /// `master` или `origin/master` (у удалённой — с именем remote).
    pub name: String,
    /// Ветка, на которой сейчас стоит HEAD агента.
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool,
    /// Удалённая ветка (`refs/remotes/...`), а не локальная (`refs/heads/...`).
    /// Признак определяет агент по пространству имён ссылки, а не по имени:
    /// локальная ветка тоже может содержать `/` (`task/1`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub remote: bool,
}

/// Подробности коммита для панели справа от истории — как окно коммита в IDEA:
/// полное сообщение, автор, дата, хеш и изменённые файлы со статистикой.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommitDetail {
    /// Полный хеш: по нему панель понимает, что ответ относится к выбранной строке.
    pub hash: String,
    pub short: String,
    /// Первая строка сообщения.
    pub subject: String,
    /// Остальное сообщение (без первой строки); пусто — сообщение в одну строку.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author: String,
    /// Почта автора — в IDEA она рядом с именем.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// Время коммита в миллисекундах с Unix.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ts: i64,
    /// Теги, которые указывают ровно на этот коммит (`v1.2`). Ветки в
    /// подробностях — отдельным списком `branches`: тег и ветка в панели
    /// выглядят по-разному, чтобы их не путали.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Изменённые файлы в порядке git.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<CommitFile>,
    /// Всего добавленных строк по коммиту.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub additions: u64,
    /// Всего удалённых строк по коммиту.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub deletions: u64,
    /// Файлов в коммите больше, чем поместилось в ответ: панель так и пишет.
    #[serde(default, skip_serializing_if = "is_false")]
    pub files_truncated: bool,
    /// Подпись коммита; пусто — коммит не подписан, метки в панели нет.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<CommitSignature>,
    /// Ветки, в которых есть этот коммит (`git branch --contains`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<CommitBranch>,
}

/// Размер панели Git, запомненный для одной сессии: высота самой панели и
/// ширина панели подробностей.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSessionSize {
    pub session: String,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub width: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub height: u32,
}

/// Состояние нижней панели Git: размеры и сессии, у которых эта панель открыта.
/// Хранится у агента (`git.json`), поэтому панель стоит одинаково во всех
/// браузерах, а у каждой сессии своя.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitState {
    /// Размеры панели по сессиям: у каждой своя высота и ширина подробностей.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sizes: Vec<GitSessionSize>,
    /// Ключи сессий, у которых панель Git открыта. Переключение на другую
    /// сессию не открывает её панель: у каждой сессии своё состояние.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
    /// Недавние запросы поиска по истории — общие для машины, новые в начале.
    /// Поле приходит и пустым: иначе очистка списка в одном браузере не дошла
    /// бы до остальных.
    #[serde(default)]
    pub queries: Vec<String>,
}

/// Размер нижней панели терминала, запомненный для одной сессии.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSessionSize {
    pub session: String,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub height: u32,
}

/// Состояние нижней панели терминала: высота, сессии с открытой панелью и
/// выбранный флажок «под администратором». Хранится у агента (`terminal.json`),
/// поэтому панель стоит одинаково во всех браузерах, а у каждой сессии своя.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalState {
    /// Высота панели по сессиям: у каждой своя.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sizes: Vec<TerminalSessionSize>,
    /// Ключи сессий, у которых панель терминала открыта.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
    /// Флажок «под администратором»: его состояние общее для машины, чтобы
    /// команда запускалась так же с любого устройства.
    #[serde(default, skip_serializing_if = "is_false")]
    pub admin: bool,
}

/// Модель, доступная в сессии opencode или Codex. Панель показывает их списком по `/models`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Провайдер: `opencode-go`, `openrouter`, `ollama`.
    pub provider: String,
    /// Идентификатор модели у провайдера: `deepseek-v4.1-flash`.
    pub id: String,
    /// Название для панели: `DeepSeek V4.1 Flash`.
    pub name: String,
}

/// Вариант ответа в запросе opencode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptOption {
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// Условие показа поля формы: поле видно, если другое поле равно `value`
/// (`eq`) или не равно ему (`neq`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptWhen {
    pub key: String,
    /// `eq` или `neq`.
    pub op: String,
    pub value: Value,
}

/// Поле формы opencode: вопрос с вариантами, текст, число или флажок.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptField {
    pub key: String,
    /// `string`, `number`, `integer`, `boolean`, `multiselect` или `external`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Короткая подпись вкладки, если форма показывает вопрос отдельной
    /// вкладкой (`AskUserQuestion` передаёт сюда свой `header`). Пусто — вкладка
    /// называется по `title`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tab: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub required: bool,
    /// Поле скрыто, но его значение по умолчанию всё равно входит в ответ.
    #[serde(default)]
    pub hidden: bool,
    /// Разрешено ввести своё значение, кроме готовых вариантов.
    #[serde(default)]
    pub custom: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<PromptOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_items: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_items: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pattern: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub placeholder: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub format: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<PromptWhen>,
}

/// Запрос инструмента, который ждёт ответа в окне программы: разрешение на
/// действие или форма с вопросом и вариантами ответа. Приходит от opencode и от
/// Claude Code (через хук `PermissionRequest`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    /// Идентификатор от инструмента: `per_…` у разрешения opencode, `frm_…` у
    /// формы opencode, `toolu_…` у вопроса Claude Code, `p…` у разрешения
    /// Claude Code.
    pub id: String,
    /// `permission` или `form`.
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<PromptField>,
    /// Правила, которые сохранит ответ «разрешить всегда».
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub save: Vec<String>,
}

/// Фоновая задача сессии Claude Code: команда, агент или монитор, которые
/// работают, пока сессия занята другим или ждёт.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BgTask {
    /// Идентификатор задачи в Claude Code (`bpn8xp4ds`, id агента).
    pub id: String,
    /// `bash`, `agent` или `monitor`.
    pub kind: String,
    /// Описание из вызова или сама команда.
    pub title: String,
    /// Время запуска, мс с эпохи Unix; 0 — неизвестно.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub started_at: i64,
    /// Когда монитор закончится сам, мс с эпохи Unix; 0 — срока нет.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ends_at: i64,
}

/// Сколько фоновых задач сессии показывает панель.
pub const MAX_TASKS: usize = 50;

/// Подагент сессии: дочерний агент, которого запустил инструмент (`Agent` раньше
/// `Task` в Claude Code, `subagent` в opencode). В ленте сессии его вызов — это
/// карточка (`Item` с `kind = "subagent"`), а лента подагента открывается поверх
/// ленты сессии из этой карточки.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subagent {
    /// Идентификатор подагента: id его транскрипта у Claude Code или id дочерней
    /// сессии opencode. По нему панель просит ленту.
    pub id: String,
    /// Описание задачи из вызова.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Тип подагента: `general-purpose`, `explore` и т.п.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
    /// Подагент ещё работает.
    #[serde(default)]
    pub running: bool,
    /// Время запуска, мс с эпохи Unix; 0 — неизвестно.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub started_at: i64,
    /// Время завершения, мс с эпохи Unix; 0 — подагент ещё работает или время
    /// неизвестно. Панель показывает по нему полное время работы.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ended_at: i64,
    /// Токены самого подагента: его прогон целиком. У Claude Code — весь его
    /// транскрипт, у opencode — счётчики его сессии.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnUsage>,
}

/// Сколько подагентов сессии показывает панель. Старые вытесняются: в списке
/// нужны те, к которым ещё можно вернуться.
pub const MAX_SUBAGENTS: usize = 50;

/// Отложенное сообщение сессии: человек написал его заранее, а агент отправит
/// сам — по времени или после конца текущего хода. Хранится у агента
/// (`scheduled.json`), поэтому отложка не теряется при закрытии панели и видна
/// во всех браузерах.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScheduledMessage {
    /// Идентификатор отложки: по нему её отменяют или отправляют раньше времени.
    pub id: String,
    /// Ключ сессии `tool:id`, в которую уйдёт сообщение.
    pub session: String,
    pub text: String,
    /// Ждать конца текущего хода, а не времени.
    #[serde(default, skip_serializing_if = "is_false")]
    pub after_turn: bool,
    /// Когда отправить, мс с эпохи Unix; 0 — сразу после конца хода.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub at: i64,
    /// Когда сообщение отложили, мс с эпохи Unix.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub created: i64,
    /// Почему последняя попытка отправки не удалась. Пусто — ошибок не было.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// Сколько сообщений просит телефон для первой страницы ленты. На узком экране
/// те же элементы занимают в разы больше места, поэтому страница на 100
/// сообщений телефону только мешает; компьютер по-прежнему берёт 100.
pub const PHONE_FEED_PAGE: usize = 40;

/// Верхний предел страницы, который принимает агент: больше opencode за раз
/// всё равно не отдаёт.
pub const MAX_FEED_PAGE: usize = 200;

/// Ссылка на просмотр ленты сессии. Хранится у агента, чтобы ссылка пережила
/// перезапуск сервера. Вместо самого токена хранится только его SHA-256:
/// утечка файла состояния не даёт готовой ссылки.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareLink {
    /// SHA-256 токена ссылки в hex.
    pub key: String,
    /// Ключ сессии `tool:id`.
    pub session: String,
    /// Когда ссылка перестаёт работать, секунды с эпохи Unix.
    pub expires_at: i64,
}

/// Сколько ссылок на просмотр помнит агент и сервер.
pub const MAX_SHARE_LINKS: usize = 200;

/// Сообщения от агента серверу.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum AgentMsg {
    Hello {
        name: String,
        version: String,
        os: String,
        /// Инструменты, доступные на машине агента: включённые в `agent.toml` и
        /// установленные (их программа найдена). `None` — старый агент, который
        /// список не присылает: панель тогда показывает прежний полный набор.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<Vec<String>>,
        /// Идентификатор запуска процесса агента. Переживает переподключения
        /// одной копии, но различает две копии с одним именем и токеном:
        /// вторая копия не должна бесконечно вытеснять первую. `None` — старый
        /// агент, сервер ограничивает частые перехваты сам.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
    },
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    /// Ссылки на просмотр, сохранённые на машине агента. Присылается после
    /// `Hello`, чтобы после перезапуска сервера ссылки продолжили работать.
    Shares {
        #[serde(default)]
        shares: Vec<ShareLink>,
    },
    /// Результат поиска по тексту сессий (`ServerMsg::Search`): последние
    /// совпадения, новые первыми. Пустой `error` — поиск дошёл до конца.
    Search {
        id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hits: Vec<SearchHit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Текущий остаток лимитов подписок на машине агента. Полный список: он
    /// заменяет показанный ранее.
    Limits {
        limits: Vec<Limits>,
    },
    History {
        session: String,
        /// `true` — клиент должен очистить ленту перед добавлением.
        reset: bool,
        items: Vec<Item>,
        /// Идентификаторы элементов, которые нужно убрать из ленты (например,
        /// сообщение из очереди opencode отправлено и стало обычным сообщением).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        drop: Vec<String>,
        /// Есть ли перед `items` более ранние элементы, которые догружаются по
        /// `ServerMsg::Older`. Заполняется в первой ленте (`reset`): по нему
        /// панель решает, показывать ли кнопку догрузки.
        #[serde(default, skip_serializing_if = "is_false")]
        more: bool,
        /// Сколько сообщений просили для первой страницы (`0` — обычная
        /// страница). Сервер по этому числу держит кэш отдельно для телефона
        /// и компьютера: страница на 40 сообщений не должна доставаться
        /// компьютеру вместо 100 и наоборот.
        #[serde(default)]
        page: usize,
    },
    /// Более ранние элементы ленты сессии, догруженные по `ServerMsg::Older`.
    /// В отличие от `History` их ставят в начало ленты, а не в конец.
    Older {
        session: String,
        /// Элементы в порядке ленты: от старых к новым.
        items: Vec<Item>,
        /// Есть ли ещё более ранние элементы: по нему панель прячет кнопку.
        more: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Запросы инструментов, ожидающие ответа в этой сессии. Полный список:
    /// клиент заменяет им показанные ранее запросы.
    Prompts {
        session: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        prompts: Vec<Prompt>,
    },
    /// Фоновые задачи сессии, которые ещё работают. Полный список, в том числе
    /// пустой: клиент заменяет им показанный ранее.
    Tasks {
        session: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tasks: Vec<BgTask>,
    },
    /// Подагенты сессии — в том числе завершённые. Полный список: клиент заменяет
    /// им показанный ранее. По нему карточки в ленте показывают, кто ещё
    /// работает, сколько идёт и сколько токенов потратил подагент.
    Subagents {
        session: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        subagents: Vec<Subagent>,
    },
    /// Лента подагента `sub`: его собственные сообщения, вызовы и результаты.
    /// `reset` — клиент очищает показанное перед добавлением.
    SubHistory {
        session: String,
        sub: String,
        reset: bool,
        items: Vec<Item>,
        /// Есть ли перед `items` более ранние элементы (пока не бывает: лента
        /// подагента приходит целиком).
        #[serde(default, skip_serializing_if = "is_false")]
        more: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Избранные сообщения сессии. Полный список: клиент заменяет им показанный
    /// ранее. Хранится у агента, поэтому его видят все браузеры и устройства.
    Favorites {
        session: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        items: Vec<Favorite>,
    },
    /// Состояние списка сессий, сохранённое у агента: закреплённые сессии и
    /// свёрнутые проекты. Приходит после `Hello` и после каждого изменения,
    /// поэтому список одинаков во всех браузерах и переживает их перезапуск.
    SessionList {
        #[serde(default)]
        pins: Vec<String>,
        #[serde(default)]
        closed: Vec<String>,
        /// Сессии-родители, копии которых свёрнуты в списке.
        #[serde(default)]
        collapsed: Vec<String>,
    },
    /// Подписки устройств пользователя на push-уведомления, сохранённые у
    /// агента. Приходит после `Hello`: у сервера нет диска, и после перезапуска
    /// он узнаёт подписки от агентов.
    PushSubs {
        #[serde(default)]
        subs: Vec<PushSub>,
    },
    /// Команды, доступные в сессии. Приходит весь список, в том числе пустой:
    /// панель заменяет им показанный ранее.
    Commands {
        session: String,
        commands: Vec<Command>,
    },
    /// Модели, доступные в сессии opencode; весь список, как и у команд.
    Models {
        session: String,
        models: Vec<ModelInfo>,
    },
    /// Запрос моделей для окна «Новая сессия»: сессии ещё нет, есть только
    /// инструмент и каталог.
    ToolModels {
        id: String,
        models: Vec<ModelInfo>,
        /// Модели, которыми на этой машине запускали сессии этого инструмента:
        /// подсказка показывает их первыми. Свежие впереди; пусто — запусков
        /// ещё не было.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recents: Vec<String>,
    },
    /// Ответ на `LaunchState`: чем запускали новые сессии на этой машине.
    /// Пустые поля — таких запусков ещё не было.
    LaunchState {
        id: String,
        /// Последний выбранный инструмент: `claude`, `opencode`, `codex` или `dsh`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        tool: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        claude: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        opencode: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        codex: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        dsh: String,
    },
    /// Содержимое каталога для дерева выбора папки в окне «Новая сессия».
    /// Пустой `path` — корни дерева (диски на Windows, `/` на остальных).
    Dirs {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        path: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        entries: Vec<DirEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Содержимое папки проекта открытой сессии: и папки, и файлы. `path` —
    /// от каталога сессии, пустой — сам каталог.
    Files {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        path: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        entries: Vec<FileEntry>,
        /// В ответ вошла только начальная часть отсортированного списка.
        #[serde(default)]
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ветки репозитория сессии и адрес `origin` — для выбора ветки в панели
    /// файлов. Ответ на `ServerMsg::Branches`.
    Branches {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        remote: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        branches: Vec<BranchInfo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Текст файла проекта, открытого вкладкой в панели. `truncated` — файл
    /// длиннее предела показа, в `text` его начало.
    FileText {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        path: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        size: u64,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Системные значки по ключам. Ключи, которых у машины нет (или ОС без
    /// системных значков), не приходят: панель оставит нарисованный значок.
    FileIcons {
        id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        icons: Vec<FileIcon>,
    },
    /// Состояние правой панели файлов, сохранённое у агента. Приходит после
    /// `Hello` и после каждого изменения, как и состояние списка сессий.
    FilesState {
        #[serde(default)]
        state: FilesState,
    },
    /// История коммитов репозитория сессии для нижней панели Git. Пустая `error`
    /// — история прочитана; `branch` пуста, если HEAD отсоединён.
    Commits {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        branch: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        commits: Vec<CommitInfo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Подробности коммита `hash` репозитория сессии — для панели справа от
    /// истории. `error` пуста, если коммит прочитан. В `Box`, потому что
    /// подробности с файлами и подписью тяжелее остальных сообщений.
    Commit {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<Box<CommitDetail>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Cherry-pick коммита `hash` прошёл: `error` пуста. При конфликте изменения
    /// отменены, а в `error` — причина, чтобы рабочая копия не осталась в
    /// состоянии слияния.
    CherryPick {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ветка сессии сверена с upstream и операция над ней закончилась. Одно
    /// сообщение обновляет и стрелки в шапке, и шапку панели Git: `ahead` —
    /// свои коммиты, `behind` — чужие, `dirty` — незакоммиченное. `output` —
    /// что сказал git; `error` — первые строки его stderr.
    GitSync {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        branch: String,
        #[serde(default, skip_serializing_if = "is_zero_u32")]
        ahead: u32,
        #[serde(default, skip_serializing_if = "is_zero_u32")]
        behind: u32,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        upstream: String,
        #[serde(default, skip_serializing_if = "is_false")]
        dirty: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        detached: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        empty: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        state: String,
        #[serde(default, skip_serializing_if = "is_false")]
        locked: bool,
        #[serde(default, skip_serializing_if = "is_zero")]
        checked_at: i64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Состояние нижней панели Git, сохранённое у агента. Приходит после
    /// `Hello` и после каждого изменения, как и состояние панели файлов.
    GitState {
        #[serde(default)]
        state: GitState,
    },
    /// Состояние нижней панели терминала, сохранённое у агента. Приходит после
    /// `Hello` и после каждого изменения.
    TerminalState {
        #[serde(default)]
        state: TerminalState,
    },
    /// Очередная порция вывода команды `id`. `done` — команда закончилась:
    /// `code` — код возврата, `error` — почему не удалось запустить. Последнее
    /// сообщение приходит и при ошибке, поэтому панель не ждёт его вечно.
    TerminalOutput {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        data: String,
        #[serde(default, skip_serializing_if = "is_false")]
        done: bool,
        #[serde(default, skip_serializing_if = "is_zero_i32")]
        code: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Патч файла из коммита — для вкладки диффа. `orig` — прежний путь у
    /// переименования; `truncated` — текст не поместился целиком.
    CommitDiff {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Определения символа `name` из файла `path` — для перехода по клику.
    /// `line` — строка, где стоит имя (с единицы): по ней выбирается ближайшее
    /// объявление в том же файле. `commit` — версия файла: пусто — рабочая
    /// копия, иначе файл из этого коммита (клик по строке диффа).
    Definition {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        definitions: Vec<DefinitionInfo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Все использования символа `name` из файла `path` — для панели
    /// результатов поиска. `commit` — версия файла: пусто — рабочая копия,
    /// иначе файл из этого коммита.
    Usages {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        usages: Vec<UsageInfo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Содержимое файла `path` в коммите `hash` — для вкладки файла из диффа.
    CommitFile {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Result {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Ключ созданной сессии (`opencode:<id>`), если команда его вернула.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// Ответ на `ReadImage`: картинка (`mime` и байты в base64) или ошибка.
    Image {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        mime: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        data: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Вложение дописано: `path` — путь сохранённого файла относительно каталога
    /// сессии. Панель вставляет его в поле ввода — как будто путь набрали
    /// руками, — и сообщение уходит агенту вместе с вопросом. `error` — почему
    /// сохранить не удалось (нет сессии, каталог недоступен, файл слишком
    /// большой, не хватило места).
    Attached {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Вложение открыто: каталог и файл созданы, части можно слать. Панель ждёт
    /// этот ответ перед началом передачи, поэтому его молчание означает, что
    /// агент не ответил, — без него пришлось бы ждать первой части.
    AttachReady {
        id: String,
    },
    /// Часть вложения `seq` записана: `got` — сколько байт файла уже на диске.
    /// По этому ответу панель шлёт следующую часть и показывает, сколько
    /// передано. Молчание вместо него — признак того, что передача встала.
    AttachProgress {
        id: String,
        seq: u64,
        got: u64,
    },
    /// Ответ на `Transcribe`: распознанный текст записи. `error` — почему
    /// распознать не удалось (нет модели, не скачалась, битая запись).
    Transcript {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ответ на `ExportPdf`: готовый PDF в base64 или причина, почему его
    /// собрать не удалось. Собирает агент на своей машине: сервер только
    /// передаёт задание и файл, а LaTeX нужен на машине с агентом.
    Pdf {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        data: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Один экран машины агента на запрос `ServerMsg::Screens`. Снимков приходит
    /// столько, сколько экранов: каждый отдельным сообщением, чтобы не упереться
    /// в предел размера сообщения WebSocket.
    Screen {
        id: String,
        /// Номер экрана: 0 — первый.
        index: u32,
        /// Сколько всего экранов на машине.
        count: u32,
        /// Подпись для панели: `Экран 1 · основной`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        label: String,
        /// Размер картинки в пикселях — после возможного уменьшения.
        width: u32,
        height: u32,
        /// PNG в base64.
        data: String,
    },
    /// Экраны сняты: `Screen` этой серии больше не будет. `error` — если снять
    /// не удалось вовсе (нет экрана, платформа не поддерживается).
    Screens {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Недописанный текст сессии `session`. Хранится у агента, поэтому один
    /// черновик у всех браузеров и устройств: набрали на компьютере — видно на
    /// телефоне. Пустой `text` — черновика нет.
    Draft {
        session: String,
        #[serde(default)]
        text: String,
    },
    /// Место чтения ленты сессии `session` — ответ на `ServerMsg::Scrolls`.
    /// `pos` нет — эту сессию ещё не читали.
    Scroll {
        id: String,
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pos: Option<ScrollPos>,
    },
    /// Место прокрутки списка сессий, сохранённое на машине агента. Приходит
    /// после `Hello`: сервер не хранит диск, и после перезапуска узнаёт это
    /// место от агента. `ts` — когда его записали.
    ListScroll {
        pos: ScrollPos,
        ts: i64,
    },
    /// Ширина списка сессий, сохранённая на машине агента. Приходит после
    /// `Hello` и после каждого изменения: ширина одна на пользователя, поэтому
    /// сервер запоминает самое свежее значение и раздаёт его всем агентам.
    /// `width` 0 — ширина по умолчанию; `ts` — когда её записали.
    ListWidth {
        width: u32,
        ts: i64,
    },
    Language { language: UiLanguage, ts: i64 },
    /// Какие ходы ленты сессии `session` свёрнуты. Ключ хода — id сообщения
    /// человека, с которого он начался. Состояние помнится для каждого хода,
    /// свёрнут он или развёрнут. Хранится у агента (`folds.json`), поэтому
    /// свёрнутость одна на все устройства и переживает перезапуск.
    Folds {
        session: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        states: Vec<FoldState>,
    },
    /// Отложенные сообщения сессии `session`. Полный список: клиент заменяет им
    /// показанный ранее. Хранится у агента (`scheduled.json`), поэтому агент
    /// отправляет их и без открытой панели.
    Schedules {
        session: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        items: Vec<ScheduledMessage>,
    },
}

/// Наибольшая длина сообщения к сессии (`ServerMsg::Send`) в байтах UTF-8.
/// Сообщение браузера — это JSON целиком, и он должен поместиться в предел
/// WebSocket сервера (8 МБ, `ws_browser`): худший случай экранирования в JSON —
/// 6 байт на символ (`\u0000`), значит 1 МБ текста весит не больше 6 МБ.
/// Пересылка агенту (16 МБ, `ws_agent`) укладывается с запасом.
pub const MAX_TEXT: usize = 1 << 20;

/// Наибольшая длина черновика в символах: это то же сообщение, которое ещё не
/// отправили, но посчитанное в символах, а не в байтах. Кириллическая буква в
/// UTF-8 занимает два байта, поэтому символов вдвое меньше байтового предела.
pub const MAX_DRAFT_TEXT: usize = MAX_TEXT / 2;

/// Сколько сессий с черновиком хранится у агента. Давно не тронутые вытесняются:
/// иначе файл рос бы вместе со всеми сессиями, которые когда-либо открывали.
pub const MAX_DRAFTS: usize = 200;

/// Наибольшая длина отложенного сообщения в символах. Список отложек уходит в
/// панель целиком, поэтому он должен помещаться в сообщение WebSocket: сорок
/// таких сообщений — это ещё сотни килобайт, а не мегабайты.
pub const MAX_SCHEDULE_TEXT: usize = 20_000;

/// Сколько отложенных сообщений хранится на одну сессию. Больше человек всё
/// равно не наберёт, а список уходит в панель целиком.
pub const MAX_SCHEDULES: usize = 30;

/// Сколько отложенных сообщений хранится всего, по всем сессиям.
pub const MAX_SCHEDULE_TOTAL: usize = 200;

/// Наибольший размер картинки, которую агент отдаёт по `ReadImage`. В base64 она
/// вырастает на треть (10 МБ → 13,4 МБ) и должна поместиться в сообщение
/// WebSocket агента (16 МБ, `ws_agent`).
pub const MAX_IMAGE_BYTES: u64 = 10 << 20;

/// Наибольший размер PDF одного сообщения, который агент отдаёт на экспорт.
/// В base64 он вырастает на треть (4 МБ → 5,3 МБ) и должен поместиться в
/// сообщение WebSocket браузера (8 МБ, `ws_browser`).
pub const MAX_PDF_BYTES: u64 = 4 << 20;

/// Наибольшая длина записи для распознавания (`ServerMsg::Transcribe`). В base64
/// она вырастает на треть — до 1,6 МБ, — поэтому сообщение от браузера сервер
/// принимает размером до 2 МБ (`ws_browser`): при записи в Opus это минуты
/// четыре речи, чего для диктовки хватает.
pub const MAX_AUDIO_BYTES: usize = 1_200_000;

/// Наибольший размер PNG одного экрана в `AgentMsg::Screen`. В base64 картинка
/// вырастает на треть, и сообщение WebSocket агента (16 МБ, `ws_agent`) должно
/// остаться целым: агент уменьшает снимок, пока PNG не влезет в этот предел.
pub const MAX_SCREEN_BYTES: usize = 4 << 20;

/// Наибольший размер вложения. Файл идёт к агенту частями по
/// `MAX_ATTACH_CHUNK_BYTES`: каждая часть — отдельное сообщение, и в base64 она
/// весит около 1,4 МБ, поэтому предел сообщения WebSocket (8 МБ) остаётся
/// целым. Один файл целиком больше не едет одним сообщением: передача может
/// идти минутами, а соединение видит движение на каждой части.
pub const MAX_ATTACH_BYTES: u64 = 50 << 20;

/// Размер части вложения до кодирования в base64. Часть — отдельное сообщение
/// WebSocket, поэтому таймаут молчания соединения остаётся коротким: даже на
/// медленном канале части идут чаще, чем раз в минуту.
pub const MAX_ATTACH_CHUNK_BYTES: usize = 1 << 20;

/// Наибольший размер картинки из буфера обмена, которую панель загружает на
/// сервер целиком. В base64 она вырастает на треть (5 МБ → 6,7 МБ) и должна
/// поместиться в сообщение WebSocket браузера (8 МБ). Скриншоты и снимки экрана
/// укладываются с запасом; снимок с телефона приходит уже уменьшенным браузером.
pub const MAX_PASTE_BYTES: usize = 5 << 20;

/// Сколько сессий хранят своё место чтения. Давно не тронутые вытесняются: иначе
/// файл рос бы вместе со всеми сессиями, которые когда-либо открывали.
pub const MAX_SCROLLS: usize = 300;

/// Наибольшая длина идентификатора элемента, к которому привязано место чтения.
/// У строки списка он длиннее, чем у сообщения ленты, и содержит имя агента.
pub const MAX_SCROLL_ID: usize = 256;

/// Сколько свёрнутых ходов помнится на сессию. Список вытесняется с начала:
/// давние ходы, уехавшие из ленты, больше не нужны.
pub const MAX_FOLDS: usize = 300;

/// Наибольшая длина ключа хода, попадающего в файл свёрнутых ходов. Это id
/// сообщения ленты, а не строки списка, поэтому он короче.
pub const MAX_FOLD_ID: usize = 128;

/// Сколько сессий помнят свёрнутые ходы: давно не тронутые вытесняются.
pub const MAX_FOLD_SESSIONS: usize = 100;

/// Состояние одного хода ленты: свёрнут он или развёрнут. Хранится для каждого
/// хода, с которым человек что-то сделал, — панель не выводит развёрнутость из
/// отсутствия записи.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoldState {
    /// Ключ хода: id сообщения человека, с которого он начался.
    pub id: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub folded: bool,
}

/// Приводит состояния ходов из браузера к тому, что можно писать в файл:
/// непустые идентификаторы без управляющих символов, без повторов (побеждает
/// последнее состояние) и не больше `MAX_FOLDS` — лишнее отбрасывается с начала,
/// как самое старое.
pub fn clean_folds(states: Vec<FoldState>) -> Vec<FoldState> {
    let mut out: Vec<FoldState> = Vec::new();
    for state in states {
        if state.id.is_empty()
            || state.id.chars().count() > MAX_FOLD_ID
            || state.id.chars().any(char::is_control)
        {
            continue;
        }
        match out.iter_mut().find(|s| s.id == state.id) {
            Some(known) => known.folded = state.folded,
            None => out.push(state),
        }
    }
    if out.len() > MAX_FOLDS {
        let extra = out.len() - MAX_FOLDS;
        out.drain(0..extra);
    }
    out
}

/// Место чтения: где остановилась прокрутка. Хранится у агента (`scroll.json`),
/// поэтому сессия открывается там, где её читали, — и с другого устройства, и
/// после перезапуска панели.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScrollPos {
    /// Элемент у верхней кромки: id сообщения ленты или строки списка.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Смещение этого элемента от верхней кромки, px. Может быть отрицательным:
    /// элемент начался выше и виден не с начала.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub off: f64,
    /// Прокрутка от верха, px: запасной вариант, если элемента уже нет.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub top: f64,
    /// Прокрутка была в самом конце: там новое место чтения и остаётся.
    #[serde(default, skip_serializing_if = "is_false")]
    pub end: bool,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

impl ScrollPos {
    /// Проверяет положение, пришедшее из браузера: числа конечные, id безопасный.
    /// Возвращает `None`, если этому верить нельзя, — такое положение не пишется
    /// ни на диск агента, ни в состояние сервера.
    pub fn clean(self) -> Option<Self> {
        if !self.off.is_finite() || !self.top.is_finite() {
            return None;
        }
        if self.id.chars().count() > MAX_SCROLL_ID {
            return None;
        }
        // В id строки списка есть перевод строки: он разделяет имя агента и
        // ключ сессии, поэтому разрешён, а остальные управляющие символы — нет.
        if self.id.chars().any(|c| c != '\n' && c.is_control()) {
            return None;
        }
        Some(Self {
            id: self.id,
            off: self.off.clamp(-1.0e6, 1.0e6),
            top: self.top.clamp(0.0, 1.0e9),
            end: self.end,
        })
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;

    #[test]
    fn cleans_place_from_browser() {
        let ok = ScrollPos {
            id: "row:pc\nopencode:s1".into(),
            off: -12.0,
            top: 340.0,
            end: false,
        };
        assert_eq!(ok.clone().clean(), Some(ok));
        // Слишком длинный id и управляющие символы (кроме разделителя строки
        // списка) — не место чтения.
        assert!(ScrollPos {
            id: "m\t1".into(),
            ..Default::default()
        }
        .clean()
        .is_none());
        assert!(ScrollPos {
            id: "я".repeat(MAX_SCROLL_ID + 1),
            ..Default::default()
        }
        .clean()
        .is_none());
        // Бесконечность в JSON не выразить, но защита нужна и от неё.
        assert!(ScrollPos {
            top: f64::NAN,
            ..Default::default()
        }
        .clean()
        .is_none());
        // Числа вне разумных пределов подрезаются, а не отбрасываются.
        let big = ScrollPos {
            off: -1.0e9,
            top: 1.0e12,
            ..Default::default()
        }
        .clean()
        .unwrap();
        assert_eq!((big.off, big.top), (-1.0e6, 1.0e9));
    }
}

#[cfg(test)]
mod hello_tests {
    use super::*;

    #[test]
    fn hello_tools_round_trip_and_old_agent_compat() {
        let msg = AgentMsg::Hello {
            name: "pc".into(),
            version: "25.48".into(),
            os: "windows".into(),
            tools: Some(vec!["claude".into(), "opencode".into()]),
            instance: Some("run-1".into()),
        };
        let text = serde_json::to_string(&msg).unwrap();
        let back: AgentMsg = serde_json::from_str(&text).unwrap();
        assert!(matches!(back, AgentMsg::Hello { tools: Some(tools), instance: Some(instance), .. }
            if tools == ["claude", "opencode"] && instance == "run-1"));
        // Старый агент поле не присылает: это `None`, а не пустой список
        // установленных инструментов.
        let old: AgentMsg =
            serde_json::from_str(r#"{"t":"hello","name":"pc","version":"25.0","os":"linux"}"#)
                .unwrap();
        assert!(matches!(old, AgentMsg::Hello { tools: None, instance: None, .. }));
    }
}

#[cfg(test)]
mod fold_tests {
    use super::*;

    fn state(id: &str, folded: bool) -> FoldState {
        FoldState {
            id: id.into(),
            folded,
        }
    }

    #[test]
    fn cleans_folded_turns_from_browser() {
        // Пустые, слишком длинные и с управляющими символами не пишутся; повтор
        // берёт последнее состояние, порядок первого появления остаётся.
        let states = vec![
            state("a:0", true),
            state("", false),
            state("a\t1", true),
            state(&"я".repeat(MAX_FOLD_ID + 1), false),
            state("b:2", true),
            state("a:0", false),
        ];
        assert_eq!(
            clean_folds(states),
            vec![state("a:0", false), state("b:2", true)]
        );
        // Лишнее вытесняется с начала: помнятся самые новые ходы.
        let many: Vec<FoldState> = (0..MAX_FOLDS + 3)
            .map(|i| state(&format!("m:{i}"), i % 2 == 0))
            .collect();
        let kept = clean_folds(many);
        assert_eq!(kept.len(), MAX_FOLDS);
        assert_eq!(kept[0].id, "m:3");
        assert_eq!(kept[MAX_FOLDS - 1].id, format!("m:{}", MAX_FOLDS + 2));
    }

    #[test]
    fn folds_message_reads_and_writes() {
        // Пустой список в JSON не пишется.
        let msg = AgentMsg::Folds {
            session: "opencode:s1".into(),
            states: Vec::new(),
        };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(!text.contains("states"));
        let back = serde_json::from_str::<AgentMsg>(&text).unwrap();
        assert!(
            matches!(back, AgentMsg::Folds { session, states } if session == "opencode:s1" && states.is_empty())
        );
        // Развёрнутый ход тоже запоминается: `false` в JSON не пишется, но и
        // отсутствие записи о ходе — это не то же самое.
        let msg = AgentMsg::Folds {
            session: "opencode:s1".into(),
            states: vec![state("m1", true), state("m2", false)],
        };
        let back = serde_json::from_str::<AgentMsg>(&serde_json::to_string(&msg).unwrap()).unwrap();
        assert!(
            matches!(back, AgentMsg::Folds { states, .. } if states == vec![state("m1", true), state("m2", false)])
        );
    }
}

/// Сколько экранов панель принимает за один снимок: защита от агента,
/// который пришлёт бесконечную серию.
pub const MAX_SCREENS: u32 = 16;

/// Сообщение, добавленное в избранное. Живёт в каталоге агента, а не в браузере,
/// поэтому в панель приходит вместе с началом текста: список избранного виден
/// и тогда, когда само сообщение ещё не подгружено в ленту.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Favorite {
    /// id элемента ленты, к которому ведёт переход.
    pub id: String,
    /// мс с эпохи Unix, 0 если неизвестно.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ts: i64,
    /// `user` или `assistant`.
    pub role: String,
    /// Начало сообщения для списка в шапке. У фрагмента — сам выделенный текст.
    pub text: String,
    /// Фрагмент сообщения: id элемента ленты, из которого выделен текст. Пусто,
    /// если в избранном сообщение целиком (тогда к нему ведёт `id`). У фрагмента
    /// `id` свой: из одного сообщения можно отложить несколько кусков.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub of: String,
}

/// Сколько сообщений одной сессии хранится в избранном. Старое вытесняется:
/// иначе файл рос бы вместе со всей перепиской.
pub const MAX_FAVORITES: usize = 100;

/// Наибольшая длина текста избранного в символах: для списка достаточно начала.
pub const MAX_FAVORITE_TEXT: usize = 2000;

/// Наибольшая длина идентификатора элемента ленты.
pub const MAX_ITEM_ID: usize = 200;

/// Сколько закреплённых сессий хранит агент. Закреп — это «эта сессия важная»,
/// а не архив, поэтому список короткий.
pub const MAX_PINS: usize = 50;

/// Сколько свёрнутых проектов хранит агент.
pub const MAX_CLOSED_PROJECTS: usize = 200;

/// Сколько свёрнутых сессий-родителей помнит агент. Как и свёрнутые проекты,
/// это состояние списка, а не история: давние вытесняются.
pub const MAX_COLLAPSED_SESSIONS: usize = 200;

/// Сколько недавних моделей каждого инструмента помнит агент: это подсказка в
/// окне «Новая сессия», а не история. Свежие впереди.
pub const MAX_MODEL_RECENTS: usize = 5;

/// Наибольшая длина ключа проекта: `repo:<адрес>` или `dir:<путь>`.
pub const MAX_PROJECT_KEY: usize = 512;

/// Сколько записей агент отдаёт в одном каталоге проекта. Дерево остаётся
/// отзывчивым, а сообщение помещается в WebSocket.
pub const MAX_FILE_ENTRIES: usize = 2000;

/// Наибольший размер файла, который панель показывает вкладкой. Больше — уже
/// не просмотр, а передача файла: строка сообщения выросла бы на экранировании,
/// и такое надо открывать инструментом сессии, а не в панели.
pub const MAX_FILE_BYTES: u64 = 512 << 10;

/// Сколько ключей значков панель спрашивает за один раз: дерево показывает
/// столько разных расширений разве что в каталоге сборки.
pub const MAX_FILE_ICONS: usize = 100;

/// Сколько ключей значков хранит агент. Значки зависят от расширения, поэтому
/// предел немалый, но не бесконечный: файл состояния не должен расти вечно.
pub const MAX_ICON_KEYS: usize = 400;

/// Сколько коммитов агент отдаёт за один раз. История длиннее — уже не список,
/// а архив: панель показывает до этой границы от HEAD.
pub const MAX_COMMITS: usize = 500;
/// Сколько веток показывать в списке панели файлов.
pub const MAX_BRANCHES: usize = 500;

/// Сколько изменённых файлов отдаёт подробность одного коммита. Коммит на
/// тысячи файлов — это слияние или генерация; в панель они всё равно не влезут.
pub const MAX_COMMIT_FILES: usize = 500;

/// Наибольшая длина сообщения коммита в подробности: длиннее — уже не текст,
/// а дамп, и канал браузера он занимать не должен.
pub const MAX_COMMIT_BODY: usize = 20_000;

/// Наибольшая ширина панели подробностей, которую панель присылает агенту.
/// Больше экрана она всё равно не станет; предел не даёт мусору из чужого
/// браузера раздуть файл состояния.
pub const MAX_GIT_WIDTH: u32 = 2000;

/// Наибольшая высота панели Git, которую панель присылает агенту.
pub const MAX_GIT_HEIGHT: u32 = 2000;

/// Сколько сессий с открытой панелью Git помнит агент. Больше — это уже не
/// состояние интерфейса, а журнал.
pub const MAX_GIT_SESSIONS: usize = 100;

/// Сколько недавних запросов поиска по истории помнит агент. Список — подсказка,
/// а не архив: новые сверху, старые уходят.
pub const MAX_GIT_QUERIES: usize = 20;

/// Наибольшая длина одного запроса поиска по истории. Длиннее — уже не поиск,
/// а вставленный текст, и канал браузера он занимать не должен.
pub const MAX_GIT_QUERY: usize = 200;

/// Поиск по истории приходит из браузера: пустые и слишком длинные строки
/// отбрасываем, повторы убираем, свежие оставляем первыми.
pub fn clean_git_queries(queries: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for query in queries {
        let text = query.trim();
        if text.is_empty() {
            continue;
        }
        let text: String = text.chars().take(MAX_GIT_QUERY).collect();
        if out.iter().any(|known| known == &text) {
            continue;
        }
        out.push(text);
        if out.len() >= MAX_GIT_QUERIES {
            break;
        }
    }
    out
}

/// Наибольшая длина команды терминала в символах. Одной строки хватает для
/// любой разумной команды, а мусор из чужого браузера не должен раздувать
/// сообщение и файл состояния.
pub const MAX_TERMINAL_COMMAND: usize = 8000;

/// Наибольшая высота панели терминала, которую панель присылает агенту.
pub const MAX_TERMINAL_HEIGHT: u32 = 2000;

/// Сколько сессий с открытой панелью терминала помнит агент.
pub const MAX_TERMINAL_SESSIONS: usize = 100;

/// Сколько вывода одной команды агент отдаёт панели. Дальше вывод бесполезен:
/// это уже не результат, а поток, и канал браузера он занимать не должен.
pub const MAX_TERMINAL_OUTPUT: usize = 256 << 10;

/// Наибольшая длина одной порции вывода в сообщении WebSocket.
pub const MAX_TERMINAL_CHUNK: usize = 32 << 10;

/// Команда терминала приходит из браузера и уходит в оболочку на машине агента:
/// пустая строка бессмысленна, а нулевой байт оборвал бы её на середине.
pub fn valid_terminal_command(command: &str) -> bool {
    !command.trim().is_empty()
        && command.chars().count() <= MAX_TERMINAL_COMMAND
        && !command.contains('\0')
}

/// Наибольшая ширина правой панели файлов, которую панель присылает агенту.
pub const MAX_FILES_WIDTH: u32 = 2000;

/// Наибольшая ширина списка сессий, которую панель присылает агенту: больше
/// экрана он всё равно не станет, а мусор из чужого браузера не должен
/// раздувать файл состояния.
pub const MAX_LIST_WIDTH: u32 = 2000;

/// Сколько сессий с запомненным размером панелей держит агент. Больше — это
/// уже не состояние интерфейса, а журнал.
pub const MAX_PANEL_SIZES: usize = 100;

/// Сколько веток коммита отдаёт одна подробность. Старый коммит бывает в
/// сотне веток, но список длиннее — уже не список, а простыня.
pub const MAX_COMMIT_BRANCHES: usize = 100;

/// Наибольшая длина одного значка в base64. PNG 32×32 занимает пару
/// килобайт; больше — уже не значок.
pub const MAX_ICON_DATA: usize = 64 << 10;

/// Ключ системного значка: `dir`, `file` или `ext:<расширение>`. Проверяется и
/// агентом, и сервером: строка приходит из браузера и попадает в файл состояния.
pub fn valid_file_icon_key(key: &str) -> bool {
    if matches!(key, "dir" | "file") {
        return true;
    }
    key.strip_prefix("ext:").is_some_and(|ext| {
        !ext.is_empty()
            && ext.chars().count() <= 32
            && ext
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'))
    })
}

/// Хеш коммита, который можно передать git: только шестнадцатеричные цифры и
/// разумная длина. Строка приходит из браузера, поэтому ни `--`, ни ревизию
/// вида `HEAD~3` дальше не пропускаем.
pub fn valid_commit_hash(hash: &str) -> bool {
    (4..=64).contains(&hash.len())
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Коммит для картинки: хеш, а у диффа ещё и родитель (`<хеш>^`) — версия до
/// правки. Строка приходит из браузера, поэтому кроме `^` ничего не пускаем.
pub fn valid_image_rev(rev: &str) -> bool {
    match rev.strip_suffix('^') {
        Some(hash) => valid_commit_hash(hash),
        None => valid_commit_hash(rev),
    }
}

#[cfg(test)]
mod rev_tests {
    use super::{valid_commit_hash, valid_image_rev};

    #[test]
    fn image_rev_allows_only_a_hash_and_its_parent() {
        let hash = "9f442cd0123456789abcdef0123456789abcdef0";
        assert!(valid_image_rev(hash));
        assert!(valid_image_rev(&format!("{hash}^")));
        // Родителя родителя и другие ревизии git не принимаем: это уже путь к
        // чужому дереву, а не к версии файла.
        assert!(!valid_image_rev(&format!("{hash}^^")));
        assert!(!valid_image_rev("HEAD^"));
        assert!(!valid_image_rev("HEAD~3"));
        assert!(!valid_image_rev("^"));
        assert!(!valid_image_rev(""));
        assert!(!valid_image_rev("--output=/tmp/x"));
        assert!(valid_commit_hash(hash));
    }
}

/// Имя ветки для чтения её дерева: без пробелов, управляющих символов и того,
/// что git не пускает в ссылки (`..`, `~`, `^`, `:`, `?`, `*`, `[`, `\`).
pub fn valid_rev(rev: &str) -> bool {
    !rev.is_empty()
        && rev.chars().count() <= 200
        && !rev.starts_with('-')
        && !rev.contains("..")
        && !rev.chars().any(char::is_control)
        && !rev
            .chars()
            .any(|c| matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
}

/// Подписка устройства на push-уведомления (Web Push): адрес у push-службы
/// браузера и ключи, которыми шифруется уведомление. Это `PushSubscription.toJSON()`
/// браузера без лишних полей: ключи — в base64url без `=`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushSub {
    pub endpoint: String,
    /// Открытый ключ ECDH устройства (P-256, 65 байт без сжатия).
    pub p256dh: String,
    /// Общий секрет устройства (16 байт).
    pub auth: String,
}

/// Сколько устройств одного пользователя может подписаться.
pub const MAX_PUSH_SUBS: usize = 20;

/// Push-службы браузеров. Сервер шлёт запросы на адрес из подписки, поэтому
/// другие адреса не принимаются: иначе через подписку можно было бы заставить
/// сервер ходить куда угодно.
const PUSH_HOSTS: &[&str] = &[
    "fcm.googleapis.com",        // Chrome, Edge на Android, Яндекс Браузер
    "android.googleapis.com",    // старые подписки Chrome
    "push.apple.com",            // Safari (web.push.apple.com)
    "push.services.mozilla.com", // Firefox
    "notify.windows.com",        // Edge на Windows (*.notify.windows.com)
];

impl PushSub {
    /// Адрес — https на одной из push-служб, ключи нужной длины.
    pub fn valid(&self) -> bool {
        let Some(rest) = self.endpoint.strip_prefix("https://") else {
            return false;
        };
        if self.endpoint.len() > 1024
            || self
                .endpoint
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return false;
        }
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        // Порт и учётные данные в адресе push-службы не бывают.
        if host.contains([':', '@']) {
            return false;
        }
        let host = host.to_ascii_lowercase();
        let known = PUSH_HOSTS
            .iter()
            .any(|h| host == *h || host.ends_with(&format!(".{h}")));
        let key = b64url::decode(&self.p256dh);
        let auth = b64url::decode(&self.auth);
        known
            && key.is_some_and(|k| k.len() == 65 && k[0] == 4)
            && auth.is_some_and(|a| a.len() == 16)
    }
}

/// Base64url без `=` (RFC 4648, раздел 5): так записаны ключи Web Push.
pub mod b64url {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

    pub fn encode(data: &[u8]) -> String {
        let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..=chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }

    /// Принимает и вариант с `=` в конце, и стандартный алфавит (`+`, `/`):
    /// браузеры отдают ключи по-разному.
    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let s = text.trim_end_matches('=').as_bytes();
        if s.len() % 4 == 1 {
            return None;
        }
        let val = |c: u8| -> Option<u32> {
            Some(u32::from(match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'-' | b'+' => 62,
                b'_' | b'/' => 63,
                _ => return None,
            }))
        };
        let mut out = Vec::with_capacity(s.len() * 3 / 4);
        for q in s.chunks(4) {
            let mut n = 0u32;
            for &c in q {
                n = (n << 6) | val(c)?;
            }
            n <<= 6 * (4 - q.len());
            // Три байта группы — младшие три из четырёх `u32`.
            out.extend_from_slice(&n.to_be_bytes()[1..q.len()]);
        }
        Some(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn round_trip() {
            for len in 0..40u8 {
                let data: Vec<u8> = (0..len)
                    .map(|i| i.wrapping_mul(53).wrapping_add(7))
                    .collect();
                assert_eq!(
                    decode(&encode(&data)).as_deref(),
                    Some(&data[..]),
                    "len {len}"
                );
            }
            assert_eq!(encode(b"\xfb\xff"), "-_8");
            assert_eq!(decode("-_8=").unwrap(), b"\xfb\xff");
            assert_eq!(decode("+/8").unwrap(), b"\xfb\xff");
            assert!(decode("A").is_none());
            assert!(decode("a*b").is_none());
        }
    }
}

#[cfg(test)]
mod push_tests {
    use super::*;

    fn sub(endpoint: &str) -> PushSub {
        let mut key = vec![4u8];
        key.extend([7u8; 64]);
        PushSub {
            endpoint: endpoint.into(),
            p256dh: b64url::encode(&key),
            auth: b64url::encode(&[1u8; 16]),
        }
    }

    #[test]
    fn accepts_only_known_push_services() {
        assert!(sub("https://fcm.googleapis.com/fcm/send/abc").valid());
        assert!(sub("https://web.push.apple.com/QGx").valid());
        assert!(sub("https://updates.push.services.mozilla.com/wpush/v2/x").valid());
        assert!(sub("https://wns2-db5p.notify.windows.com/w/?token=x").valid());
        assert!(!sub("http://fcm.googleapis.com/fcm/send/abc").valid());
        assert!(!sub("https://evil.example/fcm.googleapis.com").valid());
        assert!(!sub("https://fcm.googleapis.com.evil.example/x").valid());
        assert!(!sub("https://user@fcm.googleapis.com/x").valid());
        assert!(!sub("https://fcm.googleapis.com:444/x").valid());
        assert!(!sub("https://127.0.0.1/x").valid());
        let mut bad = sub("https://fcm.googleapis.com/x");
        bad.auth = b64url::encode(&[1u8; 8]);
        assert!(!bad.valid());
    }
}

#[cfg(test)]
mod git_sync_tests {
    use super::*;

    #[test]
    fn git_sync_round_trip() {
        let msg = ServerMsg::GitSync {
            id: "1".into(),
            session: "claude:a".into(),
            action: GitSyncAction::PullRebase,
            force: false,
        };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(text.contains("\"action\":\"pull_rebase\""), "{text}");
        let back: ServerMsg = serde_json::from_str(&text).unwrap();
        assert!(matches!(
            back,
            ServerMsg::GitSync {
                action: GitSyncAction::PullRebase,
                ..
            }
        ));

        let reply = AgentMsg::GitSync {
            id: "1".into(),
            branch: "main".into(),
            ahead: 2,
            behind: 3,
            upstream: "origin/main".into(),
            dirty: true,
            detached: false,
            empty: false,
            state: "rebase".into(),
            locked: false,
            checked_at: 10,
            output: "Updating".into(),
            error: None,
        };
        let text = serde_json::to_string(&reply).unwrap();
        let back: AgentMsg = serde_json::from_str(&text).unwrap();
        assert!(matches!(
            back,
            AgentMsg::GitSync { ahead: 2, behind: 3, dirty: true, .. }
        ));
    }

    #[test]
    fn repo_info_omits_empty_sync_fields() {
        let info = RepoInfo {
            name: "api".into(),
            ..RepoInfo::default()
        };
        let text = serde_json::to_string(&info).unwrap();
        assert_eq!(text, "{\"name\":\"api\"}");
        // Старый агент этих полей не присылает: разбор остаётся прежним.
        let back: RepoInfo = serde_json::from_str(&text).unwrap();
        assert_eq!(back.ahead, 0);
        assert!(!back.dirty);
    }
}

#[cfg(test)]
mod tasks_tests {
    use super::*;

    #[test]
    fn tasks_round_trip() {
        let msg = AgentMsg::Tasks {
            session: "claude:x".into(),
            tasks: vec![BgTask {
                id: "b1".into(),
                kind: "bash".into(),
                title: "Сборка".into(),
                started_at: 5,
                ends_at: 0,
            }],
        };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(text.starts_with("{\"t\":\"tasks\""), "{text}");
        let back: AgentMsg = serde_json::from_str(&text).unwrap();
        assert!(
            matches!(back, AgentMsg::Tasks { tasks, .. } if tasks.len() == 1 && tasks[0].ends_at == 0)
        );
    }

    #[test]
    fn subagents_round_trip() {
        let msg = AgentMsg::Subagents {
            session: "claude:x".into(),
            subagents: vec![Subagent {
                id: "a031ee1e".into(),
                title: "Найти причину".into(),
                agent: "explore".into(),
                running: true,
                started_at: 7,
                ended_at: 0,
                turn: Some(TurnUsage {
                    started_at: 7,
                    input: 1200,
                    output: 34,
                }),
            }],
        };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(text.starts_with("{\"t\":\"subagents\""), "{text}");
        let back: AgentMsg = serde_json::from_str(&text).unwrap();
        assert!(matches!(back, AgentMsg::Subagents { subagents, .. } if subagents[0].running));

        let msg = AgentMsg::SubHistory {
            session: "opencode:x".into(),
            sub: "ses_child".into(),
            reset: true,
            items: vec![Item {
                id: "m:0".into(),
                ts: 1,
                role: "assistant".into(),
                kind: "subagent_result".into(),
                text: "итог".into(),
                tool: None,
                sub: Some("a031ee1e".into()),
                after: None,
            }],
            more: false,
            error: None,
        };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(text.starts_with("{\"t\":\"sub_history\""), "{text}");
        let back: AgentMsg = serde_json::from_str(&text).unwrap();
        assert!(matches!(back, AgentMsg::SubHistory { sub, items, .. }
            if sub == "ses_child" && items[0].sub.as_deref() == Some("a031ee1e")));

        for msg in [
            ServerMsg::WatchSub {
                session: "opencode:x".into(),
                sub: "ses_child".into(),
            },
            ServerMsg::UnwatchSub {
                session: "opencode:x".into(),
                sub: "ses_child".into(),
            },
        ] {
            let text = serde_json::to_string(&msg).unwrap();
            assert!(
                text.starts_with("{\"t\":\"unwatch_sub\"")
                    || text.starts_with("{\"t\":\"watch_sub\""),
                "{text}"
            );
            let back: ServerMsg = serde_json::from_str(&text).unwrap();
            match (msg, back) {
                (ServerMsg::WatchSub { sub: a, .. }, ServerMsg::WatchSub { sub: b, .. })
                | (ServerMsg::UnwatchSub { sub: a, .. }, ServerMsg::UnwatchSub { sub: b, .. }) => {
                    assert_eq!(a, b);
                }
                _ => panic!("не тот вариант"),
            }
        }
    }
}

#[cfg(test)]
mod total_tests {
    use super::*;

    /// Сумма токенов за сессию едет в списке сессий, а поле необязательное:
    /// его нет — числа неизвестны, панель их не покажет.
    #[test]
    fn session_total_is_optional() {
        let base = r#"{"key":"claude:x","tool":"claude","title":"t","cwd":"/p","status":"idle","live":false,"updated_at":1,"delivery":"none""#;
        let info: SessionInfo =
            serde_json::from_str(&format!(r#"{base},"total":{{"input":5100000,"output":120000}}}}"#))
                .unwrap();
        assert_eq!(
            info.total,
            Some(TotalUsage {
                input: 5_100_000,
                output: 120_000
            })
        );
        // Нулевая половина не едет, а отсутствующая читается как ноль.
        let half: TotalUsage = serde_json::from_str(r#"{"output":34}"#).unwrap();
        assert_eq!(
            half,
            TotalUsage {
                input: 0,
                output: 34
            }
        );
        assert_eq!(serde_json::to_string(&half).unwrap(), r#"{"output":34}"#);

        let old: SessionInfo = serde_json::from_str(&format!("{base}}}")).unwrap();
        assert_eq!(old.total, None);
        let back = serde_json::to_value(&old).unwrap();
        assert!(back.get("total").is_none());
    }
}

#[cfg(test)]
mod attach_tests {
    use super::*;

    #[test]
    fn attach_round_trip() {
        let begin = ServerMsg::AttachBegin {
            id: "1".into(),
            session: "claude:x".into(),
            name: "план.pdf".into(),
            size: 1234,
        };
        let text = serde_json::to_string(&begin).unwrap();
        assert!(text.starts_with("{\"t\":\"attach_begin\""), "{text}");
        let back: ServerMsg = serde_json::from_str(&text).unwrap();
        assert!(
            matches!(back, ServerMsg::AttachBegin { name, size, .. } if name == "план.pdf" && size == 1234)
        );

        let chunk = ServerMsg::AttachChunk {
            id: "1".into(),
            seq: 7,
            data: "TWFu".into(),
        };
        let text = serde_json::to_string(&chunk).unwrap();
        assert!(text.starts_with("{\"t\":\"attach_chunk\""), "{text}");
        let back: ServerMsg = serde_json::from_str(&text).unwrap();
        assert!(matches!(back, ServerMsg::AttachChunk { seq, data, .. } if seq == 7 && data == "TWFu"));

        for (msg, tag) in [
            (ServerMsg::AttachEnd { id: "1".into() }, "attach_end"),
            (ServerMsg::AttachCancel { id: "1".into() }, "attach_cancel"),
        ] {
            let text = serde_json::to_string(&msg).unwrap();
            assert!(text.starts_with(&format!("{{\"t\":\"{tag}\"")), "{text}");
        }

        let msg = AgentMsg::AttachReady { id: "1".into() };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(text.starts_with("{\"t\":\"attach_ready\""), "{text}");

        let msg = AgentMsg::AttachProgress {
            id: "1".into(),
            seq: 7,
            got: 8,
        };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(text.starts_with("{\"t\":\"attach_progress\""), "{text}");
        let back: AgentMsg = serde_json::from_str(&text).unwrap();
        assert!(matches!(back, AgentMsg::AttachProgress { seq, got, .. } if seq == 7 && got == 8));

        let msg = AgentMsg::Attached {
            id: "1".into(),
            path: ".aipanel-uploads/план.pdf".into(),
            error: None,
        };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(text.starts_with("{\"t\":\"attached\""), "{text}");
        let back: AgentMsg = serde_json::from_str(&text).unwrap();
        assert!(matches!(back, AgentMsg::Attached { path, .. } if path.ends_with("план.pdf")));
    }

    /// Размер части и предел одного сообщения должны сходиться: часть в base64
    /// вместе с обёрткой обязана помещаться в сообщение WebSocket (8 МБ у
    /// сервера), иначе панель пообещает 50 МБ, а соединение оборвётся на
    /// середине. Здесь же держится и само обещание «до 50 МБ» из README.
    #[test]
    fn attach_chunk_fits_websocket_message() {
        let base64 = MAX_ATTACH_CHUNK_BYTES.div_ceil(3) * 4;
        let envelope = 1024; // id, seq, ключи и кавычки
        let ws_message = 8 << 20; // предел сообщения у сервера (ws_browser; у ws_agent — 16 МБ)
        assert!(
            base64 + envelope <= ws_message,
            "часть {base64} + обёртка {envelope} > сообщения {ws_message}"
        );
        assert_eq!(MAX_ATTACH_BYTES >> 20, 50);
        assert!(MAX_ATTACH_CHUNK_BYTES < usize::try_from(MAX_ATTACH_BYTES).unwrap());
    }

    /// Предел сообщения обязан помещаться в сообщение WebSocket: текст едет
    /// внутри JSON, а JSON экранирует управляющий символ до шести байт
    /// (`\u0000`) — это худший случай. Черновик — то же сообщение, но в
    /// символах: кириллическая буква занимает два байта UTF-8.
    #[test]
    fn message_limit_fits_websocket_message() {
        let worst_json = 6; // \u0000
        let ws_message = 8 << 20; // предел сообщения у сервера (ws_browser)
        assert!(
            MAX_TEXT * worst_json < ws_message,
            "{worst_json} × {MAX_TEXT} > {ws_message}"
        );
        assert_eq!(MAX_DRAFT_TEXT * 2, MAX_TEXT);
    }
}

/// Наибольшая длина названия сессии в символах. Предел общий для панели,
/// сервера и агента: имя уходит и в заголовок окна, и в транскрипт.
pub const MAX_TITLE: usize = 200;

/// Типы картинок, которые агент отдаёт и сервер пропускает в браузер.
/// `image/heic` и `image/heif` — фотографии iPhone: агент обычно превращает их
/// в JPEG, но если декодер не справился, отдаёт как есть (их показывает Safari).
pub const IMAGE_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/bmp",
    "image/x-icon",
    "image/svg+xml",
    "image/heic",
    "image/heif",
];

/// Base64 (стандартный алфавит, с `=`) для картинок в `AgentMsg::Image`.
pub mod b64 {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(data: &[u8]) -> String {
        let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let s = text.as_bytes();
        if !s.len().is_multiple_of(4) {
            return None;
        }
        let val = |c: u8| -> Option<u32> {
            Some(u32::from(match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            }))
        };
        let mut out = Vec::with_capacity(s.len() / 4 * 3);
        for (k, q) in s.chunks(4).enumerate() {
            let last = k + 1 == s.len() / 4;
            let pad = q.iter().rev().take_while(|&&c| c == b'=').count();
            if pad > 2 || (pad > 0 && !last) {
                return None;
            }
            let mut n = 0u32;
            for &c in &q[..4 - pad] {
                n = (n << 6) | val(c)?;
            }
            n <<= 6 * pad;
            // Три байта группы — младшие три из четырёх `u32`.
            out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
        }
        Some(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn round_trip() {
            for len in 0..40u8 {
                let data: Vec<u8> = (0..len)
                    .map(|i| i.wrapping_mul(37).wrapping_add(11))
                    .collect();
                assert_eq!(
                    decode(&encode(&data)).as_deref(),
                    Some(&data[..]),
                    "len {len}"
                );
            }
            assert_eq!(encode(b"Man"), "TWFu");
            assert_eq!(encode(b"Ma"), "TWE=");
            assert_eq!(encode(b"M"), "TQ==");
            assert_eq!(decode("TQ==").unwrap(), b"M");
        }

        #[test]
        fn rejects_garbage() {
            assert!(decode("TQ=").is_none());
            assert!(decode("T===").is_none());
            assert!(decode("TQ==TWFu").is_none());
            assert!(decode("TW*u").is_none());
        }
    }
}

/// Сообщения от сервера агенту.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Watch {
        session: String,
        /// Сколько сообщений читать для первой страницы: `0` — обычная
        /// страница, иначе просимое число (телефон просит меньше). Агент
        /// ограничивает его своим пределом.
        #[serde(default)]
        page: usize,
    },
    Unwatch {
        session: String,
    },
    /// Догрузить более ранние элементы ленты `session`: агент присылает их
    /// ответом `AgentMsg::Older`.
    Older {
        session: String,
        /// Сколько сообщений читать для страницы ранних (`0` — обычная).
        #[serde(default)]
        page: usize,
    },
    /// Следить за лентой подагента `sub` сессии `session`: агент присылает её
    /// ответами `AgentMsg::SubHistory`, пока не придёт `UnwatchSub`.
    WatchSub {
        session: String,
        sub: String,
    },
    /// Лента подагента больше не нужна: вкладку закрыли или ушли в основную.
    UnwatchSub {
        session: String,
        sub: String,
    },
    Send {
        id: String,
        session: String,
        text: String,
    },
    Interrupt {
        id: String,
        session: String,
    },
    /// Новая сессия: `tool` — `claude`, `opencode` или `codex`, `cwd` — абсолютный путь,
    /// `model` — выбранная модель (пусто — по умолчанию). `create` разрешает
    /// создать каталог, которого нет: панель спрашивает об этом после ответа
    /// «каталог не найден» и повторяет запуск с этим флагом.
    Start {
        id: String,
        tool: String,
        cwd: String,
        #[serde(default)]
        model: String,
        #[serde(default)]
        create: bool,
    },
    /// Продолжить сессию `session` в другом инструменте `tool` на модели
    /// `model` (пусто — сохранённая модель этого инструмента в `launch.json`).
    Handoff {
        id: String,
        session: String,
        tool: String,
        #[serde(default)]
        model: String,
    },
    /// Создать копию сессии `session` и положить `text` в поле ввода копии.
    /// Ответ — `AgentMsg::Result` с ключом новой сессии: панель открывает её и
    /// показывает выделенный текст черновиком.
    ///
    /// `until` — id элемента ленты, по который включительно копируется переписка:
    /// копия кончается этим сообщением, чтобы спросить с него, а не с конца
    /// сессии. Пусто — копируется вся переписка, как было до этой команды.
    Spawn {
        id: String,
        session: String,
        text: String,
        #[serde(default)]
        until: Option<String>,
    },
    /// Убрать сообщение `queue` из очереди opencode-сессии `session`.
    CancelQueued {
        id: String,
        session: String,
        queue: String,
    },
    /// Удалить сессию `session`: транскрипт Claude Code, сессию opencode или поток Codex.
    /// `close` — если сессия открыта или выполняется, сначала закрыть её
    /// (завершить процесс или окно), иначе удаление открытой сессии отклоняется.
    Delete {
        id: String,
        session: String,
        #[serde(default)]
        close: bool,
    },
    /// Закрыть сессию `session`: завершить её окно консоли или фоновый процесс,
    /// ничего не удаляя. Переписка остаётся в списке и продолжается по `--resume`.
    Close {
        id: String,
        session: String,
    },
    /// Переименовать сессию `session`. Claude Code получает строку `custom-title`
    /// в транскрипте — так же, как от своего `/rename`; opencode — новый заголовок
    /// сессии через свой API. Новое имя приходит в следующем списке сессий.
    Rename {
        id: String,
        session: String,
        title: String,
    },
    /// Переместить сессию `session` в каталог `cwd` — сменить её проект.
    /// opencode умеет это своим API; Claude Code — нет: его транскрипт лежит в
    /// каталоге проекта, и ответом будет ошибка. Каталог должен существовать на
    /// машине агента.
    Move {
        id: String,
        session: String,
        cwd: String,
    },
    /// Ответить на запрос инструмента `prompt`: разрешение (`decision`), форма
    /// (`answer`) или отмена формы (`cancel`). У Claude Code так отвечают на
    /// вопрос `AskUserQuestion` (ввод в окно) и на разрешение из хука.
    PromptReply {
        id: String,
        session: String,
        prompt: String,
        /// `permission` или `form`.
        kind: String,
        #[serde(default)]
        decision: String,
        #[serde(default)]
        answer: Value,
        #[serde(default)]
        message: String,
        #[serde(default)]
        cancel: bool,
    },
    /// Прислать команды сессии `session`: их список зависит от инструмента и каталога.
    Commands {
        session: String,
    },
    /// Найти `query` в тексте всех сессий этой машины. Ответ —
    /// `AgentMsg::Search` с последними совпадениями.
    Search {
        id: String,
        query: String,
    },
    /// Прочитать картинку `path` с машины агента: путь из ленты сессии `session`,
    /// относительный считается от её каталога. `rev` — коммит: тогда `path` лежит
    /// в его дереве, а не в рабочей копии. `exact` — путь точный (файл из дерева
    /// проекта), а не поиск по концу пути. Ответ — `AgentMsg::Image`.
    ReadImage {
        id: String,
        session: String,
        path: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        rev: String,
        #[serde(default, skip_serializing_if = "is_false")]
        exact: bool,
    },
    /// Сохранить вложение в каталог сессии `session`. Файл идёт частями:
    /// `AttachBegin` называет имя и полный размер, `AttachChunk` приносит
    /// очередную часть, `AttachEnd` заканчивает передачу. Агент кладёт файл в
    /// `.aipanel-uploads` внутри проекта — там, откуда сессия читает файлы, — и
    /// отвечает `AgentMsg::Attached` с относительным путём для поля ввода.
    /// Каталог вложений сам себя игнорирует в git (`.gitignore` со звёздочкой),
    /// чтобы файлы не попадали в коммиты.
    AttachBegin {
        id: String,
        session: String,
        name: String,
        /// Размер файла целиком: агент проверяет, что частей пришло ровно
        /// столько, и не даёт занять больше, чем обещала панель.
        size: u64,
    },
    /// Очередная часть вложения: `seq` с нуля, `data` — base64. Ответ на каждую
    /// часть — `AgentMsg::AttachProgress`.
    AttachChunk {
        id: String,
        seq: u64,
        data: String,
    },
    /// Частей больше не будет: агент дописывает файл на диск и отвечает
    /// `AgentMsg::Attached`.
    AttachEnd {
        id: String,
    },
    /// Вложение отменено: браузер закрыли, передача сорвалась или файл не тот.
    /// Агент удаляет недописанный файл, ответа на отмену нет.
    AttachCancel {
        id: String,
    },
    /// Распознать запись `audio` (base64, формат браузера: Opus в WebM/Ogg или
    /// AAC в MP4). Распознаёт агент на своей машине, поэтому запись не уходит
    /// никуда, кроме неё. Ответ — `AgentMsg::Transcript`.
    Transcribe {
        id: String,
        audio: String,
    },
    /// Собрать PDF одного сообщения через LaTeX на машине агента. `text` —
    /// исходный Markdown сообщения, `title` — название сессии для шапки,
    /// `role` — `user` или `assistant`, `when` — уже отформатированное время.
    /// Ответ — `AgentMsg::Pdf` с готовым файлом в base64.
    ExportPdf {
        id: String,
        text: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        role: String,
        #[serde(default)]
        when: String,
    },
    /// Прислать модели, доступные сессии `session` (opencode или Codex).
    Models {
        session: String,
    },
    /// Прислать модели для запуска новой сессии `tool` в каталоге `cwd`.
    ToolModels {
        id: String,
        tool: String,
        cwd: String,
    },
    /// Прислать сохранённые на машине агента параметры окна «Новая сессия»:
    /// последний выбранный инструмент и модель для каждого инструмента. Панель
    /// спрашивает их при открытии окна, чтобы подставить то же самое на любом
    /// устройстве, а не только там, где новую сессию уже запускали.
    LaunchState {
        id: String,
    },
    /// Прислать содержимое каталога `path` для дерева выбора папки. Пустой
    /// `path` — корни дерева.
    Dirs {
        id: String,
        #[serde(default)]
        path: String,
    },
    /// Прислать содержимое папки `path` проекта сессии `session`: и папки, и
    /// файлы. Путь считается от каталога сессии, `..` и абсолютные не
    /// принимаются. Ответ — `AgentMsg::Files`.
    Files {
        id: String,
        session: String,
        #[serde(default)]
        path: String,
        /// Ветка (treeish): пусто — рабочая копия, иначе дерево этой ветки.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        rev: String,
    },
    /// Прислать ветки репозитория сессии `session` и адрес `origin`.
    /// Ответ — `AgentMsg::Branches`.
    Branches {
        id: String,
        session: String,
    },
    /// Прислать текст файла `path` проекта сессии `session` для вкладки панели.
    /// Ответ — `AgentMsg::FileText`.
    ReadFile {
        id: String,
        session: String,
        #[serde(default)]
        path: String,
    },
    /// Прислать системные значки для ключей `keys` (`dir`, `file`,
    /// `ext:<расширение>`). Ответ — `AgentMsg::FileIcons`; полученное панель
    /// кеширует и повторно не спрашивает.
    FileIcons {
        id: String,
        #[serde(default)]
        keys: Vec<String>,
    },
    /// Сохранить состояние правой панели файлов (открыта, закреплена) на машине
    /// агента. Ответа нет: состояние агент присылает при подключении и после
    /// каждого изменения, как и список сессий.
    FilesStateSet {
        state: FilesState,
    },
    /// Прислать историю коммитов репозитория сессии `session` — `limit`
    /// последних, считая от HEAD, пропустив `skip` новых. Ответ — `AgentMsg::Commits`.
    /// `query` ищет по теме и телу коммита или по хешу, `branch` и `user`
    /// сужают историю до ветки и автора, `since`/`until` — до периода.
    Commits {
        id: String,
        session: String,
        #[serde(default)]
        limit: u32,
        #[serde(default)]
        skip: u32,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        query: String,
        /// `query` — регулярное выражение.
        #[serde(default, skip_serializing_if = "is_false")]
        regex: bool,
        /// Учитывать регистр в `query`.
        #[serde(default, skip_serializing_if = "is_false")]
        case_sensitive: bool,
        /// Показывать только эту ветку; пусто — все ветки.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        branch: String,
        /// Показывать только коммиты этого автора; пусто — всех.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        user: String,
        /// Начало периода в миллисекундах с Unix; 0 — без ограничения.
        #[serde(default, skip_serializing_if = "is_zero")]
        since: i64,
        /// Конец периода в миллисекундах с Unix; 0 — без ограничения.
        #[serde(default, skip_serializing_if = "is_zero")]
        until: i64,
    },
    /// Открыть (`open`) или закрыть панель Git у сессии `session`, задать
    /// ширину подробностей (`width`, 0 — по умолчанию) и высоту панели
    /// (`height`, 0 — по умолчанию). `queries` — недавние запросы поиска по
    /// истории, новые в начале. Ответа нет: состояние приходит при подключении
    /// и после каждого изменения.
    GitStateSet {
        session: String,
        open: bool,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        queries: Vec<String>,
    },
    /// Перенести коммит `hash` в текущую ветку репозитория сессии `session`
    /// (cherry-pick). Ответ — `AgentMsg::CherryPick`.
    CherryPick {
        id: String,
        session: String,
        hash: String,
    },
    /// Сверить ветку сессии `session` с upstream и выполнить над ней `action`:
    /// `fetch`, `pull_ff`, `pull_rebase`, `pull_merge` или `push`. Всё
    /// выполняется в каталоге сессии (`git -C`), поэтому worktree тянет и
    /// отправляет только свою ветку и свои файлы. Ответ — `AgentMsg::GitSync`.
    GitSync {
        id: String,
        session: String,
        action: GitSyncAction,
        /// `fetch` по кнопке: не соблюдать трёхминутный шаг автоматических
        /// обновлений. Остальным действиям не нужен.
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
    /// Прислать подробности коммита `hash` репозитория сессии `session` — для
    /// панели справа от истории. `base` — родитель самого старого коммита,
    /// когда в истории выбрано несколько: тогда `hash` — последний по дате из
    /// них, а подробности — общий дифф выбора с его текстом, автором и временем.
    /// Пусто — один коммит. Ответ — `AgentMsg::Commit`.
    Commit {
        id: String,
        session: String,
        hash: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        base: String,
    },
    /// Прислать патч файла `path` (и прежнего `orig` у переименования) из
    /// коммита `hash` — для вкладки диффа. `base` — начало диапазона у общего
    /// диффа нескольких коммитов; пусто — патч одного коммита. Ответ —
    /// `AgentMsg::CommitDiff`.
    CommitDiff {
        id: String,
        session: String,
        hash: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        base: String,
        path: String,
        #[serde(default)]
        orig: String,
    },
    /// Найти определение символа `name`, на который нажали в файле `path`
    /// (строка `line`) — для перехода к объявлению. `commit` — файл из коммита
    /// (клик по диффу), пусто — рабочая копия. Ответ — `AgentMsg::Definition`.
    Definition {
        id: String,
        session: String,
        path: String,
        name: String,
        #[serde(default)]
        line: u32,
        #[serde(default)]
        column: u32,
        /// Имя стоит после точки (`obj.name`): это поле или метод, а не
        /// локальная переменная с таким же именем.
        #[serde(default)]
        member: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        commit: String,
    },
    /// Найти все использования символа `name` из файла `path` (строка `line`)
    /// — для панели результатов поиска. `commit` — файл из коммита (запрос из
    /// диффа), пусто — рабочая копия. Ответ — `AgentMsg::Usages`.
    Usages {
        id: String,
        session: String,
        path: String,
        name: String,
        #[serde(default)]
        line: u32,
        #[serde(default)]
        column: u32,
        /// Имя стоит после точки (`obj.name`): это поле или метод, а не
        /// локальная переменная с таким же именем.
        #[serde(default)]
        member: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        commit: String,
    },
    /// Содержимое файла `path` в коммите `hash` — для вкладки файла из диффа.
    /// Ответ — `AgentMsg::CommitFile`.
    CommitFile {
        id: String,
        session: String,
        hash: String,
        path: String,
    },
    /// Переключить сессию `session` на модель `provider`/`model`.
    SetModel {
        id: String,
        session: String,
        provider: String,
        model: String,
    },
    /// Снять экраны машины агента (все мониторы). Ответ — `AgentMsg::Screen` на
    /// каждый экран, затем `AgentMsg::Screens`.
    Screens {
        id: String,
    },
    /// Прислать избранные сообщения сессии `session`: они хранятся у агента,
    /// чтобы быть общими для браузеров и устройств.
    Favorites {
        session: String,
    },
    /// Добавить сообщение `item` в избранное сессии `session` (`on`) или убрать
    /// его оттуда. Ответ — `AgentMsg::Favorites` с обновлённым списком. Текст и
    /// время приходят от панели: в списке нужно начало сообщения, а лента у
    /// агента может быть не загружена целиком. `of` — сообщение, из которого
    /// выделен фрагмент (пусто для сообщения целиком).
    Favorite {
        session: String,
        item: String,
        on: bool,
        #[serde(default)]
        ts: i64,
        role: String,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        of: String,
    },
    /// Сохранить подписку устройства на push-уведомления (`on`) или удалить её.
    /// Ответа нет: весь список агент присылает при подключении (`PushSubs`).
    PushSub {
        sub: PushSub,
        on: bool,
    },
    /// Прислать состояние списка сессий: закреплённые сессии и свёрнутые
    /// проекты. Хранится у агента, поэтому одинаково во всех браузерах и
    /// устройствах. Ответ — `AgentMsg::SessionList`.
    SessionList,
    /// Закрепить сессию `session` (`on`) или открепить её. Ответ —
    /// `AgentMsg::SessionList` с обновлённым состоянием.
    PinSession {
        session: String,
        on: bool,
    },
    /// Свернуть проект `project` (`on`) или раскрыть его. Ключ проекта —
    /// `repo:<адрес>` или `dir:<путь>`, как его считает панель. Ответ —
    /// `AgentMsg::SessionList` с обновлённым состоянием.
    CollapseProject {
        project: String,
        on: bool,
    },
    /// Свернуть копии сессии `session` (`on`) или раскрыть их. Ответ —
    /// `AgentMsg::SessionList` с обновлённым состоянием.
    CollapseSession {
        session: String,
        on: bool,
    },
    /// Прислать черновик сессии `session`: он хранится у агента, чтобы быть
    /// общим для браузеров и устройств. Ответ — `AgentMsg::Draft`.
    Drafts {
        session: String,
    },
    /// Сохранить черновик сессии `session` (пустой `text` — стереть). Ответ —
    /// `AgentMsg::Draft` с сохранённым текстом: он уходит всем наблюдателям,
    /// поэтому недописанное сообщение видно и на других устройствах.
    Draft {
        session: String,
        text: String,
    },
    /// Прислать сохранённое место чтения ленты `session`: оно хранится у агента,
    /// чтобы сессия открывалась там, где её читали, на любом устройстве.
    /// Ответ — `AgentMsg::Scroll` для того браузера, который спросил.
    Scrolls {
        id: String,
        session: String,
    },
    /// Запомнить место чтения ленты `session`. Ответа нет: место нужно тому, кто
    /// откроет сессию позже, а не тому, кто сейчас прокручивает.
    ScrollSet {
        session: String,
        pos: ScrollPos,
    },
    /// Прислать свёрнутые ходы ленты `session`: они хранятся у агента, чтобы
    /// свёрнутость была одна на все устройства. Ответ — `AgentMsg::Folds`.
    Folds {
        session: String,
    },
    /// Запомнить состояние ходов ленты `session` — полный список `states`.
    /// Ответа нет: обновлённый список агент присылает всем, у кого открыта
    /// сессия, как и черновик.
    FoldsSet {
        session: String,
        #[serde(default)]
        states: Vec<FoldState>,
    },
    /// Запомнить место прокрутки списка сессий. `ts` — время записи (мс с эпохи
    /// Unix): по нему агенты и сервер выбирают более свежее место.
    ListScroll {
        pos: ScrollPos,
        ts: i64,
    },
    /// Запомнить ширину списка сессий: её тянут за правый край панели.
    /// `width` 0 — ширина по умолчанию, `ts` — время записи. Ширина одна на
    /// пользователя, поэтому её получают все его агенты и хранят у себя.
    ListWidth {
        width: u32,
        ts: i64,
    },
    Language { language: UiLanguage, ts: i64 },
    /// Прислать отложенные сообщения сессии `session`. Ответ — `AgentMsg::Schedules`.
    Schedules {
        session: String,
    },
    /// Отложить сообщение `text` в сессию `session`. `kind` — `time` (отправить
    /// в `at`, мс с эпохи Unix) или `turn` (сразу после конца текущего хода).
    /// Ответ — `AgentMsg::Result`, затем полный список `AgentMsg::Schedules`.
    ScheduleAdd {
        id: String,
        session: String,
        text: String,
        kind: String,
        #[serde(default)]
        at: i64,
    },
    /// Убрать отложенное сообщение `schedule` сессии `session`, пока агент его не
    /// отправил. Ответ — `AgentMsg::Result`, затем полный список.
    ScheduleDelete {
        id: String,
        session: String,
        schedule: String,
    },
    /// Отправить отложенное сообщение `schedule` сессии `session` сейчас, не
    /// дожидаясь времени. Ответ — `AgentMsg::Result`, затем полный список.
    ScheduleNow {
        id: String,
        session: String,
        schedule: String,
    },
    /// Открыть (`open`) или закрыть нижнюю панель терминала у сессии `session`,
    /// задать её высоту (`height`, 0 — по умолчанию) и флажок «под
    /// администратором» (`admin`). Ответа нет: состояние приходит при
    /// подключении и после каждого изменения, как у панели Git.
    TerminalStateSet {
        session: String,
        open: bool,
        #[serde(default)]
        height: u32,
        #[serde(default)]
        admin: bool,
    },
    /// Выполнить команду `command` в каталоге сессии `session`. `admin` —
    /// запустить от имени администратора. Вывод приходит порциями в
    /// `AgentMsg::TerminalOutput` с тем же `id`.
    TerminalRun {
        id: String,
        session: String,
        command: String,
        #[serde(default)]
        admin: bool,
    },
    /// Остановить команду `id`: агент завершает её процесс и присылает
    /// последнюю порцию вывода с `done`.
    TerminalStop {
        id: String,
    },
    /// Запомнить ссылку на просмотр сессии `session`: `key` — SHA-256 её
    /// токена. Прежняя ссылка этой сессии заменяется. Ответа нет.
    ShareSet {
        session: String,
        key: String,
        expires_at: i64,
    },
    /// Убрать ссылки на просмотр сессии `session`. Ответа нет.
    ShareRemove {
        session: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiLanguage {
    #[default]
    Ru,
    En,
}
