//! Accessibility semantics (Phase 07G; moved to `core`
//! in Phase M01, ARQ-03): a platform-independent
//! descriptor attached to `View` nodes, collected by the
//! compositor into a `SemanticsNode` tree with logical
//! bounds, and executed through
//! `Runtime::perform_semantics_action` using the very
//! same interaction paths as pointer/keyboard input.
//!
//! This internal tree is not, by itself, TalkBack or
//! AT-SPI support: host bridges consume it (see the
//! phase docs for the per-platform contract).

use super::view::{ButtonId, ScrollId, WidgetKey};

/// Stable identity of a semantics node within a build,
/// derived deterministically (FNV-1a) from the widget
/// key when present, else from role+label+ordinal, so
/// the same tree shape yields the same ids across
/// rebuilds and processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SemanticsId(pub u64);

fn fnv1a(bytes: impl Iterator<Item = u8>, seed: u64) -> u64 {
    let mut hash = seed;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

/// Computes the base id for a node being collected; the
/// compositor separates repeats with
/// [`SemanticsId::with_ordinal`]. Keyless nodes mix in
/// their parent, so equal labels in different containers
/// never trade identities.
pub(crate) fn semantics_id(
    key: Option<&WidgetKey>,
    role: AccessibilityRole,
    label: Option<&str>,
    parent: Option<SemanticsId>,
) -> SemanticsId {
    let role_tag = role as u64;
    let id = if let Some(key) = key {
        let mut hash = fnv1a(key.scope().bytes(), 0xcbf2_9ce4_8422_2325);
        hash = fnv1a(key.name().bytes(), hash ^ 0x9e37_79b9_7f4a_7c15);
        hash ^= role_tag.wrapping_mul(0x100_0000_01b3);
        SemanticsId(hash)
    } else {
        let mut hash = fnv1a(label.unwrap_or_default().bytes(), 0xcbf2_9ce4_8422_2325);
        hash ^= role_tag.wrapping_mul(0x100_0000_01b3);
        if let Some(parent) = parent {
            hash = fnv1a(parent.0.to_le_bytes().into_iter(), hash);
        }
        SemanticsId(hash)
    };
    id.or_reserved()
}

impl SemanticsId {
    /// Zero is reserved as "no id" for convenience.
    fn or_reserved(self) -> Self {
        if self.0 == 0 { SemanticsId(1) } else { self }
    }

    /// Identity of the `ordinal`-th node sharing this base.
    pub(crate) fn with_ordinal(self, ordinal: usize) -> Self {
        SemanticsId(self.0 ^ (ordinal as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)).or_reserved()
    }

    /// Identity of a scroll container's own node.
    pub(crate) fn for_scroll(id: ScrollId) -> Self {
        SemanticsId(fnv1a(id.0.to_le_bytes().into_iter(), 0x8422_2325_cbf2_9ce4)).or_reserved()
    }
}

/// Semantic role of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessibilityRole {
    Generic,
    Button,
    Text,
    Heading,
    TextField,
    Checkbox,
    Switch,
    Slider,
    List,
    ListItem,
    Image,
    Dialog,
    /// Container of mutually exclusive `Radio` options.
    RadioGroup,
    Radio,
    /// Read-only progress; no value means indeterminate.
    ProgressBar,
    /// Scroll container with content beyond its viewport.
    /// Collected automatically, never declared by widgets.
    ScrollArea,
}

impl AccessibilityRole {
    /// Controls announced as one unit: their text children
    /// are part of the control, not separate stops.
    pub(crate) const fn is_control(self) -> bool {
        matches!(
            self,
            AccessibilityRole::Button
                | AccessibilityRole::TextField
                | AccessibilityRole::Checkbox
                | AccessibilityRole::Switch
                | AccessibilityRole::Slider
                | AccessibilityRole::Radio
                | AccessibilityRole::ProgressBar
        )
    }
}

/// Numeric bounds of a `SemanticsValue::Number`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SemanticsRange {
    pub min: f64,
    pub max: f64,
}

/// How a content change is announced without moving focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SemanticsLive {
    /// Announce when the reader is idle.
    Polite,
    /// Interrupt: errors and other urgent changes.
    Assertive,
}

/// Scroll state of a `ScrollArea` node, in logical px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SemanticsScroll {
    pub id: ScrollId,
    pub position: (f32, f32),
    pub max_offset: (f32, f32),
    pub viewport: (f32, f32),
}

/// Observable value of a node.
#[derive(Debug, Clone, PartialEq)]
pub enum SemanticsValue {
    Text(String),
    Number(f64),
    Bool(bool),
}

/// Supported actions bitset for a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SemanticsActions(pub u32);

impl SemanticsActions {
    pub const ACTIVATE: SemanticsActions = SemanticsActions(1 << 0);
    pub const FOCUS: SemanticsActions = SemanticsActions(1 << 1);
    pub const TOGGLE: SemanticsActions = SemanticsActions(1 << 2);
    pub const SET_VALUE: SemanticsActions = SemanticsActions(1 << 3);
    pub const INCREMENT: SemanticsActions = SemanticsActions(1 << 4);
    pub const DECREMENT: SemanticsActions = SemanticsActions(1 << 5);
    pub const SCROLL_TO: SemanticsActions = SemanticsActions(1 << 6);
    pub const SCROLL_FORWARD: SemanticsActions = SemanticsActions(1 << 7);
    pub const SCROLL_BACKWARD: SemanticsActions = SemanticsActions(1 << 8);

    pub const fn none() -> Self {
        SemanticsActions(0)
    }

    pub const fn union(self, other: SemanticsActions) -> Self {
        SemanticsActions(self.0 | other.0)
    }

    pub const fn contains(self, action: SemanticsActions) -> bool {
        self.0 & action.0 == action.0 && action.0 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Descriptor attached to a `View` (Phase 07G). Widgets
/// set sensible defaults from their builders; custom
/// widgets (including `CustomPaint` content) can attach
/// one with `View::semantics` or their own builders.
/// Nodes without a descriptor are not collected, so
/// decorative content stays out of the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct SemanticsDesc {
    pub role: AccessibilityRole,
    pub label: Option<String>,
    pub description: Option<String>,
    pub value: Option<SemanticsValue>,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub actions: SemanticsActions,
    /// Owning widget identity when the node belongs to a
    /// stateful/focusable widget (focus + value actions).
    pub widget_key: Option<WidgetKey>,
    /// Bounds of a numeric value.
    pub range: Option<SemanticsRange>,
    /// Announces changes of this node (`None`: silent).
    pub live: Option<SemanticsLive>,
    /// Blocks everything outside this subtree.
    pub modal: bool,
}

impl Default for SemanticsDesc {
    fn default() -> Self {
        Self {
            role: AccessibilityRole::Generic,
            label: None,
            description: None,
            value: None,
            enabled: true,
            checked: None,
            selected: None,
            expanded: None,
            actions: SemanticsActions::none(),
            widget_key: None,
            range: None,
            live: None,
            modal: false,
        }
    }
}

impl SemanticsDesc {
    pub fn new(role: AccessibilityRole) -> Self {
        Self {
            role,
            ..Self::default()
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Sets the label only when non-empty (widget label
    /// fields that may be unset).
    pub fn label_opt(mut self, label: String) -> Self {
        if !label.is_empty() {
            self.label = Some(label);
        }
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn value(mut self, value: SemanticsValue) -> Self {
        self.value = Some(value);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn actions(mut self, actions: SemanticsActions) -> Self {
        self.actions = self.actions.union(actions);
        self
    }

    pub fn widget_key(mut self, key: WidgetKey) -> Self {
        self.widget_key = Some(key);
        self
    }

    /// Bounds of a numeric value.
    pub fn range(mut self, min: f64, max: f64) -> Self {
        self.range = Some(SemanticsRange { min, max });
        self
    }

    /// Announces changes of this node to screen readers.
    pub fn live(mut self, live: SemanticsLive) -> Self {
        self.live = Some(live);
        self
    }

    /// Marks this subtree as modal: nodes outside it are
    /// reported as `blocked`.
    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }
}

/// One node of the collected semantics tree (Phase
/// 07G): descriptor data plus the logical bounds and
/// button identity recorded by the compositor.
#[derive(Debug, Clone, PartialEq)]
pub struct SemanticsNode {
    pub id: SemanticsId,
    /// Closest collected ancestor; always earlier in the
    /// tree slice. `None` for top-level nodes.
    pub parent: Option<SemanticsId>,
    pub role: AccessibilityRole,
    /// Declared label or, for controls, dialogs and live
    /// nodes without one, the name read from their content.
    pub label: Option<String>,
    pub description: Option<String>,
    pub value: Option<SemanticsValue>,
    /// `(x, y, width, height)` in logical px.
    pub bounds: (f32, f32, f32, f32),
    /// Part of `bounds` inside every ancestor clip; `None`
    /// when scrolled or clipped out of sight.
    pub visible_bounds: Option<(f32, f32, f32, f32)>,
    pub button_id: Option<ButtonId>,
    pub widget_key: Option<WidgetKey>,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub actions: SemanticsActions,
    pub range: Option<SemanticsRange>,
    pub live: Option<SemanticsLive>,
    pub modal: bool,
    /// Holds logical keyboard focus.
    pub focused: bool,
    /// Outside the topmost modal: bridges must hide it.
    pub blocked: bool,
    /// Already spoken through an ancestor control's label:
    /// bridges must not expose it as a separate stop.
    pub merged: bool,
    /// Scroll state (`ScrollArea` nodes only).
    pub scroll: Option<SemanticsScroll>,
}

/// An accessibility action request (Phase 07G).
#[derive(Debug, Clone, PartialEq)]
pub enum SemanticsAction {
    /// Activate the control (same path as a click).
    Activate,
    /// Move logical focus to the control.
    Focus,
    /// Toggle a toggle control (same path as a click).
    Toggle,
    /// Set the node's value (slider/text field setters).
    SetValue(SemanticsValue),
    Increment,
    Decrement,
    /// Scroll every ancestor container until the node is
    /// visible. `false` when nothing had to move.
    ScrollTo,
    /// Advance a `ScrollArea` by most of its viewport.
    ScrollForward,
    ScrollBackward,
}

impl SemanticsAction {
    pub(crate) const fn flag(&self) -> SemanticsActions {
        match self {
            SemanticsAction::Activate => SemanticsActions::ACTIVATE,
            SemanticsAction::Focus => SemanticsActions::FOCUS,
            SemanticsAction::Toggle => SemanticsActions::TOGGLE,
            SemanticsAction::SetValue(_) => SemanticsActions::SET_VALUE,
            SemanticsAction::Increment => SemanticsActions::INCREMENT,
            SemanticsAction::Decrement => SemanticsActions::DECREMENT,
            SemanticsAction::ScrollTo => SemanticsActions::SCROLL_TO,
            SemanticsAction::ScrollForward => SemanticsActions::SCROLL_FORWARD,
            SemanticsAction::ScrollBackward => SemanticsActions::SCROLL_BACKWARD,
        }
    }
}

/// Value-action call delivered to a widget's registered
/// semantics handler (Phase 07G).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SemanticsActionCall {
    Increment,
    Decrement,
    SetValue(SemanticsValue),
}
