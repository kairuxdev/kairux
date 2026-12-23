use kairux::{AppBar, Color, Frame, View, column, row, text, typography};

#[test]
fn nested_components_keep_intrinsic_size_and_clip_to_the_frame() {
    const CLEAR: Color = Color(0, 0, 0);
    const PANEL: Color = Color(10, 20, 30);
    const INK: Color = Color(255, 255, 255);

    fn card(child: View) -> View {
        column([child]).padding(1).background(PANEL)
    }

    let root = row([
        card(text("A", INK)),
        card(column([text("B", INK), text("C", INK)])),
    ])
    .gap(2)
    .padding(1);

    // With the current typographic engine the intrinsic tree measures
    // (28, 38): first card x1..=12, gap x13..=14, and
    // second card x15..=26.
    let mut frame = Frame::new(28, 38, CLEAR).unwrap();
    assert_eq!(frame.intrinsic_size(&root).unwrap(), (28, 38));
    frame.render(&root).unwrap();
    let pixel = |x: usize, y: usize| frame.pixels()[y * 28 + x];
    assert_eq!(pixel(1, 1), PANEL);
    assert_eq!(pixel(6, 5), INK);
    assert_eq!(pixel(13, 1), CLEAR);
    assert_eq!(pixel(16, 1), PANEL);
    assert_eq!(pixel(18, 14), INK);
    assert_eq!(pixel(1, 10), PANEL);
    assert_eq!(pixel(27, 1), CLEAR);

    frame.render(&row([])).unwrap();
    assert!(frame.pixels().iter().all(|&color| color == CLEAR));
}

#[test]
fn button_uses_the_visible_bounds_of_its_nested_content() {
    use kairux::{ButtonId, button};

    const ACTION: ButtonId = ButtonId(1);
    const INK: Color = Color(255, 255, 255);

    let root = column([row([button(ACTION, text("A", INK))]).padding(2)]).padding(3);
    let mut frame = Frame::new(14, 14, Color(0, 0, 0)).unwrap();
    frame.render(&root).unwrap();

    frame.pointer_down(4, 5);
    assert_eq!(frame.pointer_up(5, 5), None);
    frame.pointer_down(5, 5);
    assert_eq!(frame.pointer_up(14, 5), None);
    frame.pointer_down(13, 13);
    assert_eq!(frame.pointer_up(5, 5), Some(ACTION));
    assert_eq!(frame.pointer_up(5, 5), None);

    frame.pointer_down(5, 5);
    frame.render(&column([])).unwrap();
    assert_eq!(frame.pointer_up(5, 5), None);
}

#[test]
fn scaled_text_reserves_its_rendered_size_in_layout() {
    use kairux::{ButtonId, button, text_scaled};

    const NEXT: ButtonId = ButtonId(1);
    const INK: Color = Color(255, 255, 255);
    const CLEAR: Color = Color(0, 0, 0);
    let root = row([text_scaled("A", INK, 2), button(NEXT, text("B", INK))]).gap(1);
    // text_scaled(., 2) is Roboto at 28 px: layout reserves
    // (37, 33) and the button occupies x20..=36, y0..=24.
    let mut frame = Frame::new(37, 33, CLEAR).unwrap();
    assert_eq!(frame.intrinsic_size(&root).unwrap(), (37, 33));
    frame.render(&root).unwrap();

    // The scaled «A» paints ink in the left zone (x < 19).
    assert!(
        (0..33).any(|y| (0..19).any(|x| frame.pixels()[y * 37 + x] == INK)),
        "scaled glyph should paint full-coverage ink"
    );
    frame.pointer_down(19, 0);
    assert_eq!(frame.pointer_up(20, 0), None);
    frame.pointer_down(20, 0);
    assert_eq!(frame.pointer_up(36, 24), Some(NEXT));
}

#[test]
fn weighted_layout_reflows_nested_buttons_when_the_surface_changes() {
    use kairux::{ButtonId, button};

    const FIRST: ButtonId = ButtonId(1);
    const SECOND: ButtonId = ButtonId(2);
    const INK: Color = Color(255, 255, 255);
    const CLEAR: Color = Color(0, 0, 0);
    let controls = row([
        button(FIRST, text("A", INK)).padding(0).flex(1),
        button(SECOND, text("B", INK)).padding(0).flex(2),
    ])
    .gap(1);
    let root = column([text("A", INK).flex(1), controls]).gap(1).stretch();
    let mut frame = Frame::new(27, 35, CLEAR).unwrap();
    assert_eq!(frame.intrinsic_size(&root).unwrap(), (20, 35));
    frame.render(&root).unwrap();

    // 7 pixels of width are left over: the first button gets 2 and the
    // second 5. The controls row occupies y18..=34; at 27 px the
    // first reaches x11, the gap is x12, and the second
    // starts at x13.
    frame.pointer_down(6, 26);
    assert_eq!(frame.pointer_up(6, 26), Some(FIRST));
    frame.pointer_down(12, 26);
    assert_eq!(frame.pointer_up(12, 26), None);
    frame.pointer_down(13, 26);
    assert_eq!(frame.pointer_up(26, 34), Some(SECOND));

    frame.pointer_down(6, 26);
    assert!(frame.resize(0, 20).is_err());
    assert_eq!(frame.dimensions(), (27, 35));
    assert_eq!(frame.pointer_up(6, 26), Some(FIRST));
    frame.pointer_down(6, 26);
    frame.resize(20, 35).unwrap();
    frame.render(&root).unwrap();
    assert_eq!(frame.pointer_up(4, 10), None);

    // At intrinsic size no width is left over: first x0..=9,
    // gap x10, and second x11..=19.
    frame.pointer_down(4, 26);
    assert_eq!(frame.pointer_up(9, 34), Some(FIRST));
    frame.pointer_down(11, 26);
    assert_eq!(frame.pointer_up(19, 34), Some(SECOND));
}

#[test]
fn responsive_buttons_stack_only_when_the_row_no_longer_fits() {
    use kairux::{ButtonId, button, row_or_column};

    const FIRST: ButtonId = ButtonId(1);
    const SECOND: ButtonId = ButtonId(2);
    const INK: Color = Color(255, 255, 255);
    const CLEAR: Color = Color(0, 0, 0);
    let actions = row_or_column([
        button(FIRST, text("A", INK)).padding(1).flex(1),
        button(SECOND, text("BC", INK)).padding(1).flex(1),
    ])
    .gap(2)
    .stretch();
    let root = column([actions]).padding(2).stretch();
    // Intrinsic probe is unbounded (LAY-02/M03): the row
    // fits, so intrinsic is the row size (38, 23). At 40 px
    // wide the buttons fit in a row (first x2..=14,
    // second x17..=37, both y2..=20); shrinking to 26 px
    // stacks them.
    let mut frame = Frame::new(40, 44, CLEAR).unwrap();
    assert_eq!(frame.intrinsic_size(&root).unwrap(), (38, 23));
    frame.render(&root).unwrap();

    frame.pointer_down(2, 2);
    assert_eq!(frame.pointer_up(2, 2), Some(FIRST));
    frame.pointer_down(17, 2);
    assert_eq!(frame.pointer_up(17, 2), Some(SECOND));

    frame.resize(26, 44).unwrap();
    frame.render(&root).unwrap();
    frame.pointer_down(17, 2);
    assert_eq!(frame.pointer_up(17, 2), Some(FIRST));
    frame.pointer_down(17, 23);
    assert_eq!(frame.pointer_up(17, 23), Some(SECOND));

    frame.resize(40, 44).unwrap();
    frame.render(&root).unwrap();
    frame.pointer_down(17, 23);
    assert_eq!(frame.pointer_up(17, 23), None);
    frame.pointer_down(17, 2);
    assert_eq!(frame.pointer_up(17, 2), Some(SECOND));
}

#[test]
fn vertical_scroll_clips_pixels_and_hit_areas_and_preserves_offset_on_render() {
    use kairux::{ButtonId, ScrollId, button, vertical_scroll};

    const SCROLLED: ButtonId = ButtonId(1);
    const FOOTER: ButtonId = ButtonId(2);
    const INK: Color = Color(255, 255, 255);
    const CLEAR: Color = Color(0, 0, 0);
    const ACTION: Color = Color(30, 70, 120);

    let root = column([
        text("A", INK),
        vertical_scroll(
            ScrollId(1),
            column([
                text("B", INK),
                text("C", INK),
                button(SCROLLED, text("D", INK))
                    .padding(0)
                    .background(ACTION),
            ]),
        )
        .flex(1),
        button(FOOTER, text("E", INK)).padding(0),
    ]);
    // With 14 px text the scrollable content (B, C, and button
    // D) measures more than the viewport past y43 in a 24x60 frame:
    // header A on top, viewport at y18..=42, and fixed footer below.
    let mut frame = Frame::new(24, 60, CLEAR).unwrap();
    frame.render(&root).unwrap();

    assert!(!frame.scroll_vertical(0, 10, 20));
    frame.pointer_down(4, 14);
    assert_eq!(frame.pointer_up(4, 14), None);
    assert!(frame.scroll_vertical(0, 20, 20));
    frame.render(&root).unwrap();
    assert_eq!(frame.pixels()[31 * 24 + 4], ACTION);
    assert_eq!(frame.pixels()[42 * 24], ACTION);
    assert_ne!(frame.pixels()[43 * 24 + 4], ACTION);
    // Second scroll to the maximum and a third with no effect.
    assert!(frame.scroll_vertical(0, 20, 20));
    assert!(!frame.scroll_vertical(0, 20, 20));
    // Scroll invalidates click areas until recomposed.
    frame.render(&root).unwrap();

    frame.pointer_down(4, 30);
    assert_eq!(frame.pointer_up(4, 50), None);
    frame.pointer_down(4, 50);
    assert_eq!(frame.pointer_up(4, 50), Some(FOOTER));
    frame.render(&root).unwrap();
    frame.pointer_down(4, 30);
    assert_eq!(frame.pointer_up(4, 30), Some(SCROLLED));

    // As height grows, the viewport already contains all the
    // content: the offset clamps to zero and there is no scroll.
    frame.resize(24, 100).unwrap();
    frame.render(&root).unwrap();
    assert!(!frame.scroll_vertical(0, 20, -20));
    frame.pointer_down(4, 60);
    assert_eq!(frame.pointer_up(4, 60), Some(SCROLLED));
}

#[test]
fn centered_sized_box_uses_the_assigned_space_for_paint_and_clicks() {
    use kairux::{
        ButtonId, button,
        widgets::{center, sized_box},
    };

    const ACTION: ButtonId = ButtonId(8);
    const BACKGROUND: Color = Color(0, 0, 0);
    const FILL: Color = Color(50, 80, 110);
    let child = button(ACTION, sized_box(Some(6), Some(4), None))
        .padding(0)
        .background(FILL);
    let root = center(child);
    let mut frame = Frame::new(12, 8, BACKGROUND).unwrap();
    frame.render(&root).unwrap();

    assert_eq!(frame.pixels()[2 * 12 + 3], FILL);
    frame.pointer_down(2, 2);
    assert_eq!(frame.pointer_up(2, 2), None);
    frame.pointer_down(8, 5);
    assert_eq!(frame.pointer_up(3, 2), Some(ACTION));
}

#[test]
fn state_reports_only_changes_that_require_recomposition() {
    use kairux::State;

    let mut selection = State::new(None);
    assert!(!selection.set(None));
    assert!(selection.update(|_| Some(1)));
    assert!(!selection.set(Some(1)));
    assert_eq!(*selection.get(), Some(1));
}

#[test]
fn raised_button_shades_its_surface_and_keeps_its_click_bounds() {
    use kairux::{
        ButtonId, button,
        widgets::{center, sized_box},
    };

    const ACTION: ButtonId = ButtonId(1);
    const BACK: Color = Color(238, 242, 239);
    const TOP: Color = Color(70, 110, 90);
    const BOTTOM: Color = Color(38, 82, 66);
    const PRESS: Color = Color(0, 28, 18);
    let root = center(
        button(ACTION, sized_box(Some(12), Some(8), None))
            .padding(0)
            .gradient(TOP, BOTTOM)
            .rounded(2)
            .elevation(3)
            .pressed_overlay(PRESS, 55),
    );
    let mut frame = Frame::new(24, 24, BACK).unwrap();
    frame.render(&root).unwrap();
    assert_eq!(frame.pixels()[8 * 24 + 12], TOP);
    assert_eq!(frame.pixels()[15 * 24 + 12], BOTTOM);
    assert_ne!(frame.pixels()[17 * 24 + 12], BACK);
    assert!(!frame.pointer_down(12, 17));
    assert!(frame.pointer_down(12, 12));
    frame.render(&root).unwrap();
    assert_eq!(frame.pixels()[8 * 24 + 12], TOP.mix(PRESS, 55));
    assert!(frame.pointer_cancel());
    frame.render(&root).unwrap();
    assert_eq!(frame.pixels()[8 * 24 + 12], TOP);
    assert_eq!(frame.pointer_up(12, 12), None);
}

#[test]
fn reveal_changes_sibling_position_and_clips_hit_areas() {
    use kairux::{
        ButtonId, button,
        widgets::{reveal, sized_box},
    };

    const INSIDE: ButtonId = ButtonId(1);
    const BELOW: ButtonId = ButtonId(2);
    let box_view = |id| button(id, sized_box(Some(8), Some(10), None)).padding(0);
    let tree = |progress| column([reveal(progress, box_view(INSIDE)), box_view(BELOW)]);
    let mut frame = Frame::new(16, 24, Color(240, 240, 240)).unwrap();
    for (progress, next_y) in [(0, 0), (u16::MAX / 2, 5), (u16::MAX, 10)] {
        frame.render(&tree(progress)).unwrap();
        frame.pointer_down(3, next_y);
        assert_eq!(frame.pointer_up(3, next_y), Some(BELOW));
        if next_y > 0 {
            frame.pointer_down(3, next_y - 1);
            assert_eq!(frame.pointer_up(3, next_y - 1), Some(INSIDE));
        }
    }
}

#[test]
fn transition_can_reverse_at_an_intermediate_value() {
    use kairux::Transition;

    let mut transition = Transition::new(0);
    transition.retarget(u16::MAX, 260);
    assert!(transition.advance(90));
    let middle = transition.value();
    assert!(middle > 0 && middle < u16::MAX);
    transition.retarget(0, 260);
    assert_eq!(transition.value(), middle);
    assert!(transition.advance(40));
    assert!(transition.value() < middle);
    assert!(transition.advance(260));
    assert_eq!(transition.value(), 0);
    assert!(!transition.advance(16));
}

#[test]
fn density_changes_coverage_without_changing_button_geometry() {
    use kairux::{ButtonId, TextStyle, button, typography};

    const ID: ButtonId = ButtonId(1);
    let label = button(
        ID,
        typography("Ávale", TextStyle::new(20.0), Color(16, 36, 24)),
    );
    let mut frame = Frame::new(120, 44, Color(255, 255, 255)).unwrap();
    frame.render(&label).unwrap();
    let base = frame.pixels().to_vec();
    frame.resize_with_density(120, 44, 2).unwrap();
    frame.render(&label).unwrap();
    assert_eq!(frame.dimensions(), (120, 44));
    assert_eq!(frame.pixel_dimensions(), (240, 88));
    assert!(
        (0..88).any(|y| {
            (0..240).any(|x| frame.pixels()[y * 240 + x] != base[y / 2 * 120 + x / 2])
        })
    );
    frame.pointer_down(5, 5);
    assert_eq!(frame.pointer_up(5, 5), Some(ID));
}

#[test]
fn text_defaults_to_roboto_and_supports_widget_and_theme_overrides() {
    use kairux::{FontFamily, FontWeight, TextStyle, material::MaterialTheme, widgets::Text};

    // Equivalent to the old Heading role: 32 px bold.
    let heading = TextStyle::new(32.0).weight(FontWeight::Bold);

    let mut frame = Frame::new(250, 70, Color(255, 255, 255)).unwrap();
    frame
        .render(&Text::new("Asistencia").style(heading).build())
        .unwrap();
    let default = frame.pixels().to_vec();
    frame
        .render(
            &Text::new("Asistencia")
                .style(heading)
                .font_family(FontFamily::Roboto)
                .build(),
        )
        .unwrap();
    assert_eq!(frame.pixels(), default);

    // Only Roboto is built in: a custom family with no
    // registered font resolves via the FontManager's explicit
    // fallback to the default family (Roboto).
    let theme = MaterialTheme::light().with_font_family(FontFamily::custom("Sin fuente"));
    frame
        .render(&theme.styled_text("Asistencia", heading, theme.colors.on_surface))
        .unwrap();
    let themed = frame.pixels().to_vec();
    frame
        .render(
            &Text::new("Asistencia")
                .style(heading)
                .font_family(FontFamily::custom("Sin fuente"))
                .build(),
        )
        .unwrap();
    assert_eq!(frame.pixels(), themed);
}

#[test]
fn material_scaffold_paints_a_surface_and_leaves_the_body_below_the_app_bar() {
    use kairux::{
        ButtonId, button,
        material::{MaterialApp, MaterialTheme, Scaffold},
        widgets::{center, sized_box},
    };

    let theme = MaterialTheme::light();
    let clear = Color(210, 11, 180);
    let mut frame = Frame::new(64, 64, clear).unwrap();
    frame.render(&theme.text("Hola")).unwrap();
    assert_eq!(frame.pixels()[63 * 64 + 63], clear);

    let id = ButtonId(18);
    let root = MaterialApp::new(&theme).build(|_| {
        let body = center(button(id, sized_box(Some(10), Some(8), None)).padding(0));
        Scaffold::new(body).appbar(AppBar::custom(sized_box(Some(5), Some(4), None)))
    });
    frame.render(&root).unwrap();

    assert_eq!(frame.pixels()[31 * 64 + 20], theme.colors.elevated);
    assert_ne!(frame.pixels()[32 * 64 + 20], theme.colors.surface);
    assert_eq!(frame.pixels()[63 * 64 + 63], theme.colors.surface);

    frame.pointer_down(30, 18);
    assert_eq!(frame.pointer_up(30, 18), None);
    frame.pointer_down(30, 48);
    assert_eq!(frame.pointer_up(30, 48), Some(id));
}

#[test]
fn core_types_are_the_public_root_types() {
    // The root facade and `kairux::core` name the same
    // types: building with core paths and painting with root
    // paths (and vice versa) is interchangeable.
    use kairux::core::{Color as CoreColor, View as CoreView, column as core_column};

    let ink: Color = CoreColor(255, 255, 255);
    let view: View = core_column([text("A", ink)]);
    let mut frame = Frame::new(40, 40, Color(0, 0, 0)).unwrap();
    frame.render(&view).unwrap();
    assert!(frame.pixels().contains(&ink));

    let root_view: CoreView = column([text("A", ink)]);
    frame.render(&root_view).unwrap();
    assert!(frame.pixels().contains(&ink));
    assert_eq!(ink, Color(255, 255, 255));
}

#[test]
fn engine_frame_is_the_public_root_frame() {
    // The original public path (`kairux::Frame`) and the engine's
    // (`kairux::engine::Frame`) name the same type.
    use kairux::engine::Frame as EngineFrame;

    let view = text("A", Color(255, 255, 255));
    let mut frame: Frame = EngineFrame::new(40, 40, Color(0, 0, 0)).unwrap();
    frame.render(&view).unwrap();
    assert!(frame.pixels().contains(&Color(255, 255, 255)));

    let root_view: kairux::View = view;
    let mut other = Frame::new(40, 40, Color(0, 0, 0)).unwrap();
    other.render(&root_view).unwrap();
    assert_eq!(frame.pixels(), other.pixels());
}

#[test]
fn fractional_density_shares_edges_without_gaps() {
    use kairux::widgets::sized_box;

    const RED: Color = Color(255, 0, 0);
    const BLUE: Color = Color(0, 0, 255);

    let mut frame = Frame::new(60, 30, Color(255, 255, 255)).unwrap();
    frame.resize_with_density_f32(60, 30, 2.75).unwrap();
    assert_eq!(frame.pixel_dimensions(), (165, 83));

    let view = row([
        sized_box(Some(10), Some(10), None).background(RED),
        sized_box(Some(10), Some(10), None).background(BLUE),
    ]);
    frame.render(&view).unwrap();

    // Shared edge at round(10 × 2.75) = 28: no gap or overlap.
    let pixel = |x: usize, y: usize| frame.pixels()[y * 165 + x];
    assert_eq!(pixel(27, 10), RED);
    assert_eq!(pixel(28, 10), BLUE);
    assert_eq!(pixel(54, 10), BLUE);
    assert_eq!(pixel(55, 10), Color(255, 255, 255));
}

#[test]
fn fractional_density_physical_resize_keeps_hit_testing_logical() {
    use kairux::{ButtonId, button};

    const ID: ButtonId = ButtonId(3);
    let mut frame = Frame::new(44, 20, Color(255, 255, 255)).unwrap();
    frame.resize_physical_with_density(220, 132, 2.75).unwrap();
    assert_eq!(frame.dimensions(), (80, 48));
    assert_eq!(frame.pixel_dimensions(), (220, 132));

    let view = button(ID, text("Ávale", Color(16, 36, 24)));
    frame.render(&view).unwrap();
    assert!(
        frame.pixels().contains(&Color(16, 36, 24)),
        "full-coverage text ink must paint at fractional density"
    );

    // Interaction coordinates: logical, as at density 1.
    frame.pointer_down(5, 5);
    assert_eq!(frame.pointer_up(5, 5), Some(ID));
    frame.pointer_down(79, 47);
    assert_eq!(frame.pointer_up(79, 47), None);
}

#[test]
fn physical_phone_surface_at_275_density_renders_and_hits() {
    use kairux::{ButtonId, button};

    const ID: ButtonId = ButtonId(4);
    let mut frame = Frame::new(10, 10, Color(255, 255, 255)).unwrap();
    // Physical test-phone panel: 1080×2400 at 2.75×.
    frame
        .resize_physical_with_density(1080, 2400, 2.75)
        .unwrap();
    assert_eq!(frame.pixel_dimensions(), (1080, 2400));
    assert_eq!(frame.dimensions(), (393, 873));

    let view = button(ID, text("Ávale", Color(16, 36, 24)));
    frame.render(&view).unwrap();
    assert!(frame.pixels().contains(&Color(16, 36, 24)));

    // Hit-testing in logical coordinates at fractional density.
    frame.pointer_down(10, 10);
    assert_eq!(frame.pointer_up(10, 10), Some(ID));
}

#[test]
fn full_frame_fill_at_non_divisible_physical_size_does_not_overflow() {
    use kairux::widgets::sized_box;

    // 2400 physical pixels at 2.75 are 873 logical ones; scaling the logical
    // clip rounds the bottom edge to 2401: it must be clipped
    // to the physical surface instead of writing outside the buffer.
    let mut frame = Frame::new(10, 10, Color(255, 255, 255)).unwrap();
    frame
        .resize_physical_with_density(1080, 2400, 2.75)
        .unwrap();
    let view = sized_box(Some(393), Some(873), None).background(Color(200, 30, 30));
    frame.render(&view).unwrap();

    assert_eq!(
        frame.pixels()[(2400 - 1) * 1080 + (1080 - 1)],
        Color(200, 30, 30)
    );
    assert_eq!(frame.pixels()[0], Color(200, 30, 30));
}

#[test]
fn measurement_matches_manager_layout_and_painting() {
    use kairux::{
        FontFamily, TextStyle,
        typography::{LayoutConfig, TextWrap},
    };

    let style = TextStyle::new(20.0);
    let view = typography("Kairux", style, Color(0, 0, 0));

    let mut frame = Frame::new(200, 80, Color(255, 255, 255)).unwrap();
    let managed = frame
        .typography()
        .layout(
            &FontFamily::Roboto,
            "Kairux",
            &style,
            &LayoutConfig::new().wrap(TextWrap::None),
        )
        .unwrap();
    let expected = (
        managed.layout.width.ceil() as usize,
        managed.layout.height.ceil() as usize,
    );
    assert_eq!(frame.intrinsic_size(&view).unwrap(), expected);

    // Painting on a surface exactly the measured size
    // produces the same pixels as painting on a larger one: the
    // measurement neither clips nor shifts the painting.
    frame.render(&view).unwrap();
    let big = frame.pixels().to_vec();
    frame.resize(expected.0, expected.1).unwrap();
    frame.render(&view).unwrap();
    for y in 0..expected.1 {
        assert_eq!(
            &frame.pixels()[y * expected.0..(y + 1) * expected.0],
            &big[y * 200..y * 200 + expected.0]
        );
    }
    assert!(frame.pixels().iter().any(|&c| c != Color(255, 255, 255)));
}

#[test]
fn multiline_and_accented_text_render_with_new_engine() {
    use kairux::{FontFamily, TextStyle};

    let mut frame = Frame::new(220, 90, Color(255, 255, 255)).unwrap();
    let view = typography("Hola\nmundo ágil", TextStyle::new(16.0), Color(10, 10, 10));
    let (width, height) = frame.intrinsic_size(&view).unwrap();
    assert!(width > 40 && height > 30, "two lines: {width}x{height}");
    frame.render(&view).unwrap();

    let ink_rows: Vec<usize> = (0..90)
        .filter(|&y| (0..220).any(|x| frame.pixels()[y * 220 + x] != Color(255, 255, 255)))
        .collect();
    assert!(!ink_rows.is_empty());
    // There is ink on the first line and also below the middle.
    assert!(ink_rows.iter().any(|&y| y < height / 2));
    assert!(ink_rows.iter().any(|&y| y >= height / 2));

    // The composed ñ is taller than plain n and both
    // resolve a glyph through the frame's FontManager.
    let fonts = frame.typography_mut();
    let font_id = fonts
        .resolve(&FontFamily::Roboto, &TextStyle::new(24.0))
        .unwrap();
    let n = fonts.glyph_for_char(font_id, 'n', 24.0).unwrap();
    let enye = fonts.glyph_for_char(font_id, 'ñ', 24.0).unwrap();
    assert!(enye.height() > n.height());
    assert!(
        fonts
            .layout(
                &FontFamily::Roboto,
                "Diseño ágil ñandú",
                &TextStyle::new(16.0),
                &kairux::typography::LayoutConfig::default(),
            )
            .unwrap()
            .layout
            .glyph_count()
            == "Diseño ágil ñandú".chars().count()
    );
}

#[test]
fn density_keeps_logical_measurement_and_scales_painting_once() {
    let view = typography("Kairux", kairux::TextStyle::new(16.0), Color(0, 0, 0));
    let mut frame = Frame::new(160, 60, Color(255, 255, 255)).unwrap();
    let logical = frame.intrinsic_size(&view).unwrap();
    frame.render(&view).unwrap();
    let bbox = |pixels: &[Color], w: usize, h: usize| {
        let mut min_x = usize::MAX;
        let mut max_x = 0;
        let mut min_y = usize::MAX;
        let mut max_y = 0;
        for y in 0..h {
            for x in 0..w {
                if pixels[y * w + x] != Color(255, 255, 255) {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        (max_x - min_x + 1, max_y - min_y + 1)
    };
    let (w1, h1) = bbox(frame.pixels(), 160, 60);

    frame.resize_with_density(160, 60, 2).unwrap();
    assert_eq!(frame.intrinsic_size(&view).unwrap(), logical);
    frame.render(&view).unwrap();
    let (w2, h2) = bbox(frame.pixels(), 320, 120);
    assert!(w2 as f32 > w1 as f32 * 1.8, "ink width {w1} -> {w2}");
    assert!(h2 as f32 > h1 as f32 * 1.8, "ink height {h1} -> {h2}");
}

#[test]
fn text_is_clipped_to_frame_and_container_bounds() {
    let mut frame = Frame::new(24, 14, Color(255, 255, 255)).unwrap();
    let view = typography(
        "Kairux desbordado",
        kairux::TextStyle::new(24.0),
        Color(0, 0, 0),
    );
    frame.render(&view).unwrap();
    // No writes outside the buffer, and ink is clipped at
    // the right and bottom edges.
    assert!(frame.pixels().iter().any(|&c| c != Color(255, 255, 255)));
    assert!((0..14).any(|y| frame.pixels()[y * 24 + 23] != Color(255, 255, 255)));
    assert!((0..24).any(|x| frame.pixels()[13 * 24 + x] != Color(255, 255, 255)));
}

#[test]
fn glyph_cache_persists_between_frames() {
    let view = typography("Kairux caché", kairux::TextStyle::new(16.0), Color(0, 0, 0));
    let mut frame = Frame::new(180, 50, Color(255, 255, 255)).unwrap();

    frame.render(&view).unwrap();
    let first = frame.typography().cache_stats();
    assert!(first.misses > 0);
    assert!(first.entries > 0);

    // Resize forces a real re-execution (identical frames are
    // reused whole since 06C); glyphs must hit the cache.
    frame.resize(120, 50).unwrap();
    frame.render(&view).unwrap();
    let second = frame.typography().cache_stats();
    assert_eq!(second.misses, first.misses, "second frame must hit cache");
    assert!(second.hits > first.hits);
    assert_eq!(second.entries, first.entries);

    // Resizing does not empty the cache either.
    frame.resize(120, 50).unwrap();
    frame.render(&view).unwrap();
    let third = frame.typography().cache_stats();
    assert_eq!(third.misses, first.misses);
    assert_eq!(third.entries, first.entries);
}

#[test]
fn weights_and_styles_change_layout_and_painting() {
    use kairux::{
        FontFamily, FontStyle, FontWeight, TextStyle,
        typography::{LayoutConfig, TextWrap},
    };

    let mut frame = Frame::new(220, 60, Color(255, 255, 255)).unwrap();
    let width = |style: TextStyle, frame: &mut Frame| {
        frame
            .typography()
            .layout(
                &FontFamily::Roboto,
                "Kairux",
                &style,
                &LayoutConfig::new().wrap(TextWrap::None),
            )
            .unwrap()
            .layout
            .width
    };
    let regular = width(TextStyle::new(20.0), &mut frame);
    let bold = width(TextStyle::new(20.0).weight(FontWeight::Bold), &mut frame);
    let italic = width(TextStyle::new(20.0).style(FontStyle::Italic), &mut frame);
    assert!(
        bold > regular,
        "bold {bold} should exceed regular {regular}"
    );
    assert_ne!(italic, regular);

    frame
        .render(&typography("Kairux", TextStyle::new(20.0), Color(0, 0, 0)))
        .unwrap();
    let plain = frame.pixels().to_vec();
    frame
        .render(&typography(
            "Kairux",
            TextStyle::new(20.0).weight(FontWeight::Bold),
            Color(0, 0, 0),
        ))
        .unwrap();
    assert_ne!(frame.pixels(), plain);
}

#[test]
fn subpixel_phase_is_applied_once_when_painting() {
    use kairux::{
        FontFamily, TextStyle,
        typography::{Gamma, LayoutConfig, TextWrap},
    };

    const W: usize = 60;
    const H: usize = 36;
    let style = TextStyle::new(17.0);
    let view = typography("AV", style, Color(0, 0, 0));
    let mut frame = Frame::new(W, H, Color(255, 255, 255)).unwrap();
    frame.render(&view).unwrap();

    // Independent oracle: same composition as the engine,
    // drawing at the quantized integer position with the phase
    // already baked into the mask. If the frame added the fraction
    // again, the pixels would not match.
    let mut expected = vec![Color(255, 255, 255); W * H];
    {
        let fonts = frame.typography_mut();
        let managed = fonts
            .layout(
                &FontFamily::Roboto,
                "AV",
                &style,
                &LayoutConfig::new().wrap(TextWrap::None),
            )
            .unwrap();
        let gamma = fonts.gamma_mode();
        for line in &managed.layout.lines {
            for positioned in &line.glyphs {
                assert!(
                    positioned.position.offset.x_index() > 0
                        || positioned.position.offset.y_index() > 0
                );
                let glyph = fonts
                    .glyph_at(
                        managed.font_id,
                        positioned.id,
                        managed.layout.font_size,
                        positioned.position.offset,
                    )
                    .unwrap();
                let left = positioned.position.x + glyph.metrics().bearing_x;
                let top = positioned.position.y - glyph.metrics().bearing_y;
                for row in 0..glyph.height() {
                    for column in 0..glyph.width() {
                        let x = left + column as i32;
                        let y = top + row as i32;
                        if x < 0 || y < 0 || x as usize >= W || y as usize >= H {
                            continue;
                        }
                        let index = y as usize * W + x as usize;
                        let bg = expected[index];
                        let [r, g, b] = Gamma::blend_rgb(
                            [bg.0, bg.1, bg.2],
                            [0, 0, 0],
                            glyph.coverage()[row * glyph.width() + column],
                            gamma,
                        );
                        expected[index] = Color(r, g, b);
                    }
                }
            }
        }
    }
    assert_eq!(frame.pixels(), expected);
}

#[test]
fn typography_inside_button_paints_and_hits() {
    use kairux::{ButtonId, TextStyle, button};

    const ID: ButtonId = ButtonId(7);
    let view = button(
        ID,
        typography("Ávale", TextStyle::new(20.0), Color(16, 36, 24)),
    );
    let mut frame = Frame::new(160, 60, Color(255, 255, 255)).unwrap();
    frame.render(&view).unwrap();

    // There is text ink over the button background and the
    // interior answers clicks.
    assert!(
        frame
            .pixels()
            .iter()
            .any(|&c| c != Color(255, 255, 255) && c != Color(90, 224, 190))
    );
    frame.pointer_down(10, 10);
    assert_eq!(frame.pointer_up(10, 10), Some(ID));
}
