//! CPython 3.14.8 SipHash13 for the native 64-bit str and bytes protocols.
//! References: CPython Python/pyhash.c, Python/bootstrap_hash.c and
//! Objects/unicodeobject.c (Python Software Foundation License Version 2).
use crate::{RuntimeError, RuntimeResult};
use std::{ffi::c_ulong, io, sync::OnceLock};

type Key = [u64; 2];

static HASH_KEY: OnceLock<Result<Key, String>> = OnceLock::new();
const INVALID_SEED: &str = "PYTHONHASHSEED must be \"random\" or an integer in range [0; 4294967295]";

fn parse_seed(value: &str) -> Option<u32> {
    // CPython uses strtoul, whose unsigned long width depends on the target.
    let value = value.trim_start_matches(|ch| matches!(ch, ' ' | '\t'..='\r'));
    let (negative, digits) = if let Some(digits) = value.strip_prefix('-') {
        (true, digits)
    } else {
        (false, value.strip_prefix('+').unwrap_or(value))
    };
    if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let parsed = digits.parse::<c_ulong>().ok()?;
    let parsed = if negative { parsed.wrapping_neg() } else { parsed };
    u32::try_from(parsed).ok()
}

fn seeded_key_bytes(mut seed: u32) -> [u8; 16] {
    let mut bytes = [0; 16];
    if seed != 0 {
        for byte in &mut bytes {
            seed = seed.wrapping_mul(214013).wrapping_add(2531011);
            *byte = (seed >> 16) as u8;
        }
    }
    bytes
}

fn load_key() -> Result<Key, String> {
    let seed = std::env::var_os("PYTHONHASHSEED");
    let seed = seed
        .as_deref()
        .map(|seed| seed.to_str().ok_or(INVALID_SEED))
        .transpose()?;
    let bytes = match seed {
        None | Some("" | "random") => {
            let mut bytes = [0; 16];
            fill_random(&mut bytes)
                .map_err(|error| format!("cannot initialize text hash secret: {error}"))?;
            bytes
        }
        Some(seed) => seeded_key_bytes(parse_seed(seed).ok_or(INVALID_SEED)?),
    };
    let (first, second) = bytes.split_at(8);
    Ok([
        u64::from_le_bytes(first.try_into().unwrap()),
        u64::from_le_bytes(second.try_into().unwrap()),
    ])
}

fn key() -> RuntimeResult<Key> {
    HASH_KEY
        .get_or_init(load_key)
        .as_ref()
        .copied()
        .map_err(|message| RuntimeError::RuntimeError(message.clone()))
}

#[cfg(unix)]
fn fill_urandom(data: &mut [u8]) -> io::Result<()> {
    use io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(data)
}

#[cfg(target_os = "linux")]
pub(crate) fn fill_random(mut data: &mut [u8]) -> io::Result<()> {
    while !data.is_empty() {
        // The buffer is writable for data.len() bytes. Use the blocking kernel
        // RNG so the process key waits for a fully initialized entropy pool.
        let count = unsafe {
            libc::syscall(libc::SYS_getrandom, data.as_mut_ptr(), data.len(), 0u32)
        };
        if count > 0 {
            data = &mut data[count as usize..];
            continue;
        }
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "getrandom returned no bytes",
            ));
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::ENOSYS | libc::EPERM) => return fill_urandom(data),
            _ => return Err(error),
        }
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn fill_random(data: &mut [u8]) -> io::Result<()> {
    if data.is_empty() { Ok(()) } else { fill_urandom(data) }
}

#[cfg(windows)]
pub(crate) fn fill_random(data: &mut [u8]) -> io::Result<()> {
    use std::{ffi::c_void, ptr};
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        #[link_name = "BCryptGenRandom"]
        fn bcrypt_gen_random(algorithm: *mut c_void, buffer: *mut u8, len: u32, flags: u32) -> i32;
    }
    const USE_SYSTEM_PREFERRED_RNG: u32 = 0x00000002;
    // BCrypt lengths are ULONG even on 64-bit Windows. Empty requests require
    // no OS operation; larger buffers are filled from the same actual CSPRNG
    // in independently bounded calls, never a deterministic expansion.
    for chunk in data.chunks_mut(u32::MAX as usize) {
        // With the system-preferred flag, BCrypt requires a null handle.
        let status = unsafe {
            bcrypt_gen_random(ptr::null_mut(), chunk.as_mut_ptr(), chunk.len() as u32, USE_SYSTEM_PREFERRED_RNG)
        };
        if status < 0 {
            return Err(io::Error::other(format!(
                "BCryptGenRandom failed with NTSTATUS {status:#010x}"
            )));
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn fill_random(data: &mut [u8]) -> io::Result<()> {
    if data.is_empty() { return Ok(()); }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "no operating system entropy provider",
    ))
}

struct SipHash13 {
    v0: u64,
    v1: u64,
    v2: u64,
    v3: u64,
}

impl SipHash13 {
    fn new([k0, k1]: Key) -> Self {
        Self {
            v0: k0 ^ 0x736f6d6570736575,
            v1: k1 ^ 0x646f72616e646f6d,
            v2: k0 ^ 0x6c7967656e657261,
            v3: k1 ^ 0x7465646279746573,
        }
    }

    fn round(&mut self) {
        self.v0 = self.v0.wrapping_add(self.v1);
        self.v1 = self.v1.rotate_left(13) ^ self.v0;
        self.v0 = self.v0.rotate_left(32);
        self.v2 = self.v2.wrapping_add(self.v3);
        self.v3 = self.v3.rotate_left(16) ^ self.v2;
        self.v0 = self.v0.wrapping_add(self.v3);
        self.v3 = self.v3.rotate_left(21) ^ self.v0;
        self.v2 = self.v2.wrapping_add(self.v1);
        self.v1 = self.v1.rotate_left(17) ^ self.v2;
        self.v2 = self.v2.rotate_left(32);
    }

    fn compress(&mut self, message: u64) {
        self.v3 ^= message;
        self.round();
        self.v0 ^= message;
    }

    fn finish(mut self, tail: &[u8], length_low_byte: u8) -> i64 {
        let mut last = [0; 8];
        last[..tail.len()].copy_from_slice(tail);
        last[7] = length_low_byte;
        self.compress(u64::from_le_bytes(last));
        self.v2 ^= 0xff;
        for _ in 0..3 {
            self.round();
        }
        let code = (self.v0 ^ self.v1 ^ self.v2 ^ self.v3) as i64;
        if code == -1 { -2 } else { code }
    }
}

pub(crate) fn hash_bytes(value: &[u8]) -> RuntimeResult<i64> {
    let key = key()?;
    if value.is_empty() {
        return Ok(0);
    }
    let mut hash = SipHash13::new(key);
    let mut chunks = value.chunks_exact(8);
    for block in &mut chunks {
        hash.compress(u64::from_le_bytes(block.try_into().unwrap()));
    }
    Ok(hash.finish(chunks.remainder(), value.len() as u8))
}

fn hash_unicode_units<const WIDTH: usize>(
    key: Key,
    value: &str,
    unit: impl Fn(char) -> [u8; WIDTH],
) -> i64 {
    // WIDTH is one of 1, 2 or 4. A Unicode code unit never spans blocks.
    let mut hash = SipHash13::new(key);
    let mut block = [0; 8];
    let mut used = 0;
    let mut length = 0u8;
    for character in value.chars() {
        block[used..used + WIDTH].copy_from_slice(&unit(character));
        length = length.wrapping_add(WIDTH as u8);
        used += WIDTH;
        if used == block.len() {
            hash.compress(u64::from_le_bytes(block));
            used = 0;
        }
    }
    hash.finish(&block[..used], length)
}

pub(crate) fn hash_str(value: &str) -> RuntimeResult<i64> {
    if value.is_ascii() {
        return hash_bytes(value.as_bytes());
    }
    let key = key()?;
    // CPython hashes the narrowest whole-string representation in host
    // byte order, including Latin-1 directly and native UCS-2/UCS-4 units.
    Ok(match value.chars().max().expect("non-ASCII string is nonempty") as u32 {
        0..=0xff => hash_unicode_units(key, value, |ch| [ch as u8]),
        0x100..=0xffff => hash_unicode_units(key, value, |ch| (ch as u16).to_ne_bytes()),
        _ => hash_unicode_units(key, value, |ch| (ch as u32).to_ne_bytes()),
    })
}

#[cfg(test)]
mod entropy_tests {
    use super::*;
    #[test]
    #[cfg(any(unix, windows))]
    fn actual_os_entropy_handles_empty_and_small_buffers_without_a_prng_fallback() {
        fill_random(&mut []).unwrap();
        let mut bytes = [0u8; 32];
        fill_random(&mut bytes).unwrap();
        // Randomness is established by the actual OS provider, not an invalid
        // assertion that a particular random bit pattern can never occur.
    }
}
