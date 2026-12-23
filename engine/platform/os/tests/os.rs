use std::path::Path;
use std::sync::atomic::Ordering;
use xd_platform_os::fake::FakeOs;
use xd_platform_os::{Call, Os, PowerAction, system};

fn unsupported(result: Result<(), xd_core::control::Failure>) {
    assert_eq!(result.unwrap_err().code, "os.unsupported");
}

#[test]
fn fake_records_shutdown_and_nothing_happens() {
    let os = FakeOs::default();
    assert!(os.power(PowerAction::ShutDown).is_ok());
    assert_eq!(
        *os.calls.lock().unwrap(),
        [Call::Power(PowerAction::ShutDown)]
    );
}

#[test]
fn fake_records_every_call_in_order() {
    let os = FakeOs::default();
    os.open(Path::new("a")).unwrap();
    os.show_in_folder(Path::new("b")).unwrap();
    let guard = os.stay_awake().unwrap();
    os.wake_at(5).unwrap();
    drop(guard);
    assert_eq!(
        *os.calls.lock().unwrap(),
        [
            Call::Open("a".into()),
            Call::ShowInFolder("b".into()),
            Call::StayAwake,
            Call::WakeAt(5)
        ]
    );
}

#[test]
fn fake_refuses_with_a_code_and_records_nothing() {
    let os = FakeOs::default();
    os.refuse.store(true, Ordering::SeqCst);
    assert_eq!(os.open(Path::new("a")).unwrap_err().code, "os.refused");
    assert_eq!(
        os.show_in_folder(Path::new("a")).unwrap_err().code,
        "os.refused"
    );
    assert_eq!(os.power(PowerAction::Sleep).unwrap_err().code, "os.refused");
    assert_eq!(os.wake_at(1).unwrap_err().code, "os.refused");
    assert!(os.stay_awake().is_err());
    assert!(os.calls.lock().unwrap().is_empty());
}

#[test]
fn fake_answers_what_it_is_told() {
    let os = FakeOs::default();
    assert_eq!(
        (os.battery_percent(), os.metered(), os.full_screen()),
        (None, None, false)
    );
    *os.battery.lock().unwrap() = Some(40);
    *os.is_metered.lock().unwrap() = Some(true);
    os.is_full_screen.store(true, Ordering::SeqCst);
    assert_eq!(
        (os.battery_percent(), os.metered(), os.full_screen()),
        (Some(40), Some(true), true)
    );
}

#[test]
fn real_adapter_is_empty_and_unsupported() {
    let os = system();
    unsupported(os.open(Path::new("a")));
    unsupported(os.show_in_folder(Path::new("a")));
    unsupported(os.power(PowerAction::Hibernate));
    unsupported(os.wake_at(1));
    assert_eq!(os.stay_awake().err().unwrap().code, "os.unsupported");
    assert_eq!(
        (os.battery_percent(), os.metered(), os.full_screen()),
        (None, None, false)
    );
}

#[test]
fn power_actions_are_distinct() {
    assert_ne!(PowerAction::ShutDown, PowerAction::Sleep);
}
