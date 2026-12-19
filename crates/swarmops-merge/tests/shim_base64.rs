//! The base64 shim of the Rattle build (`rattle/shims/base64`) against the `base64` crate it
//! stands in for there: the same strings, bytes and errors from the `STANDARD` engine.

#[path = "../../../rattle/shims/base64/src/lib.rs"]
mod mine;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as THEIRS;
use mine::Engine as _;
use mine::engine::general_purpose::STANDARD as OURS;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }

    fn byte(&mut self) -> u8 {
        self.next().to_le_bytes()[3]
    }
}

/// Decodes `input` with both and holds the two results equal: the bytes, or the errors'
/// `Debug` and `Display` texts. Says whether the input decodes.
fn same(input: &[u8]) -> bool {
    let (got, want) = (OURS.decode(input), THEIRS.decode(input));
    match (&got, &want) {
        (Ok(a), Ok(b)) => assert_eq!(a, b, "decoding {input:?}"),
        (Err(a), Err(b)) => {
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "decoding {input:?}");
            assert_eq!(a.to_string(), b.to_string(), "decoding {input:?}");
        }
        _ => panic!("decoding {input:?}: the shim gave {got:?}, the crate {want:?}"),
    }
    got.is_ok()
}

fn random_bytes(rng: &mut Rng, len: usize) -> Vec<u8> {
    (0..len).map(|_| rng.byte()).collect()
}

#[test]
fn every_short_string_decodes_the_same() {
    // Symbols with and without stray bits, padding, and bytes outside the alphabet.
    let alphabet = b"AQBgw/+= \n-_\x80";
    let (mut compared, mut decoded) = (0_usize, 0_usize);
    for len in 0..=5_u32 {
        for mut code in 0..alphabet.len().pow(len) {
            let mut input = Vec::new();
            for _ in 0..len {
                input.push(alphabet[code % alphabet.len()]);
                code /= alphabet.len();
            }
            decoded += usize::from(same(&input));
            compared += 1;
        }
    }
    println!("short strings: {compared} compared, {decoded} decode");
    assert!(decoded > 100);
}

#[test]
fn every_byte_in_every_place_decodes_the_same() {
    let mut compared = 0_usize;
    for base in [
        &b"AAAA"[..],
        b"AAAAAA==",
        b"AAAAAAA=",
        b"AAAAAAAAA",
        b"AA",
        b"AAA",
    ] {
        for at in 0..base.len() {
            for byte in 0..=u8::MAX {
                let mut input = base.to_vec();
                input[at] = byte;
                same(&input);
                compared += 1;
            }
        }
    }
    println!("bytes in places: {compared} compared");
}

#[test]
fn encodings_match_and_round_trip() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut compared = 0_usize;
    for round in 0..6000 {
        let len = if round < 300 { round } else { rng.below(200) };
        let data = random_bytes(&mut rng, len);
        let text = OURS.encode(&data);
        assert_eq!(text, THEIRS.encode(&data), "encoding {data:?}");
        assert_eq!(OURS.decode(&text).unwrap(), data);
        assert!(same(text.as_bytes()));
        compared += 1;
    }
    // Other owners of bytes encode as slices do.
    assert_eq!(OURS.encode("hello"), THEIRS.encode("hello"));
    assert_eq!(OURS.encode(vec![0xFF_u8; 2]), "//8=");
    assert_eq!(OURS.decode("//8=").unwrap(), [0xFF, 0xFF]);
    println!("encodings: {compared} compared");
}

fn mutate(rng: &mut Rng, text: &mut Vec<u8>) {
    let pool = b"AQBgwZz09/+==== \n\r\t-_.\x00\x7F\x80\xFF";
    let any = |rng: &mut Rng| {
        if rng.below(4) == 0 {
            rng.byte()
        } else {
            pool[rng.below(pool.len())]
        }
    };
    match rng.below(9) {
        0 if !text.is_empty() => {
            let at = rng.below(text.len());
            text[at] = any(rng);
        }
        1 => {
            if text.last() == Some(&b'=') {
                text.pop();
            }
        }
        2 => {
            while text.last() == Some(&b'=') {
                text.pop();
            }
        }
        3 => {
            for _ in 0..=rng.below(3) {
                text.push(b'=');
            }
        }
        4 => text.truncate(rng.below(text.len() + 1)),
        5 => {
            for _ in 0..=rng.below(3) {
                let byte = any(rng);
                text.push(byte);
            }
        }
        6 => {
            let at = rng.below(text.len() + 1);
            text.insert(at, any(rng));
        }
        7 if !text.is_empty() => {
            text.remove(rng.below(text.len()));
        }
        _ => {
            // Another symbol in the last place before the padding: stray bits, mostly.
            if let Some(at) = text.iter().rposition(|&byte| byte != b'=') {
                text[at] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
                    [rng.below(64)];
            }
        }
    }
}

#[test]
fn mutated_encodings_decode_the_same() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let (mut compared, mut decoded) = (0_usize, 0_usize);
    for _ in 0..40_000 {
        let longest = if rng.below(4) == 0 { 120 } else { 14 };
        let len = rng.below(longest);
        let mut text = THEIRS.encode(random_bytes(&mut rng, len)).into_bytes();
        for _ in 0..=rng.below(3) {
            mutate(&mut rng, &mut text);
            decoded += usize::from(same(&text));
            compared += 1;
        }
    }
    println!("mutations: {compared} compared, {decoded} decode");
    assert!(decoded > 1000 && compared - decoded > 10_000);
}

#[test]
fn the_error_is_an_error_with_the_crates_text() {
    let error: Box<dyn std::error::Error> = Box::new(OURS.decode("A").unwrap_err());
    assert_eq!(error.to_string(), "Invalid input length: 1");
    assert_eq!(OURS.decode("AA=A"), Err(mine::DecodeError::Byte(2, b'=')));
    assert_eq!(
        OURS.decode("AB=="),
        Err(mine::DecodeError::LastSymbol(1, b'B'))
    );
    assert_eq!(OURS.decode("AA"), Err(mine::DecodeError::Padding));
    assert_eq!(OURS.decode("A"), Err(mine::DecodeError::Length(1)));
    assert_eq!(format!("{OURS:?}"), "GeneralPurpose");
    // The alternate form too is the crate's.
    for input in ["A", "AA=A", "AB==", "AA"] {
        assert_eq!(
            format!("{:#?}", OURS.decode(input).unwrap_err()),
            format!("{:#?}", THEIRS.decode(input).unwrap_err())
        );
    }
}
