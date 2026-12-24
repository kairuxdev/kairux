//! Text geometry derived exclusively from `TextLayout`:
//! insertion positions by UTF-8 offset, hit-testing by
//! nearest boundary, and selection rectangles.
//!
//! Positions come from the glyphs positioned by the
//! typography engine (real advances with kerning and letter
//! spacing, never bitmap width or averages). If two
//! offsets share a coordinate (scalars with no
//! distinguishable advance, e.g. combining marks), the tie-break in
//! hit-testing is deterministic: the smaller offset wins when
//! searching by distance, and the larger on equal distance
//! when resolving the cursor after the last scalar — the
//! cursor→x→offset correspondence is exact whenever the
//! positions are distinguishable.

use crate::typography::{FontManager, FontManagerError, LayoutConfig, TextWrap};

/// Selects one visual edge when a logical bidi boundary has two
/// distinct caret positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum CaretAffinity {
    Upstream,
    #[default]
    Downstream,
}

/// One visual caret stop mapped to a logical UTF-8 offset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaretPosition {
    pub byte_offset: usize,
    pub x: f32,
    pub affinity: CaretAffinity,
}

/// Geometry of a single line (the editable field is single-line).
#[derive(Debug, Clone, PartialEq)]
pub struct TextGeometry {
    /// `(byte_offset, x_logical)` per insertion boundary.
    positions: Vec<(usize, f32)>,
    caret_positions: Vec<CaretPosition>,
    cells: Vec<VisualCell>,
    /// Total width of the line in logical pixels.
    width: f32,
    /// Height of the line in logical pixels.
    height: f32,
}

impl TextGeometry {
    /// Empty: a single position `(0, 0)`.
    pub fn empty() -> Self {
        Self {
            positions: vec![(0, 0.0)],
            caret_positions: vec![CaretPosition {
                byte_offset: 0,
                x: 0.0,
                affinity: CaretAffinity::Downstream,
            }],
            cells: Vec::new(),
            width: 0.0,
            height: 0.0,
        }
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    /// Insertion positions `(byte_offset, x)`, in order.
    pub fn positions(&self) -> &[(usize, f32)] {
        &self.positions
    }

    /// All visual caret stops, including distinct upstream/downstream
    /// positions for a logical boundary at a direction change.
    pub fn caret_positions(&self) -> &[CaretPosition] {
        &self.caret_positions
    }

    /// Logical cursor X for a valid UTF-8 offset.
    /// Offsets with no exact position fall back to the preceding boundary;
    /// beyond the end, to the total width.
    pub fn cursor_x(&self, byte_offset: usize) -> f32 {
        let mut best = self.positions.first().map(|p| p.1).unwrap_or(0.0);
        for &(offset, x) in &self.positions {
            if offset <= byte_offset {
                best = x;
            } else {
                break;
            }
        }
        best
    }

    /// Cursor X at an exact logical offset and visual affinity. If the
    /// requested side is absent, falls back to the deterministic legacy
    /// cursor position for that offset.
    pub fn cursor_x_with_affinity(&self, byte_offset: usize, affinity: CaretAffinity) -> f32 {
        self.caret_positions
            .iter()
            .find(|stop| stop.byte_offset == byte_offset && stop.affinity == affinity)
            .map_or_else(|| self.cursor_x(byte_offset), |stop| stop.x)
    }

    /// Insertion offset nearest to `x` (tie-break: smaller offset).
    pub fn hit_test(&self, x: f32) -> usize {
        let mut best_offset = 0usize;
        let mut best_distance = f32::INFINITY;
        for cell in &self.cells {
            for (offset, pos_x) in [
                (cell.start, if cell.rtl { cell.right } else { cell.left }),
                (cell.end, if cell.rtl { cell.left } else { cell.right }),
            ] {
                let distance = (pos_x - x).abs();
                if distance < best_distance || distance == best_distance && offset < best_offset {
                    best_distance = distance;
                    best_offset = offset;
                }
            }
        }
        if self.cells.is_empty() {
            for &(offset, pos_x) in &self.positions {
                let distance = (pos_x - x).abs();
                if distance < best_distance {
                    best_distance = distance;
                    best_offset = offset;
                }
            }
        }
        best_offset
    }

    /// Nearest visual caret stop, preserving affinity at bidi boundaries.
    pub fn hit_test_with_affinity(&self, x: f32) -> CaretPosition {
        self.caret_positions
            .iter()
            .copied()
            .min_by(|a, b| {
                let a_affinity = usize::from(a.affinity != CaretAffinity::Downstream);
                let b_affinity = usize::from(b.affinity != CaretAffinity::Downstream);
                (a.x - x)
                    .abs()
                    .total_cmp(&(b.x - x).abs())
                    .then(a_affinity.cmp(&b_affinity))
                    .then(a.byte_offset.cmp(&b.byte_offset))
            })
            .unwrap_or(CaretPosition {
                byte_offset: 0,
                x: 0.0,
                affinity: CaretAffinity::Downstream,
            })
    }

    /// Horizontal extent of a selection. Use selection_ranges for disjoint bidi runs.
    pub fn selection_rect(&self, start: usize, end: usize) -> (f32, f32) {
        let ranges = self.selection_ranges(start, end);
        if ranges.is_empty() {
            let x = self.cursor_x(start);
            return (x, x);
        }
        (ranges[0].0, ranges[ranges.len() - 1].1)
    }

    /// Disjoint visual ranges for a logical UTF-8 selection.
    pub fn selection_ranges(&self, start: usize, end: usize) -> Vec<(f32, f32)> {
        let (lo, hi) = (start.min(end), start.max(end));
        let mut ranges: Vec<_> = self
            .cells
            .iter()
            .filter(|c| c.start < hi && c.end > lo)
            .map(|c| (c.left, c.right))
            .collect();
        ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32)> = Vec::new();
        for (left, right) in ranges {
            if let Some(last) = merged.last_mut()
                && left <= last.1 + 0.01
            {
                last.1 = last.1.max(right);
            } else {
                merged.push((left, right));
            }
        }
        merged
    }
}

/// Lays out `text` with the typography engine (one line, no
/// wrapping at logical density 1) and extracts its geometry.
/// This is exactly the configuration used by `Layout::measure`.
pub fn layout_geometry(
    fonts: &FontManager,
    family: &crate::FontFamily,
    text: &str,
    style: &crate::TextStyle,
) -> Result<TextGeometry, FontManagerError> {
    let config = LayoutConfig::new().density(1.0).wrap(TextWrap::None);
    let managed = fonts.layout(family, text, style, &config)?;
    Ok(managed
        .layout
        .lines
        .first()
        .map_or_else(TextGeometry::empty, |line| geometry_for_line(line, text)))
}

/// One grapheme's visual extent, with its logical source range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct VisualCell {
    pub start: usize,
    pub end: usize,
    pub left: f32,
    pub right: f32,
    pub rtl: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct VisualCaretStop {
    pub byte_offset: usize,
    pub affinity: CaretAffinity,
}

/// Build visual cells from source spans. Ligature advances are divided
/// between their graphemes when the font supplies no caret table.
pub(crate) fn visual_cells_with_bounds(
    line: &crate::typography::TextLine,
    bounds: &[usize],
) -> Vec<VisualCell> {
    let Some(first_byte) = line.glyphs.iter().map(|g| g.byte_index).min() else {
        return Vec::new();
    };
    let last_byte = line
        .glyphs
        .iter()
        .map(|g| g.byte_end)
        .max()
        .unwrap_or(first_byte);
    let base = bounds
        .partition_point(|&b| b <= first_byte)
        .saturating_sub(1);
    let limit = bounds
        .partition_point(|&b| b < last_byte)
        .min(bounds.len().saturating_sub(1));
    let mut cells: Vec<Option<VisualCell>> = vec![None; limit.saturating_sub(base)];
    for glyph in &line.glyphs {
        let first = bounds
            .partition_point(|&b| b <= glyph.byte_index)
            .saturating_sub(1);
        let end = bounds.partition_point(|&b| b < glyph.byte_end).min(limit);
        if end <= first {
            continue;
        }
        let rtl = glyph.bidi_level % 2 == 1;
        let count = (end - first) as f32;
        for (n, index) in (first..end).enumerate() {
            let visual = if rtl { end - first - 1 - n } else { n };
            let left = glyph.pen_x + glyph.advance_x * visual as f32 / count;
            let right = glyph.pen_x + glyph.advance_x * (visual + 1) as f32 / count;
            let cell = VisualCell {
                start: bounds[index],
                end: bounds[index + 1],
                left: left.min(right),
                right: left.max(right),
                rtl,
            };
            if let Some(previous) = &mut cells[index - base] {
                previous.left = previous.left.min(cell.left);
                previous.right = previous.right.max(cell.right);
            } else {
                cells[index - base] = Some(cell);
            }
        }
    }
    let mut cells: Vec<_> = cells.into_iter().flatten().collect();
    cells.sort_by(|a, b| a.left.total_cmp(&b.left).then(a.right.total_cmp(&b.right)));
    cells
}

fn geometry_for_line(line: &crate::typography::TextLine, text: &str) -> TextGeometry {
    let bounds = crate::typography::grapheme_boundaries(text);
    geometry_for_line_with_bounds(line, &bounds)
}

fn geometry_for_line_with_bounds(
    line: &crate::typography::TextLine,
    bounds: &[usize],
) -> TextGeometry {
    let cells = visual_cells_with_bounds(line, bounds);
    let mut caret_positions = Vec::with_capacity(cells.len() * 2);
    for c in &cells {
        caret_positions.push(CaretPosition {
            byte_offset: c.end,
            x: if c.rtl { c.left } else { c.right },
            affinity: CaretAffinity::Upstream,
        });
        caret_positions.push(CaretPosition {
            byte_offset: c.start,
            x: if c.rtl { c.right } else { c.left },
            affinity: CaretAffinity::Downstream,
        });
    }
    normalize_caret_positions(&mut caret_positions);
    let mut positions = legacy_positions(&caret_positions);
    if positions.is_empty() {
        positions.push((0, line.offset_x));
        caret_positions.push(CaretPosition {
            byte_offset: 0,
            x: line.offset_x,
            affinity: CaretAffinity::Downstream,
        });
    }
    TextGeometry {
        positions,
        caret_positions,
        cells,
        width: line.width,
        height: line.height,
    }
}

fn normalize_caret_positions(positions: &mut Vec<CaretPosition>) {
    positions.sort_by(|a, b| {
        a.byte_offset
            .cmp(&b.byte_offset)
            .then(a.affinity.cmp(&b.affinity))
            .then(a.x.total_cmp(&b.x))
    });
    positions.dedup_by(|a, b| {
        if a.byte_offset == b.byte_offset && a.affinity == b.affinity {
            // Keep the last visual edge deterministically, matching the
            // historical downstream edge preference at ordinary joins.
            a.x = b.x;
            true
        } else {
            false
        }
    });
}

fn legacy_positions(carets: &[CaretPosition]) -> Vec<(usize, f32)> {
    let mut positions: Vec<(usize, f32)> = Vec::new();
    for stop in carets {
        if let Some(last) = positions.last_mut()
            && last.0 == stop.byte_offset
        {
            if stop.affinity == CaretAffinity::Downstream {
                last.1 = stop.x;
            }
        } else {
            positions.push((stop.byte_offset, stop.x));
        }
    }
    positions
}

/// Extracts first-line geometry when the original text is unavailable.
/// For grapheme-aware editing prefer layout_geometry or from_layout_result.
pub fn geometry_from_layout(layout: &crate::typography::LayoutResult) -> TextGeometry {
    let Some(line) = layout.lines.first() else {
        return TextGeometry::empty();
    };
    let mut cells = Vec::new();
    for glyph in &line.glyphs {
        let rtl = glyph.bidi_level % 2 == 1;
        let left = glyph.pen_x.min(glyph.pen_x + glyph.advance_x);
        let right = glyph.pen_x.max(glyph.pen_x + glyph.advance_x);
        cells.push(VisualCell {
            start: glyph.byte_index,
            end: glyph.byte_end,
            left,
            right,
            rtl,
        });
    }
    let mut caret_positions = Vec::with_capacity(cells.len() * 2);
    for cell in &cells {
        caret_positions.push(CaretPosition {
            byte_offset: cell.start,
            x: if cell.rtl { cell.right } else { cell.left },
            affinity: CaretAffinity::Downstream,
        });
        caret_positions.push(CaretPosition {
            byte_offset: cell.end,
            x: if cell.rtl { cell.left } else { cell.right },
            affinity: CaretAffinity::Upstream,
        });
    }
    normalize_caret_positions(&mut caret_positions);
    let mut positions = legacy_positions(&caret_positions);
    if positions.is_empty() {
        positions.push((0, line.offset_x));
        caret_positions.push(CaretPosition {
            byte_offset: 0,
            x: line.offset_x,
            affinity: CaretAffinity::Downstream,
        });
    }
    TextGeometry {
        positions,
        caret_positions,
        cells,
        width: line.width,
        height: line.height,
    }
}

/// Multiline text geometry: already-composed lines
/// (one `TextGeometry` per logical line, with no wrapping) with
/// their starting byte offsets within the full
/// buffer. It provides cursor by offset, hit-testing by
/// point, and per-line selection rectangles (06E).
#[derive(Debug, Clone, PartialEq)]
pub struct MultilineTextGeometry {
    lines: Vec<TextGeometry>,
    line_starts: Vec<usize>,
    line_height: f32,
    width: f32,
}

impl MultilineTextGeometry {
    /// Builds from per-line geometries and their starting
    /// offsets. `line_starts.len()` must equal the number
    /// of lines; an empty list is equivalent to one empty line.
    pub fn new(
        lines: Vec<TextGeometry>,
        line_starts: Vec<usize>,
        line_height: f32,
        width: f32,
    ) -> Self {
        debug_assert_eq!(lines.len(), line_starts.len());
        let (lines, line_starts) = if lines.is_empty() {
            (vec![TextGeometry::empty()], vec![0])
        } else {
            (lines, line_starts)
        };
        Self {
            lines,
            line_starts,
            line_height: line_height.max(1.0),
            width,
        }
    }

    /// Geometry from a multiline `LayoutResult` of a
    /// single text block (per-line offsets are
    /// derived from the glyphs: start = byte of the line's first glyph,
    /// or the end of the previous line if it is empty).
    pub fn from_layout_result(layout: &crate::typography::LayoutResult, text: &str) -> Self {
        if layout.lines.is_empty() {
            return Self::new(vec![TextGeometry::empty()], vec![0], 1.0, 0.0);
        }
        let mut lines = Vec::with_capacity(layout.lines.len());
        let mut starts = Vec::with_capacity(layout.lines.len());
        let mut cursor = 0usize;
        let bounds = crate::typography::grapheme_boundaries(text);
        for line in &layout.lines {
            let start = line
                .glyphs
                .iter()
                .map(|g| g.byte_index)
                .min()
                .unwrap_or(cursor);
            starts.push(start);
            let mut local = geometry_for_line_with_bounds(line, &bounds);
            for (offset, _) in &mut local.positions {
                *offset = offset.saturating_sub(start);
            }
            for stop in &mut local.caret_positions {
                stop.byte_offset = stop.byte_offset.saturating_sub(start);
            }
            for cell in &mut local.cells {
                cell.start = cell.start.saturating_sub(start);
                cell.end = cell.end.saturating_sub(start);
            }
            cursor = line
                .glyphs
                .iter()
                .map(|g| g.byte_end)
                .max()
                .unwrap_or(start);
            if text
                .get(cursor..)
                .is_some_and(|rest| rest.starts_with("\r\n"))
            {
                cursor += 2;
            } else if let Some(ch) = text.get(cursor..).and_then(|rest| rest.chars().next())
                && matches!(ch, '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}')
            {
                cursor += ch.len_utf8();
            }
            lines.push(local);
        }
        Self::new(lines, starts, layout.line_height, layout.width)
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn height(&self) -> f32 {
        self.line_height * self.lines.len() as f32
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.line_starts.get(line).copied().unwrap_or(0)
    }

    pub fn line_geometry(&self, line: usize) -> Option<&TextGeometry> {
        self.lines.get(line)
    }

    /// Line containing `byte_offset` (the last one if the
    /// offset is at the final line break or beyond).
    pub fn line_of(&self, byte_offset: usize) -> usize {
        let mut line = 0;
        for (index, &start) in self.line_starts.iter().enumerate() {
            if start <= byte_offset {
                line = index;
            } else {
                break;
            }
        }
        line
    }

    /// Logical `(x, y)` position of the cursor for an offset:
    /// `y` is the top edge of its line.
    pub fn cursor_position(&self, byte_offset: usize) -> (f32, f32) {
        self.cursor_position_with_affinity(byte_offset, CaretAffinity::Downstream)
    }

    /// Visual cursor position at a logical offset, selecting the upstream
    /// or downstream side when bidi reordering creates two possible stops.
    pub fn cursor_position_with_affinity(
        &self,
        byte_offset: usize,
        affinity: CaretAffinity,
    ) -> (f32, f32) {
        let line = self.line_of(byte_offset);
        let local = byte_offset.saturating_sub(self.line_starts[line]);
        let x = self.lines[line].cursor_x_with_affinity(local, affinity);
        (x, line as f32 * self.line_height)
    }

    /// Insertion offset nearest to the logical `(x, y)`
    /// point (same tie-break rule as `hit_test`).
    pub fn offset_at(&self, x: f32, y: f32) -> usize {
        self.offset_at_with_affinity(x, y).byte_offset
    }

    /// Nearest logical cursor stop with its bidi affinity preserved.
    pub fn offset_at_with_affinity(&self, x: f32, y: f32) -> CaretPosition {
        let line =
            ((y / self.line_height).floor() as i64).clamp(0, self.lines.len() as i64 - 1) as usize;
        let mut stop = self.lines[line].hit_test_with_affinity(x);
        stop.byte_offset += self.line_starts[line];
        stop
    }

    /// Rectangles `(x, y, width, height)` of the selection
    /// `[start, end)` per line, with no zero-width segments
    /// except the collapsed cursor (a rect of width 0).
    pub fn selection_rects(&self, start: usize, end: usize) -> Vec<(f32, f32, f32, f32)> {
        let (lo, hi) = (start.min(end), start.max(end));
        let first = self.line_of(lo);
        let last = self.line_of(hi);
        let mut rects = Vec::new();
        for line in first..=last {
            let line_start = self.line_starts[line];
            let geo = &self.lines[line];
            let seg_lo = lo.saturating_sub(line_start);
            let seg_hi = hi.saturating_sub(line_start);
            let y = line as f32 * self.line_height;
            if seg_lo == seg_hi {
                rects.push((geo.cursor_x(seg_lo), y, 0.0, self.line_height));
            } else {
                let ranges = geo.selection_ranges(seg_lo, seg_hi);
                if ranges.is_empty() {
                    rects.push((geo.cursor_x(seg_lo), y, 0.0, self.line_height));
                } else {
                    for (x0, x1) in ranges {
                        rects.push((x0, y, x1 - x0, self.line_height));
                    }
                }
            }
        }
        rects
    }
}

/// Logical offsets ordered by their downstream visual caret position.
/// Paragraphs remain in reading order. Soft wraps require layout geometry.
pub(super) fn visual_caret_order(text: &str) -> Vec<VisualCaretStop> {
    use crate::typography::bidi::{self, ParagraphDirection, ResolvedLevel};
    use crate::typography::unicode_props::bidi_class;
    let bounds = crate::typography::grapheme_boundaries(text);
    if !bidi::needs_directional(text, ParagraphDirection::Auto) {
        let last_index = bounds.len().saturating_sub(1);
        return bounds
            .into_iter()
            .enumerate()
            .map(|(index, byte_offset)| VisualCaretStop {
                byte_offset,
                affinity: if index == last_index {
                    CaretAffinity::Upstream
                } else {
                    CaretAffinity::Downstream
                },
            })
            .collect();
    }
    let mut result: Vec<VisualCaretStop> = Vec::new();
    let mut start = 0;
    let mut ends = Vec::new();
    for pair in bounds.windows(2) {
        let cluster = &text[pair[0]..pair[1]];
        if matches!(
            cluster,
            "\r" | "\n" | "\r\n" | "\u{0085}" | "\u{2028}" | "\u{2029}"
        ) {
            ends.push(pair[1]);
        }
    }
    if ends.last().copied() != Some(text.len()) {
        ends.push(text.len());
    }
    for end in ends {
        let paragraph = &text[start..end];
        let chars: Vec<_> = paragraph.chars().collect();
        let classes: Vec<_> = chars.iter().map(|&c| bidi_class(c)).collect();
        let levels = bidi::resolve_with_classes(&chars, &classes, ParagraphDirection::Auto);
        let para = bidi::paragraph_level_chars(&chars, ParagraphDirection::Auto);
        let mut clusters = Vec::new();
        let scalar_starts: Vec<_> = paragraph.char_indices().map(|(i, _)| i).collect();
        let first = bounds.partition_point(|&b| b < start);
        let limit = bounds.partition_point(|&b| b < end);
        for &byte in &bounds[first..limit] {
            let scalar = scalar_starts.partition_point(|&b| b < byte - start);
            let level = match levels.get(scalar) {
                Some(ResolvedLevel::Level(l)) => *l,
                _ => para,
            };
            clusters.push((byte, level));
        }
        let cluster_levels: Vec<_> = clusters
            .iter()
            .map(|&(_, l)| ResolvedLevel::Level(l))
            .collect();
        let cluster_classes: Vec<_> = clusters
            .iter()
            .map(|&(b, _)| bidi_class(text[b..].chars().next().unwrap()))
            .collect();
        let order = bidi::visual_order(
            &(0..clusters.len()).collect::<Vec<_>>(),
            &cluster_levels,
            &cluster_classes,
            para,
        );
        // Emit both logical edges of each cluster in visual order. At a
        // direction change, one logical offset can therefore occur twice
        // with distinct affinities and distinct visual positions.
        for &i in &order {
            let (byte, level) = clusters[i];
            let next = clusters.get(i + 1).map_or(end, |c| c.0);
            let (first, second) = if level % 2 == 1 {
                (
                    VisualCaretStop {
                        byte_offset: next,
                        affinity: CaretAffinity::Upstream,
                    },
                    VisualCaretStop {
                        byte_offset: byte,
                        affinity: CaretAffinity::Downstream,
                    },
                )
            } else {
                (
                    VisualCaretStop {
                        byte_offset: byte,
                        affinity: CaretAffinity::Downstream,
                    },
                    VisualCaretStop {
                        byte_offset: next,
                        affinity: CaretAffinity::Upstream,
                    },
                )
            };
            for stop in [first, second] {
                if let Some(previous) = result.last_mut()
                    && previous.byte_offset == stop.byte_offset
                {
                    // Adjacent edges at an ordinary same-direction join
                    // share one physical caret position. Prefer downstream.
                    if stop.affinity == CaretAffinity::Downstream {
                        previous.affinity = CaretAffinity::Downstream;
                    }
                } else {
                    result.push(stop);
                }
            }
        }
        start = end;
    }
    if result.is_empty() {
        result.push(VisualCaretStop {
            byte_offset: 0,
            affinity: CaretAffinity::Downstream,
        });
    }
    result
}
