//! Integers: a range of them as a strategy, and any of them.
//!
//! An integer drawn from a range is, one time in eight, an end of the range or one of 0, 1 and
//! -1 that the range holds; otherwise any integer of the range, each as likely. Any integer of a
//! type is drawn so from the whole type half of the time, and otherwise has a random number of
//! leading zeros, or ones if negative: small magnitudes are as likely as large ones.

use super::arbitrary::Arbitrary;
use super::strategy::{Strategy, chance, coin};
use super::test_runner::{Reason, Rng, TestRng};
use std::fmt::Debug;
use std::ops::{Range, RangeInclusive};

/// An integer type of at most 64 bits, as the 64 bits of its two's complement.
trait Integer: Copy + PartialOrd + Debug {
    /// The value's bits, a negative value's sign carried up to bit 63.
    fn to_bits(self) -> u64;

    /// The value whose bits are the low bits of `bits`.
    fn from_bits(bits: u64) -> Self;

    /// The least value of the type.
    fn least() -> Self;

    /// The greatest value of the type.
    fn greatest() -> Self;
}

/// A value from `low` to `high`, both included.
fn between<T: Integer>(rng: &mut TestRng, low: T, high: T) -> T {
    if chance(rng, 8) {
        // 0, 1 and -1 (the greatest value of a type without a sign), where the range has them.
        let edge = match rng.below(5) {
            0 => low,
            1 => high,
            2 => T::from_bits(0),
            3 => T::from_bits(1),
            _ => T::from_bits(u64::MAX),
        };
        if low <= edge && edge <= high {
            return edge;
        }
        return if coin(rng) { low } else { high };
    }
    let width = high.to_bits().wrapping_sub(low.to_bits());
    let offset = if width == u64::MAX {
        rng.next_u64()
    } else {
        rng.below(width + 1)
    };
    T::from_bits(low.to_bits().wrapping_add(offset))
}

/// Any value of the type.
fn any_integer<T: Integer>(rng: &mut TestRng) -> T {
    if coin(rng) {
        return between(rng, T::least(), T::greatest());
    }
    let magnitude = rng.next_u64() >> rng.below(64);
    // The bits of a negative number mean a large one in a type without a sign, and too many
    // bits lose their sign in a narrow type; both are values of the type all the same.
    T::from_bits(if coin(rng) { magnitude } else { !magnitude })
}

macro_rules! integers {
    ($($integer:ident)+) => {$(
        impl Integer for $integer {
            fn to_bits(self) -> u64 {
                const SIZE: usize = std::mem::size_of::<$integer>();
                let bytes = self.to_le_bytes();
                // Only a type with a sign has a least value whose top bit is set.
                let negative =
                    bytes[SIZE - 1] >= 0x80 && <$integer>::MIN.to_le_bytes()[SIZE - 1] >= 0x80;
                let mut wide = [if negative { 0xff } else { 0 }; 8];
                wide[..SIZE].copy_from_slice(&bytes);
                u64::from_le_bytes(wide)
            }

            fn from_bits(bits: u64) -> Self {
                const SIZE: usize = std::mem::size_of::<$integer>();
                let mut bytes = [0; SIZE];
                bytes.copy_from_slice(&bits.to_le_bytes()[..SIZE]);
                <$integer>::from_le_bytes(bytes)
            }

            fn least() -> Self {
                <$integer>::MIN
            }

            fn greatest() -> Self {
                <$integer>::MAX
            }
        }

        impl Strategy for Range<$integer> {
            type Value = $integer;

            /// # Panics
            ///
            /// If the range is empty.
            fn generate(&self, rng: &mut TestRng) -> Result<$integer, Reason> {
                assert!(
                    self.start < self.end,
                    "proptest shim: the range {:?} is empty",
                    self
                );
                let last = <$integer>::from_bits(self.end.to_bits().wrapping_sub(1));
                Ok(between(rng, self.start, last))
            }
        }

        impl Strategy for RangeInclusive<$integer> {
            type Value = $integer;

            /// # Panics
            ///
            /// If the range is empty.
            fn generate(&self, rng: &mut TestRng) -> Result<$integer, Reason> {
                assert!(
                    self.start() <= self.end(),
                    "proptest shim: the range {:?} is empty",
                    self
                );
                Ok(between(rng, *self.start(), *self.end()))
            }
        }

        impl Arbitrary for $integer {
            fn arbitrary(rng: &mut TestRng) -> Self {
                any_integer(rng)
            }
        }
    )+};
}

integers! { u8 u16 u32 u64 usize i8 i16 i32 i64 isize }
