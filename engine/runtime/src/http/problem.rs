//! The errors of these routes are the `Problem` of the API kit; this file names the ones that the
//! approved file gives to the Downloads API.
use axum::http::StatusCode;
use xd_api_kit::Problem;
use xd_core::control::ControlError;

/// The link, or the body that carries it, is not usable. The error catalogue has no code for a
/// damaged body, so this is also the answer to one.
pub(super) fn invalid() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "link.invalid")
}

pub(super) fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "download.missing")
}

pub(super) fn not_allowed(reason: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "folder.not_allowed").with("reason", reason)
}

pub(super) fn filter(field: &str, name: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "filter.invalid")
        .with("field", field)
        .with("name", name)
}

pub(super) fn queue_invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "queue.invalid").with("field", field)
}

pub(super) fn unreachable() -> Problem {
    Problem::new(StatusCode::BAD_GATEWAY, "source.unreachable")
}

/// What the core refused, as a problem.
pub(super) fn control(error: ControlError) -> Problem {
    match error {
        ControlError::NotFound => missing(),
        ControlError::NotResumable => Problem::new(StatusCode::CONFLICT, "download.not_resumable"),
        ControlError::Conflict { current } => {
            Problem::new(StatusCode::PRECONDITION_FAILED, "revision.old").with("current", current)
        }
        ControlError::Denied { code } => {
            Problem::new(StatusCode::FORBIDDEN, "gate.denied").with("code", code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_errors_of_the_core_have_their_codes() {
        let cases = [
            (ControlError::NotFound, 404, "download.missing"),
            (ControlError::NotResumable, 409, "download.not_resumable"),
            (ControlError::Conflict { current: 7 }, 412, "revision.old"),
            (
                ControlError::Denied { code: "x.y".into() },
                403,
                "gate.denied",
            ),
        ];
        for (error, status, code) in cases {
            let made = control(error);
            assert_eq!((made.status.as_u16(), made.code.as_ref()), (status, code));
        }
        assert_eq!(
            control(ControlError::Conflict { current: 7 }).values["current"],
            "7"
        );
        assert_eq!(
            control(ControlError::Denied { code: "x.y".into() }).values["code"],
            "x.y"
        );
    }
}
