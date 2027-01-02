use doctty::{
    cli::Theme,
    core::config::MermaidMode,
    render::{
        github_html::{build_github_html, build_github_page},
        markdown::parse_document,
        text::render_plain_text,
    },
};

#[test]
fn github_html_wraps_markdown_in_dark_github_shell() {
    let source = "# Title\n\nParagraph with *italic* and **bold**.\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("markdown-body"));
    assert!(html.contains("data-color-mode=\"dark\""));
    assert!(html.contains(r#"<h1 id="user-content-title">Title<a"#));
    assert!(html.contains("<em>italic</em>"));
    assert!(html.contains("<strong>bold</strong>"));
}

#[test]
fn github_html_replaces_mermaid_blocks_with_fallback_when_disabled() {
    let source = "```mermaid\ngraph TD\n    A --> B\n```\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("doctty-mermaid"));
    assert!(html.contains("Mermaid disabled"));
    assert!(!html.contains("<code class=\"language-mermaid\">"));
}

#[test]
fn github_html_injects_github_alert_icon_markup() {
    let source = "> [!NOTE]\n> Callout body.\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("markdown-alert markdown-alert-note"));
    assert!(html.contains("octicon octicon-info mr-2"));
    assert!(html.contains("Callout body."));
}

#[test]
fn github_html_uses_the_alert_icons_github_serves() {
    for (kind, path) in [
        ("TIP", "M8 1.5c-2.363 0-4 1.69-4 3.75"),
        ("IMPORTANT", "M0 1.75C0 .784.784 0 1.75 0h12.5"),
        ("WARNING", "M6.457 1.047c.659-1.234"),
    ] {
        let html = build_github_html(
            &format!("> [!{kind}]\n> Body.\n"),
            std::path::Path::new("."),
            Theme::Dark,
            MermaidMode::Disabled,
        )
        .unwrap_or_else(|error| panic!("html should render: {error}"));
        assert!(html.contains(&format!("d=\"{path}")), "{kind}");
    }
}

#[test]
fn github_html_underlines_links_and_draws_thin_rules() {
    for theme in [Theme::Light, Theme::Dark] {
        let html = build_github_html(
            "[link](https://example.com)\n\n---\n",
            std::path::Path::new("."),
            theme,
            MermaidMode::Disabled,
        )
        .unwrap_or_else(|error| panic!("html should render: {error}"));
        // The vendored stylesheet has rules for the same selectors; the last one wins.
        for (selector, declaration) in
            [("a", "text-decoration: underline;"), ("hr", "height: 1px;")]
        {
            let last_rule = html
                .rsplit_once(&format!("\n.markdown-body {selector} {{"))
                .and_then(|(_, rest)| rest.split_once('}'))
                .map(|(rule, _)| rule.trim());
            assert_eq!(last_rule, Some(declaration), "{selector}");
        }
    }
}

#[test]
fn github_html_uses_github_caution_icon_markup() {
    let source = "> [!CAUTION]\n> Callout body.\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("markdown-alert markdown-alert-caution"));
    assert!(html.contains("octicon octicon-stop mr-2"));
    assert!(html.contains(r#"d="M4.47.22A.749.749 0 0 1 5 0h6"#));
}

#[test]
fn github_html_keeps_relative_image_reference_for_base_url_resolution() {
    let source = "![Fixture image](pixel.png \"PNG sample image\")\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("src=\"pixel.png\""));
    assert!(html.contains("title=\"PNG sample image\""));
}

#[test]
fn github_html_uses_github_task_list_classes() {
    let source = "- [x] done\n- [ ] todo\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("class=\"contains-task-list\""));
    assert!(html.contains("class=\"task-list-item\""));
    assert!(html.contains("class=\"task-list-item-checkbox\""));
}

#[test]
fn github_html_applies_syntax_highlighting_to_code_fences() {
    let source = "```rust\nfn main() {}\n```\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains(
        "class=\"highlight highlight-source-rust notranslate position-relative overflow-auto\""
    ));
    assert!(html.contains("<pre"));
    assert!(html.contains(r#"<span class="pl-k">"#));
}

#[test]
fn github_html_uses_dedicated_light_styles_without_theme_media_switching() {
    let source = "# Title\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Light,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("background: #ffffff;"));
    assert!(!html.contains("prefers-color-scheme"));
}

#[test]
fn github_html_colors_code_fences_with_github_classes_in_both_themes() {
    let source = "```rust\nfn main() {\n    println!(\"Hello\");\n}\n```\n";

    for theme in [Theme::Light, Theme::Dark] {
        let html = build_github_html(
            source,
            std::path::Path::new("."),
            theme,
            MermaidMode::Disabled,
        )
        .unwrap_or_else(|error| panic!("html should render: {error}"));

        assert!(
            html.contains(r#"<span class="pl-k">fn</span>"#),
            "{theme:?}"
        );
        assert!(
            html.contains(r#"<span class="pl-en">main</span>"#),
            "{theme:?}"
        );
        assert!(!html.contains("style=\"color:"), "{theme:?}");
    }
}

#[test]
fn github_html_uses_embedded_github_font_stacks() {
    let html = build_github_html(
        "# Title\n\nParagraph with `code`.\n",
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(
        html.contains(r#"font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Noto Sans""#)
    );
    assert!(html.contains(
        r#"font-family: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono","#
    ));
    // github.com names Mona Sans but does not serve it, so its text uses the system font.
    assert!(!html.contains("Mona Sans"));
}

#[test]
fn github_html_restores_supported_raw_html_but_keeps_scripts_escaped() {
    let html = build_github_html(
        "<div align=\"center\">hi<br/><sub>fine</sub><a href=\"https://example.com\">link</a></div>\n\n<script>window.evil = true</script>\n",
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains(
        r#"<div align="center">hi<br><sub>fine</sub><a href="https://example.com">link</a></div>"#
    ));
    assert!(!html.contains("<script>window.evil = true</script>"));
    assert!(html.contains("&lt;script&gt;window.evil = true&lt;/script&gt;"));
}

#[test]
fn github_html_preserves_mermaid_inside_list_structure() {
    let source = "- before\n  ```mermaid\n  graph TD\n      A --> B\n  ```\n- after\n";

    let html = build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("<li>"));
    assert!(html.contains("doctty-mermaid"));
    assert!(html.contains("before"));
    assert!(html.contains("after"));
}

#[test]
fn github_html_does_not_lock_prose_weight_to_400() {
    let html = build_github_html(
        "# Title\n\nParagraph with **bold**.\n",
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(!html.contains(r#"font-variation-settings: "wght" 400"#));
}

#[test]
fn github_html_does_not_force_antialiased_text_smoothing() {
    let html = build_github_html(
        "# Title\n\nParagraph.\n",
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(!html.contains("-webkit-font-smoothing: antialiased;"));
    assert!(!html.contains("text-rendering: optimizeLegibility;"));
}

#[test]
fn github_html_uses_viewport_relative_article_width() {
    let html = build_github_html(
        "# Title\n",
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("width: calc(100vw - 16px);"));
    assert!(html.contains("max-width: none;"));
}

#[test]
fn github_html_has_no_wrapper_that_raw_html_can_close() {
    let html = render("x\n");
    let wrappers: Vec<_> = html
        .split_once("<body>")
        .and_then(|(_, body)| body.split_once("<p>x</p>"))
        .map_or_else(|| panic!("no paragraph in {html}"), |(before, _)| before)
        .split('<')
        .skip(1)
        .filter_map(|tag| tag.split([' ', '>']).next())
        .collect();

    assert!(wrappers.contains(&"article"), "{wrappers:?}");
    for name in wrappers {
        let end_tag = format!("</{name}>");
        let html = render(&format!("{end_tag}\n\nx {end_tag}\n"));
        assert_eq!(html.matches(&end_tag).count(), 1, "{end_tag}");
    }
}

#[test]
fn github_html_leaves_the_align_attribute_to_the_browser() {
    // `text-align: center` would center the text of a table's cells and not
    // the table, unlike what browsers do for `<div align="center">`.
    let html = render("<div align=\"center\"><table><tr><td>a</td></tr></table></div>\n");

    assert!(html.contains("<div align=\"center\"><table>"), "{html}");
    assert!(!html.contains(".markdown-body [align"));
}

#[test]
fn github_html_does_not_force_auto_height_on_images_with_explicit_height() {
    let html = build_github_html(
        r#"<p align="center"><img src="badge.svg" alt="badge" height="28" /></p>"#,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains(".markdown-body img {\n  max-width: 100%;\n}"));
    assert!(html.contains(".markdown-body img:not([height]) {\n  height: auto;\n}"));
    assert!(!html.contains(".markdown-body img {\n  max-width: 100%;\n  height: auto;\n}"));
}

#[test]
fn github_html_decodes_double_escaped_entities_inside_restored_raw_html() {
    let html = build_github_html(
        r#"<p align="center"><a href="https://example.com/one">one</a>&nbsp;<a href="https://example.com/two">two</a></p>"#,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains("<a href=\"https://example.com/one\">one</a>\u{a0}<a href=\"https://example.com/two\">two</a>"));
    assert!(!html.contains("&amp;nbsp;"));
}

#[test]
fn github_html_places_math_where_github_does() {
    let html = build_github_html(
        "Inline $e^{i\\pi}$ and $`x^2`$.\n\nDisplay $$a^2$$ mid-sentence.\n\n$$\nb^2\n$$\n\n```math\nc^2\n```\n",
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(html.contains(r#"<span class="doctty-math-inline"><math><msup><mi>e</mi>"#));
    assert!(html.contains(r#"<span class="doctty-math-inline"><math><msup><mi>x</mi>"#));
    assert!(
        html.contains(r#"<span class="doctty-math-inline"><math display="block"><msup><mi>a</mi>"#)
    );
    assert!(
        html.contains(r#"<div class="doctty-math-display"><math display="block"><msup><mi>b</mi>"#)
    );
    assert!(
        html.contains(r#"<div class="doctty-math-display"><math display="block"><msup><mi>c</mi>"#)
    );
    assert!(!html.contains("data-math-style"));

    let html = render("$$d^2$$\n$$e^2$$\n\n$$f^2$$\n$g$\n");

    assert!(
        html.contains(r#"<div class="doctty-math-display"><math display="block"><msup><mi>d</mi>"#)
    );
    assert!(
        html.contains(r#"<div class="doctty-math-display"><math display="block"><msup><mi>e</mi>"#)
    );
    assert!(
        html.contains(r#"<span class="doctty-math-inline"><math display="block"><msup><mi>f</mi>"#)
    );

    let html = render("$$d^2$$\\\n$$e^2$$\n\n**T**\\\n$$f^2$$\n");

    assert!(
        html.contains("</div>\n<div class=\"doctty-math-display\">"),
        "{html}"
    );
    assert!(html.contains("<strong>T</strong><br />"), "{html}");

    let html = render("&nbsp;\\\n&nbsp;\n");

    assert!(html.contains("<br />"), "{html}");
}

#[test]
fn github_html_restores_only_tags_written_as_raw_html() {
    let html = render(
        "x < `<b>in code</b>` > y\n\n&lt;i&gt;escaped&lt;/i&gt; and &amp;copy; stay text.\n",
    );

    assert!(
        html.contains("<code>&lt;b&gt;in code&lt;/b&gt;</code>"),
        "{html}"
    );
    assert!(html.contains("&lt;i&gt;escaped&lt;/i&gt;"), "{html}");
    assert!(html.contains("&amp;copy;"), "{html}");
}

#[test]
fn github_html_keeps_text_in_formulas_as_text() {
    let html = render("$\\text{<b>} \\text{\\&copy;} \\sin x$\n");

    assert!(html.contains("<mtext>&lt;b&gt;</mtext>"), "{html}");
    assert!(html.contains("<mtext>&amp;copy;</mtext>"), "{html}");
    assert!(html.contains("&ApplyFunction;"), "{html}");

    let html = render("before < $\\texttt{x}\\text{> <b>hi</b>}$\n");

    assert!(!html.contains("<b>hi</b>"), "{html}");
}

#[test]
fn github_html_ignores_unsupported_tags_and_shows_their_content() {
    let html = render(
        "a <font color=\"red\">red **b**</font> z\n\n<div>\n<font size=\"4\">\n  <b>x</b></font><!DOCTYPE html><?php y ?><svg><text>t</text></svg>\n</div>\n\n<font size=\"4\">\n\nHello\n\n</font>\n",
    );

    assert!(html.contains("<p>a red <strong>b</strong> z</p>"), "{html}");
    assert!(html.contains("<div>\n\n  <b>x</b>t\n</div>"), "{html}");
    assert!(html.contains("<p>Hello</p>"), "{html}");
}

#[test]
fn github_html_shows_tags_that_are_not_safe_to_ignore_as_text() {
    for name in [
        "title",
        "textarea",
        "style",
        "xmp",
        "iframe",
        "noembed",
        "noframes",
        "script",
        "PLAINTEXT",
    ] {
        let html = render(&format!("<div><{name} a=\"1\">x <b>y</b></{name}></div>\n"));
        let expected =
            format!("<div>&lt;{name} a=&quot;1&quot;&gt;x <b>y</b>&lt;/{name}&gt;</div>");
        assert!(html.contains(&expected), "{html}");
    }
}

#[test]
fn github_html_drops_unsafe_urls_however_they_are_written() {
    for url in [
        "javascript:x",
        " JavaScript:x",
        "javascript&colon;x",
        "data:image/png;base64,AA",
        "data&#58;image/png;base64,AA",
        "file:///etc/x.png",
        "file:/etc/x.png",
    ] {
        for (source, expected) in [
            (format!("<a href=\"{url}\">x</a>"), "<a>x</a>"),
            (
                format!("<a href=\"{url}\" href=\"https://x.dev\">x</a>"),
                "<a>x</a>",
            ),
            (format!("<img src=\"{url}\">"), "<img>"),
            (format!("<source srcset=\"{url} 1x\">"), "<source>"),
            (
                format!("<source srcset=\"a.png 1x&#44; {url} 2x\">"),
                "<source>",
            ),
        ] {
            let html = render(&format!("<p>{source}</p>\n"));
            assert!(html.contains(&format!("<p>{expected}</p>")), "{source}");
        }
    }
    // In `srcset`, white space would end the URL.
    for url in ["java&Tab;script:x", "da&#9;ta:image/png;base64,AA"] {
        let html = render(&format!(
            "<p><a href=\"{url}\">x</a><img src=\"{url}\"></p>\n"
        ));
        assert!(html.contains("<p><a>x</a><img></p>"), "{url}");
    }
}

/// The text of the page for `source`, without white space.
fn visible_text(source: &str) -> String {
    let html = render(source);
    let body = html
        .split_once("<article")
        .and_then(|(_, rest)| rest.split_once('>'))
        .and_then(|(_, rest)| rest.rsplit_once("</article>"))
        .map_or_else(|| panic!("no article in {html}"), |(body, _)| body);
    let text: String = body
        .split('<')
        .map(|part| part.split_once('>').map_or(part, |(_, text)| text))
        .collect();
    without_spaces(&htmlize::unescape(text.as_str()))
}

fn without_spaces(text: &str) -> String {
    text.split_whitespace().collect()
}

#[test]
fn both_views_show_the_same_text_of_raw_html() {
    for html in [
        "a <font>b</font> <!-- c > d --> <mark>e</mark>",
        "a <?b ><b>c</b> &amp; ?> d",
        "a <![CDATA[b > <b>c</b>]]> d",
        "a <!DOCTYPE b> c",
        "a <script>b &lt; <b>c</b></script> d",
        "a <a href=\"javascript:b\" href=\"https://c.dev\">d</a> e",
        "a <DIV><B class='b>'>c</B></DIV></p></span> d",
        "&copy &#65 &amp b &am<b>p;</b> &nbsp;c &#38;lt;",
        "a < b <2 </ c <d e",
        "a <g-h i>b</g-h>",
        "<pre>\n a <b>b</b>\n</pre>",
        "<caption>a</caption> <colgroup><col></colgroup> b",
    ] {
        // Inside a paragraph, and as an HTML block.
        for source in [format!("x {html}\n"), format!("<div>\nx {html}\n</div>\n")] {
            let document = parse_document("a.md".into(), &source)
                .unwrap_or_else(|error| panic!("document should parse: {error}"));
            let plain = render_plain_text(&document, Theme::Dark, MermaidMode::Disabled);
            assert_eq!(visible_text(&source), without_spaces(&plain), "{source}");
        }
    }
}

#[test]
fn github_html_keeps_the_tags_and_attributes_that_github_keeps() {
    for (source, expected) in [
        (
            "<ul><li>a</li></ul><ol start=\"3\" class=\"x\"><li value=\"7\">b</li></ol>",
            "<ul><li>a</li></ul><ol start=\"3\"><li value=\"7\">b</li></ol>",
        ),
        (
            "<div><del>a</del> <mark>b</mark> <ruby>c<rt>d</rt></ruby></div>",
            "<div><del>a</del> <mark>b</mark> <ruby>c<rt>d</rt></ruby></div>",
        ),
        (
            "<DIV ALIGN=\"center\" onclick=\"x\"><B style=\"color:red\">a</B></br></DIV>",
            "<div align=\"center\"><b>a</b></br></div>",
        ),
        (
            "<p><img src=\"javascript:x\" alt=\"A\"><img src=\"a.png\" align=\"right\"></p>",
            "<p><img alt=\"A\"><img src=\"a.png\" align=\"right\"></p>",
        ),
        ("<p><a href=\"javascript:x\">a</a></p>", "<p><a>a</a></p>"),
        (
            "<picture><source srcset=\"javascript:x\"></picture>",
            "<picture><source></picture>",
        ),
        (
            "<TABLE align=\"center\" bgcolor=\"red\"><tr valign=\"top\"><td colspan=\"2\" rowspan=\"3\" width=\"50%\" style=\"x\" nowrap>a</td></tr></TABLE>",
            "<table align=\"center\"><tr valign=\"top\"><td colspan=\"2\" rowspan=\"3\" width=\"50%\" nowrap=\"\">a</td></tr></table>",
        ),
    ] {
        let html = render(&format!("{source}\n"));
        assert!(html.contains(expected), "{source}\n{html}");
    }
}

#[test]
fn github_html_hides_comments_like_github() {
    let html = render(
        "<!-- zqhide1 -->\n\nx<!-- zqhide2 > b -->y<!--> <!---> z\n\n<p><b>p</b></p>\n<!-- zqhide3 -->\n\n<!-- unclosed\n\nzqhide4\n",
    );

    assert!(!html.contains("zqhide"), "{html}");
    assert!(
        !html.contains("&lt;!") && !html.contains("&#60;!"),
        "{html}"
    );
    assert!(html.contains("<p>xy  z</p>"), "{html}");
    assert!(html.contains("<p><b>p</b></p>"), "{html}");

    let html = render("<div>a < 2 <!-- zqhide5 -->b<!-- zqhide6 --!>e<!-- zqhide7 --->g</div>\n");

    assert!(!html.contains("zqhide"), "{html}");
    assert!(html.contains("<div>a &lt; 2 beg</div>"), "{html}");

    let html = render("<div>a < 2 <!-- zqhide8\n");

    assert!(!html.contains("zqhide"), "{html}");
}

/// Rich-view HTML for `source`, in the dark theme with Mermaid disabled.
fn render(source: &str) -> String {
    build_github_html(
        source,
        std::path::Path::new("."),
        Theme::Dark,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"))
}

#[test]
fn github_html_does_not_read_a_longer_tag_name_as_a_supported_one() {
    let html = render(
        "x <img-foo data-x=\"1\" src=\"a.png\" alt=\"A\"> <a-b data-x=\"1\" href=\"https://example.com\">y</a-b>\n",
    );

    assert!(!html.contains("<img src=\"a.png\""));
    assert!(!html.contains("<a href=\"https://example.com\">"));
    assert!(html.contains("<p>x  y</p>"), "{html}");
}

#[test]
fn github_html_restores_common_readme_inline_tags() {
    let html = render(
        "<div align=\"center\">\n  <p><b>a</b><strong>b</strong><em>c</em><i>d</i><code>e</code><kbd>f</kbd></p>\n</div>\n\nPress <kbd>Ctrl</kbd> or <b class=\"x\">y</b>.\n",
    );

    assert!(html.contains(
        r#"<p><b>a</b><strong>b</strong><em>c</em><i>d</i><code>e</code><kbd>f</kbd></p>"#
    ));
    assert!(html.contains("Press <kbd>Ctrl</kbd> or <b>y</b>."));
}

#[test]
fn github_html_gives_fragment_targets_the_prefixed_id() {
    let html = render(
        "# Café & `code`\n\n# Same\n\n# Same\n\n<a name=\"old\"></a>\n\n<h2 id='raw \"x'>Raw</h2>\n\n<a id=\"b\" href=\"x.md\">b</a>\n",
    );

    for id in ["café--code", "same", "same-1", "old", "raw &quot;x", "b"] {
        assert!(
            html.contains(&format!(r#" id="user-content-{id}""#)),
            "{id}"
        );
    }
}

#[test]
fn github_html_writes_attribute_values_between_double_quotes() {
    let html = render(
        "x <img src=a.png width=100 alt='A \" onerror=\"x'> <a href='LICENSE'>MIT</a>\n\n<a id=\"top\" onclick=\"x\"></a>\n\n<hr>\n",
    );

    assert!(html.contains(
        r#"x <img src="a.png" width="100" alt="A &quot; onerror=&quot;x"> <a href="LICENSE">MIT</a>"#
    ));
    // The two views agree on where a tag ends and which spaces it holds.
    let cases = [
        (
            "x <a href=\"https://x.dev\" title=\"A>B\">y</a>",
            "x <a href=\"https://x.dev\" title=\"A&gt;B\">y</a>",
        ),
        (
            "x <img alt='a > b' src=a.png>",
            r#"x <img alt="a &gt; b" src="a.png">"#,
        ),
        ("x <a href=a\u{a0}>y</a>", "x <a href=\"a\u{a0}\">y</a>"),
    ];
    for (source, expected) in cases {
        let html = render(&format!("{source}\n"));
        assert!(html.contains(expected), "{source}");
    }
    assert!(html.contains(r#"<a id="user-content-top"></a>"#));
    assert!(html.contains("<hr>"));
}

#[test]
fn github_page_first_link_matches_the_document_link_metadata() {
    let cases = [
        ("no links", "# Title\n\nplain text\n"),
        ("inline", "[a](https://a.example) [b](https://b.example)\n"),
        (
            "autolink",
            "see https://auto.example and [b](https://b.example)\n",
        ),
        (
            "heading",
            "# [h](https://h.example)\n\n[p](https://p.example)\n",
        ),
        (
            "table",
            "| [t](https://t.example) |\n|---|\n\n[p](https://p.example)\n",
        ),
        ("nested", "> - **[deep](https://deep.example)**\n"),
        ("image in link", "[![alt](img.png)](https://img.example)\n"),
        ("image only", "![alt](https://image.example/a.png)\n"),
        (
            "code only",
            "`[c](https://c.example)`\n\n```\n[d](https://d.example)\n```\n",
        ),
        ("reference", "[r][ref]\n\n[ref]: https://ref.example\n"),
        ("footnote", "x[^1]\n\n[^1]: [f](https://f.example)\n"),
        (
            "mermaid first",
            "```mermaid\ngraph TD\n```\n\n[m](https://m.example)\n",
        ),
        (
            "raw html",
            "<a href=\"https://raw.example\">raw</a>\n\n[p](https://p.example)\n",
        ),
    ];

    for (name, source) in cases {
        let expected = parse_document("case.md".into(), source)
            .unwrap_or_else(|error| panic!("{name}: document should parse: {error}"))
            .meta
            .links
            .into_iter()
            .next();
        let page = build_github_page(
            source,
            std::path::Path::new("."),
            Theme::Dark,
            MermaidMode::Disabled,
        )
        .unwrap_or_else(|error| panic!("{name}: html should render: {error}"));
        let html = build_github_html(
            source,
            std::path::Path::new("."),
            Theme::Dark,
            MermaidMode::Disabled,
        )
        .unwrap_or_else(|error| panic!("{name}: html should render: {error}"));

        assert_eq!(page.first_link, expected, "{name}");
        assert_eq!(page.html, html, "{name}");
    }
}

#[test]
fn github_html_takes_the_code_language_up_to_an_ascii_space() {
    let html =
        render("```rust\u{a0}extra\nfn main() {}\n```\n\n```rust extra\nfn main() {}\n```\n");

    assert!(
        html.contains("<pre lang=\"rust\u{a0}extra\"><code class=\"language-rustextra notranslate\" data-lang=\"rustextra\">fn main"),
        "{html}"
    );
    assert!(
        html.contains("data-lang=\"rust\"><span class=\"pl-k\">fn</span>"),
        "{html}"
    );
}

#[test]
fn github_html_turns_shortcodes_into_emoji() {
    let html = build_github_html(
        "Ship it :rocket: at 10:30 :not-an-emoji:\n\n![before :smile: after](missing.png)\n",
        std::path::Path::new("."),
        Theme::Light,
        MermaidMode::Disabled,
    )
    .unwrap_or_else(|error| panic!("html should render: {error}"));

    assert!(
        html.contains("Ship it 🚀 at 10:30 :not-an-emoji:"),
        "{html}"
    );
    // github.com keeps a shortcode in an image description as written.
    assert!(html.contains(r#"alt="before :smile: after""#), "{html}");
}
