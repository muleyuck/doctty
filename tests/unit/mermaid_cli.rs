use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use doctty::cli::Theme;
use doctty::io::mermaid_cli::MermaidCliRenderer;
use image::{ImageBuffer, Rgba};
use tempfile::TempDir;

const FAKE_MMDC: &str = include_str!("../fixtures/fake_mmdc.sh");

/// A fake `mmdc` installed in its own temporary directory. The script is
/// `tests/fixtures/fake_mmdc.sh`; the files next to it decide what it does.
struct FakeMmdc {
    dir: TempDir,
}

impl FakeMmdc {
    fn new() -> Self {
        let dir =
            TempDir::new().unwrap_or_else(|error| panic!("temp dir should be created: {error}"));
        let fake = Self { dir };
        fake.set_output_png(255);
        fake.reinstall();
        fake
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("mmdc")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Installs the script by renaming a fresh copy into place, as a package
    /// manager replacing the CLI would, with the fixed mtime npm gives files
    /// from its tarballs.
    fn reinstall(&self) {
        let staged = self.file("mmdc.staged");
        std::fs::write(&staged, FAKE_MMDC)
            .unwrap_or_else(|error| panic!("script should be written: {error}"));
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|error| panic!("script should be made executable: {error}"));
        let npm_mtime = UNIX_EPOCH + Duration::from_secs(499_162_500);
        std::fs::File::options()
            .write(true)
            .open(&staged)
            .and_then(|file| file.set_modified(npm_mtime))
            .unwrap_or_else(|error| panic!("script mtime should be set: {error}"));
        std::fs::rename(&staged, self.path())
            .unwrap_or_else(|error| panic!("script should be moved into place: {error}"));
    }

    /// Makes the fake render a 1x1 PNG with the given red channel.
    fn set_output_png(&self, red: u8) {
        let image = ImageBuffer::from_pixel(1, 1, Rgba([red, 0_u8, 0_u8, 255_u8]));
        image
            .save_with_format(self.file("output"), image::ImageFormat::Png)
            .unwrap_or_else(|error| panic!("png fixture should be written: {error}"));
    }

    fn output(&self) -> Vec<u8> {
        std::fs::read(self.file("output"))
            .unwrap_or_else(|error| panic!("output fixture should be readable: {error}"))
    }

    fn fail_with(&self, exit_code: i32, stderr: &str) {
        std::fs::write(self.file("exit_code"), exit_code.to_string())
            .unwrap_or_else(|error| panic!("exit code should be written: {error}"));
        std::fs::write(self.file("stderr"), stderr)
            .unwrap_or_else(|error| panic!("stderr should be written: {error}"));
    }

    fn recover(&self) {
        std::fs::remove_file(self.file("exit_code"))
            .unwrap_or_else(|error| panic!("exit code should be removed: {error}"));
    }

    fn runs(&self) -> u32 {
        match std::fs::read_to_string(self.file("counter")) {
            Ok(count) => count
                .parse()
                .unwrap_or_else(|error| panic!("counter should be a number: {error}")),
            Err(_) => 0,
        }
    }

    fn last_args(&self) -> Vec<String> {
        std::fs::read_to_string(self.file("args"))
            .unwrap_or_else(|error| panic!("args should be captured: {error}"))
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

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
    assert_eq!(args.len(), 10, "unexpected arguments: {args:?}");
    assert_eq!(args[0], "-i");
    assert!(args[1].ends_with("diagram.mmd"));
    assert_eq!(args[2], "-o");
    assert!(args[3].ends_with("diagram.png"));
    assert_eq!(&args[4..], ["-b", "transparent", "-t", "dark", "-s", "2"]);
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
