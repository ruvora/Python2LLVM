//! Format shortest finite binary64 decimals with the service JSON conventions.

const CAPACITY: usize = 32;

#[derive(Default)]
struct Token {
    bytes: [u8; CAPACITY],
    len: usize,
}

impl Token {
    fn append(&mut self, bytes: &[u8]) {
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }
}

fn format(value: f64) -> Token {
    let mut buffer = zmij::Buffer::new();
    let shortest = buffer.format_finite(value);
    let mut out = Token::default();
    let (negative, magnitude) = shortest
        .strip_prefix('-')
        .map_or((false, shortest), |text| (true, text));
    // The pinned f64 formatter uses fixed notation for exponents -5 through
    // 15. CPython uses fixed notation from -4 and pads one-digit exponents.
    if let Some(digits) = magnitude.strip_prefix("0.0000") {
        if negative {
            out.append(b"-");
        }
        let (first, rest) = digits.as_bytes().split_at(1);
        out.append(first);
        if !rest.is_empty() {
            out.append(b".");
            out.append(rest);
        }
        out.append(b"e-05");
    } else if let [prefix @ .., b'e', b'-', digit] = shortest.as_bytes() {
        out.append(prefix);
        out.append(b"e-0");
        out.append(&[*digit]);
    } else {
        out.append(shortest.as_bytes());
    }
    out
}

#[cfg(feature = "service-runtime-http-client")]
pub(crate) fn write_json_float(out: &mut (impl std::io::Write + ?Sized), value: f64) -> std::io::Result<()> {
    let token = format(value);
    out.write_all(&token.bytes[..token.len])
}

/// # Safety
/// The caller passes a finite value and space for at least 32 output bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_native_service_format_float(value: f64, out: *mut u8) -> usize {
    let token = format(value);
    unsafe { out.copy_from_nonoverlapping(token.bytes.as_ptr(), token.len) };
    token.len
}

#[cfg(test)]
mod tests {
    use super::format;

    #[test]
    fn service_exponents_and_signed_zero_match_json() {
        for (value, expected) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (3.25, "3.25"),
            (1e-4, "0.0001"),
            (1e-5, "1e-05"),
            (-4.125e-5, "-4.125e-05"),
            (-1e-6, "-1e-06"),
            (1e-9, "1e-09"),
            (1e-10, "1e-10"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1e100, "1e+100"),
            (f64::from_bits(1), "5e-324"),
            (f64::MAX, "1.7976931348623157e+308"),
        ] {
            let token = format(value);
            assert_eq!(&token.bytes[..token.len], expected.as_bytes());
        }
    }
}
