use std::sync::atomic::Ordering;
use xd_platform_notify::fake::FakeNotifier;
use xd_platform_notify::{Notice, Notifier, NotifyError, SystemNotifier, system};

fn notice() -> Notice {
    Notice {
        title: "t".into(),
        body: "b".into(),
        download: Some("d1".into()),
    }
}

#[tokio::test]
async fn fake_records_what_was_sent() {
    let notifier = FakeNotifier::default();
    notifier.send(&notice()).await.unwrap();
    assert_eq!(*notifier.sent.lock().unwrap(), [notice()]);
}

#[tokio::test]
async fn real_adapter_is_unavailable() {
    let error = system().send(&notice()).await.unwrap_err();
    assert_eq!(error, NotifyError::Unavailable { detail: None });
    assert_eq!(error.code(), "notify.unavailable");
}

#[test]
fn codes_of_the_errors() {
    assert_eq!(
        NotifyError::Blocked {
            detail: Some("x".into())
        }
        .code(),
        "notify.blocked"
    );
}

#[test]
fn the_system_notifier_is_a_notifier_that_starts_silent() {
    fn is_a_notifier(_: &(impl Notifier + 'static)) {}
    let notifier = SystemNotifier::default().on_click(|_| ());
    is_a_notifier(&notifier);
    assert!(!notifier.sound.load(Ordering::SeqCst));
    notifier.sound.store(true, Ordering::SeqCst);
    assert!(notifier.sound.load(Ordering::SeqCst));
}
