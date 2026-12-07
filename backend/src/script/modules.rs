//! Native modules exposed to source scripts.
//!
//! All functions are synchronous. Fallible functions return `Result`, so
//! scripts can use the `?` operator.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use rune::{ContextError, Module, Value};

use super::convert::{display, json_to_rune, rune_to_json};
use super::host;
use crate::timeutil;

type R<T> = Result<T, String>;

pub fn install(context: &mut rune::Context) -> Result<(), ContextError> {
    context.install(http_module()?)?;
    context.install(html_module()?)?;
    context.install(xml_module()?)?;
    context.install(json_module()?)?;
    context.install(log_module()?)?;
    context.install(time_module()?)?;
    context.install(url_module()?)?;
    context.install(regex_module()?)?;
    context.install(assets_module()?)?;
    context.install(util_module()?)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// http
// ---------------------------------------------------------------------------

const MAX_BODY: u64 = 32 * 1024 * 1024;

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct RequestOpts {
    method: Option<String>,
    url: String,
    headers: HashMap<String, String>,
    query: Vec<(String, String)>,
    body: Option<String>,
    json: Option<serde_json::Value>,
    form: Option<HashMap<String, String>>,
    timeout_secs: Option<u64>,
}

struct Response {
    status: u16,
    url: String,
    headers: serde_json::Map<String, serde_json::Value>,
    body: String,
}

fn client() -> R<reqwest::blocking::Client> {
    host::check_cancelled()?;
    host::with_host(|h| {
        h.http_requests += 1;
        h.client.clone()
    })
    .ok_or_else(|| "http is only available while a source is running".to_string())
}

fn execute(opts: RequestOpts) -> R<Response> {
    let client = client()?;
    let method = opts.method.as_deref().unwrap_or("GET").to_uppercase();
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
    host::log("debug", format!("http {method} {}", opts.url));
    let mut req = client.request(method, &opts.url);
    for (k, v) in &opts.headers {
        req = req.header(k, v);
    }
    if !opts.query.is_empty() {
        req = req.query(&opts.query);
    }
    if let Some(t) = opts.timeout_secs {
        req = req.timeout(std::time::Duration::from_secs(t.clamp(1, 300)));
    }
    if let Some(j) = &opts.json {
        req = req.json(j);
    } else if let Some(f) = &opts.form {
        req = req.form(f);
    } else if let Some(b) = opts.body {
        req = req.body(b);
    }
    let resp = req.send().map_err(|e| format!("request to {} failed: {e}", opts.url))?;
    let status = resp.status().as_u16();
    let url = resp.url().to_string();
    let mut headers = serde_json::Map::new();
    for (k, v) in resp.headers() {
        headers.insert(
            k.as_str().to_string(),
            serde_json::Value::String(v.to_str().unwrap_or("").to_string()),
        );
    }
    let mut buf = Vec::new();
    resp.take(MAX_BODY)
        .read_to_end(&mut buf)
        .map_err(|e| format!("reading response failed: {e}"))?;
    let body = String::from_utf8_lossy(&buf).into_owned();
    Ok(Response {
        status,
        url,
        headers,
        body,
    })
}

fn ensure_ok(r: Response) -> R<Response> {
    if (200..300).contains(&r.status) {
        Ok(r)
    } else {
        let snippet: String = r.body.chars().take(300).collect();
        Err(format!("HTTP {} for {}: {}", r.status, r.url, snippet))
    }
}

fn http_get(url: &str) -> R<String> {
    Ok(ensure_ok(execute(RequestOpts {
        url: url.to_string(),
        ..Default::default()
    })?)?
    .body)
}

fn http_get_json(url: &str) -> R<Value> {
    let body = ensure_ok(execute(RequestOpts {
        url: url.to_string(),
        headers: HashMap::from([("accept".to_string(), "application/json".to_string())]),
        ..Default::default()
    })?)?
    .body;
    let j: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("invalid JSON from {url}: {e}"))?;
    json_to_rune(j)
}

fn http_post_json(url: &str, payload: Value) -> R<Value> {
    let body = ensure_ok(execute(RequestOpts {
        method: Some("POST".into()),
        url: url.to_string(),
        json: Some(rune_to_json(&payload)?),
        ..Default::default()
    })?)?
    .body;
    let j: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("invalid JSON from {url}: {e}"))?;
    json_to_rune(j)
}

/// `http::request(#{ method, url, headers, query, body, json, form, timeout_secs })`
/// returns `#{ status, ok, url, headers, body }` and does not fail on non-2xx statuses.
fn http_request(opts: Value) -> R<Value> {
    let mut j = rune_to_json(&opts)?;
    // allow query as an object
    if let Some(q) = j.get_mut("query")
        && let serde_json::Value::Object(map) = q
    {
        let pairs: Vec<serde_json::Value> = map
            .iter()
            .map(|(k, v)| serde_json::json!([k, v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string())]))
            .collect();
        *q = serde_json::Value::Array(pairs);
    }
    let opts: RequestOpts = serde_json::from_value(j).map_err(|e| format!("invalid request options: {e}"))?;
    let r = execute(opts)?;
    json_to_rune(serde_json::json!({
        "status": r.status,
        "ok": (200..300).contains(&r.status),
        "url": r.url,
        "headers": r.headers,
        "body": r.body,
    }))
}

fn http_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("http")?;
    m.function("get", http_get).build()?;
    m.function("get_json", http_get_json).build()?;
    m.function("post_json", http_post_json).build()?;
    m.function("request", http_request).build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// html
// ---------------------------------------------------------------------------

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn element_json(el: scraper::ElementRef<'_>) -> serde_json::Value {
    let mut attrs = serde_json::Map::new();
    for (k, v) in el.value().attrs() {
        attrs.insert(k.to_string(), serde_json::Value::String(v.to_string()));
    }
    serde_json::json!({
        "tag": el.value().name(),
        "text": collapse_ws(&el.text().collect::<String>()),
        "html": el.html(),
        "inner_html": el.inner_html(),
        "attrs": attrs,
    })
}

fn parse_selector(selector: &str) -> R<scraper::Selector> {
    scraper::Selector::parse(selector).map_err(|e| format!("invalid selector `{selector}`: {e}"))
}

/// `html::query(html, "css selector")` -> vector of `#{ tag, text, html, inner_html, attrs }`.
fn html_select(html: &str, selector: &str) -> R<Value> {
    let sel = parse_selector(selector)?;
    let doc = scraper::Html::parse_document(html);
    let items: Vec<serde_json::Value> = doc.select(&sel).map(element_json).collect();
    json_to_rune(serde_json::Value::Array(items))
}

fn html_select_first(html: &str, selector: &str) -> R<Option<Value>> {
    let sel = parse_selector(selector)?;
    let doc = scraper::Html::parse_document(html);
    match doc.select(&sel).next() {
        Some(el) => Ok(Some(json_to_rune(element_json(el))?)),
        None => Ok(None),
    }
}

/// `html::attrs(html, selector, attr)` -> vector of attribute values.
fn html_attrs(html: &str, selector: &str, attr: &str) -> R<Vec<String>> {
    let sel = parse_selector(selector)?;
    let doc = scraper::Html::parse_document(html);
    Ok(doc
        .select(&sel)
        .filter_map(|e| e.value().attr(attr).map(|s| s.to_string()))
        .collect())
}

/// `html::texts(html, selector)` -> vector of the elements' (whitespace collapsed) texts.
fn html_texts(html: &str, selector: &str) -> R<Vec<String>> {
    let sel = parse_selector(selector)?;
    let doc = scraper::Html::parse_document(html);
    Ok(doc
        .select(&sel)
        .map(|e| collapse_ws(&e.text().collect::<String>()))
        .collect())
}

/// `html::text(html)` strips all tags.
fn html_text(html: &str) -> String {
    let doc = scraper::Html::parse_fragment(html);
    collapse_ws(&doc.root_element().text().collect::<String>())
}

fn html_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("html")?;
    m.function("query", html_select).build()?;
    m.function("query_first", html_select_first).build()?;
    m.function("attrs", html_attrs).build()?;
    m.function("texts", html_texts).build()?;
    m.function("text", html_text).build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// xml
// ---------------------------------------------------------------------------

fn xml_node_json(node: roxmltree::Node<'_, '_>) -> serde_json::Value {
    let mut attrs = serde_json::Map::new();
    for a in node.attributes() {
        attrs.insert(a.name().to_string(), serde_json::Value::String(a.value().to_string()));
    }
    let children: Vec<serde_json::Value> = node.children().filter(|c| c.is_element()).map(xml_node_json).collect();
    let text: String = node
        .children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect();
    serde_json::json!({
        "name": node.tag_name().name(),
        "namespace": node.tag_name().namespace(),
        "attrs": attrs,
        "text": text.trim(),
        "children": children,
    })
}

fn parse_xml(text: &str) -> R<roxmltree::Document<'_>> {
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(text, opts).map_err(|e| format!("invalid XML: {e}"))
}

/// `xml::parse(text)` -> root node `#{ name, namespace, attrs, text, children }`.
fn xml_parse(text: &str) -> R<Value> {
    let doc = parse_xml(text)?;
    json_to_rune(xml_node_json(doc.root_element()))
}

/// `xml::find_all(text, "entry")` -> all elements with that local name.
fn xml_find_all(text: &str, name: &str) -> R<Value> {
    let doc = parse_xml(text)?;
    let items: Vec<serde_json::Value> = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == name)
        .map(xml_node_json)
        .collect();
    json_to_rune(serde_json::Value::Array(items))
}

fn find_child<'a>(node: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    node.get("children")?
        .as_array()?
        .iter()
        .find(|c| c.get("name").and_then(|n| n.as_str()) == Some(name))
}

/// `xml::child(node, "title")` -> first direct child element with that local name.
fn xml_child(node: Value, name: &str) -> R<Option<Value>> {
    let j = rune_to_json(&node)?;
    match find_child(&j, name) {
        Some(c) => Ok(Some(json_to_rune(c.clone())?)),
        None => Ok(None),
    }
}

/// `xml::children(node, "link")` -> all direct child elements with that local name.
fn xml_children(node: Value, name: &str) -> R<Value> {
    let j = rune_to_json(&node)?;
    let items: Vec<serde_json::Value> = j
        .get("children")
        .and_then(|c| c.as_array())
        .map(|a| {
            a.iter()
                .filter(|c| c.get("name").and_then(|n| n.as_str()) == Some(name))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    json_to_rune(serde_json::Value::Array(items))
}

/// `xml::child_text(node, "title")` -> text of the first matching child.
fn xml_child_text(node: Value, name: &str) -> R<Option<String>> {
    let j = rune_to_json(&node)?;
    Ok(find_child(&j, name)
        .and_then(|c| c.get("text"))
        .and_then(|t| t.as_str())
        .map(|s| s.to_string()))
}

/// `xml::find(node, "thumbnail")` -> first descendant element (depth first) with that local name.
fn xml_find(node: Value, name: &str) -> R<Option<Value>> {
    fn walk<'a>(n: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
        for c in n.get("children")?.as_array()? {
            if c.get("name").and_then(|v| v.as_str()) == Some(name) {
                return Some(c);
            }
            if let Some(found) = walk(c, name) {
                return Some(found);
            }
        }
        None
    }
    let j = rune_to_json(&node)?;
    match walk(&j, name) {
        Some(c) => Ok(Some(json_to_rune(c.clone())?)),
        None => Ok(None),
    }
}

fn xml_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("xml")?;
    m.function("parse", xml_parse).build()?;
    m.function("find_all", xml_find_all).build()?;
    m.function("find", xml_find).build()?;
    m.function("child", xml_child).build()?;
    m.function("children", xml_children).build()?;
    m.function("child_text", xml_child_text).build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// json
// ---------------------------------------------------------------------------

fn json_parse(s: &str) -> R<Value> {
    let j: serde_json::Value = serde_json::from_str(s).map_err(|e| format!("invalid JSON: {e}"))?;
    json_to_rune(j)
}

fn json_stringify(v: Value) -> R<String> {
    Ok(rune_to_json(&v)?.to_string())
}

fn json_stringify_pretty(v: Value) -> R<String> {
    serde_json::to_string_pretty(&rune_to_json(&v)?).map_err(|e| e.to_string())
}

fn json_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("json")?;
    m.function("parse", json_parse).build()?;
    m.function("stringify", json_stringify).build()?;
    m.function("stringify_pretty", json_stringify_pretty).build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// log
// ---------------------------------------------------------------------------

fn log_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("log")?;
    m.function("debug", |v: Value| host::log("debug", display(&v)))
        .build()?;
    m.function("info", |v: Value| host::log("info", display(&v))).build()?;
    m.function("warn", |v: Value| host::log("warn", display(&v))).build()?;
    m.function("error", |v: Value| host::log("error", display(&v)))
        .build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// time
// ---------------------------------------------------------------------------

fn time_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("time")?;
    m.function("now", timeutil::now_str).build()?;
    m.function("now_unix", || timeutil::now().timestamp()).build()?;
    m.function("from_unix", |s: i64| timeutil::from_unix(s).map(timeutil::fmt))
        .build()?;
    m.function("unix", |s: &str| timeutil::parse_any(s).map(|d| d.timestamp()))
        .build()?;
    m.function("parse", |s: &str| timeutil::parse_any(s).map(timeutil::fmt))
        .build()?;
    m.function("parse_format", |s: &str, f: &str| {
        timeutil::parse_with_format(s, f).map(timeutil::fmt)
    })
    .build()?;
    m.function("parse_human", |s: &str| timeutil::parse_human(s).map(timeutil::fmt))
        .build()?;
    m.function("parse_relative", |s: &str| {
        timeutil::parse_relative(s).map(timeutil::fmt)
    })
    .build()?;
    m.function("parse_duration", |s: &str| timeutil::parse_duration(s))
        .build()?;
    m.function("format", |s: &str, f: &str| {
        timeutil::parse_any(s).map(|d| d.format(f).to_string())
    })
    .build()?;
    m.function("add_seconds", |s: &str, n: i64| {
        timeutil::parse_any(s).map(|d| timeutil::fmt(d + chrono::Duration::seconds(n)))
    })
    .build()?;
    m.function("age_days", |s: &str| {
        timeutil::parse_any(s).map(|d| (timeutil::now() - d).num_seconds() as f64 / 86400.0)
    })
    .build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// url
// ---------------------------------------------------------------------------

fn url_join(base: &str, rel: &str) -> R<String> {
    let b = url::Url::parse(base).map_err(|e| format!("invalid base url `{base}`: {e}"))?;
    b.join(rel)
        .map(|u| u.to_string())
        .map_err(|e| format!("cannot join `{rel}` to `{base}`: {e}"))
}

fn url_query_param(u: &str, key: &str) -> Option<String> {
    let u = url::Url::parse(u).ok()?;
    u.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned())
}

fn url_set_query_param(u: &str, key: &str, value: Value) -> R<String> {
    let mut parsed = url::Url::parse(u).map_err(|e| format!("invalid url `{u}`: {e}"))?;
    let value = display(&value);
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| k != key)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut q = parsed.query_pairs_mut();
        q.clear();
        for (k, v) in &pairs {
            q.append_pair(k, v);
        }
        q.append_pair(key, &value);
    }
    Ok(parsed.to_string())
}

fn url_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("url")?;
    m.function("join", url_join).build()?;
    m.function("encode", |s: &str| {
        url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>()
    })
    .build()?;
    m.function("decode", |s: &str| {
        url::form_urlencoded::parse(format!("x={s}").as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    })
    .build()?;
    m.function("query_param", url_query_param).build()?;
    m.function("set_query_param", url_set_query_param).build()?;
    m.function("host", |s: &str| {
        url::Url::parse(s)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_string()))
    })
    .build()?;
    m.function("path", |s: &str| url::Url::parse(s).ok().map(|u| u.path().to_string()))
        .build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// regex
// ---------------------------------------------------------------------------

thread_local! {
    static REGEX_CACHE: RefCell<HashMap<String, regex::Regex>> = RefCell::new(HashMap::new());
}

fn with_regex<T>(pattern: &str, f: impl FnOnce(&regex::Regex) -> T) -> R<T> {
    REGEX_CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if !c.contains_key(pattern) {
            if c.len() > 256 {
                c.clear();
            }
            let re = regex::Regex::new(pattern).map_err(|e| format!("invalid regex `{pattern}`: {e}"))?;
            c.insert(pattern.to_string(), re);
        }
        Ok(f(&c[pattern]))
    })
}

fn caps_vec(c: regex::Captures<'_>) -> Vec<Option<String>> {
    c.iter().map(|m| m.map(|m| m.as_str().to_string())).collect()
}

fn regex_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("regex")?;
    m.function("is_match", |p: &str, t: &str| with_regex(p, |re| re.is_match(t)))
        .build()?;
    m.function("find", |p: &str, t: &str| {
        with_regex(p, |re| re.find(t).map(|m| m.as_str().to_string()))
    })
    .build()?;
    m.function("find_all", |p: &str, t: &str| {
        with_regex(p, |re| {
            re.find_iter(t).map(|m| m.as_str().to_string()).collect::<Vec<_>>()
        })
    })
    .build()?;
    m.function("captures", |p: &str, t: &str| {
        with_regex(p, |re| re.captures(t).map(caps_vec))
    })
    .build()?;
    m.function("captures_all", |p: &str, t: &str| {
        with_regex(p, |re| re.captures_iter(t).map(caps_vec).collect::<Vec<_>>())
    })
    .build()?;
    m.function("replace_all", |p: &str, t: &str, rep: &str| {
        with_regex(p, |re| re.replace_all(t, rep).into_owned())
    })
    .build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// assets
// ---------------------------------------------------------------------------

/// Resolve a path relative to the source directory, refusing to escape it.
pub fn resolve_asset(dir: &Path, rel: &str) -> R<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path
        .components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!("invalid asset path `{rel}`"));
    }
    Ok(dir.join(rel_path))
}

fn asset_path(rel: &str) -> R<PathBuf> {
    let dir = host::with_host(|h| h.source_dir.clone()).ok_or("assets are only available while a source is running")?;
    resolve_asset(&dir, rel)
}

fn assets_read(rel: &str) -> R<String> {
    let p = asset_path(rel)?;
    std::fs::read_to_string(&p).map_err(|e| format!("cannot read asset `{rel}`: {e}"))
}

fn assets_read_json(rel: &str) -> R<Value> {
    let s = assets_read(rel)?;
    json_parse(&s)
}

fn assets_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("assets")?;
    m.function("read", assets_read).build()?;
    m.function("read_json", assets_read_json).build()?;
    m.function("exists", |rel: &str| {
        asset_path(rel).map(|p| p.exists()).unwrap_or(false)
    })
    .build()?;
    Ok(m)
}

// ---------------------------------------------------------------------------
// util
// ---------------------------------------------------------------------------

fn util_module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("util")?;
    m.function(
        "sleep_ms",
        |ms: i64| host::sleep_cancellable(ms.clamp(0, 60_000) as u64),
    )
    .build()?;
    m.function("is_cancelled", host::is_cancelled).build()?;
    m.function("to_string", |v: Value| display(&v)).build()?;
    m.function("to_int", |s: &str| {
        let digits: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '-').collect();
        digits.parse::<i64>().ok()
    })
    .build()?;
    m.function("trim", |s: &str| s.trim().to_string()).build()?;
    Ok(m)
}
