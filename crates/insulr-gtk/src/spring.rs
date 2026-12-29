//! A number on its way to another as a spring takes it, one that settles
//! without going past: it keeps how fast it's going, so where it's headed
//! can change on the way and its path bends rather than starting again.
//! Panes glide to their places on four of them (see `glide`).

/// How long a spring takes to settle, at full speed.
pub const SETTLE_MS: u32 = 240;
/// How near where it's headed, and how slow, a spring is there.
const NEAR: f64 = 0.4;
const SLOW: f64 = 6.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spring {
    pub at: f64,
    /// How far it goes in a second, as it is now.
    pub velocity: f64,
}

impl Spring {
    /// One still at `at`.
    pub fn at(at: f64) -> Spring {
        Spring { at, velocity: 0.0 }
    }

    /// Moves it on by `seconds` toward `to`, at `rate` (see `rate`).
    pub fn step(&mut self, to: f64, rate: f64, seconds: f64) {
        let away = self.at - to;
        let pull = self.velocity + rate * away;
        let left = (-rate * seconds).exp();
        self.at = to + (away + pull * seconds) * left;
        self.velocity = (self.velocity - pull * rate * seconds) * left;
    }

    /// Whether it's as good as still at `to`.
    pub fn rests(&self, to: f64) -> bool {
        (self.at - to).abs() < NEAR && self.velocity.abs() < SLOW
    }
}

/// The rate of a spring that settles in `ms`: within a hundredth of the
/// way it had to go.
pub fn rate(ms: u32) -> f64 {
    6.64 * 1000.0 / f64::from(ms.max(1))
}

/// How much of its way a spring at `rate` that set off still has gone
/// `seconds` on, from 0 to 1.
pub fn progress(rate: f64, seconds: f64) -> f64 {
    let along = rate * seconds.max(0.0);
    1.0 - (1.0 + along) * (-along).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settles_in_its_time_without_going_past() {
        let rate = rate(SETTLE_MS);
        let mut spring = Spring::at(0.0);
        let mut furthest: f64 = 0.0;
        for _ in 0..24 {
            spring.step(100.0, rate, 0.01);
            furthest = furthest.max(spring.at);
        }
        assert!(furthest <= 100.0, "{furthest}");
        assert!(spring.at > 98.9, "{}", spring.at);
        assert!((progress(rate, 0.24) - 0.99).abs() < 0.005);
    }

    #[test]
    fn steps_add_up_whatever_their_length() {
        let rate = rate(SETTLE_MS);
        let (mut fine, mut coarse) = (Spring::at(0.0), Spring::at(0.0));
        for _ in 0..12 {
            fine.step(50.0, rate, 0.005);
        }
        coarse.step(50.0, rate, 0.06);
        assert!((fine.at - coarse.at).abs() < 1e-9);
        assert!((fine.velocity - coarse.velocity).abs() < 1e-6);
        assert!((fine.at / 50.0 - progress(rate, 0.06)).abs() < 1e-9);
    }

    #[test]
    fn keeps_its_speed_as_where_it_is_headed_changes() {
        let rate = rate(SETTLE_MS);
        let mut spring = Spring::at(0.0);
        spring.step(100.0, rate, 0.05);
        let going = spring.velocity;
        assert!(going > 0.0);
        // Headed further: no slower a moment on than it was.
        spring.step(200.0, rate, 0.001);
        assert!(spring.velocity >= going, "{} < {going}", spring.velocity);
        // Headed back: it slows before it turns.
        spring.step(0.0, rate, 0.001);
        assert!(spring.velocity > 0.0);
    }

    #[test]
    fn rests_where_it_is_headed() {
        let rate = rate(SETTLE_MS);
        let mut spring = Spring::at(300.0);
        assert!(!spring.rests(0.0));
        spring.step(0.0, rate, 0.5);
        assert!(spring.rests(0.0));
    }
}
