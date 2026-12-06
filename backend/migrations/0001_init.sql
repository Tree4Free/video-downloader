CREATE TABLE IF NOT EXISTS sources (
    id              TEXT PRIMARY KEY,
    enabled         INTEGER NOT NULL DEFAULT 1,
    -- script configuration (validated against the script's config schema)
    config          TEXT NOT NULL DEFAULT '{}',
    -- app level crawl settings (schedule, thresholds, ...)
    settings        TEXT NOT NULL DEFAULT '{}',
    -- opaque state the script returned on its last call (persisted between runs)
    state           TEXT,
    -- cursor to continue paging from ("fetch next page" / backfill crawls)
    resume_cursor   TEXT,
    last_run_at     TEXT,
    last_auto_run_at TEXT,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS videos (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id        TEXT NOT NULL,
    external_id      TEXT NOT NULL,
    url              TEXT NOT NULL,
    title            TEXT NOT NULL DEFAULT '',
    description      TEXT,
    thumbnail_url    TEXT,
    duration_seconds INTEGER,
    published_at     TEXT,
    author           TEXT,
    tags             TEXT NOT NULL DEFAULT '[]',
    extra            TEXT NOT NULL DEFAULT '{}',
    ignored          INTEGER NOT NULL DEFAULT 0,
    -- 'script' when the script/filter ignored it, 'manual' when a user did
    ignore_origin    TEXT,
    ignore_reason    TEXT,
    first_seen_at    TEXT NOT NULL,
    last_seen_at     TEXT NOT NULL,
    first_run_id     INTEGER,
    UNIQUE (source_id, external_id)
);

CREATE INDEX IF NOT EXISTS idx_videos_source_published ON videos (source_id, ignored, published_at DESC);
CREATE INDEX IF NOT EXISTS idx_videos_published ON videos (ignored, published_at DESC);
CREATE INDEX IF NOT EXISTS idx_videos_first_seen ON videos (ignored, first_seen_at DESC);

CREATE TABLE IF NOT EXISTS runs (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id       TEXT NOT NULL,
    mode            TEXT NOT NULL,       -- manual | update | backfill
    trigger         TEXT NOT NULL,       -- user | schedule
    status          TEXT NOT NULL,       -- running | success | error | cancelled
    started_at      TEXT NOT NULL,
    finished_at     TEXT,
    pages           INTEGER NOT NULL DEFAULT 0,
    videos_seen     INTEGER NOT NULL DEFAULT 0,
    videos_new      INTEGER NOT NULL DEFAULT 0,
    videos_ignored  INTEGER NOT NULL DEFAULT 0,
    newest_published_at TEXT,
    stop_reason     TEXT,
    error           TEXT,
    log             TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_runs_source ON runs (source_id, id DESC);
