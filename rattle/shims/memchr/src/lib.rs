//! Searches a byte slice for one of up to three bytes.
//!
//! This is the part of the `memchr` crate that `serde_json` and `winnow` call, written in
//! safe Rust with no dependency. It looks at one byte at a time, where the crate uses SIMD, so
//! it is slower and gives the same answers.

/// Returns the index of the first byte of `haystack` that equals `needle`.
#[must_use]
pub fn memchr(needle: u8, haystack: &[u8]) -> Option<usize> {
    haystack.iter().position(|&byte| byte == needle)
}

/// Returns the index of the first byte of `haystack` that equals `first` or `second`.
#[must_use]
pub fn memchr2(first: u8, second: u8, haystack: &[u8]) -> Option<usize> {
    haystack
        .iter()
        .position(|&byte| byte == first || byte == second)
}

/// Returns the index of the first byte of `haystack` that equals one of the three needles.
#[must_use]
pub fn memchr3(first: u8, second: u8, third: u8, haystack: &[u8]) -> Option<usize> {
    haystack
        .iter()
        .position(|&byte| byte == first || byte == second || byte == third)
}

/// Returns the index of the last byte of `haystack` that equals `needle`.
#[must_use]
pub fn memrchr(needle: u8, haystack: &[u8]) -> Option<usize> {
    haystack.iter().rposition(|&byte| byte == needle)
}

/// Returns an iterator over the indices of the bytes of `haystack` that equal `needle`.
#[must_use]
pub fn memchr_iter(needle: u8, haystack: &[u8]) -> Memchr<'_> {
    Memchr(Matches::new([needle; 3], haystack))
}

/// Returns an iterator over the indices of the bytes of `haystack` that equal `first` or
/// `second`.
#[must_use]
pub fn memchr2_iter(first: u8, second: u8, haystack: &[u8]) -> Memchr2<'_> {
    Memchr2(Matches::new([first, second, second], haystack))
}

/// Returns an iterator over the indices of the bytes of `haystack` that equal one of the three
/// needles.
#[must_use]
pub fn memchr3_iter(first: u8, second: u8, third: u8, haystack: &[u8]) -> Memchr3<'_> {
    Memchr3(Matches::new([first, second, third], haystack))
}

/// The indices at which one of three bytes occurs, from either end.
#[derive(Clone, Debug)]
struct Matches<'h> {
    needles: [u8; 3],
    haystack: &'h [u8],
    /// The index of the first byte not yet looked at from the front.
    front: usize,
    /// The index after the last byte not yet looked at from the back.
    back: usize,
}

impl<'h> Matches<'h> {
    fn new(needles: [u8; 3], haystack: &'h [u8]) -> Self {
        Self {
            needles,
            haystack,
            front: 0,
            back: haystack.len(),
        }
    }

    fn next(&mut self) -> Option<usize> {
        let rest = self.haystack.get(self.front..self.back)?;
        if let Some(offset) = rest.iter().position(|byte| self.needles.contains(byte)) {
            let index = self.front + offset;
            self.front = index + 1;
            Some(index)
        } else {
            self.front = self.back;
            None
        }
    }

    fn next_back(&mut self) -> Option<usize> {
        let rest = self.haystack.get(self.front..self.back)?;
        if let Some(offset) = rest.iter().rposition(|byte| self.needles.contains(byte)) {
            let index = self.front + offset;
            self.back = index;
            Some(index)
        } else {
            self.back = self.front;
            None
        }
    }
}

/// The iterator that [`memchr_iter`] returns.
#[derive(Clone, Debug)]
pub struct Memchr<'h>(Matches<'h>);

/// The iterator that [`memchr2_iter`] returns.
#[derive(Clone, Debug)]
pub struct Memchr2<'h>(Matches<'h>);

/// The iterator that [`memchr3_iter`] returns.
#[derive(Clone, Debug)]
pub struct Memchr3<'h>(Matches<'h>);

impl Iterator for Memchr<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        self.0.next()
    }
}

impl DoubleEndedIterator for Memchr<'_> {
    fn next_back(&mut self) -> Option<usize> {
        self.0.next_back()
    }
}

impl Iterator for Memchr2<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        self.0.next()
    }
}

impl DoubleEndedIterator for Memchr2<'_> {
    fn next_back(&mut self) -> Option<usize> {
        self.0.next_back()
    }
}

impl Iterator for Memchr3<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        self.0.next()
    }
}

impl DoubleEndedIterator for Memchr3<'_> {
    fn next_back(&mut self) -> Option<usize> {
        self.0.next_back()
    }
}
