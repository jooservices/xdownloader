ALTER TABLE core_download ADD COLUMN normal_link TEXT NOT NULL DEFAULT '';
CREATE INDEX core_download_normal_link ON core_download(normal_link, added_at DESC, id DESC);
