//! Universally unique identifiers: the part of the `uuid` crate's interface that SwarmOps calls,
//! which is parsing, the lowercase hyphenated text and time-ordered version 7 identifiers
//! (RFC 9562).

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// A string is not the text of an identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(());

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid UUID")
    }
}

impl std::error::Error for Error {}

/// An identifier of 128 bits. Its text, also under `Debug`, is the lowercase hyphenated form.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Uuid([u8; 16]);

/// An identifier whose text is the lowercase hyphenated form, like
/// `67e55044-10b1-426f-9247-bb680e5fe0c8`.
#[derive(Clone, Copy, Debug)]
pub struct Hyphenated(Uuid);

/// The time and counter of the last version 7 identifier made.
struct Clock {
    millis: u64,
    counter: u64,
}

static CLOCK: Mutex<Clock> = Mutex::new(Clock {
    millis: 0,
    counter: 0,
});

// The counter takes the twelve bits after the version and the thirty after the variant.
const COUNTER_BITS: u32 = 42;

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The sixteen bytes that thirty-two hex digits, in either case, spell.
fn from_hex(digits: &[u8]) -> Result<Uuid, Error> {
    if digits.len() != 32 {
        return Err(Error(()));
    }
    let mut bytes = [0u8; 16];
    for (i, byte) in bytes.iter_mut().enumerate() {
        match (nibble(digits[2 * i]), nibble(digits[2 * i + 1])) {
            (Some(high), Some(low)) => *byte = high << 4 | low,
            _ => return Err(Error(())),
        }
    }
    Ok(Uuid(bytes))
}

impl Uuid {
    /// The identifier that `input` is the text of: thirty-two hex digits, or the hyphenated
    /// form of thirty-six bytes, bare, in braces or after `urn:uuid:`. Digits and the prefix
    /// may be in either case; nothing may stand before or after.
    pub fn try_parse(input: &str) -> Result<Self, Error> {
        let text = input.as_bytes();
        let body = match text.len() {
            32 => return from_hex(text),
            36 => text,
            38 if text[0] == b'{' && text[37] == b'}' => &text[1..37],
            45 if text[..9].eq_ignore_ascii_case(b"urn:uuid:") => &text[9..],
            _ => return Err(Error(())),
        };
        if [body[8], body[13], body[18], body[23]] != [b'-'; 4] {
            return Err(Error(()));
        }
        let mut digits = [0u8; 32];
        let mut count = 0;
        for (i, &byte) in body.iter().enumerate() {
            if !matches!(i, 8 | 13 | 18 | 23) {
                digits[count] = byte;
                count += 1;
            }
        }
        from_hex(&digits)
    }

    /// The identifier of these bytes.
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// The identifier's bytes.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// The identifier under its lowercase hyphenated text.
    pub fn hyphenated(self) -> Hyphenated {
        Hyphenated(self)
    }

    /// A new version 7 identifier: the Unix time in milliseconds, then a counter that starts at
    /// a random value each millisecond, then random bits. An identifier made later in this
    /// process sorts after every one made before it, also within a millisecond and when the
    /// system clock steps back.
    pub fn now_v7() -> Self {
        let mut random = [0u8; 10];
        File::open("/dev/urandom")
            .and_then(|mut source| source.read_exact(&mut random))
            .expect("/dev/urandom gives random bytes");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0));
        // A fresh counter keeps its top bit clear, which leaves it room to count up.
        let mut seed = [0u8; 8];
        seed[2..].copy_from_slice(&random[..6]);
        let seed = u64::from_be_bytes(seed) >> (48 - (COUNTER_BITS - 1));
        let tail = u32::from_be_bytes([random[6], random[7], random[8], random[9]]);

        let (millis, counter) = {
            let mut clock = CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
            if now > clock.millis {
                clock.millis = now;
                clock.counter = seed;
            } else {
                // The same millisecond, or a clock that stepped back: the last time stays and
                // the counter goes up. A full counter moves the time one millisecond on.
                clock.counter += 1;
                if clock.counter >> COUNTER_BITS != 0 {
                    clock.millis += 1;
                    clock.counter = seed;
                }
            }
            (clock.millis, clock.counter)
        };

        let value = u128::from(millis & 0xFFFF_FFFF_FFFF) << 80
            | 0x7 << 76
            | u128::from(counter >> 30) << 64
            | 0b10 << 62
            | u128::from(counter & 0x3FFF_FFFF) << 32
            | u128::from(tail);
        Self(value.to_be_bytes())
    }
}

impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut text = String::with_capacity(36);
        for (i, &byte) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                text.push('-');
            }
            text.push(char::from(DIGITS[usize::from(byte >> 4)]));
            text.push(char::from(DIGITS[usize::from(byte & 0x0F)]));
        }
        f.write_str(&text)
    }
}

impl fmt::Debug for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for Hyphenated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}
