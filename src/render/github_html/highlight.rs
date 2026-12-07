use std::{borrow::Cow, collections::HashMap, fmt, str::FromStr, sync::OnceLock};

use comrak::{adapters::SyntaxHighlighterAdapter, html};
use syntect::{
    highlighting::{Color, Highlighter, ScopeSelectors, StyleModifier, Theme, ThemeItem},
    parsing::{BasicScopeStackOp, ParseState, Scope, ScopeStack, SyntaxSet},
    util::LinesWithEndings,
};

// github.com colors code with `pl-*` classes picked from TextMate scopes. The
// table is the one starry-night (wooorm/starry-night, lib/theme.js) uses to
// reproduce github.com; the vendored GitHub CSS colors these classes for both
// themes. Entries for grammars syntect does not ship are kept, so the table can
// be compared with its source line by line.
const SCOPE_CLASSES: &[(&str, &str)] = &[
    ("brackethighlighter.angle", "pl-ba"),
    ("brackethighlighter.curly", "pl-ba"),
    ("brackethighlighter.quote", "pl-ba"),
    ("brackethighlighter.round", "pl-ba"),
    ("brackethighlighter.square", "pl-ba"),
    ("brackethighlighter.tag", "pl-ba"),
    ("brackethighlighter.unmatched", "pl-bu"),
    ("carriage-return", "pl-c2"),
    ("comment", "pl-c"),
    ("constant", "pl-c1"),
    ("constant.character.escape", "pl-cce"),
    ("constant.other.reference.link", "pl-corl"),
    ("entity", "pl-e"),
    ("entity.name", "pl-en"),
    ("entity.name.constant", "pl-c1"),
    ("entity.name.tag", "pl-ent"),
    ("invalid.broken", "pl-bu"),
    ("invalid.deprecated", "pl-bu"),
    ("invalid.illegal", "pl-ii"),
    ("invalid.unimplemented", "pl-bu"),
    ("keyword", "pl-k"),
    ("keyword.operator.symbol", "pl-kos"),
    ("keyword.other.mark", "pl-kos"),
    ("markup.bold", "pl-mb"),
    ("markup.changed", "pl-mc"),
    ("markup.deleted", "pl-md"),
    ("markup.heading", "pl-mh"),
    ("markup.ignored", "pl-mi2"),
    ("markup.inserted", "pl-mi1"),
    ("markup.italic", "pl-mi"),
    ("markup.list", "pl-ml"),
    ("markup.quote", "pl-ent"),
    ("markup.raw", "pl-c1"),
    ("markup.untracked", "pl-mi2"),
    ("message.error", "pl-bu"),
    ("meta.diff.header", "pl-c1"),
    ("meta.diff.header.from-file", "pl-md"),
    ("meta.diff.header.to-file", "pl-mi1"),
    ("meta.diff.range", "pl-mdr"),
    ("meta.module-reference", "pl-c1"),
    ("meta.output", "pl-c1"),
    ("meta.property-name", "pl-c1"),
    ("meta.separator", "pl-ms"),
    ("punctuation.definition.changed", "pl-mc"),
    ("punctuation.definition.comment", "pl-c"),
    ("punctuation.definition.deleted", "pl-md"),
    ("punctuation.definition.inserted", "pl-mi1"),
    ("punctuation.definition.string", "pl-pds"),
    ("punctuation.section.embedded", "pl-pse"),
    ("source.coffee.embedded.source", "pl-s1"),
    ("source.groovy.embedded.source", "pl-s1"),
    ("source.jq.embedded.source", "pl-s1"),
    ("source.js.embedded.source", "pl-s1"),
    ("source.livescript.embedded.source", "pl-s1"),
    ("support.mnemonic.operand.source", "pl-s1"),
    ("source.nu.embedded.source", "pl-s1"),
    ("source.prisma.embedded.source", "pl-s1"),
    ("source.scala.embedded.source", "pl-s1"),
    ("stylus.embedded.source", "pl-s1"),
    ("source.regexp", "pl-pds"),
    ("source.ruby.embedded", "pl-sre"),
    ("storage", "pl-k"),
    ("storage.type", "pl-k"),
    ("storage.modifier.import", "pl-smi"),
    ("storage.modifier.package", "pl-smi"),
    ("storage.type.java", "pl-smi"),
    ("string", "pl-s"),
    ("string.comment", "pl-c"),
    ("string.other.link", "pl-corl"),
    ("string.regexp", "pl-sr"),
    ("string.regexp.arbitrary-repitition", "pl-sra"),
    ("string.regexp.character-class", "pl-pds"),
    ("string.unquoted.import.ada", "pl-kos"),
    ("sublimelinter.gutter-mark", "pl-sg"),
    ("sublimelinter.mark.error", "pl-bu"),
    ("sublimelinter.mark.warning", "pl-smw"),
    ("support", "pl-c1"),
    ("support.constant", "pl-c1"),
    ("support.variable", "pl-c1"),
    ("variable", "pl-v"),
    ("variable.language", "pl-c1"),
    ("variable.other", "pl-smi"),
    ("variable.other.constant", "pl-c1"),
    ("variable.parameter.function", "pl-smi"),
];

/// Highlights code fences with github.com's `pl-*` classes instead of inline
/// colors, so light and dark pages share one highlighter.
pub(super) struct GithubHighlighter {
    syntax_set: SyntaxSet,
    theme: Theme,
}

pub(super) fn github_highlighter() -> &'static GithubHighlighter {
    static HIGHLIGHTER: OnceLock<GithubHighlighter> = OnceLock::new();
    HIGHLIGHTER.get_or_init(|| GithubHighlighter {
        syntax_set: SyntaxSet::load_defaults_newlines(),
        theme: class_theme(),
    })
}

// syntect resolves the matching rule for a scope stack the way TextMate themes
// do. Each rule's foreground carries its row in `SCOPE_CLASSES`, so that
// resolution picks the class.
fn class_theme() -> Theme {
    Theme {
        scopes: SCOPE_CLASSES
            .iter()
            .enumerate()
            .filter_map(|(row, (selector, _))| {
                Some(ThemeItem {
                    scope: ScopeSelectors::from_str(selector).ok()?,
                    style: StyleModifier {
                        foreground: Some(row_color(row)),
                        ..StyleModifier::default()
                    },
                })
            })
            .collect(),
        ..Theme::default()
    }
}

fn row_color(row: usize) -> Color {
    let [high, low] = u16::try_from(row + 1).unwrap_or(0).to_be_bytes();
    Color {
        r: high,
        g: low,
        b: 0,
        a: 255,
    }
}

fn class_of(color: Color) -> Option<&'static str> {
    let row = usize::from(u16::from_be_bytes([color.r, color.g])).checked_sub(1)?;
    SCOPE_CLASSES.get(row).map(|(_, class)| *class)
}

impl GithubHighlighter {
    // Spans nest like the scopes they come from, as on github.com: a scope
    // opens a span only where it changes the class, so an escape inside a
    // string keeps the string's color unless its own class sets one.
    fn write_classes(&self, output: &mut dyn fmt::Write, lang: &str, code: &str) -> Option<()> {
        let syntax = self
            .syntax_set
            .find_syntax_by_token(lang)
            .or_else(|| self.syntax_set.find_syntax_by_first_line(code))
            .unwrap_or_else(|| self.syntax_set.find_syntax_plain_text());
        let highlighter = Highlighter::new(&self.theme);
        let class_for = |scopes: &[Scope]| {
            highlighter
                .style_mod_for_stack(scopes)
                .foreground
                .and_then(class_of)
        };
        let mut state = ParseState::new(syntax);
        let mut stack = ScopeStack::new();
        let mut opened = Vec::new();
        let mut html = String::with_capacity(code.len() * 2);
        for line in LinesWithEndings::from(code) {
            let mut written = 0;
            for (at, op) in state.parse_line(line, &self.syntax_set).ok()? {
                html::escape(&mut html, line.get(written..at)?).ok()?;
                written = at;
                stack
                    .apply_with_hook(&op, |op, scopes| match op {
                        BasicScopeStackOp::Push(_) => {
                            let class = class_for(scopes).filter(|class| {
                                scopes
                                    .split_last()
                                    .is_none_or(|(_, parent)| class_for(parent) != Some(class))
                            });
                            if let Some(class) = class {
                                html.push_str(r#"<span class=""#);
                                html.push_str(class);
                                html.push_str(r#"">"#);
                            }
                            opened.push(class.is_some());
                        }
                        BasicScopeStackOp::Pop => {
                            if opened.pop() == Some(true) {
                                html.push_str("</span>");
                            }
                        }
                    })
                    .ok()?;
            }
            html::escape(&mut html, line.get(written..)?).ok()?;
        }
        html.extend(opened.iter().filter(|open| **open).map(|_| "</span>"));
        output.write_str(&html).ok()
    }
}

impl SyntaxHighlighterAdapter for GithubHighlighter {
    fn write_highlighted(
        &self,
        output: &mut dyn fmt::Write,
        lang: Option<&str>,
        code: &str,
    ) -> fmt::Result {
        // Same info-string handling as comrak's syntect adapter.
        let lang = match lang {
            Some(lang) if !lang.is_empty() => lang.split_once(',').map_or(lang, |(lang, _)| lang),
            _ => "Plain Text",
        };
        if self.write_classes(output, lang, code).is_some() {
            return Ok(());
        }
        html::escape(output, code)
    }

    fn write_pre_tag(
        &self,
        output: &mut dyn fmt::Write,
        attributes: HashMap<&'static str, Cow<'_, str>>,
    ) -> fmt::Result {
        html::write_opening_tag(output, "pre", attributes)
    }

    fn write_code_tag(
        &self,
        output: &mut dyn fmt::Write,
        attributes: HashMap<&'static str, Cow<'_, str>>,
    ) -> fmt::Result {
        html::write_opening_tag(output, "code", attributes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn highlight(lang: &str, code: &str) -> String {
        let mut html = String::new();
        github_highlighter()
            .write_highlighted(&mut html, Some(lang), code)
            .unwrap_or_else(|error| panic!("highlighting failed: {error}"));
        html
    }

    #[test]
    fn every_scope_selector_parses() {
        assert_eq!(class_theme().scopes.len(), SCOPE_CLASSES.len());
    }

    // Guards the class names against typos. github.com's CSS has no rule for
    // `pl-kos`, so those tokens keep the text color there too.
    #[test]
    fn every_class_is_styled_by_both_vendored_stylesheets() {
        for css in [
            include_str!("../assets/github-markdown-light.css"),
            include_str!("../assets/github-markdown-dark.css"),
        ] {
            for (_, class) in SCOPE_CLASSES.iter().filter(|(_, class)| *class != "pl-kos") {
                let selector = format!(".{class}");
                let styled = css.match_indices(&selector).any(|(at, _)| {
                    !css[at + selector.len()..]
                        .starts_with(|next: char| next.is_ascii_alphanumeric() || next == '-')
                });
                assert!(styled, "{class} has no rule");
            }
        }
    }

    #[test]
    fn rust_tokens_get_github_classes() {
        let html = highlight("rust", "fn main() {\n    println!(\"Hello\");\n}\n");
        assert!(html.contains(r#"<span class="pl-k">fn</span>"#), "{html}");
        assert!(
            html.contains(r#"<span class="pl-en">main</span>"#),
            "{html}"
        );
        assert!(html.contains(r#"<span class="pl-s">"#), "{html}");
        assert!(!html.contains("style="), "{html}");
    }

    // The vendored CSS colors `pl-cce` only inside `pl-sr`, so an escape in a
    // plain string must sit inside the string's span to keep its color.
    #[test]
    fn spans_nest_like_their_scopes() {
        let html = highlight("python", "print(\"a\\nb\")\n");
        assert!(
            html.contains(
                r#"<span class="pl-s">a<span class="pl-cce">\n</span>b<span class="pl-pds">"#
            ),
            "{html}"
        );
    }

    #[test]
    fn code_is_escaped_with_and_without_a_known_language() {
        for lang in ["html", "no-such-language"] {
            let html = highlight(lang, "<script>&</script>\n");
            assert!(!html.contains("<script>"), "{lang}: {html}");
            assert!(html.contains("&lt;"), "{lang}: {html}");
            assert!(html.contains("&amp;"), "{lang}: {html}");
        }
    }
}
