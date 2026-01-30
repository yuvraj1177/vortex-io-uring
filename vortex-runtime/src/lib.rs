//! # vortex-runtime
//!
//! Thread-per-core executor for high-performance I/O.
//!
//! This crate provides:
//! - CPU pinning via `sched_setaffinity`
//! - Per-core io_uring instance management
//! - Lock-free SPSC/MPSC queues for packet fan-out
//! - Cache-line aligned data structures
//!
//! ## Execution Model
//!
//! Each I/O thread owns:
//! - One dedicated CPU core (hard pinned)
//! - One io_uring instance
//! - One buffer pool shard
//! - One SPSC queue to downstream consumers
//!
//! This eliminates all cross-core synchronization in the hot path.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

extern crate alloc;

/// CPU affinity and core pinning utilities.
pub mod affinity;
mod executor;
mod queue;

pub use affinity::{pin_to_core, CoreSet, current_cpu, num_cores};
pub use executor::{CoreExecutor, ExecutorConfig, PacketEvent, ExecutorStats};
pub use queue::{SpscQueue, SpscSender, SpscReceiver, MpscQueue, MpscSender, MpscReceiver};

/// Default queue capacity (power of 2 for efficient modulo).
pub const DEFAULT_QUEUE_CAPACITY: usize = 65536;
