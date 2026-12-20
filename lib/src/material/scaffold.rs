use crate::{
    Color, View, Widget,
    widgets::{BuildContext, column, container, expanded, sized_box},
};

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
pub struct Scaffold {
    body: View,
    app_bar: Option<View>,
    background: Option<Color>,
}

impl Scaffold {
    pub fn new(body: impl Widget) -> Self {
        Self {
            body: body.build(),
            app_bar: None,
            background: None,
        }
    }

    /// Declarative title shorthand: an `AppBar` whose
    /// expanded title slot holds `title`. Setting a second
    /// title replaces this shorthand; call `app_bar` for a
    /// fully custom bar.
    pub fn title(mut self, title: impl Widget) -> Self {
        self.app_bar = Some(
            crate::widgets::AppBar::new()
                .title(title)
                .build(),
        );
        self
    }

    /// Empty shell for declarative construction (`ui!`):
    /// the body slot is filled with `body`/`child`.
    pub fn empty() -> Self {
        Self {
            body: sized_box(None, None, None),
            app_bar: None,
            background: None,
        }
    }

    /// Context-built body (Phase M01): stateful subtrees
    /// compose into a Scaffold without manual pre-building.
    pub fn new_ctx(body: impl crate::CtxWidget, ctx: &mut crate::BuildContext) -> Self {
        Self {
            body: body.build_with_context(ctx),
            app_bar: None,
            background: None,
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
    pub fn child_ctx(
        mut self,
        ctx: &mut crate::BuildContext,
        body: impl crate::CtxWidget,
    ) -> Self {
        self.body = body.build_with_context(ctx);
        self
    }

    pub fn app_bar(mut self, bar: impl Widget) -> Self {
        self.app_bar = Some(bar.build());
        self
    }

    pub fn background(mut self, color: Color) -> Self {
        self.background = Some(color);
        self
    }

    pub fn build(self, theme: &MaterialTheme) -> View {
        // Zero intrinsic height so the bar reserves its space first.
        // SizedBox also clips the body to its area.
        let content = self.body.default_live_region(SCAFFOLD_BODY_REGION);
        let body = expanded(sized_box(None, Some(0), Some(content)));
        let bar = self
            .app_bar
            .map(|bar| theme.surface(bar).padding(14).elevation(2));
        column(bar.into_iter().chain([body]))
            .stretch()
            .background(self.background.unwrap_or(theme.colors.surface))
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
