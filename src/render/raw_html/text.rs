//! Plain-text output of raw HTML: the tags inside a paragraph, and whole
//! HTML blocks.

use super::{
    pieces::{Piece, pieces},
    tag::{Tag, TagKind, TextStyle},
};
use crate::core::document::{BlockKind, InlineSegment, InlineStyle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BreakKind {
    /// `<br>`, which always starts a new line.
    LineBreak,
    /// A block tag, which starts a new line only when the text is not
    /// already at the start of one, so nesting adds no blank lines.
    Block,
}

/// How many of each style tag are open. A closing tag without an opening
/// one is ignored, as browsers do.
#[derive(Clone, Copy, Debug, Default)]
struct OpenStyles {
    bold: usize,
    italic: usize,
    code: usize,
}

impl OpenStyles {
    fn apply(&mut self, style: TextStyle, open: bool) {
        let depth = match style {
            TextStyle::Bold => &mut self.bold,
            TextStyle::Italic => &mut self.italic,
            TextStyle::Code => &mut self.code,
        };
        *depth = if open {
            *depth + 1
        } else {
            depth.saturating_sub(1)
        };
    }

    fn on(self, base: InlineStyle) -> InlineStyle {
        InlineStyle {
            bold: base.bold || self.bold > 0,
            italic: base.italic || self.italic > 0,
            code: base.code || self.code > 0,
        }
    }
}

/// Where a tag's plain text goes: the segments of a paragraph, or those of
/// a whole HTML block. `apply_tag` writes each tag's effect once for both.
trait PlainTextOut {
    fn push_str(&mut self, text: &str);
    fn push_space(&mut self);
    fn trim_end_spaces(&mut self);
    fn at_line_start(&self) -> bool;
    fn push_newline(&mut self, kind: BreakKind);
    fn href(&mut self) -> &mut Option<String>;
    fn open_styles(&mut self) -> &mut OpenStyles;
    fn image(&mut self, _tag: &Tag) {}
    fn preformatted(&mut self, _open: bool) {}
    /// Written like a Markdown list item.
    fn start_item(&mut self) {
        self.push_str("- ");
    }
    fn end_item(&mut self) {}
    /// Written like a Markdown thematic break.
    fn push_rule(&mut self) {
        self.push_str("---");
    }
}

fn apply_tag(out: &mut impl PlainTextOut, tag: &Tag) {
    match tag.kind {
        TagKind::LineBreak => line_break(out, BreakKind::LineBreak),
        TagKind::Block => line_break(out, BreakKind::Block),
        TagKind::List => {
            line_break(out, BreakKind::Block);
            if !tag.open {
                out.end_item();
            }
        }
        TagKind::ListItem => {
            line_break(out, BreakKind::Block);
            if tag.open {
                out.start_item();
            } else {
                out.end_item();
            }
        }
        TagKind::Preformatted => {
            line_break(out, BreakKind::Block);
            out.preformatted(tag.open);
        }
        TagKind::Rule if tag.open => {
            line_break(out, BreakKind::Block);
            out.push_rule();
            line_break(out, BreakKind::Block);
        }
        TagKind::Image if tag.open => {
            out.image(tag);
            out.push_str(tag.attribute("alt").unwrap_or_default());
        }
        TagKind::Link if tag.open => {
            *out.href() = tag
                .attribute("href")
                .filter(|href| !href.is_empty())
                .map(str::to_string);
        }
        TagKind::Link => {
            if let Some(href) = out.href().take() {
                out.push_space();
                out.push_str(&format!("<{href}>"));
            }
        }
        TagKind::Style(style) => out.open_styles().apply(style, tag.open),
        // Browsers ignore `</hr>` and `</img>`.
        TagKind::Rule | TagKind::Image | TagKind::Inline => {}
    }
}

fn line_break(out: &mut impl PlainTextOut, kind: BreakKind) {
    out.trim_end_spaces();
    if kind == BreakKind::LineBreak || !out.at_line_start() {
        out.push_newline(kind);
    }
}

#[derive(Default)]
pub(crate) struct InlineHtmlState {
    /// Index in the parts of the newline added by the last `<br>` or block
    /// tag.
    last_break: Option<(usize, BreakKind)>,
    href: Option<String>,
    styles: OpenStyles,
}

impl InlineHtmlState {
    /// `style` with the styles of the HTML tags open at this point, such as
    /// `<b>`. Markdown nesting and HTML tags can overlap, as in
    /// `<b>a *b</b> c*`, so each text node applies this itself.
    pub(crate) fn style(&self, style: InlineStyle) -> InlineStyle {
        self.styles.on(style)
    }

    /// Whether the last non-empty part is the newline from `<br>` or a block
    /// tag. A later tag can trim a part to empty, so empty parts are skipped.
    pub(crate) fn follows_line_break(&self, parts: &[InlineSegment]) -> bool {
        self.break_before(parts).is_some()
    }

    /// Whether the last non-empty part is a block tag's newline, which a
    /// Markdown line break does not stack with.
    pub(crate) fn follows_block_break(&self, parts: &[InlineSegment]) -> bool {
        self.break_before(parts) == Some(BreakKind::Block)
    }

    fn break_before(&self, parts: &[InlineSegment]) -> Option<BreakKind> {
        let last = parts.iter().rposition(|part| !part.text.is_empty())?;
        self.last_break
            .filter(|&(index, _)| index == last)
            .map(|(_, kind)| kind)
    }
}

struct InlineOut<'a> {
    parts: &'a mut Vec<InlineSegment>,
    state: &'a mut InlineHtmlState,
    style: InlineStyle,
}

impl PlainTextOut for InlineOut<'_> {
    fn push_str(&mut self, text: &str) {
        if !text.is_empty() {
            self.parts.push(InlineSegment {
                text: text.to_string(),
                style: self.state.style(self.style),
            });
        }
    }

    fn push_space(&mut self) {
        self.push_str(" ");
    }

    fn trim_end_spaces(&mut self) {
        if let Some(last) = self.parts.last_mut()
            && !last.style.code
        {
            last.text.truncate(last.text.trim_end_matches(' ').len());
        }
    }

    fn at_line_start(&self) -> bool {
        self.parts
            .iter()
            .rev()
            .find(|part| !part.text.is_empty())
            .is_none_or(|part| part.text.ends_with('\n'))
    }

    fn push_newline(&mut self, kind: BreakKind) {
        self.state.last_break = Some((self.parts.len(), kind));
        self.push_str("\n");
    }

    fn href(&mut self) -> &mut Option<String> {
        &mut self.state.href
    }

    fn open_styles(&mut self) -> &mut OpenStyles {
        &mut self.state.styles
    }
}

/// Comrak emits each inline tag as its own node, and the text between tags
/// arrives as ordinary text nodes. Text inside a node is what follows the
/// first `>` of markup such as `<?a > b?>`.
pub(crate) fn collect_inline_html(
    literal: &str,
    style: InlineStyle,
    parts: &mut Vec<InlineSegment>,
    state: &mut InlineHtmlState,
) {
    let mut out = InlineOut {
        parts,
        state,
        style,
    };
    for piece in pieces(literal) {
        match piece {
            Piece::Text(text) => out.push_str(&htmlize::unescape(text)),
            Piece::Tag(tag) => apply_tag(&mut out, &tag),
        }
    }
}

pub(crate) struct HtmlBlockText {
    pub(crate) segments: Vec<InlineSegment>,
    /// The block's only content, when that is one `<img>` with a `src`.
    pub(crate) lone_image: Option<BlockKind>,
}

#[derive(Default)]
struct BlockOut {
    /// Never holds an empty segment, so the last one ends the text.
    segments: Vec<InlineSegment>,
    images: Vec<Option<BlockKind>>,
    /// Whether the block has a rule, or text of its own outside its tags.
    has_text: bool,
    href: Option<String>,
    styles: OpenStyles,
    /// How many `<pre>` are open.
    preformatted: usize,
    /// A `<li>` whose text has not started. Its bullet waits for the text, so
    /// that `<li><p>` does not leave the bullet on a line of its own.
    pending_bullet: bool,
}

impl BlockOut {
    fn last_char(&self) -> Option<char> {
        self.segments
            .last()
            .and_then(|last| last.text.chars().last())
    }

    /// Adds source text as browsers lay it out: outside `<pre>`, white space
    /// collapses into one space. HTML collapses only ASCII whitespace; NBSP
    /// and U+3000 are content. So is a decoded reference such as `&#32;`, and
    /// no reference contains white space, so each word decodes on its own.
    fn push_source_text(&mut self, mut text: &str) {
        while let Some(index) = text.find(|c: char| c.is_ascii_whitespace()) {
            self.push_word(&text[..index]);
            let (space, rest) = text[index..].split_at(1);
            match space {
                _ if self.preformatted == 0 => self.push_space(),
                "\r" if rest.starts_with('\n') => {}
                "\r" => self.push_str("\n"),
                space => self.push_str(space),
            }
            text = rest;
        }
        self.push_word(text);
    }

    fn push_word(&mut self, word: &str) {
        if !word.is_empty() {
            self.push_str(&htmlize::unescape(word));
            self.has_text = true;
        }
    }

    fn finish(mut self) -> HtmlBlockText {
        let lone_image = match self.images.as_mut_slice() {
            [image @ Some(_)] if !self.has_text => image.take(),
            _ => None,
        };
        let mut segments = self.segments;
        // Draining once keeps this linear when many segments are blank.
        let blank = segments
            .iter()
            .take_while(|segment| segment.text.trim_start_matches('\n').is_empty())
            .count();
        segments.drain(..blank);
        if let Some(first) = segments.first_mut() {
            first.text = first.text.trim_start_matches('\n').to_string();
        }
        while let Some(last) = segments.last_mut() {
            last.text
                .truncate(last.text.trim_end_matches([' ', '\n']).len());
            if !last.text.is_empty() {
                break;
            }
            segments.pop();
        }
        HtmlBlockText {
            segments,
            lone_image,
        }
    }
}

impl PlainTextOut for BlockOut {
    fn push_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if text != "\n" && std::mem::take(&mut self.pending_bullet) {
            self.push_str("- ");
        }
        let style = self.styles.on(InlineStyle::default());
        match self.segments.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ => self.segments.push(InlineSegment {
                text: text.to_string(),
                style,
            }),
        }
    }

    fn push_space(&mut self) {
        if self.last_char().is_some_and(|c| c != ' ' && c != '\n') {
            self.push_str(" ");
        }
    }

    fn trim_end_spaces(&mut self) {
        while let Some(last) = self.segments.last_mut() {
            last.text.truncate(last.text.trim_end_matches(' ').len());
            if !last.text.is_empty() {
                break;
            }
            self.segments.pop();
        }
    }

    fn at_line_start(&self) -> bool {
        self.last_char().is_none_or(|c| c == '\n')
    }

    fn push_newline(&mut self, _kind: BreakKind) {
        self.push_str("\n");
    }

    fn href(&mut self) -> &mut Option<String> {
        &mut self.href
    }

    fn open_styles(&mut self) -> &mut OpenStyles {
        &mut self.styles
    }

    fn push_rule(&mut self) {
        self.push_str("---");
        self.has_text = true;
    }

    fn image(&mut self, tag: &Tag) {
        let attribute = |name| tag.attribute(name).map(str::to_string);
        self.images
            .push(attribute("src").map(|src| BlockKind::Image {
                src,
                alt: attribute("alt").unwrap_or_default(),
                title: attribute("title"),
            }));
    }

    fn preformatted(&mut self, open: bool) {
        self.preformatted = if open {
            self.preformatted + 1
        } else {
            self.preformatted.saturating_sub(1)
        };
    }

    fn start_item(&mut self) {
        self.pending_bullet = true;
    }

    fn end_item(&mut self) {
        self.pending_bullet = false;
    }
}

/// Plain-text rendering of an HTML block.
pub(crate) fn html_to_text(html: &str) -> HtmlBlockText {
    let mut out = BlockOut::default();
    let mut starts_pre = false;
    for piece in pieces(html) {
        match piece {
            Piece::Text(mut text) => {
                if starts_pre {
                    // Browsers drop a line break right after `<pre>`.
                    text = text.strip_prefix('\r').unwrap_or(text);
                    text = text.strip_prefix('\n').unwrap_or(text);
                }
                out.push_source_text(text);
                starts_pre = false;
            }
            Piece::Tag(tag) => {
                apply_tag(&mut out, &tag);
                starts_pre = tag.open && tag.kind == TagKind::Preformatted;
            }
        }
    }
    out.finish()
}
