//! Finding where a raw HTML tag ends.

/// The first `len` bytes cannot start a tag anywhere, so callers keep them as
/// text without scanning them again.
pub(super) struct NotATag {
    pub(super) len: usize,
}

/// Byte offsets of the last `"` and `'` in the input. A quote opened there
/// has nothing to close it, so it is read as an ordinary character; this
/// keeps one unbalanced quote from swallowing the rest of the block.
#[derive(Clone, Copy)]
pub(super) struct QuoteEnds {
    double: Option<usize>,
    single: Option<usize>,
}

impl QuoteEnds {
    pub(super) fn of(html: &str) -> Self {
        Self {
            double: html.rfind('"'),
            single: html.rfind('\''),
        }
    }

    pub(super) fn skip(self, bytes: usize) -> Self {
        Self {
            double: self.double.and_then(|at| at.checked_sub(bytes)),
            single: self.single.and_then(|at| at.checked_sub(bytes)),
        }
    }

    fn can_close(self, quote: char, at: usize) -> bool {
        let last = if quote == '"' {
            self.double
        } else {
            self.single
        };
        last.is_some_and(|last| at < last)
    }
}

/// Byte length of the hidden markup at the start of `html`, read as browsers
/// do. In a comment, `<!-->` and `<!--->` close at once, and `-->` or `--!>`
/// closes it. Other markup that starts with `<!` or `<?`, such as
/// `<!DOCTYPE html>`, ends at the first `>`. Markup left open runs to the
/// end, which hides the rest of the block as github.com does.
pub(super) fn hidden_markup_len(html: &str) -> Option<usize> {
    let Some(body) = html.strip_prefix("<!--") else {
        return (html.starts_with("<!") || html.starts_with("<?"))
            .then(|| html.find('>').map_or(html.len(), |end| end + 1));
    };
    let len = if body.starts_with('>') {
        1
    } else if body.starts_with("->") {
        2
    } else {
        comment_end(body)
    };
    Some(4 + len)
}

/// Byte length of `body` up to and including the `-->` or `--!>` that
/// closes the comment, or all of it when nothing does.
fn comment_end(body: &str) -> usize {
    let mut from = 0;
    while let Some(index) = body[from..].find("--") {
        let at = from + index;
        let after = &body[at + 2..];
        if after.starts_with('>') {
            return at + 3;
        }
        if after.starts_with("!>") {
            return at + 4;
        }
        from = at + 1;
    }
    body.len()
}

/// Byte length of the tag at the start of `html`. Comments and
/// declarations are not tags.
///
/// Unlike a browser, an unquoted `<` ends the attempt, and callers skip the
/// whole failed span: rescanning it from each stray `<` made stripping
/// quadratic.
pub(super) fn html_tag_len(html: &str, quote_ends: QuoteEnds) -> Result<usize, NotATag> {
    let rest = html.strip_prefix('<').ok_or(NotATag { len: 1 })?;
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(NotATag { len: 1 });
    }
    let name_len = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(rest.len());

    let attrs_start = html.len() - rest.len() + name_len;
    let mut quote = None;
    let mut after_equals = false;
    for (offset, c) in html[attrs_start..].char_indices() {
        let at = attrs_start + offset;
        if let Some(open) = quote {
            if c == open {
                quote = None;
            }
            continue;
        }
        match c {
            '>' => return Ok(at + 1),
            '<' => return Err(NotATag { len: at }),
            '"' | '\'' if after_equals && quote_ends.can_close(c, at) => quote = Some(c),
            _ => {}
        }
        if !c.is_ascii_whitespace() {
            after_equals = c == '=';
        }
    }
    Err(NotATag { len: html.len() })
}

/// The attributes in the part of a start tag after its name, as browsers read
/// them: values are double-quoted, single-quoted or unquoted, and an
/// attribute without a value gets an empty one. As in `html_tag_len`, a quote
/// that nothing closes is an ordinary character.
pub(super) fn attributes(mut rest: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() || rest.starts_with('>') {
            return None;
        }
        let name_len = rest
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '>' | '/'))
            .unwrap_or(rest.len())
            .max(1);
        let name = &rest[..name_len];
        rest = rest[name_len..].trim_ascii_start();
        let Some(after_equals) = rest.strip_prefix('=') else {
            return Some((name, ""));
        };
        rest = after_equals.trim_ascii_start();
        let quoted = ['"', '\'']
            .into_iter()
            .find_map(|quote| rest.strip_prefix(quote)?.split_once(quote));
        let value;
        (value, rest) = quoted.unwrap_or_else(|| {
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '>')
                .unwrap_or(rest.len());
            rest.split_at(end)
        });
        Some((name, value))
    })
}
