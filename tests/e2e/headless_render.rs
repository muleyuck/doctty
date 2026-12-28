use assert_cmd::Command;
use predicates::str::contains;
use tempfile::Builder;

#[test]
fn prints_rendered_document_when_stdout_is_not_a_tty() {
    let file = match Builder::new().suffix(".md").tempfile() {
        Ok(file) => file,
        Err(error) => panic!("temp file should be created: {error}"),
    };
    if let Err(error) = std::fs::write(
        file.path(),
        "# Title\n\nParagraph text.\n\n```mermaid\ngraph TD\n    A --> B\n```\n",
    ) {
        panic!("fixture should be written: {error}");
    }

    let mut command = match Command::cargo_bin("doctty") {
        Ok(command) => command,
        Err(error) => panic!("binary should build: {error}"),
    };

    command
        .arg(file.path())
        .assert()
        .success()
        .stdout(contains("Title"))
        .stdout(contains("Paragraph text."))
        .stdout(contains("[Mermaid"));
}

#[test]
fn prints_disabled_mermaid_placeholder_when_flag_is_set() {
    let file = match Builder::new().suffix(".md").tempfile() {
        Ok(file) => file,
        Err(error) => panic!("temp file should be created: {error}"),
    };
    if let Err(error) = std::fs::write(file.path(), "```mermaid\ngraph TD\n    A --> B\n```\n") {
        panic!("fixture should be written: {error}");
    }

    let mut command = match Command::cargo_bin("doctty") {
        Ok(command) => command,
        Err(error) => panic!("binary should build: {error}"),
    };

    command
        .arg(file.path())
        .arg("--no-mermaid")
        .assert()
        .success()
        .stdout(contains("[Mermaid disabled]"));
}

#[test]
fn prints_emoji_for_shortcodes_and_keeps_unknown_ones() {
    let mut command = match Command::cargo_bin("doctty") {
        Ok(command) => command,
        Err(error) => panic!("binary should build: {error}"),
    };

    command
        .arg("-")
        .write_stdin(
            "Ship it :rocket: :+1: at 10:30 :not-an-emoji:\n\nSee ![before :smile: after](x.png)\n",
        )
        .assert()
        .success()
        .stdout(contains("Ship it 🚀 👍 at 10:30 :not-an-emoji:"))
        .stdout(contains("before :smile: after"));
}

#[test]
fn prints_a_file_that_is_not_markdown_unchanged() -> Result<(), Box<dyn std::error::Error>> {
    let source = "[tools]\na = 1\n# comment\n\n\n\"b\" = \":smile:\"\n<!-- c -->";
    for suffix in [".toml", ".txt", ".html", ".gitignore"] {
        let file = Builder::new().suffix(suffix).tempfile()?;
        std::fs::write(file.path(), source)?;
        Command::cargo_bin("doctty")?
            .arg(file.path())
            .assert()
            .success()
            .stdout(source);
    }
    Ok(())
}

#[test]
fn the_target_of_a_symlink_decides_how_it_is_printed() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("notes.txt");
    let link = dir.path().join("notes.md");
    std::fs::write(&target, "a\n# b\n")?;
    std::os::unix::fs::symlink(&target, &link)?;
    Command::cargo_bin("doctty")?
        .arg(&link)
        .assert()
        .success()
        .stdout("a\n# b\n");
    Ok(())
}
