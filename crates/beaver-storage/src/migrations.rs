use rusqlite::Connection;

use crate::db::StorageError;

const V1_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS servers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    user_id TEXT NOT NULL DEFAULT '',
    username TEXT NOT NULL DEFAULT '',
    encrypted_token BLOB NOT NULL,
    proxy_mode TEXT NOT NULL DEFAULT 'system',
    custom_proxy_url TEXT,
    sort_order INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS server_routes (
    id TEXT PRIMARY KEY,
    server_id TEXT NOT NULL,
    label TEXT NOT NULL,
    base_url TEXT NOT NULL,
    priority INTEGER NOT NULL DEFAULT 0,
    last_latency_ms INTEGER,
    is_active INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (server_id) REFERENCES servers(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_server_routes_server_id ON server_routes(server_id);

CREATE TABLE IF NOT EXISTS play_history (
    server_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    series_id TEXT,
    title TEXT NOT NULL,
    position_sec REAL NOT NULL DEFAULT 0,
    duration_sec REAL NOT NULL DEFAULT 0,
    audio_track_idx INTEGER,
    sub_track_idx INTEGER,
    secondary_sub_idx INTEGER,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (server_id, item_id)
);

CREATE TABLE IF NOT EXISTS skip_rules (
    server_id TEXT NOT NULL,
    series_id TEXT NOT NULL,
    intro_start_ms INTEGER NOT NULL DEFAULT 0,
    intro_end_ms INTEGER NOT NULL DEFAULT 0,
    outro_duration_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (server_id, series_id),
    FOREIGN KEY (server_id) REFERENCES servers(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS danmaku_bindings (
    server_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    provider_key TEXT NOT NULL,
    remote_episode_id TEXT NOT NULL,
    offset_ms INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (server_id, item_id)
);

CREATE TABLE IF NOT EXISTS danmaku_filters (
    id TEXT PRIMARY KEY,
    pattern TEXT NOT NULL,
    match_type TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS sync_accounts (
    provider TEXT PRIMARY KEY,
    encrypted_oauth BLOB NOT NULL,
    auto_scrobble INTEGER NOT NULL DEFAULT 1,
    last_sync_at TEXT
);

CREATE TABLE IF NOT EXISTS sync_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    provider TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    retry_count INTEGER NOT NULL DEFAULT 0,
    next_retry_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

pub fn run_migrations(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(V1_SCHEMA)?;

    let v1_applied: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 1)",
            [],
            |row| row.get(0),
        )?;
    if !v1_applied {
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
            [now],
        )?;
    }
    Ok(())
}
