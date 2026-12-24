//! The programs of `tools.toml` and the build of each one for a system.
//!
//! The file is part of the program, so a wrong file is a mistake of the developer and the
//! tests below refuse it before it is released.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::Tool;

/// One file of a program for one system.
#[derive(Deserialize)]
struct Build {
    link: String,
    sha256: String,
    bytes: u64,
}

/// One program and its builds, keyed by `<os>-<arch>`.
#[derive(Deserialize)]
struct Entry {
    name: String,
    version: String,
    licence: String,
    build: BTreeMap<String, Build>,
}

#[derive(Deserialize)]
struct Table {
    tool: Vec<Entry>,
}

fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        toml::from_str::<Table>(include_str!("../tools.toml"))
            .expect("tools.toml")
            .tool
    })
}

/// The system this program runs on, named as the builds of `tools.toml` are: `linux-x86_64`.
pub(crate) fn this_system() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Entry {
    /// The program with the link and checksum of its build for `system`; both are empty without a build.
    fn tool(&'static self, system: &str) -> Tool {
        let (link, sha256) = self
            .build
            .get(system)
            .map_or_else(Default::default, |build| {
                (build.link.clone(), build.sha256.clone())
            });
        Tool {
            name: &self.name,
            version: self.version.clone(),
            link,
            sha256,
            licence: &self.licence,
        }
    }
}

/// Every program of `tools.toml`, each with its build for `system`.
pub(crate) fn tools_for(system: &str) -> Vec<Tool> {
    entries().iter().map(|entry| entry.tool(system)).collect()
}

/// The size of the file behind `link`, or 0 when no build of `tools.toml` has this link.
pub(crate) fn size_of(link: &str) -> u64 {
    entries()
        .iter()
        .flat_map(|entry| entry.build.values())
        .find(|build| build.link == link)
        .map_or(0, |build| build.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 4] = ["ffmpeg", "yt-dlp", "unrar", "whisper"];
    const SYSTEMS: [&str; 5] = [
        "linux-x86_64",
        "linux-aarch64",
        "macos-x86_64",
        "macos-aarch64",
        "windows-x86_64",
    ];

    fn assert_sha256(text: &str, who: &str) {
        assert_eq!(text.len(), 64, "{who}");
        assert!(text.chars().all(|c| c.is_ascii_hexdigit()), "{who}");
        assert_eq!(text, text.to_ascii_lowercase(), "{who}");
    }

    #[test]
    fn test_every_program_has_a_known_name_a_version_and_a_licence() {
        for entry in entries() {
            assert!(NAMES.contains(&entry.name.as_str()), "{}", entry.name);
            assert!(!entry.version.is_empty(), "{}", entry.name);
            assert!(!entry.licence.is_empty(), "{}", entry.name);
        }
    }

    #[test]
    fn test_every_build_is_for_a_known_system_with_a_https_link_a_sha256_and_a_size() {
        for entry in entries() {
            for (system, build) in &entry.build {
                let who = format!("{} {system}", entry.name);
                assert!(SYSTEMS.contains(&system.as_str()), "{who}");
                assert!(build.link.starts_with("https://"), "{who}");
                assert!(!build.link.contains(['?', '#', '@']), "{who}");
                assert_sha256(&build.sha256, &who);
                assert!(build.bytes > 0, "{who}");
            }
        }
    }

    #[test]
    fn test_no_link_and_no_checksum_is_used_twice() {
        let builds: Vec<&Build> = entries()
            .iter()
            .flat_map(|entry| entry.build.values())
            .collect();
        for (index, build) in builds.iter().enumerate() {
            for other in &builds[index + 1..] {
                assert_ne!(build.link, other.link);
                assert_ne!(build.sha256, other.sha256);
            }
        }
    }

    #[test]
    fn test_ffmpeg_has_a_build_for_every_system_of_the_product() {
        let ffmpeg = entries()
            .iter()
            .find(|entry| entry.name == "ffmpeg")
            .expect("ffmpeg");
        let found: Vec<&str> = ffmpeg.build.keys().map(String::as_str).collect();
        let mut expected = SYSTEMS.to_vec();
        expected.sort_unstable();
        assert_eq!(found, expected);
    }

    #[test]
    fn test_a_system_with_a_build_gets_its_link_and_checksum() {
        let tool = &tools_for("linux-x86_64")[0];
        assert_eq!(tool.name, "ffmpeg");
        assert!(tool.link.starts_with("https://"));
        assert_sha256(&tool.sha256, "ffmpeg linux-x86_64");
    }

    #[test]
    fn test_a_system_without_a_build_gets_the_program_without_link_and_checksum() {
        let tools = tools_for("plan9-riscv64");
        assert_eq!(tools.len(), entries().len());
        for tool in tools {
            assert!(!tool.version.is_empty());
            assert_eq!((tool.link.as_str(), tool.sha256.as_str()), ("", ""));
        }
    }

    #[test]
    fn test_the_size_is_found_by_link() {
        let tool = &tools_for("linux-x86_64")[0];
        assert!(size_of(&tool.link) > 0);
        assert_eq!(size_of("https://elsewhere.example/file"), 0);
        assert_eq!(size_of(""), 0);
    }

    #[test]
    fn test_this_system_is_os_and_arch() {
        let system = this_system();
        let (os, arch) = system.split_once('-').expect("one dash");
        assert_eq!(os, std::env::consts::OS);
        assert_eq!(arch, std::env::consts::ARCH);
    }
}
