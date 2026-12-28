//! Native binascii data core. No Python interpreter/VM.
//! Wire semantics follow CPython v3.14.8 Modules/binascii.c and
//! Python/pystrhex.c (Python Software Foundation License Version 2).
//! The parent native_binascii module performs actual buffer/argument
//! conversions and raises the actual per-module exception class.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// Raise the actual binascii.Error subclass of ValueError.
    Binascii,
    /// An explicit native allocation boundary, not a fabricated binascii.Error.
    Resource,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}
fn error(message: impl Into<String>) -> Error { Error {kind: ErrorKind::Binascii, message: message.into()} }
fn resource() -> Error { Error {kind: ErrorKind::Resource, message: "native binascii output allocation is unavailable".into()} }
fn buffer(capacity: usize) -> Result<Vec<u8>, Error> {
    let mut output = Vec::new();
    output.try_reserve_exact(capacity).map_err(|_| resource())?;
    Ok(output)
}

fn base64_digit(byte: u8) -> Option<u8> {
    Some(match byte {
        b'A'..=b'Z' => byte - b'A', b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52, b'+' => 62, b'/' => 63,
        _ => return None,
    })
}

/// Decode CPython 3.14.8 Base64, including its exact error-check order.
/// No normalization/filtering pass may precede this loop: padding and invalid
/// byte positions decide which diagnostic wins in strict mode.
pub fn a2b_base64(input: &[u8], strict_mode: bool) -> Result<Vec<u8>, Error> {
    let capacity = input.len().checked_add(3).and_then(|n| (n / 4).checked_mul(3)).ok_or_else(resource)?;
    let mut output = buffer(capacity)?;
    let (mut position, mut left, mut pads) = (0usize, 0u8, 0usize);
    for (index, &byte) in input.iter().enumerate() {
        if byte == b'=' {
            pads += 1;
            if position >= 2 && position + pads <= 4 { continue; }
            if !strict_mode { continue; }
            if position == 1 { break; }
            return Err(error(if position == 0 && index == 0 {
                "Leading padding not allowed"
            } else {
                "Excess padding not allowed"
            }));
        }
        let Some(value) = base64_digit(byte) else {
            if strict_mode { return Err(error("Only base64 data is allowed")); }
            continue;
        };
        if pads != 0 && strict_mode {
            return Err(error(if position + pads == 4 {
                "Excess data after padding"
            } else {
                "Discontinuous padding not allowed"
            }));
        }
        pads = 0;
        match position {
            0 => { position = 1; left = value; }
            1 => { position = 2; output.push((left << 2) | (value >> 4)); left = value & 15; }
            2 => { position = 3; output.push((left << 4) | (value >> 2)); left = value & 3; }
            3 => { position = 0; output.push((left << 6) | value); left = 0; }
            _ => unreachable!(),
        }
    }
    if position == 1 {
        return Err(error(format!("Invalid base64-encoded string: number of data characters ({}) cannot be 1 more than a multiple of 4", output.len() / 3 * 4 + 1)));
    }
    if position != 0 && position + pads < 4 { return Err(error("Incorrect padding")); }
    Ok(output)
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub fn b2a_base64(input: &[u8], newline: bool) -> Result<Vec<u8>, Error> {
    if input.len() > (isize::MAX as usize - 3) / 2 { return Err(error("Too much data for base64 line")); }
    let capacity = input.len().checked_add(2).and_then(|n| (n / 3).checked_mul(4))
        .and_then(|n| n.checked_add(usize::from(newline))).ok_or_else(resource)?;
    let mut output = buffer(capacity)?;
    for group in input.chunks(3) {
        let first = group[0];
        output.push(BASE64[(first >> 2) as usize]);
        match group {
            [_, second, third] => {
                let (second, third) = (*second, *third);
                output.push(BASE64[(((first & 3) << 4) | (second >> 4)) as usize]);
                output.push(BASE64[(((second & 15) << 2) | (third >> 6)) as usize]);
                output.push(BASE64[(third & 63) as usize]);
            }
            [_, second] => {
                let second = *second;
                output.push(BASE64[(((first & 3) << 4) | (second >> 4)) as usize]);
                output.push(BASE64[((second & 15) << 2) as usize]); output.push(b'=');
            }
            [_] => {
                output.push(BASE64[((first & 3) << 4) as usize]); output.extend_from_slice(b"==");
            }
            _ => unreachable!(),
        }
    }
    if newline { output.push(b'\n'); }
    Ok(output)
}

const HEX: &[u8; 16] = b"0123456789abcdef";
/// sep has already undergone Python's actual length/type conversion. A byte
/// separator need not be ASCII; Latin-1 Unicode separators are also accepted
/// by the pinned CP bytes-returning implementation.
pub fn hexlify(input: &[u8], sep: Option<u8>, bytes_per_sep: i32) -> Result<Vec<u8>, Error> {
    let group = i64::from(bytes_per_sep).unsigned_abs() as usize;
    let separators = if sep.is_some() && group != 0 && !input.is_empty() { (input.len() - 1) / group } else { 0 };
    let capacity = input.len().checked_mul(2).and_then(|n| n.checked_add(separators)).ok_or_else(resource)?;
    let mut output = buffer(capacity)?;
    for (index, &byte) in input.iter().enumerate() {
        if index != 0 && group != 0 {
            let boundary = if bytes_per_sep < 0 { index % group == 0 } else { (input.len() - index) % group == 0 };
            if boundary { if let Some(sep) = sep { output.push(sep); } }
        }
        output.push(HEX[(byte >> 4) as usize]); output.push(HEX[(byte & 15) as usize]);
    }
    Ok(output)
}
fn hex_digit(byte: u8) -> Option<u8> {
    Some(match byte { b'0'..=b'9' => byte - b'0', b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10, _ => return None })
}
pub fn unhexlify(input: &[u8]) -> Result<Vec<u8>, Error> {
    // CP checks odd length before inspecting whether any digit is valid.
    if input.len() % 2 != 0 { return Err(error("Odd-length string")); }
    let mut output = buffer(input.len() / 2)?;
    for pair in input.chunks_exact(2) {
        let top = hex_digit(pair[0]).ok_or_else(|| error("Non-hexadecimal digit found"))?;
        let bottom = hex_digit(pair[1]).ok_or_else(|| error("Non-hexadecimal digit found"))?;
        output.push((top << 4) | bottom);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standard_encoding_and_hex_grouping_are_actual_byte_operations() {
        assert_eq!(b2a_base64(b"", true).unwrap(), b"\n");
        assert_eq!(b2a_base64(b"abcde", false).unwrap(), b"YWJjZGU=");
        assert_eq!(a2b_base64(b"YWJjZGU=", true).unwrap(), b"abcde");
        // The pinned 3.14.8 decoder continues permissive input through pads;
        // silently using the older stop-at-first-padding algorithm is wrong.
        assert_eq!(a2b_base64(b"YQ==Yg==", false).unwrap(), [0x61, 0x06, 0x20]);
        assert_eq!(hexlify(b"abcde", Some(b':'), 2).unwrap(), b"61:6263:6465");
        assert_eq!(hexlify(b"abcde", Some(b':'), -2).unwrap(), b"6162:6364:65");
        assert_eq!(hexlify(b"ab", Some(0xff), 1).unwrap(), b"61\xff62");
        assert_eq!(unhexlify(b"00fF81").unwrap(), [0, 255, 129]);
    }
    #[test]
    fn padding_and_hex_failures_retain_their_actual_diagnostic_order() {
        for (input, expected) in [
            (&b"="[..], "Leading padding not allowed"),
            (&b"AA==="[..], "Excess padding not allowed"),
            (&b"AA=A"[..], "Discontinuous padding not allowed"),
            (&b"AA==A"[..], "Excess data after padding"),
            (&b"AA==\n"[..], "Only base64 data is allowed"),
        ] {
            assert_eq!(a2b_base64(input, true), Err(error(expected)));
        }
        assert_eq!(unhexlify(b"zz!"), Err(error("Odd-length string")));
        assert_eq!(unhexlify(b"zz"), Err(error("Non-hexadecimal digit found")));
    }
}
