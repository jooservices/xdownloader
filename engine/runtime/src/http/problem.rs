//! The errors of these routes are the `Problem` of the API kit; this file names the ones that the
//! approved file gives to the Downloads API.
use axum::http::StatusCode;
use xd_api_kit::Problem;
use xd_core::control::ControlError;
use xd_feature_capture::domain::curl::CurlError;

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
    Problem::from(error)
}

/// Why a pasted cURL command was refused, without leaking any file path, cookie, header or body.
pub(super) fn curl_error(error: CurlError) -> Problem {
    match error {
        CurlError::NotCurl => Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "curl.invalid"),
        CurlError::UnknownOption(option) => {
            Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "curl.invalid").with("option", option)
        }
        CurlError::FileRefused(_) => {
            Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "curl.file_refused")
        }
        CurlError::NeedsConsent => {
            Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "curl.needs_consent")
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

    #[test]
    fn every_curl_error_maps_to_its_documented_code_without_leaking_paths() {
        let not_curl = curl_error(CurlError::NotCurl);
        assert_eq!(
            (not_curl.status.as_u16(), not_curl.code.as_ref()),
            (422, "curl.invalid")
        );
        assert!(not_curl.values.is_empty());

        let unknown = curl_error(CurlError::UnknownOption("--proxy-ntlm".into()));
        assert_eq!(
            (unknown.status.as_u16(), unknown.code.as_ref()),
            (422, "curl.invalid")
        );
        assert_eq!(unknown.values["option"], "--proxy-ntlm");

        let file = curl_error(CurlError::FileRefused("@/secret/path".into()));
        assert_eq!(
            (file.status.as_u16(), file.code.as_ref()),
            (422, "curl.file_refused")
        );
        assert!(file.values.is_empty());

        let consent = curl_error(CurlError::NeedsConsent);
        assert_eq!(
            (consent.status.as_u16(), consent.code.as_ref()),
            (422, "curl.needs_consent")
        );
        assert!(consent.values.is_empty());
    }
}
