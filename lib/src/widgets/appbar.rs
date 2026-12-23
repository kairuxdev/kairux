use super::modifiers::{ViewModifiers, box_modifiers};
use super::{Align, Container, Expanded, Icon, Row, SizedBox, Text, Widget};
use crate::{Color, IconGlyph, VerticalAlignment, View, colors::Colors};

/// Top bar of the scaffold.
///
/// Declarative API — pick one style and stick with it:
///
/// * Struct literal: `AppBar { title: Some(Text::new("hola").build()), background: Colors::RED, .. }`
/// * `AppBar::simple(background, title, icons)` — background, title text,
///   trailing icons. Ready out of the box.
/// * `AppBar::custom(container)` — any `Widget` you want (typically a
///   `Container` with your own layout).
/// * Builder: `AppBar::new().title("hola").bg(Colors::surface)`.
///
/// The bar always reserves a fixed height (56 logical px by default) so it
/// never stretches and steals the body's space inside a `Scaffold`.
pub struct AppBar {
    /// Leading content (icon, back button, …).
    pub leading: Option<View>,
    /// Title text centered and expanded. Accepts any `Widget`:
    /// `title: Some(Text::new("hola").build())` in struct literal,
    /// `.title("hola")` in builder (since `&str: Widget`).
    pub title: Option<View>,
    /// Trailing action icons / buttons.
    pub trailing: Option<View>,
    /// Background color. Set directly (`background: Colors::RED`) or via
    /// builder (`.bg(Colors::surface)`).
    pub background: Color,
    /// Fixed height in logical pixels (default 56).
    pub height: Option<f32>,
    /// Fully custom content, replaces leading/title/trailing/background.
    pub custom: Option<View>,
    /// Box modifiers (padding, etc.). Public for struct literal construction.
    pub modifiers: ViewModifiers,
}

const APP_BAR_DEFAULT_HEIGHT: usize = 56;

impl Default for AppBar {
    fn default() -> Self {
        Self::empty()
    }
}

impl AppBar {
    /// Empty app bar (default 56 px height, surface background).
    pub fn new() -> Self {
        Self::empty()
    }

    /// Empty app bar (default 56 px height, surface background).
    pub fn empty() -> Self {
        Self {
            leading: None,
            title: None,
            trailing: None,
            background: Colors::SURFACE,
            height: None,
            custom: None,
            modifiers: ViewModifiers::default(),
        }
    }

    /// Ready-made bar: background color, title text and trailing action
    /// icons. `icons` are already-built views, typically
    /// `IconButton::new(id, glyph, label).build()`.
    pub fn simple(
        background: Color,
        title: impl Into<String>,
        icons: impl IntoIterator<Item = impl Widget>,
    ) -> Self {
        let trailing = {
            let icons: Vec<View> = icons.into_iter().map(Widget::build).collect();
            if icons.is_empty() {
                None
            } else {
                Some(Row::new().spacing(8).children(icons).build())
            }
        };
        Self {
            leading: Some(Icon::new(IconGlyph::Menu).build()),
            title: Some(Text::new(title).build()),
            trailing,
            background,
            height: None,
            custom: None,
            modifiers: ViewModifiers::default(),
        }
    }

    /// Fully custom bar from any `Widget` (typically a `Container`).
    pub fn custom(container: impl Widget) -> Self {
        Self {
            leading: None,
            title: None,
            trailing: None,
            background: Colors::SURFACE,
            height: None,
            custom: Some(container.build()),
            modifiers: ViewModifiers::default(),
        }
    }

    /// Leading content (icon, back button, …).
    pub fn leading(mut self, leading: impl IntoOptionalView) -> Self {
        self.leading = leading.into_optional_view();
        self.custom = None;
        self
    }

    /// Title text. Accepts `&str`, `String`, or any `Widget`
    /// (since `&str: Widget`, `String: Widget`, `Text: Widget`, etc.).
    pub fn title(mut self, title: impl IntoOptionalView) -> Self {
        self.title = title.into_optional_view();
        self.custom = None;
        self
    }

    /// Trailing action icons / buttons.
    pub fn trailing(mut self, trailing: impl IntoOptionalView) -> Self {
        self.trailing = trailing.into_optional_view();
        self.custom = None;
        self
    }

    /// Fixed height in logical pixels (default 56).
    pub fn height(mut self, pixels: usize) -> Self {
        self.height = Some(pixels as f32);
        self
    }

    /// Background color.
    pub fn bg(mut self, color: Color) -> Self {
        self.background = color;
        self.custom = None;
        self
    }

    box_modifiers!();

    pub fn build(self) -> View {
        let AppBar {
            leading,
            title,
            trailing,
            background,
            height,
            custom,
            modifiers,
        } = self;
        let bar_height = height.unwrap_or(APP_BAR_DEFAULT_HEIGHT as f32) as usize;

        if let Some(custom) = custom {
            // Custom content determines its own size; no fixed height wrapper
            // so the Scaffold's column can allocate remaining space to the body.
            let bar = match height {
                Some(h) => SizedBox::new()
                    .height(h as usize)
                    .child(Align::new(custom).vertical(VerticalAlignment::Center))
                    .build(),
                None => custom,
            };
            return modifiers.apply(bar);
        }

        let mut row = Row::new()
            .spacing(12)
            .cross_alignment(crate::CrossAxisAlignment::Center);

        if let Some(leading) = leading {
            row = row.child(leading);
        } else {
            row = row.child(Icon::new(IconGlyph::Menu).build());
        }

        match title {
            Some(v) => row = row.child(Expanded::new(v)),
            None => {
                if trailing.is_some() {
                    row = row.child(super::Spacer::new());
                }
            }
        }

        if let Some(trailing) = trailing {
            row = row.child(trailing);
        }

        let bar = row.build();
        let bar = SizedBox::new()
            .height(bar_height)
            .child(Align::new(bar).vertical(VerticalAlignment::Center))
            .build();

        let bar = Container::new().child(bar).background(background).build();

        modifiers.apply(bar)
    }
}

impl Widget for AppBar {
    fn build(self) -> View {
        AppBar::build(self)
    }
}

/// Converts anything into an optional [`View`] for `AppBar` slots.
///
/// Implemented for `Option<View>` (pass-through) and for any
/// [`Widget`](crate::Widget) (wrapped in `Some`). This lets the
/// declarative `ui!` macro pass either a bare widget or a pre-built
/// `Option<View>` to `leading`, `title`, and `trailing`.
pub trait IntoOptionalView {
    fn into_optional_view(self) -> Option<View>;
}

impl<T: Widget> IntoOptionalView for T {
    fn into_optional_view(self) -> Option<View> {
        Some(self.build())
    }
}

impl IntoOptionalView for Option<View> {
    fn into_optional_view(self) -> Option<View> {
        self
    }
}
