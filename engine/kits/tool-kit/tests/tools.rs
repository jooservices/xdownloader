//! Cases of XDWL-339 (E7.1.3) for the list of tools in tools.toml and the way errors are told.
use xd_core::control::Failure;
use xd_tool_kit::{MEDIA_TOOL_TABLE, Tool, ToolError, bytes, list};

/// The systems that have a build of ffmpeg in tools.toml, named as Rust names them.
const SYSTEMS_WITH_A_BUILD: [&str; 5] = [
    "linux-x86_64",
    "linux-aarch64",
    "macos-x86_64",
    "macos-aarch64",
    "windows-x86_64",
];

fn this_system() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn ffmpeg() -> Tool {
    list()
        .into_iter()
        .find(|tool| tool.name == "ffmpeg")
        .expect("tools.toml has ffmpeg")
}

#[test]
fn test_list_gives_ffmpeg_with_its_version_and_licence() {
    let tool = ffmpeg();
    assert!(!tool.version.is_empty());
    assert_eq!(tool.licence, "GPL-3.0-or-later");
}

#[test]
fn test_list_gives_every_tool_once() {
    let names: Vec<&str> = list().iter().map(|tool| tool.name).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "{names:?}");
}

#[test]
fn test_the_build_of_this_system_is_a_https_link_with_a_sha256_and_a_size() {
    let tool = ffmpeg();
    if SYSTEMS_WITH_A_BUILD.contains(&this_system().as_str()) {
        assert!(tool.link.starts_with("https://"), "{}", tool.link);
        assert_eq!(tool.sha256.len(), 64);
        assert!(
            tool.sha256
                .chars()
                .all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        );
        assert!(bytes(&tool) > 0);
    } else {
        assert_eq!((tool.link.as_str(), tool.sha256.as_str()), ("", ""));
        assert_eq!(bytes(&tool), 0);
    }
}

#[test]
fn test_the_size_of_a_link_that_tools_toml_does_not_know_is_zero() {
    let stranger = Tool {
        link: "https://elsewhere.example/ffmpeg".into(),
        ..ffmpeg()
    };
    assert_eq!(bytes(&stranger), 0);
}

#[test]
fn test_every_error_has_its_code() {
    let cases = [
        (ToolError::Checksum, Failure::new("tool.checksum")),
        (ToolError::NotForThisSystem, Failure::new("tool.no_build")),
        (
            ToolError::Network(Failure::new("source.missing").with("status", 404)),
            Failure::new("source.missing").with("status", 404),
        ),
    ];
    for (error, failure) in cases {
        assert_eq!(error.to_string(), failure.code);
        assert_eq!(Failure::from(error), failure);
    }
}

#[test]
fn test_the_table_of_the_media_module_is_the_one_of_the_ticket() {
    assert_eq!(
        MEDIA_TOOL_TABLE,
        "CREATE TABLE media_tool(name TEXT PRIMARY KEY, accepted INTEGER, version TEXT, older TEXT)"
    );
}
