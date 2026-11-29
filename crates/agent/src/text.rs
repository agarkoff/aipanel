//! Кодировка текста для панели: UTF-8 и windows-1251.
//!
//! Проекты бывают не только в UTF-8: старые редакторы на Windows сохраняли
//! текст в windows-1251, и такой файл должен открываться читаемым, а не
//! ошибкой «в нём не UTF-8». Кодировку определяет агент — в браузер уже
//! приходит строка, поэтому показывать её панель умеет в любой кодировке.

/// Текст из байтов файла. Сначала строгая проверка UTF-8, затем windows-1251:
/// её таблица покрывает каждый байт, поэтому гадать больше не о чем.
/// `truncated` — байты обрезаны по пределу показа: недописанный последний
/// символ UTF-8 тогда не порча файла, а край обрезки.
pub fn decode(bytes: &[u8], truncated: bool) -> String {
    // BOM — часть кодировки, а не текста: Блокнот пишет его в UTF-8.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(e) if truncated && e.error_len().is_none() => {
            // Предел показа разрезал последний символ: берём всё до него.
            String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()
        }
        Err(_) => {
            let (text, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
            text.into_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// «Привет» в windows-1251.
    const WIN1251: &[u8] = &[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2];

    #[test]
    fn utf8_stays_utf8() {
        assert_eq!(decode("Привет".as_bytes(), false), "Привет");
        assert_eq!(decode(b"plain ascii", false), "plain ascii");
    }

    #[test]
    fn win1251_is_read_as_russian_text() {
        assert_eq!(decode(WIN1251, false), "Привет");
        // «Ёлка»: 0xA8 в windows-1251 — заглавная «Ё».
        assert_eq!(decode(&[0xA8, 0xEB, 0xEA, 0xE0], false), "Ёлка");
    }

    #[test]
    fn utf8_bom_is_not_part_of_the_text() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("файл".as_bytes());
        assert_eq!(decode(&bytes, false), "файл");
    }

    #[test]
    fn truncated_utf8_keeps_whole_characters() {
        let full = "яя".as_bytes();
        // Второй символ разрезан пределом: отдаётся только целый первый.
        assert_eq!(decode(&full[..3], true), "я");
        assert_eq!(decode(full, false), "яя");
    }
}
