-- Recommendations made by the source script's `recommend(video, ctx)` hook.
--   recommended       1 when the script recommends the video
--   recommend_group   optional key the recommended videos are grouped by (e.g. the uploader)
--   recommend_reason  optional text shown on the video card
ALTER TABLE videos ADD COLUMN recommended INTEGER NOT NULL DEFAULT 0;
ALTER TABLE videos ADD COLUMN recommend_group TEXT;
ALTER TABLE videos ADD COLUMN recommend_reason TEXT;

CREATE INDEX IF NOT EXISTS idx_videos_recommended ON videos (recommended, status, ignored);
