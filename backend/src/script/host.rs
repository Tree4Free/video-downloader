//! Per-run host context made available to native Rune functions.
//!
//! Rune scripts are executed synchronously on a dedicated blocking thread. The
//! native modules (http, assets, log, ...) need access to state belonging to
//! the run that is currently executing (HTTP client with its cookie jar, the
//! directory of the source for asset lookups, the log buffer, the cancel
//! flag). That state is stored in a thread local for the duration of a call.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;

pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

#[derive(Debug, Clone, serde::Serialize)]
pub struct LogLine {
    pub at: String,
    pub level: String,
    pub message: String,
}

pub struct HostCtx {
    pub source_id: String,
    pub source_dir: PathBuf,
    pub client: reqwest::blocking::Client,
    pub cancel: Arc<AtomicBool>,
    pub logs: Vec<LogLine>,
    pub http_requests: u64,
}

impl HostCtx {
    pub fn new(
        source_id: &str,
        source_dir: &Path,
        user_agent: Option<&str>,
        cancel: Arc<AtomicBool>,
    ) -> anyhow::Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .user_agent(user_agent.unwrap_or(DEFAULT_USER_AGENT))
            .cookie_store(true)
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            source_id: source_id.to_string(),
            source_dir: source_dir.to_path_buf(),
            client,
            cancel,
            logs: Vec::new(),
            http_requests: 0,
        })
    }
}

thread_local! {
    static HOST: RefCell<Option<HostCtx>> = const { RefCell::new(None) };
}

/// Install a host context on the current thread, run `f`, and return the
/// context again (with its collected logs).
pub fn with_installed<R>(ctx: HostCtx, f: impl FnOnce() -> R) -> (R, HostCtx) {
    HOST.with(|h| *h.borrow_mut() = Some(ctx));
    let r = f();
    let ctx = HOST.with(|h| h.borrow_mut().take()).expect("host context present");
    (r, ctx)
}

/// Access the installed host context. Returns `None` when called outside a run.
pub fn with_host<R>(f: impl FnOnce(&mut HostCtx) -> R) -> Option<R> {
    HOST.with(|h| h.borrow_mut().as_mut().map(f))
}

pub fn is_cancelled() -> bool {
    with_host(|h| h.cancel.load(Ordering::Relaxed)).unwrap_or(false)
}

pub fn check_cancelled() -> Result<(), String> {
    if is_cancelled() {
        Err("run cancelled".to_string())
    } else {
        Ok(())
    }
}

pub fn log(level: &str, message: String) {
    let id = with_host(|h| h.source_id.clone()).unwrap_or_default();
    match level {
        "error" => tracing::error!(source = %id, "{message}"),
        "warn" => tracing::warn!(source = %id, "{message}"),
        "debug" => tracing::debug!(source = %id, "{message}"),
        _ => tracing::info!(source = %id, "{message}"),
    }
    with_host(|h| {
        // keep the in-memory log bounded
        if h.logs.len() < 5000 {
            h.logs.push(LogLine {
                at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                level: level.to_string(),
                message,
            });
        }
    });
}

/// Drain collected log lines.
pub fn take_logs() -> Vec<LogLine> {
    with_host(|h| std::mem::take(&mut h.logs)).unwrap_or_default()
}

/// Sleep while honoring the cancel flag.
pub fn sleep_cancellable(ms: u64) -> Result<(), String> {
    let mut remaining = ms;
    while remaining > 0 {
        check_cancelled()?;
        let step = remaining.min(100);
        std::thread::sleep(Duration::from_millis(step));
        remaining -= step;
    }
    check_cancelled()
}
