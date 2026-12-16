//! Thumbnail proxy: fetches thumbnails server-side (so the browser never talks
//! to the video sources directly) and caches them on disk.
//!
//! Cache layout: `<cache_dir>/<source_id>/<hash of url>` (image bytes) plus
//! `<...>.type` (content type). The hash covers the URL, so a changed
//! thumbnail URL is fetched again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::Mutex;

use crate::script::host::DEFAULT_USER_AGENT;

const MAX_SIZE: usize = 10 * 1024 * 1024;

pub struct Thumbnail {
    pub content_type: String,
    pub data: Bytes,
}

#[derive(Debug, thiserror::Error)]
pub enum ThumbError {
    #[error("unsupported thumbnail url")]
    BadUrl,
    #[error("upstream error: {0}")]
    Upstream(String),
}

pub struct ThumbnailProxy {
    client: reqwest::Client,
    /// `None` disables the disk cache.
    cache_dir: Option<PathBuf>,
    /// one lock per cache key so concurrent requests for the same image fetch it once
    inflight: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
}

/// FNV-1a: stable across Rust versions (unlike `DefaultHasher`), good enough for cache keys.
fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

impl ThumbnailProxy {
    pub fn new(cache_dir: Option<PathBuf>) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            client,
            cache_dir,
            inflight: Mutex::new(HashMap::new()),
        })
    }

    fn cache_path(&self, source_id: &str, url: &str) -> Option<PathBuf> {
        Some(
            self.cache_dir
                .as_ref()?
                .join(source_id)
                .join(format!("{:016x}", fnv1a(url))),
        )
    }

    async fn read_cache(path: &Path) -> Option<Thumbnail> {
        let data = tokio::fs::read(path).await.ok()?;
        let content_type = tokio::fs::read_to_string(path.with_extension("type")).await.ok()?;
        Some(Thumbnail {
            content_type,
            data: data.into(),
        })
    }

    async fn write_cache(path: &Path, t: &Thumbnail) {
        let write = async {
            tokio::fs::create_dir_all(path.parent().unwrap()).await?;
            // write the image under a temp name first so readers never see partial files
            let tmp = path.with_extension("tmp");
            tokio::fs::write(&tmp, &t.data).await?;
            tokio::fs::write(path.with_extension("type"), &t.content_type).await?;
            tokio::fs::rename(&tmp, path).await
        };
        if let Err(e) = write.await {
            tracing::warn!("failed to cache thumbnail {}: {e}", path.display());
        }
    }

    /// Get a thumbnail, from the cache or the source.
    pub async fn get(
        &self,
        source_id: &str,
        url: &str,
        referer: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<Thumbnail, ThumbError> {
        let parsed = url::Url::parse(url).map_err(|_| ThumbError::BadUrl)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ThumbError::BadUrl);
        }
        let Some(path) = self.cache_path(source_id, url) else {
            return self.fetch(url, referer, user_agent).await;
        };
        if let Some(t) = Self::read_cache(&path).await {
            return Ok(t);
        }

        let lock = self.inflight.lock().await.entry(path.clone()).or_default().clone();
        let _guard = lock.lock().await;
        // another request may have fetched it while we waited
        let result = match Self::read_cache(&path).await {
            Some(t) => Ok(t),
            None => {
                let r = self.fetch(url, referer, user_agent).await;
                if let Ok(t) = &r {
                    Self::write_cache(&path, t).await;
                }
                r
            }
        };
        self.inflight.lock().await.remove(&path);
        result
    }

    async fn fetch(&self, url: &str, referer: Option<&str>, user_agent: Option<&str>) -> Result<Thumbnail, ThumbError> {
        let mut req = self
            .client
            .get(url)
            .header(reqwest::header::USER_AGENT, user_agent.unwrap_or(DEFAULT_USER_AGENT))
            .header(reqwest::header::ACCEPT, "image/avif,image/webp,image/*,*/*;q=0.8");
        if let Some(r) = referer {
            req = req.header(reqwest::header::REFERER, r);
        }
        let mut resp = req.send().await.map_err(|e| ThumbError::Upstream(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(ThumbError::Upstream(format!("HTTP {}", resp.status())));
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or("").trim().to_lowercase())
            .unwrap_or_default();
        // only ever serve images, never arbitrary upstream content
        let content_type = if content_type.starts_with("image/") {
            content_type
        } else {
            match mime_guess::from_path(url).first() {
                Some(m) if m.type_() == mime_guess::mime::IMAGE && content_type.is_empty() => m.to_string(),
                _ => return Err(ThumbError::Upstream(format!("not an image ({content_type})"))),
            }
        };
        if resp.content_length().is_some_and(|l| l as usize > MAX_SIZE) {
            return Err(ThumbError::Upstream("image too large".into()));
        }
        let mut data = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| ThumbError::Upstream(e.to_string()))? {
            data.extend_from_slice(&chunk);
            if data.len() > MAX_SIZE {
                return Err(ThumbError::Upstream("image too large".into()));
            }
        }
        Ok(Thumbnail {
            content_type,
            data: data.into(),
        })
    }

    /// Move the cached thumbnails of a source to a new source id. The cache is
    /// dropped instead if it can't be moved (it is only a cache).
    pub async fn rename_source(&self, old: &str, new: &str) {
        if let Some(dir) = &self.cache_dir {
            let (from, to) = (dir.join(old), dir.join(new));
            let _ = tokio::fs::remove_dir_all(&to).await;
            if tokio::fs::metadata(&from).await.is_ok() && tokio::fs::rename(&from, &to).await.is_err() {
                let _ = tokio::fs::remove_dir_all(&from).await;
            }
        }
    }

    /// Drop all cached thumbnails of a source.
    pub async fn clear_source(&self, source_id: &str) {
        if let Some(dir) = &self.cache_dir {
            let _ = tokio::fs::remove_dir_all(dir.join(source_id)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;

    #[tokio::test]
    async fn proxies_and_caches_images_only() {
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        let app = axum::Router::new()
            .route(
                "/img.png",
                get(move |headers: axum::http::HeaderMap| {
                    let h = h.clone();
                    async move {
                        h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        assert_eq!(headers.get("referer").unwrap(), "https://site/video/1");
                        ([("content-type", "image/png")], vec![1u8, 2, 3])
                    }
                }),
            )
            .route("/page", get(|| async { axum::response::Html("<html>secret</html>") }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = std::env::temp_dir().join(format!("vd-thumbs-{}", fnv1a(&base)));
        let proxy = ThumbnailProxy::new(Some(dir.clone())).unwrap();
        let url = format!("{base}/img.png");
        for _ in 0..3 {
            let t = proxy
                .get("src", &url, Some("https://site/video/1"), None)
                .await
                .unwrap();
            assert_eq!(t.content_type, "image/png");
            assert_eq!(&t.data[..], &[1, 2, 3]);
        }
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "served from cache");

        assert!(proxy.get("src", &format!("{base}/page"), None, None).await.is_err());
        assert!(matches!(
            proxy.get("src", "file:///etc/passwd", None, None).await,
            Err(ThumbError::BadUrl)
        ));

        proxy.clear_source("src").await;
        assert!(!dir.join("src").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
