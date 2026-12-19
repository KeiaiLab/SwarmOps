//! The UUID shim of the Rattle build (`rattle/shims/uuid`) against the `uuid` crate it stands in
//! for there: the same strings parse, to the same bytes and text, and its version 7 identifiers
//! are ones the crate reads as such, in the order they were made.

#[path = "../../../rattle/shims/uuid/src/lib.rs"]
mod mine;

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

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

#[derive(Default)]
struct Tally {
    compared: usize,
    accepted: usize,
}

impl Tally {
    /// Parses `text` with both and holds them equal: both refuse, or both give the same bytes
    /// and the same texts.
    fn same(&mut self, text: &str) {
        self.compared += 1;
        match (mine::Uuid::try_parse(text), uuid::Uuid::try_parse(text)) {
            (Ok(got), Ok(want)) => {
                assert_eq!(got.as_bytes(), want.as_bytes(), "parsing {text:?}");
                assert_eq!(got.to_string(), want.to_string());
                assert_eq!(got.hyphenated().to_string(), want.hyphenated().to_string());
                assert_eq!(format!("{got:?}"), format!("{want:?}"));
                self.accepted += 1;
            }
            (Err(_), Err(_)) => {}
            (got, want) => panic!("parsing {text:?}: the shim gave {got:?}, the crate {want:?}"),
        }
    }

    fn same_bytes(&mut self, text: &[u8]) {
        self.same(&String::from_utf8_lossy(text));
    }
}

fn mixed_case(rng: &mut Rng, text: &str) -> String {
    text.chars()
        .map(|c| {
            if rng.below(2) == 0 {
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .collect()
}

/// The strings near one form of an identifier: a byte more or less, a byte changed, hyphens
/// moved, and bytes outside ASCII.
fn neighbours(rng: &mut Rng, tally: &mut Tally, form: &str) {
    let bytes = form.as_bytes();
    tally.same(&form[..form.len() - 1]);
    tally.same(&form[1..]);
    for extra in ["0", " ", "\n", "\t", "-", "}", "\u{e9}", "\u{a0}"] {
        tally.same(&format!("{form}{extra}"));
        tally.same(&format!("{extra}{form}"));
    }
    tally.same(&format!(" {form} "));
    for replacement in b"0aFgG- {}:+\x00xZ@/`".iter().copied() {
        let mut changed = bytes.to_vec();
        changed[rng.below(bytes.len())] = replacement;
        tally.same_bytes(&changed);
    }
    // A character of two bytes in place of one byte and of two: the second keeps the length.
    for width in [1, 2] {
        let at = rng.below(bytes.len() - 1);
        let mut changed = bytes[..at].to_vec();
        changed.extend_from_slice("\u{e9}".as_bytes());
        changed.extend_from_slice(&bytes[at + width..]);
        tally.same_bytes(&changed);
    }
    // A fullwidth digit, three bytes, in place of three.
    let at = rng.below(bytes.len() - 2);
    let mut changed = bytes[..at].to_vec();
    changed.extend_from_slice("\u{ff11}".as_bytes());
    changed.extend_from_slice(&bytes[at + 3..]);
    tally.same_bytes(&changed);

    let hyphens: Vec<usize> = (0..bytes.len()).filter(|&i| bytes[i] == b'-').collect();
    if let Some(&at) = hyphens.get(rng.below(4)) {
        let mut removed = bytes.to_vec();
        removed.remove(at);
        tally.same_bytes(&removed);
        // The hyphen one place left, and one place right: the length stays.
        for other in [at - 1, at + 1] {
            let mut moved = bytes.to_vec();
            moved.swap(at, other);
            tally.same_bytes(&moved);
        }
        let mut digit = bytes.to_vec();
        digit[at] = b'0';
        tally.same_bytes(&digit);
        // Removed here and put back elsewhere: the length stays.
        let mut elsewhere = removed.clone();
        elsewhere.insert(rng.below(removed.len() + 1), b'-');
        tally.same_bytes(&elsewhere);
    }
    let mut inserted = bytes.to_vec();
    inserted.insert(rng.below(bytes.len() + 1), b'-');
    tally.same_bytes(&inserted);
    // A few places taken from digits, hyphens and one letter that is no digit.
    let mut scrambled = bytes.to_vec();
    for _ in 0..=rng.below(4) {
        scrambled[rng.below(bytes.len())] = b"09afAF-g"[rng.below(8)];
    }
    tally.same_bytes(&scrambled);
    tally.same(&form[..rng.below(form.len())]);
}

#[test]
fn parsing_matches() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut tally = Tally::default();
    for round in 0..1500 {
        let mut bytes = [0u8; 16];
        match round {
            0 => {}
            1 => bytes = [0xFF; 16],
            _ => bytes.iter_mut().for_each(|byte| *byte = rng.byte()),
        }
        let real = uuid::Uuid::from_bytes(bytes);
        let ours = mine::Uuid::from_bytes(bytes);
        assert_eq!(ours.as_bytes(), &bytes);
        assert_eq!(ours.to_string(), real.to_string());
        assert_eq!(ours.hyphenated().to_string(), real.hyphenated().to_string());

        let simple = real.simple().to_string();
        let hyphenated = real.hyphenated().to_string();
        let braced = real.braced().to_string();
        let urn = real.urn().to_string();
        for form in [&simple, &hyphenated, &braced, &urn] {
            let before = tally.accepted;
            tally.same(form);
            tally.same(&form.to_ascii_uppercase());
            tally.same(&mixed_case(&mut rng, form));
            assert_eq!(tally.accepted, before + 3, "{form} parses in any case");
            neighbours(&mut rng, &mut tally, form);
            neighbours(&mut rng, &mut tally, &form.to_ascii_uppercase());
        }
        // Wrappings the grammar has no place for.
        for text in [
            format!("{{{simple}}}"),
            format!("urn:uuid:{simple}"),
            format!("{{{urn}}}"),
            format!("urn:uuid:{braced}"),
            format!("{{{braced}}}"),
            format!("{{{hyphenated}"),
            format!("{hyphenated}}}"),
            format!("{{{hyphenated}0"),
            format!("0{hyphenated}}}"),
            format!("{hyphenated}00"),
            format!("({hyphenated})"),
            format!("[{hyphenated}]"),
            format!("}}{hyphenated}{{"),
            format!("{{{}}}", &hyphenated[..34]),
            format!("{{{}}}", &simple[..30]),
            format!("urn-uuid-{hyphenated}"),
            format!("urn:uuid;{hyphenated}"),
            format!("uuid:urn:{hyphenated}"),
            format!("\u{fc}rn:uuid{hyphenated}"),
            format!("123456789{hyphenated}"),
            format!("urn:uuid: {}", &hyphenated[1..]),
            format!("urn:uuid:{}", &hyphenated[..23]),
            format!("URN:UUID:{hyphenated}"),
            format!("Urn:Uuid:{}", hyphenated.to_ascii_uppercase()),
            hyphenated.replace('-', ""),
            hyphenated.replace('-', "\u{2010}"),
            hyphenated.replace('-', "_"),
            hyphenated.replace('-', " "),
            format!("{}-{}", &simple[..16], &simple[16..]),
            format!("0x{}", &simple[2..]),
            format!("+{}", &simple[1..]),
        ] {
            tally.same(&text);
        }
    }
    for text in ["", "{}", "urn:uuid:", "-", "----", "\u{130}", "\u{bcf3c}"] {
        tally.same(text);
    }
    for len in 0..60 {
        tally.same(&"0".repeat(len));
        tally.same(&"-".repeat(len));
        tally.same(&"\u{e9}".repeat(len));
    }
    println!(
        "parsing: {} compared, {} parse",
        tally.compared, tally.accepted
    );
    assert!(tally.accepted > 20_000 && tally.compared - tally.accepted > 100_000);
}

fn unix_millis() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(now.as_millis()).unwrap()
}

#[test]
fn version_7_identifiers_are_ordered_and_read_by_the_crate() {
    let before = unix_millis();
    let ids: Vec<mine::Uuid> = (0..10_000).map(|_| mine::Uuid::now_v7()).collect();
    let after = unix_millis();
    for pair in ids.windows(2) {
        assert!(pair[0] < pair[1], "{} then {}", pair[0], pair[1]);
        assert!(pair[0].to_string() < pair[1].to_string());
    }
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
    for id in &ids {
        let bytes = id.as_bytes();
        assert_eq!(bytes[6] >> 4, 7, "the version of {id}");
        assert_eq!(bytes[8] >> 6, 0b10, "the variant of {id}");
        let mut millis = [0u8; 8];
        millis[2..].copy_from_slice(&bytes[..6]);
        let millis = u64::from_be_bytes(millis);
        // The time is the clock's, but for the milliseconds a full counter may add.
        assert!(
            before <= millis && millis <= after + 2000,
            "{millis} from {before} to {after}"
        );

        let text = id.to_string();
        let real = uuid::Uuid::try_parse(&text).unwrap();
        assert_eq!(real.as_bytes(), bytes);
        assert_eq!(real.get_version_num(), 7);
        assert_eq!(real.get_version(), Some(uuid::Version::SortRand));
        assert_eq!(real.get_variant(), uuid::Variant::RFC4122);
        let (seconds, nanos) = real.get_timestamp().unwrap().to_unix();
        assert_eq!(seconds * 1000 + u64::from(nanos) / 1_000_000, millis);
        assert!(
            mine::Uuid::try_parse(&text).is_ok_and(|same| same.hyphenated().to_string() == text)
        );
    }
}

#[test]
fn version_7_identifiers_from_many_threads_are_ordered_and_distinct() {
    let threads: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                let ids: Vec<mine::Uuid> = (0..2500).map(|_| mine::Uuid::now_v7()).collect();
                assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
                ids
            })
        })
        .collect();
    let mut all = HashSet::new();
    for thread in threads {
        all.extend(thread.join().unwrap());
    }
    assert_eq!(all.len(), 10_000);
}

#[test]
fn the_random_bits_vary() {
    // The last four bytes are random in every identifier: each bit takes both values.
    let (mut ones, mut zeros) = (0_u32, 0_u32);
    for _ in 0..200 {
        let id = mine::Uuid::now_v7();
        let bytes = id.as_bytes();
        let tail = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        ones |= tail;
        zeros |= !tail;
    }
    assert_eq!((ones, zeros), (u32::MAX, u32::MAX));
}

#[test]
fn the_error_is_an_error() {
    let error = mine::Uuid::try_parse("no").unwrap_err();
    assert_eq!(error, error.clone());
    let error: Box<dyn std::error::Error> = Box::new(error);
    assert_eq!(error.to_string(), "invalid UUID");
    assert!(format!("{error:?}").contains("Error"));
    let id = mine::Uuid::from_bytes([0xAB; 16]);
    assert_eq!(
        format!("{:?}", id.hyphenated()),
        format!("Hyphenated({id})")
    );
}
