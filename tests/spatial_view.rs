//! `SpatialView`: a 3D scene drawn in the same frame as the
//! interface. The pixels need the Vulkan renderer (skipped
//! without it, as in `gpu.rs`); the rest runs everywhere.

#[path = "common/mod.rs"]
mod common;

use std::sync::Arc;

use kairux::core::mesh::fixtures;
use kairux::prelude::*;
use kairux::widgets::GestureDetector;
use kairux::{
    Affine3D, Camera, CameraProjection, Frame, MeshData, MeshId, SceneError, SpatialLight,
    SpatialMaterial, SpatialPlacement, SpatialResources, SpatialScene, SpatialView, Transform2D,
    TransformOrigin, Vec3, transform_view,
};

const BACK: Color = Color(10, 20, 30);
const RED: Color = Color(220, 30, 40);
const BLUE: Color = Color(20, 60, 230);

/// A red square over the middle half of the view and a blue one
/// in its top left corner.
fn squares() -> (Arc<SpatialResources>, Arc<SpatialScene>) {
    let mut meshes = SpatialResources::new();
    let quad = meshes.insert(fixtures::quad()).unwrap();
    let mut scene = SpatialScene::new();
    let red = scene
        .add_instance(&meshes, quad, Affine3D::IDENTITY, true)
        .unwrap();
    scene.set_material(red, SpatialMaterial::unlit(RED));
    let blue = scene
        .add_instance(
            &meshes,
            quad,
            Affine3D::from_linear_translation(
                kairux::Mat3::from_diagonal(Vec3::new(0.25, 0.25, 0.25)),
                Vec3::new(-1.6, 1.6, 0.0),
            ),
            true,
        )
        .unwrap();
    scene.set_material(blue, SpatialMaterial::unlit(BLUE));
    (Arc::new(meshes), Arc::new(scene))
}

/// Looks at `x`, four units tall.
fn camera(x: f32) -> Camera {
    Camera::look_at(
        Vec3::new(x, 0.0, 5.0),
        Vec3::new(x, 0.0, 0.0),
        CameraProjection::Orthographic { half_height: 2.0 },
        0.1,
        100.0,
    )
    .unwrap()
}

fn view(x: f32) -> SpatialView {
    let (meshes, scene) = squares();
    SpatialView::new(meshes, scene, camera(x)).size(100, 100)
}

/// The view with its corner at (40, 40) of the window.
fn placed(child: View) -> View {
    Column::new()
        .child(Padding::new(40).child(Column::new().child(child)))
        .build()
}

fn at(frame: &Frame, x: usize, y: usize) -> Color {
    let (width, _) = frame.pixel_dimensions();
    frame.pixels()[y * width + x]
}

fn close(a: Color, b: Color) -> bool {
    a.0.abs_diff(b.0) <= 3 && a.1.abs_diff(b.1) <= 3 && a.2.abs_diff(b.2) <= 3
}

macro_rules! assert_px {
    ($frame:expr, $x:expr, $y:expr, $color:expr) => {
        let got = at(&$frame, $x, $y);
        assert!(
            close(got, $color),
            "({}, {}): {got:?}, expected {:?}",
            $x,
            $y,
            $color
        );
    };
}

#[test]
fn the_camera_shows_in_the_same_frame() {
    let Some(mut gpu) = common::gpu_frame(200, 200, BACK, "3D view") else {
        return;
    };
    gpu.render(&placed(view(0.0).build())).unwrap();
    assert_px!(gpu, 90, 90, RED);
    assert_px!(gpu, 50, 50, BLUE);
    // Transparent where the scene is empty, nothing outside.
    assert_px!(gpu, 130, 130, BACK);
    assert_px!(gpu, 20, 20, BACK);

    // Two units to the right, half of the red square is left.
    gpu.render(&placed(view(1.0).build())).unwrap();
    assert_px!(gpu, 50, 90, RED);
    assert_px!(gpu, 100, 90, BACK);

    // A background goes behind the scene, not over it.
    gpu.render(&placed(view(0.0).build().background(Color(90, 90, 0))))
        .unwrap();
    assert_px!(gpu, 90, 90, RED);
    assert_px!(gpu, 130, 130, Color(90, 90, 0));
}

#[test]
fn views_of_one_frame_keep_their_own_picture() {
    let Some(mut gpu) = common::gpu_frame(300, 120, BACK, "3D views") else {
        return;
    };
    for _ in 0..3 {
        gpu.render(
            &Row::new()
                .child(view(0.0).build())
                .child(view(1.0).build())
                .child(view(0.0).build())
                .build(),
        )
        .unwrap();
        assert_px!(gpu, 60, 50, RED);
        assert_px!(gpu, 160, 50, BACK);
        assert_px!(gpu, 110, 50, RED);
        assert_px!(gpu, 260, 50, RED);
    }
}

#[test]
fn it_clips_fades_and_turns_like_a_widget() {
    let Some(mut gpu) = common::gpu_frame(200, 200, BACK, "composed 3D view") else {
        return;
    };
    let mix = |a: u8, b: u8| ((u16::from(a) + u16::from(b)) / 2) as u8;
    let half = |c: Color| Color(mix(c.0, BACK.0), mix(c.1, BACK.1), mix(c.2, BACK.2));

    // Rounded corners cut the blue square of the corner.
    gpu.render(&placed(view(0.0).build().rounded(50))).unwrap();
    assert_px!(gpu, 44, 44, BACK);
    assert_px!(gpu, 90, 90, RED);

    // Inside a translucent layer.
    gpu.render(&placed(view(0.0).build().opacity(128))).unwrap();
    assert_px!(gpu, 90, 90, half(RED));
    assert_px!(gpu, 130, 130, BACK);

    // A quarter turn clockwise takes the blue corner to the right,
    // through the stencil clip of transformed content.
    let turned = transform_view(
        Transform2D::from_rotation(std::f32::consts::FRAC_PI_2),
        TransformOrigin::Center,
        view(0.0).build(),
    );
    gpu.render(&placed(turned)).unwrap();
    assert_px!(gpu, 130, 50, BLUE);
    assert_px!(gpu, 50, 50, BACK);
    assert_px!(gpu, 90, 90, RED);
}

#[test]
fn it_is_drawn_at_the_density_of_the_window() {
    let Some(mut gpu) = common::gpu_frame(200, 200, BACK, "dense 3D view") else {
        return;
    };
    gpu.resize_with_density_f32(200, 200, 2.5).unwrap();
    gpu.render(&placed(view(0.0).build())).unwrap();
    // The left edge of the red square, at 65 logical pixels,
    // falls between two physical pixels, not over several.
    assert_px!(gpu, 164, 225, RED);
    assert_px!(gpu, 160, 225, BACK);
    assert_eq!(gpu.gpu_info().spatial_target_width, 250);
}

#[test]
fn the_cpu_shows_only_the_background() {
    let mut frame = Frame::new(200, 200, BACK).unwrap();
    frame
        .render(&placed(view(0.0).build().background(Color(90, 90, 0))))
        .unwrap();
    assert_px!(frame, 90, 90, Color(90, 90, 0));
    assert_px!(frame, 20, 20, BACK);
}

#[test]
fn a_gesture_finds_what_the_view_shows() {
    let (meshes, scene) = squares();
    let placement = SpatialPlacement::new();
    assert!(placement.local_point((90.0, 90.0)).is_none());
    let build = |placement: &SpatialPlacement| {
        SpatialView::new(meshes.clone(), scene.clone(), camera(0.0))
            .size(100, 100)
            .placement(placement)
            .build()
    };
    let pick = |x: f32, y: f32| {
        placement
            .pick(&meshes, &scene, &camera(0.0), (x, y))
            .and_then(|report| report.hit)
            .and_then(|hit| scene.get(hit.instance))
            .map(|instance| instance.material.color)
    };
    let mut frame = Frame::new(200, 200, BACK).unwrap();
    frame.render(&placed(build(&placement))).unwrap();
    assert_eq!(pick(90.0, 90.0), Some(RED));
    assert_eq!(pick(50.0, 50.0), Some(BLUE));
    assert_eq!(pick(130.0, 130.0), None);
    assert!(placement.local_point((20.0, 20.0)).is_none());

    // It follows the view through a transform.
    frame
        .render(&placed(transform_view(
            Transform2D::from_rotation(std::f32::consts::FRAC_PI_2),
            TransformOrigin::Center,
            build(&placement),
        )))
        .unwrap();
    assert_eq!(pick(130.0, 50.0), Some(BLUE));
    assert_eq!(pick(50.0, 50.0), None);
}

#[test]
fn only_views_that_changed_are_drawn_again() {
    let Some(mut gpu) = common::gpu_frame(300, 300, BACK, "3D view reuse") else {
        return;
    };
    let (meshes, scene) = squares();
    let view = |x: f32| SpatialView::new(meshes.clone(), scene.clone(), camera(x)).size(100, 100);
    let pair = |first: f32, top: usize| {
        Column::new()
            .child(
                Padding::new(top).child(
                    Row::new()
                        .child(view(first).build())
                        .child(view(0.0).build()),
                ),
            )
            .build()
    };
    gpu.render(&pair(1.0, 0)).unwrap();
    assert_eq!(gpu.gpu_info().spatial_views_drawn, 2);

    // The first view changes and the one after it stays: only
    // the first is drawn, and not over the picture of the other.
    gpu.render(&pair(1.2, 0)).unwrap();
    assert_eq!(gpu.gpu_info().spatial_views_drawn, 3);
    assert_px!(gpu, 150, 50, RED);
    assert_px!(gpu, 60, 50, BACK);
    // Only its area is painted again: 100x100 of 300x300.
    let percent = gpu.frame_stats().damage_area_percent;
    assert!(percent < 13.0, "{percent}% of the window");

    // Moving the views, or drawing over them, costs no 3D.
    gpu.render(&pair(1.2, 30)).unwrap();
    gpu.render(&pair(1.2, 30).background(Color(1, 2, 3)))
        .unwrap();
    assert_eq!(gpu.gpu_info().spatial_views_drawn, 3);
    assert_px!(gpu, 180, 80, RED);
}

#[test]
fn edges_are_smooth() {
    let Some(mut gpu) = common::gpu_frame(200, 200, BACK, "smooth 3D edges") else {
        return;
    };
    let mut meshes = SpatialResources::new();
    let mesh = meshes.insert(fixtures::triangle()).unwrap();
    let mut scene = SpatialScene::new();
    let id = scene
        .add_instance(
            &meshes,
            mesh,
            Affine3D::from_scale(Vec3::new(2.3, 3.1, 1.0)),
            true,
        )
        .unwrap();
    scene.set_material(id, SpatialMaterial::unlit(RED));
    let view = SpatialView::new(meshes, scene, camera(0.0)).size(100, 100);
    gpu.render(&placed(view.build())).unwrap();
    // Every row crosses a slanted edge of the triangle. Four
    // samples give three steps between the two colors.
    let mixed = (60..120)
        .flat_map(|y| (40..140).map(move |x| (x, y)))
        .map(|(x, y)| at(&gpu, x, y))
        .filter(|c| !close(*c, RED) && !close(*c, BACK));
    let mut steps: Vec<u8> = mixed
        .inspect(|c| {
            // A mix of both, with no dark or light fringe.
            let part = f32::from(c.0 - BACK.0) / f32::from(RED.0 - BACK.0);
            let green = f32::from(BACK.1) + part * (f32::from(RED.1) - f32::from(BACK.1));
            assert!((f32::from(c.1) - green).abs() <= 3.0, "{c:?}");
        })
        .map(|c| c.0)
        .collect();
    assert!(steps.len() > 40, "{} mixed pixels", steps.len());
    steps.sort_unstable();
    steps.dedup();
    assert_eq!(steps.len(), 3, "{steps:?}");
}

#[test]
fn depth_mirrors_and_distance_are_right() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D depth") else {
        return;
    };
    let mut meshes = SpatialResources::new();
    let quad = meshes.insert(fixtures::quad()).unwrap();
    let triangle = meshes.insert(fixtures::triangle()).unwrap();
    let meshes = Arc::new(meshes);
    let mut show = |instances: &[(MeshId, Affine3D, Color)]| {
        let mut scene = SpatialScene::new();
        for (mesh, transform, color) in instances {
            let id = scene
                .add_instance(&meshes, *mesh, *transform, true)
                .unwrap();
            scene.set_material(id, SpatialMaterial::unlit(*color));
        }
        let view = SpatialView::new(meshes.clone(), scene, camera(0.0)).size(100, 100);
        gpu.render(&view.build()).unwrap();
        at(&gpu, 50, 50)
    };
    let away = |z: f32| Affine3D::from_translation(Vec3::new(0.0, 0.0, z));

    // The nearest wins in either order.
    let near = (quad, away(1.0), RED);
    let far = (quad, away(-1.0), BLUE);
    assert!(close(show(&[near, far]), RED));
    assert!(close(show(&[far, near]), RED));

    // A mirrored instance still shows its front, and the back of
    // a face or what is past the far plane does not show.
    let mirrored = Affine3D::from_scale(Vec3::new(-2.0, 2.0, 1.0));
    assert!(close(show(&[(triangle, mirrored, RED)]), RED));
    let turned = Affine3D::from_scale(Vec3::new(-1.0, 1.0, -1.0));
    assert!(close(show(&[(quad, turned, RED)]), BACK));
    assert!(close(show(&[(quad, away(-500.0), RED)]), BACK));
}

#[test]
fn scenes_far_from_the_origin_do_not_shake() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D far away") else {
        return;
    };
    let mut show = |far: f32| {
        let mut meshes = SpatialResources::new();
        let quad = meshes.insert(fixtures::quad()).unwrap();
        let mut scene = SpatialScene::new();
        let place = Affine3D::from_translation(Vec3::new(far, 0.0, far));
        scene.add_instance(&meshes, quad, place, true).unwrap();
        let camera = Camera::look_at(
            Vec3::new(far, 0.0, far + 4.0),
            Vec3::new(far, 0.0, far),
            CameraProjection::Perspective { fov_y_radians: 1.0 },
            0.1,
            100.0,
        )
        .unwrap();
        let view = SpatialView::new(meshes, scene, camera).size(100, 100);
        gpu.render(&view.build()).unwrap();
        gpu.pixels().to_vec()
    };
    assert_eq!(show(0.0), show(1_000_000.0));
}

/// Light of a stored color, by the sRGB definition.
fn light_of(value: u8) -> f64 {
    let value = f64::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// The stored color of this light, by the sRGB definition.
fn shown(light: [f64; 3]) -> Color {
    let [r, g, b] = light.map(|light| {
        let light = light.min(1.0);
        let value = if light <= 0.0031308 {
            light * 12.92
        } else {
            1.055 * light.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round() as u8
    });
    Color(r, g, b)
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// What a surface sends to a viewer at +z when it receives
/// `light` from `from`: the equations of the glTF 2.0
/// specification (appendix B), written apart from the shader.
fn sent(material: &SpatialMaterial, normal: [f64; 3], from: [f64; 3], light: f64) -> [f64; 3] {
    let pi = std::f64::consts::PI;
    let eye = [0.0, 0.0, 1.0];
    let sum = [0, 1, 2].map(|i| from[i] + eye[i]);
    let half = sum.map(|v| v / dot(sum, sum).sqrt());
    let (n_l, n_v, n_h) = (dot(normal, from), dot(normal, eye), dot(normal, half));
    if n_l <= 0.0 {
        return [0.0; 3];
    }
    let a2 = f64::from(material.roughness).powi(4);
    let spots = a2 / (pi * (n_h * n_h * (a2 - 1.0) + 1.0).powi(2));
    let hidden = |n_x: f64| 2.0 * n_x / (n_x + (a2 + (1.0 - a2) * n_x * n_x).sqrt());
    // Smith with correlated heights, from the two separate terms.
    let (one, other) = (hidden(n_l), hidden(n_v));
    let shadow = one * other / (one + other - one * other);
    let metallic = f64::from(material.metallic);
    let color = [material.color.0, material.color.1, material.color.2].map(light_of);
    color.map(|base| {
        let fresnel = |f0: f64| f0 + (1.0 - f0) * (1.0 - dot(eye, half)).powi(5);
        let mirrored = |f0| fresnel(f0) * spots * shadow / (4.0 * n_l * n_v);
        let plastic = (1.0 - fresnel(0.04)) * base / pi + mirrored(0.04);
        let metal = mirrored(base);
        // A light of 1 is one that a white surface shows white.
        (plastic * (1.0 - metallic) + metal * metallic) * light * pi * n_l
    })
}

const WHITE: Color = Color(255, 255, 255);
const FACING: [f64; 3] = [0.0, 0.0, 1.0];

/// What the middle of a shape in front of the camera shows, 5
/// units away.
fn lit(
    gpu: &mut Frame,
    mesh: MeshData,
    place: Affine3D,
    material: SpatialMaterial,
    ambient: f32,
    lights: &[SpatialLight],
) -> Color {
    let mut meshes = SpatialResources::new();
    let mesh = meshes.insert(mesh).unwrap();
    let mut scene = SpatialScene::new();
    let id = scene.add_instance(&meshes, mesh, place, true).unwrap();
    scene.set_material(id, material);
    scene.set_ambient(WHITE, ambient).unwrap();
    for light in lights {
        scene.add_light(*light).unwrap();
    }
    let view = SpatialView::new(meshes, scene, camera(0.0)).size(100, 100);
    gpu.render(&view.build()).unwrap();
    at(gpu, 50, 50)
}

#[test]
fn light_follows_angle_distance_and_shape() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D light") else {
        return;
    };
    let matte = SpatialMaterial::new(WHITE).roughness(1.0);
    let mut show = |mesh: MeshData, place, lights: &[SpatialLight], light: [f64; 3]| {
        let got = lit(&mut gpu, mesh, place, matte, 0.0, lights);
        assert!(close(got, shown(light)), "{got:?}, not {:?}", shown(light));
    };
    let here = Affine3D::IDENTITY;
    let ahead = SpatialLight::directional(Vec3::new(0.0, 0.0, -2.0));
    let faced = |light: f64| sent(&matte, FACING, FACING, light);

    // The cosine of the angle, and nothing from behind.
    show(fixtures::quad(), here, &[ahead.intensity(0.3)], faced(0.3));
    let slanted = SpatialLight::directional(Vec3::new(0.0, -(3f32.sqrt()), -1.0));
    let above = [0.0, 0.75f64.sqrt(), 0.5];
    let from_above = sent(&matte, FACING, above, 1.0);
    assert!((0.4..0.6).contains(&from_above[0]));
    show(fixtures::quad(), here, &[slanted], from_above);
    let behind = SpatialLight::directional(Vec3::UNIT_Z);
    show(fixtures::quad(), here, &[behind], [0.0; 3]);
    let both = [0, 1, 2].map(|i| from_above[i] + faced(0.2)[i]);
    show(
        fixtures::quad(),
        here,
        &[slanted, ahead.intensity(0.2)],
        both,
    );

    // The square of the distance, faded out at the range.
    let lamp = |z: f32, range: f32| SpatialLight::point(Vec3::new(0.0, 0.0, z), range);
    show(fixtures::quad(), here, &[lamp(2.0, 1000.0)], faced(0.25));
    let window = 1.0 - (2.0f64 / 3.0).powi(4);
    let faded = faced(0.25 * window * window);
    show(fixtures::quad(), here, &[lamp(2.0, 3.0)], faded);
    show(fixtures::quad(), here, &[lamp(2.0, 1.9)], [0.0; 3]);

    // A plane that leans back 45 degrees, made three times as
    // tall, leans 18.4: normals do not stretch like positions.
    let mut leaning = fixtures::quad();
    for p in &mut leaning.positions {
        p.z = -p.y;
    }
    let half = std::f32::consts::FRAC_1_SQRT_2;
    leaning.normals = Some(vec![Vec3::new(0.0, half, half); 4]);
    let light = sent(&matte, [0.0, 0.1f64.sqrt(), 0.9f64.sqrt()], FACING, 0.8);
    let ahead = ahead.intensity(0.8);
    for x in [1.0, -1.0] {
        let tall = Affine3D::from_scale(Vec3::new(x, 3.0, 1.0));
        show(leaning.clone(), tall, &[ahead], light);
        let bare = MeshData {
            normals: None,
            ..leaning.clone()
        };
        show(bare, tall, &[ahead], light);
    }
}

#[test]
fn materials_answer_to_light_as_specified() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D materials") else {
        return;
    };
    let mut show = |material, ambient, lights: &[SpatialLight]| {
        let here = Affine3D::IDENTITY;
        lit(&mut gpu, fixtures::quad(), here, material, ambient, lights)
    };
    let copper = Color(230, 140, 90);
    // The first angle mirrors the light into the camera.
    let mut seen = Vec::new();
    for degrees in [0.0f64, 25.0, 60.0] {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let light = SpatialLight::directional(Vec3::new(-sin as f32, 0.0, -cos as f32));
        for metallic in [0.0, 0.5, 1.0] {
            for roughness in [0.3, 0.6, 1.0] {
                let material = SpatialMaterial::new(copper)
                    .metallic(metallic)
                    .roughness(roughness);
                let got = show(material, 0.0, &[light.intensity(0.5)]);
                let expected = shown(sent(&material, FACING, [sin, 0.0, cos], 0.5));
                assert!(
                    close(got, expected),
                    "{degrees} degrees, {material:?}: {got:?}, not {expected:?}"
                );
                seen.push(got);
            }
        }
    }
    // Polished plastic, polished metal and matte, at 25 degrees.
    assert!(!close(seen[9], seen[15]) && !close(seen[9], seen[11]));

    // Ambient light is that of lights in every direction.
    for metallic in [0.0, 1.0] {
        for roughness in [0.3, 0.6, 1.0] {
            let material = SpatialMaterial::new(copper)
                .metallic(metallic)
                .roughness(roughness);
            let mut around = [0.0; 3];
            let (rings, turns) = (200, 32);
            for ring in 0..rings {
                let cos = (f64::from(ring) + 0.5) / f64::from(rings);
                let sin = (1.0 - cos * cos).sqrt();
                for turn in 0..turns {
                    let turn = f64::from(turn) / f64::from(turns) * std::f64::consts::TAU;
                    let from = [sin * turn.cos(), sin * turn.sin(), cos];
                    let light = 0.6 * 2.0 / f64::from(rings * turns);
                    let part = sent(&material, FACING, from, light);
                    around = [0, 1, 2].map(|i| around[i] + part[i]);
                }
            }
            let (got, expected) = (show(material, 0.6, &[]), shown(around));
            let off = got.0.abs_diff(expected.0).max(got.2.abs_diff(expected.2));
            assert!(off <= 8, "{material:?}: {got:?}, not {expected:?}");
        }
    }

    // Its own light needs no other; unlit ignores them all.
    let black = SpatialMaterial::new(Color(0, 0, 0));
    assert!(close(show(black.emissive(copper), 0.0, &[]), copper));
    let light = SpatialLight::directional(-Vec3::UNIT_Z);
    let unlit = SpatialMaterial::unlit(copper).emissive(WHITE);
    assert_eq!(show(unlit, 1.0, &[light]), copper);
}

#[test]
fn scenes_reject_lights_that_mean_nothing() {
    let mut scene = SpatialScene::new();
    for light in [
        SpatialLight::directional(Vec3::ZERO),
        SpatialLight::point(Vec3::ZERO, 0.0),
        SpatialLight::point(Vec3::new(f32::NAN, 0.0, 0.0), 1.0),
        SpatialLight::directional(Vec3::UNIT_X).intensity(-1.0),
    ] {
        assert_eq!(scene.add_light(light), Err(SceneError::InvalidLight));
    }
    for _ in 0..8 {
        scene
            .add_light(SpatialLight::directional(Vec3::UNIT_X))
            .unwrap();
    }
    let one_more = scene.add_light(SpatialLight::directional(Vec3::UNIT_X));
    assert_eq!(one_more, Err(SceneError::TooManyLights));
}

#[test]
fn a_new_light_draws_the_view_again() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D new light") else {
        return;
    };
    let mut meshes = SpatialResources::new();
    let quad = meshes.insert(fixtures::quad()).unwrap();
    let meshes = Arc::new(meshes);
    let mut show = |light: Option<SpatialLight>| {
        let mut scene = SpatialScene::new();
        let id = scene
            .add_instance(&meshes, quad, Affine3D::IDENTITY, true)
            .unwrap();
        scene.set_material(id, SpatialMaterial::new(WHITE).roughness(1.0));
        if let Some(light) = light {
            scene.add_light(light).unwrap();
        }
        let view = SpatialView::new(meshes.clone(), scene, camera(0.0)).size(100, 100);
        gpu.render(&view.build()).unwrap();
        (at(&gpu, 50, 50), gpu.gpu_info().spatial_views_drawn)
    };
    // The default light shows that the object is not flat.
    let (default, drawn) = show(None);
    assert_ne!(default, WHITE);
    assert_eq!(show(None), (default, drawn));
    let red = SpatialLight::directional(Vec3::new(0.0, 0.0, -1.0)).color(Color(255, 0, 0));
    let (color, again) = show(Some(red));
    assert_eq!(again, drawn + 1);
    assert!(color.0 > 240 && color.1 < 140, "{color:?}");
}

#[test]
fn instances_share_one_upload() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D instances") else {
        return;
    };
    let mut meshes = SpatialResources::new();
    let cube = meshes.insert(fixtures::cube()).unwrap();
    let mut scene = SpatialScene::new();
    for i in 0..1000u32 {
        let (x, y) = ((i % 32) as f32 * 0.1, (i / 32) as f32 * 0.1);
        let place = Affine3D::from_linear_translation(
            kairux::Mat3::from_diagonal(Vec3::new(0.04, 0.04, 0.04)),
            Vec3::new(x - 1.6, y - 1.6, 0.0),
        );
        scene.add_instance(&meshes, cube, place, true).unwrap();
    }
    let view = SpatialView::new(meshes, scene, camera(0.0)).size(100, 100);
    gpu.render(&view.build()).unwrap();
    let info = gpu.gpu_info();
    assert_eq!((info.spatial_uploads, info.spatial_meshes), (1, 1));
    // One for the thousand cubes, one for the view.
    assert_eq!(info.draw_calls, 2);
    assert!(!close(at(&gpu, 50, 50), BACK));
}

struct Orbit;

impl Application for Orbit {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let key = WidgetKey::new("orbit", "x");
        let x = ctx.state::<Signal<f32>>(&key, || Signal::new(0.0)).clone();
        let current = ctx.observe(&x);
        let detector = GestureDetector::new()
            .key(WidgetKey::new("orbit", "drag"))
            .on_pan_update(move |event| {
                x.set(x.get() + event.delta.0 / 25.0);
            })
            .child(view(current).semantics_label("Scene"))
            .build(ctx);
        placed(detector)
    }
}

#[test]
fn a_drag_moves_the_camera_in_the_same_frame() {
    let backend = if common::gpu_frame(8, 8, BACK, "3D drag").is_some() {
        "gpu"
    } else {
        return;
    };
    let config =
        format!("width = 200\nheight = 200\ntheme = light\nfont = roboto\nbackend = {backend}");
    let mut runtime = Runtime::new(config.parse().unwrap(), Orbit).unwrap();
    runtime.render().unwrap();
    assert_eq!(common::nodes_with_label(&runtime, "Scene").len(), 1);
    assert!(close(runtime.pixels()[90 * 200 + 110], RED));
    common::pointer_down(&mut runtime, 90, 90, 1_000_000);
    common::pointer_move(&mut runtime, 115, 90, 1_016_000);
    common::pointer_move(&mut runtime, 140, 90, 1_032_000);
    runtime.render().unwrap();
    // Two units: the red square is now at the left edge.
    assert!(close(runtime.pixels()[90 * 200 + 45], RED));
    assert!(!close(runtime.pixels()[90 * 200 + 110], RED));
}

#[test]
fn the_gallery_orbits_and_picks() {
    use kairux::gallery::{GalleryApp, GalleryScreen};
    if common::gpu_frame(8, 8, BACK, "3D gallery").is_none() {
        return;
    }
    // Tall, so that nothing has to scroll.
    let config = "width = 800\nheight = 2400\ntheme = light\nfont = roboto\nbackend = gpu";
    let app = GalleryApp::with_screen(GalleryScreen::EngineLabs);
    let mut runtime = Runtime::new(config.parse().unwrap(), app).unwrap();
    runtime.render().unwrap();
    common::activate(&mut runtime, "Graphics");
    common::activate(&mut runtime, "Spatial 3D");
    let scene = |runtime: &Runtime<GalleryApp>| {
        let (x, y, w, h) = common::nodes_with_label(runtime, "3D scene")[0].bounds;
        let rows = y as usize..(y + h) as usize;
        let columns = x as usize..(x + w) as usize;
        let pixels: Vec<Color> = rows
            .flat_map(|y| runtime.pixels()[y * 800..][columns.clone()].to_vec())
            .collect();
        (pixels, (x + w / 2.0) as usize, (y + h / 2.0) as usize)
    };
    let (before, x, y) = scene(&runtime);
    common::activate(&mut runtime, "Orbit R");
    let (orbited, ..) = scene(&runtime);
    assert_ne!(orbited, before, "the camera shows in the same frame");

    // A tap colors the face under it.
    common::pointer_down(&mut runtime, x, y, 1_000_000);
    common::pointer_up(&mut runtime, x, y, 1_050_000);
    runtime.flush().unwrap();
    runtime.render().unwrap();
    let (picked, ..) = scene(&runtime);
    assert_ne!(picked, orbited);

    // Each set of lights shows the materials in another way.
    common::activate(&mut runtime, "Materials");
    let mut seen = vec![picked, scene(&runtime).0];
    for lights in ["Sun", "3 lamps", "8 lamps", "Turn lights"] {
        common::activate(&mut runtime, lights);
        let (lit, ..) = scene(&runtime);
        assert!(!seen.contains(&lit), "{lights} changes nothing");
        seen.push(lit);
    }
}
