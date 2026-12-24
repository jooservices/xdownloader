//! Searching a folder or a text for marker words that must never appear.

use std::fs;
use std::path::Path;

fn check(markers: &[&str], haystack: &str, label: &str) {
    if let Some(marker) = markers.iter().find(|marker| haystack.contains(**marker)) {
        panic!("marker {marker:?} found in {label}");
    }
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

fn visit(markers: &[&str], path: &Path, label: &str) {
    check(markers, label, &format!("the name {label:?}"));
    let meta = fs::metadata(path).expect("cannot read the place");
    if meta.is_dir() {
        let entries = fs::read_dir(path).expect("cannot read the folder");
        for entry in entries {
            let entry = entry.expect("cannot read the folder entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            visit(markers, &entry.path(), &join(label, &name));
        }
    } else {
        let bytes = fs::read(path).expect("cannot read the file");
        check(
            markers,
            &String::from_utf8_lossy(&bytes),
            &format!("the file {label:?}"),
        );
    }
}

/// Panics when one of `markers` is in `text`.
pub fn assert_text_absent(markers: &[&str], text: &str) {
    check(markers, text, "the text");
}

/// Panics when one of `markers` is in the name or the content of `place` or of any file below it.
///
/// Names in the message use `/` on every system.
pub fn assert_absent(markers: &[&str], place: &Path) {
    let label = if place.is_dir() {
        String::new()
    } else {
        place
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    visit(markers, place, &label);
}
