use std::{fmt, sync::OnceLock};

use comrak::nodes::{AstNode, NodeValue};
use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};

use super::postprocess::write_escaped_text;

/// How github.com places a formula.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MathPlacement {
    /// `$...$` and `` $`...`$ ``.
    Inline,
    /// `$$...$$` inside a sentence: display style, but kept in the line.
    InlineDisplay,
    /// `$$...$$` alone in its paragraph, and ```` ```math ```` fences.
    Block,
}

// github.com typesets math with MathJax in the browser. WebKit draws MathML
// itself, so converting TeX here keeps JavaScript and font files out of the
// page; the formula structure matches, the glyphs come from the system font.
fn converter() -> Option<&'static LatexToMathML> {
    static CONVERTER: OnceLock<Option<LatexToMathML>> = OnceLock::new();
    CONVERTER
        .get_or_init(|| {
            let config = MathCoreConfig {
                // MathJax shows unknown commands in red instead of failing.
                ignore_unknown_commands: true,
                ..MathCoreConfig::default()
            };
            LatexToMathML::new(config, Vec::new()).ok()
        })
        .as_ref()
}

/// Whether `parent` is a paragraph of nothing but `$$` math and line breaks.
/// github.com shows such math as blocks, with no `<br>` between them.
pub(super) fn holds_only_display_math<'a>(parent: &'a AstNode<'a>) -> bool {
    matches!(parent.data().value, NodeValue::Paragraph)
        && parent
            .children()
            .any(|child| matches!(&child.data().value, NodeValue::Math(math) if math.display_math))
        && parent.children().all(|child| match &child.data().value {
            NodeValue::Math(math) => math.display_math,
            NodeValue::SoftBreak | NodeValue::LineBreak => true,
            NodeValue::Text(text) => text.trim().is_empty(),
            _ => false,
        })
}

pub(super) fn placement_of<'a>(node: &'a AstNode<'a>, display_math: bool) -> MathPlacement {
    if !display_math {
        return MathPlacement::Inline;
    }
    let only_display_math = node.parent().is_some_and(holds_only_display_math);
    if only_display_math {
        MathPlacement::Block
    } else {
        MathPlacement::InlineDisplay
    }
}

pub(super) fn write_math(
    output: &mut dyn fmt::Write,
    tex: &str,
    placement: MathPlacement,
) -> fmt::Result {
    let (display, class) = match placement {
        MathPlacement::Inline => (MathDisplay::Inline, "doctty-math-inline"),
        MathPlacement::InlineDisplay => (MathDisplay::Block, "doctty-math-inline"),
        MathPlacement::Block => (MathDisplay::Block, "doctty-math-display"),
    };
    let tag = if placement == MathPlacement::Block {
        "div"
    } else {
        "span"
    };
    write!(output, r#"<{tag} class="{class}">"#)?;
    match converter()
        .and_then(|converter| converter.convert_with_local_state(tex.trim(), display).ok())
    {
        Some(result) => output.write_str(&result.mathml)?,
        // MathJax leaves TeX it cannot parse as source text.
        None => write_escaped_text(output, tex)?,
    }
    write!(output, "</{tag}>")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn math(tex: &str, placement: MathPlacement) -> String {
        let mut html = String::new();
        write_math(&mut html, tex, placement)
            .unwrap_or_else(|error| panic!("writing math failed: {error}"));
        html
    }

    #[test]
    fn placements_choose_the_container_and_display_style() {
        let inline = math("x^2", MathPlacement::Inline);
        assert!(
            inline.starts_with(r#"<span class="doctty-math-inline"><math>"#),
            "{inline}"
        );
        let inline_display = math("x^2", MathPlacement::InlineDisplay);
        assert!(
            inline_display
                .starts_with(r#"<span class="doctty-math-inline"><math display="block">"#),
            "{inline_display}"
        );
        let block = math("x^2", MathPlacement::Block);
        assert!(
            block.starts_with(r#"<div class="doctty-math-display"><math display="block">"#),
            "{block}"
        );
    }

    #[test]
    fn unparsable_tex_stays_visible_as_text() {
        let html = math(r"\frac{a}{", MathPlacement::Block);
        assert_eq!(html, r#"<div class="doctty-math-display">\frac{a}{</div>"#);
    }
}
