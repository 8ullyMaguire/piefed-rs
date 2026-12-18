-- v1.9.8 parity: remote image cache purge (`purge_remote_image_cache`).
-- Upstream File.source_url distinguishes remote-sourced images from local
-- uploads; clearing file_path/thumbnail_path on remote rows lets them fall back
-- to the remote URL and makes the local cache file unreferenced. This port's
-- stored path column is `path` (the `file_path` equivalent).
ALTER TABLE file ADD COLUMN IF NOT EXISTS source_url TEXT;
CREATE INDEX IF NOT EXISTS idx_file_source_url ON file (source_url);
