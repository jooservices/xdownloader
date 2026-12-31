//! Matching release file names to this computer's operating system and processor.

use xd_core::names::System;

/// Processor architecture of a computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    /// 64-bit x86 (`x86_64`, `amd64`).
    X64,
    /// 64-bit ARM (`aarch64`, `arm64`).
    Arm64,
}

/// How well an ending fits a system: lower rank is preferred.
struct Ending {
    rank: u8,
    implied: Option<System>,
    stem_len: usize,
}

/// What a file name says about its processor architecture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArchHint {
    X64,
    Arm64,
    Universal,
    Other,
}

/// How specifically a candidate matches the wanted `(system, arch)`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Score {
    ending_rank: u8,
    arch_specificity: u8,
}

/// Whether `name` looks like a package built for `system` and `arch`.
#[must_use]
pub fn fits_this_computer(name: &str, system: System, arch: Arch) -> bool {
    score(name, system, arch).is_some()
}

/// Index of the single best fitting file name for `system` and `arch`, if any.
///
/// Prefers the best package ending for `system` (Windows: `msi`, `exe`, `zip`; macOS: `dmg`,
/// `pkg`, `zip`; Linux: `AppImage`, `deb`/`rpm`, `tar.gz`), then an explicit processor match,
/// then the earliest entry in `names`.
#[must_use]
pub fn best_fit(names: &[&str], system: System, arch: Arch) -> Option<usize> {
    let mut best: Option<(usize, Score)> = None;
    for (index, name) in names.iter().enumerate() {
        let Some(candidate) = score(name, system, arch) else {
            continue;
        };
        if is_better(candidate, best.map(|(_, s)| s)) {
            best = Some((index, candidate));
        }
    }
    best.map(|(index, _)| index)
}

/// Operating system of this computer.
#[must_use]
pub fn current_system() -> System {
    system_for_os(std::env::consts::OS)
}

/// Processor architecture of this computer.
#[must_use]
pub fn current_arch() -> Arch {
    arch_for_const(std::env::consts::ARCH)
}

fn system_for_os(os: &str) -> System {
    match os {
        "windows" => System::Windows,
        "macos" => System::Mac,
        _ => System::Linux,
    }
}

fn arch_for_const(arch: &str) -> Arch {
    match arch {
        "aarch64" => Arch::Arm64,
        _ => Arch::X64,
    }
}

fn is_better(candidate: Score, current: Option<Score>) -> bool {
    match current {
        None => true,
        Some(best) => {
            candidate.ending_rank < best.ending_rank
                || (candidate.ending_rank == best.ending_rank
                    && candidate.arch_specificity > best.arch_specificity)
        }
    }
}

fn score(name: &str, system: System, arch: Arch) -> Option<Score> {
    let lower = name.to_ascii_lowercase();
    let ending = match_ending(&lower, system)?;
    let tokens = tokenize(&lower[..ending.stem_len]);
    if !matches_system(&tokens, ending.implied, system) {
        return None;
    }
    let arch_specificity = match_arch(&tokens, arch)?;
    Some(Score {
        ending_rank: ending.rank,
        arch_specificity,
    })
}

fn match_ending(lower: &str, system: System) -> Option<Ending> {
    let table: &[(&str, u8, Option<System>)] = match system {
        System::Windows => &[
            (".msi", 0, Some(System::Windows)),
            (".exe", 1, Some(System::Windows)),
            (".zip", 2, None),
        ],
        System::Mac => &[
            (".dmg", 0, Some(System::Mac)),
            (".pkg", 1, Some(System::Mac)),
            (".zip", 2, None),
        ],
        System::Linux => &[
            (".appimage", 0, Some(System::Linux)),
            (".deb", 1, Some(System::Linux)),
            (".rpm", 1, Some(System::Linux)),
            (".tar.gz", 2, None),
            (".tgz", 2, None),
        ],
    };
    table.iter().find_map(|&(suffix, rank, implied)| {
        let stem = lower.strip_suffix(suffix).filter(|s| !s.is_empty())?;
        Some(Ending {
            rank,
            implied,
            stem_len: stem.len(),
        })
    })
}

fn tokenize(stem: &str) -> Vec<&str> {
    stem.split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect()
}

fn matches_system(tokens: &[&str], implied: Option<System>, target: System) -> bool {
    let mut named: Option<System> = None;
    for &token in tokens {
        let Some(found) = token_system(token) else {
            continue;
        };
        if named.is_some_and(|prev| prev != found) {
            return false;
        }
        named = Some(found);
    }
    match (named, implied) {
        (Some(a), Some(b)) => a == target && b == target,
        (Some(a), None) => a == target,
        (None, Some(b)) => b == target,
        (None, None) => false,
    }
}

fn token_system(token: &str) -> Option<System> {
    match token {
        "win" | "windows" | "win64" | "win32" | "win10" | "win11" | "msvc" => Some(System::Windows),
        "mac" | "macos" | "osx" | "darwin" | "apple" | "mac64" => Some(System::Mac),
        "linux" | "linux64" | "ubuntu" | "debian" | "fedora" | "alpine" | "centos" => {
            Some(System::Linux)
        }
        _ => None,
    }
}

fn match_arch(tokens: &[&str], target: Arch) -> Option<u8> {
    let mut hints = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let (hint, step) = next_arch_hint(tokens, index);
        if let Some(found) = hint {
            hints.push(found);
        }
        index += step;
    }
    decide_arch(&hints, target)
}

fn next_arch_hint(tokens: &[&str], index: usize) -> (Option<ArchHint>, usize) {
    let pair = (tokens[index], tokens.get(index + 1).copied());
    match pair {
        ("x86", Some("64")) => (Some(ArchHint::X64), 2),
        ("apple", Some("silicon")) => (Some(ArchHint::Arm64), 2),
        _ => (single_arch_hint(tokens[index]), 1),
    }
}

fn single_arch_hint(token: &str) -> Option<ArchHint> {
    match token {
        "x64" | "amd64" | "win64" | "linux64" | "mac64" | "intel" => Some(ArchHint::X64),
        "arm64" | "aarch64" => Some(ArchHint::Arm64),
        "universal" | "universal2" => Some(ArchHint::Universal),
        "x86" | "i386" | "i686" | "ia32" | "win32" | "armv7" | "armv7l" | "armv6" | "armhf"
        | "armel" | "arm" | "ppc64" | "ppc64le" | "s390x" | "riscv64" | "mips" | "mips64" => {
            Some(ArchHint::Other)
        }
        _ => None,
    }
}

fn decide_arch(hints: &[ArchHint], target: Arch) -> Option<u8> {
    if hints.is_empty() {
        return Some(0);
    }
    let want = match target {
        Arch::X64 => ArchHint::X64,
        Arch::Arm64 => ArchHint::Arm64,
    };
    let mut specificity = 0;
    for &hint in hints {
        if hint == want {
            specificity = specificity.max(2);
        } else if hint == ArchHint::Universal {
            specificity = specificity.max(1);
        } else {
            return None;
        }
    }
    Some(specificity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_mapping_covers_all_systems_and_arches() {
        assert_eq!(system_for_os("windows"), System::Windows);
        assert_eq!(system_for_os("macos"), System::Mac);
        assert_eq!(system_for_os("linux"), System::Linux);
        assert_eq!(system_for_os("freebsd"), System::Linux);
        assert_eq!(arch_for_const("aarch64"), Arch::Arm64);
        assert_eq!(arch_for_const("x86_64"), Arch::X64);
    }

    #[test]
    fn test_x86_without_64_is_other_and_x86_64_is_x64() {
        assert!(fits_this_computer(
            "app-x86_64.msi",
            System::Windows,
            Arch::X64
        ));
        assert!(!fits_this_computer(
            "app-x86.msi",
            System::Windows,
            Arch::X64
        ));
        assert!(!fits_this_computer(
            "app-x86-32.msi",
            System::Windows,
            Arch::X64
        ));
    }
}
