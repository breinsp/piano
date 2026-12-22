//! Plain-data snapshot of the instrument's moving parts, for the 3D view.

use crate::geometry::N_KEYS;

#[derive(Clone, Debug)]
pub struct VisSnapshot {
    /// 0 = key up, 1 = key down.
    pub key_pos: [f32; N_KEYS],
    /// 1 = hammer at the string, 0 = at rest.
    pub hammer_pos: [f32; N_KEYS],
    /// 0 = damper on the string, 1 = fully lifted.
    pub damper_lift: [f32; N_KEYS],
    /// Amplitudes in metres of the first four modes of each note's first string.
    pub string_modes: [[f32; 4]; N_KEYS],
    /// Sustain, sostenuto, una corda, 0..1.
    pub pedals: [f32; 3],
}

impl Default for VisSnapshot {
    fn default() -> Self {
        VisSnapshot {
            key_pos: [0.0; N_KEYS],
            hammer_pos: [0.0; N_KEYS],
            damper_lift: [0.0; N_KEYS],
            string_modes: [[0.0; 4]; N_KEYS],
            pedals: [0.0; 3],
        }
    }
}
