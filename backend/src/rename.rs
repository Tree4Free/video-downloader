//! Renaming a source: moves everything that is keyed by the source id to the
//! new id, so the source keeps its settings, videos, run history, cookies,
//! thumbnails and downloaded files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use crate::crawler::{CrawlError, Crawler};
use crate::db::{self, Db};
use crate::downloads::Downloader;
use crate::registry::{Registry, valid_id};
use crate::thumbs::ThumbnailProxy;

#[derive(Debug, thiserror::Error)]
pub enum RenameError {
    #[error("{0}")]
    Invalid(String),
    #[error("source `{0}` not found")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Failed(String),
}

impl From<sqlx::Error> for RenameError {
    fn from(e: sqlx::Error) -> Self {
        Self::Failed(format!("database error: {e}"))
    }
}

#[derive(Debug, Default, Serialize)]
pub struct RenameResult {
    pub id: String,
    /// the download folder that was moved, if there was one
    pub moved_download_dir: Option<String>,
    /// number of downloaded files whose stored path was updated
    pub moved_files: usize,
}

pub struct Services<'a> {
    pub db: &'a Db,
    pub registry: &'a Arc<Registry>,
    pub crawler: &'a Crawler,
    pub downloader: &'a Downloader,
    pub thumbs: Option<&'a ThumbnailProxy>,
}

/// File system moves done so far, undone in reverse order if a later step fails.
#[derive(Default)]
struct Moves(Vec<(PathBuf, PathBuf)>);

impl Moves {
    fn rename(&mut self, from: &Path, to: &Path, what: &str) -> Result<(), RenameError> {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| RenameError::Failed(format!("cannot move the {what}: {e}")))?;
        }
        std::fs::rename(from, to).map_err(|e| RenameError::Failed(format!("cannot move the {what}: {e}")))?;
        self.0.push((from.to_path_buf(), to.to_path_buf()));
        Ok(())
    }

    fn undo(self) {
        for (from, to) in self.0.into_iter().rev() {
            if let Err(e) = std::fs::rename(&to, &from) {
                tracing::error!("could not undo moving {} to {}: {e}", from.display(), to.display());
            }
        }
    }
}

/// Renames the source `old` to `new`. Refuses while a crawl or a download of
/// the source is running, and when something already uses the new id.
pub async fn rename_source(s: &Services<'_>, old: &str, new: &str) -> Result<RenameResult, RenameError> {
    let new = new.trim();
    if !valid_id(new) || new == "reload" {
        return Err(RenameError::Invalid(
            "invalid source id (use lowercase letters, digits, - and _)".into(),
        ));
    }
    if new == old {
        return Err(RenameError::Invalid("the new id is the same as the current one".into()));
    }
    if s.registry.get(old).is_none() && db::get_source(s.db, old).await?.is_none() {
        return Err(RenameError::NotFound(old.to_string()));
    }
    if s.registry.get(new).is_some() || s.registry.dir.join(new).exists() {
        return Err(RenameError::Conflict(format!("a source `{new}` already exists")));
    }

    let _crawls = s.crawler.lock_sources(&[old, new]).map_err(|e| match e {
        CrawlError::Busy(id) => RenameError::Conflict(format!(
            "source `{id}` has a running job, wait for it to finish or cancel it"
        )),
        e => RenameError::Failed(e.to_string()),
    })?;
    let _queue = s.downloader.hold_queue().await;
    if s.downloader.is_downloading(old).await? {
        return Err(RenameError::Conflict(
            "a video of this source is being downloaded, wait for it to finish or cancel it".into(),
        ));
    }

    // Work out the moves before changing anything.
    let cookies = (s.downloader.cookies_path(old), s.downloader.cookies_path(new));
    let download_dir = s.downloader.download_dir();
    let (dl_from, dl_to) = (download_dir.join(old), download_dir.join(new));
    let settings = db::get_app_settings(s.db).await?;
    let file_paths = s.downloader.file_paths(old).await?;
    let files_in_folder = file_paths.iter().any(|p| Path::new(p).starts_with(&dl_from));
    let uses_folder = settings.download_output_template.trim().starts_with("{source}/") || files_in_folder;
    let move_downloads = uses_folder && dl_from.is_dir();
    if move_downloads && dl_to.exists() {
        return Err(RenameError::Conflict(format!(
            "the download folder `{}` already exists",
            dl_to.display()
        )));
    }
    if let (Some(_), Some(to)) = &cookies
        && to.exists()
    {
        return Err(RenameError::Conflict(format!("cookies for `{new}` already exist")));
    }

    let mut moves = Moves::default();
    let fs_result = (|| {
        let (from, to) = (s.registry.dir.join(old), s.registry.dir.join(new));
        if from.exists() {
            moves.rename(&from, &to, "source folder")?;
        }
        if let (Some(from), Some(to)) = &cookies
            && from.exists()
        {
            moves.rename(from, to, "cookies file")?;
        }
        if move_downloads {
            moves.rename(&dl_from, &dl_to, "download folder")?;
        }
        Ok::<_, RenameError>(())
    })();
    if let Err(e) = fs_result {
        moves.undo();
        return Err(e);
    }

    // the script folder is in place: load it under the new id
    renamed(s.registry, old, new).await;

    let new_paths: Vec<(String, String)> = if move_downloads {
        file_paths
            .iter()
            .filter_map(|p| {
                let rest = Path::new(p).strip_prefix(&dl_from).ok()?;
                Some((p.clone(), dl_to.join(rest).to_string_lossy().into_owned()))
            })
            .collect()
    } else {
        Vec::new()
    };
    if let Err(e) = db::rename_source(s.db, old, new, &new_paths).await {
        moves.undo();
        renamed(s.registry, new, old).await;
        return Err(RenameError::Failed(e));
    }
    if let Some(t) = s.thumbs {
        t.rename_source(old, new).await;
    }
    tracing::info!(old, new, files = new_paths.len(), "renamed source");
    Ok(RenameResult {
        id: new.to_string(),
        moved_download_dir: move_downloads.then(|| dl_to.to_string_lossy().into_owned()),
        moved_files: new_paths.len(),
    })
}

async fn renamed(registry: &Arc<Registry>, old: &str, new: &str) {
    let (registry, old, new) = (registry.clone(), old.to_string(), new.to_string());
    if let Err(e) = tokio::task::spawn_blocking(move || registry.renamed(&old, &new)).await {
        tracing::error!("reloading the renamed source failed: {e}");
    }
}
