//! Benchmark runner for comparative analysis.
//!
//! Orchestrates benchmark execution and result collection.

use std::time::{Duration, Instant};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use crate::generator::{PacketGenerator, GeneratorConfig, GeneratorStats};
use crate::histogram::{LatencyHistogram, HistogramSummary};

/// Configuration for a benchmark run.
#[derive(Debug, Clone)]
pub struct BenchmarkConfig {
    /// Duration of the benchmark.
    pub duration: Duration,
    /// Warmup duration (not included in results).
    pub warmup: Duration,
    /// Number of generator threads.
    pub generator_threads: usize,
    /// Target PPS per generator.
    pub target_pps: u64,
    /// Packet size.
    pub packet_size: usize,
    /// Target port.
    pub target_port: u16,
    /// CPU cores to use for generators.
    pub generator_cores: Vec<usize>,
    /// Label for the benchmark.
    pub label: String,
}

impl Default for BenchmarkConfig {
    fn default() -> Self {
        Self {
            duration: Duration::from_secs(10),
            warmup: Duration::from_secs(2),
            generator_threads: 1,
            target_pps: 1_000_000,
            packet_size: 64,
            target_port: 9999,
            generator_cores: vec![0],
            label: "default".to_string(),
        }
    }
}

impl BenchmarkConfig {
    /// Creates a config for a specific PPS target.
    pub fn with_pps(pps: u64) -> Self {
        Self {
            target_pps: pps,
            label: format!("{}pps", pps),
            ..Default::default()
        }
    }

    /// Sets the duration.
    pub fn duration(mut self, d: Duration) -> Self {
        self.duration = d;
        self
    }

    /// Sets the warmup period.
    pub fn warmup(mut self, d: Duration) -> Self {
        self.warmup = d;
        self
    }

    /// Sets the number of generator threads.
    pub fn generators(mut self, n: usize) -> Self {
        self.generator_threads = n;
        self
    }

    /// Sets the label.
    pub fn label(mut self, s: impl Into<String>) -> Self {
        self.label = s.into();
        self
    }
}

/// Result from a benchmark run.
#[derive(Debug, Clone)]
pub struct BenchmarkResult {
    /// Configuration used.
    pub config: BenchmarkConfig,
    /// Latency histogram summary.
    pub latency: HistogramSummary,
    /// Generator statistics.
    pub generator: GeneratorStats,
    /// Actual duration of the test.
    pub actual_duration: Duration,
    /// Packets per second achieved.
    pub packets_per_second: f64,
    /// Throughput in Gbps.
    pub throughput_gbps: f64,
    /// Packets received (by receiver).
    pub packets_received: u64,
    /// Packets dropped.
    pub packets_dropped: u64,
    /// Drop rate percentage.
    pub drop_rate: f64,
}

impl BenchmarkResult {
    /// Returns true if the benchmark met its PPS target.
    pub fn met_target(&self) -> bool {
        self.packets_per_second >= self.config.target_pps as f64 * 0.99
    }

    /// Returns true if p99 latency is under the given threshold.
    pub fn p99_under(&self, threshold_ns: u64) -> bool {
        self.latency.p99 <= threshold_ns
    }
}

impl std::fmt::Display for BenchmarkResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "=== Benchmark: {} ===", self.config.label)?;
        writeln!(f, "Duration: {:.2}s", self.actual_duration.as_secs_f64())?;
        writeln!(f)?;
        writeln!(f, "Throughput:")?;
        writeln!(f, "  PPS:       {:.2}M", self.packets_per_second / 1e6)?;
        writeln!(f, "  Gbps:      {:.2}", self.throughput_gbps)?;
        writeln!(f)?;
        writeln!(f, "Packets:")?;
        writeln!(f, "  Sent:      {}", self.generator.packets_sent)?;
        writeln!(f, "  Received:  {}", self.packets_received)?;
        writeln!(f, "  Dropped:   {} ({:.2}%)", self.packets_dropped, self.drop_rate)?;
        writeln!(f)?;
        write!(f, "{}", self.latency)?;
        Ok(())
    }
}

/// Benchmark runner.
pub struct BenchmarkRunner {
    shutdown: Arc<AtomicBool>,
}

impl BenchmarkRunner {
    /// Creates a new benchmark runner.
    pub fn new() -> Self {
        Self {
            shutdown: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Returns a shutdown handle.
    pub fn shutdown_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown)
    }

    /// Runs a benchmark with the given configuration.
    ///
    /// Note: This simplified version only tests the generator side.
    /// Full benchmarks require a running VORTEX receiver.
    pub fn run_generator_only(&self, config: &BenchmarkConfig) -> std::io::Result<GeneratorStats> {
        let gen_config = GeneratorConfig {
            target_pps: config.target_pps,
            packet_size: config.packet_size,
            target_addr: format!("127.0.0.1:{}", config.target_port).parse().unwrap(),
            ..Default::default()
        };

        let generator = PacketGenerator::new(gen_config)?;
        let shutdown = generator.shutdown_handle();

        // Set shutdown on Ctrl+C - skipping ctrlc handler to avoid dependency
        let gen_shutdown = shutdown.clone();
        let runner_shutdown = self.shutdown.clone();

        // Warmup
        if config.warmup > Duration::ZERO {
            println!("Warmup: {:?}", config.warmup);
            generator.run(config.warmup)?;
        }

        // Run benchmark
        println!("Running benchmark: {:?}", config.duration);
        let stats = generator.run(config.duration)?;

        Ok(stats)
    }

    /// Runs multiple benchmark configurations and compares results.
    pub fn run_comparison(
        &self,
        configs: &[BenchmarkConfig],
    ) -> std::io::Result<Vec<GeneratorStats>> {
        let mut results = Vec::new();

        for config in configs {
            println!("\n=== {} ===", config.label);
            let stats = self.run_generator_only(config)?;
            println!("PPS: {:.2}M", stats.actual_pps / 1e6);
            println!("Throughput: {:.2} Gbps", stats.throughput_gbps());
            results.push(stats);
        }

        Ok(results)
    }
}

impl Default for BenchmarkRunner {
    fn default() -> Self {
        Self::new()
    }
}

/// Standard benchmark suite for VORTEX evaluation.
pub fn standard_benchmarks() -> Vec<BenchmarkConfig> {
    vec![
        BenchmarkConfig::with_pps(100_000)
            .duration(Duration::from_secs(5))
            .label("100K_pps"),
        BenchmarkConfig::with_pps(500_000)
            .duration(Duration::from_secs(5))
            .label("500K_pps"),
        BenchmarkConfig::with_pps(1_000_000)
            .duration(Duration::from_secs(5))
            .label("1M_pps"),
        BenchmarkConfig::with_pps(5_000_000)
            .duration(Duration::from_secs(5))
            .label("5M_pps"),
        BenchmarkConfig::with_pps(10_000_000)
            .duration(Duration::from_secs(5))
            .label("10M_pps"),
    ]
}

/// Comparative benchmark for epoll vs io_uring.
pub fn epoll_vs_iouring_benchmarks() -> Vec<(String, Vec<BenchmarkConfig>)> {
    vec![
        (
            "io_uring".to_string(),
            vec![
                BenchmarkConfig::with_pps(1_000_000)
                    .label("io_uring_1M"),
                BenchmarkConfig::with_pps(5_000_000)
                    .label("io_uring_5M"),
            ],
        ),
        (
            "epoll (baseline)".to_string(),
            vec![
                BenchmarkConfig::with_pps(1_000_000)
                    .label("epoll_1M"),
                BenchmarkConfig::with_pps(5_000_000)
                    .label("epoll_5M"),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_builder() {
        let config = BenchmarkConfig::with_pps(1_000_000)
            .duration(Duration::from_secs(10))
            .warmup(Duration::from_secs(2))
            .generators(4)
            .label("test");

        assert_eq!(config.target_pps, 1_000_000);
        assert_eq!(config.duration, Duration::from_secs(10));
        assert_eq!(config.warmup, Duration::from_secs(2));
        assert_eq!(config.generator_threads, 4);
        assert_eq!(config.label, "test");
    }
}
