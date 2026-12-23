//! Checks the dependency rules between the crates of the workspace (E0.2).
//!
//! It reads `cargo metadata`, gives every crate a layer by its folder, compares every
//! dependency between own crates with the table and checks that the core holds no module name.

mod names;

use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Core,
    Kit,
    Platform,
    Module,
    Runtime,
    Daemon,
    Client,
    Tool,
}

impl Layer {
    fn noun(self) -> &'static str {
        match self {
            Layer::Core => "core",
            Layer::Kit => "kit",
            Layer::Platform => "platform crate",
            Layer::Module => "module",
            Layer::Runtime => "runtime",
            Layer::Daemon => "daemon",
            Layer::Client => "client",
            Layer::Tool => "tool",
        }
    }
}

/// The layer of a crate from the path of its manifest (relative to the workspace root).
/// `None` is a crate in an unknown folder.
pub fn layer(manifest: &Path) -> Option<Layer> {
    let mut parts: Vec<&str> = manifest
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    if parts.last() == Some(&"Cargo.toml") {
        parts.pop();
    }
    match parts.as_slice() {
        ["engine", "core"] => Some(Layer::Core),
        ["engine", "kits", _] => Some(Layer::Kit),
        ["engine", "platform", _] => Some(Layer::Platform),
        ["engine", "sources" | "lanes" | "steps" | "features", _] | ["engine", "plugin-host"] => {
            Some(Layer::Module)
        }
        ["engine", "runtime"] => Some(Layer::Runtime),
        ["apps", "daemon"] => Some(Layer::Daemon),
        ["apps", _] => Some(Layer::Client),
        ["tools", _] => Some(Layer::Tool),
        _ => None,
    }
}

/// May a crate of layer `from` use a crate of layer `to`?
pub fn allowed(from: Layer, to: Layer) -> bool {
    match from {
        Layer::Core | Layer::Client | Layer::Tool => false,
        Layer::Kit | Layer::Platform => to == Layer::Core,
        Layer::Module => matches!(to, Layer::Core | Layer::Kit | Layer::Platform),
        Layer::Runtime => matches!(
            to,
            Layer::Core | Layer::Kit | Layer::Platform | Layer::Module
        ),
        Layer::Daemon => to == Layer::Runtime,
    }
}

/// A path as text with `/` as separator on every OS: the one place where paths are printed.
fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// An own crate of the workspace.
struct Member {
    name: String,
    /// Folder relative to the root, with `/` as separator.
    folder: String,
    layer: Option<Layer>,
}

impl Member {
    /// The name that is printed: `sources/http` for `engine/sources/http`.
    fn shown(&self) -> &str {
        self.folder.strip_prefix("engine/").unwrap_or(&self.folder)
    }

    fn is_test_kit(&self) -> bool {
        self.folder == "engine/kits/test-kit"
    }
}

fn members(metadata: &Value, root: &Path) -> Vec<Member> {
    let packages = metadata["packages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    packages
        .iter()
        .map(|package| {
            let manifest = Path::new(package["manifest_path"].as_str().unwrap_or_default());
            let relative = manifest.strip_prefix(root).unwrap_or(manifest);
            let folder = relative.parent().unwrap_or(relative);
            Member {
                name: package["name"].as_str().unwrap_or_default().to_string(),
                folder: slashed(folder),
                layer: layer(relative),
            }
        })
        .collect()
}

/// Every broken rule found in the output of `cargo metadata --no-deps`.
pub fn violations(metadata: &Value, root: &Path) -> Vec<String> {
    let members = members(metadata, root);
    let packages = metadata["packages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let mut report = Vec::new();
    for (member, package) in members.iter().zip(packages) {
        let Some(from) = member.layer else {
            report.push(format!("{}: unknown folder", member.folder));
            continue;
        };
        let dependencies = package["dependencies"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        for dependency in dependencies {
            let dev = dependency["kind"].as_str() == Some("dev");
            let target = members
                .iter()
                .find(|m| Some(m.name.as_str()) == dependency["name"].as_str());
            if let Some(message) = broken(member, from, target, dev) {
                report.push(message);
            }
        }
    }
    report
}

fn broken(member: &Member, from: Layer, target: Option<&Member>, dev: bool) -> Option<String> {
    let target = target?;
    let to = target.layer?;
    if allowed(from, to) || (dev && target.is_test_kit()) {
        return None;
    }
    Some(format!(
        "{} -> {}: a {} must not use a {}",
        member.shown(),
        target.shown(),
        from.noun(),
        to.noun()
    ))
}

/// The output of `cargo metadata` for the workspace in `root`, run with the program `cargo`.
fn cargo_metadata(cargo: &str, root: &Path) -> Result<Value, String> {
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(root.join("Cargo.toml"))
        .output()
        .map_err(|error| format!("cannot run {cargo}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{cargo} metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| format!("bad metadata: {error}"))
}

/// All lines to print; empty when every rule holds.
fn check(cargo: &str, root: &Path) -> Result<Vec<String>, String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("{}: {error}", root.display()))?;
    let mut report = violations(&cargo_metadata(cargo, &root)?, &root);
    report.extend(names::check_core(&root));
    Ok(report)
}

fn main() -> ExitCode {
    let root = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    match check("cargo", &root) {
        Ok(report) if report.is_empty() => {
            println!("arch-check: ok");
            ExitCode::SUCCESS
        }
        Ok(report) => {
            report.iter().for_each(|line| println!("{line}"));
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("arch-check: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ALL: [Layer; 8] = [
        Layer::Core,
        Layer::Kit,
        Layer::Platform,
        Layer::Module,
        Layer::Runtime,
        Layer::Daemon,
        Layer::Client,
        Layer::Tool,
    ];

    fn of(path: &str) -> Option<Layer> {
        layer(Path::new(path))
    }

    #[test]
    fn test_layers_by_folder() {
        let cases = [
            ("engine/core/Cargo.toml", Layer::Core),
            ("engine/kits/api-kit/Cargo.toml", Layer::Kit),
            ("engine/platform/files/Cargo.toml", Layer::Platform),
            ("engine/sources/http/Cargo.toml", Layer::Module),
            ("engine/lanes/wan/Cargo.toml", Layer::Module),
            ("engine/steps/scan/Cargo.toml", Layer::Module),
            ("engine/features/library/Cargo.toml", Layer::Module),
            ("engine/plugin-host/Cargo.toml", Layer::Module),
            ("engine/runtime/Cargo.toml", Layer::Runtime),
            ("apps/daemon/Cargo.toml", Layer::Daemon),
            ("apps/cli/Cargo.toml", Layer::Client),
            ("tools/arch-check/Cargo.toml", Layer::Tool),
            ("engine/core", Layer::Core),
        ];
        for (path, expected) in cases {
            assert_eq!(of(path), Some(expected), "{path}");
        }
    }

    #[test]
    fn test_unknown_folders_have_no_layer() {
        for path in [
            "Cargo.toml",
            "engine/Cargo.toml",
            "engine/other/x/Cargo.toml",
            "engine/core/x/Cargo.toml",
            "web/x/Cargo.toml",
            "/../Cargo.toml",
        ] {
            assert_eq!(of(path), None, "{path}");
        }
    }

    #[test]
    fn test_table_of_allowed_directions() {
        use Layer::*;
        let table: [(Layer, &[Layer]); 8] = [
            (Core, &[]),
            (Kit, &[Core]),
            (Platform, &[Core]),
            (Module, &[Core, Kit, Platform]),
            (Runtime, &[Core, Kit, Platform, Module]),
            (Daemon, &[Runtime]),
            (Client, &[]),
            (Tool, &[]),
        ];
        for (from, list) in table {
            for to in ALL {
                assert_eq!(allowed(from, to), list.contains(&to), "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn test_paths_are_printed_with_forward_slashes() {
        assert_eq!(slashed(Path::new("src\\deep\\a.rs")), "src/deep/a.rs");
        assert_eq!(slashed(Path::new("src/a.rs")), "src/a.rs");
    }

    #[test]
    fn test_every_layer_has_a_noun() {
        let nouns: Vec<&str> = ALL.iter().map(|l| l.noun()).collect();
        assert_eq!(
            nouns,
            [
                "core",
                "kit",
                "platform crate",
                "module",
                "runtime",
                "daemon",
                "client",
                "tool"
            ]
        );
    }

    fn package(name: &str, folder: &str, deps: &[(&str, Option<&str>)]) -> Value {
        let deps: Vec<Value> = deps
            .iter()
            .map(|(n, kind)| json!({"name": n, "kind": kind}))
            .collect();
        json!({"name": name, "manifest_path": format!("/w/{folder}/Cargo.toml"), "dependencies": deps})
    }

    fn found(packages: Vec<Value>) -> Vec<String> {
        violations(&json!({ "packages": packages }), Path::new("/w"))
    }

    #[test]
    fn test_module_using_module_names_both_ac1() {
        let report = found(vec![
            package("http", "engine/sources/http", &[("wan", None)]),
            package("wan", "engine/lanes/wan", &[]),
        ]);
        assert_eq!(
            report,
            ["sources/http -> lanes/wan: a module must not use a module"]
        );
    }

    #[test]
    fn test_kit_using_module_fails_ac2() {
        let report = found(vec![
            package("api", "engine/kits/api-kit", &[("lib", None)]),
            package("lib", "engine/features/library", &[]),
        ]);
        assert_eq!(
            report,
            ["kits/api-kit -> features/library: a kit must not use a module"]
        );
    }

    #[test]
    fn test_client_using_runtime_names_apps_in_full() {
        let report = found(vec![
            package("cli", "apps/cli", &[("rt", None)]),
            package("rt", "engine/runtime", &[]),
        ]);
        assert_eq!(
            report,
            ["apps/cli -> runtime: a client must not use a runtime"]
        );
    }

    #[test]
    fn test_allowed_dependencies_and_outside_crates_pass() {
        let report = found(vec![
            package("rt", "engine/runtime", &[("http", None), ("serde", None)]),
            package(
                "http",
                "engine/sources/http",
                &[("core", None), ("core", Some("build"))],
            ),
            package("core", "engine/core", &[]),
        ]);
        assert!(report.is_empty(), "{report:?}");
    }

    #[test]
    fn test_test_kit_only_as_dev_dependency() {
        let packages = |kind| {
            vec![
                package("core", "engine/core", &[("tk", kind)]),
                package("tk", "engine/kits/test-kit", &[]),
            ]
        };
        assert!(found(packages(Some("dev"))).is_empty());
        assert_eq!(
            found(packages(None)),
            ["core -> kits/test-kit: a core must not use a kit"]
        );
    }

    #[test]
    fn test_dev_dependency_on_another_kit_is_still_checked() {
        let report = found(vec![
            package("core", "engine/core", &[("api", Some("dev"))]),
            package("api", "engine/kits/api-kit", &[]),
        ]);
        assert_eq!(report.len(), 1);
    }

    #[test]
    fn test_unknown_folder_is_an_error_and_is_not_compared() {
        let report = found(vec![
            package("odd", "misc/odd", &[("core", None)]),
            package("core", "engine/core", &[("odd", None)]),
        ]);
        assert_eq!(report, ["misc/odd: unknown folder"]);
    }

    #[test]
    fn test_metadata_without_packages_has_no_violations() {
        assert!(violations(&json!({}), Path::new("/w")).is_empty());
        assert!(found(vec![json!({})]).len() == 1);
    }

    #[test]
    fn test_manifest_outside_the_root_is_kept_whole() {
        let package = json!({"name": "x", "manifest_path": "/other/engine/core/Cargo.toml"});
        let report = violations(&json!({"packages": [package]}), Path::new("/w"));
        assert_eq!(report, ["/other/engine/core: unknown folder"]);
    }

    #[test]
    fn test_cargo_metadata_of_the_real_workspace() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().unwrap();
        let metadata = cargo_metadata("cargo", &root).unwrap();
        assert!(violations(&metadata, &root).is_empty());
        assert!(check("cargo", &root).unwrap().is_empty());
    }

    #[test]
    fn test_cargo_errors_are_reported() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .canonicalize()
            .unwrap();
        assert!(
            cargo_metadata("no-such-program-xd", &root)
                .unwrap_err()
                .starts_with("cannot run")
        );
        assert!(
            cargo_metadata("false", &root)
                .unwrap_err()
                .contains("failed")
        );
        assert!(
            cargo_metadata("true", &root)
                .unwrap_err()
                .starts_with("bad metadata")
        );
        assert!(check("cargo", Path::new("/no/such/root")).is_err());
    }
}
