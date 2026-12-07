-- Review / download workflow state of a video:
--   new        not reviewed yet
--   scheduled  selected for download
--   dismissed  hidden by the user (still cataloged, so crawls treat it as known)
ALTER TABLE videos ADD COLUMN status TEXT NOT NULL DEFAULT 'new';
ALTER TABLE videos ADD COLUMN status_changed_at TEXT;

CREATE INDEX IF NOT EXISTS idx_videos_status ON videos (status, ignored);
