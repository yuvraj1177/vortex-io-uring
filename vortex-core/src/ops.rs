//! io_uring operation codes and SQE/CQE flags.
//!
//! This module defines all supported io_uring operations and their flags.

/// Operation codes for io_uring SQEs.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opcode {
    /// No operation.
    Nop = 0,
    /// preadv-style read.
    Readv = 1,
    /// pwritev-style write.
    Writev = 2,
    /// fsync or fdatasync.
    Fsync = 3,
    /// Read fixed buffer.
    ReadFixed = 4,
    /// Write fixed buffer.
    WriteFixed = 5,
    /// Add to poll.
    PollAdd = 6,
    /// Remove from poll.
    PollRemove = 7,
    /// sync_file_range.
    SyncFileRange = 8,
    /// Send message.
    SendMsg = 9,
    /// Receive message.
    RecvMsg = 10,
    /// Timeout operation.
    Timeout = 11,
    /// Remove timeout.
    TimeoutRemove = 12,
    /// Accept connection.
    Accept = 13,
    /// Async cancel.
    AsyncCancel = 14,
    /// Link timeout.
    LinkTimeout = 15,
    /// Connect.
    Connect = 16,
    /// fallocate.
    Fallocate = 17,
    /// openat.
    Openat = 18,
    /// close.
    Close = 19,
    /// Files update.
    FilesUpdate = 20,
    /// statx.
    Statx = 21,
    /// pread.
    Read = 22,
    /// pwrite.
    Write = 23,
    /// fadvise.
    Fadvise = 24,
    /// madvise.
    Madvise = 25,
    /// send.
    Send = 26,
    /// recv.
    Recv = 27,
    /// openat2.
    Openat2 = 28,
    /// epoll_ctl.
    EpollCtl = 29,
    /// splice.
    Splice = 30,
    /// Provide buffers.
    ProvideBuffers = 31,
    /// Remove buffers.
    RemoveBuffers = 32,
    /// tee.
    Tee = 33,
    /// shutdown.
    Shutdown = 34,
    /// renameat.
    Renameat = 35,
    /// unlinkat.
    Unlinkat = 36,
    /// mkdirat.
    Mkdirat = 37,
    /// symlinkat.
    Symlinkat = 38,
    /// linkat.
    Linkat = 39,
    /// msg_ring.
    MsgRing = 40,
    /// fsetxattr.
    Fsetxattr = 41,
    /// setxattr.
    Setxattr = 42,
    /// fgetxattr.
    Fgetxattr = 43,
    /// getxattr.
    Getxattr = 44,
    /// socket.
    Socket = 45,
    /// uring_cmd.
    UringCmd = 46,
    /// send with zerocopy.
    SendZc = 47,
    /// sendmsg with zerocopy.
    SendMsgZc = 48,
}

impl Opcode {
    /// Converts from a raw u8 value.
    #[inline]
    pub const fn from_u8(value: u8) -> Option<Self> {
        if value <= 48 {
            // SAFETY: All values 0-48 are valid enum variants
            Some(unsafe { core::mem::transmute(value) })
        } else {
            None
        }
    }
}

/// Flags for SQE submission.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default)]
pub struct SqeFlags(u8);

impl SqeFlags {
    /// No flags.
    pub const EMPTY: Self = Self(0);

    /// Use fixed file slot.
    pub const FIXED_FILE: Self = Self(1 << 0);

    /// Issue drain before this SQE.
    pub const IO_DRAIN: Self = Self(1 << 1);

    /// Link this SQE to the next.
    pub const IO_LINK: Self = Self(1 << 2);

    /// Hard link (fail chain if this fails).
    pub const IO_HARDLINK: Self = Self(1 << 3);

    /// Force async execution.
    pub const ASYNC: Self = Self(1 << 4);

    /// Use registered buffer.
    pub const BUFFER_SELECT: Self = Self(1 << 5);

    /// Don't post CQE on success.
    pub const CQE_SKIP_SUCCESS: Self = Self(1 << 6);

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
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Creates flags from a raw value.
    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// Checks if a flag is set.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

/// Flags for CQE completion.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CqeFlags(u32);

impl CqeFlags {
    /// No flags.
    pub const EMPTY: Self = Self(0);

    /// More completions coming from this request.
    /// Used by RECV_MULTISHOT.
    pub const MORE: Self = Self(1 << 0);

    /// Socket has more data available.
    pub const SOCK_NONEMPTY: Self = Self(1 << 1);

    /// Buffer ID is valid.
    pub const BUFFER: Self = Self(1 << 2);

    /// Notification that a buffer ring is getting empty.
    pub const NOTIF: Self = Self(1 << 3);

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

    /// Returns true if more completions are expected.
    #[inline]
    pub const fn has_more(self) -> bool {
        self.contains(Self::MORE)
    }

    /// Returns the buffer index if BUFFER flag is set.
    #[inline]
    pub fn buffer_id(self) -> Option<u16> {
        if self.contains(Self::BUFFER) {
            // Buffer ID is in the upper 16 bits of flags
            Some((self.0 >> 16) as u16)
        } else {
            None
        }
    }
}

/// Additional details for recv operation.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default)]
pub struct RecvFlags(u32);

impl RecvFlags {
    /// Normal recv.
    pub const EMPTY: Self = Self(0);

    /// Multishot mode - keep receiving until cancelled.
    pub const MULTISHOT: Self = Self(1 << 1);

    /// Returns the raw value.
    #[inline]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Adds a flag.
    #[inline]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// IOSQE_CMD_OP for socket operations.
#[repr(u32)]
#[derive(Debug, Clone, Copy)]
pub enum SocketOp {
    /// Setup for multishot recv.
    SetsockoptRxPause = 0,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_opcode_values() {
        assert_eq!(Opcode::Nop as u8, 0);
        assert_eq!(Opcode::Read as u8, 22);
        assert_eq!(Opcode::Recv as u8, 27);
    }

    #[test]
    fn test_sqe_flags() {
        let flags = SqeFlags::FIXED_FILE.with(SqeFlags::ASYNC);
        assert!(flags.contains(SqeFlags::FIXED_FILE));
        assert!(flags.contains(SqeFlags::ASYNC));
        assert!(!flags.contains(SqeFlags::IO_DRAIN));
    }

    #[test]
    fn test_cqe_flags_buffer_id() {
        // Simulate a CQE with buffer ID in upper bits
        let flags = CqeFlags((42u32 << 16) | CqeFlags::BUFFER.bits());
        assert_eq!(flags.buffer_id(), Some(42));

        let no_buffer = CqeFlags::EMPTY;
        assert_eq!(no_buffer.buffer_id(), None);
    }
}
