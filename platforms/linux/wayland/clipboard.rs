//! Clipboard over `wl_data_device`: this client offers text
//! after `set_text`, and reads other clients' text through a
//! pipe, bounded in size and time.

use std::ffi::CStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::protocol::{Kind, req};
use super::sys::{Arg, Connection, Proxy, WlEvent, wait_readable};
use crate::editing::{Clipboard, MAX_PASTE_BYTES};

/// Longest a paste may wait for the other client.
const READ_TIMEOUT: Duration = Duration::from_millis(500);

/// Accepted formats, best first; all of them are offered.
const FORMATS: [&CStr; 3] = [c"text/plain;charset=utf-8", c"UTF8_STRING", c"text/plain"];

struct State {
    /// Text this client offers, and the source offering it.
    owned: Option<(Proxy, String)>,
    /// Offers announced but not yet assigned a role.
    offers: Vec<(Proxy, Vec<String>)>,
    selection: Option<(Proxy, Vec<String>)>,
    /// Serial of the last input event: taking the clipboard
    /// must answer one.
    serial: u32,
}

pub(super) struct WaylandClipboard {
    connection: Rc<Connection>,
    manager: Proxy,
    device: Proxy,
    state: Mutex<State>,
}

// SAFETY: the contract asks for thread-safe providers, but
// the Runtime calls this one only from edit commands, on the
// host's event-loop thread that owns the connection (as with
// the X11 provider). The last reference is dropped with the
// Runtime, on that same thread.
unsafe impl Send for WaylandClipboard {}
unsafe impl Sync for WaylandClipboard {}

impl WaylandClipboard {
    pub(super) fn new(connection: Rc<Connection>, manager: Proxy, seat: Proxy) -> Self {
        let device = connection.create(
            manager,
            req::DATA_MANAGER_GET_DEVICE,
            Kind::DataDevice,
            &[Arg::New, Arg::Object(seat)],
        );
        Self {
            connection,
            manager,
            device,
            state: Mutex::new(State {
                owned: None,
                offers: Vec::new(),
                selection: None,
                serial: 0,
            }),
        }
    }

    pub(super) fn note_serial(&self, serial: u32) {
        if let Ok(mut state) = self.state.lock() {
            state.serial = serial;
        }
    }

    pub(super) fn handle(&self, mut event: WlEvent) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        match (event.kind, event.opcode) {
            // data_offer: its formats follow.
            (Kind::DataDevice, 0) => state.offers.push((event.object(0), Vec::new())),
            (Kind::DataOffer, 0) => {
                if let Some((_, formats)) = state
                    .offers
                    .iter_mut()
                    .find(|(offer, _)| *offer == event.target)
                    && formats.len() < 64
                {
                    formats.push(event.text(0).to_owned());
                }
            }
            // selection: the offers left belong to drags,
            // which this host does not accept.
            (Kind::DataDevice, 5) => {
                let chosen = event.object(0);
                if let Some((old, _)) = state.selection.take() {
                    self.connection.destroy(old, req::OFFER_DESTROY);
                }
                for (offer, formats) in std::mem::take(&mut state.offers) {
                    if offer == chosen {
                        state.selection = Some((offer, formats));
                    } else {
                        self.connection.destroy(offer, req::OFFER_DESTROY);
                    }
                }
            }
            // send: another client pastes our text.
            (Kind::DataSource, 1) => {
                if let Some(fd) = event.take_fd(1)
                    && let Some((source, text)) = &state.owned
                    && *source == event.target
                {
                    send_text(fd, text.clone());
                }
            }
            // cancelled: someone else took the clipboard.
            (Kind::DataSource, 2) => {
                if state
                    .owned
                    .as_ref()
                    .is_some_and(|(source, _)| *source == event.target)
                {
                    state.owned = None;
                }
                self.connection.destroy(event.target, req::SOURCE_DESTROY);
            }
            _ => {}
        }
    }
}

/// Writes on its own thread: the pipe holds 64 KiB and the
/// reader may be slow, or be this same client.
fn send_text(fd: OwnedFd, text: String) {
    let _ = std::thread::Builder::new()
        .name("kairux-clipboard".into())
        .spawn(move || {
            // A reader that left early is its own decision.
            let _ = File::from(fd).write_all(text.as_bytes());
        });
}

/// Reads until end of file; `None` past either bound.
fn read_text(mut reader: impl Read + AsRawFd, timeout: Duration) -> Option<String> {
    let deadline = Instant::now() + timeout;
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        let [ready] = wait_readable([reader.as_raw_fd()], Some(left)).ok()?;
        if !ready {
            continue;
        }
        match reader.read(&mut chunk).ok()? {
            0 => return String::from_utf8(bytes).ok(),
            count => bytes.extend_from_slice(&chunk[..count]),
        }
        if bytes.len() > MAX_PASTE_BYTES {
            return None;
        }
    }
}

impl Clipboard for WaylandClipboard {
    fn set_text(&self, text: &str) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if text.len() > MAX_PASTE_BYTES {
            return;
        }
        let source = self.connection.create(
            self.manager,
            req::DATA_MANAGER_CREATE_SOURCE,
            Kind::DataSource,
            &[Arg::New],
        );
        if source.is_null() {
            return;
        }
        for format in FORMATS {
            self.connection
                .request(source, req::SOURCE_OFFER, &[Arg::Str(format)]);
        }
        self.connection.request(
            self.device,
            req::DEVICE_SET_SELECTION,
            &[Arg::Object(source), Arg::Uint(state.serial)],
        );
        self.connection.flush();
        // The previous source is released when the compositor
        // reports it cancelled.
        state.owned = Some((source, text.to_owned()));
    }

    fn get_text(&self) -> Option<String> {
        let state = self.state.lock().ok()?;
        if let Some((_, text)) = &state.owned {
            return Some(text.clone());
        }
        let (offer, formats) = state.selection.as_ref()?;
        let format = FORMATS
            .iter()
            .find(|format| formats.iter().any(|f| f.as_bytes() == format.to_bytes()))?;
        let (reader, writer) = std::io::pipe().ok()?;
        self.connection.request(
            *offer,
            req::OFFER_RECEIVE,
            &[Arg::Str(format), Arg::Fd(writer.as_raw_fd())],
        );
        self.connection.flush();
        // Our copy must close, or the pipe never ends.
        drop(writer);
        read_text(reader, READ_TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_text_is_bounded_in_time_and_size() {
        let (reader, writer) = std::io::pipe().unwrap();
        send_text(writer.into(), "ñandú 🙂".repeat(20_000));
        assert_eq!(
            read_text(reader, Duration::from_secs(5)).unwrap(),
            "ñandú 🙂".repeat(20_000)
        );

        let (reader, _silent) = std::io::pipe().unwrap();
        assert_eq!(read_text(reader, Duration::from_millis(20)), None);

        let (reader, writer) = std::io::pipe().unwrap();
        send_text(writer.into(), "x".repeat(MAX_PASTE_BYTES + 1));
        assert_eq!(read_text(reader, Duration::from_secs(5)), None);
    }
}
