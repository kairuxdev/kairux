//! Layers & Effects screen: live demos of offscreen layers,
//! group opacity, blend modes, Gaussian blur, drop shadows,
//! opacity masks and backdrop blur — all drawn through the
//! recording `Canvas` (`PaintSink` layer API) into the same
//! DisplayList → CpuBackend pipeline as every other demo.
//!
//! Sliders (sigma, opacity, shadow offset) and cycle buttons
//! (blend mode, backdrop toggle) drive the paint parameters
//! from real widget state, repainting on every interaction.

use crate::core::{
    BlendMode, Brush, ColorA, GradientStop, ImageFilter, LayerOptions, OpacityMask, Paint,
    PaintSink, Path, Point, Rect, Vector,
};
use crate::material::MaterialTheme;
use crate::widgets::{
    BuildContext, Column, Custom, Slider, SliderState, Text, Widget, WidgetKey, Wrap,
};
use crate::{Color, CustomPaint, View};

use super::{GalleryApp, section};

fn panel_bg(canvas: &mut dyn PaintSink, height: f32) {
    canvas.draw_rounded_rect(
        Rect::new(0.0, 0.0, 340.0, height),
        14.0,
        &Paint::solid(Color(16, 26, 38)),
    );
}

fn gradient_paint(from: Point, to: Point, top: Color, bottom: Color) -> Paint {
    Paint {
        brush: Brush::LinearGradient {
            from,
            to,
            top,
            bottom,
        },
        ..Paint::default()
    }
}

/// Group opacity vs per-command opacity, with a nested layer.
struct GroupPaint {
    opacity: u8,
}

impl CustomPaint for GroupPaint {
    fn measure(&self) -> (usize, usize) {
        (340, 210)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        panel_bg(canvas, 210.0);
        // Left: individual opacity — the overlap darkens twice.
        for center_x in [70.0, 118.0] {
            canvas.draw_circle(
                Point::new(center_x, 80.0),
                40.0,
                &Paint::solid(Color(255, 140, 60)).with_opacity(self.opacity),
            );
        }
        // Right: one layer — inside it stays opaque, the group
        // blends once at the slider opacity. A nested layer
        // inside proves nesting composes too.
        canvas.save_layer_with_bounds(
            Rect::new(195.0, 25.0, 135.0, 115.0),
            &LayerOptions::default().with_opacity(self.opacity),
        );
        for center_x in [238.0, 286.0] {
            canvas.draw_circle(
                Point::new(center_x, 80.0),
                40.0,
                &Paint::solid(Color(255, 140, 60)),
            );
        }
        canvas.save_layer_with_bounds(
            Rect::new(215.0, 128.0, 100.0, 34.0),
            &LayerOptions::default().with_opacity(200),
        );
        canvas.draw_rounded_rect(
            Rect::new(215.0, 128.0, 100.0, 34.0),
            8.0,
            &Paint::solid(Color(15, 213, 192)),
        );
        canvas.restore_layer();
        canvas.restore_layer();
    }
}

const BLEND_CYCLE: [BlendMode; 7] = [
    BlendMode::SourceOver,
    BlendMode::Source,
    BlendMode::DestinationOver,
    BlendMode::SourceIn,
    BlendMode::DestinationIn,
    BlendMode::Multiply,
    BlendMode::Screen,
];
const BLEND_LABELS: [&str; 7] = [
    "SourceOver",
    "Source",
    "DestinationOver",
    "SourceIn",
    "DestinationIn",
    "Multiply",
    "Screen",
];

/// Every blend mode over a gradient, plus the selected mode big.
struct BlendPaint {
    selected: BlendMode,
}

impl CustomPaint for BlendPaint {
    fn paint(&self, canvas: &mut dyn PaintSink) {
        canvas.draw_rect(
            Rect::new(0.0, 0.0, 340.0, 300.0),
            &gradient_paint(
                Point::new(0.0, 0.0),
                Point::new(0.0, 300.0),
                Color(139, 124, 246),
                Color(15, 213, 192),
            ),
        );
        // Big circle in the selected mode (button 963 cycles).
        canvas.save_layer_with_bounds(
            Rect::new(105.0, 35.0, 130.0, 130.0),
            &LayerOptions::default().with_blend_mode(self.selected),
        );
        canvas.draw_circle(
            Point::new(170.0, 100.0),
            58.0,
            &Paint::solid(Color(255, 120, 40)),
        );
        canvas.restore_layer();
        // One small circle per mode, left to right.
        for (index, mode) in BLEND_CYCLE.iter().enumerate() {
            let center_x = 32.0 + index as f32 * 47.0;
            canvas.save_layer_with_bounds(
                Rect::new(center_x - 20.0, 195.0, 40.0, 40.0),
                &LayerOptions::default().with_blend_mode(*mode),
            );
            canvas.draw_circle(
                Point::new(center_x, 215.0),
                17.0,
                &Paint::solid(Color(255, 230, 120)),
            );
            canvas.restore_layer();
        }
        // DestinationIn strip: squares erased outside a circle.
        canvas.save_layer_with_bounds(
            Rect::new(120.0, 245.0, 100.0, 40.0),
            &LayerOptions::default().with_blend_mode(BlendMode::DestinationIn),
        );
        canvas.draw_circle(
            Point::new(170.0, 265.0),
            30.0,
            &Paint::solid(Color(255, 255, 255)),
        );
        canvas.restore_layer();
    }

    fn measure(&self) -> (usize, usize) {
        (340, 300)
    }
}

fn star_path(center: Point, outer: f32, inner: f32) -> Path {
    let mut path = Path::new();
    let mut first = true;
    for i in 0..10 {
        let (radius, angle) = if i % 2 == 0 {
            (
                outer,
                -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0,
            )
        } else {
            (
                inner,
                -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0,
            )
        };
        let point = Point::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        );
        if first {
            path.move_to(point);
            first = false;
        } else {
            path.line_to(point);
        }
    }
    path.close();
    path
}

/// Sharp shapes vs the same shapes under Gaussian blur.
struct BlurPaint {
    sigma: f32,
}

impl BlurPaint {
    fn shapes(canvas: &mut dyn PaintSink, offset_x: f32) {
        canvas.draw_circle(
            Point::new(offset_x + 45.0, 80.0),
            32.0,
            &gradient_paint(
                Point::new(offset_x + 45.0, 48.0),
                Point::new(offset_x + 45.0, 112.0),
                Color(255, 95, 143),
                Color(167, 139, 250),
            ),
        );
        canvas.draw_rounded_rect(
            Rect::new(offset_x + 95.0, 55.0, 55.0, 55.0),
            10.0,
            &Paint::stroke(Color(15, 213, 192), 5.0),
        );
        canvas.draw_path(
            &star_path(Point::new(offset_x + 60.0, 150.0), 26.0, 11.0),
            &Paint::solid(Color(255, 196, 64)),
        );
    }
}

impl CustomPaint for BlurPaint {
    fn measure(&self) -> (usize, usize) {
        (340, 210)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        panel_bg(canvas, 210.0);
        Self::shapes(canvas, 0.0);
        canvas.save_layer_with_bounds(
            Rect::new(180.0, 20.0, 150.0, 175.0),
            &LayerOptions::default().with_filter(ImageFilter::GaussianBlur { sigma: self.sigma }),
        );
        Self::shapes(canvas, 175.0);
        canvas.restore_layer();
    }
}

/// Drop shadows on a card and on a vector star (offset/blur sliders).
struct ShadowPaint {
    offset: f32,
    blur: f32,
}

impl CustomPaint for ShadowPaint {
    fn measure(&self) -> (usize, usize) {
        (340, 220)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        panel_bg(canvas, 220.0);
        let shadow = ImageFilter::DropShadow {
            color: ColorA::new(0, 0, 0, 170),
            offset: Vector::new(self.offset, self.offset * 0.7),
            blur_sigma: self.blur,
            spread: 3.0,
        };
        canvas.save_layer_with_bounds(
            Rect::new(35.0, 40.0, 150.0, 140.0),
            &LayerOptions::default().with_filter(shadow),
        );
        canvas.draw_rounded_rect(
            Rect::new(55.0, 60.0, 110.0, 85.0),
            12.0,
            &Paint::solid(Color(58, 92, 140)),
        );
        canvas.draw_circle(
            Point::new(110.0, 102.0),
            20.0,
            &Paint::solid(Color(255, 140, 60)),
        );
        canvas.restore_layer();

        canvas.save_layer_with_bounds(
            Rect::new(215.0, 50.0, 105.0, 125.0),
            &LayerOptions::default().with_filter(shadow),
        );
        canvas.draw_path(
            &star_path(Point::new(267.0, 112.0), 42.0, 18.0),
            &Paint::solid(Color(255, 196, 64)),
        );
        canvas.restore_layer();
    }
}

/// Gradient fade mask (top) and circular path mask (bottom).
struct MaskPaint;

impl CustomPaint for MaskPaint {
    fn measure(&self) -> (usize, usize) {
        (340, 240)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        panel_bg(canvas, 240.0);
        for i in 0..8 {
            let x = i as f32 * 42.5;
            let color = if i % 2 == 0 {
                Color(255, 95, 143)
            } else {
                Color(167, 139, 250)
            };
            canvas.draw_rect(Rect::new(x, 25.0, 42.5, 80.0), &Paint::solid(color));
            canvas.draw_rect(Rect::new(x, 135.0, 42.5, 80.0), &Paint::solid(color));
        }
        canvas.push_opacity_mask(&OpacityMask::linear_gradient(
            Point::new(0.0, 65.0),
            Point::new(340.0, 65.0),
            vec![
                GradientStop::new(0.0, Color(255, 255, 255)),
                GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
            ],
        ));
        canvas.save_layer_with_bounds(Rect::new(0.0, 15.0, 340.0, 100.0), &LayerOptions::default());
        // Re-draw the top band inside the masked layer (the
        // unmasked stripes above stay as the "before" reference
        // is intentionally omitted: the fade itself is the demo).
        for i in 0..8 {
            let x = i as f32 * 42.5;
            canvas.draw_rect(
                Rect::new(x, 25.0, 42.5, 80.0),
                &Paint::solid(Color(255, 255, 255)),
            );
        }
        canvas.restore_layer();
        canvas.pop_opacity_mask();

        let mut circle = Path::new();
        circle.add_circle(Point::new(170.0, 175.0), 58.0);
        canvas.push_opacity_mask(&OpacityMask::path(
            circle,
            crate::core::Transform2D::IDENTITY,
        ));
        canvas.save_layer_with_bounds(
            Rect::new(0.0, 125.0, 340.0, 100.0),
            &LayerOptions::default(),
        );
        for i in 0..8 {
            let x = i as f32 * 42.5;
            canvas.draw_rect(
                Rect::new(x, 135.0, 42.5, 80.0),
                &Paint::solid(Color(255, 220, 90)),
            );
        }
        canvas.restore_layer();
        canvas.pop_opacity_mask();
    }
}

/// Frosted card over blurred backdrop (experimental).
struct BackdropPaint {
    sigma: f32,
    enabled: bool,
}

impl CustomPaint for BackdropPaint {
    fn measure(&self) -> (usize, usize) {
        (340, 230)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        panel_bg(canvas, 230.0);
        canvas.draw_rect(
            Rect::new(10.0, 15.0, 320.0, 200.0),
            &gradient_paint(
                Point::new(10.0, 15.0),
                Point::new(330.0, 215.0),
                Color(232, 73, 15),
                Color(139, 124, 246),
            ),
        );
        for (center, radius, color) in [
            ((70.0, 70.0), 40.0, Color(255, 196, 64)),
            ((280.0, 90.0), 48.0, Color(15, 213, 192)),
            ((120.0, 180.0), 34.0, Color(255, 95, 143)),
        ] {
            canvas.draw_circle(Point::new(center.0, center.1), radius, &Paint::solid(color));
        }
        if self.enabled {
            canvas.draw_backdrop_blur(Rect::new(150.0, 45.0, 175.0, 140.0), self.sigma, 255);
        }
        // Frosted card: translucent layer over the (blurred) backdrop.
        canvas.save_layer_with_bounds(
            Rect::new(170.0, 65.0, 135.0, 100.0),
            &LayerOptions::default().with_opacity(150),
        );
        canvas.draw_rounded_rect(
            Rect::new(170.0, 65.0, 135.0, 100.0),
            14.0,
            &Paint::solid(Color(240, 244, 252)),
        );
        canvas.draw_circle(
            Point::new(205.0, 105.0),
            16.0,
            &Paint::solid(Color(58, 92, 140)),
        );
        canvas.draw_rect(
            Rect::new(232.0, 92.0, 55.0, 10.0),
            &Paint::solid(Color(120, 135, 160)),
        );
        canvas.draw_rect(
            Rect::new(232.0, 112.0, 40.0, 10.0),
            &Paint::solid(Color(120, 135, 160)),
        );
        canvas.restore_layer();
    }
}

/// Integrated modern card: gradient backdrop, shadowed
/// translucent card, multiply accent and a blurred chip.
struct CombinedPaint {
    sigma: f32,
    opacity: u8,
}

impl CustomPaint for CombinedPaint {
    fn measure(&self) -> (usize, usize) {
        (340, 260)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        canvas.draw_rect(
            Rect::new(0.0, 0.0, 340.0, 260.0),
            &gradient_paint(
                Point::new(0.0, 0.0),
                Point::new(340.0, 260.0),
                Color(24, 32, 54),
                Color(58, 40, 92),
            ),
        );
        canvas.draw_circle(
            Point::new(290.0, 45.0),
            55.0,
            &Paint::solid(Color(255, 95, 143)).with_opacity(200),
        );
        canvas.draw_circle(
            Point::new(35.0, 215.0),
            45.0,
            &Paint::solid(Color(15, 213, 192)).with_opacity(180),
        );
        canvas.save_layer_with_bounds(
            Rect::new(35.0, 45.0, 270.0, 165.0),
            &LayerOptions {
                opacity: self.opacity,
                blend_mode: BlendMode::SourceOver,
                filter: Some(ImageFilter::DropShadow {
                    color: ColorA::new(0, 0, 0, 160),
                    offset: Vector::new(6.0, 10.0),
                    blur_sigma: 8.0,
                    spread: 2.0,
                }),
            },
        );
        canvas.draw_rounded_rect(
            Rect::new(35.0, 45.0, 270.0, 165.0),
            18.0,
            &Paint::solid(Color(238, 242, 250)).with_opacity(215),
        );
        canvas.save_layer_with_bounds(
            Rect::new(230.0, 60.0, 65.0, 65.0),
            &LayerOptions::default().with_blend_mode(BlendMode::Multiply),
        );
        canvas.draw_circle(
            Point::new(262.0, 92.0),
            30.0,
            &Paint::solid(Color(255, 196, 64)),
        );
        canvas.restore_layer();
        canvas.draw_rect(
            Rect::new(55.0, 70.0, 140.0, 14.0),
            &Paint::solid(Color(58, 92, 140)),
        );
        canvas.draw_rect(
            Rect::new(55.0, 95.0, 95.0, 10.0),
            &Paint::solid(Color(120, 135, 160)),
        );
        canvas.draw_rect(
            Rect::new(55.0, 115.0, 120.0, 10.0),
            &Paint::solid(Color(120, 135, 160)),
        );
        canvas.draw_rounded_rect(
            Rect::new(55.0, 150.0, 85.0, 30.0),
            15.0,
            &Paint::solid(Color(232, 73, 15)),
        );
        canvas.restore_layer();

        // Blurred chip overlapping the card's corner.
        canvas.save_layer_with_bounds(
            Rect::new(215.0, 175.0, 95.0, 55.0),
            &LayerOptions::default().with_filter(ImageFilter::GaussianBlur { sigma: self.sigma }),
        );
        canvas.draw_rounded_rect(
            Rect::new(215.0, 175.0, 95.0, 55.0),
            27.0,
            &Paint::solid(Color(255, 95, 143)),
        );
        canvas.restore_layer();
    }
}

fn slider_value(ctx: &BuildContext, key: &WidgetKey, default: f32) -> f32 {
    ctx.peek_state::<SliderState>(key)
        .map(|state| state.value())
        .unwrap_or(default)
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let sigma_key = WidgetKey::new("gallery-layers", "sigma");
    let opacity_key = WidgetKey::new("gallery-layers", "opacity");
    let offset_key = WidgetKey::new("gallery-layers", "offset");
    let sigma = slider_value(ctx, &sigma_key, 6.0);
    let offset = slider_value(ctx, &offset_key, 8.0);
    let opacity = (slider_value(ctx, &opacity_key, 85.0) * 255.0 / 100.0) as u8;
    let blend = BLEND_CYCLE[app.layer_blend % 7];

    let slider = |key: WidgetKey,
                  id: u64,
                  label: &'static str,
                  min: f32,
                  max: f32,
                  step: f32,
                  initial: f32,
                  ctx: &mut BuildContext| {
        Slider::new(key, crate::ButtonId(id))
            .themed()
            .range(min, max)
            .step(step)
            .initial(initial)
            .label(Text::new(label).color(theme.colors.on_surface))
            .build(ctx)
    };

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Group opacity",
            "Left: per-command opacity (the overlap blends twice). Right: one layer; inside everything is opaque and the group blends once. Includes a nested layer.",
            Custom::from_paint(GroupPaint { opacity }).build(),
        ))
        .child(section(
            theme,
            "Controls",
            "Blur sigma, group opacity, and shadow offset drive the demos live; the buttons cycle blend mode and experimental backdrop blur.",
            Column::new()
                .spacing(10)
                .stretch()
                .child(slider(sigma_key, 960, "Blur sigma", 0.0, 16.0, 1.0, 6.0, ctx))
                .child(slider(opacity_key, 961, "Group opacity (%)", 10.0, 100.0, 5.0, 85.0, ctx))
                .child(slider(offset_key, 962, "Shadow offset", -24.0, 24.0, 2.0, 8.0, ctx))
                .child(
                    Wrap::new()
                        .spacing(8)
                        .child(theme.filled_tonal_button(
                            crate::ButtonId(963),
                            format!("Blend: {}", BLEND_LABELS[app.layer_blend % 7]),
                        ))
                        .child(theme.filled_tonal_button(
                            crate::ButtonId(964),
                            format!("Backdrop: {}", if app.layer_backdrop { "On" } else { "Off" }),
                        )),
                ),
        ))
        .child(section(
            theme,
            "Blend modes",
            "Large circle in the chosen mode (Blend button). Below, one circle per mode over the gradient: SourceOver, Source, DestinationOver, SourceIn, DestinationIn, Multiply, and Screen, in premultiplied space.",
            Custom::from_paint(BlendPaint { selected: blend }).build(),
        ))
        .child(section(
            theme,
            "Gaussian blur",
            "The same sharp shapes on the left and under the filter on the right (slider sigma). Separable blur on premultiplied channels: no dark halos.",
            Custom::from_paint(BlurPaint { sigma }).build(),
        ))
        .child(section(
            theme,
            "Advanced shadows",
            "Card and vector star with layer shadow: colored silhouette, offset (slider), spread, and own Gaussian blur.",
            Custom::from_paint(ShadowPaint { offset, blur: sigma }).build(),
        ))
        .child(section(
            theme,
            "Opacity masks",
            "Top: gradient mask fading the band. Bottom: circular path mask over the pattern. The mask multiplies the layer result once per pixel.",
            Custom::from_paint(MaskPaint).build(),
        ))
        .child(section(
            theme,
            "Backdrop blur experimental",
            "Translucent card over the blurred region (only that region, with its margin). Toggle it with the Backdrop button and move the sigma.",
            Custom::from_paint(BackdropPaint {
                sigma,
                enabled: app.layer_backdrop,
            })
            .build(),
        ))
        .child(section(
            theme,
            "Combined UI (translucent cards)",
            "Integration: gradient background, shadowed card with group opacity, Multiply-mode nested accent, and blurred chip — all through our own pipeline.",
            Custom::from_paint(CombinedPaint { sigma, opacity }).build(),
        ))
        .child(
            Text::new("Everything goes through DisplayList -> CpuBackend -> premultiplied surfaces (no GPU).")
                .wrap(crate::TextWrap::Word),
        )
        .build()
}
