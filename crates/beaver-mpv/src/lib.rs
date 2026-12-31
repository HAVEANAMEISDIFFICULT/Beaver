//! Beaver `libmpv-2.dll` 动态加载与线程安全播放封装（LGPL v2.1+ 合规）。

pub mod ffi;
pub mod player;

pub use ffi::{LibMpv, MpvError};
pub use player::{
    MpvChapter, MpvConfig, MpvEventNotification, MpvPlayer, MpvTrack, MpvTrackKind,
    VideoScaleMode, find_libmpv_dll, find_shader_dir,
};
