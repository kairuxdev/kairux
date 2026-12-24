//! Safe UTF-8 ⇄ UTF-16 conversions and boundary utilities.
//!
//! Policy for UTF-16 positions inside a surrogate pair:
//! explicit `EditError::SurrogateSplit` error (no silent
//! adjustment): the caller decides how to recover. No
//! conversion splits a Unicode scalar value.

use super::controller::EditError;
pub use crate::typography::clamp_to_boundary;

/// Is `offset` a valid UTF-8 boundary within `text`?
pub fn is_valid_offset(text: &str, offset: usize) -> bool {
    offset <= text.len() && text.is_char_boundary(offset)
}

/// Number of Unicode scalar values (`char::count`).
pub fn scalar_count(text: &str) -> usize {
    text.chars().count()
}

/// Length in UTF-16 units.
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(|c| c.len_utf16()).sum()
}

/// UTF-8 offset → UTF-16 position. Error if the offset is not
/// a valid boundary.
pub fn utf8_offset_to_utf16(text: &str, byte_offset: usize) -> Result<usize, EditError> {
    if byte_offset > text.len() {
        return Err(EditError::InvalidOffset {
            offset: byte_offset,
        });
    }
    if !text.is_char_boundary(byte_offset) {
        return Err(EditError::NotCharBoundary {
            offset: byte_offset,
        });
    }
    Ok(text[..byte_offset].chars().map(|c| c.len_utf16()).sum())
}

/// UTF-16 position → UTF-8 offset. Error if it exceeds the length
/// or falls inside a surrogate pair (without splitting the scalar).
pub fn utf16_offset_to_utf8(text: &str, utf16_offset: usize) -> Result<usize, EditError> {
    let mut units = 0usize;
    for (byte_index, ch) in text.char_indices() {
        if units == utf16_offset {
            return Ok(byte_index);
        }
        let width = ch.len_utf16();
        if width == 2 && utf16_offset == units + 1 {
            return Err(EditError::SurrogateSplit {
                utf16_offset,
                byte_offset: byte_index,
            });
        }
        units += width;
    }
    if units == utf16_offset {
        Ok(text.len())
    } else {
        Err(EditError::InvalidUtf16Offset {
            offset: utf16_offset,
            len_utf16: units,
        })
    }
}

/// Extended grapheme cluster segmentation lives in the
/// typography engine (`typography::unicode`); editing
/// re-exports it so offsets stay in one canonical place.
pub use crate::typography::{grapheme_boundaries, next_grapheme_boundary, prev_grapheme_boundary};
