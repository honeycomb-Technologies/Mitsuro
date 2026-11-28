//! GPU Liquid Glass & Violet Pulse compositor powered by `rune-fx` WGSL shaders.
//!
//! Clones Mitsuro's iOS Liquid Glass design language (`MitsuroLiquidGlassView.swift`,
//! `packages/ui/src/tokens.ts`):
//! - Superellipse thin-surface optical refraction + chromatic dispersion (`Fx::lens`)
//! - Dual-filter frosted backdrop pyramid tinted with Mitsuro's dark graphite clear
//!   (`#0e0e11`) or warm alabaster (`#f6f3ee`) — never washed-out gray frost
//! - Smooth polynomial `smin` metaball union (`METABALL_SPACING = 8.0`) between
//!   paired floating glass capsules (composer + action pill)
//! - Animated Violet Pulse + Brass aura ring (`#9d73ff` / `#754ea8` / `#b89a61`)
//!   that runs at 120Hz ONLY while an agent turn is streaming, idling at 0% GPU.

use rune::compose::{Compositor, Frame};
use rune::render::{EffectPhase, EffectSite, KIND_EFFECT};
use rune::{el, El};
use rune_fx::{
    rgb, Fx, FxFrame, FxLayer, FxOptions, FxRenderer, FxSlot, GlowParams, GlowStyle, LensParams,
    Shape,
};

use crate::line_beam::{LineBeamRenderer, PreparedLineBeam};
use crate::tokens::{hex, MitsuroTokens};

/// Floating composer / primary action bar Liquid Glass slot.
pub const EFFECT_LIQUID_GLASS_BAR: u32 = 1;
/// Elevated floating card / approval / popover Liquid Glass slot.
pub const EFFECT_LIQUID_GLASS_CARD: u32 = 2;
/// Active streaming violet running line along the bottom edge of the window
/// (native WGSL port of Mitsuro mobile's Skia `MitsuroLineBeam`).
pub const EFFECT_RUNNING_LINE: u32 = 3;
/// Subtle ambient mineral-violet glow behind the empty-state brand hero.
pub const EFFECT_AMBIENT_GLOW: u32 = 4;

/// iOS Liquid Glass canonical geometry constants (ported from `MitsuroLiquidGlassView.swift`).
pub const ROOT_BUTTON_SIZE: f32 = 56.0;
pub const COMPOSER_CORNER_RADIUS: f32 = 18.0;
pub const METABALL_SPACING: f32 = 8.0;
pub const MAX_GLASS_SHAPES: usize = 17;

/// Visual profile for a Mitsuro Liquid Glass surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiquidGlassKind {
    /// Floating composer pill / dock bar: deeper refraction bevel, crisp Fresnel rim.
    Bar,
    /// Elevated popover / approval / toast card: calmer optics for text legibility.
    Card,
}

/// Build the WGSL `LensParams` for Mitsuro Liquid Glass.
pub fn mitsuro_lens_params(
    dark: bool,
    kind: LiquidGlassKind,
    frost_override: f32,
    second_shape: Option<Shape>,
) -> LensParams {
    let (bevel, depth, dispersion, magnification, default_frost, tint_amount, rim, shadow) =
        match kind {
            LiquidGlassKind::Bar => (
                16.0,
                18.0,
                0.15,
                1.045,
                if dark { 0.42 } else { 0.28 },
                if dark { 0.46 } else { 0.38 },
                if dark { 1.35 } else { 1.30 },
                if dark { 0.45 } else { 0.07 },
            ),
            LiquidGlassKind::Card => (
                12.0,
                13.0,
                0.10,
                1.025,
                if dark { 0.50 } else { 0.34 },
                if dark { 0.54 } else { 0.44 },
                if dark { 1.15 } else { 1.18 },
                if dark { 0.38 } else { 0.06 },
            ),
        };

    let frost = if frost_override > 0.0 {
        frost_override.clamp(0.0, 1.0)
    } else {
        default_frost
    };

    let tint = if dark {
        rgb(hex::DARK_BACKGROUND)
    } else {
        rgb(hex::LIGHT_SURFACE_ELEVATED)
    };

    LensParams {
        bevel,
        depth,
        dispersion,
        magnification,
        presence: 1.0,
        frost,
        shadow,
        rim,
        light_angle: -2.18,
        tint,
        tint_amount,
        second: second_shape,
        union_k: METABALL_SPACING * 2.5,
        morph: 0.0,
    }
}

/// Build an effect slot element that paints Mitsuro's WGSL Liquid Glass behind content.
///
/// Place this as the first absolute background layer inside a rounded container; it asks
/// Rune for a real backdrop copy (`effect_backdrop(true)`) and falls back gracefully to
/// Rune's built-in `backdrop_blur` + graphite clear tint when rendered without a custom
/// compositor.
pub fn liquid_glass_backdrop(
    key: &'static str,
    kind: LiquidGlassKind,
    dark: bool,
    radius: f32,
) -> El {
    let tokens = MitsuroTokens::for_appearance(dark);
    let mark = match kind {
        LiquidGlassKind::Bar => EFFECT_LIQUID_GLASS_BAR,
        LiquidGlassKind::Card => EFFECT_LIQUID_GLASS_CARD,
    };
    let frost = match kind {
        LiquidGlassKind::Bar => {
            if dark {
                0.42
            } else {
                0.28
            }
        }
        LiquidGlassKind::Card => {
            if dark {
                0.50
            } else {
                0.34
            }
        }
    };
    let dark_flag = if dark { 1.0 } else { 0.0 };

    el().key(key)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(radius)
        .backdrop_blur(tokens.glass_blur_sigma)
        .fill(match kind {
            LiquidGlassKind::Bar => tokens.glass_bg,
            LiquidGlassKind::Card => tokens.glass_bg_elevated,
        })
        .border(1.0, tokens.glass_border_light)
        .shadow(
            if dark { 10.0 } else { 6.0 },
            if dark { 28.0 } else { 20.0 },
            rune::Color::BLACK.alpha(if dark { 0.48 } else { 0.09 }),
        )
        .effect(mark)
        .effect_backdrop(true)
        .effect_bleed(18.0)
        .effect_data([dark_flag, frost, 0.0, 0.0])
        .a11y_hidden()
}

/// Build the bottom-edge violet running line element (native WGSL port of mobile's
/// Skia `ChatBarRunningLine` / `MitsuroLineBeam`). Pin flush to the bottom edge of
/// the window while an agent run is active.
pub fn running_line_beam(key: &'static str, dark: bool) -> El {
    let dark_flag = if dark { 1.0 } else { 0.0 };
    el().key(key)
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .h(36.0)
        .radius(12.0)
        .effect(EFFECT_RUNNING_LINE)
        .effect_data([dark_flag, 0.0, 0.0, 0.0])
        .a11y_hidden()
}

/// Subtle ambient mineral-violet glow behind the centered empty-state Mitsuro mark.
pub fn ambient_brand_glow(key: &'static str, intensity: f32) -> El {
    el().key(key)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(32.0)
        .effect(EFFECT_AMBIENT_GLOW)
        .effect_bleed(40.0)
        .effect_data([intensity.clamp(0.0, 1.5), 0.0, 0.0, 0.0])
        .a11y_hidden()
}

fn build_fx_layer(mark: u32, data: [f32; 4], shape: Shape, time: f32) -> Option<(FxLayer, bool)> {
    match mark {
        EFFECT_LIQUID_GLASS_BAR => {
            let dark = data[0] > 0.5;
            let second = (data[2] > 0.0 && data[3] > 0.0)
                .then(|| Shape::circle(data[2], data[3], ROOT_BUTTON_SIZE * 0.42));
            let lens = mitsuro_lens_params(dark, LiquidGlassKind::Bar, data[1], second);
            Some((Fx::lens(lens).on(shape).at(time), false))
        }
        EFFECT_LIQUID_GLASS_CARD => {
            let dark = data[0] > 0.5;
            let lens = mitsuro_lens_params(dark, LiquidGlassKind::Card, data[1], None);
            Some((Fx::lens(lens).on(shape).at(time), false))
        }
        EFFECT_AMBIENT_GLOW => {
            let intensity = if data[0] > 0.0 { data[0] } else { 0.45 };
            let glow = GlowParams {
                style: GlowStyle::Soft,
                color: rgb(hex::ACCENT),
                core: rgb(hex::PULSE),
                radius: 34.0,
                intensity,
                occlusion: 0.10,
                ..GlowParams::default()
            };
            Some((Fx::glow(glow).on(shape).at(time), false))
        }
        _ => None,
    }
}

/// Custom Rune compositor driving Mitsuro's WGSL Liquid Glass lenses and bottom-edge
/// violet running line (ported from mobile's Skia `MitsuroLineBeam`).
#[derive(Default)]
pub struct MitsuroCompositor {
    fx: Option<FxRenderer>,
    line_beam: Option<LineBeamRenderer>,
    has_animated_fx: bool,
}

impl<S: 'static> Compositor<S> for MitsuroCompositor {
    fn animating(&self) -> bool {
        // Stay completely idle at 0% GPU when no active agent running line is mounted.
        self.has_animated_fx
    }

    fn render(&mut self, f: &mut Frame<'_, S>) {
        let (device, queue, size) = (f.device, f.queue, f.size);
        let t = f.rt.t as f32;
        let marks = &f.rt.marks;

        let mut slots_at: Vec<u32> = Vec::new();
        let mut layers: Vec<FxLayer> = Vec::new();
        let mut placements: Vec<FxSlot> = Vec::new();
        let mut beams: Vec<PreparedLineBeam> = Vec::new();
        let mut animated = false;

        for (index, inst) in f.rt.instances.iter().enumerate() {
            if inst.params[1] != KIND_EFFECT {
                continue;
            }
            let mark = marks.get(index).copied().unwrap_or(0) & 0xff;
            let k = inst.params[3].max(1e-3);
            let [x, y, w, h] = inst.rect.map(|v| v / k);
            let radius = inst.radii.iter().fold(0.0f32, |acc, v| acc.max(v.abs())) / k;

            if mark == EFFECT_RUNNING_LINE {
                animated = true;
                beams.push(PreparedLineBeam {
                    site_index: index as u32,
                    rect_px: inst.rect,
                    logical_size: [w, h],
                    border_radius: radius,
                    dark: inst.uv[0] > 0.5,
                    time: t,
                });
                continue;
            }

            let Some((layer, is_anim)) =
                build_fx_layer(mark, inst.uv, Shape::rounded(x, y, w, h, radius), t)
            else {
                continue;
            };
            animated |= is_anim;
            slots_at.push(index as u32);
            layers.push(layer);
            placements.push(FxSlot::default().scale(k).clip(inst.clip, inst.fade));
        }
        self.has_animated_fx = animated;

        let srgb_blend = f.srgb_blend();
        let fx = self
            .fx
            .get_or_insert_with(|| FxRenderer::new(device, f.format, FxOptions { dither: true }));
        fx.set_srgb_blend(srgb_blend);
        fx.add_format(device, wgpu::TextureFormat::Rgba16Float);
        fx.prepare_with_slots(
            device,
            queue,
            &FxFrame {
                viewport: [size.0, size.1],
                scale: 1.0,
                layers: &layers,
                backdrop: None,
                sources: &[],
            },
            &placements,
        );

        let line_beam = if !beams.is_empty() {
            let lb = self
                .line_beam
                .get_or_insert_with(|| LineBeamRenderer::new(device));
            lb.ensure_pipeline(device, f.format);
            lb.ensure_pipeline(device, wgpu::TextureFormat::Rgba16Float);
            Some(&*lb)
        } else {
            None
        };

        let clear = f.rt.clear_color();
        f.ui.prepare(device, queue, &mut f.rt.text.atlas, &f.rt.instances, size);
        f.ui.draw_with_backdrop(
            f.encoder,
            f.target,
            clear,
            &mut |phase, site: &EffectSite<'_>| {
                if let Some(beam) = beams.iter().find(|b| b.site_index == site.index) {
                    if let (EffectPhase::Draw(pass), Some(lb)) = (phase, line_beam) {
                        lb.draw(
                            queue,
                            pass,
                            site.format,
                            [size.0, size.1],
                            site.origin,
                            srgb_blend,
                            beam,
                        );
                    }
                    return;
                }
                let Some(layer_idx) = slots_at.iter().position(|n| *n == site.index) else {
                    return;
                };
                match phase {
                    EffectPhase::Backdrop(enc) => {
                        if let Some(bd) = site.backdrop {
                            fx.blur_backdrop(device, queue, enc, bd, layer_idx);
                        }
                    }
                    EffectPhase::Draw(pass) => {
                        fx.draw_layer_in(pass, site.format, site.origin, layer_idx);
                    }
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liquid_glass_optics_match_ios_geometry_and_dark_clear_tint() {
        let dark_bar = mitsuro_lens_params(true, LiquidGlassKind::Bar, 0.0, None);
        let light_bar = mitsuro_lens_params(false, LiquidGlassKind::Bar, 0.0, None);

        assert!(dark_bar.bevel > 10.0);
        assert!(dark_bar.depth > 12.0);
        assert!(dark_bar.dispersion > 0.0);
        assert!(dark_bar.magnification > 1.0);
        assert!((dark_bar.union_k - METABALL_SPACING * 2.5).abs() < 1e-4);
        assert_eq!(dark_bar.tint, rgb(hex::DARK_BACKGROUND));
        assert_eq!(light_bar.tint, rgb(hex::LIGHT_SURFACE_ELEVATED));
        assert!(dark_bar.tint_amount > light_bar.tint_amount);

        // Static Liquid Glass lenses are not animated.
        let shape = Shape::rounded(0.0, 0.0, 480.0, 64.0, COMPOSER_CORNER_RADIUS);
        let (_, bar_anim) =
            build_fx_layer(EFFECT_LIQUID_GLASS_BAR, [1.0, 0.42, 0.0, 0.0], shape, 0.0)
                .expect("bar layer");
        assert!(!bar_anim);
    }
}
