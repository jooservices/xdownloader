//! Tests of what every system shares: what is handed to the system, the click, the answers and the limits.
//! The system itself is a script here; `tests/freedesktop.rs` runs the real adapter against a private service.
use super::*;
use crate::native::{Slot, classify};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

/// A system that answers what a test says and keeps what it was given.
#[derive(Default)]
struct Scripted {
    shown: Mutex<Vec<Toast>>,
    clicks: Mutex<Vec<Click>>,
    answer: Option<NotifyError>,
    pause: Duration,
    falls_over: bool,
}

impl Backend for Scripted {
    fn show(&self, toast: &Toast, on_click: Option<Click>) -> Result<(), NotifyError> {
        self.shown.lock().unwrap().push(toast.clone());
        self.clicks.lock().unwrap().extend(on_click);
        std::thread::sleep(self.pause);
        assert!(!self.falls_over, "the system fell over");
        self.answer.clone().map_or(Ok(()), Err)
    }
}

fn notice() -> Notice {
    Notice {
        title: "Download finished".into(),
        body: "report.pdf".into(),
        download: Some("dl_1".into()),
    }
}

fn notifier(system: Scripted) -> (SystemNotifier, Arc<Scripted>) {
    let system = Arc::new(system);
    (SystemNotifier::over(system.clone()), system)
}

fn blocked() -> NotifyError {
    NotifyError::Blocked {
        detail: Some("org.freedesktop.DBus.Error.AccessDenied".into()),
    }
}

#[tokio::test]
async fn a_finished_file_shows_one_message_with_its_name_ac2() {
    let (notifier, system) = notifier(Scripted::default());
    notifier.send(&notice()).await.unwrap();
    let shown = system.shown.lock().unwrap();
    assert_eq!(
        *shown,
        [Toast {
            title: "Download finished".into(),
            body: "report.pdf".into(),
            sound: false
        }]
    );
}

#[tokio::test]
async fn a_click_calls_the_handler_with_the_id_of_the_download_ac2() {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let seen = opened.clone();
    let (notifier, system) = notifier(Scripted::default());
    let notifier = notifier.on_click(move |id| seen.lock().unwrap().push(id.to_owned()));
    notifier.send(&notice()).await.unwrap();
    assert!(opened.lock().unwrap().is_empty(), "nobody has clicked yet");
    let click = system.clicks.lock().unwrap().pop().unwrap();
    click();
    assert_eq!(*opened.lock().unwrap(), ["dl_1"]);
}

#[tokio::test]
async fn a_message_about_no_download_cannot_be_clicked_ac2() {
    let (notifier, system) = notifier(Scripted::default());
    let notifier = notifier.on_click(|_| ());
    let mut general = notice();
    general.download = None;
    notifier.send(&general).await.unwrap();
    assert!(system.clicks.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_handler_there_is_nothing_to_click_ac2() {
    let (notifier, system) = notifier(Scripted::default());
    notifier.send(&notice()).await.unwrap();
    assert!(system.clicks.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_blocked_system_gives_notify_blocked_and_nothing_fails_ac1() {
    let (notifier, system) = notifier(Scripted {
        answer: Some(blocked()),
        ..Scripted::default()
    });
    let error = notifier.send(&notice()).await.unwrap_err();
    assert_eq!(error, blocked());
    assert_eq!(error.code(), "notify.blocked");
    // The caller carries on: the next message is tried again and the notifier is unharmed.
    notifier.send(&notice()).await.unwrap_err();
    assert_eq!(system.shown.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_system_without_a_service_gives_notify_unavailable() {
    let none = NotifyError::Unavailable { detail: None };
    let (notifier, _) = notifier(Scripted {
        answer: Some(none.clone()),
        ..Scripted::default()
    });
    let error = notifier.send(&notice()).await.unwrap_err();
    assert_eq!(error, none);
    assert_eq!(error.code(), "notify.unavailable");
}

#[tokio::test]
async fn the_sound_flag_is_read_at_every_message() {
    let (notifier, system) = notifier(Scripted::default());
    assert!(
        !notifier.sound.load(Ordering::SeqCst),
        "silent at the start"
    );
    notifier.send(&notice()).await.unwrap();
    notifier.sound.store(true, Ordering::SeqCst);
    notifier.send(&notice()).await.unwrap();
    notifier.sound.store(false, Ordering::SeqCst);
    notifier.send(&notice()).await.unwrap();
    let sounds: Vec<bool> = system
        .shown
        .lock()
        .unwrap()
        .iter()
        .map(|t| t.sound)
        .collect();
    assert_eq!(sounds, [false, true, false]);
}

#[tokio::test]
async fn a_system_that_falls_over_gives_unavailable_and_the_engine_lives() {
    let (notifier, _) = notifier(Scripted {
        falls_over: true,
        ..Scripted::default()
    });
    let error = notifier.send(&notice()).await.unwrap_err();
    assert_eq!(error, NotifyError::Unavailable { detail: None });
}

#[tokio::test]
async fn a_system_that_does_not_answer_in_time_gives_unavailable() {
    let (mut notifier, _) = notifier(Scripted {
        pause: Duration::from_millis(400),
        ..Scripted::default()
    });
    notifier.limit = Duration::from_millis(20);
    let error = notifier.send(&notice()).await.unwrap_err();
    assert_eq!(error, NotifyError::Unavailable { detail: None });
}

#[test]
fn the_limit_to_wait_for_the_system_is_ten_seconds() {
    assert_eq!(SystemNotifier::new().limit, Duration::from_secs(10));
}

#[test]
fn a_new_notifier_is_silent_and_is_the_default() {
    assert!(!SystemNotifier::new().sound.load(Ordering::SeqCst));
    assert!(!SystemNotifier::default().sound.load(Ordering::SeqCst));
}

#[test]
fn the_system_says_blocked_only_with_a_mark_of_this_system() {
    let marks = ["0x80070005", "AccessDenied"];
    let said = "org.freedesktop.DBus.Error.AccessDenied: Rejected send message";
    assert_eq!(
        classify(said, &marks),
        NotifyError::Blocked {
            detail: Some("org.freedesktop.DBus.Error.AccessDenied".into())
        }
    );
    assert_eq!(
        classify("Error { code: HRESULT(0x80070005) }", &marks),
        NotifyError::Blocked { detail: None }
    );
    assert_eq!(
        classify(
            "org.freedesktop.DBus.Error.ServiceUnknown: No owner",
            &marks
        ),
        NotifyError::Unavailable {
            detail: Some("org.freedesktop.DBus.Error.ServiceUnknown".into())
        }
    );
    assert_eq!(
        classify("anything", &[]),
        NotifyError::Unavailable { detail: None }
    );
}

#[test]
fn the_detail_is_a_code_of_the_service_and_never_free_text() {
    // The text of a service may repeat the message, so it can hold the name of a file of the user.
    for said in [
        "Cannot show report-of-anna.pdf: no way",
        "report-of-anna.pdf: not allowed",
        "I/O error: No such file or directory",
        "failed to connect to `unix:path=/run/user/1000/bus`: refused",
        "Error { code: HRESULT(0x80070005), message: \"Access is denied.\" }",
        "x.Error.a b: spaces make it text",
        "abc.def: plain words that name no error",
        "no colon at all",
        "",
    ] {
        assert_eq!(
            classify(said, &[]),
            NotifyError::Unavailable { detail: None },
            "{said}"
        );
    }
    assert_eq!(
        classify("x.Error.b_C1: d", &[]),
        NotifyError::Unavailable {
            detail: Some("x.Error.b_C1".into())
        }
    );
}

#[test]
fn only_a_few_waiting_messages_are_allowed_at_once() {
    static WAITING: AtomicUsize = AtomicUsize::new(0);
    let taken: Vec<Slot> = (0..Slot::MOST)
        .map(|_| Slot::take(&WAITING).unwrap())
        .collect();
    assert!(Slot::take(&WAITING).is_none(), "one more than allowed");
    assert_eq!(WAITING.load(Ordering::SeqCst), Slot::MOST);
    drop(taken);
    assert_eq!(
        WAITING.load(Ordering::SeqCst),
        0,
        "dropping gives them back"
    );
    assert!(Slot::take(&WAITING).is_some());
}
