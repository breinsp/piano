//! Keys, dampers and pedals. Runs at control rate.

use crate::geometry::N_KEYS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pedal {
    Sustain,
    Sostenuto,
    UnaCorda,
}

/// Seconds a damper takes to leave the string when a pedal lifts it.
const LIFT_TIME: f32 = 0.005;

/// How firmly a damper sits on its string for a lift in 0..1:
/// 1 up to lift 0.35, 0 from lift 0.65, a smooth step between.
pub fn engagement(lift: f32) -> f32 {
    let t = ((lift - 0.35) / 0.30).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

pub struct Action {
    pub key_down: [bool; N_KEYS],
    /// Keys whose dampers the sostenuto pedal is holding up.
    pub sost: [bool; N_KEYS],
    pub has_damper: [bool; N_KEYS],
    /// Damper engagement per key: 1 = fully on the string, 0 = clear of it.
    pub g: [f32; N_KEYS],
    /// Seconds the damper takes to land after the last key release.
    pub release_time: [f32; N_KEYS],
    pub sustain: f32,
    pub sostenuto: f32,
    pub una_corda: f32,
    /// For the 3D view: 0 = key up, 1 = key down.
    pub key_pos: [f32; N_KEYS],
    /// For the 3D view: 1 = hammer at the string, falling back to 0.
    pub hammer_pos: [f32; N_KEYS],
}

impl Action {
    pub fn new(has_damper: [bool; N_KEYS]) -> Self {
        let mut a = Action {
            key_down: [false; N_KEYS],
            sost: [false; N_KEYS],
            has_damper,
            g: [0.0; N_KEYS],
            release_time: [0.040; N_KEYS],
            sustain: 0.0,
            sostenuto: 0.0,
            una_corda: 0.0,
            key_pos: [0.0; N_KEYS],
            hammer_pos: [0.0; N_KEYS],
        };
        a.reset();
        a
    }

    pub fn reset(&mut self) {
        self.key_down = [false; N_KEYS];
        self.sost = [false; N_KEYS];
        self.release_time = [0.040; N_KEYS];
        self.sustain = 0.0;
        self.sostenuto = 0.0;
        self.una_corda = 0.0;
        self.key_pos = [0.0; N_KEYS];
        self.hammer_pos = [0.0; N_KEYS];
        for k in 0..N_KEYS {
            self.g[k] = if self.has_damper[k] { 1.0 } else { 0.0 };
        }
    }

    /// Damper lift of a key, 0..1.
    pub fn lift(&self, key: usize) -> f32 {
        let held = self.key_down[key] || (self.sost[key] && self.sostenuto >= 0.5);
        if held {
            1.0
        } else {
            self.sustain
        }
    }

    /// Engagement the damper is moving toward.
    pub fn target(&self, key: usize) -> f32 {
        if self.has_damper[key] {
            engagement(self.lift(key))
        } else {
            0.0
        }
    }

    pub fn key_on(&mut self, key: usize) {
        self.key_down[key] = true;
        self.g[key] = 0.0;
        self.hammer_pos[key] = 1.0;
    }

    pub fn key_off(&mut self, key: usize, velocity: f32) {
        self.key_down[key] = false;
        self.release_time[key] = 0.040 - 0.030 * velocity.clamp(0.0, 1.0);
    }

    pub fn set_pedal(&mut self, pedal: Pedal, value: f32) {
        let v = value.clamp(0.0, 1.0);
        match pedal {
            Pedal::Sustain => self.sustain = v,
            Pedal::Sostenuto => {
                if v >= 0.5 && self.sostenuto < 0.5 {
                    self.sost = self.key_down;
                } else if v < 0.5 {
                    self.sost = [false; N_KEYS];
                }
                self.sostenuto = v;
            }
            Pedal::UnaCorda => self.una_corda = v,
        }
    }

    /// Advance by `dt` seconds. Returns a bit set of the keys whose engagement changed.
    pub fn tick(&mut self, dt: f32) -> u128 {
        let mut changed = 0u128;
        let key_step = (dt / 0.015).min(1.0);
        let hammer_decay = (-dt / 0.060).exp();
        for k in 0..N_KEYS {
            let (g, target) = (self.g[k], self.target(k));
            if g < target {
                self.g[k] = (g + dt / self.release_time[k]).min(target);
                changed |= 1 << k;
            } else if g > target {
                self.g[k] = (g - dt / LIFT_TIME).max(target);
                changed |= 1 << k;
            }
            let goal = if self.key_down[k] { 1.0 } else { 0.0 };
            self.key_pos[k] += (goal - self.key_pos[k]) * key_step;
            self.hammer_pos[k] *= hammer_decay;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 32.0 / 48_000.0;

    fn action() -> Action {
        let mut dampers = [false; N_KEYS];
        for d in dampers.iter_mut().take(71) {
            *d = true;
        }
        Action::new(dampers)
    }

    fn settle(a: &mut Action, seconds: f32) {
        for _ in 0..(seconds / DT) as usize {
            a.tick(DT);
        }
    }

    #[test]
    fn engagement_is_a_smooth_step() {
        assert_eq!(engagement(0.0), 1.0);
        assert_eq!(engagement(0.35), 1.0);
        assert!((engagement(0.5) - 0.5).abs() < 1.0e-6);
        assert!(engagement(0.65) < 1.0e-6);
        assert_eq!(engagement(1.0), 0.0);
        for i in 1..100 {
            assert!(engagement(i as f32 / 100.0) <= engagement((i - 1) as f32 / 100.0));
        }
    }

    #[test]
    fn key_lifts_its_damper_at_once_and_release_lands_it_gradually() {
        let mut a = action();
        assert_eq!(a.g[40], 1.0);
        assert_eq!(a.g[80], 0.0, "top notes have no damper");
        a.key_on(40);
        assert_eq!(a.g[40], 0.0);
        assert_eq!(a.tick(DT) & (1 << 40), 0, "nothing changes while the key is held");
        a.key_off(40, 0.0);
        let changed = a.tick(DT);
        assert_ne!(changed & (1 << 40), 0);
        assert!(a.g[40] > 0.0 && a.g[40] < 0.05, "{}", a.g[40]);
        settle(&mut a, 0.05);
        assert_eq!(a.g[40], 1.0);
        assert_eq!(a.tick(DT), 0);
        // A fast release lands sooner.
        a.key_on(40);
        a.key_off(40, 1.0);
        settle(&mut a, 0.012);
        assert_eq!(a.g[40], 1.0);
    }

    #[test]
    fn sustain_pedal_and_half_pedal() {
        let mut a = action();
        a.set_pedal(Pedal::Sustain, 1.0);
        settle(&mut a, 0.02);
        assert!(a.g.iter().all(|g| *g == 0.0));
        a.set_pedal(Pedal::Sustain, 0.5);
        settle(&mut a, 0.1);
        assert!((a.g[10] - 0.5).abs() < 1.0e-6);
        assert_eq!(a.g[80], 0.0);
        a.set_pedal(Pedal::Sustain, 0.0);
        settle(&mut a, 0.1);
        assert_eq!(a.g[10], 1.0);
    }

    #[test]
    fn sostenuto_latches_only_the_keys_held_when_it_is_pressed() {
        let mut a = action();
        a.key_on(30);
        a.set_pedal(Pedal::Sostenuto, 1.0);
        a.key_on(31);
        a.key_off(30, 0.5);
        a.key_off(31, 0.5);
        settle(&mut a, 0.1);
        assert_eq!(a.g[30], 0.0);
        assert_eq!(a.g[31], 1.0);
        a.set_pedal(Pedal::Sostenuto, 0.0);
        settle(&mut a, 0.1);
        assert_eq!(a.g[30], 1.0);
    }

    #[test]
    fn key_and_hammer_positions_animate() {
        let mut a = action();
        a.key_on(50);
        assert_eq!(a.hammer_pos[50], 1.0);
        settle(&mut a, 0.1);
        assert!(a.key_pos[50] > 0.95);
        assert!(a.hammer_pos[50] < 0.3);
        a.key_off(50, 0.5);
        settle(&mut a, 0.1);
        assert!(a.key_pos[50] < 0.05);
    }
}
