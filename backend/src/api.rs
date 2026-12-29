//! HTTP API.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::crawler::{CrawlError, CrawlSettings, Crawler, RunMode, RunRequest};
use crate::db::{self, Db};
use crate::downloads;
use crate::registry::{Registry, SourceEntry, valid_id};
use crate::script;
use crate::stream::{self, StreamError};

pub struct AppState {
    pub db: Db,
    pub registry: Arc<Registry>,
    pub crawler: Arc<Crawler>,
    pub thumbs: Arc<crate::thumbs::ThumbnailProxy>,
    pub downloader: Arc<crate::downloads::Downloader>,
    pub streams: Arc<crate::stream::Streams>,
}

type S = State<Arc<AppState>>;

#[derive(Debug)]
pub struct ApiError(StatusCode, String);

impl ApiError {
    fn bad_request(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
    fn not_found(msg: impl Into<String>) -> Self {
        Self(StatusCode::NOT_FOUND, msg.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!("database error: {e}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("database error: {e}"))
    }
}

impl From<CrawlError> for ApiError {
    fn from(e: CrawlError) -> Self {
        let status = match &e {
            CrawlError::NotFound(_) => StatusCode::NOT_FOUND,
            CrawlError::NotLoaded(..) => StatusCode::UNPROCESSABLE_ENTITY,
            CrawlError::Busy(_) => StatusCode::CONFLICT,
            CrawlError::Other(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self(status, e.to_string())
    }
}

impl From<StreamError> for ApiError {
    fn from(e: StreamError) -> Self {
        let status = match &e {
            StreamError::NotFound => StatusCode::NOT_FOUND,
            StreamError::Unsupported => StatusCode::UNPROCESSABLE_ENTITY,
            StreamError::Resolve(_) | StreamError::Upstream(_) => StatusCode::BAD_GATEWAY,
        };
        Self(status, e.to_string())
    }
}

impl From<tokio::task::JoinError> for ApiError {
    fn from(e: tokio::task::JoinError) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

type ApiResult<T> = Result<T, ApiError>;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/health", get(|| async { Json(json!({ "ok": true })) }))
        .route("/api/settings", get(get_app_settings).put(put_app_settings))
        .route("/api/settings-schema", get(|| async { Json(CrawlSettings::schema()) }))
        .route("/api/sources", get(list_sources).post(upload_source))
        .route("/api/sources/reload", post(reload_sources))
        .route("/api/sources/{id}", get(get_source).delete(delete_source))
        .route("/api/sources/{id}/rename", post(rename_source))
        .route("/api/sources/{id}/config", put(put_config))
        .route("/api/sources/{id}/settings", put(put_settings))
        .route("/api/sources/{id}/enabled", put(put_enabled))
        .route("/api/sources/{id}/script", get(get_script).put(put_script))
        .route("/api/sources/{id}/schemas", get(get_schemas))
        .route(
            "/api/sources/{id}/schemas/{name}",
            put(put_schema).delete(delete_schema),
        )
        .route("/api/sources/{id}/fetch", post(fetch_once))
        .route("/api/sources/{id}/crawl", post(start_crawl))
        .route("/api/sources/{id}/cancel", post(cancel_run))
        .route("/api/sources/{id}/test", post(test_fetch))
        .route("/api/sources/{id}/reset-state", post(reset_state))
        .route("/api/sources/{id}/reapply-filter", post(reapply_filter))
        .route(
            "/api/sources/{id}/reapply-recommendations",
            post(reapply_recommendations),
        )
        .route("/api/sources/{id}/videos", axum::routing::delete(delete_videos))
        .route("/api/sources/{id}/assets/{*path}", get(get_asset))
        .route(
            "/api/sources/{id}/cookies",
            get(get_cookies).put(put_cookies).delete(delete_cookies),
        )
        .route("/api/downloads", get(list_downloads))
        .route("/api/downloads/retry-failed", post(retry_failed_downloads))
        .route("/api/downloads/tool", get(get_download_tool))
        .route("/api/downloads/tool/update", post(update_download_tool))
        .route("/api/downloads/{id}", get(get_download))
        .route("/api/downloads/{id}/retry", post(retry_download))
        .route("/api/downloads/{id}/cancel", post(cancel_download))
        .route("/api/videos", get(list_videos))
        .route("/api/videos/status", post(set_video_status))
        .route("/api/videos/{id}", get(get_video).patch(patch_video))
        .route("/api/videos/{id}/thumbnail", get(get_thumbnail))
        .route("/api/videos/{id}/stream", post(open_stream))
        .route("/api/stream/{token}/{resource}", get(get_stream))
        .route("/api/runs", get(list_runs))
        .route(
            "/api/runs/active",
            get(|State(st): S| async move { Json(st.crawler.active_runs()) }),
        )
        .route("/api/runs/{id}", get(get_run))
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// sources
// ---------------------------------------------------------------------------

fn source_summary(
    id: &str,
    entry: Option<&SourceEntry>,
    row: Option<&db::SourceRow>,
    stats: Option<&db::SourceStats>,
    state: &AppState,
) -> Value {
    let loaded = entry.and_then(|e| e.loaded.as_ref().ok());
    let meta = loaded.map(|l| &l.meta);
    let error = match entry {
        None => Some("script not found in sources directory".to_string()),
        Some(e) => e.loaded.as_ref().err().cloned(),
    };
    let icon_url = meta
        .and_then(|m| m.icon.as_ref())
        .map(|i| format!("/api/sources/{id}/assets/{}", i.trim_start_matches("./")));
    json!({
        "id": id,
        "name": meta.map(|m| m.name.clone()).unwrap_or_else(|| id.to_string()),
        "description": meta.map(|m| m.description.clone()).unwrap_or_default(),
        "version": meta.map(|m| m.version.clone()),
        "author": meta.and_then(|m| m.author.clone()),
        "homepage": meta.and_then(|m| m.homepage.clone()),
        "icon_url": icon_url,
        "has_filter": meta.map(|m| m.has_filter).unwrap_or(false),
        "has_recommend": meta.map(|m| m.has_recommend).unwrap_or(false),
        "loaded": loaded.is_some(),
        "error": error,
        "enabled": row.map(|r| r.enabled).unwrap_or(true),
        "settings": CrawlSettings::from_json(&row.map(|r| r.settings_json()).unwrap_or(Value::Null)),
        "last_run_at": row.and_then(|r| r.last_run_at.clone()),
        "stats": stats.cloned().unwrap_or_else(|| db::SourceStats { source_id: id.to_string(), ..Default::default() }),
        "active_run": state.crawler.active_run(id),
    })
}

async fn list_sources(State(st): S) -> ApiResult<Json<Value>> {
    let rows = db::list_sources(&st.db).await?;
    let stats = db::source_stats(&st.db).await?;
    let mut ids: Vec<String> = st.registry.list().iter().map(|e| e.id.clone()).collect();
    for r in &rows {
        if !ids.contains(&r.id) {
            ids.push(r.id.clone());
        }
    }
    ids.sort();
    let items: Vec<Value> = ids
        .iter()
        .map(|id| {
            let entry = st.registry.get(id);
            source_summary(
                id,
                entry.as_deref(),
                rows.iter().find(|r| &r.id == id),
                stats.iter().find(|s| &s.source_id == id),
                &st,
            )
        })
        .collect();
    Ok(Json(json!(items)))
}

async fn get_source(State(st): S, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let entry = st.registry.get(&id);
    let row = db::get_source(&st.db, &id).await?;
    if entry.is_none() && row.is_none() {
        return Err(ApiError::not_found(format!("source `{id}` not found")));
    }
    let stats = db::source_stats_one(&st.db, &id).await?;
    let mut out = source_summary(&id, entry.as_deref(), row.as_ref(), Some(&stats), &st);
    let loaded = entry.as_ref().and_then(|e| e.loaded.as_ref().ok());
    let stored_config = row.as_ref().map(|r| r.config_json()).unwrap_or(json!({}));
    let o = out.as_object_mut().unwrap();
    if let Some(l) = loaded {
        o.insert("config_schema".into(), l.meta.config_schema.clone());
        o.insert("ui_schema".into(), l.meta.ui_schema.clone().unwrap_or(Value::Null));
        o.insert("default_config".into(), l.meta.default_config.clone());
        o.insert(
            "config".into(),
            script::effective_config(&l.meta.default_config, &stored_config),
        );
    } else {
        o.insert("config".into(), stored_config);
    }
    o.insert(
        "state".into(),
        row.as_ref().map(|r| r.state_json()).unwrap_or(Value::Null),
    );
    o.insert(
        "resume_cursor".into(),
        row.as_ref().map(|r| r.cursor_json()).unwrap_or(Value::Null),
    );
    if let Some(e) = &entry {
        let assets: Vec<String> = std::fs::read_dir(&e.dir)
            .map(|rd| {
                rd.flatten()
                    .map(|f| f.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        o.insert("files".into(), json!(assets));
    }
    Ok(Json(out))
}

async fn ensure_known(st: &AppState, id: &str) -> ApiResult<()> {
    if st.registry.get(id).is_none() && db::get_source(&st.db, id).await?.is_none() {
        return Err(ApiError::not_found(format!("source `{id}` not found")));
    }
    db::ensure_source(&st.db, id).await?;
    Ok(())
}

async fn put_config(State(st): S, Path(id): Path<String>, Json(config): Json<Value>) -> ApiResult<Json<Value>> {
    ensure_known(&st, &id).await?;
    if !config.is_object() {
        return Err(ApiError::bad_request("config must be an object"));
    }
    db::set_source_config(&st.db, &id, &config).await?;
    get_source(State(st), Path(id)).await
}

async fn put_settings(State(st): S, Path(id): Path<String>, Json(settings): Json<Value>) -> ApiResult<Json<Value>> {
    ensure_known(&st, &id).await?;
    let parsed: CrawlSettings =
        serde_json::from_value(settings).map_err(|e| ApiError::bad_request(format!("invalid settings: {e}")))?;
    db::set_source_settings(&st.db, &id, &serde_json::to_value(parsed).unwrap()).await?;
    get_source(State(st), Path(id)).await
}

#[derive(Deserialize)]
struct EnabledBody {
    enabled: bool,
}

async fn put_enabled(State(st): S, Path(id): Path<String>, Json(b): Json<EnabledBody>) -> ApiResult<Json<Value>> {
    ensure_known(&st, &id).await?;
    db::set_source_enabled(&st.db, &id, b.enabled).await?;
    get_source(State(st), Path(id)).await
}

async fn get_script(State(st): S, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let entry = st
        .registry
        .get(&id)
        .ok_or_else(|| ApiError::not_found("source script not found"))?;
    let content = tokio::fs::read_to_string(&entry.script_path)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({ "id": id, "content": content })))
}

#[derive(Deserialize)]
struct ScriptBody {
    content: String,
}

async fn put_script(State(st): S, Path(id): Path<String>, Json(b): Json<ScriptBody>) -> ApiResult<Json<Value>> {
    let reg = st.registry.clone();
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || reg.write_script(&id2, &b.content))
        .await?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    db::ensure_source(&st.db, &id).await?;
    get_source(State(st), Path(id)).await
}

/// Raw content of the schema files, `null` for files the source does not have.
async fn get_schemas(State(st): S, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if st.registry.get(&id).is_none() {
        return Err(ApiError::not_found("source script not found"));
    }
    let reg = st.registry.clone();
    let files = tokio::task::spawn_blocking(move || {
        script::SCHEMA_FILES
            .iter()
            .map(|name| Ok((name.to_string(), json!(reg.read_schema(&id, name)?))))
            .collect::<Result<serde_json::Map<_, _>, String>>()
    })
    .await?
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(Value::Object(files)))
}

async fn put_schema(
    State(st): S,
    Path((id, name)): Path<(String, String)>,
    Json(b): Json<ScriptBody>,
) -> ApiResult<Json<Value>> {
    let reg = st.registry.clone();
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || reg.write_schema(&id2, &name, &b.content))
        .await?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    get_source(State(st), Path(id)).await
}

async fn delete_schema(State(st): S, Path((id, name)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let reg = st.registry.clone();
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || reg.remove_schema(&id2, &name))
        .await?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    get_source(State(st), Path(id)).await
}

async fn upload_source(State(st): S, mut mp: Multipart) -> ApiResult<Json<Value>> {
    let mut id: Option<String> = None;
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut content: Option<String> = None;
    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        match field.name() {
            Some("id") => id = Some(field.text().await.map_err(|e| ApiError::bad_request(e.to_string()))?),
            Some("content") => content = Some(field.text().await.map_err(|e| ApiError::bad_request(e.to_string()))?),
            Some("file") => {
                let name = field.file_name().unwrap_or("source.rn").to_string();
                let bytes = field.bytes().await.map_err(|e| ApiError::bad_request(e.to_string()))?;
                file = Some((name, bytes.to_vec()));
            }
            _ => {}
        }
    }
    let derive_id = |name: &str| {
        let stem = std::path::Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        stem.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect::<String>()
    };
    let id = id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| file.as_ref().map(|(n, _)| derive_id(n)))
        .ok_or_else(|| ApiError::bad_request("missing source id"))?;
    if !valid_id(&id) || id == "reload" {
        return Err(ApiError::bad_request(
            "invalid source id (use lowercase letters, digits, - and _)",
        ));
    }
    let reg = st.registry.clone();
    let id2 = id.clone();
    let result = tokio::task::spawn_blocking(move || match (file, content) {
        (Some((name, bytes)), _) if name.to_lowercase().ends_with(".zip") => reg.install_zip(&id2, &bytes),
        (Some((_, bytes)), _) => reg.write_script(&id2, &String::from_utf8_lossy(&bytes)),
        (None, Some(c)) => reg.write_script(&id2, &c),
        (None, None) => Err("no file or content provided".to_string()),
    })
    .await?;
    result.map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    db::ensure_source(&st.db, &id).await?;
    get_source(State(st), Path(id)).await
}

async fn reload_sources(State(st): S) -> ApiResult<Json<Value>> {
    let reg = st.registry.clone();
    tokio::task::spawn_blocking(move || reg.reload_all(true))
        .await?
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    for e in st.registry.list() {
        db::ensure_source(&st.db, &e.id).await?;
    }
    list_sources(State(st)).await
}

#[derive(Deserialize)]
struct RenameBody {
    id: String,
}

/// Renames a source and moves its settings, videos, runs, cookies, thumbnails
/// and downloaded files to the new id.
async fn rename_source(State(st): S, Path(id): Path<String>, Json(b): Json<RenameBody>) -> ApiResult<Json<Value>> {
    use crate::rename::{self, RenameError};
    let services = rename::Services {
        db: &st.db,
        registry: &st.registry,
        crawler: &st.crawler,
        downloader: &st.downloader,
        thumbs: Some(&st.thumbs),
    };
    let result = rename::rename_source(&services, &id, &b.id).await.map_err(|e| {
        let status = match &e {
            RenameError::Invalid(_) => StatusCode::BAD_REQUEST,
            RenameError::NotFound(_) => StatusCode::NOT_FOUND,
            RenameError::Conflict(_) => StatusCode::CONFLICT,
            RenameError::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError(status, e.to_string())
    })?;
    Ok(Json(json!(result)))
}

#[derive(Deserialize)]
struct DeleteQuery {
    /// also delete cataloged videos and run history
    purge: Option<bool>,
}

async fn delete_source(State(st): S, Path(id): Path<String>, Query(q): Query<DeleteQuery>) -> ApiResult<Json<Value>> {
    if st.crawler.active_run(&id).is_some() {
        return Err(ApiError(StatusCode::CONFLICT, "source has a running job".into()));
    }
    let reg = st.registry.clone();
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || reg.remove(&id2))
        .await?
        .map_err(ApiError::bad_request)?;
    if q.purge.unwrap_or(false) {
        db::delete_source_data(&st.db, &id).await?;
        st.thumbs.clear_source(&id).await;
    }
    Ok(Json(json!({ "deleted": id })))
}

#[derive(Deserialize, Default)]
struct FetchBody {
    #[serde(default)]
    from_start: bool,
}

async fn fetch_once(State(st): S, Path(id): Path<String>, body: Option<Json<FetchBody>>) -> ApiResult<Json<Value>> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let (run_id, handle) = st
        .crawler
        .start(
            &id,
            RunRequest {
                mode: RunMode::Manual,
                from_start: body.from_start,
                scheduled: false,
            },
        )
        .await?;
    handle.await?;
    let run = db::get_run(&st.db, run_id).await?;
    Ok(Json(json!(run)))
}

#[derive(Deserialize)]
struct CrawlBody {
    mode: Option<RunMode>,
}

async fn start_crawl(State(st): S, Path(id): Path<String>, body: Option<Json<CrawlBody>>) -> ApiResult<Json<Value>> {
    let mode = body.and_then(|b| b.0.mode).unwrap_or(RunMode::Update);
    if mode == RunMode::Manual {
        return Err(ApiError::bad_request("use /fetch for manual single page runs"));
    }
    let (run_id, _) = st
        .crawler
        .start(
            &id,
            RunRequest {
                mode,
                from_start: false,
                scheduled: false,
            },
        )
        .await?;
    Ok(Json(json!({ "run_id": run_id })))
}

async fn cancel_run(State(st): S, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "cancelled": st.crawler.cancel(&id) })))
}

#[derive(Deserialize, Default)]
struct TestBody {
    cursor: Option<Value>,
}

async fn test_fetch(State(st): S, Path(id): Path<String>, body: Option<Json<TestBody>>) -> ApiResult<Json<Value>> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let result = st.crawler.dry_run(&id, body.cursor).await?;
    Ok(Json(json!(result)))
}

async fn reset_state(State(st): S, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    ensure_known(&st, &id).await?;
    db::reset_source_state(&st.db, &id).await?;
    get_source(State(st), Path(id)).await
}

async fn reapply_filter(State(st): S, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let (checked, ignored, visible) = st.crawler.reapply_filter(&id).await?;
    Ok(Json(
        json!({ "checked": checked, "newly_ignored": ignored, "newly_visible": visible }),
    ))
}

async fn reapply_recommendations(State(st): S, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let (checked, recommended, changed) = st.crawler.reapply_recommendations(&id).await?;
    Ok(Json(
        json!({ "checked": checked, "recommended": recommended, "changed": changed }),
    ))
}

async fn delete_videos(State(st): S, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if st.crawler.active_run(&id).is_some() {
        return Err(ApiError(StatusCode::CONFLICT, "source has a running job".into()));
    }
    let n = db::delete_source_videos(&st.db, &id).await?;
    db::reset_source_state(&st.db, &id).await?;
    st.thumbs.clear_source(&id).await;
    Ok(Json(json!({ "deleted": n })))
}

async fn get_asset(State(st): S, Path((id, path)): Path<(String, String)>) -> ApiResult<Response> {
    let entry = st
        .registry
        .get(&id)
        .ok_or_else(|| ApiError::not_found("source not found"))?;
    let p = script::modules::resolve_asset(&entry.dir, &path).map_err(ApiError::bad_request)?;
    let bytes = tokio::fs::read(&p)
        .await
        .map_err(|_| ApiError::not_found("asset not found"))?;
    let mime = mime_guess::from_path(&p).first_or_octet_stream();
    Ok((
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::CACHE_CONTROL, "max-age=300".into()),
        ],
        Body::from(bytes),
    )
        .into_response())
}

// ---------------------------------------------------------------------------
// videos & runs
// ---------------------------------------------------------------------------

async fn list_videos(State(st): S, Query(q): Query<db::VideoQuery>) -> ApiResult<Json<db::VideoPage>> {
    Ok(Json(db::list_videos(&st.db, &q).await?))
}

async fn get_video(State(st): S, Path(id): Path<i64>) -> ApiResult<Json<db::Video>> {
    db::get_video(&st.db, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("video not found"))
}

#[derive(Deserialize)]
struct ThumbnailQuery {
    /// position in the video's `thumbnails` (0: the main one)
    #[serde(default)]
    index: usize,
}

/// Serves one of a video's thumbnails through the backend (fetched from the source and
/// cached on disk). Only URLs stored in the catalog can be requested.
async fn get_thumbnail(State(st): S, Path(id): Path<i64>, Query(q): Query<ThumbnailQuery>) -> ApiResult<Response> {
    let video = db::get_video(&st.db, id)
        .await?
        .ok_or_else(|| ApiError::not_found("video not found"))?;
    let url = video
        .thumbnails
        .get(q.index)
        .ok_or_else(|| ApiError::not_found("video has no such thumbnail"))?;
    let user_agent = st
        .registry
        .get(&video.source_id)
        .and_then(|e| e.loaded.as_ref().ok().and_then(|l| l.meta.user_agent.clone()));
    let thumb = st
        .thumbs
        .get(&video.source_id, url, Some(&video.url), user_agent.as_deref())
        .await
        .map_err(|e| {
            tracing::debug!("thumbnail of video {id} ({url}): {e}");
            match e {
                crate::thumbs::ThumbError::BadUrl => ApiError::not_found(e.to_string()),
                crate::thumbs::ThumbError::Upstream(_) => ApiError(StatusCode::BAD_GATEWAY, e.to_string()),
            }
        })?;
    Ok((
        [
            (header::CONTENT_TYPE, thumb.content_type),
            (header::CACHE_CONTROL, "public, max-age=604800".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; sandbox".to_string(),
            ),
        ],
        Body::from(thumb.data),
    )
        .into_response())
}

#[derive(Deserialize, Default)]
struct StreamBody {
    /// look the streams up again, e.g. because their URLs expired
    #[serde(default)]
    refresh: bool,
}

/// Finds the streams of a video, to be watched through `/api/stream/...`. Doesn't download the
/// video or change its status.
async fn open_stream(
    State(st): S,
    Path(id): Path<i64>,
    body: Option<Json<StreamBody>>,
) -> ApiResult<Json<stream::StreamInfo>> {
    let video = db::get_video(&st.db, id)
        .await?
        .ok_or_else(|| ApiError::not_found("video not found"))?;
    let refresh = body.is_some_and(|b| b.0.refresh);
    Ok(Json(st.streams.open(&video, refresh).await?))
}

async fn get_stream(
    State(st): S,
    Path((token, resource)): Path<(String, usize)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    Ok(st.streams.serve(&token, resource, range).await?)
}

/// Bulk review update: `{ "scheduled": [ids], "later": [ids], "dismissed": [ids], "new": [ids] }`.
/// Applied in one transaction, e.g. "schedule these, hide those".
async fn set_video_status(
    State(st): S,
    Json(body): Json<std::collections::HashMap<String, Vec<i64>>>,
) -> ApiResult<Json<Value>> {
    let mut changes: Vec<(&str, &[i64])> = Vec::new();
    let mut count = 0;
    for (status, ids) in &body {
        let Some(status) = db::VIDEO_STATUSES.iter().find(|s| **s == status.as_str()) else {
            return Err(ApiError::bad_request(format!(
                "unknown status `{status}` (expected one of {})",
                db::VIDEO_STATUSES.join(", ")
            )));
        };
        count += ids.len();
        changes.push((status, ids));
    }
    if count > 10_000 {
        return Err(ApiError::bad_request("too many videos in one request (max 10000)"));
    }
    let updated = db::set_video_status(&st.db, &changes).await?;
    st.downloader.wake();
    Ok(Json(json!({ "updated": updated })))
}

async fn get_app_settings(State(st): S) -> ApiResult<Json<db::AppSettings>> {
    Ok(Json(db::get_app_settings(&st.db).await?))
}

/// Partial update: fields missing from the body keep their current value.
async fn put_app_settings(State(st): S, Json(body): Json<Value>) -> ApiResult<Json<db::AppSettings>> {
    let Value::Object(changes) = body else {
        return Err(ApiError::bad_request("expected a JSON object"));
    };
    let mut merged = serde_json::to_value(db::get_app_settings(&st.db).await?).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut merged {
        for (key, value) in changes {
            if !map.contains_key(&key) {
                return Err(ApiError::bad_request(format!("unknown setting `{key}`")));
            }
            map.insert(key, value);
        }
    }
    let settings: db::AppSettings =
        serde_json::from_value(merged).map_err(|e| ApiError::bad_request(format!("invalid settings: {e}")))?;
    settings.validate().map_err(ApiError::bad_request)?;
    db::set_app_settings(&st.db, &settings).await?;
    st.downloader.wake();
    Ok(Json(settings))
}

#[derive(Deserialize)]
struct PatchVideo {
    ignored: bool,
    reason: Option<String>,
}

async fn patch_video(State(st): S, Path(id): Path<i64>, Json(b): Json<PatchVideo>) -> ApiResult<Json<db::Video>> {
    db::get_video(&st.db, id)
        .await?
        .ok_or_else(|| ApiError::not_found("video not found"))?;
    // a manual decision always wins over the script's filter
    db::set_video_ignored(&st.db, id, b.ignored, Some("manual"), b.reason.as_deref()).await?;
    get_video(State(st), Path(id)).await
}

#[derive(Deserialize)]
struct RunsQuery {
    source: Option<String>,
    limit: Option<i64>,
}

async fn list_runs(State(st): S, Query(q): Query<RunsQuery>) -> ApiResult<Json<Vec<db::RunRow>>> {
    Ok(Json(
        db::list_runs(&st.db, q.source.as_deref(), q.limit.unwrap_or(25).clamp(1, 200)).await?,
    ))
}

async fn get_run(State(st): S, Path(id): Path<i64>) -> ApiResult<Json<db::RunRow>> {
    db::get_run(&st.db, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("run not found"))
}

// ---------------------------------------------------------------------------
// downloads
// ---------------------------------------------------------------------------

async fn list_downloads(
    State(st): S,
    Query(q): Query<downloads::DownloadQuery>,
) -> ApiResult<Json<downloads::DownloadPage>> {
    Ok(Json(downloads::list(&st.db, &q).await?))
}

async fn get_download(State(st): S, Path(id): Path<i64>) -> ApiResult<Json<downloads::DownloadItem>> {
    downloads::get(&st.db, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("download not found"))
}

async fn retry_download(State(st): S, Path(id): Path<i64>) -> ApiResult<Json<downloads::DownloadItem>> {
    if !downloads::retry(&st.db, id).await? {
        downloads::get(&st.db, id)
            .await?
            .ok_or_else(|| ApiError::not_found("download not found"))?;
        return Err(ApiError(
            StatusCode::CONFLICT,
            "download is already queued or running".into(),
        ));
    }
    st.downloader.wake();
    get_download(State(st), Path(id)).await
}

async fn retry_failed_downloads(State(st): S) -> ApiResult<Json<Value>> {
    let n = downloads::retry_all_failed(&st.db).await?;
    st.downloader.wake();
    Ok(Json(json!({ "queued": n })))
}

async fn cancel_download(State(st): S, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    downloads::get(&st.db, id)
        .await?
        .ok_or_else(|| ApiError::not_found("download not found"))?;
    Ok(Json(json!({ "cancelled": st.downloader.cancel(id).await? })))
}

async fn get_download_tool(State(st): S) -> Json<downloads::ToolInfo> {
    Json(st.downloader.tool_info().await)
}

async fn update_download_tool(State(st): S) -> ApiResult<Json<Value>> {
    let output = st
        .downloader
        .update_tool()
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("yt-dlp update failed: {e}")))?;
    let info = st.downloader.tool_info().await;
    Ok(Json(json!({ "output": output, "tool": info })))
}

async fn get_cookies(State(st): S, Path(id): Path<String>) -> ApiResult<Json<downloads::CookieInfo>> {
    ensure_known(&st, &id).await?;
    Ok(Json(st.downloader.cookie_info(&id).await))
}

#[derive(Deserialize)]
struct CookiesBody {
    content: String,
}

async fn put_cookies(
    State(st): S,
    Path(id): Path<String>,
    Json(b): Json<CookiesBody>,
) -> ApiResult<Json<downloads::CookieInfo>> {
    ensure_known(&st, &id).await?;
    st.downloader
        .set_cookies(&id, Some(&b.content))
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(st.downloader.cookie_info(&id).await))
}

async fn delete_cookies(State(st): S, Path(id): Path<String>) -> ApiResult<Json<downloads::CookieInfo>> {
    ensure_known(&st, &id).await?;
    st.downloader
        .set_cookies(&id, None)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(st.downloader.cookie_info(&id).await))
}
