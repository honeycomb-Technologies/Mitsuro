//! Native WGSL port of Mitsuro mobile's Skia active running-line shader
//! (`apps/mobile/components/chat/border-beam/{MitsuroLineBeam.native.tsx,line-runtime.ts,line-spec.json}`).
//!
//! Renders the 3-layer violet bottom-edge beam (inner glow + crisp 1.5px bottom rim stroke +
//! soft upward violet bloom plumes) in a single GPU pass along the bottom edge of the desktop
//! window whenever an agent run is active, idling at 0% GPU when inactive.

use std::collections::HashMap;

/// Maximum blobs per layer (`inner` uses 9, `stroke` uses 10, `bloom` uses 8–9).
const MAX_BLOBS: usize = 12;
const RUN_LINE_DURATION_SECS: f32 = 3.1;
const ROTATE_HUE_SHIFT_PERIOD: f32 = 12.0;
const BLOOM_HUE_SHIFT_PERIOD: f32 = 8.0;
const BLOOM_HUE_RANGE_BONUS: f32 = 10.0;
const HUE_RANGE_DEGREES: f32 = 5.0;
const INNER_EDGE_MASK_PX: f32 = 22.0;
const BLOOM_BLUR_PX: f32 = 7.0;
const BORDER_WIDTH_PX: f32 = 2.0;

const LINE_BEAM_WGSL: &str = r#"
struct BeamBlob {
    geom: vec4<f32>,    // rx, ry, cx, cy
    color: vec4<f32>,   // r, g, b, a0
    stops_a: vec4<f32>, // p1, a1, p2, a2
    stops_b: vec4<f32>, // p3, 0, 0, 0
};

struct BeamLayer {
    geom_params: vec4<f32>, // geom_kind (0=stroke,1=inner/bloom), edge_mask_px, opacity, blur_px
    radial_a: vec4<f32>,    // cx, cy, rx, ry
    radial_b: vec4<f32>,    // mid_pos, mid_alpha, enabled, blob_count
    cm0: vec4<f32>,         // color matrix row 0 (xyz)
    cm1: vec4<f32>,         // color matrix row 1 (xyz)
    cm2: vec4<f32>,         // color matrix row 2 (xyz)
    blobs: array<BeamBlob, 12>,
};

struct LineBeamUniforms {
    viewport_origin: vec4<f32>, // vp_w_px, vp_h_px, origin_x_px, origin_y_px
    rect_px: vec4<f32>,         // x_px, y_px, w_px, h_px
    size_geom: vec4<f32>,       // logical_w, logical_h, border_radius, border_width
    flags: vec4<f32>,           // srgb_output, 0, 0, 0
    inner: BeamLayer,
    stroke: BeamLayer,
    bloom: BeamLayer,
};

@group(0) @binding(0)
var<uniform> u: LineBeamUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vid: u32) -> VsOut {
    let corners = array<vec2<f32>, 4>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
    );
    let uv = corners[vid];
    let px = u.rect_px.xy + uv * u.rect_px.zw - u.viewport_origin.zw;
    let ndc_x = (px.x / max(u.viewport_origin.x, 1.0)) * 2.0 - 1.0;
    let ndc_y = 1.0 - (px.y / max(u.viewport_origin.y, 1.0)) * 2.0;

    var out: VsOut;
    out.pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.local = uv * u.size_geom.xy;
    return out;
}

fn rounded_rect_sdf(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

fn src_over(src: vec4<f32>, dst: vec4<f32>) -> vec4<f32> {
    return src + dst * (1.0 - src.a);
}

fn stop_alpha(t: f32, a0: f32, p1: f32, a1: f32, p2: f32, a2: f32, p3: f32) -> f32 {
    if (t >= p3) { return 0.0; }
    if (t <= 0.0) { return a0; }
    if (t < p1) { return mix(a0, a1, t / max(p1, 0.0001)); }
    if (t < p2) { return mix(a1, a2, (t - p1) / max(p2 - p1, 0.0001)); }
    return mix(a2, 0.0, (t - p2) / max(p3 - p2, 0.0001));
}

fn srgb_to_linear_ch(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_ch(rgb.x),
        srgb_to_linear_ch(rgb.y),
        srgb_to_linear_ch(rgb.z),
    );
}

fn eval_layer(layer: BeamLayer, position: vec2<f32>) -> vec4<f32> {
    let opacity = clamp(layer.geom_params.z, 0.0, 1.0);
    if (opacity <= 0.0005) {
        return vec4<f32>(0.0);
    }

    let size = u.size_geom.xy;
    let radius = u.size_geom.z;
    let border_w = u.size_geom.w;
    let rect_origin = vec2<f32>(0.0, -size.y);
    let rect_size = vec2<f32>(size.x, size.y * 2.0);
    let rect_center = rect_origin + rect_size * 0.5;
    let rel = position - rect_center;

    let kind = i32(layer.geom_params.x + 0.5);
    let edge_mask_px = layer.geom_params.y;
    let blur_px = layer.geom_params.w;

    let outer_sdf = rounded_rect_sdf(rel, rect_size * 0.5, radius);
    var geom: f32 = 1.0;
    if (blur_px > 0.0) {
        geom = 1.0 - smoothstep(-blur_px, 1.5, outer_sdf);
    } else if (kind == 1) {
        geom = 1.0 - smoothstep(-1.0, 0.0, outer_sdf);
    } else {
        let outer_cov = 1.0 - smoothstep(-1.0, 0.0, outer_sdf);
        let inner_radius = max(radius - border_w, 0.0);
        let inner_sdf = rounded_rect_sdf(rel, rect_size * 0.5 - vec2<f32>(border_w), inner_radius);
        let inner_cov = 1.0 - smoothstep(-1.0, 0.0, inner_sdf);
        geom = max(outer_cov - inner_cov, 0.0);
    }
    if (geom <= 0.0005) {
        return vec4<f32>(0.0);
    }

    var mask: f32 = 1.0;
    if (kind == 1 && edge_mask_px > 0.0) {
        let lp = position - rect_origin;
        let ev = max(1.0 - lp.y / edge_mask_px, 1.0 - (rect_size.y - lp.y) / edge_mask_px);
        let eh = max(1.0 - lp.x / edge_mask_px, 1.0 - (rect_size.x - lp.x) / edge_mask_px);
        mask *= clamp(max(ev, 0.0) + max(eh, 0.0), 0.0, 1.0);
    }

    if (layer.radial_b.z > 0.5) {
        let rc = layer.radial_a.xy;
        let rxy = vec2<f32>(max(layer.radial_a.z + blur_px, 0.001), max(layer.radial_a.w + blur_px, 0.001));
        let t = length((position - rc) / rxy);
        let mid_pos = layer.radial_b.x;
        let mid_alpha = layer.radial_b.y;
        var rm: f32 = 0.0;
        if (t >= 1.0) {
            rm = 0.0;
        } else if (t < mid_pos) {
            rm = mix(1.0, mid_alpha, t / max(mid_pos, 0.0001));
        } else {
            rm = mix(mid_alpha, 0.0, (t - mid_pos) / max(1.0 - mid_pos, 0.0001));
        }
        mask *= rm;
    }
    if (mask <= 0.001) {
        return vec4<f32>(0.0);
    }

    var acc = vec4<f32>(0.0);
    let n_blobs = i32(layer.radial_b.w + 0.5);
    for (var i: i32 = 11; i >= 0; i = i - 1) {
        if (i < n_blobs) {
            let b = layer.blobs[i];
            let rx = max(b.geom.x + blur_px, 0.001);
            let ry = max(b.geom.y + blur_px, 0.001);
            let c = b.geom.zw;
            let t = length((position - c) / vec2<f32>(rx, ry));
            let alpha = stop_alpha(t, b.color.w, b.stops_a.x, b.stops_a.y, b.stops_a.z, b.stops_a.w, b.stops_b.x);
            if (alpha > 0.0) {
                let rgb = b.color.xyz;
                acc = src_over(vec4<f32>(rgb * alpha, alpha), acc);
            }
        }
    }

    if (acc.a <= 0.0001) {
        return vec4<f32>(0.0);
    }
    let straight = acc.rgb / acc.a;
    let filtered = clamp(
        vec3<f32>(
            dot(layer.cm0.xyz, straight),
            dot(layer.cm1.xyz, straight),
            dot(layer.cm2.xyz, straight),
        ),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    let final_a = acc.a * geom * mask * opacity;
    return vec4<f32>(filtered * final_a, final_a);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let inner_col = eval_layer(u.inner, in.local);
    let stroke_col = eval_layer(u.stroke, in.local);
    let bloom_col = eval_layer(u.bloom, in.local);

    var combined = src_over(stroke_col, inner_col);
    combined = src_over(bloom_col, combined);
    if (combined.a <= 0.0005) {
        return vec4<f32>(0.0);
    }
    let straight_srgb = clamp(combined.rgb / combined.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let out_rgb = select(srgb_to_linear(straight_srgb), straight_srgb, u.flags.x > 0.5);
    return vec4<f32>(out_rgb * combined.a, combined.a);
}
"#;

#[derive(Clone, Copy)]
struct SimpleBlobSpec {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    w: f32,
    h: f32,
    ox: f32,
    oy: f32,
}

#[derive(Clone, Copy)]
enum BloomMult {
    Spike,
    Spike2,
    InvSpike,
    InvSpike2,
    H,
    W,
}

#[derive(Clone, Copy)]
struct BloomBlobSpec {
    x_pct: Option<f32>,
    y_off: f32,
    w_base: f32,
    w_mult: BloomMult,
    h_base: f32,
    h_mult: BloomMult,
    rgb: [f32; 3],
    stops: [(f32, f32); 4], // (pos, alpha); stop_count controls 3 vs 4
    stop_count: usize,
}

#[derive(Clone, Copy)]
struct FrameValues {
    x: f32,
    w: f32,
    h: f32,
    spike: f32,
    spike2: f32,
    edge: f32,
}

#[derive(Clone, Copy, Default)]
struct BlobGpu {
    geom: [f32; 4],
    color: [f32; 4],
    stops_a: [f32; 4],
    stops_b: [f32; 4],
}

#[derive(Clone, Copy, Default)]
struct LayerGpu {
    geom_params: [f32; 4],
    radial_a: [f32; 4],
    radial_b: [f32; 4],
    cm0: [f32; 4],
    cm1: [f32; 4],
    cm2: [f32; 4],
    blobs: [BlobGpu; MAX_BLOBS],
}

/// CPU-prepared draw record for one bottom-edge active line beam instance.
#[derive(Clone)]
pub(crate) struct PreparedLineBeam {
    pub site_index: u32,
    pub rect_px: [f32; 4],
    pub logical_size: [f32; 2],
    pub border_radius: f32,
    pub dark: bool,
    pub time: f32,
}

/// GPU pipeline + uniform renderer for Mitsuro's bottom-edge violet running line.
pub(crate) struct LineBeamRenderer {
    shader: wgpu::ShaderModule,
    bgl: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
}

impl LineBeamRenderer {
    const UNIFORM_BYTES: usize = (4 + 3 * (6 + MAX_BLOBS * 4)) * 16;

    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mitsuro line beam wgsl"),
            source: wgpu::ShaderSource::Wgsl(LINE_BEAM_WGSL.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mitsuro line beam bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(Self::UNIFORM_BYTES as u64),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mitsuro line beam layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mitsuro line beam uniforms"),
            size: Self::UNIFORM_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mitsuro line beam bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });
        Self {
            shader,
            bgl,
            layout,
            uniform_buf,
            bind_group,
            pipelines: HashMap::new(),
        }
    }

    pub(crate) fn ensure_pipeline(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        let _ = &self.bgl;
        self.pipelines.entry(format).or_insert_with(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("mitsuro line beam pipeline"),
                layout: Some(&self.layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
    }

    pub(crate) fn draw(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        format: wgpu::TextureFormat,
        viewport_px: [u32; 2],
        origin_px: [f32; 2],
        srgb_blend: bool,
        beam: &PreparedLineBeam,
    ) {
        let Some(pipeline) = self.pipelines.get(&format) else {
            return;
        };
        let bytes = encode_line_beam_uniforms(viewport_px, origin_px, srgb_blend, beam);
        queue.write_buffer(&self.uniform_buf, 0, &bytes);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..4, 0..1);
    }
}

fn push_vec4(out: &mut Vec<u8>, v: [f32; 4]) {
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
}

fn push_layer(out: &mut Vec<u8>, layer: &LayerGpu) {
    push_vec4(out, layer.geom_params);
    push_vec4(out, layer.radial_a);
    push_vec4(out, layer.radial_b);
    push_vec4(out, layer.cm0);
    push_vec4(out, layer.cm1);
    push_vec4(out, layer.cm2);
    for blob in &layer.blobs {
        push_vec4(out, blob.geom);
        push_vec4(out, blob.color);
        push_vec4(out, blob.stops_a);
        push_vec4(out, blob.stops_b);
    }
}

fn simple_blob(rx: f32, ry: f32, cx: f32, cy: f32, r: f32, g: f32, b: f32, a: f32) -> BlobGpu {
    BlobGpu {
        geom: [rx, ry, cx, cy],
        color: [r, g, b, a],
        stops_a: [1.0 / 3.0, a * (2.0 / 3.0), 2.0 / 3.0, a / 3.0],
        stops_b: [1.0, 0.0, 0.0, 0.0],
    }
}

fn stops_blob(rx: f32, ry: f32, cx: f32, cy: f32, rgb: [f32; 3], stops: &[(f32, f32)]) -> BlobGpu {
    let a0 = stops.first().map(|s| s.1).unwrap_or(0.0);
    let (p1, a1, p2, a2, p3) = if stops.len() == 3 {
        let mid_p = (stops[1].0 + stops[2].0) * 0.5;
        let mid_a = stops[1].1 * 0.5;
        (stops[1].0, stops[1].1, mid_p, mid_a, stops[2].0)
    } else if stops.len() >= 4 {
        (stops[1].0, stops[1].1, stops[2].0, stops[2].1, stops[3].0)
    } else {
        let end = stops.get(1).map(|s| s.0).unwrap_or(1.0);
        (
            end / 3.0,
            a0 * (2.0 / 3.0),
            (2.0 * end) / 3.0,
            a0 / 3.0,
            end,
        )
    };
    BlobGpu {
        geom: [rx, ry, cx, cy],
        color: [rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0, a0],
        stops_a: [p1, a1, p2, a2],
        stops_b: [p3, 0.0, 0.0, 0.0],
    }
}

fn ping_pong(phase: f32) -> f32 {
    (1.0 - (2.0 * std::f32::consts::PI * phase).cos()) * 0.5
}

fn css_ease_in_out(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let mut low = 0.0_f32;
    let mut high = 1.0_f32;
    let mut t = x;
    for _ in 0..12 {
        let inv = 1.0 - t;
        let bx = 3.0 * inv * inv * t * 0.42 + 3.0 * inv * t * t * 0.58 + t * t * t;
        if bx < x {
            low = t;
        } else {
            high = t;
        }
        t = (low + high) * 0.5;
    }
    let inv = 1.0 - t;
    3.0 * inv * t * t + t * t * t
}

fn sample_keyframes(table: &[(f32, f32)], progress: f32, ease: bool) -> f32 {
    let pct = progress.rem_euclid(1.0) * 100.0;
    if pct <= table[0].0 {
        return table[0].1;
    }
    for pair in table.windows(2) {
        let (sp, sv) = pair[0];
        let (ep, ev) = pair[1];
        if pct <= ep {
            let frac = if ep > sp { (pct - sp) / (ep - sp) } else { 1.0 };
            let interp = if ease { css_ease_in_out(frac) } else { frac };
            return sv + (ev - sv) * interp;
        }
    }
    table.last().map(|p| p.1).unwrap_or(0.0)
}

fn line_frame_values(time_secs: f32) -> FrameValues {
    const TRAVEL_X: &[(f32, f32)] = &[
        (0.0, 0.06),
        (10.0, 0.15),
        (20.0, 0.25),
        (30.0, 0.35),
        (40.0, 0.44),
        (50.0, 0.50),
        (60.0, 0.56),
        (70.0, 0.65),
        (80.0, 0.75),
        (90.0, 0.85),
        (100.0, 0.94),
    ];
    const TRAVEL_W: &[(f32, f32)] = &[
        (0.0, 0.5),
        (10.0, 0.8),
        (20.0, 1.1),
        (30.0, 1.3),
        (40.0, 1.45),
        (50.0, 1.5),
        (60.0, 1.45),
        (70.0, 1.3),
        (80.0, 1.1),
        (90.0, 0.8),
        (100.0, 0.5),
    ];
    const EDGE_FADE: &[(f32, f32)] = &[
        (0.0, 0.0),
        (12.5, 0.0),
        (32.5, 1.0),
        (67.5, 1.0),
        (87.5, 0.0),
        (100.0, 0.0),
    ];
    const BREATHE: &[(f32, f32)] = &[
        (0.0, 0.8),
        (25.0, 1.25),
        (55.0, 0.85),
        (80.0, 1.3),
        (100.0, 0.8),
    ];
    const SPIKE: &[(f32, f32)] = &[
        (0.0, 0.8),
        (25.0, 1.3),
        (50.0, 0.9),
        (75.0, 1.4),
        (100.0, 0.8),
    ];
    const SPIKE2: &[(f32, f32)] = &[
        (0.0, 1.2),
        (25.0, 0.7),
        (50.0, 1.4),
        (75.0, 0.8),
        (100.0, 1.2),
    ];

    // Offset by half a cycle so t = 0.0 (static snapshots) sits at the center peak
    // just like mobile's `frozenClock = duration / 2`, while live playback sweeps smoothly.
    let t = time_secs + RUN_LINE_DURATION_SECS * 0.5;
    let d = RUN_LINE_DURATION_SECS;
    FrameValues {
        x: sample_keyframes(TRAVEL_X, t / d, false),
        w: sample_keyframes(TRAVEL_W, t / d, false),
        h: sample_keyframes(BREATHE, t / (d * 1.3), true),
        spike: sample_keyframes(SPIKE, t / (d * 1.33), true),
        spike2: sample_keyframes(SPIKE2, t / (d * 1.7), true),
        edge: sample_keyframes(EDGE_FADE, t / d, false),
    }
}

fn composed_filter_matrix(hue_deg: f32, brightness: f32, saturation: f32) -> [f32; 9] {
    let rad = hue_deg.to_radians();
    let cos = rad.cos();
    let sin = rad.sin();
    let hue = [
        (0.213 + cos * 0.787 - sin * 0.213) * brightness,
        (0.715 - cos * 0.715 - sin * 0.715) * brightness,
        (0.072 - cos * 0.072 + sin * 0.928) * brightness,
        (0.213 - cos * 0.213 + sin * 0.143) * brightness,
        (0.715 + cos * 0.285 + sin * 0.140) * brightness,
        (0.072 - cos * 0.072 - sin * 0.283) * brightness,
        (0.213 - cos * 0.213 - sin * 0.787) * brightness,
        (0.715 - cos * 0.715 + sin * 0.715) * brightness,
        (0.072 + cos * 0.928 + sin * 0.072) * brightness,
    ];
    let sat = [
        0.213 + 0.787 * saturation,
        0.715 - 0.715 * saturation,
        0.072 - 0.072 * saturation,
        0.213 - 0.213 * saturation,
        0.715 + 0.285 * saturation,
        0.072 - 0.072 * saturation,
        0.213 - 0.213 * saturation,
        0.715 - 0.715 * saturation,
        0.072 + 0.928 * saturation,
    ];
    let mut out = [0.0_f32; 9];
    for r in 0..3 {
        for c in 0..3 {
            let mut sum = 0.0;
            for k in 0..3 {
                sum += sat[r * 3 + k] * hue[k * 3 + c];
            }
            out[r * 3 + c] = sum;
        }
    }
    out
}

fn eval_mult(m: BloomMult, v: FrameValues) -> f32 {
    match m {
        BloomMult::Spike => v.spike,
        BloomMult::Spike2 => v.spike2,
        BloomMult::InvSpike => 2.0 - v.spike,
        BloomMult::InvSpike2 => 2.0 - v.spike2,
        BloomMult::H => v.h,
        BloomMult::W => v.w,
    }
}

fn encode_line_beam_uniforms(
    viewport_px: [u32; 2],
    origin_px: [f32; 2],
    srgb_blend: bool,
    beam: &PreparedLineBeam,
) -> Vec<u8> {
    let w = beam.logical_size[0].max(1.0);
    let h = beam.logical_size[1].max(1.0);
    // Scale horizontal spread proportionally for wide desktop windows and keep vertical
    // plume height bounded cleanly to the bottom window edge below the floating composer.
    let h_scale = (w / 320.0).clamp(1.2, 3.6);
    let v_scale = (h / 56.0).clamp(0.45, 1.0);
    let values = line_frame_values(beam.time);
    let beam_x = values.x * w;

    let (strength, brightness, saturation, stroke_op, inner_op, bloom_op) = if beam.dark {
        (0.92_f32, 1.15_f32, 1.20_f32, 0.94_f32, 0.62_f32, 0.56_f32)
    } else {
        (0.80_f32, 1.02_f32, 1.32_f32, 0.58_f32, 0.46_f32, 0.42_f32)
    };

    let t_shifted = beam.time + RUN_LINE_DURATION_SECS * 0.5;
    let base_hue = -HUE_RANGE_DEGREES
        + 2.0 * HUE_RANGE_DEGREES * ping_pong(t_shifted / ROTATE_HUE_SHIFT_PERIOD);
    let cm_base = composed_filter_matrix(base_hue, brightness, saturation);

    let bloom_hue_range = HUE_RANGE_DEGREES + BLOOM_HUE_RANGE_BONUS;
    let bloom_hue =
        -bloom_hue_range + 2.0 * bloom_hue_range * ping_pong(t_shifted / BLOOM_HUE_SHIFT_PERIOD);
    let cm_bloom = composed_filter_matrix(bloom_hue, brightness, saturation);

    // 1. Inner glow layer
    let mut inner = LayerGpu {
        geom_params: [
            1.0,
            INNER_EDGE_MASK_PX,
            values.edge * strength * inner_op,
            0.0,
        ],
        radial_a: [
            beam_x,
            h,
            78.0 * values.w * h_scale,
            46.0 * values.h * v_scale,
        ],
        radial_b: [0.45, 0.5, 1.0, INNER_BLOBS.len() as f32],
        cm0: [cm_base[0], cm_base[1], cm_base[2], 0.0],
        cm1: [cm_base[3], cm_base[4], cm_base[5], 0.0],
        cm2: [cm_base[6], cm_base[7], cm_base[8], 0.0],
        blobs: [BlobGpu::default(); MAX_BLOBS],
    };
    for (idx, b) in INNER_BLOBS.iter().enumerate() {
        inner.blobs[idx] = simple_blob(
            b.w * values.w * h_scale,
            b.h * values.h * v_scale,
            beam_x + b.ox * h_scale,
            h - b.oy.abs() * v_scale,
            b.r / 255.0,
            b.g / 255.0,
            b.b / 255.0,
            b.a,
        );
    }

    // 2. Crisp bottom-edge stroke layer
    let stroke_specs = if beam.dark {
        STROKE_BLOBS_DARK
    } else {
        STROKE_BLOBS_LIGHT
    };
    let mut stroke = LayerGpu {
        geom_params: [0.0, 0.0, values.edge * strength * stroke_op, 0.0],
        radial_a: [
            beam_x,
            h,
            86.0 * values.w * h_scale,
            46.0 * values.h * v_scale,
        ],
        radial_b: [0.45, 0.5, 1.0, (1 + stroke_specs.len()) as f32],
        cm0: [cm_base[0], cm_base[1], cm_base[2], 0.0],
        cm1: [cm_base[3], cm_base[4], cm_base[5], 0.0],
        cm2: [cm_base[6], cm_base[7], cm_base[8], 0.0],
        blobs: [BlobGpu::default(); MAX_BLOBS],
    };
    stroke.blobs[0] = if beam.dark {
        stops_blob(
            24.0 * values.w * h_scale,
            28.0 * values.h * v_scale,
            beam_x,
            h + 2.0,
            [164.0, 102.0, 218.0],
            &[(0.0, 0.38), (0.30, 0.12), (0.65, 0.0)],
        )
    } else {
        stops_blob(
            35.0 * values.w * h_scale,
            28.0 * values.h * v_scale,
            beam_x,
            h + 2.0,
            [0.0, 0.0, 0.0],
            &[(0.0, 0.60), (0.35, 0.25), (0.70, 0.0)],
        )
    };
    for (idx, b) in stroke_specs.iter().enumerate() {
        stroke.blobs[idx + 1] = simple_blob(
            b.w * values.w * h_scale,
            b.h * values.h * v_scale,
            beam_x + b.ox * h_scale,
            h + b.oy,
            b.r / 255.0,
            b.g / 255.0,
            b.b / 255.0,
            b.a,
        );
    }

    // 3. Soft violet upward bloom layer (Gaussian blur approximated analytically)
    let bloom_specs = if beam.dark {
        BLOOM_BLOBS_DARK
    } else {
        BLOOM_BLOBS_LIGHT
    };
    let mut bloom = LayerGpu {
        geom_params: [1.0, 0.0, values.edge * strength * bloom_op, BLOOM_BLUR_PX],
        radial_a: [
            beam_x,
            h,
            92.0 * values.w * h_scale,
            56.0 * values.h * v_scale,
        ],
        radial_b: [0.35, 0.5, 1.0, bloom_specs.len() as f32],
        cm0: [cm_bloom[0], cm_bloom[1], cm_bloom[2], 0.0],
        cm1: [cm_bloom[3], cm_bloom[4], cm_bloom[5], 0.0],
        cm2: [cm_bloom[6], cm_bloom[7], cm_bloom[8], 0.0],
        blobs: [BlobGpu::default(); MAX_BLOBS],
    };
    for (idx, b) in bloom_specs.iter().enumerate() {
        let cx = b.x_pct.map(|p| (p / 100.0) * w).unwrap_or(beam_x);
        let bw = b.w_base * eval_mult(b.w_mult, values) * h_scale;
        let bh = b.h_base * eval_mult(b.h_mult, values) * v_scale * 0.65;
        bloom.blobs[idx] = stops_blob(
            cx_w(bw),
            bh.max(4.0),
            cx,
            h + b.y_off,
            b.rgb,
            &b.stops[..b.stop_count],
        );
    }

    let mut out = Vec::with_capacity(LineBeamRenderer::UNIFORM_BYTES);
    push_vec4(
        &mut out,
        [
            viewport_px[0] as f32,
            viewport_px[1] as f32,
            origin_px[0],
            origin_px[1],
        ],
    );
    push_vec4(&mut out, beam.rect_px);
    push_vec4(&mut out, [w, h, beam.border_radius, BORDER_WIDTH_PX]);
    push_vec4(
        &mut out,
        [if srgb_blend { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
    );
    push_layer(&mut out, &inner);
    push_layer(&mut out, &stroke);
    push_layer(&mut out, &bloom);
    debug_assert_eq!(out.len(), LineBeamRenderer::UNIFORM_BYTES);
    out
}

#[inline]
fn cx_w(bw: f32) -> f32 {
    bw.max(0.5)
}

const STROKE_BLOBS_DARK: &[SimpleBlobSpec] = &[
    SimpleBlobSpec {
        r: 117.0,
        g: 78.0,
        b: 168.0,
        a: 1.0,
        w: 36.0,
        h: 36.0,
        ox: 0.0,
        oy: 2.0,
    },
    SimpleBlobSpec {
        r: 136.0,
        g: 92.0,
        b: 192.0,
        a: 1.0,
        w: 30.0,
        h: 32.0,
        ox: 39.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 169.0,
        g: 132.0,
        b: 214.0,
        a: 1.0,
        w: 33.0,
        h: 28.0,
        ox: -36.0,
        oy: 2.0,
    },
    SimpleBlobSpec {
        r: 151.0,
        g: 102.0,
        b: 202.0,
        a: 1.0,
        w: 29.0,
        h: 34.0,
        ox: -54.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 168.0,
        g: 116.0,
        b: 218.0,
        a: 1.0,
        w: 27.0,
        h: 30.0,
        ox: 51.0,
        oy: -1.0,
    },
    SimpleBlobSpec {
        r: 125.0,
        g: 82.0,
        b: 178.0,
        a: 1.0,
        w: 36.0,
        h: 24.0,
        ox: 21.0,
        oy: 1.0,
    },
    SimpleBlobSpec {
        r: 104.0,
        g: 69.0,
        b: 157.0,
        a: 1.0,
        w: 30.0,
        h: 22.0,
        ox: -21.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 78.0,
        g: 52.0,
        b: 122.0,
        a: 1.0,
        w: 25.0,
        h: 28.0,
        ox: 66.0,
        oy: 1.0,
    },
    SimpleBlobSpec {
        r: 181.0,
        g: 142.0,
        b: 220.0,
        a: 1.0,
        w: 23.0,
        h: 30.0,
        ox: -66.0,
        oy: -1.0,
    },
];

const STROKE_BLOBS_LIGHT: &[SimpleBlobSpec] = &[
    SimpleBlobSpec {
        r: 91.0,
        g: 56.0,
        b: 133.0,
        a: 1.0,
        w: 45.0,
        h: 36.0,
        ox: 0.0,
        oy: 2.0,
    },
    SimpleBlobSpec {
        r: 108.0,
        g: 70.0,
        b: 153.0,
        a: 1.0,
        w: 35.0,
        h: 32.0,
        ox: 65.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 126.0,
        g: 86.0,
        b: 170.0,
        a: 1.0,
        w: 40.0,
        h: 28.0,
        ox: -60.0,
        oy: 2.0,
    },
    SimpleBlobSpec {
        r: 116.0,
        g: 75.0,
        b: 162.0,
        a: 1.0,
        w: 35.0,
        h: 34.0,
        ox: -90.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 154.0,
        g: 113.0,
        b: 192.0,
        a: 1.0,
        w: 38.0,
        h: 30.0,
        ox: 85.0,
        oy: -1.0,
    },
    SimpleBlobSpec {
        r: 101.0,
        g: 61.0,
        b: 144.0,
        a: 1.0,
        w: 50.0,
        h: 24.0,
        ox: 35.0,
        oy: 1.0,
    },
    SimpleBlobSpec {
        r: 83.0,
        g: 50.0,
        b: 127.0,
        a: 1.0,
        w: 40.0,
        h: 22.0,
        ox: -35.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 67.0,
        g: 43.0,
        b: 103.0,
        a: 1.0,
        w: 35.0,
        h: 28.0,
        ox: 110.0,
        oy: 1.0,
    },
    SimpleBlobSpec {
        r: 139.0,
        g: 94.0,
        b: 181.0,
        a: 1.0,
        w: 30.0,
        h: 30.0,
        ox: -110.0,
        oy: -1.0,
    },
];

const INNER_BLOBS: &[SimpleBlobSpec] = &[
    SimpleBlobSpec {
        r: 117.0,
        g: 78.0,
        b: 168.0,
        a: 0.44,
        w: 33.0,
        h: 30.0,
        ox: 0.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 136.0,
        g: 92.0,
        b: 192.0,
        a: 0.36,
        w: 24.0,
        h: 26.0,
        ox: 39.0,
        oy: -3.0,
    },
    SimpleBlobSpec {
        r: 169.0,
        g: 132.0,
        b: 214.0,
        a: 0.40,
        w: 27.0,
        h: 24.0,
        ox: -36.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 151.0,
        g: 102.0,
        b: 202.0,
        a: 0.36,
        w: 23.0,
        h: 28.0,
        ox: -54.0,
        oy: -2.0,
    },
    SimpleBlobSpec {
        r: 168.0,
        g: 116.0,
        b: 218.0,
        a: 0.42,
        w: 24.0,
        h: 24.0,
        ox: 51.0,
        oy: -1.0,
    },
    SimpleBlobSpec {
        r: 125.0,
        g: 82.0,
        b: 178.0,
        a: 0.38,
        w: 30.0,
        h: 20.0,
        ox: 21.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 104.0,
        g: 69.0,
        b: 157.0,
        a: 0.34,
        w: 25.0,
        h: 18.0,
        ox: -21.0,
        oy: -2.0,
    },
    SimpleBlobSpec {
        r: 78.0,
        g: 52.0,
        b: 122.0,
        a: 0.36,
        w: 21.0,
        h: 24.0,
        ox: 66.0,
        oy: 0.0,
    },
    SimpleBlobSpec {
        r: 181.0,
        g: 142.0,
        b: 220.0,
        a: 0.44,
        w: 18.0,
        h: 26.0,
        ox: -66.0,
        oy: -1.0,
    },
];

const BLOOM_BLOBS_DARK: &[BloomBlobSpec] = &[
    BloomBlobSpec {
        x_pct: Some(8.0),
        y_off: -2.0,
        w_base: 0.8,
        w_mult: BloomMult::Spike,
        h_base: 92.0,
        h_mult: BloomMult::H,
        rgb: [166.0, 132.0, 207.0],
        stops: [(0.0, 1.0), (0.3, 1.0), (0.88, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(22.0),
        y_off: -4.0,
        w_base: 10.0,
        w_mult: BloomMult::Spike2,
        h_base: 35.0,
        h_mult: BloomMult::H,
        rgb: [136.0, 92.0, 192.0],
        stops: [(0.0, 0.98), (0.5, 0.49), (0.95, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(36.0),
        y_off: -3.0,
        w_base: 2.0,
        w_mult: BloomMult::InvSpike,
        h_base: 72.0,
        h_mult: BloomMult::H,
        rgb: [123.0, 85.0, 179.0],
        stops: [(0.0, 1.0), (0.4, 1.0), (0.9, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(50.0),
        y_off: -2.0,
        w_base: 14.0,
        w_mult: BloomMult::Spike2,
        h_base: 28.0,
        h_mult: BloomMult::H,
        rgb: [168.0, 116.0, 218.0],
        stops: [(0.0, 0.59), (0.55, 0.29), (0.96, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(64.0),
        y_off: -4.0,
        w_base: 1.2,
        w_mult: BloomMult::InvSpike2,
        h_base: 85.0,
        h_mult: BloomMult::H,
        rgb: [145.0, 98.0, 196.0],
        stops: [(0.0, 1.0), (0.35, 1.0), (0.89, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(78.0),
        y_off: -2.0,
        w_base: 7.0,
        w_mult: BloomMult::Spike,
        h_base: 45.0,
        h_mult: BloomMult::H,
        rgb: [125.0, 82.0, 178.0],
        stops: [(0.0, 0.91), (0.48, 0.45), (0.94, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(92.0),
        y_off: -3.0,
        w_base: 0.6,
        w_mult: BloomMult::InvSpike,
        h_base: 60.0,
        h_mult: BloomMult::H,
        rgb: [114.0, 80.0, 160.0],
        stops: [(0.0, 1.0), (0.42, 1.0), (0.91, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: None,
        y_off: 1.0,
        w_base: 21.0,
        w_mult: BloomMult::Spike,
        h_base: 15.0,
        h_mult: BloomMult::Spike2,
        rgb: [175.0, 120.0, 225.0],
        stops: [(0.0, 1.0), (0.2, 0.9), (0.5, 0.5), (1.0, 0.0)],
        stop_count: 4,
    },
    BloomBlobSpec {
        x_pct: None,
        y_off: 0.0,
        w_base: 42.0,
        w_mult: BloomMult::W,
        h_base: 40.0,
        h_mult: BloomMult::H,
        rgb: [145.0, 90.0, 205.0],
        stops: [(0.0, 0.3), (0.25, 0.12), (0.55, 0.03), (0.8, 0.0)],
        stop_count: 4,
    },
];

const BLOOM_BLOBS_LIGHT: &[BloomBlobSpec] = &[
    BloomBlobSpec {
        x_pct: Some(8.0),
        y_off: -2.0,
        w_base: 0.8,
        w_mult: BloomMult::Spike,
        h_base: 92.0,
        h_mult: BloomMult::H,
        rgb: [91.0, 56.0, 133.0],
        stops: [(0.0, 1.0), (0.3, 0.85), (0.88, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(22.0),
        y_off: -4.0,
        w_base: 10.0,
        w_mult: BloomMult::Spike2,
        h_base: 35.0,
        h_mult: BloomMult::H,
        rgb: [154.0, 113.0, 192.0],
        stops: [(0.0, 1.0), (0.5, 0.7), (0.95, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(36.0),
        y_off: -3.0,
        w_base: 2.0,
        w_mult: BloomMult::InvSpike,
        h_base: 72.0,
        h_mult: BloomMult::H,
        rgb: [99.0, 65.0, 151.0],
        stops: [(0.0, 1.0), (0.4, 0.8), (0.9, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(50.0),
        y_off: -2.0,
        w_base: 14.0,
        w_mult: BloomMult::Spike2,
        h_base: 28.0,
        h_mult: BloomMult::H,
        rgb: [104.0, 68.0, 145.0],
        stops: [(0.0, 0.7), (0.55, 0.46), (0.96, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(64.0),
        y_off: -4.0,
        w_base: 1.2,
        w_mult: BloomMult::InvSpike2,
        h_base: 85.0,
        h_mult: BloomMult::H,
        rgb: [118.0, 79.0, 169.0],
        stops: [(0.0, 1.0), (0.35, 0.82), (0.89, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(78.0),
        y_off: -2.0,
        w_base: 7.0,
        w_mult: BloomMult::Spike,
        h_base: 45.0,
        h_mult: BloomMult::H,
        rgb: [139.0, 94.0, 181.0],
        stops: [(0.0, 1.0), (0.48, 0.7), (0.94, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: Some(92.0),
        y_off: -3.0,
        w_base: 1.0,
        w_mult: BloomMult::InvSpike,
        h_base: 60.0,
        h_mult: BloomMult::H,
        rgb: [69.0, 43.0, 108.0],
        stops: [(0.0, 1.0), (0.42, 0.78), (0.91, 0.0), (0.0, 0.0)],
        stop_count: 3,
    },
    BloomBlobSpec {
        x_pct: None,
        y_off: 0.0,
        w_base: 50.0,
        w_mult: BloomMult::W,
        h_base: 32.0,
        h_mult: BloomMult::H,
        rgb: [0.0, 0.0, 0.0],
        stops: [(0.0, 0.5), (0.3, 0.18), (0.6, 0.03), (0.85, 0.0)],
        stop_count: 4,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_beam_uniform_buffer_has_exact_wgsl_size_and_peak_at_t0() {
        let vals = line_frame_values(0.0);
        assert!((vals.x - 0.5).abs() < 1e-4);
        assert!((vals.edge - 1.0).abs() < 1e-4);

        let beam = PreparedLineBeam {
            site_index: 0,
            rect_px: [0.0, 836.0, 1400.0, 64.0],
            logical_size: [1400.0, 64.0],
            border_radius: 12.0,
            dark: true,
            time: 0.0,
        };
        let encoded = encode_line_beam_uniforms([1400, 900], [0.0, 0.0], false, &beam);
        assert_eq!(encoded.len(), LineBeamRenderer::UNIFORM_BYTES);
    }
}
