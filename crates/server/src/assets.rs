//! Статика панели: интерфейс встроен в бинарник, поэтому разворачивать
//! рядом с сервером нечего. Отдельный модуль — потому что это единственное
//! место, которое знает имена файлов интерфейса.

use std::sync::Arc;

use axum::{
    http::header,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

use crate::App;

/// Все файлы интерфейса: страница, стили, скрипты, иконки и манифест.
pub(crate) fn router() -> Router<Arc<App>> {
    let mut router = Router::new()
        .route(
            "/",
            get(|| async { asset("text/html; charset=utf-8", INDEX_HTML) }),
        )
        .route(
            "/md.js",
            get(|| async { asset("text/javascript; charset=utf-8", MD_JS) }),
        )
        .route(
            "/hl.js",
            get(|| async { asset("text/javascript; charset=utf-8", HL_JS) }),
        )
        .route(
            "/suggest.js",
            get(|| async { asset("text/javascript; charset=utf-8", SUGGEST_JS) }),
        )
        // Страница просмотра по ссылке: отдельный минимальный интерфейс без
        // панели сессий, поля ввода и всех действий обычной панели.
        .route(
            "/share.js",
            get(|| async { asset("text/javascript; charset=utf-8", SHARE_JS) }),
        )
        // Сам файл страницы просмотра тоже отдаётся по имени: так его
        // сверяет `scripts/wait-deploy.ps1`, как и остальную статику.
        .route(
            "/share.html",
            get(|| async { asset("text/html; charset=utf-8", SHARE_HTML) }),
        )
        // Service worker для push-уведомлений: лежит в корне, чтобы его область была весь сайт.
        .route(
            "/sw.js",
            get(|| async { asset("text/javascript; charset=utf-8", SW_JS) }),
        )
        .route(
            "/style.css",
            get(|| async { asset("text/css; charset=utf-8", STYLE_CSS) }),
        )
        // Release Notes: статический файл, который панель читает при
        // открытии заметок (клик по имени «AiPanel»).
        .route(
            "/releases.md",
            get(|| async { asset("text/markdown; charset=utf-8", RELEASES_MD) }),
        )
        .route(
            "/icon.svg",
            get(|| async { asset("image/svg+xml", ICON_SVG) }),
        )
        .route(
            "/favicon.ico",
            get(|| async { asset_bytes("image/x-icon", FAVICON_ICO) }),
        )
        .route(
            "/apple-touch-icon.png",
            get(|| async { asset_bytes("image/png", APPLE_TOUCH_ICON) }),
        )
        .route(
            "/icon-192.png",
            get(|| async { asset_bytes("image/png", ICON_192) }),
        )
        .route(
            "/icon-512.png",
            get(|| async { asset_bytes("image/png", ICON_512) }),
        )
        .route(
            "/icon-maskable-512.png",
            get(|| async { asset_bytes("image/png", ICON_MASKABLE_512) }),
        )
        // Значок уведомления для строки состояния Android: там картинка рисуется
        // силуэтом по альфе, поэтому нужен прозрачный фон без цветной плитки.
        // Размер силуэта в строке состояния задаёт не CSS, а то, какую долю кадра
        // он занимает: рисунок увеличен в 1,5 раза (84x72 из 96x96), иначе в
        // строке он выглядел точкой.
        .route(
            "/badge.png",
            get(|| async { asset_bytes("image/png", BADGE) }),
        )
        .route(
            "/app.webmanifest",
            get(|| async { asset("application/manifest+json", MANIFEST) }),
        );
    // Части панели — из таблицы: добавить файл значит дописать одну строку.
    for &(path, body) in SCRIPTS {
        router = router.route(
            path,
            get(move || async move { asset("text/javascript; charset=utf-8", body) }),
        );
    }
    router
}

pub(crate) const INDEX_HTML: &str = include_str!("../static/index.html");
/// Части панели. Порядок тот же, что у тегов в `index.html`: каждая часть
/// видит объявления предыдущих, поэтому сборка не нужна — файлы отдаются как есть.
pub(crate) const SCRIPTS: &[(&str, &str)] = &[
    ("/app.i18n.js", include_str!("../static/app.i18n.js")),
    ("/app.core.js", include_str!("../static/app.core.js")),
    ("/app.boot.js", include_str!("../static/app.boot.js")),
    (
        "/app.releases.js",
        include_str!("../static/app.releases.js"),
    ),
    (
        "/app.sessions.js",
        include_str!("../static/app.sessions.js"),
    ),
    ("/app.search.js", include_str!("../static/app.search.js")),
    ("/app.notify.js", include_str!("../static/app.notify.js")),
    ("/app.push.js", include_str!("../static/app.push.js")),
    ("/app.feed.js", include_str!("../static/app.feed.js")),
    (
        "/app.subagents.js",
        include_str!("../static/app.subagents.js"),
    ),
    ("/app.files.js", include_str!("../static/app.files.js")),
    ("/app.git.js", include_str!("../static/app.git.js")),
    ("/app.terminal.js", include_str!("../static/app.terminal.js")),
    ("/app.usages.js", include_str!("../static/app.usages.js")),
    (
        "/app.favorites.js",
        include_str!("../static/app.favorites.js"),
    ),
    ("/app.export.js", include_str!("../static/app.export.js")),
    ("/app.schedule.js", include_str!("../static/app.schedule.js")),
    ("/app.paging.js", include_str!("../static/app.paging.js")),
    ("/app.prompts.js", include_str!("../static/app.prompts.js")),
    ("/app.tasks.js", include_str!("../static/app.tasks.js")),
    (
        "/app.launch-tree.js",
        include_str!("../static/app.launch-tree.js"),
    ),
    ("/app.launch.js", include_str!("../static/app.launch.js")),
    (
        "/app.commands.js",
        include_str!("../static/app.commands.js"),
    ),
    ("/app.voice.js", include_str!("../static/app.voice.js")),
    (
        "/app.composer.js",
        include_str!("../static/app.composer.js"),
    ),
    ("/app.shots.js", include_str!("../static/app.shots.js")),
    ("/app.share.js", include_str!("../static/app.share.js")),
    ("/app.main.js", include_str!("../static/app.main.js")),
];
pub(crate) const MD_JS: &str = include_str!("../static/md.js");
pub(crate) const HL_JS: &str = include_str!("../static/hl.js");
pub(crate) const SUGGEST_JS: &str = include_str!("../static/suggest.js");
pub(crate) const SHARE_JS: &str = include_str!("../static/share.js");
pub(crate) const SW_JS: &str = include_str!("../static/sw.js");
pub(crate) const SHARE_HTML: &str = include_str!("../static/share.html");
pub(crate) const STYLE_CSS: &str = include_str!("../static/style.css");
pub(crate) const RELEASES_MD: &str = include_str!("../static/releases.md");
pub(crate) const ICON_SVG: &str = include_str!("../static/icon.svg");
pub(crate) const MANIFEST: &str = include_str!("../static/app.webmanifest");
pub(crate) const FAVICON_ICO: &[u8] = include_bytes!("../static/favicon.ico");
pub(crate) const APPLE_TOUCH_ICON: &[u8] = include_bytes!("../static/apple-touch-icon.png");
pub(crate) const ICON_192: &[u8] = include_bytes!("../static/icon-192.png");
pub(crate) const ICON_512: &[u8] = include_bytes!("../static/icon-512.png");
pub(crate) const ICON_MASKABLE_512: &[u8] = include_bytes!("../static/icon-maskable-512.png");
pub(crate) const BADGE: &[u8] = include_bytes!("../static/badge.png");
pub(crate) fn asset(content_type: &'static str, body: &'static str) -> Response {
    asset_bytes(content_type, body.as_bytes())
}

/// Страница, открываемая по ссылке на просмотр сессии. Данных сессии в ней
/// нет — только статика, ленту браузер получает отдельным соединением.
pub(crate) fn share_page_response() -> Response {
    asset("text/html; charset=utf-8", SHARE_HTML)
}

pub(crate) fn asset_bytes(content_type: &'static str, body: &'static [u8]) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-cache"),
            (
                header::CONTENT_SECURITY_POLICY,
                // Картинки по ссылкам из ленты лежат на чужих сайтах, поэтому
                // img-src шире остального. Грузятся они только по клику на ссылку.
                "default-src 'self'; img-src 'self' data: blob: https: http:; frame-ancestors 'none'; base-uri 'none'",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Заметки пишет модель, а тест следит, чтобы новый выпуск не забыли:
    /// первый раздел файла должен быть текущей версией. Сверяется только
    /// major.minor — так же, как версия показана в панели.
    #[test]
    fn release_notes_start_with_current_version() {
        let short: String = env!("CARGO_PKG_VERSION")
            .split('.')
            .take(2)
            .collect::<Vec<_>>()
            .join(".");
        let first = RELEASES_MD
            .lines()
            .find_map(|line| line.strip_prefix("## "))
            .expect("в releases.md нет разделов");
        assert!(
            first.starts_with(&short),
            "releases.md начинается с {first:?}, а выпускаемая версия — {short}"
        );
    }

    /// Значок строки состояния Android рисуется силуэтом по альфе: если у
    /// картинки пропадёт прозрачность (её перерисуют на непрозрачном фоне),
    /// в панели состояния получится сплошной квадрат. Отсюда проверка на
    /// PNG с альфа-каналом и на то, что service worker ссылается на этот файл.
    #[test]
    fn notification_badge_has_alpha_and_is_used() {
        assert_eq!(&BADGE[..8], b"\x89PNG\r\n\x1a\n", "badge.png не PNG");
        // IHDR: сигнатура, длина, тип, ширина, высота, глубина, тип цвета.
        assert_eq!(BADGE[24], 8, "badge.png не 8 бит на канал");
        assert!(
            matches!(BADGE[25], 4 | 6),
            "у badge.png нет альфа-канала (тип цвета {})",
            BADGE[25]
        );
        assert!(
            SW_JS.contains("badge: '/badge.png'"),
            "service worker не использует /badge.png"
        );
    }
}
