//! Accessibility semantics — compatibility shim.
//!
//! The types moved to `core::semantics` in Phase M01
//! (ARQ-03) so `core` no longer depends on `widgets`;
//! this module re-exports them at the historical path.

pub use crate::core::{
    AccessibilityRole, SemanticsAction, SemanticsActions, SemanticsDesc, SemanticsId,
    SemanticsLive, SemanticsNode, SemanticsRange, SemanticsScroll, SemanticsValue,
};
pub(crate) use crate::core::{SemanticsActionCall, semantics_id};
