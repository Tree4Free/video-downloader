mod api;
mod crawler;
mod db;
mod downloads;
mod registry;
mod rename;
mod script;
mod stream;
#[cfg(test)]
mod tests;
mod thumbs;
mod timeutil;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

/// Open requests get this long to finish when the server is stopped.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

fn env_path(key: &str, default: &str) -> PathBuf {
    PathBuf::from(std::env::var(key).unwrap_or_else(|_| default.to_string()))
}

/// Copy example sources into an empty sources directory.
fn seed_examples(examples: &std::path::Path, target: &std::path::Path) -> anyhow::Result<()> {
    if !examples.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(target)?;
    if std::fs::read_dir(target)?.next().is_some() {
        return Ok(());
    }
    fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)?.flatten() {
            let p = e.path();
            if p.is_dir() {
                copy_dir(&p, &to.join(e.file_name()))?;
            } else {
                std::fs::copy(&p, to.join(e.file_name()))?;
            }
        }
        Ok(())
    }
    tracing::info!("seeding example sources from {}", examples.display());
    copy_dir(examples, target)?;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn")))
        .init();

    let data_dir = env_path("DATA_DIR", "./data");
    let sources_dir = std::env::var("SOURCES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| data_dir.join("sources"));
    let static_dir = env_path("STATIC_DIR", "../frontend/dist");
    let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());

    if let Ok(examples) = std::env::var("EXAMPLE_SOURCES_DIR") {
        seed_examples(std::path::Path::new(&examples), &sources_dir)?;
    }

    let db = db::connect(&data_dir.join("videos.db")).await?;
    db::fail_stale_runs(&db).await?;

    let engine = Arc::new(script::Engine::new()?);
    let registry = Arc::new(registry::Registry::new(engine, sources_dir.clone()));
    {
        let reg = registry.clone();
        tokio::task::spawn_blocking(move || reg.reload_all(true)).await??;
    }
    for e in registry.list() {
        db::ensure_source(&db, &e.id).await?;
    }
    let crawler = Arc::new(crawler::Crawler::new(db.clone(), registry.clone()));

    // scheduler + hot reload of the sources directory
    {
        let crawler = crawler.clone();
        let registry = registry.clone();
        let db = db.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            let mut n: u64 = 0;
            loop {
                tick.tick().await;
                let reg = registry.clone();
                match tokio::task::spawn_blocking(move || reg.reload_all(false)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::warn!("reloading sources failed: {e}"),
                    Err(e) => tracing::warn!("reloading sources failed: {e}"),
                }
                for e in registry.list() {
                    let _ = db::ensure_source(&db, &e.id).await;
                }
                crawler.run_due_schedules().await;
                n += 1;
                if n.is_multiple_of(120) {
                    let _ = db::prune_runs(&db, 200).await;
                }
            }
        });
    }

    let downloader = Arc::new(downloads::Downloader::new(
        db.clone(),
        registry.clone(),
        downloads::DownloaderConfig {
            ytdlp: env_path("YTDLP_PATH", "yt-dlp"),
            download_dir: std::env::var("DOWNLOAD_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| data_dir.join("downloads")),
            cookies_dir: std::env::var("COOKIES_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| data_dir.join("cookies")),
        },
    ));
    downloader.start();

    let thumb_cache = match std::env::var("THUMBNAIL_CACHE").as_deref() {
        Ok("0") | Ok("false") | Ok("off") => None,
        _ => Some(
            std::env::var("THUMBNAIL_CACHE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| data_dir.join("thumbnails")),
        ),
    };
    let thumbs = Arc::new(thumbs::ThumbnailProxy::new(thumb_cache)?);
    let streams = Arc::new(stream::Streams::new(downloader.clone()));
    let state = Arc::new(api::AppState {
        db,
        registry,
        crawler,
        thumbs,
        downloader,
        streams,
    });
    let index = static_dir.join("index.html");
    let app = api::router(state)
        .fallback_service(ServeDir::new(&static_dir).fallback(ServeFile::new(index)))
        .layer(TraceLayer::new_for_http());

    tracing::info!("sources directory: {}", sources_dir.display());
    tracing::info!("serving frontend from {}", static_dir.display());
    tracing::info!("listening on http://{bind}");
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    let (stop, stopping) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown().await;
        let _ = stop.send(());
    });
    tokio::select! {
        r = server => r?,
        // somebody watching a video keeps a connection open: don't wait for the end of it
        _ = async {
            let _ = stopping.await;
            tokio::time::sleep(SHUTDOWN_GRACE).await;
        } => {}
    }
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("shutting down");
}
