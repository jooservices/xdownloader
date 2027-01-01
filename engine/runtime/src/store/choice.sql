CREATE TABLE core_choice(download_id TEXT NOT NULL REFERENCES core_download(id) ON DELETE CASCADE, path TEXT NOT NULL, PRIMARY KEY(download_id, path));
