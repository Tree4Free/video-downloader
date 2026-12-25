//! Executes source scripts: single page fetches, update/backfill crawls,
//! dry runs and filter re-application.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::db::{self, Db, Recommendation, RunProgress, VideoInput};
use crate::registry::{Registry, SourceEntry};
use crate::script::{self, LoadedScript, host};
use crate::timeutil;

/// App level crawl settings, stored per source.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CrawlSettings {
    /// Run update crawls automatically.
    pub schedule_enabled: bool,
    /// Minutes between automatic update crawls.
    pub schedule_interval_minutes: u64,
    /// Maximum pages fetched per crawl.
    pub max_pages: u32,
    /// Stop an update crawl after this many consecutive pages without new videos (0 = never).
    pub stop_after_known_pages: u32,
    /// Stop a crawl once videos older than this many days show up (0 = no limit).
    pub max_video_age_days: u32,
    /// Delay between page requests in milliseconds.
    pub page_delay_ms: u64,
}

impl Default for CrawlSettings {
    fn default() -> Self {
        Self {
            schedule_enabled: false,
            schedule_interval_minutes: 360,
            max_pages: 20,
            stop_after_known_pages: 2,
            max_video_age_days: 0,
            page_delay_ms: 1000,
        }
    }
}

impl CrawlSettings {
    pub fn from_json(j: &Json) -> Self {
        serde_json::from_value(j.clone()).unwrap_or_default()
    }

    pub fn schema() -> Json {
        json!({
            "schema": {
                "type": "object",
                "properties": {
                    "schedule_enabled": { "type": "boolean", "title": "Automatic updates", "description": "Periodically run an update crawl" },
                    "schedule_interval_minutes": { "type": "integer", "minimum": 5, "title": "Update interval (minutes)" },
                    "max_pages": { "type": "integer", "minimum": 1, "maximum": 10000, "title": "Max pages per crawl" },
                    "stop_after_known_pages": { "type": "integer", "minimum": 0, "title": "Stop after N pages without new videos", "description": "Update crawls stop once this many consecutive pages only returned already cataloged videos (0 = disabled)" },
                    "max_video_age_days": { "type": "integer", "minimum": 0, "title": "Max video age (days)", "description": "Stop crawling when videos older than this appear (0 = no limit)" },
                    "page_delay_ms": { "type": "integer", "minimum": 0, "maximum": 600000, "title": "Delay between pages (ms)" }
                }
            },
            "uischema": {
                "type": "VerticalLayout",
                "elements": [
                    { "type": "HorizontalLayout", "elements": [
                        { "type": "Control", "scope": "#/properties/schedule_enabled" },
                        { "type": "Control", "scope": "#/properties/schedule_interval_minutes" }
                    ]},
                    { "type": "HorizontalLayout", "elements": [
                        { "type": "Control", "scope": "#/properties/max_pages" },
                        { "type": "Control", "scope": "#/properties/page_delay_ms" }
                    ]},
                    { "type": "HorizontalLayout", "elements": [
                        { "type": "Control", "scope": "#/properties/stop_after_known_pages" },
                        { "type": "Control", "scope": "#/properties/max_video_age_days" }
                    ]}
                ]
            },
            "default": CrawlSettings::default(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    /// Fetch exactly one page.
    Manual,
    /// Crawl from the newest videos until a stop condition hits.
    Update,
    /// Continue from the stored cursor towards older videos.
    Backfill,
}

impl RunMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RunMode::Manual => "manual",
            RunMode::Update => "update",
            RunMode::Backfill => "backfill",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveRun {
    pub run_id: i64,
    pub source_id: String,
    pub mode: RunMode,
    pub started_at: String,
    #[serde(skip)]
    pub cancel: Arc<AtomicBool>,
}

pub struct Crawler {
    pub db: Db,
    pub registry: Arc<Registry>,
    active: Mutex<HashMap<String, ActiveRun>>,
    /// sources that must not start runs right now (e.g. while being renamed)
    locked: Mutex<HashSet<String>>,
}

/// Keeps runs of some sources from starting until dropped.
pub struct SourceLock<'a> {
    crawler: &'a Crawler,
    ids: Vec<String>,
}

impl Drop for SourceLock<'_> {
    fn drop(&mut self) {
        let mut locked = self.crawler.locked.lock().unwrap();
        for id in &self.ids {
            locked.remove(id);
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CrawlError {
    #[error("source `{0}` not found")]
    NotFound(String),
    #[error("source `{0}` failed to load: {1}")]
    NotLoaded(String, String),
    #[error("source `{0}` already has a running job")]
    Busy(String),
    #[error("{0}")]
    Other(String),
}

impl From<sqlx::Error> for CrawlError {
    fn from(e: sqlx::Error) -> Self {
        CrawlError::Other(e.to_string())
    }
}

/// Request to start a run.
pub struct RunRequest {
    pub mode: RunMode,
    /// For manual runs: start from the first page instead of the stored cursor.
    pub from_start: bool,
    pub scheduled: bool,
}

/// Outcome of parsing one `fetch` result.
struct Page {
    videos: Vec<Json>,
    next_cursor: Json,
    state: Option<Json>,
}

fn parse_page(j: Json) -> Result<Page, String> {
    match j {
        Json::Array(videos) => Ok(Page {
            videos,
            next_cursor: Json::Null,
            state: None,
        }),
        Json::Object(mut o) => {
            let videos = match o.remove("videos") {
                Some(Json::Array(v)) => v,
                Some(Json::Null) | None => vec![],
                Some(_) => return Err("`videos` must be a vector".into()),
            };
            let mut next_cursor = o
                .remove("next_cursor")
                .or_else(|| o.remove("cursor"))
                .unwrap_or(Json::Null);
            if o.get("has_more").and_then(|v| v.as_bool()) == Some(false) {
                next_cursor = Json::Null;
            }
            let state = o.remove("state");
            Ok(Page {
                videos,
                next_cursor,
                state,
            })
        }
        other => Err(format!(
            "`fetch` must return an object `#{{ videos, next_cursor, state }}`, got {other}"
        )),
    }
}

fn json_str(v: Option<&Json>) -> Option<String> {
    match v? {
        Json::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        Json::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Thumbnail URLs of a video, main one first. `thumbnail` (if given) comes before the
/// `thumbnails`; both accept a single URL or a vector of URLs. Duplicates are dropped.
fn thumbnail_urls(o: &serde_json::Map<String, Json>) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    for key in ["thumbnail", "thumbnail_url", "thumbnails"] {
        let values = match o.get(key) {
            Some(Json::Array(a)) => a.as_slice(),
            Some(v) => std::slice::from_ref(v),
            None => &[],
        };
        for url in values.iter().filter_map(|v| json_str(Some(v))) {
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    urls
}

/// Validate and normalize a video object returned by a script.
pub fn normalize_video(v: &Json) -> Result<VideoInput, String> {
    let o = v.as_object().ok_or("video must be an object")?;
    let url = json_str(o.get("url")).ok_or("video is missing `url`")?;
    let external_id = json_str(o.get("id")).unwrap_or_else(|| url.clone());
    let thumbnails = thumbnail_urls(o);
    let duration = match o.get("duration").or_else(|| o.get("duration_seconds")) {
        Some(Json::Number(n)) => n.as_f64().map(|f| f.round() as i64),
        Some(Json::String(s)) => timeutil::parse_duration(s),
        _ => None,
    };
    let published_at = match o.get("published_at").or_else(|| o.get("published")) {
        Some(Json::Number(n)) => n.as_i64().and_then(timeutil::from_unix).map(timeutil::fmt),
        Some(Json::String(s)) => timeutil::parse_any(s).map(timeutil::fmt),
        _ => None,
    };
    let tags = match o.get("tags") {
        Some(Json::Array(a)) => a.iter().filter_map(|t| json_str(Some(t))).collect(),
        Some(Json::String(s)) => s
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect(),
        _ => vec![],
    };
    let extra = match o.get("extra") {
        Some(e @ Json::Object(_)) => e.clone(),
        _ => json!({}),
    };
    Ok(VideoInput {
        title: json_str(o.get("title")).unwrap_or_else(|| url.clone()),
        external_id,
        url,
        description: json_str(o.get("description")),
        thumbnail_url: thumbnails.first().cloned(),
        thumbnails,
        duration_seconds: duration,
        published_at,
        author: json_str(o.get("author")),
        tags,
        extra,
        ignored: o.get("ignored").and_then(|v| v.as_bool()).unwrap_or(false),
        ignore_reason: json_str(o.get("ignore_reason")),
        recommendation: None,
    })
}

/// Interpret the result of `recommend`: `true` (ungrouped), a group key string, or
/// `#{ group, reason }` recommend the video; `false`, `None`, `""` and
/// `#{ recommend: false }` don't.
fn interpret_recommend(j: &Json) -> Option<Recommendation> {
    match j {
        Json::Bool(true) => Some(Recommendation::default()),
        Json::String(_) | Json::Number(_) => json_str(Some(j)).map(|group| Recommendation {
            group: Some(group),
            reason: None,
        }),
        Json::Object(o) => {
            if o.get("recommend").and_then(|v| v.as_bool()) == Some(false) {
                return None;
            }
            Some(Recommendation {
                group: json_str(o.get("group")),
                reason: json_str(o.get("reason")),
            })
        }
        _ => None,
    }
}

/// Interpret the result of `should_ignore`.
fn interpret_ignore(j: &Json) -> Option<Option<String>> {
    match j {
        Json::Bool(true) => Some(None),
        Json::String(s) if !s.trim().is_empty() => Some(Some(s.trim().to_string())),
        Json::Object(o) => {
            if o.get("ignore").and_then(|v| v.as_bool()) == Some(true) {
                Some(json_str(o.get("reason")))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn format_logs(lines: &[host::LogLine]) -> String {
    let mut s = String::new();
    for l in lines {
        s.push_str(&format!("{} {:5} {}\n", l.at, l.level.to_uppercase(), l.message));
    }
    s
}

/// Everything a script call needs, gathered from the database up front.
struct RunInputs {
    entry: Arc<SourceEntry>,
    script: Arc<LoadedScript>,
    config: Json,
    settings: CrawlSettings,
    state: Json,
    cursor: Json,
    last_run: Json,
    catalog: Json,
}

#[derive(Debug, Serialize)]
pub struct DryRunResult {
    pub ok: bool,
    pub error: Option<String>,
    pub raw: Json,
    pub videos: Vec<Json>,
    pub invalid: Vec<String>,
    pub next_cursor: Json,
    pub state: Json,
    pub logs: Vec<host::LogLine>,
    pub http_requests: u64,
}

impl Crawler {
    pub fn new(db: Db, registry: Arc<Registry>) -> Self {
        Self {
            db,
            registry,
            active: Mutex::new(HashMap::new()),
            locked: Mutex::new(HashSet::new()),
        }
    }

    pub fn active_runs(&self) -> Vec<ActiveRun> {
        self.active.lock().unwrap().values().cloned().collect()
    }

    /// Keeps the sources from starting runs while the returned lock lives.
    /// Fails if one of them is running or already locked.
    pub fn lock_sources(&self, ids: &[&str]) -> Result<SourceLock<'_>, CrawlError> {
        let active = self.active.lock().unwrap();
        let mut locked = self.locked.lock().unwrap();
        if let Some(id) = ids.iter().find(|id| active.contains_key(**id) || locked.contains(**id)) {
            return Err(CrawlError::Busy(id.to_string()));
        }
        for id in ids {
            locked.insert(id.to_string());
        }
        Ok(SourceLock {
            crawler: self,
            ids: ids.iter().map(|s| s.to_string()).collect(),
        })
    }

    pub fn active_run(&self, source_id: &str) -> Option<ActiveRun> {
        self.active.lock().unwrap().get(source_id).cloned()
    }

    pub fn cancel(&self, source_id: &str) -> bool {
        match self.active.lock().unwrap().get(source_id) {
            Some(r) => {
                r.cancel.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    async fn inputs(&self, source_id: &str) -> Result<RunInputs, CrawlError> {
        let reg = self.registry.clone();
        let id = source_id.to_string();
        let entry = tokio::task::spawn_blocking(move || reg.refresh(&id))
            .await
            .map_err(|e| CrawlError::Other(e.to_string()))?
            .ok_or_else(|| CrawlError::NotFound(source_id.to_string()))?;
        let script = match &entry.loaded {
            Ok(s) => s.clone(),
            Err(e) => return Err(CrawlError::NotLoaded(source_id.to_string(), e.clone())),
        };
        db::ensure_source(&self.db, source_id).await?;
        let row = db::get_source(&self.db, source_id)
            .await?
            .ok_or_else(|| CrawlError::NotFound(source_id.into()))?;
        let config = script::effective_config(&script.meta.default_config, &row.config_json());
        let last_run = match db::last_finished_run(&self.db, source_id).await? {
            Some(r) => json!({
                "id": r.id, "mode": r.mode, "started_at": r.started_at, "finished_at": r.finished_at,
                "newest_published_at": r.newest_published_at, "videos_new": r.videos_new, "pages": r.pages,
            }),
            None => Json::Null,
        };
        let stats = db::source_stats_one(&self.db, source_id).await?;
        let catalog = json!({
            "count": stats.total,
            "newest_published_at": stats.newest_published_at,
            "oldest_published_at": stats.oldest_published_at,
            "last_cataloged_at": stats.last_cataloged_at,
        });
        Ok(RunInputs {
            entry,
            script,
            config,
            settings: CrawlSettings::from_json(&row.settings_json()),
            state: row.state_json(),
            cursor: row.cursor_json(),
            last_run,
            catalog,
        })
    }

    /// Start a run in the background. Returns the run id and a handle that
    /// resolves when the run finished.
    pub async fn start(
        self: &Arc<Self>,
        source_id: &str,
        req: RunRequest,
    ) -> Result<(i64, tokio::task::JoinHandle<()>), CrawlError> {
        let inputs = self.inputs(source_id).await?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut active = self.active.lock().unwrap();
            if active.contains_key(source_id) || self.locked.lock().unwrap().contains(source_id) {
                return Err(CrawlError::Busy(source_id.to_string()));
            }
            // reserve the slot before awaiting anything else
            active.insert(
                source_id.to_string(),
                ActiveRun {
                    run_id: 0,
                    source_id: source_id.to_string(),
                    mode: req.mode,
                    started_at: timeutil::now_str(),
                    cancel: cancel.clone(),
                },
            );
        }
        let trigger = if req.scheduled { "schedule" } else { "user" };
        let run_id = match db::create_run(&self.db, source_id, req.mode.as_str(), trigger).await {
            Ok(id) => id,
            Err(e) => {
                self.active.lock().unwrap().remove(source_id);
                return Err(e.into());
            }
        };
        if let Some(a) = self.active.lock().unwrap().get_mut(source_id) {
            a.run_id = run_id;
        }
        let _ = db::set_last_run(&self.db, source_id, req.scheduled).await;

        let this = self.clone();
        let id = source_id.to_string();
        let rt = tokio::runtime::Handle::current();
        let handle = tokio::task::spawn_blocking(move || {
            let result = this.execute(&rt, run_id, &id, inputs, &req, cancel.clone());
            let (status, stop_reason, error) = match result {
                Ok(reason) if cancel.load(Ordering::Relaxed) => ("cancelled", Some(reason), None),
                Ok(reason) => ("success", Some(reason), None),
                Err(e) if cancel.load(Ordering::Relaxed) => ("cancelled", Some("cancelled".to_string()), Some(e)),
                Err(e) => ("error", None, Some(e)),
            };
            if let Err(e) = rt.block_on(db::finish_run(
                &this.db,
                run_id,
                status,
                stop_reason.as_deref(),
                error.as_deref(),
            )) {
                tracing::error!("failed to finish run {run_id}: {e}");
            }
            tracing::info!(source = %id, run = run_id, status, stop_reason = ?stop_reason, error = ?error, "run finished");
            this.active.lock().unwrap().remove(&id);
        });
        Ok((run_id, handle))
    }

    /// The crawl loop. Runs on a blocking thread. Returns the stop reason.
    fn execute(
        &self,
        rt: &tokio::runtime::Handle,
        run_id: i64,
        source_id: &str,
        inputs: RunInputs,
        req: &RunRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<String, String> {
        let RunInputs {
            entry,
            script,
            config,
            settings,
            mut state,
            cursor,
            last_run,
            catalog,
        } = inputs;
        let mut vm = self.registry.engine.vm(&script.compiled);
        let host_ctx = host::HostCtx::new(source_id, &entry.dir, script.meta.user_agent.as_deref(), cancel.clone())
            .map_err(|e| e.to_string())?;
        let run_started = timeutil::now_str();

        let mut cursor = match req.mode {
            RunMode::Update => Json::Null,
            RunMode::Backfill => cursor,
            RunMode::Manual if req.from_start => Json::Null,
            RunMode::Manual => cursor,
        };
        let max_pages = match req.mode {
            RunMode::Manual => 1,
            _ => settings.max_pages.max(1),
        };
        let age_cutoff = (settings.max_video_age_days > 0)
            .then(|| timeutil::fmt(timeutil::now() - chrono::Duration::days(settings.max_video_age_days as i64)));

        let (result, _host) = host::with_installed(host_ctx, || -> Result<String, String> {
            let mut progress = RunProgress::default();
            let mut known_streak = 0u32;
            host::log(
                "info",
                format!(
                    "starting {} run (cursor: {}, max pages: {max_pages})",
                    req.mode.as_str(),
                    if cursor.is_null() {
                        "start".to_string()
                    } else {
                        cursor.to_string()
                    }
                ),
            );
            let flush = |progress: &RunProgress| {
                let logs = host::take_logs();
                if let Err(e) = rt.block_on(db::update_run(&self.db, run_id, progress, &format_logs(&logs))) {
                    tracing::error!("failed to update run {run_id}: {e}");
                }
            };

            let stop_reason = loop {
                if cancel.load(Ordering::Relaxed) {
                    break "cancelled".to_string();
                }
                let ctx = json!({
                    "source_id": source_id,
                    "config": config,
                    "cursor": cursor,
                    "state": state,
                    "page": progress.pages,
                    "mode": req.mode.as_str(),
                    "run_started_at": run_started,
                    "last_run": last_run,
                    "catalog": catalog,
                });
                let page = match vm.call("fetch", vec![ctx.clone()]).and_then(parse_page) {
                    Ok(p) => p,
                    Err(e) => {
                        host::log("error", e.clone());
                        flush(&progress);
                        return Err(e);
                    }
                };
                progress.pages += 1;

                let mut videos = Vec::with_capacity(page.videos.len());
                for raw in &page.videos {
                    match normalize_video(raw) {
                        Ok(mut v) => {
                            if script.meta.has_filter && !v.ignored {
                                match vm.call("should_ignore", vec![v.script_json(), ctx.clone()]) {
                                    Ok(r) => {
                                        if let Some(reason) = interpret_ignore(&r) {
                                            v.ignored = true;
                                            v.ignore_reason = reason;
                                        }
                                    }
                                    Err(e) => {
                                        host::log("warn", format!("should_ignore failed for {}: {e}", v.external_id))
                                    }
                                }
                            }
                            if script.meta.has_recommend {
                                match vm.call("recommend", vec![v.script_json(), ctx.clone()]) {
                                    Ok(r) => v.recommendation = interpret_recommend(&r),
                                    Err(e) => host::log("warn", format!("recommend failed for {}: {e}", v.external_id)),
                                }
                            }
                            videos.push(v);
                        }
                        Err(e) => host::log("warn", format!("skipping invalid video: {e} ({raw})")),
                    }
                }

                let stats = rt
                    .block_on(db::upsert_videos(&self.db, source_id, run_id, &videos))
                    .map_err(|e| format!("database error: {e}"))?;
                progress.videos_seen += videos.len() as i64;
                progress.videos_new += stats.new;
                progress.videos_ignored += videos.iter().filter(|v| v.ignored).count() as i64;
                if let Some(newest) = videos.iter().filter_map(|v| v.published_at.clone()).max()
                    && progress.newest_published_at.as_ref().is_none_or(|n| &newest > n)
                {
                    progress.newest_published_at = Some(newest);
                }

                if let Some(s) = page.state {
                    state = s;
                }
                cursor = page.next_cursor.clone();
                rt.block_on(db::set_source_state(&self.db, source_id, Some(&state), &cursor))
                    .map_err(|e| format!("database error: {e}"))?;

                host::log(
                    "info",
                    format!(
                        "page {}: {} videos, {} new ({} ignored)",
                        progress.pages,
                        videos.len(),
                        stats.new,
                        videos.iter().filter(|v| v.ignored).count()
                    ),
                );

                // stop conditions
                if stats.new == 0 {
                    known_streak += 1;
                } else {
                    known_streak = 0;
                }
                let reached_age = age_cutoff
                    .as_ref()
                    .is_some_and(|cut| videos.iter().any(|v| v.published_at.as_ref().is_some_and(|p| p < cut)));

                let reason = if page.next_cursor.is_null() {
                    Some("no more pages".to_string())
                } else if reached_age {
                    Some(format!(
                        "reached videos older than {} days",
                        settings.max_video_age_days
                    ))
                } else if req.mode == RunMode::Update
                    && settings.stop_after_known_pages > 0
                    && known_streak >= settings.stop_after_known_pages
                {
                    Some(format!("{known_streak} consecutive page(s) without new videos"))
                } else if progress.pages >= max_pages as i64 {
                    Some(if req.mode == RunMode::Manual {
                        "single page fetched".to_string()
                    } else {
                        format!("max pages ({max_pages}) reached")
                    })
                } else {
                    None
                };
                if let Some(r) = reason {
                    host::log("info", format!("stopping: {r}"));
                    flush(&progress);
                    break r;
                }
                flush(&progress);
                if settings.page_delay_ms > 0 && host::sleep_cancellable(settings.page_delay_ms).is_err() {
                    break "cancelled".to_string();
                }
            };
            Ok(stop_reason)
        });
        result
    }

    /// Execute `fetch` once without persisting anything.
    pub async fn dry_run(&self, source_id: &str, cursor: Option<Json>) -> Result<DryRunResult, CrawlError> {
        let inputs = self.inputs(source_id).await?;
        let engine_reg = self.registry.clone();
        let id = source_id.to_string();
        tokio::task::spawn_blocking(move || {
            let RunInputs {
                entry,
                script,
                config,
                state,
                cursor: stored,
                last_run,
                catalog,
                ..
            } = inputs;
            let cursor = cursor.unwrap_or(stored);
            let mut vm = engine_reg.engine.vm(&script.compiled);
            let cancel = Arc::new(AtomicBool::new(false));
            let host_ctx = host::HostCtx::new(&id, &entry.dir, script.meta.user_agent.as_deref(), cancel)
                .map_err(|e| CrawlError::Other(e.to_string()))?;
            let ctx = json!({
                "source_id": id, "config": config, "cursor": cursor, "state": state, "page": 0, "mode": "dry_run",
                "run_started_at": timeutil::now_str(), "last_run": last_run, "catalog": catalog,
            });
            let (out, host_ctx) = host::with_installed(host_ctx, || {
                let raw = vm.call("fetch", vec![ctx.clone()]);
                let mut videos = Vec::new();
                let mut invalid = Vec::new();
                let mut next_cursor = Json::Null;
                let mut new_state = Json::Null;
                let (ok, error, raw) = match raw {
                    Ok(raw) => match parse_page(raw.clone()) {
                        Ok(page) => {
                            for v in &page.videos {
                                match normalize_video(v) {
                                    Ok(mut n) => {
                                        if script.meta.has_filter && !n.ignored {
                                            match vm.call("should_ignore", vec![n.script_json(), ctx.clone()]) {
                                                Ok(r) => {
                                                    if let Some(reason) = interpret_ignore(&r) {
                                                        n.ignored = true;
                                                        n.ignore_reason = reason;
                                                    }
                                                }
                                                Err(e) => invalid.push(format!("should_ignore: {e}")),
                                            }
                                        }
                                        if script.meta.has_recommend {
                                            match vm.call("recommend", vec![n.script_json(), ctx.clone()]) {
                                                Ok(r) => n.recommendation = interpret_recommend(&r),
                                                Err(e) => invalid.push(format!("recommend: {e}")),
                                            }
                                        }
                                        videos.push(serde_json::to_value(&n).unwrap_or(Json::Null))
                                    }
                                    Err(e) => invalid.push(format!("{e}: {v}")),
                                }
                            }
                            next_cursor = page.next_cursor;
                            new_state = page.state.unwrap_or(Json::Null);
                            (true, None, raw)
                        }
                        Err(e) => (false, Some(e), raw),
                    },
                    Err(e) => (false, Some(e), Json::Null),
                };
                DryRunResult {
                    ok,
                    error,
                    raw,
                    videos,
                    invalid,
                    next_cursor,
                    state: new_state,
                    logs: host::take_logs(),
                    http_requests: 0,
                }
            });
            Ok(DryRunResult {
                http_requests: host_ctx.http_requests,
                ..out
            })
        })
        .await
        .map_err(|e| CrawlError::Other(e.to_string()))?
    }

    /// Re-run `should_ignore` over all cataloged videos whose ignore state is
    /// controlled by the script. Returns (checked, now_ignored, now_visible).
    pub async fn reapply_filter(&self, source_id: &str) -> Result<(usize, usize, usize), CrawlError> {
        let inputs = self.inputs(source_id).await?;
        if !inputs.script.meta.has_filter {
            return Err(CrawlError::Other(
                "script does not export `should_ignore(video, ctx)`".into(),
            ));
        }
        let videos = db::script_controlled_videos(&self.db, source_id).await?;
        let reg = self.registry.clone();
        let id = source_id.to_string();
        let decisions = tokio::task::spawn_blocking(move || {
            let mut vm = reg.engine.vm(&inputs.script.compiled);
            let host_ctx = host::HostCtx::new(&id, &inputs.entry.dir, None, Arc::new(AtomicBool::new(false)))
                .map_err(|e| CrawlError::Other(e.to_string()))?;
            let ctx = json!({
                "source_id": id, "config": inputs.config, "cursor": Json::Null, "state": inputs.state, "page": 0,
                "mode": "filter", "run_started_at": timeutil::now_str(), "last_run": inputs.last_run, "catalog": inputs.catalog,
            });
            let (res, _) = host::with_installed(host_ctx, || {
                let mut out = Vec::new();
                for v in &videos {
                    let r = vm.call("should_ignore", vec![v.script_json(), ctx.clone()]).map_err(CrawlError::Other)?;
                    out.push((v.id, v.ignored, interpret_ignore(&r)));
                }
                Ok::<_, CrawlError>(out)
            });
            res
        })
        .await
        .map_err(|e| CrawlError::Other(e.to_string()))??;

        let (mut ignored, mut visible) = (0, 0);
        let checked = decisions.len();
        for (id, was_ignored, decision) in decisions {
            match decision {
                Some(reason) => {
                    db::set_video_ignored(&self.db, id, true, Some("script"), reason.as_deref()).await?;
                    if !was_ignored {
                        ignored += 1;
                    }
                }
                None if was_ignored => {
                    db::set_video_ignored(&self.db, id, false, None, None).await?;
                    visible += 1;
                }
                None => {}
            }
        }
        Ok((checked, ignored, visible))
    }

    /// Re-run `recommend` over all cataloged videos of a source.
    /// Returns (checked, recommended, changed).
    pub async fn reapply_recommendations(&self, source_id: &str) -> Result<(usize, usize, u64), CrawlError> {
        let inputs = self.inputs(source_id).await?;
        if !inputs.script.meta.has_recommend {
            return Err(CrawlError::Other(
                "script does not export `recommend(video, ctx)`".into(),
            ));
        }
        let videos = db::source_videos(&self.db, source_id).await?;
        let reg = self.registry.clone();
        let id = source_id.to_string();
        let decisions = tokio::task::spawn_blocking(move || {
            let mut vm = reg.engine.vm(&inputs.script.compiled);
            let host_ctx = host::HostCtx::new(&id, &inputs.entry.dir, None, Arc::new(AtomicBool::new(false)))
                .map_err(|e| CrawlError::Other(e.to_string()))?;
            let ctx = json!({
                "source_id": id, "config": inputs.config, "cursor": Json::Null, "state": inputs.state, "page": 0,
                "mode": "recommend", "run_started_at": timeutil::now_str(), "last_run": inputs.last_run, "catalog": inputs.catalog,
            });
            let (res, _) = host::with_installed(host_ctx, || {
                let mut out = Vec::new();
                for v in &videos {
                    let r = vm.call("recommend", vec![v.script_json(), ctx.clone()]).map_err(CrawlError::Other)?;
                    out.push((v.id, interpret_recommend(&r)));
                }
                Ok::<_, CrawlError>(out)
            });
            res
        })
        .await
        .map_err(|e| CrawlError::Other(e.to_string()))??;
        let recommended = decisions.iter().filter(|(_, r)| r.is_some()).count();
        let changed = db::set_recommendations(&self.db, &decisions).await?;
        Ok((decisions.len(), recommended, changed))
    }

    /// Start scheduled update crawls that are due.
    pub async fn run_due_schedules(self: &Arc<Self>) {
        let rows = match db::list_sources(&self.db).await {
            Ok(r) => r,
            Err(e) => {
                tracing::error!("scheduler: {e}");
                return;
            }
        };
        for row in rows {
            if !row.enabled || self.registry.get(&row.id).is_none() {
                continue;
            }
            let settings = CrawlSettings::from_json(&row.settings_json());
            if !settings.schedule_enabled {
                continue;
            }
            let due = match row.last_auto_run_at.as_deref().and_then(timeutil::parse_any) {
                Some(last) => {
                    timeutil::now() - last
                        >= chrono::Duration::minutes(settings.schedule_interval_minutes.max(5) as i64)
                }
                None => true,
            };
            if !due || self.active_run(&row.id).is_some() {
                continue;
            }
            match self
                .start(
                    &row.id,
                    RunRequest {
                        mode: RunMode::Update,
                        from_start: true,
                        scheduled: true,
                    },
                )
                .await
            {
                Ok((run_id, _)) => tracing::info!(source = %row.id, run_id, "started scheduled update"),
                Err(e) => tracing::warn!(source = %row.id, "scheduled update not started: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_videos() {
        let v = normalize_video(&json!({
            "id": 42, "url": "https://x/v/42", "title": " Hello ", "duration": "1:30",
            "published_at": "2024-01-01T10:00:00+02:00", "tags": "a, b", "thumbnail_url": "https://x/t.jpg"
        }))
        .unwrap();
        assert_eq!(v.external_id, "42");
        assert_eq!(v.title, "Hello");
        assert_eq!(v.duration_seconds, Some(90));
        assert_eq!(v.published_at.as_deref(), Some("2024-01-01T08:00:00Z"));
        assert_eq!(v.tags, vec!["a", "b"]);
        assert_eq!(v.thumbnail_url.as_deref(), Some("https://x/t.jpg"));
        assert_eq!(v.thumbnails, vec!["https://x/t.jpg"]);
        assert!(normalize_video(&json!({"title": "no url"})).is_err());
    }

    #[test]
    fn normalizes_thumbnails() {
        let thumbs = |mut v: Json| {
            v["url"] = json!("https://x/v/1");
            let v = normalize_video(&v).unwrap();
            assert_eq!(
                v.thumbnail_url.as_ref(),
                v.thumbnails.first(),
                "main thumbnail is the first"
            );
            v.thumbnails
        };
        assert_eq!(thumbs(json!({ "thumbnails": ["a", " b ", null, "", "a"] })), ["a", "b"]);
        assert_eq!(
            thumbs(json!({ "thumbnail": "b", "thumbnails": ["a", "b", "c"] })),
            ["b", "a", "c"]
        );
        assert_eq!(thumbs(json!({ "thumbnail": ["a", "b"] })), ["a", "b"]);
        assert_eq!(thumbs(json!({ "thumbnail": null, "thumbnails": "a" })), ["a"]);
        assert!(thumbs(json!({ "thumbnail": null, "thumbnails": [] })).is_empty());
    }

    #[test]
    fn recommend_results() {
        let group = |g: &str| {
            Some(Recommendation {
                group: Some(g.into()),
                reason: None,
            })
        };
        assert_eq!(interpret_recommend(&json!(true)), Some(Recommendation::default()));
        assert_eq!(interpret_recommend(&json!(false)), None);
        assert_eq!(interpret_recommend(&json!(null)), None);
        assert_eq!(interpret_recommend(&json!("  ")), None);
        assert_eq!(interpret_recommend(&json!(" Alice ")), group("Alice"));
        assert_eq!(interpret_recommend(&json!(42)), group("42"));
        assert_eq!(
            interpret_recommend(&json!({"group": "Bob", "reason": "matches \"live\""})),
            Some(Recommendation {
                group: Some("Bob".into()),
                reason: Some("matches \"live\"".into())
            })
        );
        assert_eq!(interpret_recommend(&json!({"reason": "x"})).and_then(|r| r.group), None);
        assert_eq!(interpret_recommend(&json!({"recommend": false, "group": "Bob"})), None);
    }

    #[test]
    fn ignore_results() {
        assert_eq!(interpret_ignore(&json!(true)), Some(None));
        assert_eq!(interpret_ignore(&json!(false)), None);
        assert_eq!(interpret_ignore(&json!(null)), None);
        assert_eq!(interpret_ignore(&json!("too short")), Some(Some("too short".into())));
        assert_eq!(
            interpret_ignore(&json!({"ignore": true, "reason": "x"})),
            Some(Some("x".into()))
        );
    }
}
