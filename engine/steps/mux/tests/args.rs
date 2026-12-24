//! The arguments of ffmpeg: a pure function of the options and the output path.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use xd_step_mux::{Codecs, Container, MuxOptions, arguments};

/// What comes before the first input: ffmpeg never asks, never prints a banner or a progress
/// line, prints only errors, and writes into the file that is reserved for the result.
const BASE: [&str; 6] = [
    "-nostdin",
    "-hide_banner",
    "-nostats",
    "-loglevel",
    "error",
    "-y",
];

fn codecs(video: Option<&str>, audio: Option<&str>) -> Codecs {
    Codecs {
        video: video.map(str::to_owned),
        audio: audio.map(str::to_owned),
    }
}

fn options(video: Option<&str>, audio: Option<&str>, to: Container, codecs: Codecs) -> MuxOptions {
    MuxOptions {
        video: video.map(PathBuf::from),
        audio: audio.map(PathBuf::from),
        to,
        codecs,
        cover: None,
        metadata: None,
        cut: None,
        remove: Vec::new(),
    }
}

/// Two parts and the codecs of both.
fn parts(to: Container, video: &str, audio: &str) -> MuxOptions {
    options(
        Some("/in/video"),
        Some("/in/audio"),
        to,
        codecs(Some(video), Some(audio)),
    )
}

fn words(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

fn expected(rest: &[&str]) -> Vec<String> {
    BASE.iter()
        .chain(rest)
        .map(|word| word.to_string())
        .collect()
}

fn run(options: &MuxOptions) -> Vec<String> {
    words(&arguments(options, Path::new("/out/clip.out")))
}

fn has_pair(args: &[String], first: &str, second: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == first && pair[1] == second)
}

fn format_of(args: &[String]) -> &str {
    let at = args.iter().position(|arg| arg == "-f").expect("a format");
    &args[at + 1]
}

// ---- AC1: nothing is encoded again ----

#[test]
fn h264_and_aac_are_copied_into_mp4_ac1() {
    let chosen = options(
        Some("/in/video.mp4"),
        Some("/in/audio.m4a"),
        Container::Mp4,
        codecs(Some("h264"), Some("aac")),
    );

    assert_eq!(
        run(&chosen),
        expected(&[
            "-protocol_whitelist",
            "file",
            "-i",
            "/in/video.mp4",
            "-protocol_whitelist",
            "file",
            "-i",
            "/in/audio.m4a",
            "-map",
            "0:v:0",
            "-map",
            "1:a",
            "-c",
            "copy",
            "-f",
            "mp4",
            "/out/clip.out",
        ])
    );
}

#[test]
fn copying_never_names_an_encoder_ac1() {
    for to in [Container::Mp4, Container::Mkv] {
        let args = run(&parts(to, "h264", "aac"));

        assert!(has_pair(&args, "-c", "copy"));
        for word in &args {
            assert!(!word.starts_with("lib"), "an encoder was named: {word}");
            assert!(
                !word.starts_with("-crf") && !word.starts_with("-b"),
                "{word}"
            );
        }
    }
}

#[test]
fn every_codec_of_the_ticket_is_copied_into_mp4_ac1() {
    for video in ["h264", "hevc", "h265", "av1", "vp9"] {
        for audio in ["aac", "mp3", "ac3", "opus"] {
            let args = run(&parts(Container::Mp4, video, audio));

            assert_eq!(format_of(&args), "mp4", "{video} with {audio}");
            assert!(has_pair(&args, "-c", "copy"), "{video} with {audio}");
        }
    }
}

#[test]
fn the_names_of_the_ticket_and_of_sample_entries_count_the_same_ac1() {
    let same = [
        ("H.264", "AAC"),
        ("H.265", "AC-3"),
        ("AV1", "MP3"),
        ("VP9", "Opus"),
        ("avc1.640028", "mp4a.40.2"),
        ("hvc1.1.6.L93.B0", "mp4a.6b"),
        ("hev1.1.6.L93.B0", "ac-3"),
        ("av01.0.08M.08", "opus"),
        ("vp09.00.10.08", "mp4a.40.5"),
    ];
    for (video, audio) in same {
        let args = run(&parts(Container::Mp4, video, audio));

        assert_eq!(format_of(&args), "mp4", "{video} with {audio}");
    }
}

#[test]
fn codecs_that_are_not_known_do_not_stop_the_choice_of_the_user() {
    // Nothing is said about the codecs: ffmpeg is asked for what the user chose and tells if it fails.
    let nothing = options(
        Some("/in/v"),
        Some("/in/a"),
        Container::Mp4,
        Codecs::default(),
    );

    assert_eq!(format_of(&run(&nothing)), "mp4");
}

// ---- Vorbis, and everything else that MP4 cannot hold without encoding, needs MKV ----

#[test]
fn vorbis_needs_mkv_even_when_mp4_was_chosen() {
    let args = run(&parts(Container::Mp4, "vp9", "vorbis"));

    assert_eq!(format_of(&args), "matroska");
    assert!(has_pair(&args, "-c", "copy"));
}

#[test]
fn codecs_outside_the_list_take_mkv_instead_of_being_encoded() {
    let misfits = [
        (Some("vp8"), Some("aac")),
        (Some("theora"), None),
        (Some("h264"), Some("flac")),
        (Some("h264"), Some("eac3")),
        (None, Some("pcm_s16le")),
        (Some("mpeg4"), Some("mp2")),
    ];
    for (video, audio) in misfits {
        let chosen = options(
            Some("/in/v"),
            Some("/in/a"),
            Container::Mp4,
            codecs(video, audio),
        );
        let args = run(&chosen);

        assert_eq!(format_of(&args), "matroska", "{video:?} with {audio:?}");
        assert!(has_pair(&args, "-c", "copy"), "{video:?} with {audio:?}");
    }
}

#[test]
fn mkv_takes_everything_as_a_copy() {
    let args = run(&parts(Container::Mkv, "vp9", "vorbis"));

    assert_eq!(format_of(&args), "matroska");
    assert!(has_pair(&args, "-c", "copy"));
}

// ---- One part ----

#[test]
fn a_video_with_its_own_sound_is_converted_as_a_copy() {
    let chosen = options(
        Some("/in/movie.webm"),
        None,
        Container::Mkv,
        codecs(Some("vp9"), Some("opus")),
    );

    assert_eq!(
        run(&chosen),
        expected(&[
            "-protocol_whitelist",
            "file",
            "-i",
            "/in/movie.webm",
            "-map",
            "0:v:0",
            "-map",
            "0:a?",
            "-c",
            "copy",
            "-f",
            "matroska",
            "/out/clip.out",
        ])
    );
}

#[test]
fn sound_only_is_made_with_libmp3lame_at_192_kbit() {
    for to in [Container::Mp4, Container::Mkv] {
        let chosen = options(None, Some("/in/audio.m4a"), to, codecs(None, Some("aac")));

        assert_eq!(
            run(&chosen),
            expected(&[
                "-protocol_whitelist",
                "file",
                "-i",
                "/in/audio.m4a",
                "-map",
                "0:a:0",
                "-c:a",
                "libmp3lame",
                "-b:a",
                "192k",
                "-f",
                "mp3",
                "/out/clip.out",
            ])
        );
    }
}

#[test]
fn sound_that_is_mp3_already_is_not_encoded_again_ac1() {
    let chosen = options(
        None,
        Some("/in/audio.mp3"),
        Container::Mp4,
        codecs(None, Some("mp3")),
    );
    let args = run(&chosen);

    assert_eq!(format_of(&args), "mp3");
    assert!(has_pair(&args, "-c", "copy"));
    assert!(!args.iter().any(|arg| arg == "libmp3lame"));
}

#[test]
fn sound_of_an_unknown_codec_is_made_into_mp3() {
    let chosen = options(
        None,
        Some("/in/audio.bin"),
        Container::Mp4,
        Codecs::default(),
    );
    let args = run(&chosen);

    assert!(has_pair(&args, "-c:a", "libmp3lame"));
    assert!(has_pair(&args, "-b:a", "192k"));
}

// ---- ffmpeg reads the disk only ----

#[test]
fn every_input_may_be_read_from_the_disk_only() {
    for chosen in [
        parts(Container::Mp4, "h264", "aac"),
        options(Some("/in/v"), None, Container::Mkv, Codecs::default()),
        options(None, Some("/in/a"), Container::Mp4, Codecs::default()),
    ] {
        let args = run(&chosen);
        let inputs: Vec<usize> = (0..args.len()).filter(|at| args[*at] == "-i").collect();

        assert!(!inputs.is_empty());
        for at in inputs {
            assert_eq!(args[at - 2], "-protocol_whitelist");
            assert_eq!(args[at - 1], "file");
        }
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("http") || arg.contains("tcp"))
        );
    }
}

// ---- The arguments are data ----

#[test]
fn paths_stay_one_argument_each_whatever_they_hold() {
    let video = "/in/a \"b\"; calc.exe & $(x) 'y'.mp4";
    let out = Path::new("/out/ü ñ ♥ \"z\".mkv");
    let chosen = options(
        Some(video),
        Some("/in/-audio.m4a"),
        Container::Mkv,
        Codecs::default(),
    );
    let args = arguments(&chosen, out);

    assert!(args.contains(&OsString::from(video)));
    assert!(args.contains(&OsString::from("/in/-audio.m4a")));
    assert_eq!(args.last(), Some(&out.as_os_str().to_owned()));
}

#[test]
fn the_output_is_the_last_argument_and_the_frame_comes_first() {
    let args = run(&parts(Container::Mp4, "h264", "aac"));

    assert_eq!(args.last().map(String::as_str), Some("/out/clip.out"));
    assert_eq!(args[..BASE.len()], BASE);
}

#[test]
fn the_same_options_always_give_the_same_arguments() {
    let chosen = parts(Container::Mp4, "h264", "aac");

    assert_eq!(run(&chosen), run(&chosen));
}

#[test]
fn without_a_part_there_is_no_input_and_no_map() {
    let args = run(&options(None, None, Container::Mp4, Codecs::default()));

    assert_eq!(args[..BASE.len()], BASE);
    assert_eq!(args.last().map(String::as_str), Some("/out/clip.out"));
    assert!(!args.iter().any(|arg| arg == "-i" || arg == "-map"));
}

#[test]
fn cut_is_filled_by_another_ticket_and_does_not_change_the_arguments_yet() {
    let plain = parts(Container::Mp4, "h264", "aac");
    let mut filled = plain.clone();
    filled.cut = Some(1.0..2.0);

    assert_eq!(run(&filled), run(&plain));
}

// ---- XDWL-345: cover, metadata, parts left out ----

const LOCAL: [&str; 2] = ["-protocol_whitelist", "file"];

#[test]
fn metadata_is_an_input_and_gives_the_metadata_and_the_chapters_ac1() {
    let mut chosen = parts(Container::Mp4, "h264", "aac");
    chosen.metadata = Some(PathBuf::from("/in/meta.txt"));

    assert_eq!(
        run(&chosen),
        expected(&[
            "-protocol_whitelist",
            "file",
            "-i",
            "/in/video",
            "-protocol_whitelist",
            "file",
            "-i",
            "/in/audio",
            "-protocol_whitelist",
            "file",
            "-f",
            "ffmetadata",
            "-i",
            "/in/meta.txt",
            "-map",
            "0:v:0",
            "-map",
            "1:a",
            "-map_metadata",
            "2",
            "-map_chapters",
            "2",
            "-c",
            "copy",
            "-f",
            "mp4",
            "/out/clip.out",
        ])
    );
}

#[test]
fn a_cover_is_the_picture_that_a_player_shows_ac3() {
    let mut chosen = parts(Container::Mkv, "h264", "aac");
    chosen.cover = Some(PathBuf::from("/in/cover.jpg"));

    assert_eq!(
        run(&chosen),
        expected(&[
            "-protocol_whitelist",
            "file",
            "-i",
            "/in/video",
            "-protocol_whitelist",
            "file",
            "-i",
            "/in/audio",
            "-protocol_whitelist",
            "file",
            "-i",
            "/in/cover.jpg",
            "-map",
            "0:v:0",
            "-map",
            "1:a",
            "-map",
            "2:v",
            "-disposition:v:1",
            "attached_pic",
            "-c",
            "copy",
            "-f",
            "matroska",
            "/out/clip.out",
        ])
    );
}

#[test]
fn metadata_and_cover_together_count_their_inputs_in_order() {
    let mut chosen = options(
        Some("/in/video"),
        None,
        Container::Mp4,
        codecs(Some("h264"), None),
    );
    chosen.metadata = Some(PathBuf::from("/in/meta.txt"));
    chosen.cover = Some(PathBuf::from("/in/cover.jpg"));

    let args = run(&chosen);

    assert!(has_pair(&args, "-map", "2:v"));
    assert!(has_pair(&args, "-map_metadata", "1"));
    assert!(has_pair(&args, "-map_chapters", "1"));
    assert!(has_pair(&args, "-disposition:v:1", "attached_pic"));
}

#[test]
fn a_cover_of_mp3_is_copied_and_the_sound_is_made() {
    let mut chosen = options(
        None,
        Some("/in/audio"),
        Container::Mp4,
        codecs(None, Some("opus")),
    );
    chosen.cover = Some(PathBuf::from("/in/cover.jpg"));

    let args = run(&chosen);

    assert!(has_pair(&args, "-map", "1:v"));
    assert!(has_pair(&args, "-disposition:v:0", "attached_pic"));
    assert!(has_pair(&args, "-c:a", "libmp3lame"));
    assert!(has_pair(&args, "-c:v", "copy"));
}

#[test]
fn mp3_that_is_copied_needs_no_extra_codec_for_the_cover() {
    let mut chosen = options(
        None,
        Some("/in/audio"),
        Container::Mp4,
        codecs(None, Some("mp3")),
    );
    chosen.cover = Some(PathBuf::from("/in/cover.jpg"));

    let args = run(&chosen);

    assert!(has_pair(&args, "-c", "copy"));
    assert!(!args.iter().any(|arg| arg == "-c:v"));
}

#[test]
fn parts_to_remove_are_read_through_their_lists_ac2() {
    let mut chosen = parts(Container::Mp4, "h264", "aac");
    chosen.remove = vec![10.0..20.0];

    assert_eq!(
        run(&chosen),
        expected(&[
            "-protocol_whitelist",
            "file",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            "/out/clip.out.video.concat",
            "-protocol_whitelist",
            "file",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            "/out/clip.out.audio.concat",
            "-map",
            "0:v:0",
            "-map",
            "1:a",
            "-c",
            "copy",
            "-f",
            "mp4",
            "/out/clip.out",
        ])
    );
}

#[test]
fn a_part_that_is_absent_has_no_list() {
    let mut chosen = options(
        None,
        Some("/in/audio"),
        Container::Mp4,
        codecs(None, Some("mp3")),
    );
    chosen.remove = vec![1.0..2.0];

    let args = run(&chosen);

    assert!(args.iter().any(|arg| arg == "/out/clip.out.audio.concat"));
    assert!(!args.iter().any(|arg| arg.ends_with("video.concat")));
}

#[test]
fn parts_that_are_empty_or_no_numbers_remove_nothing() {
    let plain = parts(Container::Mp4, "h264", "aac");
    let mut chosen = plain.clone();
    chosen.remove = vec![5.0..5.0, 9.0..3.0, f64::NAN..4.0, 1.0..f64::NAN, -3.0..-1.0];

    assert_eq!(run(&chosen), run(&plain));
    assert_eq!(LOCAL.len(), 2);
}
