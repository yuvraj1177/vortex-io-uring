//! Synthetic UDP packet generation.
//!
//! Generates fixed-size UDP packets with deterministic sequence numbers
//! at configurable rates for benchmarking.

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Configuration for the packet generator.
#[derive(Debug, Clone)]
pub struct GeneratorConfig {
    /// Target packets per second (0 = unlimited).
    pub target_pps: u64,
    /// Packet size in bytes.
    pub packet_size: usize,
    /// Destination address.
    pub target_addr: SocketAddr,
    /// Source address to bind to.
    pub source_addr: SocketAddr,
    /// Burst size (packets per send batch).
    pub burst_size: usize,
}

impl Default for GeneratorConfig {
    fn default() -> Self {
        Self {
            target_pps: 1_000_000, // 1M PPS
            packet_size: 64,
            target_addr: "127.0.0.1:9999".parse().unwrap(),
            source_addr: "0.0.0.0:0".parse().unwrap(),
            burst_size: 64,
        }
    }
}

impl GeneratorConfig {
    /// Creates a new config targeting localhost.
    pub fn localhost(port: u16) -> Self {
        Self {
            target_addr: format!("127.0.0.1:{}", port).parse().unwrap(),
            ..Default::default()
        }
    }

    /// Sets the target PPS.
    pub fn with_pps(mut self, pps: u64) -> Self {
        self.target_pps = pps;
        self
    }

    /// Sets the packet size.
    pub fn with_packet_size(mut self, size: usize) -> Self {
        self.packet_size = size;
        self
    }
}

/// Packet header for benchmarking.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct BenchPacketHeader {
    /// Sequence number.
    pub seq: u64,
    /// Timestamp (TSC).
    pub timestamp: u64,
    /// Magic number for validation.
    pub magic: u32,
    /// Generator ID.
    pub generator_id: u16,
    /// Padding.
    pub _pad: u16,
}

impl BenchPacketHeader {
    /// Magic number for validation.
    pub const MAGIC: u32 = 0x564F5254; // "VORT"

    /// Header size.
    pub const SIZE: usize = core::mem::size_of::<Self>();

    /// Creates a new header.
    pub fn new(seq: u64, timestamp: u64, generator_id: u16) -> Self {
        Self {
            seq,
            timestamp,
            magic: Self::MAGIC,
            generator_id,
            _pad: 0,
        }
    }

    /// Validates the magic number.
    pub fn is_valid(&self) -> bool {
        self.magic == Self::MAGIC
    }

    /// Writes the header to a buffer.
    pub fn write_to(&self, buf: &mut [u8]) {
        let bytes = unsafe {
            std::slice::from_raw_parts(
                self as *const Self as *const u8,
                Self::SIZE,
            )
        };
        buf[..Self::SIZE].copy_from_slice(bytes);
    }

    /// Reads a header from a buffer.
    pub fn read_from(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::SIZE {
            return None;
        }
        let header = unsafe {
            std::ptr::read_unaligned(buf.as_ptr() as *const Self)
        };
        Some(header)
    }
}

/// Synthetic packet generator.
pub struct PacketGenerator {
    config: GeneratorConfig,
    socket: UdpSocket,
    sequence: AtomicU64,
    packets_sent: AtomicU64,
    bytes_sent: AtomicU64,
    shutdown: Arc<AtomicBool>,
    generator_id: u16,
}

impl PacketGenerator {
    /// Creates a new packet generator.
    pub fn new(config: GeneratorConfig) -> io::Result<Self> {
        let socket = UdpSocket::bind(config.source_addr)?;
        socket.set_nonblocking(true)?;

        // Set large send buffer
        // Note: This uses OS-specific calls
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let fd = socket.as_raw_fd();
            let size: i32 = 16 * 1024 * 1024;
            unsafe {
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    &size as *const i32 as *const libc::c_void,
                    std::mem::size_of::<i32>() as libc::socklen_t,
                );
            }
        }

        Ok(Self {
            config,
            socket,
            sequence: AtomicU64::new(0),
            packets_sent: AtomicU64::new(0),
            bytes_sent: AtomicU64::new(0),
            shutdown: Arc::new(AtomicBool::new(false)),
            generator_id: std::process::id() as u16,
        })
    }

    /// Returns a shutdown handle.
    pub fn shutdown_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown)
    }

    /// Generates a single packet.
    fn generate_packet(&self, buf: &mut [u8]) -> usize {
        let seq = self.sequence.fetch_add(1, Ordering::Relaxed);
        let timestamp = vortex_net::rdtsc();

        let header = BenchPacketHeader::new(seq, timestamp, self.generator_id);
        header.write_to(buf);

        // Fill remaining with pattern
        for i in BenchPacketHeader::SIZE..buf.len() {
            buf[i] = (i & 0xFF) as u8;
        }

        buf.len()
    }

    /// Sends a single packet.
    pub fn send_one(&self) -> io::Result<()> {
        let mut buf = vec![0u8; self.config.packet_size];
        self.generate_packet(&mut buf);

        match self.socket.send_to(&buf, self.config.target_addr) {
            Ok(n) => {
                self.packets_sent.fetch_add(1, Ordering::Relaxed);
                self.bytes_sent.fetch_add(n as u64, Ordering::Relaxed);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Sends a burst of packets.
    pub fn send_burst(&self, count: usize) -> io::Result<usize> {
        let mut buf = vec![0u8; self.config.packet_size];
        let mut sent = 0;

        for _ in 0..count {
            self.generate_packet(&mut buf);

            match self.socket.send_to(&buf, self.config.target_addr) {
                Ok(n) => {
                    self.packets_sent.fetch_add(1, Ordering::Relaxed);
                    self.bytes_sent.fetch_add(n as u64, Ordering::Relaxed);
                    sent += 1;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }

        Ok(sent)
    }

    /// Runs the generator at the configured rate.
    pub fn run(&self, duration: Duration) -> io::Result<GeneratorStats> {
        let start = Instant::now();
        let packets_at_start = self.packets_sent.load(Ordering::Relaxed);

        // Calculate inter-packet delay
        let interval_ns = if self.config.target_pps > 0 {
            1_000_000_000 / self.config.target_pps
        } else {
            0
        };

        let mut last_send = Instant::now();

        while start.elapsed() < duration && !self.shutdown.load(Ordering::Relaxed) {
            if interval_ns > 0 {
                // Rate-limited mode
                let now = Instant::now();
                let elapsed_ns = now.duration_since(last_send).as_nanos() as u64;

                if elapsed_ns >= interval_ns {
                    self.send_burst(self.config.burst_size)?;
                    last_send = now;
                } else {
                    std::hint::spin_loop();
                }
            } else {
                // Unlimited mode - send as fast as possible
                self.send_burst(self.config.burst_size)?;
            }
        }

        let elapsed = start.elapsed();
        let packets_sent = self.packets_sent.load(Ordering::Relaxed) - packets_at_start;

        Ok(GeneratorStats {
            packets_sent,
            bytes_sent: packets_sent * self.config.packet_size as u64,
            duration: elapsed,
            actual_pps: packets_sent as f64 / elapsed.as_secs_f64(),
        })
    }

    /// Returns the number of packets sent.
    pub fn packets_sent(&self) -> u64 {
        self.packets_sent.load(Ordering::Relaxed)
    }

    /// Returns the current sequence number.
    pub fn current_sequence(&self) -> u64 {
        self.sequence.load(Ordering::Relaxed)
    }
}

/// Statistics from a generator run.
#[derive(Debug, Clone)]
pub struct GeneratorStats {
    /// Total packets sent.
    pub packets_sent: u64,
    /// Total bytes sent.
    pub bytes_sent: u64,
    /// Duration of the run.
    pub duration: Duration,
    /// Actual packets per second achieved.
    pub actual_pps: f64,
}

impl GeneratorStats {
    /// Returns the throughput in Gbps.
    pub fn throughput_gbps(&self) -> f64 {
        (self.bytes_sent as f64 * 8.0) / self.duration.as_secs_f64() / 1e9
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_header_roundtrip() {
        let header = BenchPacketHeader::new(42, 12345, 1);
        let mut buf = [0u8; 32];
        header.write_to(&mut buf);

        let read_back = BenchPacketHeader::read_from(&buf).unwrap();
        assert!(read_back.is_valid());
        assert_eq!(read_back.seq, 42);
        assert_eq!(read_back.timestamp, 12345);
        assert_eq!(read_back.generator_id, 1);
    }

    #[test]
    fn test_generator_creation() {
        let config = GeneratorConfig::localhost(12345);
        let generator = PacketGenerator::new(config);
        assert!(generator.is_ok());
    }
}
