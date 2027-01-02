use std::fmt;

use comrak::html::escape;

use crate::render::raw_html::{Piece, Tag, pieces};

/// Writes the raw HTML of one `HtmlBlock` or `HtmlInline` node.
pub(super) fn write_raw_html(output: &mut dyn fmt::Write, literal: &str) -> fmt::Result {
    for piece in pieces(literal) {
        match piece {
            Piece::Text(text) => escape(output, &htmlize::unescape(text))?,
            Piece::Tag(tag) => write_tag(output, &tag)?,
        }
    }
    Ok(())
}

fn write_tag(output: &mut dyn fmt::Write, tag: &Tag) -> fmt::Result {
    write!(output, "<{}{}", if tag.open { "" } else { "/" }, tag.name)?;
    for (name, value) in &tag.attributes {
        write!(output, " {name}=\"")?;
        escape(output, value)?;
        output.write_str("\"")?;
    }
    output.write_str(">")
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
    fn tags_become_markup_or_are_ignored_or_stay_text() {
        assert_eq!(
            raw_html(
                r#"<p align="center"><sub>x</sub> <font>m</font> <b onclick="y">b</b> <style></p>"#
            ),
            r#"<p align="center"><sub>x</sub> m <b>b</b> &lt;style&gt;</p>"#
        );
    }

    #[test]
    fn character_references_are_decoded_and_the_text_is_escaped() {
        assert_eq!(
            raw_html("<p>a&nbsp;b &#60; &#xA0; AT&T &; &#x; &#12a;</p>"),
            "<p>a\u{a0}b &lt; \u{a0} AT&amp;T &amp;; &amp;#x; \u{c}a;</p>"
        );
    }

    #[test]
    fn a_tag_without_an_end_stays_text() {
        assert_eq!(raw_html("<b>x <i"), "<b>x &lt;i");
        assert_eq!(raw_html("a <b <i>"), "a &lt;b <i>");
        assert_eq!(raw_html("a <b &amp; <i>"), "a &lt;b &amp; <i>");
    }
}
