//! Download queue: every video with the review status `scheduled` gets a download job,
//! which a background worker runs with yt-dlp (best available quality by default).
//!
//! Jobs move `queued` -> `downloading` -> `done`, or back to `queued` with a delay
//! after a failed attempt, until `download_max_attempts` is reached (`failed`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Notify;

use crate::db::{self, AppSettings, Db};
use crate::registry::{Registry, valid_id};
use crate::timeutil::{fmt, now, now_str};

/// Marker prefixes of the lines we ask yt-dlp to print.
const PROGRESS_PREFIX: &str = "VDPROG ";
const FILE_PREFIX: &str = "VDFILE ";
/// Only the end of yt-dlp's output is kept per job.
const LOG_MAX_BYTES: usize = 32 * 1024;
/// How often a running job writes its progress to the database.
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);
/// How often the worker looks for new work without being woken up.
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// How long yt-dlp may take to find the streams of a video.
const EXTRACT_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone)]
pub struct DownloaderConfig {
    /// yt-dlp executable (a path or a name looked up in `PATH`)
    pub ytdlp: PathBuf,
    /// files are written below this directory
    pub download_dir: PathBuf,
    /// per-source cookie files (`<source id>.txt`, Netscape format)
    pub cookies_dir: PathBuf,
}

// ---------------------------------------------------------------------------
// persistence
// ---------------------------------------------------------------------------

/// A download job together with the video it belongs to.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct DownloadItem {
    pub id: i64,
    pub video_id: i64,
    pub status: String,
    pub attempts: i64,
    pub next_attempt_at: Option<String>,
    pub downloaded_bytes: Option<i64>,
    pub total_bytes: Option<i64>,
    /// bytes per second
    pub speed: Option<f64>,
    pub eta_seconds: Option<i64>,
    pub file_path: Option<String>,
    pub error: Option<String>,
    pub log: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub updated_at: String,
    pub source_id: String,
    pub title: String,
    pub url: String,
    pub thumbnail_url: Option<String>,
    pub duration_seconds: Option<i64>,
    pub published_at: Option<String>,
}

const ITEM_COLUMNS: &str = "d.id, d.video_id, d.status, d.attempts, d.next_attempt_at, d.downloaded_bytes,
    d.total_bytes, d.speed, d.eta_seconds, d.file_path, d.error, d.created_at, d.started_at, d.finished_at,
    d.updated_at, v.source_id, v.title, v.url, v.thumbnail_url, v.duration_seconds, v.published_at";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DownloadQuery {
    /// active (queued + downloading, default) | failed | done | all
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DownloadCounts {
    pub queued: i64,
    pub downloading: i64,
    pub done: i64,
    pub failed: i64,
}

#[derive(Debug, Serialize)]
pub struct DownloadPage {
    pub items: Vec<DownloadItem>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
    pub counts: DownloadCounts,
}

pub async fn counts(db: &Db) -> sqlx::Result<DownloadCounts> {
    let rows: Vec<(String, i64)> = sqlx::query_as("SELECT status, COUNT(*) FROM downloads GROUP BY status")
        .fetch_all(db)
        .await?;
    let mut c = DownloadCounts::default();
    for (status, n) in rows {
        match status.as_str() {
            "queued" => c.queued = n,
            "downloading" => c.downloading = n,
            "done" => c.done = n,
            "failed" => c.failed = n,
            _ => {}
        }
    }
    Ok(c)
}

pub async fn list(db: &Db, q: &DownloadQuery) -> sqlx::Result<DownloadPage> {
    let where_ = match q.status.as_deref() {
        Some("all") => "",
        Some("failed") => "WHERE d.status = 'failed'",
        Some("done") => "WHERE d.status = 'done'",
        _ => "WHERE d.status IN ('queued', 'downloading')",
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM downloads d {where_}"
    )))
    .fetch_one(db)
    .await?;
    // running jobs first, then the queue in the order it is worked off, then finished jobs (newest first)
    let sql = format!(
        "SELECT {ITEM_COLUMNS}, '' AS log FROM downloads d JOIN videos v ON v.id = d.video_id {where_}
         ORDER BY CASE d.status WHEN 'downloading' THEN 0 WHEN 'queued' THEN 1 ELSE 2 END,
                  CASE WHEN d.status = 'queued' THEN COALESCE(d.next_attempt_at, '') END ASC,
                  CASE WHEN d.status = 'queued' THEN d.id END ASC,
                  COALESCE(d.finished_at, d.updated_at) DESC, d.id DESC
         LIMIT ? OFFSET ?"
    );
    let items = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(limit)
        .bind(offset)
        .fetch_all(db)
        .await?;
    Ok(DownloadPage {
        items,
        total,
        limit,
        offset,
        counts: counts(db).await?,
    })
}

pub async fn get(db: &Db, id: i64) -> sqlx::Result<Option<DownloadItem>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS}, d.log FROM downloads d JOIN videos v ON v.id = d.video_id WHERE d.id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Creates jobs for newly scheduled videos and drops waiting or failed jobs of videos
/// that are no longer scheduled. Returns the running jobs whose video is no longer scheduled.
pub async fn sync_jobs(db: &Db) -> sqlx::Result<Vec<i64>> {
    let now = now_str();
    sqlx::query(
        "INSERT INTO downloads (video_id, status, created_at, updated_at)
         SELECT id, 'queued', ?, ? FROM videos
         WHERE status = 'scheduled' AND id NOT IN (SELECT video_id FROM downloads)",
    )
    .bind(&now)
    .bind(&now)
    .execute(db)
    .await?;
    sqlx::query(
        "DELETE FROM downloads WHERE status IN ('queued', 'failed')
         AND video_id NOT IN (SELECT id FROM videos WHERE status = 'scheduled')",
    )
    .execute(db)
    .await?;
    sqlx::query_scalar(
        "SELECT id FROM downloads WHERE status = 'downloading'
         AND video_id NOT IN (SELECT id FROM videos WHERE status = 'scheduled')",
    )
    .fetch_all(db)
    .await
}

/// Jobs that were running when the server stopped go back to the queue (yt-dlp continues
/// partial downloads); the interrupted attempt does not count.
pub async fn requeue_interrupted(db: &Db) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE downloads SET status = 'queued', attempts = MAX(attempts - 1, 0), next_attempt_at = NULL,
         speed = NULL, eta_seconds = NULL, updated_at = ? WHERE status = 'downloading'",
    )
    .bind(now_str())
    .execute(db)
    .await?;
    Ok(())
}

/// Queues a failed or finished job again (resets its attempts). Returns false if the job
/// does not exist or is queued/running already.
pub async fn retry(db: &Db, id: i64) -> sqlx::Result<bool> {
    let r = sqlx::query(
        "UPDATE downloads SET status = 'queued', attempts = 0, next_attempt_at = NULL, error = NULL,
         finished_at = NULL, updated_at = ? WHERE id = ? AND status IN ('failed', 'done')",
    )
    .bind(now_str())
    .bind(id)
    .execute(db)
    .await?;
    Ok(r.rows_affected() > 0)
}

pub async fn retry_all_failed(db: &Db) -> sqlx::Result<u64> {
    let r = sqlx::query(
        "UPDATE downloads SET status = 'queued', attempts = 0, next_attempt_at = NULL, error = NULL,
         finished_at = NULL, updated_at = ? WHERE status = 'failed'",
    )
    .bind(now_str())
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

/// Takes a queued job for a run. Returns its attempt number, or `None` if another worker
/// took it first.
async fn claim(db: &Db, id: i64) -> sqlx::Result<Option<i64>> {
    let now = now_str();
    let r = sqlx::query(
        "UPDATE downloads SET status = 'downloading', attempts = attempts + 1, started_at = ?, finished_at = NULL,
         next_attempt_at = NULL, error = NULL, downloaded_bytes = NULL, total_bytes = NULL, speed = NULL,
         eta_seconds = NULL, log = '', updated_at = ? WHERE id = ? AND status = 'queued'",
    )
    .bind(&now)
    .bind(&now)
    .bind(id)
    .execute(db)
    .await?;
    if r.rows_affected() == 0 {
        return Ok(None);
    }
    sqlx::query_scalar("SELECT attempts FROM downloads WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

async fn due_jobs(db: &Db, limit: i64) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "SELECT id FROM downloads WHERE status = 'queued' AND (next_attempt_at IS NULL OR next_attempt_at <= ?)
         ORDER BY id LIMIT ?",
    )
    .bind(now_str())
    .bind(limit)
    .fetch_all(db)
    .await
}

async fn mark_cancelled(db: &Db, id: i64, reason: &str) -> sqlx::Result<bool> {
    let now = now_str();
    let r = sqlx::query(
        "UPDATE downloads SET status = 'failed', error = ?, next_attempt_at = NULL, finished_at = ?, updated_at = ?
         WHERE id = ? AND status = 'queued'",
    )
    .bind(reason)
    .bind(&now)
    .bind(&now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(r.rows_affected() > 0)
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Progress {
    downloaded_bytes: Option<i64>,
    total_bytes: Option<i64>,
    speed: Option<f64>,
    eta_seconds: Option<i64>,
}

async fn save_progress(db: &Db, id: i64, p: &Progress, log: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE downloads SET downloaded_bytes = ?, total_bytes = ?, speed = ?, eta_seconds = ?, log = ?,
         updated_at = ? WHERE id = ?",
    )
    .bind(p.downloaded_bytes)
    .bind(p.total_bytes)
    .bind(p.speed)
    .bind(p.eta_seconds)
    .bind(log)
    .bind(now_str())
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

enum Outcome {
    Done {
        file_path: Option<String>,
        size: Option<i64>,
    },
    /// failed; retried later unless `final_` (or the attempts are used up)
    Failed { error: String, final_: bool },
}

async fn finish(db: &Db, id: i64, attempt: i64, max_attempts: i64, outcome: Outcome, log: &str) -> sqlx::Result<()> {
    let now = now();
    let now_s = fmt(now);
    match outcome {
        Outcome::Done { file_path, size } => {
            sqlx::query(
                "UPDATE downloads SET status = 'done', file_path = ?, error = NULL, finished_at = ?,
                 downloaded_bytes = COALESCE(?, total_bytes, downloaded_bytes), total_bytes = COALESCE(?, total_bytes),
                 speed = NULL, eta_seconds = NULL, log = ?, updated_at = ? WHERE id = ?",
            )
            .bind(file_path)
            .bind(&now_s)
            .bind(size)
            .bind(size)
            .bind(log)
            .bind(&now_s)
            .bind(id)
            .execute(db)
            .await?;
        }
        Outcome::Failed { error, final_ } => {
            if final_ || attempt >= max_attempts {
                sqlx::query(
                    "UPDATE downloads SET status = 'failed', error = ?, finished_at = ?, speed = NULL,
                     eta_seconds = NULL, log = ?, updated_at = ? WHERE id = ?",
                )
                .bind(&error)
                .bind(&now_s)
                .bind(log)
                .bind(&now_s)
                .bind(id)
                .execute(db)
                .await?;
            } else {
                let next = now + retry_delay(attempt);
                sqlx::query(
                    "UPDATE downloads SET status = 'queued', error = ?, next_attempt_at = ?, speed = NULL,
                     eta_seconds = NULL, log = ?, updated_at = ? WHERE id = ?",
                )
                .bind(&error)
                .bind(fmt(next))
                .bind(log)
                .bind(&now_s)
                .bind(id)
                .execute(db)
                .await?;
            }
        }
    }
    Ok(())
}

/// 1, 4, 16, 60, 60, ... minutes after the 1st, 2nd, 3rd, ... failed attempt.
fn retry_delay(attempt: i64) -> chrono::Duration {
    let exp = attempt.clamp(1, 4) - 1;
    chrono::Duration::minutes(4_i64.pow(exp as u32).min(60))
}

// ---------------------------------------------------------------------------
// cookies
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct CookieInfo {
    pub exists: bool,
    pub size: u64,
    pub updated_at: Option<String>,
}

// ---------------------------------------------------------------------------
// worker
// ---------------------------------------------------------------------------

struct RunningJob {
    cancel: Notify,
    reason: Mutex<Option<String>>,
}

pub struct Downloader {
    db: Db,
    registry: Arc<Registry>,
    cfg: DownloaderConfig,
    running: Mutex<HashMap<i64, Arc<RunningJob>>>,
    wake: Notify,
    /// serializes queue ticks (API calls and the poll loop)
    tick_lock: tokio::sync::Mutex<()>,
}

#[derive(Debug, Serialize)]
pub struct ToolInfo {
    pub path: String,
    pub version: Option<String>,
    pub error: Option<String>,
    pub download_dir: String,
    /// why the download directory can't be used, `null` if it is writable
    pub download_dir_error: Option<String>,
}

impl Downloader {
    pub fn new(db: Db, registry: Arc<Registry>, cfg: DownloaderConfig) -> Self {
        Self {
            db,
            registry,
            cfg,
            running: Mutex::new(HashMap::new()),
            wake: Notify::new(),
            tick_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Runs the queue in the background.
    pub fn start(self: &Arc<Self>) {
        let this = self.clone();
        tokio::spawn(async move {
            if let Err(e) = requeue_interrupted(&this.db).await {
                tracing::warn!("requeueing interrupted downloads failed: {e}");
            }
            loop {
                if let Err(e) = this.tick().await {
                    tracing::warn!("download queue: {e}");
                }
                tokio::select! {
                    _ = tokio::time::sleep(POLL_INTERVAL) => {}
                    _ = this.wake.notified() => {}
                }
            }
        });
    }

    /// Makes the worker look at the queue now (e.g. after videos were scheduled).
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// One pass over the queue: sync jobs with the scheduled videos and start due jobs.
    pub async fn tick(self: &Arc<Self>) -> anyhow::Result<()> {
        let _guard = self.tick_lock.lock().await;
        for id in sync_jobs(&self.db).await? {
            self.cancel_running(id, "video is no longer scheduled for download");
        }
        let settings = db::get_app_settings(&self.db).await?;
        if !settings.downloads_enabled {
            return Ok(());
        }
        let running = self.running.lock().unwrap().len() as i64;
        let free = settings.download_concurrency as i64 - running;
        if free <= 0 {
            return Ok(());
        }
        for id in due_jobs(&self.db, free).await? {
            let Some(attempt) = claim(&self.db, id).await? else {
                continue;
            };
            let job = Arc::new(RunningJob {
                cancel: Notify::new(),
                reason: Mutex::new(None),
            });
            self.running.lock().unwrap().insert(id, job.clone());
            let this = self.clone();
            let settings = settings.clone();
            tokio::spawn(async move {
                if let Err(e) = this.run(id, attempt, &settings, &job).await {
                    tracing::error!(download = id, "download job failed: {e}");
                    let outcome = Outcome::Failed {
                        error: format!("internal error: {e}"),
                        final_: false,
                    };
                    let _ = finish(
                        &this.db,
                        id,
                        attempt,
                        settings.download_max_attempts as i64,
                        outcome,
                        "",
                    )
                    .await;
                }
                this.running.lock().unwrap().remove(&id);
                this.wake();
            });
        }
        Ok(())
    }

    fn cancel_running(&self, id: i64, reason: &str) -> bool {
        let job = self.running.lock().unwrap().get(&id).cloned();
        match job {
            Some(job) => {
                *job.reason.lock().unwrap() = Some(reason.to_string());
                job.cancel.notify_one();
                true
            }
            None => false,
        }
    }

    /// Stops a running job or takes a queued one out of the queue (status `failed`, no retry).
    pub async fn cancel(&self, id: i64) -> sqlx::Result<bool> {
        if self.cancel_running(id, "cancelled") {
            return Ok(true);
        }
        mark_cancelled(&self.db, id, "cancelled").await
    }

    /// Builds the yt-dlp command line for a video.
    pub fn command_args(&self, video: &db::Video, settings: &AppSettings) -> Vec<String> {
        let mut args: Vec<String> = [
            "--newline",
            "--no-colors",
            "--no-playlist",
            "--continue",
            "--progress",
            "--progress-template",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        args.push(format!(
            "download:{PROGRESS_PREFIX}%(progress.downloaded_bytes)s %(progress.total_bytes)s \
             %(progress.total_bytes_estimate)s %(progress.speed)s %(progress.eta)s"
        ));
        args.push("--print".into());
        args.push(format!("after_move:{FILE_PREFIX}%(filepath)s"));
        args.push("--paths".into());
        args.push(self.cfg.download_dir.to_string_lossy().into_owned());
        args.push("--output".into());
        args.push(
            settings
                .download_output_template
                .trim()
                .replace("{source}", &video.source_id),
        );
        let format = settings.download_format.trim();
        if !format.is_empty() {
            args.push("--format".into());
            args.push(format.to_string());
        }
        args.extend(self.source_args(&video.source_id));
        args.extend(settings.download_extra_args.split_whitespace().map(str::to_string));
        args.push("--".into());
        args.push(video.url.clone());
        args
    }

    /// yt-dlp arguments that make requests look like the source's: its user agent and cookies.
    fn source_args(&self, source_id: &str) -> Vec<String> {
        let mut args = Vec::new();
        let user_agent = self
            .registry
            .get(source_id)
            .and_then(|e| e.loaded.as_ref().ok().and_then(|l| l.meta.user_agent.clone()));
        if let Some(ua) = user_agent {
            args.push("--user-agent".into());
            args.push(ua);
        }
        if let Some(cookies) = self.cookies_path(source_id).filter(|p| p.is_file()) {
            args.push("--cookies".into());
            args.push(cookies.to_string_lossy().into_owned());
        }
        args
    }

    /// Asks yt-dlp for a video's metadata, including its stream URLs, without downloading anything.
    pub async fn extract_info(&self, video: &db::Video) -> Result<serde_json::Value, String> {
        let settings = db::get_app_settings(&self.db).await.map_err(|e| e.to_string())?;
        let mut args = self.source_args(&video.source_id);
        // the user's arguments may be needed to reach the site (proxy, extractor arguments, ...);
        // the ones below come later so they win
        args.extend(settings.download_extra_args.split_whitespace().map(str::to_string));
        for a in [
            "--dump-single-json",
            "--simulate",
            "--no-playlist",
            "--no-download-archive",
            "--no-colors",
            // only has to match something: the formats are picked from the complete list
            "--format",
            "b/bv*/ba",
            "--",
        ] {
            args.push(a.into());
        }
        args.push(video.url.clone());

        let mut cmd = Command::new(&self.cfg.ytdlp);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd
            .spawn()
            .map_err(|e| format!("could not start yt-dlp ({}): {e}", self.cfg.ytdlp.display()))?;
        // also stops yt-dlp when the request is dropped because the user closed the player
        let mut group = KillGroupOnDrop(child.id());
        let out = tokio::time::timeout(EXTRACT_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| "yt-dlp did not answer in time".to_string())?
            .map_err(|e| format!("waiting for yt-dlp failed: {e}"))?;
        group.0 = None;
        // extra arguments may print other lines too
        let info = String::from_utf8_lossy(&out.stdout)
            .lines()
            .rev()
            .filter(|l| l.starts_with('{'))
            .find_map(|l| serde_json::from_str(l).ok());
        if let Some(info) = info {
            return Ok(info);
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(stderr
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix("ERROR: "))
            .map(str::to_string)
            .unwrap_or_else(|| format!("yt-dlp returned no video information ({})", out.status)))
    }

    async fn run(&self, id: i64, attempt: i64, settings: &AppSettings, job: &RunningJob) -> anyhow::Result<()> {
        let max_attempts = settings.download_max_attempts as i64;
        let item = get(&self.db, id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("download job vanished"))?;
        let video = db::get_video(&self.db, item.video_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("video vanished"))?;
        let mut log = LogBuffer::default();
        if let Err(error) = check_writable(&self.cfg.download_dir).await {
            let outcome = Outcome::Failed { error, final_: false };
            return Ok(finish(&self.db, id, attempt, max_attempts, outcome, "").await?);
        }
        let args = self.command_args(&video, settings);
        log.push(&format!("$ {} {}", self.cfg.ytdlp.display(), args.join(" ")));
        tracing::info!(download = id, video = video.id, attempt, "downloading {}", video.url);

        let mut cmd = Command::new(&self.cfg.ytdlp);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // own process group, so cancelling also stops the processes yt-dlp starts
        // (the standalone binary runs Python in a child process, downloads may run ffmpeg)
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let error = format!("could not start yt-dlp ({}): {e}", self.cfg.ytdlp.display());
                log.push(&error);
                let outcome = Outcome::Failed { error, final_: false };
                return Ok(finish(&self.db, id, attempt, max_attempts, outcome, &log.text()).await?);
            }
        };
        let mut out = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
        let mut err = BufReader::new(child.stderr.take().expect("piped stderr")).lines();
        let (mut out_open, mut err_open) = (true, true);
        let mut progress = Progress::default();
        let mut saved = progress.clone();
        let mut last_save = Instant::now();
        let mut file_path: Option<String> = None;
        let mut last_error: Option<String> = None;
        let mut cancelled = false;

        while out_open || err_open {
            let line = tokio::select! {
                l = out.next_line(), if out_open => match l {
                    Ok(Some(l)) => Some(l),
                    _ => { out_open = false; None }
                },
                l = err.next_line(), if err_open => match l {
                    Ok(Some(l)) => Some(l),
                    _ => { err_open = false; None }
                },
                _ = job.cancel.notified() => {
                    cancelled = true;
                    kill_tree(&mut child);
                    break;
                }
            };
            if let Some(line) = line {
                let line = line.trim_end();
                if let Some(rest) = line.strip_prefix(PROGRESS_PREFIX) {
                    progress = parse_progress(rest, &progress);
                } else if let Some(rest) = line.strip_prefix(FILE_PREFIX) {
                    file_path = Some(rest.to_string());
                    log.push(line);
                } else if !line.is_empty() {
                    if let Some(msg) = line.strip_prefix("ERROR: ") {
                        last_error = Some(msg.to_string());
                    }
                    log.push(line);
                }
            }
            if progress != saved && last_save.elapsed() >= PROGRESS_INTERVAL {
                save_progress(&self.db, id, &progress, &log.text()).await?;
                saved = progress.clone();
                last_save = Instant::now();
            }
        }
        let status = child.wait().await;

        let outcome = if cancelled {
            let reason = job.reason.lock().unwrap().clone().unwrap_or_else(|| "cancelled".into());
            log.push(&format!("cancelled: {reason}"));
            Outcome::Failed {
                error: reason,
                final_: true,
            }
        } else {
            match status {
                Ok(s) if s.success() => {
                    let size = match &file_path {
                        Some(p) => tokio::fs::metadata(p).await.ok().map(|m| m.len() as i64),
                        None => None,
                    };
                    Outcome::Done { file_path, size }
                }
                Ok(s) => Outcome::Failed {
                    error: last_error.unwrap_or_else(|| format!("yt-dlp exited with {s}")),
                    final_: false,
                },
                Err(e) => Outcome::Failed {
                    error: format!("waiting for yt-dlp failed: {e}"),
                    final_: false,
                },
            }
        };
        match &outcome {
            Outcome::Done { file_path, .. } => {
                tracing::info!(
                    download = id,
                    "download finished: {}",
                    file_path.as_deref().unwrap_or("?")
                )
            }
            Outcome::Failed { error, .. } => tracing::warn!(download = id, attempt, "download failed: {error}"),
        }
        finish(&self.db, id, attempt, max_attempts, outcome, &log.text()).await?;
        Ok(())
    }

    // -- yt-dlp itself ------------------------------------------------------

    pub async fn tool_info(&self) -> ToolInfo {
        let (version, error) = match run_tool(&self.cfg.ytdlp, &["--version"], Duration::from_secs(60)).await {
            Ok((true, out)) => (out.lines().next().map(|s| s.trim().to_string()), None),
            Ok((false, out)) => (None, Some(out.trim().to_string())),
            Err(e) => (None, Some(e)),
        };
        ToolInfo {
            path: self.cfg.ytdlp.display().to_string(),
            version,
            error,
            download_dir: self.cfg.download_dir.display().to_string(),
            download_dir_error: check_writable(&self.cfg.download_dir).await.err(),
        }
    }

    /// Runs `yt-dlp -U` (works when the executable is writable, as in the Docker image).
    pub async fn update_tool(&self) -> Result<String, String> {
        match run_tool(&self.cfg.ytdlp, &["--update"], Duration::from_secs(300)).await? {
            (true, out) => Ok(out),
            (false, out) => Err(out),
        }
    }

    // -- cookies --------------------------------------------------------------

    pub fn download_dir(&self) -> &Path {
        &self.cfg.download_dir
    }

    /// Keeps the queue from starting jobs while the guard lives.
    pub async fn hold_queue(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.tick_lock.lock().await
    }

    /// Whether yt-dlp is running for a video of the source.
    pub async fn is_downloading(&self, source_id: &str) -> sqlx::Result<bool> {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM downloads d JOIN videos v ON v.id = d.video_id
             WHERE d.status = 'downloading' AND v.source_id = ?",
        )
        .bind(source_id)
        .fetch_one(&self.db)
        .await?;
        Ok(n > 0)
    }

    /// Paths of the downloaded files of a source.
    pub async fn file_paths(&self, source_id: &str) -> sqlx::Result<Vec<String>> {
        sqlx::query_scalar(
            "SELECT d.file_path FROM downloads d JOIN videos v ON v.id = d.video_id
             WHERE d.file_path IS NOT NULL AND v.source_id = ?",
        )
        .bind(source_id)
        .fetch_all(&self.db)
        .await
    }

    pub fn cookies_path(&self, source_id: &str) -> Option<PathBuf> {
        valid_id(source_id).then(|| self.cfg.cookies_dir.join(format!("{source_id}.txt")))
    }

    pub async fn cookie_info(&self, source_id: &str) -> CookieInfo {
        let meta = match self.cookies_path(source_id) {
            Some(p) => tokio::fs::metadata(&p).await.ok(),
            None => None,
        };
        CookieInfo {
            exists: meta.is_some(),
            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            updated_at: meta
                .and_then(|m| m.modified().ok())
                .map(|t| fmt(chrono::DateTime::<chrono::Utc>::from(t))),
        }
    }

    pub async fn set_cookies(&self, source_id: &str, content: Option<&str>) -> Result<(), String> {
        let path = self.cookies_path(source_id).ok_or("invalid source id")?;
        match content {
            None => match tokio::fs::remove_file(&path).await {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            },
            Some(content) => {
                validate_cookies(content)?;
                tokio::fs::create_dir_all(&self.cfg.cookies_dir)
                    .await
                    .map_err(|e| e.to_string())?;
                write_private(&path, content).await.map_err(|e| e.to_string())
            }
        }
    }
}

/// Creates the download directory if needed and checks that files can be written to it
/// (a host bind mount must be writable by the user the server runs as).
async fn check_writable(dir: &Path) -> Result<(), String> {
    let hint = || {
        #[cfg(unix)]
        {
            // SAFETY: getuid/getgid cannot fail
            let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
            format!(" (the server runs as uid {uid}, gid {gid}; e.g. `chown {uid}:{gid}` the folder on the host)")
        }
        #[cfg(not(unix))]
        String::new()
    };
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| format!("cannot create download folder {}: {e}{}", dir.display(), hint()))?;
    let probe = dir.join(format!(".write-test-{}", std::process::id()));
    tokio::fs::write(&probe, b"")
        .await
        .map_err(|e| format!("download folder {} is not writable: {e}{}", dir.display(), hint()))?;
    let _ = tokio::fs::remove_file(&probe).await;
    Ok(())
}

/// Kills a child started in its own process group, including its descendants.
fn kill_tree(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) {
        // SAFETY: plain syscall; the negative pid addresses the child's process group
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.start_kill();
}

/// Kills a process group (see `kill_tree`) unless disarmed by setting it to `None`.
struct KillGroupOnDrop(Option<u32>);

impl Drop for KillGroupOnDrop {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0.and_then(|p| i32::try_from(p).ok()) {
            // SAFETY: plain syscall; the negative pid addresses the child's process group
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}

/// Runs a short yt-dlp command; returns (success, combined output).
async fn run_tool(exe: &Path, args: &[&str], timeout: Duration) -> Result<(bool, String), String> {
    let fut = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| "yt-dlp did not answer in time".to_string())?
        .map_err(|e| format!("could not start yt-dlp ({}): {e}", exe.display()))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.success(), text))
}

/// Accepts cookies exported in the Netscape `cookies.txt` format (what browser
/// extensions like "Get cookies.txt LOCALLY" and `yt-dlp --cookies-from-browser` write).
fn validate_cookies(content: &str) -> Result<(), String> {
    let mut entries = 0;
    for line in content.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || (line.starts_with('#') && !line.starts_with("#HttpOnly_")) {
            continue;
        }
        if line.split('\t').count() < 7 {
            return Err(format!(
                "not a Netscape cookies.txt file (expected 7 tab-separated fields): `{}`",
                line.chars().take(60).collect::<String>()
            ));
        }
        entries += 1;
    }
    if entries == 0 {
        return Err("the cookie file contains no cookies".into());
    }
    Ok(())
}

async fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    let mut text = content.to_string();
    if !text.starts_with("# Netscape HTTP Cookie File") && !text.starts_with("# HTTP Cookie File") {
        // yt-dlp refuses files without the header
        text = format!("# Netscape HTTP Cookie File\n{text}");
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    tokio::fs::write(path, text).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).await?;
    }
    Ok(())
}

fn parse_progress(rest: &str, prev: &Progress) -> Progress {
    let mut f = rest
        .split_whitespace()
        .map(|s| s.parse::<f64>().ok().filter(|v| v.is_finite()));
    let downloaded = f.next().flatten();
    let total = f.next().flatten();
    let estimate = f.next().flatten();
    let speed = f.next().flatten();
    let eta = f.next().flatten();
    Progress {
        downloaded_bytes: downloaded.map(|v| v as i64).or(prev.downloaded_bytes),
        total_bytes: total.or(estimate).map(|v| v as i64).or(prev.total_bytes),
        speed,
        eta_seconds: eta.map(|v| v as i64),
    }
}

/// Keeps the end of a job's output.
#[derive(Default)]
struct LogBuffer {
    text: String,
}

impl LogBuffer {
    fn push(&mut self, line: &str) {
        self.text.push_str(line);
        self.text.push('\n');
        if self.text.len() > LOG_MAX_BYTES {
            let mut cut = self.text.len() - LOG_MAX_BYTES;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            let cut = self.text[cut..].find('\n').map(|i| cut + i + 1).unwrap_or(cut);
            self.text.drain(..cut);
        }
    }

    fn text(&self) -> String {
        self.text.clone()
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn parses_progress_lines() {
        let p = parse_progress("15360 900000 NA 12482950.86 3", &Progress::default());
        assert_eq!(p.downloaded_bytes, Some(15360));
        assert_eq!(p.total_bytes, Some(900000));
        assert_eq!(p.speed, Some(12482950.86));
        assert_eq!(p.eta_seconds, Some(3));
        // estimate is used without an exact size; unknown values keep the previous numbers
        let q = parse_progress("NA NA 1000.5 NA NA", &p);
        assert_eq!(q.downloaded_bytes, Some(15360));
        assert_eq!(q.total_bytes, Some(1000));
        assert_eq!(q.speed, None);
    }

    #[test]
    fn retry_delay_grows() {
        assert_eq!(retry_delay(1).num_minutes(), 1);
        assert_eq!(retry_delay(2).num_minutes(), 4);
        assert_eq!(retry_delay(3).num_minutes(), 16);
        assert_eq!(retry_delay(4).num_minutes(), 60);
        assert_eq!(retry_delay(9).num_minutes(), 60);
    }

    #[test]
    fn validates_cookie_files() {
        assert!(validate_cookies("# Netscape HTTP Cookie File\n.example.com\tTRUE\t/\tFALSE\t0\tsid\tabc\n").is_ok());
        assert!(validate_cookies("#HttpOnly_.example.com\tTRUE\t/\tTRUE\t0\tsid\tabc").is_ok());
        assert!(validate_cookies("# only a comment\n").is_err());
        assert!(validate_cookies("sid=abc; other=1").is_err());
    }

    #[tokio::test]
    async fn checks_that_the_download_folder_is_writable() {
        let dir = std::env::temp_dir().join(format!("vd-writable-{}", std::process::id()));
        let nested = dir.join("a/b");
        assert!(check_writable(&nested).await.is_ok(), "created on demand");
        assert_eq!(std::fs::read_dir(&nested).unwrap().count(), 0, "probe file removed");
        // a regular file in the way can't be used as a folder
        let file = dir.join("file");
        std::fs::write(&file, "x").unwrap();
        let err = check_writable(&file.join("sub")).await.unwrap_err();
        assert!(err.contains("cannot create download folder"), "{err}");
        assert!(err.contains("uid"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_buffer_keeps_the_end() {
        let mut log = LogBuffer::default();
        for i in 0..10_000 {
            log.push(&format!("line {i}"));
        }
        assert!(log.text().len() <= LOG_MAX_BYTES);
        assert!(log.text().ends_with("line 9999\n"));
        assert!(log.text().starts_with("line "));
    }
}
