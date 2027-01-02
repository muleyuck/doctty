//! Raw HTML written in Markdown: which tags doctty renders, and how each
//! view shows them. The plain-text normalizer and the rich view both depend
//! on this module and not on each other, so rendering a new tag changes
//! only this module.

mod pieces;
mod scan;
mod tag;
mod text;

pub(crate) use self::{
    pieces::{Piece, pieces},
    tag::{ID_PREFIX, Tag},
    text::{InlineHtmlState, collect_inline_html, html_to_text},
};
