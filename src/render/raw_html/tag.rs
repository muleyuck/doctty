//! Which raw HTML tags doctty supports, and the sanitized form the rich view
//! restores each one as.

use super::scan::attributes;
use crate::core::link::{LinkTarget, link_target};

/// Keeps the IDs of a document apart from those of the page around it.
pub(crate) const ID_PREFIX: &str = "user-content-";

/// What a supported raw HTML tag does. This is the one list of supported
/// tags: the rich view restores exactly these, and plain-text output matches
/// on the kind, so adding a tag makes both views handle it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RawHtmlTag {
    /// `<br>`.
    LineBreak,
    /// Start or end of a block element, such as `<div>` or `</p>`.
    Block,
    /// `<hr>`.
    Rule,
    /// `<a>`, with or without `href`.
    LinkStart,
    /// `</a>`.
    LinkEnd,
    /// `<img>`.
    Image,
    /// `<sub>`, `<sup>`, `<span>`, `<picture>` and `<source>`, which only wrap
    /// text or images.
    Inline,
    /// Start (`open`) or end of a tag that styles its text, such as `<b>`.
    Style { style: TextStyle, open: bool },
}

/// The text style of a tag such as `<b>` or `<kbd>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextStyle {
    Bold,
    Italic,
    Code,
}

/// Supported only without attributes, as READMEs write them.
const STYLE_TAGS: &[(&str, TextStyle)] = &[
    ("b", TextStyle::Bold),
    ("strong", TextStyle::Bold),
    ("em", TextStyle::Italic),
    ("i", TextStyle::Italic),
    ("code", TextStyle::Code),
    ("kbd", TextStyle::Code),
];

const BLOCK_TAGS: &[&str] = &[
    "div", "p", "h1", "h2", "h3", "h4", "h5", "h6", "details", "summary",
];

/// The kind of the raw tag `tag` (such as `<br>`) when the rich view renders
/// it, or `None` when both views show it as text.
pub(crate) fn classify_raw_html_tag(tag: &str) -> Option<RawHtmlTag> {
    restore_raw_html_tag(tag).map(|(kind, _)| kind)
}

/// The kind of the raw tag `tag` and the sanitized markup the rich view
/// writes for it, or `None` when both views show it as text.
pub(crate) fn restore_raw_html_tag(tag: &str) -> Option<(RawHtmlTag, String)> {
    // HTML trims only ASCII whitespace; NBSP belongs to an unquoted value.
    let tag = tag.strip_prefix('<')?.strip_suffix('>')?.trim_ascii();

    let simple = match tag {
        "/span" => Some((RawHtmlTag::Inline, "</span>")),
        "sub" => Some((RawHtmlTag::Inline, "<sub>")),
        "/sub" => Some((RawHtmlTag::Inline, "</sub>")),
        "sup" => Some((RawHtmlTag::Inline, "<sup>")),
        "/sup" => Some((RawHtmlTag::Inline, "</sup>")),
        "/picture" => Some((RawHtmlTag::Inline, "</picture>")),
        "/a" => Some((RawHtmlTag::LinkEnd, "</a>")),
        _ => [
            ("br", RawHtmlTag::LineBreak, "<br/>"),
            ("hr", RawHtmlTag::Rule, "<hr/>"),
            ("span", RawHtmlTag::Inline, "<span>"),
        ]
        .into_iter()
        .find(|(name, ..)| strip_tag_name(tag, name).is_some())
        .map(|(_, kind, html)| (kind, html)),
    };
    if let Some((kind, html)) = simple {
        return Some((kind, html.to_string()));
    }
    if let Some(restored) = restore_style_tag(tag) {
        return Some(restored);
    }

    let restored = [
        (
            RawHtmlTag::Block,
            restore_block_tag as fn(&str) -> Option<String>,
        ),
        (RawHtmlTag::Block, restore_block_tag_close),
        (RawHtmlTag::LinkStart, restore_anchor),
        (RawHtmlTag::Inline, restore_picture_tag),
        (RawHtmlTag::Inline, restore_source_tag),
        (RawHtmlTag::Image, restore_img),
    ];
    restored
        .into_iter()
        .find_map(|(kind, restore)| restore(tag).map(|html| (kind, html)))
}

fn restore_style_tag(tag: &str) -> Option<(RawHtmlTag, String)> {
    let (slash, name) = match tag.strip_prefix('/') {
        Some(name) => ("/", name),
        None => ("", tag),
    };
    let &(name, style) = STYLE_TAGS.iter().find(|(known, _)| *known == name)?;
    let open = slash.is_empty();
    Some((
        RawHtmlTag::Style { style, open },
        format!("<{slash}{name}>"),
    ))
}

fn restore_block_tag(tag: &str) -> Option<String> {
    let (name, attrs) = split_tag_name(tag)?;
    if !BLOCK_TAGS.contains(&name) {
        return None;
    }

    if attrs.is_empty() {
        return Some(format!("<{name}>"));
    }

    let attrs = parse_attributes(attrs);
    let mut output = format!("<{name}{}", id_attribute(&attrs));

    if let Some(value) = find_attribute(&attrs, "align") {
        if !matches!(value, "left" | "center" | "right") {
            return None;
        }
        output.push_str(&format!(r#" align="{value}""#));
    }

    if name == "details" && find_attribute(&attrs, "open").is_some() {
        output.push_str(" open");
    }

    output.push('>');
    Some(output)
}

fn restore_block_tag_close(tag: &str) -> Option<String> {
    let name = tag.strip_prefix('/')?;
    BLOCK_TAGS.contains(&name).then(|| format!("</{name}>"))
}

/// An `<a>` without `href`, such as `<a name="x">`, marks a place to link to
/// and shows only its text.
fn restore_anchor(tag: &str) -> Option<String> {
    let attrs = parse_attributes(strip_tag_name(tag, "a")?);
    let id = id_attribute(&attrs);
    match find_attribute(&attrs, "href") {
        None => Some(format!("<a{id}>")),
        Some(href) => is_safe_href(href).then(|| format!(r#"<a{id} href="{href}">"#)),
    }
}

fn restore_picture_tag(tag: &str) -> Option<String> {
    let (name, attrs) = split_tag_name(tag)?;
    if name != "picture" {
        return None;
    }
    if !attrs.is_empty() {
        return None;
    }
    Some("<picture>".to_string())
}

fn restore_source_tag(tag: &str) -> Option<String> {
    let attrs = parse_attributes(strip_tag_name(tag, "source")?);

    let mut result = String::from("<source");
    for (name, value) in &attrs {
        match name.as_str() {
            "media" | "type" | "sizes" => result.push_str(&format!(r#" {name}="{value}""#)),
            "srcset" => {
                if !is_safe_srcset(value) {
                    return None;
                }
                result.push_str(&format!(r#" {name}="{value}""#));
            }
            _ => {}
        }
    }
    result.push_str(" />");
    Some(result)
}

fn restore_img(tag: &str) -> Option<String> {
    let attrs = parse_attributes(strip_tag_name(tag, "img")?);
    let src = find_attribute(&attrs, "src")?;
    if !is_safe_src(src) {
        return None;
    }

    let mut result = format!(r#"<img src="{src}""#);
    for (name, value) in &attrs {
        match name.as_str() {
            "src" => {}
            "alt" | "width" | "height" => {
                result.push_str(&format!(r#" {name}="{value}""#));
            }
            _ => {}
        }
    }
    result.push_str(" />");

    Some(result)
}

/// The rest of `tag` after its name, when the name is exactly `name`, so
/// that `<img-foo>` or `<abbr>` is not read as `<img>` or `<a>`.
fn strip_tag_name<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    tag.strip_prefix(name).filter(|rest| {
        rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '/')
    })
}

fn split_tag_name(tag: &str) -> Option<(&str, &str)> {
    let trimmed = tag.trim_ascii();
    if trimmed.is_empty() {
        return None;
    }

    match trimmed.split_once(|c: char| c.is_ascii_whitespace()) {
        Some((name, attrs)) => Some((name, attrs.trim_ascii())),
        None => Some((trimmed, "")),
    }
}

/// The attributes in `input`, which follows a tag name. Names are
/// lower-cased, and values can be written between double quotes.
fn parse_attributes(input: &str) -> Vec<(String, String)> {
    attributes(input)
        .map(|(name, value)| {
            let value = value
                .replace('"', "&quot;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            (name.to_ascii_lowercase(), value)
        })
        .collect()
}

/// The value of attribute `name`; browsers use the first one of a name too.
fn find_attribute<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(attr_name, _)| attr_name == name)
        .map(|(_, value)| value.as_str())
}

/// Whether `href` is relative or has a harmless scheme. Browsers decode
/// character references first, so `javascript&#58;` is a scheme too.
fn is_safe_href(href: &str) -> bool {
    let href = htmlize::unescape_attribute(href);
    !matches!(link_target(&href), LinkTarget::Blocked(_))
}

/// The `id` attribute for a tag that a `#fragment` can lead to. The prefix is
/// the one github.com adds; headings get it too.
fn id_attribute(attrs: &[(String, String)]) -> String {
    find_attribute(attrs, "id")
        .or_else(|| find_attribute(attrs, "name"))
        .map_or_else(String::new, |id| format!(r#" id="{ID_PREFIX}{id}""#))
}

fn is_safe_src(src: &str) -> bool {
    if is_safe_href(src) {
        return true;
    }
    let lower = src.trim_start().to_ascii_lowercase();
    // Allow bare relative paths (e.g. "docs/screenshot.jpg", "image.png")
    // but reject anything that looks like a protocol other than http(s)
    !src.contains("://") && !lower.starts_with("javascript:") && !lower.starts_with("data:")
}

fn is_safe_srcset(srcset: &str) -> bool {
    for candidate in srcset.split(',') {
        let reference = candidate.split_whitespace().next().unwrap_or("");
        if reference.is_empty() || !is_safe_src(reference) {
            return false;
        }
    }

    true
}
