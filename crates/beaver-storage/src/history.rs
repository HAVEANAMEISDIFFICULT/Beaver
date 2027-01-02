use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};

use crate::db::{Database, StorageError};

#[derive(Debug, Clone, PartialEq)]
pub struct LocalPlayHistory {
    pub server_id: String,
    pub item_id: String,
    pub series_id: Option<String>,
    pub title: String,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub updated_at: String,
}

#[derive(Clone)]
pub struct HistoryStore {
    db: Database,
}

impl HistoryStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub fn upsert_progress(
        &self,
        server_id: &str,
        item_id: &str,
        series_id: Option<&str>,
        title: &str,
        position_sec: f64,
        duration_sec: f64,
    ) -> Result<(), StorageError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO play_history (server_id, item_id, series_id, title, position_sec, duration_sec, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(server_id, item_id) DO UPDATE SET
                    series_id = COALESCE(excluded.series_id, play_history.series_id),
                    title = excluded.title,
                    position_sec = excluded.position_sec,
                    duration_sec = excluded.duration_sec,
                    updated_at = excluded.updated_at",
                params![server_id, item_id, series_id, title, position_sec, duration_sec, now],
            )?;
            Ok(())
        })
    }

    pub fn get_progress(&self, server_id: &str, item_id: &str) -> Result<Option<f64>, StorageError> {
        self.db.with_conn(|conn| {
            let res = conn
                .query_row(
                    "SELECT position_sec FROM play_history WHERE server_id = ?1 AND item_id = ?2",
                    params![server_id, item_id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(res)
        })
    }

    pub fn list_recent(&self, limit: usize) -> Result<Vec<LocalPlayHistory>, StorageError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT server_id, item_id, series_id, title, position_sec, duration_sec, updated_at
                 FROM play_history ORDER BY updated_at DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map([limit as i64], |row| {
                Ok(LocalPlayHistory {
                    server_id: row.get(0)?,
                    item_id: row.get(1)?,
                    series_id: row.get(2)?,
                    title: row.get(3)?,
                    position_sec: row.get(4)?,
                    duration_sec: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    /// 按服务器查询最近观看历史（按 `updated_at` 倒序）
    pub fn list_recent_for_server(
        &self,
        server_id: &str,
        limit: usize,
    ) -> Result<Vec<LocalPlayHistory>, StorageError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT server_id, item_id, series_id, title, position_sec, duration_sec, updated_at
                 FROM play_history WHERE server_id = ?1 ORDER BY updated_at DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![server_id, limit as i64], |row| {
                Ok(LocalPlayHistory {
                    server_id: row.get(0)?,
                    item_id: row.get(1)?,
                    series_id: row.get(2)?,
                    title: row.get(3)?,
                    position_sec: row.get(4)?,
                    duration_sec: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    /// 汇总每个条目的最近观看时间戳 `(server_id, item_id)` -> RFC3339（同时关联其所属 `series_id`）
    pub fn last_watched_by_item(&self) -> Result<HashMap<(String, String), String>, StorageError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT server_id, item_id, series_id, updated_at FROM play_history",
            )?;
            let rows = stmt.query_map([], |row| {
                let sid: String = row.get(0)?;
                let iid: String = row.get(1)?;
                let series_id: Option<String> = row.get(2)?;
                let ts: String = row.get(3)?;
                Ok((sid, iid, series_id, ts))
            })?;
            let mut map: HashMap<(String, String), String> = HashMap::new();
            let mut update_max = |key: (String, String), ts: &str| {
                match map.get_mut(&key) {
                    Some(cur) if ts > cur.as_str() => *cur = ts.to_string(),
                    Some(_) => {}
                    None => {
                        map.insert(key, ts.to_string());
                    }
                }
            };
            for r in rows {
                let (sid, iid, series_id, ts) = r?;
                update_max((sid.clone(), iid), &ts);
                if let Some(ser_id) = series_id.filter(|s| !s.trim().is_empty()) {
                    update_max((sid, ser_id), &ts);
                }
            }
            Ok(map)
        })
    }

    /// 汇总每台服务器的最近观看时间戳（RFC3339）
    pub fn last_watched_by_server(&self) -> Result<HashMap<String, String>, StorageError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT server_id, MAX(updated_at) FROM play_history GROUP BY server_id",
            )?;
            let rows = stmt.query_map([], |row| {
                let sid: String = row.get(0)?;
                let ts: String = row.get(1)?;
                Ok((sid, ts))
            })?;
            let mut map = HashMap::new();
            for r in rows {
                let (sid, ts) = r?;
                map.insert(sid, ts);
            }
            Ok(map)
        })
    }
}
