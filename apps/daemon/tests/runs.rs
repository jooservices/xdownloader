use std::process::Command;

#[test]
fn test_program_starts_and_ends_with_0() {
    let status = Command::new(env!("CARGO_BIN_EXE_xdownloader"))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
}
