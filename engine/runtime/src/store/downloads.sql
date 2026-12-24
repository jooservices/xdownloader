CREATE TABLE core_download(id TEXT PRIMARY KEY, owner TEXT, by_whom TEXT, group_id TEXT, name TEXT, site TEXT, target_json TEXT, request_json TEXT, desired TEXT, state TEXT, hold TEXT, paused_by TEXT, done INTEGER, size INTEGER, queue TEXT, priority INTEGER, plan_json TEXT, failure_json TEXT, revision INTEGER, added_at INTEGER);
CREATE INDEX core_download_page ON core_download(added_at DESC, id);
CREATE INDEX core_download_state ON core_download(state, added_at DESC);
CREATE TABLE core_mark(download_id TEXT PRIMARY KEY REFERENCES core_download(id) ON DELETE CASCADE, json TEXT);
