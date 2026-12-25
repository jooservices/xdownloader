//! Placeholders for private names, and putting the real names back.
use std::collections::BTreeMap;

use xd_assist::{Hidden, KnownNames, hide_for_ai, put_back};

const LINK: &str = "https://files.example/secret/report.pdf?token=abc";
const FILE: &str = "report.pdf";
const USER: &str = "ada";
const FOLDER: &str = "C:/Users/ada/Downloads";

fn known() -> KnownNames {
    KnownNames {
        links: vec![LINK.to_owned(), String::new(), LINK.to_owned()],
        files: vec![FILE.to_owned(), LINK.to_owned()],
        users: vec![USER.to_owned()],
        folders: vec![FOLDER.to_owned()],
    }
}

fn log() -> String {
    format!("failed {LINK} saved as {FOLDER}/{FILE} for {USER} 日é😀")
}

#[test]
fn a_log_loses_its_link_its_file_its_user_and_its_folder() {
    let hidden = hide_for_ai(&log(), &known());
    assert!(!hidden.text.contains(LINK));
    assert!(!hidden.text.contains(FILE));
    assert!(!hidden.text.contains(USER));
    assert!(!hidden.text.contains(FOLDER));
    assert_eq!(hidden.names.get("LINK_1").map(String::as_str), Some(LINK));
    assert_eq!(hidden.names.get("FILE_1").map(String::as_str), Some(FILE));
    assert_eq!(hidden.names.get("USER_1").map(String::as_str), Some(USER));
    assert_eq!(
        hidden.names.get("FOLDER_1").map(String::as_str),
        Some(FOLDER)
    );
    assert_eq!(put_back(&hidden.text, &hidden.names), log());
}

#[test]
fn the_same_name_keeps_one_placeholder_and_numbering_follows_the_text() {
    let names = KnownNames {
        links: vec![
            "https://b.example".to_owned(),
            "https://a.example".to_owned(),
        ],
        ..KnownNames::default()
    };
    let hidden = hide_for_ai(
        "see https://b.example then https://b.example and https://a.example",
        &names,
    );
    assert_eq!(hidden.text, "see LINK_1 then LINK_1 and LINK_2");
    assert_eq!(hidden.names["LINK_1"], "https://b.example");
    assert_eq!(hidden.names["LINK_2"], "https://a.example");
}

#[test]
fn a_longer_name_wins_and_a_shorter_one_does_not_replace_it() {
    let longer = KnownNames {
        links: vec!["ab".to_owned()],
        files: vec!["abcdef".to_owned(), "zz".to_owned()],
        ..KnownNames::default()
    };
    assert_eq!(hide_for_ai("xabcdef", &longer).text, "xFILE_1");
    let shorter_later = KnownNames {
        links: vec!["abcdef".to_owned()],
        files: vec!["abc".to_owned()],
        ..KnownNames::default()
    };
    assert_eq!(hide_for_ai("abcdef", &shorter_later).text, "LINK_1");
}

#[test]
fn an_empty_text_and_unknown_names_stay_empty() {
    let hidden = hide_for_ai("", &known());
    assert_eq!(
        hidden,
        Hidden {
            text: String::new(),
            names: BTreeMap::new()
        }
    );
    let plain = hide_for_ai("nothing private", &KnownNames::default());
    assert_eq!(plain.text, "nothing private");
    assert!(plain.names.is_empty());
}

#[test]
fn a_longer_placeholder_is_put_back_whole() {
    let mut names = BTreeMap::new();
    names.insert("LINK_1".to_owned(), "one".to_owned());
    names.insert("LINK_10".to_owned(), "ten".to_owned());
    names.insert("FILE_1".to_owned(), "file".to_owned());
    assert_eq!(
        put_back("LINK_10 then LINK_1 and FILE_1.", &names),
        "ten then one and file."
    );
    assert_eq!(put_back("", &names), "");
    assert_eq!(put_back("no token 日", &BTreeMap::new()), "no token 日");
}
