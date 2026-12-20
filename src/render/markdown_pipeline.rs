use comrak::{
    Options,
    nodes::{AstNode, NodeValue},
};

pub(crate) fn gfm_options() -> Options<'static> {
    let mut options = Options::default();
    options.extension.strikethrough = true;
    options.extension.table = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.footnotes = true;
    options.extension.alerts = true;
    options.extension.math_dollars = true;
    options.extension.math_code = true;
    options.extension.shortcodes = true;
    options.render.tasklist_classes = true;
    options.render.github_pre_lang = true;
    options
}

/// Puts shortcodes inside image descriptions back as written, as github.com
/// keeps `:smile:` in an `alt`. comrak builds `alt` from text nodes only, so it
/// would otherwise drop them.
pub(crate) fn keep_image_shortcodes_as_text<'a>(root: &'a AstNode<'a>) {
    for image in root
        .descendants()
        .filter(|node| matches!(node.data().value, NodeValue::Image(_)))
    {
        for node in image.descendants() {
            let mut data = node.data_mut();
            if let NodeValue::ShortCode(shortcode) = &data.value {
                data.value = NodeValue::Text(format!(":{}:", shortcode.code).into());
            }
        }
    }
}
