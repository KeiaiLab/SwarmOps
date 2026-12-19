//! The hex shim of the Rattle build (`rattle/shims/hex`) against the `hex` crate it stands in for
//! there: the same strings, bytes, errors and buffers.

#[path = "../../../rattle/shims/hex/src/lib.rs"]
mod mine;

/// The two errors say the same: the crate's has no `PartialEq` with the shim's, so their
/// `Debug` and `Display` texts are compared.
fn same<T: PartialEq + std::fmt::Debug>(
    got: &Result<T, mine::FromHexError>,
    want: &Result<T, hex::FromHexError>,
) {
    match (got, want) {
        (Ok(a), Ok(b)) => assert_eq!(a, b),
        (Err(a), Err(b)) => {
            assert_eq!(format!("{a:?}"), format!("{b:?}"));
            assert_eq!(a.to_string(), b.to_string());
        }
        _ => panic!("the shim gave {got:?}, the crate {want:?}"),
    }
}

fn strings() -> Vec<Vec<u8>> {
    let mut all: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"0".to_vec(),
        b"00".to_vec(),
        b"fF".to_vec(),
        b"0g".to_vec(),
        b"g0".to_vec(),
        b"abc".to_vec(),
        b"zzz".to_vec(),
        b"00112233445566778899aAbBcCdDeEfF".to_vec(),
        b"0011 2233".to_vec(),
        vec![b'0', 0xC3, 0xA9, b'1'],
        b"/0".to_vec(),
        b":0".to_vec(),
        b"@0".to_vec(),
        b"G0".to_vec(),
        b"`0".to_vec(),
    ];
    // Every byte in each of a pair's two places.
    for byte in 0..=u8::MAX {
        all.push(vec![byte, b'0']);
        all.push(vec![b'0', byte]);
    }
    all
}

#[test]
fn decoding_matches() {
    for s in strings() {
        same(&mine::decode(&s), &hex::decode(&s));
        for len in [0, 1, 2, s.len() / 2, 16] {
            let (mut a, mut b) = (vec![0xEE; len], vec![0xEE; len]);
            same(
                &mine::decode_to_slice(&s, &mut a),
                &hex::decode_to_slice(&s, &mut b),
            );
            assert_eq!(a, b, "the buffer after decoding {s:?} into {len} bytes");
        }
    }
}

#[test]
fn encoding_matches() {
    let all: Vec<u8> = (0..=u8::MAX).collect();
    for len in [0, 1, 2, 31, 32, 255, 256] {
        let data = &all[..len];
        assert_eq!(mine::encode(data), hex::encode(data));
        for out in [0, 1, 2 * len, 2 * len + 1] {
            let (mut a, mut b) = (vec![0xEE; out], vec![0xEE; out]);
            same(
                &mine::encode_to_slice(data, &mut a),
                &hex::encode_to_slice(data, &mut b),
            );
            assert_eq!(a, b, "the buffer after encoding {len} bytes into {out}");
        }
    }
    assert_eq!(mine::decode(mine::encode(&all)).unwrap(), all);
}
