//! Shared geometry of the instrument: soundboard outline, bridges, bridge
//! nodes and microphones. The engine, the soundboard solver and the 3D view
//! all read these so that picture and model agree.

use crate::kernels::NODES;

pub const N_KEYS: usize = 88;
/// First key with plain steel strings; keys below it are wound and sit on the bass bridge.
pub const FIRST_PLAIN_KEY: usize = 20;
/// Bridge nodes on the bass bridge. The rest are on the long bridge.
pub const BASS_NODES: usize = 4;

/// Soundboard outline, counter-clockwise.
pub const OUTLINE: [[f32; 2]; 12] = [
    [0.00, 0.00],
    [1.42, 0.00],
    [1.42, 0.45],
    [1.36, 0.75],
    [1.22, 1.05],
    [1.02, 1.35],
    [0.80, 1.62],
    [0.60, 1.85],
    [0.42, 2.00],
    [0.25, 2.05],
    [0.10, 2.00],
    [0.00, 1.85],
];

/// Direction of the wood grain, radians from +x (about 123°, along the long bridge).
pub const GRAIN_ANGLE: f32 = 2.147;
/// Where action and keybed knocks enter the soundboard.
pub const KEYBED_XY: [f32; 2] = [0.71, 0.12];

pub struct MicSet {
    pub name: &'static str,
    /// Left and right microphone positions.
    pub pos: [[f32; 3]; 2],
}

/// The three stereo pairs (board coordinates, m; z is the height above the soundboard).
///
/// Player is the pianist's ears and Room a pair in the hall. Close is the pair an engineer
/// hangs inside the case under the open lid, one microphone over the middle strings and one over
/// the treble's: 0.585 m (23 in) and 0.465 m (18 in) above the strings where they cross the
/// bridge (the solver's bridge is 0.035 m high), 0.73 m (29 in) apart. Recording guides ask for
/// 18 to 36 in between the two and 6 to 12 in above the strings (Winks, ProSoundWeb, Sweetwater),
/// so the pair hangs higher than usual.
///
/// The left place was chosen among five by the correlation of the two channels in octave bands,
/// the right one among four by the level of the high notes. Over the middle of the board, 0.45 m
/// behind the bridge of C6, the right microphone hears C6 to B6 5 to 6 dB more softly against the
/// middle octave. Here, near the treble bridge, their levels are the closest to a Steinway B's
/// (recorded with a microphone 8 in over the middle of its treble strings), neighbouring keys are
/// the most even, and no note is dead.
///
/// Inside the case the pair stands in the near field of the board's first modes. An engineer
/// answers that with the microphones' bass cut, and so does the solver: `CLOSE_LOW_CUT` in
/// `piano-soundboard`.
pub const MIC_SETS: [MicSet; 3] = [
    MicSet { name: "Player", pos: [[0.62, -0.75, 0.45], [0.80, -0.75, 0.45]] },
    MicSet { name: "Close", pos: [[0.75, 0.91, 0.62], [1.20, 0.35, 0.50]] },
    MicSet { name: "Room", pos: [[3.40, 0.65, 0.90], [3.40, 1.15, 0.90]] },
];

/// The lid is hinged along the bass side and opens toward the treble side.
pub const LID_HINGE_X: f32 = -0.05;
pub const LID_HINGE_Z: f32 = 0.30;
pub const LID_ANGLE: f32 = 0.646;

/// Speaking length of the strings of a (possibly fractional) key index.
pub fn speaking_length(key: f32) -> f32 {
    let ideal = 0.051 * 1.94f32.powf((87.0 - key) / 12.0);
    2.02 * (ideal / 2.02).tanh()
}

fn agraffe_plain(key: f32) -> [f32; 2] {
    [0.07 + 1.28 * key / 87.0, 0.03]
}

/// Bass bridge, straight from key 0 to key 19 (board coordinates, m).
///
/// Placed so that at A1 (key 12) the clear soundboard between the bridge's rim-side edge and
/// the inner rim is 250 mm, the figure Overs gives for the Steinway D ("Grand piano
/// rebuilding", APTTA convention lecture, 1998; he asks for at least 175 mm). The line lies
/// 0.21 m further along the strings towards the keyboard than it did before, where it stood
/// 5–11 cm from the clamped outline and the lowest board modes hardly moved it. Strings and
/// foot share this line. That the D's bass bridge stands on the board directly, with no apron,
/// is an assumption: it rests on the dealer-published specification ("continuous with treble,
/// doweled, glued and screwed to soundboard") and on forum reports that aprons belong to
/// smaller grands. The speaking lengths are kept, so the bass agraffes moved forward with the
/// line and lie 0.22–0.35 m in front of the board's front edge. That is further than on a real
/// D: this outline is shorter in the bass than a board that carries 2 m strings with 250 mm to
/// spare. Key 19's agraffe now sits at y = −0.225 and key 20's (plain) at y = +0.03, a 0.255 m
/// step where it was −0.008 against +0.03 before: bass and tenor agraffes no longer lie on one
/// line. Only the picture uses the agraffes; that step is an open item for the 3D view.
const BASS_BRIDGE_ENDS: [[f32; 2]; 2] = [[0.366, 1.741], [0.671, 1.344]];

/// Where the strings of a key cross the bridge.
pub fn bridge_xy(key: f32) -> [f32; 2] {
    if key < FIRST_PLAIN_KEY as f32 {
        let t = (key / 19.0).clamp(0.0, 1.0);
        let [a, b] = BASS_BRIDGE_ENDS;
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    } else {
        let a = agraffe_plain(key);
        [a[0], a[1] + speaking_length(key)]
    }
}

/// Where the speaking length starts (keyboard end of the string).
pub fn agraffe_xy(key: f32) -> [f32; 2] {
    if key < FIRST_PLAIN_KEY as f32 {
        let b = bridge_xy(key);
        let x = 0.08 + 0.27 * key / 19.0;
        let l = speaking_length(key);
        let dx = b[0] - x;
        [x, b[1] - (l * l - dx * dx).max(0.0).sqrt()]
    } else {
        agraffe_plain(key)
    }
}

/// Key index at which bridge node `j` sits.
pub fn node_key(j: usize) -> f32 {
    if j < BASS_NODES {
        19.0 * j as f32 / (BASS_NODES - 1) as f32
    } else {
        20.0 + 67.0 * (j - BASS_NODES) as f32 / (NODES - BASS_NODES - 1) as f32
    }
}

pub fn node_xy(j: usize) -> [f32; 2] {
    bridge_xy(node_key(j))
}

/// The two bridge nodes a key attaches between, and their interpolation weights.
pub fn key_nodes(key: usize) -> (usize, usize, f32, f32) {
    let (base, t, last) = if key < FIRST_PLAIN_KEY {
        (0, key as f32 * (BASS_NODES - 1) as f32 / 19.0, BASS_NODES - 2)
    } else {
        let span = (NODES - BASS_NODES - 1) as f32;
        (BASS_NODES, (key - FIRST_PLAIN_KEY) as f32 * span / 67.0, NODES - BASS_NODES - 2)
    };
    let a = (t.floor() as usize).min(last);
    let wb = t - a as f32;
    (base + a, base + a + 1, 1.0 - wb, wb)
}

/// Point-in-polygon test against `OUTLINE` (ray casting).
pub fn inside_outline(p: [f32; 2]) -> bool {
    let mut inside = false;
    let n = OUTLINE.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (OUTLINE[i], OUTLINE[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridges_and_keybed_lie_on_the_soundboard() {
        for k in 0..N_KEYS {
            let p = bridge_xy(k as f32);
            assert!(inside_outline(p), "key {k} bridge point {p:?}");
        }
        assert!(inside_outline(KEYBED_XY));
        assert!(!inside_outline([1.5, 1.0]));
    }

    #[test]
    fn the_close_pair_hangs_inside_the_case_between_the_rim_and_the_open_lid() {
        let close = MIC_SETS.iter().find(|s| s.name == "Close").unwrap();
        for m in close.pos {
            assert!(inside_outline([m[0], m[1]]), "{m:?} is not over the soundboard");
            // Above the rim's top edge, which stands 0.16 m over the board, and under the lid.
            let lid = LID_HINGE_Z + (m[0] - LID_HINGE_X) * LID_ANGLE.tan();
            assert!(m[2] > 0.16 + 0.1 && m[2] < lid - 0.1, "{m:?}: rim's edge 0.16 m, lid {lid:.2} m");
        }
        // Recording guides put a spaced pair in the case 18 to 36 in apart, one microphone over the
        // treble strings: here within 0.25 m of where C6's strings cross the bridge.
        let (l, r) = (close.pos[0], close.pos[1]);
        let apart = ((l[0] - r[0]).powi(2) + (l[1] - r[1]).powi(2) + (l[2] - r[2]).powi(2)).sqrt();
        assert!((0.45..=0.92).contains(&apart), "the pair is {apart:.2} m apart");
        let c6 = bridge_xy(63.0);
        let off = (r[0] - c6[0]).hypot(r[1] - c6[1]);
        assert!(off < 0.25, "the right microphone hangs {off:.2} m beside C6's bridge");
        // The bass end of the board to the left microphone, the treble end to the right.
        assert!(l[0] < r[0] && l[1] > r[1], "{l:?} {r:?}");
    }

    #[test]
    fn string_between_agraffe_and_bridge_has_the_speaking_length() {
        for k in 0..N_KEYS {
            let (a, b) = (agraffe_xy(k as f32), bridge_xy(k as f32));
            let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            assert!((len - speaking_length(k as f32)).abs() < 1.0e-4, "key {k}");
        }
    }

    #[test]
    fn every_key_attaches_between_two_adjacent_nodes() {
        for k in 0..N_KEYS {
            let (a, b, wa, wb) = key_nodes(k);
            assert_eq!(b, a + 1);
            assert!(b < crate::kernels::NODES);
            assert!((wa + wb - 1.0).abs() < 1.0e-6 && wa >= 0.0 && wb >= 0.0);
            assert_eq!(a < BASS_NODES, k < FIRST_PLAIN_KEY);
            assert_eq!(b < BASS_NODES, k < FIRST_PLAIN_KEY);
            let key = wa * node_key(a) + wb * node_key(b);
            assert!((key - k as f32).abs() < 1.0e-3, "key {k} maps to {key}");
        }
    }
}
