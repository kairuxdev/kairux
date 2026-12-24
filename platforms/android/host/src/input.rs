//! Touch input: pure translation plus, on Android, the
//! `AInputQueue`/`ALooper` bridge.
//!
//! Multi-touch policy (M05.1): every contact is translated with its
//! stable Android pointer id; the runtime arena arbitrates tap vs
//! drag vs scroll. The host no longer decides slop, synthesizes
//! scrolls, or bypasses captured controls.

#[cfg(target_os = "android")]
use std::ffi::{c_int, c_void};

#[cfg(target_os = "android")]
use std::panic::AssertUnwindSafe;

use kairux::runtime::{
    Event, KeyChord, KeyCode, KeyModifiers, PointerButton, PointerDevice, PointerId,
};

use super::activity::HostState;
use super::ffi::*;

pub(super) const INPUT_IDENT: i32 = 1001;

pub(super) fn physical_to_logical(value: f32, density: f32) -> usize {
    if !value.is_finite() || value < 0.0 || !density.is_finite() || density <= 0.0 {
        return usize::MAX;
    }
    (value / density).floor() as usize
}

/// Physical coordinate within the content rectangle:
/// subtracts the offset and returns NaN outside it (the translator
/// later converts it into the logical no-hit sentinel).
pub(super) fn content_offset(physical: f32, offset: i32) -> f32 {
    if physical.is_finite() && physical >= offset as f32 {
        physical - offset as f32
    } else {
        f32::NAN
    }
}

/// Maximum simultaneously tracked contacts (host translation bound;
/// the runtime arena applies its own active-contact cap).
pub(super) const MAX_TRACKED_CONTACTS: usize = 10;

/// Pure per-contact translation state (M05.1): remembers which
/// Android pointer ids are down and where each started. All gesture
/// decisions (slop, arbitration, scroll synthesis) live in the
/// runtime arena; this type only tracks contact identity.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TouchTranslator {
    /// (Android pointer id, start x, start y) in physical content px.
    contacts: Vec<(i32, f32, f32)>,
}

impl TouchTranslator {
    pub(super) fn new() -> Self {
        Self {
            contacts: Vec::new(),
        }
    }

    /// First tracked contact (the primary), if any. Test-only
    /// observation point: production translation is per-contact
    /// by stable id and never needs the first contact.
    #[cfg(test)]
    pub(super) fn active_pointer(&self) -> Option<i32> {
        self.contacts.first().map(|(id, _, _)| *id)
    }

    pub(super) fn tracked(&self, pointer_id: i32) -> bool {
        self.contacts.iter().any(|(id, _, _)| *id == pointer_id)
    }

    /// Discards all contacts without emitting (suspension/window
    /// loss): the caller already cancelled in the runtime.
    pub(super) fn reset(&mut self) {
        self.contacts.clear();
    }

    /// Tracks a new contact (or restarts an existing id's start).
    /// Returns false when the tracking cap is reached.
    pub(super) fn on_down(&mut self, pointer_id: i32, x: f32, y: f32) -> bool {
        if let Some(contact) = self
            .contacts
            .iter_mut()
            .find(|(id, _, _)| *id == pointer_id)
        {
            contact.1 = x;
            contact.2 = y;
            return true;
        }
        if self.contacts.len() >= MAX_TRACKED_CONTACTS {
            return false;
        }
        self.contacts.push((pointer_id, x, y));
        true
    }

    /// Whether moves for this id should be translated.
    pub(super) fn on_move(&self, pointer_id: i32) -> bool {
        self.tracked(pointer_id)
    }

    /// Ends one contact. Returns whether it was tracked.
    pub(super) fn on_up(&mut self, pointer_id: i32) -> bool {
        let before = self.contacts.len();
        self.contacts.retain(|(id, _, _)| *id != pointer_id);
        self.contacts.len() != before
    }

    /// Ends every contact (ACTION_CANCEL): returns their ids.
    pub(super) fn on_cancel_all(&mut self) -> Vec<i32> {
        self.contacts.drain(..).map(|(id, _, _)| id).collect()
    }
}

/// Maps an Android tool type to the normalized device kind.
fn tool_device(tool: i32) -> PointerDevice {
    match tool {
        AMOTION_TOOL_TYPE_STYLUS | AMOTION_TOOL_TYPE_ERASER => PointerDevice::Pen,
        AMOTION_TOOL_TYPE_MOUSE => PointerDevice::Mouse,
        AMOTION_TOOL_TYPE_FINGER => PointerDevice::Touch,
        _ => PointerDevice::Unknown,
    }
}

/// Stable Android pointer id -> runtime identity. Negative ids are
/// not produced by Android; clamp defensively to the primary id.
/// Pointer index packed into the action bits (shift 8). The
/// `AMotionEvent_getActionIndex` symbol is not exported by this
/// Android version's libandroid, so extract it directly.
fn action_index(action: i32) -> usize {
    ((action >> 8) & 0xff) as usize
}

fn to_pointer_id(pointer_id: i32) -> PointerId {
    PointerId(u32::try_from(pointer_id).unwrap_or(0))
}

/// Event monotonic timestamp (uptimeMillis) in microseconds.
fn motion_time_us(event: *mut c_void) -> u64 {
    // SAFETY: event is valid until finishEvent (caller contract).
    let ms = unsafe { AMotionEvent_getEventTime(event) };
    if ms <= 0 {
        0
    } else {
        (ms as u64).saturating_mul(1_000)
    }
}

/// Android meta-state bits -> logical modifiers (shared with keys).
fn meta_modifiers(meta: i32) -> KeyModifiers {
    KeyModifiers {
        shift: meta & 0x01 != 0,
        alt: meta & 0x02 != 0,
        control: meta & 0x1000 != 0,
        meta: meta & 0x10000 != 0,
        alt_gr: meta & 0x20 != 0,
    }
}

#[cfg(target_os = "android")]
pub(super) fn attach_input_queue<A: kairux::app::Application>(state: &mut HostState<A>) {
    if state.input_queue.is_null() {
        return;
    }
    // SAFETY: looper of the current thread (glue); the callback receives
    // this same HostState as data, alive until onDestroy.
    let looper = unsafe { ALooper_forThread() };
    if looper.is_null() {
        super::ffi::log_info("sin ALooper en el hilo de la actividad");
        return;
    }
    // SAFETY: queue/looper valid during the creation callback.
    unsafe {
        AInputQueue_attachLooper(
            state.input_queue,
            looper,
            INPUT_IDENT,
            input_callback::<A>,
            state as *mut HostState<A> as *mut c_void,
        );
    }
}

#[cfg(not(target_os = "android"))]
pub(super) fn attach_input_queue<A: kairux::app::Application>(_state: &mut HostState<A>) {}

#[cfg(target_os = "android")]
pub(super) fn detach_input_queue<A: kairux::app::Application>(state: &mut HostState<A>) {
    if !state.input_queue.is_null() {
        // SAFETY: the queue stays alive until this callback returns.
        unsafe { AInputQueue_detachLooper(state.input_queue) };
        state.input_queue = std::ptr::null_mut();
    }
}

#[cfg(not(target_os = "android"))]
pub(super) fn detach_input_queue<A: kairux::app::Application>(_state: &mut HostState<A>) {}

/// Looper callback for the input queue: drains the queue
/// until exhausted and finishes each event exactly once.
#[cfg(target_os = "android")]
unsafe extern "C" fn input_callback<A: kairux::app::Application>(
    _fd: c_int,
    _events: c_int,
    data: *mut c_void,
) -> c_int {
    if data.is_null() {
        return 0;
    }
    // SAFETY: data is the HostState registered in attachLooper,
    // alive until onDestroy (same thread, no concurrent callbacks).
    let state = unsafe { &mut *(data as *mut HostState<A>) };
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| process_input_queue(state)));
    1
}

#[cfg(target_os = "android")]
fn process_input_queue<A: kairux::app::Application>(state: &mut HostState<A>) {
    let queue = state.input_queue;
    if queue.is_null() {
        return;
    }
    let mut aggregated: Option<kairux::runtime::EventOutcome> = None;
    loop {
        // Header contract: hasEvents 1 = events present, 0 = none
        // present, negative = error. Respect the queue state.
        // SAFETY: queue is the one delivered in onInputQueueCreated and
        // not yet destroyed (this callback runs on its thread).
        if unsafe { AInputQueue_hasEvents(queue) } <= 0 {
            break;
        }
        let mut event: *mut c_void = std::ptr::null_mut();
        // SAFETY: likewise; out_event points to local storage.
        let rc = unsafe { AInputQueue_getEvent(queue, &mut event) };
        // Contract: negative return = no events or error (no
        // event to process or finish). In this NDK a
        // delivered event can arrive with rc == 0 and a non-null
        // pointer: success requires rc >= 0 AND a non-null pointer. Without
        // finishing it the dispatcher waits and an ANR ensues.
        if rc < 0 || event.is_null() {
            break;
        }
        let (handled, outcome) = process_one(state, event);
        // SAFETY: every obtained event is finished exactly once.
        unsafe { AInputQueue_finishEvent(queue, event, handled as c_int) };
        if let Some(outcome) = outcome {
            let slot = aggregated.get_or_insert_with(Default::default);
            slot.render_needed |= outcome.render_needed;
            slot.rebuilt |= outcome.rebuilt;
        }
    }
    // A single render per drain (aggregate already applied), plus
    // the tick that discovers temporal work that an
    // event may have started (e.g. a click
    // animation): `after_outcome` combines both and re-arms.
    if let Some(outcome) = aggregated {
        state.after_outcome(outcome);
    }
}

/// Android keycode -> character for hardware keyboards
/// (the NDK has no UnicodeChar query; KEYCODE_A..Z are
/// contiguous 29..54, digits 7..16, punctuation fixed).
fn android_key_char(key_code: i32, shift: bool) -> Option<char> {
    let ch = match key_code {
        29..=54 => {
            let lower = (b'a' + (key_code - 29) as u8) as char;
            if shift {
                lower.to_ascii_uppercase()
            } else {
                lower
            }
        }
        7..=16 => match key_code - 7 {
            0 => '0',
            1 => '1',
            2 => '2',
            3 => '3',
            4 => '4',
            5 => '5',
            6 => '6',
            7 => '7',
            8 => '8',
            _ => '9',
        },
        55 => ',',
        56 => '.',
        69 => '-',
        70 => '=',
        71 => '[',
        72 => ']',
        73 => '\\',
        74 => ';',
        75 => '\'',
        76 => '/',
        68 => '`',
        144..=153 => (b'0' + (key_code - 144) as u8) as char,
        _ => return None,
    };
    Some(ch)
}

/// Hardware-keyboard translation (Phase 07G): Android
/// keycodes + meta state become a typed `Event::Key`;
/// the Runtime resolves shortcuts, focus traversal,
/// editing and activation. Only ACTION_DOWN is consumed;
/// unmapped keys fall through to the framework.
#[cfg(target_os = "android")]
fn process_key_event<A: kairux::app::Application>(
    state: &mut HostState<A>,
    event: *mut c_void,
) -> (bool, Option<kairux::runtime::EventOutcome>) {
    // SAFETY: the event is valid until finishEvent (above).
    if unsafe { AKeyEvent_getAction(event) } != AKEY_EVENT_ACTION_DOWN {
        return (false, None);
    }
    let key_code = unsafe { AKeyEvent_getKeyCode(event) };
    let meta = unsafe { AKeyEvent_getMetaState(event) };
    let modifiers = meta_modifiers(meta);
    let code = match key_code {
        61 => KeyCode::Tab,
        111 => KeyCode::Escape,
        66 | 160 | 23 => KeyCode::Enter,
        62 => KeyCode::Space,
        67 => KeyCode::Backspace,
        112 => KeyCode::Delete,
        21 => KeyCode::ArrowLeft,
        22 => KeyCode::ArrowRight,
        19 => KeyCode::ArrowUp,
        20 => KeyCode::ArrowDown,
        122 => KeyCode::Home,
        123 => KeyCode::End,
        92 => KeyCode::PageUp,
        93 => KeyCode::PageDown,
        131..=142 => KeyCode::F((key_code - 130) as u8),
        _ => match android_key_char(key_code, meta & 0x01 != 0) {
            Some(c) => KeyCode::Char(c),
            None => return (false, None),
        },
    };
    // KCP.01G: input before the first valid surface (runtime
    // still deferred) is consumed and dropped, never
    // dispatched into a nonexistent Runtime.
    let Some(runtime) = &mut state.runtime else {
        return (true, None);
    };
    let outcome = match runtime.dispatch(Event::Key {
        chord: KeyChord { code, modifiers },
    }) {
        Ok(outcome) => Some(outcome),
        Err(error) => {
            super::ffi::log_info(&format!("dispatch Key falló: {error}"));
            None
        }
    };
    (true, outcome)
}

#[cfg(target_os = "android")]
fn process_one<A: kairux::app::Application>(
    state: &mut HostState<A>,
    event: *mut c_void,
) -> (bool, Option<kairux::runtime::EventOutcome>) {
    // SAFETY: the event is valid until finishEvent (above).
    let event_type = unsafe { AInputEvent_getType(event) };
    if event_type == AINPUT_EVENT_TYPE_KEY {
        return process_key_event(state, event);
    }
    if event_type != AINPUT_EVENT_TYPE_MOTION {
        return (false, None);
    }
    let action = unsafe { AMotionEvent_getAction(event) };
    let masked = action & AMOTION_ACTION_MASK;
    let count = unsafe { AMotionEvent_getPointerCount(event) };
    if count == 0 {
        return (false, None);
    }
    let (left, top, right, bottom) = match &state.window {
        Some(window) => state.effective_rect(window.width(), window.height()),
        None => state.content_rect.map(|(rect, _)| rect).unwrap_or((0, 0, i32::MAX, i32::MAX)),
    };
    let in_bounds = |value: f32, min: i32, max: i32| {
        value.is_finite() && value >= min as f32 && value < max as f32
    };
    let time_us = motion_time_us(event);
    let modifiers = meta_modifiers(unsafe { AMotionEvent_getMetaState(event) });
    let dispatch = |state: &mut HostState<A>, event: Event| {
        // KCP.01G: pre-surface input (runtime deferred) is
        // consumed and dropped, never dispatched blindly.
        let Some(runtime) = &mut state.runtime else {
            return None;
        };
        match runtime.dispatch(event) {
            Ok(outcome) => Some(outcome),
            Err(error) => {
                super::ffi::log_info(&format!("touch dispatch failed: {error}"));
                None
            }
        }
    };
    // Hover-capable pointers (mouse/stylus, Phase 07G): ENTER/MOVE
    // track the hover target; EXIT clears it. Finger motion never
    // arrives as hover unless an accessibility service explores
    // by touch. The action index is 0 for hover events.
    let hover = matches!(
        masked,
        AMOTION_ACTION_HOVER_ENTER | AMOTION_ACTION_HOVER_MOVE | AMOTION_ACTION_HOVER_EXIT
    );
    if hover && state.preferences.touch_exploration {
        let (x, y) = if masked == AMOTION_ACTION_HOVER_EXIT {
            (-1.0, -1.0)
        } else {
            unsafe { (AMotionEvent_getX(event, 0), AMotionEvent_getY(event, 0)) }
        };
        state.notify_explore(x, y);
        return (true, None);
    }
    if masked == AMOTION_ACTION_HOVER_ENTER || masked == AMOTION_ACTION_HOVER_MOVE {
        let (cx, cy) = content_xy(event, 0, left, top, right, bottom, &in_bounds);
        let device = tool_device(unsafe { AMotionEvent_getToolType(event, 0) });
        let outcome = dispatch(
            state,
            Event::Hover {
                x: physical_to_logical(cx, state.density),
                y: physical_to_logical(cy, state.density),
                device,
                pointer: to_pointer_id(unsafe { AMotionEvent_getPointerId(event, 0) }),
                time_us,
            },
        );
        return (true, outcome);
    }
    if masked == AMOTION_ACTION_HOVER_EXIT {
        let device = tool_device(unsafe { AMotionEvent_getToolType(event, 0) });
        let outcome = dispatch(
            state,
            Event::PointerLeave {
                device,
                pointer: to_pointer_id(unsafe { AMotionEvent_getPointerId(event, 0) }),
                time_us,
            },
        );
        return (true, outcome);
    }
    if masked == AMOTION_ACTION_SCROLL {
        // Mouse wheel (M05.3): axis values pass through as logical
        // px steps (rounded); no precision is invented beyond what
        // the platform reports for this pointer.
        let (cx, cy) = content_xy(event, 0, left, top, right, bottom, &in_bounds);
        if cx.is_nan() || cy.is_nan() {
            return (false, None);
        }
        let vertical = unsafe { AMotionEvent_getAxisValue(event, AMOTION_AXIS_VSCROLL, 0) };
        let horizontal = unsafe { AMotionEvent_getAxisValue(event, AMOTION_AXIS_HSCROLL, 0) };
        let outcome = dispatch(
            state,
            Event::Scroll {
                x: physical_to_logical(cx, state.density),
                y: physical_to_logical(cy, state.density),
                delta: vertical.round() as isize,
                horizontal_delta: horizontal.round() as isize,
            },
        );
        return (true, outcome);
    }
    match masked {
        AMOTION_ACTION_DOWN | AMOTION_ACTION_POINTER_DOWN => {
            let index = action_index(action);
            if index >= count {
                return (false, None);
            }
            let (cx, cy) = content_xy(event, index, left, top, right, bottom, &in_bounds);
            // A press starting outside the content never enters
            // tracking: no later up can become a click.
            if cx.is_nan() || cy.is_nan() {
                return (false, None);
            }
            let pointer_id = unsafe { AMotionEvent_getPointerId(event, index) };
            if !state.touch.on_down(pointer_id, cx, cy) {
                return (false, None);
            }
            let outcome = dispatch(
                state,
                Event::PointerDown {
                    button: PointerButton::Primary,
                    x: physical_to_logical(cx, state.density),
                    y: physical_to_logical(cy, state.density),
                    pointer: to_pointer_id(pointer_id),
                    device: tool_device(unsafe { AMotionEvent_getToolType(event, index) }),
                    time_us,
                    modifiers,
                },
            );
            (true, outcome)
        }
        AMOTION_ACTION_MOVE => {
            let mut handled = false;
            let mut combined: Option<kairux::runtime::EventOutcome> = None;
            for index in 0..count {
                let pointer_id = unsafe { AMotionEvent_getPointerId(event, index) };
                if !state.touch.on_move(pointer_id) {
                    continue;
                }
                let (cx, cy) = content_xy(event, index, left, top, right, bottom, &in_bounds);
                let outcome = dispatch(
                    state,
                    Event::PointerMove {
                        button: PointerButton::Primary,
                        x: physical_to_logical(cx, state.density),
                        y: physical_to_logical(cy, state.density),
                        pointer: to_pointer_id(pointer_id),
                        device: tool_device(unsafe { AMotionEvent_getToolType(event, index) }),
                        time_us,
                        modifiers,
                    },
                );
                handled = true;
                combine(&mut combined, outcome);
            }
            (handled, combined)
        }
        AMOTION_ACTION_UP | AMOTION_ACTION_POINTER_UP => {
            let index = action_index(action);
            if index >= count {
                return (false, None);
            }
            let pointer_id = unsafe { AMotionEvent_getPointerId(event, index) };
            if !state.touch.on_up(pointer_id) {
                return (false, None);
            }
            let (cx, cy) = content_xy(event, index, left, top, right, bottom, &in_bounds);
            let outcome = dispatch(
                state,
                Event::PointerUp {
                    button: PointerButton::Primary,
                    x: physical_to_logical(cx, state.density),
                    y: physical_to_logical(cy, state.density),
                    pointer: to_pointer_id(pointer_id),
                    device: tool_device(unsafe { AMotionEvent_getToolType(event, index) }),
                    time_us,
                    modifiers,
                },
            );
            (true, outcome)
        }
        AMOTION_ACTION_CANCEL => {
            let ids = state.touch.on_cancel_all();
            if ids.is_empty() {
                return (false, None);
            }
            let mut combined: Option<kairux::runtime::EventOutcome> = None;
            for pointer_id in ids {
                let outcome = dispatch(
                    state,
                    Event::PointerCancel {
                        pointer: to_pointer_id(pointer_id),
                        time_us,
                    },
                );
                combine(&mut combined, outcome);
            }
            (true, combined)
        }
        _ => (false, None),
    }
}

/// Physical content coordinates for one pointer index; NaN outside
/// the effective content rect (translated onward as the sentinel).
fn content_xy(
    event: *mut c_void,
    index: usize,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    in_bounds: &dyn Fn(f32, i32, i32) -> bool,
) -> (f32, f32) {
    // SAFETY: index is within pointer_count of this event.
    let x = unsafe { AMotionEvent_getX(event, index) };
    let y = unsafe { AMotionEvent_getY(event, index) };
    let cx = if in_bounds(x, left, right) {
        content_offset(x, left)
    } else {
        f32::NAN
    };
    let cy = if in_bounds(y, top, bottom) {
        content_offset(y, top)
    } else {
        f32::NAN
    };
    (cx, cy)
}

fn combine(
    slot: &mut Option<kairux::runtime::EventOutcome>,
    outcome: Option<kairux::runtime::EventOutcome>,
) {
    if let Some(outcome) = outcome {
        let entry = slot.get_or_insert_with(Default::default);
        entry.render_needed |= outcome.render_needed;
        entry.rebuilt |= outcome.rebuilt;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_to_logical_converts_and_rejects_invalid() {
        assert_eq!(physical_to_logical(1080.0, 2.75), 392);
        assert_eq!(physical_to_logical(0.0, 2.75), 0);
        assert_eq!(physical_to_logical(-1.0, 2.75), usize::MAX);
        assert_eq!(physical_to_logical(f32::NAN, 2.75), usize::MAX);
        assert_eq!(physical_to_logical(f32::INFINITY, 2.75), usize::MAX);
        assert_eq!(physical_to_logical(100.0, 0.0), usize::MAX);
        assert_eq!(physical_to_logical(100.0, f32::NAN), usize::MAX);
    }

    #[test]
    fn content_offset_applies_offset_and_rejects_outside() {
        assert_eq!(content_offset(110.0, 100), 10.0);
        assert!(content_offset(99.0, 100).is_nan());
        assert!(content_offset(f32::NAN, 0).is_nan());
        assert!(content_offset(f32::INFINITY, 0).is_nan());
    }

    #[test]
    fn contacts_are_tracked_independently_by_stable_id() {
        let mut touch = TouchTranslator::new();
        assert!(touch.on_down(7, 110.0, 55.0));
        assert_eq!(touch.active_pointer(), Some(7));
        // A second simultaneous contact tracks beside the primary.
        assert!(touch.on_down(9, 200.0, 60.0));
        assert_eq!(
            touch.active_pointer(),
            Some(7),
            "first contact stays primary"
        );
        assert!(touch.on_move(9));
        assert!(touch.on_move(7));
        assert!(!touch.on_move(3), "untracked ids are not translated");
        // Ending the secondary contact leaves the primary untouched.
        assert!(touch.on_up(9));
        assert_eq!(touch.active_pointer(), Some(7));
        assert!(!touch.on_up(9), "already-ended contact is not tracked");
        assert!(touch.on_up(7));
        assert_eq!(touch.active_pointer(), None);
    }

    #[test]
    fn tracking_cap_and_cancel_all() {
        let mut touch = TouchTranslator::new();
        for id in 0..MAX_TRACKED_CONTACTS {
            assert!(touch.on_down(id as i32, 0.0, 0.0));
        }
        assert!(!touch.on_down(99, 0.0, 0.0), "cap reached");
        let cancelled = touch.on_cancel_all();
        assert_eq!(cancelled.len(), MAX_TRACKED_CONTACTS);
        assert_eq!(touch.active_pointer(), None);
        assert!(touch.on_cancel_all().is_empty());
    }

    #[test]
    fn reset_discards_contacts_without_up() {
        let mut touch = TouchTranslator::new();
        assert!(touch.on_down(3, 100.0, 100.0));
        assert_eq!(touch.active_pointer(), Some(3));
        touch.reset();
        assert_eq!(touch.active_pointer(), None);
        assert!(!touch.on_up(3), "a post-suspension up must not revive");
        assert!(!touch.on_move(3));
    }

    #[test]
    fn duplicate_down_restarts_the_same_contact() {
        let mut touch = TouchTranslator::new();
        assert!(touch.on_down(4, 10.0, 10.0));
        assert!(touch.on_down(4, 20.0, 20.0));
        assert_eq!(touch.contacts.len(), 1);
        assert_eq!(touch.active_pointer(), Some(4));
    }
}
