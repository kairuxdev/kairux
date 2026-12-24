//! Editing controller: UTF-8 buffer + selection, with no
//! dependencies on Engine, hosts, or FFI.
//!
//! All operations return whether an effective change occurred
//! (`bool`) or an explicit error without mutating anything. Public
//! API offsets are in **bytes** and must be boundaries;
//! the `*_clamped` variants adjust to the preceding boundary
//! (documented policy) for pointer consumers.

use std::fmt;

use super::geometry::CaretAffinity;
use super::selection::TextSelection;
use super::unicode::clamp_to_boundary;

/// Error of an editing or conversion operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// Offset outside the buffer (bytes).
    InvalidOffset { offset: usize },
    /// Offset inside the buffer but not on a UTF-8 boundary.
    NotCharBoundary { offset: usize },
    /// UTF-16 offset beyond the end.
    InvalidUtf16Offset { offset: usize, len_utf16: usize },
    /// UTF-16 offset inside a surrogate pair.
    SurrogateSplit {
        utf16_offset: usize,
        byte_offset: usize,
    },
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOffset { offset } => write!(f, "offset out of text range: {offset}"),
            Self::NotCharBoundary { offset } => {
                write!(f, "offset {offset} is not a UTF-8 boundary")
            }
            Self::InvalidUtf16Offset { offset, len_utf16 } => write!(
                f,
                "UTF-16 offset {offset} out of range (length {len_utf16})"
            ),
            Self::SurrogateSplit {
                utf16_offset,
                byte_offset,
            } => write!(
                f,
                "UTF-16 offset {utf16_offset} inside a surrogate pair (byte {byte_offset})"
            ),
        }
    }
}

impl std::error::Error for EditError {}

/// Platform-independent editing command (with no text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditCommand {
    Backspace,
    Delete,
    InsertNewline,
    MoveLeft,
    MoveRight,
    MoveStart,
    MoveEnd,
    MoveUp,
    MoveDown,
    SelectAll,
    ExtendSelectionLeft,
    ExtendSelectionRight,
    ExtendSelectionStart,
    ExtendSelectionEnd,
    ExtendSelectionUp,
    ExtendSelectionDown,
}

/// Host-provided text clipboard (WIN-01): the single
/// clipboard contract for every platform. Hosts register
/// an implementation through the Runtime service registry
/// (`ClipboardService`); the Runtime resolves Ctrl+C/X/V
/// against the focused editor centrally, so editing
/// behavior never lives in a host. Without a registered
/// provider the chords are inert (the historical behavior
/// on hosts without clipboard support).
pub trait Clipboard: Send + Sync {
    /// Replaces the clipboard text. Failures are silent:
    /// the clipboard is best-effort by platform contract.
    fn set_text(&self, text: &str);
    /// Current clipboard text, if it holds text in a
    /// format the host can read. Implementations bound
    /// the returned size.
    fn get_text(&self) -> Option<String>;
}

/// Service-registry wrapper for a `Clipboard` provider
/// (trait objects cannot key the registry directly).
pub struct ClipboardService(pub std::sync::Arc<dyn Clipboard>);

/// Upper bound applied to pasted text before it reaches
/// an editor (bytes; truncated on a char boundary).
pub const MAX_PASTE_BYTES: usize = 262_144;

/// Editing event directed at a focused editor: text
/// produced by an input mechanism, or a command.
/// Committed text and commands are kept separate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditEvent {
    Text(String),
    Command(EditCommand),
    /// Cursor target selected from the last rendered multiline geometry.
    MoveVertical {
        offset: usize,
        affinity: CaretAffinity,
        preferred_x_bits: u32,
        extend: bool,
    },
    /// IME commit (replaces any composing region).
    ImeCommit {
        text: String,
        new_cursor_position: i32,
    },
    /// IME composing text update.
    ImeSetComposing {
        text: String,
        new_cursor_position: i32,
    },
    /// IME composing region set by UTF-16 offsets.
    ImeSetComposingRegion {
        start_utf16: usize,
        end_utf16: usize,
    },
    ImeFinishComposing,
    ImeCancelComposing,
    ImeSetSelection {
        start_utf16: usize,
        end_utf16: usize,
    },
    ImeDeleteSurrounding {
        before_utf16: usize,
        after_utf16: usize,
    },
    ImeDeleteSurroundingCodePoints {
        before: usize,
        after: usize,
    },
}

/// Text editor over Unicode scalar values.
///
/// Complexity: operations that shift the buffer are
/// O(n) in bytes (contiguous `String`); no Rope or gap buffer
/// until a consumer justifies one with measurements.
///
/// IME composition (8.7.5): a byte range on UTF-8
/// boundaries, owned exclusively by this controller. Committed
/// text replaces the previous composition; `finish`
/// preserves the text and only clears the range.
#[derive(Debug, Clone, Default)]
pub struct TextEditingController {
    text: String,
    selection: TextSelection,
    composing: Option<std::ops::Range<usize>>,
    caret_affinity: CaretAffinity,
    preferred_visual_x: Option<f32>,
}

impl TextEditingController {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            selection: TextSelection::collapsed(0),
            composing: None,
            caret_affinity: CaretAffinity::Downstream,
            preferred_visual_x: None,
        }
    }

    pub fn with_text(text: impl Into<String>) -> Self {
        let text = text.into();
        let end = text.len();
        Self {
            text,
            selection: TextSelection::collapsed(end),
            composing: None,
            caret_affinity: CaretAffinity::Downstream,
            preferred_visual_x: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn len_bytes(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn selection(&self) -> TextSelection {
        self.selection
    }

    /// Active cursor in bytes (`focus` end of the selection).
    pub fn cursor(&self) -> usize {
        self.selection.focus()
    }

    /// Visual side used when this logical cursor offset is ambiguous in
    /// bidirectional text.
    pub fn caret_affinity(&self) -> CaretAffinity {
        self.caret_affinity
    }

    pub fn preferred_visual_x(&self) -> Option<f32> {
        self.preferred_visual_x
    }

    pub fn move_to_visual_position(
        &mut self,
        offset: usize,
        affinity: CaretAffinity,
        preferred_x: f32,
        extend: bool,
    ) -> bool {
        let offset = clamp_to_boundary(&self.text, offset);
        let next = if extend {
            TextSelection::new(self.selection.anchor(), offset)
        } else {
            TextSelection::collapsed(offset)
        };
        let changed = self.selection != next
            || self.caret_affinity != affinity
            || self.preferred_visual_x != Some(preferred_x);
        self.selection = next;
        self.caret_affinity = affinity;
        self.preferred_visual_x = Some(preferred_x);
        changed
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection.start()..self.selection.end()]
    }

    /// Composing range (bytes, UTF-8 boundaries), if any.
    pub fn composing_range(&self) -> Option<std::ops::Range<usize>> {
        self.composing.clone()
    }

    pub fn has_composing(&self) -> bool {
        self.composing.is_some()
    }

    /// Text currently being composed.
    pub fn composing_text(&self) -> Option<&str> {
        self.composing.as_ref().map(|r| &self.text[r.start..r.end])
    }

    fn validate(&self, offset: usize) -> Result<(), EditError> {
        if offset > self.text.len() {
            return Err(EditError::InvalidOffset { offset });
        }
        if !self.text.is_char_boundary(offset) {
            return Err(EditError::NotCharBoundary { offset });
        }
        Ok(())
    }

    /// Sets the cursor (collapsing the selection). Error without
    /// mutating if the offset is not a valid boundary.
    pub fn set_cursor(&mut self, offset: usize) -> Result<bool, EditError> {
        self.set_cursor_with_affinity(offset, CaretAffinity::Downstream)
    }

    /// Sets the cursor and its visual side for a bidi boundary.
    pub fn set_cursor_with_affinity(
        &mut self,
        offset: usize,
        affinity: CaretAffinity,
    ) -> Result<bool, EditError> {
        self.validate(offset)?;
        let next = TextSelection::collapsed(offset);
        let changed = self.selection != next
            || self.caret_affinity != affinity
            || self.preferred_visual_x.is_some();
        self.selection = next;
        self.caret_affinity = affinity;
        self.preferred_visual_x = None;
        Ok(changed)
    }

    /// Like `set_cursor`, adjusting to the preceding boundary.
    pub fn set_cursor_clamped(&mut self, offset: usize) -> bool {
        let clamped = clamp_to_boundary(&self.text, offset);
        let next = TextSelection::collapsed(clamped);
        let changed = self.selection != next || self.caret_affinity != CaretAffinity::Downstream;
        self.selection = next;
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        changed
    }

    /// Sets the full selection (anchor, focus). Error without
    /// mutating if any position is invalid.
    pub fn set_selection(&mut self, anchor: usize, focus: usize) -> Result<bool, EditError> {
        self.validate(anchor)?;
        self.validate(focus)?;
        let next = TextSelection::new(anchor, focus);
        let changed = self.selection != next
            || next.is_collapsed() && self.caret_affinity != CaretAffinity::Downstream
            || self.preferred_visual_x.is_some();
        self.selection = next;
        self.preferred_visual_x = None;
        if next.is_collapsed() {
            self.caret_affinity = CaretAffinity::Downstream;
        }
        Ok(changed)
    }

    /// Replaces the whole buffer; the cursor ends up at the end.
    /// Same content ⇒ no change (the selection is preserved).
    pub fn set_text(&mut self, text: impl Into<String>) -> bool {
        let text = text.into();
        if text == self.text {
            return false;
        }
        let end = text.len();
        self.text = text;
        self.selection = TextSelection::collapsed(end);
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        self.composing = None;
        true
    }

    /// Inserts `insert`, replacing the current selection.
    pub fn insert_text(&mut self, insert: &str) -> bool {
        self.replace_selection(insert)
    }

    /// Replaces the selection with `replacement`.
    pub fn replace_selection(&mut self, replacement: &str) -> bool {
        let start = self.selection.start();
        let end = self.selection.end();
        if replacement.is_empty() && start == end {
            return false;
        }
        self.text.replace_range(start..end, replacement);
        self.selection = TextSelection::collapsed(start + replacement.len());
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        // Any direct edit invalidates a previous composition
        // (the IME must restart it explicitly).
        self.composing = None;
        true
    }

    /// Deletes the selection if there is one; otherwise, the scalar before the cursor.
    /// Inserts a line break at the selection (multiline
    /// consumers; single-line fields ignore the command).
    pub fn insert_newline(&mut self) -> bool {
        self.replace_selection("\n")
    }

    pub fn delete_backward(&mut self) -> bool {
        if !self.selection.is_collapsed() {
            return self.replace_selection("");
        }
        let cursor = self.selection.focus();
        let Some(prev) = prev_boundary(&self.text, cursor) else {
            return false;
        };
        self.text.replace_range(prev..cursor, "");
        self.selection = TextSelection::collapsed(prev);
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        self.composing = None;
        true
    }

    /// Deletes the selection if there is one; otherwise, the scalar after the cursor.
    pub fn delete_forward(&mut self) -> bool {
        if !self.selection.is_collapsed() {
            return self.replace_selection("");
        }
        let cursor = self.selection.focus();
        if cursor >= self.text.len() {
            return false;
        }
        let next = next_boundary(&self.text, cursor);
        self.text.replace_range(cursor..next, "");
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        self.composing = None;
        true
    }

    fn visual_neighbor(&self, right: bool, offset: usize) -> Option<(usize, CaretAffinity)> {
        let order = super::geometry::visual_caret_order(&self.text);
        let index = order
            .iter()
            .position(|stop| stop.byte_offset == offset && stop.affinity == self.caret_affinity)
            .or_else(|| order.iter().position(|stop| stop.byte_offset == offset))?;
        if right {
            order
                .get(index + 1)
                .map(|stop| (stop.byte_offset, stop.affinity))
        } else {
            index
                .checked_sub(1)
                .and_then(|i| order.get(i))
                .map(|stop| (stop.byte_offset, stop.affinity))
        }
    }

    /// Move to the visually preceding caret boundary.
    pub fn move_left(&mut self) -> bool {
        if !self.selection.is_collapsed() {
            let order = super::geometry::visual_caret_order(&self.text);
            let anchor = self.selection.anchor();
            let focus = self.selection.focus();
            let target = order
                .iter()
                .copied()
                .find(|stop| stop.byte_offset == anchor || stop.byte_offset == focus)
                .unwrap_or(super::geometry::VisualCaretStop {
                    byte_offset: self.selection.start(),
                    affinity: CaretAffinity::Downstream,
                });
            self.selection = TextSelection::collapsed(target.byte_offset);
            self.caret_affinity = target.affinity;
            self.preferred_visual_x = None;
            return true;
        }
        if let Some((target, affinity)) = self.visual_neighbor(false, self.cursor()) {
            self.selection = TextSelection::collapsed(target);
            self.caret_affinity = affinity;
            self.preferred_visual_x = None;
            true
        } else {
            false
        }
    }

    /// Move to the visually following caret boundary.
    pub fn move_right(&mut self) -> bool {
        if !self.selection.is_collapsed() {
            let order = super::geometry::visual_caret_order(&self.text);
            let anchor = self.selection.anchor();
            let focus = self.selection.focus();
            let target = order
                .iter()
                .copied()
                .rev()
                .find(|stop| stop.byte_offset == anchor || stop.byte_offset == focus)
                .unwrap_or(super::geometry::VisualCaretStop {
                    byte_offset: self.selection.end(),
                    affinity: CaretAffinity::Downstream,
                });
            self.selection = TextSelection::collapsed(target.byte_offset);
            self.caret_affinity = target.affinity;
            self.preferred_visual_x = None;
            return true;
        }
        if let Some((target, affinity)) = self.visual_neighbor(true, self.cursor()) {
            self.selection = TextSelection::collapsed(target);
            self.caret_affinity = affinity;
            self.preferred_visual_x = None;
            true
        } else {
            false
        }
    }

    /// `offset` (clamped to a char boundary first).
    pub fn line_start_of(&self, offset: usize) -> usize {
        let offset = clamp_to_boundary(&self.text, offset);
        line_start(&self.text, offset)
    }

    /// Byte offset of the end of the line containing
    /// `offset`, excluding the newline (and a CR before it).
    pub fn line_end_of(&self, offset: usize) -> usize {
        let offset = clamp_to_boundary(&self.text, offset);
        line_end(&self.text, offset)
    }

    /// Moves the cursor to the same scalar column on the
    /// previous line. On the first line, moves to its start.
    pub fn move_up(&mut self) -> bool {
        let focus = self.selection.focus();
        let target = target_line_offset(&self.text, focus, LineDirection::Up);
        let next = TextSelection::collapsed(target);
        let changed = self.selection != next;
        if !changed {
            return false;
        }
        self.selection = next;
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        true
    }

    /// Moves the cursor to the same scalar column on the
    /// next line. On the last line, moves to its end.
    pub fn move_down(&mut self) -> bool {
        let focus = self.selection.focus();
        let target = target_line_offset(&self.text, focus, LineDirection::Down);
        let next = TextSelection::collapsed(target);
        let changed = self.selection != next;
        if !changed {
            return false;
        }
        self.selection = next;
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        true
    }

    /// Extends the selection focus to the same scalar
    /// column on the previous line (anchor preserved).
    pub fn extend_selection_up(&mut self) -> bool {
        let focus = self.selection.focus();
        let target = target_line_offset(&self.text, focus, LineDirection::Up);
        let anchor = self.selection.anchor();
        if target == focus {
            return false;
        }
        self.set_selection(anchor, target).unwrap_or(false)
    }

    /// Extends the selection focus to the same scalar
    /// column on the next line (anchor preserved).
    pub fn extend_selection_down(&mut self) -> bool {
        let focus = self.selection.focus();
        let target = target_line_offset(&self.text, focus, LineDirection::Down);
        let anchor = self.selection.anchor();
        if target == focus {
            return false;
        }
        self.set_selection(anchor, target).unwrap_or(false)
    }

    pub fn move_start(&mut self) -> bool {
        let next = TextSelection::collapsed(0);
        let changed = self.selection != next || self.caret_affinity != CaretAffinity::Downstream;
        if self.selection == next {
            return false;
        }
        self.selection = next;
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        changed
    }

    pub fn move_end(&mut self) -> bool {
        let next = TextSelection::collapsed(self.text.len());
        let changed = self.selection != next || self.caret_affinity != CaretAffinity::Upstream;
        if self.selection == next {
            return false;
        }
        self.selection = next;
        self.caret_affinity = CaretAffinity::Upstream;
        changed
    }

    /// Extend the selection toward the visually preceding boundary.
    pub fn extend_selection_left(&mut self) -> bool {
        self.visual_neighbor(false, self.cursor())
            .is_some_and(|(target, affinity)| {
                self.caret_affinity = affinity;
                self.set_selection(self.selection.anchor(), target)
                    .unwrap_or(false)
            })
    }

    /// Extend the selection toward the visually following boundary.
    pub fn extend_selection_right(&mut self) -> bool {
        self.visual_neighbor(true, self.cursor())
            .is_some_and(|(target, affinity)| {
                self.caret_affinity = affinity;
                self.set_selection(self.selection.anchor(), target)
                    .unwrap_or(false)
            })
    }

    /// Extends the selection to the start of the buffer
    /// (moves the `focus` end to 0, preserves the `anchor`).
    pub fn extend_selection_start(&mut self) -> bool {
        let anchor = self.selection.anchor();
        if self.selection.focus() == 0 {
            return false;
        }
        self.set_selection(anchor, 0).unwrap_or(false)
    }

    /// Extends the selection to the end of the buffer
    /// (moves the `focus` end to the end, preserves the `anchor`).
    pub fn extend_selection_end(&mut self) -> bool {
        let anchor = self.selection.anchor();
        if self.selection.focus() >= self.text.len() {
            return false;
        }
        let end = self.text.len();
        self.set_selection(anchor, end).unwrap_or(false)
    }

    pub fn select_all(&mut self) -> bool {
        let next = TextSelection::select_all(self.text.len());
        let changed = self.selection != next;
        self.selection = next;
        changed
    }

    pub fn clear(&mut self) -> bool {
        if self.text.is_empty() && self.selection.is_collapsed() && self.composing.is_none() {
            return false;
        }
        self.text.clear();
        self.selection = TextSelection::collapsed(0);
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        self.composing = None;
        true
    }

    // --- IME composition (internal UTF-8, UTF-16 offsets in the bridge API) ---

    /// Finishes the composition, preserving the text already written.
    pub fn finish_composing_text(&mut self) -> bool {
        if self.composing.is_none() {
            return false;
        }
        self.composing = None;
        true
    }

    /// Removes the composing text (cancellation). The selection
    /// collapses to where the composition started.
    pub fn cancel_composing_text(&mut self) -> bool {
        let Some(range) = self.composing.clone() else {
            return false;
        };
        self.text.replace_range(range.start..range.end, "");
        self.selection = TextSelection::collapsed(range.start);
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        self.composing = None;
        true
    }

    /// Sets/replaces the composing text.
    /// `new_cursor_position` follows Android semantics: positive
    /// counts back from the end of the inserted text; zero or
    /// negative counts from its start. Replaces any previous
    /// composition, or the selection when there is none.
    pub fn set_composing_text(&mut self, text: &str, new_cursor_position: i32) -> bool {
        let (start, end) = match &self.composing {
            Some(r) => (r.start, r.end),
            None => (self.selection.start(), self.selection.end()),
        };
        self.text.replace_range(start..end, text);
        let new_end = start + text.len();
        let cursor = cursor_from_android_position(start, new_end, new_cursor_position, &self.text);
        self.selection = TextSelection::collapsed(cursor);
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        if text.is_empty() {
            self.composing = None;
        } else {
            self.composing = Some(start..new_end);
        }
        true
    }

    /// Marks a range given in UTF-16 offsets as the composition.
    /// If the range is invalid or empty, clears the composition.
    pub fn set_composing_region_utf16(
        &mut self,
        start_utf16: usize,
        end_utf16: usize,
    ) -> Result<bool, EditError> {
        let start = super::unicode::utf16_offset_to_utf8(&self.text, start_utf16)?;
        let end = super::unicode::utf16_offset_to_utf8(&self.text, end_utf16)?;
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let next = if start == end { None } else { Some(start..end) };
        let changed = self.composing != next;
        self.composing = next;
        Ok(changed)
    }

    /// Text commit (IME). If there is an active composition, it
    /// replaces it with `text` (with no duplication). Otherwise, it replaces the
    /// selection. `new_cursor_position` uses Android semantics.
    pub fn commit_text(&mut self, text: &str, new_cursor_position: i32) -> bool {
        let (start, end) = match &self.composing {
            Some(r) => (r.start, r.end),
            None => (self.selection.start(), self.selection.end()),
        };
        // No-op: nothing to replace and nothing to insert.
        if text.is_empty() && start == end && self.composing.is_none() {
            return false;
        }
        self.text.replace_range(start..end, text);
        let new_end = start + text.len();
        let cursor = cursor_from_android_position(start, new_end, new_cursor_position, &self.text);
        self.selection = TextSelection::collapsed(cursor);
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        self.composing = None;
        true
    }

    /// Deletes around the selection by UTF-16 units.
    /// Android semantics: deletes beforeLength before the start of the
    /// selection and afterLength after the end of the selection,
    /// WITHOUT deleting the selection itself. It does not split surrogate pairs.
    pub fn delete_surrounding_text_utf16(
        &mut self,
        before_utf16: usize,
        after_utf16: usize,
    ) -> bool {
        let sel_start = self.selection.start();
        let sel_end = self.selection.end();
        let start = back_utf16_units(&self.text, sel_start, before_utf16);
        let end = forward_utf16_units(&self.text, sel_end, after_utf16);
        if start == sel_start && end == sel_end {
            return false;
        }
        let mut new =
            String::with_capacity(self.text.len() - (sel_start - start) - (end - sel_end));
        new.push_str(&self.text[..start]);
        new.push_str(&self.text[sel_start..sel_end]);
        new.push_str(&self.text[end..]);
        self.text = new;
        self.selection = TextSelection::new(start, start + (sel_end - sel_start));
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        self.composing = None;
        true
    }

    /// Deletes around the selection by code points (scalars),
    /// excluding the selection itself (Android semantics).
    pub fn delete_surrounding_text_in_code_points(&mut self, before: usize, after: usize) -> bool {
        let sel_start = self.selection.start();
        let sel_end = self.selection.end();
        let mut start = sel_start;
        for _ in 0..before {
            match prev_scalar_boundary(&self.text, start) {
                Some(p) => start = p,
                None => break,
            }
        }
        let mut end = sel_end;
        for _ in 0..after {
            if end >= self.text.len() {
                break;
            }
            end = next_scalar_boundary(&self.text, end);
        }
        if start == sel_start && end == sel_end {
            return false;
        }
        let mut new =
            String::with_capacity(self.text.len() - (sel_start - start) - (end - sel_end));
        new.push_str(&self.text[..start]);
        new.push_str(&self.text[sel_start..sel_end]);
        new.push_str(&self.text[end..]);
        self.text = new;
        self.selection = TextSelection::new(start, start + (sel_end - sel_start));
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_visual_x = None;
        self.composing = None;
        true
    }

    /// Selection in UTF-16 units.
    pub fn selection_utf16(&self) -> (usize, usize) {
        let a =
            super::unicode::utf8_offset_to_utf16(&self.text, self.selection.anchor()).unwrap_or(0);
        let f =
            super::unicode::utf8_offset_to_utf16(&self.text, self.selection.focus()).unwrap_or(0);
        (a, f)
    }

    /// Selection/cursor in bytes, adjusted to boundaries.
    pub fn set_selection_utf16(
        &mut self,
        start_utf16: usize,
        end_utf16: usize,
    ) -> Result<bool, EditError> {
        let start = super::unicode::utf16_offset_to_utf8(&self.text, start_utf16)?;
        let end = super::unicode::utf16_offset_to_utf8(&self.text, end_utf16)?;
        // The IME API delivers (start,end) as the selection; we preserve
        // forward direction (anchor=start, focus=end).
        let next = TextSelection::new(start, end);
        let changed = self.selection != next;
        self.selection = next;
        if next.is_collapsed() {
            self.caret_affinity = CaretAffinity::Downstream;
        }
        Ok(changed)
    }

    pub fn cursor_utf16(&self) -> usize {
        super::unicode::utf8_offset_to_utf16(&self.text, self.selection.focus()).unwrap_or(0)
    }

    pub fn len_utf16(&self) -> usize {
        super::unicode::utf16_len(&self.text)
    }
}

/// Grapheme-cluster boundaries for ordinary cursor movement
/// and deletion (UAX #29, M06.5): combining marks, emoji ZWJ
/// sequences and regional-indicator pairs move as one unit.
/// Scalar helpers above remain for code-point/UTF-16 protocol
/// paths (IME `deleteSurroundingTextInCodePoints`, selection
/// synchronization), where scalar accuracy is the contract.
fn prev_boundary(text: &str, offset: usize) -> Option<usize> {
    if offset == 0 {
        return None;
    }
    Some(super::unicode::prev_grapheme_boundary(text, offset))
}

fn next_boundary(text: &str, offset: usize) -> usize {
    super::unicode::next_grapheme_boundary(text, offset)
}

fn cursor_from_android_position(
    start: usize,
    new_end: usize,
    new_cursor_position: i32,
    text: &str,
) -> usize {
    // Android: if > 0, relative to the end of the text - 1 (1 => just after inserted text).
    // if <= 0, relative to the start of the text (0 => start, -1 => one UTF-16 unit before start).
    if new_cursor_position > 0 {
        let rel = (new_cursor_position - 1) as usize;
        advance_utf16_units(text, new_end, rel)
    } else {
        let back = i64::from(-new_cursor_position) as usize;
        back_utf16_units(text, start, back)
    }
}

fn back_utf16_units(text: &str, from: usize, units: usize) -> usize {
    let mut pos = from.min(text.len());
    let mut remaining = units;
    while remaining > 0 {
        let Some(prev) = prev_scalar_boundary(text, pos) else {
            break;
        };
        let ch = text[prev..pos].chars().next().unwrap();
        let w = ch.len_utf16();
        if w > remaining {
            // It would fall inside a surrogate pair: adjust to the scalar's edge.
            break;
        }
        remaining -= w;
        pos = prev;
    }
    pos
}

fn forward_utf16_units(text: &str, from: usize, units: usize) -> usize {
    let mut pos = from.min(text.len());
    let mut remaining = units;
    while remaining > 0 {
        if pos >= text.len() {
            break;
        }
        let next = next_scalar_boundary(text, pos);
        let ch = text[pos..next].chars().next().unwrap();
        let w = ch.len_utf16();
        if w > remaining {
            break;
        }
        remaining -= w;
        pos = next;
    }
    pos
}

#[derive(Clone, Copy)]
enum LineDirection {
    Up,
    Down,
}

/// Start byte of the line containing `offset`.
fn line_start(text: &str, offset: usize) -> usize {
    match text[..offset].rfind('\n') {
        Some(index) => index + 1,
        None => 0,
    }
}

/// End byte of the line containing `offset`, excluding the
/// newline and a CR immediately before it (`\r\n`).
fn line_end(text: &str, offset: usize) -> usize {
    match text[offset..].find('\n') {
        Some(rel) => {
            let end = offset + rel;
            if end > offset && text.as_bytes()[end - 1] == b'\r' {
                end - 1
            } else {
                end
            }
        }
        None => text.len(),
    }
}

/// Byte offset at scalar `column` within the line that
/// starts at `start`, bounded by `limit` (line end).
fn offset_at_column(text: &str, start: usize, limit: usize, column: usize) -> usize {
    for (seen, (index, _)) in text[start..limit].char_indices().enumerate() {
        if seen == column {
            return start + index;
        }
    }
    limit
}

/// Same-column target offset one line up/down from
/// `offset`; at the boundary lines, the line start (up)
/// or line end (down) of the current line.
fn target_line_offset(text: &str, offset: usize, direction: LineDirection) -> usize {
    let offset = clamp_to_boundary(text, offset);
    let start = line_start(text, offset);
    let column = text[start..offset].chars().count();
    match direction {
        LineDirection::Up => {
            if start == 0 {
                return 0;
            }
            // Previous line: ends just before the newline.
            let prev_end = line_end(text, start - 1);
            let prev_start = line_start(text, prev_end);
            offset_at_column(text, prev_start, prev_end, column)
        }
        LineDirection::Down => {
            let end = line_end(text, offset);
            if end >= text.len() {
                return end;
            }
            // Skip the line terminator (LF or CRLF).
            let mut next = end;
            if text.as_bytes()[next] == b'\r' {
                next += 1;
            }
            if next < text.len() && text.as_bytes()[next] == b'\n' {
                next += 1;
            }
            let next_end = line_end(text, next);
            offset_at_column(text, next, next_end, column)
        }
    }
}

fn advance_utf16_units(text: &str, from: usize, units: usize) -> usize {
    forward_utf16_units(text, from, units)
}

fn prev_scalar_boundary(text: &str, offset: usize) -> Option<usize> {
    if offset == 0 {
        return None;
    }
    // The preceding scalar ends at `offset`: its start is the
    // largest char_indices index < offset.
    text[..offset.min(text.len())]
        .char_indices()
        .next_back()
        .map(|(index, _)| index)
}

fn next_scalar_boundary(text: &str, offset: usize) -> usize {
    match text[offset.min(text.len())..].chars().next() {
        Some(ch) => offset + ch.len_utf8(),
        None => text.len(),
    }
}
