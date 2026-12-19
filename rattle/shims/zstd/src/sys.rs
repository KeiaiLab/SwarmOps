//! The calls to `libzstd`, each behind a safe function: no other module of this crate holds a
//! pointer or calls foreign code. The declarations are those of `zstd.h`, version 1.5.

use std::ffi::{c_int, c_uint};
use std::io;
use std::ptr::NonNull;

/// `ZSTD_c_compressionLevel`: the parameter that holds the compression level.
const LEVEL: c_int = 100;

/// `ZSTD_c_contentSizeFlag`: whether a frame records the size of its content, when it is known.
const CONTENT_SIZE: c_int = 200;

/// `ZSTD_c_checksumFlag`: whether a frame ends with a checksum of its content.
const CHECKSUM: c_int = 201;

/// `ZSTD_reset_session_only`: a reset that keeps a context's parameters.
const SESSION_ONLY: c_int = 1;

/// `ZSTD_CONTENTSIZE_UNKNOWN`: what a frame that records no content size gives for one.
const SIZE_UNKNOWN: u64 = u64::MAX;

/// `ZSTD_CONTENTSIZE_ERROR`: what bytes that start no frame give for a content size.
const SIZE_ERROR: u64 = u64::MAX - 1;

/// A compression context of `libzstd`, which alone knows what it holds.
#[repr(C)]
struct CCtx {
    opaque: [u8; 0],
}

/// A decompression context of `libzstd`, which alone knows what it holds.
#[repr(C)]
struct DCtx {
    opaque: [u8; 0],
}

/// `ZSTD_inBuffer`: bytes for `libzstd` to read, and how many of them it has read.
#[repr(C)]
struct InBuffer {
    src: *const u8,
    size: usize,
    pos: usize,
}

/// `ZSTD_outBuffer`: room for `libzstd` to write, and how much of it it has filled.
#[repr(C)]
struct OutBuffer {
    dst: *mut u8,
    size: usize,
    pos: usize,
}

unsafe extern "C" {
    /// Whether `code`, a result of one of the calls below, is an error. It reads the number
    /// alone.
    safe fn ZSTD_isError(code: usize) -> c_uint;

    /// The number of the error that `code` is. It reads the number alone.
    safe fn ZSTD_getErrorCode(code: usize) -> c_int;

    /// The most bytes a frame of `len` bytes of content takes. It computes from the number
    /// alone.
    safe fn ZSTD_compressBound(len: usize) -> usize;

    /// A new compression context, or null when there is no memory for one.
    safe fn ZSTD_createCCtx() -> Option<NonNull<CCtx>>;

    fn ZSTD_freeCCtx(context: NonNull<CCtx>) -> usize;

    fn ZSTD_CCtx_setParameter(context: NonNull<CCtx>, parameter: c_int, value: c_int) -> usize;

    fn ZSTD_CCtx_setPledgedSrcSize(context: NonNull<CCtx>, size: u64) -> usize;

    fn ZSTD_compress2(
        context: NonNull<CCtx>,
        dst: *mut u8,
        capacity: usize,
        src: *const u8,
        len: usize,
    ) -> usize;

    fn ZSTD_compressStream2(
        context: NonNull<CCtx>,
        output: &mut OutBuffer,
        input: &mut InBuffer,
        end: c_int,
    ) -> usize;

    /// A new decompression context, or null when there is no memory for one.
    safe fn ZSTD_createDCtx() -> Option<NonNull<DCtx>>;

    fn ZSTD_freeDCtx(context: NonNull<DCtx>) -> usize;

    fn ZSTD_DCtx_reset(context: NonNull<DCtx>, directive: c_int) -> usize;

    fn ZSTD_decompressStream(
        context: NonNull<DCtx>,
        output: &mut OutBuffer,
        input: &mut InBuffer,
    ) -> usize;

    fn ZSTD_decompress(dst: *mut u8, capacity: usize, src: *const u8, len: usize) -> usize;

    fn ZSTD_findFrameCompressedSize(src: *const u8, len: usize) -> usize;

    fn ZSTD_getFrameContentSize(src: *const u8, len: usize) -> u64;
}

/// What `libzstd` says of the error numbered `code` (`ZSTD_getErrorName`'s words in 1.5.7).
fn message(code: c_int) -> &'static str {
    match code {
        1 => "Error (generic)",
        10 => "Unknown frame descriptor",
        12 => "Version not supported",
        14 => "Unsupported frame parameter",
        16 => "Frame requires too much memory for decoding",
        20 => "Data corruption detected",
        22 => "Restored data doesn't match checksum",
        24 => "Header of Literals' block doesn't respect format specification",
        40 => "Unsupported parameter",
        41 => "Unsupported combination of parameters",
        42 => "Parameter is out of bound",
        60 => "Operation not authorized at current processing stage",
        62 => "Context should be init first",
        64 => "Allocation error : not enough memory",
        66 => "workSpace buffer is not large enough",
        70 => "Destination buffer is too small",
        72 => "Src size is incorrect",
        74 => "Operation on NULL destination buffer",
        80 => "Operation made no progress over multiple calls, due to output buffer being full",
        82 => "Operation made no progress over multiple calls, due to input being empty",
        _ => "Unspecified error code",
    }
}

/// A result of `libzstd` as the count it is, or as the error it stands for.
fn checked(code: usize) -> io::Result<usize> {
    if ZSTD_isError(code) == 0 {
        Ok(code)
    } else {
        Err(io::Error::other(message(ZSTD_getErrorCode(code))))
    }
}

/// The error for a context that `libzstd` had no memory to make.
fn no_context() -> io::Error {
    io::Error::new(
        io::ErrorKind::OutOfMemory,
        "zstd had no memory for a new context",
    )
}

/// What one step of a stream did.
pub(super) struct Step {
    /// How many bytes of the input it took.
    pub(super) consumed: usize,
    /// How many bytes of the output it filled.
    pub(super) produced: usize,
    /// What `libzstd` still wants: 0 when a frame is whole and all of it has been handed over.
    pub(super) left: usize,
}

/// How a step of compression ends (`ZSTD_EndDirective`).
#[derive(Clone, Copy)]
pub(super) enum End {
    /// More content may follow.
    Continue,
    /// What has been taken so far is all written out.
    Flush,
    /// The frame ends.
    Finish,
}

/// A compression context, freed when it is dropped.
pub(super) struct Compression(NonNull<CCtx>);

impl Compression {
    /// A context that compresses at `level`.
    pub(super) fn new(level: i32) -> io::Result<Self> {
        let mut context = Self(ZSTD_createCCtx().ok_or_else(no_context)?);
        context.set(LEVEL, level)?;
        Ok(context)
    }

    /// Sets `parameter` to `value` for the frames made from now on.
    fn set(&mut self, parameter: c_int, value: c_int) -> io::Result<()> {
        // SAFETY: the context is live until `self` is dropped, and `&mut self` keeps any other
        // call off it.
        checked(unsafe { ZSTD_CCtx_setParameter(self.0, parameter, value) }).map(drop)
    }

    /// Whether a frame ends with a checksum of its content.
    pub(super) fn include_checksum(&mut self, include: bool) -> io::Result<()> {
        self.set(CHECKSUM, c_int::from(include))
    }

    /// Whether a frame records the size of its content, when that is known as it starts.
    pub(super) fn include_content_size(&mut self, include: bool) -> io::Result<()> {
        self.set(CONTENT_SIZE, c_int::from(include))
    }

    /// Says how many bytes the next frame will hold, or with none that it is not known.
    pub(super) fn pledge(&mut self, size: Option<u64>) -> io::Result<()> {
        let size = size.unwrap_or(SIZE_UNKNOWN);
        // SAFETY: as in `set`.
        checked(unsafe { ZSTD_CCtx_setPledgedSrcSize(self.0, size) }).map(drop)
    }

    /// One frame of all of `source`, as many bytes as it takes.
    pub(super) fn compress(&mut self, source: &[u8]) -> io::Result<Vec<u8>> {
        let mut frame = vec![0; ZSTD_compressBound(source.len())];
        // SAFETY: the context is as in `set`. Each pointer comes with the length of the slice
        // it is of; `libzstd` reads only within `source` and writes only within `frame`, which
        // are two buffers.
        let len = checked(unsafe {
            ZSTD_compress2(
                self.0,
                frame.as_mut_ptr(),
                frame.len(),
                source.as_ptr(),
                source.len(),
            )
        })?;
        frame.truncate(len);
        Ok(frame)
    }

    /// Takes bytes of `input` into the frame being made and writes what is ready of the frame
    /// into `output`.
    pub(super) fn stream(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        end: End,
    ) -> io::Result<Step> {
        let mut source = InBuffer {
            src: input.as_ptr(),
            size: input.len(),
            pos: 0,
        };
        let mut room = OutBuffer {
            dst: output.as_mut_ptr(),
            size: output.len(),
            pos: 0,
        };
        let end = match end {
            End::Continue => 0,
            End::Flush => 1,
            End::Finish => 2,
        };
        // SAFETY: the context is as in `set`. The two records hold each slice's start and
        // length; `libzstd` reads only within `input` and writes only within `output`, and
        // keeps neither pointer after it returns.
        let left = checked(unsafe { ZSTD_compressStream2(self.0, &mut room, &mut source, end) })?;
        Ok(Step {
            consumed: source.pos,
            produced: room.pos,
            left,
        })
    }
}

impl Drop for Compression {
    fn drop(&mut self) {
        // SAFETY: the context came from `ZSTD_createCCtx`, and nothing uses it after this.
        unsafe { ZSTD_freeCCtx(self.0) };
    }
}

/// A decompression context, freed when it is dropped.
pub(super) struct Decompression(NonNull<DCtx>);

impl Decompression {
    /// A context with `libzstd`'s own limits: a frame may ask for a window of 2^27 bytes.
    pub(super) fn new() -> io::Result<Self> {
        Ok(Self(ZSTD_createDCtx().ok_or_else(no_context)?))
    }

    /// Forgets the frame the context was decoding, so that it can start another.
    pub(super) fn reset(&mut self) -> io::Result<()> {
        // SAFETY: the context is live until `self` is dropped, and `&mut self` keeps any other
        // call off it.
        checked(unsafe { ZSTD_DCtx_reset(self.0, SESSION_ONLY) }).map(drop)
    }

    /// Takes bytes of `input`, which continue the frame being decoded, and writes what they
    /// give of its content into `output`. It takes nothing past the end of the frame.
    pub(super) fn stream(&mut self, input: &[u8], output: &mut [u8]) -> io::Result<Step> {
        let mut source = InBuffer {
            src: input.as_ptr(),
            size: input.len(),
            pos: 0,
        };
        let mut room = OutBuffer {
            dst: output.as_mut_ptr(),
            size: output.len(),
            pos: 0,
        };
        // SAFETY: the context is as in `reset`. The two records hold each slice's start and
        // length; `libzstd` reads only within `input` and writes only within `output`, and
        // keeps neither pointer after it returns.
        let left = checked(unsafe { ZSTD_decompressStream(self.0, &mut room, &mut source) })?;
        Ok(Step {
            consumed: source.pos,
            produced: room.pos,
            left,
        })
    }
}

impl Drop for Decompression {
    fn drop(&mut self) {
        // SAFETY: the context came from `ZSTD_createDCtx`, and nothing uses it after this.
        unsafe { ZSTD_freeDCtx(self.0) };
    }
}

/// Decodes `source`, whole frames one after another, into `destination`: how many bytes they
/// gave.
pub(super) fn decompress(source: &[u8], destination: &mut [u8]) -> io::Result<usize> {
    // SAFETY: each pointer comes with the length of the slice it is of; `libzstd` reads only
    // within `source` and writes only within `destination`, which are two buffers.
    checked(unsafe {
        ZSTD_decompress(
            destination.as_mut_ptr(),
            destination.len(),
            source.as_ptr(),
            source.len(),
        )
    })
}

/// How many bytes the frame at the start of `data` takes.
pub(super) fn frame_len(data: &[u8]) -> io::Result<usize> {
    // SAFETY: the pointer comes with the length of the slice it is of, and `libzstd` reads only
    // within it.
    checked(unsafe { ZSTD_findFrameCompressedSize(data.as_ptr(), data.len()) })
}

/// The size of its content that the frame at the start of `data` records, if it records one.
pub(super) fn frame_content_size(data: &[u8]) -> io::Result<Option<u64>> {
    // SAFETY: as in `frame_len`.
    match unsafe { ZSTD_getFrameContentSize(data.as_ptr(), data.len()) } {
        SIZE_ERROR => Err(super::unknown_frame()),
        SIZE_UNKNOWN => Ok(None),
        size => Ok(Some(size)),
    }
}
