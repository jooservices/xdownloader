//! Pure HTML link extraction tests (`XDWL-279`).

use url::Url;
use xd_core::source::{FoundKind, Purpose};
use xd_feature_capture::domain::links::{MAX_LINKS, links, title};

#[test]
fn test_links_extracts_anchors_images_and_sources_in_order_without_duplicates() {
    let html = r##"
        <html>
          <head><title>  Release   Downloads  </title></head>
          <body>
            <a href="files/app-win-x64.msi">Windows Installer</a>
            <a href="/files/app-win-x64.msi#mirror">Duplicate with fragment</a>
            <a href="#top">Jump to top</a>
            <a href="javascript:void(0)">JS</a>
            <a href="mailto:user@example.com">Mail</a>
            <img src="images/hero.png" alt="Hero">
            <img srcset="images/a.webp 1x, images/b.webp 2x">
            <picture>
              <source srcset="images/c.avif 2x, images/hero.png 1x">
            </picture>
            <video src="media/demo.mp4">
              <source src="media/demo.webm" type="video/webm">
            </video>
            <audio src="https://cdn.example.com/clip.mp3"></audio>
            <a href="docs/guide.html">Guide</a>
            <a href="https://example.com/dl?id=1" download="custom.zip">Custom</a>
          </body>
        </html>
    "##;
    let base = Url::parse("https://example.com/releases/v1/index.html").unwrap();
    assert_eq!(title(html).as_deref(), Some("Release Downloads"));

    let found = links(html, &base);
    let summary: Vec<(&str, &str, FoundKind)> = found
        .iter()
        .map(|f| (f.request.link.as_str(), f.name.as_str(), f.kind))
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                "https://example.com/releases/v1/files/app-win-x64.msi",
                "app-win-x64.msi",
                FoundKind::File
            ),
            (
                "https://example.com/files/app-win-x64.msi",
                "app-win-x64.msi",
                FoundKind::File
            ),
            (
                "https://example.com/releases/v1/images/hero.png",
                "hero.png",
                FoundKind::Image
            ),
            (
                "https://example.com/releases/v1/images/a.webp",
                "a.webp",
                FoundKind::Image
            ),
            (
                "https://example.com/releases/v1/images/b.webp",
                "b.webp",
                FoundKind::Image
            ),
            (
                "https://example.com/releases/v1/images/c.avif",
                "c.avif",
                FoundKind::Image
            ),
            (
                "https://example.com/releases/v1/media/demo.mp4",
                "demo.mp4",
                FoundKind::Media
            ),
            (
                "https://example.com/releases/v1/media/demo.webm",
                "demo.webm",
                FoundKind::Media
            ),
            (
                "https://cdn.example.com/clip.mp3",
                "clip.mp3",
                FoundKind::Media
            ),
            (
                "https://example.com/releases/v1/docs/guide.html",
                "guide.html",
                FoundKind::Page
            ),
            ("https://example.com/dl?id=1", "custom.zip", FoundKind::File),
        ]
    );
    for item in &found {
        assert_eq!(item.size, None);
        assert_eq!(item.request.page.as_deref(), Some(base.as_str()));
        assert_eq!(item.request.purpose, Purpose::Page);
    }
}

#[test]
fn test_links_respects_base_tag_and_decodes_vietnamese_names() {
    let html = r#"
        <html>
          <head><base href="https://files.example.com/course/"></head>
          <body>
            <a href="B%C3%A0i%20gi%E1%BA%A3ng.pdf">Lecture</a>
            <a href="https://other.example.com/">Home</a>
          </body>
        </html>
    "#;
    let base = Url::parse("https://example.com/page").unwrap();
    let found = links(html, &base);
    assert_eq!(found.len(), 2);
    assert_eq!(
        found[0].request.link,
        "https://files.example.com/course/B%C3%A0i%20gi%E1%BA%A3ng.pdf"
    );
    assert_eq!(found[0].name, "B\u{e0}i gi\u{1ea3}ng.pdf");
    assert_eq!(found[1].request.link, "https://other.example.com/");
    assert_eq!(found[1].name, "Home");
    assert_eq!(found[1].kind, FoundKind::Page);
}

#[test]
fn test_links_caps_at_5000_entries() {
    let mut html = String::from("<html><body>");
    for i in 0..5_050 {
        html.push_str(&format!("<a href=\"/file-{i}.bin\">f{i}</a>"));
    }
    html.push_str("</body></html>");
    let base = Url::parse("https://example.com/").unwrap();
    let found = links(&html, &base);
    assert_eq!(found.len(), MAX_LINKS);
    assert_eq!(found[0].request.link, "https://example.com/file-0.bin");
    assert_eq!(
        found[MAX_LINKS - 1].request.link,
        format!("https://example.com/file-{}.bin", MAX_LINKS - 1)
    );
}

#[test]
fn test_links_fallbacks_and_edge_cases() {
    let html = r#"
        <html><body>
            <img src="https://example.com/" alt="Site Logo">
            <a href="https://other.example.com/"></a>
            <video><source src="/clip.bin"></video>
            <picture><source src="/pic.bin"></picture>
            <a href="/weird%ZZname.zip">Weird</a>
        </body></html>
    "#;
    let base = Url::parse("https://example.com/index.html").unwrap();
    assert_eq!(title(html), None);
    let found = links(html, &base);
    let summary: Vec<(&str, &str, FoundKind)> = found
        .iter()
        .map(|f| (f.request.link.as_str(), f.name.as_str(), f.kind))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("https://example.com/", "Site Logo", FoundKind::Image),
            (
                "https://other.example.com/",
                "other.example.com",
                FoundKind::Page
            ),
            ("https://example.com/clip.bin", "clip.bin", FoundKind::Media),
            ("https://example.com/pic.bin", "pic.bin", FoundKind::Image),
            (
                "https://example.com/weird%ZZname.zip",
                "weird%ZZname.zip",
                FoundKind::File
            ),
        ]
    );
}
