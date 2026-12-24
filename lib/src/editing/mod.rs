//! Text editing subsystem: a controller independent of
//! Engine, hosts, and platforms.
//!
//! Model (Phase 8.7.2):
//! - The buffer is a UTF-8 `String` owned by
//!   [`TextEditingController`]; cursor and selection are offsets
//!   in **bytes**, always on valid character boundaries.
//! - Positions operate on **Unicode scalar values**
//!   (`char`): moving/deleting advances one by one. This is **not**
//!   UAX #29 grapheme segmentation: a sequence with
//!   combining marks or a ZWJ emoji is traversed by scalars.
//! - IME composition: the controller maintains a composition
//!   range in bytes (`composing_range`), separate from the
//!   selection —selection and composition are not confused— and
//!   hosts with IME (Android, X11) feed it through the
//!   `Ime*`/`TextInput` events of the `Runtime`.
//! - The controller can live as local state in the
//!   `StateStore` (`WidgetKey` per editor) and be associated with a
//!   Focus Manager target; it owns no Runtime.

mod controller;
mod geometry;
pub(crate) use geometry::{VisualCell, visual_cells_with_bounds};
mod selection;
mod unicode;

pub use controller::{
    Clipboard, ClipboardService, EditCommand, EditError, EditEvent, MAX_PASTE_BYTES,
    TextEditingController,
};
pub use geometry::{
    CaretAffinity, CaretPosition, MultilineTextGeometry, TextGeometry, geometry_from_layout,
    layout_geometry,
};
pub use selection::TextSelection;
pub use unicode::{
    clamp_to_boundary, grapheme_boundaries, is_valid_offset, next_grapheme_boundary,
    prev_grapheme_boundary, scalar_count, utf8_offset_to_utf16, utf16_len, utf16_offset_to_utf8,
};
