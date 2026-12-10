use std::time::Duration;

/// Commit latencies in 10 µs buckets up to 1 s, for percentiles without keeping every value.
#[derive(Debug, Clone)]
pub struct LatencyHistogram {
    buckets: Vec<u64>,
    count: u64,
    max: Duration,
}

const BUCKET: Duration = Duration::from_micros(10);
const BUCKETS: usize = 100_000;

impl LatencyHistogram {
    /// An empty histogram.
    #[must_use]
    pub fn new() -> Self {
        Self {
            buckets: vec![0; BUCKETS],
            count: 0,
            max: Duration::ZERO,
        }
    }

    /// Adds one latency. One of 1 s or more lands in the last bucket.
    pub fn record(&mut self, latency: Duration) {
        let index = usize::try_from(latency.as_micros() / BUCKET.as_micros())
            .unwrap_or(usize::MAX)
            .min(BUCKETS - 1);
        if let Some(bucket) = self.buckets.get_mut(index) {
            *bucket += 1;
        }
        self.count += 1;
        self.max = self.max.max(latency);
    }

    /// The number of latencies recorded.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.count
    }

    /// The largest latency recorded.
    #[must_use]
    pub fn max(&self) -> Duration {
        self.max
    }

    /// The upper edge of the bucket holding the `per_mille`/1000 quantile, such as 990 for p99,
    /// or `None` when nothing was recorded.
    #[must_use]
    pub fn quantile(&self, per_mille: u64) -> Option<Duration> {
        if self.count == 0 {
            return None;
        }
        let rank = (self.count * per_mille.min(1000)).div_ceil(1000).max(1);
        let mut seen = 0;
        for (index, &bucket) in self.buckets.iter().enumerate() {
            seen += bucket;
            if seen >= rank {
                let edge = u32::try_from(index + 1).unwrap_or(u32::MAX);
                return Some((BUCKET * edge).min(self.max));
            }
        }
        Some(self.max)
    }
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::LatencyHistogram;

    #[test]
    fn an_empty_histogram_has_no_quantiles() {
        assert_eq!(
            LatencyHistogram::new().quantile(500),
            None,
            "nothing recorded"
        );
    }

    #[test]
    fn quantiles_are_bucket_edges_capped_at_the_maximum() {
        let mut histogram = LatencyHistogram::new();
        for micros in 1..=100 {
            histogram.record(Duration::from_micros(micros * 100));
        }
        assert_eq!(histogram.count(), 100, "count");
        assert_eq!(
            histogram.quantile(500),
            Some(Duration::from_micros(5010)),
            "p50 is the edge of the 50th value's bucket"
        );
        assert_eq!(
            histogram.quantile(990),
            Some(Duration::from_micros(9910)),
            "p99"
        );
        assert_eq!(
            histogram.quantile(1000),
            Some(Duration::from_millis(10)),
            "p100 is capped at the maximum"
        );
    }

    #[test]
    fn a_latency_over_a_second_counts_and_sets_the_maximum() {
        let mut histogram = LatencyHistogram::new();
        histogram.record(Duration::from_secs(3));
        assert_eq!(histogram.max(), Duration::from_secs(3), "maximum");
        assert_eq!(
            histogram.quantile(500),
            Some(Duration::from_secs(1)),
            "last bucket"
        );
    }
}
