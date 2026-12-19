//! The BLAKE3 shim of the Rattle build (`rattle/shims/blake3`) against the `blake3` crate it stands
//! in for there: the same digests, unkeyed and keyed, of every input tried and however it is cut.

#[path = "../../../rattle/shims/blake3/src/lib.rs"]
mod mine;

fn input(len: usize) -> Vec<u8> {
    (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect()
}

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
fn empty_is_the_published_digest() {
    assert_eq!(
        mine::hash(b"").to_hex(),
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    );
}

#[test]
fn every_length_up_to_five_chunks_matches() {
    let key = *b"whats the Elvish word for friend";
    let all = input(5 * 1024 + 2);
    for len in 0..=all.len() {
        let data = &all[..len];
        assert_eq!(
            mine::hash(data).as_bytes(),
            blake3::hash(data).as_bytes(),
            "len {len}"
        );
        assert_eq!(
            mine::keyed_hash(&key, data).as_bytes(),
            blake3::keyed_hash(&key, data).as_bytes(),
            "keyed len {len}"
        );
        assert_eq!(
            mine::hash(data).to_hex(),
            blake3::hash(data).to_hex().to_string()
        );
    }
}

#[test]
fn large_lengths_match() {
    for len in [
        8191, 8192, 8193, 16384, 31744, 65536, 102_400, 1_048_575, 1_048_576, 1_048_577, 3_000_001,
    ] {
        let data = input(len);
        assert_eq!(
            mine::hash(&data).as_bytes(),
            blake3::hash(&data).as_bytes(),
            "len {len}"
        );
    }
}

#[test]
fn any_cut_gives_the_same_digest() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let key = [7u8; 32];
    for _ in 0..300 {
        let len = usize::try_from(rng.next() % 20_000).unwrap();
        let data: Vec<u8> = (0..len).map(|_| (rng.next() & 0xFF) as u8).collect();
        let mut a = mine::Hasher::new();
        let mut k = mine::Hasher::new_keyed(&key);
        let mut at = 0;
        while at < len {
            let step = 1 + usize::try_from(rng.next() % 3000).unwrap();
            let end = (at + step).min(len);
            a.update(&data[at..end]);
            k.update(&data[at..end]);
            // A digest taken midway leaves the hasher as it was.
            assert_eq!(
                a.finalize().as_bytes(),
                blake3::hash(&data[..end]).as_bytes()
            );
            at = end;
        }
        assert_eq!(a.finalize().as_bytes(), blake3::hash(&data).as_bytes());
        assert_eq!(
            k.finalize().as_bytes(),
            blake3::keyed_hash(&key, &data).as_bytes()
        );
        assert_eq!(a.clone().finalize(), a.finalize());
    }
}

#[test]
fn digests_compare_by_value() {
    let a = mine::hash(b"a");
    assert_eq!(a, mine::Hash::from_bytes(*a.as_bytes()));
    assert_ne!(a, mine::hash(b"b"));
    assert_eq!(format!("{a:?}"), format!("Hash({})", a.to_hex()));
}
