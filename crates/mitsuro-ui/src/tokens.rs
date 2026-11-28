//! Mitsuro Graphite Brass + Violet Motion design tokens and `rune_kit::Kit` theme.
//!
//! Colors match `packages/ui/src/tokens.ts` 1:1 so the Rune desktop app, CLI/TUI,
//! and Android companion share one coherent visual identity.

use std::sync::OnceLock;

use rune::color::srgb_decode;
use rune::{Color, Shadow, Spring, TextStyle};
use rune_kit::{Elevation, Kit, Motion, Palette, Radius, StateColors, Type};

/// User-selectable UI density/scale preset (defaults to Comfortable for crisp desktop readability).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum UiScale {
    Standard,
    #[default]
    Comfortable,
    Large,
}

impl UiScale {
    pub fn factor(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Comfortable => 1.12,
            Self::Large => 1.24,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Comfortable => "Comfortable",
            Self::Large => "Large",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Standard => 0,
            Self::Comfortable => 1,
            Self::Large => 2,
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
    // Dark Graphite Brass foundation
    pub const DARK_BACKGROUND: u32 = 0x0e0e11;
    pub const DARK_SURFACE: u32 = 0x141519;
    pub const DARK_SURFACE_ELEVATED: u32 = 0x19181d;
    pub const DARK_SURFACE_STRONG: u32 = 0x222027;
    pub const DARK_FOREGROUND: u32 = 0xe8e5ea;
    pub const DARK_MUTED_FOREGROUND: u32 = 0x9e98a3;
    pub const DARK_MUTED: u32 = 0x25282c;

    // Shared brand & semantic accents
    pub const ACCENT: u32 = 0x75617e;
    pub const ACCENT_PRESSED: u32 = 0x66536f;
    pub const ON_ACCENT: u32 = 0xf7f4f8;
    pub const PULSE: u32 = 0x9d73ff;
    pub const PULSE_BEAM_LEAD: u32 = 0x754ea8;
    pub const THINKING: u32 = 0x9a82a5;
    pub const BRASS_WARNING: u32 = 0xb89a61;
    pub const SUCCESS: u32 = 0x7f9a86;
    pub const ERROR: u32 = 0xb06f73;
    pub const DESTRUCTIVE: u32 = 0x5f3035;
    pub const DESTRUCTIVE_FG: u32 = 0xd9a4a7;

    // Light warm-alabaster mode overrides
    pub const LIGHT_BACKGROUND: u32 = 0xe6e3de;
    pub const LIGHT_SURFACE: u32 = 0xf0ede8;
    pub const LIGHT_SURFACE_ELEVATED: u32 = 0xf6f3ee;
    pub const LIGHT_SURFACE_STRONG: u32 = 0xd7d3cd;
    pub const LIGHT_CODE_SURFACE: u32 = 0xf3f0eb;
    pub const LIGHT_FOREGROUND: u32 = 0x242326;
    pub const LIGHT_MUTED_FOREGROUND: u32 = 0x716d72;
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
                pulse: rgb_hex(hex::PULSE),
                thinking: rgb_hex(hex::THINKING),
                thinking_bg: rgba_hex(hex::THINKING, 0.14),
                brass: rgb_hex(hex::BRASS_WARNING),
                brass_bg: rgba_hex(hex::BRASS_WARNING, 0.16),
                success: rgb_hex(hex::SUCCESS),
                error: rgb_hex(hex::ERROR),
                border: rgba_hex(hex::DARK_FOREGROUND, 0.10),
                user_bubble_bg: rgba_hex(hex::ACCENT, 0.22),
                assistant_card_bg: rgba_hex(hex::DARK_FOREGROUND, 0.045),
                // Dark platform clear glass — tinted with graphite foundation, never gray frost.
                glass_bg: rgba_hex(hex::DARK_BACKGROUND, 0.36),
                glass_bg_elevated: rgba_hex(hex::DARK_BACKGROUND, 0.56),
                glass_border: rgba_hex(hex::THINKING, 0.16),
                glass_border_light: rgba_hex(hex::THINKING, 0.26),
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
                accent_surface: rgba_hex(hex::ACCENT, 0.16),
                on_accent: rgb_hex(hex::ON_ACCENT),
                pulse: rgb_hex(hex::PULSE),
                thinking: rgb_hex(hex::THINKING),
                thinking_bg: rgba_hex(hex::THINKING, 0.14),
                brass: rgb_hex(hex::BRASS_WARNING),
                brass_bg: rgba_hex(hex::BRASS_WARNING, 0.16),
                success: rgb_hex(hex::SUCCESS),
                error: rgb_hex(hex::ERROR),
                border: rgba_hex(hex::LIGHT_FOREGROUND, 0.11),
                user_bubble_bg: rgba_hex(hex::ACCENT, 0.16),
                assistant_card_bg: rgba_hex(hex::LIGHT_FOREGROUND, 0.04),
                glass_bg: rgba_hex(hex::LIGHT_SURFACE_ELEVATED, 0.62),
                glass_bg_elevated: rgba_hex(hex::LIGHT_SURFACE_ELEVATED, 0.86),
                glass_border: rgba_hex(hex::LIGHT_FOREGROUND, 0.09),
                glass_border_light: rgba_hex(0xffffff, 0.72),
                glass_blur_sigma: 20.0,
            }
        }
    }
}

/// Build the cached Graphite Brass `rune_kit::Kit` using the default Comfortable scale.
pub fn kit(dark: bool) -> &'static Kit {
    kit_scaled(dark, UiScale::Comfortable)
}

/// Build the cached Graphite Brass `rune_kit::Kit` for a given appearance and UI scale.
pub fn kit_scaled(dark: bool, scale: UiScale) -> &'static Kit {
    static KITS: [[OnceLock<Kit>; 3]; 2] = [
        [
            const { OnceLock::new() },
            const { OnceLock::new() },
            const { OnceLock::new() },
        ],
        [
            const { OnceLock::new() },
            const { OnceLock::new() },
            const { OnceLock::new() },
        ],
    ];
    KITS[dark as usize][scale.index()].get_or_init(|| build_kit(dark, scale))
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

fn build_kit(dark: bool, scale: UiScale) -> Kit {
    let m = MitsuroTokens::for_appearance(dark);
    let s = scale.factor();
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
        bg_contrast: m.accent,
        bg_button_neutral: m.surface_elevated,
        bg_icon_button_contrast: m.accent,
        bg_accent: m.accent,
        submit_highlight: Color::WHITE.alpha(0.18),
        submit_hover: m.accent_pressed,
        submit_fg: m.on_accent,
        submit_icon: m.on_accent,

        text_base: m.foreground,
        text_muted: m.muted_foreground,
        text_faint: m.muted_foreground.alpha(0.75),
        text_inverse: m.background,
        text_contrast: m.on_accent,
        text_accent: m.pulse,

        icon_base: m.foreground,
        icon_muted: m.muted_foreground,
        icon_faint: m.muted_foreground.alpha(0.72),
        icon_inverse: m.background,
        icon_contrast: m.on_accent,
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

    // Generous, comfortable desktop type scale (scaled cleanly by UiScale).
    let ui = TextStyle::new((14.0 * s).round(), 440.0).lh((21.0 * s).round());
    let body = TextStyle::new((15.0 * s).round(), 420.0).lh((23.0 * s).round());
    let small = TextStyle::new((12.0 * s).round(), 460.0).lh((16.0 * s).round());
    let text_small = TextStyle::new((13.5 * s).round(), 430.0).lh((20.0 * s).round());
    let text_xsmall = TextStyle::new((12.5 * s).round(), 450.0).lh((18.0 * s).round());
    let mono = TextStyle::new((13.0 * s).round(), 430.0)
        .mono()
        .lh((20.0 * s).round());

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
            ui_compact: ui.lh((18.0 * s).round()),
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
        assert!((light.glass_bg.a - 0.62).abs() < 1e-4);
        assert!((dark.glass_blur_sigma - 20.0).abs() < 1e-4);

        let std_kit = kit_scaled(true, UiScale::Standard);
        let comf_kit = kit_scaled(true, UiScale::Comfortable);
        let large_kit = kit_scaled(true, UiScale::Large);
        assert!(comf_kit.ty.body.size > std_kit.ty.body.size);
        assert!(large_kit.ty.body.size > comf_kit.ty.body.size);
    }
}
