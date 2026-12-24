//! The built Web UI: the files of `web/app-web/dist`, served at `/`.
//!
//! The files are public and need no key. A path that is no file leads to `index.html`, so the
//! router of the page can open every address; a path that looks like a file (it has an extension)
//! and does not exist is a 404, so a missing script is never answered with a page. Every path
//! below `/api` is left to the API: here it is a 404, never a page. The files with a hash in their
//! name (`/assets/...`) may be kept for a year; every other file must be asked for again.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderName, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

/// The page that every unknown address leads to.
const INDEX: &str = "index.html";
/// The folder of the files that carry a hash in their name.
const HASHED: &str = "/assets/";
/// A file with a hash in its name never changes.
const KEEP: &str = "public, max-age=31536000, immutable";
/// Every other file is asked for again, and answered with 304 when it did not change.
const ASK: &str = "no-cache";
/// What a page of this engine may load: nothing from another site. Mantine writes style attributes.
const POLICY: &str = "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; \
                      style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";
/// The kind of a file by its extension; every other is `application/octet-stream`.
const KINDS: [(&str, &str); 15] = [
    ("html", "text/html; charset=utf-8"),
    ("js", "text/javascript; charset=utf-8"),
    ("mjs", "text/javascript; charset=utf-8"),
    ("css", "text/css; charset=utf-8"),
    ("json", "application/json"),
    ("map", "application/json"),
    ("webmanifest", "application/manifest+json"),
    ("txt", "text/plain; charset=utf-8"),
    ("svg", "image/svg+xml"),
    ("png", "image/png"),
    ("ico", "image/x-icon"),
    ("jpg", "image/jpeg"),
    ("woff2", "font/woff2"),
    ("woff", "font/woff"),
    ("wasm", "application/wasm"),
];

/// The router of the Web UI: it answers every `GET` that no other route has taken. `dir` holds the
/// output of `npm run build`.
pub fn assets(dir: &Path) -> Router {
    Router::new()
        .fallback(get(serve))
        .with_state(Arc::new(dir.to_path_buf()))
}

/// Whether `dir` can be served: it holds the page that every address leads to.
#[must_use]
pub fn complete(dir: &Path) -> bool {
    dir.join(INDEX).is_file()
}

async fn serve(State(dir): State<Arc<PathBuf>>, uri: Uri) -> Response {
    let path = uri.path();
    let found = match (is_api(path), parts(path)) {
        (false, Some(parts)) => find(&dir, path, &parts).await,
        _ => None,
    };
    found.unwrap_or_else(|| StatusCode::NOT_FOUND.into_response())
}

/// `/api` and everything below it belong to the API.
fn is_api(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

/// The names of the path; `None` when one of them could leave the folder: `..`, or a name with a
/// separator or a drive of Windows in it.
fn parts(path: &str) -> Option<Vec<&str>> {
    let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
    let unsafe_name = |name: &&str| *name == ".." || name.contains(['\\', ':']);
    (!names.iter().any(unsafe_name)).then_some(names)
}

/// The file of the path, or the page when the path is no file and does not look like one.
async fn find(dir: &Path, path: &str, names: &[&str]) -> Option<Response> {
    let file = names
        .iter()
        .fold(dir.to_path_buf(), |all, name| all.join(name));
    if !names.is_empty()
        && let Ok(bytes) = tokio::fs::read(&file).await
    {
        return Some(answer(&file, path, bytes));
    }
    let looks_like_a_file = names.last().is_some_and(|name| name.contains('.'));
    if looks_like_a_file {
        return None;
    }
    let index = dir.join(INDEX);
    let bytes = tokio::fs::read(&index).await.ok()?;
    Some(answer(&index, "/", bytes))
}

fn answer(file: &Path, path: &str, bytes: Vec<u8>) -> Response {
    let extension = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let kind = KINDS
        .iter()
        .find_map(|(known, kind)| (*known == extension).then_some(*kind))
        .unwrap_or("application/octet-stream");
    let cache = if path.starts_with(HASHED) { KEEP } else { ASK };
    let headers: [(HeaderName, &str); 4] = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, cache),
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    (headers, bytes).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    /// A build output: the page, a hashed script, a stylesheet and a file of an unknown kind.
    fn built() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("assets")).unwrap();
        std::fs::write(root.join("index.html"), "<html>page</html>").unwrap();
        std::fs::write(root.join("assets/app-1a2b.js"), "run()").unwrap();
        std::fs::write(root.join("style.css"), "a{}").unwrap();
        std::fs::write(root.join("blob.bin"), "xx").unwrap();
        std::fs::write(root.join("noext"), "plain").unwrap();
        dir
    }

    async fn ask(
        dir: &Path,
        method: &str,
        path: &str,
    ) -> (StatusCode, axum::http::HeaderMap, String) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        let answer = assets(dir).oneshot(request).await.unwrap();
        let (parts, body) = answer.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        (
            parts.status,
            parts.headers,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }

    fn value<'a>(headers: &'a axum::http::HeaderMap, name: &str) -> &'a str {
        headers.get(name).unwrap().to_str().unwrap()
    }

    #[tokio::test]
    async fn the_root_is_the_page_and_must_be_asked_for_again() {
        let dir = built();
        let (status, headers, body) = ask(dir.path(), "GET", "/").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "<html>page</html>");
        assert_eq!(value(&headers, "content-type"), "text/html; charset=utf-8");
        assert_eq!(value(&headers, "cache-control"), "no-cache");
        assert_eq!(value(&headers, "x-content-type-options"), "nosniff");
        let policy = value(&headers, "content-security-policy");
        assert!(policy.starts_with("default-src 'self'; img-src 'self' data: blob:;"));
        assert!(policy.ends_with("frame-ancestors 'none'; base-uri 'none'"));
        let (_, direct, _) = ask(dir.path(), "GET", "/index.html").await;
        assert_eq!(value(&direct, "cache-control"), "no-cache");
    }

    #[tokio::test]
    async fn a_file_with_a_hash_is_kept_for_a_year() {
        let dir = built();
        let (status, headers, body) = ask(dir.path(), "GET", "/assets/app-1a2b.js").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "run()"));
        assert_eq!(
            value(&headers, "content-type"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            value(&headers, "cache-control"),
            "public, max-age=31536000, immutable"
        );
    }

    #[tokio::test]
    async fn the_kind_comes_from_the_extension() {
        let dir = built();
        for (path, kind) in [
            ("/style.css", "text/css; charset=utf-8"),
            ("/blob.bin", "application/octet-stream"),
            ("/noext", "application/octet-stream"),
        ] {
            let (status, headers, _) = ask(dir.path(), "GET", path).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert_eq!(value(&headers, "content-type"), kind, "{path}");
            assert_eq!(value(&headers, "cache-control"), "no-cache", "{path}");
        }
    }

    #[tokio::test]
    async fn an_unknown_address_leads_to_the_page() {
        let dir = built();
        for path in [
            "/downloads",
            "/downloads/dl_1/detail",
            "/assets",
            "/a%2e%2e/b",
        ] {
            let (status, headers, body) = ask(dir.path(), "GET", path).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert_eq!(body, "<html>page</html>", "{path}");
            assert_eq!(value(&headers, "cache-control"), "no-cache", "{path}");
        }
    }

    #[tokio::test]
    async fn a_missing_file_is_not_answered_with_the_page() {
        let dir = built();
        for path in ["/assets/gone.js", "/favicon.ico", "/c/a.b"] {
            let (status, _, body) = ask(dir.path(), "GET", path).await;
            assert_eq!(
                (status, body.as_str()),
                (StatusCode::NOT_FOUND, ""),
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn the_api_is_never_answered_with_the_page() {
        let dir = built();
        for path in ["/api", "/api/", "/api/v1/nothing", "/api/index.html"] {
            let (status, _, body) = ask(dir.path(), "GET", path).await;
            assert_eq!(
                (status, body.as_str()),
                (StatusCode::NOT_FOUND, ""),
                "{path}"
            );
        }
        let (status, _, _) = ask(dir.path(), "GET", "/apiary").await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn no_path_leaves_the_folder() {
        let dir = built();
        let outside = dir.path().parent().unwrap().join("secret.txt");
        std::fs::write(&outside, "secret").unwrap();
        let name = outside.file_name().unwrap().to_str().unwrap().to_owned();
        for path in [
            format!("/../{name}"),
            format!("/assets/../../{name}"),
            "/..\\secret.txt".to_owned(),
            "/C:/Windows/win.ini".to_owned(),
        ] {
            let (status, _, body) = ask(dir.path(), "GET", &path).await;
            assert_eq!(
                (status, body.as_str()),
                (StatusCode::NOT_FOUND, ""),
                "{path}"
            );
        }
        std::fs::remove_file(outside).unwrap();
    }

    #[tokio::test]
    async fn the_page_can_be_read_with_head_and_nothing_else_is_allowed() {
        let dir = built();
        let (status, headers, body) = ask(dir.path(), "HEAD", "/").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, ""));
        assert_eq!(value(&headers, "cache-control"), "no-cache");
        let (status, _, _) = ask(dir.path(), "POST", "/").await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn without_a_page_every_address_is_a_404() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!complete(dir.path()));
        let (status, _, _) = ask(dir.path(), "GET", "/").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        std::fs::write(dir.path().join("index.html"), "x").unwrap();
        assert!(complete(dir.path()));
    }
}
