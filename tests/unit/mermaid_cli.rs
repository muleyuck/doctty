use std::path::Path;
use std::time::{Duration, SystemTime};

use doctty::cli::Theme;
use doctty::io::mermaid_cli::MermaidCliRenderer;
use tempfile::TempDir;

#[path = "../support/fake_mmdc.rs"]
mod fake_mmdc;
use fake_mmdc::FakeMmdc;

fn cache_entries(cache_dir: &Path) -> Vec<std::fs::DirEntry> {
    std::fs::read_dir(cache_dir)
        .unwrap_or_else(|error| panic!("cache dir should be readable: {error}"))
        .map(|entry| entry.unwrap_or_else(|error| panic!("entry should be readable: {error}")))
        .collect()
}

fn new_cache_dir() -> TempDir {
    TempDir::new().unwrap_or_else(|error| panic!("cache dir should be created: {error}"))
}

#[test]
fn invokes_external_mermaid_command_and_reads_png_output() {
    let fake = FakeMmdc::new();

    let renderer = MermaidCliRenderer::new(fake.path());
    let output = match renderer.render_png("graph TD\n    A --> B\n", Theme::Light) {
        Ok(output) => output,
        Err(error) => panic!("render should succeed: {error}"),
    };

    assert!(!output.is_empty());
}

#[test]
fn passes_only_options_supported_by_mermaid_cli_11_and_12() {
    let fake = FakeMmdc::new();

    let renderer = MermaidCliRenderer::new(fake.path());
    let output = match renderer.render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Dark)
    {
        Ok(output) => output,
        Err(error) => panic!("render should succeed: {error}"),
    };

    assert!(!output.is_empty());
    let args = fake.last_args();
    // Paths are generated per render; every other argument must be accepted by
    // mermaid-cli 11 and 12 alike (12 removed `-w`).
    assert_eq!(args.len(), 12, "unexpected arguments: {args:?}");
    assert_eq!(args[0], "-i");
    assert!(args[1].ends_with("diagram.mmd"));
    assert_eq!(args[2], "-o");
    assert!(args[3].ends_with("diagram.png"));
    assert_eq!(&args[4..8], ["-b", "transparent", "-t", "dark"]);
    assert_eq!(args[8], "-I");
    assert_eq!(&args[10..], ["-s", "2"]);
}

#[test]
fn gives_each_diagram_its_own_svg_id() {
    let fake = FakeMmdc::new();
    fake.set_output(b"<svg></svg>");
    let cache_dir = new_cache_dir();
    let renderer = MermaidCliRenderer::with_cache_dir(fake.path(), cache_dir.path().to_path_buf());
    let svg_id = |source: &str| {
        renderer
            .render_svg_sized(source, Some(2.0), Theme::Light)
            .unwrap_or_else(|error| panic!("render should succeed: {error}"));
        let args = fake.last_args();
        let flag = args
            .iter()
            .position(|arg| arg == "-I")
            .unwrap_or_else(|| panic!("no -I in {args:?}"));
        args[flag + 1].clone()
    };

    let flowchart = svg_id("graph TD\n    A --> B\n");
    let gitgraph = svg_id("gitGraph\n    commit\n");

    // mermaid-cli names every SVG `my-svg` and scopes its styles by that id,
    // so two diagrams on one page would restyle each other.
    assert_ne!(flowchart, "my-svg");
    assert_ne!(flowchart, gitgraph);
}

#[test]
fn surfaces_stderr_when_mermaid_cli_fails() {
    let fake = FakeMmdc::new();
    fake.fail_with(7, "parse error near node A\n");

    let renderer = MermaidCliRenderer::new(fake.path());
    let error = match renderer.render_png("graph TD\n    A --> B\n", Theme::Light) {
        Ok(_) => panic!("render should fail"),
        Err(error) => error,
    };
    let message = error.to_string();

    assert!(message.contains("exit status: 7"));
    assert!(message.contains("parse error near node A"));
}

#[test]
fn reuses_cached_png_output_without_invoking_command_again() {
    let fake = FakeMmdc::new();
    let cache_dir = new_cache_dir();
    let renderer = MermaidCliRenderer::with_cache_dir(fake.path(), cache_dir.path().to_path_buf());

    renderer
        .render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Light)
        .unwrap_or_else(|error| panic!("first render should succeed: {error}"));
    renderer
        .render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Light)
        .unwrap_or_else(|error| panic!("second render should succeed: {error}"));

    assert_eq!(fake.runs(), 1);
}

#[test]
fn caches_mermaid_output_per_theme() {
    let fake = FakeMmdc::new();
    let cache_dir = new_cache_dir();
    let renderer = MermaidCliRenderer::with_cache_dir(fake.path(), cache_dir.path().to_path_buf());

    renderer
        .render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Light)
        .unwrap_or_else(|error| panic!("light render should succeed: {error}"));
    renderer
        .render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Dark)
        .unwrap_or_else(|error| panic!("dark render should succeed: {error}"));

    assert_eq!(fake.runs(), 2);
}

#[test]
fn replacing_the_mermaid_cli_at_the_same_path_invalidates_cached_output() {
    let fake = FakeMmdc::new();
    let cache_dir = new_cache_dir();
    let renderer = MermaidCliRenderer::with_cache_dir(fake.path(), cache_dir.path().to_path_buf());
    let source = "graph TD\n    A --> B\n";
    let first = renderer
        .render_png(source, Theme::Light)
        .unwrap_or_else(|error| panic!("first render should succeed: {error}"));

    fake.set_output_png(10);
    fake.reinstall();
    let second = renderer
        .render_png(source, Theme::Light)
        .unwrap_or_else(|error| panic!("render after upgrade should succeed: {error}"));
    let third = renderer
        .render_png(source, Theme::Light)
        .unwrap_or_else(|error| panic!("cached render should succeed: {error}"));

    assert_ne!(first, second);
    assert_eq!(second, fake.output());
    assert_eq!(third, fake.output());
    assert_eq!(fake.runs(), 2);
}

#[test]
fn removes_stale_temporary_files_but_keeps_ones_still_being_written() {
    let fake = FakeMmdc::new();
    let cache_dir = new_cache_dir();
    let renderer = MermaidCliRenderer::with_cache_dir(fake.path(), cache_dir.path().to_path_buf());

    // A writer that died an hour ago, and one still writing in another process.
    let stale = cache_dir.path().join(".crashed.png.1-1.tmp");
    let in_flight = cache_dir.path().join(".writing.png.2-1.tmp");
    std::fs::write(&stale, b"partial")
        .unwrap_or_else(|error| panic!("stale file should be written: {error}"));
    std::fs::write(&in_flight, b"partial")
        .unwrap_or_else(|error| panic!("in-flight file should be written: {error}"));
    let an_hour_ago = SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .and_then(|file| file.set_modified(an_hour_ago))
        .unwrap_or_else(|error| panic!("stale mtime should be set: {error}"));

    renderer
        .render_png("graph TD\n    A --> B\n", Theme::Light)
        .unwrap_or_else(|error| panic!("render should succeed: {error}"));

    assert!(!stale.exists(), "stale temporary file should be removed");
    assert!(
        in_flight.exists(),
        "a write in progress should be left alone"
    );
}

#[test]
fn failed_renders_are_not_cached() {
    let fake = FakeMmdc::new();
    let cache_dir = new_cache_dir();
    let renderer = MermaidCliRenderer::with_cache_dir(fake.path(), cache_dir.path().to_path_buf());
    let source = "graph TD\n    A --> B\n";

    fake.fail_with(7, "parse error near node A\n");
    for _ in 0..2 {
        let error = match renderer.render_png(source, Theme::Light) {
            Ok(_) => panic!("render should fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("parse error near node A"));
    }
    assert_eq!(fake.runs(), 2, "a failure should be retried, not served");
    assert!(cache_entries(cache_dir.path()).is_empty());

    fake.recover();
    let output = renderer
        .render_png(source, Theme::Light)
        .unwrap_or_else(|error| panic!("render should succeed once fixed: {error}"));
    assert_eq!(output, fake.output());
    assert_eq!(fake.runs(), 3);
}

#[test]
fn cache_stays_under_its_size_limit_and_evicts_least_recently_used_entries() {
    let fake = FakeMmdc::new();
    let cache_dir = new_cache_dir();
    let entry_size = fake.output().len() as u64;
    // Room for three entries, not four.
    let limit = entry_size * 3 + entry_size / 2;
    let renderer = MermaidCliRenderer::with_cache_dir(fake.path(), cache_dir.path().to_path_buf())
        .with_cache_limit(limit);

    // Linux file timestamps can be a few milliseconds coarse; keep each
    // render's mtime distinct so the least recently used entry is clear.
    let render = |source: &str| {
        std::thread::sleep(Duration::from_millis(20));
        renderer
            .render_png(source, Theme::Light)
            .unwrap_or_else(|error| panic!("render should succeed: {error}"));
    };
    render("graph TD\n A\n");
    render("graph TD\n B\n");
    render("graph TD\n C\n");
    // Using A again makes B the least recently used entry.
    render("graph TD\n A\n");
    assert_eq!(fake.runs(), 3);
    render("graph TD\n D\n");
    assert_eq!(fake.runs(), 4);

    let total: u64 = cache_entries(cache_dir.path())
        .iter()
        .map(|entry| {
            entry
                .metadata()
                .unwrap_or_else(|error| panic!("metadata should read: {error}"))
                .len()
        })
        .sum();
    assert!(total <= limit, "cache holds {total} bytes");

    render("graph TD\n A\n");
    assert_eq!(fake.runs(), 4, "A should still be cached");
    render("graph TD\n B\n");
    assert_eq!(fake.runs(), 5, "B should have been evicted");
}
