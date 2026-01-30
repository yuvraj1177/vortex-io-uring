//! VORTEX CLI - Runtime stats and monitoring.
//!
//! The main binary for running VORTEX and monitoring performance.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use tracing::{info, warn, error, Level};
use tracing_subscriber::FmtSubscriber;

use vortex_buffer::{BufferPool, BufferPoolConfig};
use vortex_net::{UdpConfig, UdpSocket, init_global_tsc};
use vortex_runtime::{CoreExecutor, ExecutorConfig, CoreSet, pin_to_core};
use vortex_bench::{GeneratorConfig, PacketGenerator};

#[derive(Parser)]
#[command(name = "vortex")]
#[command(author, version, about = "VORTEX - Zero-Copy io_uring Market Data Gateway")]
struct Cli {
    /// Verbosity level
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the VORTEX receiver
    Run {
        /// Port to bind to
        #[arg(short, long, default_value = "9999")]
        port: u16,

        /// Network interface to bind to
        #[arg(short, long)]
        interface: Option<String>,

        /// Number of receiver threads (default: number of cores)
        #[arg(short, long)]
        threads: Option<usize>,

        /// CPU cores to use (e.g., "2,3,4" or "2-4")
        #[arg(short, long)]
        cores: Option<String>,

        /// Buffer pool size (number of buffers)
        #[arg(long, default_value = "4096")]
        buffers: usize,

        /// Buffer size in bytes
        #[arg(long, default_value = "9216")]
        buffer_size: usize,

        /// Stats reporting interval in seconds
        #[arg(long, default_value = "1")]
        stats_interval: u64,
    },

    /// Display system information
    Info,

    /// Run loopback test
    Test {
        /// Port to use
        #[arg(short, long, default_value = "9999")]
        port: u16,

        /// Duration in seconds
        #[arg(short, long, default_value = "10")]
        duration: u64,

        /// Target PPS
        #[arg(long, default_value = "100000")]
        pps: u64,
    },
}

fn main() {
    let cli = Cli::parse();

    // Set up logging
    let log_level = match cli.verbose {
        0 => Level::WARN,
        1 => Level::INFO,
        2 => Level::DEBUG,
        _ => Level::TRACE,
    };

    let subscriber = FmtSubscriber::builder()
        .with_max_level(log_level)
        .with_target(false)
        .finish();

    tracing::subscriber::set_global_default(subscriber)
        .expect("setting default subscriber failed");

    match cli.command {
        Commands::Run {
            port,
            interface,
            threads,
            cores,
            buffers,
            buffer_size,
            stats_interval,
        } => {
            run_receiver(port, interface, threads, cores, buffers, buffer_size, stats_interval);
        }
        Commands::Info => {
            show_system_info();
        }
        Commands::Test { port, duration, pps } => {
            run_loopback_test(port, duration, pps);
        }
    }
}

fn run_receiver(
    port: u16,
    interface: Option<String>,
    threads: Option<usize>,
    cores_arg: Option<String>,
    buffers: usize,
    buffer_size: usize,
    stats_interval: u64,
) {
    println!("╔═══════════════════════════════════════════════════════════╗");
    println!("║          VORTEX - Zero-Copy Market Data Gateway           ║");
    println!("╚═══════════════════════════════════════════════════════════╝");
    println!();

    // Parse cores
    let available_cores = vortex_runtime::affinity::num_cores();
    let cores: Vec<usize> = if let Some(ref spec) = cores_arg {
        parse_core_spec(spec)
    } else {
        (0..threads.unwrap_or(available_cores.min(4))).collect()
    };

    println!("Configuration:");
    println!("  Port:         {}", port);
    println!("  Interface:    {}", interface.as_deref().unwrap_or("any"));
    println!("  Cores:        {:?}", cores);
    println!("  Buffers:      {} x {} bytes", buffers, buffer_size);
    println!();

    // Initialize TSC
    match init_global_tsc() {
        Some(cal) => {
            println!("TSC Calibration:");
            println!("  Frequency: {:.3} GHz", cal.freq_ghz);
            println!();
        }
        None => {
            warn!("TSC calibration failed, timestamps may be inaccurate");
        }
    }

    // Check io_uring support
    #[cfg(target_os = "linux")]
    {
        match vortex_core::check_kernel_version() {
            Ok(ver) => {
                println!("Kernel: {}", ver);
                if !ver.supports_io_uring() {
                    error!("Kernel {} does not support io_uring (requires 5.1+)", ver);
                    std::process::exit(1);
                }
                if !ver.supports_recv_multishot() {
                    warn!("Kernel {} does not support RECV_MULTISHOT (requires 5.19+)", ver);
                }
                println!();
            }
            Err(e) => {
                error!("Failed to check kernel version: {}", e);
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        error!("VORTEX requires Linux for io_uring support");
        println!("This binary will not function correctly on non-Linux systems.");
        println!("Exiting...");
        std::process::exit(1);
    }

    // The actual io_uring receiver would be started here on Linux
    // For now, show a placeholder message
    println!("VORTEX receiver ready (Linux io_uring required for full operation)");
    println!("Press Ctrl+C to stop");

    // Simple wait loop - in production would integrate with signal handling
    let shutdown = Arc::new(AtomicBool::new(false));

    // Wait for a reasonable test duration or until interrupted
    let start = Instant::now();
    let max_wait = Duration::from_secs(60);
    
    while !shutdown.load(Ordering::Relaxed) && start.elapsed() < max_wait {
        thread::sleep(Duration::from_millis(100));
    }

    println!("Shutdown complete");
}

fn show_system_info() {
    println!("╔═══════════════════════════════════════════════════════════╗");
    println!("║                    VORTEX System Info                     ║");
    println!("╚═══════════════════════════════════════════════════════════╝");
    println!();

    // CPU info
    let num_cores = vortex_runtime::affinity::num_cores();
    println!("CPU:");
    println!("  Cores: {}", num_cores);

    if let Some(cpu) = vortex_runtime::current_cpu() {
        println!("  Current CPU: {}", cpu);
    }

    // TSC info
    println!();
    println!("Timing:");
    if let Some(cal) = vortex_net::TscCalibration::calibrate_quick() {
        println!("  TSC Frequency: {:.3} GHz", cal.freq_ghz);
        println!("  TSC Available: yes");
    } else {
        println!("  TSC Available: no (or calibration failed)");
    }

    // Kernel info
    #[cfg(target_os = "linux")]
    {
        println!();
        println!("Kernel:");
        match vortex_core::check_kernel_version() {
            Ok(ver) => {
                println!("  Version: {}", ver);
                println!("  io_uring basic: {}", if ver.supports_io_uring() { "✓" } else { "✗" });
                println!("  Registered buffers: {}", if ver.supports_registered_buffers() { "✓" } else { "✗" });
                println!("  RECV_MULTISHOT: {}", if ver.supports_recv_multishot() { "✓" } else { "✗" });
                println!("  Buffer ring: {}", if ver.supports_buffer_ring() { "✓" } else { "✗" });
            }
            Err(e) => {
                println!("  Error: {}", e);
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        println!();
        println!("Kernel:");
        println!("  OS: not Linux");
        println!("  io_uring: not available");
    }

    // NUMA info
    println!();
    println!("NUMA:");
    #[cfg(target_os = "linux")]
    {
        let topo = vortex_buffer::NumaTopology::detect();
        println!("  Nodes: {}", topo.num_nodes);
    }
    #[cfg(not(target_os = "linux"))]
    {
        println!("  Not available (Linux only)");
    }
}

fn run_loopback_test(port: u16, duration: u64, target_pps: u64) {
    println!("╔═══════════════════════════════════════════════════════════╗");
    println!("║                   VORTEX Loopback Test                    ║");
    println!("╚═══════════════════════════════════════════════════════════╝");
    println!();
    println!("Configuration:");
    println!("  Port:     {}", port);
    println!("  Duration: {}s", duration);
    println!("  Target:   {} PPS", target_pps);
    println!();

    // Create receiver socket
    let recv_config = UdpConfig::any(port)
        .with_recv_buffer(16 * 1024 * 1024);

    let recv_socket = match UdpSocket::new(&recv_config) {
        Ok(s) => s,
        Err(e) => {
            error!("Failed to create receiver socket: {}", e);
            return;
        }
    };

    let actual_port = recv_socket.local_port();
    println!("Receiver bound to port {}", actual_port);

    // Producer thread
    let shutdown = Arc::new(AtomicBool::new(false));
    let producer_shutdown = shutdown.clone();

    let producer_handle = thread::spawn(move || {
        let gen_config = GeneratorConfig {
            target_pps,
            packet_size: 64,
            target_addr: format!("127.0.0.1:{}", actual_port).parse().unwrap(),
            ..Default::default()
        };

        let generator = match PacketGenerator::new(gen_config) {
            Ok(g) => g,
            Err(e) => {
                error!("Failed to create generator: {}", e);
                return None;
            }
        };

        let stats = generator.run(Duration::from_secs(duration));
        producer_shutdown.store(true, Ordering::Relaxed);
        stats.ok()
    });

    // Consumer - simple receive loop
    let mut received = 0u64;
    let mut buf = [0u8; 1500];
    let start = Instant::now();

    while !shutdown.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(duration + 1) {
        match recv_socket.recv(&mut buf) {
            Ok(n) if n > 0 => {
                received += 1;
            }
            _ => {
                thread::yield_now();
            }
        }
    }

    let elapsed = start.elapsed();

    // Wait for producer
    let gen_stats = producer_handle.join().ok().flatten();

    println!();
    println!("Results:");
    if let Some(stats) = gen_stats {
        println!("  Sent:       {} packets", stats.packets_sent);
        println!("  Received:   {} packets", received);
        println!("  Drop rate:  {:.2}%", (1.0 - received as f64 / stats.packets_sent as f64) * 100.0);
        println!("  Actual PPS: {:.2}M", stats.actual_pps / 1e6);
        println!("  Throughput: {:.2} Gbps", stats.throughput_gbps());
    } else {
        println!("  Generator stats unavailable");
        println!("  Received: {} packets in {:.2}s", received, elapsed.as_secs_f64());
    }
}

fn parse_core_spec(spec: &str) -> Vec<usize> {
    let mut cores = Vec::new();

    for part in spec.split(',') {
        let part = part.trim();
        if part.contains('-') {
            let bounds: Vec<&str> = part.split('-').collect();
            if bounds.len() == 2 {
                if let (Ok(start), Ok(end)) = (bounds[0].parse::<usize>(), bounds[1].parse::<usize>()) {
                    cores.extend(start..=end);
                }
            }
        } else if let Ok(core) = part.parse::<usize>() {
            cores.push(core);
        }
    }

    cores
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_core_spec() {
        assert_eq!(parse_core_spec("0,1,2"), vec![0, 1, 2]);
        assert_eq!(parse_core_spec("0-3"), vec![0, 1, 2, 3]);
        assert_eq!(parse_core_spec("0,2-4,6"), vec![0, 2, 3, 4, 6]);
    }
}
