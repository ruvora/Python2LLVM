//! Linux zlib C ABI for one-shot operations. The library is resolved at import.
use libc::{c_char, c_int, c_uint, c_ulong, c_void};
use std::cell::UnsafeCell;
use std::ffi::CStr;
use std::ptr::NonNull;
use std::sync::OnceLock;
mod streaming;
pub(super) use streaming::{Compressor, Inflater};

pub(super) const DEFAULT_LEVEL: i64 = -1;
pub(super) const MAX_WBITS: i64 = 15;
pub(super) const BUFFER_SIZE: usize = 16 * 1024;
const Z_NO_FLUSH: c_int = 0;
const Z_FINISH: c_int = 4;
const Z_OK: c_int = 0;
const Z_STREAM_END: c_int = 1;
const Z_STREAM_ERROR: c_int = -2;
const Z_DATA_ERROR: c_int = -3;
const Z_MEM_ERROR: c_int = -4;
const Z_BUF_ERROR: c_int = -5;
const Z_VERSION_ERROR: c_int = -6;
const MAX_CHUNK: usize = c_uint::MAX as usize;

type Alloc = unsafe extern "C" fn(*mut c_void, c_uint, c_uint) -> *mut c_void;
type Free = unsafe extern "C" fn(*mut c_void, *mut c_void);

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: Option<Alloc>,
    zfree: Option<Free>,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

type Version = unsafe extern "C" fn() -> *const c_char;
type DeflateInit = unsafe extern "C" fn(
    *mut ZStream, c_int, c_int, c_int, c_int, c_int, *const c_char, c_int,
) -> c_int;
type InflateInit = unsafe extern "C" fn(*mut ZStream, c_int, *const c_char, c_int) -> c_int;
type Process = unsafe extern "C" fn(*mut ZStream, c_int) -> c_int;
type End = unsafe extern "C" fn(*mut ZStream) -> c_int;
type Checksum = unsafe extern "C" fn(c_ulong, *const u8, c_uint) -> c_ulong;
type CopyStream = unsafe extern "C" fn(*mut ZStream, *mut ZStream) -> c_int;
type Dictionary = unsafe extern "C" fn(*mut ZStream, *const u8, c_uint) -> c_int;

pub(super) struct Api {
    version: Version,
    deflate_init: DeflateInit,
    inflate_init: InflateInit,
    deflate: Process,
    inflate: Process,
    deflate_end: End,
    inflate_end: End,
    crc32: Checksum,
    adler32: Checksum,
    deflate_copy: CopyStream,
    inflate_copy: CopyStream,
    deflate_dictionary: Dictionary,
    inflate_dictionary: Dictionary,
}

struct Library(NonNull<c_void>);

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this is the reference returned by dlopen.
        unsafe { libc::dlclose(self.0.as_ptr()) };
    }
}

impl Library {
    fn open() -> Result<Self, String> {
        // SAFETY: the name is NUL-terminated, and the returned handle is checked.
        let handle = unsafe { libc::dlopen(c"libz.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        NonNull::new(handle).map(Self).ok_or_else(|| {
            format!("cannot load libz.so.1: {}", loader_error())
        })
    }

    fn symbol(&self, name: &CStr) -> Result<*mut c_void, String> {
        // SAFETY: the loader handle is live and the symbol name is NUL-terminated.
        let address = unsafe { libc::dlsym(self.0.as_ptr(), name.as_ptr()) };
        if address.is_null() {
            return Err(format!("libz.so.1 symbol {}: {}", name.to_string_lossy(), loader_error()));
        }
        Ok(address)
    }
}

fn loader_error() -> String {
    // SAFETY: dlerror returns a thread-local NUL-terminated string or NULL.
    let message = unsafe { libc::dlerror() };
    if message.is_null() {
        "dynamic loader returned no detail".into()
    } else {
        // SAFETY: copy the diagnostic before any further loader call.
        unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned()
    }
}

fn load() -> Result<Api, String> {
    let library = Library::open()?;
    macro_rules! function {
        ($symbol:expr, $ty:ty) => {{
            let address = library.symbol($symbol)?;
            // SAFETY: the named POSIX dlsym function in this C library has
            // the signature declared by zlib.h and by the concrete $ty.
            unsafe { std::mem::transmute::<*mut c_void, $ty>(address) }
        }};
    }
    let api = Api {
        version: function!(c"zlibVersion", Version),
        deflate_init: function!(c"deflateInit2_", DeflateInit),
        inflate_init: function!(c"inflateInit2_", InflateInit),
        deflate: function!(c"deflate", Process),
        inflate: function!(c"inflate", Process),
        deflate_end: function!(c"deflateEnd", End),
        inflate_end: function!(c"inflateEnd", End),
        crc32: function!(c"crc32", Checksum),
        adler32: function!(c"adler32", Checksum),
        deflate_copy: function!(c"deflateCopy", CopyStream),
        inflate_copy: function!(c"inflateCopy", CopyStream),
        deflate_dictionary: function!(c"deflateSetDictionary", Dictionary),
        inflate_dictionary: function!(c"inflateSetDictionary", Dictionary),
    };
    // Keep the successful loader reference alive for the process so every
    // cached function address remains valid, including on other threads.
    std::mem::forget(library);
    Ok(api)
}

pub(super) fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(load).as_ref().map_err(Clone::clone)
}

#[derive(Debug)]
pub(super) enum Error {
    Memory(Option<&'static str>),
    Zlib(String),
    Value(&'static str),
}

struct Stream {
    // zlib's private stream state keeps a back-reference to this C struct.
    raw: Box<UnsafeCell<ZStream>>,
    end: End,
    open: bool,
}

impl Stream {
    fn new(end: End) -> Self {
        // SAFETY: all ZStream fields are integers, pointers, or nullable C
        // function pointers. Zero initialization selects zlib's allocator.
        let raw = Box::new(UnsafeCell::new(unsafe { std::mem::zeroed() }));
        Self { raw, end, open: false }
    }

    fn failure(&self, status: c_int, phase: &str, oom: &'static str) -> Error {
        if status == Z_MEM_ERROR {
            return Error::Memory(Some(oom));
        }
        let fallback = match status {
            Z_VERSION_ERROR => Some("library version mismatch"),
            Z_BUF_ERROR => Some("incomplete or truncated stream"),
            Z_STREAM_ERROR => Some("inconsistent stream state"),
            Z_DATA_ERROR => Some("invalid input data"),
            _ => None,
        };
        let mut message = format!("Error {status} {phase}");
        // SAFETY: zlib calls are synchronous and this stream is uniquely owned.
        let detail_ptr = unsafe { (*self.raw.get()).msg };
        if status != Z_VERSION_ERROR && !detail_ptr.is_null() {
            // SAFETY: zlib returned a NUL-terminated diagnostic for this stream.
            let detail = unsafe { CStr::from_ptr(detail_ptr) }.to_bytes();
            message.push_str(": ");
            message.push_str(&String::from_utf8_lossy(&detail[..detail.len().min(200)]));
        } else if let Some(detail) = fallback {
            message.push_str(": ");
            message.push_str(detail);
        }
        Error::Zlib(message)
    }

    fn finish(mut self, phase: &str, oom: &'static str) -> Result<(), Error> {
        // SAFETY: the stream was initialized by the matching zlib init routine.
        let status = unsafe { (self.end)(self.raw.get()) };
        self.open = false;
        // SAFETY: the C stream struct remains alive after its internal state is freed.
        unsafe { (*self.raw.get()).msg = std::ptr::null() };
        if status == Z_OK { Ok(()) } else { Err(self.failure(status, phase, oom)) }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if self.open {
            // SAFETY: this is the single cleanup of a successfully initialized stream.
            unsafe { (self.end)(self.raw.get()) };
        }
    }
}

fn reserve(output: &mut Vec<u8>, size: usize) -> Result<(), Error> {
    output.try_reserve(size).map_err(|_| Error::Memory(None))
}

fn run(
    stream: Stream,
    process: Process,
    mut remaining: &[u8],
    mut output: Vec<u8>,
    operation: &str,
    finishing: &str,
    oom: &'static str,
) -> Result<Vec<u8>, Error> {
    let raw = stream.raw.get();
    loop {
        // SAFETY: the stream is live, owned by this call and idle between
        // C operations. Each input slice stays borrowed until run returns.
        let input_before = unsafe {
            if (*raw).avail_in == 0 && !remaining.is_empty() {
                let (chunk, tail) = remaining.split_at(remaining.len().min(MAX_CHUNK));
                (*raw).next_in = chunk.as_ptr();
                (*raw).avail_in = chunk.len() as c_uint;
                remaining = tail;
            }
            (*raw).avail_in
        };
        let flush = if remaining.is_empty() { Z_FINISH } else { Z_NO_FLUSH };
        if output.len() == output.capacity() {
            reserve(&mut output, BUFFER_SIZE)?;
        }
        let spare = output.spare_capacity_mut();
        let offered = spare.len().min(MAX_CHUNK);
        // SAFETY: the input points into the borrowed original slice and the
        // output window is writable allocation spare capacity for this call.
        let (status, written, consumed_input) = unsafe {
            (*raw).next_out = spare.as_mut_ptr().cast();
            (*raw).avail_out = offered as c_uint;
            let status = process(raw, flush);
            (status, offered - (*raw).avail_out as usize, (*raw).avail_in < input_before)
        };
        // SAFETY: zlib initialized this many bytes in the offered output window.
        unsafe { output.set_len(output.len() + written) };
        match status {
            Z_STREAM_END => {
                stream.finish(finishing, oom)?;
                return Ok(output);
            }
            Z_OK | Z_BUF_ERROR if written != 0 || consumed_input => {}
            Z_OK | Z_BUF_ERROR => return Err(stream.failure(Z_BUF_ERROR, operation, oom)),
            _ => return Err(stream.failure(status, operation, oom)),
        }
    }
}

impl Api {
    pub(super) fn version(&self) -> String {
        // SAFETY: zlibVersion returns a static NUL-terminated string.
        unsafe { CStr::from_ptr((self.version)()) }.to_string_lossy().into_owned()
    }

    pub(super) fn compress(&self, input: &[u8], level: c_int, wbits: c_int) -> Result<Vec<u8>, Error> {
        const PHASE: &str = "while compressing data";
        const OOM: &str = "Out of memory while compressing data";
        let mut output = Vec::new();
        reserve(&mut output, BUFFER_SIZE)?;
        let mut stream = Stream::new(self.deflate_end);
        // SAFETY: the stream starts in its documented zeroed state. Passing
        // libz's version and the struct size enables zlib's ABI check.
        let status = unsafe {
            (self.deflate_init)(
                stream.raw.get(), level, 8, wbits, 8, 0,
                (self.version)(), std::mem::size_of::<ZStream>() as c_int,
            )
        };
        if status == Z_STREAM_ERROR {
            return Err(Error::Zlib("Bad compression level".into()));
        }
        if status != Z_OK {
            return Err(stream.failure(status, PHASE, OOM));
        }
        stream.open = true;
        run(stream, self.deflate, input, output, PHASE, "while finishing compression", OOM)
    }

    pub(super) fn decompress(&self, input: &[u8], wbits: c_int, bufsize: usize) -> Result<Vec<u8>, Error> {
        const OOM: &str = "Out of memory while decompressing data";
        let mut output = Vec::new();
        output.try_reserve_exact(bufsize.max(1)).map_err(|_| Error::Memory(None))?;
        let mut stream = Stream::new(self.inflate_end);
        // SAFETY: zlib checks the passed version and size before using the C stream.
        let status = unsafe {
            (self.inflate_init)(stream.raw.get(), wbits, (self.version)(), std::mem::size_of::<ZStream>() as c_int)
        };
        if status != Z_OK {
            return Err(stream.failure(status, "while preparing to decompress data", OOM));
        }
        stream.open = true;
        run(stream, self.inflate, input, output, "while decompressing data", "while finishing decompression", OOM)
    }

    pub(super) fn crc32(&self, input: &[u8], value: u32) -> u32 {
        checksum(self.crc32, input, value)
    }

    pub(super) fn adler32(&self, input: &[u8], value: u32) -> u32 {
        checksum(self.adler32, input, value)
    }
}

fn checksum(function: Checksum, mut input: &[u8], mut value: u32) -> u32 {
    loop {
        let (chunk, rest) = input.split_at(input.len().min(MAX_CHUNK));
        // SAFETY: chunk is valid for its bounded length. For length zero its
        // pointer is non-null, so libz treats it as data rather than a reset.
        value = unsafe { function(value.into(), chunk.as_ptr(), chunk.len() as c_uint) } as u32;
        if rest.is_empty() {
            return value;
        }
        input = rest;
    }
}
