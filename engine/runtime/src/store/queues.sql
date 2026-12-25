CREATE TABLE core_queue(id TEXT PRIMARY KEY, name TEXT, files_at_once INTEGER, per_site INTEGER, bytes_per_sec INTEGER, paused INTEGER, position INTEGER, revision INTEGER);
CREATE TABLE core_queue_place(download_id TEXT PRIMARY KEY, queue TEXT, place INTEGER);
INSERT INTO core_queue(id, name, files_at_once, per_site, bytes_per_sec, paused, position, revision) VALUES ('main', 'Main', 3, NULL, NULL, 0, 0, 1);
