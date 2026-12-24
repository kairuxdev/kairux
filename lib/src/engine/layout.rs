//! Measurement and arrangement of positioned views.
//!
//! Layout does not draw pixels, modify the surface or
//! record events. The representation retains a reference to
//! the view and to the already positioned children: the composition
//! pass (`compositor`) consumes that structure without
//! recalculating dimensions.

use std::collections::HashMap;

use crate::typography::{FontManager, FontManagerError, LayoutConfig, TextWrap};

use super::layout_cache::{CachedLayout, LayoutCache};
use crate::core::WindowInsets;
use crate::{
    Axis, BoxConstraints, ButtonId, Content, CrossAxisAlignment, Flow, HorizontalAlignment, Length,
    MainAxisAlignment, ScrollId, VerticalAlignment, View,
};

/// Effective flex weight of a stack child along `axis`
/// (Phase M03): explicit `flex(w)` wins; `Length::Fill`
/// on the main axis weighs as tight flex 1.
fn effective_flex(view: &View, axis: Axis) -> u32 {
    if view.flex > 0 {
        return view.flex;
    }
    let fill = match axis {
        Axis::Horizontal => view.width_length == Some(Length::Fill),
        Axis::Vertical => view.height_length == Some(Length::Fill),
    };
    if fill { 1 } else { 0 }
}

/// Minimum sizes a stack child imposes on its parent
/// distribution (Phase M03, LAY-01): explicit Box
/// min fields plus min-lengths resolved against the
/// offered references. `Auto`/`Fill` mins contribute 0.
fn child_minimums(
    view: &View,
    reference_w: Option<usize>,
    reference_h: Option<usize>,
) -> (usize, usize) {
    let (mut min_w, mut min_h) = (0usize, 0usize);
    if let Content::Box {
        min_width,
        min_height,
        ..
    } = &view.content
    {
        min_w = crate::core::unpack_len(*min_width).unwrap_or(0);
        min_h = crate::core::unpack_len(*min_height).unwrap_or(0);
    }
    if let Some(min) = view.min_width_length {
        min_w = min_w.max(min.resolve_px(reference_w, min_w));
    }
    if let Some(min) = view.min_height_length {
        min_h = min_h.max(min.resolve_px(reference_h, min_h));
    }
    (min_w, min_h)
}

/// Shared empty text-position slice for the overwhelming
/// majority of nodes (KPA-03B): avoids a zero-size Arc
/// allocation per measured node.
type TextCaretPosition = (usize, f32, f32, crate::editing::CaretAffinity);

fn empty_text_positions() -> std::sync::Arc<[TextCaretPosition]> {
    static EMPTY: std::sync::OnceLock<std::sync::Arc<[TextCaretPosition]>> =
        std::sync::OnceLock::new();
    EMPTY.get_or_init(|| std::sync::Arc::from(&[][..])).clone()
}

/// Cache-identity key for a set of unconsumed safe-area
/// insets (LAY-11a): exact inset bits, because the previous
/// quarter-pixel quantization collided (10.99 and 11.01 both
/// mapped to 44) while padding ceils them differently
/// (11 vs 12). Shared by `measure_entry` (cache key) and
/// skeleton capture (KPA-03B SafeArea child sharing): each
/// measured node records the key of the insets it was
/// actually measured with, so a parent can find the child's
/// own cache entry even when a `SafeArea` consumed part of
/// the insets in between.
fn safe_insets_key(safe: WindowInsets) -> u64 {
    let clean = |v: f32| -> u32 {
        if v.is_finite() && v > 0.0 {
            v.to_bits()
        } else {
            0
        }
    };
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for value in [safe.top, safe.left, safe.right, safe.bottom] {
        h ^= u64::from(clean(value));
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

pub(super) struct Layout<'a> {
    pub(super) view: &'a View,
    pub(super) axis: Option<Axis>,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) children: Vec<(usize, usize, Layout<'a>)>,
    /// Insertion positions `(byte_offset, x, y)` of a text
    /// field (empty on other views; `y` is the visual line
    /// top, 0 for single-line fields). Shared immutable
    /// storage (KPA-03B): cache hits hand out the skeleton's
    /// slice instead of deep-cloning it per restore.
    pub(super) text_positions: std::sync::Arc<[TextCaretPosition]>,
    pub(super) text_cells: std::sync::Arc<[(crate::editing::VisualCell, f32)]>,
    /// Natural text height in logical px before any
    /// min/max-line clamping (text fields only; 0 elsewhere).
    pub(super) text_height: usize,
    /// Logical line height in px (text fields only; 0
    /// elsewhere).
    pub(super) text_line_height: usize,
    /// Natural measured size, before any parent allocation
    /// overwrote `width`/`height` in arrange (Phase 07H.2
    /// overflow inspector).
    pub(super) measured_width: usize,
    pub(super) measured_height: usize,
    /// Resolved safe-area padding `(left, top, right,
    /// bottom)` in logical px (zero outside `SafeArea`).
    pub(super) safe_pad: (usize, usize, usize, usize),
    /// `safe_insets_key` of the insets this node was measured
    /// with (KPA-03B): lets skeleton capture look up each
    /// child's own cache entry by its real identity.
    pub(super) safe_key: u64,
    /// Baseline offset from the node's top edge in logical
    /// px (text nodes only; 0 = none).
    pub(super) baseline: usize,
    /// Local constraints this node was measured with
    /// (Phase 07H.2 `LayoutBuilder` measure pass).
    pub(super) local_constraints: BoxConstraints,
}

impl<'a> Layout<'a> {
    /// Returns the field's vertical bounds in local coordinates.
    /// Each scroll ancestor brings it closer to its visible area before painting.
    pub(super) fn reveal_text_field(
        &self,
        target: ButtonId,
        offsets: &mut HashMap<ScrollId, usize>,
    ) -> Option<(usize, usize)> {
        if self.view.button == Some(target)
            && matches!(self.view.content, Content::TextField { .. })
        {
            return Some((0, self.height));
        }

        let (y, child, (mut top, mut bottom)) =
            self.children.iter().find_map(|(_, y, child)| {
                child
                    .reveal_text_field(target, offsets)
                    .map(|bounds| (*y, child, bounds))
            })?;
        if let Content::Scroll { id, direction, .. } = self.view.content
            && direction == crate::core::ScrollDirection::Vertical
        {
            let height = self
                .height
                .saturating_sub(self.view.padding.saturating_mul(2));
            if height == 0 {
                return None;
            }
            let max_offset = child.height.saturating_sub(height);
            let offset = offsets.get(&id).copied().unwrap_or(0).min(max_offset);
            let next = offset
                .max(bottom.saturating_sub(height))
                .min(top)
                .min(max_offset);
            offsets.insert(id, next);
            top = top.saturating_sub(next).min(height);
            bottom = bottom.saturating_sub(next).min(height);
        }
        let origin = self.view.padding.saturating_add(y);
        Some((origin.saturating_add(top), origin.saturating_add(bottom)))
    }

    pub(super) fn measure(
        view: &'a View,
        available_width: usize,
        fonts: &FontManager,
        density: f32,
    ) -> Result<Self, FontManagerError> {
        // Intrinsic/compat entry: no height bound, no
        // unconsumed insets. Historical width 0 meant
        // "unbounded probe" at this boundary only; the
        // engine core now distinguishes None (unbounded)
        // from Some(0) (real zero) internally (LAY-02).
        Self::measure_entry(
            view,
            BoxConstraints::new(
                0,
                if available_width == 0 {
                    None
                } else {
                    Some(available_width)
                },
                0,
                None,
            ),
            WindowInsets::ZERO,
            fonts,
            density,
            &mut None,
        )
    }

    /// Sized root entry (Phase 07H.2): measures with a
    /// height bound and the frame's unconsumed safe
    /// insets, optionally through the incremental cache.
    /// `safe` is threaded down the tree by value; each
    /// `SafeArea` consumes its enabled sides for its
    /// subtree only (siblings keep the full remainder).
    pub(super) fn measure_sized(
        view: &'a View,
        width: usize,
        height: Option<usize>,
        safe: WindowInsets,
        fonts: &FontManager,
        density: f32,
        cache: Option<&mut LayoutCache>,
    ) -> Result<Self, FontManagerError> {
        let mut cache = cache;
        if let Some(cache) = cache.as_deref_mut() {
            // KPA-03B: drop last pass's pointer-keyed hash map
            // (capacity retained). measure_entry rebuilds it
            // lazily on the first miss of this pass, so a
            // root-hit (unchanged) frame never pays for it.
            cache.hashes.clear();
        }
        Self::measure_entry(
            view,
            BoxConstraints::new(0, Some(width), 0, height),
            safe,
            fonts,
            density,
            &mut cache.map(|cache| cache as &mut LayoutCache),
        )
    }

    fn measure_entry(
        view: &'a View,
        constraints: BoxConstraints,
        safe: WindowInsets,
        fonts: &FontManager,
        density: f32,
        cache: &mut Option<&mut LayoutCache>,
    ) -> Result<Self, FontManagerError> {
        let density = if density.is_finite() && density > 0.0 {
            density
        } else {
            1.0
        };
        if let Some(cache) = cache.as_deref_mut() {
            let (hash, has_custom) = match cache.hashes.get(&(view as *const View)) {
                Some(&memoized) => memoized,
                None => {
                    let streamed = view.layout_hash();
                    if cache.hashes.is_empty() {
                        // First miss of this pass: memoize the
                        // subtree bottom-up for descendants,
                        // reusing the retained map allocation.
                        view.fill_subtree_layout_hashes(&mut cache.hashes);
                    }
                    streamed
                }
            };
            // Key includes the height bound and the safe
            // insets: both can change measured sizes
            // (LayoutBuilder subtrees are never cached;
            // SafeArea padding depends on the insets).
            let safe_key_value = safe_insets_key(safe);
            let key = (
                hash,
                constraints.max_width.map_or(u64::MAX, |w| w as u64),
                constraints.min_width as u64,
                fonts.generation(),
                density.to_bits(),
                constraints.max_height.map_or(u64::MAX, |h| h as u64),
                constraints.min_height as u64,
                safe_key_value,
            );
            if !has_custom && let Some(cached) = cache.get(key) {
                return Ok(cached.restore(view));
            }
            let layout = Self::measure_inner(
                view,
                constraints,
                safe,
                fonts,
                density,
                &mut Some(&mut *cache),
            )?;
            if !has_custom {
                let (captured, captured_bytes) = CachedLayout::capture_shared(
                    &layout,
                    cache,
                    fonts.generation(),
                    density.to_bits(),
                );
                cache.insert(key, captured, captured_bytes);
            }
            return Ok(layout);
        }
        Self::measure_inner(view, constraints, safe, fonts, density, cache)
    }

    fn measure_inner(
        view: &'a View,
        constraints: BoxConstraints,
        safe: WindowInsets,
        fonts: &FontManager,
        density: f32,
        cache: &mut Option<&mut LayoutCache>,
    ) -> Result<Self, FontManagerError> {
        // None = unbounded (intrinsic probe); Some(0) is a
        // real zero bound and must not behave as unbounded
        // (LAY-02).
        let available_width = constraints.max_width;
        let height_bound = constraints.max_height;
        let inset = view.padding.saturating_mul(2);
        // LAY-19 (Phase M01): content_max_width is read only
        // by Scroll measure/arrange/composite; setting it on
        // any other node silently did nothing. Flag misuse
        // in debug builds instead of letting it pass.
        debug_assert!(
            view.content_max_width.is_none() || matches!(view.content, Content::Scroll { .. }),
            "content_max_width only applies to VerticalScroll"
        );
        let mut axis = None;
        let mut children = Vec::new();
        let mut text_positions: Vec<TextCaretPosition> = Vec::new();
        let mut text_cells: Vec<(crate::editing::VisualCell, f32)> = Vec::new();
        let mut text_height = 0usize;
        let mut text_line_height = 0usize;
        let mut safe_pad = (0usize, 0usize, 0usize, 0usize);
        let mut baseline = 0usize;
        let (width, height) = match &view.content {
            Content::Image(_, width, height, _) => (
                match available_width {
                    None => *width,
                    Some(avail) => (*width).min(avail.saturating_sub(inset)),
                },
                *height,
            ),
            Content::Custom(paint) => {
                // Custom content reserves the box its measure()
                // reports, capped by available width like Image.
                let (width, height) = paint.measure();
                (
                    match available_width {
                        None => width,
                        Some(avail) => width.min(avail.saturating_sub(inset)),
                    },
                    height,
                )
            }
            Content::TextField(c) => {
                let crate::core::TextFieldContent {
                    text,
                    placeholder,
                    style,
                    family,
                    multiline,
                    min_lines,
                    max_lines,
                    ..
                } = &**c;
                let shown: &str = if text.is_empty() {
                    placeholder.as_deref().unwrap_or("")
                } else {
                    text
                };
                // One text layout for measure and paint (no
                // duplicate shaping): single-line fields keep
                // the historical no-wrap layout; multiline
                // fields wrap at the inner width they will be
                // painted at, so logical and visual lines
                // anywhere else come from this same result.
                let inner_avail = available_width.map(|avail| avail.saturating_sub(inset));
                let config = if *multiline {
                    let mut config = LayoutConfig::new().density(density).wrap(TextWrap::Word);
                    if let Some(inner) = inner_avail.filter(|inner| *inner > 0) {
                        // `LayoutConfig::max_width` is logical
                        // (the layout engine scales it by the
                        // config density internally), matching
                        // the painter's configuration exactly.
                        config = config.max_width(inner as f32);
                    }
                    config
                } else {
                    LayoutConfig::new().density(density).wrap(TextWrap::None)
                };
                let managed = fonts.layout(family, shown, style, &config)?;
                // Exact logical line step for glyph-line
                // positions (paint parity); whole pixels
                // for the field's own line-count bounds.
                let raw_line_step = managed.layout.line_height / density;
                let line_height_logical = if raw_line_step.is_finite() && raw_line_step > 0.0 {
                    raw_line_step
                } else {
                    1.0
                };
                text_line_height = line_height_logical.ceil().max(1.0) as usize;
                text_height = managed.layout.logical_height().ceil().max(0.0) as usize;
                if *multiline {
                    // The painter re-lays-out at its own line
                    // step; sizing the box to whole measured
                    // lines keeps the last visual line from
                    // clipping at the box edge.
                    let lines_px = managed.layout.lines.len().saturating_mul(text_line_height);
                    text_height = text_height.max(lines_px.max(1));
                }
                let grapheme_bounds = crate::typography::grapheme_boundaries(text);
                for (index, line) in managed.layout.lines.iter().enumerate() {
                    if !*multiline && index > 0 {
                        break;
                    }
                    let y = if *multiline {
                        index as f32 * line_height_logical
                    } else {
                        0.0
                    };
                    let cells = crate::editing::visual_cells_with_bounds(line, &grapheme_bounds);
                    if cells.is_empty() {
                        let byte = if index == 0 {
                            0
                        } else {
                            managed.layout.lines[..index]
                                .iter()
                                .flat_map(|l| &l.glyphs)
                                .map(|g| g.byte_end)
                                .max()
                                .map(|end| {
                                    if text.get(end..).is_some_and(|s| s.starts_with("\r\n")) {
                                        end + 2
                                    } else {
                                        end + text
                                            .get(end..)
                                            .and_then(|s| s.chars().next())
                                            .map_or(0, char::len_utf8)
                                    }
                                })
                                .unwrap_or(0)
                        };
                        text_positions.push((
                            byte,
                            line.offset_x / density,
                            y,
                            crate::editing::CaretAffinity::Downstream,
                        ));
                    }
                    for mut cell in cells {
                        cell.left /= density;
                        cell.right /= density;
                        text_positions.push((
                            cell.start,
                            if cell.rtl { cell.right } else { cell.left },
                            y,
                            crate::editing::CaretAffinity::Downstream,
                        ));
                        text_positions.push((
                            cell.end,
                            if cell.rtl { cell.left } else { cell.right },
                            y,
                            crate::editing::CaretAffinity::Upstream,
                        ));
                        text_cells.push((cell, y));
                    }
                }
                // Single-line fields scroll internally
                // (scroll_x), so their measured width
                // clamps to the available width instead of
                // reporting the full text width and
                // widening ancestor columns past the
                // viewport (Phase 07G gallery audit).
                // Unbounded (None) keeps the natural width.
                // Bounded clamps to the inner width (the
                // field scrolls internally); a bound eaten
                // by padding keeps the natural width, as
                // before LAY-02 (fields never invented a
                // zero measure from padding saturation).
                // Multiline fields instead fill the bounded
                // inner width they wrapped at, so measure and
                // paint wrap identically under stretch.
                let natural = managed.layout.logical_width().ceil().max(0.0) as usize;
                let width = match (available_width, *multiline) {
                    (None, _) => natural,
                    (Some(avail), true) if avail > inset => avail - inset,
                    (Some(avail), false) if avail > inset => natural.min(avail - inset),
                    (Some(_), _) => natural,
                };
                if managed.layout.ascender.is_finite() {
                    baseline =
                        view.padding + (managed.layout.ascender / density).max(0.0).ceil() as usize;
                }
                let height = if *multiline {
                    let line_px = text_line_height.max(1);
                    let min_h = (*min_lines).max(1).saturating_mul(line_px);
                    let max_h = if *max_lines > 0 {
                        (*max_lines * line_px).max(min_h)
                    } else {
                        usize::MAX
                    };
                    text_height.clamp(min_h, max_h)
                } else {
                    text_height
                };
                (width, height)
            }
            Content::Typography {
                value,
                style,
                family,
                wrap,
                align,
                ..
            } => {
                // Same composition as painting, at the
                // frame density (Phase 07G width audit):
                // measuring at density 1 while painting at
                // presentation density lets hinted advances
                // diverge a few percent, so wrapped lines
                // painted wider than they measured and
                // clipped at the screen edge on devices.
                // Sizes are converted back to logical px.
                let inner = available_width.map(|avail| avail.saturating_sub(inset));
                let mut config = LayoutConfig::new()
                    .density(density)
                    .wrap(*wrap)
                    .align(*align);
                // LAY-02 refinement: a real zero bound still
                // wraps (per-character) instead of measuring
                // unbounded; wrap(None) keeps the historical
                // natural width even then (overflow is for
                // the inspector to report, LAY-03/04).
                if *wrap != TextWrap::None
                    && let Some(inner) = inner
                {
                    config = config.max_width(inner as f32);
                }
                let managed = fonts.layout(family, value, style, &config)?;
                if managed.layout.ascender.is_finite() {
                    baseline =
                        view.padding + (managed.layout.ascender / density).max(0.0).ceil() as usize;
                }
                (
                    managed.layout.logical_width().ceil().max(0.0) as usize,
                    managed.layout.logical_height().ceil().max(0.0) as usize,
                )
            }
            Content::SafeArea {
                child,
                left,
                top,
                right,
                bottom,
                minimum,
            } => {
                // Each enabled side pads by the larger of
                // the unconsumed inset and the configured
                // minimum, and consumes the inset portion
                // for the subtree: a nested SafeArea then
                // only adds its own minimums. Disabled
                // sides pass their remainder through.
                fn applied(enabled: bool, remaining: f32, minimum: usize) -> (usize, f32) {
                    let remaining = if remaining.is_finite() && remaining > 0.0 {
                        remaining
                    } else {
                        0.0
                    };
                    if !enabled {
                        return (0, remaining);
                    }
                    let want = remaining.max(minimum as f32);
                    let pad = if want.is_finite() {
                        want.ceil().max(0.0) as usize
                    } else {
                        minimum
                    };
                    (pad, remaining - remaining.min(want))
                }
                let (pad_l, rem_l) = applied(*left, safe.left, minimum.left);
                let (pad_t, rem_t) = applied(*top, safe.top, minimum.top);
                let (pad_r, rem_r) = applied(*right, safe.right, minimum.right);
                let (pad_b, rem_b) = applied(*bottom, safe.bottom, minimum.bottom);
                safe_pad = (pad_l, pad_t, pad_r, pad_b);
                let h_pad = pad_l.saturating_add(pad_r);
                let v_pad = pad_t.saturating_add(pad_b);
                let child_avail =
                    available_width.map(|avail| avail.saturating_sub(inset).saturating_sub(h_pad));
                let child_max_h =
                    height_bound.map(|h| h.saturating_sub(inset).saturating_sub(v_pad));
                let child = Self::measure_entry(
                    child,
                    BoxConstraints::new(
                        constraints.min_width.saturating_sub(h_pad),
                        child_avail,
                        constraints.min_height.saturating_sub(v_pad),
                        child_max_h,
                    ),
                    WindowInsets {
                        left: rem_l,
                        top: rem_t,
                        right: rem_r,
                        bottom: rem_b,
                    },
                    fonts,
                    density,
                    cache,
                )?;
                let size = (
                    child.width.saturating_add(h_pad),
                    child.height.saturating_add(v_pad),
                );
                children.push((0, 0, child));
                size
            }
            Content::Box {
                child,
                width,
                height,
                min_width,
                max_width,
                min_height,
                max_height,
                ..
            } => {
                let width = crate::core::unpack_len(*width);
                let height = crate::core::unpack_len(*height);
                let min_width = crate::core::unpack_len(*min_width);
                let max_width = crate::core::unpack_len(*max_width);
                let min_height = crate::core::unpack_len(*min_height);
                let max_height = crate::core::unpack_len(*max_height);
                // Saturating constraints, without arithmetic
                // infinities: each explicit limit trims the
                // child's available space and the resulting size.
                let mut child_avail = available_width.map(|avail| avail.saturating_sub(inset));
                if let Some(w) = width {
                    child_avail = Some(child_avail.map_or(w, |a| a.min(w)));
                }
                if let Some(m) = max_width {
                    child_avail = Some(child_avail.map_or(m, |a| a.min(m)));
                }
                if let Some(m) = min_width {
                    child_avail = Some(child_avail.map_or(m, |a| a.max(m)));
                }
                // Height bound for the child mirrors the
                // width logic: incoming bound (deflated by
                // own padding), tightened by explicit
                // height/max, raised by min.
                let mut child_max_h = height_bound.map(|h| h.saturating_sub(inset));
                for bound in [height, max_height].into_iter().flatten() {
                    child_max_h = Some(child_max_h.map_or(bound, |v| v.min(bound)));
                }
                if let Some(m) = min_height {
                    child_max_h = Some(child_max_h.map_or(m, |v| v.max(m)));
                }
                let child = Self::measure_entry(
                    child,
                    BoxConstraints::new(
                        min_width.unwrap_or(0),
                        child_avail,
                        min_height.unwrap_or(0),
                        child_max_h,
                    ),
                    safe,
                    fonts,
                    density,
                    cache,
                )?;
                let mut size_w = width.unwrap_or(child.width);
                if let Some(m) = max_width {
                    size_w = size_w.min(m);
                }
                if let Some(m) = min_width {
                    size_w = size_w.max(m);
                }
                let mut size_h = height.unwrap_or(child.height);
                if let Some(m) = max_height {
                    size_h = size_h.min(m);
                }
                if let Some(m) = min_height {
                    size_h = size_h.max(m);
                }
                children.push((0, 0, child));
                (size_w, size_h)
            }
            Content::Transform { child, .. } => {
                // Render-only (M06.2): layout passes through
                // exactly like SafeArea without insets — the
                // child measures against the same constraints
                // (minus this node's padding inset) and the
                // node takes the child's size.
                let child = Self::measure_entry(
                    child,
                    BoxConstraints::new(
                        constraints.min_width.saturating_sub(inset),
                        available_width.map(|avail| avail.saturating_sub(inset)),
                        constraints.min_height.saturating_sub(inset),
                        height_bound.map(|h| h.saturating_sub(inset)),
                    ),
                    safe,
                    fonts,
                    density,
                    cache,
                )?;
                let size = (child.width, child.height);
                children.push((0, 0, child));
                size
            }
            Content::Reveal(progress, child) => {
                let child = Self::measure_entry(
                    child,
                    BoxConstraints::new(
                        0,
                        available_width.map(|avail| avail.saturating_sub(inset)),
                        0,
                        height_bound.map(|h| h.saturating_sub(inset)),
                    ),
                    safe,
                    fonts,
                    density,
                    cache,
                )?;
                let max = u128::from(u16::MAX);
                let height =
                    ((child.height as u128 * u128::from(*progress) + max / 2) / max) as usize;
                let width = child.width;
                children.push((0, 0, child));
                (width, height)
            }
            Content::Scroll {
                direction, child, ..
            } => {
                match direction {
                    crate::core::ScrollDirection::Vertical => {
                        let cap = view.content_max_width.unwrap_or(usize::MAX);
                        let width_bound =
                            available_width.map(|avail| avail.saturating_sub(inset).min(cap));
                        // Scrollable axis is unbounded for the
                        // child: its natural height defines the
                        // scrollable extent.
                        let child = Self::measure_entry(
                            child,
                            BoxConstraints::new(0, width_bound, 0, None),
                            safe,
                            fonts,
                            density,
                            cache,
                        )?;
                        // LAY-08: report the capped width, not the
                        // child's (ancestors measure the cap now;
                        // centering/clipping already used it).
                        let width = child.width.min(cap);
                        children.push((0, 0, child));
                        (width, 0)
                    }
                    crate::core::ScrollDirection::Horizontal => {
                        // Symmetric: width unbounded (natural width
                        // defines the extent), height bounded.
                        let child = Self::measure_entry(
                            child,
                            BoxConstraints::new(
                                0,
                                None,
                                0,
                                height_bound.map(|h| h.saturating_sub(inset)),
                            ),
                            safe,
                            fonts,
                            density,
                            cache,
                        )?;
                        let height = child.height;
                        children.push((0, 0, child));
                        (0, height)
                    }
                }
            }
            Content::Stack(flow, views) => {
                let inner_width = available_width.map(|avail| avail.saturating_sub(inset));
                let child_h = height_bound.map(|h| h.saturating_sub(inset));
                for child in views {
                    // LAY-06: stack positioning only applies
                    // inside an overlapping Stack; elsewhere
                    // it is silently ignored — flag misuse.
                    debug_assert!(
                        matches!(flow, Flow::Overlay) || child.stack_position.is_none(),
                        "Positioned only applies inside Stack"
                    );
                    children.push((
                        0,
                        0,
                        Self::measure_entry(
                            child,
                            BoxConstraints::new(0, inner_width, 0, child_h),
                            safe,
                            fonts,
                            density,
                            cache,
                        )?,
                    ));
                }
                let gaps = view.gap.saturating_mul(views.len().saturating_sub(1));
                let direction = match flow {
                    Flow::Fixed(direction) => *direction,
                    Flow::Overlay => Axis::Vertical,
                    Flow::RowOrColumn => {
                        let row_width = children.iter().fold(gaps, |width, (_, _, child)| {
                            width.saturating_add(child.width)
                        });
                        if inner_width.is_none_or(|i| row_width <= i) {
                            Axis::Horizontal
                        } else {
                            Axis::Vertical
                        }
                    }
                    Flow::Wrap => Axis::Horizontal,
                };
                if matches!(flow, Flow::Overlay) {
                    // Overlapping stack: the node takes the
                    // base child's size; overlays are
                    // arranged over the full rect in arrange().
                    children
                        .first()
                        .map(|(_, _, child)| (child.width, child.height))
                        .unwrap_or((0, 0))
                } else if matches!(flow, Flow::Wrap) {
                    // Greedy line packing at the measured
                    // width (arrange() re-packs at the
                    // allocated width, identical in bounded
                    // contexts). A child wider than the
                    // inner width gets a line of its own.
                    let mut total_h = 0usize;
                    let mut line_w = 0usize;
                    let mut line_h = 0usize;
                    let mut max_line_w = 0usize;
                    let mut first_in_line = true;
                    for (_, _, child) in &children {
                        let needed = if first_in_line {
                            child.width
                        } else {
                            line_w.saturating_add(view.gap).saturating_add(child.width)
                        };
                        if !first_in_line && needed > inner_width.unwrap_or(usize::MAX) {
                            total_h = total_h.saturating_add(line_h).saturating_add(view.gap);
                            line_w = child.width;
                            line_h = child.height;
                            first_in_line = false;
                        } else {
                            line_w = needed;
                            line_h = line_h.max(child.height);
                            first_in_line = false;
                        }
                        max_line_w = max_line_w.max(line_w);
                    }
                    if !children.is_empty() {
                        total_h = total_h.saturating_add(line_h);
                    }
                    // Bounded contexts treat Wrap as a
                    // block: it takes the available width.
                    // Unbounded packs one natural line.
                    let width = inner_width.unwrap_or(max_line_w);
                    (width, total_h)
                } else {
                    axis = Some(direction);
                    // Flex children in a row must be measured
                    // with the width that actually remains after
                    // their fixed siblings and the gaps, not the
                    // full inner width. Otherwise wrappable text
                    // inside a flex column wraps at the full row
                    // width and overflows by the fixed siblings'
                    // size (Phase 07B, MessageItem regression).
                    if matches!(direction, Axis::Horizontal) {
                        // Unbounded width: no shares to compute;
                        // first-pass intrinsic measures stand.
                        if let Some(inner_width) = inner_width {
                            let total_weight: u32 = children
                                .iter()
                                .map(|(_, _, child)| effective_flex(child.view, Axis::Horizontal))
                                .sum();
                            if total_weight > 0 {
                                let fixed: usize = children
                                    .iter()
                                    .filter(|(_, _, child)| {
                                        effective_flex(child.view, Axis::Horizontal) == 0
                                    })
                                    .map(|(_, _, child)| child.width)
                                    .sum();
                                let mut pool =
                                    inner_width.saturating_sub(fixed.saturating_add(gaps));
                                let mut weight_left = u128::from(total_weight);
                                for index in 0..children.len() {
                                    let weight =
                                        effective_flex(children[index].2.view, Axis::Horizontal);
                                    if weight == 0 {
                                        continue;
                                    }
                                    let (min_w, min_h) = child_minimums(
                                        children[index].2.view,
                                        Some(inner_width),
                                        child_h,
                                    );
                                    // Share respects the child's
                                    // minimum (LAY-01/09): pool
                                    // saturates; overflow beyond
                                    // the bound is reported, not
                                    // hidden by shrinking mins.
                                    let share = ((pool as u128 * u128::from(weight) / weight_left)
                                        as usize)
                                        .max(min_w);
                                    pool = pool.saturating_sub(share);
                                    weight_left -= u128::from(weight);
                                    children[index].2 = Self::measure_entry(
                                        &views[index],
                                        BoxConstraints::new(min_w, Some(share), min_h, child_h),
                                        safe,
                                        fonts,
                                        density,
                                        cache,
                                    )?;
                                }
                            }
                        }
                    }
                    // Vertical mirror (LAY-09): flex children in
                    // a bounded column re-measure at their
                    // height share so wrapped content heights
                    // match the distribution arrange applies.
                    if matches!(direction, Axis::Vertical)
                        && let Some(bound_h) = child_h
                    {
                        let total_weight: u32 = children
                            .iter()
                            .map(|(_, _, child)| effective_flex(child.view, Axis::Vertical))
                            .sum();
                        if total_weight > 0 {
                            let fixed: usize = children
                                .iter()
                                .filter(|(_, _, child)| {
                                    effective_flex(child.view, Axis::Vertical) == 0
                                })
                                .map(|(_, _, child)| child.height)
                                .sum();
                            let mut pool = bound_h.saturating_sub(fixed.saturating_add(gaps));
                            let mut weight_left = u128::from(total_weight);
                            for index in 0..children.len() {
                                let weight = effective_flex(children[index].2.view, Axis::Vertical);
                                if weight == 0 {
                                    continue;
                                }
                                let (min_w, min_h) = child_minimums(
                                    children[index].2.view,
                                    inner_width,
                                    Some(bound_h),
                                );
                                let share = ((pool as u128 * u128::from(weight) / weight_left)
                                    as usize)
                                    .max(min_h);
                                pool = pool.saturating_sub(share);
                                weight_left -= u128::from(weight);
                                children[index].2 = Self::measure_entry(
                                    &views[index],
                                    BoxConstraints::new(min_w, inner_width, min_h, Some(share)),
                                    safe,
                                    fonts,
                                    density,
                                    cache,
                                )?;
                            }
                        }
                    }
                    let mut along = gaps;
                    let mut across = 0;
                    for (_, _, child) in &children {
                        let (advance, breadth) = direction.orient(child.width, child.height);
                        along = along.saturating_add(advance);
                        across = across.max(breadth);
                    }
                    direction.orient(along, across)
                }
            }
        };
        // Desired/min/max lengths (Phase M03): resolved
        // against the offered constraints (the reference),
        // outer size (padding included). Max clamps first,
        // min wins on conflict (BoxConstraints rule). The
        // offered max itself never clamps here: exceeding
        // it is overflow to report, not to hide (LAY-03).
        let mut final_width = width.saturating_add(inset);
        let mut final_height = height.saturating_add(inset);
        if let Some(length) = view.width_length {
            final_width = length.resolve_px(constraints.max_width, final_width);
        }
        if let Some(length) = view.height_length {
            final_height = length.resolve_px(constraints.max_height, final_height);
        }
        if let Some(max) = view.max_width_length {
            final_width = final_width.min(max.resolve_px(constraints.max_width, final_width));
        }
        if let Some(max) = view.max_height_length {
            final_height = final_height.min(max.resolve_px(constraints.max_height, final_height));
        }
        if let Some(min) = view.min_width_length {
            final_width = final_width.max(min.resolve_px(constraints.max_width, final_width));
        }
        if let Some(min) = view.min_height_length {
            final_height = final_height.max(min.resolve_px(constraints.max_height, final_height));
        }
        // Offered minimums are a floor on the measured size
        // (LAY-01): parents that demand a minimum (Box mins,
        // flex shares) get it at measure time, not only at
        // arrange. Offered maximums deliberately do NOT
        // clamp here — exceeding them is overflow (LAY-03).
        final_width = final_width.max(constraints.min_width);
        final_height = final_height.max(constraints.min_height);
        Ok(Self {
            view,
            axis,
            width: final_width,
            height: final_height,
            children,
            text_cells: std::sync::Arc::from(text_cells),
            text_positions: if text_positions.is_empty() {
                empty_text_positions()
            } else {
                std::sync::Arc::from(text_positions)
            },
            text_height,
            text_line_height,
            measured_width: final_width,
            measured_height: final_height,
            safe_pad,
            safe_key: safe_insets_key(safe),
            baseline,
            local_constraints: constraints,
        })
    }

    pub(super) fn arrange_root(&mut self, width: usize, height: usize) {
        let box_aligned = matches!(
            &self.view.content,
            Content::Box { halign, valign, .. }
                if *halign != HorizontalAlignment::Start
                    || *valign != VerticalAlignment::Start
        );
        let is_overlay = matches!(
            &self.view.content,
            Content::Stack(crate::core::Flow::Overlay, _)
        );
        let is_wrap = matches!(
            &self.view.content,
            Content::Stack(crate::core::Flow::Wrap, _)
        );
        if matches!(self.view.content, Content::Scroll { .. })
            || box_aligned
            || is_overlay
            || is_wrap
            || matches!(self.view.content, Content::SafeArea { .. })
            || matches!(self.view.content, Content::Transform { .. })
        {
            self.arrange(width, height);
        } else if matches!(self.view.content, Content::Box { .. }) {
            // Keeps the measured box, but arranges the child even
            // when reached here from an aligned container.
            self.arrange(self.width, self.height);
        } else if let Some(axis) = self.axis {
            let (main, cross) = axis.orient(width, height);
            let (natural_main, natural_cross) = axis.orient(self.width, self.height);
            // A layout stack adopts the size its parent
            // offers: measured sizes still govern how much
            // space siblings claim during measure, so parents
            // sizing by content are unaffected, but the
            // arranged rect (background, borders) fills the
            // allotment — the root stack paints the whole
            // window and a stack inside a sized box fills
            // that box (KDX-R0 fill semantics). When the
            // offered size is the measured size (the common
            // nested case) this is a no-op; when the content
            // is larger, natural size wins and the overflow
            // is reported by the existing inspector.
            //
            // Interactive stacks (a stack carrying a button
            // identity) are the exception: their hit rect
            // stays the measured control bounds unless the
            // parent allots more through flex/stretch in
            // `arrange`, so a button never silently becomes
            // a full-window target by being a root or by
            // sitting in a sized box.
            if self.view.button.is_some() {
                let main = if self
                    .children
                    .iter()
                    .any(|(_, _, child)| effective_flex(child.view, axis) != 0)
                    || self.view.main_alignment != MainAxisAlignment::Start
                {
                    natural_main.max(main)
                } else {
                    natural_main
                };
                let cross = if self.view.stretch
                    || self.view.cross_alignment != CrossAxisAlignment::Start
                {
                    natural_cross.max(cross)
                } else {
                    natural_cross
                };
                let (width, height) = axis.orient(main, cross);
                self.arrange(width, height);
            } else {
                let main = natural_main.max(main);
                let cross = natural_cross.max(cross);
                let (width, height) = axis.orient(main, cross);
                self.arrange(width, height);
            }
        }
    }

    pub(super) fn arrange(&mut self, width: usize, height: usize) {
        let previous = (self.width, self.height);
        self.width = width;
        self.height = height;

        if let Content::Box { halign, valign, .. } = self.view.content {
            let (x, y, child) = &mut self.children[0];
            let inset = self.view.padding.saturating_mul(2);
            let inner = (width.saturating_sub(inset), height.saturating_sub(inset));
            *x = match halign {
                HorizontalAlignment::Start => 0,
                HorizontalAlignment::Center => inner.0.saturating_sub(child.width) / 2,
                HorizontalAlignment::End => inner.0.saturating_sub(child.width),
            };
            *y = match valign {
                VerticalAlignment::Start => 0,
                VerticalAlignment::Center => inner.1.saturating_sub(child.height) / 2,
                VerticalAlignment::End => inner.1.saturating_sub(child.height),
            };
            // On an aligned axis the child keeps its natural
            // size; on the start axis it may expand
            // (the child's flex/stretch, as before).
            let arrange_w = if halign == HorizontalAlignment::Start {
                inner.0
            } else {
                child.width
            };
            let arrange_h = if valign == VerticalAlignment::Start {
                inner.1
            } else {
                child.height
            };
            child.arrange_root(arrange_w, arrange_h);
            return;
        }
        if let Content::Reveal(..) = self.view.content {
            let (_, _, child) = &mut self.children[0];
            let inset = self.view.padding.saturating_mul(2);
            child.arrange_root(width.saturating_sub(inset), child.height);
            return;
        }
        if let Content::Scroll { direction, .. } = self.view.content {
            let (offset_x, _, child) = &mut self.children[0];
            let inset = self.view.padding.saturating_mul(2);
            match direction {
                crate::core::ScrollDirection::Vertical => {
                    let inner_width = width.saturating_sub(inset);
                    let content_width =
                        inner_width.min(self.view.content_max_width.unwrap_or(usize::MAX));
                    // Arrange at the child's natural height, not
                    // the viewport height: aligned boxes take the
                    // arranged height verbatim, which would erase
                    // the scrollable overflow (max_offset became
                    // 0 and centered content could not scroll).
                    child.arrange_root(content_width, child.height);
                    if self.view.content_max_width.is_some() {
                        *offset_x = inner_width.saturating_sub(child.width.min(content_width)) / 2;
                    }
                }
                crate::core::ScrollDirection::Horizontal => {
                    let inner_height = height.saturating_sub(inset);
                    child.arrange_root(child.width, inner_height);
                }
            }
            return;
        }
        if matches!(
            &self.view.content,
            Content::Stack(crate::core::Flow::Overlay, _)
        ) {
            // Every layer arranges over the full node rect;
            // overlays position their own content inside.
            // A `Positioned` child instead anchors at its
            // configured edges with its measured size
            // (right/bottom anchor from the far edge).
            for (x, y, child) in &mut self.children {
                if let Some(position) = child.view.stack_position {
                    let child_w = child.measured_width;
                    let child_h = child.measured_height;
                    *x = position.left.unwrap_or_else(|| {
                        position.right.map_or(0, |right| {
                            width.saturating_sub(child_w).saturating_sub(right)
                        })
                    });
                    *y = position.top.unwrap_or_else(|| {
                        position.bottom.map_or(0, |bottom| {
                            height.saturating_sub(child_h).saturating_sub(bottom)
                        })
                    });
                    child.arrange(child_w, child_h);
                } else {
                    *x = 0;
                    *y = 0;
                    // arrange_root (not arrange) so layers keep
                    // their measured size: the base expands like
                    // a root, wrappers keep their viewport size.
                    child.arrange_root(width, height);
                }
            }
            return;
        }
        if matches!(self.view.content, Content::Transform { .. }) {
            // Render-only passthrough (M06.2): the child takes
            // the node's full arranged rect (minus padding), so
            // allotment-dependent children (ScrollView height)
            // behave exactly as unwrapped.
            let (x, y, child) = &mut self.children[0];
            let inset = self.view.padding.saturating_mul(2);
            *x = 0;
            *y = 0;
            child.arrange_root(width.saturating_sub(inset), height.saturating_sub(inset));
            return;
        }
        if matches!(self.view.content, Content::SafeArea { .. }) {
            let (x, y, child) = &mut self.children[0];
            let inset = self.view.padding.saturating_mul(2);
            let (pad_l, pad_t, pad_r, pad_b) = self.safe_pad;
            *x = pad_l;
            *y = pad_t;
            let inner_w = width
                .saturating_sub(inset)
                .saturating_sub(pad_l.saturating_add(pad_r));
            let inner_h = height
                .saturating_sub(inset)
                .saturating_sub(pad_t.saturating_add(pad_b));
            child.arrange_root(inner_w, inner_h);
            return;
        }
        if matches!(
            &self.view.content,
            Content::Stack(crate::core::Flow::Wrap, _)
        ) {
            // Re-pack at the allocated width (the same
            // greedy rule as measure); children keep their
            // measured sizes, flex is ignored inside Wrap.
            let inset = self.view.padding.saturating_mul(2);
            let inner_w = width.saturating_sub(inset);
            let gap = self.view.gap;
            let (mut cx, mut cy, mut line_h, mut first) = (0usize, 0usize, 0usize, true);
            for (x, y, child) in &mut self.children {
                let child_w = child.measured_width;
                let child_h = child.measured_height;
                if !first && cx.saturating_add(gap).saturating_add(child_w) > inner_w {
                    cx = 0;
                    cy = cy.saturating_add(line_h).saturating_add(gap);
                    line_h = 0;
                    first = true;
                }
                if !first {
                    cx = cx.saturating_add(gap);
                }
                *x = cx;
                *y = cy;
                child.arrange(child_w, child_h);
                cx = cx.saturating_add(child_w);
                line_h = line_h.max(child_h);
                first = false;
            }
            return;
        }
        let Some(axis) = self.axis else {
            return;
        };
        let (main, cross) = axis.orient(width, height);
        let natural_main = axis.orient(previous.0, previous.1).0;
        let mut extra = main.saturating_sub(natural_main);
        let inner_cross = cross.saturating_sub(self.view.padding.saturating_mul(2));
        let has_flex = self
            .children
            .iter()
            .any(|(_, _, child)| effective_flex(child.view, axis) != 0);
        // First pass: flex advances. The distribution is the
        // historical, deterministic one: each flex child receives
        // `remaining_extra * weight / remaining_weight` and the remainder
        // of the integer division goes to the last flex child,
        // with no gaps or losses.
        let mut weight_left: u128 = self
            .children
            .iter()
            .map(|(_, _, child)| u128::from(effective_flex(child.view, axis)))
            .sum();
        let mut spans: Vec<(usize, usize)> = Vec::with_capacity(self.children.len());
        for (_, _, child) in &self.children {
            let weight = u128::from(effective_flex(child.view, axis));
            let share = if weight == 0 {
                0
            } else {
                // The child's minimum applies to its total
                // advance (measured + share), not to the
                // share alone: measure already satisfies
                // the minimum when it re-measures at the
                // share, so adding it again would double
                // count. Pool saturates; excess overflows
                // (reported) instead of shrinking the min.
                let (min_w, min_h) = child_minimums(child.view, Some(main), Some(cross));
                let min_along = axis.orient(min_w, min_h).0;
                let measured_along = axis.orient(child.width, child.height).0;
                let raw = (extra as u128 * weight / weight_left) as usize;
                let share = raw.max(min_along.saturating_sub(measured_along));
                weight_left -= weight;
                extra = extra.saturating_sub(share);
                share
            };
            let (advance, breadth) = axis.orient(child.width, child.height);
            spans.push((advance.saturating_add(share), breadth));
        }
        // Second pass: placement. With flex there is no free
        // space left to align; without flex, main-axis alignment
        // distributes `free` and cross-axis alignment positions each child.
        let free = if has_flex {
            0
        } else {
            main.saturating_sub(natural_main)
        };
        let count = spans.len();
        let (mut offset, between): (usize, Vec<usize>) = if count == 0 {
            (0, Vec::new())
        } else {
            match self.view.main_alignment {
                MainAxisAlignment::Start => (0, vec![0; count - 1]),
                MainAxisAlignment::Center => (free / 2, vec![0; count - 1]),
                MainAxisAlignment::End => (free, vec![0; count - 1]),
                MainAxisAlignment::SpaceBetween => {
                    if count == 1 {
                        (0, Vec::new())
                    } else {
                        let base = free / (count - 1);
                        let rem = free % (count - 1);
                        (
                            0,
                            (0..count - 1)
                                .map(|i| base + usize::from(i < rem))
                                .collect(),
                        )
                    }
                }
                MainAxisAlignment::SpaceAround => {
                    let unit = free / count;
                    let rem = free % count;
                    (
                        unit / 2,
                        (0..count - 1)
                            .map(|i| unit + usize::from(i < rem))
                            .collect(),
                    )
                }
                MainAxisAlignment::SpaceEvenly => {
                    let slots = count + 1;
                    let base = free / slots;
                    let rem = free % slots;
                    let slot = |i: usize| base + usize::from(i < rem);
                    (slot(0), (1..count).map(slot).collect())
                }
            }
        };
        for (index, ((x, y, child), (advance, breadth))) in
            self.children.iter_mut().zip(spans).enumerate()
        {
            let breadth = if self.view.cross_alignment == CrossAxisAlignment::Stretch {
                breadth.max(inner_cross)
            } else {
                breadth
            };
            let cross_pos = match self.view.cross_alignment {
                CrossAxisAlignment::Start | CrossAxisAlignment::Stretch => 0,
                CrossAxisAlignment::Center => inner_cross.saturating_sub(breadth) / 2,
                CrossAxisAlignment::End => inner_cross.saturating_sub(breadth),
            };
            (*x, *y) = axis.orient(offset, cross_pos);
            let (width, height) = axis.orient(advance, breadth);
            // Loose flex fit: the share stays reserved in
            // `advance`/`offset` for siblings, but the
            // child itself keeps its measured main size.
            let (width, height) = if child.view.flex_loose && effective_flex(child.view, axis) != 0
            {
                let (measured_along, _) = axis.orient(child.measured_width, child.measured_height);
                axis.orient(measured_along, breadth)
            } else {
                (width, height)
            };
            child.arrange(width, height);
            offset = offset.saturating_add(advance);
            if index + 1 < count {
                offset = offset
                    .saturating_add(self.view.gap)
                    .saturating_add(between[index]);
            }
        }
    }
}
