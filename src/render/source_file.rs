//! Which files are Markdown. The others are shown as written.

use std::path::Path;

const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdx"];

/// The text after the last dot of the file name. Unlike `Path::extension`,
/// it covers dotfiles: `.gitignore` is not Markdown.
pub(crate) fn extension(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    let (_, extension) = name.rsplit_once('.')?;
    (!extension.is_empty()).then(|| extension.to_owned())
}

/// Whether a file is read as Markdown. A name without an extension, such as
/// `README`, is.
#[must_use]
pub fn is_markdown_file(path: &Path) -> bool {
    extension(path).is_none_or(|extension| {
        MARKDOWN_EXTENSIONS
            .iter()
            .any(|markdown| markdown.eq_ignore_ascii_case(&extension))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_name_decides_what_is_markdown() {
        for name in [
            "a.md",
            "A.MD",
            "a.markdown",
            "a.mdx",
            "README",
            "x/README",
            "a.",
            "-",
        ] {
            assert!(is_markdown_file(Path::new(name)), "{name}");
        }
        for name in [
            "mise.toml",
            "a.md.txt",
            "main.rs",
            ".gitignore",
            "x.d/.zshrc",
        ] {
            assert!(!is_markdown_file(Path::new(name)), "{name}");
        }
        assert!(is_markdown_file(Path::new("x.d/README")));

        #[cfg(unix)]
        {
            use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
            let not_utf8 = OsStr::from_bytes(b"\xff.txt");
            assert!(!is_markdown_file(Path::new(not_utf8)));
        }
    }
}
