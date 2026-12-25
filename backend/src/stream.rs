//! Watching videos through the server without downloading them.
//!
//! yt-dlp finds the stream URLs of a video; the browser then plays them through this proxy, which
//! sends the headers and cookies the site expects. Nothing is written to disk.
//!
//! Two kinds of streams are supported: single files containing video and audio (range requests are
//! passed on, so seeking works) and HLS, whose playlists are rewritten so that everything they
//! refer to is loaded through the proxy too. The browser only ever sees numbered resources of a
//! session, so the proxy can't be asked for arbitrary URLs.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use futures_util::stream;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::db::Video;
use crate::downloads::Downloader;

/// Opening a video again within this time doesn't run yt-dlp again.
const REUSE_FOR: Duration = Duration::from_secs(10 * 60);
/// Sessions are dropped when nothing was requested for this long (the player then opens a new one).
const IDLE_TIMEOUT: Duration = Duration::from_secs(3 * 60 * 60);
const MAX_PLAYLIST_SIZE: usize = 20 * 1024 * 1024;
/// File types browsers can play without conversion.
const PLAYABLE_EXTS: [&str; 6] = ["mp4", "m4v", "mov", "webm", "ogv", "3gp"];
const PLAYLIST_TYPE: &str = "application/vnd.apple.mpegurl";

#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    #[error("stream not found or expired")]
    NotFound,
    #[error("the site offers no stream that can be played in the browser")]
    Unsupported,
    #[error("{0}")]
    Resolve(String),
    #[error("upstream error: {0}")]
    Upstream(String),
}

impl From<reqwest::Error> for StreamError {
    fn from(e: reqwest::Error) -> Self {
        Self::Upstream(e.without_url().to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    File,
    Hls,
}

/// A stream the player can choose, best quality first.
#[derive(Debug, Clone, Serialize)]
pub struct StreamOption {
    pub kind: StreamKind,
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StreamInfo {
    pub streams: Vec<StreamOption>,
}

// ---------------------------------------------------------------------------
// choosing streams from yt-dlp's output
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Candidate {
    kind: StreamKind,
    url: Url,
    height: Option<i64>,
    bitrate: f64,
    ext: String,
    headers: HeaderMap,
    cookies: String,
    /// sites that throttle long responses want files to be requested in pieces of this size
    chunk_size: Option<u64>,
}

impl Candidate {
    fn label(&self) -> String {
        match (self.kind, self.height) {
            (StreamKind::File, Some(h)) => format!("{h}p"),
            (StreamKind::File, None) => self.ext.to_uppercase(),
            (StreamKind::Hls, Some(h)) => format!("Adaptive (up to {h}p)"),
            (StreamKind::Hls, None) => "Adaptive".into(),
        }
    }
}

/// The playable streams of a video, best first.
fn candidates(info: &Value) -> Vec<Candidate> {
    // some pages are playlists even though `--no-playlist` was given: take their first video
    if let Some(entries) = info["entries"].as_array() {
        return entries
            .iter()
            .map(candidates)
            .find(|c| !c.is_empty())
            .unwrap_or_default();
    }
    // a video with a single format may have its fields at the top level
    let formats = match info["formats"].as_array() {
        Some(f) => f.iter().collect(),
        None => vec![info],
    };
    let mut out: Vec<Candidate> = Vec::new();
    for f in formats {
        // unknown codecs are missing or null, "none" means there is no such track
        let has = |key: &str| f[key].as_str() != Some("none");
        if !has("vcodec") || f["has_drm"] == Value::Bool(true) {
            continue;
        }
        let ext = f["ext"].as_str().unwrap_or_default();
        let (kind, url) = match f["protocol"].as_str().unwrap_or_default() {
            "http" | "https" if has("acodec") && PLAYABLE_EXTS.contains(&ext) => (StreamKind::File, &f["url"]),
            // the master playlist holds every quality and separate audio tracks
            "m3u8" | "m3u8_native" if f["manifest_url"].is_string() => (StreamKind::Hls, &f["manifest_url"]),
            "m3u8" | "m3u8_native" if has("acodec") => (StreamKind::Hls, &f["url"]),
            _ => continue,
        };
        let Some(url) = url.as_str().and_then(http_url) else {
            continue;
        };
        let height = f["height"].as_i64();
        let bitrate = f["tbr"].as_f64().unwrap_or(0.0);
        if let Some(known) = out.iter_mut().find(|c| c.url == url) {
            known.height = known.height.max(height);
            known.bitrate = known.bitrate.max(bitrate);
            continue;
        }
        out.push(Candidate {
            kind,
            url,
            height,
            bitrate,
            ext: ext.to_string(),
            headers: request_headers(&f["http_headers"]),
            cookies: f["cookies"].as_str().unwrap_or_default().to_string(),
            chunk_size: f["downloader_options"]["http_chunk_size"].as_u64().filter(|n| *n > 0),
        });
    }
    // stable: with equal quality yt-dlp's preferred format (the last one) wins, files before HLS
    out.reverse();
    out.sort_by(|a, b| {
        b.height
            .cmp(&a.height)
            .then((a.kind == StreamKind::Hls).cmp(&(b.kind == StreamKind::Hls)))
            .then(b.bitrate.total_cmp(&a.bitrate))
    });
    // one entry per quality is enough to choose from
    let mut labels = std::collections::HashSet::new();
    out.retain(|c| labels.insert(c.label()));
    out
}

fn http_url(s: &str) -> Option<Url> {
    Url::parse(s).ok().filter(|u| matches!(u.scheme(), "http" | "https"))
}

fn request_headers(v: &Value) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (k, v) in v.as_object().into_iter().flatten() {
        if let (Ok(k), Some(Ok(v))) = (HeaderName::from_str(k), v.as_str().map(HeaderValue::from_str)) {
            out.insert(k, v);
        }
    }
    // sizes and ranges must refer to the file itself
    out.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    out.remove(header::RANGE);
    out.remove(header::HOST);
    out
}

/// Splits yt-dlp's `cookies` field (`a=1; Domain=.x.org; Path=/; b="2"; Domain=...`) into
/// `Set-Cookie` strings and the URL each of them belongs to.
fn parse_cookies(s: &str) -> Vec<(String, Url)> {
    let mut cookies: Vec<(String, String)> = Vec::new();
    for part in s.split("; ") {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        match (name.to_ascii_lowercase().as_str(), cookies.last_mut()) {
            ("domain", Some((cookie, domain))) => {
                *domain = value.trim_start_matches('.').to_string();
                // host-only cookies have no leading dot
                if value.starts_with('.') {
                    cookie.push_str(&format!("; Domain={domain}"));
                }
            }
            ("path", Some((cookie, _))) => cookie.push_str(&format!("; Path={value}")),
            ("secure", Some((cookie, _))) => cookie.push_str("; Secure"),
            // expired cookies aren't exported
            ("expires" | "version", Some(_)) => {}
            _ if !name.is_empty() => cookies.push((format!("{name}={}", unquote_cookie(value)), String::new())),
            _ => {}
        }
    }
    cookies
        .into_iter()
        .filter_map(|(c, domain)| Some((c, Url::parse(&format!("https://{domain}/")).ok()?)))
        .collect()
}

/// Reverts the quoting of Python's `http.cookies` (`"a\054b"` -> `a,b`).
fn unquote_cookie(value: &str) -> String {
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\([0-3][0-7][0-7]|.)").unwrap());
    let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
        return value.to_string();
    };
    ESCAPE
        .replace_all(inner, |c: &regex::Captures| match u8::from_str_radix(&c[1], 8) {
            Ok(code) if c[1].len() == 3 => (code as char).to_string(),
            _ => c[1].to_string(),
        })
        .into_owned()
}

// ---------------------------------------------------------------------------
// sessions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Resource {
    url: Url,
    playlist: bool,
    /// sent if the site doesn't return a usable content type
    fallback_type: &'static str,
    headers: Arc<HeaderMap>,
    chunk_size: Option<u64>,
}

#[derive(Default)]
struct Resources {
    list: Vec<Resource>,
    by_url: HashMap<Url, usize>,
}

impl Resources {
    fn add(&mut self, r: Resource) -> usize {
        if let Some(i) = self.by_url.get(&r.url) {
            return *i;
        }
        self.by_url.insert(r.url.clone(), self.list.len());
        self.list.push(r);
        self.list.len() - 1
    }
}

/// The streams of one video, as found by one yt-dlp run.
struct Session {
    video_id: i64,
    client: reqwest::Client,
    created: Instant,
    last_used: Mutex<Instant>,
    resources: Mutex<Resources>,
    info: StreamInfo,
}

pub struct Streams {
    downloader: Arc<Downloader>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    /// one lock per video, so opening it twice at the same time runs yt-dlp once
    opening: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
}

impl Streams {
    pub fn new(downloader: Arc<Downloader>) -> Self {
        Self {
            downloader,
            sessions: Mutex::new(HashMap::new()),
            opening: Mutex::new(HashMap::new()),
        }
    }

    /// Finds the streams of a video (or returns the ones found a moment ago, unless `refresh`).
    pub async fn open(&self, video: &Video, refresh: bool) -> Result<StreamInfo, StreamError> {
        let lock = {
            let mut opening = self.opening.lock().unwrap();
            // locks nobody else holds are not needed any more
            opening.retain(|_, l| Arc::strong_count(l) > 1);
            opening.entry(video.id).or_default().clone()
        };
        let requested = Instant::now();
        let _guard = lock.lock().await;
        {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.retain(|_, s| s.last_used.lock().unwrap().elapsed() < IDLE_TIMEOUT);
            let newest = sessions
                .values()
                .filter(|s| s.video_id == video.id)
                .max_by_key(|s| s.created);
            // a session another request created while this one waited is fresh in any case
            if let Some(s) = newest.filter(|s| s.created > requested || (!refresh && s.created.elapsed() < REUSE_FOR)) {
                *s.last_used.lock().unwrap() = Instant::now();
                return Ok(s.info.clone());
            }
        }

        tracing::info!(video = video.id, "looking up streams of {}", video.url);
        let info = self
            .downloader
            .extract_info(video)
            .await
            .map_err(StreamError::Resolve)?;
        let candidates = candidates(&info);
        if candidates.is_empty() {
            return Err(StreamError::Unsupported);
        }

        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        // unique across restarts too, so an old page can't get a stream of another video
        let token = format!(
            "{:x}-{:x}",
            chrono::Utc::now().timestamp_micros(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let jar = Arc::new(reqwest::cookie::Jar::default());
        let mut resources = Resources::default();
        let mut streams = Vec::new();
        for c in candidates {
            for (cookie, url) in parse_cookies(&c.cookies) {
                jar.add_cookie_str(&cookie, &url);
            }
            let label = c.label();
            let n = resources.add(Resource {
                playlist: c.kind == StreamKind::Hls,
                fallback_type: match c.ext.as_str() {
                    "webm" => "video/webm",
                    "ogv" => "video/ogg",
                    _ => "video/mp4",
                },
                headers: Arc::new(c.headers),
                chunk_size: c.chunk_size,
                url: c.url,
            });
            streams.push(StreamOption {
                kind: c.kind,
                label,
                url: format!("/api/stream/{token}/{n}"),
            });
        }
        let info = StreamInfo { streams };
        let client = reqwest::Client::builder()
            .cookie_provider(jar)
            // no overall timeout: a response lasts as long as somebody is watching
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .referer(false)
            .build()?;
        let now = Instant::now();
        self.sessions.lock().unwrap().insert(
            token,
            Arc::new(Session {
                video_id: video.id,
                client,
                created: now,
                last_used: Mutex::new(now),
                resources: Mutex::new(resources),
                info: info.clone(),
            }),
        );
        Ok(info)
    }

    /// Answers a request of the player for a resource of a session.
    pub async fn serve(&self, token: &str, index: usize, range: Option<&str>) -> Result<Response, StreamError> {
        let session = self
            .sessions
            .lock()
            .unwrap()
            .get(token)
            .cloned()
            .ok_or(StreamError::NotFound)?;
        *session.last_used.lock().unwrap() = Instant::now();
        let resource = session
            .resources
            .lock()
            .unwrap()
            .list
            .get(index)
            .cloned()
            .ok_or(StreamError::NotFound)?;
        if resource.playlist {
            return session.playlist(&resource).await;
        }
        if let Some(size) = resource.chunk_size
            && let Some((start, end)) = parse_range(range.unwrap_or("bytes=0-"))
        {
            return session.chunked(resource, range.is_some(), start, end, size).await;
        }
        let upstream = session.fetch(&resource, range).await?;
        let mut resp = response(upstream.status(), &content_type(&resource, upstream.headers()));
        for name in [header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ACCEPT_RANGES] {
            if let Some(v) = upstream.headers().get(&name) {
                resp.headers_mut().insert(name, v.clone());
            }
        }
        *resp.body_mut() = Body::new(reqwest::Body::from(upstream));
        Ok(resp)
    }
}

impl Session {
    async fn fetch(&self, r: &Resource, range: Option<&str>) -> Result<reqwest::Response, StreamError> {
        let mut req = self.client.get(r.url.clone()).headers((*r.headers).clone());
        if let Some(range) = range {
            req = req.header(header::RANGE, range);
        }
        let resp = req.send().await?;
        let status = resp.status();
        if status.is_success() || (range.is_some() && status == StatusCode::RANGE_NOT_SATISFIABLE) {
            Ok(resp)
        } else {
            tracing::debug!("stream {}: HTTP {status}", r.url);
            Err(StreamError::Upstream(format!("HTTP {status}")))
        }
    }

    async fn playlist(&self, r: &Resource) -> Result<Response, StreamError> {
        let mut upstream = self.fetch(r, None).await?;
        let base = upstream.url().clone();
        let mut data = Vec::new();
        while let Some(chunk) = upstream.chunk().await? {
            data.extend_from_slice(&chunk);
            if data.len() > MAX_PLAYLIST_SIZE {
                return Err(StreamError::Upstream("playlist too large".into()));
            }
        }
        let text = String::from_utf8_lossy(&data);
        let text = text.trim_start_matches('\u{feff}');
        if !text.starts_with("#EXTM3U") {
            return Err(StreamError::Upstream("not an HLS playlist".into()));
        }
        let text = {
            let mut resources = self.resources.lock().unwrap();
            rewrite_playlist(text, &base, |url, playlist| {
                resources.add(Resource {
                    fallback_type: segment_type(&url),
                    url,
                    playlist,
                    headers: r.headers.clone(),
                    chunk_size: None,
                })
            })
        };
        let mut resp = response(StatusCode::OK, PLAYLIST_TYPE);
        *resp.body_mut() = Body::from(text);
        Ok(resp)
    }

    /// Serves a file as one response, but requests it from the site in pieces.
    async fn chunked(
        self: Arc<Self>,
        r: Resource,
        ranged: bool,
        start: u64,
        end: Option<u64>,
        size: u64,
    ) -> Result<Response, StreamError> {
        let piece = move |from: u64, end: Option<u64>| {
            let to = from.saturating_add(size - 1);
            format!("bytes={from}-{}", end.map_or(to, |e| e.min(to)))
        };
        let first = self.fetch(&r, Some(&piece(start, end))).await?;
        let total = first
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok()?.rsplit('/').next()?.parse::<u64>().ok());
        let mut resp = response(first.status(), &content_type(&r, first.headers()));
        let total = match (first.status(), total) {
            (StatusCode::PARTIAL_CONTENT, Some(total)) if total > start => total,
            // no support for ranges (the whole file follows), or a range past the end
            (status, _) => {
                for name in [header::CONTENT_LENGTH, header::CONTENT_RANGE] {
                    if let Some(v) = first.headers().get(&name) {
                        resp.headers_mut().insert(name, v.clone());
                    }
                }
                if status == StatusCode::PARTIAL_CONTENT {
                    return Err(StreamError::Upstream("unknown file size".into()));
                }
                *resp.body_mut() = Body::new(reqwest::Body::from(first));
                return Ok(resp);
            }
        };
        let end = end.map_or(total - 1, |e| e.min(total - 1));
        let h = resp.headers_mut();
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(end + 1 - start));
        if ranged {
            let v = format!("bytes {start}-{end}/{total}");
            h.insert(header::CONTENT_RANGE, HeaderValue::from_str(&v).expect("ascii"));
        } else {
            *resp.status_mut() = StatusCode::OK;
        }

        // `fresh`: nothing was received from the current piece yet
        let state = (start, first, true);
        let body = stream::try_unfold(state, move |(mut pos, mut current, mut fresh)| {
            let session = self.clone();
            let r = r.clone();
            async move {
                while pos <= end {
                    if let Some(mut data) = current.chunk().await? {
                        data.truncate(usize::try_from(end + 1 - pos).unwrap_or(usize::MAX));
                        if data.is_empty() {
                            continue;
                        }
                        pos += data.len() as u64;
                        return Ok::<_, StreamError>(Some((data, (pos, current, false))));
                    }
                    if fresh {
                        return Err(StreamError::Upstream("empty response".into()));
                    }
                    current = session.fetch(&r, Some(&piece(pos, Some(end)))).await?;
                    if current.status() != StatusCode::PARTIAL_CONTENT {
                        return Err(StreamError::Upstream("the site stopped supporting ranges".into()));
                    }
                    fresh = true;
                }
                Ok(None::<(Bytes, _)>)
            }
        });
        *resp.body_mut() = Body::from_stream(body);
        Ok(resp)
    }
}

fn response(status: StatusCode, content_type: &str) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(content_type).unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    resp
}

/// The site's content type if it is audio or video; never e.g. a web page on our own origin.
fn content_type(r: &Resource, headers: &HeaderMap) -> String {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .filter(|t| t.starts_with("video/") || t.starts_with("audio/"))
        .unwrap_or(r.fallback_type)
        .to_string()
}

fn segment_type(url: &Url) -> &'static str {
    match url.path().rsplit('.').next() {
        Some("ts") => "video/mp2t",
        Some("mp4" | "m4s" | "m4v" | "cmfv") => "video/mp4",
        Some("m4a" | "cmfa") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("vtt") => "text/vtt",
        _ => "application/octet-stream",
    }
}

/// Parses `bytes=start-` and `bytes=start-end`.
fn parse_range(s: &str) -> Option<(u64, Option<u64>)> {
    let (start, end) = s.strip_prefix("bytes=")?.split_once('-')?;
    let start = start.trim().parse().ok()?;
    match end.trim() {
        "" => Some((start, None)),
        end => end.parse().ok().filter(|e| *e >= start).map(|e| (start, Some(e))),
    }
}

/// Replaces every URL of an HLS playlist with the number `register(url, is_playlist)` returns.
/// The numbers work as relative URLs, because the playlist itself is served as `<token>/<number>`.
fn rewrite_playlist(text: &str, base: &Url, mut register: impl FnMut(Url, bool) -> usize) -> String {
    static URI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"([:,]URI=")([^"]*)""#).unwrap());
    let master = text
        .lines()
        .any(|l| l.starts_with("#EXT-X-STREAM-INF") || l.starts_with("#EXT-X-MEDIA:"));
    let mut resolve = |uri: &str, playlist: bool| -> Option<String> {
        // keeps e.g. `data:` keys
        let url = base.join(uri).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| register(url, playlist).to_string())
    };
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
        } else if line.starts_with('#') {
            let playlist = if master {
                !line.starts_with("#EXT-X-SESSION-")
            } else {
                line.starts_with("#EXT-X-RENDITION-REPORT")
            };
            out.push_str(&URI.replace_all(line, |c: &regex::Captures| {
                let uri = resolve(&c[2], playlist).unwrap_or_else(|| c[2].to_string());
                format!("{}{uri}\"", &c[1])
            }));
        } else {
            out.push_str(&resolve(line.trim(), master).unwrap_or_else(|| line.to_string()));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_playable_streams_best_first() {
        let info = json!({ "formats": [
            { "url": "https://x/a", "protocol": "https", "ext": "m4a", "vcodec": "none", "acodec": "aac" },
            { "url": "https://x/18", "protocol": "https", "ext": "mp4", "height": 360, "vcodec": "avc1", "acodec": "mp4a",
              "downloader_options": { "http_chunk_size": 100 } },
            { "url": "https://x/v2160", "protocol": "https", "ext": "webm", "height": 2160, "vcodec": "vp9", "acodec": "none" },
            { "url": "https://x/720.flv", "protocol": "https", "ext": "flv", "height": 720 },
            { "url": "https://x/drm", "protocol": "https", "ext": "mp4", "height": 720, "has_drm": true },
            { "url": "https://x/h/360.m3u8", "manifest_url": "https://x/h/master.m3u8", "protocol": "m3u8_native",
              "ext": "mp4", "height": 360, "vcodec": "avc1", "acodec": "none" },
            { "url": "https://x/h/1080.m3u8", "manifest_url": "https://x/h/master.m3u8", "protocol": "m3u8_native",
              "ext": "mp4", "height": 1080, "vcodec": "avc1", "acodec": "none" },
            { "url": "https://x/low", "protocol": "https", "ext": "mp4", "height": 480, "tbr": 100 },
            { "url": "https://x/high", "protocol": "https", "ext": "mp4", "height": 480, "tbr": 200 },
            { "url": "file:///etc/passwd", "protocol": "https", "ext": "mp4", "height": 4000 },
        ]});
        let c = candidates(&info);
        let got: Vec<_> = c.iter().map(|c| (c.label(), c.url.as_str())).collect();
        assert_eq!(
            got,
            [
                ("Adaptive (up to 1080p)".to_string(), "https://x/h/master.m3u8"),
                ("480p".to_string(), "https://x/high"),
                ("360p".to_string(), "https://x/18"),
            ]
        );
        assert_eq!(c[2].chunk_size, Some(100));

        // a single format at the top level, inside a playlist
        let direct = json!({ "_type": "playlist", "entries": [
            { "formats": [] },
            { "url": "https://x/v.webm", "protocol": "https", "ext": "webm" }
        ]});
        assert_eq!(candidates(&direct)[0].label(), "WEBM");
        let dash = json!({ "formats": [
            { "url": "https://x/v", "protocol": "https", "ext": "mp4", "vcodec": "avc1", "acodec": "none" }
        ]});
        assert!(candidates(&dash).is_empty());
    }

    #[test]
    fn rewrites_playlists() {
        let base = Url::parse("https://cdn.example/v/1/index.m3u8?sig=1").unwrap();
        let mut seen = Vec::new();
        let mut rewrite = |text: &str| {
            seen.clear();
            let out = rewrite_playlist(text, &base, |u, p| {
                seen.push((u.to_string(), p));
                seen.len() - 1
            });
            (out, seen.clone())
        };
        let (out, seen) = rewrite(
            "#EXTM3U\r\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"audio.m3u8\"\r\n\
             #EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"a\"\r\n/other/720.m3u8\r\n",
        );
        assert_eq!(
            out,
            "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"0\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"a\"\n1\n"
        );
        assert_eq!(
            seen,
            [
                ("https://cdn.example/v/1/audio.m3u8".to_string(), true),
                ("https://cdn.example/other/720.m3u8".to_string(), true),
            ]
        );
        let (out, seen) = rewrite(
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key?id=1\",IV=0x1\n#EXT-X-KEY:METHOD=AES-128,URI=\"data:x\"\n\
             #EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"10@0\"\n#EXTINF:4,\nhttps://b.example/1.ts\n",
        );
        assert_eq!(
            out,
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"0\",IV=0x1\n#EXT-X-KEY:METHOD=AES-128,URI=\"data:x\"\n\
             #EXT-X-MAP:URI=\"1\",BYTERANGE=\"10@0\"\n#EXTINF:4,\n2\n"
        );
        assert_eq!(seen[0].0, "https://cdn.example/v/1/key?id=1");
        assert_eq!(seen[2], ("https://b.example/1.ts".to_string(), false));
    }

    #[test]
    fn parses_ytdlp_cookies() {
        let got = parse_cookies(
            r#"sid=abc; Domain=.example.com; Path=/; Secure; Expires=1893456000; q="a\054b\"c"; Domain=cdn.example.com; Path=/v"#,
        );
        let got: Vec<_> = got.iter().map(|(c, u)| (c.as_str(), u.as_str())).collect();
        assert_eq!(
            got,
            [
                ("sid=abc; Domain=example.com; Path=/; Secure", "https://example.com/"),
                ("q=a,b\"c; Path=/v", "https://cdn.example.com/"),
            ]
        );
        assert!(parse_cookies("").is_empty());
    }

    #[test]
    fn parses_ranges() {
        assert_eq!(parse_range("bytes=0-"), Some((0, None)));
        assert_eq!(parse_range("bytes=5-9"), Some((5, Some(9))));
        assert_eq!(parse_range("bytes=9-5"), None);
        assert_eq!(parse_range("bytes=-5"), None);
        assert_eq!(parse_range("bytes=0-1,4-5"), None);
    }
}
