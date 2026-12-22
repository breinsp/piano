//! Piano hammer: a lumped mass with nonlinear, lossy felt, solved implicitly
//! against the string once per sample. All arithmetic is f64.

/// Under this hammer speed, m/s, λ grows no further: a string still sounding from the last blow
/// can move much faster than a very slow hammer, and would meet a felt as hard as a stone.
const SLOWEST_BLOW: f64 = 0.25;

/// Felt law F = K·ξ^p·(1 + λ·dξ/dt).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Felt {
    pub k: f64,
    pub p: f64,
    pub lambda: f64,
}

impl Felt {
    /// The felt for a blow at `speed` m/s. `loss` is what λ·dξ/dt comes to at first touch, the same
    /// at every speed: felt loses about the same share of a soft blow as of a hard one, and so a
    /// soft blow's push is as lopsided as a hard one's. With one λ for all speeds the soft blows
    /// came out almost lossless and symmetrical, and their spectrum fell off far too fast: 13 dB
    /// too low at three times the frequency the blow favours, on a treble hammer at 1 m/s (Russell
    /// and Rossing, Acustica 84, 1998, Fig. 7; `tests/hammers.rs`).
    pub fn for_blow(k: f64, p: f64, loss: f64, speed: f64) -> Felt {
        Felt { k, p, lambda: loss / speed.max(SLOWEST_BLOW) }
    }

    /// Elastic energy at compression `xi`.
    pub fn phi(&self, xi: f64) -> f64 {
        if xi > 0.0 {
            self.k / (self.p + 1.0) * xi.powf(self.p + 1.0)
        } else {
            0.0
        }
    }

    /// Elastic force K·ξ^p.
    pub fn dphi(&self, xi: f64) -> f64 {
        if xi > 0.0 {
            self.k * xi.powf(self.p)
        } else {
            0.0
        }
    }

    pub fn ddphi(&self, xi: f64) -> f64 {
        if xi > 0.0 {
            self.k * self.p * xi.powf(self.p - 1.0)
        } else {
            0.0
        }
    }
}

/// Solve `r + g·F(r) = m0` for `r = ξ[k+1] − ξ[k−1]`, where
/// `F(r) = max(0, (Φ(ξ[k−1] + r) − Φ(ξ[k−1]))/r + ch·r)`. Returns `(r, F)`.
pub fn solve_contact(felt: &Felt, xi_prev: f64, m0: f64, g: f64, ch: f64) -> (f64, f64) {
    // Force and its derivative with respect to r.
    let force = |r: f64| -> (f64, f64) {
        let (sec, dsec) = if r.abs() < 1.0e-12 {
            (felt.dphi(xi_prev), 0.5 * felt.ddphi(xi_prev))
        } else {
            let sec = (felt.phi(xi_prev + r) - felt.phi(xi_prev)) / r;
            (sec, (felt.dphi(xi_prev + r) - sec) / r)
        };
        let f = sec + ch * r;
        if f > 0.0 {
            (f, dsec + ch)
        } else {
            (0.0, 0.0)
        }
    };
    let f_hi = force(m0).0;
    if f_hi == 0.0 {
        return (m0, 0.0);
    }
    // F never decreases with r, so the root lies in [m0 − g·F(m0), m0].
    let (mut lo, mut hi) = (m0 - g * f_hi, m0);
    let mut r = 0.5 * (lo + hi);
    for _ in 0..80 {
        let (f, df) = force(r);
        let res = r + g * f - m0;
        if res > 0.0 {
            hi = r;
        } else {
            lo = r;
        }
        let mut next = r - res / (1.0 + g * df);
        if !(next > lo && next < hi) {
            next = 0.5 * (lo + hi);
        }
        let done = (next - r).abs() <= 1.0e-16 + 1.0e-14 * r.abs();
        r = next;
        if done {
            break;
        }
    }
    (r, force(r).0)
}

#[derive(Clone, Copy, Debug)]
pub struct Hammer {
    pub active: bool,
    y: f64,
    y_prev: f64,
    xi: f64,
    xi_prev: f64,
    mass: f64,
    felt: Felt,
    idle: u32,
    age: u32,
}

impl Hammer {
    pub fn idle() -> Self {
        Hammer {
            active: false,
            y: 0.0,
            y_prev: 0.0,
            xi: 0.0,
            xi_prev: 0.0,
            mass: 1.0,
            felt: Felt { k: 0.0, p: 2.0, lambda: 0.0 },
            idle: 0,
            age: 0,
        }
    }

    /// Start a strike: the hammer touches the string now and moves toward it at `velocity`.
    /// `ys` and `ys_prev` are the strike point's displacement now and one sample ago.
    pub fn strike(&mut self, ys: f64, ys_prev: f64, velocity: f64, dt: f64, mass: f64, felt: Felt) {
        self.active = true;
        self.y = ys;
        self.y_prev = ys - velocity * dt;
        self.xi = 0.0;
        self.xi_prev = self.y_prev - ys_prev;
        self.mass = mass;
        self.felt = felt;
        self.idle = 0;
        self.age = 0;
    }

    /// Advance one sample. `ys_pred` is the strike point's displacement after the
    /// string's own step, `gs` its displacement per newton. Returns the contact
    /// force, which the caller must apply to the string.
    pub fn step(&mut self, ys_pred: f64, gs: f64, dt: f64) -> f64 {
        let b = 2.0 * self.y - self.y_prev - ys_pred;
        let g = gs + dt * dt / self.mass;
        let ch = self.felt.lambda * self.felt.dphi(self.xi) / (2.0 * dt);
        let (_, f) = solve_contact(&self.felt, self.xi_prev, b - self.xi_prev, g, ch);
        let y_new = 2.0 * self.y - self.y_prev - dt * dt / self.mass * f;
        let xi_new = b - g * f;
        self.y_prev = self.y;
        self.y = y_new;
        self.xi_prev = self.xi;
        self.xi = xi_new;
        self.age += 1;
        if f > 0.0 || xi_new > 0.0 {
            self.idle = 0;
        } else {
            self.idle += 1;
        }
        // Retire the hammer 3 ms after it last touched the string, or after 50 ms.
        if self.idle as f64 * dt > 0.003 || self.age as f64 * dt > 0.050 {
            self.active = false;
        }
        f
    }

    /// Hammer velocity over the last step (positive toward the string).
    pub fn velocity(&self, dt: f64) -> f64 {
        (self.y - self.y_prev) / dt
    }

    /// Kinetic energy plus the felt's elastic energy, joules. Zero once retired.
    pub fn energy(&self, dt: f64) -> f64 {
        if !self.active {
            return 0.0;
        }
        let v = self.velocity(dt);
        0.5 * self.mass * v * v + 0.5 * (self.felt.phi(self.xi) + self.felt.phi(self.xi_prev))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 48_000.0;
    const MASS: f64 = 0.008;

    fn felt(lambda: f64) -> Felt {
        Felt { k: 1.0e10, p: 2.5, lambda }
    }

    /// Bounce a hammer off a rigid wall.
    /// Returns (contact time, force impulse, rebound speed, smallest force seen).
    fn bounce(v: f64, lambda: f64) -> (f64, f64, f64, f64) {
        let mut h = Hammer::idle();
        h.strike(0.0, 0.0, v, DT, MASS, felt(lambda));
        let (mut contact, mut impulse, mut rebound, mut least) = (0.0, 0.0, 0.0, f64::MAX);
        for _ in 0..10_000 {
            if !h.active {
                break;
            }
            let f = h.step(0.0, 0.0, DT);
            least = least.min(f);
            if f > 0.0 {
                contact += DT;
            }
            impulse += f * DT;
            rebound = -h.velocity(DT);
        }
        assert!(!h.active);
        (contact, impulse, rebound, least)
    }

    #[test]
    fn contact_shortens_with_velocity_and_force_is_never_negative() {
        let (slow, _, _, least_slow) = bounce(0.5, 0.15);
        let (mid, _, _, _) = bounce(2.0, 0.15);
        let (fast, _, _, least_fast) = bounce(5.0, 0.15);
        assert!(slow > mid && mid > fast, "{slow} {mid} {fast}");
        assert!(fast > 5.0 * DT, "contact lasts only {} samples", fast / DT);
        assert!(least_slow >= 0.0 && least_fast >= 0.0);
    }

    #[test]
    fn impulse_equals_change_of_momentum() {
        for v in [0.5, 2.0, 5.0] {
            let (_, impulse, rebound, _) = bounce(v, 0.15);
            let dp = MASS * (v + rebound);
            assert!((impulse / dp - 1.0).abs() < 1.0e-9, "{impulse} vs {dp}");
            assert!(rebound > 0.0 && rebound < v, "felt loss must slow the rebound: {rebound}");
        }
    }

    #[test]
    fn elastic_felt_returns_all_the_energy() {
        for v in [0.5, 2.0, 5.0] {
            let (_, _, rebound, _) = bounce(v, 0.0);
            assert!((rebound / v - 1.0).abs() < 1.0e-6, "{rebound} vs {v}");
        }
    }

    #[test]
    fn energy_is_conserved_against_a_moving_string() {
        // One undamped string mode as the target: 5 g, 500 Hz.
        let ms = 0.005;
        let kappa = 2.0 - 2.0 * (2.0 * std::f64::consts::PI * 500.0 * DT).cos();
        let gs = DT * DT / ms;
        let (mut x, mut w) = (0.0f64, 0.0f64);
        let mut h = Hammer::idle();
        h.strike(0.0, 0.0, 3.0, DT, MASS, felt(0.0));
        let e0 = h.energy(DT);
        assert!((e0 - 0.5 * MASS * 9.0).abs() < 1.0e-12);
        let mut steps = 0;
        while h.active && steps < 10_000 {
            w -= kappa * x;
            x += w;
            let f = h.step(x, gs, DT);
            x += gs * f;
            w += gs * f;
            if h.active {
                let e = h.energy(DT) + 0.5 * ms * (w * w + kappa * x * (x - w)) / (DT * DT);
                assert!((e / e0 - 1.0).abs() < 1.0e-9, "step {steps}: {e} vs {e0}");
            }
            steps += 1;
        }
        assert!(!h.active && w != 0.0);
    }

    #[test]
    fn no_contact_means_no_force() {
        assert_eq!(solve_contact(&felt(0.15), -1.0e-4, -2.0e-5, 1.0e-6, 0.0), (-2.0e-5, 0.0));
    }

    #[test]
    fn contact_solution_satisfies_its_equation() {
        let fe = felt(0.15);
        let (g, ch) = (5.0e-6, 2.0e3);
        for (xi_prev, m0) in [(1.0e-4, 2.0e-4), (5.0e-4, -3.0e-4), (-1.0e-5, 4.0e-4), (2.0e-4, 0.0)] {
            let (r, f) = solve_contact(&fe, xi_prev, m0, g, ch);
            assert!(f >= 0.0);
            assert!((r + g * f - m0).abs() < 1.0e-12, "residual for {xi_prev} {m0}");
        }
    }
}
