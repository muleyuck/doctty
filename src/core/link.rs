//! What a link in a document leads to.

/// Where a link leads, which decides what following it may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkTarget<'a> {
    /// `http`, `https` or `mailto`: safe to hand to the system's opener.
    Web(&'a str),
    /// The part after `#` of a link inside the document.
    Fragment(&'a str),
    /// A path. The system's opener would run some files, such as `.command`
    /// scripts and applications, so a path must never reach it.
    File(&'a str),
    /// Any other scheme, such as `javascript:` or `file:`.
    Blocked(&'a str),
}

#[must_use]
pub fn link_target(href: &str) -> LinkTarget<'_> {
    let href = href.trim_ascii();
    if let Some(fragment) = href.strip_prefix('#') {
        return LinkTarget::Fragment(fragment);
    }
    let before_path = href.split(['/', '?', '#']).next().unwrap_or_default();
    match before_path.split_once(':') {
        None => LinkTarget::File(href),
        Some((scheme, _))
            if ["https", "http", "mailto"]
                .iter()
                .any(|web| web.eq_ignore_ascii_case(scheme)) =>
        {
            LinkTarget::Web(href)
        }
        Some(_) => LinkTarget::Blocked(href),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_links_are_safe_to_open() {
        for web in [
            "https://a.example/x:y",
            "HTTP://a.example",
            "mailto:a@b.example",
        ] {
            assert_eq!(link_target(web), LinkTarget::Web(web));
        }
        for file in [
            "docs/a.md",
            "./run.command",
            "/Applications/A.app",
            "a#b:c",
            "-a",
            "",
        ] {
            assert_eq!(link_target(file), LinkTarget::File(file));
        }
        for blocked in [
            "javascript:alert(1)",
            "java\nscript:x",
            "file:///a.command",
            "x-app://y",
        ] {
            assert_eq!(link_target(blocked), LinkTarget::Blocked(blocked));
        }
        assert_eq!(link_target(" #a:b "), LinkTarget::Fragment("a:b"));
        assert_eq!(link_target("#"), LinkTarget::Fragment(""));
    }
}
