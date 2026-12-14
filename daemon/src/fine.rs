//! One-second buckets for the live edge, kept in memory for the last ten game minutes.
//!
//! The mod collects every second by default, which is enough for charts and rates as fine as the game's own
//! statistics window. Storing that resolution in SQLite would mean a row per changing counter per second, so
//! it lives here instead: bounded, cheap to query, and lost on restart (the minute tier in the database
//! carries the same totals). The ingest thread fills it after each committed batch; the API reads it.

use std::collections::{HashMap, VecDeque};

use crate::query::{Point, Rate, Selection};
use crate::tiers::{TICKS_PER_MINUTE, TICKS_PER_SECOND, distribute};

/// Ticks per bucket.
pub const TICKS: u64 = TICKS_PER_SECOND;
/// Buckets kept, counted back from the world's latest tick.
pub const KEEP: u64 = 600;

/// `(surface, kind, quality, name)`, as in the database's `series` table.
pub type SeriesKey = (String, String, String, String);

#[derive(Debug, Default)]
pub struct FineStore {
    worlds: HashMap<String, HashMap<SeriesKey, Ring>>,
}

/// Buckets in increasing order, only non-empty ones.
#[derive(Debug, Default)]
struct Ring(VecDeque<(u64, [f64; 2])>);

impl Ring {
    fn add(&mut self, bucket: u64, amounts: [f64; 2]) {
        let at = self.0.partition_point(|(b, _)| *b < bucket);
        match self.0.get_mut(at) {
            Some((b, slot)) if *b == bucket => {
                slot[0] += amounts[0];
                slot[1] += amounts[1];
            }
            _ => self.0.insert(at, (bucket, amounts)),
        }
    }

    /// Keep buckets in `[first, end)`.
    fn retain(&mut self, first: u64, end: u64) {
        while self.0.front().is_some_and(|(b, _)| *b < first) {
            self.0.pop_front();
        }
        while self.0.back().is_some_and(|(b, _)| *b >= end) {
            self.0.pop_back();
        }
    }
}

/// Changes from one ingest batch, applied to the store only once the batch is committed.
#[derive(Debug, Default)]
pub struct Batch {
    /// Discard buckets at and after this one first (a rollback).
    rewind: Option<u64>,
    adds: HashMap<(SeriesKey, u64), [f64; 2]>,
}

impl Batch {
    /// `value` accrued evenly over `[start, end)`, into input (`dir` 0) or output (1).
    pub fn add(&mut self, key: &SeriesKey, start: u64, end: u64, dir: usize, value: f64) {
        for (bucket, share) in distribute(start, end, value, TICKS) {
            self.adds.entry((key.clone(), bucket)).or_default()[dir] += share;
        }
    }

    /// The game went back to `tick`: drop buckets that start at or after it, here and in the store.
    pub fn rewind(&mut self, tick: u64) {
        let first = tick.div_ceil(TICKS);
        self.adds.retain(|(_, bucket), _| *bucket < first);
        self.rewind = Some(self.rewind.map_or(first, |r| r.min(first)));
    }

    pub fn clear(&mut self) {
        *self = Batch::default();
    }
}

impl FineStore {
    /// Apply a committed batch for `world`, whose latest tick is now `last_tick`, and drop expired buckets.
    pub fn apply(&mut self, world: &str, batch: &mut Batch, last_tick: u64) {
        let series = self.worlds.entry(world.to_owned()).or_default();
        let first = (last_tick / TICKS).saturating_sub(KEEP);
        let end = batch.rewind.take().unwrap_or(u64::MAX);
        for ring in series.values_mut() {
            ring.retain(first, end);
        }
        for ((key, bucket), amounts) in batch.adds.drain() {
            if bucket >= first {
                series.entry(key).or_default().add(bucket, amounts);
            }
        }
        series.retain(|_, ring| !ring.0.is_empty());
    }

    /// Like [`crate::query::series`]: one-second amounts for buckets starting in `[from, to]`, summed over
    /// qualities and surfaces unless given.
    pub fn series(&self, world: &str, selection: &Selection, from: u64, to: u64) -> Vec<Point> {
        let mut sums: HashMap<u64, [f64; 2]> = HashMap::new();
        let range = from.div_ceil(TICKS)..=to / TICKS;
        for ((s, k, q, n), ring) in self.worlds.get(world).into_iter().flatten() {
            if !selection.matches(s, k, q, n) {
                continue;
            }
            for (bucket, [i, o]) in ring.0.iter().filter(|(b, _)| range.contains(b)) {
                let slot = sums.entry(*bucket).or_default();
                slot[0] += *i;
                slot[1] += *o;
            }
        }
        let mut points: Vec<Point> = sums.into_iter().map(|(b, [i, o])| (b * TICKS, i, o)).collect();
        points.sort_by_key(|p| p.0);
        points
    }

    /// Like [`crate::query::rates`] over the last `buckets` complete seconds before `last_tick`.
    pub fn rates(&self, world: &str, last_tick: u64, kind: &str, buckets: u64, surface: Option<&str>) -> Vec<Rate> {
        let end = last_tick / TICKS; // exclusive: the current second is still filling
        let start = end.saturating_sub(buckets);
        let minutes = ((end - start) * TICKS) as f64 / TICKS_PER_MINUTE as f64;
        if minutes == 0.0 {
            return Vec::new();
        }
        let mut sums: HashMap<(Option<&str>, &str, &str), [f64; 2]> = HashMap::new();
        for ((s, k, q, n), ring) in self.worlds.get(world).into_iter().flatten() {
            if k != kind || surface.is_some_and(|x| x != s) {
                continue;
            }
            let key = (surface.map(|_| s.as_str()), n.as_str(), q.as_str());
            for (_, [i, o]) in ring.0.iter().filter(|(b, _)| (start..end).contains(b)) {
                let slot = sums.entry(key).or_default();
                slot[0] += *i;
                slot[1] += *o;
            }
        }
        let mut rates: Vec<Rate> = sums
            .into_iter()
            .map(|((s, n, q), [i, o])| Rate {
                surface: s.map(str::to_owned),
                name: n.to_owned(),
                quality: q.to_owned(),
                input: i / minutes,
                output: o / minutes,
            })
            .collect();
        // Same order as the database query: highest production first.
        rates.sort_by(|a, b| {
            b.input.total_cmp(&a.input).then(b.output.total_cmp(&a.output)).then_with(|| a.name.cmp(&b.name))
        });
        rates
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel<'a>(name: &'a str, quality: Option<&'a str>, surface: Option<&'a str>) -> Selection<'a> {
        Selection { kind: "item", name, quality, surface }
    }

    fn key(surface: &str, quality: &str, name: &str) -> SeriesKey {
        (surface.into(), "item".into(), quality.into(), name.into())
    }

    #[test]
    fn spreads_into_seconds_and_sums_series() {
        let mut store = FineStore::default();
        let mut batch = Batch::default();
        // 120 plates over two seconds on nauvis, 30 in the second second on vulcanus.
        batch.add(&key("nauvis", "normal", "plate"), 0, 120, 0, 120.0);
        batch.add(&key("vulcanus", "rare", "plate"), 60, 120, 0, 30.0);
        batch.add(&key("nauvis", "normal", "gear"), 0, 60, 1, 5.0);
        store.apply("w", &mut batch, 120);
        assert_eq!(store.series("w", &sel("plate", None, None), 0, 120), vec![(0, 60.0, 0.0), (60, 90.0, 0.0)]);
        assert_eq!(store.series("w", &sel("plate", Some("rare"), None), 0, 120), vec![(60, 30.0, 0.0)]);
        assert_eq!(store.series("w", &sel("plate", None, Some("nauvis")), 60, 60), vec![(60, 60.0, 0.0)]);
        assert_eq!(store.series("w", &sel("gear", None, None), 0, 120), vec![(0, 0.0, 5.0)]);
        assert!(store.series("other", &sel("plate", None, None), 0, 120).is_empty());
    }

    #[test]
    fn rates_over_complete_seconds() {
        let mut store = FineStore::default();
        let mut batch = Batch::default();
        batch.add(&key("nauvis", "normal", "plate"), 0, 300, 0, 50.0);
        batch.add(&key("vulcanus", "normal", "plate"), 0, 300, 0, 25.0);
        batch.add(&key("nauvis", "normal", "gear"), 0, 300, 0, 100.0);
        store.apply("w", &mut batch, 330);
        // The last 5 complete seconds hold all of it; per game minute that is 12x.
        let rates = store.rates("w", 330, "item", 5, None);
        assert_eq!(
            rates.iter().map(|r| (r.name.as_str(), r.input)).collect::<Vec<_>>(),
            [("gear", 1200.0), ("plate", 900.0)]
        );
        assert_eq!(rates[0].surface, None);
        let vulcanus = store.rates("w", 330, "item", 5, Some("vulcanus"));
        assert_eq!(vulcanus.len(), 1);
        assert_eq!((vulcanus[0].surface.as_deref(), vulcanus[0].input), (Some("vulcanus"), 300.0));
    }

    #[test]
    fn keeps_only_the_last_ten_minutes() {
        let mut store = FineStore::default();
        let mut batch = Batch::default();
        batch.add(&key("nauvis", "normal", "plate"), 0, 60, 0, 1.0);
        store.apply("w", &mut batch, 60);
        batch.add(&key("nauvis", "normal", "plate"), KEEP * TICKS, (KEEP + 1) * TICKS, 0, 1.0);
        store.apply("w", &mut batch, (KEEP + 1) * TICKS);
        let all = store.series("w", &sel("plate", None, None), 0, u64::MAX / 2);
        assert_eq!(all, vec![(KEEP * TICKS, 1.0, 0.0)]);
    }

    #[test]
    fn rewind_drops_the_discarded_timeline_including_pending_additions() {
        let mut store = FineStore::default();
        let mut batch = Batch::default();
        batch.add(&key("nauvis", "normal", "plate"), 0, 600, 0, 10.0);
        store.apply("w", &mut batch, 600);
        // Same batch: more of the old timeline, then a rollback to tick 150, then the new timeline.
        batch.add(&key("nauvis", "normal", "plate"), 600, 660, 0, 1.0);
        batch.rewind(150);
        batch.add(&key("nauvis", "normal", "plate"), 180, 240, 0, 7.0);
        store.apply("w", &mut batch, 240);
        let points = store.series("w", &sel("plate", None, None), 0, u64::MAX / 2);
        // Seconds 0-2 survive (second 2 straddles the rollback point and is kept); 3 is the new timeline.
        assert_eq!(points, vec![(0, 1.0, 0.0), (60, 1.0, 0.0), (120, 1.0, 0.0), (180, 7.0, 0.0)]);
    }
}
