//! Stub types for non-Linux platforms.
//!
//! These types allow the crate to compile on non-Linux systems
//! but will panic if actually used.

use alloc::string::String;
use alloc::vec::Vec;

/// Stub IoUringError.
#[derive(Debug, Clone)]
pub enum IoUringError {
    /// Platform not supported.
    NotSupported,
}

impl core::fmt::Display for IoUringError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "io_uring is only supported on Linux")
    }
}

/// Result type alias.
pub type Result<T> = core::result::Result<T, IoUringError>;

/// Stub opcode.
#[derive(Debug, Clone, Copy)]
pub struct Opcode(u8);

/// Stub SQE flags.
#[derive(Debug, Clone, Copy, Default)]
pub struct SqeFlags(u32);

/// Stub CQE flags.
#[derive(Debug, Clone, Copy, Default)]
pub struct CqeFlags(u32);

/// Stub setup flags.
#[derive(Debug, Clone, Copy, Default)]
pub struct SetupFlags(u32);

/// Stub feature flags.
#[derive(Debug, Clone, Copy, Default)]
pub struct FeatureFlags(u32);

/// Stub register op.
#[derive(Debug, Clone, Copy)]
pub struct RegisterOp(u32);

/// Stub IoUringParams.
#[derive(Debug, Clone, Default)]
pub struct IoUringParams {
    /// SQ entries.
    pub sq_entries: u32,
    /// CQ entries.
    pub cq_entries: u32,
}

impl IoUringParams {
    /// Default high performance config.
    pub fn default_high_perf() -> Self {
        Self::default()
    }
}

/// Stub SQE.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Sqe {
    _data: [u8; 64],
}

impl Default for Sqe {
    fn default() -> Self {
        Self { _data: [0u8; 64] }
    }
}

impl Sqe {
    /// Prepare recv operation.
    pub fn prep_recv(&mut self, _fd: i32, _buf: *mut u8, _len: u32, _flags: u32) {}
    /// Set user data.
    pub fn set_user_data(&mut self, _data: u64) {}
}

/// Stub CQE.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Cqe {
    /// User data.
    pub user_data: u64,
    res: i32,
    flags: u32,
}

impl Cqe {
    /// Check if error.
    pub fn is_error(&self) -> bool { false }
    /// Get result.
    pub fn result(&self) -> i32 { self.res }
}

/// Stub SubmissionQueue.
pub struct SubmissionQueue;

impl SubmissionQueue {
    /// Get capacity.
    pub fn capacity(&self) -> u32 { 0 }
    /// Get SQE.
    pub fn get_sqe(&mut self) -> Option<&mut Sqe> { None }
}

/// Stub CompletionQueue.
pub struct CompletionQueue;

impl CompletionQueue {
    /// Pop CQE.
    pub fn pop(&mut self) -> Option<Cqe> { None }
    /// Sync.
    pub fn sync(&mut self) {}
}

/// Stub IoUring.
pub struct IoUring;

impl IoUring {
    /// Create with params.
    pub fn with_params(_entries: u32, _params: IoUringParams) -> Result<Self> {
        Err(IoUringError::NotSupported)
    }

    /// Get SQ.
    pub fn sq(&self) -> &SubmissionQueue {
        panic!("io_uring not supported on this platform")
    }

    /// Get mutable SQ.
    pub fn sq_mut(&mut self) -> &mut SubmissionQueue {
        panic!("io_uring not supported on this platform")
    }

    /// Get mutable CQ.
    pub fn cq_mut(&mut self) -> &mut CompletionQueue {
        panic!("io_uring not supported on this platform")
    }

    /// Submit.
    pub fn submit(&self) -> Result<usize> {
        Err(IoUringError::NotSupported)
    }

    /// Submit and wait.
    pub fn submit_and_wait(&self, _min_complete: u32) -> Result<usize> {
        Err(IoUringError::NotSupported)
    }

    /// Register buffers.
    pub fn register_buffers(&self, _iovecs: &[libc::iovec]) -> Result<()> {
        Err(IoUringError::NotSupported)
    }

    /// Register files.
    pub fn register_files(&self, _fds: &[i32]) -> Result<()> {
        Err(IoUringError::NotSupported)
    }
}
