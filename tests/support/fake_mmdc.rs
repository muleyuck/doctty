//! A fake `mmdc` for tests, shared by the unit and integration test crates.
#![allow(dead_code)] // each crate uses a different subset

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use image::{ImageBuffer, Rgba};
use tempfile::TempDir;

const FAKE_MMDC: &str = include_str!("../fixtures/fake_mmdc.sh");

/// A fake `mmdc` installed in its own temporary directory. The script is
/// `tests/fixtures/fake_mmdc.sh`; the files next to it decide what it does.
pub struct FakeMmdc {
    dir: TempDir,
}

impl FakeMmdc {
    pub fn new() -> Self {
        let dir =
            TempDir::new().unwrap_or_else(|error| panic!("temp dir should be created: {error}"));
        let fake = Self { dir };
        fake.set_output_png(255);
        fake.reinstall();
        fake
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().join("mmdc")
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Installs the script by renaming a fresh copy into place, as a package
    /// manager replacing the CLI would, with the fixed mtime npm gives files
    /// from its tarballs.
    pub fn reinstall(&self) {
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
    pub fn set_output_png(&self, red: u8) {
        let image = ImageBuffer::from_pixel(1, 1, Rgba([red, 0_u8, 0_u8, 255_u8]));
        image
            .save_with_format(self.file("output"), image::ImageFormat::Png)
            .unwrap_or_else(|error| panic!("png fixture should be written: {error}"));
    }

    pub fn set_output(&self, bytes: &[u8]) {
        std::fs::write(self.file("output"), bytes)
            .unwrap_or_else(|error| panic!("output fixture should be written: {error}"));
    }

    pub fn output(&self) -> Vec<u8> {
        std::fs::read(self.file("output"))
            .unwrap_or_else(|error| panic!("output fixture should be readable: {error}"))
    }

    pub fn fail_with(&self, exit_code: i32, stderr: &str) {
        std::fs::write(self.file("exit_code"), exit_code.to_string())
            .unwrap_or_else(|error| panic!("exit code should be written: {error}"));
        std::fs::write(self.file("stderr"), stderr)
            .unwrap_or_else(|error| panic!("stderr should be written: {error}"));
    }

    pub fn recover(&self) {
        std::fs::remove_file(self.file("exit_code"))
            .unwrap_or_else(|error| panic!("exit code should be removed: {error}"));
    }

    pub fn runs(&self) -> u32 {
        match std::fs::read_to_string(self.file("counter")) {
            Ok(count) => count
                .parse()
                .unwrap_or_else(|error| panic!("counter should be a number: {error}")),
            Err(_) => 0,
        }
    }

    pub fn last_args(&self) -> Vec<String> {
        std::fs::read_to_string(self.file("args"))
            .unwrap_or_else(|error| panic!("args should be captured: {error}"))
            .lines()
            .map(str::to_owned)
            .collect()
    }
}
