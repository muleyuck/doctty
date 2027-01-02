//! Raw HTML split into the text and the tags to show.

use super::{
    scan::{NotATag, QuoteEnds, hidden_markup_len, html_tag_len},
    tag::{Tag, TagAction, read_tag},
};

/// A part of raw HTML that is shown.
#[derive(Debug)]
pub(crate) enum Piece<'a> {
    /// Source text whose character references are still to be decoded. Each
    /// piece decodes on its own, so a reference split by a tag, such as
    /// `&am<b>p;`, is not joined.
    Text(&'a str),
    Tag(Tag),
}

/// The pieces of `html` in order, without its hidden markup and the tags that
/// are ignored. Every output reads raw HTML through this, so that they agree
/// on what a tag is and what it keeps.
pub(crate) fn pieces(html: &str) -> Pieces<'_> {
    Pieces {
        rest: html,
        quote_ends: QuoteEnds::of(html),
        next_tag: None,
    }
}

pub(crate) struct Pieces<'a> {
    rest: &'a str,
    /// Relative to `rest`.
    quote_ends: QuoteEnds,
    /// The tag right after the text returned last.
    next_tag: Option<Tag>,
}

impl<'a> Iterator for Pieces<'a> {
    type Item = Piece<'a>;

    fn next(&mut self) -> Option<Piece<'a>> {
        loop {
            if let Some(tag) = self.next_tag.take() {
                return Some(Piece::Tag(tag));
            }
            if self.rest.is_empty() {
                return None;
            }
            let text = self.take_text();
            if !text.is_empty() {
                return Some(Piece::Text(text));
            }
        }
    }
}

impl<'a> Pieces<'a> {
    /// Takes the text up to the next markup, and that markup with it.
    fn take_text(&mut self) -> &'a str {
        let html = self.rest;
        let mut from = 0;
        while let Some(index) = html[from..].find('<') {
            let at = from + index;
            let markup = &html[at..];
            let len = if let Some(len) = hidden_markup_len(markup) {
                len
            } else {
                let len = match html_tag_len(markup, self.quote_ends.skip(at)) {
                    Ok(len) => len,
                    Err(NotATag { len }) => {
                        from = at + len;
                        continue;
                    }
                };
                match read_tag(&markup[..len]) {
                    TagAction::Render(tag) => self.next_tag = Some(tag),
                    TagAction::Ignore => {}
                    TagAction::ShowAsText => {
                        from = at + len;
                        continue;
                    }
                }
                len
            };
            self.rest = &markup[len..];
            self.quote_ends = self.quote_ends.skip(at + len);
            return &html[..at];
        }
        self.rest = "";
        html
    }
}
