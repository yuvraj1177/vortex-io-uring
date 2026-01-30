//! io_uring parameters and flags.
//!
//! This module defines the structures needed for io_uring_setup
//! and the various feature/setup flags.

use core::mem::MaybeUninit;

/// Setup flags for io_uring_setup.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default)]
pub struct SetupFlags(u32);

impl SetupFlags {
    /// No flags.
    pub const EMPTY: Self = Self(0);

    /// Use I/O polling for better latency.
    pub const IOPOLL: Self = Self(1 << 0);

    /// Use SQ polling with kernel thread.
    pub const SQPOLL: Self = Self(1 << 1);

    /// Bind SQPOLL thread to specific CPU.
    pub const SQ_AFF: Self = Self(1 << 2);

    /// App provides CQ ring size.
    pub const CQSIZE: Self = Self(1 << 3);

    /// Clamp ring sizes to max.
    pub const CLAMP: Self = Self(1 << 4);

    /// Attach to existing wq.
    pub const ATTACH_WQ: Self = Self(1 << 5);

    /// Start with ring disabled.
    pub const R_DISABLED: Self = Self(1 << 6);

    /// Submit completion immediately.
    pub const SUBMIT_ALL: Self = Self(1 << 7);

    /// Cooperative task running.
    pub const COOP_TASKRUN: Self = Self(1 << 8);

    /// Enable single issuer mode.
    pub const SINGLE_ISSUER: Self = Self(1 << 12);

    /// Defer taskrun.
    pub const DEFER_TASKRUN: Self = Self(1 << 13);

    /// Creates a new set of flags.
    #[inline]
    pub const fn new() -> Self {
        Self::EMPTY
    }

    /// Adds a flag to this set.
    #[inline]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the raw flags value.
    #[inline]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Creates flags from a raw value.
    #[inline]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// Checks if a flag is set.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

/// Feature flags reported by io_uring_setup.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FeatureFlags(u32);

impl FeatureFlags {
    /// No features.
    pub const EMPTY: Self = Self(0);

    /// Single mmap for SQ/CQ.
    pub const SINGLE_MMAP: Self = Self(1 << 0);

    /// Non-default CQ sizes.
    pub const NODROP: Self = Self(1 << 1);

    /// Submit offsets are byte-based.
    pub const SUBMIT_STABLE: Self = Self(1 << 2);

    /// RW uses pread/pwrite.
    pub const RW_CUR_POS: Self = Self(1 << 3);

    /// Fast poll timeout.
    pub const CUR_PERSONALITY: Self = Self(1 << 4);

    /// Fast poll.
    pub const FAST_POLL: Self = Self(1 << 5);

    /// Poll add multishot.
    pub const POLL_32BITS: Self = Self(1 << 6);

    /// SQ poll events in CQ.
    pub const SQPOLL_NONFIXED: Self = Self(1 << 7);

    /// Enter extended arg.
    pub const EXT_ARG: Self = Self(1 << 8);

    /// Native workers.
    pub const NATIVE_WORKERS: Self = Self(1 << 9);

    /// Rsrc tags.
    pub const RSRC_TAGS: Self = Self(1 << 10);

    /// CQE skipping.
    pub const CQE_SKIP: Self = Self(1 << 11);

    /// Linked drain.
    pub const LINKED_FILE: Self = Self(1 << 12);

    /// Returns the raw flags value.
    #[inline]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Creates flags from a raw value.
    #[inline]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// Checks if a feature is supported.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

/// Raw io_uring_params structure matching kernel ABI.
#[repr(C)]
pub struct RawIoUringParams {
    /// Number of SQ entries (input).
    pub sq_entries: u32,
    /// Number of CQ entries (input/output).
    pub cq_entries: u32,
    /// Setup flags (input).
    pub flags: u32,
    /// SQ thread CPU (input).
    pub sq_thread_cpu: u32,
    /// SQ thread idle (input).
    pub sq_thread_idle: u32,
    /// Features (output).
    pub features: u32,
    /// Work queue fd (input).
    pub wq_fd: u32,
    /// Reserved for future use.
    pub resv: [u32; 3],
    /// SQ ring offsets (output).
    pub sq_off: SqRingOffsets,
    /// CQ ring offsets (output).
    pub cq_off: CqRingOffsets,
}

impl RawIoUringParams {
    /// Creates a new zeroed params structure.
    #[inline]
    pub fn new() -> Self {
        // SAFETY: All zeros is a valid representation
        unsafe { MaybeUninit::zeroed().assume_init() }
    }

    /// Creates params with the specified flags.
    #[inline]
    pub fn with_flags(flags: SetupFlags) -> Self {
        let mut params = Self::new();
        params.flags = flags.bits();
        params
    }

    /// Creates params for high-performance single-threaded use.
    ///
    /// Enables:
    /// - SINGLE_ISSUER: Optimize for single-threaded submission
    /// - COOP_TASKRUN: Defer work to io_uring_enter
    /// - DEFER_TASKRUN: Further defer work for batching
    pub fn single_issuer() -> Self {
        Self::with_flags(
            SetupFlags::SINGLE_ISSUER
                .with(SetupFlags::COOP_TASKRUN)
                .with(SetupFlags::DEFER_TASKRUN),
        )
    }

    /// Returns the feature flags reported by the kernel.
    #[inline]
    pub fn features(&self) -> FeatureFlags {
        FeatureFlags::from_bits(self.features)
    }
}

impl Default for RawIoUringParams {
    fn default() -> Self {
        Self::new()
    }
}

/// Offsets for SQ ring memory mapping.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct SqRingOffsets {
    /// Offset to head.
    pub head: u32,
    /// Offset to tail.
    pub tail: u32,
    /// Offset to ring_mask.
    pub ring_mask: u32,
    /// Offset to ring_entries.
    pub ring_entries: u32,
    /// Offset to flags.
    pub flags: u32,
    /// Offset to dropped.
    pub dropped: u32,
    /// Offset to array.
    pub array: u32,
    /// Reserved.
    pub resv1: u32,
    /// User addr.
    pub user_addr: u64,
}

/// Offsets for CQ ring memory mapping.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct CqRingOffsets {
    /// Offset to head.
    pub head: u32,
    /// Offset to tail.
    pub tail: u32,
    /// Offset to ring_mask.
    pub ring_mask: u32,
    /// Offset to ring_entries.
    pub ring_entries: u32,
    /// Offset to overflow.
    pub overflow: u32,
    /// Offset to CQEs.
    pub cqes: u32,
    /// Offset to flags.
    pub flags: u32,
    /// Reserved.
    pub resv1: u32,
    /// User addr.
    pub user_addr: u64,
}

/// High-level io_uring parameters for configuration.
#[derive(Debug, Clone)]
pub struct IoUringParams {
    /// Number of submission queue entries.
    pub sq_entries: u32,
    /// Number of completion queue entries.
    pub cq_entries: u32,
    /// Setup flags.
    pub flags: SetupFlags,
    /// CPU to bind SQ poll thread to (if SQPOLL is set).
    pub sq_thread_cpu: Option<u32>,
    /// Idle timeout for SQ poll thread in milliseconds.
    pub sq_thread_idle_ms: u32,
}

impl IoUringParams {
    /// Creates default high-performance parameters.
    pub fn default_high_perf() -> Self {
        Self {
            sq_entries: super::DEFAULT_SQ_ENTRIES,
            cq_entries: super::DEFAULT_CQ_ENTRIES,
            flags: SetupFlags::SINGLE_ISSUER
                .with(SetupFlags::COOP_TASKRUN)
                .with(SetupFlags::CQSIZE),
            sq_thread_cpu: None,
            sq_thread_idle_ms: 0,
        }
    }

    /// Creates parameters for SQPOLL mode with kernel polling thread.
    pub fn sqpoll(cpu: u32, idle_ms: u32) -> Self {
        Self {
            sq_entries: super::DEFAULT_SQ_ENTRIES,
            cq_entries: super::DEFAULT_CQ_ENTRIES,
            flags: SetupFlags::SQPOLL
                .with(SetupFlags::SQ_AFF)
                .with(SetupFlags::CQSIZE),
            sq_thread_cpu: Some(cpu),
            sq_thread_idle_ms: idle_ms,
        }
    }

    /// Converts to raw kernel params structure.
    pub fn to_raw(&self) -> RawIoUringParams {
        let mut params = RawIoUringParams::new();
        params.sq_entries = self.sq_entries;
        params.cq_entries = self.cq_entries;
        params.flags = self.flags.bits();
        params.sq_thread_cpu = self.sq_thread_cpu.unwrap_or(0);
        params.sq_thread_idle = self.sq_thread_idle_ms;
        params
    }
}

impl Default for IoUringParams {
    fn default() -> Self {
        Self::default_high_perf()
    }
}
