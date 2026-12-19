//! Zstandard compression: the part of the `zstd` crate's interface that SwarmOps calls, under
//! the same paths and names. The work is done by the system's `libzstd`, which a program that
//! holds this crate is linked with; every call to it is in the private module `sys`.
//!
//! A frame of one of Zstandard's formats from before 1.0 is refused, as the crate built without
//! its `legacy` feature refuses one, although a system's `libzstd` may be able to read it.

pub mod bulk;
pub mod stream;
mod sys;

use std::io;

/// The first four bytes of a frame, read as its format's number.
const MAGIC_LEN: usize = 4;

/// The format numbers of the frames that Zstandard wrote before 1.0, from 0.2 to 0.7.
const LEGACY_MAGICS: std::ops::RangeInclusive<u32> = 0xFD2F_B522..=0xFD2F_B527;

/// The format number of the frames that Zstandard 0.1 wrote.
const FIRST_MAGIC: u32 = 0x1EB5_2FFD;

/// Whether `head`, the start of a frame, is that of a format from before Zstandard 1.0.
fn is_legacy(head: [u8; MAGIC_LEN]) -> bool {
    let magic = u32::from_le_bytes(head);
    LEGACY_MAGICS.contains(&magic) || magic == FIRST_MAGIC
}

/// The error for a frame whose format is not Zstandard's, in `libzstd`'s words.
fn unknown_frame() -> io::Error {
    io::Error::other("Unknown frame descriptor")
}

/// What the frames of `data` record of their content, all of them: the sum of the sizes, or
/// none when a frame records no size or the sum does not fit.
///
/// # Errors
///
/// `data` is not whole frames of the current format one after another: a frame is cut short,
/// is of a format from before 1.0, or is no frame.
fn content_size(mut data: &[u8]) -> io::Result<Option<u64>> {
    let mut total = Some(0_u64);
    while !data.is_empty() {
        if let Some(head) = data.first_chunk::<MAGIC_LEN>()
            && is_legacy(*head)
        {
            return Err(unknown_frame());
        }
        let frame_len = sys::frame_len(data)?;
        let content = sys::frame_content_size(data)?;
        total = match (total, content) {
            (Some(total), Some(content)) => total.checked_add(content),
            _ => None,
        };
        data = data.get(frame_len..).unwrap_or_default();
    }
    Ok(total)
}
