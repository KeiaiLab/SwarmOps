//! Frames made and read a piece at a time, so that no buffer holds a whole payload.

/// Readers that decode.
pub mod read {
    use std::io::{self, BufRead, Read};
    use std::marker::PhantomData;

    use super::super::sys;
    use super::super::{MAGIC_LEN, is_legacy, unknown_frame};

    /// Where a decoder is among the frames of its input.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Frame {
        /// Before the first frame.
        None,
        /// Inside a frame: `libzstd` has its start, and not yet all of it.
        Open,
        /// After a frame's end, with nothing of a next one given to `libzstd`.
        Closed,
    }

    /// The error for an input that ends where no frame does.
    fn incomplete() -> io::Error {
        io::Error::new(io::ErrorKind::UnexpectedEof, "incomplete frame")
    }

    /// Reads the content of the frames that a reader holds, one after another, as the bytes
    /// are asked for.
    pub struct Decoder<'a, R> {
        reader: R,
        context: sys::Decompression,
        frame: Frame,
        /// The first bytes of the next frame, held back until its format is known.
        head: [u8; MAGIC_LEN],
        /// How many bytes of `head` are read.
        head_len: usize,
        dictionary: PhantomData<&'a ()>,
    }

    impl<R: BufRead> Decoder<'static, R> {
        /// A decoder of the frames in `reader`, with `libzstd`'s own window limit of 2^27
        /// bytes. It reads nothing yet.
        ///
        /// # Errors
        ///
        /// `libzstd` had no memory for a context.
        pub fn with_buffer(reader: R) -> io::Result<Self> {
            Ok(Self {
                reader,
                context: sys::Decompression::new()?,
                frame: Frame::None,
                head: [0; MAGIC_LEN],
                head_len: 0,
                dictionary: PhantomData,
            })
        }
    }

    impl<R: BufRead> Decoder<'_, R> {
        /// Reads the first bytes of the next frame and gives them to `libzstd`: whether there
        /// is a next frame. A frame of a format from before Zstandard 1.0 is refused here,
        /// before `libzstd` sees it.
        fn open(&mut self) -> io::Result<bool> {
            // 1. Its first four bytes, however the reader cuts them.
            let mut ended = false;
            while self.head_len < MAGIC_LEN {
                let input = self.reader.fill_buf()?;
                if input.is_empty() {
                    ended = true;
                    break;
                }
                let taken = input.len().min(MAGIC_LEN - self.head_len);
                self.head[self.head_len..self.head_len + taken].copy_from_slice(&input[..taken]);
                self.head_len += taken;
                self.reader.consume(taken);
            }
            if self.head_len == 0 {
                // The input may end after a frame, and nowhere else.
                return if self.frame == Frame::Closed {
                    Ok(false)
                } else {
                    Err(incomplete())
                };
            }
            if !ended && is_legacy(self.head) {
                return Err(unknown_frame());
            }

            // 2. Given to `libzstd`, which keeps a frame's header until it has all of it, and
            //    refuses even a part of one that starts no frame.
            if self.frame == Frame::Closed {
                self.context.reset()?;
            }
            let mut given = 0;
            while given < self.head_len {
                let step = self.context.stream(&self.head[given..self.head_len], &mut [])?;
                if step.consumed == 0 {
                    return Err(io::Error::other("zstd took no byte of a frame's start"));
                }
                given += step.consumed;
            }
            self.head_len = 0;
            self.frame = Frame::Open;
            if ended {
                return Err(incomplete());
            }
            Ok(true)
        }
    }

    impl<R: BufRead> Read for Decoder<'_, R> {
        /// Reads content of the frames into `buf`: 0 bytes only when `buf` is empty or the
        /// input has ended after a frame.
        ///
        /// # Errors
        ///
        /// The reader's own error; `UnexpectedEof` when the input ends inside a frame or holds
        /// none at all; any other for bytes that are no frame of the current format, a damaged
        /// frame, a checksum that does not match, or a frame whose window is past the limit.
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }

            // 1. What `libzstd` holds of the input it took before, when `buf` was too small.
            if self.frame == Frame::Open {
                let step = self.context.stream(&[], buf)?;
                if step.left == 0 {
                    self.frame = Frame::Closed;
                }
                if step.produced > 0 {
                    return Ok(step.produced);
                }
            }

            // 2. More input, until it gives content or ends.
            loop {
                if self.frame != Frame::Open && !self.open()? {
                    return Ok(0);
                }
                let input = self.reader.fill_buf()?;
                if input.is_empty() {
                    return Err(incomplete());
                }
                let step = self.context.stream(input, buf)?;
                self.reader.consume(step.consumed);
                if step.left == 0 {
                    self.frame = Frame::Closed;
                }
                if step.produced > 0 {
                    return Ok(step.produced);
                }
            }
        }
    }
}

/// Writers that compress.
pub mod write {
    use std::io::{self, Write};
    use std::marker::PhantomData;

    use super::super::sys::{self, End};

    /// How many bytes of a frame are handed to the writer at once.
    const PIECE_LEN: usize = 128 << 10;

    /// Compresses what is written to it into one frame, which it writes to a writer as it
    /// grows. The frame is whole only after [`Encoder::finish`].
    pub struct Encoder<'a, W: Write> {
        writer: W,
        context: sys::Compression,
        piece: Vec<u8>,
        dictionary: PhantomData<&'a ()>,
    }

    impl<W: Write> Encoder<'static, W> {
        /// An encoder at `level` that writes its frame to `writer`.
        ///
        /// # Errors
        ///
        /// `libzstd` refused the level, or had no memory for a context.
        pub fn new(writer: W, level: i32) -> io::Result<Self> {
            Ok(Self {
                writer,
                context: sys::Compression::new(level)?,
                piece: vec![0; PIECE_LEN],
                dictionary: PhantomData,
            })
        }
    }

    impl<W: Write> Encoder<'_, W> {
        /// Says how many bytes will be written before [`Encoder::finish`], so that the frame
        /// can record them; a frame that then holds another number fails.
        ///
        /// # Errors
        ///
        /// The frame has started already.
        pub fn set_pledged_src_size(&mut self, size: Option<u64>) -> io::Result<()> {
            self.context.pledge(size)
        }

        /// Whether the frame records the size of its content, when it has been pledged.
        ///
        /// # Errors
        ///
        /// `libzstd` refused the setting.
        pub fn include_contentsize(&mut self, include_contentsize: bool) -> io::Result<()> {
            self.context.include_content_size(include_contentsize)
        }

        /// Whether the frame ends with a checksum of its content.
        ///
        /// # Errors
        ///
        /// `libzstd` refused the setting.
        pub fn include_checksum(&mut self, include_checksum: bool) -> io::Result<()> {
            self.context.include_checksum(include_checksum)
        }

        /// Runs `libzstd` with no more input until it has handed over all that `end` asks for.
        fn drain(&mut self, end: End) -> io::Result<()> {
            loop {
                let step = self.context.stream(&[], &mut self.piece, end)?;
                self.writer.write_all(&self.piece[..step.produced])?;
                if step.left == 0 {
                    return Ok(());
                }
            }
        }

        /// Ends the frame, writes the rest of it, and gives the writer back.
        ///
        /// # Errors
        ///
        /// The writer's own error, or `libzstd`'s when the content is not as long as pledged.
        pub fn finish(mut self) -> io::Result<W> {
            self.drain(End::Finish)?;
            Ok(self.writer)
        }
    }

    impl<W: Write> Write for Encoder<'_, W> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut taken = 0;
            while taken < buf.len() {
                let step = self
                    .context
                    .stream(&buf[taken..], &mut self.piece, End::Continue)?;
                self.writer.write_all(&self.piece[..step.produced])?;
                taken += step.consumed;
            }
            Ok(taken)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.drain(End::Flush)?;
            self.writer.flush()
        }
    }
}
