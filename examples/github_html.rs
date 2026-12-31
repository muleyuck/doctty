//! Prints the page doctty draws for a Markdown file: `github_html <file> <light|dark>`.
//! `scripts/compare_with_github.mjs` compares it with github.com.

use std::path::Path;

use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use doctty::{
    cli::Theme,
    core::config::MermaidMode,
    render::github_html::{MONA_SANS_URL, build_github_html, mona_sans_woff2},
};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [file, theme] = args.as_slice() else {
        bail!("usage: github_html <file> <light|dark>");
    };
    let theme = match theme.as_str() {
        "light" => Theme::Light,
        "dark" => Theme::Dark,
        other => bail!("unknown theme: {other}"),
    };
    let source = std::fs::read_to_string(file).with_context(|| format!("reading {file}"))?;
    let base_dir = Path::new(file).parent().unwrap_or(Path::new("."));
    // github.com draws a diagram in a frame, which the comparison cannot read.
    let html = build_github_html(&source, base_dir, theme, MermaidMode::Disabled)?;
    // Only doctty's own WebKit helper serves the bundled font's URL.
    let font = format!(
        "data:font/woff2;base64,{}",
        STANDARD.encode(mona_sans_woff2())
    );
    print!("{}", html.replace(MONA_SANS_URL, &font));
    Ok(())
}
