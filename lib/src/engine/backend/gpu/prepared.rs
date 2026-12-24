//! Prepared-scene data structures, gradient packing and
//! scene-support classification for the Vulkan backend.
//!
//! Extracted from `mod.rs` in KPA-II.6 (mechanical move; no
//! behavior change): prepared glyph/run/path records, layer
//! descriptor sets, gradient attribute packing and the
//! unsupported-operation classifier shared with strict mode.

use super::vulkan::ffi::*;
use crate::Color;
use crate::core::{ColorA, Paint, Premultiplied, Rect, Transform2D};
use crate::engine::commands::DrawCommand;
use crate::engine::surface::Clip;

/// First unsupported operation in a scene, or None when
/// the GPU backend can execute it all. Single source of
/// truth for strict-GPU rejection, diagnostics and tests.
/// (`density` is kept for signature stability with older
/// callers; support no longer depends on it.)
#[cfg(test)]
pub(crate) fn scene_unsupported_op(
    commands: &[DrawCommand],
    density: f32,
    logical: (usize, usize),
    physical: (usize, usize),
) -> Option<&'static str> {
    scene_unsupported_op_budget(
        commands,
        density,
        logical,
        physical,
        super::composition::MAX_POOL_BYTES,
        super::composition::MAX_POOL_ENTRIES,
    )
}

pub(crate) fn scene_unsupported_op_budget(
    commands: &[DrawCommand],
    density: f32,
    logical: (usize, usize),
    physical: (usize, usize),
    pool_max_bytes: usize,
    pool_max_entries: usize,
) -> Option<&'static str> {
    // Clip-kind stack (true = transformed): stencil depth
    // is an 8-bit counter; nesting beyond the limit below
    // is rejected explicitly instead of clamping silently.
    let mut clip_kinds: Vec<bool> = Vec::new();
    let mut axis_stack: Vec<Clip> = Vec::new();
    let mut layer_bytes: Vec<u64> = Vec::new();
    let mut open_bytes: u64 = 0;
    let mut entry_estimate: u64 = 0;
    let mut seen_opacity_mask = false;
    let effective_axis = |stack: &[Clip]| {
        let mut clip = Clip {
            left: 0,
            top: 0,
            right: logical.0,
            bottom: logical.1,
        };
        for entry in stack {
            clip.left = clip.left.max(entry.left);
            clip.top = clip.top.max(entry.top);
            clip.right = clip.right.min(entry.right);
            clip.bottom = clip.bottom.min(entry.bottom);
        }
        clip
    };
    for command in commands {
        let unsupported = match command {
            DrawCommand::Clear(_) | DrawCommand::FillRoundedRect { .. } => None,
            DrawCommand::PushClip(clip) => {
                clip_kinds.push(false);
                axis_stack.push(*clip);
                None
            }
            DrawCommand::PopClip => {
                clip_kinds.pop();
                axis_stack.pop();
                None
            }
            DrawCommand::PushTransformedClip { rect, transform } => {
                let depth = clip_kinds.iter().filter(|&&t| t).count();
                clip_kinds.push(true);
                let bounds = transform.map_rect(*rect);
                axis_stack.push(Clip {
                    left: bounds.x.floor().max(0.0) as usize,
                    top: bounds.y.floor().max(0.0) as usize,
                    right: bounds.right().ceil().max(0.0) as usize,
                    bottom: bounds.bottom().ceil().max(0.0) as usize,
                });
                if depth >= 200 {
                    Some("TransformedClip")
                } else {
                    None
                }
            }
            DrawCommand::DrawImage { .. }
            | DrawCommand::DrawSpatial { .. }
            | DrawCommand::DrawText { .. } => None,
            DrawCommand::DrawShadow { .. } => {
                if !layer_bytes.is_empty() {
                    entry_estimate += 2;
                }
                if entry_estimate > (pool_max_entries / 2) as u64 {
                    Some("DrawShadow")
                } else {
                    None
                }
            }
            DrawCommand::DrawPath {
                path,
                transform,
                paint,
            } => {
                // All seven blend modes are supported
                // (advanced modes via snapshot blending).
                let ok = paint.is_finite()
                    && path.is_finite()
                    && gradient_stop_count(paint) <= 8
                    && pack_gradient(paint, *transform).is_some();
                if ok { None } else { Some("DrawPath") }
            }
            DrawCommand::BeginLayer { options, bounds } => {
                let bad_bounds = bounds.is_some_and(|b| {
                    !(b.x.is_finite()
                        && b.y.is_finite()
                        && b.width.is_finite()
                        && b.height.is_finite())
                });
                if !options.is_finite()
                    || bad_bounds
                    || layer_bytes.len() >= super::composition::MAX_LAYER_DEPTH
                {
                    Some("BeginLayer")
                } else {
                    let axis = effective_axis(&axis_stack);
                    let (_, _, w, h) = super::composition::layer_bounds(
                        *bounds, *options, axis, density, physical,
                    );
                    if (w as u64) * (h as u64) > super::composition::MAX_LAYER_PIXELS as u64 {
                        Some("BeginLayer")
                    } else {
                        let mut est = (w as u64) * (h as u64) * 12;
                        if options.filter.is_some() {
                            est *= 4;
                        }
                        open_bytes += est;
                        layer_bytes.push(est);
                        entry_estimate +=
                            1 + match options.filter {
                                Some(crate::core::ImageFilter::GaussianBlur { .. }) => 1,
                                Some(crate::core::ImageFilter::DropShadow { .. }) => 3,
                                None => 0,
                            } + if seen_opacity_mask { 1 } else { 0 };
                        if open_bytes > (pool_max_bytes as u64) / 2
                            || entry_estimate > (pool_max_entries / 2) as u64
                        {
                            Some("BeginLayer")
                        } else {
                            None
                        }
                    }
                }
            }
            DrawCommand::EndLayer => {
                if let Some(est) = layer_bytes.pop() {
                    open_bytes = open_bytes.saturating_sub(est);
                }
                None
            }
            DrawCommand::DrawBackdropBlur { .. } => {
                entry_estimate += 2;
                if entry_estimate > (pool_max_entries / 2) as u64 {
                    Some("DrawBackdropBlur")
                } else {
                    None
                }
            }
            DrawCommand::PushOpacityMask(mask) => {
                seen_opacity_mask = true;
                use crate::core::OpacityMask;
                let ok = match mask {
                    OpacityMask::Gradient(paint, _) => {
                        paint.is_finite() && gradient_stop_count(paint) <= 8
                    }
                    OpacityMask::Path(path, _) => path.is_finite(),
                };
                if ok { None } else { Some("PushOpacityMask") }
            }
            DrawCommand::PopOpacityMask => None,
        };
        if let Some(op) = unsupported {
            return Some(op);
        }
    }
    None
}

/// One glyph quad prepared for the text pipeline
/// (physical pixel position + atlas UVs + page).
#[derive(Clone, Copy)]
pub(super) struct PreparedGlyphQuad {
    pub(super) page: usize,
    pub(super) uv: [f32; 4],
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) w: u32,
    pub(super) h: u32,
    /// Whether the page holds colors instead of coverage.
    pub(super) color: bool,
}

/// A glyph of a text run before it has a place in the atlas.
pub(super) struct PlacedGlyph {
    pub(super) key: super::glyph_atlas::GlyphKey,
    pub(super) glyph: crate::typography::Glyph,
    pub(super) x: i32,
    pub(super) y: i32,
}

impl PlacedGlyph {
    /// Columns and rows of this glyph's box that `other` covers,
    /// and the offset from them to those of `other`.
    fn shared(&self, other: &Self) -> (std::ops::Range<i64>, std::ops::Range<i64>, i64, i64) {
        let (dx, dy) = (
            i64::from(self.x) - i64::from(other.x),
            i64::from(self.y) - i64::from(other.y),
        );
        let span = |shift: i64, length: usize, other: usize| {
            (-shift).max(0)..(other as i64 - shift).min(length as i64)
        };
        (
            span(dx, self.glyph.width(), other.glyph.width()),
            span(dy, self.glyph.height(), other.glyph.height()),
            dx,
            dy,
        )
    }

    /// Calls `visit` with the pixel index of this glyph and that
    /// of `other` wherever their boxes meet.
    fn each_shared(&self, other: &Self, mut visit: impl FnMut(usize, usize)) {
        let (columns, rows, dx, dy) = self.shared(other);
        for row in rows {
            let target = row as usize * self.glyph.width();
            let source = (row + dy) as usize * other.glyph.width();
            for column in columns.clone() {
                visit(target + column as usize, source + (column + dx) as usize);
            }
        }
    }

    /// Keeps those of the `earlier` glyphs that this one would
    /// erase. Pixels that a glyph leaves empty are not drawn, but
    /// masks merge as soon as their boxes meet, because a
    /// transform mixes neighboring pixels. Emoji touch the boxes
    /// of the text around them all the time, so they need common
    /// ink, either with this glyph or with one that it takes in.
    fn retain_erased(&self, earlier: &mut Vec<&Self>) {
        earlier.retain(|other| {
            let (columns, rows, ..) = self.shared(other);
            !columns.is_empty() && !rows.is_empty()
        });
        if !self.merges_in_color(earlier) {
            return;
        }
        let mut ink: Vec<bool> = self.glyph.coverage().iter().map(|&a| a > 0).collect();
        let mut taken = vec![false; earlier.len()];
        let mut changed = true;
        while changed {
            changed = false;
            for (other, taken) in earlier.iter().zip(&mut taken) {
                if *taken {
                    continue;
                }
                let masks = self.glyph.color().is_none() && other.glyph.color().is_none();
                let mut common = masks;
                self.each_shared(other, |over, under| {
                    common |= ink[over] && other.glyph.coverage()[under] > 0;
                });
                if common {
                    self.each_shared(other, |over, under| {
                        ink[over] |= other.glyph.coverage()[under] > 0;
                    });
                    *taken = true;
                    changed = true;
                }
            }
        }
        let mut taken = taken.into_iter();
        earlier.retain(|_| taken.next() == Some(true));
    }

    /// Whether the glyph and those under it need colors to merge.
    fn merges_in_color(&self, earlier: &[&Self]) -> bool {
        std::iter::once(self)
            .chain(earlier.iter().copied())
            .any(|glyph| glyph.glyph.color().is_some())
    }

    /// The glyph's image with what `earlier` glyphs have inside
    /// its box.
    fn merged(&self, earlier: &[&Self], text: Color) -> Option<crate::typography::Glyph> {
        use crate::typography::Glyph;
        let (id, metrics) = (self.glyph.id(), *self.glyph.metrics());
        if !self.merges_in_color(earlier) {
            let mut coverage = self.glyph.coverage().to_vec();
            for other in earlier {
                self.each_shared(other, |over, under| {
                    let under = other.glyph.coverage()[under];
                    let open = u32::from(255 - under) * u32::from(255 - coverage[over]);
                    coverage[over] = 255 - ((open + 127) / 255) as u8;
                });
            }
            return Glyph::new(id, metrics, coverage);
        }
        let mut pixels = vec![Premultiplied::TRANSPARENT; self.glyph.coverage().len()];
        for other in earlier {
            self.each_shared(other, |over, under| {
                pixels[over] = other.glyph.source_at(under, text).source_over(pixels[over]);
            });
        }
        for (index, pixel) in pixels.iter_mut().enumerate() {
            *pixel = self.glyph.source_at(index, text).source_over(*pixel);
        }
        let rgba = pixels
            .iter()
            .flat_map(|pixel| [pixel.r, pixel.g, pixel.b, pixel.a])
            .collect();
        Glyph::with_color(id, metrics, rgba)
    }
}

/// Image that the atlas needs for a placed glyph.
pub(super) struct MergedGlyph {
    pub(super) key: super::glyph_atlas::GlyphKey,
    /// `None` when the atlas already has it.
    pub(super) image: Option<crate::typography::Glyph>,
    pub(super) color: bool,
}

/// How far back a glyph can reach over others of its line.
const OVERLAP_REACH: usize = 16;

/// The text shader blends over the pixels from before the run,
/// so a glyph would erase the ones under it. Its image takes
/// theirs in, under a key of its own. `lines` holds the index of
/// the first glyph of each line, and `text` is the color of the
/// glyphs without their own.
pub(super) fn merge_overlaps(
    glyphs: &[PlacedGlyph],
    lines: &[usize],
    text: Color,
    mut known: impl FnMut(&super::glyph_atlas::GlyphKey) -> bool,
) -> Vec<MergedGlyph> {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let mut line = 0;
    let mut previous_bottom = i64::MIN;
    let mut bottom = i64::MIN;
    let mut out = Vec::with_capacity(glyphs.len());
    let mut earlier: Vec<&PlacedGlyph> = Vec::new();
    for (index, glyph) in glyphs.iter().enumerate() {
        while lines.get(line + 1).is_some_and(|&start| start <= index) {
            line += 1;
            previous_bottom = bottom;
            bottom = i64::MIN;
        }
        bottom = bottom.max(i64::from(glyph.y) + glyph.glyph.height() as i64);
        let start = lines.get(line).copied().unwrap_or(0);
        let from = if i64::from(glyph.y) < previous_bottom {
            lines[line - 1]
        } else {
            start.max(index.saturating_sub(OVERLAP_REACH))
        };
        earlier.clear();
        earlier.extend(&glyphs[from..index]);
        glyph.retain_erased(&mut earlier);
        let mut key = glyph.key;
        let color = glyph.merges_in_color(&earlier);
        if !earlier.is_empty() {
            let mut hasher = DefaultHasher::new();
            for other in &earlier {
                let offset = (
                    i64::from(other.x) - i64::from(glyph.x),
                    i64::from(other.y) - i64::from(glyph.y),
                );
                (other.key, offset).hash(&mut hasher);
            }
            if color {
                (text.0, text.1, text.2).hash(&mut hasher);
            }
            key.5 = hasher.finish().max(1);
        }
        let image = if known(&key) {
            None
        } else if earlier.is_empty() {
            Some(glyph.glyph.clone())
        } else {
            glyph.merged(&earlier, text)
        };
        out.push(MergedGlyph { key, image, color });
    }
    out
}

/// A prepared text run: glyph quads sharing color/gamma.
pub(super) struct PreparedRun {
    pub(super) quads: Vec<PreparedGlyphQuad>,
    /// Device pixels the quads cover: left, top, right, bottom.
    pub(super) bounds: [f32; 4],
    pub(super) color: Color,
    pub(super) gamma_linear: bool,
    /// Layout→device render transform of the source command
    /// (identity for untransformed runs).
    pub(super) transform: Transform2D,
}

/// One prepared vector path: coverage-mask descriptor set
/// plus the mask's physical rect (origin/extent). A zero
/// width/height means "prepared, rasterizes to nothing".
#[derive(Clone, Copy)]
pub(crate) struct PreparedPath {
    pub(super) set: VkDescriptorSet,
    pub(super) set_stencil: VkDescriptorSet,
    /// Pre-allocated advanced-blend sets (main target
    /// only; layers allocate lazily at record time).
    pub(super) set_blend: VkDescriptorSet,
    pub(super) set_blend_stencil: VkDescriptorSet,
    pub(super) view: VkImageView,
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) w: u32,
    pub(super) h: u32,
}

/// One entry of the record-time clip stack (mirrors the
/// backend axis clip stack; transformed entries reference
/// their clip-writer quad in the clip vertex buffers).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum BKind {
    Text,
    VectorBlend,
}

/// Segment kind (see ClipEntry above).
pub(super) enum ClipEntry {
    Axis,
    Transformed { first_index: u32 },
}

/// Destination of one rasterized coverage mask.
#[derive(Clone, Copy)]
pub(super) enum MaskDst {
    Path(usize),
    Shadow(usize),
    Opacity(usize),
}

/// One resolved opacity mask for the prepare phase.
#[derive(Clone)]
pub(crate) enum PreparedMask {
    /// Local-space paint plus the forward transform to
    /// device logical space (KMF.3 gradient contract).
    Gradient(crate::core::Paint, crate::core::Transform2D),
    Raster(PreparedPath),
}

pub(super) fn assign_prepared(
    dst: MaskDst,
    value: PreparedPath,
    paths: &mut [Option<PreparedPath>],
    shadows: &mut [Option<PreparedPath>],
    masks: &mut [Option<PreparedMask>],
) {
    match dst {
        MaskDst::Path(i) => paths[i] = Some(value),
        MaskDst::Shadow(i) => shadows[i] = Some(value),
        MaskDst::Opacity(i) => masks[i] = Some(PreparedMask::Raster(value)),
    }
}

/// Per-command prepared data for one frame (text runs and
/// vector-path masks, aligned with the command stream).
/// Descriptor sets allocated for one layer's filter /
/// mask / composite passes (plain layouts; stencil
/// variants where the composite can run under a
/// transformed clip). Freed deferred (frame + 3).
#[derive(Clone, Copy, Default)]
pub(crate) struct LayerSets {
    pub(super) set_layer_blur: VkDescriptorSet,
    pub(super) set_tmp_blur: VkDescriptorSet,
    pub(super) set_layer_extract: VkDescriptorSet,
    pub(super) set_tmp_a_blur: VkDescriptorSet,
    pub(super) set_tmp_b_blur: VkDescriptorSet,
    pub(super) set_tmp_a_tint: VkDescriptorSet,
    pub(super) set_layer_composite: VkDescriptorSet,
    pub(super) set_cur_composite: VkDescriptorSet,
    pub(super) set_cur_composite_stencil: VkDescriptorSet,
    pub(super) set_cur_mask_grad: VkDescriptorSet,
    pub(super) set_cur_mask_raster: VkDescriptorSet,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct BackdropSets {
    pub(super) set_snap_blur: VkDescriptorSet,
    pub(super) set_tmp_blur: VkDescriptorSet,
    pub(super) set_snap_composite: VkDescriptorSet,
    pub(super) set_snap_composite_stencil: VkDescriptorSet,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ShadowSets {
    pub(super) set_tmp_a_blur: VkDescriptorSet,
    pub(super) set_tmp_b_blur: VkDescriptorSet,
    pub(super) set_tmp_a_tint: VkDescriptorSet,
    pub(super) set_tmp_a_tint_stencil: VkDescriptorSet,
}

pub(super) type MaskOutputs = (
    Vec<Option<PreparedPath>>,
    Vec<Option<PreparedPath>>,
    Vec<Option<PreparedMask>>,
);

pub(super) type EffectSets = (
    Vec<Option<LayerSets>>,
    Vec<Option<BackdropSets>>,
    Vec<Option<ShadowSets>>,
);

pub(crate) struct PreparedScene {
    pub(super) text: Vec<Option<PreparedRun>>,
    pub(super) paths: Vec<Option<PreparedPath>>,
    pub(super) layers: Vec<Option<super::composition::LayerPlan>>,
    pub(super) layer_sets: Vec<Option<LayerSets>>,
    pub(super) backdrops: Vec<Option<super::composition::BackdropPlan>>,
    pub(super) backdrop_sets: Vec<Option<BackdropSets>>,
    pub(super) shadows: Vec<Option<super::composition::ShadowPlan>>,
    pub(super) shadow_sets: Vec<Option<ShadowSets>>,
    pub(super) shadow_masks: Vec<Option<PreparedPath>>,
    pub(super) opacity_masks: Vec<Option<PreparedMask>>,
}

/// Packed gradient data for one rect vertex group
/// (see shaders/rect.vert layout; stops premultiplied).
#[derive(Clone, Copy)]
pub(super) struct GradAttrs {
    pub(super) kind: f32,
    pub(super) from: [f32; 2],
    pub(super) to: [f32; 2],
    pub(super) center: [f32; 2],
    pub(super) radius: f32,
    pub(super) top: [f32; 4],
    pub(super) bottom: [f32; 4],
    pub(super) stops: [[f32; 4]; 8],
    pub(super) positions: [f32; 8],
    pub(super) count: f32,
}

impl GradAttrs {
    fn blank() -> Self {
        Self {
            kind: 0.0,
            from: [0.0; 2],
            to: [0.0; 2],
            center: [0.0; 2],
            radius: 0.0,
            top: [0.0; 4],
            bottom: [0.0; 4],
            stops: [[0.0; 4]; 8],
            positions: [0.0; 8],
            count: 0.0,
        }
    }
}

pub(super) fn premult4(color: Color, alpha: u8) -> [f32; 4] {
    let p = Premultiplied::from_color_a(ColorA::new(color.0, color.1, color.2, alpha));
    [
        f32::from(p.r) / 255.0,
        f32::from(p.g) / 255.0,
        f32::from(p.b) / 255.0,
        f32::from(p.a) / 255.0,
    ]
}

pub(super) fn straight4(color: Color, alpha: f32) -> [f32; 4] {
    [
        f32::from(color.0) / 255.0,
        f32::from(color.1) / 255.0,
        f32::from(color.2) / 255.0,
        alpha,
    ]
}

/// Vertical two-stop pack (FillRoundedRect fast path).
pub(super) fn pack_vertical(top: Color, bottom: Color, opacity: u8) -> GradAttrs {
    let a = f32::from(opacity) / 255.0;
    GradAttrs {
        top: straight4(top, a),
        bottom: straight4(bottom, a),
        ..GradAttrs::blank()
    }
}

/// Device-space covector for a linear gradient (KMF.3-H):
/// `g = A^-T d / (d.d)` with `d = to - from`, so the shader
/// evaluates `t = dot(q - A*from, g)` exactly under any
/// affine `A`. Zero covector (t == 0 everywhere) for
/// degenerate axes or singular transforms.
fn linear_covector(
    from: crate::core::Point,
    to: crate::core::Point,
    transform: crate::core::Transform2D,
) -> [f32; 2] {
    let d = to - from;
    let len2 = d.length_squared();
    if !(len2 > 0.0 && len2.is_finite()) {
        return [0.0, 0.0];
    }
    match transform.inverse() {
        Some(inv) => {
            let gx = (inv.a * d.x + inv.b * d.y) / len2;
            let gy = (inv.c * d.x + inv.d * d.y) / len2;
            if gx.is_finite() && gy.is_finite() {
                [gx, gy]
            } else {
                [0.0, 0.0]
            }
        }
        None => [0.0, 0.0],
    }
}

/// Packs a `Paint` brush into shader gradient form.
/// Returns None when the stop count exceeds the shader's
/// fixed 8 (never truncated silently: the caller counts it
/// as unsupported and strict mode rejects the scene).
pub(super) fn pack_gradient(
    paint: &Paint,
    transform: crate::core::Transform2D,
) -> Option<GradAttrs> {
    use crate::core::Brush;
    // Blend mode is a record-time routing decision (rect
    // fast path requires SourceOver; advanced blends go
    // through the blend pipelines) — not a packing gate.
    let map = |point: crate::core::Point| {
        let p = transform.map_point(point);
        [p.x, p.y]
    };
    // KMF.3: no scalar radius scaling — radial gradients
    // pack their ellipse axes (below) so anisotropic
    // transforms evaluate exactly in the shader.
    let scaled_alpha =
        |alpha: u8| -> u8 { ((u32::from(alpha) * u32::from(paint.opacity) + 127) / 255) as u8 };
    let mut grad = GradAttrs::blank();
    match &paint.brush {
        Brush::Solid(color) => {
            let a = f32::from(paint.opacity) / 255.0;
            grad.top = straight4(*color, a);
            grad.bottom = grad.top;
        }
        Brush::LinearGradient {
            from,
            to,
            top,
            bottom,
        } => {
            grad.kind = 1.0;
            grad.from = map(*from);
            // KMF.3-H: v_grad_to carries the covector
            // g = A^-T d / (d.d); device-endpoint projection
            // is NOT affine-invariant.
            grad.to = linear_covector(*from, *to, transform);
            grad.stops[0] = premult4(*top, scaled_alpha(255));
            grad.stops[1] = premult4(*bottom, scaled_alpha(255));
            grad.positions[1] = 1.0;
            grad.count = 2.0;
            grad.top = straight4(*top, f32::from(paint.opacity) / 255.0);
            grad.bottom = straight4(*bottom, f32::from(paint.opacity) / 255.0);
        }
        Brush::LinearGradientMulti { from, to, stops } => {
            if stops.len() > 8 || stops.is_empty() {
                return None;
            }
            grad.kind = 1.0;
            grad.from = map(*from);
            grad.to = linear_covector(*from, *to, transform);
            for (i, stop) in stops.iter().enumerate() {
                grad.stops[i] = premult4(stop.color, scaled_alpha(stop.alpha));
                grad.positions[i] = stop.position;
            }
            grad.count = stops.len() as f32;
        }
        Brush::RadialGradient {
            center,
            radius,
            stops,
        } => {
            if stops.len() > 8 || stops.is_empty() {
                return None;
            }
            grad.kind = 2.0;
            grad.center = map(*center);
            grad.radius = *radius;
            // Ellipse axes: v_grad_from/to (unused for
            // radial) carry A*(r, 0) and A*(0, r) as vectors
            // via the linear part directly (no point
            // subtraction cancellation); the shader solves
            // rel = alpha*u + beta*v and t = |ab|.
            let u = transform.map_vector(crate::core::Vector::new(*radius, 0.0));
            let v = transform.map_vector(crate::core::Vector::new(0.0, *radius));
            if u.x.is_finite() && u.y.is_finite() && v.x.is_finite() && v.y.is_finite() {
                grad.from = [u.x, u.y];
                grad.to = [v.x, v.y];
            }
            for (i, stop) in stops.iter().enumerate() {
                grad.stops[i] = premult4(stop.color, scaled_alpha(stop.alpha));
                grad.positions[i] = stop.position;
            }
            grad.count = stops.len() as f32;
        }
    }
    Some(grad)
}

/// Stop count of a paint's brush (compat checks; 0/2 for
/// solid/linear, stops.len() for multi/radial).
pub(crate) fn gradient_stop_count(paint: &Paint) -> usize {
    use crate::core::Brush;
    match &paint.brush {
        Brush::Solid(_) => 0,
        Brush::LinearGradient { .. } => 2,
        Brush::LinearGradientMulti { stops, .. } | Brush::RadialGradient { stops, .. } => {
            stops.len()
        }
    }
}

/// Detects an axis-aligned rectangle `DrawPath` (single
/// flattened contour whose points all lie on its bounding
/// box with all four corners present) and returns its rect
/// in device logical coordinates. Anything else (circles,
/// curves, rotated rects, holes) is None — 05C territory.
pub(crate) fn path_rect_logical(
    path: &crate::core::Path,
    transform: crate::core::Transform2D,
    density: f32,
) -> Option<Rect> {
    use crate::engine::raster::curves;
    let total = crate::core::Transform2D::from_scale(density, density).concat(transform);
    let contours = curves::flatten(path, total, 1.0);
    if contours.len() != 1 {
        return None;
    }
    let points = &contours[0].points;
    if points.len() < 4 {
        return None;
    }
    let mut distinct: Vec<(f32, f32)> = Vec::new();
    for &point in points {
        if !point.0.is_finite() || !point.1.is_finite() {
            return None;
        }
        if !distinct
            .iter()
            .any(|&(x, y)| (x - point.0).abs() < 0.01 && (y - point.1).abs() < 0.01)
        {
            distinct.push(point);
        }
    }
    if distinct.len() != 4 {
        return None;
    }
    let min_x = distinct.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let max_x = distinct
        .iter()
        .map(|p| p.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = distinct.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let max_y = distinct
        .iter()
        .map(|p| p.1)
        .fold(f32::NEG_INFINITY, f32::max);
    for &(x, y) in &distinct {
        // Every point must be a bounding-box corner (a
        // rotated rectangle's corners merely touch edges).
        let at_corner = ((x - min_x).abs() < 0.51 || (x - max_x).abs() < 0.51)
            && ((y - min_y).abs() < 0.51 || (y - max_y).abs() < 0.51);
        if !at_corner {
            return None;
        }
    }
    if density <= 0.0 || !density.is_finite() {
        return None;
    }
    Some(Rect::new(
        min_x / density,
        min_y / density,
        (max_x - min_x) / density,
        (max_y - min_y) / density,
    ))
}

pub(super) fn color_to_f32(color: Color) -> [f32; 4] {
    [
        f32::from(color.0) / 255.0,
        f32::from(color.1) / 255.0,
        f32::from(color.2) / 255.0,
        1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grad_attrs_size_matches_serialized_vertex() {
        // GradAttrs is NOT repr(C): field order in memory is
        // unspecified and irrelevant — append_vector_quad /
        // append_rect serialize fields explicitly in shader
        // location order (56/57 floats). The host-struct size
        // is pinned so accidental growth is noticed.
        assert_eq!(size_of::<GradAttrs>(), 228);
        assert_eq!(align_of::<GradAttrs>(), 4);
    }
}

#[cfg(test)]
mod overlap_tests {
    use super::{PlacedGlyph, merge_overlaps};
    use crate::Color;
    use crate::typography::{Glyph, GlyphId, GlyphMetrics};

    fn placed(id: u16, x: i32, y: i32, coverage: [u8; 4]) -> PlacedGlyph {
        let metrics = GlyphMetrics {
            width: 2,
            height: 2,
            bearing_x: 0,
            bearing_y: 0,
            advance_x: 2.0,
            advance_y: 0.0,
        };
        PlacedGlyph {
            key: (0, id, 0, 0, 0, 0),
            glyph: Glyph::new(GlyphId(id), metrics, coverage.to_vec()).unwrap(),
            x,
            y,
        }
    }

    #[test]
    fn overlapping_masks_keep_what_is_under_them() {
        let glyphs = [
            placed(1, 0, 0, [255, 128, 0, 255]),
            placed(2, 1, 0, [128, 255, 0, 0]),
            placed(3, 5, 0, [9, 9, 9, 9]),
            // Next line, reaching up into the first one.
            placed(4, 0, 1, [0, 0, 0, 0]),
        ];
        let merged = merge_overlaps(&glyphs, &[0, 3], Color(0, 0, 0), |_| false);
        let masks: Vec<&[u8]> = merged
            .iter()
            .map(|merged| merged.image.as_ref().unwrap().coverage())
            .collect();
        assert_eq!(masks[0], [255, 128, 0, 255]);
        assert_eq!(masks[1], [192, 255, 255, 0]);
        assert_eq!(masks[2], [9, 9, 9, 9]);
        assert_eq!(masks[3], [0, 255, 0, 0]);
        assert_eq!(merged[0].key.5, 0);
        assert_ne!(merged[1].key.5, 0);
        assert!(
            merge_overlaps(&glyphs, &[0, 3], Color(0, 0, 0), |_| true)
                .iter()
                .all(|merged| merged.image.is_none())
        );
    }

    #[test]
    fn color_glyphs_merge_only_where_they_share_ink() {
        let red = [200, 0, 0, 200];
        let clear = [0; 4];
        let mut emoji = placed(1, 0, 0, [0; 4]);
        let pixels = [red, clear, red, red].concat();
        emoji.glyph = Glyph::with_color(GlyphId(1), *emoji.glyph.metrics(), pixels).unwrap();
        let glyphs = [
            emoji,
            // Its box covers the clear pixel and one with ink.
            placed(2, 1, 0, [255, 0, 0, 0]),
            placed(3, 1, 0, [255, 0, 255, 0]),
        ];
        let text = Color(0, 0, 255);
        let merged = merge_overlaps(&glyphs, &[0], text, |_| false);
        assert!(merged[0].color && merged[0].key.5 == 0);
        assert!(!merged[1].color && merged[1].key.5 == 0);
        let image = merged[2].image.as_ref().unwrap();
        assert!(merged[2].color && merged[2].key.5 != 0);
        assert_eq!(image.color_at(0), Some([0, 0, 255, 255]));
        assert_eq!(image.color_at(2), Some([0, 0, 255, 255]));
        assert_eq!(image.color_at(1), Some(clear));
        // The text color takes part, so it is in the key.
        let other = merge_overlaps(&glyphs, &[0], Color(9, 9, 9), |_| false);
        assert_ne!(other[2].key.5, merged[2].key.5);
    }

    #[test]
    fn a_merged_letter_brings_the_ones_it_covers() {
        let mut emoji = placed(3, 0, 0, [0; 4]);
        let pixels = [[0; 4], [200, 0, 0, 200], [0; 4], [0; 4]].concat();
        emoji.glyph = Glyph::with_color(GlyphId(3), *emoji.glyph.metrics(), pixels).unwrap();
        let glyphs = [
            placed(1, 0, 0, [255, 0, 0, 0]),
            placed(2, 0, 0, [10, 255, 0, 0]),
            // Shares ink with the second letter only, whose faint
            // pixel would otherwise replace the first one.
            emoji,
        ];
        let merged = merge_overlaps(&glyphs, &[0], Color(0, 0, 255), |_| false);
        let image = merged[2].image.as_ref().unwrap();
        assert_eq!(image.color_at(0), Some([0, 0, 255, 255]));
    }
}
