//! Whole buffers at once: a frame of a payload, and the payload of frames.

use std::io;
use std::marker::PhantomData;

use super::sys;

/// Compresses buffers into frames, each call one frame, with one context for them all.
pub struct Compressor<'a> {
    context: sys::Compression,
    dictionary: PhantomData<&'a ()>,
}

impl Compressor<'static> {
    /// A compressor at `level`, with no dictionary.
    ///
    /// # Errors
    ///
    /// `libzstd` refused the level, or had no memory for a context.
    pub fn new(level: i32) -> io::Result<Self> {
        Ok(Self {
            context: sys::Compression::new(level)?,
            dictionary: PhantomData,
        })
    }
}

impl Compressor<'_> {
    /// Whether the frames made from now on end with a checksum of their content, which a
    /// decoder verifies.
    ///
    /// # Errors
    ///
    /// `libzstd` refused the setting.
    pub fn include_checksum(&mut self, include_checksum: bool) -> io::Result<()> {
        self.context.include_checksum(include_checksum)
    }

    /// One frame that holds all of `data`, and records its size.
    ///
    /// # Errors
    ///
    /// `libzstd` could not compress, for lack of memory.
    pub fn compress(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        self.context.compress(data)
    }
}

/// Decompresses buffers. SwarmOps calls only [`Decompressor::upper_bound`], which needs no
/// decompressor, so there is no way to make one here.
pub struct Decompressor<'a> {
    dictionary: PhantomData<&'a ()>,
}

impl Decompressor<'_> {
    /// How many bytes the frames of `data` decode to at most: the sum of the sizes they record.
    /// None when a frame records no size, or when `data` is not whole frames one after another.
    #[must_use]
    pub fn upper_bound(data: &[u8]) -> Option<usize> {
        let total = super::content_size(data).ok()??;
        usize::try_from(total).ok()
    }
}

/// One frame that holds all of `data`, compressed at `level`.
///
/// # Errors
///
/// `libzstd` refused the level, or had no memory.
pub fn compress(data: &[u8], level: i32) -> io::Result<Vec<u8>> {
    Compressor::new(level)?.compress(data)
}

/// The content of the frames of `data`, which has to fit in `capacity` bytes.
///
/// # Errors
///
/// The frames record more than `capacity` bytes, or give more; `data` is not whole frames of
/// the current format one after another; a frame is damaged, or its checksum does not match.
pub fn decompress(data: &[u8], capacity: usize) -> io::Result<Vec<u8>> {
    let capacity = match super::content_size(data)? {
        Some(needed) => match usize::try_from(needed) {
            Ok(needed) if needed <= capacity => needed,
            _ => {
                return Err(io::Error::other(format!(
                    "Destination buffer is too small: {needed} bytes needed, {capacity} given"
                )));
            }
        },
        None => capacity,
    };
    let mut content = vec![0; capacity];
    let len = sys::decompress(data, &mut content)?;
    content.truncate(len);
    Ok(content)
}
