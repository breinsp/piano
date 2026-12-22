//! Offline soundboard solver. Writes `assets/soundboard.bin`.
//!
//! Usage: `piano-soundboard [--out PATH] [--spacing METRES] [--close X,Y,Z/X,Y,Z]
//! [--close-cut HZ,ORDER | --no-close-cut] [--no-rim] [--no-floor] [--radiation-study]
//! [--unbaffled-study] [--air-study] [--law-study] [--dump-modes PATH]`
//! (`--close` puts the Close pair elsewhere, `--close-cut` and `--no-close-cut` change or drop
//! its microphones' low-cut, `--no-rim` leaves the case's rim out and `--no-floor` the floor,
//! all for studies. The four studies print and write nothing: `--radiation-study` the radiation-law
//! comparison of `study.rs`, `--unbaffled-study` the unbaffled board against the Rayleigh
//! integral, `--air-study` what the
//! air's reaction, which the model leaves out, would do to the lowest modes, `--law-study` the
//! engine's sum over the modes against the boundary elements' answer for the board forced at
//! the partials of twelve keys. `--dump-modes` writes the plate modes instead of the
//! asset.)

mod bem;
mod law;
mod model;
mod plate;
mod radiation;
mod study;
mod unbaffled;

use piano_engine::geometry::{node_xy, KEYBED_XY};
use piano_engine::kernels::NODES;
use piano_engine::rng::Rng;
use piano_engine::SoundboardData;
use std::f64::consts::PI;

/// Modes come from the plate model below this frequency, Hz.
const F_KEEP: f64 = 3000.0;
/// Statistical modes continue up to this frequency, Hz.
const F_TOP: f64 = 12_000.0;

/// Loss factor of a whole soundboard in air, radiation included: 2 % rising to 3 % at 5 kHz. Ege,
/// Boutillon and Rebillat (J. Sound Vib. 332, 2013, arXiv:1212.2323) measure 1 to 3 % on an
/// upright's board, 2.3 % on average up to 1.2 kHz.
fn measured_loss_factor(f: f64) -> f64 {
    0.02 + 0.01 * (f / 5000.0).min(1.0)
}

/// Loss factor of the board's wood alone. Spruce loses about 0.75 % along the grain, where the
/// plate and its ribs carry most of the bending, 1.8 % across it and 1.3 % in shear (Viala 2024,
/// tonewood spruce).
const WOOD_LOSS: f64 = 0.01;

/// Loss factor of a mode apart from the radiation that `radiation::mic_weights` returns for it:
/// the wood's alone where that radiation is computed, the measured whole above, where it is not.
/// The two agree where they meet: with the radiation, median 1.6 % from 200 to 800 Hz, the modes
/// lose 2.6 %. The measured whole stood here for the wood at every frequency before, so that
/// radiation counted twice below 800 Hz.
pub fn loss_factor(f: f64) -> f64 {
    let whole = radiation::baffled_share(f);
    WOOD_LOSS + (measured_loss_factor(f) - WOOD_LOSS) * whole
}

pub struct Summary {
    pub moving_nodes: usize,
    pub fd_modes: usize,
    pub statistical_modes: usize,
    pub lowest_hz: f64,
    /// Mean driving-point impedance of each bridge node over 200–2000 Hz, kg/s, with the nodes as
    /// strong as the keys between them feel the board (`BoardModel::at_bridge`).
    pub impedance: [f64; NODES],
    /// Decay rate that radiation adds to each plate mode, 1/s, in the order of the asset.
    pub radiation: Vec<f64>,
    /// Mean conductance at each bridge node over third-octave bands from 100 Hz to 2 kHz, s/kg:
    /// the band's centre, up and down, across the strings.
    pub conductance: Vec<(f64, [f64; NODES], [f64; NODES])>,
}

/// Median of a node's values.
pub fn median(v: &[f64; NODES]) -> f64 {
    let mut s = *v;
    s.sort_by(f64::total_cmp);
    0.5 * (s[NODES / 2 - 1] + s[NODES / 2])
}

/// Mean conductance of the modes `data[..n]` at each node over [lo, hi) Hz, s/kg: each mode
/// contributes (π/2)·ψ² over the band's width in rad/s, the whole of its peak's area.
fn band_conductance(data: &SoundboardData, n: usize, lo: f64, hi: f64) -> ([f64; NODES], [f64; NODES]) {
    let (mut v, mut h) = ([0.0f64; NODES], [0.0f64; NODES]);
    let width = 2.0 * PI * (hi - lo);
    for m in (0..n).filter(|m| (lo..hi).contains(&(data.freq[*m] as f64))) {
        for j in 0..NODES {
            v[j] += 0.5 * PI * (data.psi[m][j] as f64).powi(2) / width;
            h[j] += 0.5 * PI * (data.psi_h[m][j] as f64).powi(2) / width;
        }
    }
    (v, h)
}

/// What the board stands in and what hears it.
pub struct Setup {
    pub mics: radiation::Mics,
    /// The rim of the case stands round the board.
    pub rim: bool,
    /// The instrument stands on a floor.
    pub floor: bool,
    /// Low-cut of the Close pair's microphones.
    pub close_cut: Option<radiation::LowCut>,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { mics: radiation::default_mics(), rim: true, floor: true, close_cut: radiation::CLOSE_LOW_CUT }
    }
}

pub fn build(spacing: f64) -> (SoundboardData, Summary) {
    build_with(spacing, &Setup::default())
}

/// The board as `setup` has it standing and heard.
pub fn build_with(spacing: f64, setup: &Setup) -> (SoundboardData, Summary) {
    let board = model::BoardModel::new(spacing);
    let modes = plate::solve(&board.grid, &board.props, plate::Edge::Clamped, F_KEEP);
    let moving = board.moving_nodes();
    let rad = radiation::Radiator { xy: moving.iter().map(|&n| board.node_board_xy(n)).collect(), area: spacing * spacing, mics: setup.mics };
    let screen = unbaffled::Unbaffled::new(&board, radiation::BLOCK, setup.rim.then_some(radiation::RIM), setup.floor.then_some(radiation::FLOOR));

    // Each plate mode with the wood's loss and what it radiates. The strings' inertia and what
    // their felts take are not here: the engine moves the strings under their dampers itself
    // (`piano_engine::tables::NoteInfo::resting`).
    let mut data = SoundboardData::rigid();
    let mut radiated = Vec::with_capacity(modes.freq.len());
    for (&f, shape) in modes.freq.iter().zip(&modes.shapes) {
        let pistons: Vec<f64> = moving.iter().map(|&n| shape[n]).collect();
        let (mut p, mut v, radiation) = radiation::mic_weights(&rad, &screen, &pistons, f);
        if let Some(cut) = setup.close_cut {
            cut.apply(&mut p[1], &mut v[1], f);
        }
        data.freq.push(f as f32);
        data.sigma.push((PI * f * loss_factor(f) + radiation) as f32);
        data.psi.push(board.at_bridge(shape));
        data.psi_h.push(board.rocking_at_bridge(shape));
        data.psi_l.push(board.rolling_at_bridge(shape));
        data.psi_kb.push(board.sample(shape, KEYBED_XY) as f32);
        data.mic_p.push(p);
        data.mic_v.push(v);
        radiated.push(radiation);
    }
    let fd_modes = data.n_modes();

    // Mean conductance of a node over a band is (π/2)·Σψ²/Δω; impedance is its inverse.
    let mut impedance = [0.0f64; NODES];
    for (j, z) in impedance.iter_mut().enumerate() {
        let sum: f64 = (0..fd_modes).filter(|m| (200.0..2000.0).contains(&data.freq[*m])).map(|m| (data.psi[m][j] as f64).powi(2)).sum();
        *z = 2.0 * PI * 1800.0 / (0.5 * PI * sum.max(1.0e-30));
    }

    let conductance = (0..14)
        .map(|b| {
            let centre = 100.0 * 2f64.powf(b as f64 / 3.0);
            let (v, h) = band_conductance(&data, fd_modes, centre * 2f64.powf(-1.0 / 6.0), centre * 2f64.powf(1.0 / 6.0));
            (centre, v, h)
        })
        .collect();

    extend_statistically(&mut data);
    let summary = Summary {
        moving_nodes: moving.len(),
        fd_modes,
        statistical_modes: data.n_modes() - fd_modes,
        lowest_hz: modes.freq.first().copied().unwrap_or(0.0),
        impedance,
        radiation: radiated,
        conductance,
    };
    (data, summary)
}

/// Continue the mode list from `F_KEEP` to `F_TOP` with random modes that keep the
/// mean bridge mobility and mean radiation of the top kilohertz of computed modes.
fn extend_statistically(data: &mut SoundboardData) {
    let band: Vec<usize> = (0..data.n_modes()).filter(|m| data.freq[*m] as f64 >= F_KEEP - 1000.0).collect();
    if band.len() < 8 {
        return; // too coarse a grid to extrapolate from
    }
    let count = band.len() as f64;
    let density = count / 1000.0; // modes per Hz
    let mut psi2 = [0.0f64; NODES];
    let mut rock2 = [0.0f64; NODES];
    let mut roll2 = [0.0f64; NODES];
    let mut kb2 = 0.0f64;
    let mut rad2 = [[0.0f64; 2]; 3];
    for &m in &band {
        let omega = 2.0 * PI * data.freq[m] as f64;
        for j in 0..NODES {
            psi2[j] += (data.psi[m][j] as f64).powi(2) / count;
            rock2[j] += (data.psi_h[m][j] as f64).powi(2) / count;
            roll2[j] += (data.psi_l[m][j] as f64).powi(2) / count;
        }
        kb2 += (data.psi_kb[m] as f64).powi(2) / count;
        for set in 0..3 {
            for ch in 0..2 {
                let (v, p) = (data.mic_v[m][set][ch] as f64, data.mic_p[m][set][ch] as f64);
                rad2[set][ch] += 0.5 * (v * v + p * p / (omega * omega)) / count;
            }
        }
    }

    let mut rng = Rng::new(2026);
    let mut rng_h = Rng::new(2027);
    let mut rng_l = Rng::new(2028);
    let mut f = F_KEEP;
    loop {
        // About three modes per resonance width: enough for a smooth response.
        let spacing = (loss_factor(f) * f / 3.0).max(1.0 / density);
        f += spacing * (0.7 + 0.6 * rng.uniform() as f64);
        if f >= F_TOP {
            break;
        }
        // Each kept mode stands for `thin` real ones, so its bridge coupling is stronger.
        let thin = spacing * density;
        let omega = 2.0 * PI * f;
        data.freq.push(f as f32);
        data.sigma.push((PI * f * loss_factor(f)) as f32);
        data.psi.push(std::array::from_fn(|j| (rng.gauss() as f64 * (psi2[j] * thin).sqrt()) as f32));
        data.psi_kb.push((rng.gauss() as f64 * (kb2 * thin).sqrt()) as f32);
        // From generators of their own, so the other values stay as they were.
        data.psi_h.push(std::array::from_fn(|j| (rng_h.gauss() as f64 * (rock2[j] * thin).sqrt()) as f32));
        data.psi_l.push(std::array::from_fn(|j| (rng_l.gauss() as f64 * (roll2[j] * thin).sqrt()) as f32));
        let (mut p, mut v) = ([[0.0f32; 2]; 3], [[0.0f32; 2]; 3]);
        for set in 0..3 {
            for ch in 0..2 {
                let s = rad2[set][ch].sqrt();
                v[set][ch] = (rng.gauss() as f64 * s) as f32;
                p[set][ch] = (rng.gauss() as f64 * s * omega) as f32;
            }
        }
        data.mic_p.push(p);
        data.mic_v.push(v);
    }
}

/// Write the plate modes for studies in other tools: little-endian,
/// magic `PSM1`, then u32 mode count, piston count and node count, f64 piston area, then
/// f64 arrays: frequencies, piston board coordinates (x, y per piston), shapes (mode-major,
/// one value per piston), bridge-node shapes (mode-major), keybed shapes, and each key's
/// shape at its own bridge point (mode-major, 88 per mode).
fn dump_modes(spacing: f64, path: &str) {
    use piano_engine::geometry::{bridge_xy, N_KEYS};
    let board = model::BoardModel::new(spacing);
    let modes = plate::solve(&board.grid, &board.props, plate::Edge::Clamped, F_KEEP);
    let moving = board.moving_nodes();
    let at = |shape: &[f64], p: [f32; 2]| board.sample(shape, p);
    let mut out = Vec::new();
    out.extend_from_slice(b"PSM1");
    for v in [modes.freq.len(), moving.len(), NODES] {
        out.extend_from_slice(&(v as u32).to_le_bytes());
    }
    let mut put = |v: f64| out.extend_from_slice(&v.to_le_bytes());
    put(spacing * spacing);
    modes.freq.iter().for_each(|&f| put(f));
    for &n in &moving {
        let p = board.node_board_xy(n);
        put(p[0]);
        put(p[1]);
    }
    for s in &modes.shapes {
        moving.iter().for_each(|&n| put(s[n]));
    }
    for s in &modes.shapes {
        (0..NODES).for_each(|j| put(at(s, node_xy(j))));
    }
    modes.shapes.iter().for_each(|s| put(at(s, KEYBED_XY)));
    for s in &modes.shapes {
        (0..N_KEYS).for_each(|k| put(at(s, bridge_xy(k as f32))));
    }
    std::fs::write(path, out).expect("cannot write the mode dump");
    println!("wrote {path}: {} plate modes, {} pistons", modes.freq.len(), moving.len());
}

fn main() {
    let mut out = String::from("assets/soundboard.bin");
    let mut spacing = 0.02f64;
    let mut study = None;
    let mut dump = None;
    let mut args = std::env::args().skip(1);
    let mut setup = Setup::default();
    let usage = "usage: piano-soundboard [--out PATH] [--spacing METRES] [--close X,Y,Z/X,Y,Z] [--close-cut HZ,ORDER | --no-close-cut] [--no-rim] [--no-floor] [--radiation-study] [--unbaffled-study] [--air-study] [--law-study] [--dump-modes PATH]";
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = args.next().expect("--out needs a path"),
            "--spacing" => spacing = args.next().and_then(|s| s.parse().ok()).expect("--spacing needs a length in metres"),
            "--close" => {
                let pair: Vec<Vec<f64>> = args.next().expect("--close needs two positions").split('/').map(|p| p.split(',').filter_map(|v| v.parse().ok()).collect()).collect();
                assert!(pair.len() == 2 && pair.iter().all(|p| p.len() == 3), "--close needs X,Y,Z/X,Y,Z in metres");
                setup.mics[1] = [[pair[0][0], pair[0][1], pair[0][2]], [pair[1][0], pair[1][1], pair[1][2]]];
            }
            "--close-cut" => {
                let v: Vec<f64> = args.next().expect("--close-cut needs HZ,ORDER").split(',').filter_map(|v| v.parse().ok()).collect();
                assert!(v.len() == 2 && v[0] > 0.0 && (v[1] == 1.0 || v[1] == 2.0), "--close-cut needs a corner in Hz and the order 1 or 2");
                setup.close_cut = Some(radiation::LowCut { corner: v[0], order: v[1] as u32 });
            }
            "--no-close-cut" => setup.close_cut = None,
            "--no-rim" => setup.rim = false,
            "--no-floor" => setup.floor = false,
            // The studies run after every argument is read, so `--spacing` may follow them.
            "--radiation-study" | "--unbaffled-study" | "--air-study" | "--law-study" => study = Some(arg),
            "--dump-modes" => dump = Some(args.next().expect("--dump-modes needs a path")),
            other => {
                eprintln!("unknown argument {other}\n{usage}");
                std::process::exit(2);
            }
        }
    }
    match study.as_deref() {
        Some("--radiation-study") => return study::run(spacing),
        Some("--unbaffled-study") => return unbaffled::study(spacing, 1300.0, setup.mics),
        Some("--air-study") => return unbaffled::air_study(spacing, 300.0),
        Some("--law-study") => return law::study(spacing, &setup),
        _ => {}
    }
    if let Some(path) = dump {
        return dump_modes(spacing, &path);
    }
    let (data, s) = build_with(spacing, &setup);
    println!("moving nodes       {}", s.moving_nodes);
    println!("modes from plate   {} (lowest {:.1} Hz)", s.fd_modes, s.lowest_hz);
    println!("statistical modes  {}", s.statistical_modes);
    println!("bridge impedance, kg/s, 200-2000 Hz, per node:");
    println!("  {}", s.impedance.iter().map(|z| format!("{z:.0}")).collect::<Vec<_>>().join(" "));
    println!("first modes: Hz, decay rate 1/s (of it radiation), Q:");
    for m in 0..s.fd_modes.min(6) {
        let (f, sigma) = (data.freq[m] as f64, data.sigma[m] as f64);
        println!("  {f:7.1}  {sigma:6.2} ({:5.2})  {:5.1}", s.radiation[m], PI * f / sigma);
    }
    println!("bridge conductance, third octaves, s/kg: median over the nodes up and down, across the strings, ratio; nodes up and down");
    for (centre, v, h) in &s.conductance {
        let nodes = v.iter().map(|g| format!("{:.1}", g * 1.0e4)).collect::<Vec<_>>().join(" ");
        println!("  {centre:6.0} Hz  {:.2e}  {:.2e}  {:.3}   1e-4 x [{nodes}]", median(v), median(h), median(h) / median(v));
    }
    std::fs::write(&out, data.to_bytes()).expect("cannot write the soundboard file");
    println!("wrote {out}: {} modes", data.n_modes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use piano_engine::kernels::NODES;
    use piano_engine::SoundboardData;

    #[test]
    fn coarse_board_is_plausible() {
        let (data, summary) = build(0.05);
        assert!(summary.lowest_hz > 30.0 && summary.lowest_hz < 150.0, "lowest mode {} Hz", summary.lowest_hz);
        assert!(summary.fd_modes > 40);
        assert_eq!(data.n_modes(), summary.fd_modes + summary.statistical_modes);
        assert!(data.freq.windows(2).all(|w| w[1] >= w[0]));
        assert!(*data.freq.last().unwrap() < 12_000.0);
        for m in 0..data.n_modes() {
            assert!(data.sigma[m] > 0.0);
            assert!(data.psi[m].iter().all(|v| v.is_finite()) && data.psi_kb[m].is_finite());
            assert!(data.mic_p[m].iter().flatten().chain(data.mic_v[m].iter().flatten()).all(|v| v.is_finite()));
        }
        for j in 0..NODES {
            assert!(data.psi.iter().any(|row| row[j].abs() > 1.0e-3), "bridge node {j} never moves");
            assert!(data.psi_h.iter().all(|row| row[j].is_finite()) && data.psi_h.iter().any(|row| row[j].abs() > 1.0e-4), "bridge node {j} never rocks");
            assert!(data.psi_l.iter().all(|row| row[j].is_finite()) && data.psi_l.iter().any(|row| row[j].abs() > 1.0e-4), "bridge node {j} never rolls");
            assert!(summary.impedance[j] > 0.0 && summary.impedance[j].is_finite());
        }
        assert_eq!(SoundboardData::from_bytes(&data.to_bytes()).unwrap(), data);
    }

    #[test]
    fn a_mode_loses_what_a_whole_soundboard_was_measured_to_lose() {
        // Ege, Boutillon and Rebillat 2013: 1 to 3 %, 2.3 % on average up to 1.2 kHz, radiation
        // included. Ours was 4.3 to 4.5 % from 200 to 800 Hz: the measured whole taken for the
        // wood's part, with our own radiation and the dampers' felts on top.
        let (data, summary) = build(0.05);
        let eta = |lo: f64, hi: f64| {
            let mut v: Vec<f64> = (0..summary.fd_modes).filter(|m| (lo..hi).contains(&(data.freq[*m] as f64))).map(|m| data.sigma[m] as f64 / (PI * data.freq[m] as f64)).collect();
            v.sort_by(f64::total_cmp);
            v
        };
        let all = eta(0.0, 1200.0);
        let mean = all.iter().sum::<f64>() / all.len() as f64;
        assert!((mean - 0.023).abs() < 0.005, "{mean:.4} on average over {} modes up to 1.2 kHz", all.len());
        // The mode in the middle of each band; a few that radiate strongly lose up to 5 %.
        for (lo, hi) in [(100.0, 400.0), (400.0, 800.0), (800.0, 1600.0)] {
            let band = eta(lo, hi);
            let median = band[band.len() / 2];
            assert!((0.010..0.030).contains(&median), "{lo}-{hi} Hz: {median:.4} in the middle of {} modes", band.len());
        }
    }

    #[test]
    fn the_strung_board_breathes_near_60_hz() {
        // Conklin puts a strung concert grand's first mode "around 60 Hz"; Wogram measured
        // 62 Hz on a 2.90 m grand, then 90, 105 and 127 Hz (both in Five lectures on the
        // acoustics of the piano, KTH, 1990).
        let (data, _) = build(0.05);
        assert!((55.0..70.0).contains(&data.freq[0]), "first mode {} Hz", data.freq[0]);
        assert!((80.0..100.0).contains(&data.freq[1]), "second mode {} Hz", data.freq[1]);
    }

    #[test]
    fn radiation_adds_to_the_loss_of_the_modes_the_boundary_elements_radiate() {
        let (data, summary) = build(0.05);
        assert_eq!(summary.radiation.len(), summary.fd_modes);
        for m in 0..summary.fd_modes {
            let (f, rate) = (data.freq[m] as f64, summary.radiation[m]);
            if f >= radiation::BAFFLED_ABOVE {
                assert_eq!(rate, 0.0, "mode at {f} Hz");
            } else {
                assert!(rate > 0.0, "mode at {f} Hz");
            }
            // The mode's loss is the wood's and this.
            let whole = PI * f * loss_factor(f) + rate;
            assert!((data.sigma[m] as f64 / whole - 1.0).abs() < 1.0e-5, "mode at {f} Hz: {} 1/s in all, {rate} 1/s radiated", data.sigma[m]);
        }
        // The first mode moves the most air for its mass: radiation is a real part of its loss.
        let wood = PI * data.freq[0] as f64 * loss_factor(data.freq[0] as f64);
        assert!(summary.radiation[0] > 0.4 * wood && summary.radiation[0] < 6.0 * wood, "first mode: {} 1/s radiated, {wood} 1/s in the wood", summary.radiation[0]);
    }

    #[test]
    fn the_floor_is_under_the_board_unless_it_is_taken_away() {
        let (with, s) = build(0.05);
        let (without, _) = build_with(0.05, &Setup { floor: false, ..Setup::default() });
        assert_eq!(with.freq, without.freq);
        let level = |d: &SoundboardData, m: usize| {
            let omega = 2.0 * PI * d.freq[m] as f64;
            (0..2).map(|c| (d.mic_p[m][0][c] as f64).powi(2) + (omega * d.mic_v[m][0][c] as f64).powi(2)).sum::<f64>()
        };
        // The Player pair hears the first modes differently over a floor, by a few dB either way.
        let db: Vec<f64> = (0..4).map(|m| 10.0 * (level(&with, m) / level(&without, m)).log10()).collect();
        assert!(db.iter().any(|d| d.abs() > 1.0) && db.iter().all(|d| d.abs() < 20.0), "floor at the Player pair, first modes: {db:?} dB");
        // Above the change-over the board is in a wall and has no underside.
        for m in (0..s.fd_modes).filter(|m| with.freq[*m] as f64 >= radiation::BAFFLED_ABOVE) {
            assert_eq!((with.mic_p[m], with.mic_v[m], with.sigma[m]), (without.mic_p[m], without.mic_v[m], without.sigma[m]));
        }
    }

    #[test]
    fn the_close_pairs_low_cut_is_in_that_pairs_weights_and_nowhere_else() {
        // The asset is built with the bass cut of the microphones' own switch.
        let cut = radiation::LowCut { corner: 80.0, order: 2 };
        assert_eq!(Setup::default().close_cut, Some(cut));
        let (plain, s) = build_with(0.05, &Setup { close_cut: None, ..Setup::default() });
        let (filtered, _) = build_with(0.05, &Setup { close_cut: Some(cut), ..Setup::default() });
        assert_eq!((&plain.freq, &plain.sigma, &plain.psi), (&filtered.freq, &filtered.sigma, &filtered.psi));
        let size = |d: &SoundboardData, m: usize, set: usize| {
            let omega = 2.0 * PI * d.freq[m] as f64;
            ((d.mic_p[m][set][0] as f64).powi(2) + (omega * d.mic_v[m][set][0] as f64).powi(2)).sqrt()
        };
        for m in 0..s.fd_modes {
            assert_eq!((plain.mic_p[m][0], plain.mic_v[m][0], plain.mic_p[m][2], plain.mic_v[m][2]), (filtered.mic_p[m][0], filtered.mic_v[m][0], filtered.mic_p[m][2], filtered.mic_v[m][2]));
            let gain = cut.response(plain.freq[m] as f64).norm();
            assert!((size(&filtered, m, 1) / size(&plain, m, 1) / gain - 1.0).abs() < 1.0e-4, "mode at {} Hz", plain.freq[m]);
        }
        // The first mode lies under the corner and is cut by several dB.
        assert!(size(&filtered, 0, 1) < 0.7 * size(&plain, 0, 1));
    }

    #[test]
    fn the_bridge_gives_way_less_across_the_strings_than_up_and_down_and_more_so_low() {
        // Rocking moves the strings' ends by height × slope, and the slope of a bending wave is
        // its wavenumber times its height: the second direction's conductance is the first's
        // times about (h·k)²/2, which grows with frequency (k ∝ √f).
        let (_, s) = build(0.05);
        let ratio = |lo: f64| s.conductance.iter().find(|b| b.0 >= lo).map(|b| median(&b.2) / median(&b.1)).unwrap();
        let (low, high) = (ratio(150.0), ratio(800.0));
        assert!(low < 1.0 && high < 1.0 && high > 1.5 * low, "across over up and down: {low:.3} at 150 Hz, {high:.3} at 800 Hz");
    }

    #[test]
    fn the_wood_loses_one_per_cent_where_radiation_is_computed_and_the_measured_whole_above() {
        assert!((loss_factor(0.0) - 0.01).abs() < 1.0e-12);
        assert!((loss_factor(radiation::UNBAFFLED_BELOW) - 0.01).abs() < 1.0e-12);
        let top = radiation::BAFFLED_ABOVE;
        assert!((loss_factor(top) - (0.02 + 0.01 * top / 5000.0)).abs() < 1.0e-12);
        assert!((loss_factor(5000.0) - 0.03).abs() < 1.0e-12);
        assert!((loss_factor(12_000.0) - 0.03).abs() < 1.0e-12);
    }
}
