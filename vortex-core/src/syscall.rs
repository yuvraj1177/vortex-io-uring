//! Raw io_uring syscall wrappers.
//!
//! These functions provide direct access to the io_uring syscalls without
//! any abstraction. All functions are unsafe as they involve kernel interaction.

use core::ffi::c_void;

/// Syscall numbers for io_uring operations.
/// These are architecture-specific (x86-64 shown here).
pub mod nr {
    /// io_uring_setup syscall number.
    pub const IO_URING_SETUP: libc::c_long = 425;
    /// io_uring_enter syscall number.
    pub const IO_URING_ENTER: libc::c_long = 426;
    /// io_uring_register syscall number.
    pub const IO_URING_REGISTER: libc::c_long = 427;
}

/// Enter flags for io_uring_enter.
pub mod enter_flags {
    /// Retrieve completions from the CQ.
    pub const IORING_ENTER_GETEVENTS: u32 = 1 << 0;
    /// Submit SQEs from the SQ.
    pub const IORING_ENTER_SQ_WAKEUP: u32 = 1 << 1;
    /// Use extended arg for timeout.
    pub const IORING_ENTER_EXT_ARG: u32 = 1 << 2;
    /// Register ring file descriptors.
    pub const IORING_ENTER_REGISTERED_RING: u32 = 1 << 3;
}

/// Registration operation codes.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterOp {
    /// Register buffers with IORING_REGISTER_BUFFERS.
    RegisterBuffers = 0,
    /// Unregister buffers.
    UnregisterBuffers = 1,
    /// Register files.
    RegisterFiles = 2,
    /// Unregister files.
    UnregisterFiles = 3,
    /// Register eventfd.
    RegisterEventfd = 4,
    /// Unregister eventfd.
    UnregisterEventfd = 5,
    /// Register files update.
    RegisterFilesUpdate = 6,
    /// Register eventfd async.
    RegisterEventfdAsync = 7,
    /// Probe io_uring features.
    RegisterProbe = 8,
    /// Register personality.
    RegisterPersonality = 9,
    /// Unregister personality.
    UnregisterPersonality = 10,
    /// Register restrictions.
    RegisterRestrictions = 11,
    /// Enable rings.
    RegisterEnableRings = 12,
    /// Register buffer ring (5.15+).
    RegisterBufferRing = 22,
    /// Unregister buffer ring.
    UnregisterBufferRing = 23,
}

/// Performs the io_uring_setup syscall.
///
/// # Arguments
///
/// * `entries` - Number of submission queue entries
/// * `params` - Pointer to io_uring_params structure
///
/// # Returns
///
/// On success, returns the io_uring file descriptor.
/// On failure, returns -1 and sets errno.
///
/// # Safety
///
/// * `params` must point to a valid, writable `io_uring_params` structure
/// * The kernel will modify `params` to return ring offsets
#[inline]
pub unsafe fn io_uring_setup(entries: u32, params: *mut super::params::RawIoUringParams) -> i32 {
    unsafe {
        libc::syscall(nr::IO_URING_SETUP, entries, params) as i32
    }
}

/// Performs the io_uring_enter syscall.
///
/// # Arguments
///
/// * `fd` - io_uring file descriptor from io_uring_setup
/// * `to_submit` - Number of SQEs to submit
/// * `min_complete` - Minimum completions to wait for (0 for non-blocking)
/// * `flags` - Enter flags (GETEVENTS, SQ_WAKEUP, etc.)
/// * `sig` - Signal mask (usually null)
///
/// # Returns
///
/// On success, returns number of SQEs submitted.
/// On failure, returns -1 and sets errno.
///
/// # Safety
///
/// * `fd` must be a valid io_uring file descriptor
/// * The ring's SQ and CQ must be properly mapped
/// * Memory barriers must be used appropriately before/after this call
#[inline]
pub unsafe fn io_uring_enter(
    fd: i32,
    to_submit: u32,
    min_complete: u32,
    flags: u32,
    sig: *const libc::sigset_t,
) -> i32 {
    unsafe {
        libc::syscall(
            nr::IO_URING_ENTER,
            fd,
            to_submit,
            min_complete,
            flags,
            sig,
            core::mem::size_of::<libc::sigset_t>(),
        ) as i32
    }
}

/// Performs the io_uring_register syscall.
///
/// # Arguments
///
/// * `fd` - io_uring file descriptor
/// * `opcode` - Registration operation
/// * `arg` - Operation-specific argument pointer
/// * `nr_args` - Number of entries in arg array
///
/// # Returns
///
/// On success, returns 0 or positive value depending on operation.
/// On failure, returns -1 and sets errno.
///
/// # Safety
///
/// * `fd` must be a valid io_uring file descriptor
/// * `arg` must point to valid memory for the specified operation
/// * `nr_args` must match the actual array size
#[inline]
pub unsafe fn io_uring_register(
    fd: i32,
    opcode: RegisterOp,
    arg: *const c_void,
    nr_args: u32,
) -> i32 {
    unsafe {
        libc::syscall(nr::IO_URING_REGISTER, fd, opcode as u32, arg, nr_args) as i32
    }
}

/// Memory barrier for synchronizing with io_uring.
///
/// Uses atomic_thread_fence with SeqCst ordering to ensure visibility
/// of SQ/CQ updates across cores.
#[inline]
pub fn io_uring_smp_mb() {
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
}

/// Store barrier for writing to SQ before io_uring_enter.
#[inline]
pub fn io_uring_smp_store_release() {
    core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
}

/// Load barrier for reading from CQ after io_uring_enter.
#[inline]
pub fn io_uring_smp_load_acquire() {
    core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_syscall_numbers() {
        // Verify syscall numbers are correct for x86-64
        assert_eq!(nr::IO_URING_SETUP, 425);
        assert_eq!(nr::IO_URING_ENTER, 426);
        assert_eq!(nr::IO_URING_REGISTER, 427);
    }

    #[test]
    fn test_register_op_values() {
        assert_eq!(RegisterOp::RegisterBuffers as u32, 0);
        assert_eq!(RegisterOp::RegisterFiles as u32, 2);
        assert_eq!(RegisterOp::RegisterBufferRing as u32, 22);
    }
}
