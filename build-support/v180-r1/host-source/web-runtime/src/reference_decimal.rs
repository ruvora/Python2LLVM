//! Bounded Decimal projection shared by the V177 bridge and V178 guest.
use std::fmt::Write as _;

pub(super) struct Price {
    cents: u64,
    negative_zero: bool,
}

pub(super) fn price_cents(raw: &str) -> Option<Price> {
    if let Some(decimal) = raw.strip_prefix('"').and_then(|raw| raw.strip_suffix('"')) {
        return if decimal.contains(['e', 'E']) { exponent_cents(decimal) } else { decimal_cents(decimal) };
    }
    if !raw.bytes().any(|byte| matches!(byte, b'.' | b'e' | b'E')) {
        let mut price = decimal_cents(raw)?;
        // JSON's integer -0 is the Python integer zero.
        price.negative_zero = false;
        return Some(price);
    }
    let number = raw.parse::<f64>().ok()?;
    if !number.is_finite() || !(0.0..=1e12).contains(&number) {
        return None;
    }
    let scaled = number * 100.0;
    // Use the original spelling at a midpoint only when it is already the
    // shortest round-trip decimal and has no more than 15 significant digits.
    let margin = scaled.max(1.0) * f64::EPSILON * 8.0;
    if (scaled.fract() - 0.5).abs() <= margin {
        let digits = raw.trim_start_matches('-').trim_start_matches(['0', '.'])
            .bytes().filter(u8::is_ascii_digit).count();
        return (digits <= 15 && number.to_string() == raw).then(|| decimal_cents(raw)).flatten();
    }
    Some(Price { cents: scaled.round() as u64, negative_zero: number.is_sign_negative() })
}

fn exponent_cents(value: &str) -> Option<Price> {
    let negative = value.starts_with('-');
    let value = value.strip_prefix(['+', '-']).unwrap_or(value);
    let (mantissa, exponent) = value.split_once(['e', 'E'])?;
    if exponent.len() > 3 {
        return None;
    }
    let exponent = exponent.parse::<i32>().ok()?;
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = whole.bytes().chain(fraction.bytes());
    if !(1..=24).contains(&(whole.len() + fraction.len())) || !digits.clone().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let magnitude = digits.fold(0u128, |sum, digit| sum * 10 + u128::from(digit - b'0'));
    if negative && magnitude != 0 {
        return None;
    }
    let scale = exponent - i32::try_from(fraction.len()).ok()? + 2;
    let cents = if scale >= 0 {
        magnitude.checked_mul(10u128.checked_pow(scale as u32)?)?
    } else {
        let divisor = 10u128.checked_pow(scale.unsigned_abs())?;
        let remainder = magnitude % divisor;
        let quotient = magnitude / divisor;
        let half = divisor / 2;
        quotient + u128::from(remainder > half || (remainder == half && quotient % 2 != 0))
    };
    (cents <= 100_000_000_000_000).then_some(Price { cents: cents as u64, negative_zero: negative })
}

fn decimal_cents(plain: &str) -> Option<Price> {
    let negative = plain.starts_with('-');
    let plain = plain.strip_prefix(['+', '-']).unwrap_or(plain);
    let (whole, fraction) = plain.split_once('.').unwrap_or((plain, ""));
    if whole.is_empty() || whole.len() > 12 || fraction.len() > 12
        || !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if negative && whole.bytes().chain(fraction.bytes()).any(|b| b != b'0') {
        return None;
    }
    let mut digits = fraction.bytes().map(|b| b - b'0');
    let mut cents = whole.parse::<u64>().ok()? * 100
        + u64::from(digits.next().unwrap_or(0)) * 10 + u64::from(digits.next().unwrap_or(0));
    let next = digits.next().unwrap_or(0);
    if next > 5 || (next == 5 && (cents % 2 == 1 || digits.any(|digit| digit != 0))) {
        cents += 1;
    }
    Some(Price { cents, negative_zero: negative })
}

pub(super) fn push_cents(out: &mut String, price: Price) {
    let sign = if price.negative_zero { "-" } else { "" };
    write!(out, "\"{sign}{}.{:02}\"", price.cents / 100, price.cents % 100).expect("String write");
}

