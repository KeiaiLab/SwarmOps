//! zlib streams (RFC 1950) holding DEFLATE data (RFC 1951): inflate and deflate.
//!
//! Git stores every loose object and every pack entry as one zlib stream. This module reads
//! such streams (`inflate`, `inflate_head`) and writes them (`deflate`). It is written from
//! the two RFCs and uses nothing but safe Rust and the standard library.
//!
//! All input is treated as untrusted: reading never panics, never loops without consuming
//! input and never lets the output grow past the limit the caller gave.

use std::fmt;

/// The longest match DEFLATE can express.
const MAX_MATCH: usize = 258;
/// The shortest match DEFLATE can express.
const MIN_MATCH: usize = 3;
/// The farthest distance a match can reach back.
const WINDOW: usize = 32_768;
/// The longest Huffman code DEFLATE allows.
const MAX_BITS: u32 = 15;
/// The number of first-level index bits of the literal/length decoding table.
const LIT_ROOT: u32 = 10;
/// The number of first-level index bits of the distance decoding table.
const DIST_ROOT: u32 = 8;
/// The flag of a decoding table entry that points to a second-level table.
const SUB: u32 = 0x80;
/// The most symbols one code can have (the fixed literal/length code).
const MAX_SYMBOLS: usize = 288;
/// The largest value the Adler-32 sums are reduced by.
const ADLER_MOD: u32 = 65_521;
/// The most bytes the Adler-32 sums can take in before they must be reduced.
const ADLER_CHUNK: usize = 5552;

/// The smallest match length of each length symbol (257 and up).
const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
/// The number of extra bits that follow each length symbol.
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// The smallest distance of each distance symbol.
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
/// The number of extra bits that follow each distance symbol.
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order in which a dynamic block lists the lengths of the code length code.
const CL_ORDER: [u8; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Why a zlib stream could not be read.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZlibError {
    /// The input ended before the stream did.
    Truncated,
    /// The stream breaks the format; the text names the rule it breaks.
    Corrupt(&'static str),
    /// The output would be longer than the limit the caller gave.
    TooLong,
    /// The Adler-32 checksum at the end of the stream does not match the output.
    Checksum,
}

impl fmt::Display for ZlibError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("zlib stream is truncated"),
            Self::Corrupt(what) => write!(f, "zlib stream is corrupt: {what}"),
            Self::TooLong => f.write_str("zlib stream inflates past the allowed length"),
            Self::Checksum => f.write_str("zlib stream has a wrong Adler-32 checksum"),
        }
    }
}

impl std::error::Error for ZlibError {}

/// The result of inflating one whole zlib stream.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inflated {
    /// The inflated bytes.
    pub bytes: Vec<u8>,
    /// The number of input bytes the stream took, its Adler-32 trailer included.
    pub consumed: usize,
}

/// Inflates the zlib stream at the start of `input`.
///
/// The output never grows past `max_len` bytes: a stream that holds more fails with
/// `ZlibError::TooLong` before the extra bytes are written. Input after the end of the stream is
/// left alone; `Inflated::consumed` tells where the stream ended. The Adler-32 checksum is
/// verified. Streams with a preset dictionary, a method other than DEFLATE, a window above
/// 32 KiB or a wrong header check are refused.
pub fn inflate(input: &[u8], max_len: usize) -> Result<Inflated, ZlibError> {
    let (bytes, end) = run(input, max_len, false)?;
    match end {
        Some(consumed) => Ok(Inflated { bytes, consumed }),
        None => Err(ZlibError::Truncated),
    }
}

/// Inflates only the first `want` bytes of the zlib stream at the start of `input`.
///
/// Returns the whole output when the stream holds fewer bytes. Reading stops as soon as
/// `want` bytes are there, so the rest of the stream need not be present or valid, and the
/// checksum is verified only when the stream ended before `want` bytes and its four bytes are
/// all there: a stream whose data ended and whose checksum is cut still gives its output.
/// `want == 0` reads nothing at all. Fails with `ZlibError::Truncated` only when the input
/// ends before `want` bytes were produced and before the stream's data ended.
pub fn inflate_head(input: &[u8], want: usize) -> Result<Vec<u8>, ZlibError> {
    run(input, want, true).map(|(bytes, _)| bytes)
}

/// Returns the low `bits` bits of `value` (`bits` is at most 32).
#[inline]
fn low_bits(value: u64, bits: u32) -> u32 {
    u32::try_from(value & ((1u64 << bits) - 1)).unwrap_or(0)
}

/// Reads eight bytes at `pos` as a little-endian number, if they are all there.
#[inline]
fn le64(data: &[u8], pos: usize) -> Option<u64> {
    let end = pos.checked_add(8)?;
    let bytes = data.get(pos..end)?;
    <[u8; 8]>::try_from(bytes).ok().map(u64::from_le_bytes)
}

/// Computes the Adler-32 checksum of `data`.
fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for chunk in data.chunks(ADLER_CHUNK) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= ADLER_MOD;
        b %= ADLER_MOD;
    }
    (b << 16) | a
}

/// The input of an inflate run, read bit by bit from the low end of each byte.
struct Bits<'a> {
    /// The whole input.
    input: &'a [u8],
    /// The number of input bytes already moved into `buf`.
    pos: usize,
    /// The bits not used yet; the next bit is the lowest.
    buf: u64,
    /// The number of valid bits in `buf` (bits above it repeat input not counted yet).
    n: u32,
}

impl Bits<'_> {
    /// Moves as many input bytes into the buffer as fit (at least 56 bits while input lasts).
    #[inline]
    fn refill(&mut self) {
        if let Some(word) = le64(self.input, self.pos) {
            self.buf |= word << self.n;
            self.pos += ((63 - self.n) >> 3) as usize;
            self.n |= 0x38;
        } else {
            while self.n <= 56 {
                let Some(&byte) = self.input.get(self.pos) else {
                    break;
                };
                self.buf |= u64::from(byte) << self.n;
                self.pos += 1;
                self.n += 8;
            }
        }
    }

    /// Returns the next `bits` bits without using them; missing bits read as zero.
    #[inline]
    fn peek(&self, bits: u32) -> u32 {
        low_bits(self.buf, bits)
    }

    /// Uses up `bits` bits, which must be in the buffer.
    #[inline]
    fn skip(&mut self, bits: u32) -> Result<(), ZlibError> {
        if bits > self.n {
            return Err(ZlibError::Truncated);
        }
        self.buf >>= bits;
        self.n -= bits;
        Ok(())
    }

    /// Reads `bits` bits (at most 16) as a number.
    #[inline]
    fn take(&mut self, bits: u32) -> Result<u32, ZlibError> {
        if self.n < bits {
            self.refill();
        }
        let value = self.peek(bits);
        self.skip(bits)?;
        Ok(value)
    }

    /// Names the error for bits that are no code: truncation when the input ran out.
    fn bad_code(&self, what: &'static str) -> ZlibError {
        if self.pos >= self.input.len() && self.n < MAX_BITS {
            ZlibError::Truncated
        } else {
            ZlibError::Corrupt(what)
        }
    }

    /// Decodes one symbol with `table`; the caller has refilled the buffer.
    #[inline]
    fn decode(&mut self, table: &Table, what: &'static str) -> Result<u32, ZlibError> {
        let mut entry = table.entry(self.peek(table.bits) as usize);
        if entry & SUB != 0 {
            let sub_bits = entry & 0x7f;
            let index = self.peek(table.bits + sub_bits) >> table.bits;
            entry = table.entry((entry >> 8) as usize + index as usize);
        }
        let len = entry & 0x7f;
        if len == 0 || entry & SUB != 0 {
            return Err(self.bad_code(what));
        }
        self.skip(len)?;
        Ok(entry >> 8)
    }

    /// Drops the bits up to the next byte boundary and returns the byte position reached.
    fn align(&mut self) -> usize {
        let whole = (self.n / 8) as usize;
        self.pos = self.pos.saturating_sub(whole);
        self.buf = 0;
        self.n = 0;
        self.pos
    }
}

/// A table that turns the next bits of the input into a symbol of one Huffman code.
///
/// The first `1 << bits` entries are indexed by the next `bits` bits. An entry is zero for bits
/// that are no code, `symbol << 8 | length` for a code, or `offset << 8 | SUB | more` for
/// codes longer than `bits`: those continue in a second table at `offset`, indexed by the next
/// `more` bits, whose entries hold the full code length.
struct Table {
    /// The entries: the first-level table, then the second-level tables.
    entries: Vec<u32>,
    /// The number of bits that index the first level.
    bits: u32,
}

impl Table {
    /// Makes an empty table, in which no bits are a code.
    fn new() -> Self {
        Self {
            entries: vec![0, 0],
            bits: 1,
        }
    }

    /// Returns the entry at `index`, or the invalid entry when there is none.
    #[inline]
    fn entry(&self, index: usize) -> u32 {
        self.entries.get(index).copied().unwrap_or(0)
    }

    /// Builds the table for the code whose symbol `i` has length `lens[i]` (0: unused).
    ///
    /// Returns false when the lengths are no usable code: when they claim more codes than
    /// exist, or leave codes unused. As in zlib, a code with no symbol at all is accepted
    /// (every use of it then fails), and `allow_single` accepts one lone code of length 1.
    fn build(&mut self, lens: &[u8], root: u32, allow_single: bool) -> bool {
        let mut count = [0u32; 16];
        for &len in lens {
            count[usize::from(len & 15)] += 1;
        }
        count[0] = 0;
        let Some(max) = (1..=MAX_BITS).rev().find(|&len| count[len as usize] != 0) else {
            self.entries.clear();
            self.entries.resize(2, 0);
            self.bits = 1;
            return true;
        };
        let mut left = 1u32;
        for &used in &count[1..] {
            let Some(rest) = (left << 1).checked_sub(used) else {
                return false;
            };
            left = rest;
        }
        if lens.len() > MAX_SYMBOLS + 32 || (left > 0 && !(allow_single && max == 1)) {
            return false;
        }
        // Sort the symbols by code length, then by value: the order of their codes.
        let mut next = [0usize; 16];
        let mut first_code = [0u32; 16];
        for len in 1..16 {
            next[len] = next[len - 1] + count[len - 1] as usize;
            first_code[len] = (first_code[len - 1] + count[len - 1]) << 1;
        }
        let mut sorted = [(0u32, 0u32, 0u32); MAX_SYMBOLS + 32];
        for (symbol, &len) in (0u32..).zip(lens) {
            let bits = u32::from(len & 15);
            let len = usize::from(len & 15);
            if len != 0 {
                sorted[next[len]] = (symbol, bits, first_code[len]);
                next[len] += 1;
                first_code[len] += 1;
            }
        }
        self.bits = root.min(max);
        self.fill(&sorted[..next[15]]);
        true
    }

    /// Writes the entries for the codes in `sorted` (symbol, length, code; in code order).
    fn fill(&mut self, sorted: &[(u32, u32, u32)]) {
        let root = self.bits;
        let size = 1usize << root;
        self.entries.clear();
        self.entries.resize(size, 0);
        let mut group = u32::MAX;
        let mut sub_at = 0usize;
        let mut sub_size = 0usize;
        for (at, &(symbol, len, code)) in sorted.iter().enumerate() {
            let reversed = (code.reverse_bits() >> (32 - len)) as usize;
            let entry = (symbol << 8) | len;
            if len <= root {
                let mut index = reversed;
                while index < size {
                    self.entries[index] = entry;
                    index += 1usize << len;
                }
                continue;
            }
            let prefix = code >> (len - root);
            if prefix != group {
                // The codes that share these first bits follow each other; the last is the
                // longest and sets the size of their second-level table.
                group = prefix;
                let longest = sorted[at..]
                    .iter()
                    .take_while(|&&(_, l, c)| c >> (l - root) == prefix)
                    .last()
                    .map_or(len, |&(_, l, _)| l);
                let more = longest - root;
                sub_at = self.entries.len();
                sub_size = 1usize << more;
                self.entries.resize(sub_at + sub_size, 0);
                let pointer = u32::try_from(sub_at).unwrap_or(0) << 8;
                self.entries[reversed & (size - 1)] = pointer | SUB | more;
            }
            let mut index = reversed >> root;
            while index < sub_size {
                self.entries[sub_at + index] = entry;
                index += 1usize << (len - root);
            }
        }
    }
}

/// The output of an inflate run and the rule that bounds it.
struct Sink {
    /// The bytes inflated so far.
    out: Vec<u8>,
    /// The most bytes the output may hold.
    limit: usize,
    /// Whether reaching the limit ends the run with success instead of an error.
    head: bool,
}

impl Sink {
    /// Whether the run has all the bytes it was asked for.
    #[inline]
    fn satisfied(&self) -> bool {
        self.head && self.out.len() >= self.limit
    }

    /// Makes room for `need` more bytes (which fit the limit) without passing the limit.
    #[inline]
    fn room(&mut self, need: usize) {
        let len = self.out.len();
        let capacity = self.out.capacity();
        if capacity - len >= need {
            return;
        }
        let wanted = capacity
            .saturating_mul(2)
            .max(len.saturating_add(need).saturating_add(4096))
            .min(self.limit)
            .max(len.saturating_add(need));
        self.out.reserve_exact(wanted - len);
    }

    /// Appends `len` bytes that repeat the output from `distance` bytes back.
    #[inline]
    fn copy(&mut self, distance: usize, len: usize) {
        let start = self.out.len() - distance;
        if distance >= len {
            self.out.extend_from_within(start..start + len);
        } else if distance == 1 {
            let byte = self.out[start];
            self.out.resize(start + 1 + len, byte);
        } else {
            let mut left = len;
            while left > 0 {
                let step = left.min(self.out.len() - start);
                self.out.extend_from_within(start..start + step);
                left -= step;
            }
        }
    }
}

/// Inflates the blocks of a zlib stream.
///
/// Returns the output and, when the stream was read to its end, the number of input bytes it
/// took. With `head` set the run ends as soon as `limit` bytes are out; without it, output
/// beyond `limit` is an error.
fn run(input: &[u8], limit: usize, head: bool) -> Result<(Vec<u8>, Option<usize>), ZlibError> {
    if head && limit == 0 {
        return Ok((Vec::new(), None));
    }
    let (Some(&cmf), Some(&flg)) = (input.first(), input.get(1)) else {
        return Err(ZlibError::Truncated);
    };
    if ((u32::from(cmf) << 8) | u32::from(flg)) % 31 != 0 {
        return Err(ZlibError::Corrupt("incorrect header check"));
    }
    if cmf & 0x0f != 8 {
        return Err(ZlibError::Corrupt("unknown compression method"));
    }
    if cmf >> 4 > 7 {
        return Err(ZlibError::Corrupt("invalid window size"));
    }
    if flg & 0x20 != 0 {
        return Err(ZlibError::Corrupt("preset dictionary"));
    }
    let mut bits = Bits {
        input,
        pos: 2,
        buf: 0,
        n: 0,
    };
    let guess = input.len().saturating_mul(4).clamp(64, 1 << 20);
    let mut sink = Sink {
        out: Vec::with_capacity(guess.min(limit)),
        limit,
        head,
    };
    let mut lit = Table::new();
    let mut dist = Table::new();
    let mut fixed: Option<(Table, Table)> = None;
    loop {
        let last = bits.take(1)?;
        match bits.take(2)? {
            0 => stored_block(&mut bits, &mut sink)?,
            1 => {
                let (fixed_lit, fixed_dist) = fixed.get_or_insert_with(fixed_tables);
                coded_block(&mut bits, &mut sink, fixed_lit, fixed_dist)?;
            }
            2 => {
                dynamic_tables(&mut bits, &mut lit, &mut dist)?;
                coded_block(&mut bits, &mut sink, &lit, &dist)?;
            }
            _ => return Err(ZlibError::Corrupt("invalid block type")),
        }
        if sink.satisfied() {
            return Ok((sink.out, None));
        }
        if last == 1 {
            break;
        }
    }
    let at = bits.align();
    let trailer = match at.checked_add(4).and_then(|end| input.get(at..end)) {
        Some(trailer) => trailer,
        // The head of a stream is all of it when it is short: its data ended, and only the
        // checksum after it is cut.
        None if head => return Ok((sink.out, None)),
        None => return Err(ZlibError::Truncated),
    };
    let stored = trailer
        .iter()
        .fold(0u32, |sum, &byte| (sum << 8) | u32::from(byte));
    if stored != adler32(&sink.out) {
        return Err(ZlibError::Checksum);
    }
    Ok((sink.out, Some(at + 4)))
}

/// Reads a stored block: a length, its complement and that many plain bytes.
fn stored_block(bits: &mut Bits<'_>, sink: &mut Sink) -> Result<(), ZlibError> {
    let at = bits.align();
    let header = at
        .checked_add(4)
        .and_then(|end| bits.input.get(at..end))
        .ok_or(ZlibError::Truncated)?;
    let len = u16::from_le_bytes([header[0], header[1]]);
    let check = u16::from_le_bytes([header[2], header[3]]);
    if len != !check {
        return Err(ZlibError::Corrupt("invalid stored block lengths"));
    }
    let start = at + 4;
    let mut want = usize::from(len);
    let free = sink.limit.saturating_sub(sink.out.len());
    if want > free {
        if !sink.head {
            return Err(ZlibError::TooLong);
        }
        want = free;
    }
    let data = bits.input.get(start..).unwrap_or(&[]);
    let step = want.min(data.len());
    sink.room(step);
    sink.out.extend_from_slice(&data[..step]);
    bits.pos = start + step;
    if step < want {
        return Err(ZlibError::Truncated);
    }
    Ok(())
}

/// Builds the decoding tables of the fixed code (RFC 1951, 3.2.6).
fn fixed_tables() -> (Table, Table) {
    let mut lens = [8u8; MAX_SYMBOLS];
    for len in &mut lens[144..256] {
        *len = 9;
    }
    for len in &mut lens[256..280] {
        *len = 7;
    }
    let mut lit = Table::new();
    let mut dist = Table::new();
    lit.build(&lens, LIT_ROOT, false);
    dist.build(&[5u8; 32], DIST_ROOT, false);
    (lit, dist)
}

/// Reads the header of a dynamic block and builds its two decoding tables.
fn dynamic_tables(bits: &mut Bits<'_>, lit: &mut Table, dist: &mut Table) -> Result<(), ZlibError> {
    let lit_count = bits.take(5)? as usize + 257;
    let dist_count = bits.take(5)? as usize + 1;
    let order_count = bits.take(4)? as usize + 4;
    if lit_count > 286 || dist_count > 30 {
        return Err(ZlibError::Corrupt("too many length or distance symbols"));
    }
    let mut order_lens = [0u8; 19];
    for &symbol in CL_ORDER.iter().take(order_count) {
        order_lens[usize::from(symbol)] = u8::try_from(bits.take(3)?).unwrap_or(0);
    }
    // The code length code is small; the distance table is free to hold it for a moment.
    if !dist.build(&order_lens, 7, false) {
        return Err(ZlibError::Corrupt("invalid code lengths set"));
    }
    let total = lit_count + dist_count;
    let mut lens = [0u8; 286 + 30];
    let mut at = 0usize;
    while at < total {
        if bits.n < 32 {
            bits.refill();
        }
        let symbol = bits.decode(dist, "invalid code lengths set")?;
        if symbol < 16 {
            lens[at] = u8::try_from(symbol).unwrap_or(0);
            at += 1;
            continue;
        }
        let (value, repeat) = match symbol {
            16 => {
                if at == 0 {
                    return Err(ZlibError::Corrupt("invalid bit length repeat"));
                }
                (lens[at - 1], 3 + bits.take(2)?)
            }
            17 => (0, 3 + bits.take(3)?),
            _ => (0, 11 + bits.take(7)?),
        };
        let end = at + repeat as usize;
        if end > total {
            return Err(ZlibError::Corrupt("invalid bit length repeat"));
        }
        for len in &mut lens[at..end] {
            *len = value;
        }
        at = end;
    }
    if lens[256] == 0 {
        return Err(ZlibError::Corrupt("invalid code -- missing end-of-block"));
    }
    if !lit.build(&lens[..lit_count], LIT_ROOT, true) {
        return Err(ZlibError::Corrupt("invalid literal/lengths set"));
    }
    if !dist.build(&lens[lit_count..total], DIST_ROOT, true) {
        return Err(ZlibError::Corrupt("invalid distances set"));
    }
    Ok(())
}

/// Reads the literals and matches of a block coded with `lit` and `dist`, up to its end.
fn coded_block(
    bits: &mut Bits<'_>,
    sink: &mut Sink,
    lit: &Table,
    dist: &Table,
) -> Result<(), ZlibError> {
    loop {
        if sink.satisfied() {
            return Ok(());
        }
        let free = sink.limit.saturating_sub(sink.out.len());
        sink.room(free.min(MAX_MATCH));
        if bits.n < 48 {
            bits.refill();
        }
        let symbol = bits.decode(lit, "invalid literal/length code")?;
        if let Ok(byte) = u8::try_from(symbol) {
            if free == 0 {
                return Err(ZlibError::TooLong);
            }
            sink.out.push(byte);
            continue;
        }
        if symbol == 256 {
            return Ok(());
        }
        let index = (symbol - 257) as usize;
        let (Some(&base), Some(&extra)) = (LEN_BASE.get(index), LEN_EXTRA.get(index)) else {
            return Err(ZlibError::Corrupt("invalid literal/length code"));
        };
        let mut len = usize::from(base) + bits.peek(u32::from(extra)) as usize;
        bits.skip(u32::from(extra))?;
        let index = bits.decode(dist, "invalid distance code")? as usize;
        let (Some(&base), Some(&extra)) = (DIST_BASE.get(index), DIST_EXTRA.get(index)) else {
            return Err(ZlibError::Corrupt("invalid distance code"));
        };
        let distance = usize::from(base) + bits.peek(u32::from(extra)) as usize;
        bits.skip(u32::from(extra))?;
        if distance > sink.out.len() {
            return Err(ZlibError::Corrupt("invalid distance too far back"));
        }
        if len > free {
            if !sink.head {
                return Err(ZlibError::TooLong);
            }
            len = free;
        }
        sink.copy(distance, len);
    }
}

/// The flag of a token that stands for a match (the others are literal bytes).
const MATCH_FLAG: u32 = 0x8000_0000;
/// The number of tokens after which a block is closed.
const BLOCK_TOKENS: usize = 16_384;
/// The most earlier positions the match search visits for one position.
const MAX_CHAIN: u32 = 128;
/// A match this long ends the search at once.
const NICE_MATCH: usize = 128;
/// A match this long is taken without looking for a better one at the next byte.
const LAZY_MATCH: usize = 16;
/// A match this long makes the search at the next byte four times shorter.
const GOOD_MATCH: usize = 8;
/// The farthest distance at which a match of the shortest length still pays off.
const TOO_FAR: usize = 4096;
/// The most bytes one stored block can hold.
const STORED_MAX: usize = 65_535;

/// Deflates `bytes` into a zlib stream.
///
/// The stream is valid for every zlib reader. Matches are found with hash chains and lazy
/// evaluation; each block is written stored, with the fixed code or with its own Huffman
/// codes, whichever is shortest. The same input always gives the same stream, and the time
/// spent is bounded per input byte.
pub fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut writer = BitWriter {
        out: Vec::with_capacity(bytes.len() / 2 + 16),
        buf: 0,
        n: 0,
    };
    writer.out.extend_from_slice(&[0x78, 0x9c]);
    let mut matcher = Matcher::new(bytes);
    let mut tokens: Vec<u32> = Vec::with_capacity(bytes.len().min(BLOCK_TOKENS) + 2);
    let mut start = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() {
        if tokens.len() >= BLOCK_TOKENS {
            write_block(&mut writer, &tokens, &bytes[start..pos], false);
            tokens.clear();
            start = pos;
        }
        pos = matcher.step(pos, &mut tokens);
    }
    write_block(&mut writer, &tokens, &bytes[start..], true);
    writer.align();
    writer.out.extend_from_slice(&adler32(bytes).to_be_bytes());
    writer.out
}

/// The output of a deflate run, written bit by bit from the low end of each byte.
struct BitWriter {
    /// The finished bytes.
    out: Vec<u8>,
    /// The bits not yet moved to `out`; the oldest is the lowest.
    buf: u64,
    /// The number of bits in `buf` (below 32 between calls).
    n: u32,
}

impl BitWriter {
    /// Appends the low `bits` bits of `value` (at most 32; the bits above must be zero).
    #[inline]
    fn put(&mut self, value: u32, bits: u32) {
        self.buf |= u64::from(value) << self.n;
        self.n += bits;
        if self.n >= 32 {
            self.out
                .extend_from_slice(&low_bits(self.buf, 32).to_le_bytes());
            self.buf >>= 32;
            self.n -= 32;
        }
    }

    /// Fills the last byte with zero bits and moves every bit to `out`.
    fn align(&mut self) {
        while self.n > 0 {
            self.out.push(self.buf.to_le_bytes()[0]);
            self.buf >>= 8;
            self.n = self.n.saturating_sub(8);
        }
    }
}

/// Finds repeated byte strings in the input with hash chains.
struct Matcher<'a> {
    /// The whole input.
    data: &'a [u8],
    /// For each hash of three bytes, the low 32 bits of the last position that had it.
    head: Vec<u32>,
    /// For each position (modulo the table size), the distance back to the position before
    /// it with the same hash; zero when there is none in reach.
    prev: Vec<u16>,
    /// The number of bits a hash is shifted down by to index `head`.
    shift: u32,
    /// The first position not yet entered into the tables.
    next: usize,
}

impl<'a> Matcher<'a> {
    /// Makes the tables for `data`, sized by its length.
    fn new(data: &'a [u8]) -> Self {
        let bits = data
            .len()
            .checked_ilog2()
            .map_or(0, |top| top + 1)
            .clamp(8, 15);
        let span = data.len().next_power_of_two().clamp(256, WINDOW);
        Self {
            data,
            head: vec![0; 1 << bits],
            prev: vec![0; span],
            shift: 32 - bits,
            next: 0,
        }
    }

    /// Enters `pos` into the tables and returns the distance back to the position before it
    /// with the same hash, or zero when none is in reach. `pos` needs three bytes after it.
    #[inline]
    fn insert(&mut self, pos: usize) -> usize {
        let Some(&[a, b, c]) = self.data.get(pos..pos + MIN_MATCH) else {
            return 0;
        };
        let key = u32::from(a) | (u32::from(b) << 8) | (u32::from(c) << 16);
        let slot = (key.wrapping_mul(0x9e37_79b1) >> self.shift) as usize;
        let current = u32::try_from(pos & 0xffff_ffff).unwrap_or(0);
        let mut back = current.wrapping_sub(self.head[slot]) as usize;
        self.head[slot] = current;
        if back > WINDOW || back > pos {
            back = 0;
        }
        let mask = self.prev.len() - 1;
        self.prev[pos & mask] = u16::try_from(back).unwrap_or(0);
        back
    }

    /// Enters every position before `end` that is not in the tables yet.
    #[inline]
    fn insert_until(&mut self, end: usize) {
        while self.next < end {
            self.insert(self.next);
            self.next += 1;
        }
    }

    /// Counts how many bytes at `a` and at `b` (after `a`) are the same, up to `max`.
    #[inline]
    fn common(&self, a: usize, b: usize, max: usize) -> usize {
        let mut same = 0usize;
        while same + 8 <= max {
            let (Some(x), Some(y)) = (le64(self.data, a + same), le64(self.data, b + same)) else {
                break;
            };
            if x != y {
                return same + ((x ^ y).trailing_zeros() >> 3) as usize;
            }
            same += 8;
        }
        while same < max && self.data.get(a + same) == self.data.get(b + same) {
            same += 1;
        }
        same
    }

    /// Looks for the longest match at `pos` that is longer than `beat`, visiting at most
    /// `chain` earlier positions, and enters `pos` into the tables. Returns its length and
    /// distance, or zeros when there is none.
    fn search(&mut self, pos: usize, beat: usize, chain: u32) -> (usize, usize) {
        self.insert_until(pos);
        if self.next != pos || pos + MIN_MATCH > self.data.len() {
            return (0, 0);
        }
        let mut back = self.insert(pos);
        self.next = pos + 1;
        let max = MAX_MATCH.min(self.data.len() - pos);
        let mut longest = beat.max(MIN_MATCH - 1);
        let mut longest_back = 0usize;
        let mask = self.prev.len() - 1;
        let mut left = chain;
        while back != 0 && back <= WINDOW && back <= pos && left > 0 && longest < max {
            let from = pos - back;
            if self.data.get(from + longest) == self.data.get(pos + longest) {
                let same = self.common(from, pos, max);
                if same > longest {
                    longest = same;
                    longest_back = back;
                    if same >= NICE_MATCH {
                        break;
                    }
                }
            }
            let step = usize::from(self.prev[from & mask]);
            if step == 0 {
                break;
            }
            back += step;
            left -= 1;
        }
        if longest_back == 0 || (longest == MIN_MATCH && longest_back > TOO_FAR) {
            return (0, 0);
        }
        (longest, longest_back)
    }

    /// Turns the input at `pos` into one match or one literal (or a few literals and a match,
    /// when a longer match starts just after) and returns the position after them.
    fn step(&mut self, pos: usize, tokens: &mut Vec<u32>) -> usize {
        let mut pos = pos;
        let (mut len, mut back) = self.search(pos, MIN_MATCH - 1, MAX_CHAIN);
        if len < MIN_MATCH {
            tokens.push(self.data.get(pos).map_or(0, |&byte| u32::from(byte)));
            return pos + 1;
        }
        while len < LAZY_MATCH && pos + 1 < self.data.len() {
            let chain = if len >= GOOD_MATCH {
                MAX_CHAIN / 4
            } else {
                MAX_CHAIN
            };
            let (later_len, later_back) = self.search(pos + 1, len, chain);
            if later_len <= len {
                break;
            }
            tokens.push(self.data.get(pos).map_or(0, |&byte| u32::from(byte)));
            pos += 1;
            len = later_len;
            back = later_back;
        }
        let len3 = u32::try_from(len - MIN_MATCH).unwrap_or(0);
        let back1 = u32::try_from(back - 1).unwrap_or(0);
        let token = MATCH_FLAG | (len3 << 16) | back1;
        tokens.push(token);
        self.insert_until(pos + len);
        pos + len
    }
}

/// Returns the index of the length symbol (0 for symbol 257) of a match length minus three.
#[inline]
fn length_index(len3: u32) -> usize {
    if len3 < 8 {
        len3 as usize
    } else if len3 >= 255 {
        28
    } else {
        let top = len3.ilog2();
        ((top - 1) * 4 + ((len3 >> (top - 2)) & 3)) as usize
    }
}

/// Returns the distance symbol of a match distance minus one.
#[inline]
fn distance_index(dist1: u32) -> usize {
    if dist1 < 4 {
        dist1 as usize
    } else {
        let top = dist1.ilog2();
        ((top * 2 + ((dist1 >> (top - 1)) & 1)) as usize).min(29)
    }
}

/// Returns the length of symbol `symbol` in the fixed literal/length code.
#[inline]
fn fixed_len(symbol: usize) -> u8 {
    match symbol {
        0..=143 | 280..=287 => 8,
        144..=255 => 9,
        _ => 7,
    }
}

/// Chooses code lengths of at most `limit` bits for symbols used `freq` times each.
///
/// Unused symbols get length zero, except that at least two symbols always get a code, so
/// that the code is complete. The lengths are those of a Huffman code, shortened where the
/// limit demands it.
fn code_lengths(freq: &[u32], limit: usize, lens: &mut [u8]) {
    let mut leaves: Vec<(u64, usize)> = freq
        .iter()
        .enumerate()
        .filter(|&(_, &count)| count > 0)
        .map(|(symbol, &count)| (u64::from(count), symbol))
        .collect();
    for (symbol, &count) in freq.iter().enumerate() {
        if leaves.len() >= 2 {
            break;
        }
        if count == 0 {
            leaves.push((1, symbol));
        }
    }
    leaves.sort_unstable();
    let leaf_count = leaves.len();
    if leaf_count < 2 {
        return;
    }
    // Build the Huffman tree: leaves and inner nodes are two queues, each sorted by weight.
    let total = 2 * leaf_count - 1;
    let mut weight: Vec<u64> = leaves.iter().map(|&(count, _)| count).collect();
    let mut parent = vec![0usize; total];
    let mut leaf = 0usize;
    let mut inner = leaf_count;
    for node in leaf_count..total {
        let mut sum = 0u64;
        for _ in 0..2 {
            let pick = if leaf < leaf_count && (inner >= node || weight[leaf] <= weight[inner]) {
                leaf += 1;
                leaf - 1
            } else {
                inner += 1;
                inner - 1
            };
            parent[pick] = node;
            sum += weight[pick];
        }
        weight.push(sum);
    }
    let mut depth = vec![0usize; total];
    for node in (0..total - 1).rev() {
        depth[node] = depth[parent[node]] + 1;
    }
    // Count the codes of each length, cut at the limit, and repair the code if that cut
    // made it claim more than there is.
    let mut count = [0u64; 16];
    let limit = limit.clamp(1, 15);
    for &deep in &depth[..leaf_count] {
        count[deep.min(limit)] += 1;
    }
    let mut claimed: u64 = (1..=limit).map(|len| count[len] << (limit - len)).sum();
    while claimed > 1u64 << limit {
        count[limit] = count[limit].saturating_sub(1);
        for len in (1..limit).rev() {
            if count[len] > 0 {
                count[len] -= 1;
                count[len + 1] += 2;
                break;
            }
        }
        claimed -= 1;
    }
    // The rarest symbols get the longest codes.
    let mut order = leaves.iter();
    for len in (1..=limit).rev() {
        for _ in 0..count[len] {
            if let Some(slot) = order.next().and_then(|&(_, symbol)| lens.get_mut(symbol)) {
                *slot = u8::try_from(len).unwrap_or(0);
            }
        }
    }
}

/// Returns the canonical code of each symbol, bit-reversed so that it can be written from
/// the low bit up.
fn canonical_codes(lens: &[u8]) -> Vec<u16> {
    let mut count = [0u16; 16];
    for &len in lens {
        count[usize::from(len & 15)] += 1;
    }
    count[0] = 0;
    let mut next = [0u16; 16];
    for len in 1..16 {
        next[len] = (next[len - 1].wrapping_add(count[len - 1])) << 1;
    }
    lens.iter()
        .map(|&len| {
            let len = len & 15;
            if len == 0 {
                return 0;
            }
            let code = next[usize::from(len)];
            next[usize::from(len)] = code.wrapping_add(1);
            code.reverse_bits() >> (16 - u32::from(len))
        })
        .collect()
}

/// The Huffman codes of one dynamic block and the header that describes them.
struct Plan {
    /// The code length of each literal/length symbol.
    lit_lens: [u8; 286],
    /// The code length of each distance symbol.
    dist_lens: [u8; 30],
    /// The code length of each symbol of the code length code.
    order_lens: [u8; 19],
    /// The lengths of both codes, run-length coded: symbol, then the value of its extra bits.
    runs: Vec<(u8, u8)>,
    /// The number of literal/length lengths the header lists.
    lit_count: usize,
    /// The number of distance lengths the header lists.
    dist_count: usize,
    /// The number of code length code lengths the header lists.
    order_count: usize,
    /// The size of the block header in bits.
    header_bits: u64,
}

/// Returns the number of extra bits after a symbol of the code length code.
fn run_extra(symbol: u8) -> u32 {
    match symbol {
        16 => 2,
        17 => 3,
        18 => 7,
        _ => 0,
    }
}

/// Run-length codes a list of code lengths as a dynamic block header does.
fn run_lengths(lens: &[u8]) -> Vec<(u8, u8)> {
    let mut runs = Vec::with_capacity(lens.len());
    let mut at = 0usize;
    while let Some(&value) = lens.get(at) {
        let mut same = lens[at..].iter().take_while(|&&len| len == value).count();
        at += same;
        if value != 0 {
            runs.push((value, 0));
            same -= 1;
        }
        let (symbol, least, most) = if value == 0 {
            (17u8, 3usize, 138usize)
        } else {
            (16u8, 3usize, 6usize)
        };
        while same >= least {
            let take = same.min(most);
            if take >= 11 {
                runs.push((18, u8::try_from(take - 11).unwrap_or(0)));
            } else {
                runs.push((symbol, u8::try_from(take - 3).unwrap_or(0)));
            }
            same -= take;
        }
        for _ in 0..same {
            runs.push((value, 0));
        }
    }
    runs
}

impl Plan {
    /// Chooses the codes for a block with the given symbol counts.
    fn new(lit_freq: &[u32; 286], dist_freq: &[u32; 30]) -> Self {
        let mut lit_lens = [0u8; 286];
        let mut dist_lens = [0u8; 30];
        code_lengths(lit_freq, 15, &mut lit_lens);
        code_lengths(dist_freq, 15, &mut dist_lens);
        let lit_count = lit_lens
            .iter()
            .rposition(|&len| len != 0)
            .map_or(257, |last| (last + 1).max(257));
        let dist_count = dist_lens
            .iter()
            .rposition(|&len| len != 0)
            .map_or(1, |last| last + 1);
        let mut all = Vec::with_capacity(lit_count + dist_count);
        all.extend_from_slice(&lit_lens[..lit_count]);
        all.extend_from_slice(&dist_lens[..dist_count]);
        let runs = run_lengths(&all);
        let mut order_freq = [0u32; 19];
        for &(symbol, _) in &runs {
            order_freq[usize::from(symbol)] += 1;
        }
        let mut order_lens = [0u8; 19];
        code_lengths(&order_freq, 7, &mut order_lens);
        let order_count = CL_ORDER
            .iter()
            .rposition(|&symbol| order_lens[usize::from(symbol)] != 0)
            .map_or(4, |last| (last + 1).max(4));
        let mut header_bits = 3 + 14 + 3 * order_count as u64;
        for &(symbol, _) in &runs {
            header_bits += u64::from(order_lens[usize::from(symbol)]);
            header_bits += u64::from(run_extra(symbol));
        }
        Self {
            lit_lens,
            dist_lens,
            order_lens,
            runs,
            lit_count,
            dist_count,
            order_count,
            header_bits,
        }
    }

    /// Writes the block header, the first three bits included.
    fn write_header(&self, writer: &mut BitWriter, last: bool) {
        writer.put(u32::from(last) | 4, 3);
        writer.put(u32::try_from(self.lit_count - 257).unwrap_or(0), 5);
        writer.put(u32::try_from(self.dist_count - 1).unwrap_or(0), 5);
        writer.put(u32::try_from(self.order_count - 4).unwrap_or(0), 4);
        for &symbol in CL_ORDER.iter().take(self.order_count) {
            writer.put(u32::from(self.order_lens[usize::from(symbol)]), 3);
        }
        let codes = canonical_codes(&self.order_lens);
        for &(symbol, extra) in &self.runs {
            let at = usize::from(symbol);
            writer.put(u32::from(codes[at]), u32::from(self.order_lens[at]));
            writer.put(u32::from(extra), run_extra(symbol));
        }
    }
}

/// Splits a match token into its length symbol index, length extra value, distance symbol
/// and distance extra value.
#[inline]
fn match_parts(token: u32) -> (usize, u32, usize, u32) {
    let len3 = (token >> 16) & 0xff;
    let dist1 = token & 0x7fff;
    let len_at = length_index(len3);
    let dist_at = distance_index(dist1);
    let len_extra = (len3 + 3).saturating_sub(u32::from(LEN_BASE[len_at]));
    let dist_extra = (dist1 + 1).saturating_sub(u32::from(DIST_BASE[dist_at]));
    (len_at, len_extra, dist_at, dist_extra)
}

/// Writes the tokens of a block and its end mark with the given codes.
fn write_tokens(writer: &mut BitWriter, tokens: &[u32], lit_lens: &[u8], dist_lens: &[u8]) {
    let lit_codes = canonical_codes(lit_lens);
    let dist_codes = canonical_codes(dist_lens);
    for &token in tokens {
        if token & MATCH_FLAG == 0 {
            let at = (token & 0xff) as usize;
            writer.put(u32::from(lit_codes[at]), u32::from(lit_lens[at]));
            continue;
        }
        let (len_at, len_extra, dist_at, dist_extra) = match_parts(token);
        let at = 257 + len_at;
        writer.put(u32::from(lit_codes[at]), u32::from(lit_lens[at]));
        writer.put(len_extra, u32::from(LEN_EXTRA[len_at]));
        writer.put(
            u32::from(dist_codes[dist_at]),
            u32::from(dist_lens[dist_at]),
        );
        writer.put(dist_extra, u32::from(DIST_EXTRA[dist_at]));
    }
    writer.put(u32::from(lit_codes[256]), u32::from(lit_lens[256]));
}

/// Writes `raw` as stored blocks.
fn write_stored(writer: &mut BitWriter, raw: &[u8], last: bool) {
    let mut rest = raw;
    loop {
        let (chunk, after) = rest.split_at(rest.len().min(STORED_MAX));
        rest = after;
        writer.put(u32::from(last && rest.is_empty()), 3);
        writer.align();
        let len = u16::try_from(chunk.len()).unwrap_or(0);
        writer.out.extend_from_slice(&len.to_le_bytes());
        writer.out.extend_from_slice(&(!len).to_le_bytes());
        writer.out.extend_from_slice(chunk);
        if rest.is_empty() {
            break;
        }
    }
}

/// Writes one block for `tokens`, which stand for the bytes `raw`, in the shortest of the
/// three block forms.
fn write_block(writer: &mut BitWriter, tokens: &[u32], raw: &[u8], last: bool) {
    let mut lit_freq = [0u32; 286];
    let mut dist_freq = [0u32; 30];
    let mut extra_bits = 0u64;
    for &token in tokens {
        if token & MATCH_FLAG == 0 {
            lit_freq[(token & 0xff) as usize] += 1;
        } else {
            let (len_at, _, dist_at, _) = match_parts(token);
            lit_freq[257 + len_at] += 1;
            dist_freq[dist_at] += 1;
            extra_bits += u64::from(LEN_EXTRA[len_at]) + u64::from(DIST_EXTRA[dist_at]);
        }
    }
    lit_freq[256] = 1;
    let plan = Plan::new(&lit_freq, &dist_freq);
    let mut dynamic_bits = plan.header_bits + extra_bits;
    let mut fixed_bits = 3 + extra_bits;
    for (symbol, &count) in lit_freq.iter().enumerate() {
        dynamic_bits += u64::from(count) * u64::from(plan.lit_lens[symbol]);
        fixed_bits += u64::from(count) * u64::from(fixed_len(symbol));
    }
    for (symbol, &count) in dist_freq.iter().enumerate() {
        dynamic_bits += u64::from(count) * u64::from(plan.dist_lens[symbol]);
        fixed_bits += u64::from(count) * 5;
    }
    let chunks = raw.len().div_ceil(STORED_MAX).max(1) as u64;
    let padding = u64::from((8 - (writer.n + 3) % 8) % 8);
    let stored_bits = 3 + padding + 32 + (chunks - 1) * 40 + 8 * raw.len() as u64;
    if stored_bits < fixed_bits.min(dynamic_bits) {
        write_stored(writer, raw, last);
    } else if fixed_bits <= dynamic_bits {
        let mut lens = [0u8; MAX_SYMBOLS];
        for (symbol, len) in lens.iter_mut().enumerate() {
            *len = fixed_len(symbol);
        }
        writer.put(u32::from(last) | 2, 3);
        write_tokens(writer, tokens, &lens, &[5u8; 30]);
    } else {
        plan.write_header(writer, last);
        write_tokens(writer, tokens, &plan.lit_lens, &plan.dist_lens);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level 0 (stored) zlib output for `sample(3)`.
    const L0: &str = "7801015a00a5ff6c696e6520303a2074686520717569636b2062726f776e20666f7820300a6c696e6520313a2074686520717569636b2062726f776e20666f7820310a6c696e6520323a2074686520717569636b2062726f776e20666f7820340a51aa1da6";
    /// Level 1 zlib output for `sample(24)` (a dynamic block).
    const L1: &str = "780175d2510ac2300cc6f1f79d224768d2b4b61e47d970383614458f2fd2e42ddff39f65c98f6eeb3e533ad3eb36d3e3bd5eef74791e9f9d96e34b69dafe95e3caa34a5c75d41cd73eaac695ebc825ce5246ae71cef6f529ce6aff6e71aeb6788f73b3ab1990717234a4263e01c0b1da060cecb8da058cf8ba09300274410684527c024094e63b00c62c7e0580ccd5df0f9054971420a9ea1380a436db418064913efd00b88ef737";
    /// Level 6 zlib output for `sample(24)` (a dynamic block).
    const L6: &str = "789c75d2510ac2300cc6f1f79d224768d2b4b61e47d970383614458f2fd2e42ddff39f65c98f6eeb3e533ad3eb36d3e3bd5eef74791e9f9d96e34b69dafe95e3caa34a5c75d41cd73eaa82c975e412672923d73867fbfa0416b37fb738575bbcc7b9d9d50cc838391a52139f00e0586d0306765ced02467cdd041801ba200342293e01204af31d006316bf0240e6eaef0748aa4b0a9054f509e80936db418064913efd00b88ef737";
    /// Level 9 zlib output for `sample(24)` (a dynamic block).
    const L9: &str = "78da7592410ec2300c04ef7d859f103b4e48780ea81515552b10089e8f50ec9bf73cca663df6b6ee33a533bd6e333ddeebf54e97e7f1d96939be94a6ed4f39a63ca8c45407cd31ed832a48ae0397184b19b8c638dbeb1328667fb718572bde63dc6c6a06ca38b934644d3c018863b5069c911d9b8091be6e06180974835c91614f0012a57907a0318b4fd1d196fc7e80497593024caa7a023ac1661d04982cd2a71fb88ef737";
    /// Level 9 zlib output for `mixed()` (a fixed block with overlapping matches).
    const MIX: &str = "78da4b4c4a4e1c45a388da8861148c82210a2a2a47e128a43e6460646266616563e7e0e4e2e6e1e5e3171014121611151397909492969195935750545256515553d7d0d4d2d6d1d5d33730343236313533b7b0b4b2b6b1b5b37770747276717573f7f0f4f2f6f1f5f30f080c0a0e090d0b8f888c8a8e898d8b4f0096bb29a969e9199959d939b979f9058545c525a565e5159555d535b575f50d8d4dcd2dad6ded1d9d5ddd3dbd7dfd13264e9a3c65eab4e93366ce9a3d67eebcf90b162e5abc64e9b2e52b56ae5abd66edbaf51b366edabc65ebb6ed3b76eedabd67efbefd070e1e3a7ce4e8b1e3274e9e3a7de6ecb9f3172e5eba7ce5eab5eb376edeba7de7eebdfb0f1e3e7afce4e9b3e72f5ebe7afde6edbbf71f3e7efafce5ebb7ef3f7efefafde7efbfff00d7727fbb";

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text
            .bytes()
            .map(|c| if c <= b'9' { c - b'0' } else { c - b'a' + 10 })
            .collect();
        digits
            .chunks(2)
            .map(|pair| pair[0] * 16 + pair[1])
            .collect()
    }

    fn sample(lines: u32) -> Vec<u8> {
        let mut text = String::new();
        for i in 0..lines {
            text.push_str("line ");
            text.push_str(&i.to_string());
            text.push_str(": the quick brown fox ");
            text.push_str(&(i * i).to_string());
            text.push('\n');
        }
        text.into_bytes()
    }

    fn mixed() -> Vec<u8> {
        let mut data = b"abc".repeat(200);
        data.extend_from_slice(&[0u8; 700]);
        data.extend_from_slice(&b"xy".repeat(300));
        data.extend(0u8..=255);
        data
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn byte(&mut self) -> u8 {
            self.next().to_le_bytes()[3]
        }

        fn below(&mut self, bound: usize) -> usize {
            usize::try_from(self.next() % (bound as u64)).unwrap_or(0)
        }

        fn bytes(&mut self, len: usize) -> Vec<u8> {
            (0..len).map(|_| self.byte()).collect()
        }
    }

    /// A megabyte or so of text, zero runs, random bytes and repeats of earlier parts.
    fn big_mixed(rng: &mut Rng, len: usize) -> Vec<u8> {
        let mut data = Vec::with_capacity(len + 5000);
        while data.len() < len {
            match rng.below(5) {
                0 => data.extend_from_slice(&sample(40)),
                1 => data.resize(data.len() + rng.below(3000), 0),
                2 => {
                    let count = rng.below(2000);
                    data.extend(rng.bytes(count));
                }
                3 => {
                    let count = 1 + rng.below(7);
                    let word = rng.bytes(count);
                    for _ in 0..rng.below(300) {
                        data.extend_from_slice(&word);
                    }
                }
                _ => {
                    let from = rng.below(data.len() + 1);
                    let to = (from + rng.below(4000)).min(data.len());
                    data.extend_from_within(from..to);
                }
            }
        }
        data
    }

    fn round_trip(data: &[u8]) -> usize {
        let packed = deflate(data);
        assert_eq!(packed, deflate(data), "deflate is deterministic");
        let back = inflate(&packed, data.len()).expect("own stream inflates");
        assert_eq!(back.consumed, packed.len());
        assert!(back.bytes == data, "round trip of {} bytes", data.len());
        packed.len()
    }

    #[test]
    fn round_trips_small_inputs() {
        assert_eq!(deflate(b""), hex("789c030000000001"));
        round_trip(b"");
        round_trip(b"a");
        round_trip(b"ab");
        round_trip(b"abc");
        round_trip(b"aaaa");
        for len in 0..300usize {
            let data: Vec<u8> = (0..len).map(|i| b"abcab"[i % 5]).collect();
            round_trip(&data);
        }
    }

    #[test]
    fn round_trips_repetitive_and_random_inputs() {
        let text = sample(2000);
        let packed = round_trip(&text);
        assert!(packed * 3 < text.len(), "text shrinks: {packed}");
        assert_eq!((deflate(&text)[2] >> 1) & 3, 2, "text uses a dynamic block");

        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let noise = rng.bytes(200_000);
        let packed = round_trip(&noise);
        assert!(
            packed <= noise.len() + noise.len() / 1000,
            "noise is stored"
        );
        assert_eq!((deflate(&noise)[2] >> 1) & 3, 0, "noise uses stored blocks");

        let small: Vec<u8> = (0..50_000).map(|_| rng.byte() & 3).collect();
        let packed = round_trip(&small);
        assert!(packed * 3 < small.len(), "two-bit bytes shrink: {packed}");
    }

    #[test]
    fn round_trips_long_runs() {
        let zeros = vec![0u8; 300_000];
        let packed = round_trip(&zeros);
        assert!(packed < 500, "zero run shrinks: {packed}");
        for period in 1..40usize {
            let data: Vec<u8> = (0..5000).map(|i| (i % period).to_le_bytes()[0]).collect();
            let packed = round_trip(&data);
            assert!(packed < 200, "period {period} shrinks: {packed}");
        }
        let mut rng = Rng(77);
        let mut data = rng.bytes(20_000);
        data.extend_from_within(0..20_000);
        data.extend_from_within(10_000..20_000);
        let packed = round_trip(&data);
        assert!(
            packed < 21_000,
            "far repeats within the window are found: {packed}"
        );
    }

    #[test]
    fn round_trips_a_megabyte_of_mixed_data() {
        let mut rng = Rng(42);
        let data = big_mixed(&mut rng, 1 << 20);
        let packed = round_trip(&data);
        assert!(packed < data.len() / 2, "mixed data shrinks: {packed}");
        for _ in 0..200 {
            let from = rng.below(data.len());
            let to = (from + rng.below(3000)).min(data.len());
            round_trip(&data[from..to]);
        }
    }

    #[test]
    fn inflates_streams_made_by_zlib() {
        for (stream, lines) in [(L0, 3), (L1, 24), (L6, 24), (L9, 24)] {
            let stream = hex(stream);
            let got = inflate(&stream, usize::MAX).expect("zlib stream inflates");
            assert_eq!(got.bytes, sample(lines));
            assert_eq!(got.consumed, stream.len());
        }
        assert_eq!((hex(L0)[2] >> 1) & 3, 0);
        assert_eq!((hex(L6)[2] >> 1) & 3, 2);
        assert_eq!((hex(MIX)[2] >> 1) & 3, 1);
        let got = inflate(&hex(MIX), 2156).expect("zlib stream inflates");
        assert_eq!(got.bytes, mixed());
    }

    #[test]
    fn reports_where_the_stream_ends() {
        for stream in [L0, L1, L6, L9, MIX] {
            let mut stream = hex(stream);
            let len = stream.len();
            let plain = inflate(&stream, usize::MAX).expect("inflates").bytes;
            stream.extend_from_slice(&[0xff; 9]);
            stream.extend_from_slice(&hex(L6));
            let got = inflate(&stream, usize::MAX).expect("inflates with trailing bytes");
            assert_eq!(got.consumed, len);
            assert_eq!(got.bytes, plain);
        }
        let mut two = deflate(b"first");
        let cut = two.len();
        two.extend_from_slice(&deflate(b"second"));
        let first = inflate(&two, 100).expect("first stream");
        assert_eq!(
            (first.bytes.as_slice(), first.consumed),
            (&b"first"[..], cut)
        );
        let second = inflate(&two[cut..], 100).expect("second stream");
        assert_eq!(second.bytes, b"second");
    }

    #[test]
    fn head_reads_only_what_it_needs() {
        for (stream, plain) in [(L0, sample(3)), (L6, sample(24)), (MIX, mixed())] {
            let stream = hex(stream);
            for want in [0usize, 1, 2, 7, 30, 89, 90, plain.len() - 1, plain.len()] {
                let want = want.min(plain.len());
                let got = inflate_head(&stream, want).expect("head");
                assert_eq!(got, &plain[..want]);
            }
            assert_eq!(inflate_head(&stream, plain.len() + 1).expect("all"), plain);
            assert_eq!(inflate_head(&stream, usize::MAX).expect("all"), plain);
            // Half the stream is enough for the first bytes, and garbage after it is not read.
            let mut half = stream[..stream.len() / 2].to_vec();
            assert_eq!(inflate_head(&half, 20).expect("head of half"), &plain[..20]);
            assert_eq!(inflate_head(&half, plain.len()), Err(ZlibError::Truncated));
            half.extend_from_slice(&[0xff; 64]);
            assert_eq!(inflate_head(&half, 20).expect("head of half"), &plain[..20]);
            // The checksum counts only when the stream ended before the wanted length.
            let mut bad = stream.clone();
            let last = bad.len() - 1;
            bad[last] ^= 1;
            assert_eq!(inflate_head(&bad, plain.len()).expect("no checksum"), plain);
            assert_eq!(
                inflate_head(&bad, plain.len() + 1),
                Err(ZlibError::Checksum)
            );
            // A checksum that is cut is not asked for: the data ended.
            bad.truncate(last);
            assert_eq!(inflate_head(&bad, plain.len() + 1).expect("all"), plain);
            bad.truncate(last - 3);
            assert_eq!(inflate_head(&bad, usize::MAX).expect("all"), plain);
        }
        assert_eq!(inflate_head(b"", 0), Ok(Vec::new()));
        assert_eq!(inflate_head(b"", 1), Err(ZlibError::Truncated));
    }

    #[test]
    fn every_prefix_is_truncated() {
        for stream in [L0, L1, L6, L9, MIX] {
            let stream = hex(stream);
            for len in 0..stream.len() {
                assert_eq!(
                    inflate(&stream[..len], usize::MAX),
                    Err(ZlibError::Truncated),
                    "prefix of {len} bytes"
                );
            }
        }
        let own = deflate(&sample(300));
        for len in 0..own.len() {
            assert_eq!(inflate(&own[..len], usize::MAX), Err(ZlibError::Truncated));
        }
    }

    #[test]
    fn bit_flips_never_panic() {
        let mut wrong = 0u32;
        let mut flips = 0u32;
        for (stream, plain) in [(L0, sample(3)), (L6, sample(24)), (MIX, mixed())] {
            let stream = hex(stream);
            for bit in 0..stream.len() * 8 {
                let mut bad = stream.clone();
                bad[bit / 8] ^= 1 << (bit % 8);
                flips += 1;
                match inflate(&bad, 1 << 16) {
                    Ok(got) => wrong += u32::from(got.bytes != plain),
                    Err(error) => assert_ne!(error.to_string(), ""),
                }
                let _ = inflate_head(&bad, 100);
                let _ = inflate(&bad, 50);
            }
            let last = stream.len() * 8 - 1;
            for bit in last - 31..=last {
                let mut bad = stream.clone();
                bad[bit / 8] ^= 1 << (bit % 8);
                assert_eq!(inflate(&bad, 1 << 16), Err(ZlibError::Checksum));
            }
        }
        assert!(
            wrong * 100 < flips,
            "{wrong} of {flips} flips gave other bytes"
        );
    }

    #[test]
    fn output_limit_is_exact() {
        for (stream, plain) in [(L0, sample(3)), (L6, sample(24)), (MIX, mixed())] {
            let stream = hex(stream);
            assert_eq!(inflate(&stream, plain.len()).expect("fits").bytes, plain);
            assert_eq!(inflate(&stream, plain.len() - 1), Err(ZlibError::TooLong));
            assert_eq!(inflate(&stream, 0), Err(ZlibError::TooLong));
        }
        let empty = deflate(b"");
        assert_eq!(inflate(&empty, 0).expect("empty fits").bytes, b"");
        for len in [1usize, 2, 258, 259, 1000] {
            let packed = deflate(&vec![7u8; len]);
            assert!(inflate(&packed, len).is_ok());
            assert_eq!(inflate(&packed, len - 1), Err(ZlibError::TooLong));
        }
    }

    #[test]
    fn refuses_a_bomb() {
        let zeros = vec![0u8; 16 << 20];
        let packed = deflate(&zeros);
        assert!(packed.len() < 40_000, "{}", packed.len());
        drop(zeros);
        for limit in [0usize, 1, 1000, 1 << 20, (16 << 20) - 1] {
            assert_eq!(inflate(&packed, limit), Err(ZlibError::TooLong));
        }
        assert_eq!(inflate_head(&packed, 1000).expect("head"), vec![0u8; 1000]);
        assert_eq!(
            inflate(&packed, 16 << 20).expect("fits").bytes.len(),
            16 << 20
        );
    }

    fn corrupt(stream: &[u8]) -> &'static str {
        match inflate(stream, 1 << 20) {
            Err(ZlibError::Corrupt(what)) => what,
            other => panic!("expected a corrupt stream, got {other:?}"),
        }
    }

    #[test]
    fn refuses_bad_headers() {
        assert_eq!(corrupt(&hex("789d030000000001")), "incorrect header check");
        assert_eq!(
            corrupt(&hex("7709030000000001")),
            "unknown compression method"
        );
        assert_eq!(corrupt(&hex("881c030000000001")), "invalid window size");
        assert_eq!(corrupt(&hex("78bb030000000001")), "preset dictionary");
        assert_eq!(inflate(&hex("78"), 9), Err(ZlibError::Truncated));
        assert_eq!(inflate(&hex("789c"), 9), Err(ZlibError::Truncated));
        assert_eq!(
            inflate(&hex("789c0300000000"), 9),
            Err(ZlibError::Truncated)
        );
        assert_eq!(
            inflate(&hex("789c030000000002"), 9),
            Err(ZlibError::Checksum)
        );
        // A smaller window than 32 KiB is fine.
        assert_eq!(
            inflate(&hex("081d030000000001"), 9)
                .expect("small window")
                .bytes,
            b""
        );
    }

    /// Starts a stream and its first block: the final bit and the block type.
    fn begin(kind: u32) -> BitWriter {
        let mut writer = BitWriter {
            out: vec![0x78, 0x9c],
            buf: 0,
            n: 0,
        };
        writer.put(1 | (kind << 1), 3);
        writer
    }

    /// Ends a stream with the checksum of the bytes it should inflate to.
    fn end(mut writer: BitWriter, plain: &[u8]) -> Vec<u8> {
        writer.align();
        writer.out.extend_from_slice(&adler32(plain).to_be_bytes());
        writer.out
    }

    /// Writes one symbol of the code with the given lengths.
    fn put_symbol(writer: &mut BitWriter, lens: &[u8], symbol: usize) {
        let codes = canonical_codes(lens);
        writer.put(u32::from(codes[symbol]), u32::from(lens[symbol]));
    }

    fn fixed_lens() -> Vec<u8> {
        (0..MAX_SYMBOLS).map(fixed_len).collect()
    }

    #[test]
    fn refuses_bad_blocks() {
        assert_eq!(corrupt(&end(begin(3), b"")), "invalid block type");
        assert_eq!(
            corrupt(&hex("789c010500fbff68656c6c6f062c0215")),
            "invalid stored block lengths"
        );
        let good = hex("789c010500faff68656c6c6f062c0215");
        assert_eq!(inflate(&good, 5).expect("stored").bytes, b"hello");
        assert_eq!(inflate(&good, 4), Err(ZlibError::TooLong));
        assert_eq!(inflate(&good[..10], 5), Err(ZlibError::Truncated));

        let lens = fixed_lens();
        // A match that reaches back before the start of the output.
        let mut writer = begin(1);
        put_symbol(&mut writer, &lens, usize::from(b'a'));
        put_symbol(&mut writer, &lens, 257);
        writer.put(1 << 4, 5);
        put_symbol(&mut writer, &lens, 256);
        assert_eq!(corrupt(&end(writer, b"")), "invalid distance too far back");
        // The same match one byte nearer is fine and overlaps itself.
        let mut writer = begin(1);
        put_symbol(&mut writer, &lens, usize::from(b'a'));
        put_symbol(&mut writer, &lens, 285);
        writer.put(0, 5);
        put_symbol(&mut writer, &lens, 256);
        let stream = end(writer, &[b'a'; 259]);
        assert_eq!(inflate(&stream, 259).expect("run").bytes, vec![b'a'; 259]);
        assert_eq!(inflate(&stream, 258), Err(ZlibError::TooLong));
        assert_eq!(inflate_head(&stream, 100).expect("head"), vec![b'a'; 100]);
        // Length symbols 286 and 287 and distance symbols 30 and 31 have codes but no meaning.
        for symbol in [286, 287] {
            let mut writer = begin(1);
            put_symbol(&mut writer, &lens, symbol);
            writer.put(0, 32);
            assert_eq!(corrupt(&end(writer, b"")), "invalid literal/length code");
        }
        for symbol in [30u32, 31] {
            let mut writer = begin(1);
            put_symbol(&mut writer, &lens, usize::from(b'a'));
            put_symbol(&mut writer, &lens, 257);
            writer.put(symbol.reverse_bits() >> 27, 5);
            writer.put(0, 32);
            assert_eq!(corrupt(&end(writer, b"")), "invalid distance code");
        }
    }

    /// Writes a dynamic block header that lists every code length plainly, four bits each.
    fn dynamic(lit_lens: &[u8], dist_lens: &[u8]) -> BitWriter {
        let mut writer = begin(2);
        writer.put(u32::try_from(lit_lens.len() - 257).expect("count"), 5);
        writer.put(u32::try_from(dist_lens.len() - 1).expect("count"), 5);
        writer.put(15, 4);
        for symbol in CL_ORDER {
            writer.put(if symbol < 16 { 4 } else { 0 }, 3);
        }
        for &len in lit_lens.iter().chain(dist_lens) {
            writer.put(u32::from(len).reverse_bits() >> 28, 4);
        }
        writer
    }

    fn lens_with(count: usize, set: &[(usize, u8)]) -> Vec<u8> {
        let mut lens = vec![0u8; count];
        for &(symbol, len) in set {
            lens[symbol] = len;
        }
        lens
    }

    #[test]
    fn checks_dynamic_code_sets_as_zlib_does() {
        let lit = lens_with(258, &[(97, 1), (256, 2), (257, 2)]);
        // One lone distance code of one bit is allowed.
        let mut writer = dynamic(&lit, &[1]);
        put_symbol(&mut writer, &lit, 97);
        put_symbol(&mut writer, &lit, 257);
        writer.put(0, 1);
        put_symbol(&mut writer, &lit, 256);
        let stream = end(writer, b"aaaa");
        assert_eq!(inflate(&stream, 4).expect("single code").bytes, b"aaaa");
        // Its unused other half is no code.
        let mut writer = dynamic(&lit, &[1]);
        put_symbol(&mut writer, &lit, 97);
        put_symbol(&mut writer, &lit, 257);
        writer.put(1, 1);
        writer.put(0, 32);
        assert_eq!(corrupt(&end(writer, b"")), "invalid distance code");
        // No distance code at all is allowed as long as no match uses one.
        let mut writer = dynamic(&lit, &[0]);
        put_symbol(&mut writer, &lit, 97);
        put_symbol(&mut writer, &lit, 256);
        assert_eq!(
            inflate(&end(writer, b"a"), 1).expect("literals").bytes,
            b"a"
        );
        let mut writer = dynamic(&lit, &[0]);
        put_symbol(&mut writer, &lit, 97);
        put_symbol(&mut writer, &lit, 257);
        writer.put(0, 32);
        assert_eq!(corrupt(&end(writer, b"")), "invalid distance code");
        // Other incomplete sets and over-subscribed sets are refused.
        let writer = dynamic(&lit, &[2]);
        assert_eq!(corrupt(&end(writer, b"")), "invalid distances set");
        let writer = dynamic(&lit, &[1, 1, 1]);
        assert_eq!(corrupt(&end(writer, b"")), "invalid distances set");
        let writer = dynamic(&lens_with(258, &[(97, 2), (256, 2)]), &[1]);
        assert_eq!(corrupt(&end(writer, b"")), "invalid literal/lengths set");
        let writer = dynamic(&lens_with(258, &[(97, 1), (98, 1), (256, 1)]), &[1]);
        assert_eq!(corrupt(&end(writer, b"")), "invalid literal/lengths set");
        let writer = dynamic(&lens_with(258, &[(97, 1), (98, 1)]), &[1]);
        assert_eq!(
            corrupt(&end(writer, b"")),
            "invalid code -- missing end-of-block"
        );
        // A lone end-of-block code of one bit is allowed too.
        let only_end = lens_with(257, &[(256, 1)]);
        let mut writer = dynamic(&only_end, &[0]);
        put_symbol(&mut writer, &only_end, 256);
        assert_eq!(inflate(&end(writer, b""), 0).expect("empty").bytes, b"");
    }

    #[test]
    fn checks_dynamic_headers_as_zlib_does() {
        // 287 literal/length symbols, then 31 distance symbols.
        let mut writer = begin(2);
        writer.put(30, 5);
        writer.put(0, 32);
        assert_eq!(
            corrupt(&end(writer, b"")),
            "too many length or distance symbols"
        );
        let mut writer = begin(2);
        writer.put(0, 5);
        writer.put(30, 5);
        writer.put(0, 32);
        assert_eq!(
            corrupt(&end(writer, b"")),
            "too many length or distance symbols"
        );
        // A code length code with a single code is incomplete.
        let mut writer = begin(2);
        writer.put(0, 14);
        writer.put(1, 3);
        writer.put(0, 32);
        assert_eq!(corrupt(&end(writer, b"")), "invalid code lengths set");
        // Code length code: symbols 16 and 0 with one bit each (16 is code 1, 0 is code 0).
        // A repeat with nothing before it is refused.
        let mut writer = begin(2);
        writer.put(0, 14);
        writer.put(1, 3);
        writer.put(0, 6);
        writer.put(1, 3);
        writer.put(1, 1);
        writer.put(0, 32);
        assert_eq!(corrupt(&end(writer, b"")), "invalid bit length repeat");
        // Code length code: symbols 18 and 1. Two runs of 138 zeros pass the 258 lengths.
        let mut writer = begin(2);
        writer.put(0, 10);
        writer.put(15, 4);
        for symbol in CL_ORDER {
            writer.put(u32::from(symbol == 18 || symbol == 1), 3);
        }
        for _ in 0..2 {
            writer.put(1, 1);
            writer.put(127, 7);
        }
        writer.put(0, 32);
        assert_eq!(corrupt(&end(writer, b"")), "invalid bit length repeat");
    }

    #[test]
    fn errors_describe_themselves() {
        let all = [
            ZlibError::Truncated,
            ZlibError::Corrupt("invalid block type"),
            ZlibError::TooLong,
            ZlibError::Checksum,
        ];
        for error in &all {
            let text = error.to_string();
            assert!(text.starts_with("zlib stream"), "{text}");
            let source: &dyn std::error::Error = error;
            assert!(source.source().is_none());
        }
        assert!(all[1].to_string().ends_with("invalid block type"));
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(&vec![0xff; 100_000]), 0x149a_302c);
    }

    #[test]
    fn symbols_cover_every_length_and_distance() {
        for len in 3..=258u32 {
            let at = length_index(len - 3);
            let base = u32::from(LEN_BASE[at]);
            assert!(
                base <= len && len - base < 1 << LEN_EXTRA[at],
                "length {len}"
            );
            assert!(
                at == 28 || len < u32::from(LEN_BASE[at + 1]),
                "length {len}"
            );
        }
        for dist in 1..=32_768u32 {
            let at = distance_index(dist - 1);
            let base = u32::from(DIST_BASE[at]);
            assert!(
                base <= dist && dist - base < 1 << DIST_EXTRA[at],
                "distance {dist}"
            );
        }
    }

    #[test]
    fn code_lengths_respect_the_limit() {
        // Fibonacci counts make the plain Huffman tree as deep as it can be.
        let mut freq = vec![1u32, 1];
        while freq.len() < 40 {
            freq.push(freq[freq.len() - 1] + freq[freq.len() - 2]);
        }
        for (count, limit) in [(40usize, 15usize), (19, 7), (30, 15), (3, 15), (2, 7)] {
            let mut lens = vec![0u8; count];
            code_lengths(&freq[..count], limit, &mut lens);
            let claimed: u32 = lens.iter().map(|&len| 1u32 << (15 - len)).sum();
            assert_eq!(claimed, 1 << 15, "complete code for {count} symbols");
            assert!(
                lens.iter()
                    .all(|&len| len >= 1 && usize::from(len) <= limit)
            );
            assert!(
                lens.windows(2).all(|pair| pair[0] >= pair[1]),
                "rare is long"
            );
        }
        // Fewer than two used symbols still give a complete code.
        for freq in [[0u32, 0, 0, 0], [0, 0, 9, 0], [5, 0, 0, 0]] {
            let mut lens = [0u8; 4];
            code_lengths(&freq, 15, &mut lens);
            assert_eq!(lens.iter().map(|&len| u32::from(len)).sum::<u32>(), 2);
            assert!(lens.iter().all(|&len| len <= 1));
        }
        let mut table = Table::new();
        assert!(table.build(&[2, 2, 2, 2], 10, false));
        assert!(!table.build(&[1, 1, 1], 10, true));
        assert!(!table.build(&[2, 2, 2], 10, true));
        assert!(table.build(&[1], 10, true));
        assert!(!table.build(&[1], 10, false));
        assert!(table.build(&[0, 0], 10, false));
    }
}
