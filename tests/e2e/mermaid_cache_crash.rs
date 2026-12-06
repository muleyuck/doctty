use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use image::{ImageBuffer, Rgba};
use tempfile::TempDir;

#[path = "../support/fake_mmdc.rs"]
mod fake_mmdc;
use fake_mmdc::FakeMmdc;

/// Large enough that writing and syncing the cache entry takes long enough
/// to catch the process in the middle of it, and small enough to stay under
/// the 32 MiB cache limit, which would otherwise evict the entry at once.
const PADDING_BYTES: usize = 24 * 1024 * 1024;

const ATTEMPTS: usize = 10;

struct Sandbox {
    home: TempDir,
    document: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let home =
            TempDir::new().unwrap_or_else(|error| panic!("home dir should be created: {error}"));
        let document = home.path().join("diagram.md");
        std::fs::write(&document, "```mermaid\ngraph TD\n    A --> B\n```\n")
            .unwrap_or_else(|error| panic!("document should be written: {error}"));
        Self { home, document }
    }

    /// Where doctty puts its Mermaid cache for this sandbox's HOME and
    /// XDG_CACHE_HOME.
    fn cache_dir(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home.path().join("Library/Caches/doctty/mermaid")
        } else {
            self.home.path().join("xdg-cache/doctty/mermaid")
        }
    }

    fn doctty(&self, fake: &FakeMmdc) -> Command {
        let tmp = self.home.path().join("tmp");
        std::fs::create_dir_all(&tmp)
            .unwrap_or_else(|error| panic!("tmp dir should be created: {error}"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_doctty"));
        command
            .arg(&self.document)
            .env("HOME", self.home.path())
            .env("XDG_CACHE_HOME", self.home.path().join("xdg-cache"))
            .env("TMPDIR", tmp)
            .env("DOCTTY_MERMAID_CMD", fake.path())
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        command
    }
}

fn split_entries(cache_dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let Ok(read_dir) = std::fs::read_dir(cache_dir) else {
        return (Vec::new(), Vec::new());
    };
    read_dir
        .flatten()
        .map(|entry| entry.path())
        .partition(|path| path.to_string_lossy().ends_with(".tmp"))
}

/// A valid 1x1 PNG followed by padding that PNG decoders ignore.
fn padded_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    ImageBuffer::from_pixel(1, 1, Rgba([255_u8, 0_u8, 0_u8, 255_u8]))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap_or_else(|error| panic!("png should encode: {error}"));
    bytes.resize(bytes.len() + PADDING_BYTES, 0);
    bytes
}

#[test]
fn a_process_killed_while_writing_the_cache_leaves_no_entry_that_is_served() {
    let fake = FakeMmdc::new();
    fake.set_output(&padded_png());
    let expected = fake.output();
    let sandbox = Sandbox::new();
    let cache_dir = sandbox.cache_dir();

    let mut interrupted = false;
    for _ in 0..ATTEMPTS {
        let _ = std::fs::remove_dir_all(&cache_dir);
        let mut child = sandbox
            .doctty(&fake)
            .stdout(Stdio::null())
            .spawn()
            .unwrap_or_else(|error| panic!("doctty should start: {error}"));

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut killed_mid_write = false;
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            // Stop at the first file of any name, so a write that goes
            // straight to the finished name is caught half done too.
            let (temps, finished) = split_entries(&cache_dir);
            if !temps.is_empty() || !finished.is_empty() {
                let _ = child.kill();
                killed_mid_write = true;
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();

        // Whenever the kill landed, a finished entry must be complete.
        let (_, finished) = split_entries(&cache_dir);
        for path in &finished {
            let bytes = std::fs::read(path)
                .unwrap_or_else(|error| panic!("entry should be readable: {error}"));
            assert!(
                bytes == expected,
                "{} holds {} of {} bytes",
                path.display(),
                bytes.len(),
                expected.len()
            );
        }
        if killed_mid_write && finished.is_empty() {
            interrupted = true;
            break;
        }
    }
    assert!(
        interrupted,
        "doctty was never caught mid-write in {ATTEMPTS} attempts"
    );

    // The next run renders again instead of using what the killed run left.
    let runs_before = fake.runs();
    let output = sandbox
        .doctty(&fake)
        .output()
        .unwrap_or_else(|error| panic!("doctty should run: {error}"));
    assert!(output.status.success(), "doctty failed: {output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("[Mermaid rendered: 1x1]"),
        "unexpected output: {stdout}"
    );
    assert_eq!(fake.runs(), runs_before + 1);
    let (_, finished) = split_entries(&cache_dir);
    assert_eq!(finished.len(), 1);
    let bytes = std::fs::read(&finished[0])
        .unwrap_or_else(|error| panic!("entry should be readable: {error}"));
    assert!(
        bytes == expected,
        "entry holds {} of {} bytes",
        bytes.len(),
        expected.len()
    );
}
