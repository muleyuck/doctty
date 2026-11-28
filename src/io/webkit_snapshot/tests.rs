use std::path::Path;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::render::github_html::{MONA_SANS_URL, mona_sans_woff2};

use super::{
    SnapshotDiagnostics, inline_bundled_font,
    paths::{cleanup_workspace, create_workspace, snapshot_asset_root},
};

#[test]
fn diagnostics_default_to_empty_assets() {
    let diagnostics = SnapshotDiagnostics::default();

    assert!(diagnostics.images.is_empty());
    assert!(diagnostics.mermaids.is_empty());
}

#[test]
fn snapshot_asset_root_expands_to_cover_relative_parent_assets() {
    let html = r#"<html><body><img src="../../../../examples/pixel.png" /></body></html>"#;
    let base_dir = Path::new("/Users/example/project/tests/fixtures/gfm/image");

    let root = snapshot_asset_root(html, base_dir);

    assert_eq!(root, Path::new("/Users/example/project"));
}

#[test]
fn compiled_renderer_read_root_includes_parent_directory_assets() {
    let html = r#"<article><img src="../assets/screenshot.png"></article>"#;
    let base_dir = Path::new("/Users/example/project/docs");
    let generated_html = Path::new("/Users/example/project/docs/.doctty-poc-test.html");

    let root = super::compiled_renderer_read_root(html, base_dir, generated_html)
        .unwrap_or_else(|error| panic!("safe project asset root expected: {error}"));
    assert_eq!(root, Path::new("/Users/example/project"));
}

#[test]
fn compiled_renderer_read_root_includes_srcset_candidates() {
    let html = r#"<picture><source srcset="../assets/banner.png 1x, ../../wide.png 2x"><img src="banner.png"></picture>"#;
    let base_dir = Path::new("/Users/example/project/docs");
    let markdown = base_dir.join("README.md");

    let root = super::compiled_renderer_read_root(html, base_dir, &markdown)
        .unwrap_or_else(|error| panic!("safe project asset root expected: {error}"));
    assert_eq!(root, Path::new("/Users/example"));
}

#[test]
fn srcset_urls_keep_commas_inside_data_urls() {
    assert_eq!(
        super::srcset_urls("data:image/png;base64,iVBO 1x, a%20b.png 2x,c.png"),
        ["data:image/png;base64,iVBO", "a%20b.png", "c.png"]
    );
    assert_eq!(super::srcset_urls("a.png, b.png 2x"), ["a.png", "b.png"]);
}

#[test]
fn compiled_renderer_read_root_ignores_data_urls_in_srcset() {
    let html = r#"<img srcset="data:image/jpeg;base64,/9j/4AAQ 1x">"#;
    let base_dir = Path::new("/Users/example/project/docs");
    let markdown = base_dir.join("README.md");

    let root = super::compiled_renderer_read_root(html, base_dir, &markdown)
        .unwrap_or_else(|error| panic!("document root expected: {error}"));
    assert_eq!(root, base_dir);
}

#[test]
fn compiled_renderer_read_root_refuses_cross_filesystem_root_access() {
    let html = r#"<article><img src="images/screenshot.png"></article>"#;
    let base_dir = Path::new("/Users/example/project/docs");
    let generated_html = Path::new("/private/var/folders/tmp/.doctty-poc-test.html");

    assert!(
        super::compiled_renderer_read_root(html, base_dir, generated_html)
            .is_err_and(|error| error.to_string().contains("refusing unrestricted WebKit"))
    );
}

#[test]
fn compiled_renderer_read_root_refuses_absolute_asset_outside_document_tree() {
    let html = r#"<article><img src="/private/tmp/external.png"></article>"#;
    let base_dir = Path::new("/Users/example/project/docs");
    let generated_html = base_dir.join(".doctty-poc-test.html");

    assert!(super::compiled_renderer_read_root(html, base_dir, &generated_html).is_err());
}

#[test]
fn snapshot_workspace_uses_temp_dir() {
    let workspace = create_workspace(Path::new("/tmp"), Path::new("/"))
        .unwrap_or_else(|error| panic!("workspace should be created: {error}"));

    assert!(workspace.starts_with(Path::new("/tmp")));
    let _ = std::fs::remove_dir_all(workspace);
}

#[test]
fn cleanup_workspace_removes_empty_doctty_webkit_parent() {
    let base = std::env::temp_dir().join(format!(
        "doctty-webkit-cleanup-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&base)
        .unwrap_or_else(|error| panic!("base directory should be created: {error}"));
    let workspace = create_workspace(&base, &base)
        .unwrap_or_else(|error| panic!("workspace should be created: {error}"));
    let parent = workspace
        .parent()
        .unwrap_or_else(|| panic!("workspace should have a parent"))
        .to_path_buf();

    cleanup_workspace(&workspace)
        .unwrap_or_else(|error| panic!("workspace cleanup should succeed: {error}"));

    assert!(
        !parent.exists(),
        "empty .doctty-webkit parent should be removed"
    );
    let _ = std::fs::remove_dir_all(base);
}

fn font_declaration(src: &str) -> String {
    format!("src: url('{src}') format('woff2');")
}

#[test]
fn inline_bundled_font_replaces_reserved_url_in_head_style_only() {
    let declaration = font_declaration(MONA_SANS_URL);
    let html = format!(
        "<html><head><style>@font-face {{ {declaration} }}\n@font-face {{ {declaration} }}</style></head>\
         <body><pre><code>{declaration}</code></pre></body></html>"
    );

    let inlined = inline_bundled_font(&html);

    let data_declaration = font_declaration(&format!(
        "data:font/woff2;base64,{}",
        STANDARD.encode(mona_sans_woff2())
    ));
    let (head, body) = inlined.split_once("</head>").unwrap_or_else(|| {
        panic!("head should be preserved");
    });
    assert_eq!(head.matches(&data_declaration).count(), 2);
    assert!(!head.contains(MONA_SANS_URL));
    assert_eq!(
        body,
        format!("<body><pre><code>{declaration}</code></pre></body></html>")
    );
}

#[test]
fn inline_bundled_font_leaves_document_without_reserved_url_unchanged() {
    let html = "<html><head><style>body { margin: 0; }</style></head><body></body></html>";

    assert_eq!(inline_bundled_font(html), html);
}

#[test]
fn inline_bundled_font_ignores_style_quoted_in_body_when_head_has_none() {
    let declaration = font_declaration(MONA_SANS_URL);
    let html = format!(
        "<html><head><meta charset=\"utf-8\" /></head>\
         <body><textarea><style>{declaration}</style></textarea></body></html>"
    );

    assert_eq!(inline_bundled_font(&html), html);
}
