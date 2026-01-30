//! Error types for io_uring operations.

use alloc::string::String;
use core::fmt;

/// Result type for io_uring operations.
pub type Result<T> = core::result::Result<T, IoUringError>;

/// Errors that can occur during io_uring operations.
#[derive(Debug, Clone)]
pub enum IoUringError {
    /// The io_uring_setup syscall failed.
    SetupFailed(i32),
    /// Memory mapping of the ring buffers failed.
    MmapFailed(i32),
    /// The io_uring_enter syscall failed.
    EnterFailed(i32),
    /// The io_uring_register syscall failed.
    RegisterFailed(i32),
    /// The submission queue is full.
    SubmissionQueueFull,
    /// Invalid number of entries requested.
    InvalidEntryCount(u32),
    /// Unsupported kernel version for requested feature.
    UnsupportedFeature(&'static str),
    /// Buffer registration failed.
    BufferRegistrationFailed(i32),
    /// File registration failed.
    FileRegistrationFailed(i32),
    /// The CQE indicates an I/O error.
    IoError(i32),
    /// Kernel feature check failed.
    FeatureCheckFailed(String),
}

impl IoUringError {
    /// Creates a new setup error from errno.
    #[inline]
    pub fn from_setup_errno() -> Self {
        Self::SetupFailed(errno())
    }

    /// Creates a new mmap error from errno.
    #[inline]
    pub fn from_mmap_errno() -> Self {
        Self::MmapFailed(errno())
    }

    /// Creates a new enter error from errno.
    #[inline]
    pub fn from_enter_errno() -> Self {
        Self::EnterFailed(errno())
    }

    /// Creates a new register error from errno.
    #[inline]
    pub fn from_register_errno() -> Self {
        Self::RegisterFailed(errno())
    }

    /// Returns the error code if this is an IO error.
    #[inline]
    pub fn io_errno(&self) -> Option<i32> {
        match self {
            Self::IoError(e) => Some(*e),
            _ => None,
        }
    }
}

impl fmt::Display for IoUringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SetupFailed(e) => write!(f, "io_uring_setup failed: errno {}", e),
            Self::MmapFailed(e) => write!(f, "mmap failed: errno {}", e),
            Self::EnterFailed(e) => write!(f, "io_uring_enter failed: errno {}", e),
            Self::RegisterFailed(e) => write!(f, "io_uring_register failed: errno {}", e),
            Self::SubmissionQueueFull => write!(f, "submission queue is full"),
            Self::InvalidEntryCount(n) => write!(f, "invalid entry count: {}", n),
            Self::UnsupportedFeature(feat) => write!(f, "unsupported feature: {}", feat),
            Self::BufferRegistrationFailed(e) => write!(f, "buffer registration failed: errno {}", e),
            Self::FileRegistrationFailed(e) => write!(f, "file registration failed: errno {}", e),
            Self::IoError(e) => write!(f, "I/O error: errno {}", e),
            Self::FeatureCheckFailed(msg) => write!(f, "feature check failed: {}", msg),
        }
    }
}

/// Gets the current errno value.
#[inline]
fn errno() -> i32 {
    // Access errno via the thread-local __errno_location
    unsafe { *libc::__errno_location() }
}

/// Checks the kernel version for io_uring support.
pub fn check_kernel_version() -> Result<KernelVersion> {
    let mut uname: libc::utsname = unsafe { core::mem::zeroed() };
    let ret = unsafe { libc::uname(&mut uname) };

    if ret != 0 {
        return Err(IoUringError::FeatureCheckFailed(
            "uname syscall failed".into(),
        ));
    }

    // Parse the version string (e.g., "5.19.0")
    let release = unsafe {
        core::ffi::CStr::from_ptr(uname.release.as_ptr())
            .to_str()
            .unwrap_or("0.0.0")
    };

    let parts: alloc::vec::Vec<u32> = release
        .split('.')
        .take(3)
        .filter_map(|s| {
            // Handle versions like "5.19.0-generic"
            let numeric: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
            numeric.parse().ok()
        })
        .collect();

    let major = parts.first().copied().unwrap_or(0);
    let minor = parts.get(1).copied().unwrap_or(0);
    let patch = parts.get(2).copied().unwrap_or(0);

    Ok(KernelVersion { major, minor, patch })
}

/// Represents a Linux kernel version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct KernelVersion {
    /// Major version number.
    pub major: u32,
    /// Minor version number.
    pub minor: u32,
    /// Patch version number.
    pub patch: u32,
}

impl KernelVersion {
    /// Minimum kernel version for basic io_uring (5.1).
    pub const MIN_IO_URING: Self = Self { major: 5, minor: 1, patch: 0 };

    /// Minimum kernel version for registered buffers (5.6).
    pub const MIN_REGISTERED_BUFFERS: Self = Self { major: 5, minor: 6, patch: 0 };

    /// Minimum kernel version for RECV_MULTISHOT (5.19).
    pub const MIN_RECV_MULTISHOT: Self = Self { major: 5, minor: 19, patch: 0 };

    /// Minimum kernel version for buffer ring (5.15).
    pub const MIN_BUFFER_RING: Self = Self { major: 5, minor: 15, patch: 0 };

    /// Checks if this version supports basic io_uring.
    #[inline]
    pub fn supports_io_uring(&self) -> bool {
        *self >= Self::MIN_IO_URING
    }

    /// Checks if this version supports registered buffers.
    #[inline]
    pub fn supports_registered_buffers(&self) -> bool {
        *self >= Self::MIN_REGISTERED_BUFFERS
    }

    /// Checks if this version supports RECV_MULTISHOT.
    #[inline]
    pub fn supports_recv_multishot(&self) -> bool {
        *self >= Self::MIN_RECV_MULTISHOT
    }

    /// Checks if this version supports buffer ring.
    #[inline]
    pub fn supports_buffer_ring(&self) -> bool {
        *self >= Self::MIN_BUFFER_RING
    }
}

impl fmt::Display for KernelVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}
