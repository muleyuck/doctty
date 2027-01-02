//! What doctty does with each raw HTML tag, and the sanitized form the rich
//! view writes for it. It follows github.com, whose Markdown API shows what
//! it keeps.

use super::scan::attributes;
use crate::core::link::{LinkTarget, link_target};

/// Keeps the IDs of a document apart from those of the page around it.
pub(crate) const ID_PREFIX: &str = "user-content-";

/// What a raw HTML tag does in plain-text output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TagKind {
    /// `<br>`; browsers read `</br>` as one too.
    LineBreak,
    /// A block element, such as `<div>`.
    Block,
    /// `<ul>` or `<ol>`.
    List,
    /// `<li>`.
    ListItem,
    /// `<pre>`, which keeps its white space.
    Preformatted,
    /// `<hr>`.
    Rule,
    /// `<table>`.
    Table,
    /// `<tr>`, or a group of rows such as `<tbody>`.
    TableRow,
    /// `<td>` or `<th>`.
    TableCell,
    /// `<a>`, with or without `href`.
    Link,
    /// `<img>`.
    Image,
    /// An element that leaves its text as it is, such as `<sub>`.
    Inline,
    /// An element that styles its text, such as `<b>`.
    Style(TextStyle),
}

/// The text style of a tag such as `<b>` or `<kbd>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextStyle {
    Bold,
    Italic,
    Code,
}

/// A raw HTML tag that is rendered. Everything in it is safe to show, so
/// neither view checks it again.
#[derive(Debug)]
pub(crate) struct Tag {
    pub(crate) kind: TagKind,
    /// The lower-case name.
    pub(crate) name: String,
    /// Whether this is a start tag.
    pub(crate) open: bool,
    /// The attributes that are kept, with decoded values. A name occurs once.
    pub(crate) attributes: Vec<(String, String)>,
}

impl Tag {
    pub(crate) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(attr, _)| attr == name)
            .map(|(_, value)| value.as_str())
    }
}

/// What to do with a raw HTML tag.
#[derive(Debug)]
pub(super) enum TagAction {
    Render(Tag),
    /// Leave out the tag and show its content.
    Ignore,
    ShowAsText,
}

/// Tags that show as text, because browsers would read what follows them as
/// something other than HTML. This is the "tagfilter" list of GFM.
const TAGS_SHOWN_AS_TEXT: &[&str] = &[
    "title",
    "textarea",
    "style",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "script",
    "plaintext",
];

/// Attributes that are kept on any tag, in addition to those that
/// `attribute_check` names.
const KEPT_ATTRIBUTES: &[&str] = &[
    "align", "alt", "clear", "colspan", "dir", "frame", "height", "hspace", "lang", "media",
    "noshade", "nowrap", "open", "rowspan", "rules", "size", "sizes", "start", "title", "type",
    "valign", "value", "width",
];

/// The one list of tags that are rendered. `None` means that the tag is
/// ignored.
fn tag_kind(name: &str) -> Option<TagKind> {
    Some(match name {
        "br" => TagKind::LineBreak,
        "hr" => TagKind::Rule,
        "img" => TagKind::Image,
        "a" => TagKind::Link,
        "ul" | "ol" => TagKind::List,
        "li" => TagKind::ListItem,
        "pre" => TagKind::Preformatted,
        "table" => TagKind::Table,
        "thead" | "tbody" | "tfoot" | "tr" => TagKind::TableRow,
        "td" | "th" => TagKind::TableCell,
        "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "details" | "summary" | "dl"
        | "dt" | "dd" | "blockquote" | "section" => TagKind::Block,
        "b" | "strong" => TagKind::Style(TextStyle::Bold),
        "em" | "i" => TagKind::Style(TextStyle::Italic),
        "code" | "kbd" | "samp" | "tt" => TagKind::Style(TextStyle::Code),
        "del" | "ins" | "mark" | "picture" | "q" | "rp" | "rt" | "ruby" | "s" | "source"
        | "span" | "strike" | "sub" | "sup" | "var" => TagKind::Inline,
        _ => return None,
    })
}

/// Reads the source of one tag, such as `<br>`.
pub(super) fn read_tag(source: &str) -> TagAction {
    let tag = source.trim_start_matches('<').trim_end_matches('>');
    let (tag, open) = match tag.strip_prefix('/') {
        Some(tag) => (tag, false),
        None => (tag, true),
    };
    // HTML trims only ASCII whitespace; NBSP belongs to an unquoted value.
    let name_len = tag
        .find(|c: char| c.is_ascii_whitespace() || c == '/')
        .unwrap_or(tag.len());
    let name = tag[..name_len].to_ascii_lowercase();
    if TAGS_SHOWN_AS_TEXT.contains(&name.as_str()) {
        return TagAction::ShowAsText;
    }
    let Some(kind) = tag_kind(&name) else {
        return TagAction::Ignore;
    };
    let attributes = if open {
        safe_attributes(&name, &tag[name_len..])
    } else {
        Vec::new()
    };
    TagAction::Render(Tag {
        kind,
        name,
        open,
        attributes,
    })
}

/// The attributes to keep of those in `input`, which follows the tag name.
fn safe_attributes(tag: &str, input: &str) -> Vec<(String, String)> {
    // Browsers use the first attribute of a name, so a later one must not
    // replace one that is left out as unsafe.
    let mut seen = Vec::new();
    let mut kept = Vec::new();
    for (name, value) in attributes(input) {
        let name = name.to_ascii_lowercase();
        let Some(is_safe) = attribute_check(tag, &name) else {
            continue;
        };
        if seen.contains(&name) {
            continue;
        }
        seen.push(name.clone());
        let value = htmlize::unescape_attribute(value).into_owned();
        if is_safe(&value) {
            kept.push((name, value));
        }
    }
    // A `#fragment` can lead to either. The prefix is the one github.com
    // adds; headings get it too.
    if let Some(index) = ["id", "name"]
        .iter()
        .find_map(|target| kept.iter().position(|(name, _)| name == target))
    {
        let id = format!("{ID_PREFIX}{}", kept[index].1);
        kept[index] = ("id".to_string(), id);
    }
    kept.retain(|(name, _)| name != "name");
    kept
}

/// The check that the decoded value of attribute `name` has to pass, or
/// `None` when the attribute is left out of `tag` whatever its value.
fn attribute_check(tag: &str, name: &str) -> Option<fn(&str) -> bool> {
    match (tag, name) {
        ("a", "href") | ("img", "src") => Some(is_safe_url),
        ("source", "srcset") => Some(is_safe_srcset),
        (_, "id" | "name") => Some(|_| true),
        _ => KEPT_ATTRIBUTES
            .contains(&name)
            .then_some((|_| true) as fn(&str) -> bool),
    }
}

/// Whether `url` is relative or has a harmless scheme.
fn is_safe_url(url: &str) -> bool {
    !matches!(link_target(url), LinkTarget::Blocked(_))
}

fn is_safe_srcset(srcset: &str) -> bool {
    srcset
        .split(',')
        .filter_map(|candidate| candidate.split_ascii_whitespace().next())
        .all(is_safe_url)
}
