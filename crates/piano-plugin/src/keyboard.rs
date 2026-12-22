//! The flat keyboard: where each key lies, which key a point hits, how hard, and which
//! computer keys play which notes. Pure geometry, no drawing.

use nih_plug_egui::egui::Key;

pub const FIRST_NOTE: u8 = 21;
pub const LAST_NOTE: u8 = 108;
/// Length of a black key as a share of a white key's.
const BLACK_LENGTH: f32 = 0.62;
/// Width of a black key as a share of a white key's.
const BLACK_WIDTH: f32 = 0.6;
/// Softest and loudest velocity a click can give.
const SOFT: f32 = 0.15;
const LOUD: f32 = 1.0;

fn is_black(note: u8) -> bool {
    matches!(note % 12, 1 | 3 | 6 | 8 | 10)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyRect {
    pub note: u8,
    pub black: bool,
    pub x0: f32,
    pub x1: f32,
    pub y0: f32,
    pub y1: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Layout {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Layout { x, y, w, h }
    }

    fn white_width(&self) -> f32 {
        self.w / 52.0
    }

    /// Number of white keys below `note`.
    fn whites_below(note: u8) -> usize {
        (FIRST_NOTE..note).filter(|n| !is_black(*n)).count()
    }

    pub fn key(&self, note: u8) -> KeyRect {
        let ww = self.white_width();
        let left = self.x + Self::whites_below(note) as f32 * ww;
        if is_black(note) {
            // A black key is centred on the border between its two white neighbours.
            let half = 0.5 * BLACK_WIDTH * ww;
            KeyRect { note, black: true, x0: left - half, x1: left + half, y0: self.y, y1: self.y + BLACK_LENGTH * self.h }
        } else {
            KeyRect { note, black: false, x0: left, x1: left + ww, y0: self.y, y1: self.y + self.h }
        }
    }

    /// All 88 keys, lowest first.
    pub fn keys(&self) -> impl Iterator<Item = KeyRect> + '_ {
        (FIRST_NOTE..=LAST_NOTE).map(|n| self.key(n))
    }

    /// The key under a point; black keys lie on top of white ones.
    pub fn hit(&self, px: f32, py: f32) -> Option<u8> {
        let inside = |k: &KeyRect| px >= k.x0 && px < k.x1 && py >= k.y0 && py < k.y1;
        self.keys().filter(|k| k.black).find(inside).or_else(|| self.keys().filter(|k| !k.black).find(inside)).map(|k| k.note)
    }

    /// Velocity of a click at height `py` on `note`: soft at the far end, loud at the near end.
    pub fn velocity(&self, note: u8, py: f32) -> f32 {
        let k = self.key(note);
        let t = ((py - k.y0) / (k.y1 - k.y0)).clamp(0.0, 1.0);
        SOFT + (LOUD - SOFT) * t
    }
}

/// Semitones above the lowest playable C for a computer key: the bottom letter row and its
/// neighbours give one octave from Z, the top letter row and the digits the next from Q.
pub fn key_offset(key: Key) -> Option<u8> {
    key_offset_for(key, false)
}

/// `key_offset` for a QWERTY (`qwertz` false) or a QWERTZ keyboard. egui names keys by the
/// character they type, so on QWERTZ the bottom-left key arrives as Y and the one right of T as Z.
pub fn key_offset_for(key: Key, qwertz: bool) -> Option<u8> {
    let key = match (qwertz, key) {
        (true, Key::Y) => Key::Z,
        (true, Key::Z) => Key::Y,
        (_, k) => k,
    };
    Some(match key {
        Key::Z => 0,
        Key::S => 1,
        Key::X => 2,
        Key::D => 3,
        Key::C => 4,
        Key::V => 5,
        Key::G => 6,
        Key::B => 7,
        Key::H => 8,
        Key::N => 9,
        Key::J => 10,
        Key::M => 11,
        Key::Q => 12,
        Key::Num2 => 13,
        Key::W => 14,
        Key::Num3 => 15,
        Key::E => 16,
        Key::R => 17,
        Key::Num5 => 18,
        Key::T => 19,
        Key::Num6 => 20,
        Key::Y => 21,
        Key::Num7 => 22,
        Key::U => 23,
        Key::I => 24,
        Key::Num9 => 25,
        Key::O => 26,
        Key::Num0 => 27,
        Key::P => 28,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nih_plug_egui::egui;

    fn layout() -> Layout {
        Layout::new(0.0, 0.0, 1040.0, 100.0)
    }

    #[test]
    fn there_are_52_white_and_36_black_keys() {
        let l = layout();
        assert_eq!(l.keys().filter(|k| !k.black).count(), 52);
        assert_eq!(l.keys().filter(|k| k.black).count(), 36);
        assert_eq!(l.keys().next().unwrap().note, 21);
        assert_eq!(l.keys().last().unwrap().note, 108);
    }

    #[test]
    fn white_keys_tile_the_width() {
        let l = layout();
        let whites: Vec<KeyRect> = l.keys().filter(|k| !k.black).collect();
        assert!((whites[0].x0 - 0.0).abs() < 1.0e-3);
        assert!((whites[51].x1 - 1040.0).abs() < 1.0e-3);
        for w in whites.windows(2) {
            assert!((w[0].x1 - w[1].x0).abs() < 1.0e-3);
        }
        assert!((whites[0].x1 - whites[0].x0 - 20.0).abs() < 1.0e-3);
    }

    #[test]
    fn a_click_finds_the_key_under_it_and_black_keys_lie_on_top() {
        let l = layout();
        // A0 is the first white key, A#0 the black key over the border between A0 and B0.
        assert_eq!(l.hit(5.0, 90.0), Some(21));
        assert_eq!(l.hit(20.0, 20.0), Some(22));
        assert_eq!(l.hit(20.5, 90.0), Some(23), "below the black key the white key is hit");
        assert_eq!(l.hit(1039.0, 50.0), Some(108));
        assert_eq!(l.hit(-1.0, 50.0), None);
        assert_eq!(l.hit(500.0, 101.0), None);
    }

    #[test]
    fn middle_c_is_where_it_belongs() {
        let l = layout();
        // 23 white keys lie below C4 (A0, B0 and three octaves of seven).
        let c4 = l.keys().find(|k| k.note == 60).unwrap();
        assert!(!c4.black);
        assert!((c4.x0 - 23.0 * 20.0).abs() < 1.0e-3);
    }

    #[test]
    fn striking_lower_on_a_key_is_louder() {
        let l = layout();
        let top = l.velocity(60, 2.0);
        let bottom = l.velocity(60, 98.0);
        assert!(top >= 0.15 && top < 0.3, "top of the key is soft: {top}");
        assert!(bottom > 0.9 && bottom <= 1.0, "bottom of the key is loud: {bottom}");
        assert!(l.velocity(61, 30.0) > l.velocity(61, 5.0), "black keys too, over their own length");
    }

    #[test]
    fn two_rows_of_the_computer_keyboard_play_two_octaves() {
        use egui::Key;
        assert_eq!(key_offset(Key::Z), Some(0));
        assert_eq!(key_offset(Key::S), Some(1));
        assert_eq!(key_offset(Key::M), Some(11));
        assert_eq!(key_offset(Key::Q), Some(12));
        assert_eq!(key_offset(Key::Num2), Some(13));
        assert_eq!(key_offset(Key::I), Some(24));
        assert_eq!(key_offset(Key::P), Some(28));
        assert_eq!(key_offset(Key::A), None);
        assert_eq!(key_offset(Key::Space), None);
    }

    #[test]
    fn qwerty_and_qwertz_differ_only_in_y_and_z() {
        use egui::Key;
        assert_eq!(key_offset_for(Key::Z, false), Some(0));
        assert_eq!(key_offset_for(Key::Y, false), Some(21));
        assert_eq!(key_offset_for(Key::Y, true), Some(0), "on QWERTZ the bottom-left key is Y");
        assert_eq!(key_offset_for(Key::Z, true), Some(21));
        for k in [Key::S, Key::M, Key::Q, Key::Num2, Key::P, Key::A] {
            assert_eq!(key_offset_for(k, true), key_offset_for(k, false));
        }
    }
}
