//! Token-bucket rate limits per principal × action, plus a cap on all requests together.
//!
//! The mod has its own buckets (in game ticks, per action across all callers) as a backstop; these are the
//! real per-caller limits, in wall time, enforced before anything reaches the game.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::auth::Role;
use super::view::Rate;

/// Used when an action declares no rate.
pub fn default_rate(role: Role) -> Rate {
    match role {
        Role::Observe => Rate { per_minute: 120.0, burst: 20.0 },
        Role::Interact => Rate { per_minute: 60.0, burst: 5.0 },
        Role::Player => Rate { per_minute: 30.0, burst: 5.0 },
        Role::Admin => Rate { per_minute: 6.0, burst: 2.0 },
    }
}

/// All callers together, whatever their limits.
pub const GLOBAL: Rate = Rate { per_minute: 3000.0, burst: 100.0 };

/// Unused buckets are full again after this long, so they can be forgotten.
const IDLE: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn full(rate: &Rate, now: Instant) -> Self {
        Bucket { tokens: rate.burst.max(1.0), at: now }
    }

    fn refill(&mut self, rate: &Rate, now: Instant) {
        let per_sec = rate.per_minute / 60.0;
        self.tokens = (self.tokens + now.duration_since(self.at).as_secs_f64() * per_sec).min(rate.burst.max(1.0));
        self.at = now;
    }

    /// How long until a token is available (zero if one is now).
    fn wait(&self, rate: &Rate) -> Duration {
        if self.tokens >= 1.0 {
            return Duration::ZERO;
        }
        let per_sec = rate.per_minute / 60.0;
        if per_sec <= 0.0 {
            return Duration::MAX;
        }
        Duration::from_secs_f64((1.0 - self.tokens) / per_sec)
    }
}

#[derive(Debug)]
pub struct Limiter {
    buckets: HashMap<(String, String), Bucket>,
    global: Bucket,
    last_sweep: Instant,
}

impl Default for Limiter {
    fn default() -> Self {
        let now = Instant::now();
        Limiter { buckets: HashMap::new(), global: Bucket::full(&GLOBAL, now), last_sweep: now }
    }
}

impl Limiter {
    /// Take a token for `principal` calling `action`, or say how long to wait. Takes nothing when refused.
    pub fn take(&mut self, principal: &str, action: &str, rate: &Rate, now: Instant) -> Result<(), Duration> {
        if now.duration_since(self.last_sweep) > IDLE {
            self.buckets.retain(|_, b| now.duration_since(b.at) < IDLE);
            self.last_sweep = now;
        }
        let bucket =
            self.buckets.entry((principal.to_owned(), action.to_owned())).or_insert_with(|| Bucket::full(rate, now));
        bucket.refill(rate, now);
        self.global.refill(&GLOBAL, now);
        let wait = bucket.wait(rate).max(self.global.wait(&GLOBAL));
        if wait > Duration::ZERO {
            return Err(wait);
        }
        bucket.tokens -= 1.0;
        self.global.tokens -= 1.0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bursts_then_refills_per_principal_and_action() {
        let mut l = Limiter::default();
        let rate = Rate { per_minute: 60.0, burst: 3.0 };
        let t0 = Instant::now();
        for _ in 0..3 {
            l.take("a", "chat", &rate, t0).unwrap();
        }
        let wait = l.take("a", "chat", &rate, t0).unwrap_err();
        assert!(wait > Duration::from_millis(900) && wait <= Duration::from_secs(1), "{wait:?}");
        l.take("b", "chat", &rate, t0).expect("other principals have their own bucket");
        l.take("a", "ping", &rate, t0).expect("other actions have their own bucket");
        l.take("a", "chat", &rate, t0 + Duration::from_secs(1)).expect("one token per second");
        assert!(l.take("a", "chat", &rate, t0 + Duration::from_secs(1)).is_err());
    }

    #[test]
    fn the_global_cap_covers_everyone() {
        let mut l = Limiter::default();
        let rate = Rate { per_minute: 1e9, burst: 1e9 };
        let t0 = Instant::now();
        for i in 0..GLOBAL.burst as usize {
            l.take(&format!("p{i}"), "x", &rate, t0).unwrap();
        }
        assert!(l.take("another", "x", &rate, t0).is_err());
    }
}
