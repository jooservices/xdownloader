//! Between the objects of the API and the contracts of the core.
//!
//! The core carries choices of modules unread in `Request::options`. What the core has no field for
//! (extras, mirrors, the answer to a duplicate, the wish for a video) is kept there until the module
//! that owns it exists: `downloads` for the first three, `media` for the last.
use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, StatusCode, Uri};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use xd_core::control::{self, New, Patch, Snapshot};
use xd_core::source::Request;
use xd_feature_library::{Presence, StepResult, Text, TextChange, clean_tag};

use super::problem::{invalid, not_allowed};
use super::time::rfc3339;
use super::wire::{
    Download, DownloadChange, Extras, Failure, Header, NewDownload, Plan, ProbeIn, Target,
};
use super::{BY, OWNER};
use xd_api_kit::Problem;

/// Where the API keeps its choices in `Request::options`.
const OPTIONS: &str = "downloads";

fn check_url(url: &str) -> Result<(), Problem> {
    let uri: Uri = url.parse().map_err(|_| invalid())?;
    if uri.scheme().is_some() && uri.host().is_some_and(|host| !host.is_empty()) {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn method(text: Option<&str>) -> Result<String, Problem> {
    let upper = text.unwrap_or("GET").to_ascii_uppercase();
    Method::from_bytes(upper.as_bytes())
        .map(|method| method.as_str().to_owned())
        .map_err(|_| invalid())
}

fn pairs(headers: &[Header]) -> Result<Vec<(String, String)>, Problem> {
    headers
        .iter()
        .map(|header| {
            HeaderName::from_bytes(header.name.as_bytes()).map_err(|_| invalid())?;
            HeaderValue::from_str(&header.value).map_err(|_| invalid())?;
            Ok((header.name.clone(), header.value.clone()))
        })
        .collect()
}

fn body(text: Option<&str>) -> Result<Option<Bytes>, Problem> {
    text.map(|text| {
        STANDARD
            .decode(text)
            .map(Bytes::from)
            .map_err(|_| invalid())
    })
    .transpose()
}

/// The link of a probe or of a new download, with what goes with it.
pub(super) struct Link<'a> {
    pub url: &'a str,
    pub method: Option<&'a str>,
    pub headers: &'a [Header],
    pub body_base64: Option<&'a str>,
    pub page_url: Option<&'a str>,
    pub credential: Option<&'a str>,
}

impl Link<'_> {
    /// The request for a source; the user chose the address.
    pub(super) fn request(&self) -> Result<Request, Problem> {
        check_url(self.url)?;
        Ok(Request {
            link: self.url.to_owned(),
            method: method(self.method)?,
            page: self.page_url.map(str::to_owned),
            headers: pairs(self.headers)?,
            body: body(self.body_base64)?,
            credential: self.credential.map(str::to_owned),
            ..Request::default()
        })
    }
}

impl ProbeIn {
    pub(super) fn link(&self) -> Link<'_> {
        Link {
            url: &self.url,
            method: self.method.as_deref(),
            headers: self.headers.as_deref().unwrap_or_default(),
            body_base64: self.body_base64.as_deref(),
            page_url: self.page_url.as_deref(),
            credential: self.credential.as_deref(),
        }
    }
}

/// The extras of a download as the API shows them: the link carries the headers and the credential.
pub(super) fn extras_of(request: &Request) -> Extras {
    let mut extras = request
        .options
        .get(OPTIONS)
        .and_then(|own| own.get("extras"))
        .and_then(|stored| serde_json::from_value::<Extras>(stored.clone()).ok())
        .unwrap_or_default();
    extras.headers = request
        .headers
        .iter()
        .map(|(name, value)| Header {
            name: name.clone(),
            value: value.clone(),
        })
        .collect();
    extras.credential.clone_from(&request.credential);
    if extras.proxy.is_none() {
        extras.proxy = request
            .options
            .get(xd_net_kit::PROXY_OPTION)
            .and_then(|stored| serde_json::from_value(stored.clone()).ok());
    }
    extras
}

fn visible_extras_of(request: &Request) -> Extras {
    let mut extras = extras_of(request);
    extras
        .headers
        .retain(|header| !xd_core::source::is_secret_header(&header.name));
    extras
}

/// Whether `Extras.stop_queue_after` is set on `request`.
pub(crate) fn stop_queue_after_of(request: &Request) -> bool {
    request
        .options
        .get(OPTIONS)
        .and_then(|own| own.get("extras"))
        .and_then(|extras| extras.get("stop_queue_after"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Writes `Extras.stop_queue_after` into `request.options["downloads"]["extras"]`.
pub(crate) fn set_stop_queue_after(request: &mut Request, stop_queue_after: bool) {
    let mut extras = extras_of(request);
    extras.stop_queue_after = stop_queue_after;
    let mut rest = extras;
    rest.headers.clear();
    rest.credential = None;
    let own = request
        .options
        .entry(OPTIONS.to_owned())
        .or_insert_with(|| json!({}));
    if !own.is_object() {
        *own = json!({});
    }
    own["extras"] = json!(rest);
}

fn without_extras(options: &BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    let mut copy = options.clone();
    if let Some(own) = copy.get_mut(OPTIONS).and_then(Value::as_object_mut) {
        own.remove("extras");
        if own.is_empty() {
            copy.remove(OPTIONS);
        }
    }
    copy
}

/// The fields of `Request` that `Commands::patch` can change.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct RequestPatch {
    pub(crate) stop_queue_after: Option<bool>,
    pub(crate) headers: Option<Vec<(String, String)>>,
}

fn extras_without_headers(request: &Request) -> Extras {
    let mut extras = extras_of(request);
    extras.headers.clear();
    extras
}

/// Returns the supported request changes (`Extras.stop_queue_after` and/or `headers`) when
/// `updated` matches `current` in every other field; returns `None` if anything else changed.
///
/// Hidden secret headers (`Cookie`, `Authorization`) from `current` are merged into
/// `updated.headers` unless `updated.headers` sends them explicitly. When the merged header set
/// equals `current.headers`, `headers` is `None` (a no-op).
pub(crate) fn request_patch(current: &Request, updated: &Request) -> Option<RequestPatch> {
    let same_base = current.link == updated.link
        && current.method == updated.method
        && current.page == updated.page
        && current.body == updated.body
        && current.credential == updated.credential
        && current.purpose == updated.purpose;
    if !same_base || without_extras(&current.options) != without_extras(&updated.options) {
        return None;
    }
    let stop = stop_queue_after_of(updated);
    let mut expected = extras_without_headers(current);
    expected.stop_queue_after = stop;
    if expected != extras_without_headers(updated) {
        return None;
    }
    let stop_changed = stop != stop_queue_after_of(current);
    let merged = xd_core::source::merge_headers(&current.headers, &updated.headers);
    let headers = (!xd_core::source::same_headers(&current.headers, &merged)).then_some(merged);
    Some(RequestPatch {
        stop_queue_after: stop_changed.then_some(stop),
        headers,
    })
}

/// Puts extras into the request: headers and credential are the request's own, the rest is kept in the options.
fn store_extras(request: &mut Request, extras: &Extras) -> Result<(), Problem> {
    request.headers = pairs(&extras.headers)?;
    request.credential.clone_from(&extras.credential);
    let mut rest = extras.clone();
    rest.headers.clear();
    rest.credential = None;
    let own = request
        .options
        .entry(OPTIONS.to_owned())
        .or_insert_with(|| json!({}));
    own["extras"] = json!(rest);
    match &extras.proxy {
        Some(proxy) => {
            request
                .options
                .insert(xd_net_kit::PROXY_OPTION.to_owned(), json!(proxy));
        }
        None => {
            request.options.remove(xd_net_kit::PROXY_OPTION);
        }
    }
    Ok(())
}

fn core_plan(plan: &Plan) -> Result<control::Plan, Problem> {
    if !(-1..=1).contains(&plan.priority) {
        return Err(invalid());
    }
    Ok(control::Plan {
        connections: plan.connections,
        bytes_per_sec: plan.bytes_per_sec,
        queue: plan.queue.clone(),
        priority: plan.priority,
    })
}

fn wire_plan(plan: &control::Plan) -> Plan {
    Plan {
        connections: plan.connections,
        bytes_per_sec: plan.bytes_per_sec,
        queue: plan.queue.clone(),
        priority: plan.priority,
    }
}

pub(super) fn core_target(target: Target) -> control::Target {
    control::Target {
        root: target.root,
        folder: target.folder,
        name: target.name,
    }
}

fn wire_target(target: &control::Target) -> Target {
    Target {
        root: target.root.clone(),
        folder: target.folder.clone(),
        name: target.name.clone(),
    }
}

/// A folder and a name that cannot leave the allowed folder; the roots are asked of the disk.
pub(super) fn check_names(target: &control::Target) -> Result<(), Problem> {
    let folder = &target.folder;
    let outside = folder.starts_with('/')
        || folder.contains(['\\', ':'])
        || folder.split('/').any(|part| part == "..");
    if outside {
        return Err(not_allowed("outside"));
    }
    let bad_name = target
        .name
        .as_ref()
        .is_some_and(|name| name.contains(['/', '\\']) || name == "..");
    if bad_name {
        return Err(not_allowed("name"));
    }
    Ok(())
}

fn curl_name(request: &Request) -> Option<String> {
    request
        .options
        .get("curl")
        .and_then(|curl| curl.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

fn curl_insecure(request: &Request) -> bool {
    request
        .options
        .get("curl")
        .and_then(|curl| curl.get("insecure_tls"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

impl NewDownload {
    /// The download for the core from a plain URL.
    pub(super) fn build(self) -> Result<New, Problem> {
        let url = self.url.as_deref().ok_or_else(invalid)?;
        let link = Link {
            url,
            method: self.method.as_deref(),
            headers: &[],
            body_base64: self.body_base64.as_deref(),
            page_url: self.page_url.as_deref(),
            credential: None,
        };
        let request = link.request()?;
        self.finish(request, Vec::new(), None)
    }

    /// The download for the core from a parsed cURL request.
    pub(super) fn build_from_curl(self, mut parsed: Request) -> Result<New, Problem> {
        check_url(&parsed.link)
            .map_err(|_| Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "curl.invalid"))?;
        parsed.method = method(self.method.as_deref().or(Some(parsed.method.as_str())))?;
        if let Some(page) = self.page_url.as_deref() {
            parsed.page = Some(page.to_owned());
        }
        if let Some(encoded) = self.body_base64.as_deref() {
            parsed.body = body(Some(encoded))?;
        }
        let base_headers: Vec<Header> = std::mem::take(&mut parsed.headers)
            .into_iter()
            .map(|(name, value)| Header { name, value })
            .collect();
        let fallback_name = curl_name(&parsed);
        if self.insecure_tls_consent.unwrap_or(false) && curl_insecure(&parsed) {
            parsed.options.insert(
                xd_net_kit::TLS_OPTION.to_owned(),
                xd_net_kit::insecure_tls_value(),
            );
        }
        self.finish(parsed, base_headers, fallback_name)
    }

    fn finish(
        self,
        mut request: Request,
        mut base_headers: Vec<Header>,
        fallback_name: Option<String>,
    ) -> Result<New, Problem> {
        let mut extras = self.extras.unwrap_or_default();
        base_headers.extend(self.headers.unwrap_or_default());
        base_headers.append(&mut extras.headers);
        extras.headers = base_headers;
        extras.credential = self.credential.or(extras.credential);
        store_extras(&mut request, &extras)?;
        request.options.entry(OPTIONS.to_owned()).and_modify(|own| {
            own["mirrors"] = json!(self.mirrors);
            own["resolution"] = json!(self.resolution);
            own["on_duplicate"] = json!(self.on_duplicate);
        });
        if let Some(media) = &self.media {
            request.options.insert("media".to_owned(), json!(media));
        }
        let mut target = core_target(self.target.unwrap_or_default());
        if target.name.is_none() {
            target.name = fallback_name;
        }
        Ok(New {
            request,
            target,
            desired: self.desired_state.unwrap_or_default(),
            owner: OWNER.to_owned(),
            by: BY.to_owned(),
            group: self.group,
            plan: core_plan(&self.plan.unwrap_or_default())?,
        })
    }
}

/// Current values with the fields of the change on top: a field that is `null` is `null`.
fn merged<T: Serialize + DeserializeOwned>(
    current: &T,
    change: Option<&Value>,
) -> Result<Option<T>, Problem> {
    let Some(change) = change else {
        return Ok(None);
    };
    let over = change.as_object().ok_or_else(invalid)?;
    let mut base = json!(current);
    base.as_object_mut()
        .into_iter()
        .for_each(|fields| fields.extend(over.clone()));
    serde_json::from_value(base)
        .map(Some)
        .map_err(|_| invalid())
}

impl DownloadChange {
    /// Everything but the wish needs the revision the client read.
    pub(super) fn needs_revision(&self) -> bool {
        self.url.is_some()
            || self.headers.is_some()
            || self.target.is_some()
            || self.urgent.is_some()
            || self.plan.is_some()
            || self.extras.is_some()
            || self.group.is_some()
            || self.tags.is_some()
            || self.note.is_some()
            || self.page_url.is_some()
    }

    /// What the library keeps: tags, note and source page; `None` when the change has none. A tag
    /// that is empty or too long is refused here, before anything is changed.
    pub(super) fn text(&self) -> Result<Option<TextChange>, Problem> {
        if let Some(tags) = &self.tags
            && tags.iter().any(|tag| clean_tag(tag).is_none())
        {
            return Err(Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "tag.empty"));
        }
        let any = self.tags.is_some() || self.note.is_some() || self.page_url.is_some();
        Ok(any.then(|| TextChange {
            tags: self.tags.clone(),
            note: self.note.clone(),
            page_url: self.page_url.clone(),
        }))
    }

    fn request(&self, current: &Request) -> Result<Option<Request>, Problem> {
        let touched = self.url.is_some() || self.headers.is_some() || self.extras.is_some();
        if !touched {
            return Ok(None);
        }
        let mut request = current.clone();
        if let Some(url) = &self.url {
            check_url(url)?;
            if url != &current.link {
                request.options.remove(xd_net_kit::TLS_OPTION);
            }
            request.link.clone_from(url);
        }
        if let Some(headers) = &self.headers {
            request.headers = pairs(headers)?;
        }
        if let Some(extras) = merged(&extras_of(&request), self.extras.as_ref())? {
            store_extras(&mut request, &extras)?;
        }
        Ok(Some(request))
    }

    /// What to change in the core; `None` when the core has nothing to do. Tags, note and source
    /// page are kept by the library, see [`Self::text`].
    pub(super) fn patch(&self, now: &Snapshot) -> Result<Option<Patch>, Problem> {
        let plan = merged(&wire_plan(&now.plan), self.plan.as_ref())?;
        let target = merged(&wire_target(&now.target), self.target.as_ref())?;
        let patch = Patch {
            request: self.request(&now.request)?,
            plan: plan.as_ref().map(core_plan).transpose()?,
            group: self.group.clone(),
            target: target.map(core_target),
            urgent: self.urgent,
        };
        let any = patch.request.is_some()
            || patch.plan.is_some()
            || patch.group.is_some()
            || patch.target.is_some()
            || patch.urgent.is_some();
        Ok(any.then_some(patch))
    }
}

fn wire_failure(failure: &control::Failure) -> Failure {
    Failure {
        code: failure.code.clone(),
        values: failure.values.clone(),
    }
}

/// One download as a client sees it, with the tags, note, source page and post-download step
/// results of the library. The page the library keeps wins over the one of the request.
pub(super) fn download(
    s: &Snapshot,
    text: Text,
    step: Option<StepResult>,
    (presence, finished_at): (Presence, Option<i64>),
) -> Download {
    let (verified, scan, step_failure) = match step {
        Some(result) => (result.verified, result.scan, result.failure),
        None => ("unchecked".to_owned(), "none".to_owned(), None),
    };
    let failure = s
        .failure
        .as_ref()
        .or(step_failure.as_ref())
        .map(wire_failure);
    Download {
        id: s.id.clone(),
        name: s.name.clone(),
        site: s.request.site().to_owned(),
        url: s.request.link.clone(),
        target: wire_target(&s.target),
        kind: "other",
        state: s.state,
        desired_state: s.desired,
        hold: s.hold.as_ref().map(wire_failure),
        paused_by: s.paused_by.clone(),
        done: s.done,
        size: s.size,
        plan: wire_plan(&s.plan),
        failure,
        extras: visible_extras_of(&s.request),
        resumable: false,
        insecure_tls_consent: xd_net_kit::insecure_tls_of(&s.request),
        verified,
        scan,
        presence: presence.as_str(),
        tags: text.tags,
        note: text.note,
        page_url: text
            .page_url
            .or_else(|| s.request.page.clone().filter(|page| !page.is_empty())),
        group: s.group.clone(),
        owner: s.owner.clone(),
        by: s.by.clone(),
        added_at: rfc3339(s.added_at),
        finished_at: finished_at.map(rfc3339),
        revision: s.revision,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_patch_accepts_stop_queue_after_and_headers_and_rejects_other_changes() {
        let mut base = Request {
            link: "https://example.com/a.bin".into(),
            ..Request::default()
        };
        base.options.insert(OPTIONS.into(), json!("not-an-object"));
        let mut updated = base.clone();
        set_stop_queue_after(&mut updated, true);
        assert!(stop_queue_after_of(&updated));

        let mut clean = Request {
            link: "https://example.com/a.bin".into(),
            ..Request::default()
        };
        let mut flagged = clean.clone();
        set_stop_queue_after(&mut flagged, true);
        assert_eq!(
            request_patch(&clean, &flagged),
            Some(RequestPatch {
                stop_queue_after: Some(true),
                headers: None,
            })
        );

        let mut with_headers = clean.clone();
        with_headers.headers = vec![("Cookie".into(), "c=1".into())];
        assert_eq!(
            request_patch(&clean, &with_headers),
            Some(RequestPatch {
                stop_queue_after: None,
                headers: Some(vec![("Cookie".into(), "c=1".into())]),
            })
        );

        let mut both = with_headers.clone();
        set_stop_queue_after(&mut both, true);
        assert_eq!(
            request_patch(&clean, &both),
            Some(RequestPatch {
                stop_queue_after: Some(true),
                headers: Some(vec![("Cookie".into(), "c=1".into())]),
            })
        );

        // Identical request is a no-op so running downloads are not refused.
        assert_eq!(
            request_patch(&clean, &clean),
            Some(RequestPatch {
                stop_queue_after: None,
                headers: None,
            })
        );

        clean.options.insert("media".into(), json!({"height": 720}));
        assert_eq!(request_patch(&clean, &flagged), None);
    }

    #[test]
    fn request_patch_merges_hidden_secret_headers_and_treats_equal_set_as_noop() {
        let mut with_secrets = Request {
            link: "https://example.com/a.bin".into(),
            headers: vec![
                ("User-Agent".into(), "Browser/1".into()),
                ("Cookie".into(), "sid=1".into()),
                ("Authorization".into(), "Bearer tok".into()),
            ],
            ..Request::default()
        };
        let mut echoed_view = Request {
            link: "https://example.com/a.bin".into(),
            headers: vec![("User-Agent".into(), "Browser/1".into())],
            ..Request::default()
        };
        assert_eq!(
            request_patch(&with_secrets, &echoed_view),
            Some(RequestPatch {
                stop_queue_after: None,
                headers: None,
            })
        );

        let mut view_and_stop = echoed_view.clone();
        set_stop_queue_after(&mut view_and_stop, true);
        assert_eq!(
            request_patch(&with_secrets, &view_and_stop),
            Some(RequestPatch {
                stop_queue_after: Some(true),
                headers: None,
            })
        );

        let mut view_plus = echoed_view.clone();
        view_plus.headers.push(("X-New".into(), "1".into()));
        assert_eq!(
            request_patch(&with_secrets, &view_plus),
            Some(RequestPatch {
                stop_queue_after: None,
                headers: Some(vec![
                    ("Cookie".into(), "sid=1".into()),
                    ("Authorization".into(), "Bearer tok".into()),
                    ("User-Agent".into(), "Browser/1".into()),
                    ("X-New".into(), "1".into()),
                ]),
            })
        );

        echoed_view.headers.push(("cookie".into(), "sid=2".into()));
        assert_eq!(
            request_patch(&with_secrets, &echoed_view),
            Some(RequestPatch {
                stop_queue_after: None,
                headers: Some(vec![
                    ("Authorization".into(), "Bearer tok".into()),
                    ("User-Agent".into(), "Browser/1".into()),
                    ("cookie".into(), "sid=2".into()),
                ]),
            })
        );

        with_secrets.headers.clear();
        assert_eq!(
            request_patch(&with_secrets, &with_secrets),
            Some(RequestPatch {
                stop_queue_after: None,
                headers: None,
            })
        );
    }

    #[test]
    fn visible_extras_hides_cookie_and_authorization_headers() {
        let req = Request {
            link: "https://example.com/a.bin".into(),
            headers: vec![
                ("Cookie".into(), "sid=1".into()),
                ("Authorization".into(), "Bearer tok".into()),
                ("X-Keep".into(), "ok".into()),
            ],
            ..Request::default()
        };
        let extras = visible_extras_of(&req);
        assert_eq!(
            extras.headers,
            vec![Header {
                name: "X-Keep".into(),
                value: "ok".into(),
            }]
        );
    }
}
