//! macOS: the notification centre.
use crate::{Click, Toast};
use notify_rust::Notification;

/// `notify-rust` cannot ask the notification centre whether the user allows the program, and its errors (`Could not deliver notification`)
/// name no refusal, so no text counts as one.
pub(crate) const BLOCKED: &[&str] = &[];

/// The default sound of a notification of macOS. A notice without a sound name is silent.
const SOUND: &str = "NSUserNotificationDefaultSoundName";

/// The notice for this system.
pub(crate) fn build(toast: &Toast, _clickable: bool) -> Notification {
    let mut notification = Notification::new();
    notification.summary(&toast.title).body(&toast.body);
    if toast.sound {
        notification.sound_name(SOUND);
    }
    notification
}

/// No click: `notify-rust` can only report one by sending the notice again and waiting for it, and that wait needs the run loop of the
/// main thread, which the engine does not run. The notice is shown without the click and the folder is not opened.
pub(crate) fn clicks(_on_click: Option<Click>) -> Option<Click> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(sound: bool) -> Toast {
        Toast {
            title: "Done".into(),
            body: "report.pdf".into(),
            sound,
        }
    }

    #[test]
    fn the_notice_has_the_title_and_the_body_and_no_action() {
        let built = build(&notice(false), true);
        assert_eq!(
            (built.summary.as_str(), built.body.as_str()),
            ("Done", "report.pdf")
        );
        assert!(built.actions.is_empty());
    }

    #[test]
    fn a_sound_is_named_only_when_wanted() {
        let loud = format!("{:?}", build(&notice(true), false));
        let quiet = format!("{:?}", build(&notice(false), false));
        assert!(
            loud.contains("sound_name: Some(\"NSUserNotificationDefaultSoundName\")"),
            "{loud}"
        );
        assert!(quiet.contains("sound_name: None"), "{quiet}");
    }

    #[test]
    fn a_click_is_not_waited_for_and_no_refusal_is_read() {
        assert!(clicks(Some(Box::new(|| ()))).is_none());
        assert!(BLOCKED.is_empty());
    }
}
