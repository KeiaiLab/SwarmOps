//! Calls to Linux by descriptor and by path: the part of the `rustix` crate's interface that
//! SwarmOps calls, for x86-64 Linux, under the same paths and names. The system calls are those
//! of Rattle's `std::os::linux`; `kill` and `waitid`, which it does not have, are the C
//! library's, so a program that holds this crate is linked with an image (`process`).

/// Declares a set of flags held in one integer: a type with a constant for each flag, and the
/// few operations on sets that SwarmOps uses.
macro_rules! flags {
    (
        $(#[$meta:meta])*
        $name:ident: $raw:ty {
            $($(#[$flag_meta:meta])* $flag:ident = $value:expr;)*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name($raw);

        impl $name {
            $($(#[$flag_meta])* pub const $flag: Self = Self($value);)*

            /// Every bit that a flag named here has.
            const NAMED: $raw = 0 $(| $value)*;

            /// The set with no flag.
            #[must_use]
            pub const fn empty() -> Self {
                Self(0)
            }

            /// The set as the integer Linux takes.
            #[must_use]
            pub const fn bits(self) -> $raw {
                self.0
            }

            /// The set of the flags named here that `bits` holds; its other bits are dropped.
            #[must_use]
            pub const fn from_bits_truncate(bits: $raw) -> Self {
                Self(bits & Self::NAMED)
            }

            /// The flags of this set and of `other`.
            #[must_use]
            pub const fn union(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }

            /// Whether the set holds every flag of `other`.
            #[must_use]
            pub const fn contains(self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }
        }

        impl std::ops::BitOr for $name {
            type Output = Self;

            fn bitor(self, other: Self) -> Self {
                self.union(other)
            }
        }
    };
}

mod call;
pub mod fs;
pub mod io;
pub mod path;
pub mod process;
