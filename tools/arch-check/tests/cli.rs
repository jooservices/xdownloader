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
fn test_real_workspace_passes_ac3() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = run(&root);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert_eq!(stdout(&output), "arch-check: ok\n");
}

/// XDWL-88 AC3 promises "less than ten seconds"; a busy machine cannot prove it, so the duration
/// is measured here and the behaviour is asserted above.
#[test]
#[ignore = "wall-clock benchmark; run manually on a dedicated idle host"]
fn benchmark_real_workspace_passes_in_ten_seconds_ac3() {
    let start = Instant::now();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = run(&root);
    let took = start.elapsed();
    println!("arch-check took {took:?}");
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert!(took.as_secs() < 10, "{took:?}");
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

fn run_in(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xd-arch-check"))
        .current_dir(dir)
        .output()
        .unwrap()
}

fn run_with_path(root: &Path, path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xd-arch-check"))
        .arg(root)
        .env("PATH", path)
        .output()
        .unwrap()
}

fn append(root: &Path, folder: &str, text: &str) {
    let manifest = root.join(folder).join("Cargo.toml");
    let old = fs::read_to_string(&manifest).unwrap();
    fs::write(manifest, format!("{old}{text}")).unwrap();
}

#[test]
fn test_without_an_argument_the_current_folder_is_checked() {
    let root = scratch("default", &[("engine/core", "core", &[])]);
    let output = run_in(&root);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "arch-check: ok\n");
}

#[test]
fn test_crate_in_an_unknown_folder_is_reported() {
    let root = scratch("unknown", &[("misc/odd", "odd", &[])]);
    let output = run(&root);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "misc/odd: unknown folder\n");
}

#[test]
fn test_every_folder_has_its_layer_and_test_kit_is_allowed_for_dev_only() {
    let root = scratch(
        "layers",
        &[
            ("engine/core", "core", &[]),
            ("engine/kits/test-kit", "test-kit", &[]),
            ("engine/kits/api-kit", "api-kit", &[]),
            (
                "engine/kits/net-kit",
                "net-kit",
                &[("test-kit", "engine/kits/test-kit")],
            ),
            (
                "engine/kits/store-kit",
                "store-kit",
                &[("core", "engine/core")],
            ),
            ("engine/platform/files", "files", &[]),
            ("engine/sources/http", "http", &[]),
            ("engine/lanes/direct", "direct-lane", &[]),
            ("engine/steps/scan", "scan", &[]),
            ("engine/features/search", "search", &[]),
            ("engine/plugin-host", "plugin-host", &[]),
            (
                "engine/runtime",
                "runtime",
                &[("http", "engine/sources/http")],
            ),
            ("apps/daemon", "daemon", &[("runtime", "engine/runtime")]),
            ("apps/cli", "cli", &[]),
        ],
    );
    let dev = "\n[dev-dependencies]\ntest-kit = { path = \"../kits/test-kit\" }\napi-kit = { path = \"../kits/api-kit\" }\n";
    append(&root, "engine/core", dev);
    let output = run(&root);
    assert_eq!(output.status.code(), Some(1));
    let mut lines: Vec<String> = stdout(&output).lines().map(str::to_string).collect();
    lines.sort();
    assert_eq!(
        lines,
        [
            "core -> kits/api-kit: a core must not use a kit",
            "kits/net-kit -> kits/test-kit: a kit must not use a kit",
        ]
    );
}

#[test]
fn test_cargo_that_cannot_run_is_reported() {
    let root = scratch("nocargo", &[("engine/core", "core", &[])]);
    let empty = root.join("empty-path");
    fs::create_dir_all(&empty).unwrap();
    let output = run_with_path(&root, &empty);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("arch-check: cannot run cargo"));
}

#[test]
fn test_cargo_that_fails_is_reported() {
    let root = scratch("nomanifest", &[]);
    fs::remove_file(root.join("Cargo.toml")).unwrap();
    let output = run(&root);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("metadata failed"));
}

#[cfg(unix)]
#[test]
fn test_cargo_that_prints_no_json_is_reported() {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch("badjson", &[("engine/core", "core", &[])]);
    let bin = root.join("fake-bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("cargo");
    fs::write(&script, "#!/bin/sh\necho nope\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let output = run_with_path(&root, &bin);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("arch-check: bad metadata"));
}

/// One core file with every kind of text the reader skips; only three lines count.
const READER: &str = r####"// torrent
/// torrent
/* a /* torrent */
torrent */ fn a() {}
let s = "torrent \" torrent"; let b = b"torrent"; let c = c"torrent";
let d = r"torrent"; let e = r#"a "torrent" b"#; let f = br#"torrent"#; let g = cr"torrent";
let h = r##"x "# torrent
"##;
let i = 'x'; let j = '\''; let k = b'z'; let l = '\n';
let n = 0xff + 1_000u64 + 1e5; let m = a / b * c;
let r#torrent = 1; let brr = r + c;
fn f<'torrent>(a: &'torrent str) {}
fn start_torrent() {}
"####;

#[test]
fn test_reader_skips_comments_text_and_numbers_in_the_core() {
    let root = scratch(
        "reader",
        &[
            ("engine/core", "core", &[]),
            ("engine/sources/torrent", "torrent", &[]),
        ],
    );
    fs::create_dir_all(root.join("engine/core/src/deep")).unwrap();
    fs::write(root.join("engine/sources/readme.txt"), "x").unwrap();
    fs::write(root.join("engine/core/src/notes.txt"), "torrent").unwrap();
    fs::write(root.join("engine/core/src/deep/reader.rs"), READER).unwrap();
    for (file, text) in [
        ("block.rs", "/* torrent"),
        ("line.rs", "// torrent"),
        ("inner.rs", "/* a / b * c */ fn a() {}"),
        ("string.rs", "let a = \"torrent"),
        ("raw.rs", "let a = r#\"torrent"),
        ("quote.rs", "let a = '\\"),
    ] {
        fs::write(root.join("engine/core/src").join(file), text).unwrap();
    }
    let output = run(&root);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        "src/deep/reader.rs:11 torrent\nsrc/deep/reader.rs:12 torrent\nsrc/deep/reader.rs:13 torrent\n"
    );
}
