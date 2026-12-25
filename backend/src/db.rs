//! SQLite persistence.

use std::path::Path;
use std::str::FromStr;

use serde::Serialize;
use serde_json::Value as Json;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{FromRow, SqlitePool};

use crate::timeutil::now_str;

pub type Db = SqlitePool;

pub async fn connect(path: &Path) -> anyhow::Result<Db> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display()))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(std::time::Duration::from_secs(15))
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new().max_connections(8).connect_with(opts).await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

pub fn parse_json(s: &str) -> Json {
    serde_json::from_str(s).unwrap_or(Json::Null)
}

fn opt_json(s: &Option<String>) -> Json {
    s.as_deref().map(parse_json).unwrap_or(Json::Null)
}

// ---------------------------------------------------------------------------
// sources
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(Debug, Clone, FromRow)]
pub struct SourceRow {
    pub id: String,
    pub enabled: bool,
    pub config: String,
    pub settings: String,
    pub state: Option<String>,
    pub resume_cursor: Option<String>,
    pub last_run_at: Option<String>,
    pub last_auto_run_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl SourceRow {
    pub fn config_json(&self) -> Json {
        parse_json(&self.config)
    }
    pub fn settings_json(&self) -> Json {
        parse_json(&self.settings)
    }
    pub fn state_json(&self) -> Json {
        opt_json(&self.state)
    }
    pub fn cursor_json(&self) -> Json {
        opt_json(&self.resume_cursor)
    }
}

pub async fn ensure_source(db: &Db, id: &str) -> sqlx::Result<()> {
    let now = now_str();
    sqlx::query("INSERT OR IGNORE INTO sources (id, created_at, updated_at) VALUES (?, ?, ?)")
        .bind(id)
        .bind(&now)
        .bind(&now)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn get_source(db: &Db, id: &str) -> sqlx::Result<Option<SourceRow>> {
    sqlx::query_as("SELECT * FROM sources WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn list_sources(db: &Db) -> sqlx::Result<Vec<SourceRow>> {
    sqlx::query_as("SELECT * FROM sources ORDER BY id").fetch_all(db).await
}

pub async fn set_source_config(db: &Db, id: &str, config: &Json) -> sqlx::Result<()> {
    sqlx::query("UPDATE sources SET config = ?, updated_at = ? WHERE id = ?")
        .bind(config.to_string())
        .bind(now_str())
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_source_settings(db: &Db, id: &str, settings: &Json) -> sqlx::Result<()> {
    sqlx::query("UPDATE sources SET settings = ?, updated_at = ? WHERE id = ?")
        .bind(settings.to_string())
        .bind(now_str())
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_source_enabled(db: &Db, id: &str, enabled: bool) -> sqlx::Result<()> {
    sqlx::query("UPDATE sources SET enabled = ?, updated_at = ? WHERE id = ?")
        .bind(enabled)
        .bind(now_str())
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_source_state(db: &Db, id: &str, state: Option<&Json>, cursor: &Json) -> sqlx::Result<()> {
    let cursor = if cursor.is_null() {
        None
    } else {
        Some(cursor.to_string())
    };
    match state {
        Some(state) => {
            sqlx::query("UPDATE sources SET state = ?, resume_cursor = ? WHERE id = ?")
                .bind(if state.is_null() { None } else { Some(state.to_string()) })
                .bind(cursor)
                .bind(id)
                .execute(db)
                .await?
        }
        None => {
            sqlx::query("UPDATE sources SET resume_cursor = ? WHERE id = ?")
                .bind(cursor)
                .bind(id)
                .execute(db)
                .await?
        }
    };
    Ok(())
}

pub async fn reset_source_state(db: &Db, id: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE sources SET state = NULL, resume_cursor = NULL, updated_at = ? WHERE id = ?")
        .bind(now_str())
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_last_run(db: &Db, id: &str, auto: bool) -> sqlx::Result<()> {
    let now = now_str();
    if auto {
        sqlx::query("UPDATE sources SET last_run_at = ?, last_auto_run_at = ? WHERE id = ?")
            .bind(&now)
            .bind(&now)
            .bind(id)
            .execute(db)
            .await?;
    } else {
        sqlx::query("UPDATE sources SET last_run_at = ? WHERE id = ?")
            .bind(&now)
            .bind(id)
            .execute(db)
            .await?;
    }
    Ok(())
}

pub async fn delete_source_data(db: &Db, id: &str) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM videos WHERE source_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM runs WHERE source_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sources WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Moves a source's settings, videos and runs to a new id, and rewrites the
/// paths of its downloaded files with `file_paths` (old path -> new path).
/// Fails if the new id already has videos or runs.
pub async fn rename_source(db: &Db, old: &str, new: &str, file_paths: &[(String, String)]) -> Result<(), String> {
    let err = |e: sqlx::Error| format!("database error: {e}");
    let mut tx = db.begin().await.map_err(err)?;
    let taken: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM videos WHERE source_id = ?1) + (SELECT COUNT(*) FROM runs WHERE source_id = ?1)",
    )
    .bind(new)
    .fetch_one(&mut *tx)
    .await
    .map_err(err)?;
    if taken > 0 {
        return Err(format!("a source `{new}` already has videos or runs"));
    }
    // an empty row may exist for the new id (an old source without data)
    sqlx::query("DELETE FROM sources WHERE id = ?")
        .bind(new)
        .execute(&mut *tx)
        .await
        .map_err(err)?;
    sqlx::query("UPDATE sources SET id = ?, updated_at = ? WHERE id = ?")
        .bind(new)
        .bind(now_str())
        .bind(old)
        .execute(&mut *tx)
        .await
        .map_err(err)?;
    for sql in [
        "UPDATE videos SET source_id = ? WHERE source_id = ?",
        "UPDATE runs SET source_id = ? WHERE source_id = ?",
    ] {
        sqlx::query(sql)
            .bind(new)
            .bind(old)
            .execute(&mut *tx)
            .await
            .map_err(err)?;
    }
    for (from, to) in file_paths {
        sqlx::query(
            "UPDATE downloads SET file_path = ? WHERE file_path = ?
             AND video_id IN (SELECT id FROM videos WHERE source_id = ?)",
        )
        .bind(to)
        .bind(from)
        .bind(new)
        .execute(&mut *tx)
        .await
        .map_err(err)?;
    }
    tx.commit().await.map_err(err)
}

pub async fn delete_source_videos(db: &Db, id: &str) -> sqlx::Result<u64> {
    Ok(sqlx::query("DELETE FROM videos WHERE source_id = ?")
        .bind(id)
        .execute(db)
        .await?
        .rows_affected())
}

#[derive(Debug, Clone, Default, Serialize, FromRow)]
pub struct SourceStats {
    pub source_id: String,
    pub total: i64,
    pub ignored: i64,
    /// not ignored and not reviewed yet
    pub new: i64,
    pub scheduled: i64,
    /// kept for later: neither downloaded nor hidden
    pub later: i64,
    pub dismissed: i64,
    pub newest_published_at: Option<String>,
    pub oldest_published_at: Option<String>,
    pub last_cataloged_at: Option<String>,
}

pub async fn source_stats(db: &Db) -> sqlx::Result<Vec<SourceStats>> {
    sqlx::query_as(
        "SELECT source_id, COUNT(*) AS total, COALESCE(SUM(ignored), 0) AS ignored,
                COALESCE(SUM(ignored = 0 AND status = 'new'), 0) AS new,
                COALESCE(SUM(status = 'scheduled'), 0) AS scheduled,
                COALESCE(SUM(status = 'later'), 0) AS later,
                COALESCE(SUM(status = 'dismissed'), 0) AS dismissed,
                MAX(published_at) AS newest_published_at, MIN(published_at) AS oldest_published_at,
                MAX(first_seen_at) AS last_cataloged_at
         FROM videos GROUP BY source_id",
    )
    .fetch_all(db)
    .await
}

pub async fn source_stats_one(db: &Db, id: &str) -> sqlx::Result<SourceStats> {
    let s: Option<SourceStats> = sqlx::query_as(
        "SELECT source_id, COUNT(*) AS total, COALESCE(SUM(ignored), 0) AS ignored,
                COALESCE(SUM(ignored = 0 AND status = 'new'), 0) AS new,
                COALESCE(SUM(status = 'scheduled'), 0) AS scheduled,
                COALESCE(SUM(status = 'later'), 0) AS later,
                COALESCE(SUM(status = 'dismissed'), 0) AS dismissed,
                MAX(published_at) AS newest_published_at, MIN(published_at) AS oldest_published_at,
                MAX(first_seen_at) AS last_cataloged_at
         FROM videos WHERE source_id = ? GROUP BY source_id",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(s.unwrap_or(SourceStats {
        source_id: id.to_string(),
        ..Default::default()
    }))
}

// ---------------------------------------------------------------------------
// videos
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(Debug, Clone, FromRow)]
pub struct VideoRow {
    pub id: i64,
    pub source_id: String,
    pub external_id: String,
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    pub thumbnail_url: Option<String>,
    pub thumbnails: String,
    pub duration_seconds: Option<i64>,
    pub published_at: Option<String>,
    pub author: Option<String>,
    pub tags: String,
    pub extra: String,
    pub ignored: bool,
    pub ignore_origin: Option<String>,
    pub ignore_reason: Option<String>,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub first_run_id: Option<i64>,
    pub status: String,
    pub status_changed_at: Option<String>,
    pub recommended: bool,
    pub recommend_group: Option<String>,
    pub recommend_reason: Option<String>,
    /// status of the video's download job (only filled by queries that join it)
    #[sqlx(default)]
    pub download_status: Option<String>,
}

/// Selects a video row plus the status of its download job.
const VIDEO_COLUMNS: &str =
    "videos.*, (SELECT d.status FROM downloads d WHERE d.video_id = videos.id) AS download_status";

#[derive(Debug, Clone, Serialize)]
pub struct Video {
    pub id: i64,
    pub source_id: String,
    pub external_id: String,
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    /// main thumbnail (the first of `thumbnails`)
    pub thumbnail_url: Option<String>,
    /// URLs of all thumbnails, main one first
    pub thumbnails: Vec<String>,
    pub duration_seconds: Option<i64>,
    pub published_at: Option<String>,
    pub author: Option<String>,
    pub tags: Json,
    pub extra: Json,
    pub ignored: bool,
    pub ignore_origin: Option<String>,
    pub ignore_reason: Option<String>,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub status: String,
    pub status_changed_at: Option<String>,
    /// recommended by the source script's `recommend` hook
    pub recommended: bool,
    /// key the recommended videos are grouped by (`null`: not grouped)
    pub recommend_group: Option<String>,
    pub recommend_reason: Option<String>,
    /// queued | downloading | done | failed, `null` without a download job
    pub download_status: Option<String>,
}

impl From<VideoRow> for Video {
    fn from(r: VideoRow) -> Self {
        Video {
            id: r.id,
            source_id: r.source_id,
            external_id: r.external_id,
            url: r.url,
            title: r.title,
            description: r.description,
            thumbnail_url: r.thumbnail_url,
            thumbnails: serde_json::from_str(&r.thumbnails).unwrap_or_default(),
            duration_seconds: r.duration_seconds,
            published_at: r.published_at,
            author: r.author,
            tags: parse_json(&r.tags),
            extra: parse_json(&r.extra),
            ignored: r.ignored,
            ignore_origin: r.ignore_origin,
            ignore_reason: r.ignore_reason,
            first_seen_at: r.first_seen_at,
            last_seen_at: r.last_seen_at,
            status: r.status,
            status_changed_at: r.status_changed_at,
            recommended: r.recommended,
            recommend_group: r.recommend_group,
            recommend_reason: r.recommend_reason,
            download_status: r.download_status,
        }
    }
}

impl Video {
    /// Representation handed to scripts (e.g. `should_ignore`).
    pub fn script_json(&self) -> Json {
        serde_json::json!({
            "id": self.external_id,
            "url": self.url,
            "title": self.title,
            "description": self.description,
            "thumbnail": self.thumbnail_url,
            "thumbnails": self.thumbnails,
            "duration": self.duration_seconds,
            "published_at": self.published_at,
            "author": self.author,
            "tags": self.tags,
            "extra": self.extra,
        })
    }
}

/// A video as produced by a script, normalized.
#[derive(Debug, Clone, Serialize)]
pub struct VideoInput {
    pub external_id: String,
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    /// main thumbnail (the first of `thumbnails`)
    pub thumbnail_url: Option<String>,
    /// URLs of all thumbnails, main one first
    pub thumbnails: Vec<String>,
    pub duration_seconds: Option<i64>,
    pub published_at: Option<String>,
    pub author: Option<String>,
    pub tags: Vec<String>,
    pub extra: Json,
    pub ignored: bool,
    pub ignore_reason: Option<String>,
    pub recommendation: Option<Recommendation>,
}

/// A recommendation returned by a script's `recommend` hook.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Recommendation {
    /// key the recommended videos are grouped by (e.g. the uploader)
    pub group: Option<String>,
    pub reason: Option<String>,
}

impl VideoInput {
    pub fn script_json(&self) -> Json {
        serde_json::json!({
            "id": self.external_id,
            "url": self.url,
            "title": self.title,
            "description": self.description,
            "thumbnail": self.thumbnail_url,
            "thumbnails": self.thumbnails,
            "duration": self.duration_seconds,
            "published_at": self.published_at,
            "author": self.author,
            "tags": self.tags,
            "extra": self.extra,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UpsertStats {
    pub new: i64,
    pub new_ignored: i64,
}

pub async fn upsert_videos(db: &Db, source_id: &str, run_id: i64, videos: &[VideoInput]) -> sqlx::Result<UpsertStats> {
    let now = now_str();
    let mut stats = UpsertStats::default();
    let mut tx = db.begin().await?;
    for v in videos {
        let existing: Option<(i64, Option<String>)> =
            sqlx::query_as("SELECT id, ignore_origin FROM videos WHERE source_id = ? AND external_id = ?")
                .bind(source_id)
                .bind(&v.external_id)
                .fetch_optional(&mut *tx)
                .await?;
        let tags = serde_json::to_string(&v.tags).unwrap_or_else(|_| "[]".into());
        // like the main thumbnail, known ones are kept when a script returns none
        let thumbnails =
            (!v.thumbnails.is_empty()).then(|| serde_json::to_string(&v.thumbnails).unwrap_or_else(|_| "[]".into()));
        let extra = v.extra.to_string();
        let origin = v.ignored.then_some("script");
        let rec = v.recommendation.as_ref();
        match existing {
            None => {
                sqlx::query(
                    "INSERT INTO videos (source_id, external_id, url, title, description, thumbnail_url, thumbnails, duration_seconds,
                        published_at, author, tags, extra, ignored, ignore_origin, ignore_reason, first_seen_at, last_seen_at, first_run_id,
                        recommended, recommend_group, recommend_reason)
                     VALUES (?, ?, ?, ?, ?, ?, COALESCE(?, '[]'), ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(source_id)
                .bind(&v.external_id)
                .bind(&v.url)
                .bind(&v.title)
                .bind(&v.description)
                .bind(&v.thumbnail_url)
                .bind(&thumbnails)
                .bind(v.duration_seconds)
                .bind(&v.published_at)
                .bind(&v.author)
                .bind(&tags)
                .bind(&extra)
                .bind(v.ignored)
                .bind(origin)
                .bind(&v.ignore_reason)
                .bind(&now)
                .bind(&now)
                .bind(run_id)
                .bind(rec.is_some())
                .bind(rec.and_then(|r| r.group.as_deref()))
                .bind(rec.and_then(|r| r.reason.as_deref()))
                .execute(&mut *tx)
                .await?;
                stats.new += 1;
                if v.ignored {
                    stats.new_ignored += 1;
                }
            }
            Some((id, ignore_origin)) => {
                let manual = ignore_origin.as_deref() == Some("manual");
                let mut q = sqlx::query(if manual {
                    "UPDATE videos SET url = ?, title = ?, description = COALESCE(?, description),
                        thumbnail_url = COALESCE(?, thumbnail_url), thumbnails = COALESCE(?, thumbnails),
                        duration_seconds = COALESCE(?, duration_seconds),
                        published_at = COALESCE(?, published_at), author = COALESCE(?, author), tags = ?, extra = ?,
                        last_seen_at = ?, recommended = ?, recommend_group = ?, recommend_reason = ? WHERE id = ?"
                } else {
                    "UPDATE videos SET url = ?, title = ?, description = COALESCE(?, description),
                        thumbnail_url = COALESCE(?, thumbnail_url), thumbnails = COALESCE(?, thumbnails),
                        duration_seconds = COALESCE(?, duration_seconds),
                        published_at = COALESCE(?, published_at), author = COALESCE(?, author), tags = ?, extra = ?,
                        last_seen_at = ?, recommended = ?, recommend_group = ?, recommend_reason = ?,
                        ignored = ?, ignore_origin = ?, ignore_reason = ? WHERE id = ?"
                })
                .bind(&v.url)
                .bind(&v.title)
                .bind(&v.description)
                .bind(&v.thumbnail_url)
                .bind(&thumbnails)
                .bind(v.duration_seconds)
                .bind(&v.published_at)
                .bind(&v.author)
                .bind(&tags)
                .bind(&extra)
                .bind(&now)
                .bind(rec.is_some())
                .bind(rec.and_then(|r| r.group.as_deref()))
                .bind(rec.and_then(|r| r.reason.as_deref()));
                if !manual {
                    q = q.bind(v.ignored).bind(origin).bind(&v.ignore_reason);
                }
                q.bind(id).execute(&mut *tx).await?;
            }
        }
    }
    tx.commit().await?;
    Ok(stats)
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct VideoQuery {
    pub source: Option<String>,
    pub q: Option<String>,
    /// review (default: new & not ignored) | scheduled | later | dismissed | ignored | visible (not ignored) | all
    pub view: Option<String>,
    /// published (default) | oldest | cataloged | changed | title
    pub sort: Option<String>,
    /// only | exclude: only recommended videos (ordered by their group first) / none of them
    pub recommended: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct VideoPage {
    pub items: Vec<Video>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

pub async fn list_videos(db: &Db, q: &VideoQuery) -> sqlx::Result<VideoPage> {
    let mut where_ = Vec::new();
    let mut binds: Vec<String> = Vec::new();
    if let Some(s) = q.source.as_deref().filter(|s| !s.is_empty()) {
        where_.push("source_id = ?");
        binds.push(s.to_string());
    }
    match q.view.as_deref() {
        Some("all") => {}
        Some("visible") => where_.push("ignored = 0"),
        Some("ignored") => where_.push("ignored = 1"),
        Some("scheduled") => where_.push("status = 'scheduled'"),
        Some("later") => where_.push("status = 'later'"),
        Some("dismissed") => where_.push("status = 'dismissed'"),
        _ => where_.push("ignored = 0 AND status = 'new'"),
    }
    let recommended_only = q.recommended.as_deref() == Some("only");
    match q.recommended.as_deref() {
        Some("only") => where_.push("recommended = 1"),
        Some("exclude") => where_.push("recommended = 0"),
        _ => {}
    }
    if let Some(text) = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        where_.push("(title LIKE ? ESCAPE '\\' OR author LIKE ? ESCAPE '\\' OR tags LIKE ? ESCAPE '\\')");
        let pat = format!(
            "%{}%",
            text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
        );
        binds.push(pat.clone());
        binds.push(pat.clone());
        binds.push(pat);
    }
    let where_sql = if where_.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", where_.join(" AND "))
    };
    let order = match q.sort.as_deref() {
        Some("cataloged") => "first_seen_at DESC, id DESC",
        Some("changed") => "COALESCE(status_changed_at, first_seen_at) DESC, id DESC",
        Some("title") => "title COLLATE NOCASE ASC, id ASC",
        // Upload date; videos without one go last (not mixed in at their catalog time).
        // Ties (e.g. date-only sources) keep the source's own order: sources list newest
        // first, so within a run a lower id is newer, and later runs found newer uploads.
        Some("oldest") => "published_at IS NULL, published_at ASC, first_run_id ASC, id DESC",
        _ => "published_at IS NULL, published_at DESC, first_run_id DESC, id ASC",
    };
    // recommended videos are listed group by group (ungrouped ones last)
    let order = if recommended_only {
        format!("recommend_group IS NULL, recommend_group COLLATE NOCASE ASC, recommend_group ASC, {order}")
    } else {
        order.to_string()
    };
    let limit = q.limit.unwrap_or(48).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);

    let count_sql = format!("SELECT COUNT(*) FROM videos {where_sql}");
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(count_sql));
    for b in &binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(db).await?;

    let sql = format!("SELECT {VIDEO_COLUMNS} FROM videos {where_sql} ORDER BY {order} LIMIT ? OFFSET ?");
    let mut lq = sqlx::query_as::<_, VideoRow>(sqlx::AssertSqlSafe(sql));
    for b in &binds {
        lq = lq.bind(b);
    }
    let rows = lq.bind(limit).bind(offset).fetch_all(db).await?;
    Ok(VideoPage {
        items: rows.into_iter().map(Video::from).collect(),
        total,
        limit,
        offset,
    })
}

pub async fn get_video(db: &Db, id: i64) -> sqlx::Result<Option<Video>> {
    let r: Option<VideoRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {VIDEO_COLUMNS} FROM videos WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(r.map(Video::from))
}

pub async fn set_video_ignored(
    db: &Db,
    id: i64,
    ignored: bool,
    origin: Option<&str>,
    reason: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE videos SET ignored = ?, ignore_origin = ?, ignore_reason = ? WHERE id = ?")
        .bind(ignored)
        .bind(origin)
        .bind(reason)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Review statuses: `new` (to review), `scheduled` (download), `later` (kept for later: neither
/// downloaded nor hidden) and `dismissed` (hidden). Only `scheduled` videos are downloaded.
pub const VIDEO_STATUSES: &[&str] = &["new", "scheduled", "later", "dismissed"];

/// Set the review status of many videos at once (one transaction).
/// `changes` maps a status to the ids that get it. Returns the number of updated rows.
pub async fn set_video_status(db: &Db, changes: &[(&str, &[i64])]) -> sqlx::Result<u64> {
    let now = now_str();
    let mut n = 0;
    let mut tx = db.begin().await?;
    for (status, ids) in changes {
        for chunk in ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "UPDATE videos SET status = ?, status_changed_at = ? WHERE status != ? AND id IN ({placeholders})"
            );
            let mut q = sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(*status)
                .bind(&now)
                .bind(*status);
            for id in chunk {
                q = q.bind(id);
            }
            n += q.execute(&mut *tx).await?.rows_affected();
        }
    }
    tx.commit().await?;
    Ok(n)
}

pub async fn source_videos(db: &Db, source_id: &str) -> sqlx::Result<Vec<Video>> {
    let rows: Vec<VideoRow> = sqlx::query_as("SELECT * FROM videos WHERE source_id = ?")
        .bind(source_id)
        .fetch_all(db)
        .await?;
    Ok(rows.into_iter().map(Video::from).collect())
}

/// Store the result of the script's `recommend` hook for many videos (one transaction).
/// Returns the number of videos whose recommendation changed.
pub async fn set_recommendations(db: &Db, changes: &[(i64, Option<Recommendation>)]) -> sqlx::Result<u64> {
    let mut n = 0;
    let mut tx = db.begin().await?;
    for (id, rec) in changes {
        let rec = rec.as_ref();
        n += sqlx::query(
            "UPDATE videos SET recommended = ?, recommend_group = ?, recommend_reason = ?
             WHERE id = ? AND (recommended IS NOT ? OR recommend_group IS NOT ? OR recommend_reason IS NOT ?)",
        )
        .bind(rec.is_some())
        .bind(rec.and_then(|r| r.group.as_deref()))
        .bind(rec.and_then(|r| r.reason.as_deref()))
        .bind(id)
        .bind(rec.is_some())
        .bind(rec.and_then(|r| r.group.as_deref()))
        .bind(rec.and_then(|r| r.reason.as_deref()))
        .execute(&mut *tx)
        .await?
        .rows_affected();
    }
    tx.commit().await?;
    Ok(n)
}

/// Videos whose ignore state is controlled by the script (i.e. not manually set).
pub async fn script_controlled_videos(db: &Db, source_id: &str) -> sqlx::Result<Vec<Video>> {
    let rows: Vec<VideoRow> = sqlx::query_as(
        "SELECT * FROM videos WHERE source_id = ? AND (ignore_origin IS NULL OR ignore_origin = 'script')",
    )
    .bind(source_id)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(Video::from).collect())
}

// ---------------------------------------------------------------------------
// runs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct RunRow {
    pub id: i64,
    pub source_id: String,
    pub mode: String,
    pub trigger: String,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub pages: i64,
    pub videos_seen: i64,
    pub videos_new: i64,
    pub videos_ignored: i64,
    pub newest_published_at: Option<String>,
    pub stop_reason: Option<String>,
    pub error: Option<String>,
    pub log: String,
}

pub async fn create_run(db: &Db, source_id: &str, mode: &str, trigger: &str) -> sqlx::Result<i64> {
    let r =
        sqlx::query("INSERT INTO runs (source_id, mode, trigger, status, started_at) VALUES (?, ?, ?, 'running', ?)")
            .bind(source_id)
            .bind(mode)
            .bind(trigger)
            .bind(now_str())
            .execute(db)
            .await?;
    Ok(r.last_insert_rowid())
}

#[derive(Debug, Default, Clone)]
pub struct RunProgress {
    pub pages: i64,
    pub videos_seen: i64,
    pub videos_new: i64,
    pub videos_ignored: i64,
    pub newest_published_at: Option<String>,
}

pub async fn update_run(db: &Db, run_id: i64, p: &RunProgress, log_append: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE runs SET pages = ?, videos_seen = ?, videos_new = ?, videos_ignored = ?, newest_published_at = ?,
            log = log || ? WHERE id = ?",
    )
    .bind(p.pages)
    .bind(p.videos_seen)
    .bind(p.videos_new)
    .bind(p.videos_ignored)
    .bind(&p.newest_published_at)
    .bind(log_append)
    .bind(run_id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn finish_run(
    db: &Db,
    run_id: i64,
    status: &str,
    stop_reason: Option<&str>,
    error: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE runs SET status = ?, stop_reason = ?, error = ?, finished_at = ? WHERE id = ?")
        .bind(status)
        .bind(stop_reason)
        .bind(error)
        .bind(now_str())
        .bind(run_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn get_run(db: &Db, id: i64) -> sqlx::Result<Option<RunRow>> {
    sqlx::query_as("SELECT * FROM runs WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn list_runs(db: &Db, source_id: Option<&str>, limit: i64) -> sqlx::Result<Vec<RunRow>> {
    // log omitted from lists to keep responses small
    let base = "SELECT id, source_id, mode, trigger, status, started_at, finished_at, pages, videos_seen, videos_new,
                videos_ignored, newest_published_at, stop_reason, error, '' AS log FROM runs";
    match source_id {
        Some(s) => {
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{base} WHERE source_id = ? ORDER BY id DESC LIMIT ?"
            )))
            .bind(s)
            .bind(limit)
            .fetch_all(db)
            .await
        }
        None => {
            sqlx::query_as(sqlx::AssertSqlSafe(format!("{base} ORDER BY id DESC LIMIT ?")))
                .bind(limit)
                .fetch_all(db)
                .await
        }
    }
}

pub async fn last_finished_run(db: &Db, source_id: &str) -> sqlx::Result<Option<RunRow>> {
    sqlx::query_as(
        "SELECT * FROM runs WHERE source_id = ? AND status IN ('success', 'cancelled') ORDER BY id DESC LIMIT 1",
    )
    .bind(source_id)
    .fetch_optional(db)
    .await
}

/// Runs still marked as running after a restart were interrupted.
pub async fn fail_stale_runs(db: &Db) -> sqlx::Result<()> {
    sqlx::query("UPDATE runs SET status = 'error', error = 'interrupted (server restart)', finished_at = ? WHERE status = 'running'")
        .bind(now_str())
        .execute(db)
        .await?;
    Ok(())
}

pub async fn prune_runs(db: &Db, keep_per_source: i64) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM runs WHERE id IN (
            SELECT id FROM (
                SELECT id, ROW_NUMBER() OVER (PARTITION BY source_id ORDER BY id DESC) AS rn FROM runs
            ) WHERE rn > ?
        )",
    )
    .bind(keep_per_source)
    .execute(db)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// app settings
// ---------------------------------------------------------------------------

/// Global application settings. Stored one row per field in `app_settings`;
/// missing or unreadable fields fall back to their defaults.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// The video list starts a new section after this many videos.
    pub video_section_size: u32,
    /// Download scheduled videos with yt-dlp in the background.
    pub downloads_enabled: bool,
    /// Number of downloads running at the same time.
    pub download_concurrency: u32,
    /// A failed download is retried until it failed this many times.
    pub download_max_attempts: u32,
    /// yt-dlp format selector (`-f`); empty = yt-dlp's default, i.e. the best quality.
    pub download_format: String,
    /// yt-dlp output template, relative to the download directory.
    /// `{source}` is replaced by the source id.
    pub download_output_template: String,
    /// Extra yt-dlp arguments, separated by whitespace (e.g. `--limit-rate 5M`).
    pub download_extra_args: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            video_section_size: 250,
            downloads_enabled: true,
            download_concurrency: 1,
            download_max_attempts: 3,
            download_format: String::new(),
            download_output_template: Self::DEFAULT_OUTPUT_TEMPLATE.to_string(),
            download_extra_args: String::new(),
        }
    }
}

impl AppSettings {
    pub const SECTION_SIZE_MIN: u32 = 10;
    pub const SECTION_SIZE_MAX: u32 = 5000;
    pub const CONCURRENCY_MAX: u32 = 8;
    pub const MAX_ATTEMPTS_MAX: u32 = 20;
    pub const DEFAULT_OUTPUT_TEMPLATE: &str = "{source}/%(title).150B [%(id)s].%(ext)s";

    pub fn validate(&self) -> Result<(), String> {
        let (min, max) = (Self::SECTION_SIZE_MIN, Self::SECTION_SIZE_MAX);
        if !(min..=max).contains(&self.video_section_size) {
            return Err(format!("video_section_size must be between {min} and {max}"));
        }
        if !(1..=Self::CONCURRENCY_MAX).contains(&self.download_concurrency) {
            return Err(format!(
                "download_concurrency must be between 1 and {}",
                Self::CONCURRENCY_MAX
            ));
        }
        if !(1..=Self::MAX_ATTEMPTS_MAX).contains(&self.download_max_attempts) {
            return Err(format!(
                "download_max_attempts must be between 1 and {}",
                Self::MAX_ATTEMPTS_MAX
            ));
        }
        let template = self.download_output_template.trim();
        if template.is_empty() {
            return Err("download_output_template must not be empty".into());
        }
        if template.starts_with('/') || template.split(['/', '\\']).any(|part| part == "..") {
            return Err("download_output_template must be a relative path inside the download directory".into());
        }
        Ok(())
    }
}

pub async fn get_app_settings(db: &Db) -> sqlx::Result<AppSettings> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT key, value FROM app_settings")
        .fetch_all(db)
        .await?;
    let defaults = AppSettings::default();
    let mut merged = serde_json::to_value(&defaults).unwrap_or(Json::Null);
    if let Json::Object(map) = &mut merged {
        for (key, value) in rows {
            if map.contains_key(&key) {
                map.insert(key, parse_json(&value));
            }
        }
    }
    Ok(serde_json::from_value(merged).unwrap_or(defaults))
}

pub async fn set_app_settings(db: &Db, settings: &AppSettings) -> sqlx::Result<()> {
    let now = now_str();
    let mut tx = db.begin().await?;
    if let Ok(Json::Object(map)) = serde_json::to_value(settings) {
        for (key, value) in map {
            sqlx::query(
                "INSERT INTO app_settings (key, value, updated_at) VALUES (?, ?, ?)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            )
            .bind(&key)
            .bind(value.to_string())
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}
