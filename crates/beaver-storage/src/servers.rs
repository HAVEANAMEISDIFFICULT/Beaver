use beaver_core::{ProviderKind, ProxyMode, ServerConfig, ServerRoute};
use beaver_win32::{dpapi_protect, dpapi_unprotect};
use rusqlite::params;

use crate::db::{Database, StorageError};

/// 服务器与多线路持久化仓库（Token 自动经过 Windows DPAPI 加密落盘）
#[derive(Clone)]
pub struct ServerStore {
    db: Database,
}

impl ServerStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub fn list_servers(&self) -> Result<Vec<ServerConfig>, StorageError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, kind, user_id, username, encrypted_token, proxy_mode, custom_proxy_url, sort_order, enabled
                 FROM servers ORDER BY sort_order ASC, name ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                let id: String = row.get(0)?;
                let name: String = row.get(1)?;
                let kind_str: String = row.get(2)?;
                let user_id: String = row.get(3)?;
                let username: String = row.get(4)?;
                let enc_token: Vec<u8> = row.get(5)?;
                let proxy_str: String = row.get(6)?;
                let custom_proxy_url: Option<String> = row.get(7)?;
                let sort_order: i32 = row.get(8)?;
                let enabled: bool = row.get(9)?;
                Ok((
                    id,
                    name,
                    kind_str,
                    user_id,
                    username,
                    enc_token,
                    proxy_str,
                    custom_proxy_url,
                    sort_order,
                    enabled,
                ))
            })?;

            let mut servers = Vec::new();
            for row in rows {
                let (
                    id,
                    name,
                    kind_str,
                    user_id,
                    username,
                    enc_token,
                    proxy_str,
                    custom_proxy_url,
                    sort_order,
                    enabled,
                ) = row?;

                let token_bytes = if enc_token.is_empty() {
                    Vec::new()
                } else {
                    dpapi_unprotect(&enc_token)?
                };
                let access_token = String::from_utf8_lossy(&token_bytes).into_owned();
                let routes = query_routes_for_server(conn, &id)?;

                servers.push(ServerConfig {
                    id,
                    name,
                    kind: ProviderKind::from_str_lossy(&kind_str),
                    user_id,
                    username,
                    access_token,
                    proxy_mode: ProxyMode::from_str_lossy(&proxy_str),
                    custom_proxy_url,
                    sort_order,
                    enabled,
                    routes,
                });
            }
            Ok(servers)
        })
    }

    pub fn get_server(&self, server_id: &str) -> Result<Option<ServerConfig>, StorageError> {
        let all = self.list_servers()?;
        Ok(all.into_iter().find(|s| s.id == server_id))
    }

    pub fn upsert_server(&self, server: &ServerConfig) -> Result<(), StorageError> {
        let encrypted_token = dpapi_protect(server.access_token.as_bytes())?;
        let now = chrono::Utc::now().to_rfc3339();

        self.db.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO servers (id, name, kind, user_id, username, encrypted_token, proxy_mode, custom_proxy_url, sort_order, enabled, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    kind = excluded.kind,
                    user_id = excluded.user_id,
                    username = excluded.username,
                    encrypted_token = excluded.encrypted_token,
                    proxy_mode = excluded.proxy_mode,
                    custom_proxy_url = excluded.custom_proxy_url,
                    sort_order = excluded.sort_order,
                    enabled = excluded.enabled,
                    updated_at = excluded.updated_at",
                params![
                    server.id,
                    server.name,
                    server.kind.as_str(),
                    server.user_id,
                    server.username,
                    encrypted_token,
                    server.proxy_mode.as_str(),
                    server.custom_proxy_url,
                    server.sort_order,
                    server.enabled,
                    now,
                ],
            )?;

            for route in &server.routes {
                tx.execute(
                    "INSERT INTO server_routes (id, server_id, label, base_url, priority, last_latency_ms, is_active)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(id) DO UPDATE SET
                        label = excluded.label,
                        base_url = excluded.base_url,
                        priority = excluded.priority,
                        last_latency_ms = excluded.last_latency_ms,
                        is_active = excluded.is_active",
                    params![
                        route.id,
                        server.id,
                        route.label,
                        ServerConfig::normalize_base_url(&route.base_url),
                        route.priority,
                        route.last_latency_ms.map(|v| v as i64),
                        route.is_active,
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn delete_server(&self, server_id: &str) -> Result<(), StorageError> {
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM servers WHERE id = ?1", [server_id])?;
            Ok(())
        })
    }

    /// 修改服务器显示名称/备注
    pub fn rename_server(&self, server_id: &str, new_name: &str) -> Result<(), StorageError> {
        let now = chrono::Utc::now().to_rfc3339();
        let trimmed = new_name.trim();
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE servers SET name = ?1, updated_at = ?2 WHERE id = ?3",
                params![trimmed, now, server_id],
            )?;
            Ok(())
        })
    }

    /// 启用或停用指定媒体服务器
    pub fn set_server_enabled(&self, server_id: &str, enabled: bool) -> Result<(), StorageError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE servers SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
                params![enabled, now, server_id],
            )?;
            Ok(())
        })
    }

    /// 在线更新指定媒体服务器的代理策略与自定义代理地址
    pub fn update_server_proxy(
        &self,
        server_id: &str,
        proxy_mode: ProxyMode,
        custom_proxy_url: Option<String>,
    ) -> Result<(), StorageError> {
        let now = chrono::Utc::now().to_rfc3339();
        let cleaned = custom_proxy_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE servers SET proxy_mode = ?1, custom_proxy_url = ?2, updated_at = ?3 WHERE id = ?4",
                params![proxy_mode.as_str(), cleaned, now, server_id],
            )?;
            Ok(())
        })
    }

    pub fn upsert_route(&self, route: &ServerRoute) -> Result<(), StorageError> {
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO server_routes (id, server_id, label, base_url, priority, last_latency_ms, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                    label = excluded.label,
                    base_url = excluded.base_url,
                    priority = excluded.priority,
                    last_latency_ms = excluded.last_latency_ms,
                    is_active = excluded.is_active",
                params![
                    route.id,
                    route.server_id,
                    route.label,
                    ServerConfig::normalize_base_url(&route.base_url),
                    route.priority,
                    route.last_latency_ms.map(|v| v as i64),
                    route.is_active,
                ],
            )?;
            Ok(())
        })
    }

    pub fn delete_route(&self, route_id: &str) -> Result<(), StorageError> {
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM server_routes WHERE id = ?1", [route_id])?;
            Ok(())
        })
    }

    pub fn set_active_route(&self, server_id: &str, route_id: &str) -> Result<(), StorageError> {
        self.db.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE server_routes SET is_active = 0 WHERE server_id = ?1",
                [server_id],
            )?;
            tx.execute(
                "UPDATE server_routes SET is_active = 1 WHERE server_id = ?1 AND id = ?2",
                params![server_id, route_id],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn update_route_latency(
        &self,
        route_id: &str,
        latency_ms: Option<u32>,
    ) -> Result<(), StorageError> {
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE server_routes SET last_latency_ms = ?1 WHERE id = ?2",
                params![latency_ms.map(|v| v as i64), route_id],
            )?;
            Ok(())
        })
    }

    /// 读取原始加密列供测试校验数据库确实未存储明文 Token
    #[cfg(test)]
    pub(crate) fn raw_encrypted_token(&self, server_id: &str) -> Result<Option<Vec<u8>>, StorageError> {
        use rusqlite::OptionalExtension;
        self.db.with_conn(|conn| {
            let res = conn
                .query_row(
                    "SELECT encrypted_token FROM servers WHERE id = ?1",
                    [server_id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(res)
        })
    }
}

fn query_routes_for_server(
    conn: &rusqlite::Connection,
    server_id: &str,
) -> Result<Vec<ServerRoute>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT id, server_id, label, base_url, priority, last_latency_ms, is_active
         FROM server_routes WHERE server_id = ?1 ORDER BY is_active DESC, priority ASC, label ASC",
    )?;
    let rows = stmt.query_map([server_id], |row| {
        let latency: Option<i64> = row.get(5)?;
        Ok(ServerRoute {
            id: row.get(0)?,
            server_id: row.get(1)?,
            label: row.get(2)?,
            base_url: row.get(3)?,
            priority: row.get(4)?,
            last_latency_ms: latency.and_then(|v| u32::try_from(v).ok()),
            is_active: row.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}
