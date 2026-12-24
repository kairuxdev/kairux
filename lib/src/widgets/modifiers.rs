//! Shared modifiers for the declarative builders.
//!
//! Concrete responsibility: store the modifiers a builder
//! has received and apply them **exactly once, in a fixed
//! documented order**, to the `View` already built with the
//! existing functional constructors. There is no second
//! semantics: every setter here ends up calling the
//! same-named `View` modifier.
//!
//! Fixed application order in `apply`: background (solid or
//! gradient, the last setter wins because they share a
//! field) → outline → elevation → pressed overlay → radius
//! → `content_max_width` → padding → gap → flex → stretch.
//! `View` fields are independent except for
//! background/gradient, so the order is only observable
//! there.

use super::constrained::ConstrainedBox;
use super::style::{ComponentStyle, ResolvedStyle};
use crate::core::{BlendMode, ColorA, ImageFilter, LayerOptions, Vector};
use crate::{BoxConstraints, Color, CrossAxisAlignment, MainAxisAlignment, View};

#[derive(Clone, Copy)]
enum Background {
    // API-24: solid fills accept alpha (`ColorA`); opaque
    // `Color` converts via `From`. Alpha < 255 folds into
    // the widget's group opacity at apply time (the core
    // `View` background is opaque; see `apply`).
    Solid(ColorA),
    Gradient(Color, Color),
}

/// Pending modifiers of a builder, not yet applied.
#[derive(Default)]
pub struct ViewModifiers {
    background: Option<Background>,
    outline: Option<ColorA>,
    elevation: u8,
    pressed_overlay: Option<(Color, u8)>,
    radius: usize,
    content_max_width: Option<usize>,
    padding: Option<usize>,
    gap: Option<usize>,
    flex: Option<u32>,
    main_alignment: Option<MainAxisAlignment>,
    cross_alignment: Option<CrossAxisAlignment>,
    stretch: bool,
    overflow: Option<crate::OverflowPolicy>,
    layer_options: Option<LayerOptions>,
    backdrop_blur: Option<f32>,
    min_width: Option<usize>,
    min_height: Option<usize>,
    // Whether the field was set through a public setter (as
    // opposed to a component preset from `with_surface`).
    // Presets belong to the defaults layer; only explicit
    // setters join the explicit style layer (Phase 07B).
    background_explicit: bool,
    padding_explicit: bool,
    radius_explicit: bool,
}

impl ViewModifiers {
    /// Modifiers with an initial `flex` already set (Spacer/Expanded).
    pub(crate) fn with_flex(weight: u32) -> Self {
        Self {
            flex: Some(weight),
            ..Self::default()
        }
    }

    /// Modifiers with the component's default background,
    /// padding, and radius (Chip/Badge); builder setters
    /// override them.
    pub(crate) fn with_surface(
        background: Option<impl Into<ColorA>>,
        padding: usize,
        radius: usize,
    ) -> Self {
        Self {
            background: background.map(|c| Background::Solid(c.into())),
            padding: Some(padding),
            radius,
            ..Self::default()
        }
    }

    pub(crate) fn padding_value(&self) -> usize {
        self.padding.unwrap_or(0)
    }

    pub(crate) fn set_background(&mut self, color: ColorA) {
        self.background = Some(Background::Solid(color));
        self.background_explicit = true;
    }

    /// Folds an additional alpha factor (0..=255) into the
    /// group opacity (API-24): translucent style colors
    /// fade the widget layer instead of dropping alpha.
    pub(crate) fn fold_opacity(&mut self, alpha: u8) {
        if alpha == 255 {
            return;
        }
        let current = self.layer_options_or_default().opacity;
        let folded = ((u32::from(current) * u32::from(alpha) + 127) / 255) as u8;
        self.layer_options_or_default().opacity = folded;
    }

    pub(crate) fn set_gradient(&mut self, top: Color, bottom: Color) {
        self.background = Some(Background::Gradient(top, bottom));
        self.background_explicit = true;
    }

    pub(crate) fn set_min_width(&mut self, pixels: usize) {
        self.min_width = Some(pixels);
    }

    pub(crate) fn set_min_height(&mut self, pixels: usize) {
        self.min_height = Some(pixels);
    }

    pub(crate) fn take_padding(&mut self) -> Option<usize> {
        self.padding.take()
    }

    pub(crate) fn has_background(&self) -> bool {
        self.background.is_some()
    }

    fn has_gradient(&self) -> bool {
        matches!(self.background, Some(Background::Gradient(..)))
    }

    /// The explicit-customization layer formed by the public
    /// setters called on this builder (precedence layer 6 of
    /// Phase 07B). Component presets (`with_surface`) are not
    /// included: they belong to the defaults layer. A gradient
    /// cannot be represented in a `ComponentStyle`; it stays
    /// untouched because `apply_style` never overwrites it.
    pub(crate) fn explicit_style(&self) -> ComponentStyle {
        let mut style = ComponentStyle::new();
        if self.background_explicit
            && let Some(Background::Solid(color)) = self.background
        {
            style = style.background(color);
        }
        if self.padding_explicit
            && let Some(padding) = self.padding
        {
            style = style.padding(padding);
        }
        if self.radius_explicit && self.radius > 0 {
            style = style.radius(self.radius);
        }
        if self.elevation > 0 {
            style = style.elevation(self.elevation);
        }
        if let Some(color) = self.outline {
            style = style.outline(color);
        }
        if let Some((color, coverage)) = self.pressed_overlay {
            style = style.pressed_overlay(color, coverage);
        }
        if self
            .layer_options
            .is_some_and(|options| options.opacity != 255)
        {
            style = style.opacity(self.layer_options.unwrap().opacity);
        }
        if let Some(width) = self.min_width {
            style = style.min_width(width);
        }
        if let Some(height) = self.min_height {
            style = style.min_height(height);
        }
        style
    }

    /// Writes a resolved style over these modifiers. Fields
    /// the resolution left unset keep their current values
    /// (including component presets); a gradient background
    /// is never overwritten by a solid color.
    pub(crate) fn apply_style(&mut self, style: &ResolvedStyle) {
        if !self.has_gradient()
            && let Some(color) = style.background_color()
        {
            // Translucent style backgrounds fade the widget
            // layer (folded at apply time from the stored
            // ColorA); opaque colors are unchanged.
            if color.a < 255 {
                self.fold_opacity(color.a);
            }
            self.set_background(color);
        }
        if let Some(padding) = style.padding_value() {
            self.set_padding(padding);
        }
        if let Some(color) = style.outline_color() {
            if color.a < 255 {
                self.fold_opacity(color.a);
            }
            self.set_outline(color);
        }
        if let Some(radius) = style.radius_value() {
            self.set_rounded(radius);
        }
        if let Some(elevation) = style.elevation_value() {
            self.elevation = elevation;
        }
        if let Some((color, coverage)) = style.pressed_overlay_value() {
            // Overlay alpha folds into effective coverage
            // (the overlay is drawn at that coverage), so
            // translucency is exact, not an opacity side
            // effect on the whole widget.
            let effective = ((u32::from(coverage) * u32::from(color.a) + 127) / 255) as u8;
            self.set_pressed_overlay(color.rgb(), effective);
        }
        if let Some(opacity) = style.opacity_value() {
            self.set_opacity(opacity);
        }
        if let Some(width) = style.min_width_value() {
            self.min_width = Some(width);
        }
        if let Some(height) = style.min_height_value() {
            self.min_height = Some(height);
        }
    }

    pub(crate) fn set_outline(&mut self, color: ColorA) {
        self.outline = Some(color);
    }

    pub(crate) fn set_elevation(&mut self, depth: u8) {
        self.elevation = depth;
    }

    pub(crate) fn set_pressed_overlay(&mut self, color: Color, coverage: u8) {
        self.pressed_overlay = Some((color, coverage));
    }

    pub(crate) fn set_rounded(&mut self, radius: usize) {
        self.radius = radius;
        self.radius_explicit = true;
    }

    pub(crate) fn set_content_max_width(&mut self, width: usize) {
        self.content_max_width = Some(width);
    }

    pub(crate) fn set_padding(&mut self, pixels: usize) {
        self.padding = Some(pixels);
        self.padding_explicit = true;
    }

    pub(crate) fn set_gap(&mut self, pixels: usize) {
        self.gap = Some(pixels);
    }

    pub(crate) fn set_flex(&mut self, weight: u32) {
        self.flex = Some(weight);
    }

    pub(crate) fn flex_value(&self) -> u32 {
        self.flex.unwrap_or(0)
    }

    pub(crate) fn set_main_alignment(&mut self, alignment: MainAxisAlignment) {
        self.main_alignment = Some(alignment);
    }

    pub(crate) fn set_cross_alignment(&mut self, alignment: CrossAxisAlignment) {
        self.cross_alignment = Some(alignment);
    }

    pub(crate) fn set_stretch(&mut self) {
        self.stretch = true;
    }

    pub(crate) fn set_overflow(&mut self, policy: crate::OverflowPolicy) {
        self.overflow = Some(policy);
    }

    fn layer_options_or_default(&mut self) -> &mut LayerOptions {
        self.layer_options.get_or_insert_with(LayerOptions::default)
    }

    pub(crate) fn set_opacity(&mut self, opacity: u8) {
        self.layer_options_or_default().opacity = opacity;
    }

    pub(crate) fn set_blur(&mut self, sigma: f32) {
        self.layer_options_or_default().filter = Some(ImageFilter::GaussianBlur { sigma });
    }

    pub(crate) fn set_backdrop_blur(&mut self, sigma: f32) {
        self.backdrop_blur = Some(sigma);
    }

    pub(crate) fn set_blend_mode(&mut self, mode: BlendMode) {
        self.layer_options_or_default().blend_mode = mode;
    }

    pub(crate) fn set_drop_shadow(
        &mut self,
        color: ColorA,
        offset: Vector,
        blur_sigma: f32,
        spread: f32,
    ) {
        self.layer_options_or_default().filter = Some(ImageFilter::DropShadow {
            color,
            offset,
            blur_sigma,
            spread,
        });
    }

    /// Applies the modifiers in the module's documented order.
    pub(crate) fn apply(self, view: View) -> View {
        let view = match self.background {
            Some(Background::Solid(color)) => view.background(color.rgb()),
            Some(Background::Gradient(top, bottom)) => view.gradient(top, bottom),
            None => view,
        };
        let view = match self.outline {
            Some(color) => view.outline(color.rgb()),
            None => view,
        };
        let view = if self.elevation > 0 {
            view.elevation(self.elevation)
        } else {
            view
        };
        let view = match self.pressed_overlay {
            Some((color, coverage)) => view.pressed_overlay(color, coverage),
            None => view,
        };
        let view = if self.radius > 0 {
            view.rounded(self.radius)
        } else {
            view
        };
        let view = match self.content_max_width {
            Some(width) => view.content_max_width(width),
            None => view,
        };
        let view = match self.padding {
            Some(pixels) => view.padding(pixels),
            None => view,
        };
        let view = match self.gap {
            Some(pixels) => view.gap(pixels),
            None => view,
        };
        let view = match self.flex {
            Some(weight) => view.flex(weight),
            None => view,
        };
        let view = match self.main_alignment {
            Some(alignment) => view.main_alignment(alignment),
            None => view,
        };
        let view = match self.cross_alignment {
            Some(alignment) => view.cross_alignment(alignment),
            None => view,
        };
        let view = if self.stretch { view.stretch() } else { view };
        let view = match self.overflow {
            Some(policy) => view.overflow(policy),
            None => view,
        };
        // Visual effects last (they wrap the finished subtree;
        // layout and hit-testing do not depend on them).
        let view = match self.layer_options {
            Some(options) => if options.opacity != 255 {
                view.opacity(options.opacity)
            } else {
                view
            }
            .blend_mode(options.blend_mode),
            None => view,
        };
        let view = match self.layer_options.and_then(|o| o.filter) {
            Some(ImageFilter::GaussianBlur { sigma }) => view.blur(sigma),
            Some(ImageFilter::DropShadow {
                color,
                offset,
                blur_sigma,
                spread,
            }) => view.drop_shadow(color, offset, blur_sigma, spread),
            None => view,
        };
        let view = match self.backdrop_blur {
            Some(sigma) => view.backdrop_blur(sigma),
            None => view,
        };
        // Minimum dimensions wrap the finished node last,
        // so inner defaults (e.g. the functional button's
        // own background/padding) are overwritten by these
        // modifiers first. The wrapper is the visible box, so
        // it draws the whole surface: on the inner node, the
        // border and the shadow would trace a smaller box
        // inside it. Padding and effects stay on the node.
        if self.min_width.is_some() || self.min_height.is_some() {
            let mut view = view;
            view.outline = None;
            view.elevation = 0;
            let wrapped = ConstrainedBox::new(BoxConstraints {
                min_width: self.min_width.unwrap_or(0),
                max_width: None,
                min_height: self.min_height.unwrap_or(0),
                max_height: None,
            })
            .child(view)
            .build();
            let wrapped = match self.background {
                Some(Background::Solid(color)) => wrapped.background(color.rgb()),
                Some(Background::Gradient(top, bottom)) => wrapped.gradient(top, bottom),
                None => wrapped,
            };
            let wrapped = match self.outline {
                Some(color) => wrapped.outline(color.rgb()),
                None => wrapped,
            };
            let wrapped = match self.pressed_overlay {
                Some((color, coverage)) => wrapped.pressed_overlay(color, coverage),
                None => wrapped,
            };
            let wrapped = if self.elevation > 0 {
                wrapped.elevation(self.elevation)
            } else {
                wrapped
            };
            if self.radius > 0 {
                wrapped.rounded(self.radius)
            } else {
                wrapped
            }
        } else {
            view
        }
    }
}

/// Generates the box-modifier setters over a
/// `modifiers: ViewModifiers` field. Without
/// `gap`/`spacing`: those only take effect in stacks
/// (columns/rows).
macro_rules! box_modifiers {
    () => {
        pub fn background(mut self, color: impl Into<$crate::ColorA>) -> Self {
            self.modifiers.set_background(color.into());
            self
        }

        pub fn gradient(mut self, top: $crate::Color, bottom: $crate::Color) -> Self {
            self.modifiers.set_gradient(top, bottom);
            self
        }

        pub fn outline(mut self, color: impl Into<$crate::ColorA>) -> Self {
            self.modifiers.set_outline(color.into());
            self
        }

        /// Minimum outer width (logical px).
        pub fn min_width(mut self, pixels: usize) -> Self {
            self.modifiers.set_min_width(pixels);
            self
        }

        /// Minimum outer height (logical px).
        pub fn min_height(mut self, pixels: usize) -> Self {
            self.modifiers.set_min_height(pixels);
            self
        }

        pub fn elevation(mut self, depth: u8) -> Self {
            self.modifiers.set_elevation(depth);
            self
        }

        /// Group opacity of this node's layer (visual only).
        pub fn opacity(mut self, opacity: u8) -> Self {
            self.modifiers.set_opacity(opacity);
            self
        }

        /// Gaussian blur of this node's layer (logical sigma).
        pub fn blur(mut self, sigma: f32) -> Self {
            self.modifiers.set_blur(sigma);
            self
        }

        /// Experimental backdrop blur behind this node.
        pub fn backdrop_blur(mut self, sigma: f32) -> Self {
            self.modifiers.set_backdrop_blur(sigma);
            self
        }

        /// Blend mode of this node's layer onto its parent.
        pub fn blend_mode(mut self, mode: $crate::core::BlendMode) -> Self {
            self.modifiers.set_blend_mode(mode);
            self
        }

        /// Advanced drop shadow behind this node's layer.
        pub fn drop_shadow(
            mut self,
            color: $crate::core::ColorA,
            offset: $crate::core::Vector,
            blur_sigma: f32,
            spread: f32,
        ) -> Self {
            self.modifiers
                .set_drop_shadow(color, offset, blur_sigma, spread);
            self
        }

        pub fn pressed_overlay(mut self, color: $crate::Color, coverage: u8) -> Self {
            self.modifiers.set_pressed_overlay(color, coverage);
            self
        }

        pub fn rounded(mut self, radius: usize) -> Self {
            self.modifiers.set_rounded(radius);
            self
        }

        pub fn content_max_width(mut self, width: usize) -> Self {
            self.modifiers.set_content_max_width(width);
            self
        }

        pub fn padding(mut self, pixels: usize) -> Self {
            self.modifiers.set_padding(pixels);
            self
        }

        pub fn flex(mut self, weight: u32) -> Self {
            self.modifiers.set_flex(weight);
            self
        }

        pub fn stretch(mut self) -> Self {
            self.modifiers.set_stretch();
            self
        }

        /// Overflow policy when content exceeds the
        /// allocated rect (Phase 07H.2).
        pub fn overflow(mut self, policy: $crate::OverflowPolicy) -> Self {
            self.modifiers.set_overflow(policy);
            self
        }
    };
}

/// Like `box_modifiers!` plus `gap`/`spacing` for stacks.
macro_rules! stack_modifiers {
    () => {
        pub fn background(mut self, color: impl Into<$crate::ColorA>) -> Self {
            self.modifiers.set_background(color.into());
            self
        }

        pub fn gradient(mut self, top: $crate::Color, bottom: $crate::Color) -> Self {
            self.modifiers.set_gradient(top, bottom);
            self
        }

        pub fn outline(mut self, color: impl Into<$crate::ColorA>) -> Self {
            self.modifiers.set_outline(color.into());
            self
        }

        /// Minimum outer width (logical px).
        pub fn min_width(mut self, pixels: usize) -> Self {
            self.modifiers.set_min_width(pixels);
            self
        }

        /// Minimum outer height (logical px).
        pub fn min_height(mut self, pixels: usize) -> Self {
            self.modifiers.set_min_height(pixels);
            self
        }

        pub fn elevation(mut self, depth: u8) -> Self {
            self.modifiers.set_elevation(depth);
            self
        }

        /// Group opacity of this node's layer (visual only).
        pub fn opacity(mut self, opacity: u8) -> Self {
            self.modifiers.set_opacity(opacity);
            self
        }

        /// Gaussian blur of this node's layer (logical sigma).
        pub fn blur(mut self, sigma: f32) -> Self {
            self.modifiers.set_blur(sigma);
            self
        }

        /// Experimental backdrop blur behind this node.
        pub fn backdrop_blur(mut self, sigma: f32) -> Self {
            self.modifiers.set_backdrop_blur(sigma);
            self
        }

        /// Blend mode of this node's layer onto its parent.
        pub fn blend_mode(mut self, mode: $crate::core::BlendMode) -> Self {
            self.modifiers.set_blend_mode(mode);
            self
        }

        /// Advanced drop shadow behind this node's layer.
        pub fn drop_shadow(
            mut self,
            color: $crate::core::ColorA,
            offset: $crate::core::Vector,
            blur_sigma: f32,
            spread: f32,
        ) -> Self {
            self.modifiers
                .set_drop_shadow(color, offset, blur_sigma, spread);
            self
        }

        pub fn pressed_overlay(mut self, color: $crate::Color, coverage: u8) -> Self {
            self.modifiers.set_pressed_overlay(color, coverage);
            self
        }

        pub fn rounded(mut self, radius: usize) -> Self {
            self.modifiers.set_rounded(radius);
            self
        }

        pub fn content_max_width(mut self, width: usize) -> Self {
            self.modifiers.set_content_max_width(width);
            self
        }

        pub fn padding(mut self, pixels: usize) -> Self {
            self.modifiers.set_padding(pixels);
            self
        }

        /// Separation between children; alias of `gap` in stacks.
        pub fn spacing(mut self, pixels: usize) -> Self {
            self.modifiers.set_gap(pixels);
            self
        }

        pub fn gap(mut self, pixels: usize) -> Self {
            self.modifiers.set_gap(pixels);
            self
        }

        pub fn flex(mut self, weight: u32) -> Self {
            self.modifiers.set_flex(weight);
            self
        }

        pub fn stretch(mut self) -> Self {
            self.modifiers.set_stretch();
            self
        }

        pub fn main_alignment(mut self, alignment: $crate::MainAxisAlignment) -> Self {
            self.modifiers.set_main_alignment(alignment);
            self
        }

        pub fn cross_alignment(mut self, alignment: $crate::CrossAxisAlignment) -> Self {
            self.modifiers.set_cross_alignment(alignment);
            self
        }

        /// Overflow policy when content exceeds the
        /// allocated rect (Phase 07H.2).
        pub fn overflow(mut self, policy: $crate::OverflowPolicy) -> Self {
            self.modifiers.set_overflow(policy);
            self
        }
    };
}

pub(crate) use box_modifiers;
pub(crate) use stack_modifiers;
