//! Tests for matching release file names to this computer (`XDWL-279`).

use xd_core::names::System;
use xd_tool_kit::fits::{Arch, best_fit, current_arch, current_system, fits_this_computer};

fn check_cases(cases: &[(&str, System, Arch, bool)]) {
    for &(name, system, arch, expected) in cases {
        assert_eq!(
            fits_this_computer(name, system, arch),
            expected,
            "{name} on {system:?}/{arch:?}"
        );
    }
}

#[test]
fn test_windows_endings_and_arch_matching() {
    check_cases(&[
        ("app-1.2.3-win-x64.msi", System::Windows, Arch::X64, true),
        (
            "app-1.2.3-windows-amd64.exe",
            System::Windows,
            Arch::X64,
            true,
        ),
        ("app-1.2.3-win64.zip", System::Windows, Arch::X64, true),
        ("app-1.2.3-x86_64.msi", System::Windows, Arch::X64, true),
        ("app-setup.exe", System::Windows, Arch::X64, true),
        (
            "app-1.2.3-win-arm64.msi",
            System::Windows,
            Arch::Arm64,
            true,
        ),
        ("app-1.2.3-win-arm64.msi", System::Windows, Arch::X64, false),
        ("app-1.2.3-win-x64.msi", System::Windows, Arch::Arm64, false),
        ("app-1.2.3-win32.exe", System::Windows, Arch::X64, false),
        (
            "app-1.2.3-win-x64.tar.gz",
            System::Windows,
            Arch::X64,
            false,
        ),
        ("source-code.zip", System::Windows, Arch::X64, false),
        ("app-1.2.3-linux-x64.msi", System::Windows, Arch::X64, false),
    ]);
}

#[test]
fn test_macos_endings_and_arch_matching() {
    check_cases(&[
        ("app-1.0-macos-arm64.dmg", System::Mac, Arch::Arm64, true),
        ("app-1.0-darwin-aarch64.pkg", System::Mac, Arch::Arm64, true),
        ("app-1.0-osx-x64.zip", System::Mac, Arch::X64, true),
        ("app-1.0-universal.dmg", System::Mac, Arch::Arm64, true),
        ("app-1.0-universal.dmg", System::Mac, Arch::X64, true),
        ("app-1.0-apple-silicon.dmg", System::Mac, Arch::Arm64, true),
        ("app-1.0-intel.dmg", System::Mac, Arch::X64, true),
        ("app-1.0-macos-arm64.dmg", System::Mac, Arch::X64, false),
        ("app-1.0-macos-x64.dmg", System::Windows, Arch::X64, false),
        ("machine-learning.zip", System::Mac, Arch::X64, false),
    ]);
}

#[test]
fn test_linux_endings_and_arch_matching() {
    check_cases(&[
        ("App-1.0-x86_64.AppImage", System::Linux, Arch::X64, true),
        ("app_1.0_amd64.deb", System::Linux, Arch::X64, true),
        ("app-1.0.aarch64.rpm", System::Linux, Arch::Arm64, true),
        ("app-1.0-linux-x64.tar.gz", System::Linux, Arch::X64, true),
        ("app-1.0-linux-arm64.tgz", System::Linux, Arch::Arm64, true),
        (
            "app-1.0-linux-armv7.tar.gz",
            System::Linux,
            Arch::Arm64,
            false,
        ),
        ("app-1.0-src.tar.gz", System::Linux, Arch::X64, false),
        (
            "app-1.0-linux-x64.tar.gz.sha256",
            System::Linux,
            Arch::X64,
            false,
        ),
    ]);
}

#[test]
fn test_best_fit_picks_single_best_ending_per_system() {
    let win_files = [
        "app-win-x64.zip",
        "app-win-x64.exe",
        "app-win-x64.msi",
        "app-win-arm64.msi",
    ];
    assert_eq!(best_fit(&win_files, System::Windows, Arch::X64), Some(2));
    assert_eq!(best_fit(&win_files, System::Windows, Arch::Arm64), Some(3));

    let mac_files = [
        "app-macos-arm64.zip",
        "app-macos-arm64.pkg",
        "app-macos-arm64.dmg",
    ];
    assert_eq!(best_fit(&mac_files, System::Mac, Arch::Arm64), Some(2));

    let linux_files = [
        "app-linux-x64.tar.gz",
        "app-linux-x64.deb",
        "app-linux-x64.AppImage",
    ];
    assert_eq!(best_fit(&linux_files, System::Linux, Arch::X64), Some(2));

    let deb_vs_tar = ["app-linux-x64.tar.gz", "app-linux-x64.rpm"];
    assert_eq!(best_fit(&deb_vs_tar, System::Linux, Arch::X64), Some(1));

    let explicit_beats_generic = ["app.msi", "app-win-x64.msi"];
    assert_eq!(
        best_fit(&explicit_beats_generic, System::Windows, Arch::X64),
        Some(1)
    );

    let none = ["readme.txt", "checksums.sha256", "source.zip"];
    assert_eq!(best_fit(&none, System::Linux, Arch::X64), None);
}

#[test]
fn test_conflicting_tokens_and_current_host() {
    check_cases(&[
        ("app-win-linux-x64.zip", System::Windows, Arch::X64, false),
        ("app-win-x64-arm64.msi", System::Windows, Arch::X64, false),
        (".msi", System::Windows, Arch::X64, false),
    ]);
    let _ = (current_system(), current_arch());
}
