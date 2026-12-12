use std::{borrow::Cow, collections::HashMap, fmt, str::FromStr, sync::OnceLock};

use comrak::{adapters::SyntaxHighlighterAdapter, html};
use syntect::{
    highlighting::{Color, Highlighter, ScopeSelectors, StyleModifier, Theme, ThemeItem},
    parsing::{BasicScopeStackOp, ParseState, Scope, ScopeStack, SyntaxSet},
    util::LinesWithEndings,
};

// github.com colors code with `pl-*` classes picked from TextMate scopes.
// starry-night (wooorm/starry-night) reproduces github.com with this table;
// its file is vendored unchanged, like the GitHub stylesheet that colors the
// classes, so updating it means replacing the file.
const STARRY_NIGHT_THEME: &str = include_str!("../assets/starry-night-theme.js");

fn scope_classes() -> &'static [(&'static str, &'static str)] {
    static TABLE: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    TABLE.get_or_init(|| parse_scope_classes(STARRY_NIGHT_THEME).unwrap_or_default())
}

// Reads the `scopeToClassGithub` object literal, in file order. Any line that
// is not an entry, a comment or blank fails the whole table, so a format
// change upstream shows up in tests instead of silently dropping scopes.
fn parse_scope_classes(source: &str) -> Option<Vec<(&str, &str)>> {
    let (_, body) = source.split_once("const scopeToClassGithub = {\n")?;
    let (body, _) = body.split_once("\n}\n")?;
    body.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .map(|line| {
            let (scope, class) = line.strip_suffix(',').unwrap_or(line).split_once(": ")?;
            let scope = scope
                .strip_prefix('\'')
                .and_then(|scope| scope.strip_suffix('\''))
                .unwrap_or(scope);
            let class = class.strip_prefix('\'')?.strip_suffix('\'')?;
            (is_name(scope) && is_name(class)).then_some((scope, class))
        })
        .collect()
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || matches!(char, '.' | '-' | '+' | '_'))
}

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
// do. Each rule's foreground carries its row in `scope_classes()`, so that
// resolution picks the class.
fn class_theme() -> Theme {
    Theme {
        scopes: scope_classes()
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
    scope_classes().get(row).map(|(_, class)| *class)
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

    // Fails when an update of the vendored file changes its format.
    #[test]
    fn vendored_starry_night_table_parses() {
        let table = parse_scope_classes(STARRY_NIGHT_THEME)
            .unwrap_or_else(|| panic!("starry-night-theme.js no longer parses"));
        assert!(table.contains(&("keyword", "pl-k")), "{table:?}");
        assert!(table.contains(&("string", "pl-s")), "{table:?}");
        assert!(
            table.contains(&("constant.character.escape", "pl-cce")),
            "{table:?}"
        );
    }

    #[test]
    fn unsupported_entry_formats_fail_the_table() {
        for entry in [
            r#"  "keyword": 'pl-k',"#,
            r#"  keyword: "pl-k","#,
            "  [key]: 'pl-k',",
            "  ...base,",
        ] {
            let source = format!("const scopeToClassGithub = {{\n{entry}\n}}\n");
            assert_eq!(parse_scope_classes(&source), None, "{entry}");
        }
    }

    #[test]
    fn every_scope_selector_parses() {
        assert!(!scope_classes().is_empty());
        assert_eq!(class_theme().scopes.len(), scope_classes().len());
    }

    // Guards the class names against typos. github.com's CSS has no rule for
    // `pl-kos`, so those tokens keep the text color there too.
    #[test]
    fn every_class_is_styled_by_both_vendored_stylesheets() {
        for css in [
            include_str!("../assets/github-markdown-light.css"),
            include_str!("../assets/github-markdown-dark.css"),
        ] {
            for (_, class) in scope_classes()
                .iter()
                .filter(|(_, class)| *class != "pl-kos")
            {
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
