use std::{path::Path, sync::OnceLock};

use super::postprocess::HTML_SOURCE_CLASS;
use crate::cli::Theme;

static LIGHT_STYLES: OnceLock<String> = OnceLock::new();
static DARK_STYLES: OnceLock<String> = OnceLock::new();

pub(super) fn theme_styles(theme: Theme) -> &'static str {
    match theme {
        Theme::Light | Theme::System => {
            LIGHT_STYLES.get_or_init(|| build_theme_styles(LIGHT_CSS, LIGHT_THEME_OVERRIDES))
        }
        Theme::Dark => {
            DARK_STYLES.get_or_init(|| build_theme_styles(DARK_CSS, DARK_THEME_OVERRIDES))
        }
    }
}

fn build_theme_styles(theme_css: &str, theme_overrides: &str) -> String {
    [
        font_face_css().as_str(),
        "\n",
        theme_css,
        "\n",
        COMMON_OVERRIDES,
        "\n",
        html_source_css().as_str(),
        "\n",
        source_file_css().as_str(),
        "\n",
        theme_overrides,
    ]
    .concat()
}

pub(super) const SOURCE_FILE_CLASS: &str = "doctty-source-file";

// The viewer cannot scroll sideways, so long lines of a file wrap.
fn source_file_css() -> String {
    format!(
        ".markdown-body .{SOURCE_FILE_CLASS} pre code {{\n  white-space: pre-wrap;\n  overflow-wrap: anywhere;\n}}"
    )
}

fn html_source_css() -> String {
    format!(
        ".markdown-body .{HTML_SOURCE_CLASS} {{\n  white-space: pre-wrap;\n  overflow-wrap: break-word;\n  margin-bottom: 16px;\n}}"
    )
}

pub const MONA_SANS_URL: &str = "doctty-file://doctty-assets/fonts/MonaSansVF.woff2";

pub fn mona_sans_woff2() -> &'static [u8] {
    include_bytes!("../assets/fonts/MonaSansVF.woff2")
}

fn font_face_css() -> String {
    format!(
        r#"
@font-face {{
  font-family: 'Mona Sans VF';
  src: url('{MONA_SANS_URL}') format('woff2');
  font-weight: 200 900;
  font-stretch: 75% 125%;
  font-style: normal;
  font-optical-sizing: auto;
}}

@font-face {{
  font-family: 'Mona Sans VF';
  src: url('{MONA_SANS_URL}') format('woff2');
  font-weight: 200 900;
  font-stretch: 75% 125%;
  font-style: italic;
  font-optical-sizing: auto;
}}
"#
    )
}

fn path_url(path: &Path) -> String {
    let mut encoded = String::from("file://");
    let display = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    for byte in display.to_string_lossy().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

pub(super) fn directory_url(path: &Path) -> String {
    let mut encoded = path_url(path);
    if !encoded.ends_with('/') {
        encoded.push('/');
    }
    encoded
}

const LIGHT_CSS: &str = include_str!("../assets/github-markdown-light.css");

const COMMON_OVERRIDES: &str = r#"
body {
  margin: 0;
}
.doctty-page {
  padding: 8px;
  display: flex;
  justify-content: center;
}
.markdown-body {
  width: calc(100vw - 16px);
  max-width: none;
  background: transparent;
  font-family: 'Mona Sans VF', -apple-system, system-ui, "Segoe UI", "Noto Sans",
    Helvetica, Arial, sans-serif, "Apple Color Emoji", "Segoe UI Emoji";
}
.markdown-body a {
  text-decoration: underline;
}
.markdown-body hr {
  height: 1px;
}
.markdown-body img {
  max-width: 100%;
}
.markdown-body img:not([height]) {
  height: auto;
}
.markdown-body [align="center"] {
  text-align: center;
}
.markdown-body [align="left"] {
  text-align: left;
}
.markdown-body [align="right"] {
  text-align: right;
}
.markdown-body [align] > img:only-child {
  display: block;
}
.markdown-body [align="center"] > img:only-child {
  margin-left: auto;
  margin-right: auto;
}
.markdown-body [align="right"] > img:only-child {
  margin-left: auto;
}
.markdown-body [align="left"] > img:only-child {
  margin-right: auto;
}
.markdown-body .doctty-math-inline > math[display="block"] {
  display: inline;
}
.markdown-body .doctty-math-display {
  margin-bottom: 16px;
  overflow-x: auto;
}
.markdown-body merror {
  background: none;
  border: none;
  color: var(--fgColor-danger);
}
.markdown-body p > img:only-child {
  display: block;
}
.doctty-mermaid {
  margin: 16px 0;
  display: flex;
  justify-content: center;
  overflow: hidden;
  max-width: min(100%, 420px);
  margin-left: auto;
  margin-right: auto;
}
.doctty-mermaid img,
.doctty-mermaid-diagram {
  display: block;
  width: 100%;
  max-width: 100%;
  height: auto;
  margin: 0 auto;
  flex: 0 1 auto;
}
.doctty-mermaid-fallback {
  color: #57606a;
  font-weight: 600;
  flex-direction: column;
  align-items: center;
}
.doctty-mermaid-error {
  margin-top: 4px;
  font-family: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono",
    monospace;
  font-size: 12px;
  font-weight: 400;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.markdown-body code,
.markdown-body tt,
.markdown-body pre,
.markdown-body kbd,
.markdown-body samp {
  font-family: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono",
    monospace !important;
}
"#;

// The vendored stylesheet colors `.pl-ii` (invalid tokens) with Primer
// variables it never defines; the values are Primer's for each theme.
const LIGHT_THEME_OVERRIDES: &str = r#"
body {
  background: #ffffff;
}
.markdown-body {
  --fgColor-danger: #d1242f;
  --bgColor-danger-muted: #ffebe9;
}
"#;

const DARK_CSS: &str = include_str!("../assets/github-markdown-dark.css");

const DARK_THEME_OVERRIDES: &str = r#"
body {
  background: #0d1117;
}
.markdown-body {
  --fgColor-danger: #f85149;
  --bgColor-danger-muted: #f851491a;
}
.doctty-mermaid-fallback {
  color: #8b949e;
  font-weight: 600;
}
"#;
