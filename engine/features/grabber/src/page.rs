//! The steps of one page: a new context, the navigation, the quiet time, the DOM as HTML text.
use crate::cdp::{Cdp, CdpError, Event};
use crate::proxy::{Origin, Proxy, Refusal};
use crate::{crashed, failure};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fmt::Write;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, sleep_until};
use url::Url;
use xd_core::control::Failure;
use xd_core::source::SourceError;

/// The page that is scanned: its context, its target and its session.
pub(crate) struct Tab {
    context: String,
    target: String,
    session: String,
}

/// What the page gave.
pub(crate) struct Read {
    /// The address after the redirects, as the browser has it.
    pub(crate) url: Url,
    pub(crate) html: String,
    pub(crate) popups: u32,
    pub(crate) downloads: u32,
}

fn field(value: &Value, name: &str) -> Result<String, CdpError> {
    value
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CdpError::Refused(format!("no {name}")))
}

/// Makes the page: a new context, a target in it, and the domains that the scan listens to, with
/// the downloads denied.
pub(crate) async fn prepare(cdp: &Cdp) -> Result<Tab, CdpError> {
    let context = cdp
        .call(
            None,
            "Target.createBrowserContext",
            json!({ "disposeOnDetach": true }),
        )
        .await?;
    let context = field(&context, "browserContextId")?;
    let target = cdp
        .call(
            None,
            "Target.createTarget",
            json!({ "url": "about:blank", "browserContextId": context }),
        )
        .await?;
    let target = field(&target, "targetId")?;
    let session = cdp
        .call(
            None,
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
        )
        .await?;
    let tab = Tab {
        context,
        target,
        session: field(&session, "sessionId")?,
    };
    cdp.call(Some(&tab.session), "Network.enable", json!({}))
        .await?;
    cdp.call(Some(&tab.session), "Page.enable", json!({}))
        .await?;
    cdp.call(
        None,
        "Browser.setDownloadBehavior",
        json!({ "behavior": "deny", "browserContextId": tab.context, "eventsEnabled": true }),
    )
    .await?;
    cdp.call(
        None,
        "Target.setDiscoverTargets",
        json!({ "discover": true }),
    )
    .await?;
    Ok(tab)
}

/// The main document of the page as the events show it.
#[derive(Default)]
struct Main {
    request: Option<String>,
    url: Option<Url>,
    status: Option<u16>,
    error: Option<String>,
}

/// What the events of the page tell, and the time of the last one.
struct Watch<'a> {
    tab: &'a Tab,
    loaded: bool,
    in_flight: HashSet<String>,
    last: Instant,
    main: Main,
    /// The windows that the page asked for (`Page.windowOpen`), also those that the popup blocker
    /// of the browser stopped before they existed.
    opens: u32,
    /// The windows that did appear and were closed.
    popups: u32,
    downloads: u32,
}

impl<'a> Watch<'a> {
    fn new(tab: &'a Tab) -> Self {
        Self {
            tab,
            loaded: false,
            in_flight: HashSet::new(),
            last: Instant::now(),
            main: Main::default(),
            opens: 0,
            popups: 0,
            downloads: 0,
        }
    }

    fn mine(&self, event: &Event) -> bool {
        event.session.as_deref() == Some(self.tab.session.as_str())
    }

    fn activity(&mut self) {
        self.last = Instant::now();
    }

    async fn handle(&mut self, cdp: &Cdp, event: Event) -> Result<(), SourceError> {
        let own = self.mine(&event);
        match (event.method.as_str(), own) {
            ("Page.loadEventFired", true) => {
                self.loaded = true;
                self.activity();
            }
            ("Network.requestWillBeSent", true) => self.request_sent(&event.params),
            ("Network.responseReceived", true) => self.response_received(&event.params),
            ("Network.loadingFinished" | "Network.loadingFailed", true) => {
                self.request_ended(&event);
            }
            ("Inspector.targetCrashed", true) => return Err(crashed()),
            ("Page.windowOpen", true) => self.opens += 1,
            ("Target.targetCreated", _) => self.target_created(cdp, &event.params).await,
            ("Browser.downloadWillBegin", false) => self.downloads += 1,
            _ => {}
        }
        Ok(())
    }

    fn request_sent(&mut self, params: &Value) {
        let Some(id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        self.in_flight.insert(id.to_owned());
        self.activity();
        let is_main_document = params.get("type").and_then(Value::as_str) == Some("Document")
            && params.get("frameId").and_then(Value::as_str) == Some(self.tab.target.as_str());
        if is_main_document {
            self.main.request = Some(id.to_owned());
            self.main.url = params
                .pointer("/request/url")
                .and_then(Value::as_str)
                .and_then(|text| Url::parse(text).ok());
        }
    }

    fn response_received(&mut self, params: &Value) {
        let id = params.get("requestId").and_then(Value::as_str);
        if id.is_some() && id == self.main.request.as_deref() {
            self.main.status = params
                .pointer("/response/status")
                .and_then(Value::as_u64)
                .and_then(|status| u16::try_from(status).ok());
        }
    }

    fn request_ended(&mut self, event: &Event) {
        let Some(id) = event.params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        self.in_flight.remove(id);
        self.activity();
        let failed = event.method == "Network.loadingFailed";
        if failed && self.main.request.as_deref() == Some(id) {
            self.main.error = event
                .params
                .get("errorText")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    }

    /// A page of this context that is not ours is a popup: closed at once and counted.
    async fn target_created(&mut self, cdp: &Cdp, params: &Value) {
        let Some(info) = params.get("targetInfo") else {
            return;
        };
        let text = |name: &str| info.get(name).and_then(Value::as_str);
        let popup = text("type") == Some("page")
            && text("browserContextId") == Some(self.tab.context.as_str())
            && text("targetId") != Some(self.tab.target.as_str());
        if let (true, Some(id)) = (popup, text("targetId")) {
            self.popups += 1;
            let _ = cdp
                .call(None, "Target.closeTarget", json!({ "targetId": id }))
                .await;
        }
    }

    fn settled(&self, settle: Duration) -> Option<Instant> {
        (self.loaded && self.in_flight.is_empty()).then(|| self.last + settle)
    }
}

/// Waits until the page has loaded, nothing is in flight and nothing new came for `settle`.
async fn until_settled(
    cdp: &Cdp,
    events: &mut UnboundedReceiver<Event>,
    watch: &mut Watch<'_>,
    settle: Duration,
) -> Result<(), SourceError> {
    loop {
        let quiet = watch.settled(settle);
        tokio::select! {
            event = events.recv() => {
                watch.handle(cdp, event.ok_or_else(crashed)?).await?;
            }
            () = async { sleep_until(quiet.unwrap_or_else(Instant::now)).await }, if quiet.is_some() => {
                return Ok(());
            }
        }
    }
}

/// What the proxy refused for the main document, as the failure of the page: the private address
/// rule is named, any other refusal is an address that cannot be reached.
fn refused_by_proxy(refusals: &[Refusal], main: Option<&Url>) -> Option<SourceError> {
    let to = Origin::of(main?)?;
    let refusal = refusals
        .iter()
        .rev()
        .find(|refusal| refusal.host == to.host && refusal.port == to.port)?;
    if refusal.failure.code == "network.private_address" {
        Some(SourceError::Permanent(refusal.failure.clone()))
    } else {
        Some(failure("crawl.unreachable"))
    }
}

/// The failure of the main document, or `None` when it was fine.
fn main_failure(error: Option<&str>, main: &Main, refusals: &[Refusal]) -> Option<SourceError> {
    if let Some(text) = error {
        if text.contains("ERR_TOO_MANY_REDIRECTS") {
            return Some(failure("source.redirects"));
        }
        return refused_by_proxy(refusals, main.url.as_ref())
            .or_else(|| Some(failure("crawl.unreachable")));
    }
    match main.status {
        Some(200..=299) | None => None,
        Some(status) => refused_by_proxy(refusals, main.url.as_ref()).or_else(|| {
            Some(SourceError::Permanent(
                Failure::new("source.refused").with("status", status),
            ))
        }),
    }
}

fn cdp_failed(_: CdpError) -> SourceError {
    crashed()
}

/// Goes to `link`, waits for the quiet time and reads the DOM.
///
/// # Errors
/// The failure of the page: redirects, refused, unreachable, or a browser that broke.
pub(crate) async fn read(
    cdp: &Cdp,
    events: &mut UnboundedReceiver<Event>,
    tab: &Tab,
    link: &Url,
    settle: Duration,
    proxy: &Proxy,
) -> Result<Read, SourceError> {
    let mut watch = Watch::new(tab);
    let navigated = cdp
        .call(
            Some(&tab.session),
            "Page.navigate",
            json!({ "url": link.as_str() }),
        )
        .await
        .map_err(cdp_failed)?;
    let error = navigated
        .get("errorText")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    if error.is_some() {
        while let Ok(event) = events.try_recv() {
            watch.handle(cdp, event).await?;
        }
        return Err(main_failure(error, &watch.main, &proxy.refusals()).unwrap_or_else(crashed));
    }
    until_settled(cdp, events, &mut watch, settle).await?;
    if let Some(failed) = main_failure(watch.main.error.as_deref(), &watch.main, &proxy.refusals())
    {
        return Err(failed);
    }
    let document = cdp
        .call(
            Some(&tab.session),
            "DOM.getDocument",
            json!({ "depth": -1, "pierce": true }),
        )
        .await
        .map_err(cdp_failed)?;
    let root = document.get("root").ok_or_else(crashed)?;
    let url = root
        .get("documentURL")
        .and_then(Value::as_str)
        .and_then(|text| Url::parse(text).ok())
        .ok_or_else(crashed)?;
    Ok(Read {
        url,
        html: document_html(root),
        // One popup is one request to open a window and at most one window: the larger count.
        popups: watch.popups.max(watch.opens),
        downloads: watch.downloads,
    })
}

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// The DOM as HTML text. The content of a shadow root, open or closed, comes first as the child
/// content of its host, so that a reader of HTML sees its links with the base of the page.
pub(crate) fn document_html(root: &Value) -> String {
    let mut out = String::new();
    write_node(root, &mut out);
    out
}

fn children<'a>(node: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    node.get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn write_node(node: &Value, out: &mut String) {
    match node.get("nodeType").and_then(Value::as_u64) {
        Some(1) => write_element(node, out),
        Some(3) => escape(
            node.get("nodeValue").and_then(Value::as_str).unwrap_or(""),
            false,
            out,
        ),
        Some(10) => out.push_str("<!DOCTYPE html>"),
        Some(9 | 11) => write_children(node, out),
        _ => {}
    }
}

fn write_children(node: &Value, out: &mut String) {
    for shadow in children(node, "shadowRoots") {
        write_children(shadow, out);
    }
    for child in children(node, "children") {
        write_node(child, out);
    }
}

fn write_element(node: &Value, out: &mut String) {
    let name = node
        .get("localName")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map_or_else(
            || {
                node.get("nodeName")
                    .and_then(Value::as_str)
                    .unwrap_or("div")
                    .to_ascii_lowercase()
            },
            str::to_owned,
        );
    let _ = write!(out, "<{name}");
    let attributes: Vec<&str> = children(node, "attributes")
        .filter_map(Value::as_str)
        .collect();
    for pair in attributes.as_chunks::<2>().0 {
        let _ = write!(out, " {}=\"", pair[0]);
        escape(pair[1], true, out);
        out.push('"');
    }
    out.push('>');
    if VOID.contains(&name.as_str()) {
        return;
    }
    // The text of a script or a style is no content of the page.
    if name != "script" && name != "style" {
        write_children(node, out);
    }
    let _ = write!(out, "</{name}>");
}

fn escape(text: &str, attribute: bool, out: &mut String) {
    for letter in text.chars() {
        match letter {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(name: &str, attributes: &[&str], kids: Vec<Value>) -> Value {
        json!({ "nodeType": 1, "localName": name, "nodeName": name.to_uppercase(), "attributes": attributes, "children": kids })
    }

    fn text(value: &str) -> Value {
        json!({ "nodeType": 3, "nodeValue": value })
    }

    #[test]
    fn a_shadow_root_is_the_child_content_of_its_host_before_the_light_children() {
        let mut host = element("div", &["id", "h"], vec![text("light")]);
        host["shadowRoots"] = json!([{
            "nodeType": 11,
            "shadowRootType": "closed",
            "children": [element("a", &["href", "/in/shadow?a=1&b=\"2\""], vec![text("a < b")])],
        }]);
        let root = json!({ "nodeType": 9, "children": [
            { "nodeType": 10, "nodeName": "html" },
            { "nodeType": 8, "nodeValue": "a comment" },
            element("html", &[], vec![element("body", &[], vec![
                host,
                element("br", &[], vec![]),
                element("script", &[], vec![text("if (a < b) {}")]),
                element("style", &[], vec![text("a > b {}")]),
                element("img", &["src", "/x.png", "alt"], vec![]),
            ])]),
        ]});
        assert_eq!(
            document_html(&root),
            "<!DOCTYPE html><html><body><div id=\"h\"><a href=\"/in/shadow?a=1&amp;b=&quot;2&quot;\">a &lt; b</a>light</div><br><script></script><style></style><img src=\"/x.png\"></body></html>"
        );
    }

    #[test]
    fn a_node_without_a_local_name_uses_its_node_name_and_unknown_nodes_are_skipped() {
        let root = json!({ "nodeType": 9, "children": [
            { "nodeType": 1, "nodeName": "SVG", "children": [] },
            { "nodeType": 1, "children": [] },
            { "nodeType": 99 },
            { "children": [] },
        ]});
        assert_eq!(document_html(&root), "<svg></svg><div></div>");
    }

    fn main(status: Option<u16>, url: &str) -> Main {
        Main {
            request: None,
            url: Url::parse(url).ok(),
            status,
            error: None,
        }
    }

    fn code(failure: Option<SourceError>) -> Option<(String, String)> {
        match failure {
            Some(SourceError::Permanent(failure)) => Some((
                failure.code,
                failure
                    .values
                    .values()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(","),
            )),
            Some(_) => Some(("other".into(), String::new())),
            None => None,
        }
    }

    fn refusal(host: &str, port: u16, code: &str) -> Refusal {
        Refusal {
            host: host.into(),
            port,
            failure: Failure::new(code),
        }
    }

    #[test]
    fn the_main_document_failure_is_named_by_the_events() {
        let page = main(Some(404), "http://a.test/");
        assert!(code(main_failure(None, &main(Some(204), "http://a.test/"), &[])).is_none());
        assert!(code(main_failure(None, &main(None, "http://a.test/"), &[])).is_none());
        assert_eq!(
            code(main_failure(None, &page, &[])),
            Some(("source.refused".into(), "404".into()))
        );
        let loops = main_failure(Some("net::ERR_TOO_MANY_REDIRECTS"), &page, &[]);
        assert_eq!(code(loops).unwrap().0, "source.redirects");
        let other = main_failure(Some("net::ERR_CONNECTION_REFUSED"), &page, &[]);
        assert_eq!(code(other).unwrap().0, "crawl.unreachable");
    }

    #[test]
    fn a_refusal_of_the_proxy_for_the_main_document_is_named_by_its_rule() {
        let refusals = [
            refusal("a.test", 80, "network.unreachable"),
            refusal("10.0.0.1", 80, "network.private_address"),
        ];
        let private = main(Some(403), "http://10.0.0.1/x");
        assert_eq!(
            code(main_failure(None, &private, &refusals)).unwrap().0,
            "network.private_address"
        );
        assert_eq!(
            code(main_failure(
                Some("net::ERR_TUNNEL_CONNECTION_FAILED"),
                &private,
                &refusals
            ))
            .unwrap()
            .0,
            "network.private_address"
        );
        let unreachable = main(Some(403), "http://a.test/");
        assert_eq!(
            code(main_failure(None, &unreachable, &refusals)).unwrap().0,
            "crawl.unreachable"
        );
        let elsewhere = main(Some(403), "http://b.test/");
        assert_eq!(
            code(main_failure(None, &elsewhere, &refusals)),
            Some(("source.refused".into(), "403".into()))
        );
        let no_address = Main::default();
        assert_eq!(
            code(main_failure(
                Some("net::ERR_FAILED"),
                &no_address,
                &refusals
            ))
            .unwrap()
            .0,
            "crawl.unreachable"
        );
    }
}
