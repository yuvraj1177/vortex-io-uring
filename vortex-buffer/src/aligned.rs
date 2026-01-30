//! Cache-line aligned buffer types.
//!
//! Provides alignment guarantees to prevent false sharing in multi-core scenarios.

use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut};

use crate::CACHE_LINE_SIZE;

/// A cache-line aligned wrapper for any type.
///
/// This wrapper ensures that the inner value starts at a cache-line boundary
/// and occupies at least one full cache line, preventing false sharing when
/// multiple cores access adjacent memory locations.
///
/// # Memory Layout
///
/// ```text
/// ┌─────────────────────────────────────────────────────────────────┐
/// │  64-byte aligned start                                          │
/// ├─────────────────────────────────────────────────────────────────┤
/// │  Inner value T                                                  │
/// ├─────────────────────────────────────────────────────────────────┤
/// │  Padding to next cache line boundary                            │
/// └─────────────────────────────────────────────────────────────────┘
/// ```
#[repr(C, align(64))]
#[derive(Debug)]
pub struct CacheLineAligned<T> {
    value: T,
    // Padding is implicit due to repr(C, align(64))
}

impl<T> CacheLineAligned<T> {
    /// Creates a new cache-line aligned value.
    #[inline]
    pub const fn new(value: T) -> Self {
        Self { value }
    }

    /// Consumes the wrapper and returns the inner value.
    #[inline]
    pub fn into_inner(self) -> T {
        self.value
    }
}

impl<T: Default> Default for CacheLineAligned<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> Deref for CacheLineAligned<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T> DerefMut for CacheLineAligned<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

// SAFETY: CacheLineAligned is Send/Sync if T is Send/Sync.
// The alignment wrapper adds no additional synchronization requirements.
unsafe impl<T: Send> Send for CacheLineAligned<T> {}
unsafe impl<T: Sync> Sync for CacheLineAligned<T> {}

/// A fixed-size buffer with cache-line alignment.
///
/// This buffer type is designed for use with io_uring's registered buffer
/// feature, where buffers must have stable addresses and known sizes at
/// registration time.
///
/// # Type Parameters
///
/// - `N`: The size of the data portion in bytes.
///
/// # Cache Behavior
///
/// The buffer is aligned to cache-line boundaries to ensure:
/// 1. No false sharing with adjacent buffers
/// 2. Optimal prefetch behavior
/// 3. Aligned memory access for SIMD operations
#[repr(C, align(64))]
pub struct AlignedBuffer<const N: usize> {
    /// The data storage. Using MaybeUninit to avoid initialization overhead
    /// for buffers that will be filled by the kernel.
    data: [MaybeUninit<u8>; N],
}

impl<const N: usize> AlignedBuffer<N> {
    /// The size of the data portion in bytes.
    pub const SIZE: usize = N;

    /// Creates a new uninitialized aligned buffer.
    ///
    /// # Safety
    ///
    /// The returned buffer contains uninitialized memory. The caller must
    /// ensure that any bytes read from the buffer have been previously
    /// written to.
    #[inline]
    pub const fn new_uninit() -> Self {
        Self {
            // SAFETY: MaybeUninit<u8> can be safely created uninitialized
            data: unsafe { MaybeUninit::uninit().assume_init() },
        }
    }

    /// Creates a new buffer initialized to zero.
    ///
    /// This is useful for debugging but should be avoided in hot paths
    /// where the buffer will be immediately overwritten.
    #[inline]
    pub fn new_zeroed() -> Self {
        Self {
            // SAFETY: Zero is a valid bit pattern for MaybeUninit<u8>
            data: unsafe { MaybeUninit::zeroed().assume_init() },
        }
    }

    /// Returns a raw pointer to the start of the buffer.
    ///
    /// This pointer is suitable for passing to io_uring buffer registration.
    #[inline]
    pub fn as_ptr(&self) -> *const u8 {
        self.data.as_ptr() as *const u8
    }

    /// Returns a mutable raw pointer to the start of the buffer.
    #[inline]
    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.data.as_mut_ptr() as *mut u8
    }

    /// Returns a slice view of the first `len` bytes.
    ///
    /// # Safety
    ///
    /// The caller must ensure that the first `len` bytes have been initialized.
    ///
    /// # Panics
    ///
    /// Panics if `len > N`.
    #[inline]
    pub unsafe fn as_slice(&self, len: usize) -> &[u8] {
        assert!(len <= N, "slice length exceeds buffer size");
        // SAFETY: Caller guarantees initialization of first `len` bytes.
        // MaybeUninit<u8> has the same layout as u8.
        unsafe { core::slice::from_raw_parts(self.as_ptr(), len) }
    }

    /// Returns a mutable slice view of the first `len` bytes.
    ///
    /// # Safety
    ///
    /// The caller must ensure that the first `len` bytes have been initialized.
    ///
    /// # Panics
    ///
    /// Panics if `len > N`.
    #[inline]
    pub unsafe fn as_slice_mut(&mut self, len: usize) -> &mut [u8] {
        assert!(len <= N, "slice length exceeds buffer size");
        // SAFETY: Caller guarantees initialization of first `len` bytes.
        unsafe { core::slice::from_raw_parts_mut(self.as_mut_ptr(), len) }
    }

    /// Returns the entire buffer as an uninitialized slice for writing.
    ///
    /// This is useful for passing to the kernel for receive operations.
    #[inline]
    pub fn as_uninit_slice_mut(&mut self) -> &mut [MaybeUninit<u8>] {
        &mut self.data
    }
}

impl<const N: usize> Default for AlignedBuffer<N> {
    fn default() -> Self {
        Self::new_uninit()
    }
}

// SAFETY: AlignedBuffer contains only raw bytes with no interior mutability.
unsafe impl<const N: usize> Send for AlignedBuffer<N> {}
unsafe impl<const N: usize> Sync for AlignedBuffer<N> {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cache_line_alignment() {
        let aligned: CacheLineAligned<u64> = CacheLineAligned::new(42);
        let ptr = &aligned as *const _ as usize;
        assert_eq!(ptr % CACHE_LINE_SIZE, 0, "not cache-line aligned");
    }

    #[test]
    fn test_buffer_alignment() {
        let buffer: AlignedBuffer<1024> = AlignedBuffer::new_uninit();
        let ptr = buffer.as_ptr() as usize;
        assert_eq!(ptr % CACHE_LINE_SIZE, 0, "buffer not cache-line aligned");
    }

    #[test]
    fn test_buffer_size() {
        assert_eq!(AlignedBuffer::<1024>::SIZE, 1024);
        assert_eq!(AlignedBuffer::<9216>::SIZE, 9216);
    }
}
