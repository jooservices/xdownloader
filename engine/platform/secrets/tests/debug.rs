//! AC3: a debug print of a secret shows only stars.
use xd_core::control::Secret;

#[test]
fn debug_print_hides_the_value() {
    assert_eq!(format!("{:?}", Secret("hunter2".into())), "Secret(***)");
}
