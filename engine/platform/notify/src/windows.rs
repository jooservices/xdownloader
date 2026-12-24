//! Windows: a toast of the notification centre.
use crate::{Click, Toast};
use notify_rust::Notification;

/// `E_ACCESSDENIED`, as `notify-rust` prints it: the call is refused. `notify-rust` does not read the setting of the user, so a toast that
/// the user has switched off there is not seen as a refusal.
pub(crate) const BLOCKED: &[&str] = &["0x80070005"];

/// The default sound of a notification of Windows. A toast without a sound name is silent.
const SOUND: &str = "Default";

/// The notice for this system. A click on a toast is always reported, so it needs nothing more.
pub(crate) fn build(toast: &Toast, _clickable: bool) -> Notification {
    let mut notification = Notification::new();
    notification.summary(&toast.title).body(&toast.body);
    if toast.sound {
        notification.sound_name(SOUND);
    }
    notification
}

/// The click that this system can wait for: all of them.
pub(crate) fn clicks(on_click: Option<Click>) -> Option<Click> {
    on_click
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(sound: bool) -> Toast {
        Toast {
            title: "Done".into(),
            body: "report.pdf".into(),
            sound,
        }
    }

    #[test]
    fn the_toast_has_the_title_and_the_body_and_no_action() {
        let toast = build(&toast(false), true);
        assert_eq!(
            (toast.summary.as_str(), toast.body.as_str()),
            ("Done", "report.pdf")
        );
        assert!(toast.actions.is_empty());
    }

    #[test]
    fn a_sound_is_named_only_when_wanted() {
        let loud = format!("{:?}", build(&toast(true), false));
        let silent = format!("{:?}", build(&toast(false), false));
        assert!(loud.contains("sound_name: Some(\"Default\")"), "{loud}");
        assert!(silent.contains("sound_name: None"), "{silent}");
    }

    #[test]
    fn a_click_is_kept() {
        assert!(clicks(None).is_none());
        assert!(clicks(Some(Box::new(|| ()))).is_some());
    }

    #[test]
    fn a_refusal_is_the_denied_code() {
        assert_eq!(BLOCKED, ["0x80070005"]);
    }
}
