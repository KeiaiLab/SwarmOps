//! CRC-32 (IEEE 802.3, the reflected polynomial 0xEDB88320): the part of the `crc32fast` crate's
//! interface that SwarmOps calls, a table of 256 words and a byte at a time.

const POLYNOMIAL: u32 = 0xEDB8_8320;

const fn table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i: u32 = 0;
    while i < 256 {
        let mut crc = i;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ POLYNOMIAL
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[i as usize] = crc;
        i += 1;
    }
    table
}

const TABLE: [u32; 256] = table();

/// A checksum fed its input in pieces: the pieces of an input, in order, give that input's
/// checksum however it is cut.
#[derive(Clone, Debug)]
pub struct Hasher {
    // The register, inverted as the algorithm keeps it between bytes.
    state: u32,
}

impl Hasher {
    /// The checksum of no input yet.
    pub fn new() -> Self {
        Self { state: !0 }
    }

    /// Feeds the input's next piece.
    pub fn update(&mut self, bytes: &[u8]) {
        let mut state = self.state;
        for &byte in bytes {
            state = TABLE[usize::from((state ^ u32::from(byte)).to_le_bytes()[0])] ^ (state >> 8);
        }
        self.state = state;
    }

    /// The checksum of the input fed.
    pub fn finalize(self) -> u32 {
        !self.state
    }
}

impl Default for Hasher {
    fn default() -> Self {
        Self::new()
    }
}

/// The checksum of `bytes`.
pub fn hash(bytes: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(bytes);
    hasher.finalize()
}
