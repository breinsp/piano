//! Sound radiation of the vibrating soundboard to the microphones, at each mode's own
//! frequency: the low modes as an unbaffled board in its case (boundary elements, `bem.rs`),
//! the high modes by the Rayleigh integral of a board in a wall, each plus the reflection in
//! the open lid.

use crate::unbaffled::Unbaffled;
use faer::c64;
use piano_engine::geometry::{LID_ANGLE, LID_HINGE_X, LID_HINGE_Z, MIC_SETS};
use std::f64::consts::PI;

pub const RHO_AIR: f64 = 1.2;
pub const C_AIR: f64 = 343.0;
/// Share of the pressure amplitude the lid reflects.
pub const LID_REFLECTION: f64 = 0.85;
/// Modes below this frequency radiate as the unbaffled board, Hz.
pub const UNBAFFLED_BELOW: f64 = 600.0;
/// Modes above this frequency radiate as a board in a wall (the Rayleigh integral), Hz. From
/// 600 Hz the two agree within 1 dB on average over the six microphones, mode by mode they
/// scatter by 5 to 7 dB (`--unbaffled-study`); in between the solver cross-fades.
pub const BAFFLED_ABOVE: f64 = 800.0;
/// Pistons along the side of one boundary-element panel: 2 × 0.02 m. Panels of 0.06 m differ
/// from these by 0.1 dB up to 300 Hz, 0.7 dB at 400-500 Hz and 1.2 dB at 600-800 Hz.
pub const BLOCK: usize = 2;
/// Height of the case's rim above and below the soundboard, m. The outer rim of a concert grand
/// is about 12.5 in (0.32 m) deep and the board is glued on the inner rim, which is about half
/// as deep (Lenehan, "The Making of a Steinway Grand", Atlantic Monthly, August 1982). The
/// halving is derived from that account: no maker publishes the board's depth in the case.
/// Conklin (J. Acoust. Soc. Am. 100, 1996) is reported to give about 0.3 m with the board
/// about halfway; that paper was seen only in a search extract.
pub const RIM: [f64; 2] = [0.16, 0.16];
/// Height of the soundboard above the floor, m. No maker publishes it, so it is derived: a
/// concert grand of 2.75 m stands 1.03 m high with its lid shut (the maker's table for the
/// Yamaha CFX, 160 × 103 × 275 cm, read in a search extract only: the maker's page refused the
/// request). The lid lies on the rim's top edge. Taking it as 0.02 m thick (an assumption) and
/// the rim's edge as `RIM`'s 0.16 m above the board leaves 1.03 − 0.02 − 0.16 = 0.85 m.
///
/// The floor is rigid and endless, and the boundary elements see it as the mirror twin of board
/// and rim (`Screen::over_floor`). The lid stays what it was, an image of the microphone: each
/// microphone hears the board over the floor directly and by the lid, so sound that goes from
/// the floor to the lid is in and sound that goes from the lid to the floor is not, nor is the
/// lid's reaction on the board. Above the change-over the board radiates as from a wall, which
/// has no underside: the floor's part ends there (`--unbaffled-study` prints what it was worth).
pub const FLOOR: f64 = 0.85;
/// Bass cut of the Close pair's microphones: 12 dB per octave at 80 Hz, one of the switch
/// positions of a large-diaphragm condenser often hung over a piano's strings (AKG's data
/// sheet for the C414 XLS and XLII, 2017: "Bass cut filter slopes: 12 dB/octave at 40 Hz and
/// 80 Hz; 6 dB/octave at 160 Hz"; the sheet gives no filter shape, so a flat pass band is
/// assumed). The corner is also where the pair enters the near field of the board: 0.62 m
/// above it, k·r = 1 at 88 Hz.
///
/// The cut is not a filter on the pair's sound. The asset has no room for one, so each mode's
/// weights at the pair carry the cut's gain and phase at that mode's own frequency. That is
/// what a filter does to a mode ringing by itself. A mode driven above its own frequency is
/// cut as if it still moved there: the first mode (64 Hz) is 5.4 dB down and turned by 108
/// degrees in every note, also at 220 Hz, where a filter would pass it untouched. So the cut
/// takes far more from the pair between 100 and 500 Hz than the switch would (7.8 dB of the
/// level of the keys from A2 to G#4, where a filter at 80 Hz takes 1 dB or less).
/// `--no-close-cut` builds without it and `--law-study` prints what the engine makes of the
/// modes' weights off their own frequencies.
pub const CLOSE_LOW_CUT: Option<LowCut> = Some(LowCut { corner: 80.0, order: 2 });

/// Microphone positions per set and channel, m.
pub type Mics = [[[f64; 3]; 2]; 3];
/// A complex number (re, im) per microphone set and channel.
pub type Sums = [[(f64, f64); 2]; 3];

/// The engine's microphones.
pub fn default_mics() -> Mics {
    MIC_SETS.map(|s| s.pos.map(|m| m.map(|v| v as f64)))
}

/// The plate as a set of small pistons in the plane z = 0, and the microphones that hear it.
pub struct Radiator {
    /// Board coordinates of each piston.
    pub xy: Vec<[f64; 2]>,
    /// Area of each piston, m².
    pub area: f64,
    pub mics: Mics,
}

/// Mirror image of a point in the plane of the open lid.
pub fn lid_image(p: [f64; 3]) -> [f64; 3] {
    let (s, c) = (LID_ANGLE as f64).sin_cos();
    // Unit normal of the lid plane, which contains the hinge line and rises toward +x.
    let (nx, nz) = (-s, c);
    let d = (p[0] - LID_HINGE_X as f64) * nx + (p[2] - LID_HINGE_Z as f64) * nz;
    [p[0] - 2.0 * d * nx, p[1], p[2] - 2.0 * d * nz]
}

/// Microphone positions of set `set` and the common distance `r0` of the pair to the centre of
/// the pistons. Removing `r0` drops the pair's common travel time and keeps the difference
/// between its channels.
fn pair(rad: &Radiator, set: usize) -> ([[f64; 3]; 2], f64) {
    let count = rad.xy.len().max(1) as f64;
    let centre = rad.xy.iter().fold([0.0, 0.0], |c, p| [c[0] + p[0] / count, c[1] + p[1] / count]);
    let pos = rad.mics[set];
    let dist = |m: [f64; 3]| ((m[0] - centre[0]).powi(2) + (m[1] - centre[1]).powi(2) + m[2] * m[2]).sqrt();
    (pos, 0.5 * (dist(pos[0]) + dist(pos[1])))
}

/// Rayleigh sums `Σ shape·gain·e^(−jk(r − r0))/r` at frequency `freq`, as (re, im),
/// per microphone set and channel: direct path plus the lid image, with the common
/// travel time `r0` of each pair removed.
pub fn rayleigh_sums(rad: &Radiator, shape: &[f64], freq: f64) -> Sums {
    let k = 2.0 * PI * freq / C_AIR;
    let mut out = [[(0.0f64, 0.0f64); 2]; 3];
    for set in 0..3 {
        let (pos, r0) = pair(rad, set);
        let dist = |m: [f64; 3], x: f64, y: f64| ((m[0] - x).powi(2) + (m[1] - y).powi(2) + m[2] * m[2]).sqrt();
        for ch in 0..2 {
            let direct = pos[ch];
            let image = lid_image(direct);
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (p, s) in rad.xy.iter().zip(shape) {
                for (m, gain) in [(direct, 1.0), (image, LID_REFLECTION)] {
                    let r = dist(m, p[0], p[1]).max(0.02);
                    let phase = -k * (r - r0);
                    re += gain * s * phase.cos() / r;
                    im += gain * s * phase.sin() / r;
                }
            }
            out[set][ch] = (re, im);
        }
    }
    out
}

/// The unbaffled board's counterpart of `rayleigh_sums`, in the same units: the pressure of the
/// boundary-element solution at the microphones, direct path plus the lid image with the common
/// travel time removed, divided by the Rayleigh sum's factor jωρ·area/(2π). With it the decay
/// rate, 1/s, that this radiation gives a mode of unit modal mass.
pub fn unbaffled_sums(rad: &Radiator, screen: &Unbaffled, shape: &[f64], freq: f64) -> (Sums, f64) {
    let omega = 2.0 * PI * freq;
    let k = omega / C_AIR;
    let (mu, loss) = screen.radiate(shape, freq);
    let mut out = [[(0.0f64, 0.0f64); 2]; 3];
    for set in 0..3 {
        let (pos, r0) = pair(rad, set);
        for ch in 0..2 {
            let p = screen.screen.field(&mu, freq, pos[ch]) + screen.screen.field(&mu, freq, lid_image(pos[ch])) * LID_REFLECTION;
            let s = p * c64::new((k * r0).cos(), (k * r0).sin()) / c64::new(0.0, omega * RHO_AIR * rad.area / (2.0 * PI));
            out[set][ch] = (s.re, s.im);
        }
    }
    (out, loss)
}

/// Share of the Rayleigh sum in the radiation of a mode at `freq`: none below `UNBAFFLED_BELOW`,
/// all of it above `BAFFLED_ABOVE`, rising evenly in between.
pub fn baffled_share(freq: f64) -> f64 {
    ((freq - UNBAFFLED_BELOW) / (BAFFLED_ABOVE - UNBAFFLED_BELOW)).clamp(0.0, 1.0)
}

/// The sum that stands the share `w` of the way from `low` to `high`: its size goes evenly from
/// the one's to the other's and its phase turns the short way round. A straight mean of the two
/// complex numbers could cancel where the two laws give a microphone opposite phases; this
/// cannot fall below the smaller of the two sizes.
pub fn blend(low: (f64, f64), high: (f64, f64), w: f64) -> (f64, f64) {
    if w <= 0.0 {
        return low;
    }
    if w >= 1.0 {
        return high;
    }
    let (a, b) = (low.0.hypot(low.1), high.0.hypot(high.1));
    let size = (1.0 - w) * a + w * b;
    // A silent law has no phase of its own: the other's holds.
    let (pa, pb) = match (a > 0.0, b > 0.0) {
        (true, true) => (low.1.atan2(low.0), high.1.atan2(high.0)),
        (true, false) => (low.1.atan2(low.0), low.1.atan2(low.0)),
        (false, _) => (high.1.atan2(high.0), high.1.atan2(high.0)),
    };
    let turn = (pb - pa + PI).rem_euclid(2.0 * PI) - PI;
    let phase = pa + w * turn;
    (size * phase.cos(), size * phase.sin())
}

/// How far apart the two laws are at one microphone: the phase from `low` to `high`, degrees
/// within ±180, and what a straight mean of the two complex sums at the share `w` would have
/// lost against `blend`, dB (for the cross-fade table of `--unbaffled-study`).
pub fn apart(low: (f64, f64), high: (f64, f64), w: f64) -> (f64, f64) {
    let phase = (low.0 * high.1 - low.1 * high.0).atan2(low.0 * high.0 + low.1 * high.1).to_degrees();
    let straight = ((1.0 - w) * low.0 + w * high.0).hypot((1.0 - w) * low.1 + w * high.1);
    let blended = blend(low, high, w);
    (phase, 20.0 * (straight.max(1.0e-300) / blended.0.hypot(blended.1).max(1.0e-300)).log10())
}

/// The sums the solver uses for a mode at `freq`: the unbaffled board's below the change-over,
/// the Rayleigh integral's above, and their blend in between, so that neighbouring modes never
/// meet a step; and the decay rate radiation gives the mode, which fades out with the unbaffled
/// board's share (above the change-over it is in the wood's loss factor). The old low-frequency factor
/// f/sqrt(f² + 90²) stood for the loss that the boundary elements now compute; above the
/// change-over it was worth less than 0.1 dB and is gone.
pub fn radiation_sums(rad: &Radiator, screen: &Unbaffled, shape: &[f64], freq: f64) -> (Sums, f64) {
    let w = baffled_share(freq);
    let zero = [[(0.0, 0.0); 2]; 3];
    let (low, loss) = if w < 1.0 { unbaffled_sums(rad, screen, shape, freq) } else { (zero, 0.0) };
    let high = if w > 0.0 { rayleigh_sums(rad, shape, freq) } else { zero };
    (std::array::from_fn(|set| std::array::from_fn(|ch| blend(low[set][ch], high[set][ch], w))), (1.0 - w) * loss)
}

/// Pressure per unit modal acceleration of one mode moving at frequency `freq`, as a
/// complex number (re, im) per microphone set and channel: `ρ/(2π)·area·Σ…`.
pub fn accel_weights(rad: &Radiator, screen: &Unbaffled, shape: &[f64], freq: f64) -> Sums {
    let c = RHO_AIR / (2.0 * PI) * rad.area;
    radiation_sums(rad, screen, shape, freq).0.map(|set| set.map(|(re, im)| (c * re, c * im)))
}

/// Pressure weights of one mode: `p(t) = mic_p·q(t) + mic_v·dq/dt` for modal
/// coordinate `q`, per microphone set and channel, and the decay rate (1/s) that the mode's
/// radiation adds to its own. `shape` has one value per piston and unit modal mass.
/// Exact while the mode moves at its own frequency `freq`.
pub fn mic_weights(rad: &Radiator, screen: &Unbaffled, shape: &[f64], freq: f64) -> ([[f32; 2]; 3], [[f32; 2]; 3], f64) {
    let omega = 2.0 * PI * freq;
    let (sums, loss) = radiation_sums(rad, screen, shape, freq);
    let (mut mic_p, mut mic_v) = ([[0.0f32; 2]; 3], [[0.0f32; 2]; 3]);
    for set in 0..3 {
        for ch in 0..2 {
            let (re, im) = sums[set][ch];
            // p = −ω²·ρ/(2π) · q · Σ shape·area·e^(−jkr)/r
            let scale = -omega * omega * RHO_AIR / (2.0 * PI) * rad.area;
            mic_p[set][ch] = (scale * re) as f32;
            mic_v[set][ch] = (scale * im / omega) as f32;
        }
    }
    (mic_p, mic_v, loss)
}

/// A microphone's low-cut: a high-pass of the first order, or of the second with a flat pass
/// band (Butterworth), 3 dB down at `corner` Hz.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LowCut {
    pub corner: f64,
    pub order: u32,
}

impl LowCut {
    /// Gain and phase at `freq`.
    pub fn response(&self, freq: f64) -> c64 {
        let jx = c64::new(0.0, freq / self.corner);
        match self.order {
            1 => jx / (jx + 1.0),
            2 => jx * jx / (jx * jx + jx * 2.0f64.sqrt() + 1.0),
            other => panic!("a low-cut of order {other} is not modelled"),
        }
    }

    /// The weights of one pair for a mode at `freq`, as the pair's low-cut passes them on.
    pub fn apply(&self, mic_p: &mut [f32; 2], mic_v: &mut [f32; 2], freq: f64) {
        let omega = 2.0 * PI * freq;
        let h = self.response(freq);
        for ch in 0..2 {
            // p(t) = Re[(mic_p + jω·mic_v)·q] for q = e^(jωt).
            let w = h * c64::new(mic_p[ch] as f64, omega * mic_v[ch] as f64);
            mic_p[ch] = w.re as f32;
            mic_v[ch] = (w.im / omega) as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BoardModel;

    #[test]
    fn lid_image_is_a_reflection() {
        let p = [0.9, 0.4, 0.2];
        let q = lid_image(p);
        let back = lid_image(q);
        assert!((0..3).all(|a| (back[a] - p[a]).abs() < 1.0e-12));
        assert!(q[2] > p[2], "the image of a point under the lid lies above it");
        // A point on the lid is its own image.
        let on = [LID_HINGE_X as f64 + 1.0, 0.3, LID_HINGE_Z as f64 + (LID_ANGLE as f64).tan()];
        let img = lid_image(on);
        assert!((0..3).all(|a| (img[a] - on[a]).abs() < 1.0e-9));
    }

    #[test]
    fn a_small_source_is_louder_at_the_close_microphones() {
        // One piston of the coarse board, under the Close pair. Power summed over a few
        // frequencies: the direct path and its image in the lid form a comb, and a single
        // frequency can fall in a notch (the Close left microphone has one near 500 Hz for this
        // source).
        let (rad, screen, _) = coarse();
        let at = (0..rad.xy.len()).min_by(|&a, &b| {
            let d = |i: usize| (rad.xy[i][0] - 0.7).hypot(rad.xy[i][1] - 0.8);
            d(a).total_cmp(&d(b))
        }).unwrap();
        let mut shape = vec![0.0; rad.xy.len()];
        shape[at] = 1.0;
        let mut pow = [0.0f64; 3];
        for f in [125.0, 250.0, 500.0, 1000.0, 2000.0] {
            let (p, v, _) = mic_weights(&rad, &screen, &shape, f);
            let omega = 2.0 * PI * f;
            for (set, pw) in pow.iter_mut().enumerate() {
                *pw += (p[set][0] as f64).powi(2) + (v[set][0] as f64 * omega).powi(2);
            }
        }
        let mag = |set: usize| pow[set].sqrt();
        assert!(mag(1) > 0.0 && mag(1).is_finite());
        assert!(mag(1) > 2.0 * mag(2), "close {} room {}", mag(1), mag(2));
    }

    /// A coarse board with its rim, and a shape with a few patches of either sign.
    fn coarse() -> (Radiator, Unbaffled, Vec<f64>) {
        let board = BoardModel::new(0.05);
        let moving = board.moving_nodes();
        let xy: Vec<[f64; 2]> = moving.iter().map(|&n| board.node_board_xy(n)).collect();
        let shape = xy.iter().map(|p| (3.0 * p[0]).sin() * (2.5 * p[1]).sin() + 0.4).collect();
        (Radiator { xy, area: 0.05 * 0.05, mics: default_mics() }, Unbaffled::new(&board, BLOCK, Some(RIM), None), shape)
    }

    fn power(s: Sums, set: usize) -> f64 {
        s[set].iter().map(|(re, im)| re * re + im * im).sum()
    }

    #[test]
    fn the_law_changes_from_the_unbaffled_board_to_the_board_in_a_wall_without_a_step() {
        assert_eq!(baffled_share(40.0), 0.0);
        assert_eq!(baffled_share(UNBAFFLED_BELOW), 0.0);
        assert!((baffled_share(0.5 * (UNBAFFLED_BELOW + BAFFLED_ABOVE)) - 0.5).abs() < 1.0e-12);
        assert_eq!(baffled_share(BAFFLED_ABOVE), 1.0);
        assert_eq!(baffled_share(5000.0), 1.0);
        let (rad, screen, shape) = coarse();
        let same = |a: Sums, b: Sums| (0..3).all(|s| (0..2).all(|c| (a[s][c].0 - b[s][c].0).abs() < 1.0e-9 && (a[s][c].1 - b[s][c].1).abs() < 1.0e-9));
        assert!(same(radiation_sums(&rad, &screen, &shape, UNBAFFLED_BELOW).0, unbaffled_sums(&rad, &screen, &shape, UNBAFFLED_BELOW).0));
        assert!(same(radiation_sums(&rad, &screen, &shape, BAFFLED_ABOVE).0, rayleigh_sums(&rad, &shape, BAFFLED_ABOVE)));
        let mid = 0.5 * (UNBAFFLED_BELOW + BAFFLED_ABOVE);
        // Half way the size of each sum is the mean of the two sizes: no microphone falls into a
        // hole when the two laws disagree in phase.
        let (low, high, both) = (unbaffled_sums(&rad, &screen, &shape, mid).0, rayleigh_sums(&rad, &shape, mid), radiation_sums(&rad, &screen, &shape, mid).0);
        let size = |z: (f64, f64)| z.0.hypot(z.1);
        assert!((0..3).all(|s| (0..2).all(|c| (size(both[s][c]) - 0.5 * (size(low[s][c]) + size(high[s][c]))).abs() < 1.0e-9 * size(low[s][c]))));
        // The weights follow the same sums on either side.
        let (p, v, loss) = mic_weights(&rad, &screen, &shape, 2000.0);
        assert_eq!(loss, 0.0, "above the change-over radiation is in the wood's loss factor");
        let (omega, sums) = (2.0 * PI * 2000.0, rayleigh_sums(&rad, &shape, 2000.0));
        let scale = -omega * omega * RHO_AIR / (2.0 * PI) * rad.area;
        assert!((p[0][1] as f64 / (scale * sums[0][1].0) - 1.0).abs() < 1.0e-5 && (v[0][1] as f64 / (scale * sums[0][1].1 / omega) - 1.0).abs() < 1.0e-5);
    }

    #[test]
    fn a_low_mode_is_much_quieter_at_the_pianists_ears_than_a_board_in_a_wall_would_be() {
        // At 60 Hz the board's two faces nearly cancel towards the Player and Room pairs, which
        // sit near its plane and outside the case: at least 6 dB under the Rayleigh sum.
        let (rad, screen, _) = coarse();
        let ones = vec![1.0; rad.xy.len()];
        let (law, wall) = (radiation_sums(&rad, &screen, &ones, 60.0).0, rayleigh_sums(&rad, &ones, 60.0));
        for set in [0, 2] {
            let db = 10.0 * (power(law, set) / power(wall, set)).log10();
            assert!((-30.0..-6.0).contains(&db), "set {set}: {db} dB against the board in a wall");
        }
    }

    #[test]
    fn a_blend_of_two_sums_cannot_cancel() {
        // Two laws that give a microphone the same size and opposite phase: a straight mean of
        // the complex numbers would be silence. The blend's size goes evenly from one to the
        // other and its phase turns the short way round.
        let size = |z: (f64, f64)| z.0.hypot(z.1);
        assert!((size(blend((1.0, 0.0), (-1.0, 0.0), 0.5)) - 1.0).abs() < 1.0e-12);
        assert!((size(blend((0.3, 0.4), (-0.6, -0.8), 0.25)) - 0.625).abs() < 1.0e-12);
        let half = blend((2.0, 0.0), (0.0, 1.0), 0.5);
        assert!((half.0 - 1.5 * 0.5f64.sqrt()).abs() < 1.0e-12 && (half.1 - 1.5 * 0.5f64.sqrt()).abs() < 1.0e-12, "{half:?}");
        // The short way: from −170° to +170° through 180°, not through 0°.
        let (a, b) = ((-170.0f64).to_radians(), 170.0f64.to_radians());
        let through = blend((a.cos(), a.sin()), (b.cos(), b.sin()), 0.5);
        assert!((through.0 + 1.0).abs() < 1.0e-12 && through.1.abs() < 1.0e-12, "{through:?}");
        // The ends are the two sums themselves, and a silent law leaves the other's phase.
        assert_eq!(blend((0.3, -0.7), (5.0, 2.0), 0.0), (0.3, -0.7));
        assert_eq!(blend((0.3, -0.7), (5.0, 2.0), 1.0), (5.0, 2.0));
        let faded = blend((0.0, 0.0), (0.0, 2.0), 0.5);
        assert!(faded.0.abs() < 1.0e-12 && (faded.1 - 1.0).abs() < 1.0e-12, "{faded:?}");
    }

    #[test]
    fn two_laws_apart_in_phase_lose_level_in_a_straight_mean_and_none_in_the_blend() {
        // In phase a straight mean of the two complex sums is the blend. A quarter turn apart it
        // is 3 dB under the blend half way, and opposed it is silence.
        let (phase, loss) = apart((2.0, 0.0), (1.0, 0.0), 0.5);
        assert!(phase.abs() < 1.0e-9 && loss.abs() < 1.0e-9, "{phase} deg, {loss} dB");
        let (phase, loss) = apart((1.0, 0.0), (0.0, 1.0), 0.5);
        assert!((phase - 90.0).abs() < 1.0e-9 && (loss + 10.0 * 2.0f64.log10()).abs() < 1.0e-9, "{phase} deg, {loss} dB");
        let (phase, loss) = apart((0.0, 1.0), (1.0, 0.0), 0.25);
        // (0.75j + 0.25) against the blend's size 1: 10·log10(0.625).
        assert!((phase + 90.0).abs() < 1.0e-9 && (loss - 10.0 * 0.625f64.log10()).abs() < 1.0e-9, "{phase} deg, {loss} dB");
        let (phase, loss) = apart((1.0, 0.0), (-1.0, 0.0), 0.5);
        assert!((phase.abs() - 180.0).abs() < 1.0e-9 && loss < -200.0, "{phase} deg, {loss} dB");
    }

    #[test]
    fn radiation_takes_its_share_of_a_low_modes_loss_and_fades_out_over_the_change_over() {
        let (rad, screen, shape) = coarse();
        let (_, low) = unbaffled_sums(&rad, &screen, &shape, 300.0);
        assert!(low > 0.0);
        assert_eq!(radiation_sums(&rad, &screen, &shape, 300.0).1, low);
        let mid = 0.5 * (UNBAFFLED_BELOW + BAFFLED_ABOVE);
        let (half, whole) = (radiation_sums(&rad, &screen, &shape, mid).1, unbaffled_sums(&rad, &screen, &shape, mid).1);
        assert!(whole > 0.0 && (half / whole - 0.5).abs() < 1.0e-12, "{half} of {whole} 1/s");
        assert_eq!(radiation_sums(&rad, &screen, &shape, BAFFLED_ABOVE).1, 0.0);
        assert_eq!(mic_weights(&rad, &screen, &shape, 300.0).2, low);
    }

    #[test]
    fn a_low_cut_takes_3_db_and_turns_the_phase_at_its_corner() {
        let (first, second) = (LowCut { corner: 160.0, order: 1 }, LowCut { corner: 80.0, order: 2 });
        // First order: jx/(1 + jx), at the corner (1 + j)/2. Second order with a flat pass band:
        // (jx)²/((jx)² + √2·jx + 1), at the corner j/√2, an octave below 0.2425 (−12.3 dB).
        let (a, b) = (first.response(160.0), second.response(80.0));
        assert!((a - c64::new(0.5, 0.5)).norm() < 1.0e-12, "{a:?}");
        assert!((b - c64::new(0.0, 0.5f64.sqrt())).norm() < 1.0e-12, "{b:?}");
        assert!((second.response(40.0).norm() - 0.25 / (1.0f64 + 0.0625).sqrt()).abs() < 1.0e-12);
        assert!((first.response(16_000.0) - 1.0).norm() < 0.011 && (second.response(8000.0) - 1.0).norm() < 0.015);
        // On a pair's weights: a mode at the corner that the pair heard in phase with its motion
        // is heard 3 dB weaker and a quarter of a period early.
        let omega = 2.0 * PI * 80.0;
        let (mut p, mut v) = ([1.0f32, -2.0], [0.0f32, 0.0]);
        second.apply(&mut p, &mut v, 80.0);
        assert!(p[0].abs() < 1.0e-6 && (v[0] as f64 * omega - 0.5f64.sqrt()).abs() < 1.0e-6, "{p:?} {v:?}");
        assert!(p[1].abs() < 1.0e-6 && (v[1] as f64 * omega + 2.0 * 0.5f64.sqrt()).abs() < 1.0e-6, "{p:?} {v:?}");
    }

    #[test]
    fn near_1_khz_the_unbaffled_board_and_the_board_in_a_wall_agree_in_level_and_phase() {
        // The two laws must be in the same units. At 1 kHz the bare board is three wavelengths
        // across, so a microphone that looks at its face hears nearly what it would hear from a
        // board in a wall: the Close and Room pairs within 1 dB and in phase (correlation 0.95 to
        // 1.00) for a board all in phase and for one in patches. A factor of two or a turned
        // sign in either law would show. (The Player pair sits near the board's plane, where the
        // bare board's faces still cancel in part: 5 to 8 dB less.) One piston to a panel, 0.05 m.
        let board = BoardModel::new(0.05);
        let xy: Vec<[f64; 2]> = board.moving_nodes().iter().map(|&n| board.node_board_xy(n)).collect();
        let patches: Vec<f64> = xy.iter().map(|p| (3.0 * p[0]).sin() * (2.5 * p[1]).sin() + 0.4).collect();
        let ones = vec![1.0; xy.len()];
        let rad = Radiator { xy, area: 0.05 * 0.05, mics: default_mics() };
        let screen = Unbaffled::new(&board, 1, None, None);
        for shape in [&ones, &patches] {
            let (un, ray) = (unbaffled_sums(&rad, &screen, shape, 1000.0).0, rayleigh_sums(&rad, shape, 1000.0));
            for set in [1, 2] {
                let db = 10.0 * (power(un, set) / power(ray, set)).log10();
                let cross: f64 = (0..2).map(|c| un[set][c].0 * ray[set][c].0 + un[set][c].1 * ray[set][c].1).sum();
                let correlation = cross / (power(un, set) * power(ray, set)).sqrt();
                assert!(db.abs() < 2.0 && correlation > 0.9, "set {set}: {db:+.2} dB, correlation {correlation:+.3}");
            }
            let player = 10.0 * (power(un, 0) / power(ray, 0)).log10();
            assert!((-10.0..-2.0).contains(&player), "Player: {player:+.2} dB");
        }
    }
}
