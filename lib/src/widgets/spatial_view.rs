//! 3D scene as a widget.

use std::sync::Arc;

use crate::core::{SpatialContent, SpatialPlacement};
use crate::{Camera, Content, SpatialResources, SpatialScene, View};

use super::Widget;

/// Draws a 3D scene inside the layout. The GPU draws it in the
/// same frame as the rest of the interface, so it clips, scrolls,
/// fades and rotates like any other widget.
///
/// Where the scene is empty the view is transparent: give the
/// view a [`background`](View::background) to put a color behind.
/// Only the Vulkan renderer draws 3D. The CPU renderer shows just
/// that background; `DiagnosticsInfo::backend` tells which one runs.
///
/// The meshes and the scene accept a value or an `Arc`. Keep an
/// `Arc` of the meshes between builds: they are sent to the GPU
/// once for each `SpatialResources`.
///
/// ```
/// use kairux::prelude::*;
/// use kairux::{
///     Affine3D, Camera, CameraProjection, MeshData, SpatialResources, SpatialScene, SpatialView,
///     Vec3,
/// };
///
/// fn triangle() -> Option<View> {
///     let mut meshes = SpatialResources::new();
///     let mesh = meshes
///         .insert(MeshData {
///             positions: vec![
///                 Vec3::new(-1.0, -1.0, 0.0),
///                 Vec3::new(1.0, -1.0, 0.0),
///                 Vec3::new(0.0, 1.0, 0.0),
///             ],
///             indices: vec![0, 1, 2],
///             ..MeshData::default()
///         })
///         .ok()?;
///     let mut scene = SpatialScene::new();
///     scene.add_instance(&meshes, mesh, Affine3D::IDENTITY, true).ok()?;
///     let camera = Camera::look_at(
///         Vec3::new(0.0, 0.0, 4.0),
///         Vec3::ZERO,
///         CameraProjection::Perspective { fov_y_radians: 1.0 },
///         0.1,
///         100.0,
///     )?;
///     Some(SpatialView::new(meshes, scene, camera).size(320, 200).build())
/// }
/// assert!(triangle().is_some());
/// ```
pub struct SpatialView {
    content: SpatialContent,
    width: usize,
    height: usize,
    placement: Option<SpatialPlacement>,
    semantics_label: Option<String>,
}

impl SpatialView {
    /// The aspect of `camera` is ignored: the view gives it the
    /// shape it gets from the layout.
    pub fn new(
        resources: impl Into<Arc<SpatialResources>>,
        scene: impl Into<Arc<SpatialScene>>,
        camera: Camera,
    ) -> Self {
        Self {
            content: SpatialContent::new(resources.into(), scene.into(), camera),
            width: 320,
            height: 240,
            placement: None,
            semantics_label: None,
        }
    }

    /// Preferred size in logical pixels (320x240 at first). A
    /// narrower parent wins, as with images.
    pub fn size(mut self, width: usize, height: usize) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Records in `placement` where the view is on screen, to
    /// find what a gesture touches (see [`SpatialPlacement::pick`]).
    pub fn placement(mut self, placement: &SpatialPlacement) -> Self {
        self.placement = Some(placement.clone());
        self
    }

    /// Accessible label. Without one the view is decorative and
    /// stays out of the semantics tree.
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    pub fn build(self) -> View {
        let view = View::new(Content::Spatial {
            content: Arc::new(self.content),
            width: self.width,
            height: self.height,
            placement: self.placement,
        });
        match self.semantics_label {
            Some(label) => view.semantics(
                crate::widgets::SemanticsDesc::new(crate::widgets::AccessibilityRole::Image)
                    .label(label),
            ),
            None => view,
        }
    }
}

impl Widget for SpatialView {
    fn build(self) -> View {
        SpatialView::build(self)
    }
}
