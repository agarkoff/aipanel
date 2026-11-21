//! Поиск по тексту переписки: общая часть для инструментов.
//!
//! Инструменты находят сообщения по-своему (Claude Code читает транскрипт,
//! opencode спрашивает свой сервис), а показывают результат одинаково: кусок
//! текста вокруг совпадения и id элемента ленты, чтобы панель открыла на нём
//! сессию.

use aipanel_proto::{Item, SearchHit, MAX_SEARCH_TEXT};

/// Сколько символов текста видно перед совпадением и после него.
const BEFORE: usize = 60;
const AFTER: usize = 180;

/// Текст без терминальных последовательностей: вывод инструментов приходит с
/// цветами и перерисовкой строк, а в списке поиска они были бы мусором.
pub(crate) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI (`ESC [ … буква`) — цвет и перерисовка; прочие `ESC x` — один
            // символ управления.
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            } else {
                chars.next();
            }
        } else if !(c.is_control() && c != '\n' && c != '\t') {
            out.push(c);
        }
    }
    out
}

/// Позиция совпадения без учёта регистра: номер символа в исходном тексте и
/// длина совпадения в символах. Байтовый поиск идёт по копии в нижнем регистре,
/// а номер считается по ней же: у части букв (`ß`, `İ`) длина в нижнем регистре
/// другая, и срез по байтам попал бы внутрь символа.
pub(crate) fn find_ci(text: &str, query_lower: &str) -> Option<(usize, usize)> {
    if query_lower.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    let at = lower.find(query_lower)?;
    let before = lower[..at].chars().count();
    Some((before, query_lower.chars().count()))
}

/// Кусок сообщения вокруг первого совпадения. Несколько пробелов и переводов
/// строк сжимаются: в строке списка они всё равно не видны.
pub(crate) fn snippet(text: &str, query_lower: &str) -> Option<String> {
    let (at, len) = find_ci(text, query_lower)?;
    let chars: Vec<char> = text.chars().collect();
    let start = at.saturating_sub(BEFORE);
    let end = (at + len + AFTER).min(chars.len());
    let mut out = chars[start..end]
        .iter()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if start > 0 {
        out.insert_str(0, "… ");
    }
    if end < chars.len() {
        out.push_str(" …");
    }
    // Запас вокруг совпадения небольшой, но длинные слова без пробелов могут
    // выйти за предел: обрезаем по символам, чтобы не разрезать UTF-8.
    if out.chars().count() > MAX_SEARCH_TEXT {
        out = out.chars().take(MAX_SEARCH_TEXT - 1).collect();
        out.push('…');
    }
    Some(out)
}

/// Совпадение в элементе ленты. `query_lower` уже приведён к нижнему регистру.
/// Служебные элементы без текста пропускаются.
pub(crate) fn hit(session: &str, item: &Item, query_lower: &str) -> Option<SearchHit> {
    let clean = plain(&item.text);
    let text = snippet(&clean, query_lower)?;
    Some(SearchHit {
        session: session.to_owned(),
        item: item.id.clone(),
        ts: item.ts,
        role: item.role.clone(),
        kind: item.kind.clone(),
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str) -> Item {
        Item {
            id: "m:0".into(),
            ts: 7,
            role: "assistant".into(),
            kind: "text".into(),
            text: text.into(),
            tool: None,
            sub: None,
            after: None,
        }
    }

    #[test]
    fn finds_without_case() {
        assert_eq!(find_ci("Привет, Мир", "мир"), Some((8, 3)));
        assert_eq!(find_ci("abcdef", "cde"), Some((2, 3)));
        assert_eq!(find_ci("abcdef", "xyz"), None);
        assert_eq!(find_ci("abcdef", ""), None);
    }

    #[test]
    fn snippet_keeps_context_and_marks_edges() {
        let text = format!("{}нужное{}", "а".repeat(100), "б".repeat(300));
        let out = snippet(&text, "нужное").unwrap();
        assert!(out.contains("нужное"));
        assert!(out.starts_with("… "));
        assert!(out.ends_with(" …"));
        assert!(out.chars().count() <= MAX_SEARCH_TEXT);
    }

    #[test]
    fn strips_terminal_sequences() {
        assert_eq!(plain("\u{1b}[31mкрасный\u{1b}[0m"), "красный");
        assert_eq!(plain("a\u{7}b\nc"), "ab\nc");
        assert_eq!(find_ci(&plain("\u{1b}[32mИголка"), "иголка"), Some((0, 6)));
    }

    #[test]
    fn hit_carries_item_identity() {
        let h = hit("claude:s1", &item("Здесь есть Иголка"), "иголка").unwrap();
        assert_eq!(h.session, "claude:s1");
        assert_eq!(h.item, "m:0");
        assert_eq!(h.ts, 7);
        assert!(h.text.contains("Иголка"));
        assert!(hit("claude:s1", &item("пусто"), "иголка").is_none());
    }
}
