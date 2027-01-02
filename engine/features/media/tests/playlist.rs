//! Integration and unit-style tests for XDWL-344 (playlist and channel entries).
//!
//! No test touches the network: all tests feed `yt-dlp -J` (flat and full) JSON directly into
//! [`xd_feature_media::app::playlist::list`].

use serde_json::{Value, json};
use xd_feature_media::app::playlist::{
    MAX_ENTRIES, PlaylistEntry, REASON_DELETED, REASON_PRIVATE, REASON_UNAVAILABLE, list,
};

fn flat_entry(n: usize) -> Value {
    json!({
        "_type": "url",
        "id": format!("vid_{n:04}"),
        "title": format!("Video {n:02}"),
        "url": format!("https://www.youtube.com/watch?v=vid_{n:04}"),
        "availability": "public"
    })
}

fn mixed_fifty_entry(n: usize) -> Value {
    match n {
        // Flat yt-dlp often keeps the watch URL alongside [Private video] and availability "private"
        5 => json!({
            "_type": "url",
            "id": "priv_0005",
            "title": "[Private video]",
            "url": "https://www.youtube.com/watch?v=priv_0005",
            "availability": "private"
        }),
        // Private entry with url null
        23 => json!({
            "id": "priv_0023",
            "title": "[Private video]",
            "url": null,
            "availability": "private"
        }),
        // Private entry identified by availability even with a custom title
        48 => json!({
            "id": "priv_0048",
            "title": "Hidden Episode 48",
            "webpage_url": "https://www.youtube.com/watch?v=priv_0048",
            "availability": "private"
        }),
        _ => flat_entry(n),
    }
}

#[test]
fn test_playlist_missing_private_videos_named_and_rest_kept_ac1() {
    let entries: Vec<Value> = (1..=50).map(mixed_fifty_entry).collect();
    let payload = json!({
        "_type": "playlist",
        "title": "Mixed Playlist",
        "entries": entries
    })
    .to_string();

    let result = list(&payload).expect("playlist with private videos must succeed");
    assert_eq!(result.len(), 50);

    let usable: Vec<&PlaylistEntry> = result.iter().filter(|e| e.link.is_some()).collect();
    let private: Vec<&PlaylistEntry> = result.iter().filter(|e| e.link.is_none()).collect();
    assert_eq!(usable.len(), 47);
    assert_eq!(private.len(), 3);

    let private_indices: Vec<u32> = private.iter().map(|e| e.index).collect();
    assert_eq!(private_indices, vec![5, 23, 48]);
    assert!(
        private
            .iter()
            .all(|e| e.reason.as_deref() == Some("riêng tư")
                && e.reason.as_deref() == Some(REASON_PRIVATE))
    );
    assert!(usable.iter().all(|e| e.reason.is_none()));
    assert_eq!(result[47].title, "Hidden Episode 48");
    assert_eq!(result[49].index, 50);
    assert_eq!(
        result[49].link.as_deref(),
        Some("https://www.youtube.com/watch?v=vid_0050")
    );
}

#[test]
fn test_playlist_fifty_entries_listed_in_order_with_titles_ac2() {
    let entries: Vec<Value> = (1..=50)
        .map(|n| {
            // Mix full (-J with webpage_url) and flat (--flat-playlist -J with url)
            if n % 2 == 0 {
                json!({
                    "id": format!("full_{n:04}"),
                    "title": format!("Episode {n}: Full Entry"),
                    "webpage_url": format!("https://www.youtube.com/watch?v=full_{n:04}"),
                    "url": format!("https://cdn.example.com/temp_{n:04}.mp4"),
                    "availability": "public"
                })
            } else {
                json!({
                    "_type": "url",
                    "id": format!("flat_{n:04}"),
                    "title": format!("Episode {n}: Flat Entry"),
                    "url": format!("https://www.youtube.com/watch?v=flat_{n:04}")
                })
            }
        })
        .collect();

    let payload = json!({
        "_type": "playlist",
        "title": "Season 1",
        "entries": entries
    })
    .to_string();

    let result = list(&payload).expect("50-entry playlist");
    assert_eq!(result.len(), 50);

    for (pos, entry) in result.iter().enumerate() {
        let n = pos + 1;
        assert_eq!(entry.index, n as u32);
        assert!(entry.reason.is_none());
        if n % 2 == 0 {
            assert_eq!(entry.title, format!("Episode {n}: Full Entry"));
            assert_eq!(
                entry.link.as_deref(),
                Some(format!("https://www.youtube.com/watch?v=full_{n:04}").as_str())
            );
        } else {
            assert_eq!(entry.title, format!("Episode {n}: Flat Entry"));
            assert_eq!(
                entry.link.as_deref(),
                Some(format!("https://www.youtube.com/watch?v=flat_{n:04}").as_str())
            );
        }
    }
}

#[test]
fn test_playlist_unavailable_variants_get_clear_reasons() {
    let payload = json!({
        "_type": "playlist",
        "entries": [
            {
                "title": "[Private video]",
                "url": "https://www.youtube.com/watch?v=p1"
            },
            {
                "title": "[Deleted video]",
                "url": "https://www.youtube.com/watch?v=d1"
            },
            {
                "title": "[Unavailable video]",
                "url": null
            },
            {
                "title": "No link at all",
                "url": null
            },
            {
                "title": "Non-HTTP link",
                "webpage_url": "ftp://example.com/v.mp4",
                "url": "javascript:alert(1)"
            },
            null,
            {
                "title": "Invalid webpage falls back to url",
                "webpage_url": "not-a-url",
                "url": "https://www.youtube.com/watch?v=ok1"
            }
        ]
    })
    .to_string();

    let result = list(&payload).expect("playlist with unavailable variants");
    assert_eq!(
        result,
        vec![
            PlaylistEntry {
                index: 1,
                title: "[Private video]".into(),
                link: None,
                reason: Some(REASON_PRIVATE.into()),
            },
            PlaylistEntry {
                index: 2,
                title: "[Deleted video]".into(),
                link: None,
                reason: Some(REASON_DELETED.into()),
            },
            PlaylistEntry {
                index: 3,
                title: "[Unavailable video]".into(),
                link: None,
                reason: Some(REASON_UNAVAILABLE.into()),
            },
            PlaylistEntry {
                index: 4,
                title: "No link at all".into(),
                link: None,
                reason: Some(REASON_UNAVAILABLE.into()),
            },
            PlaylistEntry {
                index: 5,
                title: "Non-HTTP link".into(),
                link: None,
                reason: Some(REASON_UNAVAILABLE.into()),
            },
            PlaylistEntry {
                index: 6,
                title: "#6".into(),
                link: None,
                reason: Some(REASON_UNAVAILABLE.into()),
            },
            PlaylistEntry {
                index: 7,
                title: "Invalid webpage falls back to url".into(),
                link: Some("https://www.youtube.com/watch?v=ok1".into()),
                reason: None,
            },
        ]
    );
}

#[test]
fn test_playlist_blank_and_missing_titles_fall_back_cleanly() {
    let payload = json!({
        "_type": "playlist",
        "entries": [
            {
                "id": "id_from_fallback",
                "title": "   \t  ",
                "url": "https://www.youtube.com/watch?v=id_from_fallback"
            },
            {
                "id": "   ",
                "title": "",
                "url": "https://www.youtube.com/watch?v=untitled_2"
            },
            {
                "title": null,
                "url": null
            },
            {
                "title": "  Trimmed Title  ",
                "url": "https://www.youtube.com/watch?v=trimmed_4"
            }
        ]
    })
    .to_string();

    let result = list(&payload).expect("blank titles");
    let titles: Vec<&str> = result.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(
        titles,
        vec!["id_from_fallback", "#2", "#3", "Trimmed Title"]
    );
    assert_eq!(result[2].link, None);
    assert_eq!(result[2].reason.as_deref(), Some(REASON_UNAVAILABLE));
}

#[test]
fn test_playlist_nested_channel_tabs_flatten_in_order_without_panic() {
    let payload = json!({
        "_type": "playlist",
        "title": "Example Channel",
        "entries": [
            {
                "_type": "playlist",
                "title": "Videos",
                "entries": [
                    { "title": "V1", "url": "https://www.youtube.com/watch?v=v1", "playlist_index": 1 },
                    { "title": "V2", "url": "https://www.youtube.com/watch?v=v2", "playlist_index": 2 }
                ]
            },
            {
                "_type": "playlist",
                "title": "Empty Tab",
                "entries": []
            },
            {
                "_type": "multi_video",
                "title": "Empty Multi",
                "entries": []
            },
            {
                "title": "Nested Without Type",
                "entries": [
                    {
                        "_type": "playlist",
                        "title": "Deep Tab",
                        "entries": [
                            { "title": "D1", "url": "https://www.youtube.com/watch?v=d1" }
                        ]
                    },
                    { "title": "S1", "url": "https://www.youtube.com/watch?v=s1", "entries": [] }
                ]
            }
        ]
    })
    .to_string();

    let result = list(&payload).expect("nested channel tabs");
    let summary: Vec<(u32, &str, Option<&str>)> = result
        .iter()
        .map(|e| (e.index, e.title.as_str(), e.link.as_deref()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, "V1", Some("https://www.youtube.com/watch?v=v1")),
            (2, "V2", Some("https://www.youtube.com/watch?v=v2")),
            (3, "D1", Some("https://www.youtube.com/watch?v=d1")),
            (4, "S1", Some("https://www.youtube.com/watch?v=s1")),
        ]
    );
}

#[test]
fn test_playlist_missing_and_gapped_playlist_index_yields_contiguous_positions() {
    let payload = json!({
        "_type": "playlist",
        "entries": [
            { "playlist_index": 1, "title": "First", "url": "https://www.youtube.com/watch?v=a" },
            { "playlist_index": 4, "title": "After Gap", "url": "https://www.youtube.com/watch?v=b" },
            { "playlist_index": null, "title": "Null Index", "url": "https://www.youtube.com/watch?v=c" },
            { "title": "Missing Index", "url": "https://www.youtube.com/watch?v=d" }
        ]
    })
    .to_string();

    let result = list(&payload).expect("gapped indices");
    let indices: Vec<u32> = result.iter().map(|e| e.index).collect();
    assert_eq!(indices, vec![1, 2, 3, 4]);
}

#[test]
fn test_playlist_truncates_at_five_thousand_entries() {
    assert_eq!(MAX_ENTRIES, 5_000);
    let entries: Vec<Value> = (1..=5_010).map(flat_entry).collect();
    let payload = json!({
        "_type": "playlist",
        "title": "Huge Channel",
        "entries": entries
    })
    .to_string();

    let result = list(&payload).expect("huge playlist truncated");
    assert_eq!(result.len(), 5_000);
    assert_eq!(result[0].index, 1);
    assert_eq!(result[0].title, "Video 01");
    assert_eq!(result[4_999].index, 5_000);
    assert_eq!(result[4_999].title, "Video 5000");
}

#[test]
fn test_playlist_rejects_invalid_and_empty_inputs() {
    for bad in [
        "",
        "{not json",
        "[]",
        "null",
        "42",
        "\"text\"",
        r#"{"entries": 123}"#,
        r#"{"entries": ["not-an-object"]}"#,
    ] {
        assert_eq!(
            list(bad).expect_err("must be damaged").code,
            "media.damaged",
            "input: {bad}"
        );
    }

    for empty in [
        "{}",
        r#"{"_type": "playlist", "entries": []}"#,
        r#"{"_type": "playlist", "entries": null}"#,
        r#"{"_type": "playlist", "entries": [{"_type": "playlist", "entries": []}]}"#,
    ] {
        assert_eq!(
            list(empty).expect_err("must be empty").code,
            "media.empty",
            "input: {empty}"
        );
    }
}
