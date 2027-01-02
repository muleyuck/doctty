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
