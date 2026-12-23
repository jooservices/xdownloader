//! Smoke tests of the program on the real workspace and on scratch copies with a violation.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

fn run(root: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xd-arch-check"))
        .arg(root)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A crate of a scratch workspace: folder, name, dependencies as (name, folder).
type Crate<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

fn scratch(tag: &str, crates: &[Crate]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("xd-cli-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let members: Vec<String> = crates
        .iter()
        .map(|(folder, ..)| format!("\"{folder}\""))
        .collect();
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        format!(
            "[workspace]\nresolver = \"3\"\nmembers = [{}]\n",
            members.join(", ")
        ),
    )
    .unwrap();
    for (folder, name, deps) in crates {
        let lines: String = deps
            .iter()
            .map(|(n, f)| format!("{n} = {{ path = \"{}\" }}\n", relative(folder, f)))
            .collect();
        fs::create_dir_all(root.join(folder).join("src")).unwrap();
        fs::write(root.join(folder).join("src/lib.rs"), "").unwrap();
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n{lines}"
        );
        fs::write(root.join(folder).join("Cargo.toml"), manifest).unwrap();
    }
    root
}

fn relative(from: &str, to: &str) -> String {
    format!("{}{to}", "../".repeat(from.split('/').count()))
}

#[test]
fn test_real_workspace_passes_in_ten_seconds_ac3() {
    let start = Instant::now();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = run(&root);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert_eq!(stdout(&output), "arch-check: ok\n");
    assert!(start.elapsed().as_secs() < 10);
}

#[test]
fn test_module_using_module_fails_ac1() {
    let root = scratch(
        "ac1",
        &[
            (
                "engine/sources/http",
                "http",
                &[("wan", "engine/lanes/wan")],
            ),
            ("engine/lanes/wan", "wan", &[]),
        ],
    );
    let output = run(&root);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        "sources/http -> lanes/wan: a module must not use a module\n"
    );
}

#[test]
fn test_kit_using_module_fails_ac2() {
    let root = scratch(
        "ac2",
        &[
            (
                "engine/kits/api-kit",
                "api-kit",
                &[("library", "engine/features/library")],
            ),
            ("engine/features/library", "library", &[]),
        ],
    );
    let output = run(&root);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("kits/api-kit -> features/library"));
}

#[test]
fn test_torrent_in_the_core_fails_and_names_the_line() {
    let root = scratch(
        "names",
        &[
            ("engine/core", "core", &[]),
            ("engine/sources/torrent", "torrent", &[]),
        ],
    );
    fs::write(
        root.join("engine/core/src/control.rs"),
        "\nfn start_torrent() {}\n",
    )
    .unwrap();
    let output = run(&root);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "src/control.rs:2 torrent\n");
}

#[test]
fn test_torrent_in_a_comment_of_the_core_passes_ac2() {
    let root = scratch(
        "comment",
        &[
            ("engine/core", "core", &[]),
            ("engine/sources/torrent", "torrent", &[]),
        ],
    );
    fs::write(root.join("engine/core/src/control.rs"), "// torrent\n").unwrap();
    assert_eq!(run(&root).status.code(), Some(0));
}

#[test]
fn test_missing_root_is_an_error() {
    let output = run(Path::new("/no/such/root"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("arch-check: "));
}
