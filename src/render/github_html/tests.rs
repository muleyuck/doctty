use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crate::core::config::MermaidMode;

use super::mermaid::{decorate_mermaid_svg, render_mermaid_blocks_with};

#[test]
fn decorate_mermaid_svg_adds_renderer_class() {
    let decorated = decorate_mermaid_svg(r#"<svg viewBox="0 0 10 10"><rect /></svg>"#);

    assert!(decorated.starts_with(r#"<svg class="doctty-mermaid-diagram""#));
    assert!(decorated.contains(r#"viewBox="0 0 10 10""#));
}

#[test]
fn render_mermaid_blocks_reuses_duplicate_sources() {
    let calls = Arc::new(AtomicUsize::new(0));
    let call_counter = Arc::clone(&calls);
    let sources = vec![
        "graph TD\n    A --> B\n".to_string(),
        "graph TD\n    A --> B\n".to_string(),
    ];

    let rendered = render_mermaid_blocks_with(&sources, MermaidMode::Enabled, move |content| {
        call_counter.fetch_add(1, Ordering::SeqCst);
        Ok(format!("<svg>{}</svg>", content.trim()))
    })
    .unwrap_or_else(|error| panic!("render should succeed: {error}"));

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(rendered.len(), 1);
    assert!(
        rendered
            .values()
            .next()
            .is_some_and(|html| html.contains("doctty-mermaid"))
    );
}

#[test]
fn failed_mermaid_render_shows_the_cli_error() {
    let sources = vec!["graph TD\n    A --> B\n".to_string()];

    let rendered = render_mermaid_blocks_with(&sources, MermaidMode::Enabled, |_| {
        Err(anyhow::anyhow!(
            "mermaid renderer exited with exit status: 1: error: unknown option '-w'\n\
             \n   \n<div>line 2</div>\nline 3\nline 4"
        ))
    })
    .unwrap_or_else(|error| panic!("a failed diagram should not fail the page: {error}"));
    let html = &rendered[&sources[0]];

    assert!(html.contains("Mermaid unavailable"));
    assert!(html.contains("error: unknown option '-w'"));
    assert!(html.contains("&#60;div&#62;line 2&#60;/div&#62;"));
    assert!(html.contains("line 3"));
    assert!(!html.contains("line 4"));
}
