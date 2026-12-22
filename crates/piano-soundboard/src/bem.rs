//! Sound radiation of a thin unbaffled screen (the soundboard, with or without the rim standing
//! on its outline) by a boundary integral equation for the pressure jump across it.
//!
//! A thin rigid-walled screen S moves with normal velocity v (zero on a wall). With time factor
//! e^(+jωt) and G = e^(−jkr)/(4πr), the pressure is the double layer of the jump
//! μ = p(+n side) − p(−n side):
//!
//!     p(x) = ∫ μ(y) ∂G/∂n_y dS_y,
//!
//! and the momentum equation on S, ∂p/∂n = −jωρv, gives the hypersingular equation
//!
//!     FP ∫ μ(y) K(x, y) dS_y = −jωρ v(x),
//!     K = e^(−jkr)/(4πr³) · [(1 + jkr) n_x·n_y − (3 + 3jkr − k²r²)(d·n_x)(d·n_y)/r²],  d = x − y.
//!
//! Flat four-sided panels carry a constant μ, with collocation at their centres. The static part
//! of a panel's integral (k = 0) is exact: a constant double layer is a vortex ring round the
//! panel's edge, so n_x·∇ of it is the Biot-Savart sum over the four edges, which is the finite
//! part also for the panel itself. The remainder K − K_static is weakly singular and small; it
//! is integrated with 2 × 2 Gauss points, and for the panel itself with the series
//! [k²/(2r) − jk³/3 − k⁴r/8 + jk⁵r²/30]/(4π) integrated in closed form over a square of the
//! panel's area.

use crate::radiation::{C_AIR, RHO_AIR};
use faer::prelude::*;
use faer::{c64, Mat};
use std::f64::consts::PI;

/// Four-sided flat panels; each panel's corners run round its normal by the right-hand rule.
///
/// Over a rigid plane (`over_floor`) the field is that of the screen and its mirror twin in
/// free space. The twin's panels are the screen's seen in the plane, with the mirrored normals;
/// they move as the mirror image and so carry the same jump. They are kept behind the screen's
/// own panels (panel `j`'s twin is `j + len()`) and folded into the same unknowns: the matrix
/// keeps its size and every entry gains the twin's part.
pub struct Screen {
    /// Number of the screen's own panels; the arrays below also hold their twins, if any.
    own: usize,
    corners: Vec<[[f64; 3]; 4]>,
    centre: Vec<[f64; 3]>,
    normal: Vec<[f64; 3]>,
    area: Vec<f64>,
    /// 2 × 2 Gauss points of each panel.
    gauss: Vec<[[f64; 3]; 4]>,
    /// Static part of the matrix, row-major, `own` × `own`: the finite-part integral of K at
    /// k = 0 over panel `j` (and its twin), seen from the centre of panel `i`.
    statics: Vec<f64>,
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

impl Screen {
    /// The screen in free space.
    pub fn new(corners: Vec<[[f64; 3]; 4]>) -> Self {
        Self::build(corners, None)
    }

    /// The screen over a rigid plane z = `floor`.
    pub fn over_floor(corners: Vec<[[f64; 3]; 4]>, floor: f64) -> Self {
        Self::build(corners, Some(floor))
    }

    fn build(mut corners: Vec<[[f64; 3]; 4]>, floor: Option<f64>) -> Self {
        let own = corners.len();
        if let Some(z) = floor {
            // Seen in the plane a panel runs the other way round; taking its corners backwards
            // gives the twin the mirror image of the panel's normal.
            let mirror = |p: [f64; 3]| [p[0], p[1], 2.0 * z - p[2]];
            for j in 0..own {
                let c = corners[j];
                corners.push([mirror(c[0]), mirror(c[3]), mirror(c[2]), mirror(c[1])]);
            }
        }
        let n = corners.len();
        let (mut centre, mut normal, mut area, mut gauss) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
        let g = 0.5 / 3.0f64.sqrt();
        for c in &corners {
            let mid: [f64; 3] = std::array::from_fn(|a| 0.25 * (c[0][a] + c[1][a] + c[2][a] + c[3][a]));
            let (e1, e2) = (sub(c[1], c[0]), sub(c[3], c[0]));
            let nrm = cross(e1, e2);
            let size = dot(nrm, nrm).sqrt();
            centre.push(mid);
            normal.push(nrm.map(|v| v / size));
            area.push(size);
            gauss.push([[-g, -g], [g, -g], [g, g], [-g, g]].map(|u| std::array::from_fn(|a| mid[a] + u[0] * e1[a] + u[1] * e2[a])));
        }
        // −n_i · (velocity that the unit vortex ring round panel j induces at the centre of i).
        let ring = |i: usize, j: usize| {
            let mut acc = 0.0;
            for e in 0..4 {
                let (r1, r2) = (sub(centre[i], corners[j][e]), sub(centre[i], corners[j][(e + 1) % 4]));
                let (l1, l2) = (dot(r1, r1).sqrt(), dot(r2, r2).sqrt());
                let den = l1 * l2 * (l1 * l2 + dot(r1, r2));
                let den = if den.abs() < 1.0e-14 { 1.0e-14 } else { den };
                acc += dot(cross(r1, r2), normal[i]) * (l1 + l2) / den;
            }
            -acc / (4.0 * PI)
        };
        let mut statics = vec![0.0; own * own];
        for i in 0..own {
            for j in 0..own {
                statics[i * own + j] = ring(i, j) + if n > own { ring(i, j + own) } else { 0.0 };
            }
        }
        Screen { own, corners, centre, normal, area, gauss, statics }
    }

    /// Number of panels (unknowns); a twin under the floor is not counted.
    pub fn len(&self) -> usize {
        self.own
    }

    pub fn is_empty(&self) -> bool {
        self.own == 0
    }

    /// Area of panel `j`, m².
    pub fn area(&self, j: usize) -> f64 {
        self.area[j]
    }

    /// Integral over panel `j` (and its twin) of K − K_static, seen from the centre of panel `i`.
    fn dynamic(&self, k: f64, i: usize, j: usize) -> c64 {
        let mut acc = c64::new(0.0, 0.0);
        if i == j {
            let h = self.area[j].sqrt();
            let ln = (1.0 + 2.0f64.sqrt()).ln();
            let re = 0.5 * k * k * 4.0 * ln * h - k.powi(4) / 8.0 * (2.0f64.sqrt() + ln) / 6.0 * h.powi(3);
            let im = -k.powi(3) * h * h / 3.0 + k.powi(5) / 30.0 * h.powi(4) / 6.0;
            acc += c64::new(re, im) / (4.0 * PI);
        } else {
            acc += self.remainder(k, i, j);
        }
        if self.corners.len() > self.own {
            acc += self.remainder(k, i, j + self.own);
        }
        acc
    }

    /// The same by 2 × 2 Gauss points, for a panel `j` other than `i`.
    fn remainder(&self, k: f64, i: usize, j: usize) -> c64 {
        let (ni, nj) = (self.normal[i], self.normal[j]);
        let nn = dot(ni, nj);
        let mut acc = c64::new(0.0, 0.0);
        for g in self.gauss[j] {
            let d = sub(self.centre[i], g);
            let r = dot(d, d).sqrt().max(1.0e-12);
            let dn = dot(d, ni) * dot(d, nj) / (r * r);
            let x = k * r;
            let ex = c64::new(x.cos(), -x.sin());
            acc += ((c64::new(1.0, x) * ex - 1.0) * nn - (c64::new(3.0 - x * x, 3.0 * x) * ex - 3.0) * dn) / (4.0 * PI * r.powi(3));
        }
        acc * (0.25 * self.area[j])
    }

    /// Pressure jump on every panel, Pa, when panel `j` moves along its normal with velocity
    /// amplitude `vn[j]` (m/s) at `freq`.
    pub fn solve(&self, freq: f64, vn: &[f64]) -> Vec<c64> {
        let n = self.len();
        assert_eq!(vn.len(), n);
        if self.is_empty() {
            return Vec::new();
        }
        let omega = 2.0 * PI * freq;
        let k = omega / C_AIR;
        let a = Mat::<c64>::from_fn(n, n, |i, j| self.dynamic(k, i, j) + self.statics[i * n + j]);
        let rhs = Mat::<c64>::from_fn(n, 1, |i, _| c64::new(0.0, -omega * RHO_AIR * vn[i]));
        let mu = a.partial_piv_lu().solve(&rhs);
        (0..n).map(|i| mu[(i, 0)]).collect()
    }

    /// Pressure at the point `x` off the screen, Pa, for the pressure jump `mu` at `freq`
    /// (over a floor: the screen's and its twin's).
    pub fn field(&self, mu: &[c64], freq: f64, x: [f64; 3]) -> c64 {
        let k = 2.0 * PI * freq / C_AIR;
        let mut p = c64::new(0.0, 0.0);
        for j in 0..self.corners.len() {
            let mut ker = c64::new(0.0, 0.0);
            for g in self.gauss[j] {
                let d = sub(x, g);
                let r = dot(d, d).sqrt();
                let kr = k * r;
                ker += c64::new(1.0, kr) * c64::new(kr.cos(), -kr.sin()) * (dot(d, self.normal[j]) / (4.0 * PI * r.powi(3)));
            }
            p += mu[j % self.own] * ker * (0.25 * self.area[j]);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The square cells of side `h` whose centres lie within `radius` of the origin, in the plane
    /// z = 0 with normal +z.
    fn disc(radius: f64, h: f64) -> Vec<[[f64; 3]; 4]> {
        let n = (radius / h).ceil() as i64 + 1;
        let mut out = Vec::new();
        for i in -n..n {
            for j in -n..n {
                let (x, y) = (i as f64 * h, j as f64 * h);
                if (x + 0.5 * h).powi(2) + (y + 0.5 * h).powi(2) <= radius * radius {
                    out.push([[x, y, 0.0], [x + h, y, 0.0], [x + h, y + h, 0.0], [x, y + h, 0.0]]);
                }
            }
        }
        out
    }

    /// A free rigid disc of nominal radius 0.5 m moving broadside at 1 m/s with `across` cells
    /// over its diameter, at wavenumber·radius `ka`: (screen, effective radius, frequency, μ).
    fn moving_disc(across: usize, ka: f64) -> (Screen, f64, f64, Vec<c64>) {
        let s = Screen::new(disc(0.5, 1.0 / across as f64));
        let a = ((0..s.len()).map(|j| s.area(j)).sum::<f64>() / PI).sqrt();
        let freq = ka / a * C_AIR / (2.0 * PI);
        let mu = s.solve(freq, &vec![1.0; s.len()]);
        (s, a, freq, mu)
    }

    fn force(s: &Screen, mu: &[c64]) -> c64 {
        (0..s.len()).fold(c64::new(0.0, 0.0), |f, j| f + mu[j] * s.area(j))
    }

    /// Incompressible pressure on the axis of the free disc per unit jωρv: the double layer of
    /// μ = (4/π)·sqrt(a² − r²).
    fn axis_exact(a: f64, z: f64) -> f64 {
        let n = 200_000;
        (0..n).map(|i| {
            let r = (i as f64 + 0.5) * a / n as f64;
            4.0 / PI * (a * a - r * r).sqrt() * z / (4.0 * PI * (r * r + z * z).powf(1.5)) * 2.0 * PI * r * a / n as f64
        }).sum()
    }

    #[test]
    fn a_slow_free_disc_carries_its_added_mass_and_radiates_as_a_dipole() {
        // Known results for ka → 0: the air's force on the disc is jωv·(8/3)ρa³, the radiation
        // resistance of both faces is ρcπa²·16/(27π²)·(ka)⁴, and the pressure on the axis is the
        // double layer of μ = jωρv·(4/π)·sqrt(a² − r²). With 24 cells across the diameter the
        // staircase outline and the constant panels leave the solver 5 % high in mass, 10 % in
        // resistance and 2 to 5 % on the axis (the Python original: 1.051, 1.104, 1.022 to 1.052).
        let (s, a, freq, mu) = moving_disc(24, 0.05);
        let omega = 2.0 * PI * freq;
        let f = force(&s, &mu);
        let mass = f.im / omega / (8.0 / 3.0 * RHO_AIR * a.powi(3));
        assert!((1.03..1.07).contains(&mass), "added mass {mass} of the formula");
        let resistance = f.re / (RHO_AIR * C_AIR * PI * a * a * 16.0 / (27.0 * PI * PI) * 0.05f64.powi(4));
        assert!((1.05..1.15).contains(&resistance), "resistance {resistance} of the formula");
        for z in [0.2 * a, 0.7 * a, 2.0 * a] {
            let p = s.field(&mu, freq, [0.0, 0.0, z]);
            let ratio = p.im / (omega * RHO_AIR * axis_exact(a, z));
            assert!((1.0..1.07).contains(&ratio), "axis pressure at {z} m: {ratio} of the exact value");
            assert!(p.re.abs() < 1.0e-3 * p.im.abs(), "the slow disc's pressure leads its velocity by a quarter period");
            // Antisymmetric: the back is the front with the sign turned.
            let back = s.field(&mu, freq, [0.0, 0.0, -z]);
            assert!((back.im + p.im).abs() < 1.0e-9 * p.im.abs());
        }
    }

    #[test]
    fn a_finer_mesh_comes_closer_to_the_disc() {
        let mass = |across: usize| {
            let (s, a, freq, mu) = moving_disc(across, 0.05);
            force(&s, &mu).im / (2.0 * PI * freq) / (8.0 / 3.0 * RHO_AIR * a.powi(3))
        };
        let (coarse, fine) = (mass(10), mass(16));
        assert!(coarse > fine && fine > 1.0, "10 across {coarse}, 16 across {fine}");
        assert!((1.10..1.14).contains(&coarse) && (1.06..1.10).contains(&fine), "10 across {coarse}, 16 across {fine}");
    }

    /// Power the screen's motion `vn` puts into the air against the pressure jump, W, and the
    /// power that crosses a sphere of 40 m radius, W (with `upper_half` only its half z > 0).
    fn power_in_and_out(s: &Screen, mu: &[c64], vn: &[f64], freq: f64, upper_half: bool) -> (f64, f64) {
        let input = 0.5 * (0..s.len()).map(|j| mu[j].re * vn[j] * s.area(j)).sum::<f64>();
        let (r, rows, cols) = (40.0, 36, 48);
        let mut out = 0.0;
        for a in 0..rows {
            let cos = -1.0 + (a as f64 + 0.5) * 2.0 / rows as f64;
            let sin = (1.0 - cos * cos).sqrt();
            if upper_half && cos < 0.0 {
                continue;
            }
            for b in 0..cols {
                let phi = (b as f64 + 0.5) * 2.0 * PI / cols as f64;
                let p = s.field(mu, freq, [r * sin * phi.cos(), r * sin * phi.sin(), r * cos]);
                out += p.norm_sqr() / (2.0 * RHO_AIR * C_AIR) * r * r * (2.0 / rows as f64) * (2.0 * PI / cols as f64);
            }
        }
        (input, out)
    }

    /// A square plate of side 0.6 m in the plane z = 0, in cells of 0.05 m, with or without a
    /// wall standing 0.15 m above and below its outline; the plate moves at 1 m/s, the wall rests.
    fn plate_in_a_rim(rim: bool) -> (Screen, Vec<f64>) {
        let (corners, vn) = plate_corners(rim);
        (Screen::new(corners), vn)
    }

    fn plate_corners(rim: bool) -> (Vec<[[f64; 3]; 4]>, Vec<f64>) {
        let (h, n) = (0.05, 12);
        let mut corners = Vec::new();
        for i in 0..n {
            for j in 0..n {
                let (x, y) = (i as f64 * h, j as f64 * h);
                corners.push([[x, y, 0.0], [x + h, y, 0.0], [x + h, y + h, 0.0], [x, y + h, 0.0]]);
            }
        }
        let moving = corners.len();
        if rim {
            let side = n as f64 * h;
            for i in 0..n {
                let u = i as f64 * h;
                for row in -3..3 {
                    let z = row as f64 * h;
                    // Outward normals: −y, +x, +y, −x.
                    corners.push([[u, 0.0, z], [u + h, 0.0, z], [u + h, 0.0, z + h], [u, 0.0, z + h]]);
                    corners.push([[side, u, z], [side, u + h, z], [side, u + h, z + h], [side, u, z + h]]);
                    corners.push([[u + h, side, z], [u, side, z], [u, side, z + h], [u + h, side, z + h]]);
                    corners.push([[0.0, u + h, z], [0.0, u, z], [0.0, u, z + h], [0.0, u + h, z + h]]);
                }
            }
        }
        let mut vn = vec![0.0; corners.len()];
        vn[..moving].fill(1.0);
        (corners, vn)
    }

    #[test]
    fn a_screen_radiates_the_power_its_motion_puts_in() {
        // No loss in the air: what the plate's motion works against the pressure jump must cross
        // a distant sphere. This ties `solve` to `field`, and it holds for a screen that is not
        // flat, which the disc's formulas cannot test. (Out over in: 0.999 and 0.994 for the bare
        // plate, 0.998, 0.995 and 0.988 with the rim.)
        for (rim, freq) in [(false, 150.0), (false, 500.0), (true, 150.0), (true, 300.0), (true, 500.0)] {
            let (s, vn) = plate_in_a_rim(rim);
            let mu = s.solve(freq, &vn);
            let (input, out) = power_in_and_out(&s, &mu, &vn, freq, false);
            assert!(input > 0.0 && (out / input - 1.0).abs() < 0.05, "rim {rim}, {freq} Hz: {input} W in, {out} W out");
        }
    }

    #[test]
    fn a_rim_makes_a_slow_plate_radiate_more_but_no_more_than_a_wall_would() {
        // The rim lengthens the way from the front to the back, so the dipole is stronger. Below
        // the first resonance across the tub it cannot beat the same plate in an infinite wall,
        // whose power from both faces is 2·ρc·k²·(area·v)²/(4π) at long wavelengths.
        let freq = 100.0;
        let k = 2.0 * PI * freq / C_AIR;
        let power = |rim: bool| {
            let (s, vn) = plate_in_a_rim(rim);
            let mu = s.solve(freq, &vn);
            power_in_and_out(&s, &mu, &vn, freq, false).0
        };
        let (bare, rimmed) = (power(false), power(true));
        let wall = 2.0 * RHO_AIR * C_AIR * k * k * 0.36f64.powi(2) / (4.0 * PI);
        assert!(rimmed > 2.0 * bare && rimmed < wall, "bare {bare} W, in a rim {rimmed} W, in a wall {wall} W");
    }

    #[test]
    fn a_fast_disc_radiates_from_both_faces_like_a_piston_in_a_wall() {
        // Far above ka = 1 each face radiates ρc per unit area and the field in front is the
        // baffled piston's, p(z) = ρcv·(e^(−jkz) − e^(−jk·sqrt(z² + a²))), within the edge's ripple.
        let (s, a, freq, mu) = moving_disc(24, 5.0);
        let r = force(&s, &mu).re / (RHO_AIR * C_AIR * PI * a * a);
        assert!((1.9..2.15).contains(&r), "resistance {r} ρcπa²");
        let (k, z) = (5.0 / a, 2.0 * a);
        let p = s.field(&mu, freq, [0.0, 0.0, z]);
        let far = (z * z + a * a).sqrt();
        let baffled = RHO_AIR * C_AIR * c64::new((k * z).cos() - (k * far).cos(), -(k * z).sin() + (k * far).sin());
        let db = 20.0 * (p.norm() / baffled.norm()).log10();
        assert!(db.abs() < 2.5, "unbaffled against baffled on the axis: {db} dB");
    }

    /// The disc of `disc(0.5, 0.1)` lifted (or lowered) to the height `z`.
    fn disc_at(radius: f64, h: f64, z: f64) -> Vec<[[f64; 3]; 4]> {
        disc(radius, h).into_iter().map(|c| c.map(|p| [p[0], p[1], p[2] + z])).collect()
    }

    #[test]
    fn a_disc_over_a_floor_is_the_disc_and_its_mirror_twin() {
        // A rigid plane is the same as a second disc below it that moves as the mirror image.
        // Written out as a free screen of twice the size: the lower disc keeps the normal +z and
        // moves the other way, so its jump is the upper disc's with the sign turned.
        let (height, freq) = (0.4, 110.0);
        let (up, down) = (disc_at(0.5, 0.1, height), disc_at(0.5, 0.1, -height));
        let n = up.len();
        let floor = Screen::over_floor(up.clone(), 0.0);
        let both = Screen::new(up.iter().chain(&down).copied().collect());
        assert_eq!((floor.len(), both.len()), (n, 2 * n));
        let mu = floor.solve(freq, &vec![1.0; n]);
        let mu2 = both.solve(freq, &(0..2 * n).map(|j| if j < n { 1.0 } else { -1.0 }).collect::<Vec<f64>>());
        let scale = mu.iter().map(|m| m.norm()).fold(0.0, f64::max);
        for j in 0..n {
            assert!((mu[j] - mu2[j]).norm() < 1.0e-8 * scale && (mu[j] + mu2[j + n]).norm() < 1.0e-8 * scale, "panel {j}: {:?} over the floor, {:?} and {:?} as two discs", mu[j], mu2[j], mu2[j + n]);
        }
        for x in [[0.3, 0.2, 0.9], [2.0, -1.0, 0.5], [0.1, 0.0, 0.05]] {
            let (a, b) = (floor.field(&mu, freq, x), both.field(&mu2, freq, x));
            assert!((a - b).norm() < 1.0e-8 * b.norm(), "at {x:?}: {a:?} over the floor, {b:?} as two discs");
        }
        // And the plane is felt: the jump is not the free disc's.
        let free = Screen::new(up).solve(freq, &vec![1.0; n]);
        let change = (0..n).map(|j| (mu[j] - free[j]).norm()).fold(0.0, f64::max) / scale;
        assert!(change > 0.01, "the floor changes the jump by {change} of its size");
    }

    #[test]
    fn a_floor_far_below_leaves_the_free_disc() {
        let (corners, freq) = (disc_at(0.5, 0.1, 0.0), 110.0);
        let n = corners.len();
        let (free, far) = (Screen::new(corners.clone()), Screen::over_floor(corners, -3000.0));
        let (a, b) = (free.solve(freq, &vec![1.0; n]), far.solve(freq, &vec![1.0; n]));
        let scale = a.iter().map(|m| m.norm()).fold(0.0, f64::max);
        assert!((0..n).all(|j| (a[j] - b[j]).norm() < 1.0e-3 * scale));
        let x = [0.3, 0.2, 0.9];
        let (pa, pb) = (free.field(&a, freq, x), far.field(&b, freq, x));
        assert!((pa - pb).norm() < 1.0e-3 * pa.norm(), "{pa:?} free, {pb:?} with the floor 3 km down");
    }

    #[test]
    fn at_the_floor_the_pressure_is_twice_that_of_the_same_jump_in_free_space() {
        // A rigid plane doubles the pressure of what arrives. Off the plane the field is that of
        // the jump in free space at the point plus at the point's mirror image.
        let (corners, freq) = (disc_at(0.5, 0.1, 0.4), 110.0);
        let n = corners.len();
        let (free, floor) = (Screen::new(corners.clone()), Screen::over_floor(corners, 0.0));
        let mu = floor.solve(freq, &vec![1.0; n]);
        for x in [[0.0, 0.0, 0.0], [1.5, 0.3, 0.0], [-0.4, 2.0, 0.0]] {
            let (on, alone) = (floor.field(&mu, freq, x), free.field(&mu, freq, x));
            assert!((on - alone * 2.0).norm() < 1.0e-9 * on.norm(), "at {x:?}: {on:?} against twice {alone:?}");
        }
        let (x, mirror) = ([0.8, 0.1, 0.6], [0.8, 0.1, -0.6]);
        let (on, sum) = (floor.field(&mu, freq, x), free.field(&mu, freq, x) + free.field(&mu, freq, mirror));
        assert!((on - sum).norm() < 1.0e-9 * on.norm(), "{on:?} against {sum:?}");
    }

    #[test]
    fn a_small_disc_over_a_floor_is_a_dipole_and_its_image() {
        // Far from a small disc its field is that of a point dipole of moment F = Σ μ·area along
        // the normal, p = F·(1 + jkr)·e^(−jkr)·(d·n)/(4πr³), and the floor adds the mirror dipole,
        // whose moment points the other way. The listener sits 1.75 m to the side of a disc
        // 0.78 m over the floor and 0.45 m above its plane: near the null of the direct dipole
        // and well inside the lobe of the image. The floor takes 1.6 dB there at 30 Hz and gives
        // 3.2, 6.7 and 9.0 dB at 60, 100 and 150 Hz.
        let (height, radius) = (0.78, 0.1);
        let corners = disc_at(radius, 0.025, height);
        let n = corners.len();
        let (free, floor) = (Screen::new(corners.clone()), Screen::over_floor(corners, 0.0));
        let x = [1.75, 0.0, height + 0.45];
        let dipole = |k: f64, d: [f64; 3], nz: f64| {
            let r = dot(d, d).sqrt();
            c64::new(1.0, k * r) * c64::new((k * r).cos(), -(k * r).sin()) * (d[2] * nz / (4.0 * PI * r.powi(3)))
        };
        let mut gains = Vec::new();
        for freq in [30.0, 60.0, 100.0, 150.0] {
            let k = 2.0 * PI * freq / C_AIR;
            let (mu, mu0) = (floor.solve(freq, &vec![1.0; n]), free.solve(freq, &vec![1.0; n]));
            let (direct, image) = (dipole(k, [x[0], x[1], x[2] - height], 1.0), dipole(k, [x[0], x[1], x[2] + height], -1.0));
            let (p, exact) = (floor.field(&mu, freq, x), force(&floor, &mu) * (direct + image));
            assert!((p - exact).norm() < 0.02 * exact.norm(), "{freq} Hz: {p:?} against the two dipoles' {exact:?}");
            let gain = 20.0 * (p.norm() / free.field(&mu0, freq, x).norm()).log10();
            let expected = 20.0 * ((direct + image).norm() / direct.norm()).log10();
            assert!((gain - expected).abs() < 0.2, "{freq} Hz: the floor gives {gain} dB, two dipoles {expected} dB");
            gains.push(gain);
        }
        // What the floor does there: a loss at 30 Hz, a gain that grows from 60 to 150 Hz.
        assert!(gains[0] < 0.0 && gains[1] > 0.0 && gains[2] > gains[1] && gains[3] > gains[2], "{gains:?} dB");
    }

    #[test]
    fn the_power_put_in_over_a_floor_crosses_the_hemisphere_above_it() {
        // The plate in its rim, 0.6 m over a rigid plane: nothing is lost in the air or in the
        // plane, so the work against the pressure jump leaves through the half sphere above.
        for freq in [100.0, 300.0] {
            let (corners, vn) = plate_corners(true);
            let s = Screen::over_floor(corners.into_iter().map(|c| c.map(|p| [p[0], p[1], p[2] + 0.6])).collect(), 0.0);
            let mu = s.solve(freq, &vn);
            let (input, out) = power_in_and_out(&s, &mu, &vn, freq, true);
            assert!(input > 0.0 && (out / input - 1.0).abs() < 0.05, "{freq} Hz: {input} W in, {out} W out");
        }
    }
}
