//! # vortex-buffer
//!
//! Zero-copy buffer management for io_uring integration.
//!
//! This crate provides:
//! - Cache-line aligned buffer types to prevent false sharing
//! - Fixed-size buffer pool for io_uring registration
//! - Explicit ownership tracking for kernel/userspace handoff
//! - NUMA-aware memory allocation
//!
//! ## Safety
//!
//! This crate uses `unsafe` extensively for:
//! - Raw pointer manipulation for buffer access
//! - Atomic operations for lock-free ownership tracking
//! - Direct memory allocation via mmap
//!
//! All unsafe blocks are documented with their safety invariants.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

extern crate alloc;

mod aligned;
mod ownership;
mod pool;

#[cfg(target_os = "linux")]
mod numa;

pub use aligned::{AlignedBuffer, CacheLineAligned};
pub use ownership::{BufferOwnership, OwnershipState};
pub use pool::{BufferPool, BufferPoolConfig, BufferRef, BufferSlice};

#[cfg(target_os = "linux")]
pub use numa::{NumaAllocator, NumaNode};

/// Cache line size for x86-64 architecture.
/// Used for alignment to prevent false sharing between cores.
pub const CACHE_LINE_SIZE: usize = 64;

/// Default buffer size optimized for jumbo frames (9KB) with alignment padding.
pub const DEFAULT_BUFFER_SIZE: usize = 9216;

/// Default number of buffers in the pool.
/// Chosen to fit in L3 cache while providing sufficient ring depth.
pub const DEFAULT_POOL_CAPACITY: usize = 4096;
