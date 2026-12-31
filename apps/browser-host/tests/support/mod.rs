//! What the tests of the host share.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The stand-in for the engine program. A run that builds only the tests (as the coverage run
/// does) does not build the examples, so it is built here when it is missing.
pub fn fake_engine() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let bin = PathBuf::from(env!("CARGO_BIN_EXE_xdownloader-host"));
        let profile = bin.parent().unwrap();
        let name = format!("host-fake-engine{}", std::env::consts::EXE_SUFFIX);
        let program = profile.join("examples").join(name);
        if !program.is_file() {
            let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
            let mut build = Command::new(std::env::var_os("CARGO").unwrap());
            build.args(["build", "--example", "host-fake-engine", "--manifest-path"]);
            build
                .arg(manifest)
                .arg("--target-dir")
                .arg(profile.parent().unwrap());
            if profile.ends_with("release") {
                build.arg("--release");
            }
            assert!(build.status().unwrap().success());
        }
        program
    })
    .clone()
}
