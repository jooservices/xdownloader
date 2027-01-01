//! Tests for the OS clipboard trait, system adapter, and test fake.
use xd_platform_os::clipboard::{Clipboard, SystemClipboard, system};
use xd_platform_os::fake::FakeClipboard;

#[tokio::test]
async fn test_fake_clipboard_returns_text_and_counts_reads() {
    let empty = FakeClipboard::default();
    assert_eq!(empty.reads(), 0);
    assert_eq!(empty.text().await, None);
    assert_eq!(empty.reads(), 1);

    let clip = FakeClipboard::with_text("https://a.com/x.zip");
    assert_eq!(clip.text().await.as_deref(), Some("https://a.com/x.zip"));
    assert_eq!(clip.reads(), 1);

    clip.set(None);
    assert_eq!(clip.text().await, None);
    assert_eq!(clip.reads(), 2);

    clip.set(Some("https://b.com/y.pdf".to_owned()));
    assert_eq!(clip.text().await.as_deref(), Some("https://b.com/y.pdf"));
    assert_eq!(clip.reads(), 3);
}

#[tokio::test]
async fn test_system_clipboard_fails_soft_without_panicking() {
    let boxed = system();
    let from_box = boxed.text().await;
    let direct = SystemClipboard.text().await;

    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        assert_eq!(from_box, None);
        assert_eq!(direct, None);
    }

    let _ = (from_box, direct);
}
