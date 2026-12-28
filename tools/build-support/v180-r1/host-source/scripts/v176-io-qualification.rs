use std::io;

const PATH: &str = "payload.bin";
const FILE_BYTES: usize = 4096;

#[cfg(c_storage)]
#[repr(C)]
struct OwnedBytes {
    data: *const u8,
    length: u64,
    allocation: *mut std::ffi::c_void,
}

#[cfg(c_storage)]
unsafe extern "C" {
    fn pyr_native_io_read_file(out: *mut OwnedBytes, path: *const u8, length: u64, offset: i64, capacity: i64) -> i32;
    fn free(allocation: *mut std::ffi::c_void);
}

#[cfg(any(c_storage, generated))]
unsafe extern "C" {
    fn v176_measure_nested(first: i64, second: i64, count: usize) -> u64;
}

#[cfg(c_storage)]
fn read_file() -> u64 {
    let mut result = std::mem::MaybeUninit::<OwnedBytes>::uninit();
    // The V176 ABI initializes the result on successful publication.
    unsafe {
        assert_eq!(pyr_native_io_read_file(result.as_mut_ptr(), PATH.as_ptr(), PATH.len() as u64, 0, FILE_BYTES as i64), 0);
        let result = result.assume_init();
        assert_eq!(result.length, FILE_BYTES as u64);
        let score = result.length + u64::from(*result.data);
        free(result.allocation);
        score
    }
}

#[cfg(not(c_storage))]
fn read_file() -> u64 {
    use std::os::unix::fs::FileExt;
    let file = std::fs::File::open(PATH).unwrap();
    let mut buffer = vec![0; FILE_BYTES];
    file.read_exact_at(&mut buffer, 0).unwrap();
    buffer.len() as u64 + u64::from(buffer[0])
}

#[cfg(not(any(c_storage, generated)))]
mod practical {
    use std::io::{Error, ErrorKind, Read};
    use std::net::TcpStream;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::time::{Duration, Instant};

    const LENGTH: usize = 128;
    const WIDTH: usize = 8;

    #[repr(C)]
    struct Address {
        family: u16,
        port: u16,
        address: u32,
        padding: [u8; 8],
    }

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        ready: i16,
    }

    unsafe extern "C" {
        fn socket(family: i32, ty: i32, protocol: i32) -> i32;
        fn connect(fd: i32, address: *const Address, length: u32) -> i32;
        fn poll(descriptors: *mut PollFd, count: usize, timeout_ms: i32) -> i32;
    }

    struct Child {
        connection: TcpStream,
        connecting: bool,
        bytes: Vec<u8>,
        length: usize,
        deadline: Instant,
    }

    impl Child {
        fn start(port: u16) -> Self {
            let address = Address { family: 2, port: port.to_be(), address: 0x7f000001_u32.to_be(), padding: [0; 8] };
            // Linux AF_INET TCP, SOCK_NONBLOCK and SOCK_CLOEXEC at creation.
            let fd = unsafe { socket(2, 1 | 0x800 | 0x80000, 0) };
            assert!(fd >= 0);
            let connection = unsafe { TcpStream::from_raw_fd(fd) };
            let rc = unsafe { connect(fd, &address, std::mem::size_of::<Address>() as u32) };
            if rc != 0 {
                assert_eq!(Error::last_os_error().raw_os_error(), Some(115)); // EINPROGRESS
            }
            Self { connection, connecting: rc != 0, bytes: vec![0; LENGTH], length: 0,
                deadline: Instant::now() + Duration::from_secs(5) }
        }

        fn poll_fd(&self) -> PollFd {
            PollFd { fd: self.connection.as_raw_fd(), events: if self.connecting { 4 } else { 1 }, ready: 0 }
        }

        fn read(&mut self) -> bool {
            if self.connecting {
                assert!(self.connection.take_error().unwrap().is_none());
                self.connecting = false;
            }
            while self.length < LENGTH {
                match self.connection.read(&mut self.bytes[self.length..]) {
                    Ok(0) => panic!("early EOF"),
                    Ok(count) => self.length += count,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => return false,
                    Err(error) if error.kind() == ErrorKind::Interrupted => {},
                    Err(error) => panic!("read: {error}"),
                }
            }
            true
        }
    }

    struct Parent {
        child: Child,
        first: Option<Vec<u8>>,
    }

    pub(super) fn nested(first: u16, second: u16, mut count: usize) -> u64 {
        let mut total = 0;
        while count > 0 {
            let batch = count.min(WIDTH);
            let mut frames: Vec<_> = (0..batch).map(|_| Some(Parent { child: Child::start(first), first: None })).collect();
            let mut remaining = batch;
            while remaining > 0 {
                let mut descriptors: [PollFd; WIDTH] = std::array::from_fn(|index| frames.get(index)
                    .and_then(Option::as_ref).map_or(PollFd { fd: -1, events: 0, ready: 0 },
                        |frame| frame.child.poll_fd()));
                let timeout = frames.iter().flatten().map(|frame| frame.child.deadline).min().unwrap()
                    .saturating_duration_since(Instant::now()).as_millis().clamp(1, 5000) as i32;
                if unsafe { poll(descriptors.as_mut_ptr(), batch, timeout) } < 0 {
                    assert_eq!(Error::last_os_error().kind(), ErrorKind::Interrupted);
                    continue;
                }
                for (frame, descriptor) in frames.iter_mut().zip(descriptors) {
                    if let Some(parent) = frame {
                        assert!(Instant::now() < parent.child.deadline, "read timed out");
                        if descriptor.ready == 0 || !parent.child.read() { continue; }
                        if let Some(first_body) = parent.first.take() {
                            let mut output = Vec::with_capacity(2 * LENGTH);
                            output.extend_from_slice(&first_body);
                            output.extend_from_slice(&parent.child.bytes);
                            total += output.len() as u64 + u64::from(output[0]) + u64::from(output[LENGTH]);
                            *frame = None;
                            remaining -= 1;
                        } else {
                            let next = Child::start(second);
                            parent.first = Some(std::mem::replace(&mut parent.child, next).bytes);
                        }
                    }
                }
            }
            count -= batch;
        }
        total
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut text = String::new();
    io::stdin().read_line(&mut text).unwrap();
    let count: usize = text.trim().parse().unwrap();
    let result = match args.next().as_deref() {
        Some("file") => (0..count).map(|_| read_file()).sum(),
        Some("nested") => {
            let first: u16 = args.next().unwrap().parse().unwrap();
            let second: u16 = args.next().unwrap().parse().unwrap();
            #[cfg(any(c_storage, generated))]
            // Rust holds the scalar arguments; the common C reactor owns each generated frame.
            let result = unsafe { v176_measure_nested(first.into(), second.into(), count) };
            #[cfg(not(any(c_storage, generated)))]
            let result = practical::nested(first, second, count);
            result
        }
        _ => panic!("expected file or nested"),
    };
    println!("{result}");
}
