//! Joints that bend a mesh, and their poses.

use crate::core::scene::SceneError;
use crate::core::spatial::{Affine3D, Mat3, Vec3};

/// Most joints that one mesh or skeleton may have.
pub const MAX_JOINTS: usize = 1024;

/// The joints that a vertex follows and how much it follows each
/// one. The weights add up to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VertexJoints {
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

impl VertexJoints {
    /// Follows a single joint.
    pub const fn one(joint: u16) -> Self {
        Self {
            joints: [joint, 0, 0, 0],
            weights: [1.0, 0.0, 0.0, 0.0],
        }
    }

    /// Follows the four strongest of these joints, with their
    /// weights scaled to add up to 1. `None` when no weight is
    /// positive.
    pub fn strongest(influences: impl IntoIterator<Item = (u16, f32)>) -> Option<Self> {
        let mut found = Self {
            joints: [0; 4],
            weights: [0.0; 4],
        };
        for (mut joint, mut weight) in influences {
            for i in 0..4 {
                if weight > found.weights[i] {
                    std::mem::swap(&mut joint, &mut found.joints[i]);
                    std::mem::swap(&mut weight, &mut found.weights[i]);
                }
            }
        }
        let total: f32 = found.weights.iter().sum();
        if !(total > 0.0 && total.is_finite()) {
            return None;
        }
        found.weights = found.weights.map(|weight| weight / total);
        Some(found)
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.joints.iter().all(|j| usize::from(*j) < MAX_JOINTS)
            && self.weights.iter().all(|w| (0.0..=1.001).contains(w))
            && (self.weights.iter().sum::<f32>() - 1.0).abs() <= 1e-3
    }

    /// Where a vertex goes in a pose that has all its joints.
    pub(crate) fn blend(&self, pose: &[Affine3D]) -> Affine3D {
        let total: f32 = self.weights.iter().sum();
        let sum = |part: &dyn Fn(&Affine3D) -> Vec3| {
            self.joints
                .iter()
                .zip(self.weights)
                .fold(Vec3::ZERO, |sum, (joint, weight)| {
                    sum + part(&pose[usize::from(*joint)]) * (weight / total)
                })
        };
        Affine3D {
            linear: Mat3::from_cols([
                sum(&|t| t.linear.col(0)),
                sum(&|t| t.linear.col(1)),
                sum(&|t| t.linear.col(2)),
            ]),
            translation: sum(&|t| t.translation),
        }
    }
}

/// A joint of a [`SpatialSkeleton`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    /// The joint that carries this one, which comes before it.
    pub parent: Option<u16>,
    /// Its place in the mesh at rest, relative to the parent.
    pub rest: Affine3D,
}

/// Joints in the places they have in a mesh that is not bent.
///
/// ```
/// use kairux::{Affine3D, Joint, Quat, SpatialSkeleton, Vec3};
///
/// // An arm along x: a shoulder and an elbow one unit away.
/// let arm = SpatialSkeleton::new(vec![
///     Joint { parent: None, rest: Affine3D::IDENTITY },
///     Joint {
///         parent: Some(0),
///         rest: Affine3D::from_translation(Vec3::UNIT_X),
///     },
/// ])?;
/// let quarter = Quat::from_axis_angle(Vec3::UNIT_Z, std::f32::consts::FRAC_PI_2).unwrap();
/// // Bends the elbow.
/// let pose = arm.pose(|joint, rest| match joint {
///     1 => rest.compose(Affine3D::from_rotation_quat(quarter)),
///     _ => rest,
/// });
/// let hand = pose[1].apply_point(Vec3::new(2.0, 0.0, 0.0));
/// assert!(hand.distance_to(Vec3::new(1.0, 1.0, 0.0)) < 1e-6);
/// # Ok::<(), kairux::SceneError>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct SpatialSkeleton {
    joints: Vec<Joint>,
    /// From the mesh at rest to each joint.
    to_joint: Vec<Affine3D>,
}

impl SpatialSkeleton {
    /// Fails when a parent does not come before its joint, when a
    /// place at rest cannot be undone, or over [`MAX_JOINTS`].
    pub fn new(joints: Vec<Joint>) -> Result<Self, SceneError> {
        if joints.len() > MAX_JOINTS {
            return Err(SceneError::InvalidSkeleton { joint: MAX_JOINTS });
        }
        let mut places: Vec<Affine3D> = Vec::with_capacity(joints.len());
        let mut to_joint = Vec::with_capacity(joints.len());
        for (index, joint) in joints.iter().enumerate() {
            let invalid = SceneError::InvalidSkeleton { joint: index };
            let place = match joint.parent {
                Some(parent) => places
                    .get(usize::from(parent))
                    .ok_or(invalid)?
                    .compose(joint.rest),
                None => joint.rest,
            };
            let inverse = place.inverse().filter(is_finite).ok_or(invalid)?;
            places.push(place);
            to_joint.push(inverse);
        }
        Ok(Self { joints, to_joint })
    }

    pub fn joints(&self) -> &[Joint] {
        &self.joints
    }

    /// A pose for `SpatialScene::set_pose`. `place` receives each
    /// joint with its place at rest and returns the new one, both
    /// relative to the parent.
    ///
    /// Each value of the pose moves the mesh from its rest to where
    /// that joint takes it. Composed with a place in the mesh, it
    /// also carries another object along with the joint.
    pub fn pose(&self, mut place: impl FnMut(usize, Affine3D) -> Affine3D) -> Vec<Affine3D> {
        let mut places: Vec<Affine3D> = Vec::with_capacity(self.joints.len());
        for (index, joint) in self.joints.iter().enumerate() {
            let local = place(index, joint.rest);
            places.push(match joint.parent {
                Some(parent) => places[usize::from(parent)].compose(local),
                None => local,
            });
        }
        for (place, to_joint) in places.iter_mut().zip(&self.to_joint) {
            *place = place.compose(*to_joint);
        }
        places
    }
}

pub(crate) fn is_finite(place: &Affine3D) -> bool {
    place.linear.is_finite() && place.translation.is_finite()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::spatial::Quat;

    fn along_x(parent: Option<u16>) -> Joint {
        Joint {
            parent,
            rest: Affine3D::from_translation(Vec3::UNIT_X),
        }
    }

    #[test]
    fn the_pose_at_rest_moves_nothing() {
        let skeleton =
            SpatialSkeleton::new(vec![along_x(None), along_x(Some(0)), along_x(Some(1))]).unwrap();
        for place in skeleton.pose(|_, rest| rest) {
            let point = Vec3::new(3.0, -2.0, 5.0);
            assert!(place.apply_point(point).distance_to(point) < 1e-6);
        }
    }

    #[test]
    fn a_joint_carries_those_after_it() {
        let skeleton =
            SpatialSkeleton::new(vec![along_x(None), along_x(Some(0)), along_x(Some(1))]).unwrap();
        let turn = Quat::from_axis_angle(Vec3::UNIT_Z, std::f32::consts::FRAC_PI_2).unwrap();
        let pose = skeleton.pose(|joint, rest| {
            if joint == 1 {
                rest.compose(Affine3D::from_rotation_quat(turn))
            } else {
                rest
            }
        });
        let tip = Vec3::new(4.0, 0.0, 0.0);
        let near = |a: Vec3, b: Vec3| a.distance_to(b) < 1e-5;
        assert!(near(pose[0].apply_point(tip), tip));
        // Around the joint 1, which is at x = 2.
        assert!(near(pose[1].apply_point(tip), Vec3::new(2.0, 2.0, 0.0)));
        assert!(near(pose[2].apply_point(tip), Vec3::new(2.0, 2.0, 0.0)));
    }

    #[test]
    fn invalid_skeletons_are_refused() {
        let flat = Joint {
            parent: None,
            rest: Affine3D::from_scale(Vec3::new(1.0, 0.0, 1.0)),
        };
        for (joints, joint) in [
            (vec![along_x(None), along_x(Some(1))], 1),
            (vec![along_x(Some(7))], 0),
            (vec![along_x(None), flat], 1),
            (vec![along_x(None); MAX_JOINTS + 1], MAX_JOINTS),
        ] {
            let error = SpatialSkeleton::new(joints).unwrap_err();
            assert_eq!(error, SceneError::InvalidSkeleton { joint });
        }
    }

    #[test]
    fn the_strongest_joints_are_kept() {
        let weights = [(9, 0.1), (1, 0.4), (2, 0.2), (3, 0.0), (4, 0.8), (5, 0.6)];
        let found = VertexJoints::strongest(weights).unwrap();
        assert_eq!(found.joints, [4, 5, 1, 2]);
        assert!((found.weights[0] - 0.4).abs() < 1e-6 && found.is_valid());
        assert_eq!(VertexJoints::strongest([(1, 0.0), (2, -1.0)]), None);
        assert_eq!(VertexJoints::strongest([(1, f32::INFINITY)]), None);
    }
}
