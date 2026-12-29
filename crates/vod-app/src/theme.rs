use gpui::{Hsla, rgb};

pub const BG_APP: u32 = 0x0E1015;
pub const BG_PANEL: u32 = 0x151821;
pub const BG_SURFACE: u32 = 0x1C202B;
pub const BG_ELEVATED: u32 = 0x252A38;
pub const BG_HOVER: u32 = 0x2D3344;

pub const BORDER: u32 = 0x2B3140;
pub const BORDER_STRONG: u32 = 0x3D465C;

pub const TEXT_PRIMARY: u32 = 0xF1F4FA;
pub const TEXT_SECONDARY: u32 = 0xA6B0C3;
pub const TEXT_MUTED: u32 = 0x6F7A90;

pub const ACCENT: u32 = 0x4C8DFF;
pub const ACCENT_HOVER: u32 = 0x67A0FF;
pub const ACCENT_BG: u32 = 0x1B2B4A;

pub const OK: u32 = 0x34D399;
pub const OK_BG: u32 = 0x132E27;
pub const WARN: u32 = 0xF59E0B;
pub const WARN_BG: u32 = 0x362811;
pub const DANGER: u32 = 0xF87171;
pub const DANGER_BG: u32 = 0x3A1A1D;

pub const SET_PALETTE: [u32; 8] = [
    0x4C8DFF, // blue
    0x34D399, // emerald
    0xF59E0B, // amber
    0xA78BFA, // violet
    0xFB7185, // rose
    0x38BDF8, // sky
    0xFB923C, // orange
    0x2DD4BF, // teal
];

pub fn hsla_from_rgb(hex: u32, alpha: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = alpha;
    c
}
