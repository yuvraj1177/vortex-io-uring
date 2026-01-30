//! VORTEX benchmark binary.

use std::time::Duration;
use clap::{Parser, Subcommand};
use vortex_bench::{
    BenchmarkRunner, BenchmarkConfig, GeneratorConfig, PacketGenerator,
    standard_benchmarks,
};

#[derive(Parser)]
#[command(name = "vortex-bench")]
#[command(about = "VORTEX benchmarking tool", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run packet generator
    Generate {
        /// Target address
        #[arg(short, long, default_value = "127.0.0.1:9999")]
        target: String,

        /// Packets per second (0 = unlimited)
        #[arg(short, long, default_value = "1000000")]
        pps: u64,

        /// Packet size in bytes
        #[arg(short, long, default_value = "64")]
        size: usize,

        /// Duration in seconds
        #[arg(short, long, default_value = "10")]
        duration: u64,
    },

    /// Run standard benchmark suite
    Suite {
        /// Target port
        #[arg(short, long, default_value = "9999")]
        port: u16,
    },

    /// Run a single benchmark
    Run {
        /// Target PPS
        #[arg(short, long, default_value = "1000000")]
        pps: u64,

        /// Duration in seconds
        #[arg(short, long, default_value = "10")]
        duration: u64,

        /// Warmup in seconds
        #[arg(short, long, default_value = "2")]
        warmup: u64,

        /// Packet size
        #[arg(short, long, default_value = "64")]
        size: usize,

        /// Target port
        #[arg(long, default_value = "9999")]
        port: u16,
    },
}

fn main() -> std::io::Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Generate { target, pps, size, duration } => {
            println!("Starting packet generator");
            println!("  Target: {}", target);
            println!("  PPS:    {} (0 = unlimited)", pps);
            println!("  Size:   {} bytes", size);
            println!("  Duration: {}s", duration);
            println!();

            let config = GeneratorConfig {
                target_pps: pps,
                packet_size: size,
                target_addr: target.parse().expect("invalid target address"),
                ..Default::default()
            };

            let generator = PacketGenerator::new(config)?;

            // Get shutdown handle for graceful termination
            let _shutdown = generator.shutdown_handle();

            let stats = generator.run(Duration::from_secs(duration))?;

            println!("\nResults:");
            println!("  Packets sent: {}", stats.packets_sent);
            println!("  Actual PPS:   {:.2}M", stats.actual_pps / 1e6);
            println!("  Throughput:   {:.2} Gbps", stats.throughput_gbps());
        }

        Commands::Suite { port } => {
            println!("Running standard benchmark suite");
            println!("  Target port: {}", port);
            println!();

            let runner = BenchmarkRunner::new();
            let mut configs = standard_benchmarks();
            for config in &mut configs {
                config.target_port = port;
            }

            runner.run_comparison(&configs)?;
        }

        Commands::Run { pps, duration, warmup, size, port } => {
            println!("Running benchmark");
            println!("  Target PPS: {}", pps);
            println!("  Duration:   {}s", duration);
            println!("  Warmup:     {}s", warmup);
            println!("  Packet size: {} bytes", size);
            println!();

            let config = BenchmarkConfig {
                target_pps: pps,
                duration: Duration::from_secs(duration),
                warmup: Duration::from_secs(warmup),
                packet_size: size,
                target_port: port,
                label: format!("{}pps", pps),
                ..Default::default()
            };

            let runner = BenchmarkRunner::new();
            let stats = runner.run_generator_only(&config)?;

            println!("\nResults:");
            println!("  Packets sent: {}", stats.packets_sent);
            println!("  Actual PPS:   {:.2}M", stats.actual_pps / 1e6);
            println!("  Throughput:   {:.2} Gbps", stats.throughput_gbps());
        }
    }

    Ok(())
}
