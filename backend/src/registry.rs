//! Discovers, compiles and hot-reloads source scripts from the sources directory.
//!
//! Layout: `<sources_dir>/<id>/source.rn` plus optional assets in the same
//! directory (`config.schema.json`, `config.uischema.json`, icons, selector
//! files, ...).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use crate::script::{self, Engine, LoadedScript};

pub struct SourceEntry {
    pub id: String,
    pub dir: PathBuf,
    pub script_path: PathBuf,
    pub fingerprint: SystemTime,
    pub loaded: Result<Arc<LoadedScript>, String>,
}

pub struct Registry {
    pub engine: Arc<Engine>,
    pub dir: PathBuf,
    entries: RwLock<BTreeMap<String, Arc<SourceEntry>>>,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Latest modification time of the files directly inside `dir`.
fn fingerprint(dir: &Path) -> SystemTime {
    let mut latest = SystemTime::UNIX_EPOCH;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                latest = latest.max(m);
            }
        }
    }
    latest
}

impl Registry {
    pub fn new(engine: Arc<Engine>, dir: PathBuf) -> Self {
        Self {
            engine,
            dir,
            entries: RwLock::new(BTreeMap::new()),
        }
    }

    pub fn list(&self) -> Vec<Arc<SourceEntry>> {
        self.entries.read().unwrap().values().cloned().collect()
    }

    pub fn get(&self, id: &str) -> Option<Arc<SourceEntry>> {
        self.entries.read().unwrap().get(id).cloned()
    }

    fn load_entry(&self, id: &str, dir: &Path) -> Option<SourceEntry> {
        let script_path = script::script_file_in(dir)?;
        let fp = fingerprint(dir);
        let loaded = script::load_script(&self.engine, id, dir, &script_path).map(Arc::new);
        match &loaded {
            Ok(l) => tracing::info!("loaded source `{id}` ({} v{})", l.meta.name, l.meta.version),
            Err(e) => tracing::warn!("failed to load source `{id}`: {e}"),
        }
        Some(SourceEntry {
            id: id.to_string(),
            dir: dir.to_path_buf(),
            script_path,
            fingerprint: fp,
            loaded,
        })
    }

    /// Rescan the sources directory. Unchanged sources are kept, changed ones
    /// recompiled, removed ones dropped. Blocking.
    pub fn reload_all(&self, force: bool) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let mut found = BTreeMap::new();
        for e in std::fs::read_dir(&self.dir)?.flatten() {
            let path = e.path();
            if !path.is_dir() {
                continue;
            }
            let id = e.file_name().to_string_lossy().into_owned();
            if !valid_id(&id) {
                if !id.starts_with('.') {
                    tracing::warn!(
                        "ignoring source directory with invalid id `{id}` (use lowercase letters, digits, - and _)"
                    );
                }
                continue;
            }
            if let Some(existing) = self.get(&id)
                && !force
                && existing.fingerprint == fingerprint(&path)
                && existing.script_path.exists()
            {
                found.insert(id, existing);
                continue;
            }
            if let Some(entry) = self.load_entry(&id, &path) {
                found.insert(id, Arc::new(entry));
            }
        }
        *self.entries.write().unwrap() = found;
        Ok(())
    }

    /// Reload a single source if its files changed (hot reload). Blocking.
    pub fn refresh(&self, id: &str) -> Option<Arc<SourceEntry>> {
        let dir = self.dir.join(id);
        let current = self.get(id);
        if let Some(c) = &current
            && c.fingerprint == fingerprint(&dir)
            && c.script_path.exists()
        {
            return current;
        }
        self.reload(id)
    }

    /// Reload a single source from disk, changed or not. Blocking.
    fn reload(&self, id: &str) -> Option<Arc<SourceEntry>> {
        let dir = self.dir.join(id);
        match self.load_entry(id, &dir) {
            Some(e) => {
                let e = Arc::new(e);
                self.entries.write().unwrap().insert(id.to_string(), e.clone());
                Some(e)
            }
            None => {
                self.entries.write().unwrap().remove(id);
                None
            }
        }
    }

    /// Check that script text compiles and exports `fetch`.
    pub fn validate_script(&self, content: &str) -> Result<(), String> {
        let compiled = self.engine.compile_str("source.rn", content)?;
        let vm = self.engine.vm(&compiled);
        if !vm.has_function("fetch") {
            return Err("script does not export `pub fn fetch(ctx)`".into());
        }
        Ok(())
    }

    /// Write (create or replace) the script of a source and load it. Blocking.
    pub fn write_script(&self, id: &str, content: &str) -> Result<Arc<SourceEntry>, String> {
        if !valid_id(id) {
            return Err("invalid source id (use lowercase letters, digits, - and _)".into());
        }
        self.validate_script(content)?;
        let dir = self.dir.join(id);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = script::script_file_in(&dir).unwrap_or_else(|| dir.join("source.rn"));
        std::fs::write(&path, content).map_err(|e| e.to_string())?;
        self.refresh(id).ok_or_else(|| "source could not be loaded".to_string())
    }

    /// Directory of an existing source and the path of one of its schema files.
    fn schema_path(&self, id: &str, name: &str) -> Result<PathBuf, String> {
        if !script::SCHEMA_FILES.contains(&name) {
            return Err(format!(
                "`{name}` is not a schema file (expected {})",
                script::SCHEMA_FILES.join(" or ")
            ));
        }
        let entry = self.get(id).ok_or("source script not found")?;
        Ok(entry.dir.join(name))
    }

    /// Raw content of a schema file, `None` if the source does not have it. Blocking.
    pub fn read_schema(&self, id: &str, name: &str) -> Result<Option<String>, String> {
        match std::fs::read(self.schema_path(id, name)?) {
            Ok(b) => Ok(Some(String::from_utf8_lossy(&b).into_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {name}: {e}")),
        }
    }

    /// Write (create or replace) a schema file of a source and reload it. Blocking.
    pub fn write_schema(&self, id: &str, name: &str, content: &str) -> Result<Arc<SourceEntry>, String> {
        let path = self.schema_path(id, name)?;
        let json: serde_json::Value =
            serde_json::from_str(content).map_err(|e| format!("invalid JSON in {name}: {e}"))?;
        if !json.is_object() {
            return Err(format!("{name} must contain a JSON object"));
        }
        std::fs::write(&path, content).map_err(|e| format!("cannot write {name}: {e}"))?;
        self.reload(id).ok_or_else(|| "source could not be loaded".to_string())
    }

    /// Delete a schema file of a source, so that the schema declared by the
    /// script's `meta()` applies again, and reload it. Blocking.
    pub fn remove_schema(&self, id: &str, name: &str) -> Result<Arc<SourceEntry>, String> {
        match std::fs::remove_file(self.schema_path(id, name)?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("cannot delete {name}: {e}")),
            _ => {}
        }
        // always reload: a deleted file does not show up in the fingerprint
        self.reload(id).ok_or_else(|| "source could not be loaded".to_string())
    }

    /// Install a source from a zip archive. The archive may contain the files
    /// directly or inside a single top level directory. Blocking.
    pub fn install_zip(&self, id: &str, data: &[u8]) -> Result<Arc<SourceEntry>, String> {
        if !valid_id(id) {
            return Err("invalid source id (use lowercase letters, digits, - and _)".into());
        }
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|e| format!("invalid zip: {e}"))?;
        let mut files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
        let mut total = 0usize;
        for i in 0..archive.len() {
            let mut f = archive.by_index(i).map_err(|e| e.to_string())?;
            if f.is_dir() {
                continue;
            }
            let Some(name) = f.enclosed_name() else {
                return Err(format!("unsafe path in zip: {:?}", f.name()));
            };
            let mut buf = Vec::new();
            f.by_ref()
                .take(64 * 1024 * 1024)
                .read_to_end(&mut buf)
                .map_err(|e| e.to_string())?;
            total += buf.len();
            if total > 256 * 1024 * 1024 {
                return Err("zip content too large".into());
            }
            files.push((name, buf));
        }
        // strip a common top level directory
        let first_components: std::collections::HashSet<_> = files
            .iter()
            .filter_map(|(p, _)| p.components().next().map(|c| c.as_os_str().to_owned()))
            .collect();
        let strip = files.iter().all(|(p, _)| p.components().count() > 1) && first_components.len() == 1;
        let files: Vec<(PathBuf, Vec<u8>)> = files
            .into_iter()
            .map(|(p, b)| {
                if strip {
                    (p.components().skip(1).collect(), b)
                } else {
                    (p, b)
                }
            })
            .filter(|(p, _)| !p.as_os_str().is_empty())
            .collect();
        let script = files
            .iter()
            .find(|(p, _)| p == Path::new("source.rn") || p == Path::new("main.rn"))
            .ok_or("zip must contain source.rn at its root")?;
        self.validate_script(&String::from_utf8_lossy(&script.1))?;

        let dir = self.dir.join(id);
        let tmp = self.dir.join(format!(".{id}.installing"));
        let _ = std::fs::remove_dir_all(&tmp);
        for (p, b) in &files {
            let target = tmp.join(p);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&target, b).map_err(|e| e.to_string())?;
        }
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&tmp, &dir).map_err(|e| e.to_string())?;
        self.refresh(id).ok_or_else(|| "source could not be loaded".to_string())
    }

    /// Re-register a source whose directory was moved from `old` to `new`. Blocking.
    pub fn renamed(&self, old: &str, new: &str) {
        self.entries.write().unwrap().remove(old);
        self.refresh(new);
    }

    /// Delete the source directory. Blocking.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err("invalid source id".into());
        }
        let dir = self.dir.join(id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        self.entries.write().unwrap().remove(id);
        Ok(())
    }
}
