//! Экспорт сообщения в PDF.
//!
//! Markdown сообщения превращается в LaTeX-документ (кириллица через
//! T2A/babel, формулы сохраняются как LaTeX), а собирает его `pdflatex` на
//! машине агента: там и памяти больше, и LaTeX обычно уже установлен
//! (MiKTeX/TeX Live). Если `pdflatex` нет или он не справился, тот же Markdown
//! собирается через установленный Chrome/Edge/Chromium в headless-режиме —
//! запасной способ без LaTeX. Готовый файл возвращается панели в base64.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::process::Command;

/// Сколько ждём pdflatex: обычный документ собирается меньше секунды, но
/// первый запуск на новой машине может генерировать шрифты.
const LATEX_TIMEOUT: Duration = Duration::from_secs(45);
/// Сколько ждём браузер в запасном способе.
const HTML_TIMEOUT: Duration = Duration::from_secs(45);

/// Отрендеренный Markdown для запасного HTML→PDF — тот же, что в ленте.
const MD_JS: &str = include_str!("../../server/static/md.js");

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Собирает PDF сообщения. `title` — название сессии, `role` — `user` или
/// `assistant`, `when` — уже отформатированное время сообщения.
pub async fn export(text: &str, title: &str, role: &str, when: &str) -> Result<Vec<u8>, String> {
    export_with(
        text,
        title,
        role,
        when,
        find_pdflatex(),
        find_browser(),
    )
    .await
}

async fn export_with(
    text: &str,
    title: &str,
    role: &str,
    when: &str,
    pdflatex: Option<PathBuf>,
    browser: Option<PathBuf>,
) -> Result<Vec<u8>, String> {
    let mut latex_error = None;
    if let Some(program) = pdflatex {
        let result = match build_tex(text, title, role, when) {
            Ok(tex) => export_latex(&program, &tex).await,
            Err(e) => Err(e),
        };
        match result {
            Ok(bytes) => return Ok(bytes),
            Err(e) => {
                crate::util::log(&format!(
                    "pdf: LaTeX не собрал PDF ({e}), пробую запасной способ через браузер"
                ));
                latex_error = Some(e);
            }
        }
    } else {
        crate::util::log("pdf: pdflatex не найден, собираю PDF через браузер");
    }

    if let Some(program) = browser {
        match export_html(&program, text, title, role, when).await {
            Ok(bytes) => return Ok(bytes),
            Err(e) => {
                let message = match latex_error {
                    Some(le) => {
                        format!("LaTeX не собрал PDF: {le}; запасной способ через браузер тоже не сработал: {e}")
                    }
                    None => format!(
                        "LaTeX не найден, а запасной способ через браузер не сработал: {e}"
                    ),
                };
                return Err(message);
            }
        }
    }

    Err(match latex_error {
        Some(le) => format!(
            "LaTeX не собрал PDF: {le}; браузер для запасного способа (Chrome/Edge/Chromium) не найден"
        ),
        None => "PDF не собран: не найден ни LaTeX (pdflatex), ни браузер для запасного способа (Chrome/Edge/Chromium). Установите MiKTeX/TeX Live или браузер.".to_owned(),
    })
}

async fn export_latex(program: &Path, tex: &str) -> Result<Vec<u8>, String> {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("не удалось создать временный каталог для LaTeX: {e}"))?;
    let _guard = TempDir(dir.clone());
    let tex_path = dir.join("message.tex");
    std::fs::write(&tex_path, tex.as_bytes())
        .map_err(|e| format!("не удалось записать файл LaTeX: {e}"))?;

    let mut cmd = Command::new(program);
    cmd.arg("-interaction=nonstopmode")
        .arg("-halt-on-error")
        .arg("-disable-installer")
        .arg("-disable-write18")
        .arg("-job-name=message")
        .arg("message.tex")
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(LATEX_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "LaTeX не ответил за 45 секунд".to_owned())?
        .map_err(|e| format!("не удалось запустить pdflatex: {e}"))?;
    if !output.status.success() {
        return Err(latex_error(&output));
    }
    let pdf = dir.join("message.pdf");
    let bytes = std::fs::read(&pdf).map_err(|e| format!("LaTeX не оставил PDF: {e}"))?;
    if !bytes.starts_with(b"%PDF-") {
        return Err("LaTeX вернул не PDF".into());
    }
    Ok(bytes)
}

async fn export_html(
    browser: &Path,
    text: &str,
    title: &str,
    role: &str,
    when: &str,
) -> Result<Vec<u8>, String> {
    let html = build_html(text, title, role, when);
    let dir = temp_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("не удалось создать временный каталог для PDF: {e}"))?;
    let _guard = TempDir(dir.clone());
    let html_path = dir.join("message.html");
    let pdf_path = dir.join("message.pdf");
    let profile = dir.join("profile");
    std::fs::create_dir_all(&profile)
        .map_err(|e| format!("не удалось создать профиль браузера: {e}"))?;
    std::fs::write(&html_path, html.as_bytes())
        .map_err(|e| format!("не удалось записать HTML: {e}"))?;

    let mut cmd = Command::new(browser);
    cmd.arg("--headless=new")
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg("--disable-background-networking")
        .arg("--disable-sync")
        .arg("--disable-crash-reporter")
        .arg("--no-pdf-header-footer")
        .arg("--print-to-pdf-no-header")
        .arg("--virtual-time-budget=5000")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--print-to-pdf={}", pdf_path.display()))
        .arg(file_url(&html_path))
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    cmd.arg("--disable-dev-shm-usage").arg("--no-sandbox");
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(HTML_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "браузер не ответил за 45 секунд".to_owned())?
        .map_err(|e| format!("не удалось запустить браузер: {e}"))?;
    // Движок мог успеть записать готовый PDF даже при ненулевом коде выхода
    // (шумовые сообщения Chromium): если файл целый, отдаём его.
    if let Ok(bytes) = std::fs::read(&pdf_path) {
        if bytes.starts_with(b"%PDF-") {
            return Ok(bytes);
        }
    }
    let reason = output_tail(&output);
    if output.status.success() {
        Err(format!("браузер не оставил PDF{reason}"))
    } else {
        Err(format!(
            "браузер завершился с кодом {}{reason}",
            output.status.code().unwrap_or(-1)
        ))
    }
}

/// Временный каталог убирается при любом исходе, включая ошибку и таймаут.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "aipanel-pdf-{}-{stamp}-{seq}",
        std::process::id()
    ))
}

fn find_pdflatex() -> Option<PathBuf> {
    if let Some(path) = crate::util::find_program("pdflatex") {
        return Some(path);
    }
    #[cfg(windows)]
    {
        let mut dirs = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("MiKTeX")
                    .join("miktex")
                    .join("bin")
                    .join("x64"),
            );
        }
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            dirs.push(
                PathBuf::from(pf)
                    .join("MiKTeX")
                    .join("miktex")
                    .join("bin")
                    .join("x64"),
            );
        }
        if let Some(pf) = std::env::var_os("ProgramFiles(x86)") {
            dirs.push(
                PathBuf::from(pf)
                    .join("MiKTeX")
                    .join("miktex")
                    .join("bin")
                    .join("x64"),
            );
        }
        for dir in dirs {
            let path = dir.join("pdflatex.exe");
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Браузер для запасного HTML→PDF: по `PATH`, затем в обычных местах
/// установки Chrome/Edge/Chromium.
fn find_browser() -> Option<PathBuf> {
    for name in ["google-chrome", "chrome", "chromium", "chromium-browser", "msedge"] {
        if let Some(path) = crate::util::find_program(name) {
            return Some(path);
        }
    }
    let mut candidates = Vec::new();
    #[cfg(windows)]
    {
        for env in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(env) {
                let base = PathBuf::from(base);
                candidates.push(
                    base.join("Google")
                        .join("Chrome")
                        .join("Application")
                        .join("chrome.exe"),
                );
                candidates.push(
                    base.join("Microsoft")
                        .join("Edge")
                        .join("Application")
                        .join("msedge.exe"),
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ));
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// Адрес локального файла для headless-браузера.
fn file_url(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut out = if raw.starts_with('/') {
        String::from("file://")
    } else {
        String::from("file:///")
    };
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn output_tail(output: &std::process::Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&output.stdout).into_owned();
    }
    let mut tail: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .rev()
        .take(3)
        .collect();
    tail.reverse();
    let message = truncate(&tail.join(" "), 400);
    if message.is_empty() {
        String::new()
    } else {
        format!(": {message}")
    }
}

/// Последняя осмысленная ошибка LaTeX из stdout: строки после `!` или
/// последние строки вывода, если явной ошибки нет.
fn latex_error(output: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.starts_with('!') {
            let mut msg = vec![line.trim().to_owned()];
            for next in lines.by_ref().take(3) {
                let next = next.trim();
                if next.is_empty() {
                    break;
                }
                msg.push(next.to_owned());
            }
            return truncate(&msg.join(" "), 400);
        }
    }
    let tail: Vec<&str> = text.lines().rev().take(4).collect();
    let err = String::from_utf8_lossy(&output.stderr);
    let tail_err: Vec<&str> = err.lines().rev().take(2).collect();
    let mut msg = tail.into_iter().rev().collect::<Vec<_>>();
    msg.extend(tail_err.into_iter().rev());
    let joined = msg.join(" ").trim().to_owned();
    if joined.is_empty() {
        format!("код выхода {}", output.status.code().unwrap_or(-1))
    } else {
        truncate(&joined, 400)
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        text.chars().take(max).collect()
    }
}

// ---------------------------------------------------------------- документ

fn build_tex(text: &str, title: &str, role: &str, when: &str) -> Result<String, String> {
    let body = markdown_to_latex(text)?;
    let who = if role == "user" { "Вопрос" } else { "Ответ" };
    let title = escape_text(&truncate(title, 160));
    let when = escape_text(&truncate(when, 80));
    Ok(format!(
        "\\documentclass[a4paper,11pt]{{article}}\n\
\\usepackage[T2A]{{fontenc}}\n\
\\usepackage[utf8]{{inputenc}}\n\
\\usepackage[russian]{{babel}}\n\
\\IfFileExists{{lmodern.sty}}{{\\usepackage{{lmodern}}}}{{}}\n\
\\IfFileExists{{paratype.sty}}{{\\usepackage{{paratype}}}}{{}}\n\
\\IfFileExists{{microtype.sty}}{{\\usepackage{{microtype}}}}{{}}\n\
\\usepackage[margin=2cm]{{geometry}}\n\
\\usepackage{{xcolor}}\n\
\\usepackage{{amsmath,amssymb}}\n\
\\usepackage{{hyperref}}\n\
\\usepackage{{booktabs,longtable,array}}\n\
\\usepackage{{enumitem}}\n\
\\usepackage{{textcomp}}\n\
\\hypersetup{{colorlinks=true,urlcolor=blue,linkcolor=black,pdftitle={{{title}}}}}\n\
\\setlength{{\\parindent}}{{0pt}}\n\
\\setlength{{\\parskip}}{{0.55em}}\n\
\\emergencystretch=3em\n\
\\begin{{document}}\n\
\\noindent{{\\small\\color{{gray}} AiPanel \\ensuremath{{\\cdot}} {title}}}\\hfill{{\\small\\color{{gray}} {when}}}\\par\n\
\\vspace{{0.25em}}\n\
\\noindent{{\\Large\\bfseries {who}}}\\par\n\
\\vspace{{0.4em}}\n\
\\noindent\\rule{{\\linewidth}}{{0.4pt}}\n\
\\vspace{{0.7em}}\n\
\n{body}\\end{{document}}\n"
    ))
}

/// HTML для запасного PDF без LaTeX: тот же Markdown рендерит штатный
/// `md.js` из панели, а печатает его headless-браузер. Вёрстка простая,
/// печатная: A4, заголовок сообщения и читаемые блоки кода и таблиц.
fn build_html(text: &str, title: &str, role: &str, when: &str) -> String {
    let who = if role == "user" { "Вопрос" } else { "Ответ" };
    let title = html_escape(&truncate(title, 160));
    let when = html_escape(&truncate(when, 80));
    let payload = aipanel_proto::b64::encode(text.as_bytes());
    format!(
        r#"<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<title>{title}</title>
<style>
@page {{ size: A4; margin: 16mm 16mm 18mm; }}
* {{ box-sizing: border-box; }}
html {{ -webkit-print-color-adjust: exact; print-color-adjust: exact; }}
body {{ margin: 0; font-family: "Segoe UI", "PT Sans", "DejaVu Sans", Arial, sans-serif;
  font-size: 11pt; line-height: 1.45; color: #151515; overflow-wrap: break-word; }}
.message-head {{ border-bottom: 1px solid #999; padding-bottom: 6px; margin-bottom: 12px; }}
.message-meta {{ display: flex; justify-content: space-between; gap: 12px; font-size: 9pt; color: #666; }}
.message-who {{ font-size: 16pt; font-weight: 700; margin-top: 4px; }}
.message-body h1 {{ font-size: 18pt; margin: 14px 0 7px; }}
.message-body h2 {{ font-size: 15pt; margin: 13px 0 6px; }}
.message-body h3 {{ font-size: 13pt; margin: 12px 0 5px; }}
.message-body h4, .message-body h5, .message-body h6 {{ font-size: 11.5pt; margin: 10px 0 4px; }}
.message-body p {{ margin: 6px 0; }}
.message-body pre {{ background: #f4f4f4; border: 1px solid #d0d0d0; border-radius: 3px;
  padding: 7px 9px; white-space: pre-wrap; word-break: break-word;
  font-family: Consolas, "DejaVu Sans Mono", monospace; font-size: 9pt; line-height: 1.35; }}
.message-body code {{ font-family: Consolas, "DejaVu Sans Mono", monospace; background: #f4f4f4;
  padding: 0 2px; font-size: 9.5pt; }}
.message-body pre code {{ background: transparent; padding: 0; font-size: inherit; }}
.message-body table {{ border-collapse: collapse; width: 100%; margin: 8px 0; font-size: 10pt; }}
.message-body th, .message-body td {{ border: 1px solid #c5c5c5; padding: 4px 6px;
  text-align: left; vertical-align: top; }}
.message-body th {{ background: #f0f0f0; }}
.message-body blockquote {{ margin: 8px 0; padding: 2px 10px; border-left: 3px solid #b5b5b5; color: #444; }}
.message-body a {{ color: #0b57d0; text-decoration: underline; }}
.message-body img {{ max-width: 100%; }}
.message-body hr {{ border: 0; border-top: 1px solid #bbb; margin: 12px 0; }}
.message-body ul, .message-body ol {{ padding-left: 22px; margin: 6px 0; }}
.message-body .table-wrap, .message-body .table-scroll {{ overflow: visible; }}
.message-body .table-mode {{ display: none; }}
.message-body input[type=checkbox] {{ margin-right: 4px; }}
</style>
</head>
<body>
<header class="message-head">
<div class="message-meta"><span>AiPanel · {title}</span><span>{when}</span></div>
<div class="message-who">{who}</div>
</header>
<main id="message" class="md message-body"></main>
<script>{MD_JS}</script>
<script>
(function () {{
  var raw = atob("{payload}");
  var bytes = new Uint8Array(raw.length);
  for (var i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  var text = new TextDecoder("utf-8").decode(bytes);
  document.getElementById("message").appendChild(renderMarkdown(text, {{}}));
}})();
</script>
</body>
</html>
"#
    )
}

fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn markdown_to_latex(text: &str) -> Result<String, String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out = String::new();
    blocks(&lines, &mut out)?;
    Ok(out)
}

fn blocks(lines: &[&str], out: &mut String) -> Result<(), String> {
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some((mark, count)) = fence_open(line) {
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !fence_close(lines[i], mark, count) {
                code.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            out.push_str("{\\small\n\\begin{verbatim}\n");
            for code_line in code {
                let clean = sanitize_verbatim(code_line);
                for part in wrap_chars(&clean, 92) {
                    out.push_str(&part);
                    out.push('\n');
                }
            }
            out.push_str("\\end{verbatim}\n}\n\\vspace{0.4em}\n");
            continue;
        }
        if let Some(math) = math_block(lines, &mut i) {
            out.push_str("\\[\n");
            out.push_str(&math_to_latex(&math)?);
            out.push_str("\n\\]\n");
            continue;
        }
        if let Some((level, content)) = heading(line) {
            let cmd = match level {
                1 => "section",
                2 => "subsection",
                3 => "subsubsection",
                _ => "paragraph",
            };
            out.push('\\');
            out.push_str(cmd);
            out.push_str("*{");
            out.push_str(&inline(content)?);
            out.push_str("}\n");
            i += 1;
            continue;
        }
        if is_hr(line) {
            out.push_str("\\par\\noindent\\rule{\\linewidth}{0.4pt}\\par\n");
            i += 1;
            continue;
        }
        if is_table_start(lines, i) {
            i = table(lines, i, out)?;
            continue;
        }
        if quote_line(line).is_some() {
            let mut inner: Vec<String> = Vec::new();
            while i < lines.len() {
                let Some(rest) = quote_line(lines[i]) else {
                    break;
                };
                inner.push(rest.to_owned());
                i += 1;
            }
            let refs: Vec<&str> = inner.iter().map(String::as_str).collect();
            out.push_str("\\begin{quote}\n");
            blocks(&refs, out)?;
            out.push_str("\\end{quote}\n");
            continue;
        }
        if list_marker(line).is_some() {
            i = list(lines, i, out)?;
            continue;
        }
        let mut para = vec![line];
        i += 1;
        while i < lines.len() && !lines[i].trim().is_empty() && !starts_block(lines, i) {
            para.push(lines[i]);
            i += 1;
        }
        out.push_str(&inline(&join_para(&para))?);
        out.push_str("\n\n");
    }
    Ok(())
}

fn join_para(lines: &[&str]) -> String {
    let mut out = String::new();
    for (k, line) in lines.iter().enumerate() {
        if k > 0 {
            out.push('\n');
        }
        out.push_str(line.trim());
    }
    out
}

fn starts_block(lines: &[&str], i: usize) -> bool {
    let line = lines[i];
    fence_open(line).is_some()
        || math_block_start(line)
        || heading(line).is_some()
        || is_hr(line)
        || is_table_start(lines, i)
        || quote_line(line).is_some()
        || list_marker(line).is_some()
}

fn fence_open(line: &str) -> Option<(char, usize)> {
    let t = line.trim_start();
    let mark = t.chars().next()?;
    if mark != '`' && mark != '~' {
        return None;
    }
    let count = t.chars().take_while(|&c| c == mark).count();
    if count < 3 {
        return None;
    }
    let rest = &t[count..];
    if rest.contains('`') || rest.contains('~') {
        return None;
    }
    Some((mark, count))
}

fn fence_close(line: &str, mark: char, count: usize) -> bool {
    let t = line.trim();
    let n = t.chars().take_while(|&c| c == mark).count();
    n >= count && t.chars().skip(n).all(char::is_whitespace)
}

fn math_block_start(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("$$") || t.starts_with("\\[")
}

fn math_block(lines: &[&str], i: &mut usize) -> Option<String> {
    let t = lines[*i].trim_start();
    let (open, close) = if t.starts_with("$$") {
        ("$$", "$$")
    } else if t.starts_with("\\[") {
        ("\\[", "\\]")
    } else {
        return None;
    };
    let mut buf = String::new();
    let rest = &t[open.len()..];
    if let Some(pos) = rest.find(close) {
        buf.push_str(&rest[..pos]);
        *i += 1;
        return Some(buf);
    }
    buf.push_str(rest);
    buf.push('\n');
    *i += 1;
    while *i < lines.len() {
        if let Some(pos) = lines[*i].find(close) {
            buf.push_str(&lines[*i][..pos]);
            *i += 1;
            return Some(buf);
        }
        buf.push_str(lines[*i]);
        buf.push('\n');
        *i += 1;
    }
    Some(buf)
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start();
    let level = t.chars().take_while(|&c| c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &t[level..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some((level, rest.trim().trim_end_matches('#').trim()))
}

fn is_hr(line: &str) -> bool {
    let mut mark = None;
    let mut count = 0;
    for c in line.chars() {
        if c.is_whitespace() {
            continue;
        }
        if !matches!(c, '-' | '*' | '_') {
            return false;
        }
        if let Some(m) = mark {
            if m != c {
                return false;
            }
        } else {
            mark = Some(c);
        }
        count += 1;
    }
    count >= 3
}

fn quote_line(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let rest = t.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

fn list_marker(line: &str) -> Option<(usize, bool, &str)> {
    let mut indent = 0;
    let mut idx = 0;
    for (pos, c) in line.char_indices() {
        match c {
            ' ' => {
                indent += 1;
                idx = pos + c.len_utf8();
            }
            '\t' => {
                indent += 4;
                idx = pos + c.len_utf8();
            }
            _ => {
                idx = pos;
                break;
            }
        }
    }
    let rest = &line[idx..];
    let mut chars = rest.chars();
    let first = chars.next()?;
    if matches!(first, '-' | '*' | '+') {
        let after = &rest[first.len_utf8()..];
        if after
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
        {
            return Some((indent, false, after.trim_start()));
        }
        return None;
    }
    if first.is_ascii_digit() {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits > 9 {
            return None;
        }
        let after = &rest[digits..];
        let sep = after.chars().next()?;
        if sep == '.' || sep == ')' {
            let tail = &after[1..];
            if tail.chars().next().is_some_and(char::is_whitespace) {
                return Some((indent, true, tail.trim_start()));
            }
        }
    }
    None
}

fn list(lines: &[&str], mut i: usize, out: &mut String) -> Result<usize, String> {
    let mut stack: Vec<(usize, bool)> = Vec::new();
    let mut had_item = false;
    while i < lines.len() {
        if let Some((indent, ordered, rest)) = list_marker(lines[i]) {
            while stack.last().is_some_and(|&(ind, _)| indent < ind) {
                close_list(out, stack.pop().unwrap().1);
            }
            if let Some(&(ind, kind)) = stack.last() {
                if indent < ind + 2 && kind != ordered {
                    close_list(out, stack.pop().unwrap().1);
                }
            }
            if stack.last().is_none_or(|&(ind, _)| indent >= ind + 2) {
                open_list(out, ordered);
                stack.push((indent, ordered));
            }
            let content = if let Some(task) = task_item(rest) {
                format!("{} {}", task.0, task.1)
            } else {
                rest.to_owned()
            };
            out.push_str("\\item ");
            out.push_str(&inline(&content)?);
            out.push('\n');
            had_item = true;
            i += 1;
        } else if lines[i].trim().is_empty()
            && i + 1 < lines.len()
            && list_marker(lines[i + 1]).is_some()
        {
            i += 1;
        } else if !lines[i].trim().is_empty()
            && lines[i].starts_with(char::is_whitespace)
            && had_item
            && fence_open(lines[i]).is_none()
        {
            out.push(' ');
            out.push_str(&inline(lines[i].trim())?);
            out.push('\n');
            i += 1;
        } else {
            break;
        }
    }
    while let Some((_, ordered)) = stack.pop() {
        close_list(out, ordered);
    }
    Ok(i)
}

fn task_item(rest: &str) -> Option<(&'static str, &str)> {
    let t = rest.trim_start();
    for (prefix, mark) in [("[x]", "$\\boxtimes$"), ("[X]", "$\\boxtimes$"), ("[ ]", "$\\square$")] {
        if let Some(after) = t.strip_prefix(prefix) {
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return Some((mark, after.trim_start()));
            }
        }
    }
    None
}

fn open_list(out: &mut String, ordered: bool) {
    if ordered {
        out.push_str("\\begin{enumerate}[leftmargin=1.8em]\n");
    } else {
        out.push_str("\\begin{itemize}[leftmargin=1.5em]\n");
    }
}

fn close_list(out: &mut String, ordered: bool) {
    if ordered {
        out.push_str("\\end{enumerate}\n");
    } else {
        out.push_str("\\end{itemize}\n");
    }
}

// ---------------------------------------------------------------- таблицы

fn is_table_start(lines: &[&str], i: usize) -> bool {
    i + 1 < lines.len()
        && lines[i].contains('|')
        && lines[i + 1].contains('-')
        && is_table_sep(lines[i + 1])
        && cells(lines[i]).len() == cells(lines[i + 1]).len()
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return false;
    }
    let mut has_dash = false;
    for c in t.chars() {
        match c {
            '|' | ':' | '-' | ' ' | '\t' => {
                if c == '-' {
                    has_dash = true;
                }
            }
            _ => return false,
        }
    }
    has_dash
}

fn cells(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut code = false;
    let chars: Vec<char> = line.trim().chars().collect();
    let mut k = 0;
    while k < chars.len() {
        let c = chars[k];
        if c == '\\' && chars.get(k + 1) == Some(&'|') {
            cur.push('|');
            k += 2;
            continue;
        }
        if c == '`' {
            code = !code;
            cur.push(c);
        } else if c == '|' && !code {
            out.push(cur.trim().to_owned());
            cur.clear();
        } else {
            cur.push(c);
        }
        k += 1;
    }
    out.push(cur.trim().to_owned());
    let trimmed = line.trim();
    if trimmed.starts_with('|') && !out.is_empty() {
        out.remove(0);
    }
    if trimmed.ends_with('|') && !trimmed.ends_with("\\|") {
        out.pop();
    }
    out
}

fn table(lines: &[&str], mut i: usize, out: &mut String) -> Result<usize, String> {
    let header = cells(lines[i]);
    let sep = cells(lines[i + 1]);
    let n = header.len().max(1);
    let align = |cell: &str| {
        if cell.starts_with(':') && cell.ends_with(':') {
            "\\centering"
        } else if cell.ends_with(':') {
            "\\raggedleft"
        } else {
            "\\raggedright"
        }
    };
    out.push_str("{\\small\n\\begin{longtable}{");
    for k in 0..n {
        let a = sep
            .get(k)
            .map_or("\\raggedright", |c| align(c));
        if n == 1 {
            out.push_str(&format!(">{{{a}\\arraybackslash}}p{{\\linewidth}}"));
        } else {
            out.push_str(&format!(
                ">{{{a}\\arraybackslash}}p{{\\dimexpr(\\linewidth-{}\\tabcolsep)/{n}\\relax}}",
                n * 2
            ));
        }
    }
    out.push_str("}\n\\toprule\n");
    for k in 0..n {
        if k > 0 {
            out.push_str(" & ");
        }
        let cell = header.get(k).map_or("", String::as_str);
        out.push_str("\\textbf{");
        out.push_str(&inline(cell)?);
        out.push('}');
    }
    out.push_str(" \\\\\n\\midrule\n\\endhead\n");
    i += 2;
    while i < lines.len() && !lines[i].trim().is_empty() && lines[i].contains('|') {
        let row = cells(lines[i]);
        for k in 0..n {
            if k > 0 {
                out.push_str(" & ");
            }
            let cell = row.get(k).map_or("", String::as_str);
            out.push_str(&inline(cell)?);
        }
        out.push_str(" \\\\\n");
        i += 1;
    }
    out.push_str("\\bottomrule\n\\end{longtable}\n}\n\\vspace{0.4em}\n");
    Ok(i)
}

// ---------------------------------------------------------------- inline

fn inline(text: &str) -> Result<String, String> {
    let chars: Vec<char> = text.chars().collect();
    inline_chars(&chars, 0)
}

fn inline_chars(s: &[char], depth: usize) -> Result<String, String> {
    if depth > 8 {
        let mut out = String::new();
        for &c in s {
            push_text_char(&mut out, c);
        }
        return Ok(out);
    }
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];

        if c == '\\' && i + 1 < s.len() {
            let next = s[i + 1];
            if next == '(' {
                if let Some(end) = find_seq(s, i + 2, &['\\', ')']) {
                    let math: String = s[i + 2..end].iter().collect();
                    out.push('$');
                    out.push_str(&math_to_latex(&math)?);
                    out.push('$');
                    i = end + 2;
                    continue;
                }
            } else if next == '[' {
                if let Some(end) = find_seq(s, i + 2, &['\\', ']']) {
                    let math: String = s[i + 2..end].iter().collect();
                    out.push_str("\\[");
                    out.push_str(&math_to_latex(&math)?);
                    out.push_str("\\]");
                    i = end + 2;
                    continue;
                }
            } else if "\\`*_{}[]()#+-.!|~>".contains(next) {
                push_text_char(&mut out, next);
                i += 2;
                continue;
            }
        }

        if c == '`' {
            let run = count_run(s, i, '`');
            if let Some((content, next)) = find_code_span(s, i + run, run) {
                out.push_str("\\texttt{");
                for &ch in &content {
                    push_text_char(&mut out, ch);
                }
                out.push('}');
                i = next;
                continue;
            }
        }

        if c == '$' {
            if i + 1 < s.len() && s[i + 1] == '$' {
                if let Some(end) = find_seq(s, i + 2, &['$', '$']) {
                    let math: String = s[i + 2..end].iter().collect();
                    out.push_str("\\[");
                    out.push_str(&math_to_latex(&math)?);
                    out.push_str("\\]");
                    i = end + 2;
                    continue;
                }
            } else if let Some(end) = find_inline_math(s, i + 1) {
                let math: String = s[i + 1..end].iter().collect();
                out.push('$');
                out.push_str(&math_to_latex(&math)?);
                out.push('$');
                i = end + 1;
                continue;
            }
        }

        if c == '!' && i + 1 < s.len() && s[i + 1] == '[' {
            if let Some((alt, url, next)) = parse_link(s, i + 1) {
                out.push_str(&render_image(&alt, &url)?);
                i = next;
                continue;
            }
        }
        if c == '[' {
            if let Some((label, url, next)) = parse_link(s, i) {
                out.push_str(&render_link(&label, &url)?);
                i = next;
                continue;
            }
        }

        if (c == '*' || c == '_') && i + 1 < s.len() && s[i + 1] == c {
            let delim = [c, c];
            if let Some(end) = find_seq(s, i + 2, &delim) {
                if end > i + 2 && valid_open_close(s, i, end + 2, c) {
                    let inner: String = s[i + 2..end].iter().collect();
                    out.push_str("\\textbf{");
                    out.push_str(&inline_chars(&inner.chars().collect::<Vec<_>>(), depth + 1)?);
                    out.push('}');
                    i = end + 2;
                    continue;
                }
            }
        }

        if c == '~' && i + 1 < s.len() && s[i + 1] == '~' {
            if let Some(end) = find_seq(s, i + 2, &['~', '~']) {
                if end > i + 2 {
                    let inner: String = s[i + 2..end].iter().collect();
                    out.push_str("\\textcolor{gray}{");
                    out.push_str(&inline_chars(&inner.chars().collect::<Vec<_>>(), depth + 1)?);
                    out.push('}');
                    i = end + 2;
                    continue;
                }
            }
        }

        if c == '*' || c == '_' {
            if let Some(end) = find_single(s, i + 1, c) {
                if end > i + 1 && valid_open_close(s, i, end + 1, c) {
                    let inner: String = s[i + 1..end].iter().collect();
                    out.push_str("\\emph{");
                    out.push_str(&inline_chars(&inner.chars().collect::<Vec<_>>(), depth + 1)?);
                    out.push('}');
                    i = end + 1;
                    continue;
                }
            }
        }

        if (c == 'h' || c == 'H') && starts_url(s, i) {
            let mut end = i;
            while end < s.len() && !s[end].is_whitespace() && !"<>\"".contains(s[end]) {
                end += 1;
            }
            while end > i && ".,;:!?".contains(s[end - 1]) {
                end -= 1;
            }
            let url: String = s[i..end].iter().collect();
            out.push_str("\\url{");
            out.push_str(&url_argument(&url));
            out.push('}');
            i = end;
            continue;
        }

        if c == '\n' {
            out.push(' ');
            i += 1;
            continue;
        }
        push_text_char(&mut out, c);
        i += 1;
    }
    Ok(out)
}

fn find_seq(s: &[char], from: usize, pat: &[char]) -> Option<usize> {
    if pat.is_empty() || from + pat.len() > s.len() {
        return None;
    }
    (from..=s.len() - pat.len()).find(|&k| s[k..k + pat.len()] == *pat)
}

fn count_run(s: &[char], from: usize, ch: char) -> usize {
    s[from..].iter().take_while(|&&c| c == ch).count()
}

fn find_code_span(s: &[char], from: usize, run: usize) -> Option<(Vec<char>, usize)> {
    let mut i = from;
    while i < s.len() {
        if s[i] == '`' {
            let n = count_run(s, i, '`');
            if n == run {
                return Some((s[from..i].to_vec(), i + n));
            }
            i += n;
        } else {
            i += 1;
        }
    }
    None
}

fn find_inline_math(s: &[char], from: usize) -> Option<usize> {
    let mut i = from;
    while i < s.len() {
        if s[i] == '\n' {
            return None;
        }
        if s[i] == '$' && s[i + 1..].first() != Some(&'$') {
            let escaped = i > from && s[i - 1] == '\\';
            if !escaped && i > from {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn find_single(s: &[char], from: usize, ch: char) -> Option<usize> {
    let mut i = from;
    while i < s.len() {
        if s[i] == '\n' {
            return None;
        }
        if s[i] == '\\' && i + 1 < s.len() {
            i += 2;
            continue;
        }
        if s[i] == ch {
            if i + 1 < s.len() && s[i + 1] == ch {
                i += 2;
                continue;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

fn valid_open_close(s: &[char], open: usize, after: usize, ch: char) -> bool {
    if s[open + 1..after - 1].iter().all(|c| c.is_whitespace()) {
        return false;
    }
    if ch == '_' || ch == '*' {
        let before_ok = open == 0 || !s[open - 1].is_alphanumeric();
        let after_ok = after >= s.len() || !s[after].is_alphanumeric();
        if ch == '_' && !(before_ok && after_ok) {
            return false;
        }
    }
    true
}

fn parse_link(s: &[char], open: usize) -> Option<(String, String, usize)> {
    if s.get(open) != Some(&'[') {
        return None;
    }
    let mut close = open + 1;
    while close < s.len() && s[close] != ']' {
        if s[close] == '\n' {
            return None;
        }
        close += 1;
    }
    if close >= s.len() || s.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut end = close + 2;
    while end < s.len() && s[end] != ')' {
        if s[end] == '\n' {
            return None;
        }
        end += 1;
    }
    if end >= s.len() {
        return None;
    }
    let label: String = s[open + 1..close].iter().collect();
    let mut url: String = s[close + 2..end].iter().collect();
    if let Some(pos) = url.find(char::is_whitespace) {
        url.truncate(pos);
    }
    Some((label, url, end + 1))
}

fn starts_url(s: &[char], i: usize) -> bool {
    let prefix: String = s[i..s.len().min(i + 8)]
        .iter()
        .collect::<String>()
        .to_ascii_lowercase();
    (prefix.starts_with("http://") || prefix.starts_with("https://"))
        && (i == 0 || !s[i - 1].is_alphanumeric())
}

fn render_link(label: &str, url: &str) -> Result<String, String> {
    let text = inline(label)?;
    if !is_safe_url(url) {
        return Ok(text);
    }
    if label.trim() == url.trim() {
        return Ok(format!("\\url{{{}}}", url_argument(url)));
    }
    Ok(format!("\\href{{{}}}{{{text}}}", url_argument(url)))
}

fn render_image(alt: &str, url: &str) -> Result<String, String> {
    if is_safe_url(url) {
        let label = if alt.trim().is_empty() { url } else { alt };
        return render_link(label, url);
    }
    let label = if alt.trim().is_empty() { url } else { alt };
    inline(label)
}

fn is_safe_url(url: &str) -> bool {
    let low = url.to_ascii_lowercase();
    low.starts_with("http://") || low.starts_with("https://") || low.starts_with("mailto:")
}

/// Аргумент `\href`/`\url`: спецсимволы экранируются, не-ASCII кодируется
/// процентами, чтобы hyperref не спотыкался о кириллицу в адресе.
fn url_argument(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '\\' | '{' | '}' | ' ' => {
                let mut buf = [0u8; 4];
                for b in ch.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            '%' => out.push_str("\\%"),
            '#' => out.push_str("\\#"),
            '&' => out.push_str("\\&"),
            '_' => out.push_str("\\_"),
            '$' => out.push_str("\\$"),
            '~' => out.push_str("\\%7E"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            c => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------- LaTeX-текст

/// Обычный текст: экранирует спецсимволы LaTeX и заменяет то, чего нет в
/// T2A/utf8 (типографские знаки, стрелки, эмодзи), на LaTeX или ASCII.
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        push_text_char(&mut out, c);
    }
    out
}

fn push_text_char(out: &mut String, ch: char) {
    match ch {
        '\\' => out.push_str("\\textbackslash{}"),
        '{' => out.push_str("\\{"),
        '}' => out.push_str("\\}"),
        '$' => out.push_str("\\$"),
        '&' => out.push_str("\\&"),
        '#' => out.push_str("\\#"),
        '%' => out.push_str("\\%"),
        '_' => out.push_str("\\_"),
        '~' => out.push_str("\\textasciitilde{}"),
        '^' => out.push_str("\\textasciicircum{}"),
        '<' => out.push_str("\\textless{}"),
        '>' => out.push_str("\\textgreater{}"),
        '|' => out.push_str("\\textbar{}"),
        '\n' | '\r' | '\t' => out.push(' '),
        c if c.is_ascii() => out.push(c),
        c if ('\u{0400}'..='\u{04FF}').contains(&c) => out.push(c),
        c => {
            if !push_symbol(out, c) && !c.is_control() && !is_emoji(c) {
                out.push('?');
            }
        }
    }
}

fn is_emoji(c: char) -> bool {
    let n = c as u32;
    matches!(n, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE00..=0xFE0F | 0x200B..=0x200D | 0x20E3)
}

fn push_symbol(out: &mut String, c: char) -> bool {
    let mapped = match c {
        '\u{00A0}' | '\u{202F}' | '\u{2009}' => " ",
        '\u{2011}' | '\u{2010}' => "-",
        '\u{2013}' => "--",
        '\u{2014}' => "---",
        '\u{2018}' => "`",
        '\u{2019}' => "'",
        '\u{201A}' => ",",
        '\u{201C}' => "``",
        '\u{201D}' => "''",
        '\u{201E}' => "\"",
        '\u{2026}' => "\\ldots{}",
        '\u{2022}' => "\\textbullet{}",
        '\u{00AB}' => "\\guillemotleft{}",
        '\u{00BB}' => "\\guillemotright{}",
        '\u{00B7}' => "\\textperiodcentered{}",
        '\u{00B0}' => "\\textdegree{}",
        '\u{2116}' => "\\textnumero{}",
        '\u{00A9}' => "\\textcopyright{}",
        '\u{00AE}' => "\\textregistered{}",
        '\u{2122}' => "\\texttrademark{}",
        '\u{20AC}' => "\\texteuro{}",
        '\u{20BD}' => "руб.",
        '\u{2030}' => "\\textperthousand{}",
        '\u{00B1}' => "$\\pm$",
        '\u{00D7}' | '\u{2717}' | '\u{2718}' | '\u{2715}' => "$\\times$",
        '\u{00F7}' => "$\\div$",
        '\u{2248}' => "$\\approx$",
        '\u{2264}' => "$\\le$",
        '\u{2265}' => "$\\ge$",
        '\u{2260}' => "$\\ne$",
        '\u{2261}' => "$\\equiv$",
        '\u{221E}' => "$\\infty$",
        '\u{2192}' => "$\\rightarrow$",
        '\u{2190}' => "$\\leftarrow$",
        '\u{2194}' => "$\\leftrightarrow$",
        '\u{21D2}' => "$\\Rightarrow$",
        '\u{21D0}' => "$\\Leftarrow$",
        '\u{2197}' => "$\\nearrow$",
        '\u{2198}' => "$\\searrow$",
        '\u{2212}' => "$-$",
        '\u{2713}' | '\u{2714}' => "$\\checkmark$",
        '\u{2605}' | '\u{2606}' => "$\\star$",
        '\u{00BC}' => "1/4",
        '\u{00BD}' => "1/2",
        '\u{00BE}' => "3/4",
        '\u{03B1}' => "$\\alpha$",
        '\u{03B2}' => "$\\beta$",
        '\u{03B3}' => "$\\gamma$",
        '\u{03B4}' => "$\\delta$",
        '\u{03B5}' => "$\\varepsilon$",
        '\u{03B7}' => "$\\eta$",
        '\u{03B8}' => "$\\theta$",
        '\u{03BB}' => "$\\lambda$",
        '\u{03BC}' => "$\\mu$",
        '\u{03C0}' => "$\\pi$",
        '\u{03C3}' => "$\\sigma$",
        '\u{03C4}' => "$\\tau$",
        '\u{03C6}' => "$\\varphi$",
        '\u{03C9}' => "$\\omega$",
        '\u{0394}' => "$\\Delta$",
        '\u{03A3}' => "$\\Sigma$",
        '\u{03A9}' => "$\\Omega$",
        _ => return false,
    };
    out.push_str(mapped);
    true
}

/// Текст внутри verbatim: только символы, которые точно печатаются в T2A,
/// остальное заменяется ASCII-эквивалентом или выбрасывается.
fn sanitize_verbatim(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '\t' => out.push_str("    "),
            '\r' => {}
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            c if ('\u{0400}'..='\u{04FF}').contains(&c) => out.push(c),
            '\u{00A0}' | '\u{202F}' | '\u{2009}' => out.push(' '),
            '\u{2011}' | '\u{2010}' | '\u{2013}' => out.push('-'),
            '\u{2014}' => out.push_str("--"),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201C}' | '\u{201D}' | '\u{201E}' => out.push('"'),
            '\u{2026}' => out.push_str("..."),
            '\u{2022}' => out.push('*'),
            '\u{2192}' => out.push_str("->"),
            '\u{2190}' => out.push_str("<-"),
            '\u{2264}' => out.push_str("<="),
            '\u{2265}' => out.push_str(">="),
            '\u{2260}' => out.push_str("!="),
            c if !c.is_control() && !is_emoji(c) => out.push('?'),
            _ => {}
        }
    }
    out.replace("\\end{verbatim}", "\\end {verbatim}")
}

fn wrap_chars(text: &str, width: usize) -> Vec<String> {
    if text.chars().count() <= width {
        return vec![text.to_owned()];
    }
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut n = 0;
    for c in text.chars() {
        if n == width {
            parts.push(std::mem::take(&mut cur));
            n = 0;
        }
        cur.push(c);
        n += 1;
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

/// Формула: сохраняет LaTeX как есть, но не даёт формуле выйти за пределы
/// своего окружения (закрыть документ, прочитать файл, переопределить
/// категории символов).
fn math_to_latex(math: &str) -> Result<String, String> {
    const FORBIDDEN: &[&str] = &[
        "input",
        "include",
        "includeonly",
        "InputIfFileExists",
        "openin",
        "openout",
        "read",
        "write",
        "immediate",
        "special",
        "pdfliteral",
        "directlua",
        "catcode",
        "def",
        "edef",
        "gdef",
        "xdef",
        "let",
        "futurelet",
        "newcommand",
        "renewcommand",
        "providecommand",
        "DeclareRobustCommand",
        "makeatletter",
        "makeatother",
        "csname",
        "endcsname",
        "usepackage",
        "RequirePackage",
        "documentclass",
        "loadClass",
        "shipout",
        "output",
        "everypar",
        "everymath",
        "afterassignment",
        "aftergroup",
        "expandafter",
        "noexpand",
        "protected",
        "global",
        "long",
        "outer",
        "halign",
        "valign",
        "hbox",
        "vbox",
        "vtop",
        "setbox",
        "unbox",
        "insert",
        "mark",
    ];
    const ENVS: &[&str] = &[
        "aligned",
        "align",
        "align*",
        "gathered",
        "gather",
        "gather*",
        "cases",
        "matrix",
        "pmatrix",
        "bmatrix",
        "vmatrix",
        "Vmatrix",
        "smallmatrix",
        "array",
        "split",
        "multline",
        "multline*",
        "eqnarray",
        "eqnarray*",
        "subarray",
        "CD",
    ];
    let chars: Vec<char> = math.chars().collect();
    let mut out = String::with_capacity(math.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            if !chars[i + 1].is_ascii_alphabetic() {
                out.push(c);
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && chars[end].is_ascii_alphabetic() {
                end += 1;
            }
            let name: String = chars[start..end].iter().collect();
            if FORBIDDEN.contains(&name.as_str()) {
                return Err(format!("в формуле недопустимая команда \\{name}"));
            }
            if name == "begin" || name == "end" {
                let mut j = end;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if chars.get(j) == Some(&'{') {
                    let mut k = j + 1;
                    while k < chars.len() && chars[k] != '}' {
                        k += 1;
                    }
                    let env: String = chars[j + 1..k].iter().collect();
                    if !ENVS.contains(&env.as_str()) {
                        return Err(format!(
                            "в формуле недопустимое окружение {env}"
                        ));
                    }
                }
            }
            out.push('\\');
            out.push_str(&name);
            i = end;
            continue;
        }
        if c.is_ascii() {
            out.push(c);
        } else if let Some(mapped) = math_symbol(c) {
            out.push_str(mapped);
        } else if ('\u{0400}'..='\u{04FF}').contains(&c) {
            out.push(c);
        } else if !c.is_control() && !is_emoji(c) {
            out.push(' ');
        }
        i += 1;
    }
    Ok(out)
}

fn math_symbol(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{2212}' => "-",
        '\u{00D7}' => "\\times ",
        '\u{00F7}' => "\\div ",
        '\u{00B1}' => "\\pm ",
        '\u{2264}' => "\\le ",
        '\u{2265}' => "\\ge ",
        '\u{2260}' => "\\ne ",
        '\u{2248}' => "\\approx ",
        '\u{221E}' => "\\infty ",
        '\u{2192}' => "\\rightarrow ",
        '\u{2190}' => "\\leftarrow ",
        '\u{03B1}' => "\\alpha ",
        '\u{03B2}' => "\\beta ",
        '\u{03B3}' => "\\gamma ",
        '\u{03B4}' => "\\delta ",
        '\u{03B5}' => "\\varepsilon ",
        '\u{03B8}' => "\\theta ",
        '\u{03BB}' => "\\lambda ",
        '\u{03BC}' => "\\mu ",
        '\u{03C0}' => "\\pi ",
        '\u{03C3}' => "\\sigma ",
        '\u{03C4}' => "\\tau ",
        '\u{03C6}' => "\\varphi ",
        '\u{03C9}' => "\\omega ",
        '\u{0394}' => "\\Delta ",
        '\u{03A3}' => "\\Sigma ",
        '\u{03A9}' => "\\Omega ",
        '\u{00A0}' => " ",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_becomes_latex() {
        let text = "# Заголовок\n\n**жирный** и *курсив*, `код` и $E = mc^2$.\n\n- один\n  - вложенный\n- два\n\n```rust\nfn main() {}\n```\n\n| A | B |\n|---|---:|\n| 1 | 2 |\n";
        let tex = markdown_to_latex(text).unwrap();
        assert!(tex.contains("\\section*{Заголовок}"), "{tex}");
        assert!(tex.contains("\\textbf{жирный}"), "{tex}");
        assert!(tex.contains("\\emph{курсив}"), "{tex}");
        assert!(tex.contains("\\texttt{код}"), "{tex}");
        assert!(tex.contains("$E = mc^2$"), "{tex}");
        assert!(tex.contains("\\begin{itemize}"), "{tex}");
        assert!(tex.contains("\\begin{verbatim}"), "{tex}");
        assert!(tex.contains("\\begin{longtable}"), "{tex}");
    }

    #[test]
    fn math_is_preserved_but_cannot_escape_document() {
        let ok = markdown_to_latex("Формула: $\\frac{a}{b} \\le \\sqrt{x}$").unwrap();
        assert!(ok.contains("$\\frac{a}{b} \\le \\sqrt{x}$"), "{ok}");
        let bad = markdown_to_latex("$\\end{document}$");
        assert!(bad.is_err(), "{bad:?}");
        let bad = markdown_to_latex("$\\input{/etc/passwd}$");
        assert!(bad.is_err(), "{bad:?}");
    }

    #[test]
    fn special_characters_are_escaped() {
        let tex = escape_text("100% & $x$ #1 _a_ {b} <c> № «да» — …");
        assert!(tex.contains("100\\% \\& \\$x\\$ \\#1 \\_a\\_ \\{b\\}"), "{tex}");
        assert!(tex.contains("\\textnumero{}"), "{tex}");
        assert!(tex.contains("\\guillemotleft{}"), "{tex}");
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn html_has_header_and_escapes_metadata() {
        let html = build_html("Привет, **мир**!", "Сессия <1>", "user", "22.12.2026");
        assert!(html.contains("Вопрос"), "{html}");
        assert!(html.contains("Сессия &lt;1&gt;"), "{html}");
        assert!(html.contains("renderMarkdown"), "{html}");
        assert!(
            html.contains(&aipanel_proto::b64::encode("Привет, **мир**!".as_bytes())),
            "в HTML нет полезной нагрузки"
        );
        assert!(!html.contains("<1>"), "заголовок не экранирован");
    }

    #[test]
    fn export_builds_real_pdf_when_pdflatex_installed() {
        if find_pdflatex().is_none() {
            return;
        }
        let text = "## Проверка\n\nПривет, **мир**! № 1 — «цитата»… ~~старое~~ 😀 α β. Формула $E = mc^2$ и ссылка https://example.com/a_b?x=1&y=2#f, а также [пример](https://example.com/a_b?x=1&y=2#f).\n\n> цитата\n\n1. первый\n2. второй\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n\n| A | B |\n|---|---:|\n| 1 | 2 |\n\n- пункт\n- второй\n\n- [x] сделано";
        let bytes = runtime()
            .block_on(export(text, "Сессия", "assistant", "18.12.2026, 12:00"))
            .unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "не PDF: {:?}", &bytes[..bytes.len().min(8)]);
        assert!(bytes.len() > 1000);
    }

    #[test]
    fn export_falls_back_to_html_without_latex() {
        let Some(browser) = find_browser() else {
            return;
        };
        let text = "## Проверка\n\nПривет, **мир**! № 1 — «цитата»… ~~старое~~ 😀 α β. Формула $E = mc^2$ и ссылка https://example.com/a_b?x=1&y=2#f, а также [пример](https://example.com/a_b?x=1&y=2#f).\n\n> цитата\n\n1. первый\n2. второй\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n\n| A | B |\n|---|---:|\n| 1 | 2 |\n\n- пункт\n- второй\n\n- [x] сделано";
        let bytes = runtime()
            .block_on(export_with(
                text,
                "Сессия",
                "assistant",
                "18.12.2026, 12:00",
                None,
                Some(browser.clone()),
            ))
            .unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "не PDF: {:?}", &bytes[..bytes.len().min(8)]);
        assert!(bytes.len() > 1000);

        // Сломанный pdflatex тоже не должен мешать: уходим в HTML-запас.
        let bytes = runtime()
            .block_on(export_with(
                "Простой ответ с **жирным**",
                "Сессия",
                "user",
                "22.12.2026",
                Some(PathBuf::from("aipanel-no-such-pdflatex")),
                Some(browser),
            ))
            .unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn without_latex_and_browser_error_names_both() {
        let err = runtime()
            .block_on(export_with("привет", "", "user", "", None, None))
            .unwrap_err();
        assert!(err.contains("LaTeX"), "{err}");
        assert!(err.contains("браузер"), "{err}");
    }
}
