//! Buffer ownership tracking for zero-copy I/O.
//!
//! This module provides lock-free ownership tracking for buffers that are
//! shared between userspace and the kernel during io_uring operations.
//!
//! # Ownership Model
//!
//! ```text
//! ┌──────────┐     submit      ┌──────────┐    complete    ┌──────────┐
//! │   Free   │ ─────────────▶  │  Kernel  │  ────────────▶ │ Userspace│
//! └──────────┘                 └──────────┘                └──────────┘
//!      ▲                                                         │
//!      └─────────────────────── release ─────────────────────────┘
//! ```

use core::sync::atomic::{AtomicU8, Ordering};

/// The ownership state of a buffer.
///
/// Uses a single byte for compact storage in the ownership array.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipState {
    /// Buffer is free and available for allocation.
    Free = 0,
    /// Buffer has been submitted to the kernel for I/O.
    /// No userspace access is permitted.
    Kernel = 1,
    /// Buffer contains data and is owned by userspace.
    /// The kernel will not touch this buffer.
    Userspace = 2,
}

impl OwnershipState {
    /// Converts a raw byte to an ownership state.
    ///
    /// Returns `None` for invalid values.
    #[inline]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Free),
            1 => Some(Self::Kernel),
            2 => Some(Self::Userspace),
            _ => None,
        }
    }
}

impl From<OwnershipState> for u8 {
    #[inline]
    fn from(state: OwnershipState) -> u8 {
        state as u8
    }
}

/// Atomic ownership tracking for a single buffer slot.
///
/// This type provides lock-free state transitions with appropriate
/// memory ordering to ensure visibility across cores.
#[repr(transparent)]
pub struct BufferOwnership {
    state: AtomicU8,
}

impl BufferOwnership {
    /// Creates a new ownership tracker in the Free state.
    #[inline]
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(OwnershipState::Free as u8),
        }
    }

    /// Creates a new ownership tracker with the specified initial state.
    #[inline]
    pub const fn with_state(state: OwnershipState) -> Self {
        Self {
            state: AtomicU8::new(state as u8),
        }
    }

    /// Returns the current ownership state.
    ///
    /// Uses `Acquire` ordering to ensure visibility of any data written
    /// before the last state transition.
    #[inline]
    pub fn load(&self) -> OwnershipState {
        let raw = self.state.load(Ordering::Acquire);
        // SAFETY: We only ever store valid OwnershipState values.
        OwnershipState::from_u8(raw).unwrap_or(OwnershipState::Free)
    }

    /// Attempts to transition from `expected` to `new` state.
    ///
    /// Returns `true` if the transition succeeded, `false` otherwise.
    ///
    /// # Memory Ordering
    ///
    /// - Success: `AcqRel` - acquire visibility of previous writes,
    ///   release our writes for the next owner.
    /// - Failure: `Acquire` - still need to see the current state.
    #[inline]
    pub fn try_transition(&self, expected: OwnershipState, new: OwnershipState) -> bool {
        self.state
            .compare_exchange(
                expected as u8,
                new as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// Unconditionally sets the ownership state.
    ///
    /// # Safety
    ///
    /// The caller must ensure that no other thread is concurrently
    /// depending on the previous state. This is primarily used during
    /// initialization or when ownership is guaranteed to be exclusive.
    ///
    /// Uses `Release` ordering to make any prior writes visible.
    #[inline]
    pub fn store(&self, state: OwnershipState) {
        self.state.store(state as u8, Ordering::Release);
    }

    /// Attempts to acquire a free buffer for kernel submission.
    ///
    /// Transitions Free → Kernel.
    ///
    /// Returns `true` if acquisition succeeded.
    #[inline]
    pub fn acquire_for_kernel(&self) -> bool {
        self.try_transition(OwnershipState::Free, OwnershipState::Kernel)
    }

    /// Marks a kernel-owned buffer as completed and now owned by userspace.
    ///
    /// Transitions Kernel → Userspace.
    ///
    /// Returns `true` if the transition succeeded.
    #[inline]
    pub fn complete_to_userspace(&self) -> bool {
        self.try_transition(OwnershipState::Kernel, OwnershipState::Userspace)
    }

    /// Releases a userspace-owned buffer back to the free pool.
    ///
    /// Transitions Userspace → Free.
    ///
    /// Returns `true` if the release succeeded.
    #[inline]
    pub fn release(&self) -> bool {
        self.try_transition(OwnershipState::Userspace, OwnershipState::Free)
    }

    /// Forces a buffer back to Free state regardless of current state.
    ///
    /// # Safety
    ///
    /// This should only be called during error recovery or cleanup when
    /// the caller can guarantee exclusive access to the buffer.
    #[inline]
    pub unsafe fn force_free(&self) {
        self.store(OwnershipState::Free);
    }
}

impl Default for BufferOwnership {
    fn default() -> Self {
        Self::new()
    }
}

// SAFETY: BufferOwnership uses atomic operations for all mutations.
unsafe impl Send for BufferOwnership {}
unsafe impl Sync for BufferOwnership {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ownership_transitions() {
        let ownership = BufferOwnership::new();
        assert_eq!(ownership.load(), OwnershipState::Free);

        // Free -> Kernel
        assert!(ownership.acquire_for_kernel());
        assert_eq!(ownership.load(), OwnershipState::Kernel);

        // Kernel -> Kernel (should fail)
        assert!(!ownership.acquire_for_kernel());

        // Kernel -> Userspace
        assert!(ownership.complete_to_userspace());
        assert_eq!(ownership.load(), OwnershipState::Userspace);

        // Userspace -> Free
        assert!(ownership.release());
        assert_eq!(ownership.load(), OwnershipState::Free);
    }

    #[test]
    fn test_invalid_transitions() {
        let ownership = BufferOwnership::new();

        // Can't complete if not in Kernel state
        assert!(!ownership.complete_to_userspace());

        // Can't release if not in Userspace state
        assert!(!ownership.release());
    }
}
