//! HDR histogram wrapper for latency tracking.
//!
//! Provides p50/p99/p99.9 percentile calculations with
//! minimal overhead for hot-path usage.

use hdrhistogram::Histogram;
use std::time::Duration;

/// High dynamic range histogram for latency measurement.
///
/// Wraps the hdrhistogram crate with a simplified API.
pub struct LatencyHistogram {
    inner: Histogram<u64>,
    count: u64,
    sum: u64,
}

impl LatencyHistogram {
    /// Creates a new histogram for latencies up to max_value nanoseconds.
    ///
    /// # Arguments
    ///
    /// * `max_value` - Maximum trackable value in nanoseconds
    /// * `sigfig` - Number of significant figures (1-5)
    pub fn new(max_value: u64, sigfig: u8) -> Self {
        let inner = Histogram::new_with_bounds(1, max_value, sigfig)
            .expect("failed to create histogram");

        Self {
            inner,
            count: 0,
            sum: 0,
        }
    }

    /// Creates a histogram suitable for microsecond-range latencies.
    pub fn for_micros() -> Self {
        // Max 1 second, 3 significant figures
        Self::new(1_000_000_000, 3)
    }

    /// Creates a histogram suitable for nanosecond-range latencies.
    pub fn for_nanos() -> Self {
        // Max 10 seconds, 3 significant figures
        Self::new(10_000_000_000, 3)
    }

    /// Records a latency value.
    #[inline]
    pub fn record(&mut self, value: u64) {
        let clamped = value.clamp(1, self.inner.high());
        let _ = self.inner.record(clamped);
        self.count += 1;
        self.sum += value;
    }

    /// Records multiple occurrences of a value.
    #[inline]
    pub fn record_n(&mut self, value: u64, count: u64) {
        let clamped = value.clamp(1, self.inner.high());
        let _ = self.inner.record_n(clamped, count);
        self.count += count;
        self.sum += value * count;
    }

    /// Returns the count of recorded values.
    #[inline]
    pub fn count(&self) -> u64 {
        self.count
    }

    /// Returns the sum of all recorded values.
    #[inline]
    pub fn sum(&self) -> u64 {
        self.sum
    }

    /// Returns the mean of recorded values.
    #[inline]
    pub fn mean(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.sum as f64 / self.count as f64
        }
    }

    /// Returns the minimum recorded value.
    pub fn min(&self) -> u64 {
        self.inner.min()
    }

    /// Returns the maximum recorded value.
    pub fn max(&self) -> u64 {
        self.inner.max()
    }

    /// Returns the value at the given percentile (0.0 to 100.0).
    pub fn percentile(&self, p: f64) -> u64 {
        self.inner.value_at_percentile(p)
    }

    /// Returns p50 (median).
    #[inline]
    pub fn p50(&self) -> u64 {
        self.percentile(50.0)
    }

    /// Returns p90.
    #[inline]
    pub fn p90(&self) -> u64 {
        self.percentile(90.0)
    }

    /// Returns p99.
    #[inline]
    pub fn p99(&self) -> u64 {
        self.percentile(99.0)
    }

    /// Returns p99.9.
    #[inline]
    pub fn p999(&self) -> u64 {
        self.percentile(99.9)
    }

    /// Returns p99.99.
    #[inline]
    pub fn p9999(&self) -> u64 {
        self.percentile(99.99)
    }

    /// Resets the histogram.
    pub fn reset(&mut self) {
        self.inner.reset();
        self.count = 0;
        self.sum = 0;
    }

    /// Returns a summary of the histogram.
    pub fn summary(&self) -> HistogramSummary {
        HistogramSummary {
            count: self.count,
            min: self.min(),
            max: self.max(),
            mean: self.mean(),
            p50: self.p50(),
            p90: self.p90(),
            p99: self.p99(),
            p999: self.p999(),
            p9999: self.p9999(),
        }
    }

    /// Merges another histogram into this one.
    pub fn merge(&mut self, other: &LatencyHistogram) {
        let _ = self.inner.add(&other.inner);
        self.count += other.count;
        self.sum += other.sum;
    }
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self::for_micros()
    }
}

/// Summary of histogram statistics.
#[derive(Debug, Clone, Copy)]
pub struct HistogramSummary {
    /// Number of samples.
    pub count: u64,
    /// Minimum value.
    pub min: u64,
    /// Maximum value.
    pub max: u64,
    /// Mean value.
    pub mean: f64,
    /// 50th percentile (median).
    pub p50: u64,
    /// 90th percentile.
    pub p90: u64,
    /// 99th percentile.
    pub p99: u64,
    /// 99.9th percentile.
    pub p999: u64,
    /// 99.99th percentile.
    pub p9999: u64,
}

impl std::fmt::Display for HistogramSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Latency Statistics (ns):")?;
        writeln!(f, "  Count:  {}", self.count)?;
        writeln!(f, "  Min:    {}", self.min)?;
        writeln!(f, "  Max:    {}", self.max)?;
        writeln!(f, "  Mean:   {:.2}", self.mean)?;
        writeln!(f, "  p50:    {}", self.p50)?;
        writeln!(f, "  p90:    {}", self.p90)?;
        writeln!(f, "  p99:    {}", self.p99)?;
        writeln!(f, "  p99.9:  {}", self.p999)?;
        writeln!(f, "  p99.99: {}", self.p9999)?;
        Ok(())
    }
}

/// Latency bucket for aggregation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatencyBucket {
    /// Less than 100ns.
    SubMicro,
    /// 100ns - 1µs.
    Micro,
    /// 1µs - 10µs.
    TenMicro,
    /// 10µs - 100µs.
    HundredMicro,
    /// 100µs - 1ms.
    Milli,
    /// > 1ms.
    AboveMilli,
}

impl LatencyBucket {
    /// Categorizes a latency value in nanoseconds.
    pub fn from_nanos(nanos: u64) -> Self {
        match nanos {
            0..=99 => Self::SubMicro,
            100..=999 => Self::Micro,
            1_000..=9_999 => Self::TenMicro,
            10_000..=99_999 => Self::HundredMicro,
            100_000..=999_999 => Self::Milli,
            _ => Self::AboveMilli,
        }
    }

    /// Returns the bucket label.
    pub fn label(&self) -> &'static str {
        match self {
            Self::SubMicro => "<100ns",
            Self::Micro => "100ns-1µs",
            Self::TenMicro => "1-10µs",
            Self::HundredMicro => "10-100µs",
            Self::Milli => "100µs-1ms",
            Self::AboveMilli => ">1ms",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_histogram_basic() {
        let mut hist = LatencyHistogram::for_micros();

        hist.record(100);
        hist.record(200);
        hist.record(300);
        hist.record(400);
        hist.record(500);

        assert_eq!(hist.count(), 5);
        assert_eq!(hist.min(), 100);
        assert_eq!(hist.max(), 500);
        assert_eq!(hist.mean(), 300.0);
    }

    #[test]
    fn test_histogram_percentiles() {
        let mut hist = LatencyHistogram::for_nanos();

        // Record values 1 to 100
        for i in 1..=100 {
            hist.record(i);
        }

        // p50 should be around 50
        let p50 = hist.p50();
        assert!(p50 >= 49 && p50 <= 51, "p50 = {}", p50);

        // p99 should be around 99
        let p99 = hist.p99();
        assert!(p99 >= 98 && p99 <= 100, "p99 = {}", p99);
    }

    #[test]
    fn test_latency_buckets() {
        assert_eq!(LatencyBucket::from_nanos(50), LatencyBucket::SubMicro);
        assert_eq!(LatencyBucket::from_nanos(500), LatencyBucket::Micro);
        assert_eq!(LatencyBucket::from_nanos(5_000), LatencyBucket::TenMicro);
        assert_eq!(LatencyBucket::from_nanos(50_000), LatencyBucket::HundredMicro);
        assert_eq!(LatencyBucket::from_nanos(500_000), LatencyBucket::Milli);
        assert_eq!(LatencyBucket::from_nanos(5_000_000), LatencyBucket::AboveMilli);
    }
}
