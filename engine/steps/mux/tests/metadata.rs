//! The file of title and chapters (FFMETADATA1), and the lists of the pieces that stay.
use xd_step_mux::{Chapter, VideoExtras, metadata_file};

fn chapter(title: &str, from: f64, to: f64) -> Chapter {
    Chapter {
        title: title.to_owned(),
        from,
        to,
    }
}

fn extras(chapters: Vec<Chapter>) -> VideoExtras {
    VideoExtras {
        chapters,
        ..VideoExtras::default()
    }
}

// ---- AC1: three chapters, three with their titles ----

#[test]
fn three_chapters_are_three_chapters_with_their_titles_ac1() {
    let text = metadata_file(&VideoExtras {
        title: Some("My video".into()),
        chapters: vec![
            chapter("Intro", 0.0, 12.5),
            chapter("Main", 12.5, 40.0),
            chapter("End", 40.0, 60.0),
        ],
        ..VideoExtras::default()
    });

    assert_eq!(
        text,
        ";FFMETADATA1\ntitle=My video\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=12500\ntitle=Intro\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=12500\nEND=40000\ntitle=Main\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=40000\nEND=60000\ntitle=End\n"
    );
    assert_eq!(text.matches("[CHAPTER]").count(), 3);
}

#[test]
fn nothing_known_is_a_file_with_only_its_first_line() {
    assert_eq!(metadata_file(&VideoExtras::default()), ";FFMETADATA1\n");
}

#[test]
fn the_same_extras_always_give_the_same_text() {
    let one = extras(vec![chapter("A", 0.0, 1.0)]);

    assert_eq!(metadata_file(&one), metadata_file(&one.clone()));
}

#[test]
fn the_cover_is_no_part_of_the_file() {
    let with = VideoExtras {
        cover: Some("/in/cover.jpg".into()),
        ..VideoExtras::default()
    };

    assert_eq!(metadata_file(&with), ";FFMETADATA1\n");
}

#[test]
fn signs_of_the_format_and_line_breaks_in_a_title_are_escaped() {
    let text = metadata_file(&VideoExtras {
        title: Some("a=b;c#d\\e\r\nf".into()),
        chapters: vec![chapter("x=y", 0.0, 1.0)],
        ..VideoExtras::default()
    });

    let want = r"title=a\=b\;c\#d\\e\".to_owned() + "\nf\n";
    assert!(text.contains(&want), "{text}");
    assert!(text.contains("title=x\\=y\n"), "{text}");
}

#[test]
fn times_are_rounded_to_milliseconds() {
    let text = metadata_file(&extras(vec![chapter("A", 0.0004, 1.2346)]));

    assert!(text.contains("START=0\nEND=1235\n"), "{text}");
}

// ---- AC2: skipped parts are not in the result, and chapters follow ----

#[test]
fn chapters_after_a_skipped_part_come_sooner_ac2() {
    let text = metadata_file(&VideoExtras {
        chapters: vec![chapter("A", 0.0, 10.0), chapter("B", 20.0, 60.0)],
        skip: vec![10.0..20.0],
        ..VideoExtras::default()
    });

    assert!(text.contains("START=0\nEND=10000\ntitle=A"), "{text}");
    assert!(text.contains("START=10000\nEND=50000\ntitle=B"), "{text}");
}

#[test]
fn a_chapter_inside_a_skipped_part_is_left_out() {
    let text = metadata_file(&VideoExtras {
        chapters: vec![chapter("Gone", 12.0, 18.0), chapter("Stays", 30.0, 40.0)],
        skip: vec![10.0..20.0],
        ..VideoExtras::default()
    });

    assert!(!text.contains("Gone"), "{text}");
    assert!(
        text.contains("START=20000\nEND=30000\ntitle=Stays"),
        "{text}"
    );
}

#[test]
fn a_skipped_part_inside_a_chapter_shortens_it() {
    let text = metadata_file(&VideoExtras {
        chapters: vec![chapter("A", 0.0, 30.0)],
        skip: vec![10.0..20.0],
        ..VideoExtras::default()
    });

    assert!(text.contains("START=0\nEND=20000\n"), "{text}");
}

#[test]
fn skipped_parts_that_touch_or_overlap_count_once_in_any_order() {
    let text = metadata_file(&VideoExtras {
        chapters: vec![chapter("A", 50.0, 60.0)],
        skip: vec![15.0..25.0, 5.0..10.0, 10.0..20.0, 12.0..13.0],
        ..VideoExtras::default()
    });

    // 5..25 is gone: 20 seconds.
    assert!(text.contains("START=30000\nEND=40000\n"), "{text}");
}

#[test]
fn skipped_parts_that_make_no_sense_change_nothing() {
    let text = metadata_file(&VideoExtras {
        chapters: vec![chapter("A", 5.0, 6.0)],
        skip: vec![
            3.0..3.0,
            4.0..2.0,
            f64::NAN..9.0,
            1.0..f64::NAN,
            2.0..f64::INFINITY,
            -5.0..-1.0,
        ],
        ..VideoExtras::default()
    });

    assert!(text.contains("START=5000\nEND=6000\n"), "{text}");
}

#[test]
fn a_skipped_part_that_starts_before_zero_starts_at_zero() {
    let text = metadata_file(&VideoExtras {
        chapters: vec![chapter("A", 10.0, 20.0)],
        skip: vec![-5.0..4.0],
        ..VideoExtras::default()
    });

    assert!(text.contains("START=6000\nEND=16000\n"), "{text}");
}
