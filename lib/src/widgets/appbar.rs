use super::modifiers::{ViewModifiers, box_modifiers};
use super::{Align, Container, Expanded, Icon, Row, SizedBox, Text, Widget};
use crate::{Color, IconGlyph, VerticalAlignment, View};

/// Top bar of the scaffold.
///
/// Two ways to build it:
///
/// * `AppBar::simple(background, title, icons)` — ready-made bar with a
///   background color, a title text and trailing action icons.
/// * `AppBar::custom(container)` — fully custom bar built from any
///   `Widget` (typically a `Container` with whatever layout you want).
///
/// The fields are public so you can also construct it with struct
/// literal syntax: `AppBar { leading, title, trailing, height, background, .. }`.
pub struct AppBar {
    /// Leading content (icon, button, etc.).
    pub leading: Option<View>,
    /// Title text in the center (expanded).
    pub title: Option<View>,
    /// Trailing action icons/buttons (left-to-right).
    pub trailing: Option<View>,
    /// Background color of the bar.
    pub background: Option<Color>,
    /// Fixed height of the bar; content is centered vertically.
    pub height: Option<usize>,
    /// Fully custom content, replaces leading/title/trailing/background.
    pub custom: Option<View>,
    modifiers: ViewModifiers,
}

impl Default for AppBar {
    fn default() -> Self {
        Self::empty()
    }
}

impl AppBar {
    /// Empty app bar (no background, title, icons or custom content).
    pub fn new() -> Self {
        Self::empty()
    }

    /// Empty app bar (no background, title, icons or custom content).
    pub fn empty() -> Self {
        Self {
            leading: None,
            title: None,
            trailing: None,
            background: None,
            height: None,
            custom: None,
            modifiers: ViewModifiers::default(),
        }
    }

    /// Ready-made app bar: background color, title text and trailing
    /// action icons. `icons` are already-built views, typically
    /// `IconButton::new(id, glyph, label).build()`.
    ///
    /// This is the shorthand for `AppBar(background, text, icons)`.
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
            background: Some(background),
            height: None,
            custom: None,
            modifiers: ViewModifiers::default(),
        }
    }

    /// Fully custom app bar built from any `Widget`, typically a
    /// `Container` with your own layout. Replaces the default
    /// background/title/icons structure entirely.
    ///
    /// This is the shorthand for `AppBar(Container)`.
    pub fn custom(container: impl Widget) -> Self {
        Self {
            leading: None,
            title: None,
            trailing: None,
            background: None,
            height: None,
            custom: Some(container.build()),
            modifiers: ViewModifiers::default(),
        }
    }

    /// Builder: leading content (icon, button, etc.).
    pub fn leading(mut self, leading: impl Widget) -> Self {
        self.leading = Some(leading.build());
        self.custom = None;
        self
    }

    /// Builder: title text.
    pub fn title(mut self, title: impl Widget) -> Self {
        self.title = Some(title.build());
        self.custom = None;
        self
    }

    /// Builder: trailing icons/buttons.
    pub fn trailing(mut self, trailing: impl Widget) -> Self {
        self.trailing = Some(trailing.build());
        self.custom = None;
        self
    }

    /// Fixed height of the bar; the content is centered vertically.
    pub fn height(mut self, height: usize) -> Self {
        self.height = Some(height);
        self
    }

    /// Background color.
    pub fn bg(mut self, color: Color) -> Self {
        self.background = Some(color);
        self.custom = None;
        self
    }

    box_modifiers!();

    pub fn build(self) -> View {
        // Fully custom bar: render the container as-is.
        if let Some(custom) = self.custom {
            let bar = match self.height {
                Some(height) => SizedBox::new()
                    .height(height)
                    .child(Align::new(custom).vertical(VerticalAlignment::Center))
                    .build(),
                None => custom,
            };
            return self.modifiers.apply(bar);
        }

        // Default bar: leading, expanded title, trailing.
        let mut row = Row::new()
            .spacing(12)
            .cross_alignment(crate::CrossAxisAlignment::Center);

        if let Some(leading) = self.leading {
            row = row.child(leading);
        } else {
            row = row.child(Icon::new(IconGlyph::Menu).build());
        }

        if let Some(title) = self.title {
            row = row.child(Expanded::new(title));
        } else if self.trailing.is_some() {
            row = row.child(super::Spacer::new());
        }

        if let Some(trailing) = self.trailing {
            row = row.child(trailing);
        }

        let bar = row.build();
        let bar = match self.height {
            Some(height) => SizedBox::new()
                .height(height)
                .child(Align::new(bar).vertical(VerticalAlignment::Center))
                .build(),
            None => bar,
        };

        let bar = match self.background {
            Some(color) => Container::new().child(bar).background(color).build(),
            None => bar,
        };

        self.modifiers.apply(bar)
    }
}

impl Widget for AppBar {
    fn build(self) -> View {
        AppBar::build(self)
    }
}
