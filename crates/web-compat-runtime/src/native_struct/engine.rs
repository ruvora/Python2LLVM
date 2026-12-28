//! Standalone packing engine for a scoped CPython 3.14.8 `_struct` provider.
//! The caller supplies values after implementing Python's conversion protocols.
use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};
use std::{
    borrow::Borrow,
    ffi::{c_double, c_float, c_int, c_long, c_longlong, c_short, c_void},
    fmt,
    mem::{align_of, size_of},
    ops::Range,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Integer(BigInt),
    Float(f64),
    Bool(bool),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    EmbeddedNull,
    BadCode(u8),
    UnsupportedCode(u8),
    InvalidLayout,
    MissingCode,
    SizeOverflow,
    Allocation,
    WrongItemCount { expected: usize, actual: usize },
    WrongBufferSize { expected: usize },
    ExpectedInteger,
    ExpectedFloat,
    ExpectedBytes(u8),
    ExpectedSingleByte,
    IntegerRange { code: u8, min: i128, max: i128 },
    PointerRange,
    FloatOverflow,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::EmbeddedNull => f.write_str("embedded null character"),
            Self::BadCode(_) => f.write_str("bad char in struct format"),
            Self::UnsupportedCode(code) => write!(f, "struct format '{}' is unsupported", char::from(code)),
            Self::InvalidLayout => f.write_str("invalid stored struct format layout"),
            Self::MissingCode => f.write_str("repeat count given without format specifier"),
            Self::SizeOverflow => f.write_str("total struct size too long"),
            Self::Allocation => f.write_str("struct data exceeds available native memory"),
            Self::WrongItemCount { expected, actual } => {
                write!(f, "pack expected {expected} items for packing (got {actual})")
            }
            Self::WrongBufferSize { expected } => write!(f, "unpack requires a buffer of {expected} bytes"),
            Self::ExpectedInteger => f.write_str("required argument is not an integer"),
            Self::ExpectedFloat => f.write_str("required argument is not a float"),
            Self::ExpectedBytes(code) => write!(f, "argument for '{}' must be a bytes object", char::from(code)),
            Self::ExpectedSingleByte => f.write_str("char format requires a bytes object of length 1"),
            Self::IntegerRange { code, min, max } => {
                write!(f, "'{}' format requires {min} <= number <= {max}", char::from(code))
            }
            Self::PointerRange => f.write_str("int too large to convert"),
            Self::FloatOverflow => f.write_str("float too large to pack with f format"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Pad,
    Signed,
    Unsigned,
    Pointer,
    Bool,
    Float32,
    Float64,
    Char,
    Bytes,
    Pascal,
}

#[derive(Clone, Copy, Debug)]
struct Field {
    code: u8,
    kind: Kind,
    offset: usize,
    width: usize,
    repeat: usize,
}

#[derive(Clone, Debug)]
pub struct Format {
    little_endian: bool,
    byte_size: usize,
    value_count: usize,
    fields: Vec<Field>,
}

const MAX_SIZE: usize = isize::MAX as usize;

fn scalar<T>(kind: Kind, standard_width: usize, native: bool) -> (Kind, usize, usize) {
    if native {
        (kind, size_of::<T>(), align_of::<T>())
    } else {
        (kind, standard_width, 1)
    }
}

fn definition(code: u8, native: bool) -> Result<(Kind, usize, usize), Error> {
    let integer = if code.is_ascii_uppercase() { Kind::Unsigned } else { Kind::Signed };
    Ok(match code {
        b'x' => (Kind::Pad, 1, 1),
        b'c' => (Kind::Char, 1, 1),
        b's' => (Kind::Bytes, 1, 1),
        b'p' => (Kind::Pascal, 1, 1),
        b'?' => scalar::<bool>(Kind::Bool, 1, native),
        b'b' | b'B' => scalar::<i8>(integer, 1, native),
        b'h' | b'H' => scalar::<c_short>(integer, 2, native),
        b'i' | b'I' => scalar::<c_int>(integer, 4, native),
        b'l' | b'L' => scalar::<c_long>(integer, 4, native),
        b'q' | b'Q' => scalar::<c_longlong>(integer, 8, native),
        b'n' if native => scalar::<isize>(Kind::Signed, 0, true),
        b'N' if native => scalar::<usize>(Kind::Unsigned, 0, true),
        b'P' if native => scalar::<*const c_void>(Kind::Pointer, 0, true),
        b'f' => scalar::<c_float>(Kind::Float32, 4, native),
        b'd' => scalar::<c_double>(Kind::Float64, 8, native),
        b'e' | b'F' | b'D' => return Err(Error::UnsupportedCode(code)),
        _ => return Err(Error::BadCode(code)),
    })
}

impl Format {
    pub fn parse(format: &[u8]) -> Result<Self, Error> {
        if format.contains(&0) {
            return Err(Error::EmbeddedNull);
        }
        let host_is_little = cfg!(target_endian = "little");
        let (native, little_endian, directives) = match format {
            [b'@', rest @ ..] => (true, host_is_little, rest),
            [b'=', rest @ ..] => (false, host_is_little, rest),
            [b'<', rest @ ..] => (false, true, rest),
            [b'>' | b'!', rest @ ..] => (false, false, rest),
            _ => (true, host_is_little, format),
        };
        let mut plan = Self { little_endian, byte_size: 0, value_count: 0, fields: Vec::new() };
        let mut input = directives.iter().copied().peekable();
        while let Some(first) = input.next() {
            if matches!(first, b' ' | b'\t'..=b'\r') {
                continue;
            }
            let (count, code) = if first.is_ascii_digit() {
                let mut count = usize::from(first - b'0');
                while let Some(digit) = input.next_if(u8::is_ascii_digit) {
                    let digit = usize::from(digit - b'0');
                    if count > (MAX_SIZE - digit) / 10 {
                        return Err(Error::SizeOverflow);
                    }
                    count = count * 10 + digit;
                }
                (count, input.next().ok_or(Error::MissingCode)?)
            } else {
                (1, first)
            };
            let (kind, width, alignment) = definition(code, native)?;
            let padding = (alignment - plan.byte_size % alignment) % alignment;
            let offset = plan.byte_size.checked_add(padding).filter(|offset| *offset <= MAX_SIZE)
                .ok_or(Error::SizeOverflow)?;
            if count > (MAX_SIZE - offset) / width {
                return Err(Error::SizeOverflow);
            }
            plan.byte_size = offset + count * width;

            let (repeat, width) = match kind {
                Kind::Pad => continue,
                Kind::Bytes | Kind::Pascal => (1, count),
                _ if count == 0 => continue,
                _ => (count, width),
            };
            if repeat > MAX_SIZE - plan.value_count {
                return Err(Error::SizeOverflow);
            }
            plan.value_count += repeat;
            plan.fields.try_reserve(1).map_err(|_| Error::Allocation)?;
            plan.fields.push(Field { code, kind, offset, width, repeat });
        }
        Ok(plan)
    }

    pub fn size(&self) -> usize {
        self.byte_size
    }

    fn items(&self) -> impl Iterator<Item = (&Field, Range<usize>)> {
        self.fields.iter().flat_map(|field| {
            (0..field.repeat).map(move |index| {
                let start = field.offset + index * field.width;
                (field, start..start + field.width)
            })
        })
    }

    pub(super) fn pack_with<V: Borrow<Value>, E>(
        &self,
        count: usize,
        mut next_value: impl FnMut(usize, u8) -> Result<V, E>,
        error: impl Fn(Error) -> E,
    ) -> Result<Vec<u8>, E> {
        if count != self.value_count {
            return Err(error(Error::WrongItemCount { expected: self.value_count, actual: count }));
        }
        let mut output = Vec::new();
        output.try_reserve_exact(self.byte_size).map_err(|_| error(Error::Allocation))?;
        output.resize(self.byte_size, 0);
        for (index, (field, bytes)) in self.items().enumerate() {
            let value = next_value(index, field.code)?;
            pack_value(field, value.borrow(), &mut output[bytes], self.little_endian).map_err(&error)?;
        }
        Ok(output)
    }

    pub fn unpack(&self, input: &[u8]) -> Result<Vec<Value>, Error> {
        if input.len() != self.byte_size {
            return Err(Error::WrongBufferSize { expected: self.byte_size });
        }
        let mut values = Vec::new();
        values.try_reserve_exact(self.value_count).map_err(|_| Error::Allocation)?;
        for (field, bytes) in self.items() {
            values.push(unpack_value(field, &input[bytes], self.little_endian)?);
        }
        Ok(values)
    }

    // The native object retains this compiled layout in a private traced
    // bytes slot. Store fixed-width numbers so restoration never reparses
    // the Python format string or depends on Rust struct padding.
    pub(super) fn store_layout(&self) -> Result<Vec<u8>, Error> {
        let length = self.fields.len().checked_mul(25).and_then(|n| n.checked_add(17))
            .ok_or(Error::Allocation)?;
        let mut layout = Vec::new();
        layout.try_reserve_exact(length).map_err(|_| Error::Allocation)?;
        layout.push(u8::from(self.little_endian));
        for number in [self.byte_size, self.value_count] {
            layout.extend_from_slice(&(number as u64).to_le_bytes());
        }
        for field in &self.fields {
            layout.push(field.code);
            for number in [field.offset, field.width, field.repeat] {
                layout.extend_from_slice(&(number as u64).to_le_bytes());
            }
        }
        Ok(layout)
    }

    pub(super) fn restore_layout(layout: &[u8]) -> Result<Self, Error> {
        if layout.len() < 17 || layout[0] > 1 || (layout.len() - 17) % 25 != 0 {
            return Err(Error::InvalidLayout);
        }
        let number = |bytes: &[u8]| {
            usize::try_from(u64::from_le_bytes(bytes.try_into().map_err(|_| Error::InvalidLayout)?))
                .ok().filter(|number| *number <= MAX_SIZE).ok_or(Error::InvalidLayout)
        };
        let byte_size = number(&layout[1..9])?;
        let value_count = number(&layout[9..17])?;
        let mut fields = Vec::new();
        fields.try_reserve_exact((layout.len() - 17) / 25).map_err(|_| Error::Allocation)?;
        let mut end = 0;
        let mut count = 0usize;
        for item in layout[17..].chunks_exact(25) {
            let code = item[0];
            let (kind, _, _) = definition(code, true).map_err(|_| Error::InvalidLayout)?;
            let offset = number(&item[1..9])?;
            let width = number(&item[9..17])?;
            let repeat = number(&item[17..25])?;
            let valid_width = match kind {
                Kind::Pad => false,
                Kind::Bytes | Kind::Pascal => repeat == 1,
                Kind::Char | Kind::Bool => width == 1,
                Kind::Float32 => width == 4,
                Kind::Float64 => width == 8,
                Kind::Signed | Kind::Unsigned | Kind::Pointer => matches!(width, 1 | 2 | 4 | 8),
            };
            if repeat == 0 || offset < end || !valid_width {
                return Err(Error::InvalidLayout);
            }
            end = width.checked_mul(repeat).and_then(|n| offset.checked_add(n))
                .filter(|end| *end <= byte_size).ok_or(Error::InvalidLayout)?;
            count = count.checked_add(repeat).ok_or(Error::InvalidLayout)?;
            fields.push(Field { code, kind, offset, width, repeat });
        }
        if count != value_count {
            return Err(Error::InvalidLayout);
        }
        Ok(Self { little_endian: layout[0] == 1, byte_size, value_count, fields })
    }
}

fn write_bits(value: u64, output: &mut [u8], little: bool) {
    let width = output.len();
    if little {
        output.copy_from_slice(&value.to_le_bytes()[..width]);
    } else {
        output.copy_from_slice(&value.to_be_bytes()[8 - width..]);
    }
}

fn read_bits(input: &[u8], little: bool) -> u64 {
    let mut bytes = [0; 8];
    if little {
        bytes[..input.len()].copy_from_slice(input);
        u64::from_le_bytes(bytes)
    } else {
        bytes[8 - input.len()..].copy_from_slice(input);
        u64::from_be_bytes(bytes)
    }
}

fn integer_bits(field: &Field, value: &Value) -> Result<u64, Error> {
    let width = field.width * 8;
    let min = if matches!(field.kind, Kind::Signed | Kind::Pointer) {
        -(1i128 << (width - 1))
    } else {
        0
    };
    let magnitude_bits = width - usize::from(field.kind == Kind::Signed);
    let max = (1i128 << magnitude_bits) - 1;
    let value = match value {
        Value::Integer(value) => value.to_i128(),
        Value::Bool(value) => Some(i128::from(u8::from(*value))),
        _ => return Err(Error::ExpectedInteger),
    };
    match value {
        Some(value) if (min..=max).contains(&value) => Ok(value as u64),
        _ if field.kind == Kind::Pointer => Err(Error::PointerRange),
        _ => Err(Error::IntegerRange { code: field.code, min, max }),
    }
}

fn as_float(value: &Value) -> Result<f64, Error> {
    match value {
        Value::Float(value) => Ok(*value),
        Value::Integer(value) => value.to_f64().filter(|n| n.is_finite()).ok_or(Error::ExpectedFloat),
        Value::Bool(value) => Ok(f64::from(u8::from(*value))),
        Value::Bytes(_) => Err(Error::ExpectedFloat),
    }
}

fn pack_value(field: &Field, value: &Value, output: &mut [u8], little: bool) -> Result<(), Error> {
    let bits = match field.kind {
        Kind::Signed | Kind::Unsigned | Kind::Pointer => integer_bits(field, value)?,
        Kind::Bool => {
            let truth = match value {
                Value::Bool(value) => *value,
                Value::Integer(value) => !value.is_zero(),
                Value::Float(value) => *value != 0.0,
                Value::Bytes(value) => !value.is_empty(),
            };
            u64::from(truth)
        }
        Kind::Float32 => {
            let value = as_float(value)?;
            let narrow = value as f32;
            if value.is_finite() && narrow.is_infinite() {
                return Err(Error::FloatOverflow);
            }
            u64::from(narrow.to_bits())
        }
        Kind::Float64 => as_float(value)?.to_bits(),
        Kind::Char => match value {
            Value::Bytes(bytes) if bytes.len() == 1 => u64::from(bytes[0]),
            _ => return Err(Error::ExpectedSingleByte),
        },
        Kind::Bytes | Kind::Pascal => {
            let Value::Bytes(bytes) = value else { return Err(Error::ExpectedBytes(field.code)) };
            if field.kind == Kind::Pascal {
                if let Some((prefix, contents)) = output.split_first_mut() {
                    let length = contents.len().min(bytes.len());
                    *prefix = length.min(255) as u8;
                    contents[..length].copy_from_slice(&bytes[..length]);
                }
            } else {
                let length = output.len().min(bytes.len());
                output[..length].copy_from_slice(&bytes[..length]);
            }
            return Ok(());
        }
        Kind::Pad => unreachable!("padding has no pack item"),
    };
    write_bits(bits, output, little);
    Ok(())
}

fn unpack_value(field: &Field, input: &[u8], little: bool) -> Result<Value, Error> {
    let byte_item = match field.kind {
        Kind::Char | Kind::Bytes => Some(input),
        Kind::Pascal => Some(input.split_first().map_or(&[][..], |(prefix, rest)| {
            &rest[..usize::from(*prefix).min(rest.len())]
        })),
        _ => None,
    };
    if let Some(input) = byte_item {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(input.len()).map_err(|_| Error::Allocation)?;
        bytes.extend_from_slice(input);
        return Ok(Value::Bytes(bytes));
    }
    let bits = read_bits(input, little);
    Ok(match field.kind {
        Kind::Signed => {
            let extend = 64 - field.width * 8;
            Value::Integer(BigInt::from(((bits << extend) as i64) >> extend))
        }
        Kind::Unsigned | Kind::Pointer => Value::Integer(BigInt::from(bits)),
        Kind::Bool => Value::Bool(bits != 0),
        Kind::Float32 => Value::Float(f64::from(f32::from_bits(bits as u32))),
        Kind::Float64 => Value::Float(f64::from_bits(bits)),
        _ => unreachable!("padding and byte fields are handled separately"),
    })
}
