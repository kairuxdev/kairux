//! Native spatial mathematics (KMF.9): 3D vectors, matrices,
//! quaternions, affine transforms, projection, and geometric
//! primitives shared by future spatial work (KSE/K3D/KPE/
//! KCompute). This module is mathematics only — no renderer,
//! scene graph, or GPU resources live here.
//!
//! Conventions (KMF.9A, verified against Vulkan clip rules):
//! - Right-handed world coordinates, +Y up, camera forward -Z.
//! - Column vectors; matrices compose right-to-left
//!   (`A * B` applies `B` first).
//! - Mat3/Mat4 storage is column-major (`cols[c]` is the
//!   image of basis vector c); storage order is distinct
//!   from multiplication semantics.
//! - Angles are radians. Clip depth is Vulkan-style [0, 1].
//! - The existing 2D logical screen space (y down,
//!   `Transform2D`) is unchanged; spatial types never leak
//!   into 2D layout structures.
//!
//! Numerical contracts reuse the KMF.1/KMF.10A rules:
//! hypot-style stable lengths, f64 intermediates for
//! determinant/inversion paths, representability checks on
//! narrowing back to f32, and no arbitrary determinant
//! thresholds. Exact signs exist only where documented
//! (orient2d/orient3d predicates); other geometric
//! constructions are approximate within their stated
//! tolerances.

use std::ops::{Add, Div, Mul, Neg, Sub};

/// 3D vector (also used for points by convention-free
/// callers; see `Ray3D`/`Affine3D` for point vs direction
/// semantics). 12 bytes, 4-byte aligned — deliberately not
/// padded to 16 bytes (no GPU layout is exposed here).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0);
    pub const UNIT_X: Self = Self::new(1.0, 0.0, 0.0);
    pub const UNIT_Y: Self = Self::new(0.0, 1.0, 0.0);
    pub const UNIT_Z: Self = Self::new(0.0, 0.0, 1.0);

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn from_array(a: [f32; 3]) -> Self {
        Self::new(a[0], a[1], a[2])
    }

    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    /// Component by index (0=x, 1=y, 2=z); other indices panic.
    pub fn component(self, i: usize) -> f32 {
        match i {
            0 => self.x,
            1 => self.y,
            2 => self.z,
            _ => panic!("Vec3 component index {i} out of range"),
        }
    }

    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    pub fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    /// Squared length. May overflow to infinity for very
    /// large finite components (documented, as in 2D).
    pub fn length_squared(self) -> f32 {
        self.dot(self)
    }

    /// Length via f64 accumulation (KMF.1 principle):
    /// finite for every finite input whose true length is
    /// representable in f32. NaN components yield NaN.
    pub fn length(self) -> f32 {
        let (x, y, z) = (f64::from(self.x), f64::from(self.y), f64::from(self.z));
        (x * x + y * y + z * z).sqrt() as f32
    }

    pub fn distance_to(self, other: Self) -> f32 {
        (self - other).length()
    }

    /// Unit vector in the same direction via max-component
    /// scaling (succeeds whenever the direction ratios are
    /// representable, e.g. (1e30, 1e30, 0)). `None` for zero
    /// or non-finite vectors.
    pub fn normalized(self) -> Option<Self> {
        if !self.is_finite() {
            return None;
        }
        let m = self.x.abs().max(self.y.abs()).max(self.z.abs());
        if m == 0.0 {
            return None;
        }
        let (sx, sy, sz) = (self.x / m, self.y / m, self.z / m);
        let len = (sx * sx + sy * sy + sz * sz).sqrt();
        let out = Self::new(sx / len, sy / len, sz / len);
        out.is_finite().then_some(out)
    }

    /// Linear interpolation; `t` is not clamped (extrapolation
    /// follows the same formula). Non-finite `t` propagates
    /// IEEE results componentwise.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        self + (other - self) * t
    }

    pub fn min(self, other: Self) -> Self {
        Self::new(
            self.x.min(other.x),
            self.y.min(other.y),
            self.z.min(other.z),
        )
    }

    pub fn max(self, other: Self) -> Self {
        Self::new(
            self.x.max(other.x),
            self.y.max(other.y),
            self.z.max(other.z),
        )
    }
}

impl Add for Vec3 {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl Neg for Vec3 {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Self;
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs, self.z * rhs)
    }
}

impl Div<f32> for Vec3 {
    type Output = Self;
    fn div(self, rhs: f32) -> Self {
        Self::new(self.x / rhs, self.y / rhs, self.z / rhs)
    }
}

/// 4D homogeneous vector. Points use w=1, directions w=0
/// by convention (see constructors); perspective division
/// is explicit and checked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Vec4 {
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0, 0.0);
    pub const ONE: Self = Self::new(1.0, 1.0, 1.0, 1.0);

    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }

    /// Homogeneous point (w = 1).
    pub fn from_point(p: Vec3) -> Self {
        Self::new(p.x, p.y, p.z, 1.0)
    }

    /// Homogeneous direction (w = 0): translation-invariant
    /// under affine transforms.
    pub fn from_direction(d: Vec3) -> Self {
        Self::new(d.x, d.y, d.z, 0.0)
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite() && self.w.is_finite()
    }

    pub fn component(self, i: usize) -> f32 {
        match i {
            0 => self.x,
            1 => self.y,
            2 => self.z,
            3 => self.w,
            _ => panic!("Vec4 component index {i} out of range"),
        }
    }

    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z + self.w * other.w
    }

    /// Perspective division: `None` when w is zero or
    /// non-finite, or any quotient is non-finite.
    pub fn perspective_divide(self) -> Option<Vec3> {
        if self.w == 0.0 || !self.w.is_finite() {
            return None;
        }
        let out = Vec3::new(self.x / self.w, self.y / self.w, self.z / self.w);
        out.is_finite().then_some(out)
    }
}

impl Add for Vec4 {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(
            self.x + rhs.x,
            self.y + rhs.y,
            self.z + rhs.z,
            self.w + rhs.w,
        )
    }
}

impl Sub for Vec4 {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(
            self.x - rhs.x,
            self.y - rhs.y,
            self.z - rhs.z,
            self.w - rhs.w,
        )
    }
}

impl Neg for Vec4 {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z, -self.w)
    }
}

impl Mul<f32> for Vec4 {
    type Output = Self;
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs, self.z * rhs, self.w * rhs)
    }
}

impl Div<f32> for Vec4 {
    type Output = Self;
    fn div(self, rhs: f32) -> Self {
        Self::new(self.x / rhs, self.y / rhs, self.z / rhs, self.w / rhs)
    }
}
/// 3x3 matrix in column-major storage: `cols[c]` is the
/// image of the c-th basis vector. Multiplication applies
/// the right operand first (column-vector convention).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mat3 {
    pub cols: [Vec3; 3],
}

impl Mat3 {
    pub const IDENTITY: Self = Self::from_cols([Vec3::UNIT_X, Vec3::UNIT_Y, Vec3::UNIT_Z]);

    pub const fn from_cols(cols: [Vec3; 3]) -> Self {
        Self { cols }
    }

    /// Rows given in mathematical order (row0 = x' coeffs).
    pub fn from_rows(rows: [Vec3; 3]) -> Self {
        Self::from_cols([
            Vec3::new(rows[0].x, rows[1].x, rows[2].x),
            Vec3::new(rows[0].y, rows[1].y, rows[2].y),
            Vec3::new(rows[0].z, rows[1].z, rows[2].z),
        ])
    }

    pub fn from_diagonal(d: Vec3) -> Self {
        Self::from_cols([
            Vec3::new(d.x, 0.0, 0.0),
            Vec3::new(0.0, d.y, 0.0),
            Vec3::new(0.0, 0.0, d.z),
        ])
    }

    pub fn col(&self, i: usize) -> Vec3 {
        match i {
            0..=2 => self.cols[i],
            _ => panic!("Mat3 column index {i} out of range"),
        }
    }

    pub fn row(&self, i: usize) -> Vec3 {
        Vec3::new(
            self.cols[0].component(i),
            self.cols[1].component(i),
            self.cols[2].component(i),
        )
    }

    pub fn transpose(self) -> Self {
        Self::from_rows([self.col(0), self.col(1), self.col(2)])
    }

    /// Determinant via f64 cofactor expansion of the f32
    /// inputs, cast back (overflow yields infinity —
    /// representability, documented).
    pub fn determinant(self) -> f32 {
        let a = f64::from(self.cols[0].x);
        let b = f64::from(self.cols[0].y);
        let c = f64::from(self.cols[0].z);
        let d = f64::from(self.cols[1].x);
        let e = f64::from(self.cols[1].y);
        let f = f64::from(self.cols[1].z);
        let g = f64::from(self.cols[2].x);
        let h = f64::from(self.cols[2].y);
        let i = f64::from(self.cols[2].z);
        (a * (e * i - f * h) - d * (b * i - c * h) + g * (b * f - c * e)) as f32
    }

    /// Inverse via f64 adjugate/determinant with
    /// representability checks on narrowing. `None` only
    /// for exactly singular (det == 0 in f64) or
    /// unrepresentable results — no determinant epsilon.
    pub fn inverse(self) -> Option<Self> {
        if !self.is_finite() {
            return None;
        }
        let a = f64::from(self.cols[0].x);
        let b = f64::from(self.cols[0].y);
        let c = f64::from(self.cols[0].z);
        let d = f64::from(self.cols[1].x);
        let e = f64::from(self.cols[1].y);
        let f = f64::from(self.cols[1].z);
        let g = f64::from(self.cols[2].x);
        let h = f64::from(self.cols[2].y);
        let i = f64::from(self.cols[2].z);
        let det = a * (e * i - f * h) - d * (b * i - c * h) + g * (b * f - c * e);
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let inv_det = 1.0 / det;
        // Cofactors C[r][c] of rows (a d g / b e h / c f i):
        let c00 = (e * i - f * h) * inv_det;
        let c01 = (c * h - b * i) * inv_det;
        let c02 = (b * f - c * e) * inv_det;
        let c10 = (f * g - d * i) * inv_det;
        let c11 = (a * i - c * g) * inv_det;
        let c12 = (c * d - a * f) * inv_det;
        let c20 = (d * h - e * g) * inv_det;
        let c21 = (b * g - a * h) * inv_det;
        let c22 = (a * e - b * d) * inv_det;
        // Adjugate = transpose of the cofactor matrix.
        // (KGA.3 fix: the transpose was missing; symmetric
        // test matrices hid it until shear picking.)
        let out = Self::from_rows([
            Vec3::new(c00 as f32, c10 as f32, c20 as f32),
            Vec3::new(c01 as f32, c11 as f32, c21 as f32),
            Vec3::new(c02 as f32, c12 as f32, c22 as f32),
        ]);
        out.is_finite().then_some(out)
    }

    pub fn is_finite(self) -> bool {
        self.cols.iter().all(|c| c.is_finite())
    }
}

impl Mul for Mat3 {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self::from_cols([self * rhs.col(0), self * rhs.col(1), self * rhs.col(2)])
    }
}

impl Mul<Vec3> for Mat3 {
    type Output = Vec3;
    fn mul(self, v: Vec3) -> Vec3 {
        self.cols[0] * v.x + self.cols[1] * v.y + self.cols[2] * v.z
    }
}

/// 4x4 matrix in column-major storage. Affine matrices have
/// bottom row (0,0,0,1); general projective matrices are
/// supported by multiplication and inversion alike.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mat4 {
    pub cols: [Vec4; 4],
}

impl Mat4 {
    pub const IDENTITY: Self = Self::from_cols([
        Vec4::new(1.0, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 1.0, 0.0, 0.0),
        Vec4::new(0.0, 0.0, 1.0, 0.0),
        Vec4::new(0.0, 0.0, 0.0, 1.0),
    ]);

    pub const fn from_cols(cols: [Vec4; 4]) -> Self {
        Self { cols }
    }

    pub fn from_rows(rows: [Vec4; 4]) -> Self {
        Self::from_cols([
            Vec4::new(rows[0].x, rows[1].x, rows[2].x, rows[3].x),
            Vec4::new(rows[0].y, rows[1].y, rows[2].y, rows[3].y),
            Vec4::new(rows[0].z, rows[1].z, rows[2].z, rows[3].z),
            Vec4::new(rows[0].w, rows[1].w, rows[2].w, rows[3].w),
        ])
    }

    pub fn col(&self, i: usize) -> Vec4 {
        match i {
            0..=3 => self.cols[i],
            _ => panic!("Mat4 column index {i} out of range"),
        }
    }

    pub fn row(&self, i: usize) -> Vec4 {
        Vec4::new(
            self.cols[0].component(i),
            self.cols[1].component(i),
            self.cols[2].component(i),
            self.cols[3].component(i),
        )
    }

    pub fn transpose(self) -> Self {
        Self::from_rows([self.col(0), self.col(1), self.col(2), self.col(3)])
    }

    pub fn from_translation(t: Vec3) -> Self {
        Self::from_cols([
            Vec4::new(1.0, 0.0, 0.0, 0.0),
            Vec4::new(0.0, 1.0, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 1.0, 0.0),
            Vec4::new(t.x, t.y, t.z, 1.0),
        ])
    }

    pub fn from_scale(s: Vec3) -> Self {
        Self::from_cols([
            Vec4::new(s.x, 0.0, 0.0, 0.0),
            Vec4::new(0.0, s.y, 0.0, 0.0),
            Vec4::new(0.0, 0.0, s.z, 0.0),
            Vec4::new(0.0, 0.0, 0.0, 1.0),
        ])
    }

    /// Determinant via f64 Gaussian elimination with
    /// partial pivoting (sign tracked), cast back.
    pub fn determinant(self) -> f32 {
        det4_f64(self.to_array_f64()) as f32
    }

    /// Inverse via Gauss-Jordan elimination with partial
    /// pivoting in f64 on a stack augmented matrix.
    /// `None` only for exactly singular pivots (zero column
    /// maximum in f64) or unrepresentable f32 results —
    /// conditioning is never thresholded away (KMF.1
    /// contract); residuals are the caller's metric.
    pub fn inverse(self) -> Option<Self> {
        if !self.is_finite() {
            return None;
        }
        let a = self.to_array_f64();
        // Augmented rows [A | I], row-major access a[r][c].
        let mut aug = [[0.0f64; 8]; 4];
        for r in 0..4 {
            for c in 0..4 {
                aug[r][c] = a[c][r];
            }
            aug[r][4 + r] = 1.0;
        }
        for col in 0..4 {
            // Partial pivot: largest magnitude in this column.
            let mut pivot = col;
            let mut best = aug[col][col].abs();
            for (r, row) in aug.iter().enumerate().skip(col + 1) {
                if row[col].abs() > best {
                    best = row[col].abs();
                    pivot = r;
                }
            }
            if best == 0.0 || !best.is_finite() {
                return None;
            }
            if pivot != col {
                aug.swap(col, pivot);
            }
            let div = aug[col][col];
            for v in aug[col].iter_mut() {
                *v /= div;
            }
            for r in 0..4 {
                if r != col {
                    let factor = aug[r][col];
                    if factor != 0.0 {
                        let prow = aug[col];
                        for c in 0..8 {
                            aug[r][c] -= factor * prow[c];
                        }
                    }
                }
            }
        }
        let mut cols = [Vec4::ZERO; 4];
        for c in 0..4 {
            let vals: [f32; 4] = core::array::from_fn(|r| aug[r][4 + c] as f32);
            if vals.iter().any(|v| !v.is_finite()) {
                return None;
            }
            cols[c] = Vec4::new(vals[0], vals[1], vals[2], vals[3]);
        }
        Some(Self::from_cols(cols))
    }

    /// Homogeneous point transform with checked perspective
    /// division (`None` for w == 0 / non-finite results).
    pub fn transform_point(self, p: Vec3) -> Option<Vec3> {
        (self * Vec4::from_point(p)).perspective_divide()
    }

    /// Direction transform (w = 0): translation-invariant.
    pub fn transform_direction(self, d: Vec3) -> Vec3 {
        let v = self * Vec4::from_direction(d);
        Vec3::new(v.x, v.y, v.z)
    }

    pub fn is_finite(self) -> bool {
        self.cols.iter().all(|c| c.is_finite())
    }

    fn to_array_f64(self) -> [[f64; 4]; 4] {
        core::array::from_fn(|c| {
            [
                f64::from(self.cols[c].x),
                f64::from(self.cols[c].y),
                f64::from(self.cols[c].z),
                f64::from(self.cols[c].w),
            ]
        })
    }
}

impl Mul for Mat4 {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self::from_cols([
            self * rhs.col(0),
            self * rhs.col(1),
            self * rhs.col(2),
            self * rhs.col(3),
        ])
    }
}

impl Mul<Vec4> for Mat4 {
    type Output = Vec4;
    fn mul(self, v: Vec4) -> Vec4 {
        self.cols[0] * v.x + self.cols[1] * v.y + self.cols[2] * v.z + self.cols[3] * v.w
    }
}

/// Determinant of a column-major f64 4x4 by Gaussian
/// elimination with partial pivoting.
fn det4_f64(mut a: [[f64; 4]; 4]) -> f64 {
    // a[c][r] storage; work on rows r.
    let mut det = 1.0f64;
    for col in 0..4 {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (r, &v) in a[col].iter().enumerate().skip(col + 1) {
            if v.abs() > best {
                best = v.abs();
                pivot = r;
            }
        }
        if best == 0.0 {
            return 0.0;
        }
        if pivot != col {
            for column in a.iter_mut() {
                column.swap(col, pivot);
            }
            det = -det;
        }
        let piv = a[col][col];
        det *= piv;
        let mut factors = [0.0f64; 4];
        for (offset, &below) in a[col].iter().skip(col + 1).enumerate() {
            factors[offset] = below / piv;
        }
        for (offset, &factor) in factors.iter().enumerate().take(4 - col - 1) {
            let r = col + 1 + offset;
            if factor != 0.0 {
                for column in a.iter_mut().skip(col) {
                    let v = column[col] * factor;
                    column[r] -= v;
                }
            }
        }
    }
    det
}
/// Quaternion in (x, y, z, w) order: vector part (x, y, z),
/// scalar part w, Hamilton convention. Unit quaternions
/// represent rotations; `q` and `-q` are the same rotation.
/// Multiplication composes right-to-left like matrices:
/// `(p * q)` rotates by q first, then p.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    pub const IDENTITY: Self = Self::new(0.0, 0.0, 0.0, 1.0);

    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }

    /// Rotation of `angle` radians about `axis`. The axis is
    /// normalized internally; zero or non-finite axes (and
    /// non-finite angles) yield `None` — never silently
    /// accepted.
    pub fn from_axis_angle(axis: Vec3, angle: f32) -> Option<Self> {
        if !angle.is_finite() {
            return None;
        }
        let axis = axis.normalized()?;
        let half = f64::from(angle) * 0.5;
        let s = half.sin() as f32;
        let c = half.cos() as f32;
        Some(Self::new(axis.x * s, axis.y * s, axis.z * s, c))
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite() && self.w.is_finite()
    }

    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z + self.w * other.w
    }

    /// Squared norm via f64 accumulation.
    pub fn length_squared(self) -> f32 {
        let (x, y, z, w) = (
            f64::from(self.x),
            f64::from(self.y),
            f64::from(self.z),
            f64::from(self.w),
        );
        (x * x + y * y + z * z + w * w) as f32
    }

    pub fn length(self) -> f32 {
        self.length_squared().sqrt()
    }

    /// Components scaled to unit norm via max-component
    /// scaling; `None` for zero or non-finite quaternions.
    pub fn normalized(self) -> Option<Self> {
        if !self.is_finite() {
            return None;
        }
        let m = self
            .x
            .abs()
            .max(self.y.abs())
            .max(self.z.abs())
            .max(self.w.abs());
        if m == 0.0 {
            return None;
        }
        let (x, y, z, w) = (self.x / m, self.y / m, self.z / m, self.w / m);
        let len = (x * x + y * y + z * z + w * w).sqrt();
        let out = Self::new(x / len, y / len, z / len, w / len);
        out.is_finite().then_some(out)
    }

    pub fn conjugate(self) -> Self {
        Self::new(-self.x, -self.y, -self.z, self.w)
    }

    /// `conjugate / |q|^2` via f64; `None` for zero or
    /// non-finite norms. For unit quaternions this is the
    /// conjugate.
    pub fn inverse(self) -> Option<Self> {
        if !self.is_finite() {
            return None;
        }
        let n2 = f64::from(self.x) * f64::from(self.x)
            + f64::from(self.y) * f64::from(self.y)
            + f64::from(self.z) * f64::from(self.z)
            + f64::from(self.w) * f64::from(self.w);
        if n2 == 0.0 || !n2.is_finite() {
            return None;
        }
        let out = Self::new(
            (-f64::from(self.x) / n2) as f32,
            (-f64::from(self.y) / n2) as f32,
            (-f64::from(self.z) / n2) as f32,
            (f64::from(self.w) / n2) as f32,
        );
        out.is_finite().then_some(out)
    }

    /// Rotate `v` by this quaternion. Non-unit quaternions
    /// are normalized internally; a degenerate (zero or
    /// non-finite) quaternion returns `v` unchanged
    /// (documented fallback).
    pub fn rotate_vector(self, v: Vec3) -> Vec3 {
        match self.normalized() {
            Some(u) => u.rotate_unit(v),
            None => v,
        }
    }

    fn rotate_unit(self, v: Vec3) -> Vec3 {
        // v + 2w(qv x v) + 2 qv x (qv x v), unit quaternion.
        let qv = Vec3::new(self.x, self.y, self.z);
        let t = qv.cross(v) * 2.0;
        v + t * self.w + qv.cross(t)
    }

    /// Rotation matrix of the normalized quaternion;
    /// degenerate quaternions yield the identity
    /// (documented fallback matching `rotate_vector`).
    pub fn to_mat3(self) -> Mat3 {
        let Some(q) = self.normalized() else {
            return Mat3::IDENTITY;
        };
        let (x, y, z, w) = (q.x, q.y, q.z, q.w);
        Mat3::from_cols([
            Vec3::new(
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y + z * w),
                2.0 * (x * z - y * w),
            ),
            Vec3::new(
                2.0 * (x * y - z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z + x * w),
            ),
            Vec3::new(
                2.0 * (x * z + y * w),
                2.0 * (y * z - x * w),
                1.0 - 2.0 * (x * x + y * y),
            ),
        ])
    }

    /// Quaternion for a rotation matrix (assumes a rotation
    /// matrix; the result is normalized). Branch-stable
    /// trace method in f32; `None` for non-finite matrices.
    pub fn from_mat3(m: &Mat3) -> Option<Self> {
        if !m.is_finite() {
            return None;
        }
        let m00 = m.cols[0].x;
        let m01 = m.cols[1].x;
        let m02 = m.cols[2].x;
        let m10 = m.cols[0].y;
        let m11 = m.cols[1].y;
        let m12 = m.cols[2].y;
        let m20 = m.cols[0].z;
        let m21 = m.cols[1].z;
        let m22 = m.cols[2].z;
        let trace = m00 + m11 + m22;
        let q = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            Self::new((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s)
        } else if m00 > m11 && m00 > m22 {
            let s = (1.0 + m00 - m11 - m22).max(0.0).sqrt() * 2.0;
            if s == 0.0 {
                return None;
            }
            Self::new(0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s)
        } else if m11 > m22 {
            let s = (1.0 + m11 - m00 - m22).max(0.0).sqrt() * 2.0;
            if s == 0.0 {
                return None;
            }
            Self::new((m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s)
        } else {
            let s = (1.0 + m22 - m00 - m11).max(0.0).sqrt() * 2.0;
            if s == 0.0 {
                return None;
            }
            Self::new((m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s)
        };
        q.normalized()
    }

    /// Normalized linear interpolation (shortest path):
    /// flips `other` when the dot is negative, lerps, and
    /// normalizes. `t` may extrapolate outside [0, 1];
    /// non-finite `t` or a degenerate blend returns the
    /// normalized `self` (documented fallback).
    pub fn nlerp(self, other: Self, t: f32) -> Self {
        let fallback = self.normalized().unwrap_or(Self::IDENTITY);
        if !t.is_finite() {
            return fallback;
        }
        let other = if self.dot(other) < 0.0 { -other } else { other };
        let blended = Self::new(
            self.x + (other.x - self.x) * t,
            self.y + (other.y - self.y) * t,
            self.z + (other.z - self.z) * t,
            self.w + (other.w - self.w) * t,
        );
        blended.normalized().unwrap_or(fallback)
    }

    /// Spherical interpolation along the shortest arc
    /// (sign-flipped when needed). Endpoints are preserved
    /// (normalized inputs); near-parallel inputs fall back
    /// to nlerp. `t` may extrapolate (same formula);
    /// non-finite inputs fall back to normalized `self`.
    pub fn slerp(self, other: Self, t: f32) -> Self {
        let a = self.normalized().unwrap_or(Self::IDENTITY);
        if !t.is_finite() {
            return a;
        }
        let mut b = other.normalized().unwrap_or(Self::IDENTITY);
        let mut dot = f64::from(a.dot(b));
        if dot < 0.0 {
            b = -b;
            dot = -dot;
        }
        if t == 0.0 {
            return a;
        }
        if t == 1.0 {
            return b;
        }
        if dot > 0.9995 {
            return a.nlerp(b, t);
        }
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sin_theta = theta.sin();
        if sin_theta <= 1e-12 || !sin_theta.is_finite() {
            return a.nlerp(b, t);
        }
        let wa = ((1.0 - t) as f64 * theta).sin() / sin_theta;
        let wb = (t as f64 * theta).sin() / sin_theta;
        let out = Self::new(
            (wa * f64::from(a.x) + wb * f64::from(b.x)) as f32,
            (wa * f64::from(a.y) + wb * f64::from(b.y)) as f32,
            (wa * f64::from(a.z) + wb * f64::from(b.z)) as f32,
            (wa * f64::from(a.w) + wb * f64::from(b.w)) as f32,
        );
        out.normalized().unwrap_or(a)
    }
}

impl Neg for Quat {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z, -self.w)
    }
}

impl Mul for Quat {
    type Output = Self;
    /// Hamilton product: `(p * q)` rotates by `q` first,
    /// then `p` (matching matrix composition order).
    fn mul(self, rhs: Self) -> Self {
        Self::new(
            self.w * rhs.x + self.x * rhs.w + self.y * rhs.z - self.z * rhs.y,
            self.w * rhs.y - self.x * rhs.z + self.y * rhs.w + self.z * rhs.x,
            self.w * rhs.z + self.x * rhs.y - self.y * rhs.x + self.z * rhs.w,
            self.w * rhs.w - self.x * rhs.x - self.y * rhs.y - self.z * rhs.z,
        )
    }
}

impl Mat4 {
    /// Rotation matrix (affine, bottom row 0,0,0,1) from a
    /// quaternion (normalized internally by `to_mat3`).
    pub fn from_quat(q: Quat) -> Self {
        let m = q.to_mat3();
        Self::from_cols([
            Vec4::new(m.cols[0].x, m.cols[0].y, m.cols[0].z, 0.0),
            Vec4::new(m.cols[1].x, m.cols[1].y, m.cols[1].z, 0.0),
            Vec4::new(m.cols[2].x, m.cols[2].y, m.cols[2].z, 0.0),
            Vec4::new(0.0, 0.0, 0.0, 1.0),
        ])
    }
}

/// Compact affine transformation: linear part plus
/// translation. Shear is representable here (unlike a
/// translation/quaternion/scale decomposition).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Affine3D {
    pub linear: Mat3,
    pub translation: Vec3,
}

impl Affine3D {
    pub const IDENTITY: Self = Self {
        linear: Mat3::IDENTITY,
        translation: Vec3::ZERO,
    };

    pub fn from_linear_translation(linear: Mat3, translation: Vec3) -> Self {
        Self {
            linear,
            translation,
        }
    }

    pub fn from_translation(t: Vec3) -> Self {
        Self {
            linear: Mat3::IDENTITY,
            translation: t,
        }
    }

    pub fn from_scale(s: Vec3) -> Self {
        Self {
            linear: Mat3::from_diagonal(s),
            translation: Vec3::ZERO,
        }
    }

    pub fn from_rotation_quat(q: Quat) -> Self {
        Self {
            linear: q.to_mat3(),
            translation: Vec3::ZERO,
        }
    }

    pub fn apply_point(self, p: Vec3) -> Vec3 {
        self.linear * p + self.translation
    }

    /// Direction transform: translation-invariant (the
    /// linear part only, never normalized — parameter
    /// semantics of rays are preserved).
    pub fn apply_direction(self, d: Vec3) -> Vec3 {
        self.linear * d
    }

    /// Normal transform via the inverse-transpose of the
    /// linear part, normalized. `None` for singular linear
    /// parts or degenerate normals. Reflection is handled
    /// by the inverse-transpose itself; surface winding /
    /// culling policy stays with the renderer.
    pub fn apply_normal(self, n: Vec3) -> Option<Vec3> {
        let inv = self.linear.inverse()?;
        (inv.transpose() * n).normalized()
    }

    /// `self ∘ other`: applies `other` first.
    pub fn compose(self, other: Self) -> Self {
        Self {
            linear: self.linear * other.linear,
            translation: self.linear * other.translation + self.translation,
        }
    }

    pub fn inverse(self) -> Option<Self> {
        let inv = self.linear.inverse()?;
        Some(Self {
            linear: inv,
            translation: -(inv * self.translation),
        })
    }

    pub fn determinant(self) -> f32 {
        self.linear.determinant()
    }

    pub fn to_mat4(self) -> Mat4 {
        Mat4::from_cols([
            Vec4::new(
                self.linear.cols[0].x,
                self.linear.cols[0].y,
                self.linear.cols[0].z,
                0.0,
            ),
            Vec4::new(
                self.linear.cols[1].x,
                self.linear.cols[1].y,
                self.linear.cols[1].z,
                0.0,
            ),
            Vec4::new(
                self.linear.cols[2].x,
                self.linear.cols[2].y,
                self.linear.cols[2].z,
                0.0,
            ),
            Vec4::new(
                self.translation.x,
                self.translation.y,
                self.translation.z,
                1.0,
            ),
        ])
    }

    pub fn is_finite(self) -> bool {
        self.linear.is_finite() && self.translation.is_finite()
    }
}
/// Translation/rotation/scale parts of an affine 3D
/// transform (`T·R·S`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs3 {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Trs3 {
    /// Rebuilds `T·R·S`.
    pub fn recompose(self) -> Affine3D {
        Affine3D::from_translation(self.translation)
            .compose(Affine3D::from_rotation_quat(self.rotation))
            .compose(Affine3D::from_scale(self.scale))
    }

    /// Component interpolation; rotation uses quaternion
    /// slerp (shortest arc). `t` is not clamped.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, t),
            rotation: self.rotation.slerp(other.rotation, t),
            scale: self.scale.lerp(other.scale, t),
        }
    }
}

/// Column-length scale + normalized-basis rotation for a
/// linear part. Policy: a negative determinant (mirror) is
/// carried entirely by `scale.x`; shear is dropped (the
/// normalized basis is fed to `Quat::from_mat3` as-is), so
/// recompose is exact for TRS-built matrices and best-fit
/// otherwise. `None` when singular or non-finite.
fn decompose_mat3(m: &Mat3) -> Option<(Quat, Vec3)> {
    if !m.is_finite() {
        return None;
    }
    let det = m.determinant();
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let (lx, ly, lz) = (m.cols[0].length(), m.cols[1].length(), m.cols[2].length());
    if !(lx > 0.0 && ly > 0.0 && lz > 0.0 && lx.is_finite() && ly.is_finite() && lz.is_finite()) {
        return None;
    }
    // Signed scale on x carries the mirror.
    let sx = if det < 0.0 { -lx } else { lx };
    let basis = Mat3::from_cols([m.cols[0] / sx, m.cols[1] / ly, m.cols[2] / lz]);
    let rotation = Quat::from_mat3(&basis)?;
    Some((rotation, Vec3::new(sx, ly, lz)))
}

impl Affine3D {
    /// Decomposes into `T·R·S` (see `Trs3` for the mirror
    /// and shear policies), or `None` when singular or
    /// non-finite.
    pub fn decompose_trs(self) -> Option<Trs3> {
        let (rotation, scale) = decompose_mat3(&self.linear)?;
        Some(Trs3 {
            translation: self.translation,
            rotation,
            scale,
        })
    }

    /// Rigid interpolation through TRS decomposition
    /// (quaternion slerp): preserves orthonormality
    /// mid-flight. Falls back to component-wise lerp of
    /// the linear part and translation when either
    /// endpoint cannot decompose. `t` is not clamped.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        match (self.decompose_trs(), other.decompose_trs()) {
            (Some(a), Some(b)) => a.lerp(b, t).recompose(),
            _ => Self {
                linear: self.linear.lerp(other.linear, t),
                translation: self.translation.lerp(other.translation, t),
            },
        }
    }
}

impl Mat3 {
    /// Component-wise interpolation of the columns (`t`
    /// not clamped).
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self::from_cols([
            self.cols[0].lerp(other.cols[0], t),
            self.cols[1].lerp(other.cols[1], t),
            self.cols[2].lerp(other.cols[2], t),
        ])
    }
}

impl Vec4 {
    /// Component-wise interpolation (`t` not clamped).
    pub fn lerp(self, other: Self, t: f32) -> Self {
        self + (other - self) * t
    }
}

impl Mat4 {
    /// Component-wise interpolation of all four columns
    /// (`t` not clamped). For rigid motion prefer
    /// `Affine3D::lerp` through TRS decomposition.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self::from_cols([
            self.cols[0].lerp(other.cols[0], t),
            self.cols[1].lerp(other.cols[1], t),
            self.cols[2].lerp(other.cols[2], t),
            self.cols[3].lerp(other.cols[3], t),
        ])
    }

    /// Decomposes an affine matrix (bottom row `0,0,0,1`)
    /// into `T·R·S`; `None` for projective matrices or
    /// singular/non-finite linear parts.
    pub fn decompose_trs(self) -> Option<Trs3> {
        if !self.is_finite() {
            return None;
        }
        let bottom = (
            self.cols[0].w,
            self.cols[1].w,
            self.cols[2].w,
            self.cols[3].w,
        );
        let eps = 1e-6;
        if bottom.0.abs() > eps
            || bottom.1.abs() > eps
            || bottom.2.abs() > eps
            || (bottom.3 - 1.0).abs() > eps
        {
            return None;
        }
        let linear = Mat3::from_cols([
            Vec3::new(self.cols[0].x, self.cols[0].y, self.cols[0].z),
            Vec3::new(self.cols[1].x, self.cols[1].y, self.cols[1].z),
            Vec3::new(self.cols[2].x, self.cols[2].y, self.cols[2].z),
        ]);
        let (rotation, scale) = decompose_mat3(&linear)?;
        Some(Trs3 {
            translation: Vec3::new(self.cols[3].x, self.cols[3].y, self.cols[3].z),
            rotation,
            scale,
        })
    }
}

/// Right-handed perspective projection with Vulkan depth
/// range [0, 1]: near plane maps to NDC z=0, far to z=1,
/// camera looks down -Z, +Y up. `None` for invalid
/// parameters (fov outside (0, pi), aspect <= 0,
/// near <= 0, far <= near, or non-finite values).
pub fn perspective_rh(fov_y_radians: f32, aspect: f32, near: f32, far: f32) -> Option<Mat4> {
    if !(fov_y_radians.is_finite()
        && fov_y_radians > 0.0
        && fov_y_radians < std::f32::consts::PI
        && aspect.is_finite()
        && aspect > 0.0
        && near.is_finite()
        && near > 0.0
        && far.is_finite()
        && far > near)
    {
        return None;
    }
    let f = 1.0 / (f64::from(fov_y_radians) * 0.5).tan();
    let (near64, far64) = (f64::from(near), f64::from(far));
    let a = far64 / (near64 - far64);
    let b = far64 * near64 / (near64 - far64);
    let m = Mat4::from_cols([
        Vec4::new((f / f64::from(aspect)) as f32, 0.0, 0.0, 0.0),
        Vec4::new(0.0, f as f32, 0.0, 0.0),
        Vec4::new(0.0, 0.0, a as f32, -1.0),
        Vec4::new(0.0, 0.0, b as f32, 0.0),
    ]);
    m.is_finite().then_some(m)
}

/// Right-handed orthographic projection, Vulkan depth
/// [0, 1]: z=-near maps to 0, z=-far maps to 1 (near may
/// be negative). `None` for empty/inverted frusta or
/// non-finite parameters.
pub fn orthographic_rh(
    left: f32,
    right: f32,
    bottom: f32,
    top: f32,
    near: f32,
    far: f32,
) -> Option<Mat4> {
    if !(left.is_finite()
        && right.is_finite()
        && right > left
        && bottom.is_finite()
        && top.is_finite()
        && top > bottom
        && near.is_finite()
        && far.is_finite()
        && far > near)
    {
        return None;
    }
    let (l, r, b, t, n, f) = (
        f64::from(left),
        f64::from(right),
        f64::from(bottom),
        f64::from(top),
        f64::from(near),
        f64::from(far),
    );
    let m = Mat4::from_cols([
        Vec4::new((2.0 / (r - l)) as f32, 0.0, 0.0, 0.0),
        Vec4::new(0.0, (2.0 / (t - b)) as f32, 0.0, 0.0),
        Vec4::new(0.0, 0.0, (-1.0 / (f - n)) as f32, 0.0),
        Vec4::new(
            (-(r + l) / (r - l)) as f32,
            (-(t + b) / (t - b)) as f32,
            (-n / (f - n)) as f32,
            1.0,
        ),
    ]);
    m.is_finite().then_some(m)
}

/// Right-handed look-at view matrix (world -> view).
/// `None` when eye == target or any input is non-finite.
/// An up vector (near-)parallel to the view direction is
/// replaced deterministically by referencing the world
/// axis least aligned with the backward axis.
pub fn look_at_rh(eye: Vec3, target: Vec3, up: Vec3) -> Option<Mat4> {
    if !(eye.is_finite() && target.is_finite() && up.is_finite()) {
        return None;
    }
    let backward = (eye - target).normalized()?;
    let mut right = up.cross(backward);
    if right.length_squared() < 1e-12 {
        let reference = if backward.y.abs() < 0.9 {
            Vec3::UNIT_Y
        } else {
            Vec3::UNIT_X
        };
        right = reference.cross(backward);
    }
    let right = right.normalized()?;
    let true_up = backward.cross(right);
    let view = Mat4::from_rows([
        Vec4::new(right.x, right.y, right.z, -right.dot(eye)),
        Vec4::new(true_up.x, true_up.y, true_up.z, -true_up.dot(eye)),
        Vec4::new(backward.x, backward.y, backward.z, -backward.dot(eye)),
        Vec4::new(0.0, 0.0, 0.0, 1.0),
    ]);
    view.is_finite().then_some(view)
}

/// Project a world point to normalized device coordinates
/// (checked perspective division). `None` at/behind the
/// camera plane (w <= 0 for perspective matrices) or for
/// non-representable results.
pub fn project_point(m: &Mat4, p: Vec3) -> Option<Vec3> {
    m.transform_point(p)
}

/// Inverse of `project_point` through the matrix inverse;
/// `None` when the matrix is singular or the division is
/// undefined. Roundtrips degrade near w=0 and for
/// ill-conditioned projections (documented).
pub fn unproject_point(m: &Mat4, ndc: Vec3) -> Option<Vec3> {
    m.inverse()?.transform_point(ndc)
}

/// Parametric ray `origin + direction * t`. The direction
/// is NOT required to be normalized: `t` is measured in
/// direction units, and affine transforms preserve the
/// parameterization exactly when the direction is
/// transformed without renormalizing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray3D {
    pub origin: Vec3,
    pub direction: Vec3,
}

impl Ray3D {
    pub const fn new(origin: Vec3, direction: Vec3) -> Self {
        Self { origin, direction }
    }

    pub fn point_at(self, t: f32) -> Vec3 {
        self.origin + self.direction * t
    }

    /// Affine-transformed ray (direction not normalized —
    /// `point_at(t)` commutes with the transform).
    pub fn transform(self, t: &Affine3D) -> Self {
        Self {
            origin: t.apply_point(self.origin),
            direction: t.apply_direction(self.direction),
        }
    }

    pub fn is_finite(self) -> bool {
        self.origin.is_finite() && self.direction.is_finite()
    }
}

/// Plane with equation `normal . p + d == 0`. Signed
/// evaluation is a true distance only for unit normals
/// (see `signed_distance`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane3D {
    pub normal: Vec3,
    pub d: f32,
}

impl Plane3D {
    pub fn from_normal_point(normal: Vec3, point: Vec3) -> Self {
        Self {
            normal,
            d: -normal.dot(point),
        }
    }

    /// Plane through three points with normalized normal;
    /// `None` for collinear/degenerate triples.
    pub fn from_points(a: Vec3, b: Vec3, c: Vec3) -> Option<Self> {
        let n = (b - a).cross(c - a).normalized()?;
        Some(Self::from_normal_point(n, a))
    }

    /// `normal . p + d` (a signed distance only when the
    /// normal has unit length).
    pub fn signed_evaluation(self, p: Vec3) -> f32 {
        self.normal.dot(p) + self.d
    }

    /// True signed distance (divides by |normal| in f64);
    /// `None` for zero/non-finite normals.
    pub fn signed_distance(self, p: Vec3) -> Option<f32> {
        let len = self.normal.length();
        if !(len > 0.0 && len.is_finite()) {
            return None;
        }
        let out = (f64::from(self.normal.dot(p)) + f64::from(self.d)) / f64::from(len);
        let out = out as f32;
        out.is_finite().then_some(out)
    }

    /// Unit-normal equivalent plane; `None` for degenerate
    /// normals.
    pub fn normalized(self) -> Option<Self> {
        let len = self.normal.length();
        if !(len > 0.0 && len.is_finite()) {
            return None;
        }
        let n = self.normal / len;
        let d = self.d / len;
        (n.is_finite() && d.is_finite()).then_some(Self { normal: n, d })
    }

    pub fn is_finite(self) -> bool {
        self.normal.is_finite() && self.d.is_finite()
    }
}

/// Ray-plane parameter: `Some(t)` for the infinite-line
/// intersection (t may be negative, i.e. behind the ray
/// origin — callers apply their range policy). Parallel
/// and coplanar rays return `None` (no unique parameter).
pub fn ray_plane_t(ray: &Ray3D, plane: &Plane3D) -> Option<f32> {
    let denom = plane.normal.dot(ray.direction);
    if denom == 0.0 || !denom.is_finite() {
        return None;
    }
    let t = -plane.signed_evaluation(ray.origin) / denom;
    t.is_finite().then_some(t)
}

/// Axis-aligned bounding box with the invariant
/// `min <= max` per component. Empty bounds are `None` at
/// API boundaries (no EMPTY sentinel conflation, MAT-03).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb3d {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb3d {
    /// Validated constructor: finite corners with
    /// min <= max per component.
    pub fn from_min_max(min: Vec3, max: Vec3) -> Option<Self> {
        if !(min.is_finite() && max.is_finite()) {
            return None;
        }
        if min.x <= max.x && min.y <= max.y && min.z <= max.z {
            Some(Self { min, max })
        } else {
            None
        }
    }

    pub fn from_center_extents(center: Vec3, extents: Vec3) -> Option<Self> {
        if !(center.is_finite() && extents.is_finite())
            || extents.x < 0.0
            || extents.y < 0.0
            || extents.z < 0.0
        {
            return None;
        }
        let half = extents * 0.5;
        Self::from_min_max(center - half, center + half)
    }

    pub fn extents(self) -> Vec3 {
        self.max - self.min
    }

    pub fn center(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// Intersection volume; `None` when disjoint on any
    /// axis (touching faces produce a degenerate box).
    pub fn intersection(self, other: Self) -> Option<Self> {
        Self::from_min_max(self.min.max(other.min), self.max.min(other.max))
    }

    pub fn contains_point(self, p: Vec3) -> bool {
        p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y
            && p.y <= self.max.y
            && p.z >= self.min.z
            && p.z <= self.max.z
    }

    pub fn contains_aabb(self, other: Self) -> bool {
        self.contains_point(other.min) && self.contains_point(other.max)
    }

    /// Conservative affine-transformed bounds: all eight
    /// corners evaluated in f64 (inputs are exact in f64;
    /// products/sums accumulate ~1e-16 relative error
    /// against the largest term instead of f32's ~1e-7,
    /// which is what makes cancellation cases safe), then
    /// narrowed to f32 and widened by one ULP per side.
    /// One ULP of the RESULT alone would not bound f32
    /// accumulation error under cancellation (KGA.4 §19);
    /// the f64 evaluation is the correction.
    pub fn transform_affine(self, t: &Affine3D) -> Self {
        let m = [
            [t.linear.cols[0].x, t.linear.cols[1].x, t.linear.cols[2].x],
            [t.linear.cols[0].y, t.linear.cols[1].y, t.linear.cols[2].y],
            [t.linear.cols[0].z, t.linear.cols[1].z, t.linear.cols[2].z],
        ];
        let tr = [
            f64::from(t.translation.x),
            f64::from(t.translation.y),
            f64::from(t.translation.z),
        ];
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for &x in &[self.min.x, self.max.x] {
            for &y in &[self.min.y, self.max.y] {
                for &z in &[self.min.z, self.max.z] {
                    let p = [f64::from(x), f64::from(y), f64::from(z)];
                    for axis in 0..3 {
                        let v = tr[axis]
                            + f64::from(m[axis][0]) * p[0]
                            + f64::from(m[axis][1]) * p[1]
                            + f64::from(m[axis][2]) * p[2];
                        if v < lo[axis] {
                            lo[axis] = v;
                        }
                        if v > hi[axis] {
                            hi[axis] = v;
                        }
                    }
                }
            }
        }
        let shrink = |v: f64| (v as f32).next_down();
        let grow = |v: f64| (v as f32).next_up();
        Self {
            min: Vec3::new(shrink(lo[0]), shrink(lo[1]), shrink(lo[2])),
            max: Vec3::new(grow(hi[0]), grow(hi[1]), grow(hi[2])),
        }
    }
}

/// Bounding sphere (center + radius; radius may be
/// infinite only via the documented overflow fallback in
/// `transform_affine`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundingSphere {
    pub center: Vec3,
    pub radius: f32,
}

impl BoundingSphere {
    pub fn from_aabb(a: &Aabb3d) -> Self {
        Self {
            center: a.center(),
            radius: a.extents().length() * 0.5,
        }
    }

    /// Conservative affine transform: radius grows by the
    /// Frobenius norm of the linear part (>= sigma_max,
    /// a proven stretch bound). Non-finite growth yields
    /// an unbounded sphere (radius = infinity).
    pub fn transform_affine(self, t: &Affine3D) -> Self {
        let l = t.linear;
        let frob = (0..3).fold(0.0f64, |acc, c| {
            let col = l.col(c);
            acc + f64::from(col.x) * f64::from(col.x)
                + f64::from(col.y) * f64::from(col.y)
                + f64::from(col.z) * f64::from(col.z)
        });
        let grown = f64::from(self.radius) * frob.sqrt();
        Self {
            center: t.apply_point(self.center),
            radius: if grown.is_finite() {
                grown as f32
            } else {
                f32::INFINITY
            },
        }
    }

    pub fn contains_point(self, p: Vec3) -> bool {
        self.center.distance_to(p) <= self.radius
    }
}

/// Conservative visibility classification against a frustum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrustumClass {
    Inside,
    Intersecting,
    Outside,
}

/// Six-plane frustum (left, right, bottom, top, near, far)
/// extracted from a view-projection matrix under the
/// Vulkan clip convention (x,y in \[-w,w\], z in \[0,w\]).
/// Interior is `n . p + d >= 0` for every plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frustum {
    pub planes: [Plane3D; 6],
}

impl Frustum {
    pub fn from_view_projection(m: &Mat4) -> Self {
        let (r0, r1, r2, r3) = (m.row(0), m.row(1), m.row(2), m.row(3));
        let plane = |a: Vec4, b: Vec4, sign: f32| Plane3D {
            normal: Vec3::new(a.x + sign * b.x, a.y + sign * b.y, a.z + sign * b.z),
            d: a.w + sign * b.w,
        };
        Self {
            planes: [
                plane(r3, r0, 1.0),
                plane(r3, r0, -1.0),
                plane(r3, r1, 1.0),
                plane(r3, r1, -1.0),
                Plane3D {
                    normal: Vec3::new(r2.x, r2.y, r2.z),
                    d: r2.w,
                },
                plane(r3, r2, -1.0),
            ],
        }
    }

    pub fn classify_aabb(self, aabb: &Aabb3d) -> FrustumClass {
        let mut intersecting = false;
        for plane in &self.planes {
            let n = plane.normal;
            let positive = Vec3::new(
                if n.x >= 0.0 { aabb.max.x } else { aabb.min.x },
                if n.y >= 0.0 { aabb.max.y } else { aabb.min.y },
                if n.z >= 0.0 { aabb.max.z } else { aabb.min.z },
            );
            if plane.signed_evaluation(positive) < 0.0 {
                return FrustumClass::Outside;
            }
            let negative = Vec3::new(
                if n.x >= 0.0 { aabb.min.x } else { aabb.max.x },
                if n.y >= 0.0 { aabb.min.y } else { aabb.max.y },
                if n.z >= 0.0 { aabb.min.z } else { aabb.max.z },
            );
            if plane.signed_evaluation(negative) < 0.0 {
                intersecting = true;
            }
        }
        if intersecting {
            FrustumClass::Intersecting
        } else {
            FrustumClass::Inside
        }
    }

    pub fn classify_sphere(self, sphere: &BoundingSphere) -> FrustumClass {
        let mut intersecting = false;
        for plane in &self.planes {
            let Some(dist) = plane.signed_distance(sphere.center) else {
                // Degenerate plane (singular projection):
                // stay conservative.
                intersecting = true;
                continue;
            };
            if dist < -sphere.radius {
                return FrustumClass::Outside;
            }
            if dist.abs() <= sphere.radius {
                intersecting = true;
            }
        }
        if intersecting {
            FrustumClass::Intersecting
        } else {
            FrustumClass::Inside
        }
    }
}

/// Slab ray-AABB interval `(tmin, tmax)` in ray-parameter
/// units (may start negative when the origin is inside;
/// `tmax < 0` means the box is behind the ray and yields
/// `None`). Parallel axes outside the slab miss.
pub fn ray_aabb_t(ray: &Ray3D, aabb: &Aabb3d) -> Option<(f32, f32)> {
    let mut tmin = f32::NEG_INFINITY;
    let mut tmax = f32::INFINITY;
    for axis in 0..3 {
        let (o, d, lo, hi) = (
            ray.origin.component(axis),
            ray.direction.component(axis),
            aabb.min.component(axis),
            aabb.max.component(axis),
        );
        if d == 0.0 {
            if o < lo || o > hi {
                return None;
            }
            continue;
        }
        let mut t1 = (lo - o) / d;
        let mut t2 = (hi - o) / d;
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        tmin = tmin.max(t1);
        tmax = tmax.min(t2);
        if tmax < tmin {
            return None;
        }
    }
    (tmax >= 0.0).then_some((tmin, tmax))
}

/// Smallest non-negative ray-sphere parameter (entry
/// point; 0 when the origin is inside). `None` on miss,
/// degenerate direction, or non-finite results. Tangency
/// (discriminant == 0) counts as a hit.
pub fn ray_sphere_t(ray: &Ray3D, sphere: &BoundingSphere) -> Option<f32> {
    let oc = ray.origin - sphere.center;
    let (a, b, c) = (
        f64::from(ray.direction.dot(ray.direction)),
        2.0 * f64::from(oc.dot(ray.direction)),
        f64::from(oc.dot(oc)) - f64::from(sphere.radius) * f64::from(sphere.radius),
    );
    if a == 0.0 || !a.is_finite() {
        return None;
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 || !disc.is_finite() {
        return None;
    }
    let root = disc.sqrt();
    let t0 = (-b - root) / (2.0 * a);
    let t1 = (-b + root) / (2.0 * a);
    let t = if t0 >= 0.0 {
        t0
    } else if t1 >= 0.0 {
        0.0
    } else {
        return None;
    };
    let t = t as f32;
    t.is_finite().then_some(t)
}

/// Two-sided Moller-Trumbore ray-triangle parameter.
/// Boundaries are inclusive (u, v in \[0,1\], u+v <= 1);
/// parallel rays and degenerate triangles return `None`.
/// Not watertight across shared edges (f32 predicates) —
/// documented, not claimed otherwise.
pub fn ray_triangle_t(ray: &Ray3D, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let pvec = ray.direction.cross(e2);
    let det = e1.dot(pvec);
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = ray.origin - a;
    let u = tvec.dot(pvec) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qvec = tvec.cross(e1);
    let v = ray.direction.dot(qvec) * inv_det;
    if !(v >= 0.0 && u + v <= 1.0) {
        return None;
    }
    let t = e2.dot(qvec) * inv_det;
    (t >= 0.0 && t.is_finite()).then_some(t)
}

/// Watertight ray-triangle intersection (KGA.3 §22):
/// the triangle is projected onto the plane perpendicular
/// to the ray's dominant axis (cyclic permutation,
/// orientation preserving); edge functions are evaluated
/// at the plane parameter `t_hit` (f64) via
/// `num_i = E_i0*V + U*E_i'`, whose signs classify
/// inclusion. A ray through a shared edge has `num_i == 0`
/// in exact arithmetic for both adjacent triangles and
/// counts as inside for both — coverage has no cracks
/// (double-hits are the caller's deterministic tie-break).
/// Residual ambiguity is bounded by f64 rounding of the
/// degree-3 sign products (~1e-13 relative on adversarial
/// inputs); the shared-edge fixture suite in the tests is
/// the demonstrated scope. Returns
/// `(t, [lambda_a, lambda_b, lambda_c])` (`t >= 0`
/// required); barycentric values and `t` are f64-derived
/// approximations (grazing rays amplify error). Zero
/// projected area (edge-on) or plane-parallel rays return
/// `None`.
pub fn ray_triangle_watertight(ray: &Ray3D, a: Vec3, b: Vec3, c: Vec3) -> Option<(f32, [f32; 3])> {
    use crate::core::vector::{Point, orient2d_sign};

    if !(ray.is_finite() && a.is_finite() && b.is_finite() && c.is_finite()) {
        return None;
    }
    let d = ray.direction;
    if d.length_squared() == 0.0 {
        return None;
    }
    // Cyclic projection dropping the dominant axis:
    // drop x -> (y,z); drop y -> (z,x); drop z -> (x,y).
    let drop = if d.x.abs() >= d.y.abs() && d.x.abs() >= d.z.abs() {
        0
    } else if d.y.abs() >= d.z.abs() {
        1
    } else {
        2
    };
    let proj = |p: Vec3| match drop {
        0 => Point::new(p.y, p.z),
        1 => Point::new(p.z, p.x),
        _ => Point::new(p.x, p.y),
    };
    let (pa, pb, pc) = (proj(a), proj(b), proj(c));
    let pp = proj(ray.origin);
    // Exact projected-area sign (inclusion consistency
    // anchor): zero means edge-on in projection.
    let total_sign = orient2d_sign(pa, pb, pc);
    if total_sign == 0 {
        return None;
    }
    let orient_f64 = |u: Point, v: Point, w: Point| -> f64 {
        (f64::from(v.x) - f64::from(u.x)) * (f64::from(w.y) - f64::from(u.y))
            - (f64::from(v.y) - f64::from(u.y)) * (f64::from(w.x) - f64::from(u.x))
    };
    let total = orient_f64(pa, pb, pc);
    if total == 0.0 || !total.is_finite() {
        return None;
    }
    // Plane parameter in f64: n = (B-A)x(C-A),
    // t_hit = U/V with U = (A-O).n, V = D.n.
    let (o, a3, b3, c3) = (
        (
            f64::from(ray.origin.x),
            f64::from(ray.origin.y),
            f64::from(ray.origin.z),
        ),
        (f64::from(a.x), f64::from(a.y), f64::from(a.z)),
        (f64::from(b.x), f64::from(b.y), f64::from(b.z)),
        (f64::from(c.x), f64::from(c.y), f64::from(c.z)),
    );
    let e1 = (b3.0 - a3.0, b3.1 - a3.1, b3.2 - a3.2);
    let e2 = (c3.0 - a3.0, c3.1 - a3.1, c3.2 - a3.2);
    let n = (
        e1.1 * e2.2 - e1.2 * e2.1,
        e1.2 * e2.0 - e1.0 * e2.2,
        e1.0 * e2.1 - e1.1 * e2.0,
    );
    let big_u = (a3.0 - o.0) * n.0 + (a3.1 - o.1) * n.1 + (a3.2 - o.2) * n.2;
    let big_v = f64::from(d.x) * n.0 + f64::from(d.y) * n.1 + f64::from(d.z) * n.2;
    if big_v == 0.0 || !big_v.is_finite() || !big_u.is_finite() {
        return None; // parallel to the triangle plane
    }
    let t_hit = big_u / big_v;
    if !t_hit.is_finite() || t_hit < 0.0 {
        return None;
    }
    let t32 = t_hit as f32;
    if !t32.is_finite() {
        return None;
    }
    // Edge functions at the hit: E_i(t) = E_i0 + t*E_i'.
    // Classification signs use num_i = E_i0*V + U*E_i'
    // (E_i(t_hit) = num_i / V): inside iff every num_i*V
    // is >= 0 (CCW projection) or <= 0 (CW). Exact zero
    // (ray through the edge in exact arithmetic) counts
    // as inside for both adjacent triangles: coverage is
    // watertight, double-hits resolve by caller tie-break.
    let d2 = proj(d);
    let edges = [(pb, pc), (pc, pa), (pa, pb)];
    let mut bary = [0f64; 3];
    for (i, &(j, k)) in edges.iter().enumerate() {
        let e0 = orient_f64(j, k, pp);
        let deriv = (f64::from(k.x) - f64::from(j.x)) * f64::from(d2.y)
            - (f64::from(k.y) - f64::from(j.y)) * f64::from(d2.x);
        let num = e0 * big_v + big_u * deriv;
        let signed = num * big_v;
        if !signed.is_finite() {
            return None;
        }
        let inside = if total_sign > 0 {
            signed >= 0.0
        } else {
            signed <= 0.0
        };
        if !inside {
            return None;
        }
        bary[i] = (e0 + t_hit * deriv) / total;
    }
    Some((t32, [bary[0] as f32, bary[1] as f32, bary[2] as f32]))
}

/// Exact sign of the 3D orientation determinant
/// `(b-a) . ((c-a) x (d-a))` (MAT-15 filtered predicate):
/// f64 evaluation with a conservative error bound
/// (`128 * eps * sum|terms|` over the six triple
/// products), falling back to exact expansion arithmetic
/// (Dekker two-products over exact f64 differences of the
/// f32 inputs). Exact for all finite f32 inputs whose
/// triple products stay representable in f64 (always,
/// for f32 inputs: max |term| < (2^129)^3 << f64 max).
/// Non-finite inputs yield 0.
pub fn orient3d_sign(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> i8 {
    if !(a.is_finite() && b.is_finite() && c.is_finite() && d.is_finite()) {
        return 0;
    }
    let (ax, ay, az) = (f64::from(a.x), f64::from(a.y), f64::from(a.z));
    let (x1, y1, z1) = (
        f64::from(b.x) - ax,
        f64::from(b.y) - ay,
        f64::from(b.z) - az,
    );
    let (x2, y2, z2) = (
        f64::from(c.x) - ax,
        f64::from(c.y) - ay,
        f64::from(c.z) - az,
    );
    let (x3, y3, z3) = (
        f64::from(d.x) - ax,
        f64::from(d.y) - ay,
        f64::from(d.z) - az,
    );
    let terms = [
        x1 * (y2 * z3 - z2 * y3),
        y1 * (z2 * x3 - x2 * z3),
        z1 * (x2 * y3 - y2 * x3),
    ];
    let det = terms[0] + terms[1] + terms[2];
    let scale: f64 = terms.iter().map(|t| t.abs()).sum();
    let eps = f64::EPSILON * 0.5;
    let bound = 128.0 * eps * scale;
    if det > bound {
        return 1;
    }
    if det < -bound {
        return -1;
    }
    orient3d_exact(ax, ay, az, b, c, d)
}

fn two_sum3(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let bb = s - a;
    let e = (a - (s - bb)) + (b - bb);
    (s, e)
}

fn two_product3(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    let splitter = 134217729.0f64;
    let ca = splitter * a;
    let ahi = ca - (ca - a);
    let alo = a - ahi;
    let cb = splitter * b;
    let bhi = cb - (cb - b);
    let blo = b - bhi;
    let e = ((ahi * bhi - p) + ahi * blo + alo * bhi) + alo * blo;
    (p, e)
}

fn grow_expansion3(expansion: &mut Vec<f64>, b: f64) {
    let mut q = b;
    for slot in expansion.iter_mut() {
        let (s, e) = two_sum3(*slot, q);
        *slot = e;
        q = s;
    }
    expansion.push(q);
}

fn add_triple_product(
    expansion: &mut Vec<f64>,
    x: (f64, f64),
    y: (f64, f64),
    z: (f64, f64),
    sign: f64,
) {
    // (x0+x1)(y0+y1)(z0+z1): eight sub-products, each split
    // into an exact (product, error) pair then grown twice.
    for &xf in &[x.0, x.1] {
        for &yf in &[y.0, y.1] {
            for &zf in &[z.0, z.1] {
                let (p1, e1) = two_product3(xf, yf);
                let (p2, e2) = two_product3(p1, zf);
                let (p3, e3) = two_product3(e1, zf);
                grow_expansion3(expansion, sign * e3);
                grow_expansion3(expansion, sign * p3);
                grow_expansion3(expansion, sign * e2);
                grow_expansion3(expansion, sign * p2);
            }
        }
    }
}

fn orient3d_exact(ax: f64, ay: f64, az: f64, b: Vec3, c: Vec3, d: Vec3) -> i8 {
    let dx1 = two_sum3(f64::from(b.x), -ax);
    let dy1 = two_sum3(f64::from(b.y), -ay);
    let dz1 = two_sum3(f64::from(b.z), -az);
    let dx2 = two_sum3(f64::from(c.x), -ax);
    let dy2 = two_sum3(f64::from(c.y), -ay);
    let dz2 = two_sum3(f64::from(c.z), -az);
    let dx3 = two_sum3(f64::from(d.x), -ax);
    let dy3 = two_sum3(f64::from(d.y), -ay);
    let dz3 = two_sum3(f64::from(d.z), -az);
    let mut expansion: Vec<f64> = Vec::with_capacity(32);
    add_triple_product(&mut expansion, dx1, dy2, dz3, 1.0);
    add_triple_product(&mut expansion, dx1, dz2, dy3, -1.0);
    add_triple_product(&mut expansion, dy1, dz2, dx3, 1.0);
    add_triple_product(&mut expansion, dy1, dx2, dz3, -1.0);
    add_triple_product(&mut expansion, dz1, dx2, dy3, 1.0);
    add_triple_product(&mut expansion, dz1, dy2, dx3, -1.0);
    for &x in expansion.iter().rev() {
        if x > 0.0 {
            return 1;
        }
        if x < 0.0 {
            return -1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    fn approx3(a: Vec3, b: Vec3, tol: f32) -> bool {
        approx(a.x, b.x, tol) && approx(a.y, b.y, tol) && approx(a.z, b.z, tol)
    }

    #[test]
    fn trs_decompose_roundtrips_and_lerps_rigidly() {
        let q = Quat::from_axis_angle(Vec3::UNIT_Y, 0.8).unwrap();
        let affine = Affine3D::from_translation(Vec3::new(1.0, -2.0, 3.0))
            .compose(Affine3D::from_rotation_quat(q))
            .compose(Affine3D::from_scale(Vec3::new(2.0, 0.5, 3.0)));
        let trs = affine.decompose_trs().expect("TRS-built decomposes");
        assert!(
            approx3(trs.scale, Vec3::new(2.0, 0.5, 3.0), 1e-4),
            "{trs:?}"
        );
        assert!(approx3(trs.translation, Vec3::new(1.0, -2.0, 3.0), 1e-5));
        let back = trs.recompose();
        for i in 0..3 {
            assert!(approx3(back.linear.col(i), affine.linear.col(i), 1e-4));
        }
        assert!(approx3(back.translation, affine.translation, 1e-5));

        // Mirror rides on scale.x; projective Mat4 refuses.
        let mirrored = Affine3D::from_scale(Vec3::new(-1.0, 2.0, 1.0))
            .decompose_trs()
            .unwrap();
        assert!(mirrored.scale.x < 0.0 && approx(mirrored.scale.y, 2.0, 1e-5));
        assert!(
            perspective_rh(1.0, 1.5, 0.1, 100.0)
                .unwrap()
                .decompose_trs()
                .is_none()
        );
        let mat4_trs = affine
            .to_mat4()
            .decompose_trs()
            .expect("affine Mat4 decomposes");
        assert!(approx3(mat4_trs.scale, Vec3::new(2.0, 0.5, 3.0), 1e-4));

        // Rigid lerp: rotation slerp keeps unit scale axes.
        let a = Affine3D::IDENTITY;
        let b = Affine3D::from_rotation_quat(
            Quat::from_axis_angle(Vec3::UNIT_Z, core::f32::consts::FRAC_PI_2).unwrap(),
        );
        let d = a.lerp(b, 0.5).decompose_trs().unwrap();
        assert!(
            approx(d.scale.x, 1.0, 1e-4)
                && approx(d.scale.y, 1.0, 1e-4)
                && approx(d.scale.z, 1.0, 1e-4),
            "{:?}",
            d.scale
        );
        let rotated = d.rotation.rotate_vector(Vec3::UNIT_X);
        assert!(approx(rotated.length(), 1.0, 1e-4));
        assert!(rotated.x > 0.7 && rotated.y > 0.7, "{rotated:?}");
    }

    #[test]
    fn type_sizes_are_compact() {
        assert_eq!(size_of::<Vec3>(), 12);
        assert_eq!(align_of::<Vec3>(), 4);
        assert_eq!(size_of::<Vec4>(), 16);
        assert_eq!(size_of::<Mat3>(), 36);
        assert_eq!(size_of::<Mat4>(), 64);
        assert_eq!(size_of::<Quat>(), 16);
        assert_eq!(size_of::<Affine3D>(), 48);
        assert_eq!(size_of::<Ray3D>(), 24);
        assert_eq!(size_of::<Plane3D>(), 16);
        assert_eq!(size_of::<Aabb3d>(), 24);
        assert_eq!(size_of::<BoundingSphere>(), 16);
        assert_eq!(size_of::<Frustum>(), 96);
    }

    #[test]
    fn vec3_algebra_and_stability() {
        let a = Vec3::new(1.0, 2.0, 3.0);
        let b = Vec3::new(-2.0, 1.0, 0.5);
        assert!(approx(a.cross(b).dot(a), 0.0, 1e-5));
        assert!(approx(a.cross(b).dot(b), 0.0, 1e-5));
        assert!(approx3(a.cross(b), -b.cross(a), 1e-6));
        assert!(approx(a.length(), (14.0f32).sqrt(), 1e-5));
        // Extreme magnitudes stay finite where representable.
        let big = Vec3::new(1e30, 1e30, 0.0).normalized().unwrap();
        assert!(big.is_finite());
        assert!(approx(big.length(), 1.0, 1e-6));
        assert!(Vec3::ZERO.normalized().is_none());
        assert!(Vec3::new(f32::NAN, 0.0, 0.0).normalized().is_none());
        assert!(approx3(a.lerp(b, 0.0), a, 0.0));
        assert!(approx3(a.lerp(b, 1.0), b, 1e-6));
        assert_eq!(a.min(b), Vec3::new(-2.0, 1.0, 0.5));
        assert_eq!(a.max(b), Vec3::new(1.0, 2.0, 3.0));
    }

    #[test]
    fn vec4_homogeneous_semantics() {
        let t = Mat4::from_translation(Vec3::new(10.0, 20.0, 30.0));
        let p = t.transform_point(Vec3::new(1.0, 2.0, 3.0)).unwrap();
        assert!(approx3(p, Vec3::new(11.0, 22.0, 33.0), 1e-6));
        let d = t.transform_direction(Vec3::new(1.0, 2.0, 3.0));
        assert!(
            approx3(d, Vec3::new(1.0, 2.0, 3.0), 1e-6),
            "direction translation-invariant"
        );
        assert!(Vec4::new(1.0, 2.0, 3.0, 0.0).perspective_divide().is_none());
        assert_eq!(
            Vec4::new(2.0, 4.0, 6.0, 2.0).perspective_divide(),
            Some(Vec3::new(1.0, 2.0, 3.0))
        );
    }

    fn mat4_residual_ok(m: &Mat4, tol: f64) -> bool {
        let Some(inv) = m.inverse() else { return false };
        let prod = *m * inv;
        let prod2 = inv * *m;
        let frob = |m: &Mat4| -> f64 {
            (0..4)
                .fold(0.0, |acc, c| {
                    let col = m.col(c);
                    acc + f64::from(col.x) * f64::from(col.x)
                        + f64::from(col.y) * f64::from(col.y)
                        + f64::from(col.z) * f64::from(col.z)
                        + f64::from(col.w) * f64::from(col.w)
                })
                .sqrt()
        };
        let bound = tol * frob(m) * frob(&inv);
        for (p, i, j) in [
            (prod, 0, 0),
            (prod, 1, 1),
            (prod, 2, 2),
            (prod, 3, 3),
            (prod2, 0, 0),
            (prod2, 3, 3),
        ] {
            let expect = if i == j { 1.0 } else { 0.0 };
            if (f64::from(p.col(i).component(j)) - expect).abs() > bound {
                return false;
            }
        }
        true
    }

    #[test]
    fn mat4_inverse_residuals_both_orders() {
        let shear = Mat4::from_rows([
            Vec4::new(1.0, 2.5, 0.0, 3.0),
            Vec4::new(0.0, 1.0, -1.5, -2.0),
            Vec4::new(0.0, 0.0, 2.0, 0.5),
            Vec4::new(0.0, 0.0, 0.0, 1.0),
        ]);
        for m in [
            Mat4::IDENTITY,
            Mat4::from_translation(Vec3::new(5.0, -3.0, 7.0)),
            Mat4::from_scale(Vec3::new(4.0, 1.0, 0.5)),
            Mat4::from_scale(Vec3::new(-2.0, 3.0, 1.0)),
            shear,
            Mat4::from_quat(Quat::from_axis_angle(Vec3::new(1.0, 2.0, 3.0), 0.7).unwrap()),
            perspective_rh(1.1, 1.6, 0.1, 100.0).unwrap(),
        ] {
            assert!(mat4_residual_ok(&m, 1e-5), "residual for {m:?}");
            assert!(mat4_residual_ok(&m, 1e-5));
        }
        // Ill-conditioned but representable: scale-aware bound.
        let ill = Mat4::from_scale(Vec3::new(1.0, 1e-12, 1.0));
        assert!(mat4_residual_ok(&ill, 1e-3));
        // Exactly singular -> None (zero pivot), never garbage.
        assert!(
            Mat4::from_scale(Vec3::new(0.0, 1.0, 1.0))
                .inverse()
                .is_none()
        );
        assert!(
            Mat4::from_scale(Vec3::new(1e30, 1e30, 1e30))
                .inverse()
                .is_some()
        );
    }

    #[test]
    fn mat3_inverse_residuals_nonsymmetric() {
        // Non-symmetric/shear matrices expose adjugate
        // transposition errors that diagonal tests cannot.
        for m in [
            Mat3::from_rows([
                Vec3::new(0.0, -2.0, 0.5),
                Vec3::new(2.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 3.0),
            ]),
            Mat3::from_rows([
                Vec3::new(1.0, 2.5, 0.0),
                Vec3::new(0.3, 1.0, -1.5),
                Vec3::new(0.0, 0.2, 2.0),
            ]),
        ] {
            let inv = m.inverse().unwrap();
            for prod in [m * inv, inv * m] {
                for c in 0..3 {
                    for r in 0..3 {
                        let expect = if c == r { 1.0 } else { 0.0 };
                        let got = prod.col(c).component(r);
                        assert!(
                            (got - expect).abs() <= 1e-4,
                            "residual {got} vs {expect} for {m:?}"
                        );
                    }
                }
            }
            // Determinant reciprocal consistency.
            assert!(approx(
                m.determinant() * inv.determinant(),
                1.0,
                1e-3 * m.determinant().abs().max(1.0)
            ));
        }
    }

    #[test]
    fn mat3_determinant_and_inverse() {
        let m = Mat3::from_diagonal(Vec3::new(2.0, 3.0, 4.0));
        assert!(approx(m.determinant(), 24.0, 1e-4));
        let inv = m.inverse().unwrap();
        assert!(approx3(inv * Vec3::UNIT_X, Vec3::new(0.5, 0.0, 0.0), 1e-6));
        assert!(Mat3::from_diagonal(Vec3::ZERO).inverse().is_none());
        let id = Mat3::IDENTITY * m;
        assert_eq!(id, m);
        let t = m.transpose();
        assert_eq!(t, m, "diagonal is symmetric");
    }

    #[test]
    fn quaternion_rotation_and_algebra() {
        let z90 = Quat::from_axis_angle(Vec3::UNIT_Z, std::f32::consts::FRAC_PI_2).unwrap();
        assert!(approx3(z90.rotate_vector(Vec3::UNIT_X), Vec3::UNIT_Y, 1e-6));
        assert!(Quat::from_axis_angle(Vec3::ZERO, 1.0).is_none());
        assert!(Quat::from_axis_angle(Vec3::UNIT_X, f32::NAN).is_none());
        // Composition matches sequential rotation.
        let a = Quat::from_axis_angle(Vec3::new(1.0, 2.0, 3.0), 0.7).unwrap();
        let b = Quat::from_axis_angle(Vec3::new(-2.0, 1.0, 0.5), -1.1).unwrap();
        let v = Vec3::new(0.3, -1.2, 2.0);
        let composed = (a * b).rotate_vector(v);
        let sequential = a.rotate_vector(b.rotate_vector(v));
        assert!(approx3(composed, sequential, 1e-5));
        // Matrix conversion agrees with rotation.
        let via_mat = a.to_mat3() * v;
        assert!(approx3(via_mat, a.rotate_vector(v), 1e-5));
        // Roundtrip to_mat3 -> quat keeps the rotation (|dot| ~ 1).
        let back = Quat::from_mat3(&a.to_mat3()).unwrap();
        assert!((a.normalized().unwrap().dot(back).abs() - 1.0).abs() < 1e-5);
        // Unit inverse == conjugate.
        let inv = a.inverse().unwrap();
        assert!(approx3(vec3_from(inv), vec3_from(a.conjugate()), 1e-6));
        fn vec3_from(q: Quat) -> Vec3 {
            Vec3::new(q.x, q.y, q.z)
        }
        assert!(approx(inv.w, a.normalized().unwrap().w, 1e-6));
        // Length preservation.
        assert!(approx(a.rotate_vector(v).length(), v.length(), 1e-5));
    }

    #[test]
    fn quaternion_interpolation_shortest_paths() {
        let a = Quat::IDENTITY;
        // 2.0 rad (< pi, unambiguous shortest arc); the
        // exactly-pi case has two equal arcs (sign of the
        // f32 cos(pi/2) decides) and only its endpoint is
        // asserted below via the flipped-loop.
        let b = Quat::from_axis_angle(Vec3::UNIT_Y, 2.0).unwrap();
        let mid = a.slerp(b, 0.5);
        let expect = Quat::from_axis_angle(Vec3::UNIT_Y, 1.0).unwrap();
        assert!(
            approx3(
                mid.rotate_vector(Vec3::UNIT_X),
                expect.rotate_vector(Vec3::UNIT_X),
                1e-5
            ),
            "mid={mid:?} got={:?} expect={:?}",
            mid.rotate_vector(Vec3::UNIT_X),
            expect.rotate_vector(Vec3::UNIT_X)
        );
        // q and -q are the same rotation: slerp stays put.
        let flipped = -a;
        for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let s = a.slerp(flipped, t);
            assert!(
                approx3(s.rotate_vector(Vec3::UNIT_Z), Vec3::UNIT_Z, 1e-5),
                "t={t}"
            );
            let n = a.nlerp(flipped, t);
            assert!(
                approx3(n.rotate_vector(Vec3::UNIT_Z), Vec3::UNIT_Z, 1e-5),
                "nlerp t={t}"
            );
        }
        // Endpoints preserved exactly (normalized inputs).
        assert_eq!(a.slerp(b, 0.0), a);
        assert_eq!(a.slerp(b, 1.0), b.normalized().unwrap());
        let antipode = Quat::from_axis_angle(Vec3::UNIT_Y, std::f32::consts::PI).unwrap();
        // Endpoint is the flipped representative (q == -q as
        // rotations): assert equivalence, not component equality.
        let end = a.slerp(antipode, 1.0);
        assert!(
            (end.dot(antipode.normalized().unwrap()).abs() - 1.0).abs() < 1e-6,
            "antipode endpoint equivalence: {end:?}"
        );
    }

    #[test]
    fn affine_point_direction_normal_contracts() {
        let t = Affine3D::from_linear_translation(
            Mat3::from_diagonal(Vec3::new(4.0, 1.0, 2.0)),
            Vec3::new(10.0, 20.0, 30.0),
        );
        assert!(approx3(
            t.apply_point(Vec3::UNIT_X),
            Vec3::new(14.0, 20.0, 30.0),
            1e-6
        ));
        assert!(approx3(
            t.apply_direction(Vec3::UNIT_X),
            Vec3::new(4.0, 0.0, 0.0),
            1e-6
        ));
        // Normal orthogonality under anisotropic scale:
        // n=(1,1,0)/sqrt2, tangent t=(1,-1,0)/sqrt2 stay orthogonal.
        let n = Vec3::new(1.0, 1.0, 0.0).normalized().unwrap();
        let tan = Vec3::new(1.0, -1.0, 0.0).normalized().unwrap();
        let n2 = t.apply_normal(n).unwrap();
        let t2 = t.apply_direction(tan);
        assert!(
            approx(n2.dot(t2), 0.0, 1e-5),
            "normal/tangent orthogonality"
        );
        assert!(approx(n2.length(), 1.0, 1e-6));
        // Singular linear part -> no normal.
        let singular = Affine3D::from_scale(Vec3::new(0.0, 1.0, 1.0));
        assert!(singular.apply_normal(Vec3::UNIT_X).is_none());
        // Inverse roundtrip.
        let inv = t.inverse().unwrap();
        let p = Vec3::new(3.0, -2.0, 5.0);
        assert!(approx3(inv.apply_point(t.apply_point(p)), p, 1e-5));
        // Shear cannot be represented by TRS: affine keeps it.
        let shear = Affine3D {
            linear: Mat3::from_rows([
                Vec3::new(1.0, 2.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
            ]),
            translation: Vec3::ZERO,
        };
        assert!(approx3(
            shear.apply_point(Vec3::UNIT_Y),
            Vec3::new(2.0, 1.0, 0.0),
            1e-6
        ));
    }

    #[test]
    fn projection_and_view_contracts() {
        let p = perspective_rh(std::f32::consts::FRAC_PI_2, 1.0, 1.0, 11.0).unwrap();
        assert!(approx(
            p.transform_point(Vec3::new(0.0, 0.0, -1.0)).unwrap().z,
            0.0,
            1e-6
        ));
        assert!(approx(
            p.transform_point(Vec3::new(0.0, 0.0, -11.0)).unwrap().z,
            1.0,
            1e-5
        ));
        // 45deg half-angle at near distance: x=1 -> NDC x=1.
        assert!(approx(
            p.transform_point(Vec3::new(1.0, 0.0, -1.0)).unwrap().x,
            1.0,
            1e-5
        ));
        assert!(perspective_rh(0.0, 1.0, 1.0, 10.0).is_none());
        assert!(perspective_rh(1.0, 1.0, 10.0, 1.0).is_none());
        assert!(perspective_rh(1.0, -1.0, 1.0, 10.0).is_none());

        let o = orthographic_rh(-2.0, 2.0, -1.0, 1.0, 1.0, 11.0).unwrap();
        assert!(approx3(
            o.transform_point(Vec3::new(-2.0, -1.0, -1.0)).unwrap(),
            Vec3::new(-1.0, -1.0, 0.0),
            1e-6
        ));
        assert!(approx3(
            o.transform_point(Vec3::new(2.0, 1.0, -11.0)).unwrap(),
            Vec3::new(1.0, 1.0, 1.0),
            1e-5
        ));
        assert!(orthographic_rh(1.0, 1.0, -1.0, 1.0, 1.0, 10.0).is_none());

        let view = look_at_rh(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::UNIT_Y).unwrap();
        assert!(approx3(
            view.transform_point(Vec3::new(0.0, 0.0, 5.0)).unwrap(),
            Vec3::ZERO,
            1e-6
        ));
        assert!(approx3(
            view.transform_point(Vec3::ZERO).unwrap(),
            Vec3::new(0.0, 0.0, -5.0),
            1e-6
        ));
        assert!(look_at_rh(Vec3::ZERO, Vec3::ZERO, Vec3::UNIT_Y).is_none());
        // Parallel up: deterministic fallback basis, still Some.
        let fallen = look_at_rh(Vec3::new(0.0, 5.0, 0.0), Vec3::ZERO, Vec3::UNIT_Y).unwrap();
        assert!(approx3(
            fallen.transform_point(Vec3::ZERO).unwrap(),
            Vec3::new(0.0, 0.0, -5.0),
            1e-5
        ));

        // Project/unproject roundtrips.
        let vp = p * view;
        for point in [
            Vec3::new(0.5, -0.25, 0.0),
            Vec3::new(-2.0, 1.0, -3.0),
            Vec3::new(0.1, 0.2, -8.0),
        ] {
            let ndc = project_point(&vp, point).unwrap();
            let back = unproject_point(&vp, ndc).unwrap();
            assert!(
                back.distance_to(point) <= 1e-3 * (1.0 + point.length()),
                "roundtrip {point:?} -> {ndc:?} -> {back:?}"
            );
        }
    }

    #[test]
    fn ray_plane_aabb_sphere_triangle_intersections() {
        let ray = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let plane = Plane3D::from_normal_point(Vec3::UNIT_Z, Vec3::ZERO);
        assert!(approx(ray_plane_t(&ray, &plane).unwrap(), 5.0, 1e-6));
        assert!(
            ray_plane_t(&Ray3D::new(Vec3::ZERO, Vec3::UNIT_X), &plane).is_none(),
            "parallel"
        );
        assert!(
            ray_plane_t(
                &Ray3D::new(Vec3::ZERO, Vec3::UNIT_X),
                &Plane3D::from_normal_point(Vec3::UNIT_Y, Vec3::ZERO)
            )
            .is_none(),
            "coplanar -> None"
        );

        let aabb =
            Aabb3d::from_min_max(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)).unwrap();
        let hit = ray_aabb_t(&ray, &aabb).unwrap();
        assert!(approx(hit.0, 4.0, 1e-6) && approx(hit.1, 6.0, 1e-6));
        let inside = ray_aabb_t(&Ray3D::new(Vec3::ZERO, Vec3::UNIT_X), &aabb).unwrap();
        assert!(inside.0 < 0.0 && approx(inside.1, 1.0, 1e-6));
        assert!(ray_aabb_t(&Ray3D::new(Vec3::new(5.0, 0.0, 0.0), Vec3::UNIT_Y), &aabb).is_none());

        let sphere = BoundingSphere {
            center: Vec3::ZERO,
            radius: 2.0,
        };
        assert!(approx(ray_sphere_t(&ray, &sphere).unwrap(), 3.0, 1e-6));
        assert_eq!(
            ray_sphere_t(&Ray3D::new(Vec3::ZERO, Vec3::UNIT_X), &sphere),
            Some(0.0)
        );
        let tangent = Ray3D::new(Vec3::new(-5.0, 2.0, 0.0), Vec3::UNIT_X);
        assert!(approx(ray_sphere_t(&tangent, &sphere).unwrap(), 5.0, 1e-5));

        let (a, b, c) = (
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        );
        let tri_ray = Ray3D::new(Vec3::new(0.25, 0.25, 3.0), Vec3::new(0.0, 0.0, -1.0));
        assert!(approx(
            ray_triangle_t(&tri_ray, a, b, c).unwrap(),
            3.0,
            1e-6
        ));
        let edge_ray = Ray3D::new(Vec3::new(0.0, 0.5, 3.0), Vec3::new(0.0, 0.0, -1.0));
        assert!(
            ray_triangle_t(&edge_ray, a, b, c).is_some(),
            "boundary inclusive"
        );
        let behind = Ray3D::new(Vec3::new(0.25, 0.25, -3.0), Vec3::new(0.0, 0.0, -1.0));
        assert!(ray_triangle_t(&behind, a, b, c).is_none());
        assert!(
            ray_triangle_t(&tri_ray, a, a, c).is_none(),
            "degenerate triangle"
        );

        // Plane from three points: unit normal, classification.
        let pl = Plane3D::from_points(Vec3::ZERO, Vec3::UNIT_X, Vec3::UNIT_Y).unwrap();
        assert!(approx(pl.normal.length(), 1.0, 1e-6));
        let signed = pl.signed_distance(Vec3::new(0.0, 0.0, 2.0)).unwrap();
        assert!(approx(signed, 2.0, 1e-6));
        assert!(Plane3D::from_points(Vec3::ZERO, Vec3::UNIT_X, Vec3::UNIT_X * 2.0).is_none());
    }

    #[test]
    fn transformed_bounds_survive_cancellation() {
        // KGA.4 §19: large translation + rotation, where
        // f32 accumulation error (~magnitude x eps) dwarfs
        // one ULP of the small result. Reference corners in
        // f64 (independent computation) must be contained.
        let aabb =
            Aabb3d::from_min_max(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)).unwrap();
        let rot = Quat::from_axis_angle(Vec3::new(1.0, 2.0, 3.0), 0.9).unwrap();
        let t = Affine3D {
            linear: rot.to_mat3(),
            translation: Vec3::new(1.0e6, -2.0e6, 3.0e5),
        };
        let grown = aabb.transform_affine(&t);
        // Independent f64 reference corners.
        let m = t.linear;
        let tr = t.translation;
        for &x in &[aabb.min.x, aabb.max.x] {
            for &y in &[aabb.min.y, aabb.max.y] {
                for &z in &[aabb.min.z, aabb.max.z] {
                    let expect = Vec3::new(
                        (f64::from(m.cols[0].x) * f64::from(x)
                            + f64::from(m.cols[1].x) * f64::from(y)
                            + f64::from(m.cols[2].x) * f64::from(z)
                            + f64::from(tr.x)) as f32,
                        (f64::from(m.cols[0].y) * f64::from(x)
                            + f64::from(m.cols[1].y) * f64::from(y)
                            + f64::from(m.cols[2].y) * f64::from(z)
                            + f64::from(tr.y)) as f32,
                        (f64::from(m.cols[0].z) * f64::from(x)
                            + f64::from(m.cols[1].z) * f64::from(y)
                            + f64::from(m.cols[2].z) * f64::from(z)
                            + f64::from(tr.z)) as f32,
                    );
                    assert!(
                        grown.contains_point(expect),
                        "corner {expect:?} outside grown {grown:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn bounds_sphere_and_frustum_are_conservative() {
        let aabb =
            Aabb3d::from_min_max(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)).unwrap();
        assert!(Aabb3d::from_min_max(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 1.0)).is_none());
        let t = Affine3D {
            linear: Mat3::from_rows([
                Vec3::new(0.0, -2.0, 0.0),
                Vec3::new(2.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 0.5),
            ]),
            translation: Vec3::new(5.0, 0.0, 0.0),
        };
        let grown = aabb.transform_affine(&t);
        for &x in &[aabb.min.x, aabb.max.x] {
            for &y in &[aabb.min.y, aabb.max.y] {
                for &z in &[aabb.min.z, aabb.max.z] {
                    assert!(grown.contains_point(t.apply_point(Vec3::new(x, y, z))));
                }
            }
        }
        assert!(
            aabb.intersection(
                Aabb3d::from_min_max(Vec3::new(2.0, 0.0, 0.0), Vec3::new(3.0, 1.0, 1.0)).unwrap()
            )
            .is_none()
        );
        assert!(aabb.union(aabb).contains_aabb(aabb));

        let sphere = BoundingSphere::from_aabb(&aabb);
        assert!(approx(sphere.radius, 3.0f32.sqrt(), 1e-6));
        let grown_sphere = sphere.transform_affine(&t);
        // Transformed sphere surface points stay inside the
        // Frobenius-grown sphere (conservative bound).
        for dir in [
            Vec3::UNIT_X,
            Vec3::UNIT_Y,
            Vec3::UNIT_Z,
            Vec3::new(1.0, 1.0, 1.0).normalized().unwrap(),
        ] {
            let p = sphere.center + dir * sphere.radius;
            assert!(grown_sphere.contains_point(t.apply_point(p)), "dir {dir:?}");
        }

        let view = look_at_rh(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::UNIT_Y).unwrap();
        let proj = perspective_rh(1.2, 1.5, 0.1, 100.0).unwrap();
        let frustum = Frustum::from_view_projection(&(proj * view));
        let inside_box =
            Aabb3d::from_min_max(Vec3::new(-0.5, -0.5, -0.5), Vec3::new(0.5, 0.5, 0.5)).unwrap();
        assert_eq!(frustum.classify_aabb(&inside_box), FrustumClass::Inside);
        let behind_box =
            Aabb3d::from_min_max(Vec3::new(-0.5, -0.5, 8.0), Vec3::new(0.5, 0.5, 9.0)).unwrap();
        assert_eq!(frustum.classify_aabb(&behind_box), FrustumClass::Outside);
        let huge_box =
            Aabb3d::from_min_max(Vec3::new(-50.0, -50.0, -50.0), Vec3::new(50.0, 50.0, 50.0))
                .unwrap();
        assert_eq!(frustum.classify_aabb(&huge_box), FrustumClass::Intersecting);
        assert_eq!(
            frustum.classify_sphere(&BoundingSphere {
                center: Vec3::ZERO,
                radius: 0.4
            }),
            FrustumClass::Inside
        );
    }

    #[test]
    fn orient3d_sign_matches_exact_integer_reference() {
        fn exact(
            a: (i128, i128, i128),
            b: (i128, i128, i128),
            c: (i128, i128, i128),
            d: (i128, i128, i128),
        ) -> i8 {
            let (x1, y1, z1) = (b.0 - a.0, b.1 - a.1, b.2 - a.2);
            let (x2, y2, z2) = (c.0 - a.0, c.1 - a.1, c.2 - a.2);
            let (x3, y3, z3) = (d.0 - a.0, d.1 - a.1, d.2 - a.2);
            (x1 * (y2 * z3 - z2 * y3) + y1 * (z2 * x3 - x2 * z3) + z1 * (x2 * y3 - y2 * x3))
                .signum() as i8
        }
        let pt = |p: (i128, i128, i128)| Vec3::new(p.0 as f32, p.1 as f32, p.2 as f32);
        let mut state = 0x2545F4914F6CDD1Du64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) % 2001) as i128 - 1000
        };
        for _ in 0..20_000 {
            let (a, b, c, d) = (
                (next(), next(), next()),
                (next(), next(), next()),
                (next(), next(), next()),
                (next(), next(), next()),
            );
            assert_eq!(
                orient3d_sign(pt(a), pt(b), pt(c), pt(d)),
                exact(a, b, c, d),
                "a={a:?} b={b:?} c={c:?} d={d:?}"
            );
        }
        // Coplanar exact zero and near-coplanar perturbations.
        let o = (0i128, 0i128, 0i128);
        let b = (1_000_000i128, 0, 0);
        let c = (0, 1_000_000, 0);
        for dz in [-1i128, 0, 1] {
            let d = (500_000, 500_000, dz);
            assert_eq!(
                orient3d_sign(pt(o), pt(b), pt(c), pt(d)),
                exact(o, b, c, d),
                "dz={dz}"
            );
        }
    }

    #[test]
    fn watertight_shared_edge_has_no_cracks() {
        // Unit quad split along the diagonal (0,0)-(1,1).
        let o = Vec3::ZERO;
        let x = Vec3::UNIT_X;
        let y = Vec3::UNIT_Y;
        let xy = Vec3::new(1.0, 1.0, 0.0);
        let tris = [(o, x, xy), (o, xy, y)];
        let mut mt_cracks = 0usize;
        let mut mt_double = 0usize;
        for i in 0..=64u32 {
            let s = i as f32 / 64.0; // dyadic: exactly on the edge in f32
            let ray = Ray3D::new(Vec3::new(s, s, 3.0), Vec3::new(0.0, 0.0, -1.0));
            let wt_hits = tris
                .iter()
                .filter(|&&(a, b, c)| ray_triangle_watertight(&ray, a, b, c).is_some())
                .count();
            assert!(wt_hits >= 1, "watertight crack at s={s}");
            let mt_hits = tris
                .iter()
                .filter(|&&(a, b, c)| ray_triangle_t(&ray, a, b, c).is_some())
                .count();
            if mt_hits == 0 {
                mt_cracks += 1;
            }
            if mt_hits == 2 {
                mt_double += 1;
            }
        }
        // Recorded evidence: the f32 MT path's shared-edge
        // behavior on this fixture (informational; the
        // watertight path above is the contract).
        eprintln!("shared-edge fixture: MT cracks={mt_cracks}/65 doubles={mt_double}/65");
        // Slanted rays through the shared edge (2D motion):
        // watertight must still cover every sample.
        let slanted = Vec3::new(0.31, -0.17, -1.0);
        // Interior edge points only (1..64): at the quad
        // corners the f32 origin construction itself shifts
        // the crossing by ~1e-7 off the corner, so the
        // honest watertight claim is over the edge interior
        // (partition consistency), not the vertices.
        for i in 1..64u32 {
            let s = i as f32 / 64.0;
            // Aim the slanted ray at the edge point (s, s):
            // origin = edge_point - 3*dir (dir unnormalized,
            // crossing at t=3 in real arithmetic).
            let origin = Vec3::new(s, s, 0.0) - slanted * 3.0;
            let ray = Ray3D::new(origin, slanted);
            let hits = tris
                .iter()
                .filter(|&&(a, b, c)| ray_triangle_watertight(&ray, a, b, c).is_some())
                .count();
            assert!(hits >= 1, "slanted watertight crack at s={s}");
        }
        // Reconstruction contract for interior hits.
        for &(a, b, c) in &tris {
            let ray = Ray3D::new(Vec3::new(0.3, 0.2, 3.0), Vec3::new(-0.05, 0.02, -1.0));
            if let Some((t, bary)) = ray_triangle_watertight(&ray, a, b, c) {
                let expect = a * bary[0] + b * bary[1] + c * bary[2];
                let got = ray.point_at(t);
                assert!(
                    got.distance_to(expect) <= 1e-4 * (1.0 + expect.length()),
                    "reconstruction {got:?} vs {expect:?}"
                );
                assert!(approx(bary[0] + bary[1] + bary[2], 1.0, 1e-4));
            }
        }
        // Edge-on ray (direction in the triangle plane).
        let flat = Ray3D::new(Vec3::new(0.5, 0.5, 0.0), Vec3::new(1.0, 0.0, 0.0));
        assert!(ray_triangle_watertight(&flat, o, x, xy).is_none());
        // Behind the ray origin.
        let behind = Ray3D::new(Vec3::new(0.25, 0.25, -3.0), Vec3::new(0.0, 0.0, -1.0));
        assert!(ray_triangle_watertight(&behind, o, x, xy).is_none());
    }

    #[test]
    fn ray_transform_preserves_parameter() {
        let t = Affine3D::from_linear_translation(
            Mat3::from_rows([
                Vec3::new(0.0, -2.0, 0.5),
                Vec3::new(2.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 3.0),
            ]),
            Vec3::new(10.0, 0.0, -4.0),
        );
        let ray = Ray3D::new(Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.5, -1.0, 2.0));
        let moved = ray.transform(&t);
        for &param in &[0.0f32, 0.37, 1.0, -2.5, 10.0] {
            let expect = t.apply_point(ray.point_at(param));
            let got = moved.point_at(param);
            assert!(
                got.distance_to(expect) <= 1e-4 * (1.0 + expect.length()),
                "param {param}: {got:?} vs {expect:?}"
            );
        }
    }
}
