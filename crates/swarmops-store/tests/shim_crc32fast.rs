//! The CRC-32 shim of the Rattle build (`rattle/shims/crc32fast`) against the `crc32fast` crate
//! it stands in for there: the same checksum of every input tried and however it is cut.

#[path = "../../../rattle/shims/crc32fast/src/lib.rs"]
mod mine;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn the_check_value_is_the_published_one() {
    assert_eq!(mine::hash(b"123456789"), 0xCBF4_3926);
    assert_eq!(mine::hash(b""), 0);
    assert_eq!(mine::Hasher::default().finalize(), 0);
}

#[test]
fn every_short_length_matches() {
    let all: Vec<u8> = (0..3000_u32)
        .map(|i| (i.wrapping_mul(31) & 0xFF) as u8)
        .collect();
    for len in 0..=all.len() {
        assert_eq!(
            mine::hash(&all[..len]),
            crc32fast::hash(&all[..len]),
            "len {len}"
        );
    }
}

#[test]
fn any_cut_gives_the_same_checksum() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for _ in 0..500 {
        let len = usize::try_from(rng.next() % 70_000).unwrap();
        let data: Vec<u8> = (0..len).map(|_| (rng.next() & 0xFF) as u8).collect();
        let (mut ours, mut theirs) = (mine::Hasher::new(), crc32fast::Hasher::new());
        let mut at = 0;
        while at < len {
            let end = (at + 1 + usize::try_from(rng.next() % 9000).unwrap()).min(len);
            ours.update(&data[at..end]);
            theirs.update(&data[at..end]);
            assert_eq!(ours.clone().finalize(), theirs.clone().finalize());
            at = end;
        }
        assert_eq!(ours.finalize(), crc32fast::hash(&data));
    }
}
