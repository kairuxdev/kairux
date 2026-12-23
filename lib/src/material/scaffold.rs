use crate::{
    Color, View, Widget, colors::Colors,
    widgets::{BuildContext, column, container, expanded, sized_box},
};
use crate::widgets::AppBar;

use super::MaterialTheme;

pub(crate) const SCAFFOLD_BODY_REGION: &str = "__kairux_scaffold_body";

/// Builds the app's main surface with its theme.
pub struct MaterialApp<'a> {
    theme: &'a MaterialTheme,
}

impl<'a> MaterialApp<'a> {
    pub fn new(theme: &'a MaterialTheme) -> Self {
        Self { theme }
    }

    /// Delivers the theme to the root view and converts its `Scaffold` into a `View`.
    pub fn build(self, home: impl FnOnce(&MaterialTheme) -> Scaffold) -> View {
        home(self.theme).build(self.theme)
    }
}

/// Frame of a Material screen. The top bar is optional and the body
/// receives the remaining space. A scroll inside the body keeps the bar fixed.
///
/// Declarative struct literal:
///
/// ```rust,ignore
/// Scaffold {
///     background: Colors::BLACK,
///     appbar: AppBar {
///         background: Colors::RED,
///         title: "hola",
///         ..Default::default()
///     },
///     body: Center::new(Text::new("hola")).build(),
///     ..Default::default()
/// }
/// ```
pub struct Scaffold {
    /// Main body content.
    pub body: View,
    /// Top app bar.
    pub appbar: AppBar,
    /// Background color.
    pub background: Color,
}

impl Default for Scaffold {
    fn default() -> Self {
        Self::empty()
    }
}

impl Scaffold {
    /// Empty scaffold (surface background, empty app bar, empty body).
    pub fn new() -> Self {
        Self::empty()
    }

    /// Empty scaffold (surface background, empty app bar, empty body).
    pub fn empty() -> Self {
        Self {
            body: sized_box(None, None, None),
            appbar: AppBar::default(),
            background: Colors::SURFACE,
        }
    }

    /// Context-free body constructor.
    pub fn new_body(body: impl Widget) -> Self {
        Self {
            body: body.build(),
            appbar: AppBar::default(),
            background: Colors::SURFACE,
        }
    }

    /// Sets the body slot (replaces any previous body).
    pub fn body(mut self, body: impl Widget) -> Self {
        self.body = body.build();
        self
    }

    /// Declarative child slot: alias of `body` used by the
    /// `ui!` expansion for single-child components.
    pub fn child(self, body: impl Widget) -> Self {
        self.body(body)
    }

    /// Context-built child slot used by the `ui!(ctx; ...)`
    /// expansion.
    pub fn child_ctx(mut self, ctx: &mut crate::BuildContext, body: impl crate::CtxWidget) -> Self {
        self.body = body.build_with_context(ctx);
        self
    }

    /// Sets the app bar directly.
    pub fn appbar(mut self, bar: AppBar) -> Self {
        self.appbar = bar;
        self
    }

    /// Title shorthand: sets the app bar title text.
    pub fn title(mut self, title: impl Widget) -> Self {
        self.appbar = self.appbar.title(title.build());
        self
    }

    /// Background color.
    pub fn background(mut self, color: Color) -> Self {
        self.background = color;
        self
    }

    pub fn build(self, theme: &MaterialTheme) -> View {
        let content = self.body.default_live_region(SCAFFOLD_BODY_REGION);
        let body = expanded(sized_box(None, Some(0), Some(content)));

        // Build the app bar view (always has a default 56 px height).
        let bar = self.appbar.build();
        let bar = theme.surface(bar).padding(14).elevation(2);

        column([bar, body])
            .stretch()
            .background(self.background)
    }
}

impl Widget for Scaffold {
    fn build(self) -> View {
        // Pure context-free use (previews/tests): deterministic
        // light theme. App builds use `ui!(ctx; ...)` or
        // `MaterialApp`, which carry the configured theme.
        self.build(&MaterialTheme::light())
    }

    fn build_with_context(self, ctx: &mut BuildContext) -> View {
        self.build(ctx.theme())
    }
}

impl MaterialTheme {
    /// Gives a component the theme's elevated surface background.
    pub fn surface(&self, child: View) -> View {
        container(child).background(self.colors.elevated)
    }
}
