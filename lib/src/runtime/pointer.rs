//! Pointer, keyboard, IME and hover dispatch (ARQ-02
//! extraction from `runtime/mod.rs`): the `Runtime` impl
//! parts that turn host input into binding invocations,
//! focus requests and coalesced rebuilds.

use super::gesture;
use super::*;

/// Sequence data copied out of the arena borrow during a move.
type CopiedSequence = (bool, (usize, usize), (usize, usize), (f32, f32));

/// Clipboard resolution for a typed chord (WIN-01).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardAction {
    Copy,
    Cut,
    Paste,
}

impl<A: Application> Runtime<A> {
    fn execute_focus_command(&mut self, command: FocusCommand) -> Result<bool, FocusError> {
        match command {
            FocusCommand::Request(key) => self.request_focus(&key),
            FocusCommand::Next => self.focus_next(),
            FocusCommand::Previous => self.focus_previous(),
            FocusCommand::Clear => self.clear_focus(),
        }
    }

    /// Fires a pointer Enter/Leave phase (Phase 07G) to the
    /// pointer binding registered for `id`, if any. Returns
    /// whether the handler changed state.
    fn invoke_hover_phase(&mut self, id: ButtonId, phase: PointerPhase) -> bool {
        let Some(position) = self.pointer_bindings.iter().position(|b| b.id() == id) else {
            return false;
        };
        let Some(rect) = self.frame.area_for_button(id) else {
            return false;
        };
        let sample = PointerSample {
            phase,
            x: self.hover_pos.0,
            y: self.hover_pos.1,
            rect,
            text_offset: None,
        };
        self.pointer_bindings[position].invoke(&mut self.store, &sample)
    }

    /// Moves the hover target (Phase 07G), firing Leave on
    /// the old and Enter on the new control. A rebuild runs
    /// only on an actual target change — steady movement
    /// inside one control never invalidates.
    pub(super) fn set_hover_target(
        &mut self,
        target: Option<ButtonId>,
    ) -> io::Result<EventOutcome> {
        if target == self.hovered_button {
            return Ok(EventOutcome::default());
        }
        let old = self.hovered_button.take();
        self.hovered_button = target;
        self.hover_since = target.map(|_| self.now_hint);
        self.hover_tooltip_announced = None;
        if let Some(old_id) = old {
            self.invoke_hover_phase(old_id, PointerPhase::Leave);
        }
        if let Some(new_id) = target {
            self.invoke_hover_phase(new_id, PointerPhase::Enter);
        }
        let rebuilt = self.rebuild_after_click();
        if let Some(error) = self.last_build_error.take() {
            return Err(state_io(error));
        }
        Ok(EventOutcome::new(true, rebuilt))
    }

    /// Hover movement (Phase 07G): only hover-capable
    /// devices (mouse/pen) move the target; hit-testing is
    /// the shared `Frame` path (overlap order, clipping,
    /// scroll offsets and overlay stack all apply).
    pub(super) fn dispatch_hover(
        &mut self,
        x: usize,
        y: usize,
        device: PointerDevice,
    ) -> io::Result<EventOutcome> {
        if matches!(device, PointerDevice::Touch | PointerDevice::Unknown) {
            return Ok(EventOutcome::default());
        }
        // GST-10: motion while a contact is active is never hover.
        if !self.sequences.is_empty() {
            return Ok(EventOutcome::default());
        }
        self.hover_pos = (x, y);
        let target = self.frame.button_at(x, y);
        self.set_hover_target(target)
    }

    /// Queued tooltip reveal waiting on hover age (07G).
    pub(super) fn tooltip_pending(&self) -> bool {
        matches!(
            (self.hovered_button, self.hover_since),
            (Some(id), Some(_))
                if self.hover_tooltip_announced != Some(id)
                    && self.tooltip_anchors.iter().any(|(anchor, _)| *anchor == id)
        )
    }

    pub(super) fn tooltip_wait(&self, now: Instant) -> Option<Duration> {
        if !self.tooltip_pending() {
            return None;
        }
        self.hover_since
            .map(|since| (since + crate::widgets::TOOLTIP_DELAY).saturating_duration_since(now))
    }

    fn invoke_click(&mut self, id: ButtonId) -> (bool, bool) {
        if let Some(binding) = self.bindings.iter_mut().find(|b| b.id() == id) {
            return (binding.invoke(&mut self.store), false);
        }
        if self.store.managed_event(id) {
            return (false, false);
        }
        self.application.on_click(id);
        (true, true)
    }

    /// Activates a button through the exact click path
    /// (Phase 07G keyboard/semantics entry): widget binding
    /// when present, else `Application::on_click`, plus the
    /// app focus-command follow-up — identical restrictions
    /// and rebuild semantics to a pointer click.
    fn activate_button(&mut self, id: ButtonId) -> io::Result<EventOutcome> {
        let (changed, routed_to_app) = self.invoke_click(id);
        if routed_to_app && let Some(command) = self.application.take_focus_command() {
            match self.execute_focus_command(command) {
                Ok(true) => {
                    let rebuilt = self.rebuild_after_click();
                    if let Some(error) = self.last_build_error.take() {
                        return Err(state_io(error));
                    }
                    return Ok(EventOutcome::new(true, rebuilt));
                }
                Ok(false) => {}
                Err(error) => self.last_focus_error = Some(error),
            }
        }
        if !changed {
            return Ok(EventOutcome::default());
        }
        let rebuilt = self.rebuild_after_click();
        if let Some(error) = self.last_build_error.take() {
            return Err(state_io(error));
        }
        Ok(EventOutcome::new(true, rebuilt))
    }

    /// Typed key resolution (Phase 07G), in order:
    /// focused-control keys, scoped shortcuts (plain chars
    /// never preempt a focused text field), Tab/Escape
    /// structure, text editing for the focused editor, and
    /// finally Enter/Space activation of the focused
    /// destination's button.
    /// Selected text of the focused editor, read through
    /// its text binding snapshot (UTF-16 selection offsets
    /// mapped back onto char boundaries).
    fn focused_selected_text(&mut self) -> Option<String> {
        let key = self.focus.focused().cloned()?;
        let position = self
            .text_bindings
            .iter()
            .position(|binding| binding.key() == &key)?;
        let snapshot = {
            let state = self.store.get_any(&key)?;
            self.text_bindings[position].snapshot(state)?
        };
        let (start16, end16) = snapshot.selection_utf16;
        let mut byte_start = None;
        let mut byte_end = None;
        let mut units = 0usize;
        for (index, ch) in snapshot.text.char_indices() {
            if units == start16 {
                byte_start = Some(index);
            }
            if units == end16 {
                byte_end = Some(index);
                break;
            }
            units += ch.len_utf16();
        }
        if byte_start.is_none() && units == start16 {
            byte_start = Some(snapshot.text.len());
        }
        if byte_end.is_none() && units == end16 {
            byte_end = Some(snapshot.text.len());
        }
        let start = byte_start?;
        let end = byte_end?;
        if start > end {
            return None;
        }
        Some(snapshot.text[start..end].to_string())
    }

    pub(super) fn dispatch_key(&mut self, chord: KeyChord) -> io::Result<EventOutcome> {
        use crate::editing::EditCommand;
        let focused_key = self.focus.focused().cloned();
        let text_focused = focused_key
            .as_ref()
            .is_some_and(|key| self.text_bindings.iter().any(|b| b.key() == key));

        if let Some(focused) = &focused_key {
            let position = self.key_bindings.iter().position(|binding| {
                binding.requires_focus
                    && &binding.key == focused
                    && chord_matches(binding.chord, chord)
            });
            if let Some(position) = position
                && self.key_bindings[position].invoke(&mut self.store)
            {
                let rebuilt = self.rebuild_after_click();
                if let Some(error) = self.last_build_error.take() {
                    return Err(state_io(error));
                }
                return Ok(EventOutcome::new(true, rebuilt));
            }
        }

        if !(text_focused && chord.is_plain_char()) {
            let max_depth = self.focus.max_overlay_depth();
            let position = self.key_bindings.iter().position(|binding| {
                !binding.requires_focus
                    && binding.overlay_depth == max_depth
                    && chord_matches(binding.chord, chord)
            });
            if let Some(position) = position
                && self.key_bindings[position].invoke(&mut self.store)
            {
                let rebuilt = self.rebuild_after_click();
                if let Some(error) = self.last_build_error.take() {
                    return Err(state_io(error));
                }
                return Ok(EventOutcome::new(true, rebuilt));
            }
        }

        match chord.code {
            KeyCode::Tab => {
                return self.dispatch_focus(if chord.modifiers.shift {
                    FocusCommand::Previous
                } else {
                    FocusCommand::Next
                });
            }
            KeyCode::Escape => return self.dispatch_back(),
            _ => {}
        }

        if text_focused {
            let shift = chord.modifiers.shift;
            let command = match chord.code {
                KeyCode::Backspace => Some(EditCommand::Backspace),
                KeyCode::Delete => Some(EditCommand::Delete),
                KeyCode::Enter => Some(EditCommand::InsertNewline),
                KeyCode::ArrowLeft => Some(if shift {
                    EditCommand::ExtendSelectionLeft
                } else {
                    EditCommand::MoveLeft
                }),
                KeyCode::ArrowRight => Some(if shift {
                    EditCommand::ExtendSelectionRight
                } else {
                    EditCommand::MoveRight
                }),
                KeyCode::ArrowUp => Some(if shift {
                    EditCommand::ExtendSelectionUp
                } else {
                    EditCommand::MoveUp
                }),
                KeyCode::ArrowDown => Some(if shift {
                    EditCommand::ExtendSelectionDown
                } else {
                    EditCommand::MoveDown
                }),
                KeyCode::Home => Some(if shift {
                    EditCommand::ExtendSelectionStart
                } else {
                    EditCommand::MoveStart
                }),
                KeyCode::End => Some(if shift {
                    EditCommand::ExtendSelectionEnd
                } else {
                    EditCommand::MoveEnd
                }),
                KeyCode::Char('a' | 'A')
                    if chord.modifiers.control
                        && !chord.modifiers.alt
                        && !chord.modifiers.meta
                        && !chord.modifiers.alt_gr =>
                {
                    Some(EditCommand::SelectAll)
                }
                _ => None,
            };
            if let Some(command) = command {
                return self.dispatch_edit(crate::editing::EditEvent::Command(command));
            }
            // Clipboard chords (WIN-01): resolved here, at
            // the same central point as SelectAll, against
            // the host-registered provider. AltGr chords
            // never reach this (composing layouts), and
            // without a provider the behavior is the
            // historical silence.
            let clipboard_action = match chord.code {
                KeyCode::Char('c' | 'C') => Some(ClipboardAction::Copy),
                KeyCode::Char('x' | 'X') => Some(ClipboardAction::Cut),
                KeyCode::Char('v' | 'V') => Some(ClipboardAction::Paste),
                _ => None,
            };
            if chord.modifiers.control
                && !chord.modifiers.alt
                && !chord.modifiers.meta
                && !chord.modifiers.alt_gr
                && let Some(action) = clipboard_action
                && let Some(clipboard) = self.services.get::<crate::editing::ClipboardService>()
            {
                return match action {
                    ClipboardAction::Copy => {
                        if let Some(text) = self.focused_selected_text()
                            && !text.is_empty()
                        {
                            clipboard.0.set_text(&text);
                        }
                        Ok(EventOutcome::default())
                    }
                    ClipboardAction::Cut => {
                        match self.focused_selected_text() {
                            Some(text) if !text.is_empty() => {
                                clipboard.0.set_text(&text);
                                // Delete removes the selection
                                // when one exists (controller
                                // contract); readonly fields
                                // refuse inside their handler.
                                self.dispatch_edit(crate::editing::EditEvent::Command(
                                    EditCommand::Delete,
                                ))
                            }
                            _ => Ok(EventOutcome::default()),
                        }
                    }
                    ClipboardAction::Paste => match clipboard.0.get_text() {
                        Some(mut text) if !text.is_empty() => {
                            if text.len() > crate::editing::MAX_PASTE_BYTES {
                                let mut end = crate::editing::MAX_PASTE_BYTES;
                                while !text.is_char_boundary(end) {
                                    end -= 1;
                                }
                                text.truncate(end);
                            }
                            self.dispatch_edit(crate::editing::EditEvent::Text(text))
                        }
                        _ => Ok(EventOutcome::default()),
                    },
                };
            }
            return match chord.code {
                // AltGr chords are composing-layout text,
                // not commands, even when the host state
                // also carries Ctrl/Alt bits (X11 Mod5).
                KeyCode::Char(ch)
                    if chord.modifiers.alt_gr || !chord.modifiers.has_command_modifier() =>
                {
                    self.dispatch_edit(crate::editing::EditEvent::Text(ch.to_string()))
                }
                KeyCode::Space if !chord.modifiers.has_command_modifier() => {
                    self.dispatch_edit(crate::editing::EditEvent::Text(" ".to_string()))
                }
                _ => Ok(EventOutcome::default()),
            };
        }

        if (matches!(chord.code, KeyCode::Enter | KeyCode::Space)
            || chord.code == KeyCode::Char(' '))
            && !chord.modifiers.has_command_modifier()
        {
            let button_id = focused_key.as_ref().and_then(|key| {
                self.focus
                    .destinations()
                    .iter()
                    .find(|d| &d.key == key && d.enabled)
                    .and_then(|d| d.button_id)
            });
            if let Some(id) = button_id {
                return self.activate_button(id);
            }
        }
        Ok(EventOutcome::default())
    }

    /// Semantics tree collected by the last render in visual traversal order.
    pub fn semantics_tree(&self) -> &[crate::widgets::SemanticsNode] {
        self.frame.semantics_nodes()
    }

    /// Performs an accessibility action (Phase 07G)
    /// through the same interaction paths as pointer and
    /// keyboard input: Activate/Toggle press the node's
    /// button at its bounds center (hit-testing, modal
    /// barriers, clipping and enabled state all apply as
    /// for a real click), Focus goes through the modal-
    /// aware focus manager, and value actions invoke the
    /// widget's registered setter. Disabled nodes, stale
    /// ids (removed since the last render) and actions a
    /// node does not declare are refused (`false`).
    /// Nodes behind a modal (`blocked`) refuse everything.
    /// Scroll actions move the containers through the same
    /// offsets as a gesture and work on disabled nodes too.
    pub fn perform_semantics_action(
        &mut self,
        id: crate::widgets::SemanticsId,
        action: crate::widgets::SemanticsAction,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        let Some(node) = self
            .frame
            .semantics_nodes()
            .iter()
            .find(|node| node.id == id)
            .cloned()
        else {
            return false;
        };
        use crate::widgets::SemanticsAction;
        let scrolls = matches!(
            action,
            SemanticsAction::ScrollTo
                | SemanticsAction::ScrollForward
                | SemanticsAction::ScrollBackward
        );
        if node.blocked || !(node.enabled || scrolls) || !node.actions.contains(action.flag()) {
            return false;
        }
        match action {
            SemanticsAction::Activate | SemanticsAction::Toggle => {
                let Some(button_id) = node.button_id else {
                    return false;
                };
                if self.store.managed_event(button_id)
                    && !self
                        .bindings
                        .iter()
                        .any(|binding| binding.id() == button_id)
                {
                    return false;
                }
                let Some((x, y, w, h)) = node.visible_bounds else {
                    return false;
                };
                let cx = (x + w / 2.0).max(0.0) as usize;
                let cy = (y + h / 2.0).max(0.0) as usize;
                self.pointer_down_inner(cx, cy);
                if self.frame.pressed_button() != Some(button_id) {
                    self.pointer_cancel();
                    return false;
                }
                self.pointer_up_inner(cx, cy).0
            }
            SemanticsAction::Focus => {
                let key = match (&node.widget_key, node.button_id) {
                    (Some(key), _) => Some(key.clone()),
                    (None, Some(button_id)) => self
                        .focus
                        .destination_for_button(button_id)
                        .map(|d| d.key.clone()),
                    (None, None) => None,
                };
                let Some(key) = key else {
                    return false;
                };
                match self.execute_focus_command(FocusCommand::Request(key)) {
                    Ok(true) => {
                        self.rebuild_after_click();
                        true
                    }
                    _ => false,
                }
            }
            SemanticsAction::SetValue(value) => self
                .perform_value_action(&node, crate::widgets::SemanticsActionCall::SetValue(value)),
            SemanticsAction::Increment => {
                self.perform_value_action(&node, crate::widgets::SemanticsActionCall::Increment)
            }
            SemanticsAction::Decrement => {
                self.perform_value_action(&node, crate::widgets::SemanticsActionCall::Decrement)
            }
            SemanticsAction::ScrollTo => self.scroll_semantics_into_view(&node),
            SemanticsAction::ScrollForward => self.scroll_semantics_page(&node, 1.0),
            SemanticsAction::ScrollBackward => self.scroll_semantics_page(&node, -1.0),
        }
    }

    /// Tells the engine whether assistive technology is
    /// listening. While active the semantics tree also holds
    /// content scrolled out of view (`visible_bounds: None`),
    /// which `ScrollTo` can reveal. Host bridges call this;
    /// it is off by default because collecting culled
    /// content costs time on every frame.
    pub fn set_accessibility_active(&mut self, active: bool) {
        if self.frame.set_semantics_offscreen(active) {
            self.invalidate();
        }
        if !active {
            self.set_accessibility_focus(None);
        }
    }

    /// Outlines the node where assistive technology is
    /// reading. Only for hosts whose system cannot draw its
    /// own indicator over the window (Android native
    /// surfaces); it does not move logical focus. Nothing is
    /// drawn while the node is missing or scrolled out.
    pub fn set_accessibility_focus(&mut self, id: Option<crate::widgets::SemanticsId>) {
        if self.frame.set_semantics_highlight(id) {
            self.merge_pending(super::Invalidation::Paint);
        }
    }

    /// Marks the node that owns logical focus. Runs after
    /// every render because focus belongs to the Runtime and
    /// a reused frame keeps its previous nodes.
    pub(super) fn sync_semantics_focus(&mut self) {
        let focused = self.focus.focused().cloned();
        let button = focused.as_ref().and_then(|key| {
            self.focus
                .destinations()
                .iter()
                .find(|destination| &destination.key == key)
                .and_then(|destination| destination.button_id)
        });
        let nodes = self.frame.semantics_nodes_mut();
        for node in nodes.iter_mut() {
            node.focused = false;
        }
        let Some(key) = focused else {
            return;
        };
        let owner = nodes
            .iter()
            .position(|node| node.widget_key.as_ref() == Some(&key))
            .or_else(|| {
                let button = button?;
                nodes.iter().position(|node| node.button_id == Some(button))
            });
        if let Some(index) = owner {
            nodes[index].focused = true;
        }
    }

    fn scroll_semantics_into_view(&mut self, node: &crate::widgets::SemanticsNode) -> bool {
        // Offset change along one axis that brings
        // `[start, start + size)` into the viewport, preferring
        // the start of content larger than it.
        let needed = |start: f32, size: f32, view_start: f32, view_size: f32| {
            let past_end = (start + size) - (view_start + view_size);
            if start < view_start || size > view_size {
                start - view_start
            } else {
                past_end.max(0.0)
            }
        };
        let (mut x, mut y, width, height) = node.bounds;
        let mut targets = Vec::new();
        let mut parent = node.parent;
        while let Some(id) = parent {
            let Some(ancestor) = self.frame.semantics_nodes().iter().find(|n| n.id == id) else {
                break;
            };
            parent = ancestor.parent;
            let Some(scroll) = ancestor.scroll else {
                continue;
            };
            let (vx, vy, vw, vh) = ancestor.bounds;
            let (px, py) = scroll.position;
            let target = (
                (px + needed(x, width, vx, vw)).clamp(0.0, scroll.max_offset.0),
                (py + needed(y, height, vy, vh)).clamp(0.0, scroll.max_offset.1),
            );
            // Outer containers see the node where this one
            // leaves it.
            x -= target.0 - px;
            y -= target.1 - py;
            targets.push((scroll, target));
        }
        self.apply_semantics_scroll(targets)
    }

    fn scroll_semantics_page(
        &mut self,
        node: &crate::widgets::SemanticsNode,
        direction: f32,
    ) -> bool {
        let Some(scroll) = node.scroll else {
            return false;
        };
        // Keep some context from the previous page visible.
        const PAGE: f32 = 0.8;
        let (x, y) = scroll.position;
        let target = if scroll.max_offset.1 > 0.0 {
            let y = y + direction * PAGE * scroll.viewport.1;
            (x, y.clamp(0.0, scroll.max_offset.1))
        } else {
            let x = x + direction * PAGE * scroll.viewport.0;
            (x.clamp(0.0, scroll.max_offset.0), y)
        };
        self.apply_semantics_scroll(vec![(scroll, target)])
    }

    fn apply_semantics_scroll(
        &mut self,
        targets: Vec<(crate::widgets::SemanticsScroll, (f32, f32))>,
    ) -> bool {
        let mut moved = false;
        for (scroll, target) in targets {
            if target == scroll.position {
                continue;
            }
            moved = true;
            self.scroll_activities.remove(&scroll.id);
            self.keyboard_scroll.cancel_motion(scroll.id);
            self.jump_scroll_position(scroll.id, target);
            self.publish_scroll_metrics(scroll.id);
        }
        if moved {
            // Virtual lists build rows for the new window.
            self.rebuild_after_click();
        }
        moved
    }

    fn perform_value_action(
        &mut self,
        node: &crate::widgets::SemanticsNode,
        call: crate::widgets::SemanticsActionCall,
    ) -> bool {
        let Some(key) = &node.widget_key else {
            return false;
        };
        let max_depth = self.focus.max_overlay_depth();
        if max_depth > 0 {
            match self.focus.destinations().iter().find(|d| &d.key == key) {
                Some(destination) if destination.overlay_depth == max_depth => {}
                _ => return false,
            }
        }
        let Some(position) = self
            .value_bindings
            .iter()
            .position(|binding| &binding.key == key)
        else {
            return false;
        };
        if !self.value_bindings[position].invoke(&mut self.store, call) {
            return false;
        }
        self.rebuild_after_click();
        true
    }

    pub(super) fn dispatch_back(&mut self) -> io::Result<EventOutcome> {
        if self.keyboard_visible && self.has_active_text_editor() {
            return self.dispatch_focus(FocusCommand::Clear);
        }
        for binding in self.back_bindings.iter_mut().rev() {
            if binding.invoke(&mut self.store) {
                let rebuilt = self.rebuild_after_click();
                if let Some(error) = self.last_build_error.take() {
                    return Err(state_io(error));
                }
                return Ok(EventOutcome::new(true, rebuilt));
            }
        }
        if self.application.on_back() {
            let rebuilt = self.rebuild_after_click();
            if let Some(error) = self.last_build_error.take() {
                return Err(state_io(error));
            }
            return Ok(EventOutcome::new(true, rebuilt));
        }
        if self.focus.focused().is_some() {
            return self.dispatch_focus(FocusCommand::Clear);
        }
        Ok(EventOutcome::default())
    }

    pub(super) fn dispatch_focus(&mut self, command: FocusCommand) -> io::Result<EventOutcome> {
        let changed = self
            .execute_focus_command(command)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
        if !changed {
            return Ok(EventOutcome::default());
        }
        let rebuilt = self.rebuild_after_click();
        if let Some(error) = self.last_build_error.take() {
            return Err(state_io(error));
        }
        Ok(EventOutcome::new(true, rebuilt))
    }

    /// Routes edits to the focused text destination in an active runtime with
    /// window focus. Missing targets or bindings produce the default outcome.
    pub(super) fn dispatch_edit(
        &mut self,
        event: crate::editing::EditEvent,
    ) -> io::Result<EventOutcome> {
        if !self.focus.window_focused() {
            return Ok(EventOutcome::default());
        }
        let Some(key) = self.focus.focused().cloned() else {
            return Ok(EventOutcome::default());
        };
        let Some(position) = self
            .text_bindings
            .iter()
            .position(|binding| binding.key() == &key)
        else {
            return Ok(EventOutcome::default());
        };
        if !self.text_bindings[position].invoke(&mut self.store, &event) {
            return Ok(EventOutcome::default());
        }
        let rebuilt = self.rebuild_after_click();
        if let Some(error) = self.last_build_error.take() {
            return Err(state_io(error));
        }
        Ok(EventOutcome::new(true, rebuilt))
    }

    fn ime_target_valid(&self, session: u64, target_generation: u64) -> bool {
        session == self.ime_session && target_generation == self.ime_target_generation
    }

    fn sync_ime_target(&mut self) {
        let focused = self.focus.focused().cloned();
        let has_binding = focused
            .as_ref()
            .and_then(|k| self.text_bindings.iter().find(|b| b.key() == k))
            .is_some();
        let next = if has_binding { focused } else { None };
        if next != self.ime_last_editor {
            self.ime_last_editor = next;
            self.ime_target_generation = self.ime_target_generation.wrapping_add(1);
        }
    }

    /// Immutable active editor snapshot for IME queries (glue thread or JNI):
    /// session, generation, text, selection and composing ranges in UTF-16.
    pub fn ime_snapshot(&mut self) -> (u64, u64, String, usize, usize, Option<(usize, usize)>) {
        self.sync_ime_target();
        let key = self.ime_last_editor.clone();
        let mut text = String::new();
        let mut ss = 0usize;
        let mut se = 0usize;
        let mut comp = None;
        if let Some(key) = key {
            let snap = self
                .text_bindings
                .iter_mut()
                .find(|b| b.key() == &key)
                .and_then(|binding| {
                    let state = self.store.get_any(&key)?;
                    binding.snapshot(state)
                });
            if let Some(snap) = snap {
                text = snap.text;
                ss = snap.selection_utf16.0;
                se = snap.selection_utf16.1;
                comp = snap.composing_utf16;
            } else if let Some(state) = self.store.get_ref::<crate::widgets::TextFieldState>(&key) {
                let c = state.controller();
                text = c.text().to_string();
                let (a, f) = c.selection_utf16();
                let (s0, e0) = if a <= f { (a, f) } else { (f, a) };
                ss = s0;
                se = e0;
                comp = c.composing_range().and_then(|r| {
                    let s = crate::editing::utf8_offset_to_utf16(c.text(), r.start).ok()?;
                    let e = crate::editing::utf8_offset_to_utf16(c.text(), r.end).ok()?;
                    Some((s, e))
                });
            }
        }
        (
            self.ime_session,
            self.ime_target_generation,
            text,
            ss,
            se,
            comp,
        )
    }

    /// Whether the active editor accepts line breaks
    /// (M07.3): hosts configure the IME from this -- the
    /// Android bridge adds `TYPE_TEXT_FLAG_MULTI_LINE` and
    /// drops the done action so Enter inserts a newline.
    pub fn ime_editor_multiline(&mut self) -> bool {
        self.sync_ime_target();
        let Some(key) = self.ime_last_editor.clone() else {
            return false;
        };
        if let Some(snap) = self
            .text_bindings
            .iter_mut()
            .find(|binding| binding.key() == &key)
            .and_then(|binding| {
                let state = self.store.get_any(&key)?;
                binding.snapshot(state)
            })
        {
            return snap.multiline;
        }
        self.store
            .get_ref::<crate::widgets::TextFieldState>(&key)
            .map(|state| state.is_multiline())
            .unwrap_or(false)
    }

    pub fn ime_session(&self) -> u64 {
        self.ime_session
    }
    pub fn ime_target_generation(&self) -> u64 {
        self.ime_target_generation
    }

    pub fn has_active_text_editor(&self) -> bool {
        if !self.focus.window_focused() {
            return false;
        }
        let Some(key) = self.focus.focused() else {
            return false;
        };
        if !self.text_bindings.iter().any(|b| b.key() == key) {
            return false;
        }
        if let Some(state) = self.store.get_ref::<crate::widgets::TextFieldState>(key) {
            return state.is_enabled() && !state.is_readonly();
        }
        true
    }

    pub(super) fn dispatch_ime_event(
        &mut self,
        session: u64,
        target_generation: u64,
        event: crate::editing::EditEvent,
    ) -> io::Result<EventOutcome> {
        if !self.focus.window_focused() {
            return Ok(EventOutcome::default());
        }
        self.sync_ime_target();
        if !self.ime_target_valid(session, target_generation) {
            return Ok(EventOutcome::default());
        }
        let Some(key) = self.ime_last_editor.clone() else {
            return Ok(EventOutcome::default());
        };
        let Some(position) = self
            .text_bindings
            .iter()
            .position(|binding| binding.key() == &key)
        else {
            return Ok(EventOutcome::default());
        };
        if !self.text_bindings[position].invoke(&mut self.store, &event) {
            return Ok(EventOutcome::default());
        }
        let rebuilt = self.rebuild_after_click();
        if let Some(error) = self.last_build_error.take() {
            return Err(state_io(error));
        }
        Ok(EventOutcome::new(true, rebuilt))
    }

    /// Downgrades a pending `Rebuild` to `Paint` in place.
    /// This is the one deliberate exception to merge
    /// semantics: an immediate rebuild has just satisfied
    /// the pending rebuild, so only the render remains.
    /// (Merging `Paint` would keep `Rebuild` — merge takes
    /// the higher rank — which is how the 07E shared-slot
    /// refactor silently turned this into a no-op.)
    fn downgrade_rebuild_to_paint(&self, epoch: u64) {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .downgrade_if_epoch(epoch);
    }

    /// Rebuild after an accepted click (app or widget): on
    /// a state error it keeps the previous root, records it
    /// in `last_build_error` and returns `false`.
    pub(super) fn rebuild_after_click(&mut self) -> bool {
        let epoch = self.pending_epoch();
        match self.rebuild_root() {
            Ok(()) => {
                self.downgrade_rebuild_to_paint(epoch);
                true
            }
            Err(error) => {
                self.last_build_error = Some(error);
                false
            }
        }
    }

    /// Local state if the key and type match.
    pub fn widget_state<S: 'static>(&self, key: &WidgetKey) -> Option<&S> {
        self.store.get_ref(key)
    }

    /// Number of retained local state entries.
    pub fn local_state_len(&self) -> usize {
        self.store.len()
    }

    /// Takes the last rebuild error from the boolean `pointer_up` API.
    pub fn take_build_error(&mut self) -> Option<StateError> {
        self.last_build_error.take()
    }

    /// Whether the pressed control captures the pointer. Hosts then send pointer
    /// motion rather than scrolling or cancelling.
    pub fn pointer_capture_active(&self) -> bool {
        match self.frame.pressed_button() {
            Some(id) => self
                .pointer_bindings
                .iter()
                .any(|binding| binding.id() == id),
            None => false,
        }
    }

    fn invoke_pointer_with_rect(
        &mut self,
        index: usize,
        phase: PointerPhase,
        x: usize,
        y: usize,
        rect: (usize, usize, usize, usize),
    ) -> bool {
        let text_offset = self
            .frame
            .text_hit_offset(self.pointer_bindings[index].id(), x, y);
        let sample = PointerSample {
            phase,
            x,
            y,
            rect,
            text_offset,
        };
        self.pointer_bindings[index].invoke(&mut self.store, &sample)
    }

    fn invoke_pointer(&mut self, index: usize, phase: PointerPhase, x: usize, y: usize) -> bool {
        match self.frame.pressed_area() {
            Some((_, rect)) => self.invoke_pointer_with_rect(index, phase, x, y, rect),
            None => false,
        }
    }

    /// Delivers `PointerPhase::Cancel` to the captured pointer
    /// binding when the arena takes the gesture away (scroll
    /// claim, total rejection, collective formation, wheel
    /// takeover): provisional Down/Move delivery stops and the
    /// control can restore its pre-press state. Returns whether
    /// the binding reported a state change. The binding is
    /// matched by captured button **and** key, so a replacement
    /// binding is never notified. Host cancellation
    /// (`pointer_cancel_envelope`) deliberately does not deliver
    /// Cancel: the last provisionally committed value stands
    /// (pinned by the slider cancel test).
    pub(super) fn cancel_capture_binding(&mut self, x: usize, y: usize) -> bool {
        let Some((id, key)) = self.capture_session.clone() else {
            return false;
        };
        self.capture_session = None;
        let Some(position) = self.pointer_bindings.iter().position(|b| b.id() == id) else {
            return false;
        };
        if *self.pointer_bindings[position].key() != key {
            return false;
        }
        self.invoke_pointer(position, PointerPhase::Cancel, x, y)
    }

    /// Registers the press; returns whether the pressed
    /// button changed or a captured control changed value.
    /// Legacy entry point (primary pointer, mouse, no timestamp):
    /// delegates to the normalized envelope path (M05.1).
    pub fn pointer_down(&mut self, x: usize, y: usize) -> bool {
        self.pointer_down_envelope(
            x,
            y,
            PointerId::PRIMARY,
            PointerDevice::Mouse,
            0,
            KeyModifiers::default(),
        )
        .0
    }

    pub(super) fn pointer_down_inner(&mut self, x: usize, y: usize) -> (bool, bool) {
        self.pointer_down_envelope(
            x,
            y,
            PointerId::PRIMARY,
            PointerDevice::Mouse,
            0,
            KeyModifiers::default(),
        )
    }

    /// Normalized contact start (M05.1): registers the sequence and
    /// its arena participants from the initial hit path, then runs
    /// the primary-contact press path. Non-primary contacts are
    /// tracked only (single-press Frame limitation, ADR-010).
    pub(super) fn pointer_down_envelope(
        &mut self,
        x: usize,
        y: usize,
        pointer: PointerId,
        device: PointerDevice,
        time_us: u64,
        _modifiers: KeyModifiers,
    ) -> (bool, bool) {
        if !self.is_active() {
            return (false, false);
        }
        let host_now = self.note_host_time(time_us);
        // A duplicate down for a live id restarts that contact
        // (legacy press-at-point callers rely on re-pressing):
        // drop the stale sequence without touching Frame state.
        self.sequences.remove(&pointer);
        if self.sequences.len() >= gesture::MAX_ACTIVE_CONTACTS {
            return (false, false);
        }
        let is_primary = !self.sequences.values().any(|sequence| sequence.is_primary);
        let pressed_button = self.frame.button_at(x, y);
        let has_binding = pressed_button.is_some_and(|id| {
            self.pointer_bindings
                .iter()
                .any(|binding| binding.id() == id)
        });
        let areas_at = self.frame.scroll_areas_at_full(x, y);
        let has_scroll_v = areas_at
            .iter()
            .any(|area| area.direction == crate::core::ScrollDirection::Vertical);
        let has_scroll_h = areas_at
            .iter()
            .any(|area| area.direction == crate::core::ScrollDirection::Horizontal);
        // A fresh primary contact interrupts ballistic/spring/
        // programmatic activity on the areas it lands on (M05.3).
        if is_primary {
            for area in &areas_at {
                if self.scroll_activities.remove(&area.id).is_some() {
                    self.publish_scroll_metrics(area.id);
                }
            }
        }
        let detector_keys = self.frame.detectors_at(x, y);
        let mut participants: Vec<Box<dyn gesture::GestureRecognizer>> = Vec::new();
        if pressed_button.is_some() && has_binding {
            participants.push(Box::new(gesture::AxisDragRecognizer::new()));
        }
        if let Some(id) = pressed_button
            && !has_binding
        {
            participants.push(Box::new(gesture::TapRecognizer::new(id)));
        }
        // Detector participants, innermost detector first (M05.2).
        for key in &detector_keys {
            let Some(registration) = self.detectors.get(key) else {
                continue;
            };
            let kinds = registration.kinds;
            let incarnation = registration.incarnation;
            if kinds.long_press {
                let duration_us = kinds
                    .long_press_duration
                    .map(|duration| duration.as_micros() as u64)
                    .unwrap_or(gesture::DEFAULT_LONG_PRESS_US);
                participants.push(Box::new(gesture::LongPressRecognizer::new(
                    key.clone(),
                    host_now.saturating_add(duration_us),
                    incarnation,
                )));
            }
            if kinds.pan {
                participants.push(Box::new(gesture::PanRecognizer::new(
                    key.clone(),
                    incarnation,
                )));
            }
            if kinds.drag {
                participants.push(Box::new(gesture::DetectorDragRecognizer::new(
                    key.clone(),
                    gesture::DragAxis::Both,
                    incarnation,
                )));
            }
            if kinds.scale || kinds.rotation {
                participants.push(Box::new(gesture::CollectiveProbeRecognizer::new(
                    key.clone(),
                    incarnation,
                )));
            }
            if kinds.tap || kinds.double_tap {
                participants.push(Box::new(gesture::TapRecognizer::for_detector(
                    key.clone(),
                    incarnation,
                )));
            }
        }
        if has_scroll_v {
            participants.push(Box::new(gesture::VerticalScrollRecognizer::new()));
        }
        if has_scroll_h {
            participants.push(Box::new(gesture::HorizontalScrollRecognizer::new()));
        }
        let mut velocity = gesture::VelocityTracker::new();
        velocity.push(host_now, x as f64, y as f64);
        self.sequences.insert(
            pointer,
            gesture::PointerSequence {
                device,
                is_primary,
                start: (x, y),
                last: (x, y),
                arena: gesture::GestureArena::new(participants),
                winner_counted: false,
                detectors: detector_keys,
                velocity,
                scroll_target: None,
                deferred_focus: None,
            },
        );
        // Collective formation (ADR-017): a second pending contact
        // sharing a scale/rotation detector rejects both arenas.
        if !is_primary && let Some((other, detector_key)) = self.find_collective_partner(pointer) {
            let positions = [self.sequences[&other].last, self.sequences[&pointer].last];
            let (span, angle) = gesture::span_and_angle(
                (positions[0].0 as f64, positions[0].1 as f64),
                (positions[1].0 as f64, positions[1].1 as f64),
            );
            let focal = (
                (positions[0].0 as f64 + positions[1].0 as f64) / 2.0,
                (positions[0].1 as f64 + positions[1].1 as f64) / 2.0,
            );
            self.collective = Some(gesture::CollectiveGesture {
                detector: detector_key.clone(),
                incarnation: self
                    .detectors
                    .get(&detector_key)
                    .map(|registration| registration.incarnation)
                    .unwrap_or(0),
                contacts: [other, pointer],
                start_focal: focal,
                last_focal: focal,
                initial_span: span,
                initial_angle: angle,
                last_angle: angle,
                accumulated_rotation: 0.0,
                // Starts fire on the first collective move (ADR-017).
                started: false,
            });
            let mut newly_rejected = 0usize;
            for id in [other, pointer] {
                if let Some(sequence) = self.sequences.get_mut(&id) {
                    newly_rejected += sequence.arena.reject_all();
                }
            }
            self.rejected_gestures += newly_rejected as u64;
            let cancelled = self.cancel_capture_binding(x, y);
            let cleared = self.frame.pointer_cancel();
            let rebuilt = cancelled && self.rebuild_after_click();
            return (cleared || cancelled, rebuilt);
        }
        if !is_primary {
            return (false, false);
        }
        // A finger scrolls from wherever it lands: focusing on the
        // press would open the keyboard on every scroll that starts
        // over a text field. A mouse press focuses at once.
        let defer_focus = device == PointerDevice::Touch && (has_scroll_v || has_scroll_h);
        self.pointer_down_primary(x, y, defer_focus.then_some(pointer))
    }

    fn pointer_down_primary(
        &mut self,
        x: usize,
        y: usize,
        defer_focus: Option<PointerId>,
    ) -> (bool, bool) {
        let changed = self.frame.pointer_down(x, y);
        // Hover snapshot follows the press silently
        // (Phase 07G): no Enter/Leave events fire for a
        // press, but ctx state and the cursor see the
        // pressed control as hovered.
        let pressed_target = self.frame.pressed_button();
        if pressed_target != self.hovered_button {
            self.hovered_button = pressed_target;
            self.hover_since = pressed_target.map(|_| self.now_hint);
            self.hover_tooltip_announced = None;
        }
        self.hover_pos = (x, y);
        let mut render_needed = changed;
        let mut rebuilt = false;
        if let Some(id) = self.frame.pressed_button() {
            // RT-10: coalesce into at most one rebuild per
            // PointerDown. The pointer binding and the
            // pointer→focus association both run first (the
            // association reads the registry of the last
            // applied build, which is where the pressed button
            // came from); a single rebuild afterwards observes
            // both changes.
            let mut needs_rebuild = false;
            if let Some(position) = self
                .pointer_bindings
                .iter()
                .position(|binding| binding.id() == id)
            {
                // Bind capture to the button and key. A key change cancels the
                // gesture instead of transferring it.
                self.capture_session = Some((id, self.pointer_bindings[position].key().clone()));
                if self.invoke_pointer(position, PointerPhase::Down, x, y) {
                    needs_rebuild = true;
                }
            } else {
                self.capture_session = None;
            }
            // Focus the associated destination without consuming its click on
            // release. Run after pointer bindings so a text field can focus and
            // position its cursor together.
            if let Some(destination) = self.focus.destination_for_button(id).cloned()
                && !self.focus.is_focused(&destination.key)
            {
                if let Some(sequence) =
                    defer_focus.and_then(|pointer| self.sequences.get_mut(&pointer))
                {
                    sequence.deferred_focus = Some(destination.key);
                } else if let Ok(true) = self.request_focus(&destination.key) {
                    needs_rebuild = true;
                }
            }
            if needs_rebuild {
                rebuilt = self.rebuild_after_click();
                render_needed = true;
            }
        }
        (render_needed, rebuilt)
    }

    /// Requests the focus a touch left pending. Returns whether
    /// it changed and the rebuild that followed.
    fn apply_deferred_focus(&mut self, key: Option<WidgetKey>) -> (bool, bool) {
        match key.map(|key| self.request_focus(&key)) {
            Some(Ok(true)) => (true, self.rebuild_after_click()),
            _ => (false, false),
        }
    }

    /// Moves a captured control and reports whether the value changed and
    /// required a rebuild.
    pub fn pointer_move(&mut self, x: usize, y: usize) -> bool {
        self.pointer_move_envelope(
            x,
            y,
            PointerId::PRIMARY,
            PointerDevice::Mouse,
            0,
            KeyModifiers::default(),
        )
        .0
    }

    /// Normalized contact movement (M05.1): the sequence arena
    /// arbitrates before any control sees the move. Scroll
    /// acceptance releases capture and applies deltas at the
    /// contact anchor; drag acceptance keeps the captured path.
    pub(super) fn pointer_move_envelope(
        &mut self,
        x: usize,
        y: usize,
        pointer: PointerId,
        device: PointerDevice,
        time_us: u64,
        _modifiers: KeyModifiers,
    ) -> (bool, bool) {
        if !self.is_active() {
            return (false, false);
        }
        let host_now = self.note_host_time(time_us);
        if self
            .collective
            .as_ref()
            .is_some_and(|collective| collective.contains(pointer))
        {
            return self.handle_collective_move(x, y, pointer, device, host_now);
        }
        enum Action {
            ScrollFirst(crate::core::ScrollDirection),
            ScrollDelta((i64, i64)),
            Drag,
            ProvisionalDrag,
            DetectorFire {
                detector: WidgetKey,
                kind: gesture::RecognizerKind,
                first: bool,
                incarnation: u64,
            },
            RejectAll,
            Ignore,
        }
        // Copies needed after the sequence borrow ends.
        let copied: CopiedSequence;
        let action = {
            let Some(sequence) = self.sequences.get_mut(&pointer) else {
                return if pointer == PointerId::PRIMARY {
                    self.pointer_move_captured(x, y)
                } else {
                    (false, false)
                };
            };
            let snapshot = gesture::SequenceSnapshot {
                start: sequence.start,
                current: (x, y),
                last: sequence.last,
                slop_logical_px: self.touch_slop_logical_px,
            };
            let dy = y as i64 - snapshot.last.1 as i64;
            let dx = x as i64 - snapshot.last.0 as i64;
            sequence.velocity.push(host_now, x as f64, y as f64);
            let velocity = sequence.velocity.estimate();
            copied = (sequence.is_primary, sequence.start, sequence.last, velocity);
            let (outcome, newly_rejected) = sequence.arena.on_move(&snapshot);
            sequence.last = (x, y);
            self.rejected_gestures += newly_rejected as u64;
            match outcome {
                gesture::ArenaMove::Claimed(index) => {
                    let first = !sequence.winner_counted;
                    sequence.winner_counted = true;
                    if first {
                        self.accepted_gestures += 1;
                    }
                    match sequence.arena.kind_at(index) {
                        kind @ (gesture::RecognizerKind::VerticalScroll
                        | gesture::RecognizerKind::HorizontalScroll) => {
                            if first {
                                Action::ScrollFirst(
                                    if kind == gesture::RecognizerKind::HorizontalScroll {
                                        crate::core::ScrollDirection::Horizontal
                                    } else {
                                        crate::core::ScrollDirection::Vertical
                                    },
                                )
                            } else {
                                Action::ScrollDelta((dx, dy))
                            }
                        }
                        gesture::RecognizerKind::AxisDrag => Action::Drag,
                        gesture::RecognizerKind::DetectorDrag | gesture::RecognizerKind::Pan => {
                            match sequence.arena.detector_at(index) {
                                Some(detector) => Action::DetectorFire {
                                    detector,
                                    kind: sequence.arena.kind_at(index),
                                    first,
                                    incarnation: sequence.arena.incarnation_at(index),
                                },
                                None => Action::Ignore,
                            }
                        }
                        _ => Action::Ignore,
                    }
                }
                gesture::ArenaMove::RejectedAll => Action::RejectAll,
                gesture::ArenaMove::Pending => {
                    if sequence.arena.has_kind(gesture::RecognizerKind::AxisDrag) {
                        Action::ProvisionalDrag
                    } else {
                        Action::Ignore
                    }
                }
            }
        };
        let (is_primary, start, last_before, velocity) = copied;
        match action {
            Action::ScrollFirst(direction) => {
                if !is_primary {
                    return (false, false);
                }
                let cancelled = self.cancel_capture_binding(start.0, start.1);
                if let Some(sequence) = self.sequences.get_mut(&pointer)
                    && sequence.scroll_target.is_none()
                {
                    sequence.scroll_target = self
                        .frame
                        .scroll_areas_at_full(start.0, start.1)
                        .into_iter()
                        .find(|area| area.direction == direction)
                        .map(|area| area.id);
                }
                let cleared = self.frame.pointer_cancel();
                let rebuilt_click = cancelled && self.rebuild_after_click();
                // KCP.01G follow-up: apply the displacement
                // accumulated up to the claim. Previously the
                // claiming move's delta (and every pending
                // move before it) was discarded, so short or
                // fast drags — and single-move drags entirely —
                // felt dead while multi-step drags lagged the
                // finger by one step. Finger-follow semantics:
                // content tracks the finger from the claim on.
                let acc_dx = x as i64 - start.0 as i64;
                let acc_dy = y as i64 - start.1 as i64;
                let (changed, rebuilt_scroll, first_moved) = if acc_dx != 0 || acc_dy != 0 {
                    self.apply_scroll_at(
                        start.0,
                        start.1,
                        acc_dx.saturating_neg() as f32,
                        acc_dy.saturating_neg() as f32,
                    )
                } else {
                    (false, false, None)
                };
                if let Some(target) = first_moved
                    && let Some(sequence) = self.sequences.get_mut(&pointer)
                    && sequence.scroll_target.is_none()
                {
                    sequence.scroll_target = Some(target);
                }
                (
                    cleared || cancelled || changed,
                    rebuilt_click || rebuilt_scroll,
                )
            }
            Action::ScrollDelta((dx, dy)) => {
                if !is_primary || (dx == 0 && dy == 0) {
                    return (false, false);
                }
                // Finger-follow sign: dragging up (dy < 0) increases
                // the offset, exactly like the pre-arena Android
                // translator's negated delta.
                let (changed, rebuilt, first_moved) = self.apply_scroll_at(
                    start.0,
                    start.1,
                    dx.saturating_neg() as f32,
                    dy.saturating_neg() as f32,
                );
                if let Some(target) = first_moved
                    && let Some(sequence) = self.sequences.get_mut(&pointer)
                    && sequence.scroll_target.is_none()
                {
                    sequence.scroll_target = Some(target);
                }
                (changed, rebuilt)
            }
            Action::Drag | Action::ProvisionalDrag => {
                if !is_primary {
                    return (false, false);
                }
                // The control owns the contact: no scroll can win now.
                let focus = if matches!(action, Action::Drag) {
                    self.sequences
                        .get_mut(&pointer)
                        .and_then(|sequence| sequence.deferred_focus.take())
                } else {
                    None
                };
                let focused = self.apply_deferred_focus(focus);
                let moved = self.pointer_move_captured(x, y);
                (focused.0 || moved.0, focused.1 || moved.1)
            }
            Action::DetectorFire {
                detector,
                kind,
                first,
                incarnation,
            } => {
                if !is_primary {
                    return (false, false);
                }
                let event = self.make_gesture_event(
                    pointer,
                    device,
                    start,
                    (x, y),
                    last_before,
                    velocity,
                    host_now,
                    1.0,
                    0.0,
                    0.0,
                    1,
                );
                let callback_kind = match (kind, first) {
                    (gesture::RecognizerKind::DetectorDrag, true) => GestureCallbackKind::DragStart,
                    (gesture::RecognizerKind::DetectorDrag, false) => {
                        GestureCallbackKind::DragUpdate
                    }
                    (_, true) => GestureCallbackKind::PanStart,
                    (_, false) => GestureCallbackKind::PanUpdate,
                };
                self.fire_gesture_callback_incarnation(
                    &detector,
                    incarnation,
                    callback_kind,
                    &event,
                );
                let (render, rebuilt) = self.after_gesture_callbacks();
                (render, rebuilt)
            }
            Action::RejectAll => {
                let detectors = self
                    .sequences
                    .get(&pointer)
                    .map(|sequence| sequence.detectors.clone())
                    .unwrap_or_default();
                let mut render = false;
                let mut rebuilt = false;
                if is_primary {
                    let cancelled = self.cancel_capture_binding(last_before.0, last_before.1);
                    render = self.frame.pointer_cancel();
                    if cancelled {
                        rebuilt = self.rebuild_after_click();
                    }
                }
                // A failed second tap releases the deferred single tap.
                if is_primary && self.fire_deferred_single_tap_if_matches(&detectors) {
                    let (callback_render, tap_rebuilt) = self.after_gesture_callbacks();
                    return (render || callback_render, rebuilt || tap_rebuilt);
                }
                (render, rebuilt)
            }
            Action::Ignore => (false, false),
        }
    }

    /// Captured-control movement path (pre-arena body): only a
    /// pointer-binding control under capture receives the move.
    fn pointer_move_captured(&mut self, x: usize, y: usize) -> (bool, bool) {
        let Some(id) = self.frame.pressed_button() else {
            return (false, false);
        };
        let Some(position) = self
            .pointer_bindings
            .iter()
            .position(|binding| binding.id() == id)
        else {
            self.capture_session = None;
            return (false, false);
        };
        if let Some((session_id, session_key)) = &self.capture_session
            && *session_id == id
            && self.pointer_bindings[position].key() != session_key
        {
            // The row changed identity during capture. Cancel without calling the
            // replacement binding.
            self.frame.pointer_cancel();
            self.capture_session = None;
            return (true, false);
        }
        if self.invoke_pointer(position, PointerPhase::Move, x, y) {
            let rebuilt = self.rebuild_after_click();
            (true, rebuilt)
        } else {
            (false, false)
        }
    }

    /// Completes the press at `(x, y)`. If the button matches
    /// a local-state binding, mutates that state (without going
    /// through `Application::on_click`); otherwise applies
    /// `Application::on_click`. On an effective change it
    /// rebuilds the root without rendering it. Returns whether
    /// a press was active (the host must repaint). A build
    /// error is kept for `take_build_error` (this API returns
    /// only `bool`).
    pub fn pointer_up(&mut self, x: usize, y: usize) -> bool {
        self.pointer_up_envelope(
            x,
            y,
            PointerId::PRIMARY,
            PointerDevice::Mouse,
            0,
            KeyModifiers::default(),
        )
        .0
    }

    pub(super) fn pointer_up_inner(&mut self, x: usize, y: usize) -> (bool, bool) {
        self.pointer_up_envelope(
            x,
            y,
            PointerId::PRIMARY,
            PointerDevice::Mouse,
            0,
            KeyModifiers::default(),
        )
    }

    /// Normalized contact completion (M05.1): the arena verdict
    /// decides between the tap click path, the captured-control
    /// `Up` path, and silent completion (scroll won). Rejected
    /// participants never dispatch.
    pub(super) fn pointer_up_envelope(
        &mut self,
        x: usize,
        y: usize,
        pointer: PointerId,
        _device: PointerDevice,
        time_us: u64,
        _modifiers: KeyModifiers,
    ) -> (bool, bool) {
        if !self.is_active() {
            return (false, false);
        }
        let host_now = self.note_host_time(time_us);
        let Some(sequence) = self.sequences.remove(&pointer) else {
            return if pointer == PointerId::PRIMARY {
                self.pointer_up_legacy(x, y)
            } else {
                (false, false)
            };
        };
        if self
            .collective
            .as_ref()
            .is_some_and(|collective| collective.contains(pointer))
        {
            return self.end_collective_at(x, y, host_now, false);
        }
        if !sequence.is_primary {
            return (false, false);
        }
        let start = sequence.start;
        let last_before = sequence.last;
        let velocity = sequence.velocity.estimate();
        let device = sequence.device;
        let mut sequence = sequence;
        let deferred_focus = sequence.deferred_focus.take();
        if let Some(index) = sequence.arena.on_up() {
            self.accepted_gestures += 1;
            if let Some(gesture::TapTarget::Detector(detector)) =
                sequence.arena.tap_target_at(index)
            {
                return self.finish_detector_tap(
                    &detector,
                    sequence.arena.incarnation_at(index),
                    pointer,
                    device,
                    start,
                    last_before,
                    (x, y),
                    velocity,
                    host_now,
                );
            }
            let focused = self.apply_deferred_focus(deferred_focus);
            let released = self.pointer_up_legacy(x, y);
            return (focused.0 || released.0, focused.1 || released.1);
        }
        match sequence.arena.winner_kind() {
            Some(
                gesture::RecognizerKind::VerticalScroll | gesture::RecognizerKind::HorizontalScroll,
            ) => {
                self.capture_session = None;
                let was_pressed = self.frame.pressed_button().is_some();
                self.frame.pointer_up(x, y);
                if let Some(target) = sequence.scroll_target {
                    let axis_velocity = match self.frame.scroll_area(target).map(|a| a.direction) {
                        Some(crate::core::ScrollDirection::Horizontal) => -velocity.0,
                        _ => -velocity.1,
                    };
                    let fling_velocity = match self.frame.scroll_area(target).map(|a| a.direction) {
                        Some(crate::core::ScrollDirection::Horizontal) => (axis_velocity, 0.0),
                        _ => (0.0, axis_velocity),
                    };
                    self.start_fling(target, sequence.start, fling_velocity);
                }
                (was_pressed, false)
            }
            Some(gesture::RecognizerKind::AxisDrag) => self.pointer_up_captured(x, y),
            Some(kind @ (gesture::RecognizerKind::DetectorDrag | gesture::RecognizerKind::Pan)) => {
                let winner = sequence.arena.winner().expect("winner kind implies index");
                let detector = sequence.arena.detector_at(winner);
                self.capture_session = None;
                let was_pressed = self.frame.pressed_button().is_some();
                self.frame.pointer_up(x, y);
                if let Some(detector) = detector {
                    let event = self.make_gesture_event(
                        pointer,
                        device,
                        start,
                        (x, y),
                        last_before,
                        velocity,
                        host_now,
                        1.0,
                        0.0,
                        0.0,
                        1,
                    );
                    let callback_kind = if kind == gesture::RecognizerKind::DetectorDrag {
                        GestureCallbackKind::DragEnd
                    } else {
                        GestureCallbackKind::PanEnd
                    };
                    self.fire_gesture_callback_incarnation(
                        &detector,
                        sequence.arena.incarnation_at(winner),
                        callback_kind,
                        &event,
                    );
                }
                let (render, rebuilt) = self.after_gesture_callbacks();
                (was_pressed || render, rebuilt)
            }
            _ => {
                // No recognizer won (e.g. a tap on a pointer-binding
                // control): the captured binding still receives its
                // `Up` so tap-to-commit controls (slider) observe
                // the release (M05.4 §6). Without a capture session
                // this is the plain press-clearing path.
                if self.capture_session.is_some() {
                    let focused = self.apply_deferred_focus(deferred_focus);
                    let released = self.pointer_up_captured(x, y);
                    (focused.0 || released.0, focused.1 || released.1)
                } else {
                    let was_pressed = self.frame.pressed_button().is_some();
                    self.frame.pointer_up(x, y);
                    (was_pressed, false)
                }
            }
        }
    }

    /// Captured-control release path: delivers `Up` to the binding
    /// when the capture session still matches, never a click.
    fn pointer_up_captured(&mut self, x: usize, y: usize) -> (bool, bool) {
        let was_pressed = self.frame.pressed_button().is_some();
        let pressed_before = self.frame.pressed_button();
        let rect_before = self.frame.pressed_area().map(|(_, rect)| rect);
        let _ = self.frame.pointer_up(x, y);
        let Some(pid) = pressed_before else {
            return (was_pressed, false);
        };
        let Some(position) = self
            .pointer_bindings
            .iter()
            .position(|binding| binding.id() == pid)
        else {
            self.capture_session = None;
            return (was_pressed, false);
        };
        let session_matches = match &self.capture_session {
            Some((session_id, session_key)) => {
                *session_id == pid && self.pointer_bindings[position].key() == session_key
            }
            None => true,
        };
        self.capture_session = None;
        if !session_matches {
            return (was_pressed, false);
        }
        let changed = match rect_before {
            Some(rect) => self.invoke_pointer_with_rect(position, PointerPhase::Up, x, y, rect),
            None => false,
        };
        let rebuilt = if changed {
            self.rebuild_after_click()
        } else {
            false
        };
        (was_pressed, rebuilt)
    }

    /// Pre-arena release body, retained for tap acceptance and
    /// sequence-less legacy releases: captured bindings receive
    /// `Up`, otherwise the same-button click path runs.
    fn pointer_up_legacy(&mut self, x: usize, y: usize) -> (bool, bool) {
        if !self.is_active() {
            return (false, false);
        }
        let was_pressed = self.frame.pressed_button().is_some();
        let pressed_before = self.frame.pressed_button();
        let rect_before = self.frame.pressed_area().map(|(_, rect)| rect);
        let clicked = self.frame.pointer_up(x, y);
        if let Some(pid) = pressed_before
            && let Some(position) = self
                .pointer_bindings
                .iter()
                .position(|binding| binding.id() == pid)
        {
            let session_matches = match &self.capture_session {
                Some((session_id, session_key)) => {
                    *session_id == pid && self.pointer_bindings[position].key() == session_key
                }
                None => true,
            };
            self.capture_session = None;
            if !session_matches {
                return (was_pressed, false);
            }
            let changed = match rect_before {
                Some(rect) => self.invoke_pointer_with_rect(position, PointerPhase::Up, x, y, rect),
                None => false,
            };
            let rebuilt = if changed {
                self.rebuild_after_click()
            } else {
                false
            };
            return (was_pressed, rebuilt);
        }
        let mut rebuilt = false;
        if let Some(id) = clicked {
            let (widget_changed, routed_to_app) = self.invoke_click(id);
            if routed_to_app && let Some(command) = self.application.take_focus_command() {
                match self.execute_focus_command(command) {
                    Ok(changed) if changed => {
                        rebuilt = self.rebuild_after_click();
                        return (was_pressed, rebuilt);
                    }
                    Ok(_) => {}
                    Err(error) => self.last_focus_error = Some(error),
                }
            }
            if widget_changed {
                // Immediate rebuilding satisfies the pending rebuild; only paint
                // remains for flush.
                rebuilt = self.rebuild_after_click();
            }
        }
        (was_pressed, rebuilt)
    }

    /// Cancels one contact's sequence (M05.1): pending participants
    /// become `Cancelled`, capture is released for the primary
    /// contact, and no click can result. Returns whether the
    /// primary pressed visual was cleared.
    pub(super) fn pointer_cancel_envelope(&mut self, pointer: PointerId) -> bool {
        let Some(mut sequence) = self.sequences.remove(&pointer) else {
            return if pointer == PointerId::PRIMARY {
                self.capture_session = None;
                self.frame.pointer_cancel()
            } else {
                false
            };
        };
        let cancel_fire = if sequence.is_primary {
            match sequence.arena.winner_kind() {
                Some(
                    kind @ (gesture::RecognizerKind::DetectorDrag | gesture::RecognizerKind::Pan),
                ) => sequence
                    .arena
                    .winner()
                    .and_then(|index| sequence.arena.detector_at(index))
                    .map(|detector| (detector, kind)),
                _ => None,
            }
        } else {
            None
        };
        let cancel_incarnation = sequence
            .arena
            .winner()
            .map(|i| sequence.arena.incarnation_at(i))
            .unwrap_or(0);
        let (cancel_start, cancel_last, cancel_velocity, cancel_device) = (
            sequence.start,
            sequence.last,
            sequence.velocity.estimate(),
            sequence.device,
        );
        sequence.arena.on_cancel();
        self.cancelled_pointer_sequences += 1;
        if let Some((detector, _kind)) = cancel_fire {
            let event = self.make_gesture_event(
                pointer,
                cancel_device,
                cancel_start,
                cancel_last,
                cancel_last,
                cancel_velocity,
                self.host_now_us(self.now_hint),
                1.0,
                0.0,
                0.0,
                1,
            );
            self.fire_gesture_callback_incarnation(
                &detector,
                cancel_incarnation,
                GestureCallbackKind::Cancel,
                &event,
            );
        }
        if self
            .collective
            .as_ref()
            .is_some_and(|collective| collective.contains(pointer))
        {
            let (x, y) = sequence.last;
            let host_now = self.host_now_us(self.now_hint);
            let _ = self.end_collective_at(x, y, host_now, true);
        }
        if sequence.is_primary {
            self.capture_session = None;
            let cleared = self.frame.pointer_cancel();
            // A cancelled second tap releases the deferred single tap.
            let fired = self.fire_deferred_single_tap_if_matches(&sequence.detectors);
            if fired {
                let _ = self.after_gesture_callbacks();
            }
            cleared
        } else {
            false
        }
    }

    /// Cancels every tracked contact (suspension/termination/host
    /// loss): participants resolve as cancelled, capture released.
    pub(super) fn cancel_all_sequences(&mut self) {
        let pointers: Vec<PointerId> = self.sequences.keys().copied().collect();
        for pointer in pointers {
            self.pointer_cancel_envelope(pointer);
        }
    }
}

/// Per-container (position, overscroll) snapshot of the scroll
/// chain at a point, taken around one application to detect
/// exactly which containers moved.
type ScrollChainSnapshot = Vec<(crate::ScrollId, (f32, f32), (f32, f32))>;

impl<A: Application> Runtime<A> {
    /// Applies one vertical scroll delta at a logical point through
    /// the existing innermost-first consumption (GST-04 remainder
    /// chaining) plus the virtual-window repopulation check.
    /// Shared by wheel events and arena scroll acceptance (M05.1).
    /// Build errors stay in `last_build_error` for the caller.
    pub(super) fn apply_scroll_at(
        &mut self,
        x: usize,
        y: usize,
        dx: f32,
        dy: f32,
    ) -> (bool, bool, Option<crate::ScrollId>) {
        // Snapshot the chain at the point so every container whose
        // logical position or overscroll actually changed (the
        // innermost consumer plus any remainder-chained ancestors)
        // publishes fresh metrics to its controller observers below.
        // Drag/wheel application previously never published, leaving
        // observer labels and snapshot-driven bars stale until an
        // unrelated rebuild.
        let chain_before: ScrollChainSnapshot = self
            .frame
            .scroll_areas_at_full(x, y)
            .iter()
            .map(|area| {
                let state = self.frame.scroll_state(area.id);
                (area.id, state.position, state.overscroll)
            })
            .collect();
        let applied = self.frame.scroll_by_at(x, y, dx, dy);
        for (id, position_before, overscroll_before) in chain_before {
            let state = self.frame.scroll_state(id);
            if state.position != position_before || state.overscroll != overscroll_before {
                // A directly applied delta (wheel or drag takeover)
                // interrupts autonomous motion on the containers it
                // actually moved; otherwise a fling would keep
                // applying movement after the user took over.
                self.scroll_activities.remove(&id);
                self.publish_scroll_metrics(id);
            }
        }
        let scrolled_id = applied.first_moved;
        if let Some(id) = scrolled_id {
            self.keyboard_scroll.cancel_motion(id);
            self.scroll_offset_updates += 1;
        }
        let changed = scrolled_id.is_some();
        let mut rebuilt = false;
        if let Some(scroll_id) = scrolled_id
            && self.root.contains_virtual_scroll(scroll_id)
        {
            // Repopulate virtual rows only when scrolling outside the
            // built window. Inside the window the compositor translates
            // content during repaint.
            let new_offset = self
                .frame
                .scroll_offsets_snapshot()
                .get(&scroll_id)
                .copied()
                .unwrap_or(0);
            let window_unchanged = self.virtual_windows.get(&scroll_id).is_some_and(|window| {
                visible_range(
                    new_offset,
                    window.row_height,
                    window.viewport_height,
                    window.overscan,
                    window.item_count,
                ) == (window.first, window.end)
            });
            if !window_unchanged {
                rebuilt = self.rebuild_after_click();
            }
        }
        (changed, rebuilt, scrolled_id)
    }

    /// Current tap/drag movement threshold in logical pixels (M05.1).
    pub fn touch_slop(&self) -> f32 {
        self.touch_slop_logical_px
    }

    /// Sets the tap-versus-drag movement threshold (logical px,
    /// finite and non-negative; invalid values are ignored).
    pub fn set_touch_slop(&mut self, logical_px: f32) {
        if logical_px.is_finite() && logical_px >= 0.0 {
            self.touch_slop_logical_px = logical_px;
        }
    }

    /// Active tracked pointer contacts (M05.1 diagnostics).
    pub fn active_pointer_contacts(&self) -> usize {
        self.sequences.len()
    }

    /// Cumulative accepted recognizer verdicts (M05.1 diagnostics).
    pub fn accepted_gestures(&self) -> u64 {
        self.accepted_gestures
    }

    /// Cumulative rejected recognizer verdicts (M05.1 diagnostics).
    pub fn rejected_gestures(&self) -> u64 {
        self.rejected_gestures
    }

    /// Cumulative cancelled pointer sequences (M05.1 diagnostics).
    pub fn cancelled_pointer_sequences(&self) -> u64 {
        self.cancelled_pointer_sequences
    }
}

impl<A: Application> Runtime<A> {
    /// Anchors the host monotonic clock (M05.2 ADR-016): returns the
    /// unwrapped host time in microseconds for this event. X11-scale
    /// 32-bit millisecond wraparound is unwrapped by the half-range
    /// rule; `time_us = 0` (legacy constructors) never moves the anchor.
    pub(super) fn note_host_time(&mut self, raw_us: u64) -> u64 {
        if raw_us == 0 {
            return self.host_now_us(Instant::now());
        }
        if let Some(last_raw) = self.host_last_raw_us
            && raw_us < last_raw
            && last_raw.saturating_sub(raw_us) > (1u64 << 31) * 1_000
        {
            self.host_wrap_epoch_us = self.host_wrap_epoch_us.saturating_add((1u64 << 32) * 1_000);
        }
        let unwrapped = self.host_wrap_epoch_us.saturating_add(raw_us);
        self.host_last_raw_us = Some(raw_us);
        self.host_anchor = Some((unwrapped, Instant::now()));
        unwrapped
    }

    /// Current host-clock estimate in unwrapped microseconds.
    pub(super) fn host_now_us(&self, now: Instant) -> u64 {
        match self.host_anchor {
            Some((host_at_anchor, anchor_instant)) => host_at_anchor
                .saturating_add(now.saturating_duration_since(anchor_instant).as_micros() as u64),
            None => now.duration_since(self.clock_epoch).as_micros() as u64,
        }
    }

    /// Builds the typed event delivered to gesture callbacks.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn make_gesture_event(
        &self,
        pointer: PointerId,
        device: PointerDevice,
        start: (usize, usize),
        position: (usize, usize),
        last_before: (usize, usize),
        velocity: (f32, f32),
        time_us: u64,
        scale: f32,
        rotation: f32,
        rotation_delta: f32,
        contact_count: usize,
    ) -> GestureEvent {
        GestureEvent {
            pointer,
            device,
            position: (position.0 as f32, position.1 as f32),
            start_position: (start.0 as f32, start.1 as f32),
            delta: (
                position.0 as f32 - last_before.0 as f32,
                position.1 as f32 - last_before.1 as f32,
            ),
            total_displacement: (
                position.0 as f32 - start.0 as f32,
                position.1 as f32 - start.1 as f32,
            ),
            velocity,
            time_us,
            scale,
            rotation,
            rotation_delta,
            contact_count,
        }
    }

    /// Fires one detector callback if its binding is still registered.
    /// Fires only when the detector's current mounting incarnation
    /// matches the gesture's (M05.3 §20): a removed-and-reinserted
    /// detector never inherits an in-flight gesture by key alone.
    /// `u64::MAX` is the legacy no-check sentinel used by plain
    /// fire sites without a participant.
    pub(super) fn fire_gesture_callback_incarnation(
        &mut self,
        detector: &WidgetKey,
        incarnation: u64,
        kind: GestureCallbackKind,
        event: &GestureEvent,
    ) -> bool {
        if incarnation != u64::MAX
            && self
                .detectors
                .get(detector)
                .map(|registration| registration.incarnation)
                != Some(incarnation)
        {
            return false;
        }
        let Some(position) = self
            .gesture_bindings
            .iter()
            .position(|binding| &binding.detector == detector && binding.kind == kind)
        else {
            return false;
        };
        self.gesture_bindings[position].invoke(event)
    }

    /// After firing callbacks: a pending rebuild request runs the
    /// coalesced rebuild exactly like a changed click does.
    pub(super) fn after_gesture_callbacks(&mut self) -> (bool, bool) {
        match self.pending_now() {
            Invalidation::Rebuild => {
                let rebuilt = self.rebuild_after_click();
                (true, rebuilt)
            }
            Invalidation::Paint => (true, false),
            Invalidation::None => (false, false),
        }
    }

    /// Fires a parked single tap when this sequence belonged to its
    /// detector (failed second attempt, ADR-015).
    pub(super) fn fire_deferred_single_tap_if_matches(&mut self, detectors: &[WidgetKey]) -> bool {
        let Some(pending) = &self.pending_double_tap else {
            return false;
        };
        if !detectors.contains(&pending.detector) {
            return false;
        }
        let pending = self.pending_double_tap.take().expect("checked above");
        self.fire_gesture_callback_incarnation(
            &pending.detector,
            pending.incarnation,
            GestureCallbackKind::Tap,
            &pending.event,
        )
    }

    /// Detector-tap release resolution (ADR-015): immediate single
    /// tap, parked first tap, or accepted double tap.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_detector_tap(
        &mut self,
        detector: &WidgetKey,
        incarnation: u64,
        pointer: PointerId,
        device: PointerDevice,
        start: (usize, usize),
        last_before: (usize, usize),
        position: (usize, usize),
        velocity: (f32, f32),
        host_now: u64,
    ) -> (bool, bool) {
        self.capture_session = None;
        self.frame.pointer_up(position.0, position.1);
        let event = self.make_gesture_event(
            pointer,
            device,
            start,
            position,
            last_before,
            velocity,
            host_now,
            1.0,
            0.0,
            0.0,
            1,
        );
        let registration = self.detectors.get(detector).cloned();
        let Some(registration) = registration else {
            return (true, false);
        };
        if registration.kinds.double_tap {
            let slop = self.touch_slop_logical_px.max(0.0) * 2.0;
            let matched = self.pending_double_tap.as_ref().is_some_and(|pending| {
                pending.detector == *detector && host_now <= pending.expires_us && {
                    let dx = position.0 as f32 - pending.position.0 as f32;
                    let dy = position.1 as f32 - pending.position.1 as f32;
                    dx * dx + dy * dy <= slop * slop
                }
            });
            if matched {
                self.pending_double_tap = None;
                self.fire_gesture_callback_incarnation(
                    detector,
                    incarnation,
                    GestureCallbackKind::DoubleTap,
                    &event,
                );
                let (render, rebuilt) = self.after_gesture_callbacks();
                return (true || render, rebuilt);
            }
            if let Some(old) = self.pending_double_tap.take() {
                let old_event = old.event.clone();
                self.fire_gesture_callback_incarnation(
                    detector,
                    incarnation,
                    GestureCallbackKind::Tap,
                    &old_event,
                );
            }
            self.pending_double_tap = Some(gesture::PendingDoubleTap {
                detector: detector.clone(),
                incarnation,
                position,
                expires_us: host_now.saturating_add(self.double_tap_interval_us),
                event,
            });
            let (render, rebuilt) = self.after_gesture_callbacks();
            return (true || render, rebuilt);
        }
        if registration.kinds.tap {
            self.fire_gesture_callback_incarnation(
                detector,
                incarnation,
                GestureCallbackKind::Tap,
                &event,
            );
        }
        let (render, rebuilt) = self.after_gesture_callbacks();
        (true || render, rebuilt)
    }

    /// Collective move (ADR-017): updates member geometry and fires
    /// scale/rotation callbacks. Returns the dispatch outcome.
    pub(super) fn handle_collective_move(
        &mut self,
        x: usize,
        y: usize,
        pointer: PointerId,
        _device: PointerDevice,
        host_now: u64,
    ) -> (bool, bool) {
        // Record the new position and velocity sample for this contact.
        let velocity = {
            let Some(sequence) = self.sequences.get_mut(&pointer) else {
                return (false, false);
            };
            sequence.velocity.push(host_now, x as f64, y as f64);
            sequence.last = (x, y);
            sequence.velocity.estimate()
        };
        let (detector, contacts, collective_incarnation) = match &self.collective {
            Some(collective) => (
                collective.detector.clone(),
                collective.contacts,
                collective.incarnation,
            ),
            None => return (false, false),
        };
        let (a, b) = (
            self.sequences[&contacts[0]].last,
            self.sequences[&contacts[1]].last,
        );
        let (span, angle) =
            gesture::span_and_angle((a.0 as f64, a.1 as f64), (b.0 as f64, b.1 as f64));
        let focal = (
            (a.0 as f64 + b.0 as f64) / 2.0,
            (a.1 as f64 + b.1 as f64) / 2.0,
        );
        let registration = self.detectors.get(&detector).cloned();
        let Some(registration) = registration else {
            self.collective = None;
            return (false, false);
        };
        let primary_device = self.sequences[&contacts[0]].device;
        let (just_started, scale, rotation, rotation_delta, last_focal, start_focal) = {
            let collective = self.collective.as_mut().expect("checked above");
            if !collective.started {
                if span <= 0.0 {
                    return (false, false);
                }
                // Rebase only a degenerate (zero-span) formation; a
                // normal formation keeps its initial geometry so the
                // first update reports true relative scale/rotation.
                if collective.initial_span <= 0.0 {
                    collective.initial_span = span;
                    collective.initial_angle = angle;
                    collective.last_angle = angle;
                    collective.accumulated_rotation = 0.0;
                }
                collective.started = true;
                // Rotation travelled since formation belongs to the
                // start event's accumulated value.
                let first_delta = gesture::wrapped_angle_delta(collective.last_angle, angle);
                collective.last_angle = angle;
                collective.accumulated_rotation += first_delta;
                let start_scale = (span / collective.initial_span) as f32;
                let start_rotation = collective.accumulated_rotation as f32;
                (
                    true,
                    start_scale,
                    start_rotation,
                    0.0f32,
                    collective.last_focal,
                    collective.start_focal,
                )
            } else {
                let delta = gesture::wrapped_angle_delta(collective.last_angle, angle);
                collective.last_angle = angle;
                collective.accumulated_rotation += delta;
                let previous_focal = collective.last_focal;
                collective.last_focal = focal;
                (
                    false,
                    (span / collective.initial_span) as f32,
                    collective.accumulated_rotation as f32,
                    delta as f32,
                    previous_focal,
                    collective.start_focal,
                )
            }
        };
        let event = GestureEvent {
            pointer: contacts[0],
            device: primary_device,
            position: (focal.0 as f32, focal.1 as f32),
            start_position: (start_focal.0 as f32, start_focal.1 as f32),
            delta: (
                focal.0 as f32 - last_focal.0 as f32,
                focal.1 as f32 - last_focal.1 as f32,
            ),
            total_displacement: (
                focal.0 as f32 - start_focal.0 as f32,
                focal.1 as f32 - start_focal.1 as f32,
            ),
            velocity,
            time_us: host_now,
            scale,
            rotation,
            rotation_delta,
            contact_count: 2,
        };
        if just_started {
            if registration.kinds.scale {
                self.fire_gesture_callback_incarnation(
                    &detector,
                    collective_incarnation,
                    GestureCallbackKind::ScaleStart,
                    &event,
                );
            }
            if registration.kinds.rotation {
                self.fire_gesture_callback_incarnation(
                    &detector,
                    collective_incarnation,
                    GestureCallbackKind::RotationStart,
                    &event,
                );
            }
        } else {
            if registration.kinds.scale {
                self.fire_gesture_callback_incarnation(
                    &detector,
                    collective_incarnation,
                    GestureCallbackKind::ScaleUpdate,
                    &event,
                );
            }
            if registration.kinds.rotation {
                self.fire_gesture_callback_incarnation(
                    &detector,
                    collective_incarnation,
                    GestureCallbackKind::RotationUpdate,
                    &event,
                );
            }
        }
        self.after_gesture_callbacks()
    }

    /// Ends the collective gesture (member up or cancel): fires end
    /// callbacks once when started, or the cancel callback instead.
    pub(super) fn end_collective_at(
        &mut self,
        x: usize,
        y: usize,
        host_now: u64,
        cancelled: bool,
    ) -> (bool, bool) {
        let Some(collective) = self.collective.take() else {
            return (false, false);
        };
        if !collective.started {
            return (false, false);
        }
        let detector = collective.detector.clone();
        let registration = self.detectors.get(&detector).cloned();
        let Some(registration) = registration else {
            return (false, false);
        };
        let a = self
            .sequences
            .get(&collective.contacts[0])
            .map(|sequence| sequence.last)
            .unwrap_or((x, y));
        let b = self
            .sequences
            .get(&collective.contacts[1])
            .map(|sequence| sequence.last)
            .unwrap_or((x, y));
        let (span, _angle) =
            gesture::span_and_angle((a.0 as f64, a.1 as f64), (b.0 as f64, b.1 as f64));
        let scale = if collective.initial_span > 0.0 {
            (span / collective.initial_span) as f32
        } else {
            1.0
        };
        let event = GestureEvent {
            pointer: collective.contacts[0],
            device: self
                .sequences
                .get(&collective.contacts[0])
                .map(|sequence| sequence.device)
                .unwrap_or(PointerDevice::Unknown),
            position: (x as f32, y as f32),
            start_position: (
                collective.start_focal.0 as f32,
                collective.start_focal.1 as f32,
            ),
            delta: (0.0, 0.0),
            total_displacement: (
                collective.last_focal.0 as f32 - collective.start_focal.0 as f32,
                collective.last_focal.1 as f32 - collective.start_focal.1 as f32,
            ),
            velocity: (0.0, 0.0),
            time_us: host_now,
            scale,
            rotation: collective.accumulated_rotation as f32,
            rotation_delta: 0.0,
            contact_count: 2,
        };
        if cancelled {
            self.fire_gesture_callback_incarnation(
                &detector,
                collective.incarnation,
                GestureCallbackKind::Cancel,
                &event,
            );
        } else {
            if registration.kinds.scale {
                self.fire_gesture_callback_incarnation(
                    &detector,
                    collective.incarnation,
                    GestureCallbackKind::ScaleEnd,
                    &event,
                );
            }
            if registration.kinds.rotation {
                self.fire_gesture_callback_incarnation(
                    &detector,
                    collective.incarnation,
                    GestureCallbackKind::RotationEnd,
                    &event,
                );
            }
        }
        self.after_gesture_callbacks()
    }

    /// Finds a collective partner for a freshly-down contact:
    /// another pending contact sharing a scale/rotation detector.
    pub(super) fn find_collective_partner(
        &self,
        new_pointer: PointerId,
    ) -> Option<(PointerId, WidgetKey)> {
        let new_sequence = self.sequences.get(&new_pointer)?;
        if new_sequence.arena.winner().is_some() {
            return None;
        }
        for (other_id, other) in &self.sequences {
            if *other_id == new_pointer || other.arena.winner().is_some() {
                continue;
            }
            for key in &new_sequence.detectors {
                if other.detectors.contains(key)
                    && self.detectors.get(key).is_some_and(|registration| {
                        registration.kinds.scale || registration.kinds.rotation
                    })
                {
                    return Some((*other_id, key.clone()));
                }
            }
        }
        None
    }

    /// Nearest gesture deadline wait from `now` (double-tap expiry
    /// and long-press deadlines), for `frame_wait` (ADR-016).
    pub(super) fn next_gesture_deadline_wait(&self, now: Instant) -> Option<Duration> {
        let host_now = self.host_now_us(now);
        let mut nearest: Option<u64> = None;
        if let Some(pending) = &self.pending_double_tap {
            nearest = Some(pending.expires_us);
        }
        for sequence in self.sequences.values() {
            for key in &sequence.detectors {
                if let Some(deadline) = sequence.arena.pending_long_press(key) {
                    nearest = Some(nearest.map_or(deadline, |current| current.min(deadline)));
                }
            }
        }
        let deadline = nearest?;
        Some(Duration::from_micros(deadline.saturating_sub(host_now)))
    }

    /// Fires due gesture deadlines at `tick` (ADR-015/016): expired
    /// double-tap windows release their deferred single tap, and due
    /// long presses claim their arena and fire once.
    pub(super) fn process_gesture_deadlines(&mut self, now: Instant) {
        let host_now = self.host_now_us(now);
        if let Some(pending) = &self.pending_double_tap
            && host_now >= pending.expires_us
        {
            let pending = self.pending_double_tap.take().expect("checked above");
            self.fire_gesture_callback_incarnation(
                &pending.detector,
                pending.incarnation,
                GestureCallbackKind::Tap,
                &pending.event,
            );
        }
        let pointer_ids: Vec<PointerId> = self.sequences.keys().copied().collect();
        for pointer_id in pointer_ids {
            // Copy everything needed, then claim in a second borrow.
            let snapshot = {
                let Some(sequence) = self.sequences.get(&pointer_id) else {
                    continue;
                };
                let (dx, dy) = (
                    sequence.last.0 as i32 - sequence.start.0 as i32,
                    sequence.last.1 as i32 - sequence.start.1 as i32,
                );
                let slop = self.touch_slop_logical_px.max(0.0);
                if (dx.unsigned_abs() as f32) > slop || (dy.unsigned_abs() as f32) > slop {
                    continue;
                }
                let pending = sequence
                    .detectors
                    .iter()
                    .find(|key| {
                        sequence
                            .arena
                            .pending_long_press(key)
                            .is_some_and(|deadline| host_now >= deadline)
                    })
                    .cloned();
                let Some(detector) = pending else {
                    continue;
                };
                (
                    detector,
                    sequence.start,
                    sequence.last,
                    sequence.velocity.estimate(),
                    sequence.device,
                )
            };
            let (detector, start, last, velocity, device) = snapshot;
            let claimed = {
                let Some(sequence) = self.sequences.get_mut(&pointer_id) else {
                    continue;
                };
                let Some((claimed_index, newly_rejected)) =
                    sequence.arena.claim_long_press(&detector)
                else {
                    continue;
                };
                sequence.winner_counted = true;
                let incarnation = sequence.arena.incarnation_at(claimed_index);
                self.accepted_gestures += 1;
                self.rejected_gestures += newly_rejected as u64;
                incarnation
            };
            let event = self.make_gesture_event(
                pointer_id, device, start, last, last, velocity, host_now, 1.0, 0.0, 0.0, 1,
            );
            self.fire_gesture_callback_incarnation(
                &detector,
                claimed,
                GestureCallbackKind::LongPress,
                &event,
            );
        }
    }
}
