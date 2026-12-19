//! Base64 with the standard alphabet and canonical padding: the part of the `base64` crate's
//! interface that SwarmOps calls, the `STANDARD` engine's `encode` and `decode`, with that crate's
//! errors.

use std::fmt;

/// Why a string is not the standard base64 of any bytes. The crate names each variant with
/// `Invalid` before the name here, and `Debug` writes the crate's names.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeError {
    /// A byte that is no symbol of the alphabet, or a padding byte where none may stand: its
    /// offset and the byte. The crate's `InvalidByte`.
    Byte(usize, u8),
    /// The last group holds fewer than two symbols: the offset where the next was due. The
    /// crate's `InvalidLength`.
    Length(usize),
    /// The last symbol carries bits that belong to no whole byte: its offset and the byte. The
    /// crate's `InvalidLastSymbol`.
    LastSymbol(usize, u8),
    /// The padding does not fill the last group to four bytes. The crate's `InvalidPadding`.
    Padding,
}

impl fmt::Debug for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Byte(index, byte) => f
                .debug_tuple("InvalidByte")
                .field(index)
                .field(byte)
                .finish(),
            Self::Length(len) => f.debug_tuple("InvalidLength").field(len).finish(),
            Self::LastSymbol(index, byte) => f
                .debug_tuple("InvalidLastSymbol")
                .field(index)
                .field(byte)
                .finish(),
            Self::Padding => f.write_str("InvalidPadding"),
        }
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Byte(index, byte) => write!(f, "Invalid symbol {byte}, offset {index}."),
            Self::Length(len) => write!(f, "Invalid input length: {len}"),
            Self::LastSymbol(index, byte) => {
                write!(f, "Invalid last symbol {byte}, offset {index}.")
            }
            Self::Padding => f.write_str("Invalid padding"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// An encoder and decoder of base64.
pub trait Engine {
    /// The base64 of `input`.
    fn encode<T: AsRef<[u8]>>(&self, input: T) -> String;

    /// The bytes that `input` is the base64 of.
    fn decode<T: AsRef<[u8]>>(&self, input: T) -> Result<Vec<u8>, DecodeError>;
}

/// The engines.
pub mod engine {
    /// The engines that take an alphabet and a padding rule.
    pub mod general_purpose {
        /// The engine of the standard alphabet with padding: it writes the padding, and reads
        /// only input whose padding is whole and whose last symbol has no stray bits.
        #[derive(Clone, Copy, Debug)]
        #[non_exhaustive]
        pub struct GeneralPurpose;

        /// The standard alphabet, padded.
        pub const STANDARD: GeneralPurpose = GeneralPurpose;
    }
}

impl Engine for engine::general_purpose::GeneralPurpose {
    fn encode<T: AsRef<[u8]>>(&self, input: T) -> String {
        encode(input.as_ref())
    }

    fn decode<T: AsRef<[u8]>>(&self, input: T) -> Result<Vec<u8>, DecodeError> {
        decode(input.as_ref())
    }
}

const SYMBOLS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const PAD: u8 = b'=';

/// The six bits a symbol stands for, or nothing for a byte outside the alphabet.
fn value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn symbol(word: u32, shift: u32) -> char {
    char::from(SYMBOLS[usize::from((word >> shift).to_le_bytes()[0] & 0x3F)])
}

fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let mut word = 0u32;
        for i in 0..3 {
            word = word << 8 | u32::from(group.get(i).copied().unwrap_or(0));
        }
        out.push(symbol(word, 18));
        out.push(symbol(word, 12));
        out.push(if group.len() > 1 {
            symbol(word, 6)
        } else {
            char::from(PAD)
        });
        out.push(if group.len() > 2 {
            symbol(word, 0)
        } else {
            char::from(PAD)
        });
    }
    out
}

fn decode(input: &[u8]) -> Result<Vec<u8>, DecodeError> {
    let rest = input.len() % 4;
    // A lone trailing byte outside the alphabet, such as a newline, is named before anything
    // else, even a bad byte that stands earlier.
    if rest == 1 {
        let last = input[input.len() - 1];
        if last != PAD && value(last).is_none() {
            return Err(DecodeError::Byte(input.len() - 1, last));
        }
    }
    // The last group, whole or not, is the only one that may hold padding.
    let tail_len = if rest == 0 { input.len().min(4) } else { rest };
    let head = input.len() - tail_len;
    let mut out = Vec::with_capacity(input.len() / 4 * 3 + 3);
    let mut word = 0u32;
    for (at, &byte) in input[..head].iter().enumerate() {
        let bits = value(byte).ok_or(DecodeError::Byte(at, byte))?;
        word = word << 6 | u32::from(bits);
        if at % 4 == 3 {
            out.extend_from_slice(&word.to_be_bytes()[1..]);
            word = 0;
        }
    }

    let mut values = [0u8; 4];
    let mut symbols = 0;
    let mut pads = 0;
    let mut first_pad = 0;
    let mut last_symbol = 0u8;
    for (i, &byte) in input[head..].iter().enumerate() {
        if byte == PAD {
            // Padding stands only after two or three symbols.
            if i < 2 {
                return Err(DecodeError::Byte(head + i, byte));
            }
            if pads == 0 {
                first_pad = i;
            }
            pads += 1;
            continue;
        }
        // A symbol after padding: the error names the first padding byte.
        if pads > 0 {
            return Err(DecodeError::Byte(head + first_pad, PAD));
        }
        last_symbol = byte;
        values[symbols] = value(byte).ok_or(DecodeError::Byte(head + i, byte))?;
        symbols += 1;
    }
    if !input.is_empty() && symbols < 2 {
        return Err(DecodeError::Length(head + symbols));
    }
    if (pads + symbols) % 4 != 0 {
        return Err(DecodeError::Padding);
    }
    let whole_bytes = symbols * 6 / 8;
    let word = u32::from(values[0]) << 26
        | u32::from(values[1]) << 20
        | u32::from(values[2]) << 14
        | u32::from(values[3]) << 8;
    // The bits below the whole bytes must be zero, as an encoder leaves them.
    if word & (u32::MAX >> (whole_bytes * 8)) != 0 {
        return Err(DecodeError::LastSymbol(head + symbols - 1, last_symbol));
    }
    out.extend_from_slice(&word.to_be_bytes()[..whole_bytes]);
    Ok(out)
}
