//! Throw-away proof for XDWL-502 AC1: removed in the next commit.
#[test]
fn a_test_that_never_ends_is_ended_by_name() {
    if std::env::var_os("GITHUB_ACTIONS").is_none() {
        return;
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}
