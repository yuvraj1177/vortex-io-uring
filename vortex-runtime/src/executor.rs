//! Per-core I/O executor.
//!
//! The executor owns an io_uring instance and processes I/O events
//! in a tight loop on a dedicated CPU core.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crossbeam_utils::CachePadded;
use vortex_buffer::{BufferPool, BufferSlice};
use vortex_core::{IoUring, Cqe, IoUringParams};
use vortex_net::{UdpSocket, Timestamp, TscCalibration};

use crate::affinity::pin_to_core;
use crate::queue::{SpscSender, spsc_channel};

/// Configuration for a core executor.
#[derive(Debug, Clone)]
pub struct ExecutorConfig {
    /// The CPU core to pin to.
    pub core_id: usize,
    /// Number of io_uring SQ entries.
    pub sq_entries: u32,
    /// Number of io_uring CQ entries.
    pub cq_entries: u32,
    /// Capacity of the output queue.
    pub queue_capacity: usize,
    /// Maximum completions to reap per iteration.
    pub max_completions_per_iter: usize,
    /// Whether to use SQPOLL mode.
    pub use_sqpoll: bool,
}

impl Default for ExecutorConfig {
    fn default() -> Self {
        Self {
            core_id: 0,
            sq_entries: 4096,
            cq_entries: 8192,
            queue_capacity: crate::DEFAULT_QUEUE_CAPACITY,
            max_completions_per_iter: 256,
            use_sqpoll: false,
        }
    }
}

impl ExecutorConfig {
    /// Creates a config for the specified core.
    pub fn for_core(core_id: usize) -> Self {
        Self {
            core_id,
            ..Default::default()
        }
    }
}

/// A packet event with timestamp and buffer reference.
#[derive(Debug)]
pub struct PacketEvent {
    /// The received timestamp (TSC value).
    pub timestamp: u64,
    /// The buffer index in the pool.
    pub buffer_index: usize,
    /// The length of received data.
    pub len: usize,
    /// The source (for UDP, this could be extracted from ancillary).
    pub source: u32,
}

/// Statistics for an executor.
#[derive(Debug, Default)]
pub struct ExecutorStats {
    /// Total packets received.
    pub packets_received: CachePadded<AtomicU64>,
    /// Total bytes received.
    pub bytes_received: CachePadded<AtomicU64>,
    /// Packets dropped due to full queue.
    pub packets_dropped: CachePadded<AtomicU64>,
    /// io_uring submit calls.
    pub submit_calls: CachePadded<AtomicU64>,
    /// io_uring completions reaped.
    pub completions_reaped: CachePadded<AtomicU64>,
    /// Sum of completion latencies (for averaging).
    pub total_latency_ns: CachePadded<AtomicU64>,
    /// Minimum latency seen.
    pub min_latency_ns: CachePadded<AtomicU64>,
    /// Maximum latency seen.
    pub max_latency_ns: CachePadded<AtomicU64>,
}

impl ExecutorStats {
    /// Creates new zeroed stats.
    pub fn new() -> Self {
        Self {
            min_latency_ns: CachePadded::new(AtomicU64::new(u64::MAX)),
            max_latency_ns: CachePadded::new(AtomicU64::new(0)),
            ..Default::default()
        }
    }

    /// Records a packet with the given latency.
    #[inline]
    pub fn record_packet(&self, bytes: usize, latency_ns: u64) {
        self.packets_received.fetch_add(1, Ordering::Relaxed);
        self.bytes_received.fetch_add(bytes as u64, Ordering::Relaxed);
        self.total_latency_ns.fetch_add(latency_ns, Ordering::Relaxed);

        // Update min (fetch_min isn't stable, use CAS loop)
        let mut current = self.min_latency_ns.load(Ordering::Relaxed);
        while latency_ns < current {
            match self.min_latency_ns.compare_exchange_weak(
                current,
                latency_ns,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(c) => current = c,
            }
        }

        // Update max
        current = self.max_latency_ns.load(Ordering::Relaxed);
        while latency_ns > current {
            match self.max_latency_ns.compare_exchange_weak(
                current,
                latency_ns,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(c) => current = c,
            }
        }
    }

    /// Records a dropped packet.
    #[inline]
    pub fn record_drop(&self) {
        self.packets_dropped.fetch_add(1, Ordering::Relaxed);
    }

    /// Returns the average latency in nanoseconds.
    pub fn avg_latency_ns(&self) -> u64 {
        let total = self.total_latency_ns.load(Ordering::Relaxed);
        let count = self.packets_received.load(Ordering::Relaxed);
        if count == 0 { 0 } else { total / count }
    }

    /// Returns packets per second (requires external timing).
    pub fn packets_per_second(&self, duration_secs: f64) -> f64 {
        if duration_secs <= 0.0 { return 0.0; }
        self.packets_received.load(Ordering::Relaxed) as f64 / duration_secs
    }

    /// Returns a snapshot of the stats.
    pub fn snapshot(&self) -> ExecutorStatsSnapshot {
        ExecutorStatsSnapshot {
            packets_received: self.packets_received.load(Ordering::Relaxed),
            bytes_received: self.bytes_received.load(Ordering::Relaxed),
            packets_dropped: self.packets_dropped.load(Ordering::Relaxed),
            submit_calls: self.submit_calls.load(Ordering::Relaxed),
            completions_reaped: self.completions_reaped.load(Ordering::Relaxed),
            avg_latency_ns: self.avg_latency_ns(),
            min_latency_ns: {
                let min = self.min_latency_ns.load(Ordering::Relaxed);
                if min == u64::MAX { 0 } else { min }
            },
            max_latency_ns: self.max_latency_ns.load(Ordering::Relaxed),
        }
    }
}

/// A point-in-time snapshot of executor statistics.
#[derive(Debug, Clone, Default)]
pub struct ExecutorStatsSnapshot {
    /// Total packets received.
    pub packets_received: u64,
    /// Total bytes received.
    pub bytes_received: u64,
    /// Packets dropped.
    pub packets_dropped: u64,
    /// Submit syscalls.
    pub submit_calls: u64,
    /// Completions reaped.
    pub completions_reaped: u64,
    /// Average latency (ns).
    pub avg_latency_ns: u64,
    /// Min latency (ns).
    pub min_latency_ns: u64,
    /// Max latency (ns).
    pub max_latency_ns: u64,
}

/// Per-core I/O executor.
///
/// Owns an io_uring instance and runs the main event loop on a
/// dedicated CPU core.
pub struct CoreExecutor {
    /// Configuration.
    config: ExecutorConfig,
    /// io_uring instance.
    ring: IoUring,
    /// Buffer pool.
    buffer_pool: Arc<BufferPool>,
    /// Output queue sender.
    output_tx: SpscSender<PacketEvent>,
    /// Statistics.
    stats: Arc<ExecutorStats>,
    /// TSC calibration.
    tsc_cal: TscCalibration,
    /// Shutdown flag.
    shutdown: Arc<AtomicBool>,
    /// Socket file descriptor.
    socket_fd: i32,
}

impl CoreExecutor {
    /// Creates a new executor with the given configuration.
    ///
    /// Returns the executor and the receiving end of the output queue.
    pub fn new(
        config: ExecutorConfig,
        buffer_pool: Arc<BufferPool>,
        socket_fd: i32,
    ) -> Result<(Self, crate::queue::SpscReceiver<PacketEvent>), ExecutorError> {
        // Create io_uring
        let params = IoUringParams {
            sq_entries: config.sq_entries,
            cq_entries: config.cq_entries,
            ..IoUringParams::default_high_perf()
        };

        let ring = IoUring::with_params(config.sq_entries, params)
            .map_err(|e| ExecutorError::IoUringSetup(alloc::format!("{}", e)))?;

        // Register buffers with io_uring
        #[cfg(target_os = "linux")]
        {
            let iovecs = buffer_pool.as_iovecs();
            ring.register_buffers(&iovecs)
                .map_err(|e| ExecutorError::BufferRegistration(alloc::format!("{}", e)))?;
        }

        // Register the socket file
        ring.register_files(&[socket_fd])
            .map_err(|e| ExecutorError::FileRegistration(alloc::format!("{}", e)))?;

        // Create output queue
        let (tx, rx) = spsc_channel(config.queue_capacity);

        // Calibrate TSC
        let tsc_cal = TscCalibration::calibrate()
            .unwrap_or_default();

        Ok((
            Self {
                config,
                ring,
                buffer_pool,
                output_tx: tx,
                stats: Arc::new(ExecutorStats::new()),
                tsc_cal,
                shutdown: Arc::new(AtomicBool::new(false)),
                socket_fd,
            },
            rx,
        ))
    }

    /// Returns a reference to the statistics.
    pub fn stats(&self) -> Arc<ExecutorStats> {
        Arc::clone(&self.stats)
    }

    /// Returns a handle for signaling shutdown.
    pub fn shutdown_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown)
    }

    /// Submits initial receive requests.
    fn submit_receives(&mut self, count: usize) -> Result<usize, ExecutorError> {
        let mut submitted = 0;

        for _ in 0..count {
            let buf_ref = match self.buffer_pool.try_alloc() {
                Some(b) => b,
                None => break,
            };

            let sqe = match self.ring.sq_mut().get_sqe() {
                Some(s) => s,
                None => {
                    buf_ref.cancel();
                    break;
                }
            };

            // Prepare receive operation
            sqe.prep_recv(
                self.socket_fd,
                self.buffer_pool.base_ptr() as *mut u8,
                self.buffer_pool.buffer_size() as u32,
                0,
            );

            // User data: encode buffer index and submission timestamp
            let timestamp = Timestamp::now().as_tsc();
            sqe.set_user_data(encode_user_data(buf_ref.index() as u32, timestamp));

            // Don't drop buf_ref - buffer is now owned by kernel
            core::mem::forget(buf_ref);

            submitted += 1;
        }

        if submitted > 0 {
            self.ring.submit()
                .map_err(|e| ExecutorError::Submit(alloc::format!("{}", e)))?;
            self.stats.submit_calls.fetch_add(1, Ordering::Relaxed);
        }

        Ok(submitted)
    }

    /// Processes completion events.
    fn process_completions(&mut self) -> usize {
        let mut processed = 0;
        let now = Timestamp::now().as_tsc();

        while let Some(cqe) = self.ring.cq_mut().pop() {
            processed += 1;
            self.stats.completions_reaped.fetch_add(1, Ordering::Relaxed);

            let (buf_index, submit_tsc) = decode_user_data(cqe.user_data);
            let latency_cycles = now.saturating_sub(submit_tsc);
            let latency_ns = self.tsc_cal.cycles_to_nanos(latency_cycles);

            if cqe.is_error() {
                // Handle error - release buffer back to pool
                self.buffer_pool.release(buf_index as usize);
                continue;
            }

            let bytes_received = cqe.result() as usize;

            // Record stats
            self.stats.record_packet(bytes_received, latency_ns);

            // Create packet event
            let event = PacketEvent {
                timestamp: submit_tsc,
                buffer_index: buf_index as usize,
                len: bytes_received,
                source: 0, // Would extract from recvmsg ancillary data
            };

            // Try to send to consumer
            if self.output_tx.try_push(event).is_err() {
                self.stats.record_drop();
                // Release buffer since we couldn't forward it
                self.buffer_pool.release(buf_index as usize);
            }

            // Resubmit a receive for the next packet
            let _ = self.submit_receives(1);
        }

        self.ring.cq_mut().sync();
        processed
    }

    /// Runs the main event loop.
    ///
    /// This function pins to the configured core and runs until
    /// the shutdown flag is set.
    pub fn run(&mut self) -> Result<(), ExecutorError> {
        // Pin to core
        pin_to_core(self.config.core_id)
            .map_err(|e| ExecutorError::Affinity(alloc::format!("{}", e)))?;

        // Submit initial receives
        let initial_receives = (self.ring.sq().capacity() / 2) as usize;
        self.submit_receives(initial_receives)?;

        // Main loop
        while !self.shutdown.load(Ordering::Relaxed) {
            // Wait for at least one completion
            if let Err(e) = self.ring.submit_and_wait(1) {
                // On non-Linux or signal interrupts, we may want to continue
                // For now, return error
                return Err(ExecutorError::Submit(alloc::format!("{}", e)));
            }

            // Process all available completions
            self.process_completions();
        }

        Ok(())
    }
}

/// Encodes buffer index and timestamp into user data.
#[inline]
fn encode_user_data(buf_index: u32, timestamp: u64) -> u64 {
    // Upper 32 bits: buffer index
    // Lower 32 bits: lower bits of timestamp
    ((buf_index as u64) << 32) | (timestamp & 0xFFFF_FFFF)
}

/// Decodes buffer index and timestamp from user data.
#[inline]
fn decode_user_data(user_data: u64) -> (u32, u64) {
    let buf_index = (user_data >> 32) as u32;
    let timestamp = user_data & 0xFFFF_FFFF;
    (buf_index, timestamp)
}

/// Executor errors.
#[derive(Debug, Clone)]
pub enum ExecutorError {
    /// io_uring setup failed.
    IoUringSetup(alloc::string::String),
    /// Buffer registration failed.
    BufferRegistration(alloc::string::String),
    /// File registration failed.
    FileRegistration(alloc::string::String),
    /// Submission failed.
    Submit(alloc::string::String),
    /// CPU affinity failed.
    Affinity(alloc::string::String),
}

impl core::fmt::Display for ExecutorError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::IoUringSetup(e) => write!(f, "io_uring setup failed: {}", e),
            Self::BufferRegistration(e) => write!(f, "buffer registration failed: {}", e),
            Self::FileRegistration(e) => write!(f, "file registration failed: {}", e),
            Self::Submit(e) => write!(f, "submit failed: {}", e),
            Self::Affinity(e) => write!(f, "CPU affinity failed: {}", e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_data_encoding() {
        let buf_index = 42u32;
        let timestamp = 0x1234_5678_9ABC_DEF0u64;

        let encoded = encode_user_data(buf_index, timestamp);
        let (decoded_idx, decoded_ts) = decode_user_data(encoded);

        assert_eq!(decoded_idx, buf_index);
        assert_eq!(decoded_ts, timestamp & 0xFFFF_FFFF);
    }

    #[test]
    fn test_stats() {
        let stats = ExecutorStats::new();

        stats.record_packet(100, 500);
        stats.record_packet(200, 1000);
        stats.record_packet(150, 750);

        let snapshot = stats.snapshot();
        assert_eq!(snapshot.packets_received, 3);
        assert_eq!(snapshot.bytes_received, 450);
        assert_eq!(snapshot.min_latency_ns, 500);
        assert_eq!(snapshot.max_latency_ns, 1000);
        assert_eq!(snapshot.avg_latency_ns, 750);
    }
}
