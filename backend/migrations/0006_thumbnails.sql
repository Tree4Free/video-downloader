-- All thumbnails of a video as a JSON array of URLs, main thumbnail first.
-- `thumbnail_url` stays the main thumbnail (the first entry).
ALTER TABLE videos ADD COLUMN thumbnails TEXT NOT NULL DEFAULT '[]';

UPDATE videos SET thumbnails = json_array(thumbnail_url) WHERE thumbnail_url IS NOT NULL;
