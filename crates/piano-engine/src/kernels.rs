//! Per-sample update kernels for structure-of-arrays mode banks.
//!
//! Every slice passed to a string kernel has the same length, a multiple of 8.
//! The scalar and AVX2 variants run the same arithmetic in the same order
//! (no fused multiply-add), so their results are bit-identical: each body is
//! written once over eight lanes (`Lanes`) and compiled for both lane types.

use std::ops::{Add, Mul, Sub};

/// Number of bridge nodes that couple strings to the soundboard.
pub const NODES: usize = 16;
/// The bridge's degrees of freedom: each node up and down (`0..NODES`), then each node across
/// the strings (`NODES..DOFS`).
pub const DOFS: usize = 2 * NODES;
/// The forces the strings put on the bridge: one on each degree of freedom, then the pull along
/// the strings at each node (`DOFS..FORCES`). The board takes that pull but its answer in that
/// direction is not worked out: against a string's stiffness along its length it is nothing.
pub const FORCES: usize = DOFS + NODES;
const _: () = assert!(NODES == 16 && DOFS % 8 == 0 && FORCES % 8 == 0);

/// Coefficient slices of one string plane, or of the whole mode bank.
#[derive(Clone, Copy)]
pub struct StrCoef<'a> {
    pub rho: &'a [f32],
    pub kappa: &'a [f32],
    /// κ·g, the tension part of the restoring force (tension modulation).
    pub kg: &'a [f32],
    /// Drive by bridge acceleration.
    pub d: &'a [f32],
    /// Bridge force per unit displacement.
    pub c: &'a [f32],
    /// Weight of x² in the relative tension change.
    pub nn: &'a [f32],
}

impl<'a> StrCoef<'a> {
    /// The coefficients of modes `r`.
    #[inline(always)]
    pub fn range(&self, r: std::ops::Range<usize>) -> StrCoef<'a> {
        StrCoef {
            rho: &self.rho[r.clone()],
            kappa: &self.kappa[r.clone()],
            kg: &self.kg[r.clone()],
            d: &self.d[r.clone()],
            c: &self.c[r.clone()],
            nn: &self.nn[r],
        }
    }
}

/// One awake string plane for one sample: which modes, what drives them, and
/// what they give back. The engine fills the inputs, `Kernels::steps` the outputs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlaneStep {
    /// First mode of the plane and number of modes (a multiple of 8).
    pub off: usize,
    pub len: usize,
    /// Δt² × acceleration of the bridge under the plane.
    pub a: f32,
    /// Tension modulation on, and the string's relative tension change.
    pub tm: bool,
    pub tau: f32,
    /// Bridge force Σ c·x of the new state.
    pub force: f32,
    /// Σ nn·x² of the new state; left at zero without tension modulation.
    pub tension: f32,
}

pub struct BoardState<'a> {
    pub p: &'a mut [f32],
    pub w: &'a mut [f32],
}

#[derive(Clone, Copy)]
pub struct BoardCoef<'a> {
    pub rho: &'a [f32],
    pub kappa: &'a [f32],
    pub gain: &'a [f32],
    pub psi: &'a [[f32; FORCES]],
    pub psi_kb: &'a [f32],
    pub mic_w: &'a [[f32; 2]],
    pub mic_p: &'a [[f32; 2]],
}

/// Soundboard coefficients for the node-major kernel; see `tables::BoardBank`.
/// Every slice has the padded length `n` of the board state (a multiple of 8);
/// `psi_t` has one entry per block of 8 modes, node by node.
#[derive(Clone, Copy)]
pub struct BoardBankCoef<'a> {
    pub rho: &'a [f32],
    pub kappa: &'a [f32],
    pub gain: &'a [f32],
    pub psi_kb: &'a [f32],
    pub psi_t: &'a [[[f32; 8]; FORCES]],
    /// Microphone weights channel by channel: on w left, w right, p left, p right.
    pub mic: [&'a [f32]; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardOut {
    pub out: [f32; 2],
    /// Δt² × acceleration of each bridge degree of freedom.
    pub node_a: [f32; DOFS],
}

#[inline(always)]
fn a8(s: &[f32]) -> &[f32; 8] {
    s.try_into().unwrap()
}

#[inline(always)]
fn a8m(s: &mut [f32]) -> &mut [f32; 8] {
    s.try_into().unwrap()
}

#[inline(always)]
fn sum8(a: &[f32; 8]) -> f32 {
    ((a[0] + a[4]) + (a[1] + a[5])) + ((a[2] + a[6]) + (a[3] + a[7]))
}

/// Eight `f32` lanes, operated on element by element.
///
/// The kernel bodies are written once against this trait and compiled for two
/// lane types: `Portable` (a plain array) and, on x86_64, `Avx` (one AVX register).
/// Every operation is a single IEEE multiply, add or subtract per lane, so both
/// produce the same bits. Without the AVX type the compiler would have to find
/// the vector form on its own, and it does not reliably do so.
trait Lanes: Copy + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> {
    fn load(s: &[f32; 8]) -> Self;
    fn store(self, s: &mut [f32; 8]);
    fn splat(v: f32) -> Self;

    #[inline(always)]
    fn zero() -> Self {
        Self::splat(0.0)
    }

    #[inline(always)]
    fn to_array(self) -> [f32; 8] {
        let mut a = [0.0f32; 8];
        self.store(&mut a);
        a
    }

    /// Lane sum in the fixed order of `sum8`.
    #[inline(always)]
    fn sum(self) -> f32 {
        sum8(&self.to_array())
    }
}

#[derive(Clone, Copy)]
struct Portable([f32; 8]);

impl Lanes for Portable {
    #[inline(always)]
    fn load(s: &[f32; 8]) -> Self {
        Portable(*s)
    }

    #[inline(always)]
    fn store(self, s: &mut [f32; 8]) {
        *s = self.0;
    }

    #[inline(always)]
    fn splat(v: f32) -> Self {
        Portable([v; 8])
    }
}

macro_rules! portable_op {
    ($tr:ident, $f:ident, $op:tt) => {
        impl $tr for Portable {
            type Output = Portable;

            #[inline(always)]
            fn $f(self, o: Portable) -> Portable {
                Portable(std::array::from_fn(|l| self.0[l] $op o.0[l]))
            }
        }
    };
}

portable_op!(Add, add, +);
portable_op!(Sub, sub, -);
portable_op!(Mul, mul, *);

#[cfg(target_arch = "x86_64")]
mod avx {
    use super::Lanes;
    use std::arch::x86_64::{
        __m256, _mm256_add_ps, _mm256_castps256_ps128, _mm256_extractf128_ps, _mm256_loadu_ps, _mm256_mul_ps,
        _mm256_set1_ps, _mm256_storeu_ps, _mm256_sub_ps, _mm_add_ps, _mm_add_ss, _mm_cvtss_f32, _mm_movehl_ps,
        _mm_shuffle_ps,
    };
    use std::ops::{Add, Mul, Sub};

    /// Eight lanes in one AVX register.
    ///
    /// Safety: every method executes AVX instructions. This type is private to the
    /// kernels and only used inside the `#[target_feature(enable = "avx2")]` functions
    /// of the `kernel!` macro, which are reached only after `Kernels::detect` has
    /// confirmed AVX2 support. Loads and stores go through `&[f32; 8]`, so every
    /// access is in bounds.
    #[derive(Clone, Copy)]
    pub(super) struct Avx(__m256);

    impl Lanes for Avx {
        #[inline(always)]
        fn load(s: &[f32; 8]) -> Self {
            // Safety: see the type; `s` is valid for eight reads.
            Avx(unsafe { _mm256_loadu_ps(s.as_ptr()) })
        }

        #[inline(always)]
        fn store(self, s: &mut [f32; 8]) {
            // Safety: see the type; `s` is valid for eight writes.
            unsafe { _mm256_storeu_ps(s.as_mut_ptr(), self.0) }
        }

        #[inline(always)]
        fn splat(v: f32) -> Self {
            // Safety: see the type.
            Avx(unsafe { _mm256_set1_ps(v) })
        }

        /// The order of `sum8`, ((a0 + a4) + (a1 + a5)) + ((a2 + a6) + (a3 + a7)),
        /// without a round trip through memory.
        #[inline(always)]
        fn sum(self) -> f32 {
            // Safety: see the type.
            unsafe {
                // t = (a0 + a4, a1 + a5, a2 + a6, a3 + a7)
                let t = _mm_add_ps(_mm256_castps256_ps128(self.0), _mm256_extractf128_ps(self.0, 1));
                // u0 = t0 + t1, u2 = t2 + t3
                let u = _mm_add_ps(t, _mm_shuffle_ps(t, t, 0b10_11_00_01));
                _mm_cvtss_f32(_mm_add_ss(u, _mm_movehl_ps(u, u)))
            }
        }
    }

    macro_rules! avx_op {
        ($tr:ident, $f:ident, $intr:ident) => {
            impl $tr for Avx {
                type Output = Avx;

                #[inline(always)]
                fn $f(self, o: Avx) -> Avx {
                    // Safety: see the type.
                    Avx(unsafe { $intr(self.0, o.0) })
                }
            }
        };
    }

    avx_op!(Add, add, _mm256_add_ps);
    avx_op!(Sub, sub, _mm256_sub_ps);
    avx_op!(Mul, mul, _mm256_mul_ps);
}

#[cfg(target_arch = "x86_64")]
use avx::Avx;

/// Advance one plane by one sample. Returns the bridge force Σ c·x for the new state.
#[inline(always)]
fn step_body<V: Lanes>(x: &mut [f32], w: &mut [f32], k: StrCoef<'_>, a: f32) -> f32 {
    let n = x.len();
    assert!(n % 8 == 0 && w.len() == n && k.rho.len() == n && k.kappa.len() == n && k.d.len() == n && k.c.len() == n);
    let av = V::splat(a);
    let mut acc = V::zero();
    let mut i = 0;
    while i < n {
        let r = i..i + 8;
        let (xs, ws) = (V::load(a8(&x[r.clone()])), V::load(a8(&w[r.clone()])));
        let (rho, kappa) = (V::load(a8(&k.rho[r.clone()])), V::load(a8(&k.kappa[r.clone()])));
        let (d, c) = (V::load(a8(&k.d[r.clone()])), V::load(a8(&k.c[r.clone()])));
        let wn = rho * ws - kappa * xs - d * av;
        let xn = xs + wn;
        wn.store(a8m(&mut w[r.clone()]));
        xn.store(a8m(&mut x[r]));
        acc = acc + c * xn;
        i += 8;
    }
    acc.sum()
}

/// As `step_body`, with tension modulation `tau`. Returns (bridge force, Σ nn·x²).
#[inline(always)]
fn step_tm_body<V: Lanes>(x: &mut [f32], w: &mut [f32], k: StrCoef<'_>, a: f32, tau: f32) -> (f32, f32) {
    let n = x.len();
    assert!(n % 8 == 0 && w.len() == n && k.rho.len() == n && k.kappa.len() == n && k.kg.len() == n);
    assert!(k.d.len() == n && k.c.len() == n && k.nn.len() == n);
    let (av, tv) = (V::splat(a), V::splat(tau));
    let (mut acc, mut ten) = (V::zero(), V::zero());
    let mut i = 0;
    while i < n {
        let r = i..i + 8;
        let (xs, ws) = (V::load(a8(&x[r.clone()])), V::load(a8(&w[r.clone()])));
        let (rho, kappa, kg) = (V::load(a8(&k.rho[r.clone()])), V::load(a8(&k.kappa[r.clone()])), V::load(a8(&k.kg[r.clone()])));
        let (d, c, nn) = (V::load(a8(&k.d[r.clone()])), V::load(a8(&k.c[r.clone()])), V::load(a8(&k.nn[r.clone()])));
        let wn = rho * ws - (kappa + kg * tv) * xs - d * av;
        let xn = xs + wn;
        wn.store(a8m(&mut w[r.clone()]));
        xn.store(a8m(&mut x[r]));
        acc = acc + c * xn;
        ten = ten + nn * (xn * xn);
        i += 8;
    }
    (acc.sum(), ten.sum())
}

#[inline(always)]
fn dot_body<V: Lanes>(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len();
    assert!(n % 8 == 0 && b.len() == n);
    let mut acc = V::zero();
    let mut i = 0;
    while i < n {
        acc = acc + V::load(a8(&a[i..i + 8])) * V::load(a8(&b[i..i + 8]));
        i += 8;
    }
    acc.sum()
}

/// With u = weight·x: Σ uₙ·uₙ₊₃ and Σ uₙ·uₙ₊₄, for a string's pull along its length (`along.rs`). `u` is scratch for at least eight values more than the plane has modes.
#[inline(always)]
fn neighbours_body<V: Lanes>(x: &[f32], weight: &[f32], u: &mut [f32]) -> [f32; 2] {
    let n = x.len();
    assert!(n % 8 == 0 && weight.len() == n && u.len() >= n + 8);
    let mut i = 0;
    while i < n {
        (V::load(a8(&x[i..i + 8])) * V::load(a8(&weight[i..i + 8]))).store(a8m(&mut u[i..i + 8]));
        i += 8;
    }
    u[n..n + 8].fill(0.0);
    let (mut third, mut fourth) = (V::zero(), V::zero());
    i = 0;
    while i < n {
        let a = V::load(a8(&u[i..i + 8]));
        third = third + a * V::load(a8(&u[i + 3..i + 11]));
        fourth = fourth + a * V::load(a8(&u[i + 4..i + 12]));
        i += 8;
    }
    [third.sum(), fourth.sum()]
}

/// x += h·f and w += h·f (a force applied after the linear step).
#[inline(always)]
fn add_scaled2_body<V: Lanes>(x: &mut [f32], w: &mut [f32], h: &[f32], f: f32) {
    let n = x.len();
    assert!(n % 8 == 0 && w.len() == n && h.len() == n);
    let fv = V::splat(f);
    let mut i = 0;
    while i < n {
        let r = i..i + 8;
        let v = V::load(a8(&h[r.clone()])) * fv;
        (V::load(a8(&x[r.clone()])) + v).store(a8m(&mut x[r.clone()]));
        (V::load(a8(&w[r.clone()])) + v).store(a8m(&mut w[r]));
        i += 8;
    }
}

/// Energy proxy Σ (w² + κ·x²), used only for sleep decisions.
#[inline(always)]
fn energy_body<V: Lanes>(x: &[f32], w: &[f32], kappa: &[f32]) -> f32 {
    let n = x.len();
    assert!(n % 8 == 0 && w.len() == n && kappa.len() == n);
    let mut acc = V::zero();
    let mut i = 0;
    while i < n {
        let r = i..i + 8;
        let (xs, ws, ks) = (V::load(a8(&x[r.clone()])), V::load(a8(&w[r.clone()])), V::load(a8(&kappa[r])));
        acc = acc + (ws * ws + ks * (xs * xs));
        i += 8;
    }
    acc.sum()
}

/// Advance the soundboard by one sample, driven by the forces `f` on the bridge (see `FORCES`)
/// and keybed force `f_kb`.
#[inline(always)]
fn board_body<V: Lanes>(s: BoardState<'_>, c: BoardCoef<'_>, f: &[f32; FORCES], f_kb: f32) -> BoardOut {
    const Q: usize = DOFS / 8;
    const QF: usize = FORCES / 8;
    let BoardState { p, w } = s;
    let n = p.len();
    assert!(w.len() == n && c.rho.len() == n && c.kappa.len() == n && c.gain.len() == n);
    assert!(c.psi.len() == n && c.psi_kb.len() == n && c.mic_w.len() == n && c.mic_p.len() == n);
    // The forces as groups of eight lanes.
    let fq: [V; QF] = std::array::from_fn(|q| V::load(a8(&f[8 * q..8 * q + 8])));
    let mut acc = [V::zero(); Q];
    let mut out = [0.0f32; 2];
    for m in 0..n {
        let row: [V; QF] = std::array::from_fn(|q| V::load(a8(&c.psi[m][8 * q..8 * q + 8])));
        // Σ ψ·f: the groups lane by lane in order, then `sum8`.
        let mut prod = row[0] * fq[0];
        for q in 1..QF {
            prod = prod + row[q] * fq[q];
        }
        let fm = prod.sum() + c.psi_kb[m] * f_kb;
        let wo = w[m];
        let wn = c.rho[m] * wo - c.kappa[m] * p[m] + c.gain[m] * fm;
        let pn = p[m] + wn;
        w[m] = wn;
        p[m] = pn;
        let dw = V::splat(wn - wo);
        for q in 0..Q {
            acc[q] = acc[q] + row[q] * dw;
        }
        out[0] += c.mic_w[m][0] * wn + c.mic_p[m][0] * pn;
        out[1] += c.mic_w[m][1] * wn + c.mic_p[m][1] * pn;
    }
    let mut node_a = [0.0f32; DOFS];
    for q in 0..Q {
        acc[q].store(a8m(&mut node_a[8 * q..8 * q + 8]));
    }
    BoardOut { out, node_a }
}

/// Advance the soundboard by one sample, as `board_body`, eight modes at a time.
///
/// Node-major form of the same equations: the modal force is gathered as 16
/// scaled additions over the modes instead of one 16-wide product and sum per
/// mode, and the node accelerations as 16 lane sums. Only the order of the sums
/// differs from `board_body`, so the results differ by rounding.
#[inline(always)]
fn board_node_major_body<V: Lanes>(s: BoardState<'_>, dw: &mut [f32], c: BoardBankCoef<'_>, f: &[f32; FORCES], f_kb: f32) -> BoardOut {
    let BoardState { p, w } = s;
    let n = p.len();
    assert!(n % 8 == 0 && w.len() == n && dw.len() == n && c.rho.len() == n && c.kappa.len() == n && c.gain.len() == n);
    assert!(c.psi_kb.len() == n && c.psi_t.len() == n / 8 && c.mic.iter().all(|m| m.len() == n));
    let f_kb = V::splat(f_kb);
    let (mut out_l, mut out_r) = (V::zero(), V::zero());
    // The modes, eight at a time.
    let mut i = 0;
    while i < n {
        let r = i..i + 8;
        let psi = &c.psi_t[i / 8];
        // Modal force: the keybed, then force by force.
        let mut fm = V::load(a8(&c.psi_kb[r.clone()])) * f_kb;
        for j in 0..FORCES {
            fm = fm + V::load(&psi[j]) * V::splat(f[j]);
        }
        let (wo, po) = (V::load(a8(&w[r.clone()])), V::load(a8(&p[r.clone()])));
        let (rho, kappa, gain) = (V::load(a8(&c.rho[r.clone()])), V::load(a8(&c.kappa[r.clone()])), V::load(a8(&c.gain[r.clone()])));
        let wn = rho * wo - kappa * po + gain * fm;
        let pn = po + wn;
        wn.store(a8m(&mut w[r.clone()]));
        pn.store(a8m(&mut p[r.clone()]));
        (wn - wo).store(a8m(&mut dw[r.clone()]));
        let mic: [V; 4] = std::array::from_fn(|k| V::load(a8(&c.mic[k][r.clone()])));
        out_l = out_l + (mic[0] * wn + mic[2] * pn);
        out_r = out_r + (mic[1] * wn + mic[3] * pn);
        i += 8;
    }
    // Accelerations Σ ψ·Δw, eight degrees of freedom at a time.
    let mut node_a = [0.0f32; DOFS];
    for half in (0..DOFS).step_by(8) {
        let mut acc = [V::zero(); 8];
        for (b, psi) in c.psi_t.iter().enumerate() {
            let d = V::load(a8(&dw[8 * b..8 * b + 8]));
            for j in 0..8 {
                acc[j] = acc[j] + V::load(&psi[half + j]) * d;
            }
        }
        for j in 0..8 {
            node_a[half + j] = acc[j].sum();
        }
    }
    BoardOut { out: [out_l.sum(), out_r.sum()], node_a }
}

/// Advance a list of planes by one sample, in list order. Every plane runs exactly
/// as `step_body` or `step_tm_body` would; one call per sample keeps the call
/// and the per-plane setup out of the loop over planes.
#[inline(always)]
fn steps_body<V: Lanes>(x: &mut [f32], w: &mut [f32], k: StrCoef<'_>, planes: &mut [PlaneStep]) {
    for p in planes.iter_mut() {
        let r = p.off..p.off + p.len;
        let kr = k.range(r.clone());
        if p.tm {
            (p.force, p.tension) = step_tm_body::<V>(&mut x[r.clone()], &mut w[r], kr, p.a, p.tau);
        } else {
            (p.force, p.tension) = (step_body::<V>(&mut x[r.clone()], &mut w[r], kr, p.a), 0.0);
        }
    }
}

macro_rules! kernel {
    ($scalar:ident, $avx:ident, $body:ident, ($($arg:ident : $ty:ty),*) -> $ret:ty) => {
        fn $scalar($($arg: $ty),*) -> $ret {
            $body::<Portable>($($arg),*)
        }

        #[cfg(target_arch = "x86_64")]
        fn $avx($($arg: $ty),*) -> $ret {
            #[target_feature(enable = "avx2")]
            unsafe fn inner($($arg: $ty),*) -> $ret {
                $body::<Avx>($($arg),*)
            }
            // Safety: this function is only reachable through `Kernels::detect`,
            // which selects it after confirming AVX2 support.
            unsafe { inner($($arg),*) }
        }
    };
}

kernel!(step_scalar, step_avx2, step_body, (x: &mut [f32], w: &mut [f32], k: StrCoef<'_>, a: f32) -> f32);
kernel!(step_tm_scalar, step_tm_avx2, step_tm_body, (x: &mut [f32], w: &mut [f32], k: StrCoef<'_>, a: f32, tau: f32) -> (f32, f32));
kernel!(steps_scalar, steps_avx2, steps_body, (x: &mut [f32], w: &mut [f32], k: StrCoef<'_>, planes: &mut [PlaneStep]) -> ());
kernel!(dot_scalar, dot_avx2, dot_body, (a: &[f32], b: &[f32]) -> f32);
kernel!(neighbours_scalar, neighbours_avx2, neighbours_body, (x: &[f32], weight: &[f32], u: &mut [f32]) -> [f32; 2]);
kernel!(add_scaled2_scalar, add_scaled2_avx2, add_scaled2_body, (x: &mut [f32], w: &mut [f32], h: &[f32], f: f32) -> ());
kernel!(energy_scalar, energy_avx2, energy_body, (x: &[f32], w: &[f32], kappa: &[f32]) -> f32);
kernel!(board_node_major_scalar, board_node_major_avx2, board_node_major_body, (s: BoardState<'_>, dw: &mut [f32], c: BoardBankCoef<'_>, f: &[f32; FORCES], f_kb: f32) -> BoardOut);
kernel!(board_scalar, board_avx2, board_body, (s: BoardState<'_>, c: BoardCoef<'_>, f: &[f32; FORCES], f_kb: f32) -> BoardOut);

/// Function table selected once at start-up.
#[derive(Clone, Copy)]
pub struct Kernels {
    pub step: fn(&mut [f32], &mut [f32], StrCoef<'_>, f32) -> f32,
    pub step_tm: fn(&mut [f32], &mut [f32], StrCoef<'_>, f32, f32) -> (f32, f32),
    /// `step` or `step_tm` for every plane in a list; the per-sample string update.
    pub steps: fn(&mut [f32], &mut [f32], StrCoef<'_>, &mut [PlaneStep]),
    pub dot: fn(&[f32], &[f32]) -> f32,
    /// Sums over a plane's partials for the string's pull along its length.
    pub neighbours: fn(&[f32], &[f32], &mut [f32]) -> [f32; 2],
    pub add_scaled2: fn(&mut [f32], &mut [f32], &[f32], f32),
    pub energy: fn(&[f32], &[f32], &[f32]) -> f32,
    /// The soundboard step in mode-major form, the reference for `board_node_major`.
    pub board: fn(BoardState<'_>, BoardCoef<'_>, &[f32; FORCES], f32) -> BoardOut,
    /// The soundboard step the engine runs.
    /// `dw` is scratch for the change of each mode's increment.
    pub board_node_major: fn(BoardState<'_>, &mut [f32], BoardBankCoef<'_>, &[f32; FORCES], f32) -> BoardOut,
    pub avx2: bool,
}

impl Kernels {
    pub fn scalar() -> Self {
        Kernels {
            step: step_scalar,
            step_tm: step_tm_scalar,
            steps: steps_scalar,
            dot: dot_scalar,
            neighbours: neighbours_scalar,
            add_scaled2: add_scaled2_scalar,
            energy: energy_scalar,
            board: board_scalar,
            board_node_major: board_node_major_scalar,
            avx2: false,
        }
    }

    /// AVX2 kernels when the CPU has them, otherwise the portable ones.
    pub fn detect() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("avx2") {
                return Kernels {
                    step: step_avx2,
                    step_tm: step_tm_avx2,
                    steps: steps_avx2,
                    dot: dot_avx2,
                    neighbours: neighbours_avx2,
                    add_scaled2: add_scaled2_avx2,
                    energy: energy_avx2,
                    board: board_avx2,
                    board_node_major: board_node_major_avx2,
                    avx2: true,
                };
            }
        }
        Self::scalar()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;

    fn one_mode(freq: f64, sigma: f64, sr: f64) -> (Vec<f32>, Vec<f32>) {
        let dt = 1.0 / sr;
        let r = (-sigma * dt).exp();
        let th = 2.0 * std::f64::consts::PI * freq * dt;
        let mut rho = vec![0.0f32; 8];
        let mut kappa = vec![0.0f32; 8];
        rho[0] = (r * r) as f32;
        kappa[0] = (1.0 + r * r - 2.0 * r * th.cos()) as f32;
        (rho, kappa)
    }

    #[test]
    fn single_mode_has_exact_frequency_and_decay() {
        let (sr, f, sigma) = (48_000.0f64, 440.0f64, 3.0f64);
        let (rho, kappa) = one_mode(f, sigma, sr);
        let z = vec![0.0f32; 8];
        let coef = StrCoef { rho: &rho, kappa: &kappa, kg: &z, d: &z, c: &z, nn: &z };
        let k = Kernels::scalar();
        let (mut x, mut w) = (vec![0.0f32; 8], vec![0.0f32; 8]);
        w[0] = 1.0e-3;
        let n = sr as usize;
        let mut sig = Vec::with_capacity(n);
        for _ in 0..n {
            (k.step)(&mut x, &mut w, coef, 0.0);
            sig.push(x[0]);
        }
        // Frequency from interpolated upward zero crossings.
        let (mut first, mut last, mut count) = (None, 0.0f64, 0usize);
        for i in 1..n {
            if sig[i - 1] < 0.0 && sig[i] >= 0.0 {
                let t = (i - 1) as f64 + (-sig[i - 1] as f64) / ((sig[i] - sig[i - 1]) as f64);
                if first.is_none() {
                    first = Some(t);
                }
                last = t;
                count += 1;
            }
        }
        let measured = (count - 1) as f64 / ((last - first.unwrap()) / sr);
        assert!((measured - f).abs() < 0.01, "frequency {measured}");
        // Decay: peak in the first 20 ms against the peak in 500–520 ms.
        let pk = |a: usize, b: usize| sig[a..b].iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
        let ratio = pk(24_000, 24_960) / pk(0, 960);
        let expected = (-sigma * 0.5).exp();
        assert!((ratio / expected - 1.0).abs() < 0.02, "decay ratio {ratio} vs {expected}");
    }

    #[test]
    fn avx2_matches_scalar_bit_for_bit() {
        let det = Kernels::detect();
        if !det.avx2 {
            return;
        }
        let sc = Kernels::scalar();
        let mut rng = Rng::new(7);
        let n = 64;
        let mut mk = |lo: f32, hi: f32| (0..n).map(|_| lo + (hi - lo) * rng.uniform()).collect::<Vec<f32>>();
        let (rho, kappa, kg) = (mk(0.99, 1.0), mk(0.0, 3.5), mk(0.0, 3.5));
        let (d, c, nn) = (mk(-1.0, 1.0), mk(-1.0, 1.0), mk(0.0, 1.0));
        let (x0, w0) = (mk(-1.0e-3, 1.0e-3), mk(-1.0e-4, 1.0e-4));
        let coef = StrCoef { rho: &rho, kappa: &kappa, kg: &kg, d: &d, c: &c, nn: &nn };
        let (mut xa, mut wa, mut xb, mut wb) = (x0.clone(), w0.clone(), x0.clone(), w0.clone());
        for i in 0..100 {
            let a = 1.0e-6 * i as f32;
            let ra = (sc.step_tm)(&mut xa, &mut wa, coef, a, 1.0e-4);
            let rb = (det.step_tm)(&mut xb, &mut wb, coef, a, 1.0e-4);
            assert_eq!(ra.0.to_bits(), rb.0.to_bits());
            assert_eq!(ra.1.to_bits(), rb.1.to_bits());
            let fa = (sc.step)(&mut xa, &mut wa, coef, a);
            let fb = (det.step)(&mut xb, &mut wb, coef, a);
            assert_eq!(fa.to_bits(), fb.to_bits());
        }
        assert_eq!(xa, xb);
        assert_eq!(wa, wb);
        assert_eq!((sc.dot)(&xa, &c).to_bits(), (det.dot)(&xb, &c).to_bits());
        assert_eq!((sc.energy)(&xa, &wa, &kappa).to_bits(), (det.energy)(&xb, &wb, &kappa).to_bits());
        (sc.add_scaled2)(&mut xa, &mut wa, &d, 0.5);
        (det.add_scaled2)(&mut xb, &mut wb, &d, 0.5);
        assert_eq!(xa, xb);
        assert_eq!(wa, wb);
    }

    #[test]
    fn batched_steps_match_single_plane_calls_and_avx2_bit_for_bit() {
        let mut rng = Rng::new(9);
        let n = 64;
        let mut mk = |lo: f32, hi: f32| (0..n).map(|_| lo + (hi - lo) * rng.uniform()).collect::<Vec<f32>>();
        let (rho, kappa, kg) = (mk(0.99, 1.0), mk(0.0, 3.5), mk(0.0, 3.5));
        let (d, c, nn) = (mk(-1.0, 1.0), mk(-1.0, 1.0), mk(0.0, 1.0));
        let (x0, w0) = (mk(-1.0e-3, 1.0e-3), mk(-1.0e-4, 1.0e-4));
        let coef = StrCoef { rho: &rho, kappa: &kappa, kg: &kg, d: &d, c: &c, nn: &nn };
        // Planes of 8, 24 and 16 modes with a gap; the middle one has tension modulation.
        let layout = [(0usize, 8usize, false), (16, 24, true), (40, 16, false)];
        let run = |k: &Kernels, batched: bool| {
            let (mut x, mut w) = (x0.clone(), w0.clone());
            let mut outs = vec![];
            for i in 0..100 {
                let mut planes: Vec<PlaneStep> = layout
                    .iter()
                    .enumerate()
                    .map(|(j, &(off, len, tm))| PlaneStep { off, len, a: 1.0e-6 * (i + j) as f32, tm, tau: 1.0e-4, ..PlaneStep::default() })
                    .collect();
                if batched {
                    (k.steps)(&mut x, &mut w, coef, &mut planes);
                } else {
                    for p in planes.iter_mut() {
                        let r = p.off..p.off + p.len;
                        if p.tm {
                            (p.force, p.tension) = (k.step_tm)(&mut x[r.clone()], &mut w[r.clone()], coef.range(r), p.a, p.tau);
                        } else {
                            p.force = (k.step)(&mut x[r.clone()], &mut w[r.clone()], coef.range(r), p.a);
                        }
                    }
                }
                outs.extend(planes.iter().map(|p| (p.force.to_bits(), p.tension.to_bits())));
            }
            (x, w, outs)
        };
        let sc = Kernels::scalar();
        let reference = run(&sc, false);
        assert!(reference.2.iter().any(|o| o.1 != 0));
        assert_eq!(run(&sc, true), reference);
        let det = Kernels::detect();
        assert_eq!(run(&det, true), reference);
        assert_eq!(run(&det, false), reference);
    }

    #[test]
    fn the_products_of_neighbouring_partials_match_a_plain_loop_and_between_variants() {
        let mut rng = Rng::new(17);
        let n = 40;
        let x: Vec<f32> = (0..n).map(|_| rng.bipolar()).collect();
        let weight: Vec<f32> = (0..n).map(|i| 0.1 * i as f32 * rng.uniform()).collect();
        let u: Vec<f64> = x.iter().zip(&weight).map(|(a, b)| *a as f64 * *b as f64).collect();
        let lag = |k: usize| (0..n - k).map(|i| u[i] * u[i + k]).sum::<f64>();
        let expected = [lag(3), lag(4)];
        // The scratch buffer holds eight more values than the plane; what it held before is gone.
        let mut scratch = vec![7.0f32; n + 20];
        let got = (Kernels::scalar().neighbours)(&x, &weight, &mut scratch);
        for (a, b) in got.iter().zip(expected) {
            assert!((*a as f64 - b).abs() < 1.0e-5 * lag(0), "{got:?} against {expected:?}");
        }
        let mut scratch = vec![-3.0f32; n + 8];
        assert_eq!((Kernels::detect().neighbours)(&x, &weight, &mut scratch).map(f32::to_bits), got.map(f32::to_bits));
    }

    #[test]
    fn board_kernel_matches_between_variants() {
        let det = Kernels::detect();
        let sc = Kernels::scalar();
        let mut rng = Rng::new(11);
        let m = 20;
        let mut v = |lo: f32, hi: f32| (0..m).map(|_| lo + (hi - lo) * rng.uniform()).collect::<Vec<f32>>();
        let (rho, kappa, gain, psi_kb) = (v(0.99, 1.0), v(0.0, 1.0), v(0.0, 1.0e-9), v(-0.1, 0.1));
        let mut rng2 = Rng::new(12);
        let psi: Vec<[f32; FORCES]> = (0..m).map(|_| std::array::from_fn(|_| rng2.bipolar())).collect();
        let mic: Vec<[f32; 2]> = (0..m).map(|_| [rng2.bipolar(), rng2.bipolar()]).collect();
        let run = |k: &Kernels| {
            let (mut p, mut w) = (vec![0.0f32; m], vec![0.0f32; m]);
            let mut last = BoardOut { out: [0.0; 2], node_a: [0.0; DOFS] };
            for i in 0..50 {
                let mut f = [0.0f32; FORCES];
                f[i % FORCES] = 1.0;
                let coef = BoardCoef { rho: &rho, kappa: &kappa, gain: &gain, psi: &psi, psi_kb: &psi_kb, mic_w: &mic, mic_p: &mic };
                last = (k.board)(BoardState { p: &mut p, w: &mut w }, coef, &f, 0.5);
            }
            (p, w, last)
        };
        let (pa, wa, oa) = run(&sc);
        let (pb, wb, ob) = run(&det);
        assert!(pa.iter().any(|v| *v != 0.0));
        assert_eq!(pa, pb);
        assert_eq!(wa, wb);
        assert_eq!(oa.out, ob.out);
        assert_eq!(oa.node_a, ob.node_a);
    }

    #[test]
    fn node_major_board_matches_mode_major_and_between_variants() {
        let mut rng = Rng::new(13);
        // 20 modes padded to 24, as `BoardBank` pads them.
        let (m, n) = (20, 24);
        let mut v = |lo: f32, hi: f32| (0..m).map(|_| lo + (hi - lo) * rng.uniform()).collect::<Vec<f32>>();
        let (rho, kappa, gain, psi_kb) = (v(0.99, 1.0), v(0.0, 1.0), v(0.0, 1.0e-3), v(-0.1, 0.1));
        let mut rng2 = Rng::new(14);
        let psi: Vec<[f32; FORCES]> = (0..m).map(|_| std::array::from_fn(|_| rng2.bipolar())).collect();
        let mic: Vec<[f32; 2]> = (0..m).map(|_| [rng2.bipolar(), rng2.bipolar()]).collect();
        let pad = |x: &[f32]| x.iter().copied().chain(std::iter::repeat(0.0)).take(n).collect::<Vec<f32>>();
        let (rho_p, kappa_p, gain_p, psi_kb_p) = (pad(&rho), pad(&kappa), pad(&gain), pad(&psi_kb));
        let mut psi_t = vec![[[0.0f32; 8]; FORCES]; n / 8];
        for (i, row) in psi.iter().enumerate() {
            for j in 0..FORCES {
                psi_t[i / 8][j][i % 8] = row[j];
            }
        }
        let mic_ch: Vec<Vec<f32>> = (0..2).map(|ch| pad(&mic.iter().map(|w| w[ch]).collect::<Vec<f32>>())).collect();
        let force = |i: usize| -> [f32; FORCES] { std::array::from_fn(|j| if (i + j) % 5 == 0 { 1.0 } else { 0.0 }) };
        let node_major = |k: &Kernels| {
            let (mut p, mut w, mut dw) = (vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]);
            let mut outs = vec![];
            for i in 0..50 {
                let coef = BoardBankCoef {
                    rho: &rho_p,
                    kappa: &kappa_p,
                    gain: &gain_p,
                    psi_kb: &psi_kb_p,
                    psi_t: &psi_t,
                    mic: [&mic_ch[0], &mic_ch[1], &mic_ch[0], &mic_ch[1]],
                };
                outs.push((k.board_node_major)(BoardState { p: &mut p, w: &mut w }, &mut dw, coef, &force(i), 0.5));
            }
            (p, w, outs)
        };
        let (pa, wa, oa) = node_major(&Kernels::scalar());
        let (pb, wb, ob) = node_major(&Kernels::detect());
        assert_eq!((&pa, &wa, &oa), (&pb, &wb, &ob));
        assert!(pa[m..].iter().chain(&wa[m..]).all(|v| *v == 0.0), "padding modes stay silent");

        // Same equations as the mode-major kernel, summed in another order.
        let sc = Kernels::scalar();
        let (mut p, mut w) = (vec![0.0f32; m], vec![0.0f32; m]);
        let close = |a: f32, b: f32, scale: f32| (a - b).abs() <= 1.0e-5 * scale;
        for (i, o) in oa.iter().enumerate() {
            let coef = BoardCoef { rho: &rho, kappa: &kappa, gain: &gain, psi: &psi, psi_kb: &psi_kb, mic_w: &mic, mic_p: &mic };
            let r = (sc.board)(BoardState { p: &mut p, w: &mut w }, coef, &force(i), 0.5);
            let scale = r.node_a.iter().chain(&r.out).fold(0.0f32, |s, v| s.max(v.abs()));
            assert!(scale > 0.0);
            for (a, b) in r.node_a.iter().chain(&r.out).zip(o.node_a.iter().chain(&o.out)) {
                assert!(close(*a, *b, scale), "step {i}: {a} vs {b}");
            }
        }
        for i in 0..m {
            let scale = p.iter().fold(0.0f32, |s, v| s.max(v.abs()));
            assert!(close(p[i], pa[i], scale), "mode {i}: {} vs {}", p[i], pa[i]);
        }
    }
}
