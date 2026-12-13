use std::fmt;

use comrak::html;

use super::highlight::github_highlighter;

/// Writes a code block in the markup github.com wraps around one.
pub(super) fn write_code_block(
    output: &mut dyn fmt::Write,
    info: &str,
    literal: &str,
) -> fmt::Result {
    let lang = Some(info_lang(info)).filter(|lang| !lang.is_empty());
    let class_lang = lang.map(|lang| {
        lang.chars()
            .filter(|char| char.is_ascii_alphanumeric() || matches!(char, '-' | '_'))
            .collect::<String>()
    });

    output.write_str(r#"<div class="highlight"#)?;
    if let Some(class_lang) = &class_lang {
        write!(output, " highlight-source-{class_lang}")?;
    }
    output.write_str(r#" notranslate position-relative overflow-auto" dir="auto"><pre"#)?;
    if let Some(lang) = lang {
        output.write_str(r#" lang=""#)?;
        html::escape(output, lang)?;
        output.write_str(r#"""#)?;
    }
    match &class_lang {
        Some(class_lang) => write!(
            output,
            r#"><code class="language-{class_lang} notranslate" data-lang="{class_lang}">"#
        )?,
        None => output.write_str(r#"><code class="notranslate">"#)?,
    }
    github_highlighter().write_highlighted(output, lang, literal)?;
    output.write_str("</code></pre></div>")
}

/// The language of a code block: its info string up to the first space, cut
/// where comrak cuts it, so U+00A0 and other non-ASCII spaces stay in it.
pub(super) fn info_lang(info: &str) -> &str {
    info.split([' ', '\t', '\n', '\r'])
        .next()
        .unwrap_or_default()
}
