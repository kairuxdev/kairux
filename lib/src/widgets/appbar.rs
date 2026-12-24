use super::modifiers::{ViewModifiers, box_modifiers};
use super::text::DEFAULT_TEXT_COLOR;
use super::{Align, Container, Expanded, Row, SizedBox, Text, Widget};
use crate::core::Content;
use crate::{Color, VerticalAlignment, View, colors::Colors};

/// Top bar of the scaffold.
///
/// Inside `ui!`/`app!` only the wanted properties are written:
///
/// ```rust,ignore
/// Scaffold {
///     appbar: AppBar {
///         background: Colors::RED,
///         title: Text("hola") { color: Colors::WHITE },
///     },
///     body: Center(Text("Hola")),
/// }
/// ```
///
/// Outside the macros:
///
/// * Builder: `AppBar::new().title("hola").background(Colors::RED)`.
/// * `AppBar::simple(background, title, icons)`: background, title
///   text and trailing icons, ready out of the box.
/// * `AppBar::custom(container)`: any `Widget` replaces the content.
/// * Struct literal, completed with `..Default::default()`.
///
/// Inside a `Scaffold` the bar is 56 logical px tall, or exactly the
/// optional `height`, so it never steals the body's space. Its side
/// margins (14 px, or `padding`) do not add to that height. Nothing is
/// drawn that was not declared: a menu icon goes in `leading`.
pub struct AppBar {
    /// Leading content (icon, back button, …). Empty by default.
    pub leading: Option<View>,
    /// Title text centered and expanded.
    pub title: Option<View>,
    /// Trailing action icons / buttons.
    pub trailing: Option<View>,
    /// Background color. The default (`Colors::SURFACE`) follows the
    /// theme: the bar shows the surface it is placed on.
    pub background: Color,
    /// Total height in logical pixels; `None` uses the default (56).
    pub height: Option<usize>,
    /// Fully custom content, replaces leading/title/trailing/background.
    pub custom: Option<View>,
    /// Box modifiers (padding, etc.). Public for struct literal construction.
    pub modifiers: ViewModifiers,
}

const APP_BAR_DEFAULT_HEIGHT: usize = 56;
/// Side margin of the bar inside a `Scaffold`.
const APP_BAR_SIDE_MARGIN: usize = 14;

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
            leading: None,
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
    /// Accepts any `Widget` or `Option<View>`.
    pub fn leading(mut self, leading: impl IntoOptionalView) -> Self {
        self.leading = leading.into_optional_view();
        self.custom = None;
        self
    }

    /// Title text. Accepts `&'static str`, `String`, any `Widget`, or `Option<View>`.
    pub fn title(mut self, title: impl IntoOptionalView) -> Self {
        self.title = title.into_optional_view();
        self.custom = None;
        self
    }

    /// Trailing action icons / buttons.
    /// Accepts any `Widget` or `Option<View>`.
    pub fn trailing(mut self, trailing: impl IntoOptionalView) -> Self {
        self.trailing = trailing.into_optional_view();
        self.custom = None;
        self
    }

    /// Total height in logical pixels, replacing the default (56).
    pub fn height(mut self, pixels: usize) -> Self {
        self.height = Some(pixels);
        self
    }

    /// Background color.
    pub fn bg(mut self, color: Color) -> Self {
        self.custom = None;
        self.background(color)
    }

    box_modifiers!();

    /// Whether nothing was declared, so a `Scaffold` shows no bar.
    fn is_unset(&self) -> bool {
        self.leading.is_none()
            && self.title.is_none()
            && self.trailing.is_none()
            && self.custom.is_none()
            && self.height.is_none()
            && self.background == Colors::SURFACE
            && !self.modifiers.has_background()
    }

    /// The bar as the top strip of a `Scaffold`: its background and
    /// modifiers cover the whole strip. `None` when it is empty.
    pub(crate) fn into_strip(mut self, theme: &crate::material::MaterialTheme) -> Option<View> {
        if self.is_unset() {
            return None;
        }
        // Margins only at the sides, so they never add to the height.
        let strip = |content, margin| {
            let side = || SizedBox::new().width(margin);
            let row = Row::new()
                .child(side())
                .child(Expanded::new(content))
                .child(side());
            theme.surface(row.build()).elevation(2)
        };
        if self.custom.is_some() {
            // Custom content keeps its own look on the theme's strip,
            // and its own height unless one is given.
            return Some(if self.height.is_some() {
                strip(self.build(), APP_BAR_SIDE_MARGIN)
            } else {
                theme
                    .surface(self.build())
                    .padding(APP_BAR_SIDE_MARGIN)
                    .elevation(2)
            });
        }
        if self.background != Colors::SURFACE && !self.modifiers.has_background() {
            self.modifiers.set_background(self.background.into());
        }
        if !self.modifiers.has_background() {
            // On the theme's surface, content that chose no color
            // follows the theme, or it would vanish in dark mode.
            let ink = theme.colors.on_surface;
            if let Some(View {
                content: Content::Typography { color, .. },
                ..
            }) = &mut self.title
                && *color == DEFAULT_TEXT_COLOR
            {
                *color = ink;
            }
        }
        let mut modifiers = std::mem::take(&mut self.modifiers);
        let margin = modifiers.take_padding().unwrap_or(APP_BAR_SIDE_MARGIN);
        self.background = Colors::SURFACE;
        Some(modifiers.apply(strip(self.build(), margin)))
    }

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
        let bar_height = height.unwrap_or(APP_BAR_DEFAULT_HEIGHT);

        if let Some(custom) = custom {
            // Custom content determines its own size; no fixed height wrapper
            // so the Scaffold's column can allocate remaining space to the body.
            let bar = match height {
                Some(h) => SizedBox::new()
                    .height(h)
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

        let mut bar = Container::new().child(bar);
        if background != Colors::SURFACE {
            bar = bar.background(background);
        }
        let bar = bar.build();

        modifiers.apply(bar)
    }
}

/// Any built view can be a bar: it becomes its custom content.
impl From<View> for AppBar {
    fn from(content: View) -> Self {
        Self::custom(content)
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
/// `Option<View>` to `leading` and `trailing`.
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
