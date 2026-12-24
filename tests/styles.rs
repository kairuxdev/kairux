//! Phase 07B: declarative style resolution (precedence,
//! variants, combined states), control templates preserving
//! events/focus/IME, theme context scoping, and invalidation
//! after style/theme changes.

use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::{Event, Runtime};
use kairux::widgets::{
    BuildContext, Button, ButtonParts, Card, Checkbox, Column, ComponentStyle, ComponentVariant,
    ControlState, Expanded, ListTile, ListTileParts, ResolvedStyle, StateStore, Text, TextField,
    ToggleParts, WidgetKey, resolve_control_style, state_style, variant_style,
};
use kairux::{ButtonId, Color, Frame, SizedBox, TextFieldState, View};

const RED: Color = Color(200, 30, 30);
const GREEN: Color = Color(30, 180, 30);
const YELLOW: Color = Color(240, 220, 40);

fn config() -> AppConfig {
    "width = 320\nheight = 300\ntheme = light\nfont = roboto"
        .parse()
        .unwrap()
}

fn config_tall() -> AppConfig {
    "width = 320\nheight = 560\ntheme = light\nfont = roboto"
        .parse()
        .unwrap()
}

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("test-styles", name)
}

fn find_point<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) -> (usize, usize) {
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

fn click<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
    let (x, y) = find_point(runtime, id);
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y), "click on {id:?} accepted");
    runtime.render().unwrap();
}

fn render(view: &View, width: usize, height: usize) -> Vec<Color> {
    let mut frame = Frame::new(width, height, Color(250, 250, 250)).unwrap();
    frame.render(view).unwrap();
    frame.pixels().to_vec()
}

#[test]
fn resolution_precedence_is_fieldwise() {
    let theme = MaterialTheme::light();
    let defaults = ComponentStyle::new()
        .background(RED)
        .padding(1)
        .min_width(9);
    let component = ComponentStyle::new().background(GREEN).padding(2).radius(3);
    // Variant beats component for background/padding/radius.
    let by_variant = resolve_control_style(
        &theme,
        &defaults,
        &component,
        Some(ComponentVariant::Primary),
        &ControlState::default(),
        &ComponentStyle::new(),
    );
    assert_eq!(
        by_variant.background_color(),
        Some(theme.colors.primary.into())
    );
    assert_eq!(
        by_variant.padding_value(),
        Some(14) // default button_padding token, logical px
    );
    assert_eq!(
        by_variant.radius_value(),
        Some(12) // default shape.medium token, logical px
    );
    // A field only the defaults set survives every layer.
    assert_eq!(by_variant.min_width_value(), Some(9));

    // State beats variant; explicit beats state.
    let selected = ControlState::new().selected(true);
    let by_state = resolve_control_style(
        &theme,
        &defaults,
        &component,
        Some(ComponentVariant::Primary),
        &selected,
        &ComponentStyle::new(),
    );
    assert_eq!(
        by_state.background_color(),
        Some(theme.colors.primary_container.into())
    );
    let by_explicit = resolve_control_style(
        &theme,
        &defaults,
        &component,
        Some(ComponentVariant::Primary),
        &selected,
        &ComponentStyle::new().background(YELLOW).padding(5),
    );
    assert_eq!(by_explicit.background_color(), Some(YELLOW.into()));
    assert_eq!(by_explicit.padding_value(), Some(5));
    // Unset explicit fields keep the state layer's values.
    assert_eq!(
        by_explicit.foreground_color(),
        Some(theme.colors.on_primary_container.into())
    );
}

#[test]
fn variant_styles_read_theme_roles_and_tokens() {
    let theme = MaterialTheme::light().derived(|theme| {
        theme.tokens.component.button_padding = 20.0;
        theme.tokens.shape.medium = 5.0;
        theme.tokens.component.touch_target = 30.0;
    });
    let primary = variant_style(&theme, ComponentVariant::Primary);
    assert_eq!(
        primary.background_color(),
        Some(theme.colors.primary.into())
    );
    assert_eq!(
        primary.foreground_color(),
        Some(theme.colors.on_primary.into())
    );
    assert_eq!(primary.padding_value(), Some(20));
    assert_eq!(primary.radius_value(), Some(5));
    assert_eq!(primary.min_height_value(), Some(30));

    let secondary = variant_style(&theme, ComponentVariant::Secondary);
    assert_eq!(
        secondary.background_color(),
        Some(theme.colors.secondary_container.into())
    );
    let ghost = variant_style(&theme, ComponentVariant::Ghost);
    assert_eq!(ghost.background_color(), None, "ghost has no fill");
    assert_eq!(ghost.foreground_color(), Some(theme.colors.primary.into()));
    let danger = variant_style(&theme, ComponentVariant::Danger);
    assert_eq!(
        danger.background_color(),
        Some(kairux::DANGER_BACKGROUND.into())
    );
    assert_eq!(
        danger.foreground_color(),
        Some(kairux::DANGER_CONTENT.into())
    );
}

#[test]
fn combined_states_resolve_fieldwise_with_disabled_last() {
    let theme = MaterialTheme::dark();
    let everything = ControlState {
        enabled: false,
        focused: true,
        hovered: true,
        pressed: true,
        selected: true,
    };
    let resolved = resolve_control_style(
        &theme,
        &ComponentStyle::new(),
        &ComponentStyle::new(),
        Some(ComponentVariant::Primary),
        &everything,
        &ComponentStyle::new(),
    );
    // selected background survives (disabled sets no background)
    assert_eq!(
        resolved.background_color(),
        Some(theme.colors.primary_container.into())
    );
    // disabled content overrides selected content
    assert_eq!(
        resolved.foreground_color(),
        Some(theme.colors.on_surface_variant.into())
    );
    // focused outline survives everything
    assert_eq!(resolved.outline_color(), Some(theme.colors.primary.into()));
    // pressed overlay overrides hovered overlay
    assert_eq!(
        resolved.pressed_overlay_value(),
        Some((
            theme.colors.primary.into(),
            theme.tokens.opacity.pressed_overlay
        ))
    );
    assert_eq!(
        resolved.opacity_value(),
        Some(theme.tokens.opacity.disabled)
    );
    assert_eq!(resolved.elevation_value(), Some(0));

    // state_style alone follows the same order.
    let hovered = state_style(&theme, &ControlState::new().hovered(true).pressed(true));
    assert_eq!(
        hovered.pressed_overlay_value(),
        Some((
            theme.colors.primary.into(),
            theme.tokens.opacity.pressed_overlay
        ))
    );
}

#[test]
fn resolved_layers_fold_in_order() {
    let resolved = ResolvedStyle::resolve(&[
        ComponentStyle::new().background(RED).padding(1),
        ComponentStyle::new().padding(2),
        ComponentStyle::new(),
    ]);
    assert_eq!(resolved.background_color(), Some(RED.into()));
    assert_eq!(resolved.padding_value(), Some(2));
}

#[test]
fn button_variants_render_theme_colors_and_explicit_wins() {
    let theme = MaterialTheme::light();
    let primary = Button::new("Primary")
        .id(ButtonId(1))
        .variant_with_theme(&theme, ComponentVariant::Primary)
        .build();
    let pixels = render(&primary, 240, 90);
    assert!(
        pixels.contains(&theme.colors.primary),
        "primary variant paints the primary role"
    );
    assert!(
        !pixels.contains(&Color(90, 224, 190)),
        "the functional button mint default never leaks through a variant"
    );

    let explicit = Button::new("Primary")
        .id(ButtonId(1))
        .variant_with_theme(&theme, ComponentVariant::Primary)
        .background(Color(24, 120, 110))
        .build();
    let pixels = render(&explicit, 240, 90);
    assert!(
        pixels.contains(&Color(24, 120, 110)),
        "explicit background wins over the variant"
    );

    let ghost = Button::new("Ghost")
        .id(ButtonId(4))
        .variant_with_theme(&theme, ComponentVariant::Ghost)
        .build();
    let pixels = render(&ghost, 240, 90);
    assert!(
        !pixels.contains(&Color(90, 224, 190)),
        "ghost variant must not leak the mint default"
    );
    let danger = Button::new("Danger")
        .id(ButtonId(2))
        .variant_with_theme(&theme, ComponentVariant::Danger)
        .build();
    let pixels = render(&danger, 240, 90);
    assert!(pixels.contains(&kairux::DANGER_BACKGROUND));
}

#[test]
fn themed_composite_controls_do_not_leak_mint() {
    let theme = MaterialTheme::light();
    let tile = ListTile::new()
        .id(ButtonId(8))
        .themed(&theme)
        .title(Text::new("Row").color(theme.colors.on_surface))
        .build();
    let pixels = render(&tile, 240, 90);
    assert!(
        !pixels.contains(&Color(90, 224, 190)),
        "styled ListTile must not leak the mint default"
    );

    let mut store = StateStore::default();
    let mut ctx = BuildContext::new(&mut store);
    ctx.set_theme(theme.clone());
    let checkbox = Checkbox::new(key("mint-check"), ButtonId(9))
        .label("Check")
        .themed()
        .build(&mut ctx);
    let pixels = render(&checkbox, 240, 90);
    assert!(
        !pixels.contains(&Color(90, 224, 190)),
        "themed Checkbox must not leak the mint default"
    );
}

#[test]
fn legacy_unstyled_button_keeps_mint_default() {
    let button = Button::new("Plain").id(ButtonId(3)).build();
    let pixels = render(&button, 240, 90);
    assert!(
        pixels.contains(&Color(90, 224, 190)),
        "unstyled buttons keep the historical default fill"
    );
}

#[test]
fn card_minimum_dimensions_reach_the_minimum_area() {
    let theme = MaterialTheme::light();
    let card = Card::new()
        .themed(&theme)
        .control_style(ComponentStyle::new().min_width(220).min_height(64))
        .child(Text::new("Card").color(theme.colors.on_surface))
        .build();
    let mut frame = Frame::new(300, 140, Color(250, 250, 250)).unwrap();
    frame.render(&card).unwrap();
    let pixels = frame.pixels();
    // Far inside the minimum area, beyond the text width:
    // the elevated card background must cover it.
    let at = pixels[32 * 300 + 200];
    assert_eq!(at, theme.colors.elevated, "min-width area is painted");
}

struct ControlsApp {
    clicks: Vec<ButtonId>,
}

impl Application for ControlsApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        Column::new()
            .spacing(8)
            .child(
                Button::new("Template")
                    .id(ButtonId(3))
                    .variant_with_theme(theme, ComponentVariant::Primary)
                    .trailing(Text::new("T").color(theme.colors.on_primary))
                    .template(|parts: ButtonParts, _style: &ResolvedStyle| {
                        let mut column = Column::new().spacing(2);
                        column = column.child(parts.label);
                        if let Some(trailing) = parts.trailing {
                            column = column.child(trailing);
                        }
                        if let Some(leading) = parts.leading {
                            column = column.child(leading);
                        }
                        column.build()
                    }),
            )
            .child(
                Button::new("Disabled")
                    .id(ButtonId(2))
                    .variant_with_theme(theme, ComponentVariant::Primary)
                    .enabled(false),
            )
            .child(
                Checkbox::new(key("check"), ButtonId(5))
                    .label("Check")
                    .themed()
                    .template(|parts: ToggleParts, _style: &ResolvedStyle| {
                        let mut column = Column::new()
                            .spacing(2)
                            .cross_alignment(kairux::CrossAxisAlignment::Center)
                            .child(parts.indicator);
                        if let Some(label) = parts.label {
                            column = column.child(label);
                        }
                        column.build()
                    })
                    .build(ctx),
            )
            .child(
                ListTile::new()
                    .id(ButtonId(6))
                    .themed(theme)
                    .title(Text::new("Row").color(theme.colors.on_surface))
                    .trailing(Text::new(">").color(theme.colors.on_surface))
                    .template(|parts: ListTileParts, _style: &ResolvedStyle| {
                        let mut column = Column::new().spacing(2);
                        if let Some(leading) = parts.leading {
                            column = column.child(leading);
                        }
                        if let Some(title) = parts.title {
                            column = column.child(title);
                        }
                        if let Some(subtitle) = parts.subtitle {
                            column = column.child(subtitle);
                        }
                        if let Some(trailing) = parts.trailing {
                            column = column.child(trailing);
                        }
                        column.build()
                    }),
            )
            .child(
                TextField::new(key("field"), ButtonId(7))
                    .initial("Hola")
                    .placeholder("Type")
                    .label(Text::new("Name").color(theme.colors.on_surface))
                    .prefix(Text::new(">").color(theme.colors.primary))
                    .suffix(Text::new("OK").color(theme.colors.on_surface_variant))
                    .themed()
                    .build(ctx),
            )
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        self.clicks.push(id);
    }
}

#[test]
fn custom_templates_preserve_events_focus_and_ime() {
    let mut runtime = Runtime::new(config_tall(), ControlsApp { clicks: Vec::new() }).unwrap();

    // Custom button template: click still routes to on_click.
    click(&mut runtime, ButtonId(3));
    assert!(runtime.application().clicks.contains(&ButtonId(3)));

    // Custom checkbox template: toggle binding still works.
    click(&mut runtime, ButtonId(5));
    assert_eq!(runtime.widget_state::<bool>(&key("check")), Some(&true));

    // Custom list-tile template: row click still routes.
    click(&mut runtime, ButtonId(6));
    assert!(runtime.application().clicks.contains(&ButtonId(6)));

    // TextField with slots + themed(): focus and IME intact.
    click(&mut runtime, ButtonId(7));
    assert_eq!(runtime.focused_widget(), Some(&key("field")));
    runtime
        .dispatch(Event::EditCommand(kairux::editing::EditCommand::MoveEnd))
        .unwrap();
    runtime.dispatch(Event::TextInput("!".to_string())).unwrap();
    let text = runtime
        .widget_state::<TextFieldState>(&key("field"))
        .expect("field state")
        .controller()
        .text()
        .to_string();
    assert_eq!(text, "Hola!");
}

#[test]
fn disabled_button_is_never_pressed() {
    let mut runtime = Runtime::new(config_tall(), ControlsApp { clicks: Vec::new() }).unwrap();
    let (width, height) = runtime.dimensions();
    let mut found = false;
    for y in 0..height {
        for x in 0..width {
            runtime.pointer_down(x, y);
            if runtime.pressed_button() == Some(ButtonId(2)) {
                found = true;
            }
            runtime.pointer_cancel();
        }
    }
    assert!(!found, "a disabled button must never become pressed");
}

#[test]
fn theme_context_scopes_override_and_restores() {
    let mut store = StateStore::default();
    let mut ctx = BuildContext::new(&mut store);
    ctx.set_theme(MaterialTheme::dark());
    let dark_primary = MaterialTheme::dark().colors.primary;
    assert_eq!(ctx.theme().colors.primary, dark_primary);

    let inside = ctx.with_theme(MaterialTheme::light(), |ctx| ctx.theme().colors.primary);
    assert_eq!(inside, MaterialTheme::light().colors.primary);
    assert_eq!(
        ctx.theme().colors.primary,
        dark_primary,
        "parent theme restored after the subtree"
    );

    let derived = ctx.with_derived_theme(
        |theme| {
            theme.colors.primary = RED;
        },
        |ctx| ctx.theme().colors.primary,
    );
    assert_eq!(derived, RED);
    assert_eq!(
        ctx.theme().colors.primary,
        dark_primary,
        "derived() never mutates the enclosing theme"
    );
}

struct ThemeProbe;

impl Application for ThemeProbe {
    fn build(&self, theme: &MaterialTheme) -> View {
        Column::new()
            .child(
                SizedBox::new()
                    .size(48, 24)
                    .background(theme.colors.primary),
            )
            .child(Button::new("Swap").id(ButtonId(9)))
            .build()
    }
}

#[test]
fn runtime_set_theme_rebuilds_and_restores_exactly() {
    let mut runtime = Runtime::new(config(), ThemeProbe).unwrap();
    let light = MaterialTheme::light();
    let dark = MaterialTheme::dark();
    let first = runtime.frame().pixels().to_vec();
    assert!(first.contains(&light.colors.primary));

    runtime.set_theme(dark.clone());
    runtime.flush().unwrap();
    let second = runtime.frame().pixels().to_vec();
    assert!(second.contains(&dark.colors.primary));
    assert_ne!(first, second);

    runtime.set_theme(light);
    runtime.flush().unwrap();
    assert_eq!(
        runtime.frame().pixels().to_vec(),
        first,
        "back to the original theme: pixel-exact restoration"
    );
}

struct VariantProbe {
    danger: bool,
}

impl Application for VariantProbe {
    fn build(&self, theme: &MaterialTheme) -> View {
        let variant = if self.danger {
            ComponentVariant::Danger
        } else {
            ComponentVariant::Primary
        };
        Column::new()
            .child(
                Button::new("Toggle style")
                    .id(ButtonId(9))
                    .variant_with_theme(theme, variant),
            )
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(9) {
            self.danger = !self.danger;
        }
    }
}

#[test]
fn style_change_repaints_and_back_restores() {
    let mut runtime = Runtime::new(config(), VariantProbe { danger: false }).unwrap();
    let theme = MaterialTheme::light();
    let first = runtime.frame().pixels().to_vec();
    assert!(first.contains(&theme.colors.primary));

    click(&mut runtime, ButtonId(9));
    let second = runtime.frame().pixels().to_vec();
    assert!(second.contains(&kairux::DANGER_BACKGROUND));
    assert_ne!(first, second);

    click(&mut runtime, ButtonId(9));
    assert_eq!(runtime.frame().pixels().to_vec(), first);
}

#[test]
fn expanded_helper_is_available_for_templates() {
    // Smoke check that template authors can rely on Expanded
    // (used by the default templates) without extra glue.
    let view = Expanded::new(Text::new("x").color(RED));
    assert!(render(&view.build(), 40, 20).contains(&RED));
}

/// Pixels of a view drawn over a white 60x40 frame.
fn drawn(view: kairux::View) -> Vec<Color> {
    let mut frame = kairux::Frame::new(60, 40, Color(255, 255, 255)).unwrap();
    frame.render(&view).unwrap();
    frame.pixels().to_vec()
}

#[test]
fn outline_without_background_draws_only_the_border() {
    let red = Color(200, 0, 0);
    let pixels = drawn(
        kairux::widgets::SizedBox::new()
            .size(20, 20)
            .outline(red)
            .build(),
    );
    let at = |x: usize, y: usize| pixels[y * 60 + x];
    for (x, y) in [(10, 0), (0, 10), (19, 10), (10, 19)] {
        assert_eq!(at(x, y), red, "border at {x},{y}");
    }
    assert_eq!(at(10, 10), Color(255, 255, 255), "the inside stays clear");
    assert_eq!(at(10, 1), Color(255, 255, 255), "one pixel wide");
}

#[test]
fn stretched_button_is_one_box() {
    let theme = MaterialTheme::light();
    let pixels = drawn(
        Column::new()
            .stretch()
            .child(
                Button::new("i")
                    .id(kairux::ButtonId(1))
                    .variant_with_theme(&theme, ComponentVariant::Primary),
            )
            .build(),
    );
    // Right of the label there is only the fill: no inner
    // border or shadow where the label's own box ends.
    let row = &pixels[20 * 60 + 36..20 * 60 + 56];
    assert!(row.iter().all(|&p| p == theme.colors.primary), "{row:?}");
}

#[test]
fn disabled_filled_button_keeps_a_readable_label() {
    let theme = MaterialTheme::light();
    let state = ControlState {
        enabled: false,
        ..ControlState::default()
    };
    let none = ComponentStyle::new();
    let resolve =
        |variant| resolve_control_style(&theme, &none, &none, Some(variant), &state, &none);
    let label = resolve(ComponentVariant::Primary)
        .foreground_color()
        .unwrap();
    assert_eq!(label.rgb(), theme.colors.on_primary);
    let ghost = resolve(ComponentVariant::Ghost).foreground_color().unwrap();
    assert_eq!(ghost.rgb(), theme.colors.on_surface_variant);
}
