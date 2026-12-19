// SHA-1 with collision detection (SHA-1DC).
//
// Origin: a port of the scalar path of the crate sha1dc 0.1.5 by Sam Reis
// (https://github.com/srijs/sha1dc, files src/lib.rs, src/block.rs, src/block/rounds.rs,
// src/block/backend/scalar.rs, src/ubc_check.rs, src/ubc_check/scalar.rs and, for the tests,
// src/ubc_check/upstream.rs), which itself follows sha1collisiondetection by Marc Stevens and
// Dan Shumow (https://github.com/cr-marcstevens/sha1collisiondetection, lib/sha1.c and
// lib/ubc_check.c). Licence of both: MIT (sha1dc: MIT OR Apache-2.0).
//   Copyright (c) 2017 Marc Stevens (Cryptology Group, Centrum Wiskunde & Informatica)
//   Copyright (c) 2017 Dan Shumow (Microsoft Research)
//   Copyright (c) 2026 Sam Reis

//! SHA-1 that notices collision attacks, as Git and gix compute object ids.
//!
//! The digest of ordinary input is plain SHA-1. While hashing, every 64-byte block is tested for
//! the marks a known collision attack leaves behind (the method of Marc Stevens and Dan Shumow):
//! a cheap filter over the expanded message (the unavoidable bit conditions) names the attack
//! classes the block could belong to, and for each of those the block of the other message of
//! the colliding pair is rebuilt and compressed again. If it meets the same chaining value, the
//! input is part of an attack and no digest is handed out.
//!
//! The settings are those gix uses: the filter is on, the recompression is done in full, a
//! detection does not change the digest but refuses it, and collisions that only work against
//! SHA-1 with fewer rounds are not reported.

use std::fmt;

/// The chaining value every SHA-1 computation starts from.
const INITIAL: [u32; 5] = [
    0x6745_2301,
    0xEFCD_AB89,
    0x98BA_DCFE,
    0x1032_5476,
    0xC3D2_E1F0,
];

/// The size of a block in bytes.
const BLOCK: usize = 64;

/// The round constant of steps 0 to 19.
const K0: u32 = 0x5A82_7999;
/// The round constant of steps 20 to 39.
const K1: u32 = 0x6ED9_EBA1;
/// The round constant of steps 40 to 59.
const K2: u32 = 0x8F1B_BCDC;
/// The round constant of steps 60 to 79.
const K3: u32 = 0xCA62_C1D6;

/// A SHA-1 computation in progress that also looks for collision attacks in what it is fed.
#[derive(Clone)]
#[non_exhaustive]
pub struct Sha1 {
    /// The chaining value after the blocks compressed so far.
    state: [u32; 5],
    /// How many bytes were fed in, modulo 2^64.
    len: u64,
    /// The bytes of a block that is not complete yet.
    buffer: [u8; BLOCK],
    /// How many bytes of the buffer are in use; always less than a block.
    fill: usize,
    /// Whether a block compressed so far was part of a collision attack.
    found: bool,
}

impl Sha1 {
    /// Starts a computation over no input.
    pub fn new() -> Sha1 {
        Sha1 {
            state: INITIAL,
            len: 0,
            buffer: [0; BLOCK],
            fill: 0,
            found: false,
        }
    }

    /// Feeds more input in. Feeding it in pieces gives the same result as feeding it at once.
    pub fn update(&mut self, bytes: &[u8]) {
        let mut data = bytes;
        self.len = self
            .len
            .wrapping_add(u64::try_from(data.len()).unwrap_or(u64::MAX));

        if self.fill > 0 {
            let room = BLOCK.saturating_sub(self.fill);
            let take = room.min(data.len());
            let (head, rest) = data.split_at(take);
            if let Some(free) = self.buffer.get_mut(self.fill..self.fill + take) {
                free.copy_from_slice(head);
            }
            data = rest;
            self.fill += take;
            if self.fill < BLOCK {
                return;
            }
            compress(&mut self.state, &mut self.found, &self.buffer);
            self.fill = 0;
        }

        let whole = data.len() - data.len() % BLOCK;
        let (full, rest) = data.split_at(whole);
        compress(&mut self.state, &mut self.found, full);
        if let Some(free) = self.buffer.get_mut(..rest.len()) {
            free.copy_from_slice(rest);
        }
        self.fill = rest.len();
    }

    /// Ends the computation and gives the digest, or nothing when the input held a block of a
    /// SHA-1 collision attack. Such a digest is shared with another, crafted input and must not
    /// be relied on, which is why it is not handed out.
    pub fn finish(self) -> Option<[u8; 20]> {
        let mut state = self.state;
        let mut found = self.found;
        let fill = self.fill.min(BLOCK - 1);

        // The padding: the bytes left over, a one bit, zeros, and the length in bits.
        let mut last = [0u8; 2 * BLOCK];
        if let (Some(to), Some(from)) = (last.get_mut(..fill), self.buffer.get(..fill)) {
            to.copy_from_slice(from);
        }
        if let Some(marker) = last.get_mut(fill) {
            *marker = 0x80;
        }
        let total = if fill < BLOCK - 8 { BLOCK } else { 2 * BLOCK };
        let bits = self.len.wrapping_shl(3);
        if let Some(to) = last.get_mut(total - 8..total) {
            to.copy_from_slice(&bits.to_be_bytes());
        }
        if let Some(padded) = last.get(..total) {
            compress(&mut state, &mut found, padded);
        }

        if found {
            return None;
        }
        let mut out = [0u8; 20];
        for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
            *bytes = word.to_be_bytes();
        }
        Some(out)
    }
}

impl Default for Sha1 {
    fn default() -> Sha1 {
        Sha1::new()
    }
}

impl fmt::Debug for Sha1 {
    /// Shows how far the computation is, and none of the input.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sha1")
            .field("len", &self.len)
            .field("collision_detected", &self.found)
            .finish_non_exhaustive()
    }
}

/// Gives the digest of the parts put one after the other, or nothing when they hold a block of a
/// SHA-1 collision attack.
pub fn digest(parts: &[&[u8]]) -> Option<[u8; 20]> {
    let mut hasher = Sha1::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finish()
}

/// Compresses whole blocks into the chaining value and tests each one for a collision attack.
/// Bytes after the last whole block are ignored; the callers pass none.
fn compress(state: &mut [u32; 5], found: &mut bool, blocks: &[u8]) {
    let mut schedule = [0u32; 80];
    for block in blocks.as_chunks::<BLOCK>().0 {
        let mut message = [0u32; 16];
        for (word, bytes) in message.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        let (state_58, state_65) = compress_spill(state, &message, &mut schedule);
        let candidates = ubc_check(&schedule);
        if candidates != 0 && attacked(&schedule, &state_58, &state_65, state, candidates) {
            *found = true;
        }
    }
}

/// The choice function of steps 0 to 19.
#[inline]
fn ch(x: u32, y: u32, z: u32) -> u32 {
    z ^ (x & (y ^ z))
}

/// The parity function of steps 20 to 39 and 60 to 79.
#[inline]
fn parity(x: u32, y: u32, z: u32) -> u32 {
    x ^ y ^ z
}

/// The majority function of steps 40 to 59.
#[inline]
fn maj(x: u32, y: u32, z: u32) -> u32 {
    (x & y) | (z & (x | y))
}

// One step. It writes the new word over the fifth one and rotates the second; the caller renames
// the five words one place round, so after five steps the names line up again.
macro_rules! step {
    ($f:ident, $k:expr, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $w:expr) => {{
        $e = $e.wrapping_add(
            $a.rotate_left(5)
                .wrapping_add($f($b, $c, $d))
                .wrapping_add($k)
                .wrapping_add($w),
        );
        $b = $b.rotate_left(30);
    }};
}

// One step backwards: undoes the rotation, then takes the added word off again.
macro_rules! unstep {
    ($f:ident, $k:expr, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $w:expr) => {{
        $c = $c.rotate_right(30);
        $a = $a.wrapping_sub(
            $b.rotate_left(5)
                .wrapping_add($f($c, $d, $e))
                .wrapping_add($k)
                .wrapping_add($w),
        );
    }};
}

// One step over a word of the block itself, which is stored in the schedule on the way.
macro_rules! step_load {
    ($f:ident, $k:expr, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $w:ident, $m:ident, $t:expr) => {{
        let word = $m[$t];
        $w[$t] = word;
        step!($f, $k, $a, $b, $c, $d, $e, word);
    }};
}

// One step that first expands the schedule word it needs.
macro_rules! step_expand {
    ($f:ident, $k:expr, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $w:ident, $t:expr) => {{
        let word = ($w[$t - 3] ^ $w[$t - 8] ^ $w[$t - 14] ^ $w[$t - 16]).rotate_left(1);
        $w[$t] = word;
        step!($f, $k, $a, $b, $c, $d, $e, word);
    }};
}

// Five steps over the block itself, which is one turn of the names.
macro_rules! five_load {
    ($f:ident, $k:expr, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $w:ident, $m:ident, $t:expr) => {{
        step_load!($f, $k, $a, $b, $c, $d, $e, $w, $m, $t);
        step_load!($f, $k, $e, $a, $b, $c, $d, $w, $m, $t + 1);
        step_load!($f, $k, $d, $e, $a, $b, $c, $w, $m, $t + 2);
        step_load!($f, $k, $c, $d, $e, $a, $b, $w, $m, $t + 3);
        step_load!($f, $k, $b, $c, $d, $e, $a, $w, $m, $t + 4);
    }};
}

// Five expanding steps, which is one turn of the names.
macro_rules! five_expand {
    ($f:ident, $k:expr, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $w:ident, $t:expr) => {{
        step_expand!($f, $k, $a, $b, $c, $d, $e, $w, $t);
        step_expand!($f, $k, $e, $a, $b, $c, $d, $w, $t + 1);
        step_expand!($f, $k, $d, $e, $a, $b, $c, $w, $t + 2);
        step_expand!($f, $k, $c, $d, $e, $a, $b, $w, $t + 3);
        step_expand!($f, $k, $b, $c, $d, $e, $a, $w, $t + 4);
    }};
}

// Five steps over the schedule of the other message of a pair, which is this block's schedule
// with the difference of the attack class XORed in, formed a word at a time.
macro_rules! five_pair {
    ($f:ident, $k:expr, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $w:ident, $x:ident, $t:expr) => {{
        step!($f, $k, $a, $b, $c, $d, $e, $w[$t] ^ $x[$t]);
        step!($f, $k, $e, $a, $b, $c, $d, $w[$t + 1] ^ $x[$t + 1]);
        step!($f, $k, $d, $e, $a, $b, $c, $w[$t + 2] ^ $x[$t + 2]);
        step!($f, $k, $c, $d, $e, $a, $b, $w[$t + 3] ^ $x[$t + 3]);
        step!($f, $k, $b, $c, $d, $e, $a, $w[$t + 4] ^ $x[$t + 4]);
    }};
}

// The same five steps backwards.
macro_rules! unfive_pair {
    ($f:ident, $k:expr, $a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $w:ident, $x:ident, $t:expr) => {{
        unstep!($f, $k, $a, $b, $c, $d, $e, $w[$t + 4] ^ $x[$t + 4]);
        unstep!($f, $k, $b, $c, $d, $e, $a, $w[$t + 3] ^ $x[$t + 3]);
        unstep!($f, $k, $c, $d, $e, $a, $b, $w[$t + 2] ^ $x[$t + 2]);
        unstep!($f, $k, $d, $e, $a, $b, $c, $w[$t + 1] ^ $x[$t + 1]);
        unstep!($f, $k, $e, $a, $b, $c, $d, $w[$t] ^ $x[$t]);
    }};
}

/// Adds two chaining values word by word.
#[inline]
fn add(left: [u32; 5], right: [u32; 5]) -> [u32; 5] {
    let [l0, l1, l2, l3, l4] = left;
    let [r0, r1, r2, r3, r4] = right;
    [
        l0.wrapping_add(r0),
        l1.wrapping_add(r1),
        l2.wrapping_add(r2),
        l3.wrapping_add(r3),
        l4.wrapping_add(r4),
    ]
}

/// The SHA-1 compression of one block. It leaves the expanded message in the schedule and gives
/// back the working state before step 58 and before step 65, which the detection starts from.
#[inline]
fn compress_spill(state: &mut [u32; 5], m: &[u32; 16], w: &mut [u32; 80]) -> ([u32; 5], [u32; 5]) {
    let [mut s0, mut s1, mut s2, mut s3, mut s4] = *state;

    five_load!(ch, K0, s0, s1, s2, s3, s4, w, m, 0);
    five_load!(ch, K0, s0, s1, s2, s3, s4, w, m, 5);
    five_load!(ch, K0, s0, s1, s2, s3, s4, w, m, 10);
    step_load!(ch, K0, s0, s1, s2, s3, s4, w, m, 15);
    step_expand!(ch, K0, s4, s0, s1, s2, s3, w, 16);
    step_expand!(ch, K0, s3, s4, s0, s1, s2, w, 17);
    step_expand!(ch, K0, s2, s3, s4, s0, s1, w, 18);
    step_expand!(ch, K0, s1, s2, s3, s4, s0, w, 19);

    five_expand!(parity, K1, s0, s1, s2, s3, s4, w, 20);
    five_expand!(parity, K1, s0, s1, s2, s3, s4, w, 25);
    five_expand!(parity, K1, s0, s1, s2, s3, s4, w, 30);
    five_expand!(parity, K1, s0, s1, s2, s3, s4, w, 35);

    five_expand!(maj, K2, s0, s1, s2, s3, s4, w, 40);
    five_expand!(maj, K2, s0, s1, s2, s3, s4, w, 45);
    five_expand!(maj, K2, s0, s1, s2, s3, s4, w, 50);

    step_expand!(maj, K2, s0, s1, s2, s3, s4, w, 55);
    step_expand!(maj, K2, s4, s0, s1, s2, s3, w, 56);
    step_expand!(maj, K2, s3, s4, s0, s1, s2, w, 57);
    let state_58 = [s2, s3, s4, s0, s1];
    step_expand!(maj, K2, s2, s3, s4, s0, s1, w, 58);
    step_expand!(maj, K2, s1, s2, s3, s4, s0, w, 59);

    five_expand!(parity, K3, s0, s1, s2, s3, s4, w, 60);
    let state_65 = [s0, s1, s2, s3, s4];

    five_expand!(parity, K3, s0, s1, s2, s3, s4, w, 65);
    five_expand!(parity, K3, s0, s1, s2, s3, s4, w, 70);
    five_expand!(parity, K3, s0, s1, s2, s3, s4, w, 75);

    *state = add(*state, [s0, s1, s2, s3, s4]);
    (state_58, state_65)
}

/// Whether one of the candidate attack classes really describes this block.
///
/// For each one the other block of the pair differs from this one by a fixed difference, so its
/// working state partway through is known too. Running the compression backwards from there gives
/// the chaining value the other message starts the block with, running it forwards the one it
/// ends on; an attack needs that end to be this block's own.
#[inline(never)]
fn attacked(
    w: &[u32; 80],
    state_58: &[u32; 5],
    state_65: &[u32; 5],
    chaining_out: &[u32; 5],
    candidates: u32,
) -> bool {
    let mut rest = candidates;
    while rest != 0 {
        let bit = rest.trailing_zeros();
        rest &= rest.wrapping_sub(1);
        let Some(difference) = usize::try_from(bit)
            .ok()
            .and_then(|at| DV_DIFFERENCES.get(at))
        else {
            continue;
        };
        let (_, ends_on) = if STEP_58_MASK.wrapping_shr(bit) & 1 == 1 {
            recompress_58(w, difference, state_58)
        } else {
            recompress_65(w, difference, state_65)
        };
        if ends_on == *chaining_out {
            return true;
        }
    }
    false
}

/// The chaining values the other block of a pair starts with and ends on, from its working state
/// before step 58. The other block's schedule is this one's with the difference XORed in.
///
/// The way back to step 0 and the way on to step 80 are independent, so the steps alternate
/// between them for as long as both last.
fn recompress_58(w: &[u32; 80], x: &[u32; 80], state: &[u32; 5]) -> ([u32; 5], [u32; 5]) {
    let [mut r0, mut r1, mut r2, mut r3, mut r4] = *state;
    let [mut s0, mut s1, mut s2, mut s3, mut s4] = *state;

    unstep!(maj, K2, r0, r1, r2, r3, r4, w[57] ^ x[57]);
    unstep!(maj, K2, r1, r2, r3, r4, r0, w[56] ^ x[56]);
    unstep!(maj, K2, r2, r3, r4, r0, r1, w[55] ^ x[55]);
    step!(maj, K2, s0, s1, s2, s3, s4, w[58] ^ x[58]);
    step!(maj, K2, s4, s0, s1, s2, s3, w[59] ^ x[59]);

    unfive_pair!(maj, K2, r3, r4, r0, r1, r2, w, x, 50);
    five_pair!(parity, K3, s3, s4, s0, s1, s2, w, x, 60);
    unfive_pair!(maj, K2, r3, r4, r0, r1, r2, w, x, 45);
    five_pair!(parity, K3, s3, s4, s0, s1, s2, w, x, 65);
    unfive_pair!(maj, K2, r3, r4, r0, r1, r2, w, x, 40);
    five_pair!(parity, K3, s3, s4, s0, s1, s2, w, x, 70);
    unfive_pair!(parity, K1, r3, r4, r0, r1, r2, w, x, 35);
    five_pair!(parity, K3, s3, s4, s0, s1, s2, w, x, 75);

    unfive_pair!(parity, K1, r3, r4, r0, r1, r2, w, x, 30);
    unfive_pair!(parity, K1, r3, r4, r0, r1, r2, w, x, 25);
    unfive_pair!(parity, K1, r3, r4, r0, r1, r2, w, x, 20);
    unfive_pair!(ch, K0, r3, r4, r0, r1, r2, w, x, 15);
    unfive_pair!(ch, K0, r3, r4, r0, r1, r2, w, x, 10);
    unfive_pair!(ch, K0, r3, r4, r0, r1, r2, w, x, 5);
    unfive_pair!(ch, K0, r3, r4, r0, r1, r2, w, x, 0);

    let starts_with = [r3, r4, r0, r1, r2];
    (starts_with, add(starts_with, [s3, s4, s0, s1, s2]))
}

/// The same as the function above, from the working state before step 65.
fn recompress_65(w: &[u32; 80], x: &[u32; 80], state: &[u32; 5]) -> ([u32; 5], [u32; 5]) {
    let [mut r0, mut r1, mut r2, mut r3, mut r4] = *state;
    let [mut s0, mut s1, mut s2, mut s3, mut s4] = *state;

    unfive_pair!(parity, K3, r0, r1, r2, r3, r4, w, x, 60);
    five_pair!(parity, K3, s0, s1, s2, s3, s4, w, x, 65);
    unfive_pair!(maj, K2, r0, r1, r2, r3, r4, w, x, 55);
    five_pair!(parity, K3, s0, s1, s2, s3, s4, w, x, 70);
    unfive_pair!(maj, K2, r0, r1, r2, r3, r4, w, x, 50);
    five_pair!(parity, K3, s0, s1, s2, s3, s4, w, x, 75);

    unfive_pair!(maj, K2, r0, r1, r2, r3, r4, w, x, 45);
    unfive_pair!(maj, K2, r0, r1, r2, r3, r4, w, x, 40);
    unfive_pair!(parity, K1, r0, r1, r2, r3, r4, w, x, 35);
    unfive_pair!(parity, K1, r0, r1, r2, r3, r4, w, x, 30);
    unfive_pair!(parity, K1, r0, r1, r2, r3, r4, w, x, 25);
    unfive_pair!(parity, K1, r0, r1, r2, r3, r4, w, x, 20);
    unfive_pair!(ch, K0, r0, r1, r2, r3, r4, w, x, 15);
    unfive_pair!(ch, K0, r0, r1, r2, r3, r4, w, x, 10);
    unfive_pair!(ch, K0, r0, r1, r2, r3, r4, w, x, 5);
    unfive_pair!(ch, K0, r0, r1, r2, r3, r4, w, x, 0);

    let starts_with = [r0, r1, r2, r3, r4];
    (starts_with, add(starts_with, [s0, s1, s2, s3, s4]))
}

// The attack classes. Each is a disturbance vector (DV) of one of two families, named by the
// step K of its disturbance and the bit B in that step, and each owns one bit of the mask the
// filter gives back.
const DV_I_43_0_BIT: u32 = 1 << 0;
const DV_I_44_0_BIT: u32 = 1 << 1;
const DV_I_45_0_BIT: u32 = 1 << 2;
const DV_I_46_0_BIT: u32 = 1 << 3;
const DV_I_46_2_BIT: u32 = 1 << 4;
const DV_I_47_0_BIT: u32 = 1 << 5;
const DV_I_47_2_BIT: u32 = 1 << 6;
const DV_I_48_0_BIT: u32 = 1 << 7;
const DV_I_48_2_BIT: u32 = 1 << 8;
const DV_I_49_0_BIT: u32 = 1 << 9;
const DV_I_49_2_BIT: u32 = 1 << 10;
const DV_I_50_0_BIT: u32 = 1 << 11;
const DV_I_50_2_BIT: u32 = 1 << 12;
const DV_I_51_0_BIT: u32 = 1 << 13;
const DV_I_51_2_BIT: u32 = 1 << 14;
const DV_I_52_0_BIT: u32 = 1 << 15;
const DV_II_45_0_BIT: u32 = 1 << 16;
const DV_II_46_0_BIT: u32 = 1 << 17;
const DV_II_46_2_BIT: u32 = 1 << 18;
const DV_II_47_0_BIT: u32 = 1 << 19;
const DV_II_48_0_BIT: u32 = 1 << 20;
const DV_II_49_0_BIT: u32 = 1 << 21;
const DV_II_49_2_BIT: u32 = 1 << 22;
const DV_II_50_0_BIT: u32 = 1 << 23;
const DV_II_50_2_BIT: u32 = 1 << 24;
const DV_II_51_0_BIT: u32 = 1 << 25;
const DV_II_51_2_BIT: u32 = 1 << 26;
const DV_II_52_0_BIT: u32 = 1 << 27;
const DV_II_53_0_BIT: u32 = 1 << 28;
const DV_II_54_0_BIT: u32 = 1 << 29;
const DV_II_55_0_BIT: u32 = 1 << 30;
const DV_II_56_0_BIT: u32 = 1 << 31;

/// The classes whose recompression starts before step 58; the others start before step 65.
const STEP_58_MASK: u32 = 0x007F_07FF;

/// The first 16 words of the message difference of the first family's highest step. The rest of
/// the difference follows from them by the message expansion of SHA-1, and the lower steps are
/// the same sequence read from a later offset.
const FAMILY_ONE_SEED: [u32; 16] = [
    0x0400_0010,
    0xe800_0000,
    0x0800_000c,
    0x1800_0000,
    0xb800_000a,
    0xc800_0010,
    0x2c00_0010,
    0xf400_0014,
    0xb400_0008,
    0x0800_0000,
    0x9800_000c,
    0xd800_0010,
    0x0800_0010,
    0xb800_0010,
    0x9800_0000,
    0x6000_0000,
];
/// The same for the second family.
const FAMILY_TWO_SEED: [u32; 16] = [
    0x2600_001a,
    0x0000_0010,
    0x0400_001c,
    0xcc00_0014,
    0x0c00_0002,
    0xc000_0010,
    0xb400_001c,
    0x3c00_0004,
    0xbc00_001a,
    0x2000_0010,
    0x2400_001c,
    0xec00_0014,
    0x0c00_0002,
    0xc000_0010,
    0xb400_001c,
    0x2c00_0004,
];
/// The step the first family's seed belongs to.
const FAMILY_ONE_STEP: usize = 52;
/// The step the second family's seed belongs to.
const FAMILY_TWO_STEP: usize = 56;

/// The classes in the order of their mask bits: whether it is of the second family, the step K
/// and the bit B.
const DV_CLASSES: [(bool, usize, u32); 32] = [
    (false, 43, 0),
    (false, 44, 0),
    (false, 45, 0),
    (false, 46, 0),
    (false, 46, 2),
    (false, 47, 0),
    (false, 47, 2),
    (false, 48, 0),
    (false, 48, 2),
    (false, 49, 0),
    (false, 49, 2),
    (false, 50, 0),
    (false, 50, 2),
    (false, 51, 0),
    (false, 51, 2),
    (false, 52, 0),
    (true, 45, 0),
    (true, 46, 0),
    (true, 46, 2),
    (true, 47, 0),
    (true, 48, 0),
    (true, 49, 0),
    (true, 49, 2),
    (true, 50, 0),
    (true, 50, 2),
    (true, 51, 0),
    (true, 51, 2),
    (true, 52, 0),
    (true, 53, 0),
    (true, 54, 0),
    (true, 55, 0),
    (true, 56, 0),
];

/// Runs the message expansion of SHA-1 over a seed, far enough for every offset of a family.
const fn expand_seed(seed: [u32; 16]) -> [u32; 96] {
    let mut words = [0u32; 96];
    let mut at = 0;
    while at < 16 {
        words[at] = seed[at];
        at += 1;
    }
    while at < 96 {
        words[at] =
            (words[at - 3] ^ words[at - 8] ^ words[at - 14] ^ words[at - 16]).rotate_left(1);
        at += 1;
    }
    words
}

/// The difference between the expanded messages of a colliding pair, for every class.
const fn dv_differences() -> [[u32; 80]; 32] {
    let one = expand_seed(FAMILY_ONE_SEED);
    let two = expand_seed(FAMILY_TWO_SEED);
    let mut all = [[0u32; 80]; 32];
    let mut class = 0;
    while class < 32 {
        let (second, step, bit) = DV_CLASSES[class];
        let offset = if second {
            FAMILY_TWO_STEP - step
        } else {
            FAMILY_ONE_STEP - step
        };
        let mut at = 0;
        while at < 80 {
            let word = if second {
                two[at + offset]
            } else {
                one[at + offset]
            };
            all[class][at] = word.rotate_left(bit);
            at += 1;
        }
        class += 1;
    }
    all
}

/// The difference between the expanded messages of a colliding pair, by mask bit.
static DV_DIFFERENCES: [[u32; 80]; 32] = dv_differences();

/// The filter: which attack classes this expanded message could belong to, as a mask. Nearly
/// every block gives zero. A set bit is only a suspicion, which the recompression settles.
#[inline]
fn ubc_check(w: &[u32; 80]) -> u32 {
    let mask = filter_third(w, filter_second(w, filter_first(w, !0)));
    // Every condition only clears bits, so an empty mask settles the answer.
    if mask == 0 {
        return 0;
    }
    filter_rest(w, mask)
}

/// The first part of the conditions that are tested on every block.
#[inline]
fn filter_first(w: &[u32; 80], seed: u32) -> u32 {
    let mut mask = seed;

    mask &= (((w[44] >> 29) ^ (w[45] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_48_0_BIT
            | DV_I_51_0_BIT
            | DV_I_52_0_BIT
            | DV_II_45_0_BIT
            | DV_II_46_0_BIT
            | DV_II_50_0_BIT
            | DV_II_51_0_BIT);

    mask &= (((w[46] >> 29) ^ (w[47] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_43_0_BIT
            | DV_I_50_0_BIT
            | DV_II_47_0_BIT
            | DV_II_48_0_BIT
            | DV_II_52_0_BIT
            | DV_II_53_0_BIT);

    mask &= (((w[45] >> 4) ^ (w[48] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_45_0_BIT
            | DV_I_47_0_BIT
            | DV_I_49_0_BIT
            | DV_I_51_0_BIT
            | DV_II_49_0_BIT
            | DV_II_54_0_BIT);

    mask &= (((w[49] >> 29) ^ (w[50] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_46_0_BIT
            | DV_II_45_0_BIT
            | DV_II_50_0_BIT
            | DV_II_51_0_BIT
            | DV_II_55_0_BIT
            | DV_II_56_0_BIT);

    mask &= (((w[40] >> 29) ^ (w[41] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_44_0_BIT
            | DV_I_47_0_BIT
            | DV_I_48_0_BIT
            | DV_II_46_0_BIT
            | DV_II_47_0_BIT
            | DV_II_56_0_BIT);

    mask &= (0u32).wrapping_sub(((w[36] >> 1) ^ (w[37] >> 6)) & 1)
        | !(DV_I_47_2_BIT | DV_I_50_2_BIT | DV_II_46_2_BIT);

    mask &= (((w[47] >> 29) ^ (w[48] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_44_0_BIT
            | DV_I_51_0_BIT
            | DV_II_48_0_BIT
            | DV_II_49_0_BIT
            | DV_II_53_0_BIT
            | DV_II_54_0_BIT);

    mask &= (0u32).wrapping_sub(((w[39] >> 1) ^ (w[40] >> 6)) & 1)
        | !(DV_I_46_2_BIT | DV_I_50_2_BIT | DV_II_49_2_BIT);

    mask &= (0u32).wrapping_sub(((w[40] >> 1) ^ (w[41] >> 6)) & 1)
        | !(DV_I_47_2_BIT | DV_I_51_2_BIT | DV_II_50_2_BIT);

    mask &= (0u32).wrapping_sub(((w[41] >> 1) ^ (w[42] >> 6)) & 1)
        | !(DV_I_48_2_BIT | DV_II_46_2_BIT | DV_II_51_2_BIT);

    mask &= (((w[43] >> 4) ^ (w[46] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_43_0_BIT
            | DV_I_45_0_BIT
            | DV_I_47_0_BIT
            | DV_I_49_0_BIT
            | DV_II_47_0_BIT
            | DV_II_52_0_BIT);

    mask &= (((w[46] >> 4) ^ (w[49] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_46_0_BIT
            | DV_I_48_0_BIT
            | DV_I_50_0_BIT
            | DV_I_52_0_BIT
            | DV_II_50_0_BIT
            | DV_II_55_0_BIT);

    mask &= (((w[45] >> 6) ^ (w[47] >> 6)) & 1).wrapping_sub(1)
        | !(DV_I_47_2_BIT | DV_I_49_2_BIT | DV_I_51_2_BIT);

    mask
}

/// The second part of the conditions that are tested on every block.
#[inline]
fn filter_second(w: &[u32; 80], seed: u32) -> u32 {
    let mut mask = seed;

    mask &= (((w[45] >> 29) ^ (w[46] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_49_0_BIT
            | DV_I_52_0_BIT
            | DV_II_46_0_BIT
            | DV_II_47_0_BIT
            | DV_II_51_0_BIT
            | DV_II_52_0_BIT);

    mask &= (((w[44] >> 4) ^ (w[47] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_44_0_BIT
            | DV_I_46_0_BIT
            | DV_I_48_0_BIT
            | DV_I_50_0_BIT
            | DV_II_48_0_BIT
            | DV_II_53_0_BIT);

    mask &= (((w[48] >> 29) ^ (w[49] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_45_0_BIT
            | DV_I_52_0_BIT
            | DV_II_49_0_BIT
            | DV_II_50_0_BIT
            | DV_II_54_0_BIT
            | DV_II_55_0_BIT);

    mask &= (((w[44] >> 6) ^ (w[46] >> 6)) & 1).wrapping_sub(1)
        | !(DV_I_46_2_BIT | DV_I_48_2_BIT | DV_I_50_2_BIT);

    mask &= (((w[47] >> 4) ^ (w[50] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_47_0_BIT
            | DV_I_49_0_BIT
            | DV_I_51_0_BIT
            | DV_II_45_0_BIT
            | DV_II_51_0_BIT
            | DV_II_56_0_BIT);

    mask &=
        (0u32).wrapping_sub(((w[35] >> 1) ^ (w[36] >> 6)) & 1) | !(DV_I_46_2_BIT | DV_I_49_2_BIT);

    mask &=
        (0u32).wrapping_sub(((w[44] >> 1) ^ (w[45] >> 6)) & 1) | !(DV_I_51_2_BIT | DV_II_49_2_BIT);

    mask &=
        (((w[42] >> 6) ^ (w[43] >> 1)) & 1).wrapping_sub(1) | !(DV_II_46_2_BIT | DV_II_51_2_BIT);

    mask &= (((w[37] >> 4) ^ (w[40] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_43_0_BIT | DV_I_47_0_BIT | DV_II_46_0_BIT | DV_II_53_0_BIT | DV_II_55_0_BIT);

    mask &= (((w[41] >> 6) ^ (w[42] >> 1)) & 1).wrapping_sub(1) | !(DV_I_51_2_BIT | DV_II_50_2_BIT);

    mask &= (((w[40] >> 4) ^ (w[43] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_44_0_BIT | DV_I_46_0_BIT | DV_I_50_0_BIT | DV_II_49_0_BIT | DV_II_56_0_BIT);

    mask &= (((w[41] >> 4) ^ (w[44] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_43_0_BIT
            | DV_I_45_0_BIT
            | DV_I_47_0_BIT
            | DV_I_51_0_BIT
            | DV_II_45_0_BIT
            | DV_II_50_0_BIT);

    mask &= (((w[52] >> 29) ^ (w[53] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_49_0_BIT | DV_II_45_0_BIT | DV_II_48_0_BIT | DV_II_53_0_BIT | DV_II_54_0_BIT);

    mask &= (((w[40] >> 6) ^ (w[41] >> 1)) & 1).wrapping_sub(1) | !(DV_I_50_2_BIT | DV_II_49_2_BIT);

    mask &= (((w[46] >> 6) ^ (w[47] >> 1)) & 1).wrapping_sub(1) | !(DV_I_46_2_BIT | DV_II_50_2_BIT);

    mask &= (((w[47] >> 6) ^ (w[48] >> 1)) & 1).wrapping_sub(1) | !(DV_I_47_2_BIT | DV_II_51_2_BIT);

    mask &= (((w[42] >> 4) ^ (w[45] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_44_0_BIT
            | DV_I_46_0_BIT
            | DV_I_48_0_BIT
            | DV_I_52_0_BIT
            | DV_II_46_0_BIT
            | DV_II_51_0_BIT);

    mask &=
        (0u32).wrapping_sub(((w[37] >> 1) ^ (w[38] >> 6)) & 1) | !(DV_I_48_2_BIT | DV_I_51_2_BIT);

    mask &= (((w[43] >> 6) ^ (w[45] >> 6)) & 1).wrapping_sub(1) | !(DV_I_47_2_BIT | DV_I_49_2_BIT);

    mask &= (((w[53] >> 29) ^ (w[54] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_50_0_BIT | DV_II_46_0_BIT | DV_II_49_0_BIT | DV_II_54_0_BIT | DV_II_55_0_BIT);

    mask &= (((w[41] >> 29) ^ (w[42] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_45_0_BIT | DV_I_48_0_BIT | DV_I_49_0_BIT | DV_II_47_0_BIT | DV_II_48_0_BIT);

    mask &= (((w[50] >> 29) ^ (w[51] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_47_0_BIT | DV_II_46_0_BIT | DV_II_51_0_BIT | DV_II_52_0_BIT | DV_II_56_0_BIT);

    mask
}

/// The third part of the conditions that are tested on every block.
#[inline]
fn filter_third(w: &[u32; 80], seed: u32) -> u32 {
    let mut mask = seed;

    mask &=
        (0u32).wrapping_sub(((w[61] >> 2) ^ (w[62] >> 7)) & 1) | !(DV_I_46_2_BIT | DV_II_46_2_BIT);

    mask &= (((w[46] >> 6) ^ (w[48] >> 6)) & 1).wrapping_sub(1) | !(DV_I_48_2_BIT | DV_I_50_2_BIT);

    mask &= (((w[39] >> 4) ^ (w[42] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_43_0_BIT | DV_I_45_0_BIT | DV_I_49_0_BIT | DV_II_48_0_BIT | DV_II_55_0_BIT);

    mask &= (((w[43] >> 29) ^ (w[44] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_47_0_BIT
            | DV_I_50_0_BIT
            | DV_I_51_0_BIT
            | DV_II_45_0_BIT
            | DV_II_49_0_BIT
            | DV_II_50_0_BIT);

    mask &= (((w[47] >> 6) ^ (w[49] >> 6)) & 1).wrapping_sub(1) | !(DV_I_49_2_BIT | DV_I_51_2_BIT);

    mask &= (((w[51] >> 29) ^ (w[52] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_48_0_BIT | DV_II_47_0_BIT | DV_II_52_0_BIT | DV_II_53_0_BIT);

    mask &= (0u32).wrapping_sub((w[36] ^ (w[37] >> 5)) & 1) | !(DV_II_49_2_BIT);

    mask &= (0u32).wrapping_sub((w[37] ^ (w[38] >> 5)) & 1) | !(DV_II_50_2_BIT);

    mask &= (0u32).wrapping_sub((w[38] ^ (w[39] >> 5)) & 1) | !(DV_II_51_2_BIT);

    mask &= (((w[38] >> 4) ^ (w[41] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_44_0_BIT | DV_I_48_0_BIT | DV_II_47_0_BIT | DV_II_54_0_BIT | DV_II_56_0_BIT);

    mask &= (((w[50] >> 6) ^ (w[51] >> 1)) & 1).wrapping_sub(1) | !(DV_I_50_2_BIT | DV_II_46_2_BIT);

    mask &= (((w[42] >> 6) ^ (w[44] >> 6)) & 1).wrapping_sub(1) | !(DV_I_46_2_BIT | DV_I_48_2_BIT);

    mask &= (((w[48] >> 4) ^ (w[51] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_48_0_BIT | DV_I_50_0_BIT | DV_I_52_0_BIT | DV_II_46_0_BIT | DV_II_52_0_BIT);

    mask &= (((w[42] >> 29) ^ (w[43] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_46_0_BIT | DV_I_49_0_BIT | DV_I_50_0_BIT | DV_II_48_0_BIT | DV_II_49_0_BIT);

    mask &= (((w[54] >> 29) ^ (w[55] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_51_0_BIT | DV_II_47_0_BIT | DV_II_50_0_BIT | DV_II_55_0_BIT | DV_II_56_0_BIT);

    mask &= (0u32).wrapping_sub(((w[38] >> 1) ^ (w[39] >> 6)) & 1) | !(DV_I_49_2_BIT);

    mask &= (0u32).wrapping_sub(((w[45] >> 1) ^ (w[46] >> 6)) & 1) | !(DV_II_50_2_BIT);

    mask &= (0u32).wrapping_sub(((w[46] >> 1) ^ (w[47] >> 6)) & 1) | !(DV_II_51_2_BIT);

    mask &= (0u32).wrapping_sub(((w[50] >> 1) ^ (w[51] >> 6)) & 1) | !(DV_II_49_2_BIT);

    mask &= (0u32).wrapping_sub(((w[39] >> 4) ^ (w[40] >> 29)) & 1)
        | !(DV_I_43_0_BIT | DV_II_53_0_BIT | DV_II_55_0_BIT);

    mask &= (((w[55] >> 29) ^ (w[56] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_52_0_BIT | DV_II_48_0_BIT | DV_II_51_0_BIT | DV_II_56_0_BIT);

    mask &= (((w[48] >> 6) ^ (w[50] >> 6)) & 1).wrapping_sub(1) | !(DV_I_50_2_BIT | DV_II_46_2_BIT);

    mask &= (((w[49] >> 4) ^ (w[52] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_49_0_BIT | DV_I_51_0_BIT | DV_II_45_0_BIT | DV_II_47_0_BIT | DV_II_53_0_BIT);

    mask &= (0u32).wrapping_sub(((w[40] >> 4) ^ (w[41] >> 29)) & 1)
        | !(DV_I_44_0_BIT | DV_II_54_0_BIT | DV_II_56_0_BIT);

    mask &= (0u32).wrapping_sub(((w[41] >> 4) ^ (w[42] >> 29)) & 1)
        | !(DV_I_43_0_BIT | DV_I_45_0_BIT | DV_II_55_0_BIT);

    mask &= (0u32).wrapping_sub(((w[42] >> 1) ^ (w[43] >> 6)) & 1) | !(DV_I_49_2_BIT);

    mask &= (0u32).wrapping_sub(((w[51] >> 1) ^ (w[52] >> 6)) & 1) | !(DV_II_50_2_BIT);

    mask &= (0u32).wrapping_sub(((w[52] >> 1) ^ (w[53] >> 6)) & 1) | !(DV_II_51_2_BIT);

    mask &= (0u32).wrapping_sub(((w[62] >> 2) ^ (w[63] >> 7)) & 1) | !(DV_I_47_2_BIT);

    mask &= (0u32).wrapping_sub(((w[63] >> 2) ^ (w[64] >> 7)) & 1) | !(DV_I_48_2_BIT);

    mask &= (((w[45] >> 6) ^ (w[46] >> 1)) & 1).wrapping_sub(1) | !(DV_II_49_2_BIT);

    mask &= (((w[36] >> 4) ^ (w[40] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_46_0_BIT | DV_I_49_0_BIT | DV_II_45_0_BIT | DV_II_48_0_BIT);

    mask &= (((w[50] >> 4) ^ (w[53] >> 29)) & 1).wrapping_sub(1)
        | !(DV_I_50_0_BIT | DV_I_52_0_BIT | DV_II_46_0_BIT | DV_II_48_0_BIT | DV_II_54_0_BIT);

    mask &=
        (((w[56] >> 29) ^ (w[57] >> 29)) & 1).wrapping_sub(1) | !(DV_II_49_0_BIT | DV_II_52_0_BIT);

    mask &= (0u32).wrapping_sub(((w[43] >> 4) ^ (w[44] >> 29)) & 1)
        | !(DV_I_43_0_BIT | DV_I_45_0_BIT | DV_I_47_0_BIT);

    mask
}

/// The conditions the functions above leave, grouped by the class they belong to: bit .1 of word
/// .0 XOR bit .3 of word .2 must be .4 for the class to stay possible.
static TAIL_CHECKS: [(u8, u8, u8, u8, u8); 151] = [
    (58, 0, 59, 5, 1),
    (58, 0, 63, 30, 1),
    (61, 1, 62, 6, 1),
    (43, 4, 47, 29, 0),
    (40, 4, 42, 4, 1),
    (42, 4, 44, 4, 1),
    (59, 0, 60, 5, 1),
    (59, 0, 64, 30, 1),
    (62, 1, 63, 6, 1),
    (44, 4, 48, 29, 0),
    (43, 4, 45, 4, 1),
    (60, 0, 61, 5, 1),
    (63, 1, 64, 6, 1),
    (35, 4, 39, 29, 0),
    (40, 4, 42, 4, 1),
    (42, 4, 44, 4, 1),
    (44, 4, 46, 4, 1),
    (61, 0, 62, 5, 1),
    (39, 1, 42, 6, 1),
    (43, 4, 45, 4, 1),
    (45, 4, 47, 4, 1),
    (62, 0, 63, 5, 1),
    (37, 4, 41, 29, 0),
    (40, 1, 43, 6, 1),
    (42, 4, 44, 4, 1),
    (44, 4, 46, 4, 1),
    (46, 4, 48, 4, 1),
    (63, 0, 64, 5, 1),
    (35, 4, 39, 29, 0),
    (38, 4, 42, 29, 0),
    (41, 1, 49, 1, 1),
    (43, 4, 45, 4, 1),
    (45, 4, 47, 4, 1),
    (47, 4, 49, 4, 1),
    (39, 4, 43, 29, 0),
    (38, 1, 40, 1, 1),
    (42, 1, 50, 1, 1),
    (36, 4, 37, 4, 1),
    (44, 4, 46, 4, 1),
    (46, 4, 48, 4, 1),
    (48, 4, 50, 4, 1),
    (37, 4, 41, 29, 0),
    (40, 4, 44, 29, 0),
    (43, 1, 44, 6, 1),
    (37, 4, 38, 4, 1),
    (45, 4, 47, 4, 1),
    (47, 4, 49, 4, 1),
    (52, 29, 55, 29, 1),
    (35, 3, 39, 28, 0),
    (38, 4, 42, 29, 0),
    (41, 4, 45, 29, 0),
    (51, 4, 54, 29, 0),
    (44, 1, 51, 6, 1),
    (44, 1, 52, 1, 1),
    (35, 5, 39, 30, 0),
    (37, 1, 37, 6, 0),
    (38, 4, 39, 4, 1),
    (46, 4, 48, 4, 1),
    (48, 4, 50, 4, 1),
    (53, 29, 56, 29, 1),
    (39, 4, 43, 29, 0),
    (42, 4, 46, 29, 0),
    (52, 4, 55, 29, 0),
    (47, 4, 49, 4, 1),
    (60, 0, 61, 5, 1),
    (63, 1, 64, 6, 1),
    (41, 4, 45, 29, 0),
    (48, 4, 50, 4, 1),
    (61, 0, 62, 5, 1),
    (37, 4, 41, 29, 0),
    (42, 4, 46, 29, 0),
    (47, 1, 48, 6, 1),
    (52, 29, 55, 29, 1),
    (62, 0, 63, 5, 1),
    (35, 3, 39, 28, 0),
    (35, 4, 39, 29, 0),
    (38, 4, 42, 29, 0),
    (43, 4, 47, 29, 0),
    (51, 4, 54, 29, 0),
    (35, 30, 36, 3, 1),
    (35, 30, 40, 28, 1),
    (52, 29, 55, 29, 1),
    (53, 29, 56, 29, 1),
    (63, 0, 64, 5, 1),
    (39, 4, 43, 29, 0),
    (44, 4, 48, 29, 0),
    (52, 4, 55, 29, 0),
    (36, 30, 37, 3, 1),
    (36, 30, 41, 28, 1),
    (53, 29, 56, 29, 1),
    (37, 4, 41, 29, 0),
    (40, 4, 44, 29, 0),
    (51, 4, 54, 29, 0),
    (53, 4, 56, 29, 0),
    (36, 0, 41, 30, 1),
    (50, 1, 53, 6, 1),
    (50, 1, 54, 1, 1),
    (37, 30, 38, 3, 1),
    (37, 30, 42, 28, 1),
    (55, 29, 58, 29, 1),
    (38, 4, 42, 29, 0),
    (41, 4, 45, 29, 0),
    (52, 4, 55, 29, 0),
    (54, 4, 57, 29, 0),
    (57, 29, 58, 29, 0),
    (37, 0, 42, 30, 1),
    (51, 1, 54, 6, 1),
    (51, 1, 55, 1, 1),
    (38, 30, 39, 3, 1),
    (38, 30, 43, 28, 1),
    (55, 29, 58, 29, 1),
    (56, 29, 59, 29, 1),
    (39, 4, 43, 29, 0),
    (42, 4, 46, 29, 0),
    (53, 4, 56, 29, 0),
    (55, 4, 58, 29, 0),
    (38, 0, 43, 30, 1),
    (52, 1, 55, 6, 1),
    (52, 1, 56, 1, 1),
    (36, 4, 38, 4, 1),
    (39, 30, 40, 3, 1),
    (39, 30, 44, 28, 1),
    (54, 4, 60, 29, 1),
    (56, 29, 59, 29, 1),
    (40, 4, 44, 29, 0),
    (43, 4, 47, 29, 0),
    (54, 4, 57, 29, 0),
    (56, 4, 59, 29, 0),
    (55, 4, 57, 4, 1),
    (55, 4, 61, 29, 1),
    (41, 3, 45, 28, 0),
    (41, 4, 45, 29, 0),
    (44, 4, 48, 29, 0),
    (55, 4, 58, 29, 0),
    (57, 29, 58, 29, 0),
    (36, 4, 38, 4, 1),
    (42, 3, 46, 28, 0),
    (42, 4, 46, 29, 0),
    (56, 4, 59, 29, 0),
    (56, 4, 58, 29, 0),
    (58, 4, 62, 29, 0),
    (43, 3, 47, 28, 0),
    (43, 4, 47, 29, 0),
    (51, 4, 54, 29, 0),
    (57, 4, 59, 29, 0),
    (59, 4, 63, 29, 0),
    (40, 4, 42, 4, 1),
    (44, 3, 48, 28, 0),
    (44, 4, 48, 29, 0),
    (52, 4, 55, 29, 0),
    (60, 4, 64, 29, 0),
];

/// Where the conditions of each class begin in the table above, and how many it has.
static TAIL_SPANS: [(u8, u8); 32] = [
    (0, 4),
    (4, 6),
    (10, 4),
    (14, 4),
    (18, 1),
    (19, 4),
    (23, 1),
    (24, 6),
    (30, 1),
    (31, 4),
    (35, 2),
    (37, 6),
    (43, 1),
    (44, 8),
    (52, 4),
    (56, 7),
    (63, 4),
    (67, 4),
    (71, 1),
    (72, 7),
    (79, 8),
    (87, 7),
    (94, 3),
    (97, 8),
    (105, 3),
    (108, 8),
    (116, 3),
    (119, 9),
    (128, 7),
    (135, 6),
    (141, 5),
    (146, 5),
];

/// Tests the remaining conditions of the classes still set in the mask.
fn filter_rest(w: &[u32; 80], mask: u32) -> u32 {
    let mut out = mask;
    for (class, &(start, count)) in TAIL_SPANS.iter().enumerate() {
        let own = 1u32 << class;
        if mask & own == 0 {
            continue;
        }
        let start = usize::from(start);
        let checks = TAIL_CHECKS
            .get(start..start + usize::from(count))
            .unwrap_or(&[]);
        let dead = checks.iter().any(|&(i, a, j, b, c)| {
            let left = w.get(usize::from(i)).copied().unwrap_or(0);
            let right = w.get(usize::from(j)).copied().unwrap_or(0);
            (left.wrapping_shr(u32::from(a)) ^ right.wrapping_shr(u32::from(b))) & 1 != u32::from(c)
        });
        if dead {
            out &= !own;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes the two SHAttered PDFs share before their colliding blocks.
    const SHATTERED_PREFIX: [u8; 192] = [
        0x25, 0x50, 0x44, 0x46, 0x2d, 0x31, 0x2e, 0x33, 0x0a, 0x25, 0xe2, 0xe3, 0xcf, 0xd3, 0x0a,
        0x0a, 0x0a, 0x31, 0x20, 0x30, 0x20, 0x6f, 0x62, 0x6a, 0x0a, 0x3c, 0x3c, 0x2f, 0x57, 0x69,
        0x64, 0x74, 0x68, 0x20, 0x32, 0x20, 0x30, 0x20, 0x52, 0x2f, 0x48, 0x65, 0x69, 0x67, 0x68,
        0x74, 0x20, 0x33, 0x20, 0x30, 0x20, 0x52, 0x2f, 0x54, 0x79, 0x70, 0x65, 0x20, 0x34, 0x20,
        0x30, 0x20, 0x52, 0x2f, 0x53, 0x75, 0x62, 0x74, 0x79, 0x70, 0x65, 0x20, 0x35, 0x20, 0x30,
        0x20, 0x52, 0x2f, 0x46, 0x69, 0x6c, 0x74, 0x65, 0x72, 0x20, 0x36, 0x20, 0x30, 0x20, 0x52,
        0x2f, 0x43, 0x6f, 0x6c, 0x6f, 0x72, 0x53, 0x70, 0x61, 0x63, 0x65, 0x20, 0x37, 0x20, 0x30,
        0x20, 0x52, 0x2f, 0x4c, 0x65, 0x6e, 0x67, 0x74, 0x68, 0x20, 0x38, 0x20, 0x30, 0x20, 0x52,
        0x2f, 0x42, 0x69, 0x74, 0x73, 0x50, 0x65, 0x72, 0x43, 0x6f, 0x6d, 0x70, 0x6f, 0x6e, 0x65,
        0x6e, 0x74, 0x20, 0x38, 0x3e, 0x3e, 0x0a, 0x73, 0x74, 0x72, 0x65, 0x61, 0x6d, 0x0a, 0xff,
        0xd8, 0xff, 0xfe, 0x00, 0x24, 0x53, 0x48, 0x41, 0x2d, 0x31, 0x20, 0x69, 0x73, 0x20, 0x64,
        0x65, 0x61, 0x64, 0x21, 0x21, 0x21, 0x21, 0x21, 0x85, 0x2f, 0xec, 0x09, 0x23, 0x39, 0x75,
        0x9c, 0x39, 0xb1, 0xa1, 0xc6, 0x3c, 0x4c, 0x97, 0xe1, 0xff, 0xfe, 0x01,
    ];
    /// The two colliding blocks of shattered-1.pdf.
    const SHATTERED_ONE: [u8; 128] = [
        0x73, 0x46, 0xdc, 0x91, 0x66, 0xb6, 0x7e, 0x11, 0x8f, 0x02, 0x9a, 0xb6, 0x21, 0xb2, 0x56,
        0x0f, 0xf9, 0xca, 0x67, 0xcc, 0xa8, 0xc7, 0xf8, 0x5b, 0xa8, 0x4c, 0x79, 0x03, 0x0c, 0x2b,
        0x3d, 0xe2, 0x18, 0xf8, 0x6d, 0xb3, 0xa9, 0x09, 0x01, 0xd5, 0xdf, 0x45, 0xc1, 0x4f, 0x26,
        0xfe, 0xdf, 0xb3, 0xdc, 0x38, 0xe9, 0x6a, 0xc2, 0x2f, 0xe7, 0xbd, 0x72, 0x8f, 0x0e, 0x45,
        0xbc, 0xe0, 0x46, 0xd2, 0x3c, 0x57, 0x0f, 0xeb, 0x14, 0x13, 0x98, 0xbb, 0x55, 0x2e, 0xf5,
        0xa0, 0xa8, 0x2b, 0xe3, 0x31, 0xfe, 0xa4, 0x80, 0x37, 0xb8, 0xb5, 0xd7, 0x1f, 0x0e, 0x33,
        0x2e, 0xdf, 0x93, 0xac, 0x35, 0x00, 0xeb, 0x4d, 0xdc, 0x0d, 0xec, 0xc1, 0xa8, 0x64, 0x79,
        0x0c, 0x78, 0x2c, 0x76, 0x21, 0x56, 0x60, 0xdd, 0x30, 0x97, 0x91, 0xd0, 0x6b, 0xd0, 0xaf,
        0x3f, 0x98, 0xcd, 0xa4, 0xbc, 0x46, 0x29, 0xb1,
    ];
    /// The two colliding blocks of shattered-2.pdf.
    const SHATTERED_TWO: [u8; 128] = [
        0x7f, 0x46, 0xdc, 0x93, 0xa6, 0xb6, 0x7e, 0x01, 0x3b, 0x02, 0x9a, 0xaa, 0x1d, 0xb2, 0x56,
        0x0b, 0x45, 0xca, 0x67, 0xd6, 0x88, 0xc7, 0xf8, 0x4b, 0x8c, 0x4c, 0x79, 0x1f, 0xe0, 0x2b,
        0x3d, 0xf6, 0x14, 0xf8, 0x6d, 0xb1, 0x69, 0x09, 0x01, 0xc5, 0x6b, 0x45, 0xc1, 0x53, 0x0a,
        0xfe, 0xdf, 0xb7, 0x60, 0x38, 0xe9, 0x72, 0x72, 0x2f, 0xe7, 0xad, 0x72, 0x8f, 0x0e, 0x49,
        0x04, 0xe0, 0x46, 0xc2, 0x30, 0x57, 0x0f, 0xe9, 0xd4, 0x13, 0x98, 0xab, 0xe1, 0x2e, 0xf5,
        0xbc, 0x94, 0x2b, 0xe3, 0x35, 0x42, 0xa4, 0x80, 0x2d, 0x98, 0xb5, 0xd7, 0x0f, 0x2a, 0x33,
        0x2e, 0xc3, 0x7f, 0xac, 0x35, 0x14, 0xe7, 0x4d, 0xdc, 0x0f, 0x2c, 0xc1, 0xa8, 0x74, 0xcd,
        0x0c, 0x78, 0x30, 0x5a, 0x21, 0x56, 0x64, 0x61, 0x30, 0x97, 0x89, 0x60, 0x6b, 0xd0, 0xbf,
        0x3f, 0x98, 0xcd, 0xa8, 0x04, 0x46, 0x29, 0xa1,
    ];

    /// The rules of the original filter (lib/ubc_check.c of sha1collisiondetection), four
    /// numbers each: for class .0, bit .1 XOR bit .2 must be .3, where bit k is bit k % 32 of
    /// word k / 32. A class stays possible exactly where all its rules hold.
    const RULES: [u16; 1492] = [
        0, 1188, 1252, 1, 0, 1188, 1309, 0, 0, 1188, 1316, 0, 0, 1188, 1373, 1, 0, 1188, 1380, 1,
        0, 1188, 1437, 0, 0, 1188, 1501, 1, 0, 1188, 1533, 1, 0, 1856, 1893, 1, 0, 1856, 2046, 1,
        0, 1953, 1990, 1, 1, 1220, 1284, 1, 1, 1220, 1309, 0, 1, 1220, 1341, 0, 1, 1220, 1348, 0,
        1, 1220, 1405, 1, 1, 1220, 1412, 1, 1, 1220, 1469, 0, 1, 1220, 1533, 1, 1, 1220, 1565, 1,
        1, 1888, 1925, 1, 1, 1888, 2078, 1, 1, 1985, 2022, 1, 2, 1124, 1277, 0, 2, 1252, 1316, 1,
        2, 1252, 1341, 0, 2, 1252, 1373, 0, 2, 1252, 1380, 0, 2, 1252, 1437, 1, 2, 1252, 1444, 1,
        2, 1252, 1501, 0, 2, 1252, 1565, 1, 2, 1252, 1597, 1, 2, 1920, 1957, 1, 2, 2017, 2054, 1,
        3, 1156, 1309, 0, 3, 1284, 1348, 1, 3, 1284, 1373, 0, 3, 1284, 1405, 0, 3, 1284, 1412, 0,
        3, 1284, 1469, 1, 3, 1284, 1476, 1, 3, 1284, 1533, 0, 3, 1284, 1597, 1, 3, 1284, 1629, 1,
        3, 1952, 1989, 1, 4, 1121, 1158, 1, 4, 1249, 1286, 1, 4, 1249, 1350, 1, 4, 1249, 1414, 1,
        4, 1249, 1478, 1, 4, 1249, 1505, 1, 4, 1954, 1991, 1, 5, 1188, 1309, 0, 5, 1188, 1341, 0,
        5, 1316, 1380, 1, 5, 1316, 1405, 0, 5, 1316, 1437, 0, 5, 1316, 1444, 0, 5, 1316, 1501, 1,
        5, 1316, 1508, 1, 5, 1316, 1565, 0, 5, 1316, 1629, 1, 5, 1316, 1661, 1, 5, 1984, 2021, 1,
        6, 1153, 1190, 1, 6, 1281, 1318, 1, 6, 1281, 1382, 1, 6, 1281, 1446, 1, 6, 1281, 1510, 1,
        6, 1281, 1537, 1, 6, 1986, 2023, 1, 7, 1124, 1277, 0, 7, 1220, 1309, 0, 7, 1220, 1341, 0,
        7, 1220, 1373, 0, 7, 1348, 1412, 1, 7, 1348, 1437, 0, 7, 1348, 1469, 0, 7, 1348, 1476, 0,
        7, 1348, 1533, 1, 7, 1348, 1540, 1, 7, 1348, 1597, 0, 7, 1348, 1661, 1, 7, 1348, 1693, 1,
        7, 2016, 2053, 1, 8, 1185, 1222, 1, 8, 1313, 1350, 1, 8, 1313, 1414, 1, 8, 1313, 1478, 1,
        8, 1313, 1542, 1, 8, 1313, 1569, 1, 8, 2018, 2055, 1, 9, 1156, 1309, 0, 9, 1252, 1341, 0,
        9, 1252, 1373, 0, 9, 1252, 1405, 0, 9, 1380, 1444, 1, 9, 1380, 1469, 0, 9, 1380, 1501, 0,
        9, 1380, 1508, 0, 9, 1380, 1565, 1, 9, 1380, 1572, 1, 9, 1380, 1629, 0, 9, 1380, 1693, 1,
        9, 1380, 1725, 1, 10, 1121, 1158, 1, 10, 1217, 1254, 1, 10, 1217, 1281, 1, 10, 1345, 1382,
        1, 10, 1345, 1446, 1, 10, 1345, 1510, 1, 10, 1345, 1574, 1, 10, 1345, 1601, 1, 11, 1156,
        1188, 1, 11, 1156, 1341, 1, 11, 1284, 1373, 0, 11, 1284, 1405, 0, 11, 1284, 1437, 0, 11,
        1412, 1476, 1, 11, 1412, 1501, 0, 11, 1412, 1533, 0, 11, 1412, 1540, 0, 11, 1412, 1597, 1,
        11, 1412, 1604, 1, 11, 1412, 1661, 0, 11, 1412, 1725, 1, 11, 1412, 1757, 1, 12, 1153, 1190,
        1, 12, 1249, 1286, 1, 12, 1249, 1313, 1, 12, 1377, 1414, 1, 12, 1377, 1478, 1, 12, 1377,
        1542, 1, 12, 1377, 1606, 1, 12, 1377, 1633, 1, 13, 1123, 1276, 0, 13, 1188, 1220, 1, 13,
        1188, 1373, 1, 13, 1316, 1405, 0, 13, 1316, 1437, 0, 13, 1316, 1469, 0, 13, 1444, 1508, 1,
        13, 1444, 1533, 0, 13, 1444, 1565, 0, 13, 1444, 1572, 0, 13, 1444, 1629, 1, 13, 1444, 1636,
        1, 13, 1444, 1693, 0, 13, 1444, 1757, 1, 13, 1444, 1789, 1, 14, 1125, 1278, 0, 14, 1185,
        1190, 0, 14, 1185, 1222, 1, 14, 1281, 1318, 1, 14, 1281, 1345, 1, 14, 1409, 1446, 1, 14,
        1409, 1510, 1, 14, 1409, 1574, 1, 14, 1409, 1638, 1, 14, 1409, 1665, 1, 15, 1220, 1252, 1,
        15, 1220, 1405, 1, 15, 1348, 1437, 0, 15, 1348, 1469, 0, 15, 1348, 1501, 0, 15, 1476, 1540,
        1, 15, 1476, 1565, 0, 15, 1476, 1597, 0, 15, 1476, 1604, 0, 15, 1476, 1661, 1, 15, 1476,
        1668, 1, 15, 1476, 1725, 0, 15, 1476, 1789, 1, 15, 1476, 1821, 1, 16, 1156, 1309, 0, 16,
        1316, 1405, 0, 16, 1316, 1437, 0, 16, 1316, 1469, 0, 16, 1508, 1572, 1, 16, 1508, 1597, 0,
        16, 1508, 1629, 0, 16, 1508, 1693, 1, 16, 1508, 1725, 1, 16, 1920, 1957, 1, 16, 2017, 2054,
        1, 17, 1188, 1309, 0, 17, 1188, 1341, 0, 17, 1348, 1437, 0, 17, 1348, 1469, 0, 17, 1348,
        1501, 0, 17, 1540, 1604, 1, 17, 1540, 1629, 0, 17, 1540, 1661, 0, 17, 1540, 1725, 1, 17,
        1540, 1757, 1, 17, 1952, 1989, 1, 18, 1153, 1190, 1, 18, 1313, 1350, 1, 18, 1313, 1377, 1,
        18, 1505, 1542, 1, 18, 1505, 1606, 1, 18, 1505, 1633, 1, 18, 1954, 1991, 1, 19, 1123, 1276,
        0, 19, 1124, 1277, 0, 19, 1220, 1309, 0, 19, 1220, 1341, 0, 19, 1220, 1373, 0, 19, 1380,
        1469, 0, 19, 1380, 1501, 0, 19, 1380, 1533, 0, 19, 1572, 1636, 1, 19, 1572, 1661, 0, 19,
        1572, 1693, 0, 19, 1572, 1757, 1, 19, 1572, 1789, 1, 19, 1984, 2021, 1, 20, 1150, 1155, 1,
        20, 1150, 1308, 1, 20, 1156, 1309, 0, 20, 1252, 1341, 0, 20, 1252, 1373, 0, 20, 1252, 1405,
        0, 20, 1412, 1501, 0, 20, 1412, 1533, 0, 20, 1412, 1565, 0, 20, 1604, 1668, 1, 20, 1604,
        1693, 0, 20, 1604, 1725, 0, 20, 1604, 1789, 1, 20, 1604, 1821, 1, 20, 2016, 2053, 1, 21,
        1182, 1187, 1, 21, 1182, 1340, 1, 21, 1188, 1341, 0, 21, 1284, 1373, 0, 21, 1284, 1405, 0,
        21, 1284, 1437, 0, 21, 1444, 1533, 0, 21, 1444, 1565, 0, 21, 1444, 1597, 0, 21, 1636, 1700,
        1, 21, 1636, 1725, 0, 21, 1636, 1757, 0, 21, 1636, 1821, 1, 21, 1636, 1853, 1, 22, 1152,
        1189, 1, 22, 1152, 1342, 1, 22, 1249, 1286, 1, 22, 1249, 1313, 1, 22, 1409, 1446, 1, 22,
        1409, 1473, 1, 22, 1601, 1638, 1, 22, 1601, 1702, 1, 22, 1601, 1729, 1, 23, 1214, 1219, 1,
        23, 1214, 1372, 1, 23, 1220, 1373, 0, 23, 1316, 1405, 0, 23, 1316, 1437, 0, 23, 1316, 1469,
        0, 23, 1476, 1565, 0, 23, 1476, 1597, 0, 23, 1476, 1629, 0, 23, 1668, 1732, 1, 23, 1668,
        1757, 0, 23, 1668, 1789, 0, 23, 1668, 1853, 1, 23, 1668, 1885, 1, 24, 1184, 1221, 1, 24,
        1184, 1374, 1, 24, 1281, 1318, 1, 24, 1281, 1345, 1, 24, 1441, 1478, 1, 24, 1441, 1505, 1,
        24, 1633, 1670, 1, 24, 1633, 1734, 1, 24, 1633, 1761, 1, 25, 1246, 1251, 1, 25, 1246, 1404,
        1, 25, 1252, 1405, 0, 25, 1348, 1437, 0, 25, 1348, 1469, 0, 25, 1348, 1501, 0, 25, 1508,
        1597, 0, 25, 1508, 1629, 0, 25, 1508, 1661, 0, 25, 1700, 1764, 1, 25, 1700, 1789, 0, 25,
        1700, 1821, 0, 25, 1700, 1885, 1, 25, 1700, 1917, 1, 26, 1216, 1253, 1, 26, 1216, 1406, 1,
        26, 1313, 1350, 1, 26, 1313, 1377, 1, 26, 1473, 1510, 1, 26, 1473, 1537, 1, 26, 1665, 1702,
        1, 26, 1665, 1766, 1, 26, 1665, 1793, 1, 27, 1156, 1220, 1, 27, 1278, 1283, 1, 27, 1278,
        1436, 1, 27, 1284, 1437, 0, 27, 1380, 1469, 0, 27, 1380, 1501, 0, 27, 1380, 1533, 0, 27,
        1540, 1629, 0, 27, 1540, 1661, 0, 27, 1540, 1693, 0, 27, 1732, 1796, 1, 27, 1732, 1821, 0,
        27, 1732, 1853, 0, 27, 1732, 1917, 1, 27, 1732, 1949, 1, 28, 1188, 1252, 1, 28, 1188, 1309,
        0, 28, 1315, 1468, 0, 28, 1316, 1469, 0, 28, 1412, 1501, 0, 28, 1412, 1533, 0, 28, 1412,
        1565, 0, 28, 1572, 1661, 0, 28, 1572, 1693, 0, 28, 1572, 1725, 0, 28, 1764, 1828, 1, 28,
        1764, 1853, 0, 28, 1764, 1885, 0, 28, 1764, 1981, 1, 29, 1156, 1220, 1, 29, 1156, 1284, 0,
        29, 1156, 1341, 1, 29, 1347, 1500, 0, 29, 1348, 1501, 0, 29, 1444, 1533, 0, 29, 1444, 1565,
        0, 29, 1444, 1597, 0, 29, 1604, 1693, 0, 29, 1604, 1725, 0, 29, 1604, 1757, 0, 29, 1796,
        1885, 0, 29, 1796, 1917, 0, 29, 1860, 2013, 0, 30, 1188, 1252, 1, 30, 1188, 1309, 0, 30,
        1188, 1316, 0, 30, 1188, 1373, 1, 30, 1379, 1532, 0, 30, 1380, 1533, 0, 30, 1476, 1565, 0,
        30, 1476, 1597, 0, 30, 1476, 1629, 0, 30, 1636, 1725, 0, 30, 1636, 1757, 0, 30, 1636, 1789,
        0, 30, 1828, 1917, 0, 30, 1892, 2045, 0, 31, 1220, 1284, 1, 31, 1220, 1309, 0, 31, 1220,
        1341, 0, 31, 1220, 1348, 0, 31, 1220, 1405, 1, 31, 1411, 1564, 0, 31, 1412, 1565, 0, 31,
        1508, 1597, 0, 31, 1508, 1629, 0, 31, 1508, 1661, 0, 31, 1668, 1757, 0, 31, 1668, 1789, 0,
        31, 1668, 1821, 0, 31, 1924, 2077, 0,
    ];

    /// A hash of the original table's difference for every class (FNV-1a over the words'
    /// little-endian bytes).
    const DIFFERENCE_HASHES: [u64; 32] = [
        0xa483_b12d_3669_2b5b,
        0x9b94_4cdc_aa66_aa69,
        0xefcc_3119_6ace_e047,
        0xa166_bf73_7865_f148,
        0x84bd_750a_d1c4_5a67,
        0x402c_1c06_0660_3bfc,
        0xc98e_42c8_fe14_20bd,
        0xefe1_92bc_34ff_1c80,
        0x6f8c_372f_ab88_b2e0,
        0x0258_0424_947c_351c,
        0xb789_f008_c854_3720,
        0x8623_2cd1_a09c_55d7,
        0x7e88_c961_0bc9_d777,
        0xc692_3844_ea1e_caa7,
        0xe648_aa81_c9ae_97f0,
        0x5d38_7d1e_af13_dd83,
        0x432e_2057_5e3a_d846,
        0x10b0_2626_34c3_aa2e,
        0x510b_6476_2e25_cd9d,
        0xbd22_4da2_1068_711a,
        0xb86a_53ee_2741_0e9a,
        0xeb68_3d7e_199a_d0a4,
        0x227e_c135_9861_c4bd,
        0xbb5b_5eaa_dff1_23d2,
        0xb25e_c2c9_b853_c9fa,
        0xd288_d637_7e97_3a16,
        0xdb4c_cfc5_a03a_8be9,
        0x9d51_091d_8fb4_4721,
        0xad14_15bb_9128_df55,
        0x1486_49a6_7ac9_c9dc,
        0xcc8d_21a6_f8ff_0030,
        0xa742_6762_fdac_a357,
    ];

    fn hex(bytes: &[u8]) -> String {
        let mut text = String::new();
        for byte in bytes {
            for nibble in [byte >> 4, byte & 15] {
                text.push(char::from_digit(u32::from(nibble), 16).expect("a hex digit"));
            }
        }
        text
    }

    fn hash_hex(data: &[u8]) -> String {
        hex(&digest(&[data]).expect("no collision"))
    }

    /// A small generator of test input (xorshift).
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn word(&mut self) -> u32 {
            u32::try_from(self.next() >> 32).expect("32 bits")
        }

        fn bytes(&mut self, len: usize) -> Vec<u8> {
            (0..len).map(|_| self.next().to_le_bytes()[3]).collect()
        }

        fn schedule(&mut self) -> [u32; 80] {
            let mut w = [0u32; 80];
            for word in &mut w {
                *word = self.word();
            }
            w
        }
    }

    #[test]
    fn fips_vectors() {
        assert_eq!(hash_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hash_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            hash_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(
            hash_hex(
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"
            ),
            "a49b2446a02c645bf419f995b67091253a04a259"
        );
        let million = vec![b'a'; 1_000_000];
        assert_eq!(
            hash_hex(&million),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
        assert_eq!(
            hash_hex(b"The quick brown fox jumps over the lazy dog"),
            "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12"
        );
    }

    #[test]
    fn default_and_debug() {
        let mut hasher = Sha1::default();
        hasher.update(b"abc");
        let shown = format!("{hasher:?}");
        assert!(shown.contains("len: 3"), "{shown}");
        assert_eq!(
            hex(&hasher.finish().expect("no collision")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn pieces_give_the_same_digest() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let data = random.bytes(1500);
        for len in [
            0, 1, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129, 1000, 1500,
        ] {
            let data = &data[..len];
            let whole = digest(&[data]).expect("no collision");
            for piece in [1, 3, 7, 63, 64, 65, 100, 200] {
                let mut hasher = Sha1::new();
                for part in data.chunks(piece) {
                    hasher.update(part);
                    hasher.update(&[]);
                }
                assert_eq!(hasher.finish(), Some(whole), "{len} bytes by {piece}");
                let parts: Vec<&[u8]> = data.chunks(piece).collect();
                assert_eq!(
                    digest(&parts),
                    Some(whole),
                    "{len} bytes in parts of {piece}"
                );
            }
            let middle = len / 3;
            let mut first = Sha1::new();
            first.update(&data[..middle]);
            let mut second = first.clone();
            first.update(&data[middle..]);
            second.update(&data[middle..]);
            assert_eq!(first.finish(), Some(whole));
            assert_eq!(second.finish(), Some(whole));
        }
    }

    #[test]
    fn shattered_is_refused() {
        assert_eq!(
            hex(&digest(&[&SHATTERED_PREFIX]).expect("the prefix is harmless")),
            "c09e9957c11f0ef315d34b567c9284d12a9e5f48"
        );
        assert_eq!(digest(&[&SHATTERED_PREFIX, &SHATTERED_ONE]), None);
        assert_eq!(digest(&[&SHATTERED_PREFIX, &SHATTERED_TWO]), None);
        // The first block of each pair only prepares the collision; the second completes it and
        // is the one that is recognised.
        assert!(digest(&[&SHATTERED_PREFIX, &SHATTERED_ONE[..64]]).is_some());
        assert!(digest(&[&SHATTERED_PREFIX, &SHATTERED_TWO[..64]]).is_some());
        // The verdict stays once the input goes on.
        let mut hasher = Sha1::new();
        hasher.update(&SHATTERED_PREFIX);
        hasher.update(&SHATTERED_ONE);
        hasher.update(&[0u8; 300]);
        assert_eq!(hasher.finish(), None);
        // One changed bit and it is no longer an attack.
        let mut changed = SHATTERED_ONE;
        changed[0] ^= 1;
        assert!(digest(&[&SHATTERED_PREFIX, &changed]).is_some());
    }

    #[test]
    fn difference_table_is_the_original() {
        for (class, (difference, expected)) in
            DV_DIFFERENCES.iter().zip(DIFFERENCE_HASHES).enumerate()
        {
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            for byte in difference.iter().flat_map(|word| word.to_le_bytes()) {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            assert_eq!(hash, expected, "class {class}");
        }
        let mut from_58 = 0u32;
        for (class, (second, step, _)) in DV_CLASSES.iter().enumerate() {
            assert!(*step <= if *second { 56 } else { 52 });
            if *step < 50 {
                from_58 |= 1 << class;
            }
        }
        assert_eq!(from_58, STEP_58_MASK);
    }

    fn bit(w: &[u32; 80], at: u16) -> u32 {
        (w[usize::from(at / 32)] >> (at % 32)) & 1
    }

    fn flip(w: &mut [u32; 80], at: u16) {
        w[usize::from(at / 32)] ^= 1 << (at % 32);
    }

    /// The filter as the original's rules say it.
    fn rules_mask(w: &[u32; 80]) -> u32 {
        let mut mask = !0u32;
        for rule in RULES.as_chunks::<4>().0 {
            if bit(w, rule[1]) ^ bit(w, rule[2]) != u32::from(rule[3]) {
                mask &= !(1 << rule[0]);
            }
        }
        mask
    }

    #[test]
    fn filter_agrees_with_the_original_rules() {
        let mut random = Random(0x0123_4567_89ab_cdef);
        for _ in 0..20_000 {
            let w = random.schedule();
            assert_eq!(ubc_check(&w), rules_mask(&w));
        }
        // Next to schedules that keep each class, which random ones hardly ever do.
        for class in 0..32u16 {
            let own: Vec<&[u16; 4]> = RULES
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|rule| rule[0] == class)
                .collect();
            assert_ne!(own.first(), None);
            for _ in 0..40 {
                let mut w = random.schedule();
                for rule in &own {
                    if bit(&w, rule[1]) ^ bit(&w, rule[2]) != u32::from(rule[3]) {
                        flip(&mut w, rule[2]);
                    }
                }
                assert_eq!((rules_mask(&w) >> class) & 1, 1, "class {class} is kept");
                assert_eq!(ubc_check(&w), rules_mask(&w));
                for rule in &own {
                    for at in [rule[1], rule[2]] {
                        flip(&mut w, at);
                        assert_eq!(ubc_check(&w), rules_mask(&w));
                        flip(&mut w, at);
                    }
                }
            }
        }
    }

    /// The working state before a step, from a plain run of the compression.
    fn state_before(start: [u32; 5], w: &[u32; 80], step: usize) -> [u32; 5] {
        let mut now = start;
        for (at, word) in w.iter().enumerate().take(step) {
            let [s0, s1, s2, s3, s4] = now;
            let (mixed, constant) = match at / 20 {
                0 => (ch(s1, s2, s3), K0),
                1 => (parity(s1, s2, s3), K1),
                2 => (maj(s1, s2, s3), K2),
                _ => (parity(s1, s2, s3), K3),
            };
            let next = s0
                .rotate_left(5)
                .wrapping_add(mixed)
                .wrapping_add(s4)
                .wrapping_add(constant)
                .wrapping_add(*word);
            now = [next, s0, s1.rotate_left(30), s2, s3];
        }
        now
    }

    #[test]
    fn compression_stores_the_states_the_detection_needs() {
        let mut random = Random(0x5555_aaaa_1234_8765);
        for _ in 0..200 {
            let start = [
                random.word(),
                random.word(),
                random.word(),
                random.word(),
                random.word(),
            ];
            let mut m = [0u32; 16];
            for word in &mut m {
                *word = random.word();
            }
            let mut w = [0u32; 80];
            let mut state = start;
            let (state_58, state_65) = compress_spill(&mut state, &m, &mut w);
            for at in 16..80 {
                assert_eq!(
                    w[at],
                    (w[at - 3] ^ w[at - 8] ^ w[at - 14] ^ w[at - 16]).rotate_left(1)
                );
            }
            assert_eq!(&w[..16], &m[..]);
            assert_eq!(state_58, state_before(start, &w, 58));
            assert_eq!(state_65, state_before(start, &w, 65));
            assert_eq!(state, add(start, state_before(start, &w, 80)));
            // With no difference the other block is this one.
            let same = [0u32; 80];
            assert_eq!(recompress_58(&w, &same, &state_58), (start, state));
            assert_eq!(recompress_65(&w, &same, &state_65), (start, state));
        }
    }

    #[test]
    fn recompression_agrees_with_the_compression() {
        let mut random = Random(0x0f0f_1e1e_2d2d_3c3c);
        for _ in 0..50 {
            let w = random.schedule();
            let state = [
                random.word(),
                random.word(),
                random.word(),
                random.word(),
                random.word(),
            ];
            for (class, difference) in DV_DIFFERENCES.iter().enumerate() {
                let (starts_with, ends_on) = if (STEP_58_MASK >> class) & 1 == 1 {
                    recompress_58(&w, difference, &state)
                } else {
                    recompress_65(&w, difference, &state)
                };
                let mut other = [0u32; 80];
                for (to, (ours, changed)) in other.iter_mut().zip(w.iter().zip(difference)) {
                    *to = ours ^ changed;
                }
                assert_eq!(
                    ends_on,
                    add(starts_with, state_before(starts_with, &other, 80)),
                    "class {class}"
                );
            }
        }
    }
}
