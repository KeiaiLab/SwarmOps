//! Hex encoding and decoding of bytes, lowercase out and either case in: the part of the `hex`
//! crate's interface that SwarmOps calls, with that crate's errors.

use std::fmt;

/// Why a string is not the hex of the bytes asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FromHexError {
    /// A character that is no hex digit, and the index of its byte.
    #[non_exhaustive]
    InvalidHexCharacter {
        /// The character.
        c: char,
        /// The index of its byte in the string.
        index: usize,
    },
    /// The string has an odd number of digits.
    OddLength,
    /// The string does not hold as many bytes as the buffer takes, or the buffer is not twice
    /// as long as the bytes to encode.
    InvalidStringLength,
}

impl fmt::Display for FromHexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::InvalidHexCharacter { c, index } => {
                write!(f, "Invalid character {c:?} at position {index}")
            }
            Self::OddLength => f.write_str("Odd number of digits"),
            Self::InvalidStringLength => f.write_str("Invalid string length"),
        }
    }
}

impl std::error::Error for FromHexError {}

const DIGITS: &[u8; 16] = b"0123456789abcdef";

fn digit(byte: u8, index: usize) -> Result<u8, FromHexError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(FromHexError::InvalidHexCharacter {
            c: char::from(byte),
            index,
        }),
    }
}

/// The lowercase hex of `data`, two digits a byte.
pub fn encode<T: AsRef<[u8]>>(data: T) -> String {
    let bytes = data.as_ref();
    let mut out = String::with_capacity(2 * bytes.len());
    for &byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0F)]));
    }
    out
}

/// Writes the lowercase hex of `input` over `output`, which must be twice as long.
pub fn encode_to_slice<T: AsRef<[u8]>>(input: T, output: &mut [u8]) -> Result<(), FromHexError> {
    let bytes = input.as_ref();
    if bytes.len().checked_mul(2) != Some(output.len()) {
        return Err(FromHexError::InvalidStringLength);
    }
    let mut i = 0;
    while i < bytes.len() {
        output[2 * i] = DIGITS[usize::from(bytes[i] >> 4)];
        output[2 * i + 1] = DIGITS[usize::from(bytes[i] & 0x0F)];
        i += 1;
    }
    Ok(())
}

/// The bytes that `data` is the hex of, in either case.
pub fn decode<T: AsRef<[u8]>>(data: T) -> Result<Vec<u8>, FromHexError> {
    let digits = data.as_ref();
    if digits.len() % 2 != 0 {
        return Err(FromHexError::OddLength);
    }
    let mut out = Vec::with_capacity(digits.len() / 2);
    let mut i = 0;
    while i < digits.len() {
        out.push(digit(digits[i], i)? << 4 | digit(digits[i + 1], i + 1)?);
        i += 2;
    }
    Ok(out)
}

/// Writes the bytes that `data` is the hex of over `out`, which must be half as long. On an
/// error, `out` holds the bytes before the bad digit.
pub fn decode_to_slice<T: AsRef<[u8]>>(data: T, out: &mut [u8]) -> Result<(), FromHexError> {
    let digits = data.as_ref();
    if digits.len() % 2 != 0 {
        return Err(FromHexError::OddLength);
    }
    if digits.len() / 2 != out.len() {
        return Err(FromHexError::InvalidStringLength);
    }
    let mut i = 0;
    while i < out.len() {
        out[i] = digit(digits[2 * i], 2 * i)? << 4 | digit(digits[2 * i + 1], 2 * i + 1)?;
        i += 1;
    }
    Ok(())
}
