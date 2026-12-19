//! The memchr shim of the Rattle build (`rattle/shims/memchr`) against the `memchr` crate it
//! stands in for there, below `serde_json`: the same answers on a fixed sequence of inputs.

#[path = "../../../rattle/shims/memchr/src/lib.rs"]
mod mine;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `bound`.
    fn below(&mut self, bound: u8) -> u8 {
        u8::try_from(self.next() % u64::from(bound)).expect("below a byte's bound")
    }
}

#[test]
fn the_shim_finds_what_the_crate_finds() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for round in 0..20_000 {
        let len = rng.below(70);
        let alphabet = 1 + rng.below(5);
        let haystack: Vec<u8> = (0..len).map(|_| rng.below(alphabet)).collect();
        let (a, b, c) = (rng.below(6), rng.below(6), rng.below(6));
        assert_eq!(
            mine::memchr(a, &haystack),
            memchr::memchr(a, &haystack),
            "{round}"
        );
        assert_eq!(
            mine::memchr2(a, b, &haystack),
            memchr::memchr2(a, b, &haystack)
        );
        assert_eq!(
            mine::memchr3(a, b, c, &haystack),
            memchr::memchr3(a, b, c, &haystack)
        );
        assert_eq!(mine::memrchr(a, &haystack), memchr::memrchr(a, &haystack));
        assert!(mine::memchr_iter(a, &haystack).eq(memchr::memchr_iter(a, &haystack)));
        assert!(mine::memchr2_iter(a, b, &haystack).eq(memchr::memchr2_iter(a, b, &haystack)));
        assert!(
            mine::memchr3_iter(a, b, c, &haystack).eq(memchr::memchr3_iter(a, b, c, &haystack))
        );
        assert!(
            mine::memchr_iter(a, &haystack)
                .rev()
                .eq(memchr::memchr_iter(a, &haystack).rev())
        );
        assert!(
            mine::memchr3_iter(a, b, c, &haystack)
                .rev()
                .eq(memchr::memchr3_iter(a, b, c, &haystack).rev())
        );
        // Both ends in turn.
        let (mut ours, mut theirs) = (
            mine::memchr2_iter(a, b, &haystack),
            memchr::memchr2_iter(a, b, &haystack),
        );
        loop {
            let (front, back) = (ours.next(), ours.next_back());
            assert_eq!((front, back), (theirs.next(), theirs.next_back()));
            if front.is_none() && back.is_none() {
                break;
            }
        }
    }
}
