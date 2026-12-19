//! Helpers that the diff algorithms share.

/// Returns the number of tokens that file1 and file2 both start with.
pub(super) fn common_prefix(file1: &[u32], file2: &[u32]) -> usize {
    file1
        .iter()
        .zip(file2)
        .take_while(|(token1, token2)| token1 == token2)
        .count()
}

/// Returns the number of tokens that file1 and file2 both end with.
pub(super) fn common_postfix(file1: &[u32], file2: &[u32]) -> usize {
    file1
        .iter()
        .rev()
        .zip(file2.iter().rev())
        .take_while(|(token1, token2)| token1 == token2)
        .count()
}

/// Returns a power of two near the square root of val: one shifted left by half the number of
/// bits that val needs.
pub(super) fn sqrt(val: usize) -> usize {
    let nbits = val.bit_width() / 2;
    1 << nbits
}

/// Converts a position to the 32 bit form that hunks and token numbers use. A position that
/// does not fit becomes the largest value.
pub(super) fn to_u32(val: usize) -> u32 {
    u32::try_from(val).unwrap_or(u32::MAX)
}

/// Converts a length or position to the signed form that the diagonal arithmetic of Myers uses.
pub(super) fn signed(val: usize) -> i64 {
    i64::try_from(val).unwrap_or(i64::MAX)
}

/// Converts a signed position back to an index. A negative position becomes zero.
pub(super) fn index(val: i64) -> usize {
    usize::try_from(val).unwrap_or(0)
}
