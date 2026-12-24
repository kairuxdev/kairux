//! Typed draw commands: the instructions the compositor emits
//! and a backend executes, without touching the surface.
//!
//! Each variant represents an operation the engine already knew
//! how to perform via `Painter` (evaluated-and-rejected variants
//! are justified in the phase report: `DrawBorder` decomposes
//! into two fills — border + inset interior —; `DrawRect` is
//! `FillRoundedRect` with radius 0 and its solid-fill fast path;
//! `DrawGradient` travels as the fill's (top, bottom) pair; and
//! `DrawGlyph*` does not exist because text layout and glyph
//! rasterization stay in the backend via `FontManager`, exactly
//! as today: the command carries the whole text, not loose
//! glyphs).
//!
//! Logical coordinates (signed i128 in rects, as in
//! `RoundedRect`): the backend scales to physical pixels with
//! the active density, exactly as `Painter` did over the
//! surface. The effective clip is the backend's
//! PushClip/PopClip stack; `DrawText` carries no clip of its
//! own and inherits the stack top at the emission point (in
//! the compositor: the clip the node received when painting,
//! exactly as before).

use crate::Color;
use crate::core::{LayerOptions, OpacityMask, Paint, Path, Point, Rect, Transform2D};
use crate::typography::{FontFamily, TextAlign, TextStyle, TextWrap};
use crate::widgets::RgbImage;

use super::painter::RoundedRect;
use super::surface::Clip;

/// One paint instruction, in composition order.
/// (Not `Copy`: `DrawPath` owns its path's verb storage.)
#[derive(Clone)]
pub(super) enum DrawCommand {
    /// Fills the whole surface with the color (frame start).
    Clear(Color),
    /// Fills a rounded rect with a vertical gradient
    /// (top == bottom is the solid case, with its backend fast path).
    FillRoundedRect {
        rect: RoundedRect,
        top: Color,
        bottom: Color,
    },
    /// Soft shadow under a rounded rect.
    DrawShadow { rect: RoundedRect, depth: u8 },
    /// RGB image scaled (cover) into the rect, with opacity.
    /// `transform` maps the rect's layout-space geometry into
    /// device space (identity for untransformed subtrees).
    DrawImage {
        image: RgbImage,
        rect: RoundedRect,
        opacity: u8,
        transform: Transform2D,
    },
    /// 3D view drawn into its rect over what is already
    /// there. Only the GPU backend draws it. `transform` maps
    /// the rect into device space.
    DrawSpatial {
        content: std::sync::Arc<crate::core::SpatialContent>,
        rect: RoundedRect,
        transform: Transform2D,
    },
    /// Whole text run at a logical position; the backend
    /// shapes it with `FontManager` (shared metrics and cache).
    /// `transform` maps layout-space glyph geometry into
    /// device space (identity for untransformed subtrees).
    DrawText {
        x: i128,
        y: i128,
        value: String,
        color: Color,
        family: FontFamily,
        style: TextStyle,
        wrap: TextWrap,
        align: TextAlign,
        max_width: Option<f32>,
        transform: Transform2D,
    },
    /// Vector path fill/stroke in its local logical space;
    /// `transform` maps it into device logical space at
    /// execution (identity for already-placed geometry).
    DrawPath {
        path: Path,
        transform: Transform2D,
        paint: Paint,
    },
    /// Pushes a logical clip (intersected at execution).
    PushClip(Clip),
    /// Pushes a clip rect defined in a transformed (local)
    /// space; the backend tests pixels against the exact
    /// rect via the inverse transform, not its axis bounds.
    /// Emitters must not use axis-aligned fast paths while a
    /// transformed clip is on the stack (Canvas routes those
    /// draws through DrawPath, which tests per pixel).
    PushTransformedClip {
        rect: crate::core::Rect,
        transform: Transform2D,
    },
    /// Restores the previous clip from the stack.
    PopClip,
    /// Opens an offscreen layer: following commands render into
    /// an intermediate premultiplied surface (bounded to
    /// `bounds` in device logical space — or the current clip
    /// when `None` — expanded by the filter margin at
    /// execution) until `EndLayer`. Group opacity, filter,
    /// mask and blend mode apply once, at `EndLayer`, onto the
    /// parent target. Layers nest; ending a layer also
    /// truncates clips pushed inside it.
    BeginLayer {
        options: LayerOptions,
        bounds: Option<Rect>,
    },
    /// Closes and composites the innermost layer.
    EndLayer,
    /// Blurs, in place, the already-drawn content behind a
    /// logical region (plus filter margin), scaled by
    /// `opacity`. Experimental: cost is region-sized, never
    /// full-frame unless the region is.
    DrawBackdropBlur { rect: Rect, sigma: f32, opacity: u8 },
    /// Pushes an opacity mask captured by layers opened after
    /// this point (see `OpacityMask`).
    PushOpacityMask(OpacityMask),
    /// Pops the innermost opacity mask.
    PopOpacityMask,
}

impl core::fmt::Debug for DrawCommand {
    /// Inspectable summary without dumping pixels or long texts:
    /// variant plus geometry (enough to compare lists in tests).
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            DrawCommand::Clear(color) => write!(f, "Clear({color:?})"),
            DrawCommand::FillRoundedRect { rect, top, .. } => write!(
                f,
                "FillRoundedRect(x={}, y={}, {}x{}, r={}, top={top:?})",
                rect.x, rect.y, rect.width, rect.height, rect.radius
            ),
            DrawCommand::DrawShadow { rect, depth } => write!(
                f,
                "DrawShadow(x={}, y={}, {}x{}, r={}, depth={depth})",
                rect.x, rect.y, rect.width, rect.height, rect.radius
            ),
            DrawCommand::DrawImage {
                image,
                rect,
                opacity,
                ..
            } => write!(
                f,
                "DrawImage({}x{} @ {},{}, {}x{}, opacity={opacity})",
                image.width, image.height, rect.x, rect.y, rect.width, rect.height
            ),
            DrawCommand::DrawSpatial { rect, .. } => write!(
                f,
                "DrawSpatial({}x{} @ {},{})",
                rect.width, rect.height, rect.x, rect.y
            ),
            DrawCommand::DrawText { value, x, y, .. } => {
                write!(f, "DrawText({value:.24?} @ {x},{y})")
            }
            DrawCommand::DrawPath { path, paint, .. } => write!(
                f,
                "DrawPath(bounds={:?}, style={:?}, verbs={})",
                path.bounds(),
                paint.style,
                path.verbs().len()
            ),
            DrawCommand::PushTransformedClip { rect, .. } => write!(
                f,
                "PushTransformedClip({}x{} @ {},{})",
                rect.width, rect.height, rect.x, rect.y
            ),
            DrawCommand::PushClip(clip) => write!(
                f,
                "PushClip({}..{}, {}..{})",
                clip.left, clip.right, clip.top, clip.bottom
            ),
            DrawCommand::PopClip => write!(f, "PopClip"),
            DrawCommand::BeginLayer { options, bounds } => write!(
                f,
                "BeginLayer(bounds={bounds:?}, opacity={}, blend={:?}, filter={:?})",
                options.opacity, options.blend_mode, options.filter
            ),
            DrawCommand::EndLayer => write!(f, "EndLayer"),
            DrawCommand::DrawBackdropBlur {
                rect,
                sigma,
                opacity,
            } => write!(
                f,
                "DrawBackdropBlur({}x{} @ {},{}, sigma={sigma}, opacity={opacity})",
                rect.width, rect.height, rect.x, rect.y
            ),
            DrawCommand::PushOpacityMask(_) => write!(f, "PushOpacityMask"),
            DrawCommand::PopOpacityMask => write!(f, "PopOpacityMask"),
        }
    }
}

/// Device-space bounds `(x0, y0, x1, y1)` a draw command can
/// affect, used by partial execution to skip raster work that
/// cannot touch the damage region (M06.3). Returns `None` for
/// structural commands (clip/layer/mask stack operations,
/// clear, backdrop sampling) and whenever bounds cannot be
/// established safely: callers must always execute those.
/// Bounds are conservative: transformed corners, outward
/// rounding, stroke/miter and antialiasing expansion included.
pub(super) type CommandBounds = (i32, i32, i32, i32);

fn transformed_bounds(
    transform: Transform2D,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    expand: f32,
) -> Option<CommandBounds> {
    if !transform.is_finite()
        || !x0.is_finite()
        || !y0.is_finite()
        || !x1.is_finite()
        || !y1.is_finite()
    {
        return None;
    }
    let corners = [
        transform.map_point(Point::new(x0, y0)),
        transform.map_point(Point::new(x1, y0)),
        transform.map_point(Point::new(x1, y1)),
        transform.map_point(Point::new(x0, y1)),
    ];
    if corners.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return None;
    }
    // Conservative per-axis scale bound for the expansion.
    let scale_x = transform.a.abs() + transform.b.abs();
    let scale_y = transform.c.abs() + transform.d.abs();
    let ex = expand * scale_x.max(1.0);
    let ey = expand * scale_y.max(1.0);
    let min_x = corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min) - ex;
    let max_x = corners
        .iter()
        .map(|p| p.x)
        .fold(f32::NEG_INFINITY, f32::max)
        + ex;
    let min_y = corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min) - ey;
    let max_y = corners
        .iter()
        .map(|p| p.y)
        .fold(f32::NEG_INFINITY, f32::max)
        + ey;
    Some((
        min_x.floor() as i32,
        min_y.floor() as i32,
        max_x.ceil() as i32,
        max_y.ceil() as i32,
    ))
}

pub(super) fn command_device_bounds(command: &DrawCommand) -> Option<CommandBounds> {
    match command {
        DrawCommand::FillRoundedRect { rect, .. } => transformed_bounds(
            Transform2D::IDENTITY,
            rect.x as f32,
            rect.y as f32,
            rect.x as f32 + rect.width as f32,
            rect.y as f32 + rect.height as f32,
            2.0,
        ),
        DrawCommand::DrawShadow { rect, depth } => transformed_bounds(
            Transform2D::IDENTITY,
            rect.x as f32,
            rect.y as f32,
            rect.x as f32 + rect.width as f32,
            rect.y as f32 + rect.height as f32,
            *depth as f32 * 2.0 + 8.0,
        ),
        DrawCommand::DrawImage {
            rect, transform, ..
        }
        | DrawCommand::DrawSpatial {
            rect, transform, ..
        } => transformed_bounds(
            *transform,
            rect.x as f32,
            rect.y as f32,
            rect.x as f32 + rect.width as f32,
            rect.y as f32 + rect.height as f32,
            2.0,
        ),
        DrawCommand::DrawText {
            x,
            y,
            value,
            style,
            transform,
            ..
        } => {
            let size = style.size;
            if !size.is_finite() || size <= 0.0 {
                return None;
            }
            // Generous run-width bound: shaping stays in the
            // backend, so this estimate must over-cover every
            // glyph advance (wide glyphs, letter spacing).
            let chars = value.chars().count() as f32;
            // KTE.3D/KMF.10A: widened for GPOS placement
            // offsets and mark overhangs (conservative
            // damage bounds; estimates must never
            // under-cover shaped ink). Heuristic by design
            // (shaping happens in the backend): covers
            // per-glyph advances to 4em, placement offsets
            // to -4em left / -4em..+3em vertical, plus the
            // AA margin below.
            let width = chars * size * 4.0 + style.letter_spacing.abs() * chars + size * 8.0;
            transformed_bounds(
                *transform,
                *x as f32 - size * 4.0,
                *y as f32 - size * 4.0,
                *x as f32 + width,
                *y as f32 + size * 3.0,
                size * 0.5 + 2.0,
            )
        }
        DrawCommand::DrawPath {
            path,
            transform,
            paint,
        } => {
            let bounds = path.bounds();
            let mut expand = 2.0f32;
            if matches!(paint.style, crate::core::PaintStyle::Stroke) {
                expand += paint.stroke_width * 2.0;
                if matches!(paint.join, crate::core::StrokeJoin::Miter) {
                    expand += paint.stroke_width * paint.miter_limit.max(1.0);
                }
            }
            transformed_bounds(
                *transform,
                bounds.x,
                bounds.y,
                bounds.x + bounds.width.max(0.0),
                bounds.y + bounds.height.max(0.0),
                expand,
            )
        }
        // Structural and destination-sampling commands are
        // never skipped: clip/layer/mask state, clearing and
        // backdrop reads affect later draws.
        DrawCommand::Clear(_)
        | DrawCommand::PushClip(_)
        | DrawCommand::PushTransformedClip { .. }
        | DrawCommand::PopClip
        | DrawCommand::BeginLayer { .. }
        | DrawCommand::EndLayer
        | DrawCommand::DrawBackdropBlur { .. }
        | DrawCommand::PushOpacityMask(_)
        | DrawCommand::PopOpacityMask => None,
    }
}

/// Retained-byte estimate for a borrowed command (KPA-06A:
/// retention now keeps only these accounting scalars, so this
/// estimate is the retained size reported by diagnostics).
/// Returns the subsequence of `commands` that can affect any
/// damage rect, cloned (M06.4 GPU partial): structural commands
/// and everything inside layers or opacity masks are always
/// kept, so clip/layer/mask state and draw order are preserved
/// exactly. Used only where the backend records every command
/// it is given (GPU present path); the CPU backend filters
/// in-loop instead and needs no clones.
/// Kept-command indices for damage filtering
/// (KPA-07A): same selection, but computed without cloning
/// payloads. The GPU partial path executes from the full
/// slice + these indices, so text/path payloads are never
/// duplicated per partial frame. Structural commands and
/// everything inside layers/masks are always kept.
/// The GPU clears and repaints one scissor around all the
/// damage, so content between two rects is kept too.
pub(super) fn filter_command_indices(
    commands: &[DrawCommand],
    damage: &[(i32, i32, i32, i32)],
) -> Vec<u32> {
    let area = damage
        .iter()
        .copied()
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
    let mut kept: Vec<u32> = Vec::with_capacity(commands.len());
    let mut layers = 0usize;
    let mut masks = 0usize;
    for (idx, command) in commands.iter().enumerate() {
        match command {
            DrawCommand::BeginLayer { .. } => layers += 1,
            DrawCommand::EndLayer => layers = layers.saturating_sub(1),
            DrawCommand::PushOpacityMask(_) => masks += 1,
            DrawCommand::PopOpacityMask => masks = masks.saturating_sub(1),
            _ => {}
        }
        let skip = layers == 0
            && masks == 0
            && command_device_bounds(command).is_some_and(|b| {
                !area.is_some_and(|d| b.2 > d.0 && b.0 < d.2 && b.3 > d.1 && b.1 < d.3)
            });
        if !skip {
            kept.push(idx as u32);
        }
    }
    kept
}

pub(super) fn borrowed_retained_bytes(command: &DrawCommand) -> usize {
    let base = std::mem::size_of_val(command);
    let extra = match command {
        DrawCommand::DrawText { value, .. } => value.len(),
        DrawCommand::DrawPath { path, .. } => std::mem::size_of_val(path.verbs()),
        DrawCommand::PushOpacityMask(crate::core::OpacityMask::Path(path, _)) => {
            std::mem::size_of_val(path.verbs())
        }
        _ => 0,
    };
    base + extra
}

/// Content hash over a command range (06C layer cache
/// key): mixes every field that can change rasterized
/// output. Returns `(hash, eligible)`; eligibility is
/// false when the range contains backdrop blur (reads
/// the destination — retained content would go stale).
/// Used by the Vulkan layer cache.
#[cfg(any(test, feature = "vulkan"))]
pub(super) fn hash_commands(commands: &[DrawCommand]) -> (u64, bool) {
    use std::hash::{Hash, Hasher};
    fn mix<H: Hasher>(h: &mut H, v: impl Hash) {
        v.hash(h);
    }
    fn point<H: Hasher>(h: &mut H, p: crate::core::Point) {
        mix(h, p.x.to_bits());
        mix(h, p.y.to_bits());
    }
    fn path<H: Hasher>(h: &mut H, path: &Path) {
        mix(h, path.verbs().len());
        for verb in path.verbs() {
            match verb {
                crate::core::PathVerb::MoveTo(p) => {
                    mix(h, 0u8);
                    point(h, *p);
                }
                crate::core::PathVerb::LineTo(p) => {
                    mix(h, 1u8);
                    point(h, *p);
                }
                crate::core::PathVerb::QuadTo { control, end } => {
                    mix(h, 2u8);
                    point(h, *control);
                    point(h, *end);
                }
                crate::core::PathVerb::CubicTo {
                    control1,
                    control2,
                    end,
                } => {
                    mix(h, 3u8);
                    point(h, *control1);
                    point(h, *control2);
                    point(h, *end);
                }
                crate::core::PathVerb::Close => mix(h, 4u8),
            }
        }
    }
    fn paint<H: Hasher>(h: &mut H, paint: &Paint) {
        match &paint.brush {
            crate::core::Brush::Solid(c) => {
                mix(h, 0u8);
                mix(h, (c.0, c.1, c.2));
            }
            crate::core::Brush::LinearGradient {
                from,
                to,
                top,
                bottom,
            } => {
                mix(h, 1u8);
                point(h, *from);
                point(h, *to);
                mix(h, (top.0, top.1, top.2));
                mix(h, (bottom.0, bottom.1, bottom.2));
            }
            crate::core::Brush::LinearGradientMulti { from, to, stops } => {
                mix(h, 2u8);
                point(h, *from);
                point(h, *to);
                mix(h, stops.len());
                for s in stops {
                    mix(h, (s.color.0, s.color.1, s.color.2, s.alpha));
                    mix(h, s.position.to_bits());
                }
            }
            crate::core::Brush::RadialGradient {
                center,
                radius,
                stops,
            } => {
                mix(h, 3u8);
                point(h, *center);
                mix(h, radius.to_bits());
                mix(h, stops.len());
                for s in stops {
                    mix(h, (s.color.0, s.color.1, s.color.2, s.alpha));
                    mix(h, s.position.to_bits());
                }
            }
        }
        mix(h, std::mem::discriminant(&paint.style));
        mix(h, paint.stroke_width.to_bits());
        // Every field that changes rasterization must be
        // hashed (Phase M00.1, REN-02): this hash is the
        // GPU retained-layer identity, so omissions were
        // silent false hits with stale pixels.
        mix(h, paint.opacity);
        mix(h, std::mem::discriminant(&paint.blend_mode));
        mix(h, std::mem::discriminant(&paint.fill_rule));
        mix(h, std::mem::discriminant(&paint.cap));
        mix(h, std::mem::discriminant(&paint.join));
        mix(h, paint.miter_limit.to_bits());
    }
    fn rect_mix<H: Hasher>(h: &mut H, r: &RoundedRect) {
        mix(h, r.x);
        mix(h, r.y);
        mix(h, r.width);
        mix(h, r.height);
        mix(h, r.radius);
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut eligible = true;
    for command in commands {
        match command {
            DrawCommand::Clear(c) => {
                mix(&mut hasher, 0u8);
                mix(&mut hasher, (c.0, c.1, c.2));
            }
            DrawCommand::FillRoundedRect { rect, top, bottom } => {
                mix(&mut hasher, 1u8);
                rect_mix(&mut hasher, rect);
                mix(&mut hasher, (top.0, top.1, top.2));
                mix(&mut hasher, (bottom.0, bottom.1, bottom.2));
            }
            DrawCommand::DrawShadow { rect, depth } => {
                mix(&mut hasher, 2u8);
                rect_mix(&mut hasher, rect);
                mix(&mut hasher, *depth);
            }
            DrawCommand::DrawImage {
                image,
                rect,
                opacity,
                transform,
            } => {
                mix(&mut hasher, 3u8);
                mix(&mut hasher, image.pixels.as_ptr() as usize);
                mix(&mut hasher, image.pixels.len());
                mix(&mut hasher, (image.width, image.height));
                rect_mix(&mut hasher, rect);
                mix(&mut hasher, *opacity);
                mix(&mut hasher, transform.a.to_bits());
                mix(&mut hasher, transform.b.to_bits());
                mix(&mut hasher, transform.c.to_bits());
                mix(&mut hasher, transform.d.to_bits());
                mix(&mut hasher, transform.e.to_bits());
                mix(&mut hasher, transform.f.to_bits());
            }
            DrawCommand::DrawSpatial {
                content,
                rect,
                transform,
            } => {
                mix(&mut hasher, 20u8);
                mix(&mut hasher, content.fingerprint());
                rect_mix(&mut hasher, rect);
                for value in [
                    transform.a,
                    transform.b,
                    transform.c,
                    transform.d,
                    transform.e,
                    transform.f,
                ] {
                    mix(&mut hasher, value.to_bits());
                }
            }
            DrawCommand::DrawText {
                x,
                y,
                value,
                color,
                family,
                style,
                wrap,
                align,
                max_width,
                transform,
            } => {
                mix(&mut hasher, 4u8);
                mix(&mut hasher, *x);
                mix(&mut hasher, *y);
                mix(&mut hasher, value.as_str());
                mix(&mut hasher, (color.0, color.1, color.2));
                match family {
                    FontFamily::Roboto => mix(&mut hasher, 0u8),
                    FontFamily::Custom(name) => {
                        mix(&mut hasher, 1u8);
                        name.as_ref().hash(&mut hasher);
                    }
                }
                mix(&mut hasher, style.size.to_bits());
                mix(&mut hasher, style.weight.value());
                mix(&mut hasher, std::mem::discriminant(&style.style));
                mix(&mut hasher, std::mem::discriminant(&style.width));
                mix(&mut hasher, style.letter_spacing.to_bits());
                if style.language.is_some() {
                    mix(&mut hasher, style.language);
                }
                mix(&mut hasher, style.line_height.map(|v| v.to_bits()));
                mix(&mut hasher, std::mem::discriminant(wrap));
                mix(&mut hasher, std::mem::discriminant(align));
                mix(&mut hasher, max_width.map(|v| v.to_bits()));
                mix(&mut hasher, transform.a.to_bits());
                mix(&mut hasher, transform.b.to_bits());
                mix(&mut hasher, transform.c.to_bits());
                mix(&mut hasher, transform.d.to_bits());
                mix(&mut hasher, transform.e.to_bits());
                mix(&mut hasher, transform.f.to_bits());
            }
            DrawCommand::DrawPath {
                path: p,
                transform,
                paint: pt,
            } => {
                mix(&mut hasher, 5u8);
                path(&mut hasher, p);
                mix(&mut hasher, transform.a.to_bits());
                mix(&mut hasher, transform.b.to_bits());
                mix(&mut hasher, transform.c.to_bits());
                mix(&mut hasher, transform.d.to_bits());
                mix(&mut hasher, transform.e.to_bits());
                mix(&mut hasher, transform.f.to_bits());
                paint(&mut hasher, pt);
            }
            DrawCommand::PushClip(clip) => {
                mix(&mut hasher, 6u8);
                mix(&mut hasher, (clip.left, clip.top, clip.right, clip.bottom));
            }
            DrawCommand::PushTransformedClip { rect, transform } => {
                mix(&mut hasher, 7u8);
                mix(&mut hasher, (rect.x.to_bits(), rect.y.to_bits()));
                mix(&mut hasher, (rect.width.to_bits(), rect.height.to_bits()));
                mix(&mut hasher, transform.a.to_bits());
                mix(&mut hasher, transform.b.to_bits());
                mix(&mut hasher, transform.c.to_bits());
                mix(&mut hasher, transform.d.to_bits());
                mix(&mut hasher, transform.e.to_bits());
                mix(&mut hasher, transform.f.to_bits());
            }
            DrawCommand::PopClip => mix(&mut hasher, 8u8),
            DrawCommand::BeginLayer { options, bounds } => {
                mix(&mut hasher, 9u8);
                mix(&mut hasher, options.opacity);
                mix(&mut hasher, std::mem::discriminant(&options.blend_mode));
                match &options.filter {
                    None => mix(&mut hasher, 0u8),
                    Some(crate::core::ImageFilter::GaussianBlur { sigma }) => {
                        mix(&mut hasher, 1u8);
                        mix(&mut hasher, sigma.to_bits());
                    }
                    Some(crate::core::ImageFilter::DropShadow {
                        color,
                        offset,
                        blur_sigma,
                        spread,
                    }) => {
                        mix(&mut hasher, 2u8);
                        mix(&mut hasher, (color.r, color.g, color.b, color.a));
                        mix(&mut hasher, offset.x.to_bits());
                        mix(&mut hasher, offset.y.to_bits());
                        mix(&mut hasher, blur_sigma.to_bits());
                        mix(&mut hasher, spread.to_bits());
                    }
                }
                match bounds {
                    None => mix(&mut hasher, 0u8),
                    Some(b) => {
                        mix(&mut hasher, 1u8);
                        mix(&mut hasher, (b.x.to_bits(), b.y.to_bits()));
                        mix(&mut hasher, (b.width.to_bits(), b.height.to_bits()));
                    }
                }
            }
            DrawCommand::EndLayer => mix(&mut hasher, 10u8),
            DrawCommand::DrawBackdropBlur { .. } => {
                eligible = false;
                mix(&mut hasher, 11u8);
            }
            DrawCommand::PushOpacityMask(mask) => {
                mix(&mut hasher, 12u8);
                match mask {
                    crate::core::OpacityMask::Gradient(p, t) => {
                        mix(&mut hasher, 0u8);
                        paint(&mut hasher, p);
                        mix(&mut hasher, t.a.to_bits());
                        mix(&mut hasher, t.b.to_bits());
                        mix(&mut hasher, t.c.to_bits());
                        mix(&mut hasher, t.d.to_bits());
                        mix(&mut hasher, t.e.to_bits());
                        mix(&mut hasher, t.f.to_bits());
                    }
                    crate::core::OpacityMask::Path(p, t) => {
                        mix(&mut hasher, 1u8);
                        path(&mut hasher, p);
                        // Full linear transform (REN-02):
                        // a–d scale/shear the mask path just
                        // as e/f translate it.
                        mix(&mut hasher, t.a.to_bits());
                        mix(&mut hasher, t.b.to_bits());
                        mix(&mut hasher, t.c.to_bits());
                        mix(&mut hasher, t.d.to_bits());
                        mix(&mut hasher, t.e.to_bits());
                        mix(&mut hasher, t.f.to_bits());
                    }
                }
            }
            DrawCommand::PopOpacityMask => mix(&mut hasher, 13u8),
        }
    }
    (hasher.finish(), eligible)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{BlendMode, StrokeCap, StrokeJoin, Transform2D};
    use crate::{Color, FillRule, Paint, Path, Point};

    #[test]
    fn filtering_keeps_content_between_separate_damage_rects() {
        let fill = |y: i128| DrawCommand::FillRoundedRect {
            rect: RoundedRect {
                x: 0,
                y,
                width: 20,
                height: 20,
                radius: 0,
            },
            top: Color(0, 0, 0),
            bottom: Color(0, 0, 0),
        };
        let commands = [fill(0), fill(100), fill(200), fill(300)];
        let damage = [(0, 0, 20, 20), (0, 200, 20, 220)];
        assert_eq!(filter_command_indices(&commands, &damage), [0, 1, 2]);
    }

    /// M06.3: device bounds must cover rotated geometry and
    /// stroke expansion, and structural commands must never
    /// report bounds (they are never skipped).
    #[test]
    fn command_bounds_preserve_path_origin() {
        // MAT-14 residual (KMF.2): a path starting at the
        // origin must produce damage bounds covering (0,0);
        // the pre-fix Path::bounds dropped the origin corner.
        let mut path = crate::core::Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(5.0, 5.0));
        let cmd = DrawCommand::DrawPath {
            path,
            transform: Transform2D::IDENTITY,
            paint: Paint::default(),
        };
        let bounds = command_device_bounds(&cmd).expect("path bounds");
        assert!(
            bounds.0 <= 0 && bounds.1 <= 0 && bounds.2 >= 5 && bounds.3 >= 5,
            "origin corner must be covered: {bounds:?}"
        );
    }

    #[test]
    fn command_bounds_cover_rotation_stroke_and_structure() {
        let rotated = Transform2D::from_rotation(0.7);
        let path_cmd = DrawCommand::DrawPath {
            path: triangle_path(),
            transform: rotated,
            paint: Paint {
                style: crate::core::PaintStyle::Stroke,
                stroke_width: 6.0,
                ..Paint::default()
            },
        };
        let bounds = command_device_bounds(&path_cmd).expect("path bounds");
        // Every transformed corner of the raw triangle bounds
        // (0,0)-(10,8) must lie inside the reported AABB.
        for (x, y) in [(0.0, 0.0), (10.0, 0.0), (10.0, 8.0), (0.0, 8.0)] {
            let p = rotated.map_point(Point::new(x, y));
            assert!(
                p.x >= bounds.0 as f32
                    && p.x <= bounds.2 as f32
                    && p.y >= bounds.1 as f32
                    && p.y <= bounds.3 as f32,
                "corner {p:?} outside {bounds:?}"
            );
        }
        // Stroke expansion widens the box beyond pure geometry.
        let plain = DrawCommand::DrawPath {
            path: triangle_path(),
            transform: Transform2D::IDENTITY,
            paint: Paint::default(),
        };
        let fill_bounds = command_device_bounds(&plain).expect("fill bounds");
        let mut stroke_cmd = plain.clone();
        if let DrawCommand::DrawPath { paint, .. } = &mut stroke_cmd {
            paint.style = crate::core::PaintStyle::Stroke;
            paint.stroke_width = 6.0;
        }
        let stroke_bounds = command_device_bounds(&stroke_cmd).expect("stroke bounds");
        assert!(stroke_bounds.0 < fill_bounds.0 && stroke_bounds.2 > fill_bounds.2);
        // KMF.3: local-space stroke bounds under diag(4, 1)
        // cover the transformed outline (x 36..44 for a
        // width-2 vertical segment at local x=10).
        let mut vline = Path::new();
        vline.move_to(Point::new(10.0, 0.0));
        vline.line_to(Point::new(10.0, 20.0));
        let local_cmd = DrawCommand::DrawPath {
            path: vline,
            transform: Transform2D::from_scale(4.0, 1.0),
            paint: Paint::stroke(Color(255, 255, 255), 2.0)
                .with_stroke_space(crate::core::StrokeSpace::Local),
        };
        let local_bounds = command_device_bounds(&local_cmd).expect("local stroke bounds");
        assert!(
            local_bounds.0 <= 36 && local_bounds.2 >= 44,
            "local outline x 36..44 inside {local_bounds:?}"
        );
        // KMF.10A §8: text bounds cover extreme valid
        // placements (single glyph offset -3.5em x, +2.5em
        // descender at size 10: ink x 65..85, y 95..125).
        let text_cmd = DrawCommand::DrawText {
            x: 100,
            y: 100,
            value: "X".to_string(),
            color: Color(0, 0, 0),
            family: crate::FontFamily::default(),
            style: crate::TextStyle::new(10.0),
            wrap: crate::TextWrap::Word,
            align: crate::TextAlign::Start,
            max_width: None,
            transform: Transform2D::IDENTITY,
        };
        let text_bounds = command_device_bounds(&text_cmd).expect("text bounds");
        assert!(
            text_bounds.0 <= 65 && text_bounds.2 >= 85,
            "extreme x placement covered: {text_bounds:?}"
        );
        assert!(
            text_bounds.1 <= 60 && text_bounds.3 >= 125,
            "extreme y placement covered: {text_bounds:?}"
        );
        assert_eq!(
            command_device_bounds(&DrawCommand::PushClip(Clip {
                left: 0,
                top: 0,
                right: 10,
                bottom: 10,
            })),
            None
        );
        assert_eq!(
            command_device_bounds(&DrawCommand::Clear(Color(0, 0, 0))),
            None
        );
        assert_eq!(command_device_bounds(&DrawCommand::EndLayer), None);
    }

    /// M06.4: damage filtering drops only disjoint draws at
    /// layer depth zero; structural commands and layer
    /// interiors are always kept, in order.
    #[test]
    fn damage_filter_keeps_structure_and_layer_interiors() {
        let rect = |x: i128| DrawCommand::FillRoundedRect {
            rect: RoundedRect {
                x,
                y: 0,
                width: 10,
                height: 10,
                radius: 0,
            },
            top: Color(255, 0, 0),
            bottom: Color(255, 0, 0),
        };
        let clip = Clip {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let commands = vec![
            DrawCommand::Clear(Color(0, 0, 0)),
            DrawCommand::PushClip(clip),
            rect(0),
            rect(500),
            DrawCommand::BeginLayer {
                options: crate::core::LayerOptions::default(),
                bounds: None,
            },
            rect(500),
            DrawCommand::EndLayer,
            DrawCommand::PopClip,
        ];
        let kept = filter_command_indices(&commands, &[(0, 0, 50, 50)]);
        // Far rect outside the layer (index 3) is dropped; the
        // identical rect inside the layer is kept; structure
        // preserved, in order, without cloning payloads.
        assert_eq!(kept, vec![0, 1, 2, 4, 5, 6, 7]);
        assert!(
            matches!(commands[kept[2] as usize], DrawCommand::FillRoundedRect { rect, .. } if rect.x == 0)
        );
        assert!(matches!(
            commands[kept[3] as usize],
            DrawCommand::BeginLayer { .. }
        ));
        assert!(
            matches!(commands[kept[4] as usize], DrawCommand::FillRoundedRect { rect, .. } if rect.x == 500)
        );
        assert!(matches!(commands[kept[5] as usize], DrawCommand::EndLayer));
        assert!(matches!(commands[kept[6] as usize], DrawCommand::PopClip));
    }

    fn triangle_path() -> Path {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(10.0, 0.0));
        path.line_to(Point::new(5.0, 8.0));
        path.close();
        path
    }

    fn draw_with(paint: Paint) -> Vec<DrawCommand> {
        vec![DrawCommand::DrawPath {
            path: triangle_path(),
            transform: Transform2D::IDENTITY,
            paint,
        }]
    }

    /// REN-02 (M00.1): every raster-relevant Paint field
    /// must change the retained-command hash; previously
    /// opacity/blend/fill/cap/join/miter collided.
    #[test]
    fn hash_commands_distinguishes_paint_fields() {
        let base = Paint {
            brush: crate::core::Brush::Solid(Color(200, 30, 30)),
            ..Paint::default()
        };
        let (base_hash, _) = hash_commands(&draw_with(base.clone()));
        let variants: Vec<Paint> = vec![
            Paint {
                opacity: 128,
                ..base.clone()
            },
            Paint {
                blend_mode: BlendMode::Multiply,
                ..base.clone()
            },
            Paint {
                fill_rule: FillRule::EvenOdd,
                ..base.clone()
            },
            Paint {
                cap: StrokeCap::Round,
                ..base.clone()
            },
            Paint {
                join: StrokeJoin::Round,
                ..base.clone()
            },
            Paint {
                miter_limit: 9.0,
                ..base.clone()
            },
        ];
        for variant in variants {
            let (hash, _) = hash_commands(&draw_with(variant));
            assert_ne!(hash, base_hash);
        }
        // Identical commands still hash identically.
        let (again, _) = hash_commands(&draw_with(base));
        assert_eq!(again, base_hash);
    }

    #[test]
    fn hash_commands_distinguishes_mask_linear_transform() {
        let paint = Paint {
            brush: crate::core::Brush::Solid(Color(0, 0, 0)),
            ..Default::default()
        };
        let path = triangle_path();
        let scaled = Transform2D {
            a: 2.0,
            ..Transform2D::IDENTITY
        };
        let (h1, _) = hash_commands(&[
            DrawCommand::PushOpacityMask(crate::core::OpacityMask::Path(
                path.clone(),
                Transform2D::IDENTITY,
            )),
            DrawCommand::DrawPath {
                path,
                transform: Transform2D::IDENTITY,
                paint,
            },
        ]);
        let (h2, _) = hash_commands(&[
            DrawCommand::PushOpacityMask(crate::core::OpacityMask::Path(triangle_path(), scaled)),
            DrawCommand::DrawPath {
                path: triangle_path(),
                transform: Transform2D::IDENTITY,
                paint: Paint::default(),
            },
        ]);
        assert_ne!(h1, h2);
    }
}
