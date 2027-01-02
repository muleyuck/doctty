use doctty::core::document::{BlockKind, InlineSegment, InlineStyle};
use doctty::render::markdown::parse_document;

#[test]
fn normalizes_common_blocks_from_gfm_markdown() {
    let source = r#"# Heading

Paragraph with a [link](https://example.com).

> [!NOTE]
> Callout body

```mermaid
graph TD
    A --> B
```
"#;

    let document = match parse_document("docs/example.md".into(), source) {
        Ok(document) => document,
        Err(error) => panic!("document should parse: {error}"),
    };

    assert!(matches!(
        document.blocks[0].kind,
        BlockKind::Heading { level: 1, .. }
    ));
    assert!(matches!(
        document.blocks[1].kind,
        BlockKind::Paragraph { .. }
    ));
    assert!(matches!(document.blocks[2].kind, BlockKind::Callout { .. }));
    assert!(matches!(document.blocks[3].kind, BlockKind::Mermaid { .. }));
    assert_eq!(document.meta.links, vec!["https://example.com".to_string()]);
}

#[test]
fn normalizes_task_list_and_footnote_reference_text() {
    let source = "- [x] done\n- [ ] pending\n\nFootnote ref[^1].\n\n[^1]: detail\n";

    let document = match parse_document("docs/example.md".into(), source) {
        Ok(document) => document,
        Err(error) => panic!("document should parse: {error}"),
    };

    assert!(matches!(
        document.blocks[0].kind,
        BlockKind::List { ref items, .. }
            if items
                == &vec![
                    vec![BlockKind::Paragraph {
                        text: doctty::core::document::StyledText::from_plain("[x] done"),
                    }],
                    vec![BlockKind::Paragraph {
                        text: doctty::core::document::StyledText::from_plain("[ ] pending"),
                    }],
                ]
    ));
    assert!(matches!(
        document.blocks[1].kind,
        BlockKind::Paragraph { ref text } if text.plain().contains("[^1]")
    ));
    assert!(matches!(
        document.blocks[2].kind,
        BlockKind::Footnote { .. }
    ));
}

#[test]
fn skips_layout_only_html_blocks() {
    let source = "<div align=\"center\">\n</div>\n";

    let document = match parse_document("docs/example.md".into(), source) {
        Ok(document) => document,
        Err(error) => panic!("document should parse: {error}"),
    };

    assert!(
        document.blocks.is_empty(),
        "layout-only HTML blocks (<div>, </div>) should be skipped, got: {:?}",
        document.blocks.iter().map(|b| &b.kind).collect::<Vec<_>>()
    );
}

fn block_kinds(source: &str) -> Vec<BlockKind> {
    match parse_document("docs/example.md".into(), source) {
        Ok(document) => document
            .blocks
            .into_iter()
            .map(|block| block.kind)
            .collect(),
        Err(error) => panic!("document should parse: {error}"),
    }
}

fn paragraph_texts(source: &str) -> Vec<String> {
    block_kinds(source)
        .iter()
        .map(|kind| match kind {
            BlockKind::Paragraph { text } => text.plain(),
            other => panic!("expected only paragraphs, got: {other:?}"),
        })
        .collect()
}

/// Text of the heading that starts `source`.
fn heading_text(source: &str) -> String {
    match block_kinds(source).first() {
        Some(BlockKind::Heading { text, .. }) => text.plain(),
        other => panic!("expected a heading first, got: {other:?}"),
    }
}

/// Cell texts of the first table in `source`.
fn table_rows(source: &str) -> Vec<Vec<String>> {
    block_kinds(source)
        .iter()
        .find_map(|kind| match kind {
            BlockKind::Table { rows } => Some(
                rows.iter()
                    .map(|row| row.iter().map(|cell| cell.plain()).collect())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected a table in: {source}"))
}

#[test]
fn parses_html_img_tag_as_image_block() {
    let source = "<img src=\"photo.png\" alt=\"A photo\" />\n";

    let document = match parse_document("docs/example.md".into(), source) {
        Ok(document) => document,
        Err(error) => panic!("document should parse: {error}"),
    };

    assert!(matches!(
        document.blocks.as_slice(),
        [doctty::core::document::Block {
            kind: BlockKind::Image { src, alt, .. },
            ..
        }] if src == "photo.png" && alt == "A photo"
    ));
}

#[test]
fn parses_html_img_wrapped_in_p_as_image_block() {
    let source = "<p align=\"center\">\n  <img src=\"hero.jpg\" alt=\"Centered\" />\n</p>\n";

    let document = match parse_document("docs/example.md".into(), source) {
        Ok(document) => document,
        Err(error) => panic!("document should parse: {error}"),
    };

    assert!(matches!(
        document.blocks.as_slice(),
        [doctty::core::document::Block {
            kind: BlockKind::Image { src, alt, .. },
            ..
        }] if src == "hero.jpg" && alt == "Centered"
    ));
}

#[test]
fn parses_html_img_wrapped_in_div_as_image_block() {
    let source = "<div align=\"center\">\n<img src=\"banner.png\" alt=\"Banner\" />\n</div>\n";

    let document = match parse_document("docs/example.md".into(), source) {
        Ok(document) => document,
        Err(error) => panic!("document should parse: {error}"),
    };

    assert!(matches!(
        document.blocks.as_slice(),
        [doctty::core::document::Block {
            kind: BlockKind::Image { src, alt, .. },
            ..
        }] if src == "banner.png" && alt == "Banner"
    ));
}

#[test]
fn parses_html_img_tag_with_width_as_image_block() {
    let source = "<img src=\"hero.jpg\" width=\"700\" alt=\"Hero\" />\n";

    let document = match parse_document("docs/example.md".into(), source) {
        Ok(document) => document,
        Err(error) => panic!("document should parse: {error}"),
    };

    assert!(matches!(
        document.blocks.as_slice(),
        [doctty::core::document::Block {
            kind: BlockKind::Image { src, alt, .. },
            ..
        }] if src == "hero.jpg" && alt == "Hero"
    ));
}

#[test]
fn turns_inline_br_into_a_line_break() {
    assert_eq!(
        paragraph_texts("Before <br/> after.\n"),
        vec!["Before\nafter."]
    );
}

#[test]
fn preserves_math_text_in_plain_document_normalization() {
    let source = "Inline $e^{i\\pi} + 1 = 0$ and $$a^2 + b^2 = c^2$$.\n";

    let document = match parse_document("docs/example.md".into(), source) {
        Ok(document) => document,
        Err(error) => panic!("document should parse: {error}"),
    };

    assert!(matches!(
        document.blocks.as_slice(),
        [doctty::core::document::Block {
            kind: BlockKind::Paragraph { text },
            ..
        }] if text.plain() == "Inline $e^{i\\pi} + 1 = 0$ and $$a^2 + b^2 = c^2$$."
    ));
}

#[test]
fn turns_br_into_a_space_inside_table_cells_and_headings() {
    let source = "# Title<br>sub\n\n| a | b |\n|---|---|\n| x <br> y | z |\n";

    assert_eq!(heading_text(source), "Title sub");
    assert_eq!(table_rows(source)[1], vec!["x y", "z"]);
}

#[test]
fn keeps_leading_spaces_after_a_soft_break() {
    assert_eq!(paragraph_texts("a\n&#32;&#32;b\n"), vec!["a\n  b"]);
}

#[test]
fn drops_spaces_left_by_a_trailing_br_in_headings_and_cells() {
    let source = "# H <br>\n\n| x<br> | y |\n|---|---|\n";

    assert_eq!(heading_text(source), "H");
    assert_eq!(table_rows(source)[0], vec!["x", "y"]);
}

#[test]
fn keeps_empty_table_cells_so_columns_stay_aligned() {
    let source = "| Name | Note | Count |\n|---|---|---|\n| Alice | <br> | 3 |\n| Bob |  | 4 |\n";

    assert_eq!(
        table_rows(source),
        vec![
            vec!["Name", "Note", "Count"],
            vec!["Alice", "", "3"],
            vec!["Bob", "", "4"],
        ]
    );
}

#[test]
fn trims_heading_edges_across_styled_segments_but_not_code_spans() {
    assert_eq!(heading_text("# H<br>*<br>*\n"), "H");
    assert_eq!(heading_text("# *<br>*<br>H\n"), "H");
    assert_eq!(heading_text("# `  x  `\n"), " x ");
    assert_eq!(heading_text("# `  x  `<br>\n"), " x ");
    assert_eq!(
        heading_text(&format!("# {}H\n", "*<br>*<br>".repeat(20_000))),
        "H"
    );
}

#[test]
fn keeps_a_block_with_only_a_linked_image_as_an_image() {
    assert!(matches!(
        block_kinds("<p align=\"center\"><a href=\"https://x.dev\"><img src=\"a.png\" alt=\"A\"></a></p>\n").as_slice(),
        [BlockKind::Image { src, alt, .. }] if src == "a.png" && alt == "A"
    ));
}

#[test]
fn renders_supported_block_tags_and_decodes_their_text() {
    let source = "<div align=\"center\">\n  <h1>Project</h1>\n  <p>a &amp; b &copy; 日本語\u{3000}\u{3000}x</p>\n</div>\n";

    assert_eq!(
        paragraph_texts(source),
        vec!["Project\na & b \u{a9} 日本語\u{3000}\u{3000}x"]
    );
}

#[test]
fn keeps_text_and_links_of_a_readme_hero_block_with_an_image() {
    let source = "<div align=\"center\">\n  <img src=\"logo.png\" alt=\"Logo\">\n  <h1>Project</h1>\n  <p><a href=\"https://ci.example\"><img src=\"badge.svg\" alt=\"CI\"></a> <a href=\"https://example.com/docs\">Docs</a></p>\n</div>\n";

    assert_eq!(
        paragraph_texts(source),
        vec!["Logo\nProject\nCI <https://ci.example> Docs <https://example.com/docs>"]
    );
}

#[test]
fn renders_details_and_summary() {
    assert_eq!(
        paragraph_texts("<details><summary>Click me</summary>\n\nbody\n\n</details>\n"),
        vec!["Click me", "body"]
    );
}

#[test]
fn ignores_unsupported_tags_and_keeps_their_content() {
    for (source, expected) in [
        ("<font size=\"4\">\n  a &amp; <b>b</b>\n</font>", "a & b"),
        (
            "Press <mark>Ctrl</mark>+<font>C</font>. H<sub>2</sub>O",
            "Press Ctrl+C. H2O",
        ),
        ("<DIV>x</DIV>", "x"),
        ("<div>a<img-foo src=\"a.png\" alt=\"A\">b</div>", "ab"),
        (
            "<div>a <!DOCTYPE html>b<?php echo 1; ?>c<![CDATA[x]]>d</div>",
            "a bcd",
        ),
        ("a <?php 1 > 2 ?>b", "a  2 ?>b"),
        ("a <?b ><b>c</b> ?>d", "a c ?>d"),
        ("<p><img src=\"javascript:x\" alt=\"A\"></p>", "A"),
        ("<img alt=\"A\">", "A"),
    ] {
        assert_eq!(
            paragraph_texts(&format!("{source}\n")),
            vec![expected],
            "source: {source}"
        );
    }
    assert_eq!(
        paragraph_texts("<?x\r\n  y ?>\r\n\r\npara\r\n"),
        vec!["para"]
    );
}

#[test]
fn shows_tags_that_are_not_safe_to_ignore_as_text() {
    for source in [
        "<script>alert(1)</script>",
        "<style>.x { color: red }</style>",
        "a <iframe src=\"x\">b</iframe>",
    ] {
        assert_eq!(
            paragraph_texts(&format!("{source}\n")),
            vec![source],
            "source: {source}"
        );
    }
}

#[test]
fn prints_html_lists_and_preformatted_text_by_line() {
    for (source, expected) in [
        (
            "<ul>\n  <li>a</li>\n  <li><p>b <b>c</b></p><p>d</p></li>\n  <li></li>\n</ul>",
            "- a\n- b c\nd",
        ),
        ("<div>x<ol><li>a</li></ol>y</div>", "x\n- a\ny"),
        ("<ul><li>a</li><li></li></ul><p>b</p>", "- a\nb"),
        ("<ul><li></ul><p>b</p>", "b"),
        ("<div><pre>a\rb</pre></div>", "a\nb"),
        ("<dl><dt>t</dt><dd>d</dd></dl>", "t\nd"),
        ("<pre>\n  a\n    b  <b>c</b>\n</pre>", "  a\n    b  c"),
        ("<pre>\r\n  a\r\n  b\r\n</pre>", "  a\n  b"),
    ] {
        assert_eq!(
            paragraph_texts(&format!("{source}\n")),
            vec![expected],
            "source: {source}"
        );
    }
}

#[test]
fn prints_html_tables_like_markdown_tables() {
    for (source, expected) in [
        (
            "<table>\n  <thead>\n    <tr><th>A</th><th>B</th></tr>\n  </thead>\n  <tbody>\n    <tr>\n      <td><b>a</b> x</td>\n      <td>b</td>\n    </tr>\n  </tbody>\n</table>",
            "| A | B |\n| a x | b |",
        ),
        // Empty cells keep their place; rows without text are left out.
        (
            "<table><tr><td></td><td>b</td><td></td><td>d</td><td></td></tr><tr><td></td></tr></table>",
            "|  | b |  | d |  |",
        ),
        // End tags can be left out.
        (
            "<table><tr><td>a<td>b<tr><td>c</table>d",
            "| a | b |\n| c |\nd",
        ),
        // Lines in a cell are joined, except those of `<pre>`.
        (
            "<table><tr><td>\n<p>a</p><p>b<br>c</p>\n</td><td><ul><li>d</li><li></li></ul></td><td>e</td></tr></table>",
            "| a b c | - d | e |",
        ),
        (
            "<table><tr><td><pre>\n  a\n    b\n</pre></td><td>c</td></tr></table>",
            "|   a\n    b | c |",
        ),
        (
            "<table><caption>t</caption><tr><td>a<table><tr><td>b</td><td>c</td></tr></table></td><td>d</td></tr></table>",
            "t\n| a b c | d |",
        ),
        (
            "<table><tr><td><a href=\"x\">a</a></td><td><img src=\"b.png\" alt=\"b\"></td></tr></table>",
            "| a <x> | b |",
        ),
        (
            "<table><tr><td>a&#10;b</td><td><img src=\"c.png\" alt=\"c\nd\"></td></tr></table>",
            "| a b | c d |",
        ),
    ] {
        assert_eq!(
            paragraph_texts(&format!("{source}\n")),
            vec![expected],
            "source: {source}"
        );
    }
}

#[test]
fn prints_the_parts_of_an_html_table_around_markdown() {
    assert_eq!(
        paragraph_texts(
            "<table>\n<tr><th>A</th><th>B</th></tr>\n<tr><td>\n\n**a**\n\n</td><td>\n\nb\n\n</td></tr>\n<tr><td>c</td><td>\n\nd\n\n</td></tr></table>\n"
        ),
        vec!["| A | B |", "a", "b", "| c |  |", "d"]
    );
}

#[test]
fn hides_html_comments_like_github() {
    assert_eq!(
        paragraph_texts("a\n\n<!-- hidden -->\n\n<!--\nmulti\nline\n-->\n\nb\n"),
        vec!["a", "b"]
    );
    assert_eq!(
        paragraph_texts("x<!-- a > b -->y <!-- in\nline -->z<!-->w<!--->v\n"),
        vec!["xy zwv"]
    );
    assert_eq!(paragraph_texts("<!-- c --> after\n"), vec!["after"]);
    assert_eq!(
        paragraph_texts("<p><b>x</b></p>\n<!-- note -->\n"),
        vec!["x"]
    );
    assert_eq!(
        paragraph_texts("<div>a < 2 <!-- c -->b<!-- d --!>e<!-- f --->g</div>\n"),
        vec!["a < 2 beg"]
    );
    assert_eq!(paragraph_texts("<div>a < 2 <!-- c\n"), vec!["a < 2"]);
    // GitHub hides an unclosed comment and everything after it.
    assert_eq!(paragraph_texts("a\n\n<!-- unclosed\n\nmore\n"), vec!["a"]);
}

#[test]
fn renders_link_targets_rules_and_wrappers_as_github_does() {
    for (source, expected) in [
        ("<a name=\"x\">x</a> y", "x y"),
        ("<a id=\"top\"></a>\ntext", "text"),
        ("one\n<a id=\"x\"></a>\ntwo", "one\ntwo"),
        ("a<br>\nb", "a\nb"),
        ("a<br>  \nb", "a\n\nb"),
        ("x <a href=\"LICENSE\">MIT</a>", "x MIT <LICENSE>"),
        ("x <a href='docs/a.md#b:c'>d</a>", "x d <docs/a.md#b:c>"),
        ("x <span style=\"color:red\">y</span>", "x y"),
        ("a<br clear=\"both\">b", "a\nb"),
        ("x <a href=\"u\" title=\"A>B\">y</a>", "x y <u>"),
        ("<hr>", "---"),
        ("<div>a<hr width=\"50%\"/>b</div>", "a\n---\nb"),
        ("x <img src=a.png width=100 alt='A \"b\"'> y", "x A \"b\" y"),
        (
            "<picture><source srcset=\"a.png\" width=\"9\"></picture>x",
            "x",
        ),
    ] {
        assert_eq!(
            paragraph_texts(&format!("{source}\n")),
            vec![expected.to_string()],
            "source: {source}"
        );
    }
}

#[test]
fn keeps_a_rule_next_to_an_html_image() {
    assert_eq!(
        paragraph_texts("<div><img src=\"a.png\" alt=\"A\"><hr></div>\n"),
        vec!["A\n---"]
    );
}

#[test]
fn ignores_links_with_an_unsafe_scheme_but_keeps_their_text() {
    for href in [
        "javascript:alert(1)",
        " JavaScript:alert(1)",
        "javascript&#58;alert(1)",
        "javascript&colon;alert(1)",
        "java&Tab;script:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
    ] {
        assert_eq!(
            paragraph_texts(&format!("<p><a href=\"{href}\">x</a></p>\n")),
            vec!["x"],
            "href: {href}"
        );
        assert_eq!(
            paragraph_texts(&format!("y <a href=\"{href}\">x</a>\n")),
            vec!["y x"],
            "href: {href}"
        );
    }
}

#[test]
fn prints_the_url_of_an_html_link_like_a_markdown_link() {
    assert_eq!(
        paragraph_texts("See <a href=\"https://example.com\">the site</a>.\n"),
        vec!["See the site <https://example.com>."]
    );
    assert_eq!(
        paragraph_texts("<p>See <a href=\"https://example.com?a=1&amp;b=2\">docs</a>.</p>\n"),
        vec!["See docs <https://example.com?a=1&b=2>."]
    );
}

#[test]
fn replaces_an_inline_img_with_its_decoded_alt_text() {
    assert_eq!(
        paragraph_texts("Logo <img src=\"logo.png\" alt=\"A &amp; B\"> here.\n"),
        vec!["Logo A & B here."]
    );
}

#[test]
fn keeps_alt_text_of_every_image_in_a_block() {
    assert_eq!(
        paragraph_texts("<p><img src=\"a.png\" alt=\"A\"> <img src=\"b.png\" alt=\"B\"></p>\n"),
        vec!["A B"]
    );
}

#[test]
fn trims_spaces_after_br_inside_emphasis() {
    assert_eq!(paragraph_texts("*a<br>*   b\n"), vec!["a\nb"]);
}

#[test]
fn keeps_less_than_signs_and_broken_tags_as_text() {
    assert_eq!(
        paragraph_texts("<div>1 <2 and 3 < 4 and </ 5 <span title=\"open</div>\n"),
        vec!["1 <2 and 3 < 4 and </ 5 <span title=\"open"]
    );
}

#[test]
fn handles_long_blocks_of_unclosed_tags_and_quotes() {
    for unit in [
        "x <a ", "<a b=\"", "<a b='", "<a\"=\"", "<A \"x=", "<mark>", "<!-- -",
    ] {
        for tail in ["", "\"<x"] {
            let source = format!("<div>x{}{tail}</div>\n", unit.repeat(20_000));
            assert_eq!(paragraph_texts(&source).len(), 1, "unit: {unit}");
        }
    }
}

#[test]
fn handles_long_blocks_of_breaks_in_alternating_styles() {
    let source = format!("<div>{}x</div>\n", "<br><b><br></b>".repeat(20_000));
    assert_eq!(paragraph_texts(&source), vec!["x"]);
}

#[test]
fn supports_an_image_whose_alt_text_contains_a_less_than_sign() {
    assert_eq!(
        paragraph_texts(
            "Plot <img src=\"plot.png\" alt=\"x &lt; y\"> and <img src=\"b.png\" alt=\"a < b\">.\n"
        ),
        vec!["Plot x < y and a < b."]
    );
}

#[test]
fn starts_a_new_line_for_block_tags_inside_a_paragraph() {
    assert_eq!(
        paragraph_texts("one<p>two</p>three\n"),
        vec!["one\ntwo\nthree"]
    );
}

#[test]
fn keeps_blank_lines_made_by_consecutive_br_tags() {
    assert_eq!(paragraph_texts("<div>a<br><br>b</div>\n"), vec!["a\n\nb"]);
}

#[test]
fn handles_a_tag_with_many_attribute_flags() {
    let source = format!("<div {}>x</div>\n", "open ".repeat(20_000));

    assert_eq!(paragraph_texts(&source), vec!["x"]);
}

#[test]
fn does_not_stack_line_breaks_from_inline_block_tags() {
    assert_eq!(paragraph_texts("one<div></div>two\n"), vec!["one\ntwo"]);
    assert_eq!(paragraph_texts("one<div>\ntwo\n"), vec!["one\ntwo"]);
    assert_eq!(paragraph_texts("<p>one</p>\n"), vec!["one"]);
    assert_eq!(paragraph_texts("a<br><br>b\n"), vec!["a\n\nb"]);
    assert_eq!(
        paragraph_texts("one<div><img src=\"a\" alt=\" \"></div>\ntwo\n"),
        vec!["one\ntwo"]
    );
    assert_eq!(
        paragraph_texts("one<div><img src=\"a\" alt=\" \"></div>  \ntwo\n"),
        vec!["one\ntwo"]
    );
    assert_eq!(
        paragraph_texts("one<div><img src=\"a\" alt=\" \"></div>   two\n"),
        vec!["one\ntwo"]
    );
    assert_eq!(
        paragraph_texts("one<br><img src=\"a\" alt=\" \"><br> two\n"),
        vec!["one\n\ntwo"]
    );

    assert_eq!(
        heading_text("# one<div><div>two</div></div>three\n"),
        "one two three"
    );
}

/// Styled segments of the only paragraph in `source`.
fn paragraph_segments(source: &str) -> Vec<InlineSegment> {
    match block_kinds(source).as_slice() {
        [BlockKind::Paragraph { text }] => text.segments.clone(),
        other => panic!("expected one paragraph, got: {other:?}"),
    }
}

fn segment(text: &str, bold: bool, italic: bool, code: bool) -> InlineSegment {
    InlineSegment {
        text: text.to_string(),
        style: InlineStyle { bold, italic, code },
    }
}

#[test]
fn styles_text_inside_inline_html_tags_in_a_paragraph() {
    assert_eq!(
        paragraph_segments(
            "a <b>b</b> <strong>s</strong> <em>e</em> <i>i</i> <code>c</code> <kbd>k</kbd> z\n"
        ),
        vec![
            segment("a ", false, false, false),
            segment("b", true, false, false),
            segment(" ", false, false, false),
            segment("s", true, false, false),
            segment(" ", false, false, false),
            segment("e", false, true, false),
            segment(" ", false, false, false),
            segment("i", false, true, false),
            segment(" ", false, false, false),
            segment("c", false, false, true),
            segment(" ", false, false, false),
            segment("k", false, false, true),
            segment(" z", false, false, false),
        ]
    );
}

#[test]
fn nests_inline_html_styles_with_markdown_emphasis() {
    assert_eq!(
        paragraph_segments("<b>a <i>b</i> *c*</b> <em>**d**</em>\n"),
        vec![
            segment("a ", true, false, false),
            segment("b", true, true, false),
            segment(" ", true, false, false),
            segment("c", true, true, false),
            segment(" ", false, false, false),
            segment("d", true, true, false),
        ]
    );
}

#[test]
fn ends_an_inline_html_style_at_its_closing_tag_even_inside_emphasis() {
    assert_eq!(
        paragraph_segments("<b>a *b</b> c*\n"),
        vec![
            segment("a ", true, false, false),
            segment("b", true, true, false),
            segment(" c", false, true, false),
        ]
    );
}

#[test]
fn ignores_a_closing_inline_html_tag_without_an_opening_one() {
    assert_eq!(
        paragraph_segments("a</b> <b>b</b><b>c</b>\n"),
        vec![
            segment("a ", false, false, false),
            segment("bc", true, false, false),
        ]
    );
}

#[test]
fn styles_inline_html_tags_inside_an_html_block() {
    assert_eq!(
        paragraph_segments(
            "<div align=\"center\">\n  <p><b>Fast</b> Markdown <em>viewer</em>, press <kbd>q</kbd></p>\n</div>\n"
        ),
        vec![
            segment("Fast", true, false, false),
            segment(" Markdown ", false, false, false),
            segment("viewer", false, true, false),
            segment(", press ", false, false, false),
            segment("q", false, false, true),
        ]
    );
}

#[test]
fn renders_a_readme_hero_block_with_inline_tags() {
    assert_eq!(
        paragraph_texts(
            "<div align=\"center\">\n  <img src=\"logo.png\" alt=\"logo\">\n  <p><b>Fast</b> Markdown viewer</p>\n</div>\n"
        ),
        vec!["logo\nFast Markdown viewer"]
    );
}
