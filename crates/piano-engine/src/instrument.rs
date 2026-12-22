//! Design of a generic 2.74 m concert grand: string scale, hammers, dampers.
//! All quantities are SI. Values come from published piano acoustics where there are any, and
//! are corrected against recordings of a real grand where a comment says so.

use crate::geometry::{speaking_length, FIRST_PLAIN_KEY, N_KEYS};
use std::f64::consts::PI;

pub const STEEL_E: f64 = 2.0e11;
pub const STEEL_RHO: f64 = 7850.0;

// The string's own losses: air drag, the wire's internal friction and a floor, nothing else.
// The bridge's share is not here: the soundboard takes it physically through the coupling.
// Built on the model of Valette and Cuesta, "Mécanique de la corde vibrante" (Hermès, 1993),
// in the form used by Issanchou, Bilbao, Le Carrou, Touzé and Doaré, J. Sound Vib. 393 (2017)
// 229–251, eq. (12): Q⁻¹ = Q⁻¹_air + Q⁻¹_ve + Q⁻¹_te with σ = π·f·Q⁻¹. Their constants are a
// fit to one electric-guitar string (D'Addario, 0.43 mm, 180.5 N, 196 Hz, their Table 1).
// For piano wire two of the three terms are changed: with those constants the string's own loss of C4 at 2–5 kHz exceeds the whole-note decay that
// was measured on pianos, bridge included (Bensa et al. 2003; Chaigne and Askenfelt 1994),
// and a part cannot exceed the whole.

/// Dynamic viscosity of air, Pa·s. Issanchou et al. 2017, section 2.3.1 ("usual values").
pub const AIR_VISCOSITY: f64 = 1.8e-5;
/// Density of air, kg/m³. Same source.
pub const AIR_DENSITY: f64 = 1.2;
/// Loss angle δ of high-carbon steel music wire in bending, the δ_ve of the model: material
/// loss measured by ring-down of clamped, unloaded music wire (0.2–0.47 mm, about 10 Hz to a
/// few kHz): 1.9 ± 0.1e-4 (Cagnoli et al., quoted by Heptonstall, Waller and Robertson,
/// arXiv:1506.03778, section IV) and 1.1 ± 0.2e-4 (Heptonstall et al., their mean). Taken as
/// 2.0e-4, Cagnoli et al.'s 1.9e-4 plus its error: the upper end of the material loss alone.
/// The thermoelastic part of the bending loss is not included. It is a relaxation peak (about
/// 110 Hz for 0.46 mm in Heptonstall et al.'s fit, strength about 2.3e-3, moving down with the
/// square of the diameter) whose tail falls as 1/f: at 1.5 and 3 kHz it adds about 2.5e-5 and
/// 1.3e-5 for the 1.2 mm wire, 6e-5 and 3e-5 for the 0.78 mm wire. Issanchou et al.'s 4.5e-3
/// is for an electric-guitar string and, used for piano wire, makes C4's own loss at 3–5 kHz
/// alone larger than the measured whole note.
pub const STEEL_LOSS_ANGLE: f64 = 2.0e-4;
/// The loss floor Q⁻¹ of a string at its fundamental, plain or wound. Fitted, with
/// `STRING_FLOOR_EXPONENT`, to the decays of the partials of a Steinway B's single notes; the
/// same order as Issanchou et al.'s constant Q⁻¹_te, 2.03e-4, for an electric-guitar string,
/// which stood here before. It is not a property of the wire's material: a material's loss acts
/// only on a tensioned string's bending energy and so is scaled down by the bending share (the
/// "dilution" of Heptonstall et al., eq. 3), which at a piano string's fundamental is under
/// 2 %. Its cause is not known.
pub const STRING_FLOOR_LOSS: f64 = 1.75e-4;
/// How the floor's σ grows over the partials of one string: σ_floor = π·f₁·Q⁻¹_floor·(f/f₁)^p.
/// p = 1 is Issanchou et al.'s constant Q⁻¹ (σ ∝ f); p = 0 is a σ the same for all partials of a
/// note, the frequency-independent b1 of the whole-note fits (Chaigne and Askenfelt 1994, eq. 3;
/// Bensa et al. 2003, eq. 6).
///
/// Measured, not derived: 0.85 and the 1.75e-4 above are the pair, on a grid of 0.05 and about
/// 0.25e-4, with which our partials decay most like those of the University of Iowa's Steinway B
/// (mf, C2 to B6), over 0.19-1.15 s and 1.15-2.65 s after the strike together. A loss the strings
/// of a key share adds exactly itself to the decay of every partial, so the fit needs no model of
/// the bridge beyond our own. With the keys resampled the exponent stays within 0.77 to 0.93 and
/// the floor within 1.3 to 2.0e-4 (10 and 90 %). The slow part of the fundamentals comes out
/// 0.4 to 1.1 dB/s faster than the Steinway's (octave medians, C3 to B5). See
/// `docs/measurements.md`. The recordings used reach no lower than C2 and no higher than B6;
/// beyond them the law is carried on.
///
/// Bensa et al.'s whole-note decay (their eq. 37, a fit to a grand measured at the bridge:
/// σ = b1 + b2·ξ², b1 = 4.4e-3·f₁ − 4e-2 1/s, b2 = 1.0e-6·f₁ + 1e-5 m²/s) asks for less loss, an
/// exponent near 0.6. Turning b2 into a rate needs the wave number ξ = 2π·f/c at a frequency, and the paper gives no string lengths;
/// ours were taken, c = 2·L·f₁. So converted that fit puts C3's whole note at 3 kHz at about
/// 8 dB/s where the Steinway's C3-F3 lose 9 to 11 dB/s there. The measured piano goes before the
/// converted fit: the string's own loss exceeds it at F2-F#3 (keys 20-33), by up to 1.72 times
/// at F2 near 2.6 kHz, and a test pins that.
///
/// One isolated piano string (Ege and Chaigne, arXiv:1101.4511: 810 Hz, 28.1 cm, rigid ends) lost
/// 1.12 and 1.97 1/s at 3.2 and 4.1 kHz; this law gives a string of that kind (0.95 mm assumed)
/// 1.72 and 2.12 1/s (with an exponent of 0.6: 1.46 and 1.71).
pub const STRING_FLOOR_EXPONENT: f64 = 0.85;

/// How a string loses energy on its own, apart from the bridge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StringLoss {
    /// A plain steel string: air drag on a cylinder of the wire's diameter, the internal
    /// friction of music wire in bending, and the loss floor, from the constants above.
    Steel,
    /// A wound bass string: the same floor, on top of a constant b1 (1/s) for the air on the
    /// winding and the friction between winding and core, for which no published figure for piano
    /// bass strings was found. b1 is what the former whole-note fit σ = b1 + b3·ω² had at the
    /// fundamental; the Steinway's C2-E2 leave it open (0.1 to 1.4 times it fit as well). The b3
    /// term is gone: it made the partials of C2-F2 above 2 kHz lose 21 dB/s on the string alone,
    /// where the Steinway's lose 6 to 9 in all.
    Wound { b1: f64 },
}

/// Frequency of partial `n` relative to partial 1 for inharmonicity `b`.
pub fn partial_ratio(n: f64, b: f64) -> f64 {
    n * ((1.0 + b * n * n) / (1.0 + b)).sqrt()
}

/// How much softer the felt is than the smooth stiffness law, from C5 to F6.
const TREBLE_FELT_SOFTENING: f64 = 0.35;
/// How much stiffer it is than that law from C7 up.
const TOP_FELT_STIFFENING: f64 = 1.45;
/// Last key (G4) with the smooth law's felt.
const TREBLE_FELT_RAMP_START: f64 = 46.0;
/// First key (C5) at the full softening.
const TREBLE_FELT_FULL_START: f64 = 51.0;
/// Last key (F6) at the full softening.
const TREBLE_FELT_FULL_END: f64 = 68.0;
/// First key (C7) at the full stiffening.
const TREBLE_FELT_RAMP_END: f64 = 75.0;

/// Factor on the felt's stiffness K of key `k`: 1 up to G4, down to `TREBLE_FELT_SOFTENING` at C5
/// on a log scale, held to F6, up to `TOP_FELT_STIFFENING` at C7 and held from there.
///
/// From A6 up it follows measured hammers: voiced Steinway D hammers on a force gauge at 2.8 m/s
/// ask for 1.1 at A6, 1.6 at D7 and 1.2 at F7 (Russell and Rossing; `tests/hammers.rs`), and the
/// contact on a grand's strings at mezzo-forte for about 2 at C7 (Askenfelt and Jansson, J.
/// Acoust. Soc. Am. 88, 1990, Fig. 7; `tests/treble.rs`). A softer felt there stays on the string
/// for two periods of the note and takes back what it gave: with 0.35 held to G6 and 1 from C7,
/// the fundamentals of F#6 to B6 start 2 dB lower.
///
/// From C5 to F6 the factor is the softest whose contact stays within 0.1 ms of that measured at
/// C5 and C6. The force gauge asks for 1.05 at A5, but with that felt the overtones of C5 to B6
/// come out 5 to 7 dB stronger, further from a Steinway B's (`tests/treble.rs`); a felt that
/// stiffens from A5 on instead of F6 still gives C6 to B6 5 dB more. So something other than the
/// felt keeps a real treble note's overtones down that this model lacks, and the soft felt stands
/// in for it.
fn treble_felt_factor(k: usize) -> f64 {
    let k = k as f64;
    let along = |from: f64, to: f64| ((k - from) / (to - from)).clamp(0.0, 1.0);
    let down = along(TREBLE_FELT_RAMP_START, TREBLE_FELT_FULL_START);
    let up = along(TREBLE_FELT_FULL_END, TREBLE_FELT_RAMP_END);
    TREBLE_FELT_SOFTENING.powf(down) * (TOP_FELT_STIFFENING / TREBLE_FELT_SOFTENING).powf(up)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn log_lerp(a: f64, b: f64, t: f64) -> f64 {
    a * (b / a).powf(t)
}

#[derive(Clone, Debug)]
pub struct NoteDesign {
    pub midi: u8,
    pub n_strings: usize,
    /// Speaking length, m.
    pub length: f64,
    /// Linear mass of one string, kg/m.
    pub mu: f64,
    /// Tension of one string at equal temperament, A4 = 440 Hz, N.
    pub tension: f64,
    /// Diameter of the steel wire (the core, for wound strings), m.
    pub core_diameter: f64,
    /// Inharmonicity coefficient B at the design tension.
    pub inharmonicity: f64,
    /// The string's own losses (air and internal); see `string_sigma`.
    pub loss: StringLoss,
    /// Hammer mass for the whole note, kg.
    pub hammer_mass: f64,
    /// Felt law F = K·ξ^p·(1 + λ·dξ/dt) for the whole note.
    pub felt_k: f64,
    pub felt_p: f64,
    /// The felt's loss, as `hammer::Felt::for_blow` takes it.
    pub felt_loss: f64,
    /// Strike point as a fraction of the speaking length, from the agraffe.
    pub strike_ratio: f64,
    /// Width of the felt's contact patch, m.
    pub hammer_width: f64,
    pub has_damper: bool,
    /// Centre of the damper felt as a fraction of the speaking length.
    pub damper_ratio: f64,
    /// Length of the damper felt, m.
    pub damper_len: f64,
    /// Equal-tempered frequency at A4 = 440 Hz.
    pub et_freq: f64,
}

impl NoteDesign {
    /// Decay rate σ, 1/s, of a string mode at `freq` Hz on one string of this note at
    /// `tension` N, from the string's own losses only.
    ///
    /// For `StringLoss::Steel`, with d the wire's diameter, I = π·d⁴/64, μ the linear mass and
    /// f₁ = sqrt(T/μ)/(2L) the fundamental of the string without stiffness at `tension` (below
    /// the true fundamental by the factor 1/sqrt(1 + B), about 1 % at C8):
    /// - air: drag per unit length R = 2π·η + 2π·d·sqrt(π·η·ρ·f), σ_air = R/(2μ);
    /// - internal friction: Q⁻¹_ve = δ·s, the loss angle δ times the share s of the mode's
    ///   energy held in bending, B·n²/(1 + B·n²) for partial n (`bending_share`);
    /// - floor: σ_floor = π·f₁·Q⁻¹_floor·(f/f₁)^p;
    ///
    /// and σ = σ_air + π·f·Q⁻¹_ve + σ_floor. For A4's fundamental this is 0.095 + 0.0002 +
    /// 0.242 = 0.34 1/s (T60 20 s); for A5's 0.63 1/s. For C4's partial at 3 kHz it is
    /// 0.22 + 0.07 + 1.14 = 1.4 1/s (12 dB/s). For `StringLoss::Wound` it is b1 + σ_floor.
    pub fn string_sigma(&self, freq: f64, tension: f64) -> f64 {
        // The fundamental without stiffness, as in the floor's definition above.
        let f1 = (tension / self.mu).sqrt() / (2.0 * self.length);
        let floor = PI * f1 * STRING_FLOOR_LOSS * (freq / f1).powf(STRING_FLOOR_EXPONENT);
        match self.loss {
            StringLoss::Wound { b1 } => b1 + floor,
            StringLoss::Steel => {
                let d = self.core_diameter;
                let drag = 2.0 * PI * AIR_VISCOSITY + 2.0 * PI * d * (PI * AIR_VISCOSITY * AIR_DENSITY * freq).sqrt();
                let sigma_air = drag / (2.0 * self.mu);
                let q_ve = STEEL_LOSS_ANGLE * self.bending_share(freq, tension);
                sigma_air + PI * freq * q_ve + floor
            }
        }
    }

    /// Share of a mode's energy held in bending, at `freq` Hz on one string of this note at
    /// `tension` N: x/(1 + x) with x = B·n², the mode's bending energy over its tension energy.
    /// x follows from the frequency through the stiff string's dispersion f = f₁·n·sqrt(1 + B·n²):
    /// with y = B·(f/f₁)² = 4π²·μ·E·I·f²/T², x·(1 + x) = y, so x = 2y/(1 + sqrt(1 + 4y)).
    pub(crate) fn bending_share(&self, freq: f64, tension: f64) -> f64 {
        let inertia = PI * self.core_diameter.powi(4) / 64.0;
        let y = 4.0 * PI * PI * self.mu * STEEL_E * inertia * freq * freq / (tension * tension);
        let x = 2.0 * y / (1.0 + (1.0 + 4.0 * y).sqrt());
        x / (1.0 + x)
    }
}

#[derive(Clone, Debug)]
pub struct Instrument {
    pub notes: Vec<NoteDesign>,
}

impl Instrument {
    pub fn concert_grand() -> Self {
        let mut notes = Vec::with_capacity(N_KEYS);
        for k in 0..N_KEYS {
            let t = k as f64 / 87.0;
            let et_freq = 440.0 * 2f64.powf((k as f64 - 48.0) / 12.0);
            let length = speaking_length(k as f32) as f64;
            let wound = k < FIRST_PLAIN_KEY;
            let n_strings = if k < 8 {
                1
            } else if wound {
                2
            } else {
                3
            };
            let (core_diameter, mu, tension) = if wound {
                let tb = k as f64 / 19.0;
                let tension = lerp(1300.0, 800.0, tb);
                (lerp(1.6e-3, 1.1e-3, tb), tension / (4.0 * length * length * et_freq * et_freq), tension)
            } else {
                let tp = (k - FIRST_PLAIN_KEY) as f64 / 67.0;
                let d = lerp(1.20e-3, 0.78e-3, tp);
                let mu = STEEL_RHO * PI * d * d / 4.0;
                (d, mu, 4.0 * length * length * et_freq * et_freq * mu)
            };
            let inharmonicity = PI.powi(3) * STEEL_E * core_diameter.powi(4) / (64.0 * tension * length * length);
            let strike_ratio = if k <= 50 { 0.12 } else { lerp(0.12, 0.065, (k - 50) as f64 / 37.0) };
            let damper_ratio = ((strike_ratio * length + 0.035) / length).min(0.45);
            // The former whole-note fit's b1, from 0.2 1/s at A0 towards 0.5 at C4.
            let loss = if wound { StringLoss::Wound { b1: log_lerp(0.2, 0.5, k as f64 / 39.0) } } else { StringLoss::Steel };
            notes.push(NoteDesign {
                midi: (k + 21) as u8,
                n_strings,
                length,
                mu,
                tension,
                core_diameter,
                inharmonicity,
                loss,
                hammer_mass: log_lerp(0.0105, 0.0038, t),
                // One line, softer from G#4 to A6 and stiffer above (`treble_felt_factor`), and steeper above A6. From A2 up
                // the line itself gives the blows of voiced Steinway D hammers on a force transducer
                // (Russell and Rossing 1998; `tests/hammers.rs`). Below, those
                // hammers were stiffer, by 1.7 times at D2 to 5.6 times at A0, but the transducer's
                // flat 9 mm head is not one or two strings that sink into the felt: with that
                // stiffness C2's string is brighter above 3 kHz than the measured one (Askenfelt and
                // Jansson, KTH lectures, Fig. 17), and it is not duller with this one.
                felt_k: log_lerp(4.0e8, 1.0e12, t)
                    * treble_felt_factor(k)
                    * 3f64.powf((k as f64 - 72.0).max(0.0) / 15.0),
                felt_p: lerp(2.3, 3.0, t),
                felt_loss: 0.6,
                strike_ratio,
                hammer_width: lerp(0.012, 0.006, t),
                has_damper: k < 71,
                damper_ratio,
                damper_len: lerp(0.05, 0.02, t).min(0.4 * length),
                et_freq,
            });
        }
        Instrument { notes }
    }

    /// Deviation from equal temperament, in cents, that makes octaves beat-free:
    /// 2:1 octaves upward from A4, 4:2 octaves downward from A3.
    pub fn stretch_cents(&self) -> [f64; N_KEYS] {
        let b = |k: usize| self.notes[k].inharmonicity;
        let mut f = [0.0f64; N_KEYS];
        for k in 36..=48 {
            f[k] = self.notes[k].et_freq;
        }
        for k in 49..N_KEYS {
            f[k] = f[k - 12] * partial_ratio(2.0, b(k - 12));
        }
        for k in (0..36).rev() {
            f[k] = f[k + 12] * partial_ratio(2.0, b(k + 12)) / partial_ratio(4.0, b(k));
        }
        let mut cents = [0.0f64; N_KEYS];
        for k in 0..N_KEYS {
            cents[k] = 1200.0 * (f[k] / self.notes[k].et_freq).log2();
        }
        cents
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_plausible() {
        let inst = Instrument::concert_grand();
        assert_eq!(inst.notes.len(), 88);
        assert_eq!(inst.notes.iter().map(|n| n.n_strings).sum::<usize>(), 236);
        assert_eq!(inst.notes.iter().filter(|n| n.has_damper).count(), 71);
        for pair in inst.notes.windows(2) {
            assert!(pair[1].length < pair[0].length);
        }
        for n in &inst.notes {
            assert!(n.tension > 500.0 && n.tension < 1900.0, "midi {} tension {}", n.midi, n.tension);
            assert!(n.inharmonicity > 5.0e-5 && n.inharmonicity < 3.0e-2, "midi {} B {}", n.midi, n.inharmonicity);
            let area = std::f64::consts::PI * n.core_diameter * n.core_diameter / 4.0;
            assert!(n.tension / area < 2.0e9, "midi {} wire stress", n.midi);
            assert!(n.damper_ratio > n.strike_ratio && n.damper_ratio < 0.5);
        }
        assert!((inst.notes[48].et_freq - 440.0).abs() < 1.0e-9);
    }

    #[test]
    fn stretch_follows_inharmonicity() {
        let inst = Instrument::concert_grand();
        let c = inst.stretch_cents();
        assert!(c[48].abs() < 1.0e-9);
        assert!(c[87] > 10.0 && c[87] < 80.0, "top note stretch {}", c[87]);
        assert!(c[0] < -1.0 && c[0] > -40.0, "bottom note stretch {}", c[0]);
        for k in 49..88 {
            assert!(c[k] >= c[k - 1] - 1.0e-9);
        }
    }

    #[test]
    fn plain_strings_lose_only_their_own_energy() {
        let inst = Instrument::concert_grand();
        let sigma = |k: usize, n: f64| {
            let nd = &inst.notes[k];
            nd.string_sigma(nd.et_freq * partial_ratio(n, nd.inharmonicity), nd.tension)
        };
        // A4: air 0.095 + floor 0.242 + internal friction 0.0002 1/s.
        assert!((sigma(48, 1.0) - 0.337).abs() < 0.01, "A4 {}", sigma(48, 1.0));
        assert!((sigma(60, 1.0) - 0.626).abs() < 0.02, "A5 {}", sigma(60, 1.0));
        for k in FIRST_PLAIN_KEY..N_KEYS {
            // The floor at the fundamental alone, and rising with the partial number.
            assert!(sigma(k, 1.0) > PI * inst.notes[k].et_freq * STRING_FLOOR_LOSS);
            assert!(sigma(k, 4.0) > sigma(k, 2.0) && sigma(k, 2.0) > sigma(k, 1.0));
        }
    }

    #[test]
    fn upper_partials_lose_on_the_string_about_what_the_steinways_lose_in_all() {
        // Decay of the partials of a Steinway B's single notes (University of Iowa, mf), the mean
        // of the rates over 0.19-1.15 s and 1.15-2.65 s after the strike, medians over six keys
        // (`docs/measurements.md`). Up there the bridge takes
        // little of a string's energy, so the string's own loss is most of the note's: at most 30 %
        // over it (the present worst is 26 %, C2-F2's highest group), and from C3 up at least three
        // quarters of it.
        // (middle key of the six, middle partial of the group, dB/s)
        let measured = [
            (17, 12.0, 8.4), (17, 18.0, 5.55), (17, 31.0, 7.4), // C2-F2, all but F2 wound
            (23, 12.0, 7.35), (23, 18.0, 6.8),                  // F#2-B2
            (29, 12.0, 9.15), (29, 18.0, 10.4),                 // C3-F3
            (35, 12.0, 10.05),                                  // F#3-B3
        ];
        let inst = Instrument::concert_grand();
        for (k, n, whole) in measured {
            let nd = &inst.notes[k];
            let own = 20.0 * std::f64::consts::LOG10_E * nd.string_sigma(nd.et_freq * partial_ratio(n, nd.inharmonicity), nd.tension);
            assert!(own <= 1.3 * whole, "key {k} partial {n}: own {own:.1} dB/s, the Steinway's {whole} in all");
            assert!(k < 27 || own >= 0.75 * whole, "key {k} partial {n}: own {own:.1} dB/s, the Steinway's {whole} in all");
        }
    }

    #[test]
    fn the_floor_grows_over_the_partials_of_every_string_as_the_steinways_decays_ask() {
        // Fitted to the decays of 60 keys with the keys resampled: exponent 0.77 to 0.93 (10 and
        // 90 %). What is left of a string's loss without the air, the bending and the windings'
        // constant is the floor; from the fundamental to ten times its frequency it grows by that
        // power of ten, on the wound strings as on the plain ones.
        let inst = Instrument::concert_grand();
        for (k, nd) in inst.notes.iter().enumerate() {
            let f1 = bare_fundamental(nd);
            let floor = |f: f64| {
                let sigma = nd.string_sigma(f, nd.tension);
                if k < FIRST_PLAIN_KEY {
                    sigma - log_lerp(0.2, 0.5, k as f64 / 39.0)
                } else {
                    let d = nd.core_diameter;
                    let air = (2.0 * PI * AIR_VISCOSITY + 2.0 * PI * d * (PI * AIR_VISCOSITY * AIR_DENSITY * f).sqrt()) / (2.0 * nd.mu);
                    sigma - air - PI * f * STEEL_LOSS_ANGLE * nd.bending_share(f, nd.tension)
                }
            };
            let exponent = (floor(10.0 * f1) / floor(f1)).log10();
            assert!((0.77..=0.93).contains(&exponent), "key {k}: exponent {exponent:.2}");
        }
    }

    #[test]
    fn bending_share_stays_a_share() {
        // For partial n of a stiff string the share of the energy held in bending is
        // B·n²/(1 + B·n²): below 1 at every frequency, and B·n² itself where that is small.
        let inst = Instrument::concert_grand();
        for k in FIRST_PLAIN_KEY..N_KEYS {
            let nd = &inst.notes[k];
            let (f1, b) = (bare_fundamental(nd), nd.inharmonicity);
            for n in 1..2000 {
                let x = b * (n * n) as f64;
                let f = f1 * n as f64 * (1.0 + x).sqrt();
                if f > 20_000.0 {
                    break;
                }
                let share = nd.bending_share(f, nd.tension);
                assert!(share < 1.0, "key {k} at {f:.0} Hz: share {share}");
                assert!((share / (x / (1.0 + x)) - 1.0).abs() < 1.0e-9, "key {k} partial {n}: {share} against {}", x / (1.0 + x));
                if x < 0.004 {
                    // The earlier first-order form, 4π²·μ·E·I·f²/T² = B·n²·(1 + B·n²).
                    let first_order = 4.0 * PI * PI * nd.mu * STEEL_E * (PI * nd.core_diameter.powi(4) / 64.0) * f * f / nd.tension.powi(2);
                    assert!((first_order / share - 1.0).abs() < 0.01, "key {k} partial {n}: {first_order} against {share}");
                }
            }
        }
    }

    /// The fundamental of a note's string without stiffness, at its design tension.
    fn bare_fundamental(nd: &NoteDesign) -> f64 {
        (nd.tension / nd.mu).sqrt() / (2.0 * nd.length)
    }

    /// Bensa, Bilbao, Kronland-Martinet and Smith, J. Acoust. Soc. Am. 114 (2003), eq. (37):
    /// the whole-note decay σ = b1 + b2·ξ², b1 = 4.4e-3·f₁ − 4e-2, b2 = 1.0e-6·f₁ + 1e-5, at the
    /// key's f₁, converted as stated at `STRING_FLOOR_EXPONENT`: ξ = 2π·f/c, c = 2·L·f₁ (ours).
    fn whole_note(nd: &NoteDesign, f: f64) -> f64 {
        let f1 = bare_fundamental(nd);
        let c = 2.0 * nd.length * f1;
        (4.4e-3 * f1 - 4.0e-2) + (1.0e-6 * f1 + 1.0e-5) * (2.0 * PI * f / c).powi(2)
    }

    #[test]
    fn plain_strings_lose_less_than_the_whole_note_measured_on_another_piano_from_g3_up() {
        // A second instrument's figure to hold against the fit of `STRING_FLOOR_EXPONENT`: from G3
        // (key 34) up the string's own loss stays under Bensa et al.'s whole note, from C4 (key 39)
        // up under four fifths of it. F2-F#3 (keys 20-33) exceed it between 2.5 and 3.4 kHz, where
        // the Steinway's own partials decay faster than that fit says
        // (`upper_partials_lose_on_the_string_about_what_the_steinways_lose_in_all`); their ceilings
        // sit a little above the present worst ratios (1.72, 1.66, 1.60, 1.54, 1.48, 1.43, 1.37,
        // 1.32, 1.26, 1.21, 1.16, 1.11, 1.07, 1.02) so that they cannot grow unnoticed. Tested at
        // the fundamental and at 40 frequencies spaced evenly in log from 0.2 to 5 kHz, those at
        // or above the fundamental.
        const G3: usize = 34;
        const C4: usize = 39;
        const LOW_CEILING: [f64; G3 - FIRST_PLAIN_KEY] = [1.75, 1.69, 1.63, 1.57, 1.51, 1.46, 1.40, 1.35, 1.29, 1.24, 1.19, 1.14, 1.10, 1.05];
        let inst = Instrument::concert_grand();
        for k in FIRST_PLAIN_KEY..N_KEYS {
            let nd = &inst.notes[k];
            let f1 = bare_fundamental(nd);
            let limit = if k < G3 { LOW_CEILING[k - FIRST_PLAIN_KEY] } else if k < C4 { 1.0 } else { 0.8 };
            let grid = (0..40).map(|i| 200.0 * 25f64.powf(i as f64 / 39.0));
            for f in std::iter::once(f1).chain(grid) {
                if f < f1 {
                    continue;
                }
                let ratio = nd.string_sigma(f, nd.tension) / whole_note(nd, f);
                assert!(ratio <= limit, "key {k} at {f:.0} Hz: own / whole note {ratio:.3}, limit {limit}");
            }
        }
    }

    #[test]
    fn upper_partials_keep_their_friction_and_the_floors_growth() {
        // Lower bound, C4's partials nearest 2, 3, 4 and 5 kHz: the string's own σ is at least
        // the sum of the three terms below. It guards the floor's growth (down to an exponent of
        // about 0.3) and that sum, not each term: near 3 kHz the law gives air 0.22 + bending
        // 0.07 + floor 1.14 = 1.4 1/s against a bound of about 0.54, so the air or the bending
        // term alone can be lost without this test failing.
        // - air drag, at least its formula (Issanchou et al. 2017);
        // - internal friction, at least the lower end of the material loss measured on music
        //   wire, 1.1 − 0.2 = 0.9e-4 (Heptonstall, Waller and Robertson, arXiv:1506.03778), times
        //   the share of the mode's energy held in bending;
        // - the floor's growth over the partials: at least twice the floor at the fundamental,
        //   π·f₁·Q⁻¹_floor. A floor without growth (exponent 0, the whole-note fits' b1) gives once
        //   that and fails; the law's 0.85 gives 5.6 to 12 times it here (7.9 near 3 kHz), and
        //   twice it is what an exponent of about 0.3 gives near 3 kHz.
        let inst = Instrument::concert_grand();
        let nd = &inst.notes[39];
        let d = nd.core_diameter;
        for target in [2000.0, 3000.0, 4000.0, 5000.0] {
            let n = (1..60).min_by(|&a, &b| {
                let fa = nd.et_freq * partial_ratio(a as f64, nd.inharmonicity);
                let fb = nd.et_freq * partial_ratio(b as f64, nd.inharmonicity);
                (fa - target).abs().total_cmp(&(fb - target).abs())
            });
            let f = nd.et_freq * partial_ratio(n.unwrap() as f64, nd.inharmonicity);
            let air = (2.0 * PI * AIR_VISCOSITY + 2.0 * PI * d * (PI * AIR_VISCOSITY * AIR_DENSITY * f).sqrt()) / (2.0 * nd.mu);
            let flat_floor = PI * bare_fundamental(nd) * STRING_FLOOR_LOSS;
            let lower = air + PI * f * 0.9e-4 * nd.bending_share(f, nd.tension) + 2.0 * flat_floor;
            let own = nd.string_sigma(f, nd.tension);
            assert!(own >= lower, "C4 at {f:.0} Hz: own {own:.3} 1/s, at least {lower:.3} 1/s");
        }
    }

    #[test]
    fn partial_ratio_is_one_for_the_fundamental() {
        assert!((partial_ratio(1.0, 3.0e-4) - 1.0).abs() < 1.0e-12);
        assert!(partial_ratio(2.0, 3.0e-4) > 2.0);
    }
}
