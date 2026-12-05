use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use tracing::info_span;

use crate::cli::Theme;

static WORKSPACE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct MermaidCliRenderer {
    commands: Vec<MermaidCommand>,
    cache_dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
struct MermaidCommand {
    program: PathBuf,
    base_args: Vec<OsString>,
}

impl MermaidCommand {
    fn new(program: impl Into<PathBuf>, base_args: &[&str]) -> Self {
        Self {
            program: program.into(),
            base_args: base_args.iter().map(OsString::from).collect(),
        }
    }
}

impl MermaidCliRenderer {
    #[must_use]
    pub fn from_env() -> Self {
        Self::resolve(std::env::var_os("DOCTTY_MERMAID_CMD"), command_exists)
    }

    fn resolve(override_command: Option<OsString>, command_exists: impl Fn(&str) -> bool) -> Self {
        if let Some(command) = override_command {
            return Self::with_commands(vec![MermaidCommand::new(command, &[])]);
        }

        let mut commands = Vec::new();
        // merman-cli renders without a browser; its `mmdc` subcommand is the
        // interface merman keeps compatible with mermaid-cli's flags. It runs
        // on a fixed clock unless told otherwise, which misplaces Gantt's
        // today marker, and it lacks features such as math, so a mermaid-cli
        // found after it still renders what merman-cli rejects.
        if command_exists("merman-cli") {
            commands.push(MermaidCommand::new(
                "merman-cli",
                &["mmdc", "-q", "--system-clock", "--system-timezone"],
            ));
        }
        if command_exists("mmdc") {
            commands.push(MermaidCommand::new("mmdc", &[]));
        } else if command_exists("npx") {
            commands.push(MermaidCommand::new(
                "npx",
                &["-y", "@mermaid-js/mermaid-cli"],
            ));
        }
        if commands.is_empty() {
            commands.push(MermaidCommand::new("mmdc", &[]));
        }

        Self::with_commands(commands)
    }

    fn with_commands(commands: Vec<MermaidCommand>) -> Self {
        Self {
            commands,
            cache_dir: default_cache_root().join("mermaid"),
        }
    }

    #[must_use]
    pub fn new(command: impl Into<PathBuf>) -> Self {
        Self::with_commands(vec![MermaidCommand::new(command, &[])])
    }

    #[must_use]
    pub fn with_cache_dir(command: impl Into<PathBuf>, cache_dir: PathBuf) -> Self {
        Self {
            commands: vec![MermaidCommand::new(command, &[])],
            cache_dir,
        }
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
        let mut errors = Vec::new();
        for command in &self.commands {
            match self.render_with(command, source, extension, scale, theme) {
                Ok(rendered) => return Ok(rendered),
                Err(error) => errors.push(format!("{error:#}")),
            }
        }
        bail!("{}", errors.join("\n"))
    }

    fn render_with(
        &self,
        renderer: &MermaidCommand,
        source: &str,
        extension: &str,
        scale: Option<f32>,
        theme: Theme,
    ) -> Result<Vec<u8>> {
        let cache_path = self.cache_path(renderer, source, extension, scale, theme);
        if let Ok(cached) = fs::read(&cache_path) {
            return Ok(cached);
        }

        let workspace = create_workspace()?;
        let input = workspace.join("diagram.mmd");
        let output = workspace.join(format!("diagram.{extension}"));

        fs::write(&input, source)?;
        let mut command = Command::new(&renderer.program);
        command
            .args(&renderer.base_args)
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .arg("-b")
            .arg("transparent")
            .arg("-t")
            .arg(mermaid_theme_name(theme));

        // No width option: mermaid-cli 12 removed `-w` and its `--size` does not exist in 11.
        if let Some(scale) = scale.filter(|scale| scale.is_finite() && *scale > 0.0) {
            command.arg("-s").arg(scale.to_string());
        }

        command.stdout(Stdio::null()).stderr(Stdio::piped());

        let command_output = command
            .output()
            .with_context(|| format!("failed to execute {}", renderer.program.display()))?;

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
        if let Some(parent) = cache_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&cache_path, &rendered);
        let _ = fs::remove_dir_all(workspace);
        Ok(rendered)
    }

    fn cache_path(
        &self,
        renderer: &MermaidCommand,
        source: &str,
        extension: &str,
        scale: Option<f32>,
        theme: Theme,
    ) -> PathBuf {
        let scale_key = scale
            .filter(|value| value.is_finite() && *value > 0.0)
            .map(|value| format!("{value:.3}"))
            .unwrap_or_else(|| "default".to_string());
        let theme_key = mermaid_theme_name(theme);
        let base_args = renderer
            .base_args
            .iter()
            .map(|value| value.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\u{1f}");
        let key = stable_cache_key(&[
            renderer.program.to_string_lossy().as_ref(),
            base_args.as_str(),
            extension,
            scale_key.as_str(),
            theme_key,
            source,
        ]);

        self.cache_dir.join(format!("{key}.{extension}"))
    }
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
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join("Library/Caches/doctty");
    }

    if let Some(root) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(root).join("doctty");
    }

    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".cache/doctty");
    }

    std::env::temp_dir().join("doctty-cache")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(override_command: Option<&str>, installed: &[&str]) -> Vec<MermaidCommand> {
        MermaidCliRenderer::resolve(override_command.map(OsString::from), |name| {
            installed.contains(&name)
        })
        .commands
    }

    fn merman() -> MermaidCommand {
        MermaidCommand::new(
            "merman-cli",
            &["mmdc", "-q", "--system-clock", "--system-timezone"],
        )
    }

    #[test]
    fn tries_merman_cli_before_mermaid_cli() {
        assert_eq!(
            resolved(None, &["merman-cli", "mmdc", "npx"]),
            vec![merman(), MermaidCommand::new("mmdc", &[])]
        );
        assert_eq!(
            resolved(None, &["merman-cli", "npx"]),
            vec![
                merman(),
                MermaidCommand::new("npx", &["-y", "@mermaid-js/mermaid-cli"])
            ]
        );
        assert_eq!(resolved(None, &["merman-cli"]), vec![merman()]);
    }

    #[test]
    fn keeps_mmdc_npx_order_without_merman_cli() {
        assert_eq!(
            resolved(None, &["mmdc", "npx"]),
            vec![MermaidCommand::new("mmdc", &[])]
        );
        assert_eq!(
            resolved(None, &["npx"]),
            vec![MermaidCommand::new(
                "npx",
                &["-y", "@mermaid-js/mermaid-cli"]
            )]
        );
        assert_eq!(resolved(None, &[]), vec![MermaidCommand::new("mmdc", &[])]);
    }

    #[test]
    fn environment_override_wins_over_installed_commands() {
        assert_eq!(
            resolved(Some("/opt/custom-mmdc"), &["merman-cli", "mmdc"]),
            vec![MermaidCommand::new("/opt/custom-mmdc", &[])]
        );
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join(name);
        let written = fs::write(&path, format!("#!/bin/sh\n{body}\n"))
            .and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o755)));
        if let Err(error) = written {
            panic!("script {name} should be written: {error}");
        }
        path
    }

    #[cfg(unix)]
    fn renderer_trying(dir: &Path, scripts: Vec<PathBuf>) -> MermaidCliRenderer {
        MermaidCliRenderer {
            commands: scripts
                .into_iter()
                .map(|path| MermaidCommand::new(path, &[]))
                .collect(),
            cache_dir: dir.join("cache"),
        }
    }

    // Writes `<svg id="$ID"/>` to the path following `-o`.
    #[cfg(unix)]
    const WRITE_OUTPUT: &str = r#"while [ "$#" -gt 0 ]; do [ "$1" = "-o" ] && out="$2"; shift; done; printf '<svg id="%s"/>' "$ID" > "$out""#;

    #[cfg(unix)]
    #[test]
    fn falls_back_to_the_next_renderer_when_one_fails() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
        let failing = script(
            dir.path(),
            "merman",
            "echo 'lacks capability math' >&2; exit 1",
        );
        let working = script(dir.path(), "mmdc", &format!("ID=mmdc; {WRITE_OUTPUT}"));

        let svg = renderer_trying(dir.path(), vec![failing, working])
            .render_svg_sized("flowchart LR\n A --> B\n", Some(2.0), Theme::Light)
            .unwrap_or_else(|error| panic!("fallback should render: {error:#}"));

        assert_eq!(svg, r#"<svg id="mmdc"/>"#);
    }

    #[cfg(unix)]
    #[test]
    fn reports_every_renderer_error_when_all_fail() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
        let first = script(dir.path(), "merman", "echo 'first failure' >&2; exit 1");
        let second = script(dir.path(), "mmdc", "echo 'second failure' >&2; exit 1");

        let error = match renderer_trying(dir.path(), vec![first, second]).render_svg_sized(
            "flowchart LR\n A --> B\n",
            None,
            Theme::Light,
        ) {
            Ok(svg) => panic!("render should fail, got {svg}"),
            Err(error) => format!("{error:#}"),
        };

        assert!(error.contains("first failure"), "{error}");
        assert!(error.contains("second failure"), "{error}");
    }
}
