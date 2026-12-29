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

    fn zeros(&mut self, count: usize) {
        self.append(&b"0000000000000000"[..count]);
    }
}

fn format(value: f64) -> Token {
    let mut buffer = zmij::Buffer::new();
    let shortest = buffer.format_finite(value);
    let (sign, magnitude) = match shortest.strip_prefix('-') {
        Some(magnitude) => (&b"-"[..], magnitude),
        None => (&b""[..], shortest),
    };
    let (mantissa, exponent) = magnitude.split_once('e').map_or((magnitude, 0), |(m, e)| {
        (m, e.parse::<i32>().expect("finite float exponent"))
    });
    let point = mantissa.find('.').unwrap_or(mantissa.len());
    let mut digits = [0_u8; CAPACITY];
    let mut count = 0;
    for digit in mantissa.bytes().filter(|&byte| byte != b'.') {
        digits[count] = digit;
        count += 1;
    }
    let mut out = Token::default();
    out.append(sign);
    let Some(first) = digits[..count].iter().position(|&digit| digit != b'0') else {
        out.append(b"0.0");
        return out;
    };
    let last = digits[..count].iter().rposition(|&digit| digit != b'0').unwrap();
    let digits = &digits[first..=last];
    let power = exponent + point as i32 - first as i32 - 1;
    if !(-4..16).contains(&power) {
        out.append(&digits[..1]);
        if digits.len() > 1 {
            out.append(b".");
            out.append(&digits[1..]);
        }
        out.append(if power < 0 { b"e-" } else { b"e+" });
        let exponent = power.unsigned_abs();
        if exponent >= 100 {
            out.append(&[b'0' + (exponent / 100) as u8]);
        }
        out.append(&[b'0' + (exponent / 10 % 10) as u8, b'0' + (exponent % 10) as u8]);
    } else if power < 0 {
        out.append(b"0.");
        out.zeros((-power - 1) as usize);
        out.append(digits);
    } else {
        let point = power as usize + 1;
        if point < digits.len() {
            out.append(&digits[..point]);
            out.append(b".");
            out.append(&digits[point..]);
        } else {
            out.append(digits);
            out.zeros(point - digits.len());
            out.append(b".0");
        }
    }
    out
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
