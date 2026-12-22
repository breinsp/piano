//! The piano soundboard as a plate: outline, tapered thickness, ribs and bridges.

use crate::plate::{Grid, Props, Spring};
use piano_engine::geometry::{agraffe_xy, bridge_xy, inside_outline, key_nodes, node_key, BASS_NODES, FIRST_PLAIN_KEY, GRAIN_ANGLE, N_KEYS, OUTLINE};
use piano_engine::kernels::NODES;
use piano_engine::Instrument;

// Sitka spruce: soundboard panel and ribs.
pub const SPRUCE_EL: f64 = 11.5e9;
pub const SPRUCE_ER: f64 = 0.72e9;
pub const SPRUCE_GLR: f64 = 0.70e9;
pub const SPRUCE_NU_LR: f64 = 0.38;
pub const SPRUCE_RHO: f64 = 420.0;
/// Panel thickness at the rim and in the middle, m.
pub const THICKNESS_RIM: f64 = 0.006;
pub const THICKNESS_CENTRE: f64 = 0.009;
/// Distance from the rim at which the panel reaches full thickness, m.
pub const TAPER: f64 = 0.30;
// Ribs, glued across the grain.
pub const RIB_WIDTH: f64 = 0.025;
/// Effective uniform rib height, m. It stands in for tapered ribs plus the crown and
/// downbearing stiffening this model leaves out. With the strings' stiffness at the bridge
/// (`add_strings`) the first modes come out at 64.6, 87.3, 114.5 and 124.3 Hz; the damped
/// strings' inertia, which the engine adds, takes about 2 % off that. Measured on strung concert grands: "around 60 Hz" for the
/// first (Conklin, "Piano design factors") and 62, 90, 105, 127 Hz on a 2.90 m grand (Wogram;
/// both in Five lectures on the acoustics of the piano, KTH, 1990). The 0.018 m first planned
/// gives 59.5, 76.6 and 83.1 Hz before the strings' inertia: only the first fits. Without the
/// strings the board has 40.5 Hz, under the 45 to 49 Hz measured on unstrung boards.
pub const RIB_HEIGHT: f64 = 0.028;
pub const RIB_SPACING: f64 = 0.125;
// Bridges, hard maple.
pub const MAPLE_E: f64 = 12.6e9;
pub const MAPLE_RHO: f64 = 705.0;
pub const BRIDGE_WIDTH: f64 = 0.035;
pub const BRIDGE_HEIGHT: f64 = 0.035;
/// Width of panel that bends with a bridge, beyond the bridge's own width: the smaller of 20
/// panel thicknesses (plate buckling) and 0.1 of the beam's length (shear lag), the limits for a
/// thin glued flange whose grain runs along the web (EN 1995-1-1, Eurocode 5, 9.1.2, Table 9.1).
pub const BRIDGE_FLANGE_PER_THICKNESS: f64 = 20.0;
pub const BRIDGE_FLANGE_PER_LENGTH: f64 = 0.1;

/// The spruce panel's Young's modulus along a direction whose cosine to the grain squared is `c2`,
/// Pa: 1/E = c⁴/E_L + s⁴/E_R + (1/G_LR − 2ν_LR/E_L)·s²c².
pub fn panel_modulus(c2: f64) -> f64 {
    let s2 = 1.0 - c2;
    1.0 / (c2 * c2 / SPRUCE_EL + s2 * s2 / SPRUCE_ER + (1.0 / SPRUCE_GLR - 2.0 * SPRUCE_NU_LR / SPRUCE_EL) * s2 * c2)
}

/// Bending stiffness a bridge adds to the panel under it, N·m², on a panel `t` thick whose modulus
/// along the bridge is `e_panel`, for a bridge `length` long. Bridge and a strip of panel
/// `BRIDGE_WIDTH` + min(`BRIDGE_FLANGE_PER_THICKNESS`·t, `BRIDGE_FLANGE_PER_LENGTH`·length) wide
/// bend together about their shared neutral axis (a T-beam); the strip's bending about its own
/// mid-plane is left out, as the plate carries it already.
pub fn bridge_stiffness(t: f64, e_panel: f64, length: f64) -> f64 {
    let (w, h) = (BRIDGE_WIDTH, BRIDGE_HEIGHT);
    let flange = w + (BRIDGE_FLANGE_PER_THICKNESS * t).min(BRIDGE_FLANGE_PER_LENGTH * length);
    let (ea_bridge, ea_flange) = (MAPLE_E * w * h, e_panel * flange * t);
    // Heights over the panel's mid-plane: the bridge's centre, and the shared axis.
    let zb = 0.5 * (t + h);
    let axis = ea_bridge * zb / (ea_bridge + ea_flange);
    MAPLE_E * w * h.powi(3) / 12.0 + ea_bridge * (zb - axis).powi(2) + ea_flange * axis * axis
}

/// Length of string behind the bridge, from the bridge pins to where it is next held (duplex bar
/// or hitch pin), m, for key index `key` (0 = A0) of speaking length `length`. No published
/// figures were found. Piano technicians' figures (PTG forum) give, for one scale, the speaking
/// length divided by 1.0 (keys 79-88, counted from 1), 1.5 (69-78), 2.0 (60-68) and 2.5 (51-59),
/// and a quarter of the speaking length on other pianos; below key 51 that quarter is taken, at
/// most 0.25 m, the clear board behind the bass bridge at A1 (see `the_bass_bridge_stands_...`).
pub fn back_length(key: usize, length: f64) -> f64 {
    match key + 1 {
        79.. => length,
        69..=78 => length / 1.5,
        60..=68 => length / 2.0,
        51..=59 => length / 2.5,
        _ => (0.25 * length).min(0.25),
    }
}

pub struct BoardModel {
    pub grid: Grid,
    pub props: Props,
    /// Unit vector along the grain (the grid's x axis) in board coordinates.
    grain: [f64; 2],
    /// Along-grain and across-grain coordinates of grid node (0, 0).
    origin: [f64; 2],
}

/// Distance from a point to the soundboard's edge, m.
fn rim_distance(p: [f64; 2]) -> f64 {
    let mut best = f64::MAX;
    for i in 0..OUTLINE.len() {
        let (a, b) = (OUTLINE[i], OUTLINE[(i + 1) % OUTLINE.len()]);
        let (ax, ay) = (a[0] as f64, a[1] as f64);
        let (ex, ey) = (b[0] as f64 - ax, b[1] as f64 - ay);
        let t = (((p[0] - ax) * ex + (p[1] - ay) * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        let (dx, dy) = (p[0] - ax - t * ex, p[1] - ay - t * ey);
        best = best.min((dx * dx + dy * dy).sqrt());
    }
    best
}

/// Panel thickness at board point `p`, m: thin at the rim, full from `TAPER` in.
fn thickness(p: [f64; 2]) -> f64 {
    THICKNESS_RIM + (THICKNESS_CENTRE - THICKNESS_RIM) * (rim_distance(p) / TAPER).min(1.0)
}

/// Unit vector in the board's plane, square to the strings of (fractional) key `key`: the
/// direction of a string's second polarisation, turned a quarter to the left of the string's
/// run from agraffe to bridge.
pub fn across_strings(key: f32) -> [f64; 2] {
    let [x, y] = along_strings(key);
    [-y, x]
}

/// Unit vector in the board's plane along the strings of (fractional) key `key`, from the agraffe
/// to the bridge.
pub fn along_strings(key: f32) -> [f64; 2] {
    let (a, b) = (agraffe_xy(key), bridge_xy(key));
    let (dx, dy) = ((b[0] - a[0]) as f64, (b[1] - a[1]) as f64);
    let len = (dx * dx + dy * dy).sqrt();
    [dx / len, dy / len]
}

/// A motion of the bridge, given at any key, as node values for the engine.
///
/// The engine hangs each key between two of its `NODES` nodes and takes the weighted mean of
/// their motion. On the long bridge the nodes stand six keys apart, 31 cm in the tenor and 9 cm
/// in the treble, and from about 1 kHz up the board's waves are no longer than that. The mean of
/// two unrelated values has between half and all of their power, two thirds over the keys: the
/// strings felt too stiff a bridge and drove the board too weakly (by 1.1 to 1.3 in power below
/// 1 kHz, by 1.4 to 1.5 from 1 to 3 kHz). Which key a short wave lifts most is lost with so few
/// nodes; how strongly it lifts them need not be. Each bridge's nodes are scaled so that the mean
/// square over its keys is the one at the keys' own bridge points.
fn as_the_keys_feel_it(motion: impl Fn(f32) -> f64) -> [f32; NODES] {
    let mut nodes: [f64; NODES] = std::array::from_fn(|j| motion(node_key(j)));
    for (bridge, keys) in [(0..BASS_NODES, 0..FIRST_PLAIN_KEY), (BASS_NODES..NODES, FIRST_PLAIN_KEY..N_KEYS)] {
        let (mut seen, mut own) = (0.0, 0.0);
        for key in keys {
            let (a, b, wa, wb) = key_nodes(key);
            seen += (wa as f64 * nodes[a] + wb as f64 * nodes[b]).powi(2);
            own += motion(key as f32).powi(2);
        }
        if seen > 0.0 {
            nodes[bridge].iter_mut().for_each(|v| *v *= (own / seen).sqrt());
        }
    }
    nodes.map(|v| v as f32)
}

impl BoardModel {
    pub fn new(spacing: f64) -> Self {
        let grain = [(GRAIN_ANGLE as f64).cos(), (GRAIN_ANGLE as f64).sin()];
        // Bounding box of the outline in grain coordinates.
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in OUTLINE {
            let (x, y) = (p[0] as f64, p[1] as f64);
            let q = [x * grain[0] + y * grain[1], -x * grain[1] + y * grain[0]];
            for a in 0..2 {
                lo[a] = lo[a].min(q[a]);
                hi[a] = hi[a].max(q[a]);
            }
        }
        // Two spare rows of fixed nodes all round.
        let origin = [lo[0] - 2.0 * spacing, lo[1] - 2.0 * spacing];
        let nx = ((hi[0] - origin[0]) / spacing).ceil() as usize + 3;
        let ny = ((hi[1] - origin[1]) / spacing).ceil() as usize + 3;
        let n = nx * ny;
        let mut model = BoardModel {
            grid: Grid { nx, ny, h: spacing, inside: vec![false; n] },
            props: Props { dx: vec![0.0; n], dy: vec![0.0; n], d1: vec![0.0; n], dxy: vec![0.0; n], mass: vec![0.0; n], springs: vec![] },
            grain,
            origin,
        };

        let nu_rl = SPRUCE_NU_LR * SPRUCE_ER / SPRUCE_EL;
        let denom = 12.0 * (1.0 - SPRUCE_NU_LR * nu_rl);
        for j in 0..ny {
            for i in 0..nx {
                let node = model.grid.idx(i, j);
                let p = model.to_board(i as f64 * spacing, j as f64 * spacing);
                model.grid.inside[node] = inside_outline([p[0] as f32, p[1] as f32]);
                let t = thickness(p);
                let t3 = t * t * t;
                model.props.dx[node] = SPRUCE_EL * t3 / denom;
                model.props.dy[node] = SPRUCE_ER * t3 / denom;
                model.props.d1[node] = nu_rl * SPRUCE_EL * t3 / denom;
                model.props.dxy[node] = SPRUCE_GLR * t3 / 12.0;
                model.props.mass[node] = SPRUCE_RHO * t;
            }
        }

        // Ribs: straight beams across the grain.
        let rib_ei = SPRUCE_EL * RIB_WIDTH * RIB_HEIGHT.powi(3) / 6.0;
        let rib_mass = SPRUCE_RHO * RIB_WIDTH * RIB_HEIGHT;
        let (length, width) = ((nx - 1) as f64 * spacing, (ny - 1) as f64 * spacing);
        let mut x = 0.5 * RIB_SPACING;
        while x < length {
            model.add_beam(&[(x, 0.0), (x, width)], &|_, _| rib_ei, rib_mass);
            x += RIB_SPACING;
        }

        // Bridges: beams along the lines where the strings cross.
        let bridge_mass = MAPLE_RHO * BRIDGE_WIDTH * BRIDGE_HEIGHT;
        let line = |model: &BoardModel, from: usize, to: usize| -> Vec<(f64, f64)> {
            (from..=to)
                .map(|key| {
                    let p = bridge_xy(key as f32);
                    model.to_grid([p[0] as f64, p[1] as f64])
                })
                .collect()
        };
        let bass = line(&model, 0, FIRST_PLAIN_KEY - 1);
        let long = line(&model, FIRST_PLAIN_KEY, N_KEYS - 1);
        for bridge in [bass, long] {
            let length: f64 = bridge.windows(2).map(|s| (s[1].0 - s[0].0).hypot(s[1].1 - s[0].1)).sum();
            model.add_beam(&bridge, &|c2, t| bridge_stiffness(t, panel_modulus(c2), length), bridge_mass);
        }
        model.add_strings(&Instrument::concert_grand());
        model
    }

    /// The strings' hold on the bridge. A string of tension T moved sideways at the bridge by u
    /// pulls back with T·u/L through its speaking length and T·u/L_back through its back length.
    /// The engine couples the strings to the board by their modes relative to the bridge, which
    /// carry their inertia and resonances but not this static stiffness, so it belongs to the board.
    fn add_strings(&mut self, grand: &Instrument) {
        let h = self.grid.h;
        for (key, note) in grand.notes.iter().enumerate() {
            let k = note.n_strings as f64 * note.tension * (1.0 / note.length + 1.0 / back_length(key, note.length));
            let p = bridge_xy(key as f32);
            let (gx, gy) = self.to_grid([p[0] as f64, p[1] as f64]);
            let (fx, fy) = (gx / h, gy / h);
            let (i, j) = (fx.floor() as usize, fy.floor() as usize);
            let (tx, ty) = (fx - i as f64, fy - j as f64);
            let g = &self.grid;
            self.props.springs.push(Spring {
                nodes: [g.idx(i, j), g.idx(i + 1, j), g.idx(i, j + 1), g.idx(i + 1, j + 1)],
                weights: [(1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty],
                k,
            });
        }
    }

    /// Board coordinates to grid coordinates (metres from node (0, 0)).
    pub fn to_grid(&self, p: [f64; 2]) -> (f64, f64) {
        let along = p[0] * self.grain[0] + p[1] * self.grain[1];
        let across = -p[0] * self.grain[1] + p[1] * self.grain[0];
        (along - self.origin[0], across - self.origin[1])
    }

    pub fn to_board(&self, gx: f64, gy: f64) -> [f64; 2] {
        let (along, across) = (gx + self.origin[0], gy + self.origin[1]);
        [along * self.grain[0] - across * self.grain[1], along * self.grain[1] + across * self.grain[0]]
    }

    /// Indices of the nodes that can move.
    /// A plate shape at the board point `p`, m.
    pub fn sample(&self, shape: &[f64], p: [f32; 2]) -> f64 {
        let (gx, gy) = self.to_grid([p[0] as f64, p[1] as f64]);
        crate::plate::sample(&self.grid, shape, gx, gy)
    }

    /// A plate shape at the bridge nodes, as strong as the keys feel it (`as_the_keys_feel_it`).
    pub fn at_bridge(&self, shape: &[f64]) -> [f32; NODES] {
        as_the_keys_feel_it(|key| self.sample(shape, bridge_xy(key)))
    }

    /// How far a plate shape moves the end of key `key`'s strings across the strings, m.
    ///
    /// The bridge is glued on the panel and its cross-section stays square to the panel's
    /// mid-plane (the plate model's own assumption), so where the board turns by its slope the
    /// bridge's top, where the strings bear, moves sideways by (height above the mid-plane) ×
    /// (slope). Across the strings that is the second polarisation's direction. The slope is the
    /// central difference over one grid spacing either way, about the bridge's own width.
    pub fn rocking(&self, shape: &[f64], key: f32) -> f64 {
        self.tipping(shape, key, across_strings(key))
    }

    /// How far a plate shape moves the end of key `key`'s strings along the strings, away from the
    /// agraffe, m: `rocking` in the strings' own direction. Where the board rises towards the
    /// string's far side, the bridge's top leans back.
    pub fn rolling(&self, shape: &[f64], key: f32) -> f64 {
        -self.tipping(shape, key, along_strings(key))
    }

    /// Height of the strings above the panel's mid-plane at key `key`'s bridge point, times the
    /// slope of a plate shape there in the direction `e`.
    fn tipping(&self, shape: &[f64], key: f32, e: [f64; 2]) -> f64 {
        let p = bridge_xy(key).map(|v| v as f64);
        let d = self.grid.h;
        let at = |s: f64| self.sample(shape, [(p[0] + s * e[0]) as f32, (p[1] + s * e[1]) as f32]);
        let lever = BRIDGE_HEIGHT + 0.5 * thickness(p);
        lever * (at(d) - at(-d)) / (2.0 * d)
    }

    /// `rocking` at the bridge nodes, as strong as the keys feel it (`as_the_keys_feel_it`).
    pub fn rocking_at_bridge(&self, shape: &[f64]) -> [f32; NODES] {
        as_the_keys_feel_it(|key| self.rocking(shape, key))
    }

    /// `rolling` at the bridge nodes, as strong as the keys feel it (`as_the_keys_feel_it`).
    pub fn rolling_at_bridge(&self, shape: &[f64]) -> [f32; NODES] {
        as_the_keys_feel_it(|key| self.rolling(shape, key))
    }

    pub fn moving_nodes(&self) -> Vec<usize> {
        (0..self.grid.len()).filter(|n| self.grid.inside[*n]).collect()
    }

    /// Board coordinates of a grid node.
    pub fn node_board_xy(&self, n: usize) -> [f64; 2] {
        let (i, j) = (n % self.grid.nx, n / self.grid.nx);
        self.to_board(i as f64 * self.grid.h, j as f64 * self.grid.h)
    }

    /// Spread a beam along `points` (grid coordinates) over the nodes it passes:
    /// bending stiffness `ei` (N·m²) about its own axis and mass `rho_a` (kg/m).
    /// A beam along `points` (grid coordinates), of bending stiffness `ei(c2, t)`, N·m², where it
    /// runs at cos² `c2` to the grain over a panel `t` thick, and mass `rho_a` kg/m.
    fn add_beam(&mut self, points: &[(f64, f64)], ei: &dyn Fn(f64, f64) -> f64, rho_a: f64) {
        let h = self.grid.h;
        for seg in points.windows(2) {
            let (dx, dy) = (seg[1].0 - seg[0].0, seg[1].1 - seg[0].1);
            let len = (dx * dx + dy * dy).sqrt();
            if len == 0.0 {
                continue;
            }
            let (c2, s2) = ((dx / len).powi(2), (dy / len).powi(2));
            let steps = (len / (0.25 * h)).ceil() as usize;
            let ds = len / steps as f64;
            for q in 0..steps {
                let u = (q as f64 + 0.5) / steps as f64;
                let (x, y) = (seg[0].0 + u * dx, seg[0].1 + u * dy);
                let (i, j) = ((x / h).round() as usize, (y / h).round() as usize);
                if i >= self.grid.nx || j >= self.grid.ny {
                    continue;
                }
                let n = self.grid.idx(i, j);
                if !self.grid.inside[n] {
                    continue;
                }
                // A length ds of beam, smeared over one cell of area h².
                let k = ei(c2, thickness(self.to_board(x, y))) * ds / (h * h);
                self.props.dx[n] += k * c2 * c2;
                self.props.dy[n] += k * s2 * s2;
                self.props.d1[n] += k * c2 * s2;
                self.props.dxy[n] += k * c2 * s2;
                self.props.mass[n] += rho_a * ds / (h * h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use piano_engine::geometry::node_xy;
    use piano_engine::Instrument;

    #[test]
    fn grid_covers_the_board() {
        let m = BoardModel::new(0.05);
        let area = m.moving_nodes().len() as f64 * 0.05 * 0.05;
        assert!((area - 2.26).abs() < 0.15, "area {area}");
        let p = [0.7, 0.9];
        let (gx, gy) = m.to_grid(p);
        let q = m.to_board(gx, gy);
        assert!((q[0] - p[0]).abs() < 1.0e-12 && (q[1] - p[1]).abs() < 1.0e-12);
        let (nx, ny) = (m.grid.nx, m.grid.ny);
        for i in 0..nx {
            assert!(!m.grid.inside[m.grid.idx(i, 0)] && !m.grid.inside[m.grid.idx(i, ny - 1)]);
        }
        for j in 0..ny {
            assert!(!m.grid.inside[m.grid.idx(0, j)] && !m.grid.inside[m.grid.idx(nx - 1, j)]);
        }
        let n = m.moving_nodes()[0];
        assert!(piano_engine::geometry::inside_outline(m.node_board_xy(n).map(|v| v as f32)));
    }

    #[test]
    fn the_bass_bridge_stands_as_far_from_the_rim_as_a_concert_grands() {
        // Overs (1998): at A1, the clear soundboard between the bass bridge and the inner rim is
        // 250 mm on the Steinway D, and should be at least 175 mm.
        let a1 = 12.0;
        let p = bridge_xy(a1);
        let clear = rim_distance([p[0] as f64, p[1] as f64]) - 0.5 * BRIDGE_WIDTH;
        assert!((clear - 0.25).abs() < 0.01, "clear board at A1 {clear} m");
    }

    #[test]
    fn the_strings_hold_the_bridge_with_their_tension() {
        // Every string pulls the bridge back towards its rest line through its speaking length and its
        // back length: k = T·(1/L + 1/L_back) per string, one spring per key at its bridge point.
        let m = BoardModel::new(0.05);
        let grand = Instrument::concert_grand();
        assert_eq!(m.props.springs.len(), N_KEYS);
        let expected: f64 = grand.notes.iter().map(|n| n.n_strings as f64 * n.tension * (1.0 / n.length + 1.0 / back_length(n.midi as usize - 21, n.length))).sum();
        let total: f64 = m.props.springs.iter().map(|s| s.k).sum();
        assert!((total / expected - 1.0).abs() < 1.0e-12, "{total} N/m against {expected}");
        assert!(total > 1.5e6 && total < 4.0e6, "{total} N/m");
        for (key, s) in m.props.springs.iter().enumerate() {
            assert!((s.weights.iter().sum::<f64>() - 1.0).abs() < 1.0e-12);
            // The weights place the spring at the key's bridge point.
            let p = bridge_xy(key as f32);
            let (gx, gy) = m.to_grid([p[0] as f64, p[1] as f64]);
            let at: (f64, f64) = s.nodes.iter().zip(&s.weights).fold((0.0, 0.0), |a, (&n, &w)| {
                let (i, j) = (n % m.grid.nx, n / m.grid.nx);
                (a.0 + w * i as f64 * m.grid.h, a.1 + w * j as f64 * m.grid.h)
            });
            assert!((at.0 - gx).abs() < 1.0e-9 && (at.1 - gy).abs() < 1.0e-9, "key {key}");
        }
    }

    #[test]
    fn the_strings_ends_move_across_the_strings_by_the_bridges_height_times_the_boards_slope() {
        // The bridge stands on the board and rocks with it: a cross-section that stays square
        // to the panel's mid-plane tips its top, where the strings bear, by (height above the
        // mid-plane) × (slope). A board tilted as a plane, w = a·x + b·y, has the same slope
        // everywhere, so every node's value is that height times the slope across its strings.
        let m = BoardModel::new(0.05);
        let (a, b) = (0.3, -0.7);
        let shape: Vec<f64> = (0..m.grid.len()).map(|n| { let p = m.node_board_xy(n); a * p[0] + b * p[1] }).collect();
        for j in 0..NODES {
            let key = piano_engine::geometry::node_key(j);
            let e = across_strings(key);
            let along = { let (p, q) = (piano_engine::geometry::agraffe_xy(key), bridge_xy(key)); [(q[0] - p[0]) as f64, (q[1] - p[1]) as f64] };
            assert!((e[0] * e[0] + e[1] * e[1] - 1.0).abs() < 1.0e-12 && (e[0] * along[0] + e[1] * along[1]).abs() < 1.0e-9, "node {j}");
            let lever = BRIDGE_HEIGHT + 0.5 * thickness(node_xy(j).map(|v| v as f64));
            assert!((0.038..=0.0395).contains(&lever), "node {j}: {lever} m");
            let expected = lever * (a * e[0] + b * e[1]);
            let rocking = m.rocking(&shape, key);
            assert!((rocking - expected).abs() < 1.0e-5 * expected.abs().max(1.0e-3), "node {j}: {rocking} against {expected}");
        }
    }

    #[test]
    fn the_strings_ends_move_along_the_strings_by_the_bridges_height_times_the_boards_slope() {
        // The same tipping in the strings' own direction: a board that rises towards the bridge
        // end of the string leans the bridge's top back towards the agraffe.
        let m = BoardModel::new(0.05);
        let (a, b) = (0.3, -0.7);
        let shape: Vec<f64> = (0..m.grid.len()).map(|n| { let p = m.node_board_xy(n); a * p[0] + b * p[1] }).collect();
        for j in 0..NODES {
            let key = piano_engine::geometry::node_key(j);
            let (e, s) = (along_strings(key), across_strings(key));
            assert!((e[0] * e[0] + e[1] * e[1] - 1.0).abs() < 1.0e-12 && (e[0] * s[0] + e[1] * s[1]).abs() < 1.0e-12, "node {j}");
            let (p, q) = (piano_engine::geometry::agraffe_xy(key), bridge_xy(key));
            assert!(e[0] * (q[0] - p[0]) as f64 + e[1] * (q[1] - p[1]) as f64 > 0.0, "node {j} points from the agraffe to the bridge");
            let lever = BRIDGE_HEIGHT + 0.5 * thickness(node_xy(j).map(|v| v as f64));
            let expected = -lever * (a * e[0] + b * e[1]);
            let rolling = m.rolling(&shape, key);
            assert!((rolling - expected).abs() < 1.0e-5 * expected.abs().max(1.0e-3), "node {j}: {rolling} against {expected}");
        }
    }

    /// Bending waves over the board, `waves` of them per metre, in a few directions.
    fn waves(m: &BoardModel, per_metre: f64) -> Vec<Vec<f64>> {
        [0.2f64, 1.0, 1.8, 2.6].iter().map(|dir| {
            let k = 2.0 * std::f64::consts::PI * per_metre;
            (0..m.grid.len()).map(|n| { let p = m.node_board_xy(n); (k * (p[0] * dir.cos() + p[1] * dir.sin()) + 0.3).sin() }).collect()
        }).collect()
    }

    #[test]
    fn the_keys_drive_a_mode_as_strongly_through_the_nodes_as_at_their_own_bridge_points() {
        // A key hangs between two nodes and takes a weighted mean of them. Where the board's waves
        // are shorter than about four node spacings that mean is smaller than the motion at the key's
        // own bridge point, up to half its power where neighbouring nodes have nothing to do with
        // each other. The node values make up for it: over the keys of a bridge, the mean square is
        // the one at their own points, up and down, across the strings and along them.
        let m = BoardModel::new(0.02);
        for per_metre in [0.5, 2.0, 5.0, 8.0] {
            for shape in waves(&m, per_metre) {
                for (nodes, at) in [
                    (m.at_bridge(&shape), &(|k: f32| m.sample(&shape, bridge_xy(k))) as &dyn Fn(f32) -> f64),
                    (m.rocking_at_bridge(&shape), &|k: f32| m.rocking(&shape, k)),
                    (m.rolling_at_bridge(&shape), &|k: f32| m.rolling(&shape, k)),
                ] {
                    for keys in [0..FIRST_PLAIN_KEY, FIRST_PLAIN_KEY..N_KEYS] {
                        let (mut seen, mut own) = (0.0, 0.0);
                        for k in keys.clone() {
                            let (a, b, wa, wb) = piano_engine::geometry::key_nodes(k);
                            seen += ((wa * nodes[a] + wb * nodes[b]) as f64).powi(2);
                            own += at(k as f32).powi(2);
                        }
                        assert!((seen / own - 1.0).abs() < 1.0e-4, "{per_metre} waves/m, keys {keys:?}: {seen} against {own}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_mode_with_long_waves_keeps_its_shape_at_the_nodes() {
        // A quarter of a wave per metre: the mean between two nodes is the motion there, and there is
        // nothing to make up for.
        let m = BoardModel::new(0.02);
        for shape in waves(&m, 0.25) {
            let nodes = m.at_bridge(&shape);
            for (j, v) in nodes.iter().enumerate() {
                let own = m.sample(&shape, node_xy(j));
                assert!((*v as f64 - own).abs() < 0.01, "node {j}: {v} against {own}");
            }
        }
    }

    #[test]
    fn the_bridge_bends_with_the_strip_of_panel_under_it_about_their_shared_axis() {
        // The panel's modulus along a direction at angle θ to the grain (argument cos²θ), orthotropic:
        // 1/E = cos⁴/E_L + sin⁴/E_R + (1/G_LR − 2ν_LR/E_L)·sin²cos².
        assert!((panel_modulus(1.0) / SPRUCE_EL - 1.0).abs() < 1e-12);
        assert!((panel_modulus(0.0) / SPRUCE_ER - 1.0).abs() < 1e-12);
        assert!((panel_modulus(0.25) / (1.0 / (0.0625 / SPRUCE_EL + 0.5625 / SPRUCE_ER + (1.0 / SPRUCE_GLR - 2.0 * SPRUCE_NU_LR / SPRUCE_EL) * 0.1875)) - 1.0).abs() < 1e-12);
        let (w, h, em) = (BRIDGE_WIDTH, BRIDGE_HEIGHT, MAPLE_E);
        // A panel without stiffness leaves the bridge bending about its own centre: E·w·h³/12.
        assert!((bridge_stiffness(0.009, 1.0, 2.0) / (em * w * h.powi(3) / 12.0) - 1.0).abs() < 1e-6);
        // An infinitely stiff panel holds the shared axis in its own mid-plane: the bridge's own
        // bending plus its area times the square of its centre's height over that plane.
        let t = 0.009;
        let rigid = em * (w * h.powi(3) / 12.0 + w * h * (0.5 * (h + t)).powi(2));
        assert!((bridge_stiffness(t, 1e18, 2.0) / rigid - 1.0).abs() < 1e-3);
        // Along the grain at the full 9 mm on a 2 m bridge, by hand: flange 0.035 + 20·0.009 =
        // 0.215 m wide (EN 1995-1-1, Table 9.1), axis 9.01 mm over the panel's mid-plane, 5.98
        // kN·m² less the flange's own bending, which the plate carries.
        let along = bridge_stiffness(t, SPRUCE_EL, 2.0);
        assert!((along / 5.98e3 - 1.0).abs() < 0.01, "{along:.0} N·m²");
        // On a 0.5 m bridge shear lag narrows the flange to 0.035 + 0.05 m: less panel, axis higher.
        let short = bridge_stiffness(t, SPRUCE_EL, 0.5);
        let rigid_short = { let ef = SPRUCE_EL * 0.085 * t; let eb = em * w * h; let zb = 0.5 * (t + h); let a = eb * zb / (eb + ef); em * w * h.powi(3) / 12.0 + eb * (zb - a).powi(2) + ef * a * a };
        assert!((short / rigid_short - 1.0).abs() < 1e-9 && short < along);
        // Across the grain the panel takes almost nothing: close to the bridge alone.
        assert!(bridge_stiffness(t, SPRUCE_ER, 2.0) < 0.4 * along);
    }

    #[test]
    fn ribs_and_bridges_add_stiffness_and_mass() {
        let m = BoardModel::new(0.05);
        let total: f64 = m.moving_nodes().iter().map(|&n| m.props.mass[n] * 0.05 * 0.05).sum();
        // Board about 7.5 kg, ribs about 3.5 kg, bridges about 2 kg.
        assert!(total > 9.0 && total < 18.0, "{total} kg");
        let max = |v: &[f64]| v.iter().cloned().fold(0.0, f64::max);
        let t3 = THICKNESS_CENTRE.powi(3) / 12.0;
        assert!(max(&m.props.dx) > 20.0 * SPRUCE_EL * t3, "bridge stiffness missing");
        assert!(max(&m.props.dy) > 20.0 * SPRUCE_ER * t3, "rib stiffness missing");
        for n in m.moving_nodes() {
            assert!(m.props.dx[n] * m.props.dy[n] > m.props.d1[n] * m.props.d1[n], "stiffness not positive definite");
        }
    }
}
