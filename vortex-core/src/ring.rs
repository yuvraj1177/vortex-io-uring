//! io_uring ring buffer management.
//!
//! This module implements the core io_uring data structures:
//! - Memory-mapped submission queue (SQ)
//! - Memory-mapped completion queue (CQ)
//! - SQE and CQE entry structures
//!
//! # Memory Layout
//!
//! The io_uring interface uses memory-mapped ring buffers shared between
//! userspace and kernel:
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────────┐
//! │                    SQ Ring (mmap region 1)                       │
//! ├─────────────────────────────────────────────────────────────────┤
//! │  head (atomic u32)  │  Producer index (kernel writes)           │
//! │  tail (atomic u32)  │  Consumer index (userspace writes)        │
//! │  ring_mask          │  Entries - 1 for index wrapping           │
//! │  ring_entries       │  Number of entries                        │
//! │  flags              │  Ring state flags                         │
//! │  array[]            │  Indices into SQE array                   │
//! └─────────────────────────────────────────────────────────────────┘
//!
//! ┌─────────────────────────────────────────────────────────────────┐
//! │                    SQE Array (mmap region 2)                     │
//! ├─────────────────────────────────────────────────────────────────┤
//! │  sqe[0]  │  Submission queue entry 0                            │
//! │  sqe[1]  │  Submission queue entry 1                            │
//! │  ...     │                                                       │
//! │  sqe[n]  │  Submission queue entry n                            │
//! └─────────────────────────────────────────────────────────────────┘
//!
//! ┌─────────────────────────────────────────────────────────────────┐
//! │                    CQ Ring (mmap region 3)                       │
//! ├─────────────────────────────────────────────────────────────────┤
//! │  head (atomic u32)  │  Consumer index (userspace writes)        │
//! │  tail (atomic u32)  │  Producer index (kernel writes)           │
//! │  ring_mask          │  Entries - 1 for index wrapping           │
//! │  cqes[]             │  Inline completion entries                │
//! └─────────────────────────────────────────────────────────────────┘
//! ```

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::error::{IoUringError, Result};
use crate::ops::{CqeFlags, Opcode, SqeFlags};
use crate::params::{IoUringParams, RawIoUringParams};
use crate::syscall::{self, RegisterOp, enter_flags};

/// Mmap offset constants for io_uring.
mod mmap_offsets {
    /// Offset for SQ ring mmap.
    pub const IORING_OFF_SQ_RING: i64 = 0;
    /// Offset for CQ ring mmap.
    pub const IORING_OFF_CQ_RING: i64 = 0x8000000;
    /// Offset for SQE array mmap.
    pub const IORING_OFF_SQES: i64 = 0x10000000;
}

/// Raw SQE (Submission Queue Entry) structure.
///
/// This structure matches the kernel ABI exactly.
/// Size: 64 bytes (one cache line).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Sqe {
    /// Operation code.
    pub opcode: u8,
    /// SQE flags.
    pub flags: u8,
    /// IO priority.
    pub ioprio: u16,
    /// File descriptor.
    pub fd: i32,
    /// Offset (union with addr2 for some ops).
    pub off: u64,
    /// Pointer to buffer or address.
    pub addr: u64,
    /// Length of data.
    pub len: u32,
    /// Op-specific flags.
    pub op_flags: u32,
    /// User data returned in CQE.
    pub user_data: u64,
    /// Buffer group or index.
    pub buf_index: u16,
    /// Personality.
    pub personality: u16,
    /// Splice fd (union with file_index for some ops).
    pub splice_fd_in: i32,
    /// Address 3 (extended).
    pub addr3: u64,
    /// Padding.
    pub __pad2: [u64; 1],
}

impl Sqe {
    /// Creates a new zeroed SQE.
    #[inline]
    pub const fn new() -> Self {
        Self {
            opcode: 0,
            flags: 0,
            ioprio: 0,
            fd: -1,
            off: 0,
            addr: 0,
            len: 0,
            op_flags: 0,
            user_data: 0,
            buf_index: 0,
            personality: 0,
            splice_fd_in: 0,
            addr3: 0,
            __pad2: [0; 1],
        }
    }

    /// Sets the opcode.
    #[inline]
    pub fn set_opcode(&mut self, opcode: Opcode) -> &mut Self {
        self.opcode = opcode as u8;
        self
    }

    /// Sets SQE flags.
    #[inline]
    pub fn set_flags(&mut self, flags: SqeFlags) -> &mut Self {
        self.flags = flags.bits();
        self
    }

    /// Sets the file descriptor.
    #[inline]
    pub fn set_fd(&mut self, fd: i32) -> &mut Self {
        self.fd = fd;
        self
    }

    /// Sets the user data for identification in CQE.
    #[inline]
    pub fn set_user_data(&mut self, data: u64) -> &mut Self {
        self.user_data = data;
        self
    }

    /// Sets the buffer address.
    #[inline]
    pub fn set_addr(&mut self, addr: *const u8) -> &mut Self {
        self.addr = addr as u64;
        self
    }

    /// Sets the length.
    #[inline]
    pub fn set_len(&mut self, len: u32) -> &mut Self {
        self.len = len;
        self
    }

    /// Sets the buffer index for registered buffers.
    #[inline]
    pub fn set_buf_index(&mut self, index: u16) -> &mut Self {
        self.buf_index = index;
        self
    }

    /// Prepares a NOP operation.
    pub fn prep_nop(&mut self) -> &mut Self {
        *self = Self::new();
        self.set_opcode(Opcode::Nop)
    }

    /// Prepares a RECV operation.
    pub fn prep_recv(&mut self, fd: i32, buf: *mut u8, len: u32, flags: i32) -> &mut Self {
        *self = Self::new();
        self.set_opcode(Opcode::Recv)
            .set_fd(fd)
            .set_addr(buf as *const u8)
            .set_len(len);
        self.op_flags = flags as u32;
        self
    }

    /// Prepares a RECV with buffer selection (picks from registered buffer ring).
    pub fn prep_recv_multishot(&mut self, fd: i32, buf_group: u16) -> &mut Self {
        *self = Self::new();
        self.set_opcode(Opcode::Recv);
        self.fd = fd;
        self.len = 0; // Length comes from buffer ring
        self.buf_index = buf_group;
        // Set multishot flag in ioprio field (IORING_RECV_MULTISHOT)
        self.ioprio = 1 << 1; // IORING_RECV_MULTISHOT
        // Mark that we're using buffer select
        self.flags = SqeFlags::BUFFER_SELECT.bits();
        self
    }

    /// Prepares a READ_FIXED operation using a registered buffer.
    pub fn prep_read_fixed(
        &mut self,
        fd: i32,
        buf_index: u16,
        len: u32,
        offset: u64,
    ) -> &mut Self {
        *self = Self::new();
        self.set_opcode(Opcode::ReadFixed)
            .set_fd(fd)
            .set_len(len)
            .set_buf_index(buf_index);
        self.off = offset;
        self
    }

    /// Prepares a SEND operation.
    pub fn prep_send(&mut self, fd: i32, buf: *const u8, len: u32, flags: i32) -> &mut Self {
        *self = Self::new();
        self.set_opcode(Opcode::Send)
            .set_fd(fd)
            .set_addr(buf)
            .set_len(len);
        self.op_flags = flags as u32;
        self
    }
}

const _: () = assert!(core::mem::size_of::<Sqe>() == 64);

/// Raw CQE (Completion Queue Entry) structure.
///
/// Size: 16 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Cqe {
    /// User data from the corresponding SQE.
    pub user_data: u64,
    /// Result of the operation (negative for error).
    pub res: i32,
    /// CQE flags.
    pub flags: u32,
}

impl Cqe {
    /// Returns the user data.
    #[inline]
    pub const fn user_data(&self) -> u64 {
        self.user_data
    }

    /// Returns the result (bytes transferred or negative errno).
    #[inline]
    pub const fn result(&self) -> i32 {
        self.res
    }

    /// Returns the CQE flags.
    #[inline]
    pub fn flags(&self) -> CqeFlags {
        CqeFlags::from_bits(self.flags)
    }

    /// Returns true if this is an error.
    #[inline]
    pub const fn is_error(&self) -> bool {
        self.res < 0
    }

    /// Returns the error code if this is an error.
    #[inline]
    pub const fn error(&self) -> Option<i32> {
        if self.res < 0 {
            Some(-self.res)
        } else {
            None
        }
    }

    /// Returns true if more completions are coming (multishot).
    #[inline]
    pub fn has_more(&self) -> bool {
        self.flags().has_more()
    }

    /// Returns the buffer ID if one was selected.
    #[inline]
    pub fn buffer_id(&self) -> Option<u16> {
        self.flags().buffer_id()
    }
}

const _: () = assert!(core::mem::size_of::<Cqe>() == 16);

/// Submission Queue wrapper.
///
/// Provides safe access to the memory-mapped SQ ring.
pub struct SubmissionQueue {
    /// Pointer to head (kernel updates this).
    head: *const AtomicU32,
    /// Pointer to tail (we update this).
    tail: *mut AtomicU32,
    /// Ring mask for index wrapping.
    ring_mask: u32,
    /// Number of entries.
    ring_entries: u32,
    /// Pointer to the index array.
    array: *mut u32,
    /// Pointer to the SQE array.
    sqes: *mut Sqe,
    /// Cached tail for batching.
    cached_tail: u32,
}

impl SubmissionQueue {
    /// Returns the number of entries in the SQ.
    #[inline]
    pub fn capacity(&self) -> u32 {
        self.ring_entries
    }

    /// Returns the number of pending entries.
    #[inline]
    pub fn pending(&self) -> u32 {
        self.cached_tail.wrapping_sub(self.head())
    }

    /// Returns true if the SQ is full.
    #[inline]
    pub fn is_full(&self) -> bool {
        self.pending() >= self.ring_entries
    }

    /// Returns the current head (kernel position).
    #[inline]
    fn head(&self) -> u32 {
        // SAFETY: Head pointer is valid and kernel-owned
        unsafe { (*self.head).load(Ordering::Acquire) }
    }

    /// Gets the next available SQE for submission.
    ///
    /// Returns `None` if the queue is full.
    pub fn get_sqe(&mut self) -> Option<&mut Sqe> {
        if self.is_full() {
            return None;
        }

        let idx = self.cached_tail & self.ring_mask;
        self.cached_tail = self.cached_tail.wrapping_add(1);

        // SAFETY: Index is masked, so within bounds
        let sqe = unsafe { &mut *self.sqes.add(idx as usize) };

        // Zero the SQE
        *sqe = Sqe::new();

        Some(sqe)
    }

    /// Syncs the tail to make pending SQEs visible to the kernel.
    ///
    /// Call this before io_uring_enter.
    pub fn sync(&mut self) {
        // Store-release to ensure SQE writes are visible
        // SAFETY: Tail pointer is valid and we own it
        unsafe {
            (*self.tail).store(self.cached_tail, Ordering::Release);
        }

        // Also update the index array
        let head = self.head();
        for i in head..self.cached_tail {
            let idx = i & self.ring_mask;
            // SAFETY: Index is masked, within bounds
            unsafe {
                *self.array.add(idx as usize) = idx;
            }
        }
    }
}

// SAFETY: SubmissionQueue is only accessed by the ring owner thread.
// Thread-per-core model ensures single writer.
unsafe impl Send for SubmissionQueue {}

/// Completion Queue wrapper.
///
/// Provides safe access to the memory-mapped CQ ring.
pub struct CompletionQueue {
    /// Pointer to head (we update this).
    head: *mut AtomicU32,
    /// Pointer to tail (kernel updates this).
    tail: *const AtomicU32,
    /// Ring mask for index wrapping.
    ring_mask: u32,
    /// Number of entries.
    ring_entries: u32,
    /// Pointer to CQE array.
    cqes: *const Cqe,
    /// Cached head for batching.
    cached_head: u32,
}

impl CompletionQueue {
    /// Returns the number of entries in the CQ.
    #[inline]
    pub fn capacity(&self) -> u32 {
        self.ring_entries
    }

    /// Returns the number of available completions.
    #[inline]
    pub fn ready(&self) -> u32 {
        self.tail().wrapping_sub(self.cached_head)
    }

    /// Returns true if there are completions available.
    #[inline]
    pub fn has_completions(&self) -> bool {
        self.ready() > 0
    }

    /// Returns the current tail (kernel position).
    #[inline]
    fn tail(&self) -> u32 {
        // SAFETY: Tail pointer is valid and kernel-owned
        unsafe { (*self.tail).load(Ordering::Acquire) }
    }

    /// Peeks at the next completion without consuming it.
    pub fn peek(&self) -> Option<&Cqe> {
        if !self.has_completions() {
            return None;
        }

        let idx = self.cached_head & self.ring_mask;
        // SAFETY: Index is masked, within bounds
        Some(unsafe { &*self.cqes.add(idx as usize) })
    }

    /// Consumes the next completion.
    pub fn pop(&mut self) -> Option<Cqe> {
        if !self.has_completions() {
            return None;
        }

        let idx = self.cached_head & self.ring_mask;
        // SAFETY: Index is masked, within bounds
        let cqe = unsafe { *self.cqes.add(idx as usize) };

        self.cached_head = self.cached_head.wrapping_add(1);
        Some(cqe)
    }

    /// Syncs the head to acknowledge consumed completions to the kernel.
    ///
    /// Call this after processing completions.
    pub fn sync(&mut self) {
        // Store-release to ensure our reads are complete
        // SAFETY: Head pointer is valid and we own it
        unsafe {
            (*self.head).store(self.cached_head, Ordering::Release);
        }
    }

    /// Iterates over all available completions.
    pub fn drain(&mut self) -> impl Iterator<Item = Cqe> + '_ {
        core::iter::from_fn(move || self.pop())
    }
}

// SAFETY: CompletionQueue is only accessed by the ring owner thread.
unsafe impl Send for CompletionQueue {}

/// Main io_uring instance.
///
/// This owns the file descriptor and memory mappings for the ring.
pub struct IoUring {
    /// io_uring file descriptor.
    fd: i32,
    /// Submission queue.
    sq: SubmissionQueue,
    /// Completion queue.
    cq: CompletionQueue,
    /// Parameters used to create this ring.
    params: IoUringParams,
    /// Mapped memory regions for cleanup.
    mappings: RingMappings,
}

/// Tracked memory mappings for cleanup.
struct RingMappings {
    sq_ring_ptr: *mut u8,
    sq_ring_size: usize,
    cq_ring_ptr: *mut u8,
    cq_ring_size: usize,
    sqes_ptr: *mut u8,
    sqes_size: usize,
}

impl IoUring {
    /// Creates a new io_uring instance with default parameters.
    pub fn new(entries: u32) -> Result<Self> {
        Self::with_params(entries, IoUringParams::default())
    }

    /// Creates a new io_uring instance with custom parameters.
    pub fn with_params(entries: u32, params: IoUringParams) -> Result<Self> {
        if entries < crate::MIN_RING_ENTRIES || entries > crate::MAX_RING_ENTRIES {
            return Err(IoUringError::InvalidEntryCount(entries));
        }

        // Round up to power of 2
        let entries = entries.next_power_of_two();

        let mut raw_params = params.to_raw();
        raw_params.sq_entries = entries;

        // SAFETY: raw_params is properly initialized
        let fd = unsafe { syscall::io_uring_setup(entries, &mut raw_params) };

        if fd < 0 {
            return Err(IoUringError::from_setup_errno());
        }

        // Map the rings
        let mappings = Self::map_rings(fd, &raw_params)?;

        // Build the SQ
        let sq = unsafe { Self::build_sq(&mappings, &raw_params) };

        // Build the CQ
        let cq = unsafe { Self::build_cq(&mappings, &raw_params) };

        Ok(Self {
            fd,
            sq,
            cq,
            params,
            mappings,
        })
    }

    /// Maps the ring memory regions.
    fn map_rings(fd: i32, params: &RawIoUringParams) -> Result<RingMappings> {
        // Calculate sizes
        let sq_ring_size = params.sq_off.array as usize
            + params.sq_entries as usize * core::mem::size_of::<u32>();
        let cq_ring_size = params.cq_off.cqes as usize
            + params.cq_entries as usize * core::mem::size_of::<Cqe>();
        let sqes_size = params.sq_entries as usize * core::mem::size_of::<Sqe>();

        // Map SQ ring
        let sq_ring_ptr = unsafe {
            libc::mmap(
                core::ptr::null_mut(),
                sq_ring_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                fd,
                mmap_offsets::IORING_OFF_SQ_RING,
            )
        };

        if sq_ring_ptr == libc::MAP_FAILED {
            return Err(IoUringError::from_mmap_errno());
        }

        // Map CQ ring
        let cq_ring_ptr = unsafe {
            libc::mmap(
                core::ptr::null_mut(),
                cq_ring_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                fd,
                mmap_offsets::IORING_OFF_CQ_RING,
            )
        };

        if cq_ring_ptr == libc::MAP_FAILED {
            unsafe { libc::munmap(sq_ring_ptr, sq_ring_size) };
            return Err(IoUringError::from_mmap_errno());
        }

        // Map SQEs
        let sqes_ptr = unsafe {
            libc::mmap(
                core::ptr::null_mut(),
                sqes_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                fd,
                mmap_offsets::IORING_OFF_SQES,
            )
        };

        if sqes_ptr == libc::MAP_FAILED {
            unsafe {
                libc::munmap(sq_ring_ptr, sq_ring_size);
                libc::munmap(cq_ring_ptr, cq_ring_size);
            }
            return Err(IoUringError::from_mmap_errno());
        }

        Ok(RingMappings {
            sq_ring_ptr: sq_ring_ptr as *mut u8,
            sq_ring_size,
            cq_ring_ptr: cq_ring_ptr as *mut u8,
            cq_ring_size,
            sqes_ptr: sqes_ptr as *mut u8,
            sqes_size,
        })
    }

    /// Builds the SQ wrapper from mapped memory.
    unsafe fn build_sq(mappings: &RingMappings, params: &RawIoUringParams) -> SubmissionQueue {
        let base = mappings.sq_ring_ptr;

        SubmissionQueue {
            head: base.add(params.sq_off.head as usize) as *const AtomicU32,
            tail: base.add(params.sq_off.tail as usize) as *mut AtomicU32,
            ring_mask: unsafe { *(base.add(params.sq_off.ring_mask as usize) as *const u32) },
            ring_entries: unsafe {
                *(base.add(params.sq_off.ring_entries as usize) as *const u32)
            },
            array: base.add(params.sq_off.array as usize) as *mut u32,
            sqes: mappings.sqes_ptr as *mut Sqe,
            cached_tail: 0,
        }
    }

    /// Builds the CQ wrapper from mapped memory.
    unsafe fn build_cq(mappings: &RingMappings, params: &RawIoUringParams) -> CompletionQueue {
        let base = mappings.cq_ring_ptr;

        CompletionQueue {
            head: base.add(params.cq_off.head as usize) as *mut AtomicU32,
            tail: base.add(params.cq_off.tail as usize) as *const AtomicU32,
            ring_mask: unsafe { *(base.add(params.cq_off.ring_mask as usize) as *const u32) },
            ring_entries: unsafe {
                *(base.add(params.cq_off.ring_entries as usize) as *const u32)
            },
            cqes: base.add(params.cq_off.cqes as usize) as *const Cqe,
            cached_head: 0,
        }
    }

    /// Returns the io_uring file descriptor.
    #[inline]
    pub fn fd(&self) -> i32 {
        self.fd
    }

    /// Returns a reference to the submission queue.
    #[inline]
    pub fn sq(&self) -> &SubmissionQueue {
        &self.sq
    }

    /// Returns a mutable reference to the submission queue.
    #[inline]
    pub fn sq_mut(&mut self) -> &mut SubmissionQueue {
        &mut self.sq
    }

    /// Returns a reference to the completion queue.
    #[inline]
    pub fn cq(&self) -> &CompletionQueue {
        &self.cq
    }

    /// Returns a mutable reference to the completion queue.
    #[inline]
    pub fn cq_mut(&mut self) -> &mut CompletionQueue {
        &mut self.cq
    }

    /// Submits pending SQEs to the kernel.
    ///
    /// Returns the number of SQEs submitted.
    pub fn submit(&mut self) -> Result<u32> {
        let pending = self.sq.pending();
        if pending == 0 {
            return Ok(0);
        }

        self.sq.sync();

        // SAFETY: Ring is properly initialized
        let ret = unsafe {
            syscall::io_uring_enter(self.fd, pending, 0, 0, core::ptr::null())
        };

        if ret < 0 {
            return Err(IoUringError::from_enter_errno());
        }

        Ok(ret as u32)
    }

    /// Submits and waits for at least `min_complete` completions.
    pub fn submit_and_wait(&mut self, min_complete: u32) -> Result<u32> {
        let pending = self.sq.pending();
        self.sq.sync();

        // SAFETY: Ring is properly initialized
        let ret = unsafe {
            syscall::io_uring_enter(
                self.fd,
                pending,
                min_complete,
                enter_flags::IORING_ENTER_GETEVENTS,
                core::ptr::null(),
            )
        };

        if ret < 0 {
            return Err(IoUringError::from_enter_errno());
        }

        Ok(ret as u32)
    }

    /// Registers buffers with io_uring.
    ///
    /// After registration, operations can use buffer indices instead of
    /// pointers, enabling true zero-copy I/O.
    pub fn register_buffers(&self, iovecs: &[libc::iovec]) -> Result<()> {
        // SAFETY: iovecs is a valid slice
        let ret = unsafe {
            syscall::io_uring_register(
                self.fd,
                RegisterOp::RegisterBuffers,
                iovecs.as_ptr() as *const core::ffi::c_void,
                iovecs.len() as u32,
            )
        };

        if ret < 0 {
            return Err(IoUringError::BufferRegistrationFailed(-ret));
        }

        Ok(())
    }

    /// Unregisters previously registered buffers.
    pub fn unregister_buffers(&self) -> Result<()> {
        let ret = unsafe {
            syscall::io_uring_register(
                self.fd,
                RegisterOp::UnregisterBuffers,
                core::ptr::null(),
                0,
            )
        };

        if ret < 0 {
            return Err(IoUringError::RegisterFailed(-ret));
        }

        Ok(())
    }

    /// Registers files with io_uring.
    ///
    /// After registration, operations can use file indices instead of
    /// file descriptors, avoiding fd table lookups.
    pub fn register_files(&self, fds: &[i32]) -> Result<()> {
        let ret = unsafe {
            syscall::io_uring_register(
                self.fd,
                RegisterOp::RegisterFiles,
                fds.as_ptr() as *const core::ffi::c_void,
                fds.len() as u32,
            )
        };

        if ret < 0 {
            return Err(IoUringError::FileRegistrationFailed(-ret));
        }

        Ok(())
    }

    /// Unregisters previously registered files.
    pub fn unregister_files(&self) -> Result<()> {
        let ret = unsafe {
            syscall::io_uring_register(
                self.fd,
                RegisterOp::UnregisterFiles,
                core::ptr::null(),
                0,
            )
        };

        if ret < 0 {
            return Err(IoUringError::RegisterFailed(-ret));
        }

        Ok(())
    }
}

impl Drop for IoUring {
    fn drop(&mut self) {
        // Unmap all memory regions
        unsafe {
            libc::munmap(
                self.mappings.sq_ring_ptr as *mut libc::c_void,
                self.mappings.sq_ring_size,
            );
            libc::munmap(
                self.mappings.cq_ring_ptr as *mut libc::c_void,
                self.mappings.cq_ring_size,
            );
            libc::munmap(
                self.mappings.sqes_ptr as *mut libc::c_void,
                self.mappings.sqes_size,
            );
            libc::close(self.fd);
        }
    }
}

// SAFETY: IoUring is designed for single-threaded (thread-per-core) use.
// The owner is responsible for thread safety.
unsafe impl Send for IoUring {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sqe_size() {
        assert_eq!(core::mem::size_of::<Sqe>(), 64);
    }

    #[test]
    fn test_cqe_size() {
        assert_eq!(core::mem::size_of::<Cqe>(), 16);
    }

    #[test]
    fn test_sqe_prep() {
        let mut sqe = Sqe::new();
        sqe.prep_nop().set_user_data(42);

        assert_eq!(sqe.opcode, Opcode::Nop as u8);
        assert_eq!(sqe.user_data, 42);
    }

    #[test]
    fn test_cqe_error() {
        let cqe = Cqe {
            user_data: 1,
            res: -libc::EAGAIN,
            flags: 0,
        };

        assert!(cqe.is_error());
        assert_eq!(cqe.error(), Some(libc::EAGAIN));
    }
}
