//! The soundboard as an unbaffled screen for the boundary-element solver of `bem.rs`: blocks of
//! the plate solver's pistons become square panels, and a rigid wall on the outline stands for
//! the rim of the case.

use crate::bem::Screen;
use crate::model::BoardModel;
use faer::c64;

pub struct Unbaffled {
    pub screen: Screen,
    /// Number of panels in the board's plane. The panels after them stand on the outline.
    pub plate_panels: usize,
    /// Panel of each piston; pistons of blocks that were dropped have none.
    panel_of: Vec<Option<usize>>,
    block: usize,
}

impl Unbaffled {
    /// Blocks of `block` × `block` pistons become one square panel; a block is kept when at
    /// least half of its pistons exist. With `rim = Some([above, below])` a rigid wall of those
    /// heights (m) stands on the outline of the kept blocks. With `floor = Some(height)` a rigid
    /// plane lies that far (m) under the board.
    pub fn new(board: &BoardModel, block: usize, rim: Option<[f64; 2]>, floor: Option<f64>) -> Self {
        let (h, nx) = (board.grid.h, board.grid.nx);
        let ij: Vec<(usize, usize)> = board.moving_nodes().iter().map(|&n| (n % nx, n / nx)).collect();
        let i0 = ij.iter().map(|p| p.0).min().unwrap_or(0);
        let j0 = ij.iter().map(|p| p.1).min().unwrap_or(0);
        let ni = ij.iter().map(|p| (p.0 - i0) / block).max().unwrap_or(0) + 1;
        let nj = ij.iter().map(|p| (p.1 - j0) / block).max().unwrap_or(0) + 1;
        let cell = |p: &(usize, usize)| ((p.1 - j0) / block) * ni + (p.0 - i0) / block;
        let mut count = vec![0usize; ni * nj];
        ij.iter().for_each(|p| count[cell(p)] += 1);
        let kept = |ci: i64, cj: i64| ci >= 0 && cj >= 0 && (ci as usize) < ni && (cj as usize) < nj && count[cj as usize * ni + ci as usize] >= (block * block + 1) / 2;
        // Corner of the lattice of blocks: half a piston outside the first piston's centre.
        let corner = |ci: i64, cj: i64, z: f64| {
            let p = board.to_board((i0 as f64 + ci as f64 * block as f64 - 0.5) * h, (j0 as f64 + cj as f64 * block as f64 - 0.5) * h);
            [p[0], p[1], z]
        };
        let mut index = vec![None; ni * nj];
        let mut corners = Vec::new();
        for cj in 0..nj as i64 {
            for ci in 0..ni as i64 {
                if kept(ci, cj) {
                    index[cj as usize * ni + ci as usize] = Some(corners.len());
                    corners.push([corner(ci, cj, 0.0), corner(ci + 1, cj, 0.0), corner(ci + 1, cj + 1, 0.0), corner(ci, cj + 1, 0.0)]);
                }
            }
        }
        let plate_panels = corners.len();
        if let Some([above, below]) = rim {
            let side = block as f64 * h;
            // Rows of panels about as tall as the plate's panels are wide.
            let rows = |height: f64| (height / side).round().max(1.0) as usize;
            let mut levels = Vec::new();
            (0..rows(below)).for_each(|r| levels.push((-below + r as f64 * below / rows(below) as f64, -below + (r + 1) as f64 * below / rows(below) as f64)));
            (0..rows(above)).for_each(|r| levels.push((r as f64 * above / rows(above) as f64, (r + 1) as f64 * above / rows(above) as f64)));
            for cj in 0..nj as i64 {
                for ci in 0..ni as i64 {
                    if !kept(ci, cj) {
                        continue;
                    }
                    // (neighbour, edge start, edge end), run so that the wall's normal points away from the board.
                    let edges = [((1, 0), (ci + 1, cj), (ci + 1, cj + 1)), ((-1, 0), (ci, cj + 1), (ci, cj)), ((0, 1), (ci + 1, cj + 1), (ci, cj + 1)), ((0, -1), (ci, cj), (ci + 1, cj))];
                    for ((di, dj), a, b) in edges {
                        if kept(ci + di, cj + dj) {
                            continue;
                        }
                        for &(z0, z1) in &levels {
                            corners.push([corner(a.0, a.1, z0), corner(b.0, b.1, z0), corner(b.0, b.1, z1), corner(a.0, a.1, z1)]);
                        }
                    }
                }
            }
        }
        let screen = match floor {
            Some(height) => Screen::over_floor(corners, -height),
            None => Screen::new(corners),
        };
        Unbaffled { screen, plate_panels, panel_of: ij.iter().map(|p| index[cell(p)]).collect(), block }
    }

    /// Normal velocity of every panel for the pistons' velocities `shape`: a panel carries its
    /// pistons' volume velocity, the rim stands still.
    pub fn panel_velocity(&self, shape: &[f64]) -> Vec<f64> {
        let mut v = vec![0.0; self.screen.len()];
        for (s, panel) in shape.iter().zip(&self.panel_of) {
            if let Some(p) = panel {
                v[*p] += s / (self.block * self.block) as f64;
            }
        }
        v
    }

    /// Pressure jump across every panel when the pistons move with velocities `shape` at `freq`,
    /// and the decay rate, 1/s, that the radiation gives a mode whose pistons move as `shape`
    /// with unit modal mass.
    pub fn radiate(&self, shape: &[f64], freq: f64) -> (Vec<c64>, f64) {
        let v = self.panel_velocity(shape);
        let mu = self.screen.solve(freq, &v);
        // Power the motion puts in against the pressure jump, (1/2)·Re Σ μ·v·area, over twice the
        // mode's energy 1/2.
        let power = 0.5 * (0..self.screen.len()).map(|j| mu[j].re * v[j] * self.screen.area(j)).sum::<f64>();
        (mu, power)
    }
}

/// Print the air's reaction on the plate's modes below `top` Hz (`--air-study`): the mass it
/// adds, as a share of the mode's own, the fall of the frequency that goes with it, and the
/// decay rate that radiation alone would give. None of this is in the plate model.
pub fn air_study(spacing: f64, top: f64) {
    use crate::radiation::{BLOCK, FLOOR, RIM};
    use std::f64::consts::PI;
    let board = BoardModel::new(spacing);
    let modes = crate::plate::solve(&board.grid, &board.props, crate::plate::Edge::Clamped, top);
    let moving = board.moving_nodes();
    println!("mode  Hz     | no rim: air mass  shift %  radiation 1/s | rim: air mass  shift %  radiation 1/s | rim and floor: air mass  shift %  radiation 1/s | wood 1/s");
    let screens = [Unbaffled::new(&board, BLOCK, None, None), Unbaffled::new(&board, BLOCK, Some(RIM), None), Unbaffled::new(&board, BLOCK, Some(RIM), Some(FLOOR))];
    for (m, &f) in modes.freq.iter().enumerate() {
        let pistons: Vec<f64> = moving.iter().map(|&n| modes.shapes[m][n]).collect();
        let omega = 2.0 * PI * f;
        let cells: Vec<String> = screens.iter().map(|un| {
            let v = un.panel_velocity(&pistons);
            let mu = un.screen.solve(f, &v);
            let z = (0..un.screen.len()).fold(c64::new(0.0, 0.0), |z, j| z + mu[j] * (v[j] * un.screen.area(j)));
            let mass = z.im / omega;
            format!("{mass:16.3}  {:7.1}  {:13.2}", 100.0 * ((1.0 + mass).powf(-0.5) - 1.0), 0.5 * z.re / (1.0 + mass))
        }).collect();
        println!("{m:4}  {f:6.1} | {} | {} | {} | {:.2}", cells[0], cells[1], cells[2], PI * f * crate::loss_factor(f));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radiation::{Radiator, C_AIR, RHO_AIR};
    use std::f64::consts::PI;

    /// The baffled (Rayleigh) pressure at `x` of pistons moving with velocities `shape`.
    fn baffled(rad: &Radiator, shape: &[f64], freq: f64, x: [f64; 3]) -> c64 {
        let omega = 2.0 * PI * freq;
        let mut sum = c64::new(0.0, 0.0);
        for (p, s) in rad.xy.iter().zip(shape) {
            let r = ((x[0] - p[0]).powi(2) + (x[1] - p[1]).powi(2) + x[2] * x[2]).sqrt();
            sum += c64::new((omega / C_AIR * r).cos(), -(omega / C_AIR * r).sin()) * (s / r);
        }
        c64::new(0.0, omega * RHO_AIR / (2.0 * PI) * rad.area) * sum
    }

    fn coarse() -> (BoardModel, Radiator, Vec<f64>) {
        let board = BoardModel::new(0.05);
        let moving = board.moving_nodes();
        let rad = Radiator { xy: moving.iter().map(|&n| board.node_board_xy(n)).collect(), area: 0.05 * 0.05, mics: crate::radiation::default_mics() };
        let ones = vec![1.0; moving.len()];
        (board, rad, ones)
    }

    fn db(a: c64, b: c64) -> f64 {
        20.0 * (a.norm() / b.norm()).log10()
    }

    #[test]
    fn the_panels_carry_the_pistons_volume_velocity() {
        let (board, rad, ones) = coarse();
        let un = Unbaffled::new(&board, 2, None, None);
        assert_eq!(un.plate_panels, un.screen.len());
        let v = un.panel_velocity(&ones);
        let volume: f64 = (0..un.screen.len()).map(|j| v[j] * un.screen.area(j)).sum();
        let pistons = rad.xy.len() as f64 * rad.area;
        assert!((volume / pistons - 1.0).abs() < 0.02, "panels {volume} m³/s, pistons {pistons} m³/s");
        assert!((0..un.screen.len()).all(|j| (un.screen.area(j) - 0.01).abs() < 1.0e-9), "panels of 0.1 m");
        assert!(v.iter().all(|x| *x > 0.49 && *x < 1.01), "a kept block has at least half its pistons");
    }

    #[test]
    fn the_board_alone_is_a_dipole_from_its_plane_and_nearly_baffled_from_above() {
        // The whole board moving in phase at 60 Hz. A point at the pianist's head, near the
        // board's plane where its two faces cancel, hears much less than a board in a wall would
        // give, and a point 0.6 m over the board is screened from the back wave by the board
        // itself.
        let (board, rad, ones) = coarse();
        let un = Unbaffled::new(&board, 2, None, None);
        let mu = un.radiate(&ones, 60.0).0;
        let ratio = |x: [f64; 3]| db(un.screen.field(&mu, 60.0, x), baffled(&rad, &ones, 60.0, x));
        let (head, over) = (ratio([0.7, -0.75, 0.45]), ratio([0.6, 0.9, 0.6]));
        assert!((-25.0..-8.0).contains(&head), "at the pianist's head {head} dB");
        assert!((-10.0..0.0).contains(&over), "over the board {over} dB");
        assert!(over > head + 4.0);
    }

    #[test]
    fn a_floor_under_the_board_fills_in_the_low_modes_at_the_pianists_ears() {
        // The board in its rim, all in phase. The pianist's head is near the plane of the board,
        // where its two faces nearly cancel; the board's twin under the floor is seen from there
        // well off its plane and moves the other way. While the wavelength is long against the
        // height the twin cancels part of what is left (30 Hz: 7 dB less on this mesh); from 60 Hz
        // up the twin's path is long enough to add (3.6, 6.7 and 4.8 dB at 60, 100 and 150 Hz).
        let (board, _rad, ones) = coarse();
        let (free, floor) = (Unbaffled::new(&board, 2, Some([0.16, 0.16]), None), Unbaffled::new(&board, 2, Some([0.16, 0.16]), Some(0.85)));
        assert_eq!(free.screen.len(), floor.screen.len());
        let head = [0.7, -0.75, 0.45];
        let gain = |freq: f64| db(floor.screen.field(&floor.radiate(&ones, freq).0, freq, head), free.screen.field(&free.radiate(&ones, freq).0, freq, head));
        let (g30, g60, g100, g150) = (gain(30.0), gain(60.0), gain(100.0), gain(150.0));
        assert!((-12.0..-3.0).contains(&g30) && g60 > 1.0 && g100 > 3.0 && g150 > 1.0, "floor at 30, 60, 100, 150 Hz: {g30:.1} {g60:.1} {g100:.1} {g150:.1} dB");
    }

    #[test]
    fn radiation_takes_from_a_mode_the_power_that_leaves_through_a_far_sphere() {
        // A mode of unit modal mass moving with velocity amplitude 1 holds the energy 1/2, so
        // its amplitude falls at the rate P/(2·1/2) = P, the power it radiates. That power is
        // counted here far away, where it is |p|²/(2ρc) through a sphere (over a floor, through
        // the half above it), and must be what `radiate` reports from the board's own motion.
        let (board, _rad, ones) = coarse();
        for (floor, freq) in [(None, 90.0), (None, 250.0), (Some(0.85), 90.0), (Some(0.85), 250.0)] {
            let un = Unbaffled::new(&board, 2, Some([0.16, 0.16]), floor);
            let (mu, rate) = un.radiate(&ones, freq);
            let (r, rows, cols) = (40.0, 30, 40);
            let mut far = 0.0;
            // Rings of the sphere from its lowest point over the floor (or its bottom) to the top.
            let lowest = floor.map_or(-1.0, |h| -h / r);
            for a in 0..rows {
                let cos = lowest + (a as f64 + 0.5) * (1.0 - lowest) / rows as f64;
                let sin = (1.0 - cos * cos).sqrt();
                for b in 0..cols {
                    let phi = (b as f64 + 0.5) * 2.0 * PI / cols as f64;
                    let p = un.screen.field(&mu, freq, [0.7 + r * sin * phi.cos(), 0.9 + r * sin * phi.sin(), r * cos]);
                    far += p.norm_sqr() / (2.0 * RHO_AIR * C_AIR) * r * r * ((1.0 - lowest) / rows as f64) * (2.0 * PI / cols as f64);
                }
            }
            // Far over near: 0.998 and 0.978 without the floor, 1.000 and 0.987 over it.
            assert!(rate > 0.0 && (far / rate - 1.0).abs() < 0.05, "floor {floor:?}, {freq} Hz: {rate} 1/s from the board, {far} W far away");
        }
    }

    #[test]
    fn a_rim_stands_on_the_outline_and_lengthens_the_way_round() {
        let (board, _rad, ones) = coarse();
        let bare = Unbaffled::new(&board, 2, None, None);
        let rim = Unbaffled::new(&board, 2, Some([0.16, 0.16]), None);
        assert_eq!(rim.plate_panels, bare.screen.len());
        // 0.16 m in panels of 0.1 m: two rows above and two below, 0.08 m tall.
        let wall = rim.screen.len() - rim.plate_panels;
        assert!(wall > 0 && wall % 4 == 0, "{wall} wall panels");
        assert!((rim.plate_panels..rim.screen.len()).all(|j| (rim.screen.area(j) - 0.008).abs() < 1.0e-9));
        // The wall's area is the outline's length times its height. The wall follows the blocks'
        // edges, a staircase along the grain, so it is longer than the true outline (6.1 m) by
        // up to √2; its steps are far shorter than any wavelength it is used for.
        let length = wall as f64 * 0.008 / 0.32;
        assert!((6.1..6.1 * 2.0f64.sqrt()).contains(&length), "outline {length} m");
        assert!(rim.panel_velocity(&ones)[rim.plate_panels..].iter().all(|v| *v == 0.0));
        let at = |un: &Unbaffled, x: [f64; 3]| un.screen.field(&un.radiate(&ones, 60.0).0, 60.0, x).norm();
        for x in [[0.7, -0.75, 0.45], [0.6, 0.9, 0.6], [0.7, -3.0, 0.0]] {
            assert!(at(&rim, x) > 1.2 * at(&bare, x), "the rim raises the level at {x:?}");
        }
    }
}

/// Prints (`--unbaffled-study`) the evidence for where the solver changes from the unbaffled
/// board to the board in a wall, on the mesh that ships, with every mode at the frequency the
/// damped strings leave it: the board in its rim against the Rayleigh sum, the same over the
/// floor (the step the change-over then makes at each pair), the floor's part on its own, the
/// panel size, and for every mode in the cross-fade band the phase between the two laws' sums
/// at each microphone with what a straight mean of them would have lost.
pub fn study(spacing: f64, top: f64, mics: crate::radiation::Mics) {
    use crate::radiation::{apart, baffled_share, rayleigh_sums, unbaffled_sums, Radiator, Sums, BAFFLED_ABOVE, BLOCK, FLOOR, RIM, UNBAFFLED_BELOW};
    let board = BoardModel::new(spacing);
    let modes = crate::plate::solve(&board.grid, &board.props, crate::plate::Edge::Clamped, top);
    let moving = board.moving_nodes();
    let rad = Radiator { xy: moving.iter().map(|&n| board.node_board_xy(n)).collect(), area: spacing * spacing, mics };
    let screens = [
        ("rim", Unbaffled::new(&board, BLOCK, Some(RIM), None), 1),
        ("rim and floor", Unbaffled::new(&board, BLOCK, Some(RIM), Some(FLOOR)), 1),
        ("rim and floor, coarser", Unbaffled::new(&board, BLOCK + 1, Some(RIM), Some(FLOOR)), 6),
    ];
    for (name, screen, every) in &screens {
        println!("{name}: {} panels ({} on the plate) of {:.2} m, every {every}. mode", screen.screen.len(), screen.plate_panels, screen.block as f64 * spacing);
    }
    struct Row {
        f: f64,
        ray: Sums,
        un: [Option<(Sums, f64)>; 3],
    }
    let mut rows = Vec::new();
    for (m, &f) in modes.freq.iter().enumerate() {
        let pistons: Vec<f64> = moving.iter().map(|&n| modes.shapes[m][n]).collect();
        let un = std::array::from_fn(|c| (m % screens[c].2 == 0).then(|| unbaffled_sums(&rad, &screens[c].1, &pistons, f)));
        rows.push(Row { f, ray: rayleigh_sums(&rad, &pistons, f), un });
    }
    rows.sort_by(|a, b| a.f.total_cmp(&b.f));
    let power = |s: &Sums| -> [f64; 6] { std::array::from_fn(|i| s[i / 2][i % 2].0.powi(2) + s[i / 2][i % 2].1.powi(2)) };
    let edges = [0.0, 100.0, 150.0, 200.0, 250.0, 300.0, 350.0, 400.0, 500.0, 600.0, 700.0, 800.0, 1000.0, 1300.0];
    // Level of one law against another, band by band: over all six microphones, then per pair.
    let table = |title: &str, num: &dyn Fn(&Row) -> Option<[f64; 6]>, den: &dyn Fn(&Row) -> Option<[f64; 6]>| {
        println!("\n{title}");
        println!("  band Hz      modes  mean dB  scatter dB  power dB | Player, Close, Room: mean dB | power dB");
        for band in edges.windows(2) {
            let sel: Vec<([f64; 6], [f64; 6])> = rows.iter().filter(|r| r.f >= band[0] && r.f < band[1]).filter_map(|r| Some((num(r)?, den(r)?))).collect();
            if sel.is_empty() {
                continue;
            }
            let diffs: Vec<[f64; 6]> = sel.iter().map(|(n, d)| std::array::from_fn(|i| 10.0 * (n[i] / d[i]).log10())).collect();
            let all: Vec<f64> = diffs.iter().flatten().copied().collect();
            let mean = all.iter().sum::<f64>() / all.len() as f64;
            let scatter = (all.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / all.len() as f64).sqrt();
            let total = |pick: &dyn Fn(usize) -> bool| {
                let (n, d) = sel.iter().fold((0.0, 0.0), |a, (n, d)| (a.0 + (0..6).filter(|i| pick(*i)).map(|i| n[i]).sum::<f64>(), a.1 + (0..6).filter(|i| pick(*i)).map(|i| d[i]).sum::<f64>()));
                10.0 * (n / d).log10()
            };
            let means: Vec<String> = (0..3).map(|s| format!("{:+5.1}", diffs.iter().map(|d| 0.5 * (d[2 * s] + d[2 * s + 1])).sum::<f64>() / diffs.len() as f64)).collect();
            let powers: Vec<String> = (0..3).map(|s| format!("{:+5.1}", total(&|i| i / 2 == s))).collect();
            println!("  {:4.0}-{:4.0}  {:5}  {:+7.1}  {:10.1}  {:+8.1} | {} | {}", band[0], band[1], sel.len(), mean, scatter, total(&|_| true), means.join(" "), powers.join(" "));
        }
    };
    let ray = |r: &Row| Some(power(&r.ray));
    let un = |c: usize| move |r: &Row| r.un[c].as_ref().map(|u| power(&u.0));
    table("The board in its rim against the board in a wall (no floor in either):", &un(0), &ray);
    table("The board in its rim over the floor against the board in a wall (the two laws as the solver has them):", &un(1), &ray);
    table("The floor's part: the board in its rim over the floor against the same without it:", &un(1), &un(0));
    table("Panel size: panels a half wider against the panels that ship (both with rim and floor), every 6th mode:", &un(2), &un(1));
    println!("\nRadiation's decay rate over the floor against without it, per band: mean ratio");
    for band in edges.windows(2) {
        let r: Vec<f64> = rows.iter().filter(|r| r.f >= band[0] && r.f < band[1]).map(|r| r.un[1].as_ref().unwrap().1 / r.un[0].as_ref().unwrap().1).collect();
        if !r.is_empty() {
            println!("  {:4.0}-{:4.0}  {:5.2} ({:.2} to {:.2})", band[0], band[1], r.iter().sum::<f64>() / r.len() as f64, r.iter().copied().fold(f64::MAX, f64::min), r.iter().copied().fold(0.0, f64::max));
        }
    }
    // The cross-fade band, mode by mode.
    println!("\nCross-fade band {UNBAFFLED_BELOW:.0}-{BAFFLED_ABOVE:.0} Hz: phase from the unbaffled board's sum to the Rayleigh sum, degrees, at Player L R, Close L R, Room L R;");
    println!("then the most a straight mean of the two complex sums would have lost against the blend at any of the six, dB");
    let (mut count, mut beyond_90, mut beyond_150, mut worst, mut lost_3, mut lost_10) = (0, 0, 0, 0.0f64, 0, 0);
    for r in rows.iter().filter(|r| r.f > UNBAFFLED_BELOW && r.f < BAFFLED_ABOVE) {
        let w = baffled_share(r.f);
        let low = &r.un[1].as_ref().unwrap().0;
        let cells: Vec<(f64, f64)> = (0..6).map(|i| apart(low[i / 2][i % 2], r.ray[i / 2][i % 2], w)).collect();
        let deepest = cells.iter().map(|c| c.1).fold(0.0, f64::min);
        count += 6;
        beyond_90 += cells.iter().filter(|c| c.0.abs() > 90.0).count();
        beyond_150 += cells.iter().filter(|c| c.0.abs() > 150.0).count();
        lost_3 += cells.iter().filter(|c| c.1 < -3.0).count();
        lost_10 += cells.iter().filter(|c| c.1 < -10.0).count();
        worst = worst.min(deepest);
        println!("  {:6.1} Hz  share {:4.2} | {} | {:+6.1}", r.f, w, cells.iter().map(|c| format!("{:+5.0}", c.0)).collect::<Vec<_>>().join(" "), deepest);
    }
    println!("  of {count} sums (modes x microphones): {beyond_90} more than 90 degrees apart, {beyond_150} more than 150; a straight mean would have lost more than 3 dB at {lost_3}, more than 10 dB at {lost_10}, at most {worst:.1} dB");
}
