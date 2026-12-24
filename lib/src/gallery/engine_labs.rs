//! Engine Labs (KPA-II.4B/II.5 follow-up): interactive
//! demonstrations of the engine work behind KPA-I, M09 and
//! KPA-II, driven only by real diagnostics (`DiagnosticsInfo`,
//! `RuntimeSnapshot`, `FrameStats` via ctx) and public widget
//! APIs. Metrics refresh when this screen rebuilds (selector
//! buttons, lab actions, navigation); nothing polls.

use super::GalleryApp;
use super::diagnostics::{fmt_ms, fmt_opt_ms};
use super::section;
use crate::material::MaterialTheme;
use crate::widgets::{
    BuildContext, Button, Card, Column, Custom, Expanded, GestureDetector, LinearProgressIndicator,
    Row, ScrollController, Signal, Text, TextField, Widget, WidgetKey, Wrap,
};
use crate::{
    ButtonId, Color, CustomPaint, LayoutDebugConfig, Paint, PaintSink, Point, Rect, ScrollId, View,
};

#[derive(Clone)]
struct LabsState {
    lab: u32,
    prim: u32,
    prim_count: usize,
    fractional: bool,
    fixed_header: bool,
    virtualized: bool,
    paint_alt: bool,
    layout_alt: bool,
    root_counter: u32,
    regional_signal: Signal<u32>,
    show_states: bool,
    inspector_on: bool,
    unicode_sample: usize,
    font_metrics: FontMetricsDemo,
    controller: ScrollController,
}

/// Spatial Studio interaction state (KGA.3): camera orbit
/// angles/distance, projection mode, and the last tapped
/// logical point used for picking. Signals (not LabsState
/// fields) because GestureDetector callbacks write them.
#[derive(Clone)]
struct SpatialStudioState {
    yaw: Signal<f32>,
    pitch: Signal<f32>,
    dist: Signal<f32>,
    ortho: Signal<bool>,
    pick: Signal<Option<(f32, f32)>>,
    /// Scenario: 0 Indexed Mesh, 1 Depth, 2 Instance, 3 Culling.
    scenario: Signal<u32>,
    /// Native GPU presentation (readback bridge) vs CPU wireframe.
    native: Signal<bool>,
    cull_enabled: Signal<bool>,
    instance_count: Signal<u32>,
    depth_reversed: Signal<bool>,
    depth_offset: Signal<f32>,
    /// Last registered native-request parameter hash:
    /// re-registering only on change prevents the
    /// execute -> rebuild -> execute loop.
    req_hash: Signal<u64>,
}

impl Default for SpatialStudioState {
    fn default() -> Self {
        Self {
            yaw: Signal::new(0.7),
            pitch: Signal::new(0.45),
            dist: Signal::new(6.5),
            ortho: Signal::new(false),
            pick: Signal::new(None),
            scenario: Signal::new(0),
            native: Signal::new(true),
            cull_enabled: Signal::new(true),
            instance_count: Signal::new(100),
            depth_reversed: Signal::new(false),
            depth_offset: Signal::new(1.2),
            req_hash: Signal::new(0),
        }
    }
}

/// Shared Spatial Studio scene per scenario (build-time
/// picking/request and paint-time projection construct
/// identical authorities from this helper):
/// 0 Indexed Mesh (rotated cube + scaled triangle),
/// 1 Depth Lab (two overlapping triangles, offset apart),
/// 2 Instance Lab (shared-cube grid, `instance_count`),
/// 3 Culling Lab (visible / edge / outside cubes).
/// Returns instance ids of the first two instances for
/// pick labeling (duplicated when fewer exist).
fn spatial_demo_scene(
    scenario: u32,
    instance_count: u32,
    depth_offset: f32,
) -> (
    crate::SpatialResources,
    crate::SpatialScene,
    crate::InstanceId,
    crate::InstanceId,
) {
    use crate::core::mesh::fixtures;
    use crate::core::spatial::{Affine3D, Mat3, Quat, Vec3};
    let mut resources = crate::SpatialResources::new();
    let cube = resources.insert(fixtures::cube()).unwrap();
    let tri = resources.insert(fixtures::triangle()).unwrap();
    let mut scene = crate::SpatialScene::new();
    let mut ids: Vec<crate::InstanceId> = Vec::new();
    match scenario {
        1 => {
            // Depth Lab: far triangle + near triangle.
            let scale = Mat3::from_diagonal(Vec3::new(2.2, 2.2, 2.2));
            ids.push(
                scene
                    .add_instance(
                        &resources,
                        tri,
                        Affine3D::from_linear_translation(scale, Vec3::new(0.0, 0.0, -1.5)),
                        true,
                    )
                    .unwrap(),
            );
            ids.push(
                scene
                    .add_instance(
                        &resources,
                        tri,
                        Affine3D::from_linear_translation(
                            scale,
                            Vec3::new(0.0, 0.0, -1.5 + depth_offset),
                        ),
                        true,
                    )
                    .unwrap(),
            );
        }
        2 => {
            // Instance Lab: shared cube grid at z=-2.
            let n = instance_count.clamp(1, 10_000);
            let cols = (n as f32).sqrt().ceil() as u32;
            for i in 0..n {
                let x = (i % cols) as f32 * 0.5 - (cols as f32 - 1.0) * 0.25;
                let y = (i / cols) as f32 * 0.5 - ((n / cols) as f32) * 0.25;
                let id = scene
                    .add_instance(
                        &resources,
                        cube,
                        Affine3D::from_translation(Vec3::new(x, y, -2.0)),
                        true,
                    )
                    .unwrap();
                if ids.len() < 2 {
                    ids.push(id);
                }
            }
        }
        3 => {
            // Culling Lab: visible / frustum-edge / outside.
            for x in [0.0f32, 3.4, 25.0] {
                let id = scene
                    .add_instance(
                        &resources,
                        cube,
                        Affine3D::from_translation(Vec3::new(x, 0.0, -1.0)),
                        true,
                    )
                    .unwrap();
                if ids.len() < 2 {
                    ids.push(id);
                }
            }
        }
        _ => {
            // Indexed Mesh Lab (default): rotated cube +
            // scaled triangle offset right/down/back.
            let q = Quat::from_axis_angle(Vec3::new(1.0, 1.0, 0.0), 0.8).unwrap();
            ids.push(
                scene
                    .add_instance(&resources, cube, Affine3D::from_rotation_quat(q), true)
                    .unwrap(),
            );
            ids.push(
                scene
                    .add_instance(
                        &resources,
                        tri,
                        Affine3D::from_linear_translation(
                            Mat3::from_diagonal(Vec3::new(1.6, 1.6, 1.6)),
                            Vec3::new(2.3, -0.9, -1.2),
                        ),
                        true,
                    )
                    .unwrap(),
            );
        }
    }
    let first = ids.first().copied().unwrap_or(crate::InstanceId(0));
    let second = ids.get(1).copied().unwrap_or(first);
    (resources, scene, first, second)
}

/// Orbit camera for the Spatial Studio viewport
/// (460x240 logical, density 1 in paint coordinates).
fn spatial_demo_camera(
    yaw: f32,
    pitch: f32,
    dist: f32,
    ortho: bool,
) -> Option<(crate::Camera, crate::Viewport)> {
    use crate::core::spatial::Vec3;
    let eye = Vec3::new(
        dist * yaw.sin() * pitch.cos(),
        dist * pitch.sin(),
        dist * yaw.cos() * pitch.cos(),
    );
    let projection = if ortho {
        crate::CameraProjection::Orthographic { half_height: 2.2 }
    } else {
        crate::CameraProjection::Perspective { fov_y_radians: 1.0 }
    };
    let mut camera = crate::Camera::look_at(eye, Vec3::ZERO, projection, 0.1, 100.0)?;
    let viewport = crate::Viewport::new(crate::Rect::new(0.0, 0.0, 460.0, 240.0), 460, 240, 1.0)?;
    camera.set_aspect(viewport.aspect()?);
    Some((camera, viewport))
}

/// KMF.5/MAT-08 font-metrics demonstration data, measured once
/// from the real parsers/layout (primary Roboto UPM 2048,
/// fallback Roboto bytes patched to UPM 1000). The historical
/// column reproduces the pre-KMF.5 formula (primary scale
/// applied to fallback units) for comparison only.
#[derive(Clone)]
struct FontMetricsDemo {
    primary_upm: u16,
    fallback_upm: u16,
    scale_primary: f32,
    scale_fallback: f32,
    a_advance: f32,
    omega_units: u16,
    omega_advance: f32,
    omega_advance_historical: f32,
    ligature_advance: f32,
    baseline: f32,
    line_height: f32,
    text_width: f32,
    run_lines: Vec<String>,
    run_glyph_count: usize,
    ot_lines: Vec<String>,
}

impl FontMetricsDemo {
    fn measure() -> Self {
        use crate::typography::{
            Font, FontFamily, FontId, FontParser, LayoutConfig, TextLayout, TextStyle,
        };
        const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf");
        // Primary fixture: Roboto with U+03A9 removed from its
        // cmap format-4 segment, so Omega resolves to the
        // fallback font (Roboto covers it natively).
        let mut primary_bytes = ROBOTO.to_vec();
        {
            let u16_at = |d: &[u8], off: usize| u16::from_be_bytes([d[off], d[off + 1]]);
            let n_tables = u16_at(&primary_bytes, 4) as usize;
            let mut cmap_off = 0usize;
            for i in 0..n_tables {
                let e = 12 + i * 16;
                if &primary_bytes[e..e + 4] == b"cmap" {
                    cmap_off = u32::from_be_bytes([
                        primary_bytes[e + 8],
                        primary_bytes[e + 9],
                        primary_bytes[e + 10],
                        primary_bytes[e + 11],
                    ]) as usize;
                }
            }
            // First encoding record's subtable offset (u32).
            let fmt4 = cmap_off
                + u32::from_be_bytes([
                    primary_bytes[cmap_off + 8],
                    primary_bytes[cmap_off + 9],
                    primary_bytes[cmap_off + 10],
                    primary_bytes[cmap_off + 11],
                ]) as usize;
            let seg_count = (u16_at(&primary_bytes, fmt4 + 6) / 2) as usize;
            let ends_at = fmt4 + 14;
            let starts_at = ends_at + seg_count * 2 + 2;
            for i in 0..seg_count {
                let start = u16_at(&primary_bytes, starts_at + i * 2);
                let end = u16_at(&primary_bytes, ends_at + i * 2);
                if start <= 0x03A9 && 0x03A9 <= end {
                    primary_bytes[ends_at + i * 2..ends_at + i * 2 + 2]
                        .copy_from_slice(&0x03A8u16.to_be_bytes());
                }
            }
        }
        let primary_font = Font::new(FontFamily::Roboto, primary_bytes.as_slice());
        let primary = FontParser::parse(&primary_font).expect("builtin roboto parses");
        let mut patched = ROBOTO.to_vec();
        let n = u16::from_be_bytes([patched[4], patched[5]]) as usize;
        for i in 0..n {
            let e = 12 + i * 16;
            if &patched[e..e + 4] == b"head" {
                let off = u32::from_be_bytes([
                    patched[e + 8],
                    patched[e + 9],
                    patched[e + 10],
                    patched[e + 11],
                ]) as usize;
                patched[off + 18..off + 20].copy_from_slice(&1000u16.to_be_bytes());
            }
        }
        let fallback_font = Font::new(FontFamily::Roboto, patched.as_slice());
        let fallback = FontParser::parse(&fallback_font).expect("patched roboto parses");
        let style = TextStyle::new(20.0);
        let layout = TextLayout::layout_with_fonts(
            &[(FontId(1), &primary), (FontId(2), &fallback)],
            "A\u{3A9}fi",
            &style,
            &LayoutConfig::default(),
        )
        .expect("demo layout");
        let glyphs = &layout.lines[0].glyphs;
        let omega = glyphs[1];
        let omega_units = fallback
            .horizontal_metrics(omega.id)
            .expect("omega metrics")
            .advance_width;
        let mut demo = Self {
            primary_upm: primary.metrics().units_per_em,
            fallback_upm: fallback.metrics().units_per_em,
            scale_primary: primary.scale(20.0),
            scale_fallback: fallback.scale(20.0),
            a_advance: glyphs[0].advance_x,
            omega_units,
            omega_advance: omega.advance_x,
            omega_advance_historical: f32::from(omega_units) * primary.scale(20.0),
            ligature_advance: glyphs.last().map(|g| g.advance_x).unwrap_or(0.0),
            baseline: layout.lines[0].baseline,
            line_height: layout.height,
            text_width: layout.width,
            run_lines: Vec::new(),
            run_glyph_count: 0,
            ot_lines: Vec::new(),
        };
        // KTE.2 script/glyph-run fixture: same fonts, mixed
        // scripts. Runs are crate-internal layout data.
        let runs_layout = TextLayout::layout_with_fonts(
            &[(FontId(1), &primary), (FontId(2), &fallback)],
            "A\u{3A9}\u{3B1}\u{416}fi 123",
            &style,
            &LayoutConfig::default(),
        )
        .expect("runs layout");
        let run_line = &runs_layout.lines[0];
        demo.run_glyph_count = run_line.glyphs.len();
        demo.run_lines = run_line
            .runs
            .iter()
            .map(|r| {
                let font_label = if r.font_id == FontId(1) {
                    "primary"
                } else {
                    "fallback"
                };
                format!(
                    "bytes {}..{} script {} font {} scale {:.6} glyphs {}..{}",
                    r.byte_range.start,
                    r.byte_range.end,
                    r.script.name(),
                    font_label,
                    r.scale,
                    r.glyph_range.start,
                    r.glyph_range.end
                )
            })
            .collect();
        // KTE.3A OpenType diagnostics over the plain Roboto
        // GSUB/GPOS/GDEF (parsed, never fabricated).
        {
            use crate::typography::opentype::{GdefTable, LayoutTable};
            let plain_font = Font::new(FontFamily::Roboto, ROBOTO);
            let plain = FontParser::parse(&plain_font).expect("roboto parses");
            let mut lines: Vec<String> = Vec::new();
            if let Ok(gsub) = plain.table(*b"GSUB")
                && let Some(t) = LayoutTable::parse(gsub)
            {
                let tags: Vec<String> = t
                    .script_tags()
                    .iter()
                    .map(|tag| String::from_utf8_lossy(tag).trim().to_string())
                    .collect();
                lines.push(format!(
                    "GSUB scripts ({}): {}",
                    tags.len(),
                    tags.join(", ")
                ));
                if let Some(latin) = crate::typography::unicode_props::script_by_name("Latin") {
                    let tag = crate::typography::opentype::script_tag_for(latin)
                        .map(|t| String::from_utf8_lossy(&t).trim().to_string())
                        .unwrap_or_else(|| "-".to_string());
                    lines.push(format!("OT tag for Latin script: {tag}"));
                }
                if let Some(sel) = t.select_script(*b"latn", None) {
                    lines.push(format!(
                        "GSUB latn LangSys: {} feature indices, required={}",
                        sel.feature_indices.len(),
                        sel.required_feature_index.is_some()
                    ));
                }
                let feats = t.feature_tags();
                lines.push(format!(
                    "GSUB features ({}): liga={}, lookups={}",
                    feats.len(),
                    feats.iter().any(|f| f == b"liga"),
                    t.lookup_count()
                ));
                let mut types: Vec<u16> = Vec::new();
                for i in 0..t.lookup_count().min(512) {
                    if let Some(info) = t.lookup(i as u16)
                        && !types.contains(&info.lookup_type)
                    {
                        types.push(info.lookup_type);
                    }
                }
                lines.push(format!("GSUB lookup types present: {types:?}"));
            }
            if let Ok(gpos) = plain.table(*b"GPOS")
                && let Some(t) = LayoutTable::parse(gpos)
            {
                let kern = t.all_feature_lookups(b"kern").unwrap_or_default();
                lines.push(format!(
                    "GPOS features ({}): kern lookups={}",
                    t.feature_tags().len(),
                    kern.len()
                ));
            }
            match plain.table(*b"GDEF") {
                Ok(gdef) => match GdefTable::parse(gdef) {
                    Some(gt) => {
                        let a_gid = plain.glyph_id('A').ok().flatten();
                        let cls = a_gid
                            .and_then(|gid| gt.glyph_class(gid))
                            .map(|c| format!("{c:?}"))
                            .unwrap_or_else(|| "unclassified".to_string());
                        let attach = a_gid
                            .and_then(|gid| gt.mark_attach_class(gid))
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "-".to_string());
                        lines.push(format!("GDEF mark attach class of 'A': {attach}"));
                        lines.push(format!("GDEF present; glyph 'A' class: {cls}"));
                    }
                    None => lines.push("GDEF present but unparsable".to_string()),
                },
                Err(_) => {
                    lines.push("GDEF absent (glyphs unclassified, not non-marks)".to_string())
                }
            }
            lines.push(
                "Executed today: GSUB (types 1-8 bounded), GPOS kern pair. Others: parsed only."
                    .to_string(),
            );
            // KTE.3C GPOS execution traces on real Roboto glyphs.
            {
                use crate::typography::gsub::ExecState;
                use crate::typography::opentype::ExecutionBudget;
                let gdef_table = plain
                    .table(*b"GDEF")
                    .ok()
                    .and_then(crate::typography::opentype::GdefTable::parse);
                let gprogram = plain.gpos_program(*b"latn", None);
                let feat_tags: Vec<String> = if let Ok(gpos) = plain.table(*b"GPOS") {
                    crate::typography::opentype::LayoutTable::parse(gpos)
                        .map(|t| {
                            t.feature_tags()
                                .iter()
                                .map(|t| String::from_utf8_lossy(t).trim().to_string())
                                .collect()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                lines.push(format!(
                    "GPOS features ({}): {}",
                    feat_tags.len(),
                    feat_tags.join(", ")
                ));
                let mk_item =
                    |gid: u16, byte_index: usize, ch: char| crate::typography::gsub::GlyphItem {
                        id: crate::typography::GlyphId(gid),
                        font_id: crate::typography::FontId(1),
                        character: ch,
                        byte_index,
                        byte_end: byte_index + ch.len_utf8(),
                        advance: plain
                            .horizontal_metrics(crate::typography::GlyphId(gid))
                            .map(|h| f32::from(h.advance_width) * plain.scale(20.0))
                            .unwrap_or(0.0),
                        components: 0,
                        x_offset: 0.0,
                        y_offset: 0.0,
                        y_advance: 0.0,
                        joined: false,
                        uid: byte_index as u32,
                        indic: Default::default(),
                    };
                let gid_of = |ch: char| plain.glyph_id(ch).ok().flatten().map(|g| g.0).unwrap_or(0);
                // Kerning pair trace.
                let (a_gid, v_gid) = (gid_of('A'), gid_of('V'));
                let mut seg = vec![mk_item(a_gid, 0, 'A'), mk_item(v_gid, 1, 'V')];
                let raw_a = seg[0].advance;
                let mut state = ExecState::new(ExecutionBudget::default(), seg.len());
                state.reset_paragraph(&seg);
                crate::typography::gpos::apply_gpos_program(
                    &mut seg,
                    0,
                    2,
                    &gprogram,
                    &mut state,
                    plain.scale(20.0),
                    gdef_table.as_ref(),
                    true,
                );
                lines.push(format!(
                    "GPOS exec 'AV': A advance {:.3} -> {:.3} (delta {:.3}) ops={}",
                    raw_a,
                    seg[0].advance,
                    seg[0].advance - raw_a,
                    state.guard.operations()
                ));
                // Combining-mark trace (offsets after GPOS).
                let (e_gid, acute_gid) = (gid_of('e'), gid_of('\u{301}'));
                let mut comb = vec![mk_item(e_gid, 0, 'e'), mk_item(acute_gid, 1, '\u{301}')];
                let mut state2 = ExecState::new(ExecutionBudget::default(), comb.len());
                state2.reset_paragraph(&comb);
                crate::typography::gpos::apply_gpos_program(
                    &mut comb,
                    0,
                    2,
                    &gprogram,
                    &mut state2,
                    plain.scale(20.0),
                    gdef_table.as_ref(),
                    true,
                );
                crate::typography::gpos::finish_positions(
                    &mut comb,
                    0,
                    2,
                    &mut state2,
                    gdef_table.as_ref(),
                    true,
                );
                lines.push(format!(
                    "GPOS exec 'e+acute': mark offset=({:.3}, {:.3}) ops={}",
                    comb[1].x_offset,
                    comb[1].y_offset,
                    state2.guard.operations()
                ));
            }
            // KTE.3B execution trace on real Roboto glyphs:
            // "fi" through the latn GSUB program.
            {
                use crate::typography::gsub::{ExecState, GlyphItem, apply_program};
                use crate::typography::opentype::ExecutionBudget;
                let program = plain.gsub_program(*b"latn", None);
                let gid = |ch: char| plain.glyph_id(ch).ok().flatten().map(|g| g.0).unwrap_or(0);
                let (f_gid, i_gid) = (gid('f'), gid('i'));
                let mut seg = vec![
                    GlyphItem {
                        id: crate::typography::GlyphId(f_gid),
                        font_id: crate::typography::FontId(1),
                        character: 'f',
                        byte_index: 0,
                        byte_end: 1,
                        advance: 0.0,
                        components: 0,
                        x_offset: 0.0,
                        y_offset: 0.0,
                        y_advance: 0.0,
                        joined: false,
                        uid: 0,
                        indic: Default::default(),
                    },
                    GlyphItem {
                        id: crate::typography::GlyphId(i_gid),
                        font_id: crate::typography::FontId(1),
                        character: 'i',
                        byte_index: 1,
                        byte_end: 2,
                        advance: 0.0,
                        components: 0,
                        x_offset: 0.0,
                        y_offset: 0.0,
                        y_advance: 0.0,
                        joined: false,
                        uid: 1,
                        indic: Default::default(),
                    },
                ];
                let mut state = ExecState::new(ExecutionBudget::default(), seg.len());
                let mut adv = |_f: crate::typography::FontId, g: crate::typography::GlyphId| {
                    plain
                        .horizontal_metrics(g)
                        .map(|h| f32::from(h.advance_width) * plain.scale(20.0))
                        .unwrap_or(0.0)
                };
                apply_program(&mut seg, 0, 2, &program, &mut state, &mut adv, None);
                let out_ids: Vec<u16> = seg.iter().map(|i| i.id.0).collect();
                lines.push(format!(
                    "GSUB exec 'fi': in [{f_gid}, {i_gid}] out {out_ids:?} ops={} budget_left={}",
                    state.guard.operations(),
                    4_000_000u64.saturating_sub(state.guard.operations())
                ));
            }
            demo.ot_lines = lines;
        }
        demo
    }
}

impl Default for LabsState {
    fn default() -> Self {
        Self {
            // Direct lab startup (KGA.4 §28): spatial-studio
            // env opens Engine Labs at Graphics (LABS[2])
            // on the Spatial 3D prim scene.
            lab: if super::lab_requests_spatial_studio(
                std::env::var("KAIRUX_GALLERY_LAB").ok().as_deref(),
            ) {
                2
            } else {
                0
            },
            prim: if super::lab_requests_spatial_studio(
                std::env::var("KAIRUX_GALLERY_LAB").ok().as_deref(),
            ) {
                7
            } else {
                0
            },
            prim_count: 1000,
            fractional: false,
            fixed_header: false,
            virtualized: false,
            paint_alt: false,
            layout_alt: false,
            root_counter: 0,
            regional_signal: Signal::new(0),
            show_states: false,
            inspector_on: false,
            unicode_sample: 0,
            font_metrics: FontMetricsDemo::measure(),
            controller: ScrollController::new(ScrollId(2100)),
        }
    }
}

fn row(theme: &MaterialTheme, label: &str, value: String) -> View {
    Text::new(format!("{label}: {value}"))
        .color(theme.colors.on_surface)
        .wrap(crate::TextWrap::Word)
        .build()
}

fn hint(theme: &MaterialTheme, text: &str) -> View {
    Text::new(text.to_string())
        .color(theme.colors.on_surface_variant)
        .wrap(crate::TextWrap::Word)
        .build()
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let _ = app;
    let key = WidgetKey::new("gallery-labs", "state");
    let state = ctx.state::<LabsState>(&key, LabsState::default).clone();
    const LABS: [&str; 8] = [
        "Overview",
        "Scroll",
        "Graphics",
        "Vulkan",
        "Runtime",
        "Layout",
        "Typography",
        "Memory",
    ];
    for (index, _) in LABS.iter().enumerate() {
        let lab = index as u32;
        ctx.bind_button(
            ButtonId(2100 + index as u64),
            key.clone(),
            move |s: &mut LabsState| {
                s.lab = lab;
                true
            },
        );
    }
    let mut selector = Column::new().spacing(4);
    for chunk in LABS.chunks(4) {
        let mut r = Wrap::new().spacing(6);
        for label in chunk.iter() {
            let index = LABS.iter().position(|l| l == label).unwrap_or(0);
            let suffix = if state.lab as usize == index {
                " ●"
            } else {
                ""
            };
            r = r.child(Button::new(format!("{label}{suffix}")).id(ButtonId(2100 + index as u64)));
        }
        selector = selector.child(r.build());
    }
    // Runtime snapshot is converted at commit while Engine
    // Labs is visible (diagnostics-only screen; the toggle in
    // Engine Diagnostics remains the global opt-in).
    ctx.set_runtime_inspection_enabled(true);

    let content = match state.lab {
        1 => scroll_lab(theme, ctx, &state, &key),
        2 => graphics_lab(theme, ctx, &state, &key),
        3 => vulkan_lab(theme, ctx),
        4 => runtime_lab(theme, ctx, &state, &key),
        5 => layout_lab(theme, ctx, &state, &key),
        6 => typography_lab(theme, ctx, &state, &key),
        7 => memory_lab(theme, ctx, &state, &key),
        _ => overview_lab(theme, ctx),
    };

    Column::new()
        .spacing(12)
        .stretch()
        .child(section(
            theme,
            "Engine Labs",
            "Interactive diagnostics over the live engine: every value comes from FrameStats, DiagnosticsInfo or the Runtime & Memory snapshot of the last built frame.",
            selector.build(),
        ))
        .child(content)
        .build()
}

fn overview_lab(theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let d = ctx.diagnostics();
    let mut col = Column::new().spacing(4);
    for (label, value) in [
        ("Backend", d.backend.clone()),
        ("Frame total (last)", fmt_ms(d.frame_total_ms)),
        ("Build (last)", fmt_ms(d.build_ms)),
        ("Event dispatch (last)", fmt_ms(d.event_ms)),
        ("Layout", fmt_ms(d.layout_ms)),
        ("Composition", fmt_ms(d.composition_ms)),
        ("Rasterization", fmt_ms(d.raster_ms)),
        ("Executed plan", d.executed_plan.clone()),
        ("Requested plan", d.requested_plan.clone()),
        ("Fallback reason", d.fallback_reason.clone()),
        (
            "Damage regions / area / full",
            format!(
                "{} / {:.1}% / {}",
                d.damage_regions,
                d.damage_area_percent,
                if d.damage_full { "yes" } else { "no" }
            ),
        ),
        ("Damage pixels", d.damage_pixels.to_string()),
        (
            "Partial raster this frame",
            if d.partial_raster {
                "yes".into()
            } else {
                "no".into()
            },
        ),
        (
            "Scroll-blit applied",
            if d.scroll_blit {
                "yes".into()
            } else {
                "no".into()
            },
        ),
        (
            "Commands scanned/executed/skipped",
            format!(
                "{}/{}/{}",
                d.commands_scanned, d.commands_executed, d.commands_skipped
            ),
        ),
        ("Draw commands", d.draw_commands.to_string()),
        (
            "DisplayList retained",
            format!("{} B", d.display_list_bytes),
        ),
        (
            "Root / regional builds (session)",
            format!(
                "{} / {}",
                d.root_build_executions, d.regional_build_executions
            ),
        ),
        (
            "History median / p95 / p99 (ms)",
            format!(
                "{:.3} / {:.3} / {:.3}",
                d.history_median_ms, d.history_p95_ms, d.history_p99_ms
            ),
        ),
        ("History samples", d.history_count.to_string()),
        (
            "GPU execution (async, attributed)",
            fmt_opt_ms(d.gpu_execution_ms, "unavailable (no valid GPU timestamp)"),
        ),
        (
            "GPU execution submission",
            d.gpu_execution_submission
                .map(|n| n.to_string())
                .unwrap_or_else(|| "unavailable".into()),
        ),
    ] {
        col = col.child(row(theme, label, value));
    }
    section(
        theme,
        "Performance overview",
        "Last-frame and bounded-history metrics from the existing profiler path. GPU execution is asynchronous device time for its submission — never summed with CPU durations and never converted to FPS.",
        col.build(),
    )
}

fn scroll_lab(
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
    state: &LabsState,
    key: &WidgetKey,
) -> View {
    let dy = if state.fractional { 37.5 } else { 37.0 };
    ctx.bind_button(ButtonId(2201), key.clone(), {
        let controller = state.controller.clone();
        move |_s: &mut LabsState| {
            controller.scroll_by_xy(0.0, dy);
            true
        }
    });
    ctx.bind_button(ButtonId(2202), key.clone(), {
        let controller = state.controller.clone();
        move |_s: &mut LabsState| {
            controller.scroll_by_xy(0.0, -dy);
            true
        }
    });
    ctx.bind_button(ButtonId(2203), key.clone(), move |s: &mut LabsState| {
        s.fractional = !s.fractional;
        true
    });
    ctx.bind_button(ButtonId(2204), key.clone(), move |s: &mut LabsState| {
        s.fixed_header = !s.fixed_header;
        true
    });
    ctx.bind_button(ButtonId(2205), key.clone(), move |s: &mut LabsState| {
        s.virtualized = !s.virtualized;
        true
    });
    let mut cards = Column::new().spacing(10);
    for n in 0..30 {
        let content = Column::new()
            .spacing(6)
            .stretch()
            .child(
                Row::new()
                    .spacing(8)
                    .child(
                        Expanded::new(
                            Text::new(format!("Scroll card {n}"))
                                .style(theme.typography.label)
                                .color(theme.colors.on_surface)
                                .build(),
                        )
                        .build(),
                    )
                    .child(
                        Text::new(format!("{}%", 20 + (n * 7) % 80))
                            .style(theme.typography.supporting)
                            .color(theme.colors.on_surface_variant)
                            .build(),
                    )
                    .build(),
            )
            .child(
                LinearProgressIndicator::new(((n * 13) % 100) as f32 / 100.0)
                    .progress_color(theme.colors.primary)
                    .track_color(theme.colors.primary_container)
                    .build(),
            )
            .build();
        cards = cards.child(Card::new().themed(theme).child(content).build());
    }
    let mut list_col = Column::new().spacing(8);
    if state.fixed_header {
        list_col = list_col.child(
            Text::new("Fixed header (does not scroll)")
                .style(theme.typography.title)
                .color(theme.colors.on_surface)
                .build(),
        );
    }
    if state.virtualized {
        let ink = theme.colors.on_surface;
        let muted = theme.colors.on_surface_variant;
        list_col = list_col.child(
            crate::widgets::VirtualList::new(
                WidgetKey::new("gallery-labs", "virtual"),
                ScrollId(2102),
            )
            .item_count(10_000)
            .item_height(56)
            .height(200)
            .overscan(2)
            .item_builder(move |index, _ctx| {
                Row::new()
                    .spacing(8)
                    .child(Text::new(format!("Virtual item {index}")).color(ink))
                    .child(crate::widgets::Spacer::new())
                    .child(Text::new(format!("{}%", (index * 7) % 100)).color(muted))
                    .build()
            })
            .build(ctx),
        );
    } else {
        list_col = list_col.child(
            crate::widgets::SizedBox::new()
                .height(200)
                .child(
                    crate::widgets::ScrollView::new(ScrollId(2101))
                        .controller(state.controller.clone())
                        .child(cards.build()),
                )
                .build(),
        );
    }

    let d = ctx.diagnostics();
    let mut col = Column::new().spacing(4);
    for (label, value) in [
        (
            "Scroll-blit applied",
            if d.scroll_blit {
                "yes".into()
            } else {
                "no".into()
            },
        ),
        ("Executed plan", d.executed_plan.clone()),
        ("Fallback reason", d.fallback_reason.clone()),
        (
            "Damage regions / area / full",
            format!(
                "{} / {:.1}% / {}",
                d.damage_regions,
                d.damage_area_percent,
                if d.damage_full { "yes" } else { "no" }
            ),
        ),
        ("Damage pixels", d.damage_pixels.to_string()),
        (
            "Commands executed/skipped",
            format!("{}/{}", d.commands_executed, d.commands_skipped),
        ),
        ("Raster (last)", fmt_ms(d.raster_ms)),
        ("Frame total (last)", fmt_ms(d.frame_total_ms)),
    ] {
        col = col.child(row(theme, label, value));
    }
    col = col
        .child(
            Wrap::new()
                .spacing(6)
                .child(Button::new(format!("Scroll +{dy}")).id(ButtonId(2201)))
                .child(Button::new(format!("Scroll -{dy}")).id(ButtonId(2202)))
                .build(),
        )
        .child(
            Wrap::new()
                .spacing(6)
                .child(
                    Button::new(if state.fractional {
                        "Step 37.5 (fractional)"
                    } else {
                        "Step 37 (integer)"
                    })
                    .id(ButtonId(2203)),
                )
                .child(
                    Button::new(if state.fixed_header {
                        "Fixed header: ON"
                    } else {
                        "Fixed header: OFF"
                    })
                    .id(ButtonId(2204)),
                )
                .child(
                    Button::new(if state.virtualized {
                        "Virtualized: ON (drag it)"
                    } else {
                        "Virtualized: OFF"
                    })
                    .id(ButtonId(2205)),
                )
                .build(),
        )
        .child(list_col.build());
    section(
        theme,
        "Scroll reuse lab",
        "Real ScrollView over shadowed cards. Integer steps are scroll-blit eligible when command sequences match under translation; fractional steps, fixed headers and content changes exercise damage/fallback. Virtualized matching limits from KPA-II.5 apply to large lists.",
        col.build(),
    )
}

struct PrimScene {
    kind: u32,
    count: usize,
    // Spatial Studio camera snapshot (kind 7 only).
    yaw: f32,
    pitch: f32,
    dist: f32,
    ortho: bool,
    selected: Option<u64>,
    scenario: u32,
    instance_count: u32,
    depth_offset: f32,
    /// Native mode: paint the readback bridge when present.
    native: bool,
    preview: Option<Vec<u8>>,
}

impl CustomPaint for PrimScene {
    fn measure(&self) -> (usize, usize) {
        (460, 240)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        if self.kind == 7 {
            // Spatial Studio (KGA.3/KGA.4): validated mesh
            // resources in a real SpatialScene. Native mode
            // paints the previous frame's production-render
            // readback through the labeled temporary bridge
            // (run-length rects; KGA.5 owns composition);
            // CPU mode wireframes through the Camera +
            // Viewport mapping via the 2D Canvas (CPU
            // mathematical projection, NOT native GPU 3D
            // rendering). Tap picks; drag orbits.
            use crate::core::spatial::Vec3;
            if self.native
                && let Some(rgba) = &self.preview
                && rgba.len() == 460 * 240 * 4
            {
                for y in 0..240usize {
                    let mut x = 0usize;
                    while x < 460 {
                        let i = (y * 460 + x) * 4;
                        let c = [rgba[i], rgba[i + 1], rgba[i + 2]];
                        let mut x2 = x + 1;
                        while x2 < 460 {
                            let j = (y * 460 + x2) * 4;
                            if [rgba[j], rgba[j + 1], rgba[j + 2]] != c {
                                break;
                            }
                            x2 += 1;
                        }
                        canvas.draw_rect(
                            Rect::new(x as f32, y as f32, (x2 - x) as f32, 1.0),
                            &Paint::solid(Color(c[0], c[1], c[2])),
                        );
                        x = x2;
                    }
                }
                return;
            }
            let Some((mut camera, viewport)) =
                spatial_demo_camera(self.yaw, self.pitch, self.dist, self.ortho)
            else {
                return;
            };
            let Some(derived) = camera.derived() else {
                return;
            };
            let (resources, scene, _, _) =
                spatial_demo_scene(self.scenario, self.instance_count, self.depth_offset);
            let to_px = |p: Vec3| -> Option<crate::Point> {
                derived.project_to_viewport(&viewport, p).map(|(pt, _)| pt)
            };
            let packet = scene.prepare(&resources, Some(&derived.frustum));
            for entry in packet.eligible() {
                let Some(mesh) = resources.get(entry.mesh) else {
                    continue;
                };
                let selected = self.selected == Some(entry.instance.0);
                let paint = if selected {
                    Paint::stroke(Color(205, 80, 0), 2.5)
                } else {
                    Paint::stroke(Color(30, 30, 30), 1.5)
                };
                let world: Vec<Vec3> = mesh
                    .positions
                    .iter()
                    .map(|p| entry.transform.apply_point(*p))
                    .collect();
                let mut drawn: Vec<(u32, u32)> = Vec::new();
                for tri in mesh.indices.as_chunks::<3>().0 {
                    for &(a, b) in &[(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                        let key = (a.min(b), a.max(b));
                        if drawn.contains(&key) {
                            continue;
                        }
                        drawn.push(key);
                        if let (Some(pa), Some(pb)) =
                            (to_px(world[a as usize]), to_px(world[b as usize]))
                        {
                            canvas.draw_line(pa, pb, &paint);
                        }
                    }
                }
            }
            // Camera basis axes at the origin (length 2),
            // projected through the same viewport mapping.
            let origin = to_px(Vec3::ZERO);
            for (axis, color) in [
                (derived.right, Color(220, 60, 60)),
                (derived.up, Color(40, 180, 80)),
                (derived.backward, Color(60, 80, 230)),
            ] {
                let end = to_px(axis * 2.0);
                if let (Some(o), Some(e)) = (origin, end) {
                    canvas.draw_line(o, e, &Paint::stroke(color, 2.5));
                }
            }
            return;
        }
        if self.kind == 6 {
            // KMF.3 affine demos: same geometry twice under
            // diag(4, 1) — top row historical Device scalar
            // width, second row Local geometric outlines.
            let draw_strokes = |canvas: &mut dyn PaintSink, space: crate::StrokeSpace| {
                let p = Paint::stroke(Color(30, 30, 30), 2.0).with_stroke_space(space);
                canvas.draw_line(Point::new(10.0, 0.0), Point::new(10.0, 30.0), &p);
                canvas.draw_line(Point::new(20.0, 15.0), Point::new(45.0, 15.0), &p);
                let mut l = crate::Path::new();
                l.move_to(Point::new(54.0, 28.0));
                l.line_to(Point::new(54.0, 6.0));
                l.line_to(Point::new(68.0, 6.0));
                canvas.draw_path(&l, &p);
                let cap = p.with_cap(crate::StrokeCap::Round);
                canvas.draw_line(Point::new(78.0, 15.0), Point::new(86.0, 15.0), &cap);
            };
            canvas.save();
            canvas.translate(crate::Vector::new(6.0, 12.0));
            canvas.scale(4.0, 1.0);
            draw_strokes(canvas, crate::StrokeSpace::Device);
            canvas.restore();
            canvas.save();
            canvas.translate(crate::Vector::new(6.0, 68.0));
            canvas.scale(4.0, 1.0);
            draw_strokes(canvas, crate::StrokeSpace::Local);
            canvas.restore();
            // Radial gradient under scale(2, 1): direct fill
            // (left) vs the same definition as an opacity
            // mask over white (right) must coincide.
            let stops = vec![
                crate::GradientStop::new(0.0, Color(255, 255, 255)),
                crate::GradientStop::new(1.0, Color(30, 60, 200)),
            ];
            let direct = Paint {
                brush: crate::Brush::radial(Point::new(28.0, 22.0), 20.0, stops.clone()),
                ..Paint::default()
            };
            canvas.save();
            canvas.translate(crate::Vector::new(6.0, 128.0));
            canvas.scale(2.0, 1.0);
            canvas.draw_rect(Rect::new(0.0, 0.0, 56.0, 44.0), &direct);
            canvas.restore();
            canvas.save();
            canvas.translate(crate::Vector::new(230.0, 128.0));
            canvas.scale(2.0, 1.0);
            canvas.draw_rect(
                Rect::new(0.0, 0.0, 56.0, 44.0),
                &Paint::solid(Color(10, 10, 10)),
            );
            canvas.push_opacity_mask(&crate::OpacityMask::radial_gradient(
                Point::new(28.0, 22.0),
                20.0,
                vec![
                    crate::GradientStop::new(0.0, Color(255, 255, 255)),
                    crate::GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
                ],
            ));
            canvas.save_layer_with_bounds(
                Rect::new(-4.0, -4.0, 64.0, 52.0),
                &crate::LayerOptions::default(),
            );
            canvas.draw_rect(
                Rect::new(0.0, 0.0, 56.0, 44.0),
                &Paint::solid(Color(255, 255, 255)),
            );
            canvas.restore_layer();
            canvas.pop_opacity_mask();
            canvas.restore();
            return;
        }
        let solid = Paint::solid(Color(40, 110, 220));
        let stroke = Paint {
            style: crate::PaintStyle::Stroke,
            stroke_width: 3.0,
            ..Paint::solid(Color(30, 30, 30))
        };
        let cols = 24usize;
        for i in 0..self.count {
            let gx = (i % cols) as f32;
            let gy = (i / cols) as f32;
            let x = 16.0 + gx * 19.0;
            let y = 16.0 + gy * 19.0;
            match self.kind {
                0 => canvas.draw_circle(Point::new(x, y), 6.0, &solid),
                1 => canvas.draw_ellipse(Point::new(x, y), 8.0, 4.0, &solid),
                2 => canvas.draw_line(Point::new(x - 8.0, y), Point::new(x + 8.0, y), &stroke),
                3 => canvas.draw_line(Point::new(x, y - 8.0), Point::new(x, y + 8.0), &stroke),
                4 => canvas.draw_line(
                    Point::new(x - 6.0, y - 6.0),
                    Point::new(x + 6.0, y + 6.0),
                    &stroke,
                ),
                _ => {
                    canvas.save();
                    canvas.translate(crate::Vector::new(x, y));
                    canvas.rotate(0.4);
                    canvas.clip_rect(Rect::new(-9.0, -9.0, 18.0, 18.0));
                    canvas.draw_rect(
                        Rect::new(-14.0, -14.0, 28.0, 28.0),
                        &Paint {
                            brush: crate::Brush::LinearGradient {
                                from: Point::new(-14.0, -14.0),
                                to: Point::new(14.0, 14.0),
                                top: Color(220, 60, 40),
                                bottom: Color(40, 80, 220),
                            },
                            ..Paint::default()
                        },
                    );
                    canvas.restore();
                }
            }
        }
    }
}

fn graphics_lab(
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
    state: &LabsState,
    key: &WidgetKey,
) -> View {
    const KINDS: [&str; 8] = [
        "Circles",
        "Ellipses",
        "Lines H",
        "Lines V",
        "Lines diag",
        "Grad+clip+rot",
        "Stroke affine",
        "Spatial 3D",
    ];
    for (index, _) in KINDS.iter().enumerate() {
        let prim = index as u32;
        ctx.bind_button(
            ButtonId(2300 + index as u64),
            key.clone(),
            move |s: &mut LabsState| {
                s.prim = prim;
                true
            },
        );
    }
    for (index, count) in [100usize, 1000, 10000].into_iter().enumerate() {
        ctx.bind_button(
            ButtonId(2310 + index as u64),
            key.clone(),
            move |s: &mut LabsState| {
                s.prim_count = count;
                true
            },
        );
    }
    // Spatial Studio state (KGA.3): observed camera/pick
    // signals, build-time picking against the real scene.
    // (Obtained before diagnostics(), whose borrow is held
    // by the rows below.)
    let studio = ctx
        .state::<SpatialStudioState>(&WidgetKey::new("gallery-labs", "spatial-studio"), || {
            SpatialStudioState::default()
        })
        .clone();
    let cam_yaw = ctx.observe(&studio.yaw);
    let cam_pitch = ctx.observe(&studio.pitch);
    let cam_dist = ctx.observe(&studio.dist);
    let cam_ortho = ctx.observe(&studio.ortho);
    let pick_point = ctx.observe(&studio.pick);
    let scenario = ctx.observe(&studio.scenario);
    let native_mode = ctx.observe(&studio.native);
    let cull_enabled = ctx.observe(&studio.cull_enabled);
    let instance_count = ctx.observe(&studio.instance_count);
    let depth_reversed = ctx.observe(&studio.depth_reversed);
    let depth_offset = ctx.observe(&studio.depth_offset);
    let (studio_scene, mut studio_camera) = (
        spatial_demo_scene(scenario, instance_count, depth_offset),
        spatial_demo_camera(cam_yaw, cam_pitch, cam_dist, cam_ortho),
    );
    let studio_derived = studio_camera
        .as_mut()
        .and_then(|(camera, _)| camera.derived());
    let studio_viewport = studio_camera.as_ref().map(|(_, vp)| *vp);
    // Native preview from the previous frame (KGA.4 bridge).
    let preview_pixels: Option<Vec<u8>> = ctx
        .spatial_preview()
        .and_then(|outcome| outcome.pixels.clone());
    let (pick_status_text, pick_selected): (String, Option<u64>) =
        match (pick_point, studio_derived, studio_viewport) {
            (Some((px, py)), Some(derived), Some(viewport)) => {
                match derived.picking_ray_range(&viewport, crate::Point::new(px, py)) {
                    Some((ray, range)) => {
                        let (resources, scene, cube_inst, tri_inst) = &studio_scene;
                        // Correct oblique range (KRA.2 §7):
                        // near->far distance along THIS ray.
                        let budgets = crate::PickBudgets {
                            max_t: Some(range),
                            ..Default::default()
                        };
                        let report = scene.pick(resources, &ray, &budgets);
                        let ordinal = |id: crate::InstanceId| {
                            if id == *cube_inst {
                                "cube"
                            } else if id == *tri_inst {
                                "triangle"
                            } else {
                                "?"
                            }
                        };
                        match report.hit {
                            Some(hit) => (
                                format!(
                                    "pick=hit {} tri={} t={:.2} cand={} tested={}",
                                    ordinal(hit.instance),
                                    hit.triangle_index,
                                    hit.t,
                                    report.candidates,
                                    report.tested_triangles,
                                ),
                                Some(hit.instance.0),
                            ),
                            None => (
                                format!(
                                    "pick={:?} cand={} tested={}",
                                    report.status, report.candidates, report.tested_triangles,
                                ),
                                None,
                            ),
                        }
                    }
                    None => ("pick=outside-viewport".to_string(), None),
                }
            }
            (Some(_), _, _) => ("pick=no-camera".to_string(), None),
            (None, _, _) => ("pick=none (tap scene)".to_string(), None),
        };
    // Register the native production request for backend
    // execution after this build commits (KGA.4). The
    // readback bridge is temporary presentation plumbing;
    // KGA.5 owns zero-copy composition.
    if native_mode && state.prim == 7 {
        // Parameter-change guard: identical builds must
        // not re-register (the preview arrives next build;
        // re-registering would loop execute->rebuild).
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for v in [
            cam_yaw.to_bits(),
            cam_pitch.to_bits(),
            cam_dist.to_bits(),
            depth_offset.to_bits(),
        ] {
            hash ^= u64::from(v);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= (u64::from(scenario) << 32) | u64::from(instance_count);
        hash ^= (u64::from(cam_ortho) << 8)
            | (u64::from(cull_enabled) << 9)
            | (u64::from(depth_reversed) << 10);
        if studio.req_hash.get() != hash {
            studio.req_hash.set(hash);
            if let (Some(derived), Some(viewport)) = (studio_derived, studio_viewport) {
                let (resources, scene, _, _) = &studio_scene;
                let mut packet = scene.prepare(
                    resources,
                    if cull_enabled {
                        Some(&derived.frustum)
                    } else {
                        None
                    },
                );
                if depth_reversed && scenario == 1 {
                    packet.entries.reverse();
                }
                let (resources, _scene, _, _) = studio_scene;
                ctx.request_spatial(crate::SpatialRenderRequest {
                    resources,
                    packet,
                    camera: derived,
                    viewport,
                    clear_color: [0.95, 0.96, 0.98, 1.0],
                    readback: true,
                    max_uploads_per_frame: 8,
                });
            }
        }
    }
    // Owned clone: widget callbacks below need &mut ctx
    // while these rows read diagnostics.
    let d = ctx.diagnostics().clone();
    let mut kind_row = Wrap::new().spacing(6);
    for (index, label) in KINDS.iter().enumerate() {
        kind_row = kind_row.child(Button::new(*label).id(ButtonId(2300 + index as u64)));
    }
    let mut col = Column::new().spacing(6);
    col = col
        .child(kind_row.build())
        .child(
            Wrap::new()
                .spacing(6)
                .child(Button::new("100").id(ButtonId(2310)))
                .child(Button::new("1,000").id(ButtonId(2311)))
                .child(Button::new("10,000").id(ButtonId(2312)))
                .build(),
        )
        .child(
            crate::widgets::SizedBox::new()
                .height(240)
                .child(if state.prim == 7 {
                    // Spatial Studio interaction: tap picks,
                    // drag orbits (KGA.3). Callbacks write
                    // the studio Signals; the next rebuild
                    // re-derives camera + picking.
                    let pick_signal = studio.pick.clone();
                    let yaw_signal = studio.yaw.clone();
                    let pitch_signal = studio.pitch.clone();
                    GestureDetector::new()
                        .key(WidgetKey::new("gallery-labs", "spatial-studio-gesture"))
                        .on_tap(move |event| {
                            pick_signal.set(Some(event.position));
                        })
                        .on_pan_update(move |event| {
                            let next_yaw =
                                (yaw_signal.get() + event.delta.0 * 0.005).rem_euclid(6.283_185_5);
                            yaw_signal.set(next_yaw);
                            let next_pitch =
                                (pitch_signal.get() + event.delta.1 * 0.005).clamp(-1.4, 1.4);
                            pitch_signal.set(next_pitch);
                        })
                        .child(Custom::from_paint(PrimScene {
                            kind: state.prim,
                            count: state.prim_count,
                            yaw: cam_yaw,
                            pitch: cam_pitch,
                            dist: cam_dist,
                            ortho: cam_ortho,
                            selected: pick_selected,
                            scenario,
                            instance_count,
                            depth_offset,
                            native: native_mode,
                            preview: preview_pixels.clone(),
                        }))
                        .build(ctx)
                } else {
                    Custom::from_paint(PrimScene {
                        kind: state.prim,
                        count: state.prim_count,
                        yaw: 0.0,
                        pitch: 0.0,
                        dist: 6.5,
                        ortho: false,
                        selected: None,
                        scenario: 0,
                        instance_count: 100,
                        depth_offset: 1.2,
                        native: false,
                        preview: None,
                    })
                    .build()
                })
                .build(),
        )
        .child({
            // Spatial Studio controls (KGA.3): orbit, zoom,
            // reset, projection toggle — all write the same
            // Signals the gestures use.
            let yaw_s = studio.yaw.clone();
            let pitch_s = studio.pitch.clone();
            let dist_s = studio.dist.clone();
            let ortho_s = studio.ortho.clone();
            Wrap::new()
                .spacing(6)
                .child(Button::new("Orbit L").callback(ctx, "spatial-orbit-l", move || {
                    yaw_s.set((yaw_s.get() - 0.2).rem_euclid(6.283_185_5));
                }))
                .child(Button::new("Orbit R").callback(ctx, "spatial-orbit-r", {
                    let yaw_s = studio.yaw.clone();
                    move || {
                        yaw_s.set((yaw_s.get() + 0.2).rem_euclid(6.283_185_5));
                    }
                }))
                .child(Button::new("Orbit U").callback(ctx, "spatial-orbit-u", move || {
                    pitch_s.set((pitch_s.get() + 0.15).clamp(-1.4, 1.4));
                }))
                .child(Button::new("Orbit D").callback(ctx, "spatial-orbit-d", {
                    let pitch_s = studio.pitch.clone();
                    move || {
                        pitch_s.set((pitch_s.get() - 0.15).clamp(-1.4, 1.4));
                    }
                }))
                .child(Button::new("Zoom +").callback(ctx, "spatial-zoom-in", move || {
                    dist_s.set((dist_s.get() * 0.85).clamp(2.5, 20.0));
                }))
                .child(Button::new("Zoom -").callback(ctx, "spatial-zoom-out", {
                    let dist_s = studio.dist.clone();
                    move || {
                        dist_s.set((dist_s.get() * 1.18).clamp(2.5, 20.0));
                    }
                }))
                .child(Button::new("Reset view").callback(ctx, "spatial-reset", {
                    let yaw_s = studio.yaw.clone();
                    let pitch_s = studio.pitch.clone();
                    let dist_s = studio.dist.clone();
                    move || {
                        yaw_s.set(0.7);
                        pitch_s.set(0.45);
                        dist_s.set(6.5);
                    }
                }))
                .child(Button::new(if cam_ortho { "Ortho" } else { "Persp" }).callback(
                    ctx,
                    "spatial-proj",
                    move || {
                        ortho_s.set(!ortho_s.get());
                    },
                ))
                .build()
        })
        .child({
            // Spatial Studio scenarios + mode (KGA.4):
            // Indexed / Depth / Instance / Culling labs,
            // native-vs-CPU presentation, instance scale,
            // frustum-cull toggle, depth-lab order/offset.
            let scenario_s = studio.scenario.clone();
            let native_s = studio.native.clone();
            let cull_s = studio.cull_enabled.clone();
            let count_s = studio.instance_count.clone();
            let reversed_s = studio.depth_reversed.clone();
            let offset_s = studio.depth_offset.clone();
            Column::new()
                .spacing(6)
                .child(
                    Wrap::new()
                        .spacing(6)
                        .child(Button::new("Indexed Mesh").callback(ctx, "spatial-sc0", {
                            let s = scenario_s.clone();
                            move || { s.set(0); }
                        }))
                        .child(Button::new("Depth Lab").callback(ctx, "spatial-sc1", {
                            let s = scenario_s.clone();
                            move || { s.set(1); }
                        }))
                        .child(Button::new("Instance Lab").callback(ctx, "spatial-sc2", {
                            let s = scenario_s.clone();
                            move || { s.set(2); }
                        }))
                        .child(Button::new("Culling Lab").callback(ctx, "spatial-sc3", {
                            let s = scenario_s.clone();
                            move || { s.set(3); }
                        }))
                        .child(
                            Button::new(if native_mode { "Native GPU" } else { "CPU wireframe" })
                                .callback(ctx, "spatial-mode", move || {
                                    native_s.set(!native_s.get());
                                }),
                        )
                        .build(),
                )
                .child(
                    Wrap::new()
                        .spacing(6)
                        .child(Button::new("100 instances").callback(ctx, "spatial-n100", {
                            let s = count_s.clone();
                            move || { s.set(100); }
                        }))
                        .child(Button::new("1,000").callback(ctx, "spatial-n1000", {
                            let s = count_s.clone();
                            move || { s.set(1000); }
                        }))
                        .child(Button::new("10,000").callback(ctx, "spatial-n10000", {
                            let s = count_s.clone();
                            move || { s.set(10_000); }
                        }))
                        .child(
                            Button::new(if cull_enabled { "Cull: on" } else { "Cull: off" })
                                .callback(ctx, "spatial-cull", move || {
                                    cull_s.set(!cull_s.get());
                                }),
                        )
                        .child(
                            Button::new(if depth_reversed {
                                "Order: reversed"
                            } else {
                                "Order: normal"
                            })
                            .callback(ctx, "spatial-order", move || {
                                reversed_s.set(!reversed_s.get());
                            }),
                        )
                        .child(Button::new("Depth +").callback(ctx, "spatial-dplus", {
                            let s = offset_s.clone();
                            move || { s.set((s.get() + 0.4).clamp(0.1, 2.5)); }
                        }))
                        .child(Button::new("Depth -").callback(ctx, "spatial-dminus", {
                            let s = offset_s.clone();
                            move || { s.set((s.get() - 0.4).clamp(0.1, 2.5)); }
                        }))
                        .build(),
                )
                .build()
        })
        .child({
            // KMF.4 tessellation diagnostics (real engine
            // flattening): segment counts and budget flags.
            use crate::engine::raster::curves::{
                FLATNESS_TOLERANCE, MAX_TOTAL_SEGMENTS, flatten_detailed,
            };
            let mut circle = crate::Path::new();
            circle.add_circle(crate::Point::new(300.0, 300.0), 280.0);
            let flat = flatten_detailed(
                &circle,
                crate::Transform2D::IDENTITY,
                1.0,
                MAX_TOTAL_SEGMENTS,
            );
            let mut huge = crate::Path::new();
            huge.move_to(crate::Point::new(0.0, 0.0));
            huge.cubic_to(
                crate::Point::new(0.0, 1e7),
                crate::Point::new(1e7, -1e7),
                crate::Point::new(1e7, 0.0),
            );
            let huge_flat = flatten_detailed(
                &huge,
                crate::Transform2D::IDENTITY,
                1.0,
                MAX_TOTAL_SEGMENTS,
            );
            let theta = |r: f64| 4.0 * (f64::from(FLATNESS_TOLERANCE) / (2.0 * r)).sqrt().asin();
            let steps_1000 = (std::f64::consts::PI / theta(1000.0)).ceil() as usize;
            row(
                theme,
                "Tessellation (KMF.4)",
                format!(
                    "circle r280 segments={} depth_limited={} budget_limited={} tol={} | huge-cubic depth_limited={} | arc r1000 steps~{steps_1000} (tol {})",
                    flat.segment_count,
                    flat.depth_limited,
                    flat.budget_limited,
                    FLATNESS_TOLERANCE,
                    huge_flat.depth_limited,
                    FLATNESS_TOLERANCE,
                ),
            )
        })
        .child({
            // KMF.9 spatial diagnostics (real calls):
            // inverse residual of a perspective matrix,
            // a ray-AABB hit, and an orient3d sign.
            use crate::core::spatial::{
                Aabb3d, Ray3D, Vec3, look_at_rh, orient3d_sign, perspective_rh, ray_aabb_t,
            };
            let view = look_at_rh(
                Vec3::new(3.5, 2.5, 5.0),
                Vec3::ZERO,
                Vec3::UNIT_Y,
            )
            .unwrap();
            let proj = perspective_rh(1.0, 460.0 / 220.0, 0.1, 100.0).unwrap();
            let m = proj * view;
            let residual = {
                let inv = m.inverse().unwrap();
                let prod = m * inv;
                let mut worst = 0.0f64;
                for c in 0..4 {
                    for r in 0..4 {
                        let expect = if c == r { 1.0 } else { 0.0 };
                        worst = worst.max(
                            (f64::from(prod.col(c).component(r)) - expect).abs(),
                        );
                    }
                }
                worst
            };
            let aabb = Aabb3d::from_min_max(
                Vec3::new(-1.0, -1.0, -1.0),
                Vec3::new(1.0, 1.0, 1.0),
            )
            .unwrap();
            let ray = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
            let hit = ray_aabb_t(&ray, &aabb);
            let orient = orient3d_sign(
                Vec3::ZERO,
                Vec3::UNIT_X,
                Vec3::UNIT_Y,
                Vec3::UNIT_Z,
            );
            // KGA.1 resource/scene diagnostics (real calls):
            // one shared cube mesh, two instances, prepared
            // packet counters and world bounds.
            use crate::core::mesh::fixtures;
            use crate::core::spatial::{Affine3D, Quat};
            use crate::{SpatialResources, SpatialScene};
            let mut resources = SpatialResources::new();
            let cube = resources.insert(fixtures::cube()).unwrap();
            let mesh = resources.get(cube).unwrap();
            let mut scene = SpatialScene::new();
            let q = Quat::from_axis_angle(Vec3::new(1.0, 1.0, 0.0), 0.8).unwrap();
            scene
                .add_instance(&resources, cube, Affine3D::from_rotation_quat(q), true)
                .unwrap();
            scene
                .add_instance(&resources, cube, Affine3D::from_translation(Vec3::new(3.0, 0.0, 0.0)), false)
                .unwrap();
            let packet = scene.prepare(&resources, None);
            let world = packet.entries[0].world_aabb.unwrap();
            let gens = scene.generations();
            row(
                theme,
                "Spatial (KMF.9/KGA.1)",
                format!(
                    "invres={residual:.2e} orient3d={orient} ray-aabb={hit:?} meshes={} verts={} idx={} inst={} bytes={} resgen={} scenegen={}/{}/{} elig={} bounds=[{:.1},{:.1}]..[{:.1},{:.1}] gpu-meshes={} gpu-vtx={}B gpu-idx={}B uploads={} depthfmt={} target={}x{}({}B) cam=yaw{:.2} pitch{:.2} dist{:.1} {} {}",
                    resources.live_count(),
                    mesh.vertex_count(),
                    mesh.index_count(),
                    scene.instance_count(),
                    resources.retained_bytes(),
                    resources.generation(),
                    gens.structure,
                    gens.transforms,
                    gens.visibility,
                    packet.eligible_count(),
                    world.min.x,
                    world.min.y,
                    world.max.x,
                    world.max.y,
                    d.spatial_meshes,
                    d.spatial_vertex_bytes,
                    d.spatial_index_bytes,
                    d.spatial_uploads,
                    d.spatial_depth_format,
                    d.spatial_target_width,
                    d.spatial_target_height,
                    d.spatial_target_bytes,
                    cam_yaw,
                    cam_pitch,
                    cam_dist,
                    if cam_ortho { "ortho" } else { "persp" },
                    pick_status_text,
                ),
            )
        })
        .child({
            // Spatial Studio (KGA.2/KGA.4): live counters
            // through DiagnosticsInfo plus the previous
            // frame's native production outcome via the
            // request channel. Ordinary builds without a
            // request read idle/zero honestly.
            let native_text = match ctx.spatial_preview() {
                Some(outcome) if outcome.rendered => format!(
                    "native drawn={} tris={} draws={} uploads={} defer={} stale={} hits={} miss={} prep={}us rec={}us wait={}us gpu=n/a",
                    outcome.stats.drawn_instances,
                    outcome.stats.triangles,
                    outcome.stats.draw_calls,
                    outcome.stats.uploads,
                    outcome.stats.deferred_uploads,
                    outcome.stats.stale_skipped,
                    outcome.stats.cache_hits,
                    outcome.stats.cache_misses,
                    outcome.stats.prep_us,
                    outcome.stats.record_submit_us,
                    outcome.stats.fence_wait_us,
                ),
                Some(outcome) => format!(
                    "native unavailable: {}",
                    outcome.reason.as_deref().unwrap_or("unknown")
                ),
                None => "native=idle (mutating the scene registers a request)".to_string(),
            };
            row(
                theme,
                "Spatial Studio (KGA.2/KGA.4)",
                format!(
                    "gpu meshes={} vtx={}B idx={}B uploads={} retired={}B depthfmt={} target={}x{}({}B) backend={} {}",
                    d.spatial_meshes,
                    d.spatial_vertex_bytes,
                    d.spatial_index_bytes,
                    d.spatial_uploads,
                    d.spatial_retired_bytes,
                    d.spatial_depth_format,
                    d.spatial_target_width,
                    d.spatial_target_height,
                    d.spatial_target_bytes,
                    if d.spatial_meshes > 0 { "native-vulkan" } else { "idle (no spatial consumer in 2D frames)" },
                    native_text,
                ),
            )
        })
        .child(row(theme, "Raster (last)", fmt_ms(d.raster_ms)))
        .child({
            // KMF.1/KMF.2 live math checks (real calls).
            let big = crate::Vector::new(1e20, 1e20).normalized();
            let tiny = crate::Vector::new(1e-30, -1e-30).normalized();
            let inv = crate::Transform2D::from_scale(1e20, 1e20).inverse();
            let mut origin_path = crate::Path::new();
            origin_path.move_to(crate::Point::new(0.0, 0.0));
            origin_path.line_to(crate::Point::new(5.0, 5.0));
            let b = origin_path.bounds();
            row(
                theme,
                "Math checks (KMF.1/2)",
                format!(
                    "norm(1e20)={big:?} norm(1e-30)={tiny:?} inv(scale1e20).a={:?} origin_bounds=({}, {}, {}, {})",
                    inv.map(|t| t.a),
                    b.x, b.y, b.width, b.height
                ),
            )
        })
        .child({
            // KMF.6A/6B live math checks (real calls): the
            // true overdamped response lags the critical
            // one, and a 350 ms PingPong advance at 100 ms
            // duration lands mid-return-trip.
            use crate::widgets::{
                AnimationController, AnimationSpec, Curve, Repeat,
            };
            use std::time::Duration;
            let over = Curve::spring(3.0, 1.5).transform(0.1);
            let crit = Curve::spring(3.0, 1.0).transform(0.1);
            let pingpong = AnimationController::new(AnimationSpec::repeating(
                Duration::from_millis(100),
                Curve::Linear,
                Repeat::PingPong,
            ));
            pingpong.play();
            pingpong.advance(Duration::from_millis(350));
            row(
                theme,
                "Math checks (KMF.6/7)",
                format!(
                    "spring z1.5@0.1={over:.3} z1@0.1={crit:.3} pingpong350ms={:.2} dir{}",
                    pingpong.progress(),
                    pingpong.direction()
                ),
            )
        })
        .child({
            // KMF.3 live math checks (real calls): reference
            // perpendicular widths under diag(4, 1) for a
            // width-2 stroke, and a radial mask sample that
            // must match direct local-space evaluation.
            let a = crate::Transform2D::from_scale(4.0, 1.0);
            let det = a.determinant().abs();
            let len_of = |t: crate::Vector| {
                let p = a.map_point(crate::Point::new(t.x, t.y));
                let o = a.map_point(crate::Point::new(0.0, 0.0));
                crate::Vector::new(p.x - o.x, p.y - o.y).length()
            };
            let w = 2.0f32;
            let vert = w * det / len_of(crate::Vector::new(0.0, 1.0));
            let horiz = w * det / len_of(crate::Vector::new(1.0, 0.0));
            let mask = crate::OpacityMask::Gradient(
                Paint {
                    brush: crate::Brush::radial(
                        crate::Point::new(0.0, 0.0),
                        10.0,
                        vec![
                            crate::GradientStop::new(0.0, Color(255, 255, 255)),
                            crate::GradientStop::with_alpha(
                                1.0,
                                Color(255, 255, 255),
                                0,
                            ),
                        ],
                    ),
                    ..Paint::default()
                },
                a,
            );
            let mid = mask.sample_alpha(crate::Point::new(20.0, 0.0));
            row(
                theme,
                "Math checks (KMF.3)",
                format!(
                    "diag(4,1) w=2 local vert={vert:.1} horiz={horiz:.1} device={:.1} radialmask@20={mid}",
                    w * det.sqrt()
                ),
            )
        })
        .child(row(theme, "Composition (last)", fmt_ms(d.composition_ms)))
        .child(row(theme, "Frame total (last)", fmt_ms(d.frame_total_ms)))
        .child(row(theme, "Draw commands", d.draw_commands.to_string()));
    section(
        theme,
        "CPU graphics lab",
        "Live CustomPaint primitives through the real rasterizer. Circles/ellipses keep the general tessellated path (accepted AA contract); axis-aligned strokes take the rect fast path (KPA-II.5).",
        col.build(),
    )
}

fn vulkan_lab(theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let d = ctx.diagnostics();
    let mut col = Column::new().spacing(4);
    for (label, value) in [
        (
            "Vulkan available",
            if d.gpu_available {
                "yes".into()
            } else {
                "no".into()
            },
        ),
        ("Device", d.gpu_device_name.clone()),
        ("Device type", d.gpu_device_type.clone()),
        ("API", d.gpu_api_version.clone()),
        ("Compute limits", d.gpu_compute_limits.clone()),
        ("Backend", d.backend.clone()),
        ("Present mode", d.gpu_present_mode.clone()),
        ("Swapchain images", d.gpu_swapchain_images.to_string()),
        (
            "GPU execution (async, attributed)",
            fmt_opt_ms(d.gpu_execution_ms, "unavailable"),
        ),
        (
            "Execution submission",
            d.gpu_execution_submission
                .map(|n| n.to_string())
                .unwrap_or_else(|| "unavailable".into()),
        ),
        ("Submit CPU (last)", fmt_ms(d.gpu_submit_ms)),
        ("Prep (last)", fmt_ms(d.gpu_prep_ms)),
        ("Record (last)", fmt_ms(d.gpu_record_ms)),
        ("Fence wait (last)", fmt_ms(d.gpu_fence_wait_ms)),
        ("Readback (last)", fmt_ms(d.gpu_readback_ms)),
        ("Submissions (session)", d.gpu_submissions.to_string()),
        ("Draw calls (last)", d.gpu_draw_calls.to_string()),
        ("GPU memory (logical)", format!("{} B", d.gpu_memory_bytes)),
        (
            "Intermediate surfaces (last)",
            format!("{} B", d.intermediate_bytes),
        ),
        ("Textures", d.gpu_textures.to_string()),
        (
            "Atlas glyphs/pages",
            format!("{}/{}", d.gpu_atlas_glyphs, d.gpu_atlas_pages),
        ),
        ("GPU errors (session)", d.gpu_errors.to_string()),
        (
            "Vector coverage jobs GPU/hybrid",
            format!("{}/{}", d.vector_jobs_gpu, d.vector_jobs_hybrid),
        ),
        ("Vector fallbacks (session)", d.vector_fallbacks.to_string()),
        (
            "Coverage edges -> refs / bands",
            format!(
                "{} -> {} / {}",
                d.vector_edges, d.vector_edge_refs, d.vector_bands
            ),
        ),
        (
            "Coverage dispatches / est. work (last)",
            format!("{} / {} samples", d.vector_dispatches, d.vector_est_work),
        ),
        (
            "Coverage prep (last)",
            format!("{:.3} ms", d.vector_geometry_duration.as_secs_f64() * 1e3),
        ),
    ] {
        col = col.child(row(theme, label, value));
    }
    section(
        theme,
        "Vulkan diagnostics",
        "Offscreen timings include mirror readback when pixels are requested; native presentation (swapchain) avoids the mirror. Device timestamps are never summed with CPU wall-clock.",
        col.build(),
    )
}

fn runtime_lab(
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
    state: &LabsState,
    key: &WidgetKey,
) -> View {
    ctx.bind_button(ButtonId(2401), key.clone(), move |s: &mut LabsState| {
        s.root_counter += 1;
        true
    });
    let signal = state.regional_signal.clone();
    ctx.bind_button(ButtonId(2402), key.clone(), move |s: &mut LabsState| {
        let next = s.regional_signal.get() + 1;
        signal.set(next);
        // No root rebuild: the signal invalidation commits
        // regionally against the retained region below.
        false
    });
    ctx.bind_button(ButtonId(2403), key.clone(), move |s: &mut LabsState| {
        s.paint_alt = !s.paint_alt;
        true
    });
    ctx.bind_button(ButtonId(2404), key.clone(), move |s: &mut LabsState| {
        s.layout_alt = !s.layout_alt;
        true
    });
    let regional_signal = state.regional_signal.clone();
    let ink = theme.colors.on_surface;
    let region = ctx.retained("labs-regional", move |ctx| {
        let value = ctx.observe(&regional_signal);
        Text::new(format!("Regional counter: {value}"))
            .color(ink)
            .wrap(crate::TextWrap::Word)
            .build()
    });
    let d = ctx.diagnostics();
    let snap = ctx.runtime_snapshot().cloned();
    let mut col = Column::new().spacing(4);
    for (label, value) in [
        ("Root counter (app state)", state.root_counter.to_string()),
        ("Root builds (session)", d.root_build_executions.to_string()),
        (
            "Regional builds (session)",
            d.regional_build_executions.to_string(),
        ),
        ("Retained states", d.retained_states.to_string()),
        (
            "State entries (snapshot)",
            snap.as_ref()
                .map(|s| s.state_entries.to_string())
                .unwrap_or_else(|| "unavailable".into()),
        ),
        (
            "Subscriptions total/regional",
            snap.as_ref()
                .map(|s| format!("{}/{}", s.subscriptions_total, s.subscriptions_regional))
                .unwrap_or_else(|| "unavailable".into()),
        ),
        (
            "Animations total/active",
            snap.as_ref()
                .map(|s| format!("{}/{}", s.animations_total, s.animations_active))
                .unwrap_or_else(|| "unavailable".into()),
        ),
    ] {
        col = col.child(row(theme, label, value));
    }
    let demo_color = if state.paint_alt {
        crate::Color(180, 40, 40)
    } else {
        theme.colors.primary
    };
    let demo = crate::widgets::Container::new()
        .child(
            Text::new("Localized demo (color/padding below)")
                .color(demo_color)
                .wrap(crate::TextWrap::Word)
                .build(),
        )
        .background(theme.colors.primary_container)
        .rounded(12)
        .padding(if state.layout_alt { 24 } else { 8 })
        .build();
    col = col
        .child(row(theme, "Executed plan (last)", d.executed_plan.clone()))
        .child(row(
            theme,
            "Damage area % (last)",
            format!("{:.1}", d.damage_area_percent),
        ))
        .child(
            Wrap::new()
                .spacing(6)
                .child(Button::new("Root update").id(ButtonId(2401)))
                .child(Button::new("Regional update").id(ButtonId(2402)))
                .build(),
        )
        .child(
            Wrap::new()
                .spacing(6)
                .child(Button::new("Paint-only change").id(ButtonId(2403)))
                .child(Button::new("Layout change").id(ButtonId(2404)))
                .build(),
        )
        .child(demo)
        .child(region);
    section(
        theme,
        "Runtime & reactivity lab",
        "Root updates rebuild this screen; the regional button only signals the retained region (watch regional builds vs root builds). Unchanged frames reuse via the paint key.",
        col.build(),
    )
}

fn layout_lab(
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
    state: &LabsState,
    key: &WidgetKey,
) -> View {
    ctx.bind_button(ButtonId(2501), key.clone(), move |s: &mut LabsState| {
        s.inspector_on = !s.inspector_on;
        true
    });
    ctx.set_layout_debug_config(LayoutDebugConfig {
        overflow: state.inspector_on,
        bounds: state.inspector_on,
        padding: state.inspector_on,
        safe_area: state.inspector_on,
        hit_regions: state.inspector_on,
        constraints: state.inspector_on,
        baselines: state.inspector_on,
        damage: state.inspector_on,
    });
    ctx.set_inspector_enabled(state.inspector_on);
    let snapshot_cache = ctx.inspector_snapshot().cloned();
    let d = ctx.diagnostics();

    let sizing = Row::new()
        .spacing(6)
        .child(
            crate::widgets::Container::new()
                .child(Text::new("Fixed 72").color(theme.colors.on_surface).build())
                .background(theme.colors.primary_container)
                .width(72)
                .height(36)
                .build(),
        )
        .child(
            crate::widgets::Container::new()
                .child(Text::new("Auto").color(theme.colors.on_surface).build())
                .background(theme.colors.secondary_container)
                .height(36)
                .build(),
        )
        .child(
            Expanded::new(
                crate::widgets::Container::new()
                    .child(
                        Text::new("Fill (expanded)")
                            .color(theme.colors.on_surface)
                            .build(),
                    )
                    .background(theme.colors.tertiary_container)
                    .height(36)
                    .build(),
            )
            .build(),
        )
        .build();

    let mut col = Column::new().spacing(4);
    col = col
        .child(sizing)
        .child(row(
            theme,
            "Layout cache hits/misses (last)",
            format!("{}/{}", d.layout_cache_hits, d.layout_cache_misses),
        ))
        .child(row(
            theme,
            "Overflow reports (last)",
            d.overflow_reports.to_string(),
        ))
        .child(
            Button::new(if state.inspector_on {
                "Layout inspector: ON"
            } else {
                "Layout inspector: OFF"
            })
            .id(ButtonId(2501)),
        );
    if let Some(snapshot) = &snapshot_cache {
        for node in snapshot.nodes.iter().take(5) {
            col = col.child(row(
                theme,
                &format!("node {}", node.kind),
                format!(
                    "measured {:?} allocated ({:.0},{:.0},{:.0},{:.0})",
                    node.measured,
                    node.logical_bounds.0,
                    node.logical_bounds.1,
                    node.logical_bounds.2,
                    node.logical_bounds.3
                ),
            ));
        }
    } else {
        col = col.child(hint(
            theme,
            "Inspector snapshot unavailable this frame (enable the toggle and rebuild).",
        ));
    }
    section(
        theme,
        "Layout & constraints lab",
        "Fixed/Auto/Fill sizing plus the existing Layout Inspector (measured vs allocated geometry, constraints, overflow). Debug builds capture the tree; release builds report it unavailable.",
        col.build(),
    )
}

/// KTE.1 Unicode property samples: (label, display text, char
/// whose properties are shown). Display glyphs may use fallback
/// faces or .notdef; the property values are exact regardless.
const UNICODE_SAMPLES: &[(&str, &str, char)] = &[
    ("Latin", "A", 'A'),
    ("Greek", "\u{3B1}", '\u{3B1}'),
    ("Cyrillic", "\u{416}", '\u{416}'),
    ("Hebrew", "\u{5D0}", '\u{5D0}'),
    ("Arabic", "\u{627}", '\u{627}'),
    ("Devanagari", "\u{905}", '\u{905}'),
    ("Han", "\u{4E2D}", '\u{4E2D}'),
    ("Combining acute on e", "e\u{301}", '\u{301}'),
    ("Emoji", "\u{1F600}", '\u{1F600}'),
    ("Mirrored bracket", "(", '('),
];

fn typography_lab(
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
    state: &LabsState,
    key: &WidgetKey,
) -> View {
    ctx.bind_button(ButtonId(2602), key.clone(), move |s: &mut LabsState| {
        s.unicode_sample = (s.unicode_sample + UNICODE_SAMPLES.len() - 1) % UNICODE_SAMPLES.len();
        true
    });
    ctx.bind_button(ButtonId(2603), key.clone(), move |s: &mut LabsState| {
        s.unicode_sample = (s.unicode_sample + 1) % UNICODE_SAMPLES.len();
        true
    });
    let field_key = WidgetKey::new("gallery-labs", "type-field");
    let field = TextField::new(field_key, ButtonId(2601))
        .placeholder("Type here (multiline editing in Forms lab)")
        .build(ctx);
    let d = ctx.diagnostics();
    let mut col = Column::new().spacing(6);
    col = col
        .child(
            Text::new("ASCII: The quick brown fox jumps over the lazy dog 0123456789.")
                .color(theme.colors.on_surface)
                .wrap(crate::TextWrap::Word),
        )
        .child(
            Text::new("Accents: El veloz murciélago hindú comía feliz cardillo y kiwi. ¡Qué éxito! ¿Cómo?")
                .color(theme.colors.on_surface)
                .wrap(crate::TextWrap::Word),
        )
        .child(
            Text::new("Combining: e\u{301} o\u{308} n\u{303} (e + combining acute renders as one cluster)")
                .color(theme.colors.on_surface)
                .wrap(crate::TextWrap::Word),
        )
        .child(hint(
            theme,
            "Fallback sample (CJK): \u{4f60}\u{597d}\u{4e16}\u{754c} — needs a CJK fallback face; embedded Roboto shows .notdef.",
        ))
        .child(field)
        .child(row(
            theme,
            "Glyph cache entries / hits / misses",
            format!("{} / {} / {}", d.glyph_entries, d.glyph_hits, d.glyph_misses),
        ))
        .child(row(
            theme,
            "Glyph cache bytes (recorded)",
            format!("{} B", d.glyph_used_bytes),
        ));
    // KTE.1: Unicode property foundation demo. Values come from
    // the generated lookup tables; this is character-property
    // support, NOT shaping/rendering support for these scripts.
    {
        use crate::typography::unicode_props as up;
        let (label, display, ch) = UNICODE_SAMPLES[state.unicode_sample % UNICODE_SAMPLES.len()];
        let ext = up::script_extensions(ch);
        let mut ext_names = String::new();
        for i in 0..ext.len() {
            if i > 0 {
                ext_names.push_str(", ");
            }
            if let Some(id) = ext.get(i) {
                ext_names.push_str(id.name());
            }
        }
        let mirrored = match up::bidi_mirroring_glyph(ch) {
            Some(glyph) if up::bidi_mirrored(ch) => {
                format!("yes (mirrors to U+{:04X})", glyph as u32)
            }
            _ => {
                if up::bidi_mirrored(ch) {
                    "yes".to_string()
                } else {
                    "no".to_string()
                }
            }
        };
        let paired = match up::bidi_paired_bracket(ch) {
            Some((pair, kind)) => format!("U+{:04X} ({:?})", pair as u32, kind),
            None => "-".to_string(),
        };
        col = col
            .child(
                Text::new(format!(
                    "Unicode properties (KTE.1 data, Unicode {}): {}",
                    up::UNICODE_VERSION, label
                ))
                .color(theme.colors.on_surface)
                .wrap(crate::TextWrap::Word),
            )
            .child(
                Wrap::new()
                    .spacing(6)
                    .child(Button::new("Prev sample").id(ButtonId(2602)))
                    .child(Button::new("Next sample").id(ButtonId(2603)))
                    .build(),
            )
            .child(row(theme, "Code point", format!("U+{:04X}", ch as u32)))
            .child(row(theme, "Character", display.to_string()))
            .child(row(theme, "Script", up::script(ch).name().to_string()))
            .child(row(theme, "Script_Extensions", ext_names))
            .child(row(theme, "Bidi class", up::bidi_class(ch).name().to_string()))
            .child(row(theme, "Joining type", up::joining_type(ch).name().to_string()))
            .child(row(
                theme,
                "Joining group",
                up::joining_group(ch).name().to_string(),
            ))
            .child(row(
                theme,
                "Line break class",
                up::line_break_class(ch).name().to_string(),
            ))
            .child(row(
                theme,
                "East Asian Width",
                up::east_asian_width(ch).name().to_string(),
            ))
            .child(row(theme, "Bidi mirrored", mirrored))
            .child(row(theme, "Paired bracket", paired))
            .child(hint(
                theme,
                "Property lookup only: international shaping/bidi rendering is a later KTE increment.",
            ));
    }
    // KMF.5: font-specific metrics demonstration (real measured
    // values from FontMetricsDemo; historical column = the
    // pre-KMF.5 primary-scale formula, labeled as historical).
    {
        let m = &state.font_metrics;
        col = col
            .child(
                Text::new("Font metrics (KMF.5/MAT-08 corrected)")
                    .color(theme.colors.on_surface)
                    .wrap(crate::TextWrap::Word),
            )
            .child(row(
                theme,
                "Primary font Roboto unitsPerEm",
                format!("{}", m.primary_upm),
            ))
            .child(row(
                theme,
                "Fallback font Roboto (fixture) unitsPerEm",
                format!("{}", m.fallback_upm),
            ))
            .child(row(
                theme,
                "Effective scale @20px (primary / fallback)",
                format!("{:.6} / {:.6}", m.scale_primary, m.scale_fallback),
            ))
            .child(row(
                theme,
                "Advance 'A' (primary glyph, px)",
                format!("{:.3}", m.a_advance),
            ))
            .child(row(
                theme,
                "Advance Omega (fallback glyph, px)",
                format!("{:.3} ({} units)", m.omega_advance, m.omega_units),
            ))
            .child(row(
                theme,
                "Advance Omega historical (pre-KMF.5, px)",
                format!("{:.3}", m.omega_advance_historical),
            ))
            .child(row(
                theme,
                "Ligature advance (px)",
                format!("{:.3}", m.ligature_advance),
            ))
            .child(row(
                theme,
                "Baseline / line height (primary policy, px)",
                format!("{:.3} / {:.3}", m.baseline, m.line_height),
            ))
            .child(row(
                theme,
                "Measured width of demo text (px)",
                format!("{:.3}", m.text_width),
            ));
        // KTE.2: script itemization + glyph runs (logical
        // order; no bidi/joining/shaping claim).
        col = col.child(
            Text::new(format!(
                "Script & glyph runs (KTE.2): {} runs, {} glyphs",
                m.run_lines.len(),
                m.run_glyph_count
            ))
            .color(theme.colors.on_surface)
            .wrap(crate::TextWrap::Word),
        );
        for (i, line) in m.run_lines.iter().enumerate() {
            col = col.child(row(theme, &format!("Run {i}"), line.clone()));
        }
        col = col.child(hint(
            theme,
            "Itemization only: RTL shaping/bidi are later KTE increments.",
        ));
        // KTE.3A: OpenType diagnostics (parsed tables only).
        col = col.child(
            Text::new("OpenType diagnostics (KTE.3A, Roboto GSUB/GPOS/GDEF)")
                .color(theme.colors.on_surface)
                .wrap(crate::TextWrap::Word),
        );
        for (i, line) in m.ot_lines.iter().enumerate() {
            col = col.child(row(theme, &format!("OT {i}"), line.clone()));
        }
        col = col.child(row(
            theme,
            "GSUB programs retained (runtime bytes)",
            format!("{}", d.gsub_program_bytes),
        ));
        col = col.child(row(
            theme,
            "GPOS programs retained (runtime bytes)",
            format!("{}", d.gpos_program_bytes),
        ));
        // KTE.1B: canonical normalization diagnostics on real
        // Roboto shaping (distinct from the shaping policy:
        // original form wins when covered, else NFC, else NFD).
        {
            use crate::typography::normalize::{
                canonical_combining_class, nfc_quick_no, nfc_str, nfd_quick_no, nfd_str,
            };
            use crate::typography::{
                Font, FontFamily, FontParser, LayoutConfig, TextLayout, TextStyle,
            };
            const ROBOTO: &[u8] =
                include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf");
            let font = Font::new(FontFamily::Roboto, ROBOTO);
            if let Ok(parser) = FontParser::parse(&font) {
                let hex = |s: &str| {
                    s.chars()
                        .map(|c| format!("{:04X}", c as u32))
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                col = col.child(
                    Text::new("Canonical normalization (KTE.1B, UAX #15)")
                        .color(theme.colors.on_surface)
                        .wrap(crate::TextWrap::Word),
                );
                for (label, sample) in [
                    ("o + combining diaeresis (Roboto lacks U+0308)", "o\u{0308}"),
                    ("U+01F4 precomposed (Roboto cmap lacks it)", "\u{01F4}"),
                    (
                        "a + acute + dot below (canonical ordering)",
                        "a\u{0301}\u{0323}",
                    ),
                    (
                        "Hangul jamo L+V+T (algorithmic; no Korean face)",
                        "\u{1100}\u{1161}\u{11A8}",
                    ),
                ] {
                    let marks: Vec<String> = sample
                        .chars()
                        .filter(|&c| canonical_combining_class(c) != 0)
                        .map(|c| format!("U+{:04X}:{}", c as u32, canonical_combining_class(c)))
                        .collect();
                    let first = sample.chars().next().unwrap_or(' ');
                    let glyphs = TextLayout::layout(
                        &parser,
                        sample,
                        &TextStyle::new(20.0),
                        &LayoutConfig::default(),
                    )
                    .map(|r| {
                        r.lines[0]
                            .glyphs
                            .iter()
                            .map(|g| format!("{}@{}", g.id.0, g.byte_index))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                    col = col.child(row(
                        theme,
                        label,
                        format!(
                            "orig[{}] NFD[{}] NFC[{}] ccc={} QCno={}/{} glyphs={}",
                            hex(sample),
                            hex(&nfd_str(sample)),
                            hex(&nfc_str(sample)),
                            if marks.is_empty() {
                                "-".to_string()
                            } else {
                                marks.join(" ")
                            },
                            nfc_quick_no(first),
                            nfd_quick_no(first),
                            glyphs,
                        ),
                    ));
                }
                col = col.child(hint(
                    theme,
                    "Canonical normalization is a Unicode equivalence service; the shaping policy above it preserves the original form whenever the font chain covers it.",
                ));
                // KTE.4: bidirectional diagnostics on real
                // resolution + Roboto shaping (levels, visual
                // order, mirroring). Roboto has no Hebrew or
                // Arabic faces: literal Hebrew shows .notdef
                // advances but bidi ordering is still real;
                // a system Noto Hebrew face is used when the
                // host provides one.
                {
                    use crate::typography::bidi::{
                        ParagraphDirection, ResolvedLevel, paragraph_level, resolve, visual_order,
                    };
                    use crate::typography::unicode_props::bidi_class;
                    let demo =
                        |label: &str, sample: &str, dir: ParagraphDirection| -> crate::View {
                            let resolved = resolve(sample, dir);
                            let classes: Vec<_> = sample.chars().map(bidi_class).collect();
                            let para = paragraph_level(sample, dir);
                            let levels: Vec<String> = resolved
                                .iter()
                                .map(|l| match l {
                                    ResolvedLevel::Level(v) => v.to_string(),
                                    ResolvedLevel::Removed => "x".to_string(),
                                })
                                .collect();
                            let order = visual_order(
                                &(0..classes.len()).collect::<Vec<_>>(),
                                &resolved,
                                &classes,
                                para,
                            );
                            let glyphs = TextLayout::layout(
                                &parser,
                                sample,
                                &TextStyle::new(20.0),
                                &LayoutConfig::default(),
                            )
                            .map(|r| {
                                r.lines[0]
                                    .glyphs
                                    .iter()
                                    .map(|g| format!("{}@{}", g.id.0, g.byte_index))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default();
                            row(
                                theme,
                                label,
                                format!(
                                    "para={para} levels=[{}] visual={order:?} glyphs={glyphs}",
                                    levels.join(" ")
                                ),
                            )
                        };
                    col = col.child(
                        Text::new("Bidirectional algorithm (KTE.4, UAX #9)")
                            .color(theme.colors.on_surface)
                            .wrap(crate::TextWrap::Word),
                    );
                    col = col.child(demo(
                        "abc + Hebrew + def (LTR paragraph)",
                        "abc\u{5D0}\u{5D1}def",
                        ParagraphDirection::Auto,
                    ));
                    col = col.child(demo(
                        "Hebrew + digits (auto RTL paragraph)",
                        "\u{5D0}12",
                        ParagraphDirection::Auto,
                    ));
                    col = col.child(demo(
                        "RLO override with brackets (mirroring)",
                        "\u{202E}(ab)\u{202C}",
                        ParagraphDirection::Ltr,
                    ));
                    col = col.child(demo(
                        "FSI isolate with Latin inside",
                        "a\u{2068}bc\u{2069}d",
                        ParagraphDirection::Ltr,
                    ));
                    // Optional system Hebrew face for real
                    // glyphs (dev hosts only; absent elsewhere).
                    const NOTO_HEBREW: &str = "/usr/share/fonts/noto/NotoSansHebrew-Regular.ttf";
                    let hebrew_sample = "\u{5D0}\u{5D1} abc 12";
                    let hebrew_row = |col: Column| -> Column {
                        col.child(hint(
                            theme,
                            "No system Noto Sans Hebrew on this host: literal Hebrew rows above use Roboto .notdef advances (ordering is still real).",
                        ))
                    };
                    match std::fs::read(NOTO_HEBREW) {
                        Ok(bytes) => {
                            let font = Font::new(FontFamily::Roboto, bytes.as_slice());
                            match FontParser::parse(&font) {
                                Ok(hebrew_parser) => {
                                    let laid = TextLayout::layout_with_fonts(
                                        &[
                                            (crate::typography::FontId(0), &parser),
                                            (crate::typography::FontId(1), &hebrew_parser),
                                        ],
                                        hebrew_sample,
                                        &TextStyle::new(20.0),
                                        &LayoutConfig::default(),
                                    );
                                    let glyphs = laid
                                        .map(|r| {
                                            r.lines[0]
                                                .glyphs
                                                .iter()
                                                .map(|g| format!("{}@{}", g.id.0, g.byte_index))
                                                .collect::<Vec<_>>()
                                                .join(" ")
                                        })
                                        .unwrap_or_default();
                                    col = col.child(row(
                                        theme,
                                        "Hebrew with system Noto Sans Hebrew fallback",
                                        format!("glyphs={glyphs}"),
                                    ));
                                }
                                Err(_) => col = hebrew_row(col),
                            }
                        }
                        Err(_) => col = hebrew_row(col),
                    }
                    col = col.child(hint(
                        theme,
                        "Bidi ordering is not Arabic joining or complex-script shaping (KTE.5+); editing stays logical, visual caret affinity is KTE.7 work.",
                    ));
                }
            }
        }
    }
    section(
        theme,
        "Typography lab",
        "Currently supported shaping: Latin, accents and combining clusters over the shared glyph cache. International-script samples state their limitations explicitly instead of pretending support.",
        col.build(),
    )
}

fn memory_lab(
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
    state: &LabsState,
    key: &WidgetKey,
) -> View {
    ctx.bind_button(ButtonId(2701), key.clone(), move |s: &mut LabsState| {
        s.show_states = !s.show_states;
        true
    });
    // Claims live in a retained region so they persist while
    // this lab is shown (root claims alone would be collected
    // at the same commit that converts the snapshot).
    let mut claims_region = None;
    if state.show_states {
        claims_region = Some(ctx.retained("labs-memory-claims", move |ctx| {
            for i in 0..100 {
                let entry_key = WidgetKey::new("gallery-labs-memory", format!("entry-{i}"));
                let _ = ctx.state::<u32>(&entry_key, || 0);
            }
            Text::new("100 state entries claimed in the retained region below.")
                .color(crate::Color(40, 40, 40))
                .wrap(crate::TextWrap::Word)
                .build()
        }));
    }
    let snap = ctx.runtime_snapshot().cloned();
    let mut col = Column::new().spacing(4);
    match &snap {
        Some(snap) => {
            for (label, value) in [
                ("State entries", snap.state_entries.to_string()),
                (
                    "GC reclaimed (session)",
                    snap.gc_reclaimed_total.to_string(),
                ),
                (
                    "Root-claimed entries",
                    snap.root_claimed_entries.to_string(),
                ),
                ("Retained regions", snap.retained_regions.len().to_string()),
                (
                    "Retained-region claims",
                    snap.retained_regions
                        .iter()
                        .map(|r| r.claimed)
                        .sum::<usize>()
                        .to_string(),
                ),
                (
                    "Subscriptions total/regional",
                    format!(
                        "{}/{}",
                        snap.subscriptions_total, snap.subscriptions_regional
                    ),
                ),
                (
                    "Animations total/active",
                    format!("{}/{}", snap.animations_total, snap.animations_active),
                ),
                (
                    "Tasks submitted/delivered",
                    format!("{}/{}", snap.tasks_submitted, snap.tasks_delivered),
                ),
                (
                    "Glyph cache (recorded exact)",
                    format!("{} B", snap.glyph_cache_bytes),
                ),
                (
                    "Framebuffer (estimated w*h*3)",
                    format!("{} B", snap.framebuffer_bytes_estimate),
                ),
                (
                    "Retained commands (estimated)",
                    format!("{} B", snap.retained_commands_bytes_estimate),
                ),
                ("GPU logical memory", format!("{} B", snap.gpu_memory_bytes)),
                (
                    "View structural size (size_of)",
                    format!(
                        "{} B (was 672 B before KPA-II.7)",
                        std::mem::size_of::<crate::View>()
                    ),
                ),
                (
                    "Materialized inspector nodes",
                    match ctx.inspector_snapshot() {
                        Some(inspector) => inspector.nodes.len().to_string(),
                        None => "unavailable (enable Layout inspector)".to_string(),
                    },
                ),
            ] {
                col = col.child(row(theme, label, value));
            }
        }
        None => {
            col = col.child(hint(
                theme,
                "Runtime snapshot unavailable (converted at commit while labs are visible).",
            ));
        }
    }
    col = col.child(
        Button::new(if state.show_states {
            "Drop 100 state entries"
        } else {
            "Claim 100 state entries"
        })
        .id(ButtonId(2701)),
    );
    if let Some(region) = claims_region {
        col = col.child(region);
    }
    section(
        theme,
        "Memory & resources lab",
        "Exact recorded bytes vs labeled estimates (RuntimeSnapshot classification). Claim/drop the 100 entries to watch GC reclamation move. Process RSS stays in external benchmarks, never shown as framework-owned memory.",
        col.build(),
    )
}
