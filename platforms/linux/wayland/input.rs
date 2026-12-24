//! Keyboard translation through a runtime-loaded
//! `libxkbcommon`: the compositor sends the active layout and
//! this module turns key codes into the same key actions as
//! the X11 host, dead keys and Compose included.

use std::ffi::{CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use super::super::keyboard::{KeyAction, Modifiers, classify};
use super::sys::Library;
use crate::runtime::KeyModifiers;

type Raw = *mut c_void;

#[derive(Clone, Copy)]
struct Xkb {
    context_new: unsafe extern "C" fn(c_int) -> Raw,
    context_unref: unsafe extern "C" fn(Raw),
    keymap_new: unsafe extern "C" fn(Raw, *const c_char, c_int, c_int) -> Raw,
    keymap_unref: unsafe extern "C" fn(Raw),
    key_repeats: unsafe extern "C" fn(Raw, u32) -> c_int,
    state_new: unsafe extern "C" fn(Raw) -> Raw,
    state_unref: unsafe extern "C" fn(Raw),
    update_mask: unsafe extern "C" fn(Raw, u32, u32, u32, u32, u32, u32) -> c_int,
    get_sym: unsafe extern "C" fn(Raw, u32) -> u32,
    get_utf8: unsafe extern "C" fn(Raw, u32, *mut c_char, usize) -> c_int,
    mod_active: unsafe extern "C" fn(Raw, *const c_char, c_int) -> c_int,
    table_new: unsafe extern "C" fn(Raw, *const c_char, c_int) -> Raw,
    table_unref: unsafe extern "C" fn(Raw),
    compose_new: unsafe extern "C" fn(Raw, c_int) -> Raw,
    compose_unref: unsafe extern "C" fn(Raw),
    compose_feed: unsafe extern "C" fn(Raw, u32) -> c_int,
    compose_status: unsafe extern "C" fn(Raw) -> c_int,
    compose_utf8: unsafe extern "C" fn(Raw, *mut c_char, usize) -> c_int,
    compose_sym: unsafe extern "C" fn(Raw) -> u32,
    compose_reset: unsafe extern "C" fn(Raw),
}

const KEYMAP_FORMAT_TEXT_V1: c_int = 1;
const STATE_MODS_EFFECTIVE: c_int = 1 << 3;
const COMPOSE_COMPOSING: c_int = 1;
const COMPOSE_COMPOSED: c_int = 2;
const COMPOSE_CANCELLED: c_int = 3;
/// Wayland key codes are evdev codes; XKB adds this offset.
const EVDEV_OFFSET: u32 = 8;
const MAX_KEYMAP_BYTES: u32 = 4 << 20;

/// A held key waiting for its next repetition.
struct Repeat {
    key: u32,
    next: Instant,
}

pub(super) struct Keyboard {
    xkb: Xkb,
    context: Raw,
    keymap: Raw,
    state: Raw,
    compose_table: Raw,
    compose: Raw,
    delay: Duration,
    /// `None` when the user disabled repetition.
    interval: Option<Duration>,
    repeat: Option<Repeat>,
}

impl Keyboard {
    pub(super) fn new() -> Option<Self> {
        let library = Library::open(c"libxkbcommon.so.0")?;
        // SAFETY: signatures from xkbcommon.h and
        // xkbcommon-compose.h.
        let xkb = unsafe {
            Xkb {
                context_new: library.function(c"xkb_context_new")?,
                context_unref: library.function(c"xkb_context_unref")?,
                keymap_new: library.function(c"xkb_keymap_new_from_string")?,
                keymap_unref: library.function(c"xkb_keymap_unref")?,
                key_repeats: library.function(c"xkb_keymap_key_repeats")?,
                state_new: library.function(c"xkb_state_new")?,
                state_unref: library.function(c"xkb_state_unref")?,
                update_mask: library.function(c"xkb_state_update_mask")?,
                get_sym: library.function(c"xkb_state_key_get_one_sym")?,
                get_utf8: library.function(c"xkb_state_key_get_utf8")?,
                mod_active: library.function(c"xkb_state_mod_name_is_active")?,
                table_new: library.function(c"xkb_compose_table_new_from_locale")?,
                table_unref: library.function(c"xkb_compose_table_unref")?,
                compose_new: library.function(c"xkb_compose_state_new")?,
                compose_unref: library.function(c"xkb_compose_state_unref")?,
                compose_feed: library.function(c"xkb_compose_state_feed")?,
                compose_status: library.function(c"xkb_compose_state_get_status")?,
                compose_utf8: library.function(c"xkb_compose_state_get_utf8")?,
                compose_sym: library.function(c"xkb_compose_state_get_one_sym")?,
                compose_reset: library.function(c"xkb_compose_state_reset")?,
            }
        };
        // SAFETY: plain constructors; null results are handled.
        let context = unsafe { (xkb.context_new)(0) };
        if context.is_null() {
            return None;
        }
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
            .and_then(|value| CString::new(value).ok())
            .unwrap_or_else(|| c"C".to_owned());
        let (compose_table, compose) = unsafe {
            let table = (xkb.table_new)(context, locale.as_ptr(), 0);
            let state = if table.is_null() {
                table
            } else {
                (xkb.compose_new)(table, 0)
            };
            (table, state)
        };
        Some(Self {
            xkb,
            context,
            keymap: std::ptr::null_mut(),
            state: std::ptr::null_mut(),
            compose_table,
            compose,
            delay: Duration::from_millis(400),
            interval: Some(Duration::from_millis(40)),
            repeat: None,
        })
    }

    /// Adopts the layout the compositor shares through `fd`.
    pub(super) fn set_keymap(&mut self, fd: OwnedFd, size: u32) {
        if size == 0 || size > MAX_KEYMAP_BYTES {
            return;
        }
        // The descriptor may be shared with other clients:
        // read by position, without moving its offset.
        let file = File::from(fd);
        let mut text = vec![0u8; size as usize];
        if std::os::unix::fs::FileExt::read_exact_at(&file, &mut text, 0).is_err() {
            text.clear();
            if (&file)
                .take(u64::from(size))
                .read_to_end(&mut text)
                .is_err()
            {
                return;
            }
        }
        text.truncate(
            text.iter()
                .position(|&byte| byte == 0)
                .unwrap_or(text.len()),
        );
        self.load_keymap(text);
    }

    fn load_keymap(&mut self, text: Vec<u8>) {
        let Ok(text) = CString::new(text) else {
            return;
        };
        // SAFETY: live context and C string; the previous
        // keymap and state are released once replaced.
        unsafe {
            let keymap =
                (self.xkb.keymap_new)(self.context, text.as_ptr(), KEYMAP_FORMAT_TEXT_V1, 0);
            if keymap.is_null() {
                return;
            }
            let state = (self.xkb.state_new)(keymap);
            if state.is_null() {
                (self.xkb.keymap_unref)(keymap);
                return;
            }
            self.release_keymap();
            self.keymap = keymap;
            self.state = state;
        }
        self.repeat = None;
    }

    fn release_keymap(&mut self) {
        // SAFETY: owned references, released once.
        unsafe {
            if !self.state.is_null() {
                (self.xkb.state_unref)(self.state);
                (self.xkb.keymap_unref)(self.keymap);
            }
        }
        self.state = std::ptr::null_mut();
        self.keymap = std::ptr::null_mut();
    }

    pub(super) fn set_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if !self.state.is_null() {
            // SAFETY: live state.
            unsafe { (self.xkb.update_mask)(self.state, depressed, latched, locked, 0, 0, group) };
        }
    }

    pub(super) fn set_repeat(&mut self, rate: i32, delay: i32) {
        self.interval = (rate > 0).then(|| Duration::from_secs(1) / rate as u32);
        self.delay = Duration::from_millis(delay.max(0) as u64);
        self.repeat = None;
    }

    /// Focus moved: held keys and half-typed accents belong
    /// to the window that had it.
    pub(super) fn reset(&mut self) {
        self.repeat = None;
        if !self.compose.is_null() {
            // SAFETY: live compose state.
            unsafe { (self.xkb.compose_reset)(self.compose) };
        }
    }

    pub(super) fn modifiers(&self) -> KeyModifiers {
        let active = |name: &std::ffi::CStr| {
            // SAFETY: live state and C string.
            !self.state.is_null()
                && unsafe { (self.xkb.mod_active)(self.state, name.as_ptr(), STATE_MODS_EFFECTIVE) }
                    == 1
        };
        KeyModifiers {
            shift: active(c"Shift"),
            control: active(c"Control"),
            alt: active(c"Mod1"),
            meta: active(c"Mod4"),
            alt_gr: active(c"Mod5"),
        }
    }

    pub(super) fn press(&mut self, key: u32, now: Instant) -> KeyAction {
        let code = key.saturating_add(EVDEV_OFFSET);
        // SAFETY: live keymap whenever the state exists.
        let repeats =
            !self.state.is_null() && unsafe { (self.xkb.key_repeats)(self.keymap, code) } == 1;
        if repeats && self.interval.is_some() {
            self.repeat = Some(Repeat {
                key,
                next: now + self.delay,
            });
        }
        self.translate(code)
    }

    pub(super) fn release(&mut self, key: u32) {
        if self.repeat.as_ref().is_some_and(|held| held.key == key) {
            self.repeat = None;
        }
    }

    pub(super) fn repeat_wait(&self, now: Instant) -> Option<Duration> {
        self.repeat
            .as_ref()
            .map(|held| held.next.saturating_duration_since(now))
    }

    /// The repetition due at `now`. Late ones are dropped, not
    /// replayed in a burst.
    pub(super) fn take_repeat(&mut self, now: Instant) -> Option<KeyAction> {
        let interval = self.interval?;
        let held = self.repeat.as_mut().filter(|held| held.next <= now)?;
        held.next += interval;
        if held.next <= now {
            held.next = now + interval;
        }
        let code = held.key.saturating_add(EVDEV_OFFSET);
        Some(self.translate(code))
    }

    fn translate(&mut self, code: u32) -> KeyAction {
        if self.state.is_null() {
            return KeyAction::None;
        }
        // SAFETY: live state.
        let mut sym = unsafe { (self.xkb.get_sym)(self.state, code) };
        let mut text = None;
        if !self.compose.is_null() {
            // SAFETY: live compose state.
            let status = unsafe {
                (self.xkb.compose_feed)(self.compose, sym);
                (self.xkb.compose_status)(self.compose)
            };
            match status {
                COMPOSE_COMPOSING | COMPOSE_CANCELLED => return KeyAction::None,
                COMPOSE_COMPOSED => {
                    text = read_text(|buffer, size| unsafe {
                        (self.xkb.compose_utf8)(self.compose, buffer, size)
                    });
                    sym = unsafe { (self.xkb.compose_sym)(self.compose) };
                }
                _ => {}
            }
        }
        let text = text.or_else(|| {
            read_text(|buffer, size| unsafe { (self.xkb.get_utf8)(self.state, code, buffer, size) })
        });
        let modifiers = self.modifiers();
        classify(
            sym.into(),
            Modifiers {
                shift: modifiers.shift,
                control: modifiers.control,
                alt: modifiers.alt,
                altgr: modifiers.alt_gr,
            },
            text,
        )
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.release_keymap();
        // SAFETY: owned references, released once.
        unsafe {
            if !self.compose.is_null() {
                (self.xkb.compose_unref)(self.compose);
            }
            if !self.compose_table.is_null() {
                (self.xkb.table_unref)(self.compose_table);
            }
            (self.xkb.context_unref)(self.context);
        }
    }
}

/// Reads a NUL-terminated string from an snprintf-like call.
fn read_text(call: impl Fn(*mut c_char, usize) -> c_int) -> Option<String> {
    let mut buffer = [0u8; 256];
    let length = usize::try_from(call(buffer.as_mut_ptr().cast(), buffer.len())).ok()?;
    let text = buffer.get(..length).filter(|text| !text.is_empty())?;
    String::from_utf8(text.to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{KeyChord, KeyCode};

    /// Key codes: A=30, plus one key with a dead acute.
    const KEYMAP: &str = r#"xkb_keymap {
        xkb_keycodes { minimum = 8; maximum = 255;
            <AC01> = 38; <AC11> = 48; <LFSH> = 50; <LCTL> = 37; <RTRN> = 36; };
        xkb_types {
            type "ONE_LEVEL" { modifiers = none; map[none] = Level1; };
            type "TWO_LEVEL" { modifiers = Shift; map[Shift] = Level2; };
        };
        xkb_compatibility { };
        xkb_symbols {
            key <AC01> { type = "TWO_LEVEL", [ a, A ] };
            key <AC11> { type = "ONE_LEVEL", [ dead_acute ] };
            key <LFSH> { type = "ONE_LEVEL", [ Shift_L ] };
            key <LCTL> { type = "ONE_LEVEL", [ Control_L ] };
            key <RTRN> { type = "ONE_LEVEL", [ Return ] };
            modifier_map Shift { <LFSH> };
            modifier_map Control { <LCTL> };
        };
    };"#;

    fn keyboard() -> Option<Keyboard> {
        let Some(mut keyboard) = Keyboard::new() else {
            eprintln!("SKIP: libxkbcommon is not installed");
            return None;
        };
        keyboard.load_keymap(KEYMAP.as_bytes().to_vec());
        assert!(!keyboard.state.is_null(), "the test layout must compile");
        Some(keyboard)
    }

    fn code(action: KeyAction) -> Option<(KeyCode, KeyModifiers)> {
        match action {
            KeyAction::Key(KeyChord { code, modifiers }) => Some((code, modifiers)),
            _ => None,
        }
    }

    #[test]
    fn layout_and_modifiers_reach_the_key_contract() {
        let Some(mut keyboard) = keyboard() else {
            return;
        };
        let now = Instant::now();
        assert_eq!(code(keyboard.press(30, now)).unwrap().0, KeyCode::Char('a'));
        keyboard.set_modifiers(1, 0, 0, 0);
        let (key, modifiers) = code(keyboard.press(30, now)).unwrap();
        assert_eq!((key, modifiers.shift), (KeyCode::Char('A'), true));
        keyboard.set_modifiers(4, 0, 0, 0);
        let (key, modifiers) = code(keyboard.press(30, now)).unwrap();
        assert_eq!((key, modifiers.control), (KeyCode::Char('a'), true));
        keyboard.set_modifiers(0, 0, 0, 0);
        assert_eq!(code(keyboard.press(28, now)).unwrap().0, KeyCode::Enter);
    }

    #[test]
    fn held_keys_repeat_until_released() {
        let Some(mut keyboard) = keyboard() else {
            return;
        };
        let start = Instant::now();
        keyboard.set_repeat(20, 300);
        keyboard.press(30, start);
        assert!(keyboard.take_repeat(start).is_none());
        let due = start + Duration::from_millis(300);
        assert_eq!(keyboard.repeat_wait(due), Some(Duration::ZERO));
        assert!(keyboard.take_repeat(due).is_some());
        assert!(keyboard.take_repeat(due).is_none());
        // A stall yields one repetition, not a burst.
        let late = due + Duration::from_secs(5);
        assert!(keyboard.take_repeat(late).is_some());
        assert!(keyboard.take_repeat(late).is_none());
        keyboard.release(30);
        assert!(keyboard.repeat_wait(late).is_none());
        keyboard.set_repeat(0, 300);
        keyboard.press(30, late);
        assert!(keyboard.repeat_wait(late).is_none());
    }
}
