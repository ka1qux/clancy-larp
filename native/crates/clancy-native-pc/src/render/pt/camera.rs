//! Where the rays of a picture begin: the title's camera, and Ray Reconstruction's, as the programs take it (`shaders/pt/pt_common.hlsli`).

/// The title's camera for a frame: its axes (right, up, back) and where it is, by rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Camera {
    pub(crate) matrix: [[f32; 4]; 4],
    pub(crate) near: f32,
    pub(crate) far: f32,
    /// How much it sees from top to bottom, in degrees.
    pub(crate) fov: f32,
    pub(crate) aspect: f32,
}

/// The ray of the picture's middle and what leads from it to the edges, as far as depth counts; how depth becomes a distance (`num / (mul * d + add)`);
/// and how far the picture is moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lens {
    pub(super) rays: [[f32; 3]; 3],
    pub(super) depth: [f32; 3],
    pub(super) texel: [f32; 2],
    pub(super) jitter: [f32; 2],
    pub(super) inverted: bool,
}

type Matrix = [[f32; 4]; 4];

/// Farther than this is as far as can be.
const ENDLESS: f32 = 1e30;

impl Camera {
    /// `None`: it is no camera's.
    pub(super) fn lens(&self, size: [u32; 2], jitter: [f32; 2]) -> Option<Lens> {
        let (near, far) = (self.near, self.far);
        let fov = self.fov.to_radians();
        let sane = !far.is_nan() && near > 0.0 && far.min(ENDLESS) > near && (0.01..3.1).contains(&fov) && (0.1..10.0).contains(&self.aspect);
        if !sane || !self.matrix.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let along = |a: usize, b: usize| (0..3).map(|i| self.matrix[a][i] * self.matrix[b][i]).sum::<f32>();
        if (0..3).any(|a| (0..=a).any(|b| (along(a, b) - if a == b { 1.0 } else { 0.0 }).abs() > 0.02)) {
            return None;
        }
        let of_world = std::array::from_fn(|i| std::array::from_fn(|axis| if i < 3 && axis < 3 { self.matrix[axis][i] } else { 0.0 }));
        let mut projection: Matrix = [[0.0; 4]; 4];
        projection[1][1] = (fov * 0.5).tan().recip();
        projection[0][0] = projection[1][1] / self.aspect;
        // (The nearest is one, the farthest nought.)
        let share = if far >= ENDLESS { 0.0 } else { near / (far - near) };
        (projection[2][2], projection[3][2]) = (share, near * (1.0 + share));
        Lens::of(of_world, projection, size, jitter, true)
    }
}

impl Lens {
    /// By the matrix from the world to the camera, which looks along its own -z, and the one from there to the picture. `None`: they are no camera's.
    pub(super) fn of(of_world: Matrix, projection: Matrix, size: [u32; 2], jitter: [f32; 2], inverted: bool) -> Option<Lens> {
        let axis = |c: usize, by: f32| std::array::from_fn(|i| of_world[i][c] * by);
        let lens = Lens {
            rays: [axis(0, projection[0][0].recip()), axis(1, projection[1][1].recip()), axis(2, -1.0)],
            depth: [projection[3][2], 1.0, projection[2][2]],
            texel: size.map(|n| (n as f32).recip()),
            jitter,
            inverted,
        };
        let long = |v: &[f32; 3]| (1e-3..=1e3).contains(&v.iter().map(|x| x * x).sum::<f32>().sqrt());
        let sane = lens.rays.iter().all(long)
            && lens.jitter.iter().chain(&lens.depth).all(|v| v.is_finite())
            && lens.depth[0] != 0.0
            && lens.texel.iter().all(|v| (1.0 / 16384.0..0.1).contains(v));
        sane.then_some(lens)
    }
}

/// How much of a sphere's half the sun's disc takes at this radius (degrees): the height of its cap.
pub(super) fn cap(radius: f32) -> f32 {
    let half = (f64::from(radius).to_radians() * 0.5).sin();
    (2.0 * half * half) as f32
}
