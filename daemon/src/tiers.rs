//! Time buckets. All time is game ticks (60 per second at normal speed), never wall-clock, so pauses and
//! game speed changes don't distort rates.

use serde::{Deserialize, Serialize};

pub const TICKS_PER_SECOND: u64 = 60;
pub const TICKS_PER_MINUTE: u64 = 60 * TICKS_PER_SECOND;
pub const TICKS_PER_HOUR: u64 = 60 * TICKS_PER_MINUTE;

/// Storage resolutions. Every live delta is added to all three, then older fine buckets are pruned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Tier {
    #[serde(rename = "1m")]
    M1,
    #[serde(rename = "10m")]
    M10,
    #[serde(rename = "1h")]
    H1,
}

impl Tier {
    pub const ALL: [Tier; 3] = [Tier::M1, Tier::M10, Tier::H1];

    pub const fn ticks(self) -> u64 {
        match self {
            Tier::M1 => TICKS_PER_MINUTE,
            Tier::M10 => 10 * TICKS_PER_MINUTE,
            Tier::H1 => TICKS_PER_HOUR,
        }
    }

    pub fn from_ticks(ticks: u64) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.ticks() == ticks)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Tier::M1 => "1m",
            Tier::M10 => "10m",
            Tier::H1 => "1h",
        }
    }

    pub fn parse(s: &str) -> Option<Tier> {
        match s {
            "1m" => Some(Tier::M1),
            "10m" => Some(Tier::M10),
            "1h" => Some(Tier::H1),
            _ => None,
        }
    }

    /// The finest tier that holds a sample `span` ticks long without splitting it into finer pieces than
    /// the data really has.
    pub fn for_span(span: u64) -> Tier {
        Tier::ALL.into_iter().find(|t| span <= t.ticks()).unwrap_or(Tier::H1)
    }

    pub fn bucket(self, tick: u64) -> u64 {
        tick / self.ticks()
    }
}

/// Spread `value`, which accrued evenly over `[start, end)`, across buckets of `size` ticks. Returns
/// `(bucket index, share)` pairs. A zero-length range puts everything in the bucket containing `start`.
pub fn distribute(start: u64, end: u64, value: f64, size: u64) -> Vec<(u64, f64)> {
    if end <= start {
        return vec![(start / size, value)];
    }
    let len = (end - start) as f64;
    let mut out = Vec::with_capacity(((end - 1) / size - start / size + 1) as usize);
    let mut t = start;
    while t < end {
        let bucket = t / size;
        let bucket_end = ((bucket + 1) * size).min(end);
        out.push((bucket, value * (bucket_end - t) as f64 / len));
        t = bucket_end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribute_within_one_bucket() {
        assert_eq!(distribute(10, 20, 5.0, 100), vec![(0, 5.0)]);
    }

    #[test]
    fn distribute_proportionally_across_buckets() {
        // 50 ticks in bucket 0, 100 in bucket 1, 50 in bucket 2.
        assert_eq!(distribute(50, 250, 200.0, 100), vec![(0, 50.0), (1, 100.0), (2, 50.0)]);
    }

    #[test]
    fn distribute_aligned_end_does_not_touch_next_bucket() {
        assert_eq!(distribute(0, 200, 2.0, 100), vec![(0, 1.0), (1, 1.0)]);
    }

    #[test]
    fn distribute_empty_range() {
        assert_eq!(distribute(150, 150, 3.0, 100), vec![(1, 3.0)]);
    }

    #[test]
    fn distribute_preserves_total() {
        let total: f64 = distribute(12_345, 987_654, 1000.0, 3600).iter().map(|(_, v)| v).sum();
        assert!((total - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn tier_for_span() {
        assert_eq!(Tier::for_span(720), Tier::M1);
        assert_eq!(Tier::for_span(7_200), Tier::M10);
        assert_eq!(Tier::for_span(36_000), Tier::M10);
        assert_eq!(Tier::for_span(180_000), Tier::H1);
        assert_eq!(Tier::for_span(720_000), Tier::H1);
    }
}
