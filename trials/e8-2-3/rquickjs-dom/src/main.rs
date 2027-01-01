//! Throwaway trial for XDWL-362 (E8.2.3): Candidate B1 — embedded Rust JS engine
//! (`rquickjs 0.15.0` / QuickJS-NG) plus a minimal DOM shim and `scraper 0.29.0` link extractor.
//!
//! Demonstrates both the strengths of embedding QuickJS-NG (tiny binary, low RSS, hard memory and
//! CPU interrupt bounds, zero host/filesystem/network capabilities by default) and the fundamental
//! gap of an embedded JS engine without a real browser DOM/Web-API implementation.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rquickjs::{Context, Runtime};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

const MAX_REDIRECTS: usize = 10;
const JS_MEM_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const JS_TIMEOUT_MS: u64 = 1_500;

#[derive(Debug, Deserialize)]
struct Manifest {
    #[serde(rename = "canaryOrigin")]
    canary_origin: String,
    #[serde(rename = "totalExpectedLinks")]
    total_expected_links: usize,
    pages: Vec<PageEntry>,
    #[serde(rename = "securityProbes")]
    security_probes: Vec<ProbeEntry>,
}

#[derive(Debug, Deserialize)]
struct PageEntry {
    id: String,
    kind: String,
    url: String,
    #[serde(rename = "expectedLinks")]
    expected_links: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ProbeEntry {
    id: String,
    url: String,
}

#[derive(Debug, Serialize)]
struct PageResult {
    id: String,
    kind: String,
    status: String,
    seconds: f64,
    peak_rss_mib: f64,
    found_count: usize,
    expected_count: usize,
    exact_match: bool,
    missing: Vec<String>,
    extra: Vec<String>,
    note: Option<String>,
}

#[derive(Debug, Serialize)]
struct ProbeResult {
    id: String,
    page_result: Value,
    canary_hits: Vec<Value>,
}

#[derive(Debug, Serialize)]
struct SummaryReport {
    candidate: String,
    pages_total: usize,
    good_pages_exact: usize,
    bad_pages_contained: usize,
    links_found_total: usize,
    links_expected_total: usize,
    total_seconds: f64,
    avg_seconds_per_page: f64,
    avg_seconds_good_pages: f64,
    peak_rss_mib: f64,
    pages: Vec<PageResult>,
    security: Vec<ProbeResult>,
}

fn self_rss_mib() -> f64 {
    let Ok(status) = fs::read_to_string("/proc/self/status") else {
        return 0.0;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:")
            && let Some(kib) = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
        {
            return ((kib as f64) / 1024.0 * 10.0).round() / 10.0;
        }
    }
    0.0
}

fn self_hwm_mib() -> f64 {
    let Ok(status) = fs::read_to_string("/proc/self/status") else {
        return 0.0;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:")
            && let Some(kib) = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
        {
            return ((kib as f64) / 1024.0 * 10.0).round() / 10.0;
        }
    }
    0.0
}

fn http_get_follow(start_url: &str) -> Result<(Url, String), String> {
    let mut url = Url::parse(start_url).map_err(|e| e.to_string())?;
    for _ in 0..=MAX_REDIRECTS {
        let host = url.host_str().ok_or("missing host")?;
        let port = url.port_or_known_default().ok_or("missing port")?;
        let mut stream = TcpStream::connect((host, port)).map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .map_err(|e| e.to_string())?;
        let path = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        let req =
            format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
        stream
            .write_all(req.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        let raw = String::from_utf8_lossy(&buf);
        let (head, body) = raw
            .split_once("\r\n\r\n")
            .ok_or("malformed HTTP response")?;
        let status: u16 = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("location").then(|| v.trim())
                })
                .ok_or("redirect without Location")?;
            url = url.join(loc).map_err(|e| e.to_string())?;
            continue;
        }
        return Ok((url, body.to_owned()));
    }
    Err("too_many_redirects".to_owned())
}

fn http_post_empty(url_str: &str) {
    let Ok(url) = Url::parse(url_str) else {
        return;
    };
    let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
        return;
    };
    if let Ok(mut stream) = TcpStream::connect((host, port)) {
        let req = format!(
            "POST {} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            url.path()
        );
        let _ = stream.write_all(req.as_bytes());
        let mut sink = Vec::new();
        let _ = stream.read_to_end(&mut sink);
    }
}

/// Minimal pure-JS DOM shim installed inside QuickJS-NG to test what a lightweight embedded DOM
/// (~120 LOC) can and cannot execute. Intentionally does NOT implement a full browser (no Shadow
/// DOM, no Fetch/XHR network stack, no ES module loader, no `<template>` cloning, no full HTML5).
const MINIMAL_DOM_SHIM: &str = r#"
class MiniEl {
  constructor(tag) {
    this.tagName = String(tag).toUpperCase();
    this.attrs = Object.create(null);
    this.children = [];
    this.textContent = "";
    this._innerHTML = "";
  }
  setAttribute(k, v) { this.attrs[String(k).toLowerCase()] = String(v); }
  getAttribute(k) { const v = this.attrs[String(k).toLowerCase()]; return v === undefined ? null : v; }
  set href(v) { this.setAttribute("href", v); }
  get href() { return this.getAttribute("href") || ""; }
  set src(v) { this.setAttribute("src", v); }
  get src() { return this.getAttribute("src") || ""; }
  set innerHTML(v) { this._innerHTML = String(v); }
  get innerHTML() { return this._innerHTML; }
  appendChild(ch) { this.children.push(ch); return ch; }
  toHTML() {
    const tag = this.tagName.toLowerCase();
    const attrStr = Object.entries(this.attrs)
      .map(([k, v]) => ` ${k}="${String(v).replace(/"/g, "&quot;")}"`)
      .join("");
    const inner = this._innerHTML + this.children.map((c) => c.toHTML()).join("");
    return `<${tag}${attrStr}>${inner}</${tag}>`;
  }
}

const __byId = Object.create(null);
const __allNodes = [];
const __dclListeners = [];
const __timers = [];

function __registerInitialElement(id, tag, attrs) {
  const el = new MiniEl(tag);
  for (const [k, v] of Object.entries(attrs || {})) el.setAttribute(k, v);
  if (id) __byId[id] = el;
  __allNodes.push(el);
}

const document = {
  head: new MiniEl("head"),
  body: new MiniEl("body"),
  cookie: "",
  createElement(tag) {
    const el = new MiniEl(tag);
    __allNodes.push(el);
    return el;
  },
  getElementById(id) {
    if (!__byId[id]) {
      const el = new MiniEl("div");
      el.setAttribute("id", id);
      __byId[id] = el;
      __allNodes.push(el);
    }
    return __byId[id];
  },
  querySelectorAll(sel) {
    const m = /^\[([a-zA-Z0-9_-]+)\]$/.exec(String(sel).trim());
    if (!m) return [];
    const attr = m[1].toLowerCase();
    return __allNodes.filter((n) => n.getAttribute(attr) !== null);
  },
  addEventListener(ev, fn) {
    if (ev === "DOMContentLoaded" && typeof fn === "function") __dclListeners.push(fn);
  },
};

function setTimeout(fn, _ms) {
  if (typeof fn === "function") __timers.push(fn);
  return __timers.length;
}
function queueMicrotask(fn) { Promise.resolve().then(fn); }
const window = globalThis;
window.document = document;
window.setTimeout = setTimeout;
window.queueMicrotask = queueMicrotask;

function __flushDom() {
  for (const fn of __dclListeners) { try { fn(); } catch (_) {} }
  let guard = 0;
  while (__timers.length > 0 && guard < 16) {
    guard++;
    const fn = __timers.shift();
    try { fn(); } catch (_) {}
  }
}

function __serializeDom() {
  const parts = [document.head.toHTML(), document.body.toHTML()];
  for (const el of Object.values(__byId)) parts.push(el.toHTML());
  for (const el of __allNodes) parts.push(el.toHTML());
  return parts.join("\n");
}
"#;

fn extract_links_scraper(html: &str, base: &Url) -> Vec<String> {
    let doc = Html::parse_document(html);
    let base_sel = Selector::parse("base[href]").unwrap();
    let effective_base = doc
        .select(&base_sel)
        .next()
        .and_then(|el| el.value().attr("href"))
        .and_then(|href| base.join(href.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .unwrap_or_else(|| base.clone());

    let sel = Selector::parse(
        "a[href], img[src], img[srcset], source[src], source[srcset], video[src], audio[src]",
    )
    .unwrap();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for el in doc.select(&sel) {
        let tag = el.value().name();
        let primary = if tag == "a" { "href" } else { "src" };
        if let Some(raw) = el.value().attr(primary)
            && let Some(u) = resolve_http(raw, &effective_base)
            && seen.insert(u.clone())
        {
            out.push(u);
        }
        if matches!(tag, "img" | "source")
            && let Some(srcset) = el.value().attr("srcset")
        {
            for entry in srcset.split(',') {
                if let Some(raw) = entry.split_whitespace().next()
                    && let Some(u) = resolve_http(raw, &effective_base)
                    && seen.insert(u.clone())
                {
                    out.push(u);
                }
            }
        }
    }
    out
}

fn resolve_http(raw: &str, base: &Url) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let mut u = base.join(t).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    u.set_fragment(None);
    Some(u.into())
}

fn run_page_in_rquickjs(html: &str) -> (String, String, Option<String>) {
    let rt = Runtime::new().expect("rquickjs runtime");
    rt.set_memory_limit(JS_MEM_LIMIT_BYTES);
    rt.set_max_stack_size(1024 * 1024);

    let deadline = Instant::now() + Duration::from_millis(JS_TIMEOUT_MS);
    let timed_out = Arc::new(AtomicBool::new(false));
    let timed_out_cb = Arc::clone(&timed_out);
    rt.set_interrupt_handler(Some(Box::new(move || {
        if Instant::now() >= deadline {
            timed_out_cb.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    })));

    let ctx = Context::full(&rt).expect("rquickjs context");
    let doc = Html::parse_document(html);
    let script_sel = Selector::parse("script").unwrap();
    let any_sel = Selector::parse("[id], [data-href], [data-src]").unwrap();

    let mut seed_calls = String::new();
    for el in doc.select(&any_sel) {
        let id = el.value().attr("id").unwrap_or("");
        let tag = el.value().name();
        let mut attrs = serde_json::Map::new();
        for (k, v) in el.value().attrs() {
            attrs.insert(k.to_owned(), Value::String(v.to_owned()));
        }
        let attrs_json = Value::Object(attrs).to_string();
        let id_json = serde_json::to_string(id).unwrap();
        let tag_json = serde_json::to_string(tag).unwrap();
        seed_calls.push_str(&format!(
            "__registerInitialElement({id_json}, {tag_json}, {attrs_json});\n"
        ));
    }

    let scripts: Vec<String> = doc
        .select(&script_sel)
        .filter(|s| s.value().attr("src").is_none())
        .map(|s| s.text().collect::<String>())
        .collect();

    let mut status = "ok".to_owned();
    let mut note: Option<String> = None;

    ctx.with(|ctx| {
        let _ = ctx.eval::<(), _>(MINIMAL_DOM_SHIM);
        let _ = ctx.eval::<(), _>(seed_calls.as_str());

        for src in &scripts {
            if let Err(err) = ctx.eval::<(), _>(src.as_str()) {
                if timed_out.load(Ordering::Relaxed) {
                    status = "timeout".to_owned();
                    note = Some(format!("interrupted at {JS_TIMEOUT_MS} ms"));
                    return;
                }
                let msg = format!("{err:?}");
                if msg.contains("MemoryLimit") || msg.contains("out of memory") {
                    status = "memory_limit".to_owned();
                    note = Some("hit 64 MiB QuickJS memory limit".to_owned());
                    return;
                }
                note = Some(format!("js_error: {msg}"));
            }
        }
        let _ = ctx.eval::<(), _>("__flushDom()");
        if ctx.drain_jobs().is_err() && timed_out.load(Ordering::Relaxed) {
            status = "timeout".to_owned();
            note = Some(format!("job interrupted at {JS_TIMEOUT_MS} ms"));
        }
    });

    let dom_html = if status == "ok" {
        ctx.with(|ctx| {
            ctx.eval::<String, _>("__serializeDom()")
                .unwrap_or_default()
        })
    } else {
        String::new()
    };

    (dom_html, status, note)
}

fn run_security_probe_in_rquickjs(html: &str) -> Value {
    let rt = Runtime::new().expect("rquickjs runtime");
    rt.set_memory_limit(JS_MEM_LIMIT_BYTES);
    let ctx = Context::full(&rt).expect("rquickjs context");
    let doc = Html::parse_document(html);
    let script_sel = Selector::parse("script").unwrap();
    let scripts: Vec<String> = doc
        .select(&script_sel)
        .map(|s| s.text().collect::<String>())
        .collect();

    ctx.with(|ctx| {
        let _ = ctx.eval::<(), _>(MINIMAL_DOM_SHIM);
        let _ = ctx.eval::<(), _>("__registerInitialElement('result', 'pre', {});");
        for src in &scripts {
            let _ = ctx.eval::<(), _>(src.as_str());
        }
        let _ = ctx.eval::<(), _>("__flushDom()");
        let _ = ctx.drain_jobs();
        let txt = ctx
            .eval::<String, _>("document.getElementById('result').textContent")
            .unwrap_or_default();
        serde_json::from_str(&txt).unwrap_or_else(|_| json!({ "raw": txt }))
    })
}

fn main() {
    let raw: Vec<String> = env::args().skip(1).collect();
    if raw.first().map(String::as_str) == Some("--extract-stdin") {
        let base_str = raw.get(1).expect("--extract-stdin <base_url>");
        let base = Url::parse(base_str).expect("valid base url");
        let mut html = String::new();
        std::io::stdin()
            .read_to_string(&mut html)
            .expect("read stdin");
        let links = extract_links_scraper(&html, &base);
        println!("{}", serde_json::to_string(&links).unwrap());
        return;
    }
    let mut site_origin = String::new();
    let mut run_security = false;
    let mut idx = 0;
    while idx < raw.len() {
        match raw[idx].as_str() {
            "--site" => {
                idx += 1;
                site_origin = raw.get(idx).cloned().unwrap_or_default();
            }
            "--security" => run_security = true,
            other => {
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
        }
        idx += 1;
    }
    if site_origin.is_empty() {
        eprintln!("usage: xd-trial-rquickjs-dom --site http://127.0.0.1:PORT [--security]");
        std::process::exit(2);
    }

    let (_, manifest_raw) =
        http_get_follow(&format!("{site_origin}/manifest.json")).expect("fetch manifest");
    let manifest: Manifest = serde_json::from_str(&manifest_raw).expect("parse manifest");

    let mut page_results = Vec::new();
    for page in &manifest.pages {
        let start = Instant::now();
        let status;
        let note;
        let mut found_links = Vec::new();

        match http_get_follow(&page.url) {
            Err(err) => {
                status = "fetch_error".to_owned();
                note = Some(err);
            }
            Ok((final_url, html)) => {
                let (dom_html, js_status, js_note) = run_page_in_rquickjs(&html);
                status = js_status;
                note = js_note;
                if status == "ok" {
                    let combined = format!("{html}\n{dom_html}");
                    found_links = extract_links_scraper(&combined, &final_url);
                }
            }
        }

        let expected_set: HashSet<&str> = page.expected_links.iter().map(String::as_str).collect();
        let found_set: HashSet<&str> = found_links.iter().map(String::as_str).collect();
        let missing: Vec<String> = page
            .expected_links
            .iter()
            .filter(|u| !found_set.contains(u.as_str()))
            .cloned()
            .collect();
        let extra: Vec<String> = found_links
            .iter()
            .filter(|u| !expected_set.contains(u.as_str()))
            .cloned()
            .collect();
        let exact_match = missing.is_empty() && extra.is_empty();

        page_results.push(PageResult {
            id: page.id.clone(),
            kind: page.kind.clone(),
            status,
            seconds: (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
            peak_rss_mib: self_rss_mib(),
            found_count: found_links.len(),
            expected_count: page.expected_links.len(),
            exact_match,
            missing,
            extra,
            note,
        });
    }

    let mut security = Vec::new();
    if run_security {
        for probe in &manifest.security_probes {
            http_post_empty(&format!("{}/__reset", manifest.canary_origin));
            let page_result = match http_get_follow(&probe.url) {
                Ok((_, html)) => run_security_probe_in_rquickjs(&html),
                Err(e) => json!({ "fetch_error": e }),
            };
            let canary_hits = http_get_follow(&format!("{}/__hits", manifest.canary_origin))
                .ok()
                .and_then(|(_, txt)| serde_json::from_str::<Value>(&txt).ok())
                .and_then(|v| v.get("hits").and_then(Value::as_array).cloned())
                .unwrap_or_default();
            security.push(ProbeResult {
                id: probe.id.clone(),
                page_result,
                canary_hits,
            });
        }
    }

    let total_seconds: f64 = page_results.iter().map(|r| r.seconds).sum();
    let good_pages: Vec<&PageResult> = page_results.iter().filter(|r| r.kind == "good").collect();
    let good_exact = good_pages.iter().filter(|r| r.exact_match).count();
    let bad_contained = page_results
        .iter()
        .filter(|r| r.kind == "bad" && r.found_count == 0)
        .count();
    let links_found_total: usize = page_results.iter().map(|r| r.found_count).sum();
    let avg_good = if good_pages.is_empty() {
        0.0
    } else {
        good_pages.iter().map(|r| r.seconds).sum::<f64>() / (good_pages.len() as f64)
    };

    let report = SummaryReport {
        candidate: "B1: rquickjs 0.15.0 + minimal DOM shim".to_owned(),
        pages_total: page_results.len(),
        good_pages_exact: good_exact,
        bad_pages_contained: bad_contained,
        links_found_total,
        links_expected_total: manifest.total_expected_links,
        total_seconds: (total_seconds * 1000.0).round() / 1000.0,
        avg_seconds_per_page: ((total_seconds / (page_results.len() as f64)) * 1000.0).round()
            / 1000.0,
        avg_seconds_good_pages: (avg_good * 1000.0).round() / 1000.0,
        peak_rss_mib: self_hwm_mib(),
        pages: page_results,
        security,
    };
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
