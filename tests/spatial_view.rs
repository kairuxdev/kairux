//! `SpatialView`: a 3D scene drawn in the same frame as the
//! interface. The pixels need the Vulkan renderer (skipped
//! without it, as in `gpu.rs`); the rest runs everywhere.

#[path = "common/mod.rs"]
mod common;

use std::sync::Arc;

use kairux::core::mesh::fixtures;
use kairux::prelude::*;
use kairux::widgets::{GestureDetector, RgbImage};
use kairux::{
    Affine3D, Camera, CameraProjection, Frame, Joint, MeshData, MeshId, PickBudgets, PickStatus,
    Quat, Ray3D, SceneError, SpatialLight, SpatialMaterial, SpatialPlacement, SpatialResources,
    SpatialScene, SpatialSkeleton, SpatialTexture, SpatialView, TextureId, TextureWrap,
    Transform2D, TransformOrigin, Vec3, VertexJoints, transform_view,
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

/// A square picture made of these pixels.
fn picture(pixels: &[Color]) -> SpatialTexture {
    let side = pixels.len().isqrt();
    let bytes: Vec<u8> = pixels.iter().flat_map(|c| [c.0, c.1, c.2]).collect();
    SpatialTexture::new(RgbImage::new_shared(bytes.into(), side, side).unwrap())
}

/// Draws a mesh over the middle half of the window with one
/// texture, which `material` puts in its maps.
fn textured(
    gpu: &mut Frame,
    mesh: MeshData,
    place: Affine3D,
    texture: SpatialTexture,
    material: impl Fn(TextureId) -> SpatialMaterial,
    lights: &[SpatialLight],
) {
    let mut store = SpatialResources::new();
    let mesh = store.insert(mesh).unwrap();
    let texture = store.insert_texture(texture).unwrap();
    let mut scene = SpatialScene::new();
    let id = scene.add_instance(&store, mesh, place, true).unwrap();
    scene.set_material(id, material(texture));
    scene.set_ambient(WHITE, 0.0).unwrap();
    for light in lights {
        scene.add_light(*light).unwrap();
    }
    let view = SpatialView::new(store, scene, camera(0.0)).size(100, 100);
    gpu.render(&view.build()).unwrap();
}

#[test]
fn color_maps_cover_the_surface() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D color map") else {
        return;
    };
    let here = Affine3D::IDENTITY;
    let green = Color(30, 200, 60);
    let four = [RED, green, BLUE, WHITE];
    let plain = |map| SpatialMaterial::unlit(WHITE).color_map(map);

    // The first pixel is the top left one. The middle of each
    // pixel has its exact color.
    textured(&mut gpu, fixtures::quad(), here, picture(&four), plain, &[]);
    for (i, color) in four.into_iter().enumerate() {
        assert_px!(gpu, 37 + 25 * (i % 2), 37 + 25 * (i / 2), color);
    }

    // The color of the material multiplies it, as light.
    let tint = Color(188, 255, 0);
    let tinted = |map| SpatialMaterial::unlit(tint).color_map(map);
    let white = picture(&[WHITE]);
    textured(&mut gpu, fixtures::quad(), here, white, tinted, &[]);
    assert_px!(gpu, 50, 50, tint);
    let gray = picture(&[Color(128, 128, 128)]);
    textured(&mut gpu, fixtures::quad(), here, gray, tinted, &[]);
    let half = [188, 255, 0].map(|c| light_of(c) * light_of(128));
    assert_px!(gpu, 50, 50, shown(half));

    // Beyond the edges, along the top row: red and green.
    let mut wide = fixtures::quad();
    for place in wide.tex_coords.as_mut().unwrap() {
        place[0] *= 2.0;
    }
    for (wrap, colors) in [
        (TextureWrap::Repeat, [RED, green, RED, green]),
        (TextureWrap::Mirror, [RED, green, green, RED]),
        (TextureWrap::Clamp, [RED, green, green, green]),
    ] {
        let texture = picture(&four).wrap(wrap);
        textured(&mut gpu, wide.clone(), here, texture, plain, &[]);
        for (i, color) in colors.into_iter().enumerate() {
            let got = at(&gpu, 31 + i * 25 / 2, 37);
            let near = |a: u8, b: u8| a.abs_diff(b) <= 40;
            assert!(
                near(got.0, color.0) && near(got.1, color.1),
                "{wrap:?} {i}: {got:?}, not {color:?}"
            );
        }
    }
}

#[test]
fn far_pictures_are_averaged_as_light() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D mipmaps") else {
        return;
    };
    // A checkerboard of single pixels, about five to each pixel
    // of the view: without smaller versions it would be noise.
    let dots: Vec<Color> = (0..256 * 256)
        .map(|i| {
            if (i % 256 + i / 256) % 2 == 0 {
                WHITE
            } else {
                Color(0, 0, 0)
            }
        })
        .collect();
    let plain = |map| SpatialMaterial::unlit(WHITE).color_map(map);
    let here = Affine3D::IDENTITY;
    textured(&mut gpu, fixtures::quad(), here, picture(&dots), plain, &[]);
    for (x, y) in [(30, 30), (43, 61), (50, 50), (68, 35)] {
        assert_px!(gpu, x, y, shown([0.5; 3]));
    }
}

#[test]
fn metal_and_roughness_come_from_their_map() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D metal map") else {
        return;
    };
    let copper = Color(230, 140, 90);
    let light = [SpatialLight::directional(Vec3::new(-0.3, 0.0, -1.0)).intensity(0.5)];
    let here = Affine3D::IDENTITY;
    for (green, blue) in [(255, 255), (128, 0), (102, 204)] {
        // Red is not part of it.
        let map = picture(&[Color(77, green, blue)]);
        let material = SpatialMaterial::new(copper).metallic(0.8).roughness(0.9);
        let mapped = |map| material.metal_rough_map(map);
        textured(&mut gpu, fixtures::quad(), here, map, mapped, &light);
        let got = at(&gpu, 50, 50);
        let same = material
            .metallic(0.8 * f32::from(blue) / 255.0)
            .roughness(0.9 * f32::from(green) / 255.0);
        let expected = lit(&mut gpu, fixtures::quad(), here, same, 0.0, &light);
        assert!(close(got, expected), "{got:?}, not {expected:?}");
    }
}

#[test]
fn normal_maps_tilt_the_surface() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D normal map") else {
        return;
    };
    let matte = SpatialMaterial::new(WHITE).roughness(1.0);
    // Towards the right of the picture and half as much to its top.
    let bump = Color(204, 166, 217);
    let tilt = [bump.0, bump.1, bump.2].map(|c| f64::from(c) / 127.5 - 1.0);
    let size = dot(tilt, tilt).sqrt();
    let [right, top, front] = tilt.map(|v| v / size);
    assert!(right > 0.5 && top > 0.2);
    // Light from the right and above, so that each side differs.
    let from = [0.48, 0.36, 0.8];
    let light = SpatialLight::directional(-Vec3::new(0.48, 0.36, 0.8)).intensity(0.7);

    let mut turned_picture = fixtures::quad();
    for place in turned_picture.tex_coords.as_mut().unwrap() {
        *place = [place[1], 1.0 - place[0]];
    }
    let mut mirrored_picture = fixtures::quad();
    for place in mirrored_picture.tex_coords.as_mut().unwrap() {
        place[0] = 1.0 - place[0];
    }
    let bare = MeshData {
        normals: None,
        ..fixtures::quad()
    };
    let here = Affine3D::IDENTITY;
    let mirror = Affine3D::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    let stretch = Affine3D::from_scale(Vec3::new(1.0, 3.0, 1.0));
    let quad = fixtures::quad;
    for (name, mesh, place, normal) in [
        ("as it is", quad(), here, [right, top, front]),
        ("without normals", bare, here, [right, top, front]),
        ("stretched", quad(), stretch, [right, top, front]),
        ("mirrored object", quad(), mirror, [-right, top, front]),
        (
            "mirrored picture",
            mirrored_picture,
            here,
            [-right, top, front],
        ),
        // The right of the picture is at the bottom of the square.
        ("turned", turned_picture, here, [top, -right, front]),
    ] {
        let mapped = |map| matte.normal_map(map);
        textured(&mut gpu, mesh, place, picture(&[bump]), mapped, &[light]);
        let got = at(&gpu, 50, 50);
        let expected = shown(sent(&matte, normal, from, 0.7));
        assert!(close(got, expected), "{name}: {got:?}, not {expected:?}");
    }
}

#[test]
fn maps_without_a_place_or_a_texture_are_ignored() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D missing map") else {
        return;
    };
    let bare = MeshData {
        tex_coords: None,
        ..fixtures::quad()
    };
    for (mesh, removed, color, textures) in [
        (fixtures::quad(), true, WHITE, 0),
        (bare, false, WHITE, 0),
        (fixtures::quad(), false, BLUE, 1),
    ] {
        let mut store = SpatialResources::new();
        let mesh = store.insert(mesh).unwrap();
        let blue = store.insert_texture(picture(&[BLUE])).unwrap();
        if removed {
            store.remove_texture(blue);
        }
        let mut scene = SpatialScene::new();
        for _ in 0..3 {
            let id = scene
                .add_instance(&store, mesh, Affine3D::IDENTITY, true)
                .unwrap();
            scene.set_material(id, SpatialMaterial::unlit(WHITE).color_map(blue));
        }
        let view = SpatialView::new(store, scene, camera(0.0)).size(100, 100);
        gpu.render(&view.build()).unwrap();
        assert_px!(gpu, 50, 50, color);
        let info = gpu.gpu_info();
        assert_eq!(info.spatial_textures, textures);
        // Equal maps share one command; the other is the view.
        assert_eq!(info.draw_calls, 2);
    }
}

/// A sphere stretched along x, from -1.5 to 1.5, whose right half
/// follows more and more a joint in the middle.
fn sausage() -> (MeshData, SpatialSkeleton) {
    let mut mesh = fixtures::sphere(24, 48);
    for point in &mut mesh.positions {
        *point = Vec3::new(point.x * 1.5, point.y * 0.5, point.z * 0.5);
    }
    for normal in mesh.normals.as_mut().unwrap() {
        *normal = Vec3::new(normal.x / 1.5, normal.y / 0.5, normal.z / 0.5)
            .normalized()
            .unwrap();
    }
    let follow = |point: &Vec3| {
        let part = (point.x + 0.5).clamp(0.0, 1.0);
        // The joint 1 does nothing, so that the order matters.
        VertexJoints::strongest([(0, 1.0 - part), (2, part)]).unwrap()
    };
    mesh.joints = Some(mesh.positions.iter().map(follow).collect());
    let joint = |parent| Joint {
        parent,
        rest: Affine3D::IDENTITY,
    };
    let joints = vec![joint(None), joint(Some(0)), joint(Some(0))];
    (mesh, SpatialSkeleton::new(joints).unwrap())
}

/// Turns the right half, and makes it uneven.
fn bend(skeleton: &SpatialSkeleton, angle: f32) -> Vec<Affine3D> {
    let turn = Quat::from_axis_angle(Vec3::UNIT_Z, angle).unwrap();
    skeleton.pose(|joint, rest| match joint {
        2 => rest
            .compose(Affine3D::from_rotation_quat(turn))
            .compose(Affine3D::from_scale(Vec3::new(1.0, 1.3, 0.8))),
        _ => rest,
    })
}

/// The mesh with its vertices where the pose takes them, without
/// joints: what the GPU should draw.
fn bent(mesh: &MeshData, pose: &[Affine3D]) -> MeshData {
    let mut made = mesh.clone();
    let normals = made.normals.as_mut().unwrap();
    for (i, vertex) in made.joints.take().unwrap().iter().enumerate() {
        let mut columns = [Vec3::ZERO; 4];
        for (joint, weight) in vertex.joints.iter().zip(vertex.weights) {
            let place = pose[usize::from(*joint)];
            for (axis, column) in columns.iter_mut().take(3).enumerate() {
                *column = *column + place.linear.col(axis) * weight;
            }
            columns[3] = columns[3] + place.translation * weight;
        }
        let [x, y, z, moved] = columns;
        let place = Affine3D::from_linear_translation(kairux::Mat3::from_cols([x, y, z]), moved);
        made.positions[i] = place.apply_point(mesh.positions[i]);
        normals[i] = place.apply_normal(normals[i]).unwrap();
    }
    made
}

#[test]
fn poses_bend_each_instance_like_its_joints() {
    let Some(mut gpu) = common::gpu_frame(200, 200, BACK, "3D poses") else {
        return;
    };
    let (mesh, skeleton) = sausage();
    let small = Affine3D::from_scale(Vec3::new(0.5, 0.5, 0.5));
    let at = |x: f32, y: f32| Affine3D::from_translation(Vec3::new(x, y, 0.0)).compose(small);
    let mirrored = at(1.0, -1.0).compose(Affine3D::from_scale(Vec3::new(-1.0, 1.0, 1.0)));
    let instances = [
        (at(-1.0, 1.0), None),
        (at(1.0, 1.0), Some(1.2)),
        (at(-1.0, -1.0), Some(-0.7)),
        (mirrored, Some(0.9)),
    ];
    let mut shots = Vec::new();
    for by_gpu in [true, false] {
        let mut store = SpatialResources::new();
        let shared = store.insert(mesh.clone()).unwrap();
        let mut scene = SpatialScene::new();
        scene
            .add_light(SpatialLight::directional(Vec3::new(-0.4, -0.6, -0.7)))
            .unwrap();
        for (place, angle) in instances {
            let pose = angle.map(|angle| bend(&skeleton, angle));
            let mesh = match &pose {
                Some(pose) if !by_gpu => store.insert(bent(&mesh, pose)).unwrap(),
                _ => shared,
            };
            let id = scene.add_instance(&store, mesh, place, true).unwrap();
            scene.set_material(id, SpatialMaterial::new(RED).roughness(0.4));
            if let Some(pose) = pose
                && by_gpu
            {
                scene.set_pose(&store, id, pose).unwrap();
            }
        }
        let view = SpatialView::new(store, scene, camera(0.0)).size(200, 200);
        gpu.render(&view.build()).unwrap();
        shots.push(gpu.pixels().to_vec());
        if by_gpu {
            // At rest, bent, and bent and mirrored; and the view.
            assert_eq!(gpu.gpu_info().draw_calls, 4);
        }
    }
    let far = |(a, b): &(&Color, &Color)| !close(**a, **b);
    let wrong = shots[0].iter().zip(&shots[1]).filter(far).count();
    // Edges may round to the other side.
    assert!(wrong < 20, "{wrong} pixels differ");
    let drawn = shots[0].iter().filter(|p| !close(**p, BACK)).count();
    assert!(drawn > 4_000, "{drawn}");
}

#[test]
fn a_pose_brings_a_mesh_into_view_in_the_same_frame() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D pose culling") else {
        return;
    };
    let mut mesh = fixtures::quad();
    mesh.joints = Some(vec![VertexJoints::one(0); 4]);
    let mut store = SpatialResources::new();
    let mesh = store.insert(mesh).unwrap();
    let store = Arc::new(store);
    let away = Affine3D::from_translation(Vec3::new(50.0, 0.0, 0.0));
    let mut scene = SpatialScene::new();
    let id = scene.add_instance(&store, mesh, away, true).unwrap();
    scene.set_material(id, SpatialMaterial::unlit(RED));
    for (x, color) in [(None, BACK), (Some(-50.0), RED), (Some(-20.0), BACK)] {
        if let Some(x) = x {
            let place = Affine3D::from_translation(Vec3::new(x, 0.0, 0.0));
            scene.set_pose(&store, id, vec![place]).unwrap();
        }
        let view = SpatialView::new(store.clone(), scene.clone(), camera(0.0)).size(100, 100);
        gpu.render(&view.build()).unwrap();
        assert_px!(gpu, 50, 50, color);
    }
}

#[test]
fn bent_meshes_are_touched_where_they_are_seen() {
    let (mesh, skeleton) = sausage();
    let mut store = SpatialResources::new();
    let id = store.insert(mesh.clone()).unwrap();
    let mut scene = SpatialScene::new();
    let instance = scene
        .add_instance(&store, id, Affine3D::IDENTITY, true)
        .unwrap();
    let touch = |scene: &SpatialScene, x: f32, y: f32| {
        let ray = Ray3D::new(Vec3::new(x, y, 5.0), -Vec3::UNIT_Z);
        scene.pick(&store, &ray, &PickBudgets::default())
    };
    assert_eq!(touch(&scene, 1.2, 0.0).status, PickStatus::Hit);
    assert_eq!(touch(&scene, 0.0, 1.2).status, PickStatus::Miss);

    let quarter = bend(&skeleton, std::f32::consts::FRAC_PI_2);
    let expected = bent(&mesh, &quarter);
    scene.set_pose(&store, instance, quarter).unwrap();
    assert_eq!(touch(&scene, 1.2, 0.0).status, PickStatus::Miss);
    let hit = touch(&scene, 0.0, 1.2).hit.unwrap();
    // The same as on a mesh that has that shape at rest.
    let rigid = store.insert(expected).unwrap();
    let mut other = SpatialScene::new();
    other
        .add_instance(&store, rigid, Affine3D::IDENTITY, true)
        .unwrap();
    let ray = Ray3D::new(Vec3::new(0.0, 1.2, 5.0), -Vec3::UNIT_Z);
    let same = other
        .pick(&store, &ray, &PickBudgets::default())
        .hit
        .unwrap();
    assert_eq!(hit.triangle_index, same.triangle_index);
    assert!((hit.t - same.t).abs() < 1e-4);
    let (a, b) = (hit.interpolated_normal, same.interpolated_normal);
    assert!(a.unwrap().distance_to(b.unwrap()) < 1e-3);
}

/// A floor under a cube, a mirrored ball, a bent sausage and a
/// sheet out of the picture, with a sun or without one.
fn sundial(sun: Option<SpatialLight>) -> (Arc<SpatialResources>, SpatialScene) {
    let mut meshes = SpatialResources::new();
    let floor = meshes.insert(fixtures::quad()).unwrap();
    let cube = meshes.insert(fixtures::cube()).unwrap();
    let ball = meshes.insert(fixtures::sphere(48, 24)).unwrap();
    let (mesh, skeleton) = sausage();
    let pose = bend(&skeleton, 0.5);
    let worm = meshes.insert(mesh).unwrap();
    let place = |size: Vec3, at: Vec3| {
        Affine3D::from_linear_translation(kairux::Mat3::from_diagonal(size), at)
    };
    let lying = Quat::from_axis_angle(Vec3::UNIT_X, -std::f32::consts::FRAC_PI_2).unwrap();
    let lying = Affine3D::from_rotation_quat(lying);
    let same = |size: f32| Vec3::new(size, size, size);
    let mut scene = SpatialScene::new();
    let mut put = |mesh, place| scene.add_instance(&meshes, mesh, place, true).unwrap();
    put(floor, place(same(5.0), Vec3::ZERO).compose(lying));
    put(cube, place(same(0.4), Vec3::new(-1.6, 0.9, 0.4)));
    let mirrored = Vec3::new(-0.7, 0.7, 0.7);
    put(ball, place(mirrored, Vec3::new(1.5, 0.7, 0.6)));
    let bent = put(worm, place(same(0.6), Vec3::new(0.0, 0.7, -1.0)));
    // It shades the floor from the back of its only side.
    let sheet = place(same(0.8), Vec3::new(-7.0, 9.0, 1.1));
    put(floor, sheet.compose(lying));
    scene.set_pose(&meshes, bent, pose).unwrap();
    scene.set_ambient(Color(255, 255, 255), 0.2).unwrap();
    if let Some(sun) = sun {
        scene.add_light(sun).unwrap();
    }
    (Arc::new(meshes), scene)
}

#[test]
fn shadows_fall_where_rays_to_the_light_are_stopped() {
    const SIDE: usize = 140;
    let Some(mut gpu) = common::gpu_frame(SIDE, SIDE, BACK, "3D shadows") else {
        return;
    };
    let direction = Vec3::new(0.8, -1.0, -0.3);
    let sun = SpatialLight::directional(direction).intensity(0.7);
    let lens = CameraProjection::Perspective { fov_y_radians: 0.7 };
    let eye = Vec3::new(1.0, 5.0, 7.0);
    let camera = Camera::look_at(eye, Vec3::ZERO, lens, 0.1, 100.0).unwrap();
    let mut picture = |sun| {
        let (meshes, scene) = sundial(sun);
        let view = SpatialView::new(meshes, Arc::new(scene), camera.clone());
        gpu.render(&view.size(SIDE, SIDE).build()).unwrap();
        gpu.pixels().to_vec()
    };
    let bright = picture(Some(sun));
    let dark = picture(None);
    let shaded = picture(Some(sun.cast_shadows()));

    // The same by the rules of the picking, one ray at a time.
    let (meshes, scene) = sundial(None);
    let mut camera = camera.clone();
    camera.set_aspect(1.0);
    let camera = camera.derived().unwrap();
    let budgets = PickBudgets::default();
    let to_light = (-direction).normalized().unwrap();
    let expected: Vec<Option<bool>> = (0..SIDE * SIDE)
        .map(|i| {
            let ndc = |at: usize| (at as f32 + 0.5) * 2.0 / SIDE as f32 - 1.0;
            let far = Vec3::new(ndc(i % SIDE), -ndc(i / SIDE), 1.0);
            let ray = Ray3D::new(eye, camera.unproject_point(far)? - eye);
            let hit = scene.pick(&meshes, &ray, &budgets).hit?;
            // A bit off the surface, to the side that is seen: the
            // normal of a mirrored object looks inside.
            let out = hit.geometric_normal;
            let out = out * -ray.direction.dot(out).signum();
            let start = hit.world_position + (to_light + out) * 0.002;
            let stopped = scene.pick(&meshes, &Ray3D::new(start, to_light), &budgets);
            Some(stopped.hit.is_some())
        })
        .collect();
    let (mut shadow, mut light, mut wrong) = (0, 0, 0);
    for y in 3..SIDE - 3 {
        for x in 3..SIDE - 3 {
            let at = y * SIDE + x;
            // Edges are soft: only what is alike all around.
            let alike =
                (0..49).all(|n| expected[(y + n / 7 - 3) * SIDE + x + n % 7 - 3] == expected[at]);
            let Some(stopped) = expected[at].filter(|_| alike) else {
                continue;
            };
            *(if stopped { &mut shadow } else { &mut light }) += 1;
            let right = if stopped { dark[at] } else { bright[at] };
            wrong += usize::from(!close(shaded[at], right));
        }
    }
    assert!(shadow > 500 && light > 8_000, "{shadow} {light}");
    assert_eq!(wrong, 0, "of {shadow} in shadow and {light} in the light");
}

#[test]
fn unlit_objects_take_no_part_in_shadows() {
    let Some(mut gpu) = common::gpu_frame(100, 100, BACK, "3D shadows") else {
        return;
    };
    let mut meshes = SpatialResources::new();
    let quad = meshes.insert(fixtures::quad()).unwrap();
    let meshes = Arc::new(meshes);
    // A wall, and a smaller one between it and the light.
    let mut picture = |wall: SpatialMaterial, front: SpatialMaterial, shadows: bool| {
        let mut scene = SpatialScene::new();
        let far = Affine3D::from_scale(Vec3::new(2.0, 2.0, 1.0));
        let near = Affine3D::from_translation(Vec3::new(-1.5, 0.0, 1.0));
        for (place, material) in [(far, wall), (near, front)] {
            let id = scene.add_instance(&meshes, quad, place, true).unwrap();
            scene.set_material(id, material);
        }
        let sun = SpatialLight::directional(Vec3::new(1.5, 0.0, -1.0));
        let sun = if shadows { sun.cast_shadows() } else { sun };
        scene.add_light(sun).unwrap();
        let view = SpatialView::new(meshes.clone(), Arc::new(scene), camera(0.0));
        gpu.render(&view.size(100, 100).build()).unwrap();
        // The middle of the shadow.
        at(&gpu, 55, 50)
    };
    let (matte, plain) = (SpatialMaterial::new(RED), SpatialMaterial::unlit(RED));
    let lit = picture(matte, matte, false);
    assert!(!close(picture(matte, matte, true), lit));
    assert_eq!(picture(matte, plain, true), lit);
    assert_eq!(picture(plain, matte, true), RED);
}

#[test]
fn only_one_light_without_a_place_casts_shadows() {
    let mut scene = SpatialScene::new();
    let sun = SpatialLight::directional(Vec3::new(0.0, -1.0, 0.0));
    let lamp = SpatialLight::point(Vec3::ZERO, 2.0);
    let refused = Err(SceneError::UnsupportedShadow);
    assert_eq!(scene.add_light(lamp.cast_shadows()), refused);
    scene.add_light(sun).unwrap();
    scene.add_light(sun.cast_shadows()).unwrap();
    assert_eq!(scene.add_light(sun.cast_shadows()), refused);
    scene.add_light(sun).unwrap();
    assert_eq!(scene.lights().len(), 3);
}

#[test]
fn poses_that_do_not_fit_are_refused() {
    let (mesh, skeleton) = sausage();
    let mut store = SpatialResources::new();
    let bends = store.insert(mesh.clone()).unwrap();
    let rigid = store.insert(fixtures::cube()).unwrap();
    let mut scene = SpatialScene::new();
    let [bends, rigid] = [bends, rigid].map(|mesh| {
        scene
            .add_instance(&store, mesh, Affine3D::IDENTITY, true)
            .unwrap()
    });
    let pose = bend(&skeleton, 0.3);
    let mut broken = pose.clone();
    broken[1].translation.x = f32::NAN;
    for (id, pose, joints) in [
        (bends, pose[..2].to_vec(), 3),
        (bends, broken, 3),
        (rigid, pose.clone(), 0),
    ] {
        let error = scene.set_pose(&store, id, pose).unwrap_err();
        assert_eq!(error, SceneError::InvalidPose { joints });
    }
    assert_eq!(scene.set_pose(&store, bends, pose.clone()), Ok(()));
    assert!(scene.remove_instance(bends));
    let error = scene.set_pose(&store, bends, pose).unwrap_err();
    assert_eq!(error, SceneError::UnknownInstance);

    // Joints and weights of the vertices.
    for wrong in [
        [0.5, 0.2, 0.0, 0.0],
        [1.5, -0.5, 0.0, 0.0],
        [f32::NAN, 0.0, 0.0, 0.0],
    ] {
        let mut mesh = mesh.clone();
        mesh.joints.as_mut().unwrap()[7].weights = wrong;
        let error = kairux::MeshError::InvalidJoints { vertex: 7 };
        assert_eq!(store.insert(mesh), Err(SceneError::Mesh(error)));
    }
    let mut short = mesh;
    short.joints.as_mut().unwrap().pop();
    assert!(store.insert(short).is_err());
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
    for lights in [
        "Sun",
        "Sun and shadows",
        "3 lamps",
        "8 lamps",
        "Turn lights",
    ] {
        common::activate(&mut runtime, lights);
        let (lit, ..) = scene(&runtime);
        assert!(!seen.contains(&lit), "{lights} changes nothing");
        seen.push(lit);
    }
    for scenario in ["Textures", "Poses"] {
        common::activate(&mut runtime, scenario);
        let (shown, ..) = scene(&runtime);
        assert!(!seen.contains(&shown), "{scenario} changes nothing");
        seen.push(shown);
        common::activate(&mut runtime, "Sun");
        let (sunny, ..) = scene(&runtime);
        common::activate(&mut runtime, "Sun and shadows");
        assert_ne!(scene(&runtime).0, sunny, "no shadows in {scenario}");
    }
}
