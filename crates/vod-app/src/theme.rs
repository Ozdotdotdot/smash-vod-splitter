use gpui::{BoxShadow, FontFeatures, FontWeight, Hsla, Styled, WindowAppearance, px, rgb};
use std::sync::Arc;

/// Light or dark, once the system's own setting has been taken into account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
}

impl ThemeMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

impl From<WindowAppearance> for ThemeMode {
    fn from(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::Light,
        }
    }
}

/// Resolved colour tokens for one appearance. Every view paints from these.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub mode: ThemeMode,

    pub canvas: Hsla,
    /// Top bar and set list.
    pub pane: Hsla,
    /// Export sheet and popovers.
    pub sheet: Hsla,
    /// Stage behind footage. Dark in both appearances.
    pub media: Hsla,

    pub ink: Hsla,
    pub ink_2: Hsla,

    pub hairline: Hsla,
    pub hairline_strong: Hsla,
    /// Light line along the top inner edge of a floating surface.
    pub glass_rim: Hsla,

    pub row_hover: Hsla,
    pub row_selected: Hsla,

    pub link: Hsla,
    pub focus: Hsla,

    pub primary_fill: Hsla,
    pub primary_text: Hsla,

    pub warn_text: Hsla,
    pub warn_dot: Hsla,
    pub ok: Hsla,
    pub danger: Hsla,

    /// Dims the window behind the export sheet.
    pub scrim: Hsla,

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
            canvas: hex(0xF5F5F7),
            pane: hex(0xEFEFF2),
            sheet: hex(0xFAFAFC),
            media: hex(0x0A0A0C),
            ink: hex(0x111113),
            ink_2: hex(0x5C5C61),
            hairline: hexa(0x000000, 0.10),
            hairline_strong: hexa(0x000000, 0.16),
            glass_rim: hexa(0xFFFFFF, 0.85),
            row_hover: hexa(0x000000, 0.04),
            row_selected: hexa(0x000000, 0.07),
            link: hex(0x0066CC),
            focus: hex(0x0A84FF),
            primary_fill: hex(0x111113),
            primary_text: hex(0xFFFFFF),
            warn_text: hex(0x8A5200),
            warn_dot: hex(0xC27C0E),
            ok: hex(0x1F7A40),
            danger: hex(0xC93036),
            scrim: hexa(0x000000, 0.24),
            set_palette: [
                0x257DE0, 0xF47230, 0x00B894, 0xF2A600, 0xEE7FAC, 0x008A17, 0x6A4CE2, 0xEC4647,
            ]
            .map(hex),
        }
    }

    pub fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            canvas: hex(0x0A0A0C),
            pane: hex(0x111114),
            sheet: hex(0x18181C),
            media: hex(0x050506),
            ink: hex(0xF5F5F7),
            ink_2: hex(0xA1A1A8),
            hairline: hexa(0xFFFFFF, 0.10),
            hairline_strong: hexa(0xFFFFFF, 0.16),
            glass_rim: hexa(0xFFFFFF, 0.16),
            row_hover: hexa(0xFFFFFF, 0.05),
            row_selected: hexa(0xFFFFFF, 0.09),
            link: hex(0x409CFF),
            focus: hex(0x409CFF),
            primary_fill: hex(0xF5F5F7),
            primary_text: hex(0x0A0A0C),
            warn_text: hex(0xFFB340),
            warn_dot: hex(0xFFB340),
            ok: hex(0x4CC38A),
            danger: hex(0xFF6369),
            scrim: hexa(0x000000, 0.55),
            set_palette: [
                0x338CED, 0xE76624, 0x00A888, 0xD28E05, 0xE24D8B, 0x0AAC23, 0x9887EF, 0xEB6263,
            ]
            .map(hex),
        }
    }

    pub fn set_color(&self, index: usize) -> Hsla {
        self.set_palette[index % self.set_palette.len()]
    }

    /// Soft ambient shadow under a floating surface, with a tight one that grounds its edge.
    pub fn float_shadow(&self) -> Vec<BoxShadow> {
        let ((y, blur, ambient), contact) = match self.mode {
            ThemeMode::Light => ((20.0, 50.0, 0.14), 0.06),
            ThemeMode::Dark => ((24.0, 60.0, 0.65), 0.30),
        };
        vec![
            BoxShadow::new(px(0.0), px(y), hexa(0x000000, ambient)).blur_radius(px(blur)),
            BoxShadow::new(px(0.0), px(2.0), hexa(0x000000, contact)).blur_radius(px(8.0)),
        ]
    }

    /// The rim as a one pixel highlight inside the top edge.
    pub fn rim_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow::new(px(0.0), px(1.0), self.glass_rim).inset()]
    }
}

/// Text and plate for labels that sit on footage, the same in both appearances.
pub fn on_media() -> (Hsla, Hsla) {
    (hex(0xF5F5F7), hexa(0x000000, 0.62))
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

/// One step of the type scale. GPUI's own line height is 1.618, so each step sets it.
#[derive(Clone, Copy, Debug)]
pub struct Type {
    pub size: f32,
    pub line: f32,
    pub weight: FontWeight,
}

const fn step(size: f32, line: f32, weight: FontWeight) -> Type {
    Type { size, line, weight }
}

pub const DISPLAY: Type = step(34.0, 40.0, FontWeight::BOLD);
pub const SHEET_TITLE: Type = step(24.0, 30.0, FontWeight::BOLD);
pub const CAPTION_TITLE: Type = step(22.0, 28.0, FontWeight::SEMIBOLD);
pub const LEAD: Type = step(17.0, 26.0, FontWeight::MEDIUM);
pub const ROW: Type = step(15.0, 20.0, FontWeight::MEDIUM);
pub const CONTROL: Type = step(13.0, 18.0, FontWeight::MEDIUM);
pub const META: Type = step(12.5, 17.0, FontWeight::NORMAL);
pub const RIBBON_NUM: Type = step(11.0, 14.0, FontWeight::SEMIBOLD);

pub trait TypeExt: Styled + Sized {
    fn typ(self, t: Type) -> Self {
        self.text_size(px(t.size))
            .line_height(px(t.line))
            .font_weight(t.weight)
    }
}

impl<T: Styled> TypeExt for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Rgba;

    const MODES: [ThemeMode; 2] = [ThemeMode::Light, ThemeMode::Dark];

    fn to_hex(color: Hsla) -> u32 {
        let c: Rgba = color.into();
        let b = |v: f32| (v * 255.0).round() as u32;
        (b(c.r) << 16) | (b(c.g) << 8) | b(c.b)
    }

    #[test]
    fn tokens_survive_the_hsla_round_trip() {
        let light = Theme::for_mode(ThemeMode::Light);
        assert_eq!(to_hex(light.canvas), 0xF5F5F7);
        assert_eq!(to_hex(light.pane), 0xEFEFF2);
        assert_eq!(to_hex(light.set_palette[0]), 0x257DE0);
        assert_eq!(to_hex(light.set_palette[7]), 0xEC4647);
        let dark = Theme::for_mode(ThemeMode::Dark);
        assert_eq!(to_hex(dark.sheet), 0x18181C);
        assert_eq!(to_hex(dark.set_palette[6]), 0x9887EF);
        assert!((dark.hairline.a - 0.10).abs() < 1e-6);
    }

    fn over(top: Hsla, base: [f32; 3]) -> [f32; 3] {
        let t: Rgba = top.into();
        let mix = |c: f32, b: f32| c * t.a + b * (1.0 - t.a);
        [mix(t.r, base[0]), mix(t.g, base[1]), mix(t.b, base[2])]
    }

    fn contrast(text: Hsla, base: [f32; 3]) -> f32 {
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
        let (a, b) = (lum(over(text, base)), lum(base));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_meets_wcag_aa_on_every_surface() {
        for mode in MODES {
            let t = Theme::for_mode(mode);
            let flat = |c| over(c, [0.0; 3]);
            let surfaces = [
                ("canvas", flat(t.canvas)),
                ("pane", flat(t.pane)),
                ("sheet", flat(t.sheet)),
                ("selected row", over(t.row_selected, flat(t.pane))),
            ];
            for (on, base) in surfaces {
                for (name, text) in [
                    ("ink", t.ink),
                    ("ink_2", t.ink_2),
                    ("link", t.link),
                    ("warn", t.warn_text),
                    ("ok", t.ok),
                    ("danger", t.danger),
                ] {
                    let c = contrast(text, base);
                    // Links and status colours never sit on a selected row, warnings do.
                    let used = on != "selected row" || ["ink", "ink_2", "warn"].contains(&name);
                    assert!(!used || c >= 4.5, "{mode:?} {name} on {on}: {c:.2}");
                }
            }
            assert!(contrast(t.primary_text, flat(t.primary_fill)) >= 7.0);
        }
    }

    #[test]
    fn media_stage_is_dark_in_both_modes() {
        for mode in MODES {
            let t = Theme::for_mode(mode);
            assert_eq!(t.mode, mode);
            assert!(t.media.l < 0.06);
        }
    }

    #[test]
    fn window_appearance_maps_to_a_mode() {
        assert_eq!(ThemeMode::from(WindowAppearance::VibrantDark), ThemeMode::Dark);
        assert_eq!(ThemeMode::from(WindowAppearance::Light), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.toggled(), ThemeMode::Dark);
    }
}
