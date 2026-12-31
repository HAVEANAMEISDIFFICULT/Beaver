//! Beaver 第三方观影同步（Trakt / Simkl / WeTrakr）与 WebDAV 加密配置备份客户端。

pub mod scrobble;
pub mod webdav;

pub use scrobble::{ScrobbleAction, ScrobbleEvent, SyncError, SyncService};
pub use webdav::WebDavClient;
