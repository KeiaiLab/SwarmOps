//! BLAKE3-256, written from the specification in plain safe Rust: the unkeyed hash and the keyed
//! one, in one piece or fed in pieces. No SIMD, no threads and no extended output.

/// A digest's length, in bytes.
pub const OUT_LEN: usize = 32;
/// A key's length, in bytes.
pub const KEY_LEN: usize = 32;

const BLOCK_LEN: usize = 64;
// `BLOCK_LEN`, as the word a compression takes.
const BLOCK_LEN_WORD: u32 = 64;
const CHUNK_LEN: usize = 1024;
// A tree of 2^54 chunks holds 2^64 bytes, so no input fills the stack.
const MAX_DEPTH: usize = 54;

const CHUNK_START: u32 = 1 << 0;
const CHUNK_END: u32 = 1 << 1;
const PARENT: u32 = 1 << 2;
const ROOT: u32 = 1 << 3;
const KEYED_HASH: u32 = 1 << 4;

const IV: [u32; 8] = [
    0x6A09_E667,
    0xBB67_AE85,
    0x3C6E_F372,
    0xA54F_F53A,
    0x510E_527F,
    0x9B05_688C,
    0x1F83_D9AB,
    0x5BE0_CD19,
];

const MSG_PERMUTATION: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];

/// A 32-byte BLAKE3 digest. Two digests compare in time that does not depend on where they
/// differ.
#[derive(Clone, Copy)]
pub struct Hash([u8; OUT_LEN]);

impl Hash {
    /// The digest whose bytes are `bytes`.
    pub const fn from_bytes(bytes: [u8; OUT_LEN]) -> Self {
        Self(bytes)
    }

    /// The digest's bytes.
    pub const fn as_bytes(&self) -> &[u8; OUT_LEN] {
        &self.0
    }

    /// Lowercase hex, 64 characters.
    pub fn to_hex(self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(2 * OUT_LEN);
        for byte in self.0 {
            out.push(char::from(DIGITS[usize::from(byte >> 4)]));
            out.push(char::from(DIGITS[usize::from(byte & 0x0F)]));
        }
        out
    }
}

impl PartialEq for Hash {
    fn eq(&self, other: &Self) -> bool {
        let mut diff = 0u8;
        for i in 0..OUT_LEN {
            diff |= self.0[i] ^ other.0[i];
        }
        diff == 0
    }
}

impl Eq for Hash {}

impl From<[u8; OUT_LEN]> for Hash {
    fn from(bytes: [u8; OUT_LEN]) -> Self {
        Self(bytes)
    }
}

impl From<Hash> for [u8; OUT_LEN] {
    fn from(hash: Hash) -> Self {
        hash.0
    }
}

impl std::fmt::Debug for Hash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Hash({})", self.to_hex())
    }
}

fn g(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize, mx: u32, my: u32) {
    state[a] = state[a].wrapping_add(state[b]).wrapping_add(mx);
    state[d] = (state[d] ^ state[a]).rotate_right(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_right(12);
    state[a] = state[a].wrapping_add(state[b]).wrapping_add(my);
    state[d] = (state[d] ^ state[a]).rotate_right(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_right(7);
}

fn round(state: &mut [u32; 16], m: &[u32; 16]) {
    // The columns.
    g(state, 0, 4, 8, 12, m[0], m[1]);
    g(state, 1, 5, 9, 13, m[2], m[3]);
    g(state, 2, 6, 10, 14, m[4], m[5]);
    g(state, 3, 7, 11, 15, m[6], m[7]);
    // The diagonals.
    g(state, 0, 5, 10, 15, m[8], m[9]);
    g(state, 1, 6, 11, 12, m[10], m[11]);
    g(state, 2, 7, 8, 13, m[12], m[13]);
    g(state, 3, 4, 9, 14, m[14], m[15]);
}

fn permute(m: &mut [u32; 16]) {
    let mut permuted = [0u32; 16];
    for i in 0..16 {
        permuted[i] = m[MSG_PERMUTATION[i]];
    }
    *m = permuted;
}

fn compress(
    chaining_value: &[u32; 8],
    block_words: &[u32; 16],
    counter: u64,
    block_len: u32,
    flags: u32,
) -> [u32; 16] {
    let mut state = [0u32; 16];
    state[..8].copy_from_slice(chaining_value);
    state[8..12].copy_from_slice(&IV[..4]);
    // The counter's low and high halves.
    state[12] = (counter & 0xFFFF_FFFF) as u32;
    state[13] = (counter >> 32) as u32;
    state[14] = block_len;
    state[15] = flags;
    let mut block = *block_words;
    for step in 0..7 {
        if step > 0 {
            permute(&mut block);
        }
        round(&mut state, &block);
    }
    for i in 0..8 {
        state[i] ^= state[i + 8];
        state[i + 8] ^= chaining_value[i];
    }
    state
}

fn first_8_words(output: [u32; 16]) -> [u32; 8] {
    let mut words = [0u32; 8];
    words.copy_from_slice(&output[..8]);
    words
}

fn words_from_block(block: &[u8; BLOCK_LEN]) -> [u32; 16] {
    let mut words = [0u32; 16];
    for i in 0..16 {
        words[i] = u32::from_le_bytes([
            block[4 * i],
            block[4 * i + 1],
            block[4 * i + 2],
            block[4 * i + 3],
        ]);
    }
    words
}

fn words_from_key(key: &[u8; KEY_LEN]) -> [u32; 8] {
    let mut words = [0u32; 8];
    for i in 0..8 {
        words[i] = u32::from_le_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
    }
    words
}

/// One compression that has not run yet: a chunk's last block, or a parent node. It gives a
/// chaining value for the node above it, or the digest if it is the root.
#[derive(Clone, Copy)]
struct Output {
    input_chaining_value: [u32; 8],
    block_words: [u32; 16],
    counter: u64,
    block_len: u32,
    flags: u32,
}

impl Output {
    fn chaining_value(&self) -> [u32; 8] {
        first_8_words(compress(
            &self.input_chaining_value,
            &self.block_words,
            self.counter,
            self.block_len,
            self.flags,
        ))
    }

    fn root_hash(&self) -> Hash {
        let words = compress(
            &self.input_chaining_value,
            &self.block_words,
            0,
            self.block_len,
            self.flags | ROOT,
        );
        let mut bytes = [0u8; OUT_LEN];
        for i in 0..8 {
            bytes[4 * i..4 * i + 4].copy_from_slice(&words[i].to_le_bytes());
        }
        Hash(bytes)
    }
}

#[derive(Clone)]
struct ChunkState {
    chaining_value: [u32; 8],
    chunk_counter: u64,
    block: [u8; BLOCK_LEN],
    block_len: usize,
    blocks_compressed: usize,
    flags: u32,
}

impl ChunkState {
    fn new(key_words: [u32; 8], chunk_counter: u64, flags: u32) -> Self {
        Self {
            chaining_value: key_words,
            chunk_counter,
            block: [0; BLOCK_LEN],
            block_len: 0,
            blocks_compressed: 0,
            flags,
        }
    }

    fn len(&self) -> usize {
        BLOCK_LEN * self.blocks_compressed + self.block_len
    }

    fn start_flag(&self) -> u32 {
        if self.blocks_compressed == 0 {
            CHUNK_START
        } else {
            0
        }
    }

    /// Takes all of `input`, which the caller has cut so that the chunk does not pass
    /// `CHUNK_LEN` bytes.
    fn update(&mut self, input: &[u8]) {
        let mut at = 0;
        while at < input.len() {
            // A full block is compressed only when more input follows it, so that the chunk's
            // last block, full or not, is left for `output`.
            if self.block_len == BLOCK_LEN {
                let block_words = words_from_block(&self.block);
                self.chaining_value = first_8_words(compress(
                    &self.chaining_value,
                    &block_words,
                    self.chunk_counter,
                    BLOCK_LEN_WORD,
                    self.flags | self.start_flag(),
                ));
                self.blocks_compressed += 1;
                self.block = [0; BLOCK_LEN];
                self.block_len = 0;
            }
            let want = BLOCK_LEN - self.block_len;
            let left = input.len() - at;
            let take = if want < left { want } else { left };
            self.block[self.block_len..self.block_len + take]
                .copy_from_slice(&input[at..at + take]);
            self.block_len += take;
            at += take;
        }
    }

    fn output(&self) -> Output {
        Output {
            input_chaining_value: self.chaining_value,
            block_words: words_from_block(&self.block),
            counter: self.chunk_counter,
            // At most `BLOCK_LEN`, so the conversion never fails.
            block_len: u32::try_from(self.block_len).unwrap_or(BLOCK_LEN_WORD),
            flags: self.flags | self.start_flag() | CHUNK_END,
        }
    }
}

fn parent_output(left: &[u32; 8], right: &[u32; 8], key_words: &[u32; 8], flags: u32) -> Output {
    let mut block_words = [0u32; 16];
    block_words[..8].copy_from_slice(left);
    block_words[8..].copy_from_slice(right);
    Output {
        input_chaining_value: *key_words,
        block_words,
        counter: 0,
        block_len: BLOCK_LEN_WORD,
        flags: PARENT | flags,
    }
}

/// A hash fed its input in pieces: the pieces of an input, in order, give that input's digest
/// however it is cut.
#[derive(Clone)]
pub struct Hasher {
    chunk_state: ChunkState,
    key_words: [u32; 8],
    // The chaining values of the finished subtrees, the largest first: one for each set bit of
    // the count of finished chunks.
    cv_stack: [[u32; 8]; MAX_DEPTH],
    cv_stack_len: usize,
    flags: u32,
}

impl Hasher {
    fn with_key_words(key_words: [u32; 8], flags: u32) -> Self {
        Self {
            chunk_state: ChunkState::new(key_words, 0, flags),
            key_words,
            cv_stack: [[0; 8]; MAX_DEPTH],
            cv_stack_len: 0,
            flags,
        }
    }

    /// The unkeyed hash, before any input.
    pub fn new() -> Self {
        Self::with_key_words(IV, 0)
    }

    /// The hash keyed with `key`, before any input.
    pub fn new_keyed(key: &[u8; KEY_LEN]) -> Self {
        Self::with_key_words(words_from_key(key), KEYED_HASH)
    }

    /// A finished chunk's chaining value joins the stack: it is merged with each finished
    /// subtree of its own size, one for each trailing zero bit of `total_chunks`, the count of
    /// chunks finished with this one.
    fn add_chunk_chaining_value(&mut self, chaining_value: [u32; 8], total_chunks: u64) {
        let mut new_cv = chaining_value;
        let mut total = total_chunks;
        while total & 1 == 0 && self.cv_stack_len > 0 {
            self.cv_stack_len -= 1;
            let left = self.cv_stack[self.cv_stack_len];
            new_cv = parent_output(&left, &new_cv, &self.key_words, self.flags).chaining_value();
            total >>= 1;
        }
        if self.cv_stack_len < MAX_DEPTH {
            self.cv_stack[self.cv_stack_len] = new_cv;
            self.cv_stack_len += 1;
        }
    }

    /// Feeds the input's next piece.
    pub fn update(&mut self, input: &[u8]) -> &mut Self {
        let mut at = 0;
        while at < input.len() {
            // A full chunk is finished only when more input follows it, so that the last chunk,
            // full or not, is left for `finalize`.
            if self.chunk_state.len() == CHUNK_LEN {
                let chunk_cv = self.chunk_state.output().chaining_value();
                let total_chunks = self.chunk_state.chunk_counter + 1;
                self.add_chunk_chaining_value(chunk_cv, total_chunks);
                self.chunk_state = ChunkState::new(self.key_words, total_chunks, self.flags);
            }
            let want = CHUNK_LEN - self.chunk_state.len();
            let left = input.len() - at;
            let take = if want < left { want } else { left };
            self.chunk_state.update(&input[at..at + take]);
            at += take;
        }
        self
    }

    /// The digest of the input fed so far. The hasher is unchanged, and takes more input.
    pub fn finalize(&self) -> Hash {
        let mut output = self.chunk_state.output();
        let mut remaining = self.cv_stack_len;
        while remaining > 0 {
            remaining -= 1;
            output = parent_output(
                &self.cv_stack[remaining],
                &output.chaining_value(),
                &self.key_words,
                self.flags,
            );
        }
        output.root_hash()
    }
}

impl Default for Hasher {
    fn default() -> Self {
        Self::new()
    }
}

/// How much input was fed is not kept apart from the tree, so this shows only the kind.
impl std::fmt::Debug for Hasher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hasher")
            .field("keyed", &(self.flags & KEYED_HASH != 0))
            .finish_non_exhaustive()
    }
}

/// The unkeyed digest of `input`.
pub fn hash(input: &[u8]) -> Hash {
    let mut hasher = Hasher::new();
    hasher.update(input);
    hasher.finalize()
}

/// The digest of `input` keyed with `key`.
pub fn keyed_hash(key: &[u8; KEY_LEN], input: &[u8]) -> Hash {
    let mut hasher = Hasher::new_keyed(key);
    hasher.update(input);
    hasher.finalize()
}
