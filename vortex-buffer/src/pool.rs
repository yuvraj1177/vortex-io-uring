//! Buffer pool for zero-copy io_uring operations.
//!
//! This module provides a fixed-size pool of buffers suitable for registration
//! with io_uring. The pool is designed for high-performance scenarios:
//!
//! - Lock-free allocation and deallocation
//! - Cache-line aligned buffers
//! - Explicit ownership tracking
//! - No per-packet heap allocation

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::aligned::CacheLineAligned;
use crate::ownership::{BufferOwnership, OwnershipState};
use crate::CACHE_LINE_SIZE;

/// Configuration for the buffer pool.
#[derive(Debug, Clone)]
pub struct BufferPoolConfig {
    /// Number of buffers in the pool.
    pub capacity: usize,
    /// Size of each buffer in bytes.
    pub buffer_size: usize,
    /// Whether to zero-initialize buffers (slower but safer for debugging).
    pub zero_init: bool,
}

impl Default for BufferPoolConfig {
    fn default() -> Self {
        Self {
            capacity: crate::DEFAULT_POOL_CAPACITY,
            buffer_size: crate::DEFAULT_BUFFER_SIZE,
            zero_init: false,
        }
    }
}

/// A fixed-size pool of buffers for io_uring registration.
///
/// # Memory Layout
///
/// The pool allocates all buffers contiguously to simplify io_uring
/// buffer registration. Each buffer is cache-line aligned.
///
/// ```text
/// ┌────────────────────────────────────────────────────────────────┐
/// │ Buffer 0 (aligned)                                             │
/// ├────────────────────────────────────────────────────────────────┤
/// │ Buffer 1 (aligned)                                             │
/// ├────────────────────────────────────────────────────────────────┤
/// │ ...                                                            │
/// ├────────────────────────────────────────────────────────────────┤
/// │ Buffer N-1 (aligned)                                           │
/// └────────────────────────────────────────────────────────────────┘
/// ```
///
/// # Thread Safety
///
/// The pool is designed for concurrent access from multiple threads.
/// Allocation uses a lock-free scan with atomic ownership tracking.
pub struct BufferPool {
    /// Base pointer to the contiguous buffer memory.
    base: NonNull<u8>,
    /// Per-buffer ownership tracking.
    ownership: Box<[BufferOwnership]>,
    /// Hint for where to start scanning for free buffers.
    /// This reduces contention by spreading allocations across the pool.
    alloc_hint: CacheLineAligned<AtomicUsize>,
    /// Number of currently allocated buffers.
    allocated_count: CacheLineAligned<AtomicU32>,
    /// Pool configuration.
    config: BufferPoolConfig,
}

impl BufferPool {
    /// Creates a new buffer pool with the given configuration.
    ///
    /// # Panics
    ///
    /// Panics if the capacity is zero or if allocation fails.
    pub fn new(config: BufferPoolConfig) -> Self {
        assert!(config.capacity > 0, "buffer pool capacity must be > 0");
        assert!(config.buffer_size > 0, "buffer size must be > 0");

        // Round up buffer size to cache line for alignment
        let aligned_buffer_size = (config.buffer_size + CACHE_LINE_SIZE - 1) & !(CACHE_LINE_SIZE - 1);
        let total_size = config.capacity * aligned_buffer_size;

        // Allocate aligned memory
        // SAFETY: We're requesting a valid size with proper alignment
        let layout = alloc::alloc::Layout::from_size_align(total_size, CACHE_LINE_SIZE)
            .expect("invalid layout");

        let base = unsafe {
            let ptr = if config.zero_init {
                alloc::alloc::alloc_zeroed(layout)
            } else {
                alloc::alloc::alloc(layout)
            };

            NonNull::new(ptr).expect("buffer pool allocation failed")
        };

        // Create ownership tracking array
        let ownership: Box<[BufferOwnership]> = (0..config.capacity)
            .map(|_| BufferOwnership::new())
            .collect::<Vec<_>>()
            .into_boxed_slice();

        Self {
            base,
            ownership,
            alloc_hint: CacheLineAligned::new(AtomicUsize::new(0)),
            allocated_count: CacheLineAligned::new(AtomicU32::new(0)),
            config: BufferPoolConfig {
                buffer_size: aligned_buffer_size,
                ..config
            },
        }
    }

    /// Returns the number of buffers in the pool.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.config.capacity
    }

    /// Returns the size of each buffer in bytes.
    #[inline]
    pub fn buffer_size(&self) -> usize {
        self.config.buffer_size
    }

    /// Returns the number of currently allocated buffers.
    #[inline]
    pub fn allocated_count(&self) -> u32 {
        self.allocated_count.load(Ordering::Relaxed)
    }

    /// Returns the base pointer for io_uring buffer registration.
    ///
    /// # Safety
    ///
    /// The returned pointer remains valid for the lifetime of the pool.
    /// The caller must not deallocate or reallocate this memory.
    #[inline]
    pub fn base_ptr(&self) -> *const u8 {
        self.base.as_ptr()
    }

    /// Returns the total size of the buffer memory region.
    #[inline]
    pub fn total_size(&self) -> usize {
        self.config.capacity * self.config.buffer_size
    }

    /// Returns the pointer to a specific buffer by index.
    ///
    /// # Panics
    ///
    /// Panics if the index is out of bounds.
    #[inline]
    fn buffer_ptr(&self, index: usize) -> *mut u8 {
        assert!(index < self.config.capacity, "buffer index out of bounds");
        // SAFETY: Index is bounds-checked above, and offset is within allocation
        unsafe { self.base.as_ptr().add(index * self.config.buffer_size) }
    }

    /// Returns io_uring-compatible iovec array for buffer registration.
    ///
    /// Each iovec points to a buffer in the pool with the configured size.
    #[cfg(target_os = "linux")]
    pub fn as_iovecs(&self) -> Vec<libc::iovec> {
        (0..self.config.capacity)
            .map(|i| libc::iovec {
                iov_base: self.buffer_ptr(i) as *mut libc::c_void,
                iov_len: self.config.buffer_size,
            })
            .collect()
    }

    /// Tries to allocate a buffer from the pool.
    ///
    /// Returns `None` if no buffers are available.
    ///
    /// # Lock-Free Algorithm
    ///
    /// 1. Start at the hint position
    /// 2. Scan forward looking for a free buffer
    /// 3. Attempt atomic acquisition
    /// 4. On success, update hint and return
    /// 5. On failure (race), continue scanning
    pub fn try_alloc(&self) -> Option<BufferRef<'_>> {
        let capacity = self.config.capacity;
        let start = self.alloc_hint.load(Ordering::Relaxed) % capacity;

        // Scan the entire pool once
        for offset in 0..capacity {
            let index = (start + offset) % capacity;

            if self.ownership[index].acquire_for_kernel() {
                // Successfully acquired
                self.allocated_count.fetch_add(1, Ordering::Relaxed);

                // Update hint to next position
                self.alloc_hint.store((index + 1) % capacity, Ordering::Relaxed);

                return Some(BufferRef {
                    pool: self,
                    index,
                    _marker: PhantomData,
                });
            }
        }

        None
    }

    /// Allocates a buffer, blocking until one is available.
    ///
    /// # Warning
    ///
    /// This method spins, which is suitable for high-contention scenarios
    /// where buffers are expected to be released quickly. For lower-contention
    /// scenarios, consider using `try_alloc` with backoff.
    pub fn alloc_spin(&self) -> BufferRef<'_> {
        loop {
            if let Some(buf) = self.try_alloc() {
                return buf;
            }
            core::hint::spin_loop();
        }
    }

    /// Marks a buffer as containing data (transitions Kernel → Userspace).
    ///
    /// Call this when io_uring reports completion of a receive operation.
    ///
    /// # Panics
    ///
    /// Panics if the buffer is not in Kernel state.
    #[inline]
    pub fn complete(&self, index: usize) {
        assert!(
            self.ownership[index].complete_to_userspace(),
            "buffer {} not in Kernel state",
            index
        );
    }

    /// Releases a buffer back to the pool (transitions Userspace → Free).
    ///
    /// # Panics
    ///
    /// Panics if the buffer is not in Userspace state.
    #[inline]
    pub fn release(&self, index: usize) {
        assert!(
            self.ownership[index].release(),
            "buffer {} not in Userspace state",
            index
        );
        self.allocated_count.fetch_sub(1, Ordering::Relaxed);
    }

    /// Returns the ownership state of a buffer.
    #[inline]
    pub fn ownership_state(&self, index: usize) -> OwnershipState {
        self.ownership[index].load()
    }

    /// Creates a slice view of a buffer's data.
    ///
    /// # Safety
    ///
    /// The caller must ensure:
    /// - The buffer at `index` is in Userspace state
    /// - The first `len` bytes have been initialized
    /// - No other thread is concurrently writing to the buffer
    #[inline]
    pub unsafe fn get_slice(&self, index: usize, len: usize) -> BufferSlice<'_> {
        debug_assert!(index < self.config.capacity);
        debug_assert!(len <= self.config.buffer_size);

        BufferSlice {
            ptr: self.buffer_ptr(index),
            len,
            index,
            pool: self,
            _marker: PhantomData,
        }
    }
}

impl Drop for BufferPool {
    fn drop(&mut self) {
        // SAFETY: We allocated this memory with the same layout
        let aligned_size = self.config.buffer_size;
        let total_size = self.config.capacity * aligned_size;
        let layout = alloc::alloc::Layout::from_size_align(total_size, CACHE_LINE_SIZE)
            .expect("invalid layout");

        unsafe {
            alloc::alloc::dealloc(self.base.as_ptr(), layout);
        }
    }
}

// SAFETY: BufferPool uses atomic operations for all shared mutable state.
// The buffer memory itself is only accessed through synchronized ownership.
unsafe impl Send for BufferPool {}
unsafe impl Sync for BufferPool {}

/// A reference to an allocated buffer in Kernel state.
///
/// This type represents ownership of a buffer that has been submitted to
/// the kernel. The buffer will be released back to the pool when this
/// reference is dropped (transitioning Kernel → Free).
///
/// To transition to Userspace state after completion, call `complete()`.
pub struct BufferRef<'a> {
    pool: &'a BufferPool,
    index: usize,
    _marker: PhantomData<&'a mut [u8]>,
}

impl<'a> BufferRef<'a> {
    /// Returns the index of this buffer in the pool.
    #[inline]
    pub fn index(&self) -> usize {
        self.index
    }

    /// Returns a raw pointer to the buffer data.
    #[inline]
    pub fn as_ptr(&self) -> *const u8 {
        self.pool.buffer_ptr(self.index)
    }

    /// Returns a mutable raw pointer to the buffer data.
    #[inline]
    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.pool.buffer_ptr(self.index)
    }

    /// Returns the size of the buffer.
    #[inline]
    pub fn len(&self) -> usize {
        self.pool.buffer_size()
    }

    /// Returns whether the buffer is empty (always false for valid buffers).
    #[inline]
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Marks the I/O operation as complete and transitions to userspace ownership.
    ///
    /// Returns a `BufferSlice` containing the received data.
    ///
    /// # Arguments
    ///
    /// * `len` - The number of bytes that were actually received
    ///
    /// # Safety
    ///
    /// The caller must ensure that `len` bytes have been written by the kernel.
    pub fn complete(self, len: usize) -> BufferSlice<'a> {
        let index = self.index;
        let pool = self.pool;

        // Don't run the destructor - we're transitioning, not dropping
        core::mem::forget(self);

        pool.complete(index);

        // SAFETY: We just transitioned to Userspace and have the only reference
        unsafe { pool.get_slice(index, len) }
    }

    /// Cancels the buffer without completing it.
    ///
    /// This should be called when an I/O operation fails and the buffer
    /// should be returned directly to the free pool.
    pub fn cancel(self) {
        // Force back to free state
        unsafe {
            self.pool.ownership[self.index].force_free();
        }
        self.pool.allocated_count.fetch_sub(1, Ordering::Relaxed);
        core::mem::forget(self);
    }
}

impl Drop for BufferRef<'_> {
    fn drop(&mut self) {
        // If dropped without completing, force back to free
        unsafe {
            self.pool.ownership[self.index].force_free();
        }
        self.pool.allocated_count.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A slice of buffer data in Userspace state.
///
/// This type provides safe access to received data and automatically
/// releases the buffer back to the pool when dropped.
pub struct BufferSlice<'a> {
    ptr: *const u8,
    len: usize,
    index: usize,
    pool: &'a BufferPool,
    _marker: PhantomData<&'a [u8]>,
}

impl<'a> BufferSlice<'a> {
    /// Returns the buffer index in the pool.
    #[inline]
    pub fn index(&self) -> usize {
        self.index
    }

    /// Returns the length of valid data.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns whether the slice is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the data as a byte slice.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: The buffer is in Userspace state and we have exclusive access.
        // The first `len` bytes were initialized by the kernel.
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Manually releases the buffer back to the pool.
    ///
    /// This is equivalent to dropping the slice.
    pub fn release(self) {
        // Drop will handle it
    }
}

impl Drop for BufferSlice<'_> {
    fn drop(&mut self) {
        self.pool.release(self.index);
    }
}

impl AsRef<[u8]> for BufferSlice<'_> {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

// SAFETY: BufferSlice has exclusive access to its buffer region.
unsafe impl Send for BufferSlice<'_> {}
unsafe impl Sync for BufferSlice<'_> {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pool_creation() {
        let pool = BufferPool::new(BufferPoolConfig {
            capacity: 16,
            buffer_size: 1024,
            zero_init: true,
        });

        assert_eq!(pool.capacity(), 16);
        assert!(pool.buffer_size() >= 1024);
        assert_eq!(pool.allocated_count(), 0);
    }

    #[test]
    fn test_alloc_and_release() {
        let pool = BufferPool::new(BufferPoolConfig {
            capacity: 4,
            buffer_size: 64,
            zero_init: false,
        });

        // Allocate all buffers
        let buf0 = pool.try_alloc().unwrap();
        let buf1 = pool.try_alloc().unwrap();
        let buf2 = pool.try_alloc().unwrap();
        let buf3 = pool.try_alloc().unwrap();

        assert_eq!(pool.allocated_count(), 4);
        assert!(pool.try_alloc().is_none());

        // Release one and reallocate
        drop(buf1);
        assert_eq!(pool.allocated_count(), 3);

        let buf4 = pool.try_alloc().unwrap();
        assert_eq!(pool.allocated_count(), 4);
    }

    #[test]
    fn test_complete_flow() {
        let pool = BufferPool::new(BufferPoolConfig {
            capacity: 4,
            buffer_size: 64,
            zero_init: true,
        });

        let buf = pool.try_alloc().unwrap();
        let index = buf.index();

        assert_eq!(pool.ownership_state(index), OwnershipState::Kernel);

        let slice = buf.complete(32);
        assert_eq!(pool.ownership_state(index), OwnershipState::Userspace);
        assert_eq!(slice.len(), 32);

        drop(slice);
        assert_eq!(pool.ownership_state(index), OwnershipState::Free);
    }
}
