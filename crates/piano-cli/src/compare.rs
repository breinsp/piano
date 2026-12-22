//! Differences between two analyses of the same performance, as Markdown tables.

use crate::analyze::{Analysis, NoteAnalysis};

/// Ratios of the first analysis to the second outside these ranges are flagged with `!`.
pub const B_BAND: (f64, f64) = (0.5, 2.0);
pub const T60_BAND: (f64, f64) = (0.6, 1.4);
pub const CENTROID_BAND: (f64, f64) = (0.75, 1.25);
/// Largest accepted difference in the level gained from the softest to the loudest velocity, dB.
pub const DYNAMICS_DB: f64 = 4.0;

pub struct Comparison {
    pub markdown: String,
    /// Number of figures outside their range.
    pub flags: usize,
    /// Median level of the first analysis above the second, dB.
    #[allow(dead_code)] // read by the tests; the command prints the table, which already ends with it
    pub level_offset_db: Option<f64>,
}

pub fn note_name(midi: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", NAMES[midi as usize % 12], midi as i32 / 12 - 1)
}

fn show(value: Option<f64>, digits: usize) -> String {
    value.map_or("–".to_string(), |v| format!("{v:.digits$}"))
}

fn scientific(value: Option<f64>) -> String {
    value.map_or("–".to_string(), |v| format!("{v:.2e}"))
}

fn ratio(a: Option<f64>, b: Option<f64>, band: (f64, f64), flags: &mut usize) -> String {
    match (a, b) {
        (Some(a), Some(b)) if a > 0.0 && b > 0.0 => {
            let r = a / b;
            if r < band.0 || r > band.1 {
                *flags += 1;
                format!("{r:.2} !")
            } else {
                format!("{r:.2}")
            }
        }
        _ => "–".to_string(),
    }
}

fn first_t60(note: &NoteAnalysis) -> Option<f64> {
    note.partials.iter().find(|p| p.n == 1).and_then(|p| p.t60)
}

fn first_centroid(note: &NoteAnalysis) -> Option<f64> {
    note.centroid.first().copied()
}

fn slopes(note: Option<&NoteAnalysis>) -> String {
    note.map_or("–".to_string(), |n| format!("{} / {}", show(n.early_slope, 1), show(n.late_slope, 1)))
}

/// Level gained from the softest to the loudest velocity of one key, dB.
fn dynamics(analysis: &Analysis, midi: u8) -> Option<f64> {
    let of_key: Vec<&NoteAnalysis> = analysis.notes.iter().filter(|n| n.midi == midi).collect();
    let soft = of_key.iter().min_by_key(|n| n.velocity)?;
    let loud = of_key.iter().max_by_key(|n| n.velocity)?;
    (loud.velocity > soft.velocity).then(|| loud.rms_db - soft.rms_db)
}

pub fn compare(a: &Analysis, b: &Analysis, name_a: &str, name_b: &str) -> Comparison {
    let mut flags = 0;
    let mut md = format!(
        "Ratios are {name_a} over {name_b}. `!` marks a figure outside its range: B {}–{}, decay time {}–{}, centroid {}–{}, dynamics within {} dB.\n\n",
        B_BAND.0, B_BAND.1, T60_BAND.0, T60_BAND.1, CENTROID_BAND.0, CENTROID_BAND.1, DYNAMICS_DB
    );
    md += &format!(
        "| Note | Vel | f1 {name_a} (Hz) | f1 difference (cents) | B {name_a} | B {name_b} | B ratio | T60 {name_a} (s) | T60 {name_b} (s) | T60 ratio | Centroid {name_a} (Hz) | Centroid {name_b} (Hz) | Centroid ratio | Early / late slope {name_a} (dB/s) | Early / late slope {name_b} (dB/s) |\n"
    );
    md += "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n";
    let mut offsets = Vec::new();
    for (index, x) in a.notes.iter().enumerate() {
        // The k-th note of a key and velocity in `a` pairs with the k-th such note in `b` (this shifts if one side skipped an earlier duplicate).
        let occurrence = a.notes[..index].iter().filter(|p| p.midi == x.midi && p.velocity == x.velocity).count();
        let y = b.notes.iter().filter(|y| y.midi == x.midi && y.velocity == x.velocity).nth(occurrence);
        if let Some(y) = y {
            offsets.push(x.rms_db - y.rms_db);
        }
        let cents = match (x.f1, y.and_then(|y| y.f1)) {
            (Some(p), Some(q)) => Some(1200.0 * (p / q).log2()),
            _ => None,
        };
        let (bx, by) = (x.inharmonicity, y.and_then(|y| y.inharmonicity));
        let (tx, ty) = (first_t60(x), y.and_then(first_t60));
        let (cx, cy) = (first_centroid(x), y.and_then(first_centroid));
        md += &format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            note_name(x.midi),
            x.velocity,
            show(x.f1, 2),
            show(cents, 1),
            scientific(bx),
            scientific(by),
            ratio(bx, by, B_BAND, &mut flags),
            show(tx, 1),
            show(ty, 1),
            ratio(tx, ty, T60_BAND, &mut flags),
            show(cx, 0),
            show(cy, 0),
            ratio(cx, cy, CENTROID_BAND, &mut flags),
            slopes(Some(x)),
            slopes(y),
        );
    }

    md += &format!("\n| Note | Softest to loudest {name_a} (dB) | Softest to loudest {name_b} (dB) | Difference (dB) |\n|---|---|---|---|\n");
    let mut keys: Vec<u8> = a.notes.iter().map(|n| n.midi).collect();
    keys.sort_unstable();
    keys.dedup();
    for midi in keys {
        let (ga, gb) = (dynamics(a, midi), dynamics(b, midi));
        let difference = match (ga, gb) {
            (Some(p), Some(q)) if (p - q).abs() > DYNAMICS_DB => {
                flags += 1;
                format!("{:.1} !", p - q)
            }
            (Some(p), Some(q)) => format!("{:.1}", p - q),
            _ => "–".to_string(),
        };
        md += &format!("| {} | {} | {} | {} |\n", note_name(midi), show(ga, 1), show(gb, 1), difference);
    }

    offsets.sort_by(|p, q| p.total_cmp(q));
    let level_offset_db = (!offsets.is_empty()).then(|| offsets[offsets.len() / 2]);
    md += &format!("\nMedian level of {name_a} above {name_b}: {} dB. Figures outside their range: {flags}.\n", show(level_offset_db, 1));
    Comparison { markdown: md, flags, level_offset_db }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::Partial;

    fn note(midi: u8, velocity: u8, b: f64, t60: f64, centroid: f64, rms_db: f64) -> NoteAnalysis {
        NoteAnalysis {
            midi,
            velocity,
            onset: 0.0,
            f1: Some(440.0),
            inharmonicity: Some(b),
            partials: vec![Partial { n: 1, freq: 440.0, level_db: -20.0, t60: Some(t60) }],
            centroid: vec![centroid],
            peak_db: rms_db + 10.0,
            rms_db,
            early_slope: Some(-12.0),
            late_slope: None,
        }
    }

    fn analysis(notes: Vec<NoteAnalysis>) -> Analysis {
        Analysis { sample_rate: 48_000, notes }
    }

    #[test]
    fn identical_analyses_raise_no_flags() {
        let a = analysis(vec![note(69, 40, 8.0e-4, 9.0, 900.0, -40.0), note(69, 120, 8.0e-4, 9.0, 1500.0, -22.0)]);
        let c = compare(&a, &a, "ours", "reference");
        assert_eq!(c.flags, 0);
        assert_eq!(c.level_offset_db, Some(0.0));
        assert!(c.markdown.contains("| A4 | 40 | 440.00 | 0.0 | 8.00e-4 | 8.00e-4 | 1.00 | 9.0 | 9.0 | 1.00 | 900 | 900 | 1.00 | -12.0 / – | -12.0 / – |"), "{}", c.markdown);
        assert!(c.markdown.contains("| A4 | 18.0 | 18.0 | 0.0 |"), "{}", c.markdown);
    }

    #[test]
    fn figures_outside_their_range_are_flagged() {
        let ours = analysis(vec![note(69, 40, 2.4e-3, 4.0, 990.0, -40.0), note(69, 120, 8.0e-4, 9.0, 1500.0, -30.0)]);
        let reference = analysis(vec![note(69, 40, 8.0e-4, 9.0, 900.0, -43.0), note(69, 120, 8.0e-4, 9.0, 1500.0, -25.0)]);
        let c = compare(&ours, &reference, "ours", "reference");
        // B three times too high, decay less than half as long, dynamics 8 dB short.
        // The centroid is 10 % off, which is within its range.
        assert_eq!(c.flags, 3, "{}", c.markdown);
        assert!(c.markdown.contains("| 3.00 ! |") && c.markdown.contains("| 0.44 ! |") && c.markdown.contains("| -8.0 ! |"), "{}", c.markdown);
        assert!(c.markdown.contains("| 1.10 |"));
        assert_eq!(c.level_offset_db, Some(3.0));
    }

    #[test]
    fn a_note_missing_from_the_reference_is_listed_without_ratios() {
        let ours = analysis(vec![note(73, 80, 8.0e-4, 9.0, 900.0, -30.0)]);
        let c = compare(&ours, &analysis(vec![]), "ours", "reference");
        assert_eq!(c.flags, 0);
        assert!(c.markdown.contains("| C#5 | 80 | 440.00 | – | 8.00e-4 | – | – |"), "{}", c.markdown);
        assert_eq!(c.level_offset_db, None);
    }

    #[test]
    fn notes_are_named_like_a_piano_keyboard() {
        assert_eq!((note_name(21), note_name(60), note_name(108)), ("A0".to_string(), "C4".to_string(), "C8".to_string()));
    }
}

#[cfg(test)]
mod pairing_tests {
    use super::*;
    use crate::analyze::Partial;

    fn repeated(t60: f64) -> NoteAnalysis {
        NoteAnalysis {
            midi: 69,
            velocity: 80,
            onset: 0.0,
            f1: Some(440.0),
            inharmonicity: Some(8.0e-4),
            partials: vec![Partial { n: 1, freq: 440.0, level_db: -20.0, t60: Some(t60) }],
            centroid: vec![900.0],
            peak_db: -10.0,
            rms_db: -20.0,
            early_slope: None,
            late_slope: None,
        }
    }

    #[test]
    fn repeated_notes_pair_in_order() {
        let a = Analysis { sample_rate: 48_000, notes: vec![repeated(4.0), repeated(8.0)] };
        let c = compare(&a, &a.clone(), "ours", "reference");
        assert_eq!(c.flags, 0, "{}", c.markdown);
        assert!(!c.markdown.contains(" ! |"), "{}", c.markdown);
    }
}
