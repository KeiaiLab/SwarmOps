//! The random bytes shim of the Rattle build (`rattle/shims/getrandom`): it fills buffers of any
//! size with bytes that look random. The `getrandom` crate it stands in for gives nothing to
//! compare with, as no two draws are alike.

#[path = "../../../rattle/shims/getrandom/src/lib.rs"]
mod mine;

#[test]
fn buffers_of_any_size_are_filled() {
    for len in [0, 1, 32, 100_000] {
        // Two draws over different starting bytes agree nowhere they were left alone.
        let (mut a, mut b) = (vec![0x00_u8; len], vec![0xFF_u8; len]);
        mine::fill(&mut a).unwrap();
        mine::fill(&mut b).unwrap();
        let untouched = a
            .iter()
            .zip(&b)
            .filter(|&(&x, &y)| x == 0x00 && y == 0xFF)
            .count();
        // A byte is left looking untouched in both by chance once in 65536 times.
        assert!(untouched <= len / 1000, "{untouched} of {len} bytes");
    }
}

#[test]
fn two_draws_differ() {
    let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
    mine::fill(&mut a).unwrap();
    mine::fill(&mut b).unwrap();
    assert_ne!(a, b);
    assert_ne!(a, [0u8; 32]);
}

#[test]
fn a_long_draw_holds_every_byte_value() {
    let mut bytes = vec![0u8; 100_000];
    mine::fill(&mut bytes).unwrap();
    let mut counts = [0_u32; 256];
    for &byte in &bytes {
        counts[usize::from(byte)] += 1;
    }
    // Each value is due 390 times; none is absent and none takes over.
    for (value, &count) in counts.iter().enumerate() {
        assert!((200..600).contains(&count), "byte {value}: {count} times");
    }
}

#[test]
fn the_result_reads_as_the_callers_read_it() {
    let mut bytes = [0u8; 8];
    let outcome: Result<(), String> = mine::fill(&mut bytes).map_err(|e| e.to_string());
    assert_eq!(outcome, Ok(()));
    let boxed: Result<(), Box<dyn std::error::Error>> =
        mine::fill(&mut bytes).map_err(|e| format!("no random bytes: {e} ({e:?})").into());
    assert!(boxed.is_ok());
}
