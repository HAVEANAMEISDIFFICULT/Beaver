//! Beaver 网络层：按服务器粒度代理分流、多线路并发测速与 STRM/302 直链解析。

pub mod client_pool;
pub mod latency;
pub mod local_proxy;
pub mod strm;

pub use client_pool::{HttpClientPool, NetError};
pub use latency::RouteLatencyTester;
pub use local_proxy::LocalHeaderProxy;
pub use strm::{ResolvedStream, StrmResolver};
