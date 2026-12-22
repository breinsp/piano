//! Thin orthotropic plate on a regular grid: finite-difference stiffness
//! assembled in energy form (so it is symmetric) and a dense eigen-solve.

use faer::{Mat, Side};
use std::f64::consts::PI;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    /// Zero displacement, free rotation. Only the validation tests use it.
    #[cfg_attr(not(test), allow(dead_code))]
    Supported,
    /// Zero displacement and zero slope.
    Clamped,
}

pub struct Grid {
    pub nx: usize,
    pub ny: usize,
    /// Node spacing, m.
    pub h: f64,
    /// Nodes that can move; all others are fixed.
    pub inside: Vec<bool>,
}

impl Grid {
    pub fn idx(&self, i: usize, j: usize) -> usize {
        j * self.nx + i
    }

    pub fn len(&self) -> usize {
        self.nx * self.ny
    }
}

/// Plate properties, one value per grid node.
pub struct Props {
    /// Bending stiffness along x and y, N·m.
    pub dx: Vec<f64>,
    pub dy: Vec<f64>,
    /// Poisson coupling ν_yx·Dx, N·m.
    pub d1: Vec<f64>,
    /// Twisting stiffness G·t³/12, N·m.
    pub dxy: Vec<f64>,
    /// Mass per area, kg/m².
    pub mass: Vec<f64>,
    /// Point springs to ground, N/m, each at a point between four nodes: the nodes and the
    /// bilinear weights by which their displacements give the point's.
    pub springs: Vec<Spring>,
}

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub nodes: [usize; 4],
    pub weights: [f64; 4],
    pub k: f64,
}

pub struct Modes {
    /// Hz, ascending.
    pub freq: Vec<f64>,
    /// Mass-normalized shapes, one value per grid node (zero at fixed nodes).
    pub shapes: Vec<Vec<f64>>,
}

/// Second difference along one axis at a node, as (dof, coefficient) pairs.
/// `lo`, `mid` and `hi` are the node and its two neighbours, `Some(dof)` when they move.
fn curvature(lo: Option<usize>, mid: Option<usize>, hi: Option<usize>, edge: Edge, h: f64) -> ([(usize, f64); 3], usize) {
    let s = 1.0 / (h * h);
    let mut out = [(0usize, 0.0f64); 3];
    let mut n = 0;
    let mut push = |dof: usize, c: f64| {
        out[n] = (dof, c);
        n += 1;
    };
    match mid {
        Some(m) => {
            if let Some(d) = lo {
                push(d, s);
            }
            push(m, -2.0 * s);
            if let Some(d) = hi {
                push(d, s);
            }
        }
        None if edge == Edge::Clamped => match (lo, hi) {
            // A fixed node at a clamped edge: the missing neighbour mirrors the present one.
            (Some(a), Some(b)) => {
                push(a, s);
                push(b, s);
            }
            (Some(a), None) | (None, Some(a)) => push(a, 2.0 * s),
            (None, None) => {}
        },
        None => {}
    }
    (out, n)
}

/// Modes of the plate below `f_max`.
pub fn solve(grid: &Grid, props: &Props, edge: Edge, f_max: f64) -> Modes {
    let (nx, ny, h) = (grid.nx, grid.ny, grid.h);
    let mut dof = vec![usize::MAX; grid.len()];
    let mut nodes = Vec::new();
    for n in 0..grid.len() {
        if grid.inside[n] {
            dof[n] = nodes.len();
            nodes.push(n);
        }
    }
    let nd = nodes.len();
    let get = |i: isize, j: isize| -> Option<usize> {
        if i < 0 || j < 0 || i >= nx as isize || j >= ny as isize {
            return None;
        }
        let d = dof[grid.idx(i as usize, j as usize)];
        (d != usize::MAX).then_some(d)
    };

    let mut k = Mat::<f64>::zeros(nd, nd);
    // Bending energy of the two curvatures at every node.
    for j in 0..ny as isize {
        for i in 0..nx as isize {
            let mid = get(i, j);
            let (a, na) = curvature(get(i - 1, j), mid, get(i + 1, j), edge, h);
            let (b, nb) = curvature(get(i, j - 1), mid, get(i, j + 1), edge, h);
            if na == 0 && nb == 0 {
                continue;
            }
            let n = grid.idx(i as usize, j as usize);
            // A fixed edge node owns half a cell.
            let area = if mid.is_some() { h * h } else { 0.5 * h * h };
            let (dx, dy, d1) = (area * props.dx[n], area * props.dy[n], area * props.d1[n]);
            for &(p, cp) in &a[..na] {
                for &(q, cq) in &a[..na] {
                    k[(p, q)] += dx * cp * cq;
                }
                for &(q, cq) in &b[..nb] {
                    k[(p, q)] += d1 * cp * cq;
                    k[(q, p)] += d1 * cp * cq;
                }
            }
            for &(p, cp) in &b[..nb] {
                for &(q, cq) in &b[..nb] {
                    k[(p, q)] += dy * cp * cq;
                }
            }
        }
    }
    // Twisting energy at every cell centre.
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            let corners = [(i, j, 1.0), (i + 1, j, -1.0), (i, j + 1, -1.0), (i + 1, j + 1, 1.0)];
            let mut c = [(0usize, 0.0f64); 4];
            let mut nc = 0;
            let mut dxy = 0.0;
            for &(ci, cj, sign) in &corners {
                dxy += 0.25 * props.dxy[grid.idx(ci, cj)];
                if let Some(d) = get(ci as isize, cj as isize) {
                    c[nc] = (d, sign / (h * h));
                    nc += 1;
                }
            }
            let scale = 4.0 * h * h * dxy;
            for &(p, cp) in &c[..nc] {
                for &(q, cq) in &c[..nc] {
                    k[(p, q)] += scale * cp * cq;
                }
            }
        }
    }

    // Point springs: energy ½·k·(Σ w·u)² over the nodes that move.
    for sp in &props.springs {
        for (&p, &wp) in sp.nodes.iter().zip(&sp.weights) {
            for (&q, &wq) in sp.nodes.iter().zip(&sp.weights) {
                if let (Some(dp), Some(dq)) = (Some(dof[p]).filter(|d| *d != usize::MAX), Some(dof[q]).filter(|d| *d != usize::MAX)) {
                    k[(dp, dq)] += sp.k * wp * wq;
                }
            }
        }
    }

    // Scale to a standard symmetric problem: eigenvalues of M^-½·K·M^-½ are ω².
    let inv_sqrt_m: Vec<f64> = nodes.iter().map(|&n| 1.0 / (props.mass[n] * h * h).sqrt()).collect();
    for q in 0..nd {
        for p in 0..nd {
            k[(p, q)] *= inv_sqrt_m[p] * inv_sqrt_m[q];
        }
    }
    let evd = k.self_adjoint_eigen(Side::Lower).expect("eigen-solve failed");
    let (values, vectors) = (evd.S().column_vector(), evd.U());
    // The loop below stops at the first mode above `f_max`, so it relies on ascending order.
    debug_assert!((1..nd).all(|m| values[m] >= values[m - 1]), "eigenvalues not ascending");

    let mut modes = Modes { freq: vec![], shapes: vec![] };
    for m in 0..nd {
        let lambda = values[m];
        if lambda <= 0.0 {
            continue;
        }
        let f = lambda.sqrt() / (2.0 * PI);
        if f > f_max {
            break;
        }
        let mut shape = vec![0.0; grid.len()];
        for (d, &n) in nodes.iter().enumerate() {
            shape[n] = vectors[(d, m)] * inv_sqrt_m[d];
        }
        modes.freq.push(f);
        modes.shapes.push(shape);
    }
    modes
}

/// Bilinear interpolation of a shape at grid coordinates (metres from node (0, 0)).
pub fn sample(grid: &Grid, shape: &[f64], x: f64, y: f64) -> f64 {
    let fx = (x / grid.h).clamp(0.0, (grid.nx - 1) as f64);
    let fy = (y / grid.h).clamp(0.0, (grid.ny - 1) as f64);
    let (i, j) = ((fx as usize).min(grid.nx - 2), (fy as usize).min(grid.ny - 2));
    let (tx, ty) = (fx - i as f64, fy - j as f64);
    let v = |i: usize, j: usize| shape[grid.idx(i, j)];
    (1.0 - tx) * (1.0 - ty) * v(i, j) + tx * (1.0 - ty) * v(i + 1, j) + (1.0 - tx) * ty * v(i, j + 1) + tx * ty * v(i + 1, j + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Aluminium plate, 3 mm.
    const E: f64 = 70.0e9;
    const NU: f64 = 0.33;
    const T: f64 = 0.003;
    const RHO: f64 = 2700.0;

    fn rectangle(a: f64, b: f64, h: f64) -> Grid {
        let (nx, ny) = ((a / h).round() as usize + 1, (b / h).round() as usize + 1);
        let mut inside = vec![false; nx * ny];
        for j in 1..ny - 1 {
            for i in 1..nx - 1 {
                inside[j * nx + i] = true;
            }
        }
        Grid { nx, ny, h, inside }
    }

    fn isotropic(grid: &Grid) -> Props {
        let d = E * T.powi(3) / (12.0 * (1.0 - NU * NU));
        let n = grid.len();
        Props { dx: vec![d; n], dy: vec![d; n], d1: vec![NU * d; n], dxy: vec![d * (1.0 - NU) / 2.0; n], mass: vec![RHO * T; n], springs: vec![] }
    }

    fn wave_speed() -> f64 {
        (E * T.powi(3) / (12.0 * (1.0 - NU * NU)) / (RHO * T)).sqrt()
    }

    #[test]
    fn simply_supported_rectangle_matches_theory() {
        let (a, b) = (0.6, 0.4);
        let grid = rectangle(a, b, 0.02);
        let modes = solve(&grid, &isotropic(&grid), Edge::Supported, 2000.0);
        let mut expected = Vec::new();
        for m in 1..6 {
            for n in 1..6 {
                expected.push(PI / 2.0 * wave_speed() * ((m as f64 / a).powi(2) + (n as f64 / b).powi(2)));
            }
        }
        expected.sort_by(|x, y| x.partial_cmp(y).unwrap());
        assert!(modes.freq.len() >= 6);
        for i in 0..6 {
            assert!((modes.freq[i] / expected[i] - 1.0).abs() < 0.015, "mode {i}: {} vs {}", modes.freq[i], expected[i]);
        }
    }

    #[test]
    fn simply_supported_orthotropic_rectangle_matches_theory() {
        // Stiffer along x than along y, with Poisson coupling, so a swapped Dx/Dy
        // or a mis-weighted D1 or Dxy shows up in the frequencies. The grid is finer than
        // in the isotropic test because the first eight modes reach three half-waves across b.
        let (a, b) = (0.6, 0.4);
        let grid = rectangle(a, b, 0.01);
        let (dx, dy, d1, dxy) = (400.0, 40.0, 15.0, 30.0);
        let rho_t = RHO * T;
        let n = grid.len();
        let props = Props { dx: vec![dx; n], dy: vec![dy; n], d1: vec![d1; n], dxy: vec![dxy; n], mass: vec![rho_t; n], springs: vec![] };
        let modes = solve(&grid, &props, Edge::Supported, 5000.0);
        // ω_mn = π²·√((Dx·m⁴/a⁴ + 2H·m²n²/(a²b²) + Dy·n⁴/b⁴)/(ρt)), H = D1 + 2·Dxy.
        let hh = d1 + 2.0 * dxy;
        let mut expected = Vec::new();
        for m in 1..8 {
            for k in 1..8 {
                let (m, k) = (m as f64, k as f64);
                let s = dx * m.powi(4) / a.powi(4) + 2.0 * hh * m * m * k * k / (a * a * b * b) + dy * k.powi(4) / b.powi(4);
                expected.push(PI * PI * (s / rho_t).sqrt() / (2.0 * PI));
            }
        }
        expected.sort_by(|x, y| x.partial_cmp(y).unwrap());
        assert!(modes.freq.len() >= 8);
        for i in 0..8 {
            assert!((modes.freq[i] / expected[i] - 1.0).abs() < 0.015, "mode {i}: {} vs {}", modes.freq[i], expected[i]);
        }
    }

    #[test]
    fn a_point_spring_raises_a_mode_as_perturbation_theory_says() {
        // Simply supported rectangle, spring at the centre: the first mode's ω² rises by k·φ², with
        // φ = 2/√(ρt·a·b) the mass-normalised shape there, while k·φ² is small against ω².
        let (a, b, h) = (0.6, 0.4, 0.02);
        let grid = rectangle(a, b, h);
        let mut props = isotropic(&grid);
        let before = solve(&grid, &props, Edge::Supported, 300.0).freq[0];
        let (i, j) = ((a / 2.0 / h).round() as usize, (b / 2.0 / h).round() as usize);
        let k = 2.0e3;
        props.springs.push(Spring { nodes: [grid.idx(i, j), grid.idx(i + 1, j), grid.idx(i, j + 1), grid.idx(i + 1, j + 1)], weights: [1.0, 0.0, 0.0, 0.0], k });
        let after = solve(&grid, &props, Edge::Supported, 300.0).freq[0];
        let w2 = |f: f64| (2.0 * PI * f).powi(2);
        let expected = k * 4.0 / (RHO * T * a * b);
        let rise = w2(after) - w2(before);
        assert!(expected < 0.1 * w2(before));
        assert!((rise / expected - 1.0).abs() < 0.03, "ω² rose by {rise}, expected {expected}");
    }

    #[test]
    fn clamped_square_fundamental_matches_theory() {
        let a = 0.5;
        let grid = rectangle(a, a, 0.02);
        let props = isotropic(&grid);
        let clamped = solve(&grid, &props, Edge::Clamped, 1000.0);
        let expected = 35.99 / (2.0 * PI * a * a) * wave_speed();
        assert!((clamped.freq[0] / expected - 1.0).abs() < 0.03, "{} vs {expected}", clamped.freq[0]);
        let supported = solve(&grid, &props, Edge::Supported, 1000.0);
        assert!(clamped.freq[0] > 1.5 * supported.freq[0]);
    }

    #[test]
    fn shapes_are_mass_normalised_and_sampled_between_nodes() {
        let grid = rectangle(0.6, 0.4, 0.02);
        let props = isotropic(&grid);
        let modes = solve(&grid, &props, Edge::Supported, 300.0);
        let shape = &modes.shapes[0];
        let m: f64 = shape.iter().zip(&props.mass).map(|(s, rho_t)| s * s * rho_t * grid.h * grid.h).sum();
        assert!((m - 1.0).abs() < 1.0e-9, "modal mass {m}");
        // The first mode is half a sine wave each way.
        let mid = sample(&grid, shape, 0.3, 0.2).abs();
        assert!(mid > 0.0);
        assert!((sample(&grid, shape, 0.15, 0.2).abs() / mid - (PI / 4.0).sin()).abs() < 0.01);
        assert_eq!(sample(&grid, shape, 0.0, 0.2), 0.0);
        let between = sample(&grid, shape, 0.31, 0.2).abs();
        assert!(between < mid && between > sample(&grid, shape, 0.32, 0.2).abs());
    }
}
