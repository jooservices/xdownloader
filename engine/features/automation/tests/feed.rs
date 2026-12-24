//! Reading of feeds: RSS 2.0 and Atom, entries with errors, and the ids that were seen.

use std::collections::HashSet;

use xd_feature_automation::app::feed::{FeedError, FeedItem, parse, unseen};

fn rss(items: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>T</title>\
         <link>https://example.test/</link><description>d</description>{items}</channel></rss>"
    )
}

fn entry(n: usize) -> String {
    format!(
        "<item><title>Item {n}</title><link>https://example.test/{n}</link>\
         <guid>id-{n}</guid></item>"
    )
}

fn ten() -> String {
    rss(&(0..10).map(entry).collect::<String>())
}

fn seen_of(items: &[FeedItem]) -> HashSet<String> {
    items.iter().map(|item| item.id.clone()).collect()
}

#[test]
fn a_feed_read_twice_adds_nothing_the_second_time() {
    let items = parse(&ten()).unwrap();
    assert_eq!(items.len(), 10);
    assert_eq!(unseen(&items, &HashSet::new()).len(), 10);
    let again = parse(&ten()).unwrap();
    assert!(unseen(&again, &seen_of(&items)).is_empty());
}

#[test]
fn an_entry_without_a_link_is_dropped_and_the_other_nine_are_used() {
    let mut body: String = (0..9).map(entry).collect();
    body.push_str("<item><title>No link</title><guid>broken</guid></item>");
    let items = parse(&rss(&body)).unwrap();
    assert_eq!(items.len(), 9);
    assert!(items.iter().all(|item| item.id != "broken"));
}

#[test]
fn the_id_is_the_guid_else_the_link() {
    let body = "<item><link>https://example.test/a</link><guid>g-a</guid></item>\
                <item><link>https://example.test/b</link></item>";
    let items = parse(&rss(body)).unwrap();
    assert_eq!(items[0].id, "g-a");
    assert_eq!(items[1].id, "https://example.test/b");
    assert_eq!(items[1].link, "https://example.test/b");
}

#[test]
fn the_enclosure_and_the_date_are_read_from_rss() {
    let body = "<item><title>Ep</title><link>https://example.test/ep</link><guid>e</guid>\
                <pubDate>Thu, 01 Jan 1970 00:00:10 GMT</pubDate>\
                <enclosure url=\"https://example.test/ep.mp3\" length=\"1\" type=\"audio/mpeg\"/>\
                </item><item><link>https://example.test/plain</link></item>";
    let items = parse(&rss(body)).unwrap();
    assert_eq!(items[0].title, "Ep");
    assert_eq!(
        items[0].enclosure.as_deref(),
        Some("https://example.test/ep.mp3")
    );
    assert_eq!(items[0].at, Some(10_000));
    assert_eq!(items[1].title, "");
    assert_eq!(items[1].enclosure, None);
    assert_eq!(items[1].at, None);
}

const ATOM: &str = "<?xml version=\"1.0\"?><feed xmlns=\"http://www.w3.org/2005/Atom\">\
    <title>T</title><id>feed</id><updated>1970-01-01T00:00:20Z</updated>\
    <entry><title>One</title><id>urn:one</id><updated>1970-01-01T00:00:20Z</updated>\
    <link href=\"https://example.test/one\"/>\
    <link rel=\"enclosure\" href=\"https://example.test/one.mp4\"/></entry>\
    <entry><title>Two</title><id>urn:two</id><updated>1970-01-01T00:00:30Z</updated>\
    <link rel=\"enclosure\" href=\"https://example.test/two.mp4\"/></entry></feed>";

#[test]
fn atom_gives_the_enclosure_link_and_skips_an_entry_with_only_an_enclosure() {
    let items = parse(ATOM).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "urn:one");
    assert_eq!(items[0].link, "https://example.test/one");
    assert_eq!(
        items[0].enclosure.as_deref(),
        Some("https://example.test/one.mp4")
    );
    assert_eq!(items[0].at, Some(20_000));
}

#[test]
fn text_that_is_not_a_feed_is_refused() {
    assert_eq!(
        parse("<html><body>no</body></html>"),
        Err(FeedError::NotAFeed)
    );
    assert_eq!(parse(""), Err(FeedError::NotAFeed));
}

#[test]
fn unseen_keeps_the_order_and_only_new_ids() {
    let items = parse(&ten()).unwrap();
    let seen: HashSet<String> = ["id-0", "id-5"].iter().map(ToString::to_string).collect();
    let fresh: Vec<&str> = unseen(&items, &seen)
        .iter()
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(fresh.len(), 8);
    assert_eq!(fresh[0], "id-1");
}
