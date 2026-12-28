use super::ComplexValue;
use crate::{RuntimeError, RuntimeResult, format_float};

pub(super) fn parse(source: &str) -> RuntimeResult<ComplexValue> {
    let malformed = || RuntimeError::ValueError("complex() arg is a malformed string".into());
    let normalized = source
        .chars()
        .map(|character| {
            if let Some(digit) = crate::strings::decimal_digit(character) {
                return char::from(b'0' + digit as u8);
            }
            if character.is_whitespace() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>();
    let mut text = normalized.trim();
    if let Some(inner) = text.strip_prefix('(') {
        text = inner.strip_suffix(')').ok_or_else(malformed)?.trim();
    }
    let result = if let Some(body) = text.strip_suffix(['j', 'J']) {
        let bytes = body.as_bytes();
        let separator = (1..bytes.len()).find(|&index| {
            matches!(bytes[index], b'+' | b'-') && !matches!(bytes[index - 1], b'e' | b'E')
        });
        let (real, imaginary) = match separator {
            Some(index) => {
                let (real, imaginary) = body.split_at(index);
                (number(real).ok_or_else(malformed)?, imaginary)
            }
            None => (0.0, body),
        };
        let imag = match imaginary {
            "" | "+" => 1.0,
            "-" => -1.0,
            text => number(text).ok_or_else(malformed)?,
        };
        ComplexValue { real, imag }
    } else {
        ComplexValue {
            real: number(text).ok_or_else(malformed)?,
            imag: 0.0,
        }
    };
    Ok(result)
}

fn number(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    if bytes.iter().enumerate().any(|(index, byte)| {
        *byte == b'_'
            && (index == 0
                || index + 1 == bytes.len()
                || !bytes[index - 1].is_ascii_digit()
                || !bytes[index + 1].is_ascii_digit())
    }) {
        return None;
    }
    if text.contains('_') {
        text.replace('_', "").parse().ok()
    } else {
        text.parse().ok()
    }
}

fn component(value: f64) -> String {
    let mut text = format_float(value);
    if text.ends_with(".0") {
        text.truncate(text.len() - 2);
    }
    text
}

pub(super) fn repr(value: ComplexValue) -> String {
    if value.real.to_bits() == 0 {
        return format!("{}j", component(value.imag));
    }
    let negative = value.imag.is_sign_negative() && !value.imag.is_nan();
    let sign = if negative { '-' } else { '+' };
    format!(
        "({}{sign}{}j)",
        component(value.real),
        component(value.imag.abs())
    )
}
