use std::path::Path;

use anyhow::{Context, Result};
use comrak::{
    Arena, create_formatter, html::format_node_default, nodes::NodeValue, parse_document,
};
use tracing::info_span;

use crate::{
    cli::Theme,
    core::config::MermaidMode,
    io::mermaid_cli::MermaidCliRenderer,
    render::{
        markdown::first_link,
        markdown_pipeline::{gfm_options, keep_image_shortcodes_as_text},
        raw_html::{ID_PREFIX, is_html_source_block},
        source_file::extension,
    },
};

mod alert;
mod code_block;
mod highlight;
mod math;
mod mermaid;
mod postprocess;
mod raw_html;
mod styles;
#[cfg(test)]
mod tests;

pub use self::styles::{MONA_SANS_URL, mona_sans_woff2};
use self::{
    alert::write_alert_start,
    code_block::{info_lang, write_code_block},
    math::{MathPlacement, holds_only_display_math, placement_of, write_math},
    mermaid::replace_mermaid_code_blocks,
    postprocess::write_html_source_block,
    raw_html::write_raw_html,
    styles::{SOURCE_FILE_CLASS, directory_url, theme_styles},
};

create_formatter!(GithubHtmlFormatter, {
    NodeValue::Math(ref math) => |context, node, entering| {
        if entering {
            write_math(context, &math.literal, placement_of(node, math.display_math))?;
        }
    },
    NodeValue::CodeBlock(ref block) => |context, entering| {
        if entering {
            context.cr()?;
            if block.fenced && info_lang(&block.info) == "math" {
                write_math(context, &block.literal, MathPlacement::Block)?;
            } else {
                write_code_block(context, &block.info, &block.literal)?;
            }
            context.cr()?;
        }
    },
    NodeValue::LineBreak => |context, node, entering| {
        if !node.parent().is_some_and(holds_only_display_math) {
            return format_node_default(context, node, entering);
        }
        if entering {
            context.cr()?;
        }
    },
    NodeValue::Alert(ref alert) => |context, node, entering| {
        if !entering {
            return format_node_default(context, node, entering);
        }
        context.cr()?;
        write_alert_start(context, alert)?;
    },
    NodeValue::HtmlBlock(ref block) => |context, entering| {
        if entering {
            context.cr()?;
            if is_html_source_block(&block.literal) {
                write_html_source_block(context, &block.literal)?;
            } else {
                write_raw_html(context, &block.literal)?;
            }
            context.cr()?;
        }
    },
    NodeValue::HtmlInline(ref literal) => |context, entering| {
        if entering {
            write_raw_html(context, literal)?;
        }
    },
});

/// A rendered GitHub-style page and the first link of its source, taken from
/// the same parse.
pub struct GithubPage {
    pub html: String,
    pub first_link: Option<String>,
}

pub fn build_github_html(
    source: &str,
    base_dir: &Path,
    theme: Theme,
    mermaid_mode: MermaidMode,
) -> Result<String> {
    Ok(build_github_page(source, base_dir, theme, mermaid_mode)?.html)
}

pub fn build_github_page(
    source: &str,
    base_dir: &Path,
    theme: Theme,
    mermaid_mode: MermaidMode,
) -> Result<GithubPage> {
    let _span = info_span!("github_html.build").entered();
    let mut options = gfm_options();
    options.render.r#unsafe = false;
    options.render.tasklist_classes = true;
    options.render.github_pre_lang = true;
    options.extension.header_id_prefix = Some(ID_PREFIX.to_string());

    let arena = Arena::new();
    let root = parse_document(&arena, source, &options);
    keep_image_shortcodes_as_text(root);
    // Before the Mermaid rewrite, so the AST is exactly what `gfm_options`
    // parses; the render-only options set above do not change parsing.
    let first_link = first_link(root);
    replace_mermaid_code_blocks(root, mermaid_mode, theme, &MermaidCliRenderer::from_env())?;

    let mut body_html = String::new();
    GithubHtmlFormatter::format_document(root, &options, &mut body_html)
        .context("formatting markdown to html failed")?;
    Ok(GithubPage {
        html: page_html(&body_html, base_dir, theme),
        first_link,
    })
}

/// A page that shows a file as written, colored by its extension.
pub fn build_source_page(
    path: &Path,
    content: &str,
    base_dir: &Path,
    theme: Theme,
) -> Result<GithubPage> {
    let mut body_html = format!(r#"<div class="{SOURCE_FILE_CLASS}">"#);
    write_code_block(
        &mut body_html,
        &extension(path).unwrap_or_default(),
        content,
    )
    .context("formatting source to html failed")?;
    body_html.push_str("</div>");
    Ok(GithubPage {
        html: page_html(&body_html, base_dir, theme),
        first_link: None,
    })
}

fn page_html(body_html: &str, base_dir: &Path, theme: Theme) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en" data-color-mode="{color_mode}" data-dark-theme="dark" data-light-theme="light">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <base href="{base_href}" />
  <style>{styles}</style>
</head>
<body>
  <div class="doctty-page">
    <article class="markdown-body entry-content container-lg">
      {body_html}
    </article>
  </div>
</body>
</html>"#,
        color_mode = theme.as_str(),
        base_href = directory_url(base_dir),
        styles = theme_styles(theme),
    )
}
