//! Beaver 共享影院 UI 组件、封面动态主色提取、Hero 向下渐进模糊引擎与代理异步图片加载缓存。

pub mod color_extract;
pub mod hero_blur;
pub mod image_loader;
pub mod widgets;

pub use color_extract::{AccentPalette, extract_palette_from_bytes, fallback_palette_for_title};
pub use hero_blur::{CANVAS_BG_RGB, CANVAS_BG_RGBA, build_cropped_avatar_png, build_hero_progressive_blur};
pub use image_loader::{ImageEntry, PosterImageLoader};
pub use widgets::{
    GTV_INK_DARK_RGBA, GTV_PILL_WHITE_RGBA, GTV_SURFACE_ALT_RGBA, GTV_SURFACE_RGBA,
    GTV_TEXT_PRIMARY_RGBA, GTV_TEXT_SECONDARY_RGBA, chip_button, cinematic_loading_view,
    default_avatar_placeholder, default_backdrop_placeholder, default_poster_placeholder,
    empty_state_card, favorite_episode_card, featured_backdrop_card, filled_red_heart_icon,
    floating_circle_btn, floating_pill_btn, gtv_primary_pill_btn,
    gtv_secondary_pill_btn, loading_ring_spinner, poster_card, provider_logo_image,
    resume_backdrop_card, section_header, shimmer_light_overlay,
};
