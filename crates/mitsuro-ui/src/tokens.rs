//! Mitsuro Graphite Brass + Violet Motion design tokens, screen-adaptive typography,
//! and `rune_kit::Kit` theme.
//!
//! Colors match `packages/ui/src/tokens.ts` 1:1 so the Rune desktop app, CLI/TUI,
//! and Android companion share one coherent visual identity.

use std::sync::OnceLock;

use rune::color::srgb_decode;
use rune::{Color, Shadow, Spring, TextStyle};
use rune_kit::{Elevation, Kit, Motion, Palette, Radius, StateColors, Type};

/// User-selectable readable typography pairing (`AppSpec::families` + live `Tx::set_font_families`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum FontPreset {
    /// Crisp Inter UI & prose paired with JetBrainsMono / CaskaydiaMono for code and diffs.
    #[default]
    InterMono,
    /// Native Linux/Adwaita geometric sans paired with CaskaydiaMono / system monospace.
    SystemSans,
    /// Editorial iA Writer Quattro prose paired with iA Writer Mono for long-form reading.
    Editorial,
}

impl FontPreset {
    pub const ALL: [Self; 3] = [Self::InterMono, Self::SystemSans, Self::Editorial];

    pub fn label(self) -> &'static str {
        match self {
            Self::InterMono => "Inter",
            Self::SystemSans => "System",
            Self::Editorial => "Editorial",
        }
    }

    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::InterMono => "inter",
            Self::SystemSans => "system",
            Self::Editorial => "editorial",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "inter" | "inter_mono" | "default" => Some(Self::InterMono),
            "system" | "system_sans" | "adwaita" => Some(Self::SystemSans),
            "editorial" | "quattro" | "ia_writer" => Some(Self::Editorial),
            _ => None,
        }
    }

    /// `(sans_css_list, mono_css_list)` passed to `AppSpec::families` and `Tx::set_font_families`.
    pub fn families(self) -> (&'static str, &'static str) {
        match self {
            Self::InterMono => (
                "Inter, Adwaita Sans, Noto Sans, sans-serif",
                "JetBrainsMono Nerd Font, CaskaydiaMono Nerd Font, Adwaita Mono, ui-monospace",
            ),
            Self::SystemSans => (
                "Adwaita Sans, Noto Sans, Inter, sans-serif",
                "CaskaydiaMono Nerd Font, JetBrainsMono Nerd Font, Adwaita Mono, ui-monospace",
            ),
            Self::Editorial => (
                "iA Writer Quattro S, Inter, Adwaita Sans, sans-serif",
                "iA Writer Mono S, JetBrainsMono Nerd Font, Adwaita Mono, ui-monospace",
            ),
        }
    }
}

/// User-selectable UI density/scale preset. `Auto` (default) adapts automatically to the
/// active window width so text stays readable on laptops, standard desktops, and 4K/ultrawide displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum UiScale {
    #[default]
    Auto,
    Standard,
    Comfortable,
    Large,
    XLarge,
}

impl UiScale {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Standard,
        Self::Comfortable,
        Self::Large,
        Self::XLarge,
    ];

    pub fn factor(self) -> f32 {
        match self {
            Self::Auto => 1.10,
            Self::Standard => 1.00,
            Self::Comfortable => 1.12,
            Self::Large => 1.24,
            Self::XLarge => 1.36,
        }
    }

    /// Resolve effective typography & control scale factor for a given window width and
    /// `Ctrl+=` / `Ctrl+-` keyboard zoom offset (`-4..=+6` steps of 6%).
    pub fn effective_factor(self, viewport_w: f32, zoom_steps: i8) -> f32 {
        let base = match self {
            Self::Auto => {
                if viewport_w <= 0.0 {
                    1.10
                } else if viewport_w < 820.0 {
                    1.00
                } else if viewport_w < 1280.0 {
                    1.06
                } else if viewport_w < 1760.0 {
                    1.12
                } else if viewport_w < 2300.0 {
                    1.20
                } else {
                    1.28
                }
            }
            fixed => fixed.factor(),
        };
        let zoom = 1.06_f32.powi(zoom_steps.clamp(-4, 6) as i32);
        (base * zoom).clamp(0.86, 1.52)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Standard => "Standard",
            Self::Comfortable => "Comfortable",
            Self::Large => "Large",
            Self::XLarge => "XL",
        }
    }

    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Standard => "standard",
            Self::Comfortable => "comfortable",
            Self::Large => "large",
            Self::XLarge => "xlarge",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "standard" => Some(Self::Standard),
            "comfortable" => Some(Self::Comfortable),
            "large" => Some(Self::Large),
            "xlarge" | "xl" => Some(Self::XLarge),
            _ => None,
        }
    }
}

/// Screen-adaptive layout and scaled display-typography metrics derived once per frame
/// from `(viewport_w, effective_scale)` so zero surfaces hardcode unscaled pixel sizes.
#[derive(Clone, Copy, Debug)]
pub struct LayoutMetrics {
    pub scale: f32,
    pub compact: bool,
    pub side_pad: f32,
    pub transcript_max_w: f32,
    pub composer_max_w: f32,
    pub top_strip_h: f32,
    pub control_h: f32,
    pub brand_title: TextStyle,
    pub hero_title: TextStyle,
    pub section_title: TextStyle,
    pub group_label: TextStyle,
    pub badge_mono: TextStyle,
}

impl LayoutMetrics {
    pub fn for_viewport(viewport_w: f32, scale: f32, k: &Kit) -> Self {
        let compact = viewport_w > 0.0 && viewport_w < 820.0;
        let side_pad = if compact {
            16.0
        } else if viewport_w > 0.0 && viewport_w < 1200.0 {
            26.0
        } else {
            36.0
        };
        // Scale editorial measure proportionally with font scale so line length stays ~68–84 chars.
        let transcript_max_w = (760.0 * scale).clamp(600.0, 980.0).round();
        let composer_max_w = (780.0 * scale).clamp(620.0, 1000.0).round();
        let top_strip_h = (42.0 * scale).clamp(44.0, 56.0).round();
        let control_h = (26.0 * scale).clamp(28.0, 36.0).round();
        let base = k.ty.body.size;

        Self {
            scale,
            compact,
            side_pad,
            transcript_max_w,
            composer_max_w,
            top_strip_h,
            control_h,
            brand_title: TextStyle::new((base * 1.06).round(), 640.0).lh((base * 1.35).round()),
            hero_title: TextStyle::new((base * 1.65).round(), 600.0).lh((base * 2.0).round()),
            section_title: TextStyle::new((base * 1.42).round(), 620.0).lh((base * 1.75).round()),
            group_label: TextStyle::new((k.ty.small.size * 1.04).round().max(12.0), 540.0).lh((k
                .ty
                .small
                .size
                * 1.4)
                .round()),
            badge_mono: TextStyle::new(k.ty.small.size.max(12.0), 600.0).mono(),
        }
    }
}

/// Decode a 24-bit sRGB hex color (`0xRRGGBB`) into Rune's linear sRGB `Color`.
pub fn rgb_hex(hex: u32) -> Color {
    rgba_hex(hex, 1.0)
}

/// Decode a 24-bit sRGB hex color (`0xRRGGBB`) with straight alpha into linear `Color`.
pub fn rgba_hex(hex: u32, alpha: f32) -> Color {
    let r = ((hex >> 16) & 0xff) as f32 / 255.0;
    let g = ((hex >> 8) & 0xff) as f32 / 255.0;
    let b = (hex & 0xff) as f32 / 255.0;
    Color {
        r: srgb_decode(r),
        g: srgb_decode(g),
        b: srgb_decode(b),
        a: alpha,
    }
}

/// Raw sRGB hex palette constants matching `packages/ui/src/tokens.ts`.
pub mod hex {
    // Refined Graphite Brass dark foundation
    pub const DARK_BACKGROUND: u32 = 0x0e0e11;
    pub const DARK_SURFACE: u32 = 0x16161b;
    pub const DARK_SURFACE_ELEVATED: u32 = 0x1b1a22;
    pub const DARK_SURFACE_STRONG: u32 = 0x26242f;
    pub const DARK_FOREGROUND: u32 = 0xebe8ee;
    pub const DARK_MUTED_FOREGROUND: u32 = 0x9a94a0;
    pub const DARK_MUTED: u32 = 0x2b2933;
    pub const DARK_CTA_BG: u32 = 0xf2eff5;
    pub const DARK_CTA_FG: u32 = 0x0e0e11;

    // Shared brand & semantic accents
    pub const ACCENT: u32 = 0x75617e;
    pub const ACCENT_PRESSED: u32 = 0x66536f;
    pub const ON_ACCENT: u32 = 0xf7f4f8;
    pub const PULSE: u32 = 0x9d73ff;
    pub const PULSE_LIGHT: u32 = 0x7c52e8;
    pub const PULSE_BEAM_LEAD: u32 = 0x754ea8;
    pub const THINKING: u32 = 0x9a82a5;
    pub const BRASS_WARNING: u32 = 0xb89a61;
    pub const SUCCESS: u32 = 0x74b488;
    pub const ERROR: u32 = 0xe06c75;
    pub const DESTRUCTIVE: u32 = 0x5f3035;
    pub const DESTRUCTIVE_FG: u32 = 0xf0a6ac;

    // Light warm-alabaster mode overrides
    pub const LIGHT_BACKGROUND: u32 = 0xf4f2ed;
    pub const LIGHT_SURFACE: u32 = 0xece9e2;
    pub const LIGHT_SURFACE_ELEVATED: u32 = 0xffffff;
    pub const LIGHT_SURFACE_STRONG: u32 = 0xdedad2;
    pub const LIGHT_CODE_SURFACE: u32 = 0xece9e2;
    pub const LIGHT_FOREGROUND: u32 = 0x1b1a1e;
    pub const LIGHT_MUTED_FOREGROUND: u32 = 0x6e6a72;
    pub const LIGHT_SUCCESS: u32 = 0x3a8655;
    pub const LIGHT_ERROR: u32 = 0xc94a54;
    pub const LIGHT_CTA_BG: u32 = 0x1b1a1e;
    pub const LIGHT_CTA_FG: u32 = 0xffffff;
}

/// Resolved Mitsuro theme tokens for one appearance (dark or light).
#[derive(Clone, Copy, Debug)]
pub struct MitsuroTokens {
    pub dark: bool,
    pub background: Color,
    pub surface: Color,
    pub surface_elevated: Color,
    pub surface_strong: Color,
    pub code_surface: Color,
    pub foreground: Color,
    pub muted_foreground: Color,
    pub accent: Color,
    pub accent_pressed: Color,
    pub accent_surface: Color,
    pub on_accent: Color,
    pub cta_bg: Color,
    pub cta_fg: Color,
    pub pulse: Color,
    pub thinking: Color,
    pub thinking_bg: Color,
    pub brass: Color,
    pub brass_bg: Color,
    pub success: Color,
    pub error: Color,
    pub border: Color,
    pub user_bubble_bg: Color,
    pub assistant_card_bg: Color,
    pub glass_bg: Color,
    pub glass_bg_elevated: Color,
    pub glass_border: Color,
    pub glass_border_light: Color,
    pub glass_blur_sigma: f32,
}

impl MitsuroTokens {
    pub fn for_appearance(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                background: rgb_hex(hex::DARK_BACKGROUND),
                surface: rgb_hex(hex::DARK_SURFACE),
                surface_elevated: rgb_hex(hex::DARK_SURFACE_ELEVATED),
                surface_strong: rgb_hex(hex::DARK_SURFACE_STRONG),
                code_surface: rgb_hex(hex::DARK_SURFACE),
                foreground: rgb_hex(hex::DARK_FOREGROUND),
                muted_foreground: rgb_hex(hex::DARK_MUTED_FOREGROUND),
                accent: rgb_hex(hex::ACCENT),
                accent_pressed: rgb_hex(hex::ACCENT_PRESSED),
                accent_surface: rgba_hex(hex::ACCENT, 0.22),
                on_accent: rgb_hex(hex::ON_ACCENT),
                cta_bg: rgb_hex(hex::DARK_CTA_BG),
                cta_fg: rgb_hex(hex::DARK_CTA_FG),
                pulse: rgb_hex(hex::PULSE),
                thinking: rgb_hex(hex::THINKING),
                thinking_bg: rgba_hex(hex::THINKING, 0.14),
                brass: rgb_hex(hex::BRASS_WARNING),
                brass_bg: rgba_hex(hex::BRASS_WARNING, 0.16),
                success: rgb_hex(hex::SUCCESS),
                error: rgb_hex(hex::ERROR),
                border: rgba_hex(hex::DARK_FOREGROUND, 0.085),
                user_bubble_bg: rgb_hex(hex::DARK_SURFACE_ELEVATED),
                assistant_card_bg: rgba_hex(hex::DARK_FOREGROUND, 0.045),
                // Dark platform clear glass — tinted with graphite foundation, never gray frost.
                glass_bg: rgba_hex(hex::DARK_BACKGROUND, 0.36),
                glass_bg_elevated: rgba_hex(hex::DARK_SURFACE, 0.68),
                glass_border: rgba_hex(hex::DARK_FOREGROUND, 0.13),
                glass_border_light: rgba_hex(hex::DARK_FOREGROUND, 0.22),
                glass_blur_sigma: 20.0,
            }
        } else {
            Self {
                dark: false,
                background: rgb_hex(hex::LIGHT_BACKGROUND),
                surface: rgb_hex(hex::LIGHT_SURFACE),
                surface_elevated: rgb_hex(hex::LIGHT_SURFACE_ELEVATED),
                surface_strong: rgb_hex(hex::LIGHT_SURFACE_STRONG),
                code_surface: rgb_hex(hex::LIGHT_CODE_SURFACE),
                foreground: rgb_hex(hex::LIGHT_FOREGROUND),
                muted_foreground: rgb_hex(hex::LIGHT_MUTED_FOREGROUND),
                accent: rgb_hex(hex::ACCENT),
                accent_pressed: rgb_hex(hex::ACCENT_PRESSED),
                accent_surface: rgba_hex(hex::ACCENT, 0.14),
                on_accent: rgb_hex(hex::ON_ACCENT),
                cta_bg: rgb_hex(hex::LIGHT_CTA_BG),
                cta_fg: rgb_hex(hex::LIGHT_CTA_FG),
                pulse: rgb_hex(hex::PULSE_LIGHT),
                thinking: rgb_hex(hex::THINKING),
                thinking_bg: rgba_hex(hex::THINKING, 0.14),
                brass: rgb_hex(hex::BRASS_WARNING),
                brass_bg: rgba_hex(hex::BRASS_WARNING, 0.16),
                success: rgb_hex(hex::LIGHT_SUCCESS),
                error: rgb_hex(hex::LIGHT_ERROR),
                border: rgba_hex(hex::LIGHT_FOREGROUND, 0.085),
                user_bubble_bg: rgb_hex(hex::LIGHT_SURFACE),
                assistant_card_bg: rgba_hex(hex::LIGHT_FOREGROUND, 0.04),
                glass_bg: rgba_hex(hex::LIGHT_SURFACE_ELEVATED, 0.66),
                glass_bg_elevated: rgba_hex(hex::LIGHT_SURFACE_ELEVATED, 0.86),
                glass_border: rgba_hex(hex::LIGHT_FOREGROUND, 0.09),
                glass_border_light: rgba_hex(0xffffff, 0.72),
                glass_blur_sigma: 20.0,
            }
        }
    }
}

const SCALE_MIN: f32 = 0.86;
const SCALE_STEP: f32 = 0.02;
const SCALE_BUCKETS: usize = 34; // 0.86 ..= 1.52

pub fn quantize_scale_bucket(factor: f32) -> usize {
    let clamped = factor.clamp(
        SCALE_MIN,
        SCALE_MIN + SCALE_STEP * (SCALE_BUCKETS - 1) as f32,
    );
    ((clamped - SCALE_MIN) / SCALE_STEP)
        .round()
        .clamp(0.0, (SCALE_BUCKETS - 1) as f32) as usize
}

/// Build the cached Graphite Brass `rune_kit::Kit` using the default Comfortable scale.
pub fn kit(dark: bool) -> &'static Kit {
    kit_scaled(dark, UiScale::Comfortable)
}

/// Build the cached Graphite Brass `rune_kit::Kit` for a given appearance and UI scale.
pub fn kit_scaled(dark: bool, scale: UiScale) -> &'static Kit {
    kit_for_factor(dark, scale.factor())
}

/// Build the cached Graphite Brass `rune_kit::Kit` for an arbitrary screen-adaptive scale factor.
pub fn kit_for_factor(dark: bool, factor: f32) -> &'static Kit {
    static KITS: [[OnceLock<Kit>; SCALE_BUCKETS]; 2] = [
        [const { OnceLock::new() }; SCALE_BUCKETS],
        [const { OnceLock::new() }; SCALE_BUCKETS],
    ];
    let idx = quantize_scale_bucket(factor);
    let bucket_scale = SCALE_MIN + SCALE_STEP * idx as f32;
    KITS[dark as usize][idx].get_or_init(|| build_kit(dark, bucket_scale))
}

fn ring(color: Color) -> Shadow {
    Shadow {
        spread: 0.5,
        color,
        ..Shadow::default()
    }
}

fn drop_shadow(y: f32, blur: f32, color: Color) -> Shadow {
    Shadow {
        y,
        blur,
        color,
        ..Shadow::default()
    }
}

fn build_kit(dark: bool, s: f32) -> Kit {
    let m = MitsuroTokens::for_appearance(dark);
    let hover = if dark {
        rgba_hex(hex::DARK_FOREGROUND, 0.06)
    } else {
        rgba_hex(hex::LIGHT_FOREGROUND, 0.06)
    };
    let pressed = if dark {
        rgba_hex(hex::DARK_FOREGROUND, 0.11)
    } else {
        rgba_hex(hex::LIGHT_FOREGROUND, 0.11)
    };
    let shadow_color = Color::BLACK.alpha(if dark { 0.42 } else { 0.14 });
    let state = |fg: Color, base: u32| StateColors {
        bg: rgba_hex(base, if dark { 0.18 } else { 0.14 }),
        fg,
        border: rgba_hex(base, if dark { 0.34 } else { 0.28 }),
        icon: fg,
    };

    let palette = Palette {
        page: m.background,
        bg_base: m.surface,
        bg_deep: m.background,
        layer_01: m.surface,
        layer_02: m.surface_elevated,
        layer_03: m.surface_strong,
        layer_04: if dark {
            rgb_hex(hex::DARK_MUTED)
        } else {
            m.surface_strong
        },
        bg_inverse: m.foreground,
        bg_contrast: m.cta_bg,
        bg_button_neutral: m.surface_elevated,
        bg_icon_button_contrast: m.cta_bg,
        bg_accent: m.pulse,
        submit_highlight: Color::WHITE.alpha(0.14),
        submit_hover: m.cta_bg.alpha(0.86),
        submit_fg: m.cta_fg,
        submit_icon: m.cta_fg,

        text_base: m.foreground,
        text_muted: m.muted_foreground,
        text_faint: m.muted_foreground.alpha(0.75),
        text_inverse: m.background,
        text_contrast: m.cta_fg,
        text_accent: m.pulse,

        icon_base: m.foreground,
        icon_muted: m.muted_foreground,
        icon_faint: m.muted_foreground.alpha(0.72),
        icon_inverse: m.background,
        icon_contrast: m.cta_fg,
        icon_accent: m.pulse,

        border_muted: m.border,
        border_base: m.border,
        border_strong: m.glass_border_light,
        border_focus: m.pulse,

        hover,
        pressed,
        contrast_hover: Color::WHITE.alpha(0.10),
        contrast_pressed: Color::WHITE.alpha(0.18),
        scrim: Color::BLACK.alpha(0.45),
        depth_top: Color::WHITE.alpha(0.16),
        depth_bottom: Color::TRANSPARENT,
        white: Color::WHITE,
        black: Color::BLACK,
        knob: m.foreground,
        knob_on: m.on_accent,

        success: state(m.success, hex::SUCCESS),
        warning: state(m.brass, hex::BRASS_WARNING),
        danger: state(
            if dark {
                rgb_hex(hex::DESTRUCTIVE_FG)
            } else {
                m.error
            },
            hex::ERROR,
        ),
        info: state(m.thinking, hex::THINKING),

        surface_base: m.surface,
        surface_weak: m.background,
        surface_hover: hover,
        surface_raised: m.surface_elevated,
        surface_raised_base: m.surface_elevated,
        surface_raised_hover: m.surface_strong,
        surface_float: m.surface_strong,
        surface_disabled: m.surface,
        border_weak: m.border,
        border_hover: m.glass_border_light,
        border_active: m.pulse,
        border_disabled: m.border,
        text_strong: m.foreground,
        text_weak: m.muted_foreground,
        text_invert_strong: m.background,
        icon_weaker: m.muted_foreground,
        std_border: m.border,
        std_icon: m.muted_foreground,
        std_icon_invert: m.background,
        std_icon_strong: m.foreground,
        std_text: m.foreground,
    };

    let mut elevation = Elevation::default().with_input(vec![ring(m.border)]);
    elevation.raised = vec![drop_shadow(2.0, 6.0, shadow_color), ring(m.border)];
    elevation.floating = vec![drop_shadow(8.0, 20.0, shadow_color), ring(m.glass_border)];
    elevation.overlay = vec![
        drop_shadow(12.0, 28.0, shadow_color),
        ring(m.glass_border_light),
    ];
    elevation.button_neutral = vec![drop_shadow(1.0, 2.0, shadow_color), ring(m.border)];
    elevation.button_contrast = vec![drop_shadow(2.0, 6.0, shadow_color)];
    elevation.elements = vec![ring(m.border)];
    elevation.md = vec![drop_shadow(6.0, 14.0, shadow_color)];
    elevation.knob = vec![drop_shadow(1.0, 3.0, shadow_color)];

    // Readable, airy, screen-adaptive type scale (floor of 12pt on smallest metadata so
    // labels never shrink into unreadable micro-text).
    let ui = TextStyle::new((14.0 * s).round(), 440.0).lh((21.0 * s).round());
    let body = TextStyle::new((15.0 * s).round(), 420.0).lh((23.5 * s).round());
    let small = TextStyle::new((12.0 * s).round().max(12.0), 460.0).lh((17.0 * s).round());
    let text_small = TextStyle::new((13.5 * s).round().max(12.5), 430.0).lh((20.0 * s).round());
    let text_xsmall = TextStyle::new((12.5 * s).round().max(12.0), 450.0).lh((18.0 * s).round());
    let mono = TextStyle::new((13.0 * s).round().max(12.0), 430.0)
        .mono()
        .lh((20.5 * s).round());

    Kit {
        dark,
        c: palette,
        elevation,
        glyph: rune_kit::glyphs::DEFAULT,
        ty: Type {
            ui,
            ui_medium: TextStyle {
                weight: 580.0,
                ..ui
            },
            ui_compact: ui.lh((18.5 * s).round()),
            small,
            small_medium: TextStyle {
                weight: 600.0,
                ..small
            },
            body,
            body_medium: TextStyle {
                weight: 580.0,
                ..body
            },
            text_small,
            text_small_medium: TextStyle {
                weight: 580.0,
                ..text_small
            },
            text_xsmall,
            text_xsmall_medium: TextStyle {
                weight: 580.0,
                ..text_xsmall
            },
            mono,
        },
        radius: Radius {
            xs: 4.0,
            sm: 8.0,
            md: 12.0,
            lg: 16.0,
            xl: 22.0,
        },
        motion: Motion {
            control: Spring::new(0.22, 0.08),
            overlay: Spring::new(0.28, 0.12),
            disclosure: Spring::new(0.32, 0.06),
        },
        blend_over: Some(m.background),
        ring: None,
        invalid_text: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_tokens_match_graphite_brass_identity() {
        let dark = MitsuroTokens::for_appearance(true);
        let light = MitsuroTokens::for_appearance(false);

        assert!(dark.dark);
        assert!(!light.dark);
        assert!(dark.background.luminance() < 0.02);
        assert!(light.background.luminance() > 0.70);
        assert!((dark.glass_bg.a - 0.36).abs() < 1e-4);
        assert!((light.glass_bg.a - 0.66).abs() < 1e-4);
        assert!((dark.glass_blur_sigma - 20.0).abs() < 1e-4);
        assert!(dark.cta_bg.luminance() > 0.70);
        assert!(dark.cta_fg.luminance() < 0.02);
        assert!(light.cta_bg.luminance() < 0.05);
        assert!(light.cta_fg.luminance() > 0.90);

        let std_kit = kit_scaled(true, UiScale::Standard);
        let comf_kit = kit_scaled(true, UiScale::Comfortable);
        let large_kit = kit_scaled(true, UiScale::Large);
        assert!(comf_kit.ty.body.size > std_kit.ty.body.size);
        assert!(large_kit.ty.body.size > comf_kit.ty.body.size);

        // Auto scale adapts cleanly from compact laptop to 4K screen + zoom steps.
        let compact_s = UiScale::Auto.effective_factor(780.0, 0);
        let desktop_s = UiScale::Auto.effective_factor(1440.0, 0);
        let uhd_s = UiScale::Auto.effective_factor(2560.0, 0);
        assert!(desktop_s > compact_s);
        assert!(uhd_s > desktop_s);
        assert!(UiScale::Auto.effective_factor(1440.0, 2) > desktop_s);
        assert!(UiScale::Auto.effective_factor(1440.0, -2) < desktop_s);
    }
}
