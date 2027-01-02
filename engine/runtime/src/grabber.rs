//! The module of the scan with JavaScript: a page that builds its links with scripts is opened in
//! the Chrome or Edge of the user and read after the scripts ran.
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use url::Url;
use xd_core::lane::Lane;
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_core::source::{Fit, Found, Request, Resolver, SourceError};
use xd_feature_capture::app::resolve::{PageResolver, wants_javascript, with_html};
use xd_feature_grabber::Scanner;
use xd_lane_direct::DirectLane;

/// The id of the resolver, and the switch of `POST /resolutions`.
const RESOLVER: &str = "javascript";

/// The settings of the module: the browser to use instead of the one that is found.
const SETTINGS: &str = r#"{ "type": "object", "properties": { "browser_path": { "type": "string" } }, "additionalProperties": false }"#;

/// Gives the engine the resolver `javascript`, when a browser is found.
pub struct GrabberModule;

#[async_trait]
impl Module for GrabberModule {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "grabber",
            requires: &[],
            capabilities: &["grabber.javascript"],
            settings_schema: SETTINGS,
        }
    }

    async fn start(&self, cx: Context) -> Result<Contributions, ModuleError> {
        if cfg!(target_os = "macos") {
            return Err(ModuleError(
                "the scan with JavaScript is not proved on macOS yet".into(),
            ));
        }
        let setting = browser_path(&cx.settings.borrow());
        let scanner = Scanner::find(setting.as_deref())
            .map_err(|_| ModuleError("no browser was found: Chrome or Edge".into()))?;
        let mut adds = Contributions::default();
        adds.resolvers
            .push(Arc::new(RenderedPage::new(scanner, Arc::new(DirectLane))));
        Ok(adds)
    }
}

/// The setting `browser_path`, when it is set.
fn browser_path(settings: &serde_json::Value) -> Option<PathBuf> {
    settings
        .get("browser_path")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
}

/// Reads a page after its scripts ran. The links, the sizes (`HEAD`) and the title come from the
/// code of [`PageResolver`]: the rendered page is handed to it as the page the browser has.
pub struct RenderedPage {
    scanner: Scanner,
    /// The lane of the browser. `expand` only borrows its lane, and the proxy of a scan needs one
    /// that it owns; it is the lane that every page resolution of this engine uses.
    lane: Arc<dyn Lane>,
}

impl RenderedPage {
    /// A resolver that scans with `scanner` over `lane`.
    #[must_use]
    pub fn new(scanner: Scanner, lane: Arc<dyn Lane>) -> Self {
        Self { scanner, lane }
    }
}

#[async_trait]
impl Resolver for RenderedPage {
    fn id(&self) -> &str {
        RESOLVER
    }

    fn fit(&self, req: &Request) -> Fit {
        match Url::parse(&req.link) {
            Ok(url) if matches!(url.scheme(), "http" | "https") && wants_javascript(req) => {
                Fit::Exact
            }
            _ => Fit::No,
        }
    }

    async fn expand(&self, req: &Request, lane: &dyn Lane) -> Result<Vec<Found>, SourceError> {
        let rendered = self.scanner.scan(req, Arc::clone(&self.lane)).await?;
        let mut page = req.clone();
        page.link = rendered.url.to_string();
        PageResolver
            .expand(&with_html(page, &rendered.html), lane)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::sync::broadcast;
    use xd_core::control::Events;
    use xd_feature_capture::app::resolve::with_javascript;

    #[test]
    fn the_setting_is_a_path_or_nothing() {
        assert_eq!(
            browser_path(&json!({ "browser_path": "/usr/bin/x" })),
            Some(PathBuf::from("/usr/bin/x"))
        );
        assert_eq!(browser_path(&json!({})), None);
        assert_eq!(browser_path(&serde_json::Value::Null), None);
        assert_eq!(browser_path(&json!({ "browser_path": 3 })), None);
    }

    #[test]
    fn the_manifest_names_the_capability_and_the_only_setting() {
        let manifest = GrabberModule.manifest();
        assert_eq!(manifest.id, "grabber");
        assert!(manifest.requires.is_empty());
        assert_eq!(manifest.capabilities, ["grabber.javascript"]);
        let schema: serde_json::Value = serde_json::from_str(manifest.settings_schema).unwrap();
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["properties"]["browser_path"]["type"], "string");
    }

    #[tokio::test]
    async fn a_browser_that_is_not_a_browser_fails_the_module() {
        let (cx, settings) = crate::test_context(&Events(broadcast::channel(4).0));
        settings
            .send(json!({ "browser_path": "/no/such/browser" }))
            .unwrap();
        let error = GrabberModule.start(cx).await.err().unwrap();
        if cfg!(target_os = "macos") {
            assert!(error.0.contains("macOS"));
        } else {
            assert!(error.0.contains("no browser"));
        }
    }

    #[tokio::test]
    async fn the_resolver_fits_only_a_web_link_that_asks_for_scripts() {
        let scanner = Scanner::find(None).expect("a browser is needed for the tests");
        let resolver = RenderedPage::new(scanner, Arc::new(DirectLane));
        let plain = Request {
            link: "https://example.test/page".into(),
            ..Request::default()
        };
        let asked = with_javascript(plain.clone());
        assert_eq!(resolver.id(), "javascript");
        assert_eq!(resolver.fit(&plain), Fit::No);
        assert_eq!(resolver.fit(&asked), Fit::Exact);
        let ftp = Request {
            link: "ftp://example.test/a".into(),
            ..asked
        };
        assert_eq!(resolver.fit(&ftp), Fit::No);
        let junk = Request {
            link: "not a link".into(),
            ..ftp
        };
        assert_eq!(resolver.fit(&junk), Fit::No);
    }
}
