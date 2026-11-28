//! Системные значки файлов и папок для дерева проекта. Значок зависит от типа
//! (папка, расширение), а не от конкретного файла, поэтому агент хранит его по
//! ключу: панель получает ключ в списке каталога, а картинку — один раз и
//! дальше берёт из своего кеша. На Windows значки даёт оболочка (`SHGetFileInfo`),
//! на остальных системах их нет: панель рисует свои.

use std::collections::HashMap;
use std::path::PathBuf;

use aipanel_proto::MAX_ICON_KEYS;
use serde::{Deserialize, Serialize};

/// Ключ значка для файла `name` или папки. Расширение в нижнем регистре:
/// `Cargo.TOML` и `cargo.toml` — один значок. Без расширения — общий файл.
pub fn key(name: &str, dir: bool) -> String {
    if dir {
        return "dir".into();
    }
    match name.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.chars().count() <= 32 => {
            format!("ext:{}", ext.to_lowercase())
        }
        _ => "file".into(),
    }
}

/// Ключ из сообщения: только те виды, которые агент умеет разбирать. Строка
/// приходит от сервера, но попадает в имя файла состояния, поэтому проверка
/// нужна и здесь.
pub fn valid_key(key: &str) -> bool {
    aipanel_proto::valid_file_icon_key(key)
}

/// Значки, которые уже добыли: в памяти и в `icons.json` общего каталога памяти
/// панели. На диске — чтобы после перезапуска не спрашивать оболочку заново.
pub struct Store {
    path: PathBuf,
    icons: HashMap<String, String>,
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    #[serde(default)]
    icons: HashMap<String, String>,
}

impl Store {
    pub fn open() -> Self {
        Self::at(crate::util::state_file("icons.json"))
    }

    fn at(path: PathBuf) -> Self {
        let icons = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<File>(&text).ok())
            .map(|file| file.icons)
            .unwrap_or_default();
        Self { path, icons }
    }

    /// Значок по ключу: из памяти, с диска или у оболочки системы. `None` —
    /// система значков не даёт (не Windows) или ключ не разобран.
    pub fn get(&mut self, key: &str) -> Option<String> {
        if let Some(data) = self.icons.get(key) {
            return Some(data.clone());
        }
        if !valid_key(key) {
            return None;
        }
        let png = system_icon(key)?;
        let data = aipanel_proto::b64::encode(&png);
        // Предел нужен, чтобы файл состояния не рос со всеми расширениями мира;
        // уже полученный значок от этого не пропадает.
        if self.icons.len() < MAX_ICON_KEYS {
            self.icons.insert(key.to_owned(), data.clone());
            if let Err(e) = self.save() {
                crate::util::log(&format!("icons: {e}"));
            }
        }
        Some(data)
    }

    fn save(&self) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("не удалось создать {}: {e}", dir.display()))?;
        }
        let file = File {
            icons: self.icons.clone(),
        };
        let text = serde_json::to_string(&file).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

#[cfg(windows)]
fn system_icon(key: &str) -> Option<Vec<u8>> {
    win::extract(key)
}

#[cfg(not(windows))]
fn system_icon(_key: &str) -> Option<Vec<u8>> {
    // На Linux и macOS значки берутся из темы рабочего стола, а не из файловой
    // системы; панель там рисует свои — они одинаковы в любой теме.
    None
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};

    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HGDIOBJ,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    };
    use windows_sys::Win32::UI::Shell::{
        SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, DrawIconEx, GetIconInfo, DI_NORMAL, HICON, ICONINFO,
    };

    /// Сторона значка: большой значок оболочки — 32×32, на экране с двойной
    /// плотностью он остаётся чётким при показе в 16 точек.
    const SIZE: i32 = 32;

    pub fn extract(key: &str) -> Option<Vec<u8>> {
        // Оболочка выбирает значок по расширению и атрибутам, поэтому самого
        // файла для этого не нужно: `USEFILEATTRIBUTES` не трогает диск.
        let (name, attrs) = match key {
            "dir" => ("folder".to_owned(), FILE_ATTRIBUTE_DIRECTORY),
            "file" => ("file".to_owned(), FILE_ATTRIBUTE_NORMAL),
            ext => (
                format!("file.{}", ext.strip_prefix("ext:").unwrap_or("")),
                FILE_ATTRIBUTE_NORMAL,
            ),
        };
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut info: SHFILEINFOW = unsafe { zeroed() };
        let got = unsafe {
            SHGetFileInfoW(
                wide.as_ptr(),
                attrs,
                &raw mut info,
                u32::try_from(size_of::<SHFILEINFOW>()).ok()?,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            )
        };
        if got == 0 || info.hIcon.is_null() {
            return None;
        }
        let png = unsafe { icon_png(info.hIcon) };
        unsafe { DestroyIcon(info.hIcon) };
        png
    }

    /// HICON в PNG: рисуем значок в 32-битный DIB, при необходимости берём
    /// прозрачность из монохромной маски и отдаём RGBA.
    unsafe fn icon_png(hicon: HICON) -> Option<Vec<u8>> {
        let mut info: ICONINFO = zeroed();
        if GetIconInfo(hicon, &raw mut info) == 0 {
            return None;
        }
        let screen = GetDC(std::ptr::null_mut());
        let memory = CreateCompatibleDC(screen);
        let mut bitmap: *mut c_void = std::ptr::null_mut();
        let dib = if memory.is_null() {
            std::ptr::null_mut()
        } else {
            let header = bitmap_info();
            CreateDIBSection(
                memory,
                &raw const header,
                DIB_RGB_COLORS,
                &raw mut bitmap,
                std::ptr::null_mut(),
                0,
            )
        };
        let old: HGDIOBJ = if dib.is_null() {
            std::ptr::null_mut()
        } else {
            SelectObject(memory, dib)
        };
        let mut png = None;
        if !dib.is_null() && !bitmap.is_null() {
            let len = (SIZE * SIZE * 4) as usize;
            std::ptr::write_bytes(bitmap, 0, len);
            DrawIconEx(
                memory,
                0,
                0,
                hicon,
                SIZE,
                SIZE,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
            let mut pixels = vec![0u8; len];
            let mut header = bitmap_info();
            let lines = u32::try_from(SIZE).unwrap_or(0);
            if GetDIBits(
                memory,
                dib,
                0,
                lines,
                pixels.as_mut_ptr().cast(),
                &raw mut header,
                DIB_RGB_COLORS,
            ) != 0
            {
                // У старых значков нет альфы: прозрачные точки помечены белым
                // в монохромной маске, которую GetIconInfo отдал рядом с цветом.
                if pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 0) {
                    alpha_from_mask(memory, &info, &mut pixels);
                }
                for px in pixels.as_chunks_mut::<4>().0 {
                    px.swap(0, 2); // BGRA -> RGBA
                }
                png = encode_png(&pixels);
            }
        }
        if !old.is_null() {
            SelectObject(memory, old);
        }
        if !dib.is_null() {
            DeleteObject(dib);
        }
        if !memory.is_null() {
            DeleteDC(memory);
        }
        ReleaseDC(std::ptr::null_mut(), screen);
        if !info.hbmMask.is_null() {
            DeleteObject(info.hbmMask);
        }
        if !info.hbmColor.is_null() {
            DeleteObject(info.hbmColor);
        }
        png
    }

    /// Прозрачность из маски: белая точка маски — прозрачная.
    unsafe fn alpha_from_mask(dc: HDC, info: &ICONINFO, pixels: &mut [u8]) {
        if info.hbmMask.is_null() {
            for px in pixels.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            return;
        }
        let mut mask = vec![0u8; pixels.len()];
        let mut header = bitmap_info();
        let lines = u32::try_from(SIZE).unwrap_or(0);
        let got = GetDIBits(
            dc,
            info.hbmMask,
            0,
            lines,
            mask.as_mut_ptr().cast(),
            &raw mut header,
            DIB_RGB_COLORS,
        );
        if got == 0 {
            for px in pixels.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            return;
        }
        for (px, m) in pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask.as_chunks::<4>().0)
        {
            px[3] = if m[0] >= 128 { 0 } else { 255 };
        }
    }

    fn bitmap_info() -> BITMAPINFO {
        let mut info: BITMAPINFO = unsafe { zeroed() };
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
            biWidth: SIZE,
            // Отрицательная высота — строки сверху вниз, как у картинки.
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { zeroed() }
        };
        info
    }

    fn encode_png(rgba: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, SIZE as u32, SIZE as u32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Best);
            let mut writer = encoder.write_header().ok()?;
            writer.write_image_data(rgba).ok()?;
            writer.finish().ok()?;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_by_type_not_by_file() {
        assert_eq!(key("src", true), "dir");
        assert_eq!(key("main.rs", false), "ext:rs");
        assert_eq!(key("Cargo.TOML", false), "ext:toml");
        assert_eq!(key("README", false), "file");
        assert_eq!(key(".gitignore", false), "ext:gitignore");
        // Слишком длинный «хвост» — не расширение, а часть имени.
        assert_eq!(key(&format!("a.{}", "x".repeat(40)), false), "file");
    }

    #[test]
    fn accepts_only_known_keys() {
        for good in ["dir", "file", "ext:rs", "ext:tar", "ext:js", "ext:c++"] {
            assert!(valid_key(good), "{good}");
        }
        for bad in [
            "", "folder", "ext:", "ext:a/b", "ext:a\\b", "ext:a b", "ext:a:b",
        ] {
            assert!(!valid_key(bad), "{bad}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_shell_gives_png_icons_and_remembers_them() {
        let base = std::env::temp_dir().join(format!(
            "aipanel-icons-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        let path = base.join("icons.json");
        let mut store = Store::at(path.clone());
        for key in ["dir", "file", "ext:rs"] {
            let data = store
                .get(key)
                .unwrap_or_else(|| panic!("оболочка не дала значок {key}"));
            let bytes = aipanel_proto::b64::decode(&data).unwrap();
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "{key}");
            assert!(bytes.len() > 100, "{key}");
        }
        // Значок переживает перезапуск: файл состояния читается заново.
        assert!(Store::at(path).get("dir").is_some());
        let _ = std::fs::remove_dir_all(&base);
    }
}
