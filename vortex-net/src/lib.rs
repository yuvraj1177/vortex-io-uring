//! # vortex-net
//!
//! UDP socket setup and NIC binding for zero-copy networking.
//!
//! This crate handles socket configuration optimized for high-throughput
//! UDP ingestion:
//!
//! - Large receive buffers
//! - SO_REUSEPORT for multi-queue load balancing
//! - NIC binding via SO_BINDTODEVICE
//! - High-precision timestamping
//!
//! ## Zero-Copy Integration
//!
//! Sockets created by this crate are designed for use with io_uring's
//! RECV_MULTISHOT and registered buffers, enabling true zero-copy
//! packet reception.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

extern crate alloc;

mod socket;
mod timestamp;

pub use socket::{UdpConfig, UdpSocket, SocketFlags};
pub use timestamp::{rdtsc, rdtscp, tsc_frequency, TscCalibration, Timestamp, init_global_tsc};

/// Default UDP receive buffer size (16 MB for burst absorption).
pub const DEFAULT_RECV_BUFFER: usize = 16 * 1024 * 1024;

/// Maximum UDP packet size for jumbo frames.
pub const MAX_UDP_PACKET_SIZE: usize = 9216;

/// Standard MTU UDP payload.
pub const STANDARD_UDP_PAYLOAD: usize = 1472;
