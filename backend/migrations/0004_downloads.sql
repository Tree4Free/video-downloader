-- Download jobs: one per video that was scheduled for download.
--   queued       waiting for a free worker slot (or for its retry time)
--   downloading  yt-dlp is running
--   done         file written to the download directory
--   failed       gave up after the configured number of attempts, or cancelled
CREATE TABLE IF NOT EXISTS downloads (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    video_id         INTEGER NOT NULL UNIQUE REFERENCES videos (id) ON DELETE CASCADE,
    status           TEXT NOT NULL DEFAULT 'queued',
    attempts         INTEGER NOT NULL DEFAULT 0,
    next_attempt_at  TEXT,
    downloaded_bytes INTEGER,
    total_bytes      INTEGER,
    speed            REAL,
    eta_seconds      INTEGER,
    file_path        TEXT,
    error            TEXT,
    log              TEXT NOT NULL DEFAULT '',
    created_at       TEXT NOT NULL,
    started_at       TEXT,
    finished_at      TEXT,
    updated_at       TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_downloads_status ON downloads (status, next_attempt_at);
