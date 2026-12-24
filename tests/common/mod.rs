//! Shared integration-test harness (M09.5).
//!
//! Adopted incrementally by suites (pilot: inspector,
//! runtime_snapshot, keyboard). Helpers only dispatch
//! the public Runtime/Event APIs — no behavior is
//! reimplemented here. Suites that predate the harness
//! keep their local helpers until migrated.
//!
//! ```ignore
//! #[path = "common/mod.rs"]
//! mod common;
//! use common::{activate, config, tap_label};
//! ```

// This module is compiled into each adopting test binary;
// helpers not called by a given suite are dead code there
// by design (shared library surface, not hidden warnings).
#![allow(dead_code)]

use std::time::{Duration, Instant};

use kairux::BackendPreference;
use kairux::app::{AppConfig, Application};
use kairux::runtime::{Event, KeyChord, PointerButton, PointerDevice, PointerId, Runtime};
use kairux::{ButtonId, Color, Frame, SemanticsAction};

/// CPU-default runtime config for the given logical size.
pub fn config(width: usize, height: usize) -> AppConfig {
    format!("width = {width}\nheight = {height}\ntheme = light\nfont = roboto\nbackend = cpu")
        .parse()
        .expect("valid test config")
}

/// Creates a Runtime with the harness config.
pub fn runtime<A: Application>(app: A, width: usize, height: usize) -> Runtime<A> {
    Runtime::new(config(width, height), app).expect("runtime constructs")
}

/// Fractional-density resize (the only density path the
/// Runtime accepts besides construction scale).
pub fn resize<A: Application>(runtime: &mut Runtime<A>, width: usize, height: usize, density: f32) {
    runtime
        .dispatch(Event::Resize {
            width,
            height,
            density,
        })
        .expect("resize accepted");
    runtime.render().expect("render after resize");
}

/// Deterministic monotonic clock for synthetic gestures:
/// timestamps advance by caller-chosen steps from a fixed
/// anchor captured at creation (never sleep-polling).
#[derive(Debug, Clone)]
pub struct VirtualClock {
    anchor: Instant,
    t_us: u64,
}

impl Default for VirtualClock {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualClock {
    pub fn new() -> Self {
        Self {
            anchor: Instant::now(),
            t_us: 1_000_000,
        }
    }

    /// Current synthetic timestamp; each call advances by `step_us`.
    pub fn tick(&mut self, step_us: u64) -> u64 {
        self.t_us += step_us;
        self.t_us
    }

    /// Current synthetic wall-clock instant for `Runtime::tick`.
    pub fn instant(&self) -> Instant {
        self.anchor + Duration::from_micros(self.t_us - 1_000_000)
    }

    pub fn now_us(&self) -> u64 {
        self.t_us
    }
}

fn pointer_event(down: bool, x: usize, y: usize, t_us: u64) -> Event {
    if down {
        Event::PointerDown {
            button: PointerButton::Primary,
            x,
            y,
            pointer: PointerId::PRIMARY,
            device: PointerDevice::Mouse,
            time_us: t_us,
            modifiers: kairux::runtime::KeyModifiers::default(),
        }
    } else {
        Event::PointerUp {
            button: PointerButton::Primary,
            x,
            y,
            pointer: PointerId::PRIMARY,
            device: PointerDevice::Mouse,
            time_us: t_us,
            modifiers: kairux::runtime::KeyModifiers::default(),
        }
    }
}

pub fn pointer_down<A: Application>(
    runtime: &mut Runtime<A>,
    x: usize,
    y: usize,
    t_us: u64,
) -> bool {
    runtime
        .dispatch(pointer_event(true, x, y, t_us))
        .expect("pointer down");
    runtime.pressed_button().is_some()
}

pub fn pointer_up<A: Application>(runtime: &mut Runtime<A>, x: usize, y: usize, t_us: u64) -> bool {
    // Mirrors the legacy `Runtime::pointer_up` first envelope
    // value: whether the release needed a render.
    runtime
        .dispatch(pointer_event(false, x, y, t_us))
        .expect("pointer up")
        .render_needed
}

pub fn pointer_move<A: Application>(runtime: &mut Runtime<A>, x: usize, y: usize, t_us: u64) {
    runtime
        .dispatch(Event::PointerMove {
            button: PointerButton::Primary,
            x,
            y,
            pointer: PointerId::PRIMARY,
            device: PointerDevice::Mouse,
            time_us: t_us,
            modifiers: kairux::runtime::KeyModifiers::default(),
        })
        .expect("pointer move");
}

/// Dispatches one typed key chord (no implicit render).
pub fn press_key<A: Application>(runtime: &mut Runtime<A>, chord: KeyChord) {
    runtime
        .dispatch(Event::Key { chord })
        .expect("key dispatch");
}

/// Dispatches confirmed text (no implicit render).
pub fn type_text<A: Application>(runtime: &mut Runtime<A>, text: &str) {
    runtime
        .dispatch(Event::TextInput(text.to_string()))
        .expect("text dispatch");
}

/// Finds every semantics node with this exact label.
pub fn nodes_with_label<'a, A: Application>(
    runtime: &'a Runtime<A>,
    label: &str,
) -> Vec<&'a kairux::SemanticsNode> {
    runtime
        .semantics_tree()
        .iter()
        .filter(|node| node.label.as_deref() == Some(label))
        .collect()
}

pub fn has_label<A: Application>(runtime: &Runtime<A>, label: &str) -> bool {
    !nodes_with_label(runtime, label).is_empty()
}

/// Activates the first consumable node with this label:
/// duplicated nodes (button surface + text) and
/// modal-blocked underlying buttons are tried in order
/// until one consumes the action.
pub fn activate<A: Application>(runtime: &mut Runtime<A>, label: &str) -> bool {
    let mut candidates: Vec<kairux::SemanticsId> = runtime
        .semantics_tree()
        .iter()
        .filter(|node| node.label.as_deref() == Some(label) && node.button_id.is_some())
        .map(|node| node.id)
        .collect();
    if candidates.is_empty() {
        candidates = nodes_with_label(runtime, label)
            .iter()
            .map(|node| node.id)
            .collect();
    }
    assert!(!candidates.is_empty(), "missing node {label}");
    for id in candidates {
        let result = runtime.perform_semantics_action(id, SemanticsAction::Activate);
        runtime.flush().expect("flush after activate");
        runtime.render().expect("render after activate");
        if result {
            return true;
        }
    }
    false
}

/// Taps the center of the first node with this label.
pub fn tap_label<A: Application>(runtime: &mut Runtime<A>, label: &str, t_us: u64) {
    let nodes = nodes_with_label(runtime, label);
    let node = nodes
        .first()
        .unwrap_or_else(|| panic!("missing node {label}"));
    let node = (*node).clone();
    let (x, y, w, h) = node.bounds;
    let (cx, cy) = ((x + w / 2.0) as usize, (y + h / 2.0) as usize);
    assert!(pointer_down(runtime, cx, cy, t_us), "press hits {label}");
    pointer_up(runtime, cx, cy, t_us + 1);
    runtime.flush().expect("flush after tap");
    runtime.render().expect("render after tap");
}

/// Brute-force button point (legacy suites): scans for a
/// press that lands on `id`. Prefer semantics bounds.
pub fn find_button_point<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) -> (usize, usize) {
    let (width, height) = runtime.dimensions();
    for y in 0..height {
        for x in 0..width {
            runtime.pointer_down(x, y);
            if runtime.pressed_button() == Some(id) {
                runtime.pointer_cancel();
                return (x, y);
            }
        }
    }
    panic!("button {id:?} not found");
}

/// Whether strict GPU validation is required by env.
pub fn strict_gpu() -> bool {
    std::env::var("KAIRUX_STRICT_GPU").is_ok_and(|value| value != "0")
}

/// Creates a GPU-preference frame, or reports SKIP.
///
/// Contract (M09.3/TST-09): `Some` = PASS path taken;
/// `Err` with `KAIRUX_STRICT_GPU=1` panics (FAIL);
/// otherwise the skip is printed explicitly and the
/// caller returns — never reported as executed.
pub fn gpu_frame(width: usize, height: usize, background: Color, name: &str) -> Option<Frame> {
    match Frame::with_backend_preference(width, height, background, BackendPreference::Gpu) {
        Ok(frame) => Some(frame),
        Err(error) => {
            if strict_gpu() {
                panic!("KAIRUX_STRICT_GPU=1 requires Vulkan for {name}: {error}");
            }
            eprintln!("SKIP {name}: Vulkan unavailable ({error})");
            None
        }
    }
}

/// Dispatches one edit command to the focused editor
/// (no implicit render).
pub fn edit_command<A: Application>(
    runtime: &mut Runtime<A>,
    command: kairux::editing::EditCommand,
) {
    runtime
        .dispatch(Event::EditCommand(command))
        .expect("edit command dispatch");
}

// --- Golden-frame support (TST-06, M09.5) -------------------------------------
// Dependency-free PPM (P6) comparison against committed
// references. Generation is explicit: run the ignored
// `generate_golden_fixtures` test and review the binary
// diff before committing. Comparison never writes files.

use std::io::Write as _;
use std::path::{Path, PathBuf};

/// A parsed binary PPM image (8-bit RGB, maxval 255).
#[derive(Debug, Clone, PartialEq)]
pub struct PpmImage {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// Parses a P6 PPM strictly enough for fixtures: magic,
/// width, height, maxval 255, one whitespace delimiter,
/// then exactly width*height*3 bytes.
pub fn parse_ppm(bytes: &[u8]) -> Result<PpmImage, String> {
    let mut tokens: Vec<&[u8]> = Vec::new();
    let mut index = 0usize;
    while tokens.len() < 4 {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if start == index {
            return Err("truncated PPM header".to_string());
        }
        tokens.push(&bytes[start..index]);
    }
    if tokens[0] != b"P6" {
        return Err("not a P6 PPM".to_string());
    }
    let text = |token: &[u8]| {
        std::str::from_utf8(token)
            .map_err(|_| "non-UTF8 PPM header token".to_string())
            .and_then(|value| {
                value
                    .parse::<usize>()
                    .map_err(|_| "bad PPM number".to_string())
            })
    };
    let width = text(tokens[1])?;
    let height = text(tokens[2])?;
    if text(tokens[3])? != 255 {
        return Err("PPM maxval must be 255".to_string());
    }
    // Exactly one whitespace byte separates header and raster.
    if index >= bytes.len() || !bytes[index].is_ascii_whitespace() {
        return Err("missing PPM raster delimiter".to_string());
    }
    let raster = &bytes[index + 1..];
    let expected = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| "PPM dimensions overflow".to_string())?;
    if raster.len() != expected {
        return Err(format!(
            "PPM raster has {} bytes, expected {expected}",
            raster.len()
        ));
    }
    Ok(PpmImage {
        width,
        height,
        rgb: raster.to_vec(),
    })
}

/// Reads and parses a PPM fixture file.
pub fn read_ppm(path: &Path) -> Result<PpmImage, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    parse_ppm(&bytes)
}

/// Absolute fixture path under `tests/fixtures/golden/`.
pub fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("golden")
        .join(name)
}

/// Extracts RGB8 bytes from a frame's pixel surface.
pub fn frame_rgb(frame: &Frame) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(frame.pixels().len() * 3);
    for &Color(red, green, blue) in frame.pixels() {
        rgb.extend_from_slice(&[red, green, blue]);
    }
    rgb
}

/// Outcome of a golden comparison. A pixel differs when
/// any channel delta exceeds the per-channel tolerance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenReport {
    pub width: usize,
    pub height: usize,
    pub total_pixels: usize,
    pub differing_pixels: usize,
    pub max_channel_delta: u8,
    /// (x, y, actual RGB, reference RGB) of the first diff.
    pub first_difference: Option<(usize, usize, [u8; 3], [u8; 3])>,
}

/// Compares a frame against a reference image. Dimension
/// mismatches are errors, never silently resized.
pub fn compare_frame(
    frame: &Frame,
    reference: &PpmImage,
    per_channel_tolerance: u8,
) -> Result<GoldenReport, String> {
    let (width, height) = frame.pixel_dimensions();
    if (width, height) != (reference.width, reference.height) {
        return Err(format!(
            "dimension mismatch: actual {width}x{height}, reference {}x{}",
            reference.width, reference.height
        ));
    }
    let actual = frame_rgb(frame);
    let mut report = GoldenReport {
        width,
        height,
        total_pixels: width * height,
        differing_pixels: 0,
        max_channel_delta: 0,
        first_difference: None,
    };
    for offset in (0..actual.len()).step_by(3) {
        let pixel = &actual[offset..offset + 3];
        let pixel_index = offset / 3;
        let expected = &reference.rgb[offset..offset + 3];
        let mut pixel_differs = false;
        for channel in 0..3 {
            let delta = pixel[channel].abs_diff(expected[channel]);
            report.max_channel_delta = report.max_channel_delta.max(delta);
            if delta > per_channel_tolerance {
                pixel_differs = true;
            }
        }
        if pixel_differs {
            report.differing_pixels += 1;
            if report.first_difference.is_none() {
                let (x, y) = (pixel_index % width, pixel_index / width);
                report.first_difference = Some((
                    x,
                    y,
                    [pixel[0], pixel[1], pixel[2]],
                    [expected[0], expected[1], expected[2]],
                ));
            }
        }
    }
    Ok(report)
}

/// Asserts a frame matches the committed reference within
/// the explicit tolerance and differing-pixel budget.
/// Panics with a report (counts, first diff, budget) —
/// and never rewrites the reference.
pub fn assert_golden(
    frame: &Frame,
    reference_path: &Path,
    per_channel_tolerance: u8,
    max_differing_pixels: usize,
) -> GoldenReport {
    let reference = read_ppm(reference_path)
        .unwrap_or_else(|error| panic!("golden {}: {error}", reference_path.display()));
    let report = compare_frame(frame, &reference, per_channel_tolerance)
        .unwrap_or_else(|error| panic!("golden {}: {error}", reference_path.display()));
    assert!(
        report.differing_pixels <= max_differing_pixels,
        "golden mismatch {}: {} differing pixels (budget {max_differing_pixels}, \
         tolerance {per_channel_tolerance}/channel, max delta {}, first {:?})",
        reference_path.display(),
        report.differing_pixels,
        report.max_channel_delta,
        report.first_difference,
    );
    report
}

/// Writes a frame as a PPM fixture (generation path only;
/// callers must be explicit ignored tests, never compares).
pub fn write_frame_ppm(frame: &Frame, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(path)?;
    frame.write_ppm(&mut file)?;
    file.flush()
}

/// Center of the node with this label.
pub fn center<A: Application>(rt: &Runtime<A>, label: &str) -> (usize, usize) {
    let node = rt
        .semantics_tree()
        .iter()
        .find(|n| n.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("missing {label}"))
        .clone();
    let (x, y, w, h) = node.bounds;
    ((x + w / 2.0) as usize, (y + h / 2.0) as usize)
}

/// The first node with this label.
pub fn node<A: Application>(rt: &Runtime<A>, label: &str) -> kairux::SemanticsNode {
    rt.semantics_tree()
        .iter()
        .find(|n| n.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("missing {label}"))
        .clone()
}

/// The first node whose label starts with `prefix`.
pub fn node_prefix<A: Application>(rt: &Runtime<A>, prefix: &str) -> kairux::SemanticsNode {
    rt.semantics_tree()
        .iter()
        .find(|n| {
            n.label
                .as_deref()
                .is_some_and(|label| label.starts_with(prefix))
        })
        .unwrap_or_else(|| panic!("missing node with prefix {prefix}"))
        .clone()
}

/// One wheel step.
pub fn wheel(rt: &mut Runtime<impl Application>, x: usize, y: usize, dy: isize, dx: isize) {
    rt.dispatch(Event::Scroll {
        x,
        y,
        delta: dy,
        horizontal_delta: dx,
    })
    .unwrap();
}

/// Touch contacts with explicit pointers and times.
pub mod touch {
    use super::*;

    pub fn down(rt: &mut Runtime<impl Application>, pointer: u32, x: usize, y: usize, t: u64) {
        rt.dispatch(Event::PointerDown {
            button: PointerButton::Primary,
            x,
            y,
            pointer: PointerId(pointer),
            device: PointerDevice::Touch,
            time_us: t,
            modifiers: kairux::runtime::KeyModifiers::default(),
        })
        .unwrap();
    }

    pub fn move_to(rt: &mut Runtime<impl Application>, pointer: u32, x: usize, y: usize, t: u64) {
        rt.dispatch(Event::PointerMove {
            button: PointerButton::Primary,
            x,
            y,
            pointer: PointerId(pointer),
            device: PointerDevice::Touch,
            time_us: t,
            modifiers: kairux::runtime::KeyModifiers::default(),
        })
        .unwrap();
    }

    pub fn up(rt: &mut Runtime<impl Application>, pointer: u32, x: usize, y: usize, t: u64) {
        rt.dispatch(Event::PointerUp {
            button: PointerButton::Primary,
            x,
            y,
            pointer: PointerId(pointer),
            device: PointerDevice::Touch,
            time_us: t,
            modifiers: kairux::runtime::KeyModifiers::default(),
        })
        .unwrap();
    }
}

/// The same with the primary pointer.
pub mod primary_touch {
    use super::*;

    pub fn down(rt: &mut Runtime<impl Application>, x: usize, y: usize, t: u64) {
        touch::down(rt, PointerId::PRIMARY.0, x, y, t);
    }

    pub fn move_to(rt: &mut Runtime<impl Application>, x: usize, y: usize, t: u64) {
        touch::move_to(rt, PointerId::PRIMARY.0, x, y, t);
    }

    pub fn up(rt: &mut Runtime<impl Application>, x: usize, y: usize, t: u64) {
        touch::up(rt, PointerId::PRIMARY.0, x, y, t);
    }
}
