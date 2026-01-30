//! # vortex-bench
//!
//! Benchmarking infrastructure for VORTEX.
//!
//! This crate provides:
//! - Synthetic UDP packet generation
//! - HDR histogram for latency tracking
//! - Comparative benchmark runners
//! - Performance metrics collection

#![warn(missing_docs)]

pub mod generator;
pub mod histogram;
pub mod runner;

pub use generator::{PacketGenerator, GeneratorConfig};
pub use histogram::LatencyHistogram;
pub use runner::{BenchmarkRunner, BenchmarkConfig, BenchmarkResult, standard_benchmarks};
