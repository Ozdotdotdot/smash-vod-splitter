use gpui::{FontFeatures, Hsla, rgb};
use std::sync::Arc;

pub use vod_core::store::ThemeMode;

/// Resolved colour tokens for one appearance. Every view paints from these.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub mode: ThemeMode,

    pub bg_app: Hsla,
    pub bg_surface: Hsla,
    pub bg_panel: Hsla,
    pub bg_tile: Hsla,
    pub bg_elevated: Hsla,
    pub bg_hover: Hsla,
    /// Stage behind footage and thumbnails. Dark in both appearances.
    pub bg_media: Hsla,

    pub hairline: Hsla,
    pub hairline_strong: Hsla,

    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,

    pub accent: Hsla,
    /// Solid fill under white text. `accent` itself is too light for that.
    pub accent_fill: Hsla,
    pub accent_fill_hover: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,

    pub ok: Hsla,
    pub ok_soft: Hsla,
    pub warn: Hsla,
    pub warn_soft: Hsla,
    /// Text on a solid `ok` or `warn` fill.
    pub on_status: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    /// Status colours for small text. `ok`, `warn` and `danger` are for dots, bars and fills.
    pub ok_text: Hsla,
    pub warn_text: Hsla,
    pub danger_text: Hsla,

    pub playhead: Hsla,

    /// Text drawn over `bg_media` or `scrim`. Light in both appearances.
    pub on_media: Hsla,
    pub on_media_muted: Hsla,
    /// Translucent plate behind labels that sit on footage.
    pub scrim: Hsla,
    /// Dims the window behind a modal.
    pub backdrop: Hsla,

    pub set_palette: [Hsla; 8],
}

impl Theme {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    pub fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            bg_app: hex(0xF5F5F7),
            bg_surface: hex(0xFFFFFF),
            bg_panel: hex(0xFFFFFF),
            bg_tile: hex(0xE5E5EA),
            bg_elevated: hex(0xEEEEF2),
            bg_hover: hex(0xE5E5EA),
            bg_media: hex(0x0A0A0C),
            hairline: hexa(0x000000, 0.10),
            hairline_strong: hexa(0x000000, 0.16),
            text_primary: hex(0x111113),
            text_secondary: hex(0x636366),
            text_muted: hex(0x6E6E73),
            accent: hex(0x0A84FF),
            accent_fill: hex(0x0071E3),
            accent_fill_hover: hex(0x0060C0),
            accent_soft: hexa(0x0A84FF, 0.12),
            on_accent: hex(0xFFFFFF),
            ok: hex(0x2F9E57),
            ok_soft: hexa(0x2F9E57, 0.12),
            warn: hex(0xC27C0E),
            warn_soft: hexa(0xFF9F0A, 0.16),
            on_status: hex(0x111113),
            danger: hex(0xE5484D),
            danger_soft: hexa(0xE5484D, 0.12),
            ok_text: hex(0x1F7A40),
            warn_text: hex(0x9A5B00),
            danger_text: hex(0xC93036),
            playhead: hex(0x111113),
            on_media: hex(0xF5F5F7),
            on_media_muted: hex(0x98989F),
            scrim: hexa(0x000000, 0.66),
            backdrop: hexa(0x000000, 0.32),
            set_palette: [
                0x257DE0, 0xF47230, 0x00B894, 0xF2A600, 0xEE7FAC, 0x008A17, 0x6A4CE2, 0xEC4647,
            ]
            .map(hex),
        }
    }

    pub fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            bg_app: hex(0x0A0A0C),
            bg_surface: hex(0x161619),
            bg_panel: hex(0x161619),
            bg_tile: hex(0x1C1C20),
            bg_elevated: hex(0x242429),
            bg_hover: hex(0x2E2E35),
            bg_media: hex(0x050506),
            hairline: hexa(0xFFFFFF, 0.10),
            hairline_strong: hexa(0xFFFFFF, 0.16),
            text_primary: hex(0xF5F5F7),
            text_secondary: hex(0x98989F),
            text_muted: hex(0x85858C),
            accent: hex(0x409CFF),
            accent_fill: hex(0x0071E3),
            accent_fill_hover: hex(0x0060C0),
            accent_soft: hexa(0x409CFF, 0.16),
            on_accent: hex(0xFFFFFF),
            ok: hex(0x4CC38A),
            ok_soft: hexa(0x4CC38A, 0.14),
            warn: hex(0xFFB340),
            warn_soft: hexa(0xFFB340, 0.16),
            on_status: hex(0x111113),
            danger: hex(0xFF6369),
            danger_soft: hexa(0xFF6369, 0.16),
            ok_text: hex(0x4CC38A),
            warn_text: hex(0xFFB340),
            danger_text: hex(0xFF6369),
            playhead: hex(0xF5F5F7),
            on_media: hex(0xF5F5F7),
            on_media_muted: hex(0x98989F),
            scrim: hexa(0x000000, 0.66),
            backdrop: hexa(0x000000, 0.62),
            set_palette: [
                0x338CED, 0xE76624, 0x00A888, 0xD28E05, 0xE24D8B, 0x0AAC23, 0x9887EF, 0xEB6263,
            ]
            .map(hex),
        }
    }

    pub fn set_color(&self, index: usize) -> Hsla {
        self.set_palette[index % self.set_palette.len()]
    }
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn hexa(value: u32, alpha: f32) -> Hsla {
    with_alpha(hex(value), alpha)
}

pub fn with_alpha(mut color: Hsla, alpha: f32) -> Hsla {
    color.a = alpha;
    color
}

/// Fixed-width digits in the UI font, so running timecodes and columns do not jitter.
pub fn tabular() -> FontFeatures {
    static TNUM: std::sync::LazyLock<Arc<Vec<(String, u32)>>> =
        std::sync::LazyLock::new(|| Arc::new(vec![("tnum".into(), 1)]));
    FontFeatures(TNUM.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Rgba;

    fn to_hex(color: Hsla) -> u32 {
        let c: Rgba = color.into();
        let b = |v: f32| (v * 255.0).round() as u32;
        (b(c.r) << 16) | (b(c.g) << 8) | b(c.b)
    }

    #[test]
    fn tokens_survive_the_hsla_round_trip() {
        let light = Theme::for_mode(ThemeMode::Light);
        assert_eq!(to_hex(light.bg_app), 0xF5F5F7);
        assert_eq!(to_hex(light.set_palette[0]), 0x257DE0);
        assert_eq!(to_hex(light.set_palette[7]), 0xEC4647);
        let dark = Theme::for_mode(ThemeMode::Dark);
        assert_eq!(to_hex(dark.bg_surface), 0x161619);
        assert_eq!(to_hex(dark.set_palette[6]), 0x9887EF);
        assert!((dark.hairline.a - 0.10).abs() < 1e-6);
    }

    fn over(top: Hsla, base: Hsla) -> [f32; 3] {
        let (t, b): (Rgba, Rgba) = (top.into(), base.into());
        let mix = |t: f32, b: f32, a: f32| t * a + b * (1.0 - a);
        [mix(t.r, b.r, t.a), mix(t.g, b.g, t.a), mix(t.b, b.b, t.a)]
    }

    fn contrast(text: Hsla, soft: Hsla, base: Hsla) -> f32 {
        let lum = |c: [f32; 3]| {
            let [r, g, b] = c.map(|v| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (lum(over(text, base)), lum(over(soft, base)));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn small_text_meets_wcag_aa() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let t = Theme::for_mode(mode);
            let base = t.bg_surface;
            for (name, text, fill) in [
                ("filled button", t.on_accent, t.accent_fill),
                ("filled button hover", t.on_accent, t.accent_fill_hover),
                ("ok pill", t.ok_text, t.ok_soft),
                ("warn pill", t.warn_text, t.warn_soft),
                ("danger pill", t.danger_text, t.danger_soft),
                ("muted on card", t.text_muted, base),
                ("muted on app", t.text_muted, t.bg_app),
                ("secondary on tile", t.text_secondary, t.bg_tile),
            ] {
                let c = contrast(text, fill, base);
                assert!(c >= 4.5, "{mode:?} {name}: {c:.2}");
            }
        }
    }

    #[test]
    fn media_stage_is_dark_in_both_modes() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let t = Theme::for_mode(mode);
            assert_eq!(t.mode, mode);
            assert!(t.bg_media.l < 0.06);
            assert!(t.on_media.l > 0.9);
        }
    }
}
