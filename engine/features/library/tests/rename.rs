//! Bulk rename by one pattern.

use xd_core::names::{System, legal};
use xd_feature_library::domain::rename::{Rename, plan, undo};

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().copied().map(str::to_owned).collect()
}

fn host() -> System {
    if cfg!(windows) {
        System::Windows
    } else if cfg!(target_os = "macos") {
        System::Mac
    } else {
        System::Linux
    }
}

fn step(from: &str, to: &str, conflict: bool) -> Rename {
    Rename {
        from: from.to_owned(),
        to: to.to_owned(),
        conflict,
    }
}

/// Applies `steps` in order. A step whose new name is still held by another row fails.
fn apply(names: &mut [String], steps: &[Rename]) {
    for step in steps {
        let blocked = names
            .iter()
            .any(|name| name == &step.to && name != &step.from);
        assert!(!blocked, "{} is still held", step.to);
        let slot = names.iter_mut().find(|name| *name == &step.from);
        *slot.expect("the old name is there") = step.to.clone();
    }
}

#[test]
fn equal_targets_are_a_conflict_before_anything_changes_ac1() {
    let names = owned(&["a.jpg", "b.jpg"]);
    let rows = plan(&names, "anh");
    assert_eq!(names, owned(&["a.jpg", "b.jpg"]));
    assert_eq!(
        rows,
        vec![
            step("a.jpg", "anh.jpg", true),
            step("b.jpg", "anh.jpg", true),
        ]
    );
}

#[test]
fn a_valid_pattern_renames_every_file_and_one_undo_restores_ac2() {
    let names = owned(&["a.jpg", "b.jpg"]);
    let rows = plan(&names, "anh-{số}");
    assert_eq!(
        rows,
        vec![
            step("a.jpg", "anh-1.jpg", false),
            step("b.jpg", "anh-2.jpg", false),
        ]
    );
    let mut now = owned(&["anh-1.jpg", "anh-2.jpg"]);
    apply(&mut now, &undo(&rows));
    assert_eq!(now, names);
}

#[test]
fn so_and_n_are_the_same_count_and_a_width_pads() {
    let names = owned(&["a.jpg", "b.jpg"]);
    assert_eq!(plan(&names, "{n}"), plan(&names, "{số}"));
    assert_eq!(plan(&names, "anh-{n:3}"), plan(&names, "anh-{số:3}"));
    assert_eq!(plan(&names, "{n:3}")[0].to, "001.jpg");
    assert_eq!(plan(&names, "{số:3}")[1].to, "002.jpg");
    assert_eq!(plan(&names, "pre-{n}-post")[0].to, "pre-1-post.jpg");
    assert_eq!(plan(&names, "{n}-{số}")[1].to, "2-2.jpg");
}

#[test]
fn the_count_follows_the_list_not_the_alphabet() {
    let rows = plan(&owned(&["b.jpg", "a.jpg"]), "{n}-{name}");
    assert_eq!(rows[0].to, "1-b.jpg");
    assert_eq!(rows[1].to, "2-a.jpg");
    assert!(rows.iter().all(|row| !row.conflict));
}

#[test]
fn name_and_ten_are_the_old_stem() {
    let names = owned(&["report.final.pdf"]);
    assert_eq!(plan(&names, "{name}"), plan(&names, "{tên}"));
    assert_eq!(plan(&names, "{tên}-{n}")[0].to, "report.final-1.pdf");
    assert_eq!(plan(&names, "{name}.{n}")[0].to, "report.final.1.pdf");
}

#[test]
fn the_ending_after_the_last_dot_stays() {
    assert_eq!(
        plan(&owned(&["archive.tar.gz"]), "{name}-v{n}")[0].to,
        "archive.tar-v1.gz"
    );
    assert_eq!(plan(&owned(&["README"]), "anh-{n}")[0].to, "anh-1");
    assert_eq!(plan(&owned(&[".gitignore"]), "anh-{n}")[0].to, "anh-1");
    assert_eq!(plan(&owned(&["a."]), "anh")[0].to, "anh");
    assert_eq!(plan(&owned(&[".a.jpg"]), "{name}")[0].to, ".a.jpg");
    assert_eq!(plan(&owned(&["a.jpg"]), "b.jpg")[0].to, "b.jpg.jpg");
}

#[test]
fn a_target_equal_to_an_untouched_source_conflicts() {
    let rows = plan(&owned(&["a.jpg", "b.jpg"]), "b");
    assert_eq!(
        rows,
        vec![step("a.jpg", "b.jpg", true), step("b.jpg", "b.jpg", true)]
    );
}

#[test]
fn a_source_that_moves_does_not_block_its_old_name() {
    let rows = plan(&owned(&["anh-2.jpg", "x.jpg"]), "anh-{n}");
    assert_eq!(
        rows,
        vec![
            step("anh-2.jpg", "anh-1.jpg", false),
            step("x.jpg", "anh-2.jpg", false),
        ]
    );
    let mut now = owned(&["anh-1.jpg", "anh-2.jpg"]);
    apply(&mut now, &undo(&rows));
    assert_eq!(now, owned(&["anh-2.jpg", "x.jpg"]));
}

#[test]
fn only_the_rows_that_share_a_target_conflict() {
    let rows = plan(&owned(&["a.txt", "b.txt", "c.jpg"]), "same");
    assert_eq!(rows[0], step("a.txt", "same.txt", true));
    assert_eq!(rows[1], step("b.txt", "same.txt", true));
    assert_eq!(rows[2], step("c.jpg", "same.jpg", false));
}

#[test]
fn one_file_has_no_conflict_and_an_empty_list_stays_empty() {
    let rows = plan(&owned(&["a.jpg"]), "anh-{n}");
    assert_eq!(rows, vec![step("a.jpg", "anh-1.jpg", false)]);
    assert!(plan(&[], "anh").is_empty());
    assert!(undo(&[]).is_empty());
}

#[test]
fn the_same_source_text_may_take_two_targets() {
    let rows = plan(&owned(&["a.jpg", "a.jpg"]), "anh-{n}");
    assert_eq!(
        rows,
        vec![
            step("a.jpg", "anh-1.jpg", false),
            step("a.jpg", "anh-2.jpg", false),
        ]
    );
    let back = undo(&rows);
    assert_eq!(
        back,
        vec![
            step("anh-2.jpg", "a.jpg", true),
            step("anh-1.jpg", "a.jpg", true),
        ]
    );
}

fn one(pattern: &str) -> String {
    plan(&owned(&["a.jpg"]), pattern)[0].to.clone()
}

/// `pattern` copied as text, then made legal, with the ending of `a.jpg`.
fn copied(pattern: &str) -> String {
    legal(&format!("{pattern}.jpg"), host())
}

#[test]
fn an_unknown_word_is_copied() {
    assert_eq!(one("pre-{foo}"), "pre-{foo}.jpg");
    assert_eq!(one("{ten}"), "{ten}.jpg");
    assert_eq!(one("{Name}"), "{Name}.jpg");
    assert_eq!(one("{N}"), "{N}.jpg");
    assert_eq!(one("{}"), "{}.jpg");
    assert_eq!(one("{ name }"), "{ name }.jpg");
    assert_eq!(one("x{foo}{n}"), "x{foo}1.jpg");
    assert_eq!(one("{{n}}"), "{{n}}.jpg");
}

#[test]
fn a_brace_that_never_closes_is_copied() {
    assert_eq!(one("{"), "{.jpg");
    assert_eq!(one("anh-{n"), "anh-{n.jpg");
    assert_eq!(one("a{n}b{x"), "a1b{x.jpg");
}

#[test]
fn a_width_that_is_not_a_size_from_one_to_eighteen_is_copied() {
    for pattern in [
        "{n:0}",
        "{n:00}",
        "{n:19}",
        "{n:}",
        "{n:a}",
        "{n:3a}",
        "{foo:3}",
        "{số:no}",
    ] {
        assert_eq!(one(pattern), copied(pattern), "{pattern}");
    }
}

#[test]
fn a_width_inside_the_range_pads_and_an_overflow_stays_text() {
    let huge = format!("{{n:{}}}", "9".repeat(21));
    assert_eq!(one(&huge), copied(&huge));
    assert_eq!(one("{n:01}"), "1.jpg");
    assert_eq!(one("{n:18}"), format!("{:018}.jpg", 1));
    assert_eq!(one("{số:18}"), format!("{:018}.jpg", 1));
}

#[test]
fn a_count_with_more_digits_than_the_width_is_kept() {
    let names: Vec<String> = (0..10).map(|index| format!("f{index}.jpg")).collect();
    let rows = plan(&names, "{n:1}");
    assert_eq!(rows[0].to, "1.jpg");
    assert_eq!(rows[9].to, "10.jpg");
    assert!(rows.iter().all(|row| !row.conflict));
}

#[test]
fn a_stem_that_looks_like_a_word_is_not_read_again() {
    assert_eq!(plan(&owned(&["x{n}.jpg"]), "{name}")[0].to, "x{n}.jpg");
}

#[test]
fn an_empty_pattern_keeps_each_ending() {
    let rows = plan(&owned(&["a.jpg", "b.png"]), "");
    assert_eq!(
        rows,
        vec![step("a.jpg", ".jpg", false), step("b.png", ".png", false)]
    );
}

#[test]
fn an_empty_result_uses_the_legal_fallback_and_then_conflicts() {
    let rows = plan(&owned(&["readme", "notes"]), "");
    assert_eq!(
        rows,
        vec![
            step("readme", "download", true),
            step("notes", "download", true),
        ]
    );
}

#[test]
fn the_new_name_is_whatever_legal_returns() {
    let system = host();
    for pattern in ["a/b", "a\\b", "a:b", "CON", "", "...", "a\u{0301}"] {
        let rows = plan(&owned(&["x.txt"]), pattern);
        assert_eq!(
            rows[0].to,
            legal(&format!("{pattern}.txt"), system),
            "{pattern}"
        );
    }
    let long = "a".repeat(300);
    assert_eq!(
        plan(&owned(&["x.pdf"]), &long)[0].to,
        legal(&format!("{long}.pdf"), system)
    );
    assert_eq!(
        plan(&owned(&["a\u{0301}.jpg"]), "{name}")[0].to,
        legal("a\u{0301}.jpg", system)
    );
    assert_eq!(
        plan(&owned(&["a.txt "]), "{name}")[0].to,
        legal("a.txt ", system)
    );
}

#[test]
fn undo_is_the_reversal_and_a_second_undo_is_the_plan() {
    let names = owned(&["a.jpg", "b.jpg", "c.jpg"]);
    let rows = plan(&names, "p-{n:3}");
    let back = undo(&rows);
    assert_eq!(
        back,
        vec![
            step("p-003.jpg", "c.jpg", false),
            step("p-002.jpg", "b.jpg", false),
            step("p-001.jpg", "a.jpg", false),
        ]
    );
    assert_eq!(undo(&back), rows);
}

#[test]
fn undo_reads_conflicts_again_instead_of_copying_the_flag() {
    let rows = vec![
        step("a", "b", true),
        step("b", "c", true),
        step("d", "e", false),
    ];
    let back = undo(&rows);
    assert_eq!(
        back,
        vec![
            step("e", "d", false),
            step("c", "b", false),
            step("b", "a", false),
        ]
    );
}

#[test]
fn undo_of_a_refused_plan_swaps_back_to_the_old_names() {
    let rows = plan(&owned(&["a.jpg", "b.jpg"]), "anh");
    assert!(rows.iter().all(|row| row.conflict));
    let back = undo(&rows);
    assert_eq!(
        back,
        vec![
            step("anh.jpg", "b.jpg", false),
            step("anh.jpg", "a.jpg", false),
        ]
    );
}
