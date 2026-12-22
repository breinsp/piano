//! The hammers on their own: how fast a key throws them, and the blow they give, against
//! measurements on concert grands.
use piano_engine::engine::{hammer_speed, LiveParams};
use piano_engine::hammer::{Felt, Hammer};
use piano_engine::instrument::Instrument;
use std::f64::consts::PI;

/// Hammer speed for a MIDI velocity, m/s, on two reproducing grands: the line fitted to a Yamaha
/// Disklavier's own records against an accelerometer on the hammer, `57.96 + 71.3·log10(v)`
/// (Goebl and Bresin, "Are computer-controlled pianos a reliable tool in music performance
/// research?", MOSART workshop, 2001), and the map used for the Bösendorfer SE,
/// `52 + 25·log2(v)` (Goebl and Bresin, J. Acoust. Soc. Am. 114, 2003). Over the velocities most
/// notes are played at, ours lies between the two or within 5 % of them.
#[test]
fn a_key_throws_its_hammer_as_fast_as_on_two_measured_pianos() {
    let curve = LiveParams::default().velocity_curve;
    for midi in [50.0f64, 55.0, 60.0, 65.0, 70.0, 75.0, 80.0, 85.0, 90.0] {
        let disklavier = 10f64.powf((midi - 57.96) / 71.3);
        let bosendorfer = 2f64.powf((midi - 52.0) / 25.0);
        let (low, high) = (disklavier.min(bosendorfer), disklavier.max(bosendorfer));
        let ours = hammer_speed((midi / 127.0) as f32, curve);
        assert!(ours >= low / 1.05 && ours <= high * 1.05, "velocity {midi}: {ours:.2} m/s, measured {low:.2} to {high:.2}");
    }
}

/// The force of a hammer of `mass` thrown at a rigid wall at `speed` m/s, one value per `dt`.
fn blow_on_a_wall(mass: f64, felt: Felt, speed: f64, dt: f64) -> Vec<f64> {
    let mut h = Hammer::idle();
    h.strike(0.0, 0.0, speed, dt, mass, felt);
    let mut force = Vec::new();
    while h.active {
        force.push(h.step(0.0, 0.0, dt));
    }
    force
}

/// How strongly a blow excites an oscillator at `f` Hz: f·|F(f)|, the residual shock spectrum.
fn strength(force: &[f64], dt: f64, f: f64) -> f64 {
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (i, v) in force.iter().enumerate() {
        let a = 2.0 * PI * f * i as f64 * dt;
        re += v * a.cos();
        im += v * a.sin();
    }
    f * re.hypot(im)
}

/// Frequency at which a blow excites an oscillator most, Hz.
fn favoured_frequency(force: &[f64], dt: f64) -> f64 {
    (20..600).map(|i| 10.0 * i as f64).max_by(|a, b| strength(force, dt, *a).total_cmp(&strength(force, dt, *b))).unwrap()
}

/// The blow of key `number` (from 1) at `speed` m/s on a rigid wall.
fn blow(number: usize, speed: f64, dt: f64) -> Vec<f64> {
    let n = &Instrument::concert_grand().notes[number - 1];
    blow_on_a_wall(n.hammer_mass, Felt::for_blow(n.felt_k, n.felt_p, n.felt_loss, speed), speed, dt)
}

/// Russell and Rossing, "Testing the nonlinearity of piano hammers using residual shock spectra",
/// Acustica 84 (1998), Table I: thirteen voiced hammers of a Steinway D struck a force transducer
/// at 1 to 5 m/s, and the frequency each excites most follows a·v^b. (number of the key from 1,
/// a in Hz, b.)
const STEINWAY_D: [(usize, f64, f64); 13] = [
    (1, 763.2, 0.41),
    (6, 732.3, 0.39),
    (13, 639.7, 0.41),
    (18, 746.6, 0.36),
    (25, 723.2, 0.40),
    (30, 749.6, 0.44),
    (37, 755.6, 0.46),
    (42, 849.1, 0.40),
    (49, 827.1, 0.46),
    (61, 992.6, 0.48),
    (73, 1147.0, 0.50),
    (78, 1261.9, 0.64),
    (81, 1306.9, 0.62),
];

/// Within 12 % at 1, 2, 3 and 5 m/s from A2 to A4 and at A6. At A5 ours favours up to 27 % less: with
/// felt as stiff as measured, the notes from C5 to B5 have far more overtones than a real
/// Steinway's (`treble_felt_factor` in `instrument.rs`; `tests/treble.rs`), and the notes decide.
/// The two hammers above A6 stiffen faster with the blow (exponents 4.3 and 5.8 where the others
/// have 2.1 to 3.1) than our felt's smooth law: within 20 % there. The four below A2 are not held
/// to it: the transducer's head is flat and 9 mm wide, and their notes have one or two strings for
/// the felt to give way to (`instrument.rs`).
#[test]
fn the_hammers_strike_as_a_steinway_ds_do() {
    let dt = 1.0 / 192_000.0;
    let mut wrong = Vec::new();
    for (number, a, b) in STEINWAY_D.into_iter().filter(|h| h.0 >= 25) {
        let allowed = match number {
            ..=49 | 73 => 0.12,
            50..=72 => 0.27,
            _ => 0.20,
        };
        for speed in [1.0f64, 2.0, 3.0, 5.0] {
            let measured = a * speed.powf(b);
            let ours = favoured_frequency(&blow(number, speed, dt), dt);
            if (ours / measured - 1.0).abs() > allowed {
                wrong.push(format!("hammer {number} at {speed} m/s: {ours:.0} Hz, measured {measured:.0}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Well above the frequency a blow favours, soft blows of the same hammers fall off no faster than
/// hard ones: Russell and Rossing, Fig. 7, the lowest hammer and F7 at 1 and 4 m/s, read off to
/// about a tenth. Each figure is taken at the same multiple of the favoured frequency, dB under the
/// peak, and met within 6 dB.
#[test]
fn a_soft_blow_keeps_its_upper_frequencies() {
    let dt = 1.0 / 192_000.0;
    let mut wrong = Vec::new();
    for (number, speed, multiple, measured) in [
        (1usize, 1.0f64, 2.58f64, -14.2f64),
        (1, 4.0, 2.55, -15.2),
        (81, 1.0, 3.08, -12.9),
        (81, 4.0, 2.96, -17.9),
    ] {
        let force = blow(number, speed, dt);
        let peak = favoured_frequency(&force, dt);
        let ours = 20.0 * (strength(&force, dt, multiple * peak) / strength(&force, dt, peak)).log10();
        if (ours - measured).abs() > 6.0 {
            wrong.push(format!("hammer {number} at {speed} m/s, {multiple} times {peak:.0} Hz: {ours:.1} dB, measured {measured:.1}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
