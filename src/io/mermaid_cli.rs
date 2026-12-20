use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use tracing::info_span;

use crate::cli::Theme;

static WORKSPACE_COUNTER: AtomicU64 = AtomicU64::new(0);
static CACHE_WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Upper bound on the bytes kept in the Mermaid cache directory.
pub const DEFAULT_CACHE_LIMIT_BYTES: u64 = 32 * 1024 * 1024;

const TEMP_SUFFIX: &str = ".tmp";

/// A temporary cache file older than this belongs to a writer that died.
const STALE_TEMP_AGE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug)]
pub struct MermaidCliRenderer {
    command: PathBuf,
    base_args: Vec<OsString>,
    cache_dir: PathBuf,
    cache_limit: u64,
}

impl MermaidCliRenderer {
    #[must_use]
    pub fn from_env() -> Self {
        if let Some(command) = std::env::var_os("DOCTTY_MERMAID_CMD") {
            return Self {
                command: PathBuf::from(command),
                base_args: Vec::new(),
                cache_dir: default_cache_root().join("mermaid"),
                cache_limit: DEFAULT_CACHE_LIMIT_BYTES,
            };
        }

        if command_exists("mmdc") {
            return Self {
                command: PathBuf::from("mmdc"),
                base_args: Vec::new(),
                cache_dir: default_cache_root().join("mermaid"),
                cache_limit: DEFAULT_CACHE_LIMIT_BYTES,
            };
        }

        if command_exists("npx") {
            return Self {
                command: PathBuf::from("npx"),
                base_args: vec![
                    OsString::from("-y"),
                    OsString::from("@mermaid-js/mermaid-cli"),
                ],
                cache_dir: default_cache_root().join("mermaid"),
                cache_limit: DEFAULT_CACHE_LIMIT_BYTES,
            };
        }

        Self {
            command: PathBuf::from("mmdc"),
            base_args: Vec::new(),
            cache_dir: default_cache_root().join("mermaid"),
            cache_limit: DEFAULT_CACHE_LIMIT_BYTES,
        }
    }

    #[must_use]
    pub fn new(command: impl Into<PathBuf>) -> Self {
        Self {
            command: command.into(),
            base_args: Vec::new(),
            cache_dir: default_cache_root().join("mermaid"),
            cache_limit: DEFAULT_CACHE_LIMIT_BYTES,
        }
    }

    #[must_use]
    pub fn with_cache_dir(command: impl Into<PathBuf>, cache_dir: PathBuf) -> Self {
        Self {
            command: command.into(),
            base_args: Vec::new(),
            cache_dir,
            cache_limit: DEFAULT_CACHE_LIMIT_BYTES,
        }
    }

    #[must_use]
    pub fn with_cache_limit(mut self, bytes: u64) -> Self {
        self.cache_limit = bytes;
        self
    }

    pub fn render_png(&self, source: &str, theme: Theme) -> Result<Vec<u8>> {
        self.render_png_sized(source, None, theme)
    }

    pub fn render_svg_sized(
        &self,
        source: &str,
        scale: Option<f32>,
        theme: Theme,
    ) -> Result<String> {
        let svg_bytes = self.render_bytes_sized(source, "svg", scale, theme)?;
        String::from_utf8(svg_bytes).context("mermaid svg output was not valid utf-8")
    }

    pub fn render_png_sized(
        &self,
        source: &str,
        scale: Option<f32>,
        theme: Theme,
    ) -> Result<Vec<u8>> {
        self.render_bytes_sized(source, "png", scale, theme)
    }

    fn render_bytes_sized(
        &self,
        source: &str,
        extension: &str,
        scale: Option<f32>,
        theme: Theme,
    ) -> Result<Vec<u8>> {
        let _span = info_span!(
            "mermaid.render",
            extension,
            scale = scale.unwrap_or_default(),
            theme = theme.as_str()
        )
        .entered();
        let key = self.cache_key(source, extension, scale, theme);
        let cache_path = self.cache_dir.join(format!("{key}.{extension}"));
        if let Ok(cached) = fs::read(&cache_path) {
            mark_used(&cache_path);
            return Ok(cached);
        }

        let workspace = create_workspace()?;
        let input = workspace.join("diagram.mmd");
        let output = workspace.join(format!("diagram.{extension}"));

        fs::write(&input, source)?;
        let mut command = Command::new(&self.command);
        command
            .args(&self.base_args)
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .arg("-b")
            .arg("transparent")
            .arg("-t")
            .arg(mermaid_theme_name(theme))
            // mermaid-cli names every SVG `my-svg` and scopes its styles by that
            // id, so diagrams sharing one page would restyle each other.
            .arg("-I")
            .arg(format!("doctty-mermaid-{key}"));

        // No width option: mermaid-cli 12 removed `-w` and its `--size` does not exist in 11.
        if let Some(scale) = scale.filter(|scale| scale.is_finite() && *scale > 0.0) {
            command.arg("-s").arg(scale.to_string());
        }

        command.stdout(Stdio::null()).stderr(Stdio::piped());

        let command_output = command
            .output()
            .with_context(|| format!("failed to execute {}", self.command.display()))?;

        if !command_output.status.success() {
            let stderr = String::from_utf8_lossy(&command_output.stderr)
                .trim()
                .to_string();
            if stderr.is_empty() {
                bail!("mermaid renderer exited with {}", command_output.status);
            }
            bail!(
                "mermaid renderer exited with {}: {}",
                command_output.status,
                stderr
            );
        }

        let rendered = fs::read(&output)
            .with_context(|| format!("mermaid renderer did not produce {}", output.display()))?;
        self.store(&cache_path, &rendered);
        let _ = fs::remove_dir_all(workspace);
        Ok(rendered)
    }

    fn cache_key(&self, source: &str, extension: &str, scale: Option<f32>, theme: Theme) -> String {
        let scale_key = scale
            .filter(|value| value.is_finite() && *value > 0.0)
            .map(|value| format!("{value:.3}"))
            .unwrap_or_else(|| "default".to_string());
        let theme_key = mermaid_theme_name(theme);
        let base_args = self
            .base_args
            .iter()
            .map(|value| value.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\u{1f}");
        let identity = command_identity(&self.command);
        stable_cache_key(&[
            // Entries from before the per-diagram SVG id must not be reused.
            "svg-id",
            self.command.to_string_lossy().as_ref(),
            identity.as_str(),
            base_args.as_str(),
            extension,
            scale_key.as_str(),
            theme_key,
            source,
        ])
    }

    /// Caching is best effort: a failure here never fails the render.
    fn store(&self, cache_path: &Path, rendered: &[u8]) {
        if fs::create_dir_all(&self.cache_dir).is_err() {
            return;
        }
        let Some(name) = cache_path.file_name() else {
            return;
        };
        // Readers only open finished names, so a write cut short is never a hit.
        let temp = self.cache_dir.join(format!(
            ".{}.{}-{}{TEMP_SUFFIX}",
            name.to_string_lossy(),
            std::process::id(),
            CACHE_WRITE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        // Syncing before the rename keeps a power loss from leaving a
        // truncated file under the finished name.
        let written = fs::File::create(&temp)
            .and_then(|mut file| {
                std::io::Write::write_all(&mut file, rendered)?;
                file.sync_all()
            })
            .is_ok();
        if !written || fs::rename(&temp, cache_path).is_err() {
            let _ = fs::remove_file(&temp);
            return;
        }
        evict_to_limit(&self.cache_dir, self.cache_limit);
    }
}

/// Records a cache hit in the entry's mtime, which orders eviction.
fn mark_used(path: &Path) {
    let _ = fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(SystemTime::now()));
}

/// Removes temporary files left by dead writers, then the least recently
/// used entries until the directory fits in `limit` bytes.
fn evict_to_limit(cache_dir: &Path, limit: u64) {
    let Ok(read_dir) = fs::read_dir(cache_dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut entries = Vec::new();
    let mut total = 0_u64;
    for entry in read_dir.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        let path = entry.path();
        if entry.file_name().to_string_lossy().ends_with(TEMP_SUFFIX) {
            let age = now.duration_since(modified).unwrap_or_default();
            if age >= STALE_TEMP_AGE {
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        total = total.saturating_add(metadata.len());
        entries.push((modified, metadata.len(), path));
    }
    if total <= limit {
        return;
    }
    entries.sort_by(|(a_time, _, a_path), (b_time, _, b_path)| {
        a_time.cmp(b_time).then_with(|| a_path.cmp(b_path))
    });
    for (_, len, path) in entries {
        if total <= limit {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// Identifies the installed renderer without starting it, so a cache hit
/// spawns nothing. Package managers replace files when they upgrade a CLI,
/// which changes the inode and ctime even when the size and mtime stay the
/// same (npm normalizes mtimes in its tarballs).
fn command_identity(command: &Path) -> String {
    let Some(resolved) = resolve_command(command) else {
        return String::from("unresolved");
    };
    let real = fs::canonicalize(&resolved).unwrap_or(resolved);
    let Ok(metadata) = fs::metadata(&real) else {
        return format!("{}\u{1f}missing", real.display());
    };
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    format!(
        "{}\u{1f}{}\u{1f}{modified}\u{1f}{}",
        real.display(),
        metadata.len(),
        change_stamp(&metadata)
    )
}

#[cfg(unix)]
fn change_stamp(metadata: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!(
        "{}:{}:{}",
        metadata.ino(),
        metadata.ctime(),
        metadata.ctime_nsec()
    )
}

#[cfg(not(unix))]
fn change_stamp(_metadata: &fs::Metadata) -> String {
    String::new()
}

/// Finds the file `Command` would run: a path with a separator as given,
/// a bare name through `PATH`.
fn resolve_command(command: &Path) -> Option<PathBuf> {
    if command.components().count() > 1 {
        return Some(command.to_path_buf());
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).find_map(|dir| {
        let candidate = dir.join(command);
        if candidate.is_file() {
            return Some(candidate);
        }
        let exe = candidate.with_extension("exe");
        exe.is_file().then_some(exe)
    })
}

fn mermaid_theme_name(theme: Theme) -> &'static str {
    match theme {
        Theme::Light | Theme::System => "default",
        Theme::Dark => "dark",
    }
}

fn create_workspace() -> Result<PathBuf> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let counter = WORKSPACE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("doctty-mermaid-{timestamp}-{counter}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[allow(dead_code)]
fn _exists(path: &Path) -> bool {
    path.exists()
}

fn command_exists(command: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|path| {
            let candidate = path.join(command);
            candidate.exists() || candidate.with_extension("exe").exists()
        })
    })
}

fn default_cache_root() -> PathBuf {
    if cfg!(target_os = "macos")
        && let Some(home) = absolute_env_path("HOME")
    {
        return home.join("Library/Caches/doctty");
    }

    if let Some(root) = absolute_env_path("XDG_CACHE_HOME") {
        return root.join("doctty");
    }

    if let Some(home) = absolute_env_path("HOME") {
        return home.join(".cache/doctty");
    }

    std::env::temp_dir().join("doctty-cache")
}

/// An empty or relative value would resolve against the current directory,
/// usually the previewed repository; the XDG spec says to ignore it.
fn absolute_env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn stable_cache_key(parts: &[&str]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= u64::from(0xff_u8);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
