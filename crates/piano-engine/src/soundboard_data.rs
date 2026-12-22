//! Modal description of the soundboard, as produced by `piano-soundboard`.

use crate::kernels::NODES;
use crate::rng::Rng;

/// Version 2: version 1 plus `psi_h`. Version 3: plus `psi_l`.
const MAGIC: &[u8; 4] = b"PSB3";
/// f32 values stored per mode: freq, sigma, psi[NODES], psi_h[NODES], psi_l[NODES], psi_kb,
/// 3 sets × 2 channels × (p, v).
const FLOATS_PER_MODE: usize = 2 + 3 * NODES + 1 + 12;

#[derive(Clone, Debug, PartialEq)]
pub struct SoundboardData {
    pub freq: Vec<f32>,
    pub sigma: Vec<f32>,
    /// Mass-normalised mode shape at each bridge node, up and down, m/√kg.
    pub psi: Vec<[f32; NODES]>,
    /// How far the strings' ends move across the strings, in the board's plane, at each bridge
    /// node per unit of the mode: the bridge rocks with the board's slope (`piano-soundboard`).
    pub psi_h: Vec<[f32; NODES]>,
    /// How far the strings' ends move along the strings, away from the agraffe, at each bridge
    /// node per unit of the mode: the bridge rolls with the board's slope in that direction.
    pub psi_l: Vec<[f32; NODES]>,
    pub psi_kb: Vec<f32>,
    pub mic_p: Vec<[[f32; 2]; 3]>,
    pub mic_v: Vec<[[f32; 2]; 3]>,
}

impl SoundboardData {
    pub fn n_modes(&self) -> usize {
        self.freq.len()
    }

    /// A bridge that does not move: strings see rigid terminations, no sound output.
    pub fn rigid() -> Self {
        SoundboardData { freq: vec![], sigma: vec![], psi: vec![], psi_h: vec![], psi_l: vec![], psi_kb: vec![], mic_p: vec![], mic_v: vec![] }
    }

    /// A plausible random soundboard for tests: `n` modes from 50 Hz to about 5 kHz.
    pub fn synthetic(n: usize, seed: u32) -> Self {
        let mut rng = Rng::new(seed);
        // Generators of their own, so the other values are those of the boards before `psi_h`
        // and `psi_l`.
        let mut rng_h = Rng::new(seed.wrapping_add(7919));
        let mut rng_l = Rng::new(seed.wrapping_add(7927));
        let mut s = Self::rigid();
        for m in 0..n {
            let t = (m as f32 + 0.5) / n as f32;
            let f = 50.0 + 5000.0 * t.powf(1.5);
            s.freq.push(f);
            s.sigma.push(std::f32::consts::PI * f * 0.02);
            s.psi.push(std::array::from_fn(|_| 0.5 * rng.bipolar()));
            s.psi_h.push(std::array::from_fn(|_| 0.1 * rng_h.bipolar()));
            s.psi_l.push(std::array::from_fn(|_| 0.1 * rng_l.bipolar()));
            s.psi_kb.push(0.05 * rng.bipolar());
            s.mic_p.push(std::array::from_fn(|_| [rng.bipolar(), rng.bipolar()]));
            s.mic_v.push(std::array::from_fn(|_| [1.0e-3 * rng.bipolar(), 1.0e-3 * rng.bipolar()]));
        }
        s
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let n = self.n_modes();
        let mut out = Vec::with_capacity(12 + n * FLOATS_PER_MODE * 4);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(n as u32).to_le_bytes());
        out.extend_from_slice(&(NODES as u32).to_le_bytes());
        let mut put = |v: f32| out.extend_from_slice(&v.to_le_bytes());
        for m in 0..n {
            put(self.freq[m]);
            put(self.sigma[m]);
            for j in 0..NODES {
                put(self.psi[m][j]);
            }
            for j in 0..NODES {
                put(self.psi_h[m][j]);
            }
            for j in 0..NODES {
                put(self.psi_l[m][j]);
            }
            put(self.psi_kb[m]);
            for set in 0..3 {
                for ch in 0..2 {
                    put(self.mic_p[m][set][ch]);
                    put(self.mic_v[m][set][ch]);
                }
            }
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 12 || &bytes[..4] != MAGIC {
            return Err("not a soundboard file".into());
        }
        let u32_at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
        let (n, nodes) = (u32_at(4), u32_at(8));
        if nodes != NODES {
            return Err(format!("file has {nodes} bridge nodes, engine expects {NODES}"));
        }
        if bytes.len() != 12 + n * FLOATS_PER_MODE * 4 {
            return Err("soundboard file has the wrong length".into());
        }
        let mut pos = 12;
        let mut get = || {
            let v = f32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
            pos += 4;
            v
        };
        let mut s = Self::rigid();
        for _ in 0..n {
            s.freq.push(get());
            s.sigma.push(get());
            let mut row = [0.0f32; NODES];
            for v in row.iter_mut() {
                *v = get();
            }
            s.psi.push(row);
            for v in row.iter_mut() {
                *v = get();
            }
            s.psi_h.push(row);
            for v in row.iter_mut() {
                *v = get();
            }
            s.psi_l.push(row);
            s.psi_kb.push(get());
            let (mut p, mut v) = ([[0.0f32; 2]; 3], [[0.0f32; 2]; 3]);
            for set in 0..3 {
                for ch in 0..2 {
                    p[set][ch] = get();
                    v[set][ch] = get();
                }
            }
            s.mic_p.push(p);
            s.mic_v.push(v);
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_round_trip() {
        let a = SoundboardData::synthetic(17, 3);
        assert_eq!(a.n_modes(), 17);
        let b = SoundboardData::from_bytes(&a.to_bytes()).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn rejects_bad_input() {
        let mut bytes = SoundboardData::synthetic(4, 1).to_bytes();
        assert!(SoundboardData::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        bytes[0] = b'X';
        assert!(SoundboardData::from_bytes(&bytes).is_err());
        assert!(SoundboardData::from_bytes(&[]).is_err());
    }

    #[test]
    fn the_file_carries_the_bridges_rocking_and_rolling_and_only_this_version_loads() {
        // Per mode and bridge node, the string's end moving in the board's plane: across the
        // strings (`psi_h`, since version 2) and along them (`psi_l`, version 3). The asset is
        // embedded, so older versions are not read.
        let a = SoundboardData::synthetic(5, 4);
        assert!(a.psi_h.iter().flatten().any(|v| *v != 0.0));
        assert!(a.psi_l.iter().flatten().any(|v| *v != 0.0));
        let bytes = a.to_bytes();
        assert_eq!(&bytes[..4], b"PSB3");
        assert_eq!(bytes.len(), 12 + 5 * (2 + 3 * NODES + 1 + 12) * 4);
        let mut old = bytes.clone();
        old[3] = b'2';
        assert!(SoundboardData::from_bytes(&old).is_err());
    }

    #[test]
    fn rigid_board_has_no_modes() {
        assert_eq!(SoundboardData::rigid().n_modes(), 0);
        let s = SoundboardData::synthetic(8, 2);
        assert!(s.freq.windows(2).all(|w| w[1] > w[0]));
    }
}
