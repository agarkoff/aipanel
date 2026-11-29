//! Разбор транскрипта Claude Code: что записано в `.jsonl` — сообщения,
//! вызовы инструментов, диффы, очередь и токены хода. Здесь только чтение
//! файла и превращение строк в элементы ленты; состояние сессий — в `mod.rs`.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::SystemTime,
};

use aipanel_proto::{Item, TotalUsage, TurnUsage};
use serde::Deserialize;
use serde_json::Value;

use crate::util::{
    create_diff, edit_diff, is_subagent_tool, parse_iso_ms, pretty_json, to_ms, tool_text,
    truncate,
};

use super::{St, HEAD_META_BYTES, TAIL_META_BYTES, TURN_CHUNK, TURN_MAX_BYTES};

#[derive(Clone, Default)]
pub(super) struct TailMeta {
    pub(super) title: Option<String>,
    pub(super) cwd: Option<String>,
    /// Время последней записи транскрипта (мс от эпохи), а не mtime файла:
    /// живой CLI «касается» файла раз в час, даже когда новых сообщений нет.
    pub(super) updated: i64,
    /// Модель последнего ответа ассистента.
    pub(super) model: Option<String>,
}

pub(super) struct TurnCache {
    /// Смещение строки с запросом пользователя, с которого начался ход.
    at: Option<u64>,
    mtime: SystemTime,
    usage: Option<TurnUsage>,
}

/// Границы подагента по строкам его транскрипта: первая и последняя метка
/// времени. По ним панель считает полное время работы.
#[derive(Clone, Copy, Default)]
pub(super) struct SubTimes {
    pub(super) started_at: i64,
    pub(super) ended_at: i64,
}

/// Накопленные токены подагента. Его транскрипт дописывается, поэтому читаем
/// только новые строки и помним, что уже сложено.
#[derive(Default)]
pub(super) struct SubTurn {
    mtime: Option<SystemTime>,
    /// Сколько байт файла разобрано: с этого места читается продолжение.
    len: u64,
    usage: Option<TurnUsage>,
    /// Выход по ответам: одна запись на `message.id`, хотя ответ пишется
    /// несколькими строками с одинаковым usage.
    outputs: HashMap<String, u64>,
    times: SubTimes,
}

/// Токены и границы подагента: его прогон — это весь транскрипт `agent-<id>.jsonl`.
/// Вход — контекст последнего ответа, выход — сумма по всем ответам.
pub(super) fn sub_turn(st: &mut St, path: &Path) -> (Option<TurnUsage>, SubTimes) {
    let Ok(md) = fs::metadata(path) else {
        return (None, SubTimes::default());
    };
    let mtime = md.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let len = md.len();
    let cache = st.sub_turns.entry(path.to_owned()).or_default();
    if cache.mtime == Some(mtime) && cache.len == len {
        return (cache.usage.clone(), cache.times);
    }
    // Файл читается байтами, а строки дописываются целиком: недописанную
    // строку оставляем до следующего раза, иначе смещение разъедется.
    let from = if cache.mtime.is_some() && cache.len <= len {
        cache.len
    } else {
        0
    };
    if from == 0 {
        cache.outputs.clear();
        cache.usage = None;
        cache.times = SubTimes::default();
    }
    let data = read_range(path, from, len);
    cache.len = from
        + usage_lines(
            &data,
            &mut cache.usage,
            &mut cache.outputs,
            &mut cache.times,
        );
    cache.mtime = Some(mtime);
    (cache.usage.clone(), cache.times)
}

/// Складывает токены ответов из куска транскрипта и двигает границы подагента.
/// Возвращает число байт до последней завершённой строки: её продолжение
/// дочитается в следующий раз.
pub(super) fn usage_lines(
    data: &[u8],
    usage: &mut Option<TurnUsage>,
    outputs: &mut HashMap<String, u64>,
    times: &mut SubTimes,
) -> u64 {
    let mut pos = 0;
    let mut consumed = 0;
    while let Some(nl) = data[pos..].iter().position(|&b| b == b'\n') {
        let line = &data[pos..pos + nl];
        pos += nl + 1;
        consumed = pos;
        let ts = line_ts_bytes(line);
        if ts > 0 {
            if times.started_at == 0 {
                times.started_at = ts;
            }
            times.ended_at = times.ended_at.max(ts);
        }
        if !has(line, b"\"type\":\"assistant\"") {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let u = &v["message"]["usage"];
        let (Some(id), Some(out)) = (v["message"]["id"].as_str(), u["output_tokens"].as_u64())
        else {
            continue;
        };
        let count = |key: &str| u[key].as_u64().unwrap_or(0);
        let turn = usage.get_or_insert_with(|| TurnUsage {
            started_at: ts,
            input: 0,
            output: 0,
        });
        turn.input = count("input_tokens")
            + count("cache_read_input_tokens")
            + count("cache_creation_input_tokens");
        let slot = outputs.entry(id.to_owned()).or_insert(0);
        if out > *slot {
            // Ответ пишется несколькими строками с одинаковым usage: выход
            // прибавляется только на разницу с уже учтённым.
            turn.output += out - *slot;
            *slot = out;
        }
    }
    consumed as u64
}

/// Накопленные токены сессии за всё время: сумма по всем ответам её транскрипта
/// и место, до которого файл прочитан. Транскрипт дописывается, поэтому
/// дочитываются только новые строки.
#[derive(Default)]
pub(super) struct Total {
    /// Сколько байт файла разобрано: с этого места читается продолжение.
    len: u64,
    /// Ответ пишется несколькими строками с одним `message.id` и одним usage,
    /// поэтому каждый ответ входит в сумму один раз: id ответа → (вход, выход).
    replies: HashMap<String, [u64; 2]>,
    /// Сумма входных токенов всех ответов вместе с кешем.
    input: u64,
    /// Сумма выходных токенов всех ответов.
    output: u64,
    /// Последняя полная сумма: показывается и тогда, когда файл дочитывается.
    usage: Option<TotalUsage>,
}

/// Строка ответа ровно в том объёме, какой нужен, чтобы учесть её токены: текст
/// и вызовы не разбираются в дерево. Числа бывают `null` — это ноль.
#[derive(Deserialize)]
struct ReplyHead<'a> {
    #[serde(default, rename = "type")]
    kind: Option<&'a str>,
    #[serde(default, rename = "isSidechain")]
    sidechain: Option<bool>,
    #[serde(default)]
    message: Option<ReplyMessage>,
}

#[derive(Deserialize)]
struct ReplyMessage {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    usage: Option<ReplyTokens>,
}

#[derive(Default, Deserialize)]
struct ReplyTokens {
    #[serde(default, rename = "input_tokens")]
    input: Option<u64>,
    #[serde(default, rename = "cache_creation_input_tokens")]
    created: Option<u64>,
    #[serde(default, rename = "cache_read_input_tokens")]
    read: Option<u64>,
    #[serde(default, rename = "output_tokens")]
    output: Option<u64>,
}

/// Дочитывает транскрипт не больше чем на `limit` байт и складывает токены его
/// ответов (см. [`count_replies`]). Возвращает, сколько байт разобрано за этот
/// раз, и сумму — но только целиком: пока файл прочитан не до конца, остаётся
/// прежняя полная сумма, а не растущая на глазах. Файл стал короче — его
/// переписали, и счёт начинается заново.
pub(super) fn total_usage(
    cache: &mut Total,
    path: &Path,
    len: u64,
    limit: u64,
) -> (u64, Option<TotalUsage>) {
    if len < cache.len {
        *cache = Total::default();
    }
    let start = cache.len;
    if limit == 0 || len == start {
        return (0, cache.usage);
    }
    let mut end = len.min(start.saturating_add(limit));
    loop {
        let data = read_range(path, start, end);
        let consumed = count_replies(&data, cache);
        if consumed > 0 || end >= len {
            cache.len = start + consumed;
            break;
        }
        // В куске нет ни одной целой строки: одна строка длиннее куска. Без
        // этого предела чтения сумма не сдвинулась бы никогда.
        end = len.min(start + (end - start) * 2);
    }
    if cache.len >= len {
        cache.usage = (cache.input > 0 || cache.output > 0).then_some(TotalUsage {
            input: cache.input,
            output: cache.output,
        });
    }
    (cache.len - start, cache.usage)
}

/// Складывает токены ответов из целых строк куска. Записи подагентов
/// (`isSidechain`) не считаются: у подагента свой счёт. Возвращает, сколько
/// байт занимают целые строки: недописанная последняя дождётся продолжения.
fn count_replies(data: &[u8], cache: &mut Total) -> u64 {
    let mut consumed = 0;
    let mut rest = data;
    while let Some(nl) = rest.iter().position(|&b| b == b'\n') {
        let line = &rest[..nl];
        rest = &rest[nl + 1..];
        consumed += nl as u64 + 1;
        // Быстрый отсев: служебных строк больше, и именно они бывают огромными.
        if !has(line, b"\"type\":\"assistant\"") {
            continue;
        }
        let Ok(head) = serde_json::from_slice::<ReplyHead>(line) else {
            continue;
        };
        if head.kind != Some("assistant") || head.sidechain == Some(true) {
            continue;
        }
        let Some(reply) = head.message else {
            continue;
        };
        let (Some(id), Some(usage)) = (reply.id, reply.usage) else {
            continue;
        };
        let context = usage.input.unwrap_or(0) + usage.created.unwrap_or(0) + usage.read.unwrap_or(0);
        let output = usage.output.unwrap_or(0);
        // На случай, если строки одного ответа разошлись в цифрах: в сумму идёт
        // наибольшая из них.
        let slot = cache.replies.entry(id).or_insert([0, 0]);
        cache.input += context.saturating_sub(slot[0]);
        cache.output += output.saturating_sub(slot[1]);
        *slot = [slot[0].max(context), slot[1].max(output)];
    }
    consumed
}

/// Метка времени строки транскрипта без выделения памяти.
fn line_ts_bytes(line: &[u8]) -> i64 {
    const KEY: &[u8] = b"\"timestamp\":\"";
    let Some(idx) = line.windows(KEY.len()).position(|w| w == KEY) else {
        return 0;
    };
    let rest = &line[idx + KEY.len()..];
    let Some(end) = rest.iter().position(|&b| b == b'"') else {
        return 0;
    };
    std::str::from_utf8(&rest[..end]).map_or(0, parse_iso_ms)
}

/// Название и каталог сессии из хвоста (и при необходимости начала) транскрипта.
pub(super) fn tail_meta(st: &mut St, path: &Path, mtime: SystemTime) -> TailMeta {
    if let Some((cached, meta)) = st.tails.get(path) {
        if *cached == mtime {
            return meta.clone();
        }
    }
    let mut meta = TailMeta::default();
    let len = fs::metadata(path).map_or(0, |m| m.len());
    let start = len.saturating_sub(TAIL_META_BYTES);
    let tail = read_range(path, start, len);
    let text = String::from_utf8_lossy(&tail);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    for line in lines.iter().rev() {
        if meta.updated == 0 {
            meta.updated = line_ts(line);
        }
        scan_meta(line, &mut meta);
        if meta.model.is_none() {
            meta.model = line_model(line);
        }
        if meta.title.is_some() && meta.cwd.is_some() && meta.updated > 0 && meta.model.is_some() {
            break;
        }
    }
    if meta.cwd.is_none() && start > 0 {
        let head = read_range(path, 0, HEAD_META_BYTES.min(len));
        let text = String::from_utf8_lossy(&head);
        for line in text.lines() {
            scan_meta(line, &mut meta);
            if meta.cwd.is_some() {
                break;
            }
        }
    }
    st.tails.insert(path.to_owned(), (mtime, meta.clone()));
    meta
}

/// Токены текущего хода по транскрипту. Результат пересчитывается только при
/// смене mtime; смещение запроса, с которого начался ход, запоминается, чтобы
/// не искать его заново при каждой дописанной строке.
pub(super) fn turn_usage(st: &mut St, path: &Path, mtime: SystemTime) -> Option<TurnUsage> {
    if let Some(c) = st.turns.get(path).filter(|c| c.mtime == mtime) {
        return c.usage.clone();
    }
    let len = fs::metadata(path).map_or(0, |m| m.len());
    let prev = st.turns.get(path).and_then(|c| c.at);
    let (at, usage) = read_turn(path, len, prev);
    st.turns.insert(
        path.to_owned(),
        TurnCache {
            at,
            mtime,
            usage: usage.clone(),
        },
    );
    usage
}

pub(super) fn read_turn(
    path: &Path,
    len: u64,
    prev: Option<u64>,
) -> (Option<u64>, Option<TurnUsage>) {
    // Запомненный запрос годится, пока на его месте всё ещё лежит запрос: файл
    // могли переписать или обрезать.
    if let Some(from) = prev.filter(|&p| p < len) {
        if let Some((at, usage)) = sum_turn(&read_range(path, from, len), from) {
            return (Some(at), Some(usage));
        }
    }
    let Some(from) = find_prompt(path, len) else {
        return (None, None);
    };
    match sum_turn(&read_range(path, from, len), from) {
        Some((at, usage)) => (Some(at), Some(usage)),
        None => (None, None),
    }
}

pub(super) fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Строка транскрипта, с которой начинается ход: запрос самого пользователя, а не
/// результат вызова инструмента, служебная вставка или запись подагента.
pub(super) fn is_prompt(line: &[u8]) -> bool {
    has(line, b"\"type\":\"user\"")
        && !has(line, b"\"type\":\"tool_result\"")
        && !has(line, b"\"isMeta\":true")
        && !has(line, b"\"isSidechain\":true")
        && !has(line, b"\"isCompactSummary\":true")
}

/// Смещение последнего запроса пользователя; ищет назад от конца файла.
pub(super) fn find_prompt(path: &Path, len: u64) -> Option<u64> {
    let floor = len.saturating_sub(TURN_MAX_BYTES);
    let mut end = len;
    let mut chunk = TURN_CHUNK;
    while end > floor {
        let start = end.saturating_sub(chunk).max(floor);
        let data = read_range(path, start, end);
        let mut lines: Vec<(u64, &[u8])> = Vec::new();
        let mut pos = 0u64;
        for line in data.split(|&b| b == b'\n') {
            lines.push((pos, line));
            pos += line.len() as u64 + 1;
        }
        // Первая строка куска может начинаться в предыдущем: её разбирает следующий круг.
        let whole_from = usize::from(start > 0);
        for (pos, line) in lines.iter().skip(whole_from).rev() {
            if is_prompt(line) {
                return Some(start + pos);
            }
        }
        if start == 0 {
            return None;
        }
        if lines.len() == 1 {
            // В куске нет ни одного перевода строки: одна огромная строка. Берём кусок больше.
            chunk *= 2;
        } else {
            end = start + lines[1].0;
        }
    }
    None
}

/// Смещение в транскрипте, до которого (не включая) сохраняется переписка, если
/// копия делается по сообщение с id элемента ленты `item` (`<uuid>:<часть>`).
///
/// Копия кончается целым ходом, а не посреди шага: ответ может быть записан
/// несколькими строками с одним `message.id` (мысль, вызов, текст), а ход с
/// вызовом инструмента продолжается его результатом и ответом на него. Копия,
/// оборванная на мысли или на вызове без ответа, не продолжится — поэтому
/// берутся все строки выбранного сообщения и записи до первого ответа без
/// вызовов, а следующий запрос человека уже не входит.
pub(super) fn fork_end(raw: &str, item: &str) -> Result<usize, String> {
    let uuid = item.rsplit_once(':').map(|(u, _)| u).unwrap_or_default();
    if uuid.is_empty() {
        return Err(format!("некорректный идентификатор сообщения: {item}"));
    }
    let lines = fork_lines(raw);
    let Some(at) = lines.iter().position(|l| l.uuid == uuid) else {
        return Err(format!("сообщение не найдено в переписке: {item}"));
    };
    // Ответ пишется построчно, но это одно сообщение API: выделение в мысли или в
    // вызове не должно обрывать копию посреди него.
    let mut last = at;
    if lines[at].role == ForkRole::Answer {
        while last + 1 < lines.len()
            && lines[last + 1].role == ForkRole::Answer
            && lines[last + 1].message.is_some()
            && lines[last + 1].message == lines[at].message
        {
            last += 1;
        }
    }
    // Ход на выбранном сообщении кончен: ответ без вызовов или запрос человека.
    let open = match lines[last].role {
        ForkRole::Answer => lines[at..=last].iter().any(|l| l.tool_use),
        ForkRole::ToolResult => true,
        _ => false,
    };
    if !open {
        return Ok(lines[last].end);
    }
    let mut i = last + 1;
    while i < lines.len() {
        match lines[i].role {
            ForkRole::Prompt => return Ok(lines[i].start),
            ForkRole::ToolResult | ForkRole::Skip => i += 1,
            ForkRole::Answer => {
                let mut j = i;
                while j + 1 < lines.len()
                    && lines[j + 1].role == ForkRole::Answer
                    && lines[j + 1].message.is_some()
                    && lines[j + 1].message == lines[i].message
                {
                    j += 1;
                }
                if lines[i..=j].iter().any(|l| l.tool_use) {
                    i = j + 1;
                } else {
                    // Ответ на вызов: им ход и кончается.
                    return Ok(lines[j].end);
                }
            }
        }
    }
    Ok(lines.last().map_or(0, |l| l.end))
}

/// Роль строки транскрипта для границы копии.
#[derive(Clone, Copy, PartialEq)]
enum ForkRole {
    /// Ответ агента (одно сообщение API, возможно из нескольких строк).
    Answer,
    /// Запрос человека: строка, с которой начинается ход.
    Prompt,
    /// Результат вызова инструмента — это ещё тот же ход.
    ToolResult,
    /// Служебная запись, запись подагента или не сообщение вовсе.
    Skip,
}

struct ForkLine {
    start: usize,
    end: usize,
    uuid: String,
    /// `message.id` ответа: по нему строки одного сообщения собираются вместе.
    message: Option<String>,
    tool_use: bool,
    role: ForkRole,
}

/// Разбирает транскрипт на строки с их ролью: только по ним видно, где кончается
/// ход. Служебные строки разбирать незачем — их роль известна по началу.
fn fork_lines(raw: &str) -> Vec<ForkLine> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    for line in raw.split_inclusive('\n') {
        let start = pos;
        let end = pos + line.len();
        pos = end;
        let bytes = line.as_bytes();
        let skip = || ForkLine {
            start,
            end,
            uuid: String::new(),
            message: None,
            tool_use: false,
            role: ForkRole::Skip,
        };
        if !has(bytes, b"\"type\":\"assistant\"") && !has(bytes, b"\"type\":\"user\"") {
            out.push(skip());
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line.trim_end()) else {
            out.push(skip());
            continue;
        };
        let side = v["isSidechain"].as_bool() == Some(true) || v["isMeta"].as_bool() == Some(true);
        let role = if side {
            ForkRole::Skip
        } else if v["type"].as_str() == Some("assistant") {
            ForkRole::Answer
        } else if has(bytes, b"\"type\":\"tool_result\"") {
            ForkRole::ToolResult
        } else {
            ForkRole::Prompt
        };
        out.push(ForkLine {
            start,
            end,
            uuid: v["uuid"].as_str().unwrap_or_default().to_owned(),
            message: v["message"]["id"]
                .as_str()
                .filter(|m| !m.is_empty())
                .map(str::to_owned),
            tool_use: has(bytes, b"\"type\":\"tool_use\""),
            role,
        });
    }
    out
}

/// Складывает токены хода из записей, начиная с запроса пользователя в `data`
/// (`base` — его смещение в файле). Новый запрос внутри куска начинает ход заново.
/// `None`, если кусок начинается не с запроса. Недописанная последняя строка
/// пропускается: её подхватит следующий разбор.
pub(super) fn sum_turn(data: &[u8], base: u64) -> Option<(u64, TurnUsage)> {
    let mut at = base;
    let mut usage: Option<TurnUsage> = None;
    // Ответ пишется в транскрипт несколькими записями с одним message.id и одинаковым
    // usage (отдельно мысль, текст, вызов): считаем его один раз.
    let mut outputs: HashMap<String, u64> = HashMap::new();
    let mut pos = 0usize;
    let mut parts = data.split(|&b| b == b'\n').peekable();
    while let Some(line) = parts.next() {
        let offset = pos;
        pos += line.len() + 1;
        if parts.peek().is_none() {
            break;
        }
        if is_prompt(line) {
            at = base + offset as u64;
            usage = Some(TurnUsage {
                started_at: line_ts(&String::from_utf8_lossy(line)),
                input: 0,
                output: 0,
            });
            outputs.clear();
            continue;
        }
        let turn = usage.as_mut()?;
        if !has(line, b"\"type\":\"assistant\"") || has(line, b"\"isSidechain\":true") {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let u = &v["message"]["usage"];
        let (Some(id), Some(out)) = (v["message"]["id"].as_str(), u["output_tokens"].as_u64())
        else {
            continue;
        };
        let count = |key: &str| u[key].as_u64().unwrap_or(0);
        turn.input = count("input_tokens")
            + count("cache_read_input_tokens")
            + count("cache_creation_input_tokens");
        let slot = outputs.entry(id.to_owned()).or_insert(0);
        *slot = (*slot).max(out);
        turn.output = outputs.values().sum();
    }
    usage.map(|u| (at, u))
}

/// Время последней записи транскрипта; mtime — запасной вариант, если в файле
/// не нашлось ни одной записи с меткой времени.
pub(super) fn last_update(meta: &TailMeta, mtime: SystemTime) -> i64 {
    if meta.updated > 0 {
        meta.updated
    } else {
        to_ms(mtime)
    }
}

/// Метка времени записи транскрипта: `"timestamp":"2026-11-15T03:48:19.364Z"`.
pub(super) fn line_ts(line: &str) -> i64 {
    const KEY: &str = "\"timestamp\":\"";
    let Some(idx) = line.find(KEY) else { return 0 };
    let rest = &line[idx + KEY.len()..];
    let Some(end) = rest.find('"') else { return 0 };
    parse_iso_ms(&rest[..end])
}

/// Модель ответа ассистента: `"type":"assistant"` и `"model":"claude-…"` внутри `message`.
/// Ищется по подстроке, чтобы не разбирать длинные строки с ответами целиком.
/// Служебные ответы самого CLI (`<synthetic>`) моделью не считаются.
pub(super) fn line_model(line: &str) -> Option<String> {
    const KEY: &str = "\"model\":\"";
    if !line.contains("\"type\":\"assistant\"") {
        return None;
    }
    let rest = &line[line.find(KEY)? + KEY.len()..];
    let model = &rest[..rest.find('"')?];
    (!model.is_empty() && !model.starts_with('<')).then(|| model.to_owned())
}

pub(super) fn scan_meta(line: &str, meta: &mut TailMeta) {
    let titled = meta.title.is_none()
        && (line.contains("\"type\":\"ai-title\"") || line.contains("\"type\":\"custom-title\""));
    let has_cwd = meta.cwd.is_none() && line.len() < 30_000 && line.contains("\"cwd\":\"");
    if !titled && !has_cwd {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if titled {
        meta.title = v["customTitle"]
            .as_str()
            .or(v["aiTitle"].as_str())
            .map(str::to_owned);
    }
    if has_cwd {
        meta.cwd = v["cwd"].as_str().map(str::to_owned);
    }
}

pub(super) fn read_range(path: &Path, start: u64, end: u64) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Ok(mut f) = fs::File::open(path) {
        if f.seek(SeekFrom::Start(start)).is_ok() {
            let _ = f.take(end.saturating_sub(start)).read_to_end(&mut buf);
        }
    }
    buf
}

/// Сообщения транскрипта, в которых есть `query_lower`, от новых к старым.
///
/// Читается хвост файла: поиск нужен в первую очередь по недавнему, а
/// транскрипты бывают в сотни мегабайт. `stop` проверяется между строками:
/// пока идёт чтение, в панели могли набрать другой запрос.
pub(super) fn search_items(
    path: &Path,
    query_lower: &str,
    limit: usize,
    max_bytes: u64,
    stop: &dyn Fn() -> bool,
) -> Vec<Item> {
    let Ok(len) = fs::metadata(path).map(|m| m.len()) else {
        return Vec::new();
    };
    let start = len.saturating_sub(max_bytes);
    let buf = read_range(path, start, len);
    let mut out = Vec::new();
    let mut opts = ParseOpts::default();
    let lines: Vec<&[u8]> = buf.split(|b| *b == b'\n').collect();
    // Первая строка куска может начинаться с середины: её пропускаем.
    for (i, line) in lines.iter().enumerate().rev() {
        if stop() || out.len() >= limit {
            break;
        }
        if i == 0 && start > 0 {
            continue;
        }
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let mut items = Vec::new();
        parse_line_opts(line, &mut items, &mut opts);
        // В строке элементы идут в порядке письма; в списке нужны новые первыми.
        for item in items.iter().rev() {
            if out.len() >= limit {
                break;
            }
            if crate::search::find_ci(&crate::search::plain(&item.text), query_lower).is_some() {
                out.push(item.clone());
            }
        }
    }
    out
}

/// Что разбирать при чтении строк транскрипта.
#[derive(Default)]
pub(super) struct ParseOpts<'a> {
    /// id вызовов подагентов (`tool_use.id`) из файлов
    /// `<id>/subagents/*.meta.json` и id самих подагентов. По этой связи карточка
    /// вызова и её итог получают ссылку на ленту подагента, даже если файл
    /// метаданных появился позже самой строки вызова.
    pub(super) subs: Option<&'a HashMap<String, String>>,
    /// Разбирать записи подагента: в его транскрипте все строки помечены
    /// `isSidechain`, а в ленте сессии такие строки пропускаются.
    pub(super) sidechain: bool,
    /// id вызовов подагентов, встреченных в этом куске: по ним итог относится
    /// к карточке, даже когда связи из метаданных ещё нет.
    pub(super) seen: HashSet<String>,
}

/// Читает `[start, end)` и разбирает только завершённые строки. Возвращает
/// элементы, число обработанных байт и смещение в файле, с которого начинаются
/// оставленные элементы (конец прочитанного, если оставлено пусто).
///
/// `max_items` ограничивает размер ленты, которую панель получает сразу; обрезка
/// идёт по строкам, чтобы смещение начала оставшегося было точным — с него
/// продолжится догрузка ранних сообщений.
pub(super) fn read_items(
    path: &Path,
    start: u64,
    end: u64,
    skip_first: bool,
    max_items: usize,
    mut opts: ParseOpts,
) -> (Vec<Item>, u64, u64) {
    let (items, _, consumed, begin) =
        read_feed(path, start, end, skip_first, max_items, None, &mut opts);
    (items, consumed, begin)
}

/// Очередь сообщений Claude Code по строкам `queue-operation` транскрипта.
///
/// Сообщение, набранное, пока модель занята (идёт долгий инструмент), Claude Code
/// сразу пишет строкой `enqueue`, а в ход вкладывает (`queued_command`) только
/// когда инструмент закончится. Чтобы панель показала его сразу, `enqueue` даёт
/// элемент «в очереди», а когда сообщение покидает очередь — `remove` (вложено
/// в ход), `dequeue` (ушло новым запросом, всегда голова очереди) или `popAll`
/// (Esc вернул очередь в поле ввода), — элемент убирается. Настоящее сообщение
/// затем приходит обычной строкой.
///
/// В очереди лежат и уведомления фоновых задач: их не показываем, но учитываем,
/// иначе `dequeue` снял бы не тот элемент.
#[derive(Default)]
pub(crate) struct Queue {
    /// Идентификатор показанного элемента ленты (по смещению строки `enqueue`;
    /// `None` у служебных) и содержимое.
    pending: VecDeque<(Option<String>, Value)>,
}

impl Queue {
    /// Разбирает строку `queue-operation`: новый элемент «в очереди» и/или
    /// идентификаторы элементов, покинувших очередь.
    fn apply(&mut self, line: &str, at: u64, items: &mut Vec<Item>, gone: &mut Vec<String>) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if v["type"].as_str() != Some("queue-operation") {
            return;
        }
        let content = &v["content"];
        match v["operation"].as_str() {
            Some("enqueue") => {
                let text = content.as_str().unwrap_or_default();
                // Служебное (уведомления задач, команды харнесса) начинается с тега.
                if text.trim().is_empty() || text.trim_start().starts_with('<') {
                    self.pending.push_back((None, content.clone()));
                    return;
                }
                let id = format!("cq:{at}");
                self.pending.push_back((Some(id.clone()), content.clone()));
                items.push(Item {
                    id,
                    ts: v["timestamp"].as_str().map_or(0, parse_iso_ms),
                    role: "user".into(),
                    kind: "queued".into(),
                    text: text.to_owned(),
                    tool: None,
                    sub: None,
                    after: None,
                });
            }
            Some("dequeue") => gone.extend(self.pending.pop_front().and_then(|(id, _)| id)),
            Some("remove") => {
                if let Some(i) = self.pending.iter().position(|(_, c)| c == content) {
                    gone.extend(self.pending.remove(i).and_then(|(id, _)| id));
                }
            }
            Some("popAll") => gone.extend(self.pending.drain(..).filter_map(|(id, _)| id)),
            _ => {}
        }
    }
}

/// То же, что `read_items`, но с учётом очереди сообщений (см. [`Queue`]), если
/// она передана. Вторым значением — идентификаторы элементов «в очереди» из
/// прошлых кусков, которые панель должна убрать.
pub(super) fn read_feed(
    path: &Path,
    start: u64,
    end: u64,
    skip_first: bool,
    max_items: usize,
    mut queue: Option<&mut Queue>,
    opts: &mut ParseOpts,
) -> (Vec<Item>, Vec<String>, u64, u64) {
    let buf = read_range(path, start, end);
    let Some(last_nl) = buf.iter().rposition(|b| *b == b'\n') else {
        return (Vec::new(), Vec::new(), 0, start);
    };
    let mut lines: Vec<(u64, Vec<Item>)> = Vec::new();
    let mut drop: Vec<String> = Vec::new();
    let mut at = 0usize;
    for (i, line) in buf[..last_nl].split(|b| *b == b'\n').enumerate() {
        let from = at;
        at += line.len() + 1;
        if i == 0 && skip_first {
            continue;
        }
        let mut items = Vec::new();
        if let Ok(line) = std::str::from_utf8(line) {
            match queue.as_deref_mut() {
                Some(q) if line.starts_with("{\"type\":\"queue-operation\"") => {
                    let mut gone = Vec::new();
                    q.apply(line, start + from as u64, &mut items, &mut gone);
                    for id in gone {
                        // Элемент из этого же куска просто не отдаём.
                        let before = lines.iter().map(|(_, l)| l.len()).sum::<usize>();
                        for (_, l) in &mut lines {
                            l.retain(|it| it.id != id);
                        }
                        lines.retain(|(_, l)| !l.is_empty());
                        if lines.iter().map(|(_, l)| l.len()).sum::<usize>() == before {
                            drop.push(id);
                        }
                    }
                }
                _ => parse_line_opts(line, &mut items, opts),
            }
        }
        if !items.is_empty() {
            lines.push((start + from as u64, items));
        }
    }
    let consumed = last_nl as u64 + 1;
    let mut total: usize = lines.iter().map(|(_, items)| items.len()).sum();
    let mut cut = 0;
    while total > max_items && cut < lines.len() {
        total -= lines[cut].1.len();
        cut += 1;
    }
    lines.drain(..cut);
    let begin = lines.first().map_or(start + consumed, |(at, _)| *at);
    (
        lines.into_iter().flat_map(|(_, items)| items).collect(),
        drop,
        consumed,
        begin,
    )
}

/// Запрос пользователя, который на деле прислал сам Claude Code: у таких строк
/// `origin.kind` не `human` (`task-notification`). В старых транскриптах поля
/// нет — тогда узнаём уведомление по тегу в начале текста.
pub(super) fn is_notice(v: &Value, text: &str) -> bool {
    match v["origin"]["kind"].as_str() {
        Some(kind) => kind != "human",
        None => text.trim_start().starts_with("<task-notification>"),
    }
}

/// Сводка после сжатия контекста (`/compact` или автосжатие).
pub(super) fn is_compact(v: &Value) -> bool {
    v["isCompactSummary"].as_bool() == Some(true)
}

/// Прогоняет завершённые строки `[start, end)` через слежение за вопросом
/// (см. [`crate::ask::Tracker`]). Кусок тот же, что только что ушёл в ленту:
/// новые строки короткие, а большой первый кусок читается один раз.
pub(super) fn scan_ask(
    path: &Path,
    start: u64,
    end: u64,
    skip_first: bool,
    ask: &mut crate::ask::Tracker,
) {
    scan_lines(path, start, end, skip_first, |l| ask.line(l));
}

/// То же для фоновых задач (см. [`crate::tasks::Tracker`]).
pub(super) fn scan_tasks(
    path: &Path,
    start: u64,
    end: u64,
    skip_first: bool,
    tasks: &mut crate::tasks::Tracker,
) {
    scan_lines(path, start, end, skip_first, |l| tasks.line(l));
}

fn scan_lines(path: &Path, start: u64, end: u64, skip_first: bool, mut f: impl FnMut(&str)) {
    let buf = read_range(path, start, end);
    let Some(last_nl) = buf.iter().rposition(|b| *b == b'\n') else {
        return;
    };
    for (i, line) in buf[..last_nl].split(|b| *b == b'\n').enumerate() {
        if i == 0 && skip_first {
            continue;
        }
        if let Ok(line) = std::str::from_utf8(line) {
            f(line);
        }
    }
}

/// Дифф из результата правки: Claude Code кладёт в `toolUseResult` готовый
/// `structuredPatch`, а для нового файла — его содержимое.
pub(super) fn push_diff(v: &Value, uuid: &str, ts: i64, out: &mut Vec<Item>) {
    let r = &v["toolUseResult"];
    let Some(file) = r["filePath"].as_str().filter(|p| !p.is_empty()) else {
        return;
    };
    let file = file.replace('\\', "/");
    let mut text = String::new();
    if let Some(hunks) = r["structuredPatch"].as_array().filter(|h| !h.is_empty()) {
        text.push_str(&format!("--- a/{file}\n+++ b/{file}\n"));
        for h in hunks {
            let old_start = h["oldStart"].as_i64().unwrap_or(0);
            let old_lines = h["oldLines"].as_i64().unwrap_or(0);
            let new_start = h["newStart"].as_i64().unwrap_or(0);
            let new_lines = h["newLines"].as_i64().unwrap_or(0);
            text.push_str(&format!(
                "@@ -{old_start},{old_lines} +{new_start},{new_lines} @@\n"
            ));
            for line in h["lines"].as_array().into_iter().flatten() {
                if let Some(line) = line.as_str() {
                    text.push_str(line);
                    text.push('\n');
                }
            }
        }
    } else if r["type"].as_str() == Some("create") {
        if let Some(content) = r["content"].as_str() {
            text = create_diff(&file, content);
        }
    } else if let (Some(old), Some(new)) = (r["oldString"].as_str(), r["newString"].as_str()) {
        text = edit_diff(&file, old, new);
    }
    if text.is_empty() {
        return;
    }
    out.push(Item {
        id: format!("{uuid}:diff"),
        ts,
        role: "assistant".into(),
        kind: "diff".into(),
        text,
        tool: None,
        sub: None,
        after: None,
    });
}

#[cfg(test)]
pub(super) fn parse_line(line: &str, out: &mut Vec<Item>) {
    parse_line_opts(line, out, &mut ParseOpts::default());
}

pub(super) fn parse_line_opts(line: &str, out: &mut Vec<Item>, opts: &mut ParseOpts) {
    // Сообщение, отправленное в открытую сессию, пока модель работает: Claude Code
    // не пишет для него отдельную строку `type: user`, а вкладывает в текущий ход
    // вложением `queued_command`. Без разбора этой строки такие сообщения в ленту
    // не попадают вовсе.
    if line.contains("\"type\":\"queued_command\"") {
        parse_queued(line, out);
        return;
    }
    // Быстрый отсев: в транскрипте много служебных строк, в том числе очень длинных.
    if !(line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"")) {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let role = match v["type"].as_str() {
        Some("user") => "user",
        Some("assistant") => "assistant",
        _ => return,
    };
    // Записи подагента лежат и в его собственном транскрипте, и отдельными
    // строками с `isSidechain` в основном. В ленте сессии вторые не нужны.
    if v["isMeta"].as_bool() == Some(true)
        || (!opts.sidechain && v["isSidechain"].as_bool() == Some(true))
    {
        return;
    }
    let uuid = v["uuid"].as_str().unwrap_or_default();
    let ts = v["timestamp"].as_str().map_or(0, parse_iso_ms);
    // Правка файла: готовый патч лежит в toolUseResult строки с tool_result.
    if role == "user" {
        push_diff(&v, uuid, ts, out);
    }
    let mut push = |idx: usize,
                    role: &str,
                    kind: &str,
                    text: String,
                    tool: Option<String>,
                    sub: Option<String>| {
        out.push(Item {
            id: format!("{uuid}:{idx}"),
            ts,
            role: role.into(),
            kind: kind.into(),
            text,
            tool,
            sub,
            after: None,
        });
    };
    match &v["message"]["content"] {
        // Запрос, который Claude Code отправил сам (уведомление о фоновой задаче),
        // а не человек: в ленте это служебная строка, а не своё сообщение.
        // Сводка, которой Claude Code продолжает сессию после сжатия контекста:
        // запрос от имени пользователя, но писал его не человек.
        Value::String(s) if role == "user" && is_compact(&v) => push(
            0,
            "system",
            "notice",
            s.to_owned(),
            Some("compact".into()),
            None,
        ),
        Value::Array(blocks) if role == "user" && is_compact(&v) => {
            let text = blocks
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if !text.trim().is_empty() {
                push(0, "system", "notice", text, Some("compact".into()), None);
            }
        }
        Value::String(s) if role == "user" && is_notice(&v, s) => {
            push(0, "system", "notice", s.to_owned(), None, None);
        }
        Value::String(s) if !s.trim().is_empty() => {
            push(0, role, "text", s.to_owned(), None, None);
        }
        Value::Array(blocks) => {
            for (i, b) in blocks.iter().enumerate() {
                match b["type"].as_str() {
                    Some("text") => {
                        let text = b["text"].as_str().unwrap_or_default();
                        if !text.trim().is_empty() {
                            push(i, role, "text", text.to_owned(), None, None);
                        }
                    }
                    Some("thinking") => {
                        let text = b["thinking"].as_str().unwrap_or_default();
                        if !text.trim().is_empty() {
                            push(i, role, "thinking", text.to_owned(), None, None);
                        }
                    }
                    Some("tool_use") => {
                        let name = b["name"].as_str();
                        let id = b["id"].as_str().unwrap_or_default();
                        // Связь с подагентом: точная из файлов метаданных или по
                        // имени инструмента, если метаданных ещё нет. Вместо
                        // обычного вызова в ленте — карточка: из неё панель
                        // открывает ленту подагента.
                        let subagent = name.is_some_and(is_subagent_tool);
                        let linked = if id.is_empty() {
                            None
                        } else {
                            opts.subs.and_then(|subs| subs.get(id)).cloned()
                        };
                        if subagent || linked.is_some() {
                            if !id.is_empty() {
                                opts.seen.insert(id.to_owned());
                            }
                            let input = &b["input"];
                            let title = input["description"]
                                .as_str()
                                .filter(|d| !d.trim().is_empty())
                                .or_else(|| input["prompt"].as_str())
                                .unwrap_or("Подагент");
                            let agent = input["subagent_type"]
                                .as_str()
                                .or(name)
                                .unwrap_or_default()
                                .to_owned();
                            push(
                                i,
                                "assistant",
                                "subagent",
                                truncate(title, 400),
                                (!agent.is_empty()).then_some(agent),
                                linked,
                            );
                        } else {
                            push(
                                i,
                                "assistant",
                                "tool_use",
                                match name {
                                    // Панель разбирает вопросы из JSON: урезанный JSON
                                    // она показала бы обычным вызовом, без вариантов.
                                    Some("AskUserQuestion") => {
                                        serde_json::to_string(&b["input"]).unwrap_or_default()
                                    }
                                    name => tool_text(name, &b["input"]),
                                },
                                name.map(str::to_owned),
                                None,
                            );
                        }
                    }
                    Some("tool_result") => {
                        let use_id = b["tool_use_id"].as_str().unwrap_or_default();
                        let linked = if use_id.is_empty() {
                            None
                        } else {
                            opts.subs.and_then(|subs| subs.get(use_id)).cloned()
                        };
                        let subagent =
                            !use_id.is_empty() && (linked.is_some() || opts.seen.contains(use_id));
                        let text = match &b["content"] {
                            Value::String(s) => s.clone(),
                            Value::Array(parts) => parts
                                .iter()
                                .filter_map(|p| p["text"].as_str())
                                .collect::<Vec<_>>()
                                .join("\n"),
                            _ => String::new(),
                        };
                        if subagent {
                            // У фонового запуска результат — не ответ подагента,
                            // а отметка о запуске (`backgroundTaskId`): её место
                            // занимает карточка, а итог придёт уведомлением.
                            if v["toolUseResult"]["backgroundTaskId"].as_str().is_none() {
                                push(i, "tool", "subagent_result", text, None, linked);
                            }
                        } else {
                            push(i, "tool", "tool_result", pretty_json(&text), None, None);
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    if role == "user" {
        push_cwd_switch(&v, uuid, ts, out);
    }
}

/// Отметка о смене каталога сессии: EnterWorktree переводит Claude Code в
/// `<репозиторий>/.claude/worktrees/<имя>`, ExitWorktree возвращает обратно.
/// Сам вызов в ленте и так виден, но строкой инструмента; отметка — явная.
///
/// Результат EnterWorktree: `toolUseResult` с `worktreePath` (проверено на
/// транскриптах). Результат ExitWorktree узнаём по `originalCwd` — куда вернулись.
pub(super) fn push_cwd_switch(v: &Value, uuid: &str, ts: i64, out: &mut Vec<Item>) {
    let r = &v["toolUseResult"];
    let to = match (r["originalCwd"].as_str(), r["worktreePath"].as_str()) {
        (Some(back), _) if !back.is_empty() => back,
        (None, Some(wt)) if !wt.is_empty() => wt,
        _ => return,
    };
    out.push(Item {
        id: format!("{uuid}:cwd"),
        ts,
        role: "system".into(),
        kind: "cwd".into(),
        text: to.to_owned(),
        tool: None,
        sub: None,
        after: None,
    });
}

/// Сообщение из очереди, вставленное Claude Code в текущий ход. Отдельной строки
/// `type: user` у него в транскрипте нет — только вложение `queued_command`
/// с текстом в `prompt`. Показываем его как своё сообщение в ленте.
///
/// Так же приходит уведомление о фоновой задаче, если она кончилась посреди
/// хода (`origin.kind` = `task-notification`): это не сообщение человека,
/// а плашка `notice`, как и у уведомления отдельной строкой.
pub(super) fn parse_queued(line: &str, out: &mut Vec<Item>) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if v["type"].as_str() != Some("attachment") {
        return;
    }
    let a = &v["attachment"];
    if a["type"].as_str() != Some("queued_command") {
        return;
    }
    let notice = match a["origin"]["kind"].as_str() {
        Some("human") => false,
        Some("task-notification") => true,
        _ => return,
    };
    if v["isSidechain"].as_bool() == Some(true) || v["isMeta"].as_bool() == Some(true) {
        return;
    }
    let text = a["prompt"].as_str().unwrap_or_default();
    if text.trim().is_empty() {
        return;
    }
    let id = v["uuid"]
        .as_str()
        .or_else(|| a["source_uuid"].as_str())
        .unwrap_or_default();
    let ts = a["timestamp"]
        .as_str()
        .or_else(|| v["timestamp"].as_str())
        .map_or(0, parse_iso_ms);
    out.push(Item {
        id: format!("{id}:queued"),
        ts,
        role: if notice { "system" } else { "user" }.into(),
        kind: if notice { "notice" } else { "text" }.into(),
        text: text.to_owned(),
        tool: None,
        sub: None,
        after: None,
    });
}
