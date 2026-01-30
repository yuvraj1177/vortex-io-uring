//! # vortex-core
//!
//! Raw io_uring engine implementation for zero-copy I/O.
//!
//! This crate provides direct access to Linux io_uring without abstraction
//! libraries, giving full control over syscall batching and memory barriers.
//!
//! ## Why No liburing?
//!
//! 1. **Explicit Control**: We make all batching and submission decisions
//! 2. **No Hidden Allocations**: liburing internally allocates in some cases
//! 3. **Memory Barriers**: We choose memory ordering based on our use case
//! 4. **Smaller Binary**: Direct syscalls avoid library overhead
//!
//! ## Platform Support
//!
//! This crate only works on Linux with kernel 5.1+. On other platforms,
//! stub types are provided for compilation but will panic at runtime.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

extern crate alloc;

#[cfg(target_os = "linux")]
mod error;
#[cfg(target_os = "linux")]
mod ops;
#[cfg(target_os = "linux")]
mod params;
#[cfg(target_os = "linux")]
mod ring;
#[cfg(target_os = "linux")]
mod syscall;

#[cfg(target_os = "linux")]
pub use error::{IoUringError, Result};
#[cfg(target_os = "linux")]
pub use ops::{Opcode, SqeFlags, CqeFlags};
#[cfg(target_os = "linux")]
pub use params::{IoUringParams, SetupFlags, FeatureFlags};
#[cfg(target_os = "linux")]
pub use ring::{IoUring, SubmissionQueue, CompletionQueue, Sqe, Cqe};
#[cfg(target_os = "linux")]
pub use syscall::RegisterOp;

// Stub types for non-Linux platforms
#[cfg(not(target_os = "linux"))]
mod stubs;
#[cfg(not(target_os = "linux"))]
pub use stubs::*;

/// Check kernel version for io_uring support.
#[cfg(target_os = "linux")]
pub use error::check_kernel_version;

/// Stub check_kernel_version for non-Linux.
#[cfg(not(target_os = "linux"))]
pub fn check_kernel_version() -> core::result::Result<KernelVersion, alloc::string::String> {
    Err(alloc::string::String::from("io_uring requires Linux"))
}

/// Kernel version info.
#[cfg(not(target_os = "linux"))]
#[derive(Debug, Clone)]
pub struct KernelVersion {
    /// Major version.
    pub major: u32,
    /// Minor version.
    pub minor: u32,
}

#[cfg(not(target_os = "linux"))]
impl KernelVersion {
    /// Check if io_uring is supported.
    pub fn supports_io_uring(&self) -> bool { false }
    /// Check if registered buffers are supported.
    pub fn supports_registered_buffers(&self) -> bool { false }
    /// Check if RECV_MULTISHOT is supported.
    pub fn supports_recv_multishot(&self) -> bool { false }
    /// Check if buffer ring is supported.
    pub fn supports_buffer_ring(&self) -> bool { false }
}

#[cfg(not(target_os = "linux"))]
impl core::fmt::Display for KernelVersion {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{} (not Linux)", self.major, self.minor)
    }
}

/// Minimum required io_uring setup entries.
pub const MIN_RING_ENTRIES: u32 = 16;

/// Maximum io_uring setup entries.
pub const MAX_RING_ENTRIES: u32 = 32768;

/// Default number of SQ entries.
pub const DEFAULT_SQ_ENTRIES: u32 = 4096;

/// Default number of CQ entries (2x SQ for multishot).
pub const DEFAULT_CQ_ENTRIES: u32 = 8192;

