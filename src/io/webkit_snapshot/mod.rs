use std::path::Path;

#[cfg(target_os = "macos")]
use std::{
    fs,
    process::Command,
    sync::{Mutex, OnceLock},
};

#[cfg(target_os = "macos")]
use anyhow::Context;
use anyhow::{Result, bail};
#[cfg(target_os = "macos")]
use tracing::info_span;

mod diagnostics;
#[cfg(any(target_os = "macos", test))]
mod paths;
mod script;
#[cfg(test)]
mod tests;

pub use self::diagnostics::{
    SnapshotAssetDiagnostics, SnapshotDiagnostics, SnapshotResult, SnapshotTypographyDiagnostics,
};
#[cfg(target_os = "macos")]
use self::{
    paths::{cleanup_workspace, common_read_access_root, create_workspace},
    script::SWIFT_SNAPSHOT_SCRIPT,
};

#[cfg(any(target_os = "macos", test))]
pub use self::paths::srcset_urls;

/// Read-only WebKit file access root for compiled renderer HTML, including
/// referenced assets in parent directories and the generated HTML location.
#[cfg(any(target_os = "macos", test))]
pub fn compiled_renderer_read_root(
    html: &str,
    base_dir: &Path,
    html_path: &Path,
) -> Result<std::path::PathBuf> {
    let root = paths::viewer_read_access_root(html, base_dir, html_path);
    if root == Path::new("/") {
        bail!(
            "refusing unrestricted WebKit filesystem read access; \
             render the HTML and required images in an isolated temporary folder"
        );
    }
    Ok(root)
}

/// Replaces the reserved bundled-font URL with a data URL, but only inside the
/// head `<style>` element, so document text that quotes the declaration is untouched.
/// The snapshot path loads the page with `loadFileURL`, which has no scheme handler.
#[cfg(any(target_os = "macos", test))]
fn inline_bundled_font(html: &str) -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    use crate::render::github_html::{MONA_SANS_URL, mona_sans_woff2};

    let Some(head_end) = html.find("</head>") else {
        return html.to_string();
    };
    let Some(start) = html[..head_end]
        .find("<style>")
        .map(|index| index + "<style>".len())
    else {
        return html.to_string();
    };
    let Some(length) = html[start..head_end].find("</style>") else {
        return html.to_string();
    };
    let end = start + length;
    let reserved = format!("src: url('{MONA_SANS_URL}') format('woff2');");
    let inlined = format!(
        "src: url('data:font/woff2;base64,{}') format('woff2');",
        STANDARD.encode(mona_sans_woff2())
    );
    format!(
        "{}{}{}",
        &html[..start],
        html[start..end].replace(&reserved, &inlined),
        &html[end..]
    )
}

#[cfg(target_os = "macos")]
pub fn render_html_to_png(
    html: &str,
    base_dir: &Path,
    viewport_width_px: u32,
) -> Result<SnapshotResult> {
    let _span = info_span!("webkit_snapshot.render_html_to_png", viewport_width_px).entered();
    let _guard = snapshot_render_lock()
        .lock()
        .map_err(|_| anyhow::anyhow!("snapshot render lock poisoned"))?;
    let read_access_root = common_read_access_root(html, base_dir);
    let workspace = create_workspace(base_dir, &read_access_root)?;
    let html_path = workspace.join("document.html");
    let script_path = workspace.join("snapshot.swift");
    let output_path = workspace.join("snapshot.png");
    let report_path = workspace.join("snapshot-report.json");

    fs::write(&html_path, inline_bundled_font(html))
        .context("failed to write html snapshot input")?;
    fs::write(&script_path, SWIFT_SNAPSHOT_SCRIPT)
        .context("failed to write swift snapshot helper")?;
    let output = Command::new("swift")
        .arg(&script_path)
        .arg(&html_path)
        .arg(&read_access_root)
        .arg(&output_path)
        .arg(&report_path)
        .arg(viewport_width_px.to_string())
        .output()
        .context("failed to execute swift snapshot helper")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let _ = cleanup_workspace(&workspace);
        if stderr.is_empty() {
            bail!("swift snapshot helper exited with {}", output.status);
        }
        bail!(
            "swift snapshot helper exited with {}: {}",
            output.status,
            stderr
        );
    }

    let png_bytes = fs::read(&output_path).context("swift snapshot helper did not produce png")?;
    let diagnostics = fs::read(&report_path)
        .context("swift snapshot helper did not produce diagnostics report")
        .and_then(|bytes| {
            serde_json::from_slice::<SnapshotDiagnostics>(&bytes)
                .context("swift snapshot helper produced invalid diagnostics report")
        })?;
    let _ = cleanup_workspace(&workspace);
    Ok(SnapshotResult {
        png_bytes,
        diagnostics,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn render_html_to_png(
    _html: &str,
    _base_dir: &Path,
    _viewport_width_px: u32,
) -> Result<SnapshotResult> {
    bail!("webkit snapshot rendering is only supported on macOS");
}

#[cfg(target_os = "macos")]
fn snapshot_render_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}
