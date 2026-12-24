//! What the answers of a service mean.
use crate::chat::{finished, telegram_at};
use crate::support::{Say, Web};
use xd_platform_notify::{Notifier, NotifyError};

async fn answer(status: u16) -> Result<(), NotifyError> {
    let web = Web::start(Say::Reply(status, r#"{"description":"said"}"#.into()), None).await;
    telegram_at(&web).send(&finished()).await
}

#[tokio::test]
async fn only_a_refusal_of_the_service_blocks() {
    assert_eq!(answer(204).await, Ok(()));
    for (status, blocks) in [
        (301, false),
        (400, true),
        (401, true),
        (404, true),
        (408, false),
        (429, false),
        (500, false),
    ] {
        let error = answer(status).await.unwrap_err();
        assert_eq!(
            matches!(error, NotifyError::Blocked { .. }),
            blocks,
            "{status}"
        );
    }
}
