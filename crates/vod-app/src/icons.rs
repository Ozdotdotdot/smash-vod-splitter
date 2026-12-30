//! Inline icons. `svg()` paints a one-colour mask and does not inherit a colour, so `icon` sets it.

use gpui::{Hsla, Styled, Svg, px, svg};

macro_rules! icon {
    ($body:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round">"#,
            $body,
            "</svg>"
        )
    };
}

pub const SUN: &str = icon!(
    r#"<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2.5 12h2M19.5 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/>"#
);
pub const MOON: &str = icon!(r#"<path d="M20.2 14.5A8.2 8.2 0 0 1 9.5 3.8a8.5 8.5 0 1 0 10.7 10.7Z"/>"#);
pub const CHEVRON_LEFT: &str = icon!(r#"<path d="m15 18-6-6 6-6"/>"#);
pub const CHEVRON_RIGHT: &str = icon!(r#"<path d="m9 18 6-6-6-6"/>"#);
pub const CHEVRON_DOWN: &str = icon!(r#"<path d="m6 9 6 6 6-6"/>"#);
pub const CHEVRON_UP: &str = icon!(r#"<path d="m18 15-6-6-6 6"/>"#);
pub const ELLIPSIS: &str = icon!(
    r#"<circle cx="5.5" cy="12" r="1.35" fill="currentColor" stroke="none"/><circle cx="12" cy="12" r="1.35" fill="currentColor" stroke="none"/><circle cx="18.5" cy="12" r="1.35" fill="currentColor" stroke="none"/>"#
);
pub const CLOSE: &str = icon!(r#"<path d="M18 6 6 18M6 6l12 12"/>"#);
pub const CHECK: &str = icon!(r#"<path d="M20 6 9 17l-5-5"/>"#);
pub const PLAY: &str =
    icon!(r#"<polygon points="7 5 19 12 7 19 7 5" fill="currentColor" stroke="none"/>"#);
pub const PAUSE: &str = icon!(
    r#"<rect x="6.5" y="5" width="3.8" height="14" rx="1" fill="currentColor" stroke="none"/><rect x="13.7" y="5" width="3.8" height="14" rx="1" fill="currentColor" stroke="none"/>"#
);
pub const VOLUME: &str = icon!(
    r#"<path d="M11 5 6 9H3v6h3l5 4V5Z"/><path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13"/>"#
);
pub const VOLUME_OFF: &str =
    icon!(r#"<path d="M11 5 6 9H3v6h3l5 4V5Z"/><path d="m22 9-6 6M16 9l6 6"/>"#);

pub fn icon(source: &'static str, color: Hsla) -> Svg {
    svg()
        .data(source.as_bytes())
        .flex_shrink_0()
        .size(px(16.0))
        .text_color(color)
}
