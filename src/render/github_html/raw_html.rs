use std::fmt;

use comrak::html::escape;

use crate::render::raw_html::{html_comment_len, restore_raw_html_tag};

/// Writes the raw HTML of one `HtmlBlock` or `HtmlInline` node: tags doctty
/// supports become sanitized markup, comments are hidden, and everything
/// else shows as text.
pub(super) fn write_raw_html(output: &mut dyn fmt::Write, literal: &str) -> fmt::Result {
    let mut rest = literal;
    while let Some(start) = rest.find('<') {
        write_text(output, &rest[..start])?;
        rest = &rest[start..];
        if let Some(len) = html_comment_len(rest) {
            rest = &rest[len..];
            continue;
        }
        // A tag runs from its `<` to the first `>`, as the plain-text view reads it.
        let end = rest.find('>');
        if let Some(end) = end
            && let Some((_, html)) = restore_raw_html_tag(&rest[..=end])
        {
            output.write_str(&html)?;
            rest = &rest[end + 1..];
            continue;
        }
        // Text such as `a < 2 <!-- note -->` is not a tag: show it up to the
        // comment, which the next round hides.
        let span = end.map_or(rest.len(), |end| end + 1);
        let shown = rest[1..span].find("<!--").map_or(span, |at| at + 1);
        escape(output, &rest[..shown])?;
        rest = &rest[shown..];
    }
    write_text(output, rest)
}

/// Escapes text between tags, keeping character references such as `&nbsp;`
/// for the browser to decode.
fn write_text(output: &mut dyn fmt::Write, text: &str) -> fmt::Result {
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        escape(output, &rest[..at])?;
        let reference_len = character_reference_len(&rest[at + 1..]).map_or(0, |len| len + 1);
        if reference_len == 0 {
            output.write_str("&amp;")?;
            rest = &rest[at + 1..];
        } else {
            output.write_str(&rest[at..at + reference_len])?;
            rest = &rest[at + reference_len..];
        }
    }
    escape(output, rest)
}

/// Length of the reference after a `&`, such as `nbsp;`, `#160;` or `#xA0;`.
fn character_reference_len(text: &str) -> Option<usize> {
    let (prefix_len, is_digit): (usize, fn(char) -> bool) =
        if text.starts_with("#x") || text.starts_with("#X") {
            (2, |c| c.is_ascii_hexdigit())
        } else if text.starts_with('#') {
            (1, |c| c.is_ascii_digit())
        } else {
            (0, |c| c.is_ascii_alphanumeric())
        };
    let body = &text[prefix_len..];
    let end = body.find(|c| !is_digit(c))?;
    (end > 0 && body[end..].starts_with(';')).then_some(prefix_len + end + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_html(literal: &str) -> String {
        let mut html = String::new();
        write_raw_html(&mut html, literal)
            .unwrap_or_else(|error| panic!("writing failed: {error}"));
        html
    }

    #[test]
    fn ampersands_without_a_reference_are_scanned_once() {
        // Searching the rest of the block for each `;` took 8 s here.
        let text = "&x".repeat(400_000);
        let started = std::time::Instant::now();
        let html = raw_html(&text);
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        assert_eq!(html, "&amp;x".repeat(400_000));
    }

    #[test]
    fn supported_tags_become_markup_and_others_stay_text() {
        assert_eq!(
            raw_html(r#"<p align="center"><sub>x</sub> <mark>m</mark> <b onclick="y">b</b></p>"#),
            r#"<p align="center"><sub>x</sub> &lt;mark&gt;m&lt;/mark&gt; &lt;b onclick=&quot;y&quot;&gt;b</b></p>"#
        );
    }

    #[test]
    fn character_references_stay_and_bare_ampersands_are_escaped() {
        assert_eq!(
            raw_html("<p>a&nbsp;b &#60; &#xA0; AT&T &; &#x; &#12a;</p>"),
            "<p>a&nbsp;b &#60; &#xA0; AT&amp;T &amp;; &amp;#x; &amp;#12a;</p>"
        );
    }

    #[test]
    fn a_tag_without_an_end_stays_text() {
        assert_eq!(raw_html("<b>x <i"), "<b>x &lt;i");
        assert_eq!(raw_html("a <b <i>"), "a &lt;b &lt;i&gt;");
    }
}
