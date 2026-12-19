//! What SwarmOps relies on of each `zstd` call it makes: payloads come back as they went in,
//! damage is an error, and a frame says how much it holds. The file names `zstd` alone, so it
//! is a test crate of the Rattle build, where that name is the shim over the system's
//! `libzstd`, and of Cargo, where it is the crate itself: both have to pass it.

use std::io::{self, BufRead, Read, Write};

use zstd::bulk::{Compressor, Decompressor};
use zstd::stream::read::Decoder;
use zstd::stream::write::Encoder;

/// The level SwarmOps compresses at.
const LEVEL: i32 = 3;

// Frames that the `zstd` crate 0.14.3 (Zstandard 1.5.7) made of `lines(20)`, and of nothing.
const REAL_LEVEL_3_CHECKSUM: [u8; 85] = [
    0x28, 0xb5, 0x2f, 0xfd, 0x64, 0x40, 0x00, 0x3d, 0x02, 0x00, 0xe0, 0x6c, 0x69, 0x6e, 0x65, 0x20,
    0x30, 0x0a, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x31, 0x30, 0x31, 0x32, 0x33,
    0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x0a, 0x14, 0x00, 0xa0, 0x13, 0xd0, 0x1d, 0xe8, 0x18, 0xe8,
    0x04, 0x74, 0x07, 0x3a, 0x06, 0x3a, 0x01, 0xdd, 0x05, 0x1d, 0x02, 0x99, 0x81, 0x4e, 0x40, 0x77,
    0xa0, 0x63, 0xa0, 0x13, 0xd0, 0x1d, 0xe8, 0x18, 0xe8, 0x04, 0x74, 0x37, 0x53, 0x32, 0x0d, 0xc0,
    0x01, 0xd6, 0x12, 0x6a, 0x8f,
];
const REAL_LEVEL_19: [u8; 59] = [
    0x28, 0xb5, 0x2f, 0xfd, 0x60, 0x40, 0x00, 0x8d, 0x01, 0x00, 0xe0, 0x6c, 0x69, 0x6e, 0x65, 0x20,
    0x30, 0x0a, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x31, 0x30, 0x31, 0x32, 0x33,
    0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x0a, 0x14, 0xa8, 0x10, 0xe8, 0xcb, 0x01, 0xf0, 0xe5, 0x10,
    0x76, 0x84, 0x21, 0x1f, 0xd9, 0xb5, 0xc7, 0x29, 0x01, 0x2c, 0x05,
];
const REAL_STREAM_UNSIZED: [u8; 80] = [
    0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x58, 0x3d, 0x02, 0x00, 0xe0, 0x6c, 0x69, 0x6e, 0x65, 0x20, 0x30,
    0x0a, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x31, 0x30, 0x31, 0x32, 0x33, 0x34,
    0x35, 0x36, 0x37, 0x38, 0x39, 0x0a, 0x14, 0x00, 0xa0, 0x13, 0xd0, 0x1d, 0xe8, 0x18, 0xe8, 0x04,
    0x74, 0x07, 0x3a, 0x06, 0x3a, 0x01, 0xdd, 0x05, 0x1d, 0x02, 0x99, 0x81, 0x4e, 0x40, 0x77, 0xa0,
    0x63, 0xa0, 0x13, 0xd0, 0x1d, 0xe8, 0x18, 0xe8, 0x04, 0x74, 0x37, 0x53, 0x32, 0x0d, 0xc0, 0x01,
];
const REAL_STREAM_PLEDGED: [u8; 85] = [
    0x28, 0xb5, 0x2f, 0xfd, 0x64, 0x40, 0x00, 0x3d, 0x02, 0x00, 0xe0, 0x6c, 0x69, 0x6e, 0x65, 0x20,
    0x30, 0x0a, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x31, 0x30, 0x31, 0x32, 0x33,
    0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x0a, 0x14, 0x00, 0xa0, 0x13, 0xd0, 0x1d, 0xe8, 0x18, 0xe8,
    0x04, 0x74, 0x07, 0x3a, 0x06, 0x3a, 0x01, 0xdd, 0x05, 0x1d, 0x02, 0x99, 0x81, 0x4e, 0x40, 0x77,
    0xa0, 0x63, 0xa0, 0x13, 0xd0, 0x1d, 0xe8, 0x18, 0xe8, 0x04, 0x74, 0x37, 0x53, 0x32, 0x0d, 0xc0,
    0x01, 0xd6, 0x12, 0x6a, 0x8f,
];
const REAL_EMPTY: [u8; 13] = [
    0x28, 0xb5, 0x2f, 0xfd, 0x24, 0x00, 0x01, 0x00, 0x00, 0x99, 0xe9, 0xd8, 0x51,
];

/// `count` lines of 16 bytes, numbered from 0: text that Zstandard shrinks.
fn lines(count: usize) -> Vec<u8> {
    let mut text = Vec::new();
    for n in 0..count {
        text.extend_from_slice(format!("line {n:010}\n").as_bytes());
    }
    text
}

/// `len` bytes that Zstandard cannot shrink, from a xorshift generator.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut bytes = Vec::with_capacity(len + 8);
    while bytes.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(len);
    bytes
}

/// A frame of `payload` as SwarmOps makes one: level 3, with the content checksum.
fn frame_of(payload: &[u8]) -> Vec<u8> {
    let mut compressor = Compressor::new(LEVEL).unwrap();
    compressor.include_checksum(true).unwrap();
    compressor.compress(payload).unwrap()
}

/// A frame of `payload` from the streaming encoder, which records no content size.
fn unsized_frame_of(payload: &[u8]) -> Vec<u8> {
    let mut encoder = Encoder::new(Vec::new(), LEVEL).unwrap();
    encoder.write_all(payload).unwrap();
    encoder.finish().unwrap()
}

/// All that the streaming decoder gives of `body`.
fn stream(body: &[u8]) -> io::Result<Vec<u8>> {
    let mut content = Vec::new();
    Decoder::with_buffer(body)?.read_to_end(&mut content)?;
    Ok(content)
}

/// A frame that records `size` bytes of content around one empty block, as
/// `swarmops_testkit::store::lying_zstd` builds it.
fn lying_frame(size: u64) -> Vec<u8> {
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0xc0, 0x00];
    frame.extend(size.to_le_bytes());
    frame.extend([0x01, 0x00, 0x00]);
    frame
}

/// A frame of Zstandard's v0.7 format (2016) that holds `payload` in one raw block, as
/// `swarmops_testkit::store::zstd_v07_frame` builds it.
fn v07_frame(payload: &[u8]) -> Vec<u8> {
    let len = u16::try_from(payload.len()).unwrap();
    let mut frame = vec![0x27, 0xb5, 0x2f, 0xfd, 0xa0];
    frame.extend(u32::from(len).to_le_bytes());
    frame.push(0x40);
    frame.extend(len.to_be_bytes());
    frame.extend_from_slice(payload);
    frame.extend([0xc0, 0x00, 0x00]);
    frame
}

/// A reader that hands its bytes over `step` at a time.
struct Trickle<'a> {
    left: &'a [u8],
    step: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.step.min(self.left.len()).min(buf.len());
        buf[..len].copy_from_slice(&self.left[..len]);
        self.left = &self.left[len..];
        Ok(len)
    }
}

impl BufRead for Trickle<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(&self.left[..self.step.min(self.left.len())])
    }

    fn consume(&mut self, amount: usize) {
        self.left = &self.left[amount..];
    }
}

#[test]
fn payloads_of_every_size_come_back() {
    let mut payloads = vec![Vec::new(), b"a".to_vec(), vec![b'a'; 4096]];
    for count in [1, 7, 8, 9, 256, 65_536] {
        payloads.push(lines(count));
    }
    for len in [1, 127, 128, 129, 4096, 300_000] {
        payloads.push(noise(len));
    }

    for payload in &payloads {
        let frame = frame_of(payload);
        let len = payload.len();
        assert_eq!(frame[..4], [0x28, 0xb5, 0x2f, 0xfd], "{len}");
        assert_eq!(Decompressor::upper_bound(&frame), Some(len), "{len}");
        assert_eq!(
            &zstd::bulk::decompress(&frame, len).unwrap(),
            payload,
            "{len}"
        );
        assert_eq!(
            &zstd::bulk::decompress(&frame, len + 100).unwrap(),
            payload,
            "{len}"
        );
        assert_eq!(&stream(&frame).unwrap(), payload, "{len}");
    }
}

#[test]
fn text_shrinks_and_noise_does_not() {
    let text = lines(4096);
    assert!(frame_of(&text).len() < text.len() / 4);
    let same = vec![b'a'; 64 << 10];
    assert!(frame_of(&same).len() < 100);
    assert!(frame_of(&[b'a'; 128]).len() < 128);

    let noise = noise(4096);
    let frame = frame_of(&noise);
    assert!(frame.len() >= noise.len());
    assert!(frame.len() < noise.len() + 64);
}

#[test]
fn the_function_and_the_compressor_make_frames_alike() {
    let text = lines(100);
    let plain = zstd::bulk::compress(&text, LEVEL).unwrap();
    let mut compressor = Compressor::new(LEVEL).unwrap();
    assert_eq!(compressor.compress(&text).unwrap(), plain);
    // One compressor makes any number of frames, each whole.
    assert_eq!(compressor.compress(&text).unwrap(), plain);
    assert_eq!(zstd::bulk::decompress(&plain, text.len()).unwrap(), text);

    // The checksum is four more bytes at the end, and a bit in the frame's header.
    compressor.include_checksum(true).unwrap();
    let checked = compressor.compress(&text).unwrap();
    assert_eq!(checked.len(), plain.len() + 4);
    assert_eq!(plain[4] & 0x04, 0);
    assert_eq!(checked[4] & 0x04, 0x04);
    assert_eq!(zstd::bulk::decompress(&checked, text.len()).unwrap(), text);
}

#[test]
fn a_frame_the_crate_made_decodes() {
    let text = lines(20);
    for frame in [
        &REAL_LEVEL_3_CHECKSUM[..],
        &REAL_LEVEL_19[..],
        &REAL_STREAM_PLEDGED[..],
    ] {
        assert_eq!(Decompressor::upper_bound(frame), Some(text.len()));
        assert_eq!(zstd::bulk::decompress(frame, text.len()).unwrap(), text);
        assert_eq!(stream(frame).unwrap(), text);
    }

    assert_eq!(Decompressor::upper_bound(&REAL_STREAM_UNSIZED), None);
    assert_eq!(
        zstd::bulk::decompress(&REAL_STREAM_UNSIZED, text.len()).unwrap(),
        text
    );
    assert_eq!(stream(&REAL_STREAM_UNSIZED).unwrap(), text);

    assert_eq!(Decompressor::upper_bound(&REAL_EMPTY), Some(0));
    assert_eq!(zstd::bulk::decompress(&REAL_EMPTY, 0).unwrap(), b"");
    assert_eq!(stream(&REAL_EMPTY).unwrap(), b"");
}

#[test]
fn this_build_makes_the_frame_the_crate_made() {
    // Not a promise of Zstandard's, but true of one version of it: the pod's `libzstd` and the
    // crate's are both 1.5.7.
    assert_eq!(frame_of(&lines(20)), REAL_LEVEL_3_CHECKSUM);
}

#[test]
fn a_destination_too_small_is_an_error() {
    let text = lines(20);
    let frame = frame_of(&text);
    let error = zstd::bulk::decompress(&frame, text.len() - 1).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Destination buffer is too small: 320 bytes needed, 319 given"
    );
    assert!(zstd::bulk::decompress(&frame, 0).is_err());

    // A frame that records no size is found too long only as it decodes.
    let unsized_frame = unsized_frame_of(&text);
    assert_eq!(
        zstd::bulk::decompress(&unsized_frame, text.len()).unwrap(),
        text
    );
    assert!(zstd::bulk::decompress(&unsized_frame, text.len() - 1).is_err());
}

#[test]
fn damage_is_an_error() {
    let text = lines(4096);
    let frame = frame_of(&text);
    let len = text.len();

    // 1. Cut short.
    for cut in [
        frame.len() - 1,
        frame.len() - 5,
        frame.len() / 2,
        10,
        4,
        3,
        1,
    ] {
        let part = &frame[..cut];
        assert_eq!(Decompressor::upper_bound(part), None, "{cut}");
        assert!(zstd::bulk::decompress(part, len).is_err(), "{cut}");
        let error = stream(part).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{cut}: {error}");
    }

    // 2. A byte of the checksum changed: the frame still says what it holds, and both
    //    decoders find it out.
    let mut flipped = frame.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    assert_eq!(Decompressor::upper_bound(&flipped), Some(len));
    assert!(zstd::bulk::decompress(&flipped, len).is_err());
    assert_eq!(stream(&flipped).unwrap_err().kind(), io::ErrorKind::Other);

    // 3. A byte of the content changed, wherever it is.
    for at in [frame.len() / 3, frame.len() / 2, frame.len() - 6] {
        let mut flipped = frame.clone();
        flipped[at] ^= 0x40;
        assert!(zstd::bulk::decompress(&flipped, len).is_err(), "{at}");
        assert!(stream(&flipped).is_err(), "{at}");
    }

    // 4. No frame at all.
    let junk = b"not a zstd frame at all";
    assert_eq!(Decompressor::upper_bound(junk), None);
    assert!(zstd::bulk::decompress(junk, 100).is_err());
    assert_eq!(stream(junk).unwrap_err().kind(), io::ErrorKind::Other);

    // 5. Bytes after the frame that start no other.
    let mut trailed = frame.clone();
    trailed.extend_from_slice(b"junk");
    assert_eq!(Decompressor::upper_bound(&trailed), None);
    assert!(zstd::bulk::decompress(&trailed, len).is_err());
    assert_eq!(stream(&trailed).unwrap_err().kind(), io::ErrorKind::Other);
    trailed.truncate(frame.len() + 2);
    assert!(zstd::bulk::decompress(&trailed, len).is_err());
    assert_eq!(stream(&trailed).unwrap_err().kind(), io::ErrorKind::Other);

    // 6. Or that start one and stop.
    let mut started = frame.clone();
    started.extend([0x28, 0xb5]);
    assert_eq!(Decompressor::upper_bound(&started), None);
    assert!(zstd::bulk::decompress(&started, len).is_err());
    assert_eq!(
        stream(&started).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(
        stream(&[0x28, 0xb5, 0x2f]).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(stream(b"no").unwrap_err().kind(), io::ErrorKind::Other);
}

#[test]
fn nothing_is_no_frame_to_the_stream_and_no_content_to_the_rest() {
    assert_eq!(Decompressor::upper_bound(b""), Some(0));
    assert_eq!(zstd::bulk::decompress(b"", 10).unwrap(), b"");
    assert_eq!(
        stream(b"").unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn upper_bound_is_what_the_frames_record() {
    let (one, two) = (lines(20), noise(1000));
    let mut frames = frame_of(&one);
    frames.extend(frame_of(&two));
    assert_eq!(Decompressor::upper_bound(&frames), Some(1320));

    // A frame with no size leaves the sum unknown, wherever it stands.
    let unsized_frame = unsized_frame_of(&one);
    assert_eq!(Decompressor::upper_bound(&unsized_frame), None);
    let mut mixed = frames.clone();
    mixed.extend(&unsized_frame);
    assert_eq!(Decompressor::upper_bound(&mixed), None);
    assert_eq!(stream(&mixed).unwrap().len(), 1640);

    // It reads the header alone: a frame may record what it does not hold.
    assert_eq!(Decompressor::upper_bound(&lying_frame(4096)), Some(4096));
    assert_eq!(
        Decompressor::upper_bound(&lying_frame(1 << 40)),
        Some(1 << 40)
    );
    assert_eq!(
        Decompressor::upper_bound(&lying_frame(u64::MAX - 2)),
        usize::try_from(u64::MAX - 2).ok()
    );

    // A skippable frame holds no content.
    let skippable = [0x50, 0x2a, 0x4d, 0x18, 0x02, 0x00, 0x00, 0x00, 0xaa, 0xbb];
    assert_eq!(Decompressor::upper_bound(&skippable), Some(0));
    let mut skipped = skippable.to_vec();
    skipped.extend(frame_of(&one));
    assert_eq!(Decompressor::upper_bound(&skipped), Some(320));
    assert_eq!(zstd::bulk::decompress(&skipped, 320).unwrap(), one);
    assert_eq!(stream(&skipped).unwrap(), one);
}

#[test]
fn a_frame_that_lies_about_its_size_is_found_out() {
    let lying = lying_frame(4096);
    // At once, the decoder checks what it made against the record.
    assert!(zstd::bulk::decompress(&lying, 4096).is_err());
    // As a stream it gives what the frame holds, which SwarmOps then counts.
    assert_eq!(stream(&lying).unwrap(), b"");
    // And nothing is allocated for a size no machine has.
    assert!(zstd::bulk::decompress(&lying_frame(1 << 40), 4096).is_err());
}

#[test]
fn frames_from_before_zstandard_1_0_are_refused() {
    let payload = b"an object whose zstd body holds a frame of the legacy v0.7 format\n";
    let legacy = v07_frame(payload);
    assert_eq!(Decompressor::upper_bound(&legacy), None);
    assert!(zstd::bulk::decompress(&legacy, payload.len()).is_err());
    assert_eq!(stream(&legacy).unwrap_err().kind(), io::ErrorKind::Other);

    // After a frame of the current format too: its content comes, then the refusal.
    let text = lines(20);
    let mut body = frame_of(&text);
    body.extend(&legacy);
    assert_eq!(Decompressor::upper_bound(&body), None);
    assert!(zstd::bulk::decompress(&body, text.len() + payload.len()).is_err());
    let mut decoder = Decoder::with_buffer(&body[..]).unwrap();
    let mut content = Vec::new();
    let error = decoder.read_to_end(&mut content).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(content, text);

    // Every format number from before 1.0, in front of bytes that are no frame of any.
    for magic in [
        0x1EB5_2FFD_u32,
        0xFD2F_B522,
        0xFD2F_B523,
        0xFD2F_B524,
        0xFD2F_B525,
        0xFD2F_B526,
    ] {
        let mut old = magic.to_le_bytes().to_vec();
        old.extend([0; 32]);
        assert_eq!(Decompressor::upper_bound(&old), None, "{magic:x}");
        assert!(zstd::bulk::decompress(&old, 100).is_err(), "{magic:x}");
        assert!(stream(&old).is_err(), "{magic:x}");
    }
}

#[test]
fn the_stream_gives_frames_one_after_another_in_pieces() {
    let (one, two) = (lines(5000), noise(70_000));
    let mut body = frame_of(&one);
    body.extend(frame_of(&two));
    let mut whole = one.clone();
    whole.extend(&two);
    assert_eq!(stream(&body).unwrap(), whole);

    // Small pieces out, and a reader that gives its bytes a few at a time.
    for (step, piece) in [(1, 7), (3, 1), (5, 64 << 10), (1 << 20, 100)] {
        let reader = Trickle { left: &body, step };
        let mut decoder = Decoder::with_buffer(reader).unwrap();
        let mut buffer = vec![0; piece];
        let mut content = Vec::new();
        loop {
            let len = decoder.read(&mut buffer).unwrap();
            if len == 0 {
                break;
            }
            content.extend_from_slice(&buffer[..len]);
        }
        assert!(content == whole, "{step} bytes in, {piece} out");
        // The end stays the end.
        assert_eq!(decoder.read(&mut buffer).unwrap(), 0);
    }
}

#[test]
fn a_read_into_no_room_reads_nothing() {
    let frame = frame_of(&lines(20));
    let mut decoder = Decoder::with_buffer(&frame[..]).unwrap();
    assert_eq!(decoder.read(&mut []).unwrap(), 0);
    let mut content = Vec::new();
    decoder.read_to_end(&mut content).unwrap();
    assert_eq!(content, lines(20));
}

#[test]
fn a_stream_cut_to_a_length_stops_there() {
    // As SwarmOps reads a frame it does not trust: one byte more than it should hold.
    let text = lines(1000);
    let frame = frame_of(&text);
    let limit = u64::try_from(text.len()).unwrap();

    let mut content = Vec::new();
    Decoder::with_buffer(&frame[..])
        .unwrap()
        .take(limit.saturating_add(1))
        .read_to_end(&mut content)
        .unwrap();
    assert_eq!(content, text);

    let mut content = Vec::with_capacity(100);
    Decoder::with_buffer(&frame[..])
        .unwrap()
        .take(100)
        .read_to_end(&mut content)
        .unwrap();
    assert_eq!(content, text[..100]);
}

#[test]
fn a_window_past_the_limit_is_refused_by_the_stream() {
    // A frame whose header asks for a window of 2^31 bytes, around one empty block.
    let frame = [0x28, 0xb5, 0x2f, 0xfd, 0x00, 0xa8, 0x01, 0x00, 0x00];
    assert_eq!(Decompressor::upper_bound(&frame), None);
    assert_eq!(stream(&frame).unwrap_err().kind(), io::ErrorKind::Other);

    // And one of 2^27, the limit, is not.
    let frame = [0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x88, 0x01, 0x00, 0x00];
    assert_eq!(stream(&frame).unwrap(), b"");
}

#[test]
fn the_encoder_makes_a_frame_of_what_is_written() {
    // Written in pieces, with the size pledged: the frame records it.
    let zeros = vec![0_u8; 1 << 20];
    let pieces = 5_usize;
    let len = pieces << 20;
    let mut encoder = Encoder::new(Vec::new(), LEVEL).unwrap();
    encoder
        .set_pledged_src_size(Some(u64::try_from(len).unwrap()))
        .unwrap();
    encoder.include_contentsize(true).unwrap();
    for _ in 0..pieces {
        encoder.write_all(&zeros).unwrap();
    }
    let frame = encoder.finish().unwrap();
    assert!(frame.len() < 4 << 10, "{} bytes", frame.len());
    assert_eq!(Decompressor::upper_bound(&frame), Some(len));
    let content = stream(&frame).unwrap();
    assert_eq!(content.len(), len);
    assert!(content.iter().all(|byte| *byte == 0));

    // With a checksum, and a flush in the middle.
    let text = lines(3000);
    let mut encoder = Encoder::new(Vec::new(), LEVEL).unwrap();
    encoder.include_checksum(true).unwrap();
    encoder.write_all(&text[..1000]).unwrap();
    encoder.flush().unwrap();
    encoder.write_all(&text[1000..]).unwrap();
    let frame = encoder.finish().unwrap();
    assert_eq!(frame[4] & 0x04, 0x04);
    assert_eq!(Decompressor::upper_bound(&frame), None);
    assert_eq!(stream(&frame).unwrap(), text);

    // A pledge that is not kept fails the frame.
    let mut encoder = Encoder::new(Vec::new(), LEVEL).unwrap();
    encoder.set_pledged_src_size(Some(10)).unwrap();
    let written = encoder.write_all(b"nine byte");
    assert!(written.is_err() || encoder.finish().is_err());
}
