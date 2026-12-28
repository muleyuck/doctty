use std::{
    io::{self, IsTerminal, Read, Write},
    path::Path,
};

use anyhow::{Result, bail};
use tracing::info_span;

mod renderer_companion;

use crate::{
    cli::DocttyArgs,
    core::config::AppConfig,
    io::fs::FileSystemDocumentSource,
    render::{markdown::parse_document, source_file::is_markdown_file, text::render_plain_text},
    support::tracing::init_tracing,
};

pub fn run(args: DocttyArgs) -> Result<()> {
    init_tracing();

    let _startup_span = info_span!("app.run").entered();
    let config = AppConfig::try_from(args)?;
    if config.path == Path::new("-") {
        return run_from_stdin(config);
    }

    let source = FileSystemDocumentSource::new(config.path.clone());
    let content = {
        let _span = info_span!("startup.read_source").entered();
        source.read_to_string()?
    };

    if io::stdout().is_terminal() && io::stdin().is_terminal() {
        if !crate::io::kitty_graphics::probe_kitty_graphics_support()? {
            bail!(
                "interactive mode requires a terminal with Kitty graphics support, \
                 such as Ghostty or Kitty"
            );
        }
        return renderer_companion::run(
            &config.path,
            config.theme,
            config.watch,
            config.mermaid_mode,
        );
    }

    // The rich view opens the resolved path, so a symlink's target decides there.
    let resolved = config.path.canonicalize();
    if !is_markdown_file(resolved.as_deref().unwrap_or(&config.path)) {
        let mut stdout = io::stdout().lock();
        stdout.write_all(content.as_bytes())?;
        stdout.flush()?;
        return Ok(());
    }

    let document = {
        let _span = info_span!("startup.parse_document").entered();
        parse_document(config.path.clone(), &content)?
    };
    let rendered = {
        let _span = info_span!("startup.render_plain_text").entered();
        render_plain_text(&document, config.theme, config.mermaid_mode)
    };
    let mut stdout = io::stdout().lock();
    stdout.write_all(rendered.as_bytes())?;
    stdout.flush()?;
    Ok(())
}

fn run_from_stdin(config: AppConfig) -> Result<()> {
    if io::stdin().is_terminal() {
        bail!("'-' requires piped stdin");
    }

    let mut content = String::new();
    {
        let _span = info_span!("startup.read_stdin").entered();
        io::stdin().read_to_string(&mut content)?;
    }

    let document = {
        let _span = info_span!("startup.parse_document").entered();
        let virtual_path = std::env::current_dir()?.join("stdin.md");
        parse_document(virtual_path, &content)?
    };

    let rendered = {
        let _span = info_span!("startup.render_plain_text").entered();
        render_plain_text(&document, config.theme, config.mermaid_mode)
    };
    let mut stdout = io::stdout().lock();
    stdout.write_all(rendered.as_bytes())?;
    stdout.flush()?;
    Ok(())
}
