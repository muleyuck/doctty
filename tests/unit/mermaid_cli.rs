use doctty::cli::Theme;
use doctty::io::mermaid_cli::MermaidCliRenderer;
use image::{ImageBuffer, Rgba};
use tempfile::TempDir;

#[test]
fn invokes_external_mermaid_command_and_reads_png_output() {
    let dir = match TempDir::new() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir should be created: {error}"),
    };
    let png_path = dir.path().join("pixel.png");
    let image = ImageBuffer::from_pixel(1, 1, Rgba([255_u8, 0_u8, 0_u8, 255_u8]));
    if let Err(error) = image.save(&png_path) {
        panic!("png fixture should be written: {error}");
    }

    let script = dir.path().join("fake-mmdc.sh");
    let content = format!(
        r#"#!/bin/sh
set -eu
out=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -i|-o|-b|-w|-H|-s|-c|-C|-p)
      [ "$1" = "-o" ] && out="$2"
      shift 2
      ;;
    *) shift ;;
  esac
done
cp "{}" "$out"
"#,
        png_path.display()
    );
    if let Err(error) = std::fs::write(&script, content) {
        panic!("script should be written: {error}");
    }
    let status = std::process::Command::new("chmod")
        .arg("+x")
        .arg(&script)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("chmod failed: {status}"),
        Err(error) => panic!("chmod failed to start: {error}"),
    }

    let renderer = MermaidCliRenderer::new(script);
    let output = match renderer.render_png("graph TD\n    A --> B\n", Theme::Light) {
        Ok(output) => output,
        Err(error) => panic!("render should succeed: {error}"),
    };

    assert!(!output.is_empty());
}

#[test]
fn passes_only_options_supported_by_mermaid_cli_11_and_12() {
    let dir = match TempDir::new() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir should be created: {error}"),
    };
    let png_path = dir.path().join("pixel.png");
    let args_path = dir.path().join("args.txt");
    let image = ImageBuffer::from_pixel(1, 1, Rgba([255_u8, 0_u8, 0_u8, 255_u8]));
    if let Err(error) = image.save(&png_path) {
        panic!("png fixture should be written: {error}");
    }

    let script = dir.path().join("fake-mmdc.sh");
    let content = format!(
        r#"#!/bin/sh
set -eu
out=""
args_file="{}"
printf "%s\n" "$@" > "$args_file"
while [ "$#" -gt 0 ]; do
  case "$1" in
    -i|-o|-b|-w|-H|-s|-c|-C|-p)
      [ "$1" = "-o" ] && out="$2"
      shift 2
      ;;
    *) shift ;;
  esac
done
cp "{}" "$out"
"#,
        args_path.display(),
        png_path.display()
    );
    if let Err(error) = std::fs::write(&script, content) {
        panic!("script should be written: {error}");
    }
    let status = std::process::Command::new("chmod")
        .arg("+x")
        .arg(&script)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("chmod failed: {status}"),
        Err(error) => panic!("chmod failed to start: {error}"),
    }

    let renderer = MermaidCliRenderer::new(script);
    let output = match renderer.render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Dark)
    {
        Ok(output) => output,
        Err(error) => panic!("render should succeed: {error}"),
    };

    assert!(!output.is_empty());
    let args = std::fs::read_to_string(args_path)
        .unwrap_or_else(|error| panic!("args should be captured: {error}"));
    let args = args.lines().collect::<Vec<_>>();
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
    let dir = match TempDir::new() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir should be created: {error}"),
    };
    let script = dir.path().join("fake-mmdc.sh");
    let content = r#"#!/bin/sh
set -eu
echo "parse error near node A" >&2
exit 7
"#;
    if let Err(error) = std::fs::write(&script, content) {
        panic!("script should be written: {error}");
    }
    let status = std::process::Command::new("chmod")
        .arg("+x")
        .arg(&script)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("chmod failed: {status}"),
        Err(error) => panic!("chmod failed to start: {error}"),
    }

    let renderer = MermaidCliRenderer::new(script);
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
    let dir = TempDir::new().unwrap_or_else(|error| panic!("temp dir should be created: {error}"));
    let cache_dir =
        TempDir::new().unwrap_or_else(|error| panic!("cache dir should be created: {error}"));
    let png_path = dir.path().join("pixel.png");
    let counter_path = dir.path().join("counter.txt");
    let image = ImageBuffer::from_pixel(1, 1, Rgba([255_u8, 0_u8, 0_u8, 255_u8]));
    image
        .save(&png_path)
        .unwrap_or_else(|error| panic!("png fixture should be written: {error}"));

    let script = dir.path().join("fake-mmdc.sh");
    let content = format!(
        r#"#!/bin/sh
set -eu
out=""
counter_file="{}"
count=0
if [ -f "$counter_file" ]; then
  count=$(cat "$counter_file")
fi
count=$((count + 1))
printf "%s" "$count" > "$counter_file"
while [ "$#" -gt 0 ]; do
  case "$1" in
    -i|-o|-b|-w|-H|-s|-c|-C|-p)
      [ "$1" = "-o" ] && out="$2"
      shift 2
      ;;
    *) shift ;;
  esac
done
cp "{}" "$out"
"#,
        counter_path.display(),
        png_path.display()
    );
    std::fs::write(&script, content)
        .unwrap_or_else(|error| panic!("script should be written: {error}"));
    let status = std::process::Command::new("chmod")
        .arg("+x")
        .arg(&script)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("chmod failed: {status}"),
        Err(error) => panic!("chmod failed to start: {error}"),
    }

    let renderer = MermaidCliRenderer::with_cache_dir(script, cache_dir.path().to_path_buf());

    renderer
        .render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Light)
        .unwrap_or_else(|error| panic!("first render should succeed: {error}"));
    renderer
        .render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Light)
        .unwrap_or_else(|error| panic!("second render should succeed: {error}"));

    let count = std::fs::read_to_string(counter_path)
        .unwrap_or_else(|error| panic!("counter should be readable: {error}"));
    assert_eq!(count, "1");
}

#[test]
fn caches_mermaid_output_per_theme() {
    let dir = TempDir::new().unwrap_or_else(|error| panic!("temp dir should be created: {error}"));
    let cache_dir =
        TempDir::new().unwrap_or_else(|error| panic!("cache dir should be created: {error}"));
    let png_path = dir.path().join("pixel.png");
    let counter_path = dir.path().join("counter.txt");
    let image = ImageBuffer::from_pixel(1, 1, Rgba([255_u8, 0_u8, 0_u8, 255_u8]));
    image
        .save(&png_path)
        .unwrap_or_else(|error| panic!("png fixture should be written: {error}"));

    let script = dir.path().join("fake-mmdc.sh");
    let content = format!(
        r#"#!/bin/sh
set -eu
out=""
counter_file="{}"
count=0
if [ -f "$counter_file" ]; then
  count=$(cat "$counter_file")
fi
count=$((count + 1))
printf "%s" "$count" > "$counter_file"
while [ "$#" -gt 0 ]; do
  case "$1" in
    -i|-o|-b|-w|-H|-s|-t|-c|-C|-p)
      [ "$1" = "-o" ] && out="$2"
      shift 2
      ;;
    *) shift ;;
  esac
done
cp "{}" "$out"
"#,
        counter_path.display(),
        png_path.display()
    );
    std::fs::write(&script, content)
        .unwrap_or_else(|error| panic!("script should be written: {error}"));
    let status = std::process::Command::new("chmod")
        .arg("+x")
        .arg(&script)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("chmod failed: {status}"),
        Err(error) => panic!("chmod failed to start: {error}"),
    }

    let renderer = MermaidCliRenderer::with_cache_dir(script, cache_dir.path().to_path_buf());

    renderer
        .render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Light)
        .unwrap_or_else(|error| panic!("light render should succeed: {error}"));
    renderer
        .render_png_sized("graph TD\n    A --> B\n", Some(2.0), Theme::Dark)
        .unwrap_or_else(|error| panic!("dark render should succeed: {error}"));

    let count = std::fs::read_to_string(counter_path)
        .unwrap_or_else(|error| panic!("counter should be readable: {error}"));
    assert_eq!(count, "2");
}

/// Writes an executable fake `mmdc` that copies `fixture` to the `-o` path and
/// counts its runs in `counter`. The script is written to a sibling file and
/// renamed into place, as a package manager replacing the CLI would, with the
/// fixed mtime npm gives files from its tarballs.
fn write_counting_fake_mmdc(
    script: &std::path::Path,
    fixture: &std::path::Path,
    counter: &std::path::Path,
) {
    let content = format!(
        r#"#!/bin/sh
set -eu
out=""
counter_file="{}"
count=0
if [ -f "$counter_file" ]; then
  count=$(cat "$counter_file")
fi
count=$((count + 1))
printf "%s" "$count" > "$counter_file"
while [ "$#" -gt 0 ]; do
  case "$1" in
    -i|-o|-b|-w|-H|-s|-t|-c|-C|-p)
      [ "$1" = "-o" ] && out="$2"
      shift 2
      ;;
    *) shift ;;
  esac
done
cp "{}" "$out"
"#,
        counter.display(),
        fixture.display()
    );
    let staged = script.with_extension("staged");
    std::fs::write(&staged, content)
        .unwrap_or_else(|error| panic!("script should be written: {error}"));
    let status = std::process::Command::new("chmod")
        .arg("+x")
        .arg(&staged)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("chmod failed: {status}"),
        Err(error) => panic!("chmod failed to start: {error}"),
    }
    let npm_mtime = std::time::UNIX_EPOCH + std::time::Duration::from_secs(499_162_500);
    std::fs::File::options()
        .write(true)
        .open(&staged)
        .and_then(|file| file.set_modified(npm_mtime))
        .unwrap_or_else(|error| panic!("script mtime should be set: {error}"));
    std::fs::rename(&staged, script)
        .unwrap_or_else(|error| panic!("script should be moved into place: {error}"));
}

fn write_png_fixture(path: &std::path::Path, red: u8) {
    let image = ImageBuffer::from_pixel(1, 1, Rgba([red, 0_u8, 0_u8, 255_u8]));
    image
        .save(path)
        .unwrap_or_else(|error| panic!("png fixture should be written: {error}"));
}

fn read_count(counter: &std::path::Path) -> String {
    std::fs::read_to_string(counter)
        .unwrap_or_else(|error| panic!("counter should be readable: {error}"))
}

fn cache_entries(cache_dir: &std::path::Path) -> Vec<std::fs::DirEntry> {
    std::fs::read_dir(cache_dir)
        .unwrap_or_else(|error| panic!("cache dir should be readable: {error}"))
        .map(|entry| entry.unwrap_or_else(|error| panic!("entry should be readable: {error}")))
        .collect()
}

#[test]
fn replacing_the_mermaid_cli_at_the_same_path_invalidates_cached_output() {
    let dir = TempDir::new().unwrap_or_else(|error| panic!("temp dir should be created: {error}"));
    let cache_dir =
        TempDir::new().unwrap_or_else(|error| panic!("cache dir should be created: {error}"));
    let old_png = dir.path().join("old.png");
    let new_png = dir.path().join("new.png");
    write_png_fixture(&old_png, 255);
    write_png_fixture(&new_png, 10);
    let counter = dir.path().join("counter.txt");
    let script = dir.path().join("mmdc");

    write_counting_fake_mmdc(&script, &old_png, &counter);
    let renderer = MermaidCliRenderer::with_cache_dir(&script, cache_dir.path().to_path_buf());
    let source = "graph TD\n    A --> B\n";
    let first = renderer
        .render_png(source, Theme::Light)
        .unwrap_or_else(|error| panic!("first render should succeed: {error}"));

    write_counting_fake_mmdc(&script, &new_png, &counter);
    let second = renderer
        .render_png(source, Theme::Light)
        .unwrap_or_else(|error| panic!("render after upgrade should succeed: {error}"));
    let third = renderer
        .render_png(source, Theme::Light)
        .unwrap_or_else(|error| panic!("cached render should succeed: {error}"));

    let new_bytes =
        std::fs::read(&new_png).unwrap_or_else(|error| panic!("fixture should read: {error}"));
    assert_ne!(first, second);
    assert_eq!(second, new_bytes);
    assert_eq!(third, new_bytes);
    assert_eq!(read_count(&counter), "2");
}

#[test]
fn leftover_partial_cache_writes_are_never_served_and_get_removed() {
    let dir = TempDir::new().unwrap_or_else(|error| panic!("temp dir should be created: {error}"));
    let cache_dir =
        TempDir::new().unwrap_or_else(|error| panic!("cache dir should be created: {error}"));
    let png = dir.path().join("pixel.png");
    write_png_fixture(&png, 255);
    let counter = dir.path().join("counter.txt");
    let script = dir.path().join("mmdc");
    write_counting_fake_mmdc(&script, &png, &counter);
    let renderer = MermaidCliRenderer::with_cache_dir(&script, cache_dir.path().to_path_buf());

    // A first render shows how a finished entry is named.
    let expected = renderer
        .render_png("graph TD\n    A --> B\n", Theme::Light)
        .unwrap_or_else(|error| panic!("first render should succeed: {error}"));
    let entries = cache_entries(cache_dir.path());
    assert_eq!(entries.len(), 1, "only the finished entry should remain");

    // A writer that died mid-write leaves a truncated, old temporary file.
    let stale = cache_dir.path().join(".crashed.png.1-1.tmp");
    std::fs::write(&stale, &expected[..expected.len() / 2])
        .unwrap_or_else(|error| panic!("stale file should be written: {error}"));
    let an_hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .and_then(|file| file.set_modified(an_hour_ago))
        .unwrap_or_else(|error| panic!("stale mtime should be set: {error}"));

    let other = renderer
        .render_png("graph TD\n    C --> D\n", Theme::Light)
        .unwrap_or_else(|error| panic!("second render should succeed: {error}"));

    assert_eq!(other, expected);
    assert!(!stale.exists(), "stale temporary file should be removed");
    for entry in cache_entries(cache_dir.path()) {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".tmp"), "unexpected temporary file {name}");
    }
}

#[test]
fn cache_stays_under_its_size_limit_and_evicts_least_recently_used_entries() {
    let dir = TempDir::new().unwrap_or_else(|error| panic!("temp dir should be created: {error}"));
    let cache_dir =
        TempDir::new().unwrap_or_else(|error| panic!("cache dir should be created: {error}"));
    let png = dir.path().join("pixel.png");
    write_png_fixture(&png, 255);
    let entry_size = std::fs::metadata(&png)
        .unwrap_or_else(|error| panic!("fixture metadata should read: {error}"))
        .len();
    let counter = dir.path().join("counter.txt");
    let script = dir.path().join("mmdc");
    write_counting_fake_mmdc(&script, &png, &counter);
    // Room for three entries, not four.
    let renderer = MermaidCliRenderer::with_cache_dir(&script, cache_dir.path().to_path_buf())
        .with_cache_limit(entry_size * 3 + entry_size / 2);

    // Linux file timestamps can be a few milliseconds coarse; keep each
    // render's mtime distinct so the least recently used entry is clear.
    let render = |source: &str| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        renderer
            .render_png(source, Theme::Light)
            .unwrap_or_else(|error| panic!("render should succeed: {error}"));
    };
    render("graph TD\n A\n");
    render("graph TD\n B\n");
    render("graph TD\n C\n");
    // Using A again makes B the least recently used entry.
    render("graph TD\n A\n");
    assert_eq!(read_count(&counter), "3");
    render("graph TD\n D\n");
    assert_eq!(read_count(&counter), "4");

    let total: u64 = cache_entries(cache_dir.path())
        .iter()
        .map(|entry| {
            entry
                .metadata()
                .unwrap_or_else(|error| panic!("metadata should read: {error}"))
                .len()
        })
        .sum();
    assert!(
        total <= entry_size * 3 + entry_size / 2,
        "cache holds {total} bytes"
    );

    render("graph TD\n A\n");
    assert_eq!(read_count(&counter), "4", "A should still be cached");
    render("graph TD\n B\n");
    assert_eq!(read_count(&counter), "5", "B should have been evicted");
}
