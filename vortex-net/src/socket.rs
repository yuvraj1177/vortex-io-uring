//! UDP socket creation and configuration.
//!
//! Provides optimized socket setup for high-throughput UDP ingestion.

use alloc::string::String;

/// Configuration for UDP socket creation.
#[derive(Debug, Clone)]
pub struct UdpConfig {
    /// Bind address (IPv4).
    pub bind_addr: [u8; 4],
    /// Bind port.
    pub port: u16,
    /// Receive buffer size (SO_RCVBUF).
    pub recv_buffer_size: usize,
    /// Send buffer size (SO_SNDBUF).
    pub send_buffer_size: usize,
    /// Enable SO_REUSEPORT for multi-queue.
    pub reuse_port: bool,
    /// Network interface to bind to (SO_BINDTODEVICE on Linux).
    pub interface: Option<String>,
    /// Enable non-blocking mode.
    pub non_blocking: bool,
}

impl Default for UdpConfig {
    fn default() -> Self {
        Self {
            bind_addr: [0, 0, 0, 0],
            port: 0,
            recv_buffer_size: super::DEFAULT_RECV_BUFFER,
            send_buffer_size: 4 * 1024 * 1024,
            reuse_port: true,
            interface: None,
            non_blocking: true,
        }
    }
}

impl UdpConfig {
    /// Creates a new config bound to the specified address and port.
    pub fn new(addr: [u8; 4], port: u16) -> Self {
        Self {
            bind_addr: addr,
            port,
            ..Default::default()
        }
    }

    /// Binds to any address on the specified port.
    pub fn any(port: u16) -> Self {
        Self::new([0, 0, 0, 0], port)
    }

    /// Binds to localhost on the specified port.
    pub fn localhost(port: u16) -> Self {
        Self::new([127, 0, 0, 1], port)
    }

    /// Sets the receive buffer size.
    pub fn with_recv_buffer(mut self, size: usize) -> Self {
        self.recv_buffer_size = size;
        self
    }

    /// Sets the network interface.
    pub fn with_interface(mut self, iface: impl Into<String>) -> Self {
        self.interface = Some(iface.into());
        self
    }

    /// Enables or disables SO_REUSEPORT.
    pub fn with_reuse_port(mut self, enable: bool) -> Self {
        self.reuse_port = enable;
        self
    }
}

/// Socket option flags.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default)]
pub struct SocketFlags(u32);

impl SocketFlags {
    /// No flags.
    pub const EMPTY: Self = Self(0);
    /// Socket is non-blocking.
    pub const NON_BLOCKING: Self = Self(1 << 0);
    /// SO_REUSEPORT is set.
    pub const REUSE_PORT: Self = Self(1 << 1);
    /// Bound to specific interface.
    pub const BOUND_TO_DEVICE: Self = Self(1 << 2);

    /// Checks if a flag is set.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Adds a flag.
    #[inline]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A UDP socket configured for high-performance I/O.
pub struct UdpSocket {
    /// Raw file descriptor.
    fd: i32,
    /// Flags indicating socket configuration.
    flags: SocketFlags,
    /// Actual receive buffer size.
    actual_recv_buffer: usize,
    /// The bound address.
    bound_addr: libc::sockaddr_in,
}

impl UdpSocket {
    /// Creates a new UDP socket with the given configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if socket creation or configuration fails.
    pub fn new(config: &UdpConfig) -> Result<Self, SocketError> {
        // Create socket - use fcntl for non-blocking on non-Linux
        let fd = unsafe {
            libc::socket(
                libc::AF_INET,
                libc::SOCK_DGRAM,
                0,
            )
        };

        if fd < 0 {
            return Err(SocketError::CreateFailed(errno()));
        }

        // Set non-blocking via fcntl (portable)
        if config.non_blocking {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 {
                unsafe { libc::close(fd) };
                return Err(SocketError::CreateFailed(errno()));
            }
            let ret = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
            if ret < 0 {
                unsafe { libc::close(fd) };
                return Err(SocketError::CreateFailed(errno()));
            }
        }

        let mut flags = SocketFlags::EMPTY;
        if config.non_blocking {
            flags = flags.with(SocketFlags::NON_BLOCKING);
        }

        // Set SO_REUSEPORT
        if config.reuse_port {
            let optval: i32 = 1;
            let ret = unsafe {
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_REUSEPORT,
                    &optval as *const i32 as *const libc::c_void,
                    core::mem::size_of::<i32>() as libc::socklen_t,
                )
            };
            if ret < 0 {
                unsafe { libc::close(fd) };
                return Err(SocketError::SetOptFailed("SO_REUSEPORT", errno()));
            }
            flags = flags.with(SocketFlags::REUSE_PORT);
        }

        // Set SO_REUSEADDR
        let optval: i32 = 1;
        let ret = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                &optval as *const i32 as *const libc::c_void,
                core::mem::size_of::<i32>() as libc::socklen_t,
            )
        };
        if ret < 0 {
            unsafe { libc::close(fd) };
            return Err(SocketError::SetOptFailed("SO_REUSEADDR", errno()));
        }

        // Set receive buffer size
        let recv_buf = config.recv_buffer_size as i32;
        let ret = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                &recv_buf as *const i32 as *const libc::c_void,
                core::mem::size_of::<i32>() as libc::socklen_t,
            )
        };
        if ret < 0 {
            unsafe { libc::close(fd) };
            return Err(SocketError::SetOptFailed("SO_RCVBUF", errno()));
        }

        // Get actual receive buffer (kernel may adjust)
        let mut actual_recv_buf: i32 = 0;
        let mut optlen: libc::socklen_t = core::mem::size_of::<i32>() as libc::socklen_t;
        unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                &mut actual_recv_buf as *mut i32 as *mut libc::c_void,
                &mut optlen,
            );
        }

        // Set send buffer size
        let send_buf = config.send_buffer_size as i32;
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                &send_buf as *const i32 as *const libc::c_void,
                core::mem::size_of::<i32>() as libc::socklen_t,
            );
        }

        // Bind to interface if specified (Linux only)
        #[cfg(target_os = "linux")]
        if let Some(ref iface) = config.interface {
            let mut iface_bytes = [0u8; libc::IFNAMSIZ];
            let len = iface.len().min(libc::IFNAMSIZ - 1);
            iface_bytes[..len].copy_from_slice(&iface.as_bytes()[..len]);

            let ret = unsafe {
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_BINDTODEVICE,
                    iface_bytes.as_ptr() as *const libc::c_void,
                    len as libc::socklen_t,
                )
            };
            if ret < 0 {
                unsafe { libc::close(fd) };
                return Err(SocketError::SetOptFailed("SO_BINDTODEVICE", errno()));
            }
            flags = flags.with(SocketFlags::BOUND_TO_DEVICE);
        }

        // Build sockaddr
        #[cfg(target_os = "linux")]
        let addr = libc::sockaddr_in {
            sin_family: libc::AF_INET as u16,
            sin_port: config.port.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from_ne_bytes(config.bind_addr),
            },
            sin_zero: [0; 8],
        };

        #[cfg(not(target_os = "linux"))]
        let addr = libc::sockaddr_in {
            sin_len: core::mem::size_of::<libc::sockaddr_in>() as u8,
            sin_family: libc::AF_INET as u8,
            sin_port: config.port.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from_ne_bytes(config.bind_addr),
            },
            sin_zero: [0; 8],
        };

        // Bind
        let ret = unsafe {
            libc::bind(
                fd,
                &addr as *const libc::sockaddr_in as *const libc::sockaddr,
                core::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };
        if ret < 0 {
            unsafe { libc::close(fd) };
            return Err(SocketError::BindFailed(errno()));
        }

        Ok(Self {
            fd,
            flags,
            actual_recv_buffer: actual_recv_buf as usize,
            bound_addr: addr,
        })
    }

    /// Returns the raw file descriptor.
    #[inline]
    pub fn fd(&self) -> i32 {
        self.fd
    }

    /// Returns the socket flags.
    #[inline]
    pub fn flags(&self) -> SocketFlags {
        self.flags
    }

    /// Returns the actual receive buffer size.
    #[inline]
    pub fn recv_buffer_size(&self) -> usize {
        self.actual_recv_buffer
    }

    /// Returns the bound port (useful when bound to port 0).
    pub fn local_port(&self) -> u16 {
        #[cfg(target_os = "linux")]
        let mut addr = libc::sockaddr_in {
            sin_family: libc::AF_INET as u16,
            sin_port: 0,
            sin_addr: libc::in_addr { s_addr: 0 },
            sin_zero: [0; 8],
        };
        
        #[cfg(not(target_os = "linux"))]
        let mut addr = libc::sockaddr_in {
            sin_len: 0,
            sin_family: libc::AF_INET as u8,
            sin_port: 0,
            sin_addr: libc::in_addr { s_addr: 0 },
            sin_zero: [0; 8],
        };
        
        let mut len = core::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        unsafe {
            libc::getsockname(
                self.fd,
                &mut addr as *mut libc::sockaddr_in as *mut libc::sockaddr,
                &mut len,
            );
        }
        u16::from_be(addr.sin_port)
    }

    /// Performs a synchronous receive (for testing/fallback).
    pub fn recv(&self, buf: &mut [u8]) -> Result<usize, SocketError> {
        let ret = unsafe {
            libc::recv(
                self.fd,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
                0,
            )
        };

        if ret < 0 {
            let e = errno();
            if e == libc::EAGAIN || e == libc::EWOULDBLOCK {
                return Ok(0);
            }
            return Err(SocketError::RecvFailed(e));
        }

        Ok(ret as usize)
    }

    /// Performs a synchronous send (for testing/fallback).
    pub fn send_to(&self, buf: &[u8], addr: &libc::sockaddr_in) -> Result<usize, SocketError> {
        let ret = unsafe {
            libc::sendto(
                self.fd,
                buf.as_ptr() as *const libc::c_void,
                buf.len(),
                0,
                addr as *const libc::sockaddr_in as *const libc::sockaddr,
                core::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };

        if ret < 0 {
            let e = errno();
            if e == libc::EAGAIN || e == libc::EWOULDBLOCK {
                return Ok(0);
            }
            return Err(SocketError::SendFailed(e));
        }

        Ok(ret as usize)
    }

    /// Enables or disables hardware timestamping (Linux only).
    #[cfg(target_os = "linux")]
    pub fn enable_hw_timestamp(&self) -> Result<(), SocketError> {
        let optval: i32 = 1;
        let ret = unsafe {
            libc::setsockopt(
                self.fd,
                libc::SOL_SOCKET,
                libc::SO_TIMESTAMPNS,
                &optval as *const i32 as *const libc::c_void,
                core::mem::size_of::<i32>() as libc::socklen_t,
            )
        };

        if ret < 0 {
            return Err(SocketError::SetOptFailed("SO_TIMESTAMPNS", errno()));
        }

        Ok(())
    }
}

impl Drop for UdpSocket {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}

unsafe impl Send for UdpSocket {}
unsafe impl Sync for UdpSocket {}

/// Socket operation errors.
#[derive(Debug, Clone)]
pub enum SocketError {
    /// Failed to create socket.
    CreateFailed(i32),
    /// Failed to bind socket.
    BindFailed(i32),
    /// Failed to set socket option.
    SetOptFailed(&'static str, i32),
    /// Failed to receive data.
    RecvFailed(i32),
    /// Failed to send data.
    SendFailed(i32),
}

impl core::fmt::Display for SocketError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::CreateFailed(e) => write!(f, "failed to create socket: errno {}", e),
            Self::BindFailed(e) => write!(f, "failed to bind socket: errno {}", e),
            Self::SetOptFailed(opt, e) => write!(f, "failed to set {}: errno {}", opt, e),
            Self::RecvFailed(e) => write!(f, "failed to receive: errno {}", e),
            Self::SendFailed(e) => write!(f, "failed to send: errno {}", e),
        }
    }
}

/// Gets the current errno value.
#[inline]
fn errno() -> i32 {
    #[cfg(target_os = "linux")]
    unsafe { *libc::__errno_location() }
    
    #[cfg(not(target_os = "linux"))]
    unsafe { *libc::__error() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_socket_creation() {
        let config = UdpConfig::localhost(0);
        let socket = UdpSocket::new(&config).expect("failed to create socket");

        assert!(socket.fd() > 0);
        assert!(socket.local_port() > 0);
        assert!(socket.flags().contains(SocketFlags::NON_BLOCKING));
        assert!(socket.flags().contains(SocketFlags::REUSE_PORT));
    }
}
