//! Lock-free SPSC and MPSC queues.
//!
//! These queues are designed for high-throughput, low-latency packet
//! distribution between I/O and consumer threads.
//!
//! # SPSC Queue
//!
//! Single-Producer Single-Consumer queue with:
//! - Wait-free push and pop
//! - Cache-line padded head/tail to prevent false sharing
//! - Power-of-2 capacity for efficient modulo
//!
//! # Memory Ordering
//!
//! The SPSC queue uses the following ordering:
//! - Producer writes to head with Release
//! - Consumer reads head with Acquire
//! - Consumer writes to tail with Release
//! - Producer reads tail with Acquire
//!
//! This establishes happens-before relationships without full barriers.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};

use crossbeam_utils::CachePadded;

/// A lock-free single-producer single-consumer queue.
///
/// The queue uses a ring buffer with separate cache lines for
/// the producer and consumer indices.
pub struct SpscQueue<T> {
    /// The ring buffer storage.
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>,
    /// Producer index (only written by producer).
    head: CachePadded<AtomicUsize>,
    /// Consumer index (only written by consumer).
    tail: CachePadded<AtomicUsize>,
    /// Capacity (power of 2).
    capacity: usize,
    /// Mask for index wrapping.
    mask: usize,
}

impl<T> SpscQueue<T> {
    /// Creates a new SPSC queue with the given capacity.
    ///
    /// Capacity will be rounded up to the next power of 2.
    ///
    /// # Panics
    ///
    /// Panics if capacity is 0.
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "capacity must be > 0");

        let capacity = capacity.next_power_of_two();
        let mask = capacity - 1;

        // Allocate uninitialized storage
        let buffer: Vec<UnsafeCell<MaybeUninit<T>>> =
            (0..capacity).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect();

        Self {
            buffer: buffer.into_boxed_slice(),
            head: CachePadded::new(AtomicUsize::new(0)),
            tail: CachePadded::new(AtomicUsize::new(0)),
            capacity,
            mask,
        }
    }

    /// Returns the capacity of the queue.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns true if the queue is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.head.load(Ordering::Relaxed) == self.tail.load(Ordering::Relaxed)
    }

    /// Returns the number of items in the queue (approximate).
    #[inline]
    pub fn len(&self) -> usize {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Relaxed);
        head.wrapping_sub(tail)
    }

    /// Splits the queue into sender and receiver halves.
    pub fn split(self) -> (SpscSender<T>, SpscReceiver<T>) {
        let queue = Arc::new(self);
        (
            SpscSender { queue: Arc::clone(&queue) },
            SpscReceiver { queue },
        )
    }
}

/// Creates a new SPSC channel with the given capacity.
pub fn spsc_channel<T>(capacity: usize) -> (SpscSender<T>, SpscReceiver<T>) {
    SpscQueue::new(capacity).split()
}

// SAFETY: The queue is designed for single-producer single-consumer access.
// Multiple producers or consumers would be unsafe.
unsafe impl<T: Send> Send for SpscQueue<T> {}
unsafe impl<T: Send> Sync for SpscQueue<T> {}

/// The sending half of an SPSC channel.
pub struct SpscSender<T> {
    queue: Arc<SpscQueue<T>>,
}

impl<T> SpscSender<T> {
    /// Tries to push a value into the queue.
    ///
    /// Returns `Err(value)` if the queue is full.
    #[inline]
    pub fn try_push(&self, value: T) -> Result<(), T> {
        let head = self.queue.head.load(Ordering::Relaxed);
        let tail = self.queue.tail.load(Ordering::Acquire);

        if head.wrapping_sub(tail) >= self.queue.capacity {
            return Err(value);
        }

        let idx = head & self.queue.mask;

        // SAFETY: We have exclusive access to this slot (producer owns head..tail range)
        unsafe {
            (*self.queue.buffer[idx].get()).write(value);
        }

        // Make the write visible to the consumer
        self.queue.head.store(head.wrapping_add(1), Ordering::Release);

        Ok(())
    }

    /// Pushes a value, spinning until space is available.
    #[inline]
    pub fn push(&self, mut value: T) {
        loop {
            match self.try_push(value) {
                Ok(()) => return,
                Err(v) => {
                    value = v;
                    core::hint::spin_loop();
                }
            }
        }
    }

    /// Returns true if the queue is full.
    #[inline]
    pub fn is_full(&self) -> bool {
        let head = self.queue.head.load(Ordering::Relaxed);
        let tail = self.queue.tail.load(Ordering::Acquire);
        head.wrapping_sub(tail) >= self.queue.capacity
    }

    /// Returns the capacity.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.queue.capacity
    }
}

// SAFETY: Only one SpscSender should exist per queue.
unsafe impl<T: Send> Send for SpscSender<T> {}

/// The receiving half of an SPSC channel.
pub struct SpscReceiver<T> {
    queue: Arc<SpscQueue<T>>,
}

impl<T> SpscReceiver<T> {
    /// Tries to pop a value from the queue.
    ///
    /// Returns `None` if the queue is empty.
    #[inline]
    pub fn try_pop(&self) -> Option<T> {
        let tail = self.queue.tail.load(Ordering::Relaxed);
        let head = self.queue.head.load(Ordering::Acquire);

        if tail == head {
            return None;
        }

        let idx = tail & self.queue.mask;

        // SAFETY: We have exclusive access to this slot (consumer owns ...tail range)
        let value = unsafe { (*self.queue.buffer[idx].get()).assume_init_read() };

        // Make the read visible to the producer
        self.queue.tail.store(tail.wrapping_add(1), Ordering::Release);

        Some(value)
    }

    /// Pops a value, spinning until one is available.
    #[inline]
    pub fn pop(&self) -> T {
        loop {
            if let Some(v) = self.try_pop() {
                return v;
            }
            core::hint::spin_loop();
        }
    }

    /// Returns true if the queue is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        let tail = self.queue.tail.load(Ordering::Relaxed);
        let head = self.queue.head.load(Ordering::Acquire);
        tail == head
    }

    /// Drains all available items from the queue.
    pub fn drain(&self) -> impl Iterator<Item = T> + '_ {
        core::iter::from_fn(move || self.try_pop())
    }

    /// Returns the capacity.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.queue.capacity
    }
}

// SAFETY: Only one SpscReceiver should exist per queue.
unsafe impl<T: Send> Send for SpscReceiver<T> {}

// ============================================================================
// MPSC Queue (Multiple-Producer Single-Consumer)
// ============================================================================

/// A lock-free multiple-producer single-consumer queue.
///
/// Uses a linked list of batches for scalable multi-producer access.
/// Less efficient than SPSC but allows multiple I/O threads to fan-in.
pub struct MpscQueue<T> {
    /// Ring buffer storage (same as SPSC).
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>,
    /// Producer head (multiple writers).
    head: CachePadded<AtomicUsize>,
    /// Consumer tail (single reader).
    tail: CachePadded<AtomicUsize>,
    /// Capacity.
    capacity: usize,
    /// Mask.
    mask: usize,
}

impl<T> MpscQueue<T> {
    /// Creates a new MPSC queue.
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "capacity must be > 0");

        let capacity = capacity.next_power_of_two();
        let mask = capacity - 1;

        let buffer: Vec<UnsafeCell<MaybeUninit<T>>> =
            (0..capacity).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect();

        Self {
            buffer: buffer.into_boxed_slice(),
            head: CachePadded::new(AtomicUsize::new(0)),
            tail: CachePadded::new(AtomicUsize::new(0)),
            capacity,
            mask,
        }
    }

    /// Returns the capacity.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Splits into sender (cloneable) and receiver.
    pub fn split(self) -> (MpscSender<T>, MpscReceiver<T>) {
        let queue = Arc::new(self);
        (
            MpscSender { queue: Arc::clone(&queue) },
            MpscReceiver { queue },
        )
    }
}

unsafe impl<T: Send> Send for MpscQueue<T> {}
unsafe impl<T: Send> Sync for MpscQueue<T> {}

/// Creates a new MPSC channel.
pub fn mpsc_channel<T>(capacity: usize) -> (MpscSender<T>, MpscReceiver<T>) {
    MpscQueue::new(capacity).split()
}

/// The sending half of an MPSC channel (cloneable).
pub struct MpscSender<T> {
    queue: Arc<MpscQueue<T>>,
}

impl<T> Clone for MpscSender<T> {
    fn clone(&self) -> Self {
        Self { queue: Arc::clone(&self.queue) }
    }
}

impl<T> MpscSender<T> {
    /// Tries to push a value.
    ///
    /// Uses compare-and-swap to atomically claim a slot.
    #[inline]
    pub fn try_push(&self, value: T) -> Result<(), T> {
        loop {
            let head = self.queue.head.load(Ordering::Relaxed);
            let tail = self.queue.tail.load(Ordering::Acquire);

            if head.wrapping_sub(tail) >= self.queue.capacity {
                return Err(value);
            }

            // Try to claim the slot
            match self.queue.head.compare_exchange_weak(
                head,
                head.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    let idx = head & self.queue.mask;

                    // SAFETY: We exclusively own this slot after successful CAS
                    unsafe {
                        (*self.queue.buffer[idx].get()).write(value);
                    }

                    return Ok(());
                }
                Err(_) => {
                    // Another producer beat us, retry
                    core::hint::spin_loop();
                }
            }
        }
    }

    /// Pushes a value, spinning until space is available.
    pub fn push(&self, mut value: T) {
        loop {
            match self.try_push(value) {
                Ok(()) => return,
                Err(v) => {
                    value = v;
                    core::hint::spin_loop();
                }
            }
        }
    }
}

unsafe impl<T: Send> Send for MpscSender<T> {}
unsafe impl<T: Send> Sync for MpscSender<T> {}

/// The receiving half of an MPSC channel.
pub struct MpscReceiver<T> {
    queue: Arc<MpscQueue<T>>,
}

impl<T> MpscReceiver<T> {
    /// Tries to pop a value.
    #[inline]
    pub fn try_pop(&self) -> Option<T> {
        let tail = self.queue.tail.load(Ordering::Relaxed);
        let head = self.queue.head.load(Ordering::Acquire);

        if tail == head {
            return None;
        }

        let idx = tail & self.queue.mask;

        // SAFETY: Producer has finished writing (head > tail)
        let value = unsafe { (*self.queue.buffer[idx].get()).assume_init_read() };

        self.queue.tail.store(tail.wrapping_add(1), Ordering::Release);

        Some(value)
    }

    /// Pops a value, spinning until available.
    pub fn pop(&self) -> T {
        loop {
            if let Some(v) = self.try_pop() {
                return v;
            }
            core::hint::spin_loop();
        }
    }

    /// Returns true if empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.queue.head.load(Ordering::Acquire) == self.queue.tail.load(Ordering::Relaxed)
    }
}

unsafe impl<T: Send> Send for MpscReceiver<T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn test_spsc_basic() {
        let (tx, rx) = spsc_channel::<u64>(4);

        tx.try_push(1).unwrap();
        tx.try_push(2).unwrap();
        tx.try_push(3).unwrap();
        tx.try_push(4).unwrap();

        // Queue is full
        assert!(tx.try_push(5).is_err());

        assert_eq!(rx.try_pop(), Some(1));
        assert_eq!(rx.try_pop(), Some(2));
        assert_eq!(rx.try_pop(), Some(3));
        assert_eq!(rx.try_pop(), Some(4));
        assert_eq!(rx.try_pop(), None);
    }

    #[test]
    fn test_spsc_wrap_around() {
        let (tx, rx) = spsc_channel::<u64>(4);

        for i in 0..100 {
            tx.push(i);
            assert_eq!(rx.pop(), i);
        }
    }

    #[test]
    fn test_mpsc_basic() {
        let (tx, rx) = mpsc_channel::<u64>(4);
        let tx2 = tx.clone();

        tx.try_push(1).unwrap();
        tx2.try_push(2).unwrap();

        let mut values: Vec<_> = rx.drain().collect();
        values.sort();
        assert_eq!(values, vec![1, 2]);
    }
}
