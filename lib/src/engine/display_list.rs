//! One frame's command list: the paint order, retained only
//! while composing (it is not a scene graph: it is generated,
//! executed and discarded on every render).
//!
//! Buffer reuse is evaluated without unsafe: commands borrow
//! texts from the `View` tree (`DrawCommand`), so the list
//! cannot outlive the frame that generated it; creating it per
//! frame costs one Vec allocation (measured in the phase
//! benchmark) versus lifetime contortions to keep it. `clear()`
//! retains capacity for whoever reuses it within one borrow.

use super::commands::DrawCommand;

/// Ordered command sequence for one frame.
pub(super) struct DisplayList {
    commands: Vec<DrawCommand>,
}

impl DisplayList {
    pub(super) fn new() -> Self {
        Self {
            commands: Vec::new(),
        }
    }

    /// Appends a command at the end (composition order).
    pub(super) fn push(&mut self, command: DrawCommand) {
        self.commands.push(command);
    }

    pub(super) fn commands(&self) -> &[DrawCommand] {
        &self.commands
    }

    pub(super) fn len(&self) -> usize {
        self.commands.len()
    }

    // Used by the module tests; cross-frame reuse does not apply
    // because of the borrowed texts (see the module doc above).
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Empties the list while retaining its reserved capacity.
    #[cfg(test)]
    pub(super) fn clear(&mut self) {
        self.commands.clear();
    }

    /// Bytes retained by the Vec (capacity × command size):
    /// the list's memory footprint, not counting borrowed
    /// resources (view texts and `'static` images).
    pub(super) fn estimated_bytes(&self) -> usize {
        self.commands.capacity() * std::mem::size_of::<DrawCommand>()
    }
}

impl Default for DisplayList {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;
    use crate::engine::commands::DrawCommand;
    use crate::engine::surface::Clip;

    #[test]
    fn empty_list_has_no_commands() {
        let list: DisplayList = DisplayList::new();
        assert!(list.is_empty());
        assert_eq!(list.len(), 0);
        assert_eq!(list.estimated_bytes(), 0);
    }

    #[test]
    fn push_preserves_order_and_clear_reuses_capacity() {
        let mut list: DisplayList = DisplayList::new();
        list.push(DrawCommand::Clear(Color(1, 2, 3)));
        list.push(DrawCommand::PopClip);
        assert_eq!(list.len(), 2);
        assert!(matches!(
            list.commands()[0],
            DrawCommand::Clear(Color(1, 2, 3))
        ));
        assert!(matches!(list.commands()[1], DrawCommand::PopClip));
        let used = list.estimated_bytes();
        assert!(used > 0);
        list.clear();
        assert!(list.is_empty());
        // Capacity is retained after clear (same reservation).
        assert!(list.estimated_bytes() >= used);
    }

    #[test]
    fn clip_push_pop_stays_balanced_in_a_nested_list() {
        let clip = Clip {
            left: 0,
            top: 0,
            right: 10,
            bottom: 10,
        };
        let mut list: DisplayList = DisplayList::new();
        list.push(DrawCommand::PushClip(clip));
        list.push(DrawCommand::PushClip(clip));
        list.push(DrawCommand::PopClip);
        list.push(DrawCommand::PopClip);
        let pushes = list
            .commands()
            .iter()
            .filter(|c| matches!(c, DrawCommand::PushClip(_)))
            .count();
        let pops = list
            .commands()
            .iter()
            .filter(|c| matches!(c, DrawCommand::PopClip))
            .count();
        assert_eq!(pushes, pops);
    }
}
