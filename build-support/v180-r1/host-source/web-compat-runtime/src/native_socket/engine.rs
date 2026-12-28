//! Linux socket operations used by an eventual `_socket` provider.
//! This layer owns descriptors and carries OS errors. Python timeout and
//! signal delivery semantics belong to the provider above it.
#![cfg(target_os = "linux")]

use std::{
    ffi::c_int,
    io,
    os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd},
};

macro_rules! constants {
    ($($name:ident),+ $(,)?) => {
        &[$((stringify!($name), libc::$name as c_int)),+]
    };
}

/// The Linux values come from the target's libc definitions.
pub const CONSTANTS: &[(&str, c_int)] = constants![
    AF_UNSPEC, AF_UNIX, AF_LOCAL, AF_INET, AF_INET6,
    SOCK_STREAM, SOCK_DGRAM, SOCK_RAW, SOCK_RDM, SOCK_SEQPACKET, SOCK_NONBLOCK, SOCK_CLOEXEC,
    SOL_SOCKET, SO_ACCEPTCONN, SO_BROADCAST, SO_DOMAIN, SO_ERROR, SO_KEEPALIVE, SO_LINGER,
    SO_PROTOCOL, SO_RCVBUF, SO_REUSEADDR, SO_REUSEPORT, SO_SNDBUF, SO_TYPE,
    IPPROTO_IP, IPPROTO_TCP, IPPROTO_UDP, IPPROTO_IPV6, IPPROTO_ICMP, IPPROTO_ICMPV6,
    IP_TTL, IPV6_V6ONLY, TCP_NODELAY,
    AI_ADDRCONFIG, AI_ALL, AI_CANONNAME, AI_NUMERICHOST, AI_NUMERICSERV, AI_PASSIVE, AI_V4MAPPED,
    EAI_AGAIN, EAI_BADFLAGS, EAI_FAIL, EAI_FAMILY, EAI_MEMORY, EAI_NONAME, EAI_SERVICE,
    EAI_SOCKTYPE, EAI_SYSTEM,
    MSG_CTRUNC, MSG_DONTROUTE, MSG_DONTWAIT, MSG_EOR, MSG_NOSIGNAL, MSG_OOB, MSG_PEEK,
    MSG_TRUNC, MSG_WAITALL,
    SHUT_RD, SHUT_WR, SHUT_RDWR,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocketInfo {
    pub family: c_int,
    pub socket_type: c_int,
    pub protocol: c_int,
}

impl SocketInfo {
    fn requested(family: c_int, socket_type: c_int, protocol: c_int) -> Self {
        Self {
            family,
            socket_type: socket_type & !(libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK),
            protocol,
        }
    }
}

#[derive(Debug)]
pub struct Socket {
    fd: Option<OwnedFd>,
    info: SocketInfo,
}

fn retry(mut operation: impl FnMut() -> libc::ssize_t) -> io::Result<usize> {
    loop {
        let result = operation();
        if result >= 0 {
            return Ok(result as usize);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn socket_option<const N: usize>(fd: &OwnedFd, option: c_int) -> io::Result<[u8; N]> {
    let mut value = [0; N];
    let expected = N as libc::socklen_t;
    let mut length = expected;
    retry(|| {
        length = expected;
        // getsockopt writes at most length bytes to the initialized buffer.
        unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                value.as_mut_ptr().cast(),
                &mut length,
            ) as libc::ssize_t
        }
    })?;
    if length != expected {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid socket option width"));
    }
    Ok(value)
}

impl Socket {
    pub fn new(family: c_int, socket_type: c_int, protocol: c_int) -> io::Result<Self> {
        // Use a close-on-exec flag at creation so a concurrent spawn cannot
        // inherit the descriptor between socket and fcntl.
        let fd = retry(|| unsafe {
            libc::socket(family, socket_type | libc::SOCK_CLOEXEC, protocol) as libc::ssize_t
        })? as RawFd;
        // The kernel just returned a fresh, open descriptor.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let info = SocketInfo::requested(family, socket_type, protocol);
        Ok(Self { fd: Some(fd), info })
    }

    pub fn pair(family: c_int, socket_type: c_int, protocol: c_int) -> io::Result<[Self; 2]> {
        let mut descriptors = [-1; 2];
        retry(|| unsafe {
            libc::socketpair(
                family,
                socket_type | libc::SOCK_CLOEXEC,
                protocol,
                descriptors.as_mut_ptr(),
            ) as libc::ssize_t
        })?;
        let info = SocketInfo::requested(family, socket_type, protocol);
        Ok(descriptors.map(|fd| {
            // Successful socketpair initialized two distinct owned descriptors.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            Self { fd: Some(fd), info }
        }))
    }

    pub fn info(&self) -> SocketInfo {
        self.info
    }

    pub fn fileno(&self) -> RawFd {
        self.fd.as_ref().map_or(-1, AsRawFd::as_raw_fd)
    }

    /// A kernel identifier stays constant for the life of the socket and
    /// distinguishes a subsequently reused descriptor number.
    pub(super) fn cookie(&self) -> io::Result<u64> {
        let fd = self.fd.as_ref().ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?;
        Ok(u64::from_ne_bytes(socket_option(fd, libc::SO_COOKIE)?))
    }

    fn open_fd(&self) -> io::Result<RawFd> {
        self.fd.as_ref().map(AsRawFd::as_raw_fd)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))
    }

    /// Transfer ownership to another native object without closing the socket.
    pub fn take_fd(&mut self) -> Option<OwnedFd> {
        self.fd.take()
    }

    /// Return the raw descriptor and transfer the closing obligation to the caller.
    pub fn detach(&mut self) -> RawFd {
        self.take_fd().map_or(-1, IntoRawFd::into_raw_fd)
    }

    pub fn close(&mut self) -> io::Result<()> {
        let Some(fd) = self.take_fd() else {
            return Ok(());
        };
        // into_raw_fd prevents RAII from closing it again. Linux can already
        // have freed the descriptor number on a close error, including EINTR.
        if unsafe { libc::close(fd.into_raw_fd()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn set_blocking(&self, blocking: bool) -> io::Result<()> {
        let fd = self.open_fd()?;
        let mut nonblocking: c_int = i32::from(u8::from(!blocking));
        // FIONBIO changes only blocking mode, preserving other FD status flags.
        retry(|| unsafe {
            libc::ioctl(fd, libc::FIONBIO, &mut nonblocking as *mut c_int) as libc::ssize_t
        })?;
        Ok(())
    }

    pub fn is_blocking(&self) -> io::Result<bool> {
        let fd = self.open_fd()?;
        let flags = retry(|| unsafe { libc::fcntl(fd, libc::F_GETFL) as libc::ssize_t })?;
        Ok(flags & libc::O_NONBLOCK as usize == 0)
    }

    pub fn send(&self, data: &[u8], flags: c_int) -> io::Result<usize> {
        let fd = self.open_fd()?;
        // An EPIPE error belongs to this caller. Do not deliver process-wide SIGPIPE.
        retry(|| unsafe {
            libc::send(fd, data.as_ptr().cast(), data.len(), flags | libc::MSG_NOSIGNAL)
        })
    }

    pub fn recv(&self, size: usize, flags: c_int) -> io::Result<Vec<u8>> {
        if size == 0 {
            return Ok(Vec::new());
        }
        let fd = self.open_fd()?;
        if flags & libc::MSG_TRUNC != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "MSG_TRUNC is unavailable for owned receive buffers",
            ));
        }
        let mut bytes = Vec::<u8>::new();
        bytes.try_reserve_exact(size)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        // The vector reserves at least size writable bytes. The kernel
        // initializes only the returned prefix.
        let used = retry(|| unsafe { libc::recv(fd, bytes.as_mut_ptr().cast(), size, flags) })?;
        if used > size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid socket receive size"));
        }
        // MSG_TRUNC is excluded and used is within the allocation.
        unsafe { bytes.set_len(used) };
        Ok(bytes)
    }
}

pub fn has_ipv6() -> bool {
    Socket::new(libc::AF_INET6, libc::SOCK_STREAM, 0).is_ok()
}
