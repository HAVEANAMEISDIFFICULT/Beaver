//! Beaver 多媒体源统一抽象与三大协议适配层（Emby / Jellyfin / 飞牛影视 fnOS）。

pub mod aggregator;
pub mod emby;
pub mod emby_common;
pub mod failover;
pub mod fnos;
pub mod introdb;
pub mod jellyfin;
pub mod traits;

pub use aggregator::{
    AggregateFeed, HomeFeed, MediaAggregator, SearchGroup, SearchResults, ServerAggregateData,
};
pub use emby::EmbyProvider;
pub use failover::{RouteSwitchCallback, RoutedProvider};
pub use fnos::{FnosAuthSigner, FnosProvider};
pub use introdb::{fetch_introdb_segments, parse_introdb_app_json, parse_theintrodb_json};
pub use jellyfin::JellyfinProvider;
pub use traits::{MediaProvider, ProviderError};
