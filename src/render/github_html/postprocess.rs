/// Class of the element that holds an HTML block shown as its source.
pub(super) const HTML_SOURCE_CLASS: &str = "doctty-html-source";

/// Writes an HTML block that doctty shows as its source.
pub(super) fn write_html_source_block(
    output: &mut dyn std::fmt::Write,
    literal: &str,
) -> std::fmt::Result {
    write!(output, r#"<div class="{HTML_SOURCE_CLASS}">"#)?;
    write_escaped_text(output, literal.trim_end_matches(['\r', '\n']))?;
    output.write_str("</div>")
}

/// Escapes `text` so it shows as written.
pub(super) fn write_escaped_text(output: &mut dyn std::fmt::Write, text: &str) -> std::fmt::Result {
    for c in text.chars() {
        match c {
            '&' => output.write_str("&#38;")?,
            '<' => output.write_str("&#60;")?,
            '>' => output.write_str("&#62;")?,
            '"' => output.write_str("&#34;")?,
            '\0' => output.write_char('\u{fffd}')?,
            c => output.write_char(c)?,
        }
    }
    Ok(())
}
