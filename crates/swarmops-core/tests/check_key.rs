//! The check key and the input digest, version 1: golden vectors, the documented bytes, and the
//! refusals. The goldens are part of the hash contract: line 1 is the payload as hex, line 2 the
//! digest `blake3(domain ‖ u64le(len) ‖ payload)` of it.

use std::fs;
use std::path::PathBuf;

use swarmops_core::check_key::{CHECK_KEY_DOMAIN, INPUT_DIGEST_DOMAIN};
use swarmops_core::{
    CheckInputs, CheckKeyV1, KeyError, LeafKind, MAX_KEY_INPUT_ENTRIES, check_key_v1,
    input_digest_v1,
};

/// A golden file: its payload and its digest.
fn read_golden(name: &str) -> (Vec<u8>, [u8; 32]) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.hex"));
    let text = fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    let payload = hex::decode(lines.next().unwrap().trim()).unwrap();
    let mut digest = [0u8; 32];
    hex::decode_to_slice(lines.next().unwrap().trim(), &mut digest).unwrap();
    assert!(lines.next().is_none(), "{name}: two lines");
    (payload, digest)
}

/// The recipe: `blake3(domain ‖ u64le(len) ‖ payload)`.
fn recipe(domain: &[u8], payload: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    hasher.update(&swarmops_core::bytes::to_u64(payload.len()).to_le_bytes());
    hasher.update(payload);
    *hasher.finalize().as_bytes()
}

/// The id whose 32 bytes are all `n`.
fn id(n: u8) -> [u8; 32] {
    [n; 32]
}

const README: (&str, LeafKind, [u8; 32]) = ("README.md", LeafKind::File, [0x21; 32]);
const RUN: (&str, LeafKind, [u8; 32]) = ("run.sh", LeafKind::Exec, [0x22; 32]);
const LINK: (&str, LeafKind, [u8; 32]) = ("link", LeafKind::Symlink, [0x23; 32]);

/// The three entries of the `entries` golden, one of each kind, in path order.
const THREE: [(&str, LeafKind, [u8; 32]); 3] = [
    README,
    ("bin/run.sh", LeafKind::Exec, [0x22; 32]),
    ("docs/link", LeafKind::Symlink, [0x23; 32]),
];

/// The digest of `inputs`, or the test fails.
#[track_caller]
fn digest(inputs: &CheckInputs<'_>) -> [u8; 32] {
    input_digest_v1(inputs).unwrap()
}

/// The six input vectors: what each digests, payload and digest.
#[test]
fn input_digest_goldens_hold() {
    let vectors: [(&str, CheckInputs<'_>); 6] = [
        ("whole", CheckInputs::Whole { tree: id(0x11) }),
        ("empty", CheckInputs::Entries(&[])),
        ("file", CheckInputs::Entries(&[README])),
        ("exec", CheckInputs::Entries(&[RUN])),
        ("symlink", CheckInputs::Entries(&[LINK])),
        ("entries", CheckInputs::Entries(&THREE)),
    ];
    for (name, inputs) in vectors {
        let name = format!("check_inputs_v1_{name}");
        let (payload, want) = read_golden(&name);
        assert_eq!(
            recipe(INPUT_DIGEST_DOMAIN, &payload),
            want,
            "{name}: payload"
        );
        assert_eq!(digest(&inputs), want, "{name}: digest");
    }
}

/// The digest of an input golden, the `inputs` of the keys built on it.
fn inputs_of(name: &str) -> [u8; 32] {
    read_golden(&format!("check_inputs_v1_{name}")).1
}

/// The key of `k`, or the test fails.
#[track_caller]
fn key(k: &CheckKeyV1<'_>) -> [u8; 32] {
    check_key_v1(k).unwrap()
}

/// The five key vectors: what each digests, payload and digest; the chain's keys are each
/// inside the payload of the one that needs it.
#[test]
fn check_key_goldens_hold() {
    let check = |name: &str, k: &CheckKeyV1<'_>| {
        let name = format!("check_key_v1_{name}");
        let (payload, want) = read_golden(&name);
        assert_eq!(recipe(CHECK_KEY_DOMAIN, &payload), want, "{name}: payload");
        assert_eq!(key(k), want, "{name}: digest");
        want
    };

    let build = check(
        "min",
        &CheckKeyV1::new("build", Some(id(0x31)), inputs_of("whole")),
    );

    let mut one_need = CheckKeyV1::new("test", Some(id(0x32)), inputs_of("entries"));
    let needs = [("build", build)];
    one_need.needs = Some(&needs);
    check("one_need", &one_need);

    // A needs B needs C.
    let c = key(&CheckKeyV1::new("c", Some(id(0x33)), inputs_of("whole")));
    let mut b = CheckKeyV1::new("b", Some(id(0x34)), inputs_of("file"));
    let c_needed = [("c", c)];
    b.needs = Some(&c_needed);
    let b = key(&b);
    let mut a = CheckKeyV1::new("a", Some(id(0x35)), inputs_of("entries"));
    let b_needed = [("b", b)];
    a.needs = Some(&b_needed);
    check("chain", &a);
    let (payload, _) = read_golden("check_key_v1_chain");
    let holds = |key: &[u8; 32]| payload.windows(32).any(|w| w == key);
    assert!(
        holds(&b) && !holds(&c),
        "A's payload holds B's key, not C's"
    );

    check(
        "outside",
        &CheckKeyV1::new("build", None, inputs_of("whole")),
    );

    let lint = key(&CheckKeyV1::new("lint", Some(id(0x36)), inputs_of("exec")));
    let mut full = CheckKeyV1::new("test", Some(id(0x32)), inputs_of("entries"));
    let needs = [("build", build), ("lint", lint)];
    let variants = [("arch", "x86_64"), ("os", "linux")];
    let image = format!("registry.example/ci@sha256:{}", "ab".repeat(32));
    let variables = [("CI", "1"), ("LANG", "C")];
    let labels = ["fast", "slow"];
    full.needs = Some(&needs);
    full.variants = Some(&variants);
    full.image = Some(&image);
    full.variables = Some(&variables);
    full.labels = Some(&labels);
    full.env_stamp = Some("linux-x86_64-2026");
    check("full", &full);
}

/// A key with tags 5 to 9 left out is the hash of a payload of tags 1 to 3 written by hand.
#[test]
fn absent_optional_fields_are_left_out() {
    let le = |n: u64| n.to_le_bytes().to_vec();
    let inputs = digest(&CheckInputs::Whole { tree: id(7) });
    let mut payload = Vec::new();
    payload.extend([vec![1], le(3), b"abc".to_vec()].concat());
    payload.extend([vec![2], le(32), id(9).to_vec()].concat());
    payload.extend([vec![3], le(32), inputs.to_vec()].concat());
    let k = CheckKeyV1::new("abc", Some(id(9)), inputs);
    assert!(k.needs.is_none() && k.variants.is_none() && k.image.is_none());
    assert!(k.variables.is_none() && k.labels.is_none() && k.env_stamp.is_none());
    assert_eq!(key(&k), recipe(CHECK_KEY_DOMAIN, &payload));
}

/// Something given and empty is refused: an absent field is left out, never written empty.
#[test]
fn empty_optional_fields_are_refused() {
    let base = || CheckKeyV1::new("a", Some(id(1)), id(2));

    let mut k = base();
    k.needs = Some(&[]);
    assert_eq!(check_key_v1(&k), Err(KeyError::Empty("needs")));
    let mut k = base();
    k.variants = Some(&[]);
    assert_eq!(check_key_v1(&k), Err(KeyError::Empty("variant values")));
    let mut k = base();
    k.variables = Some(&[]);
    assert_eq!(check_key_v1(&k), Err(KeyError::Empty("variables")));
    let mut k = base();
    k.labels = Some(&[]);
    assert_eq!(check_key_v1(&k), Err(KeyError::Empty("labels")));
    let mut k = base();
    k.image = Some("");
    assert_eq!(check_key_v1(&k), Err(KeyError::Empty("image digest")));

    // A stamp is 1 to 128 bytes.
    let mut k = base();
    k.env_stamp = Some("");
    assert_eq!(check_key_v1(&k), Err(KeyError::Empty("environment stamp")));
    let long = "x".repeat(129);
    k.env_stamp = Some(&long);
    assert_eq!(check_key_v1(&k), Err(KeyError::StampTooLong(129)));
    let most = "x".repeat(128);
    k.env_stamp = Some(&most);
    assert!(check_key_v1(&k).is_ok());
    k.env_stamp = Some("x");
    assert!(check_key_v1(&k).is_ok());
}

/// Needs, pairs and labels must be sorted bytewise by name and unique.
#[test]
fn lists_must_be_sorted_and_unique() {
    let base = || CheckKeyV1::new("a", Some(id(1)), id(2));

    let unsorted = [("b", id(1)), ("a", id(2))];
    let twice = [("a", id(1)), ("a", id(2))];
    for needs in [&unsorted[..], &twice[..]] {
        let mut k = base();
        k.needs = Some(needs);
        assert_eq!(check_key_v1(&k), Err(KeyError::Unsorted("needs")));
    }
    let sorted = [("A", id(1)), ("a", id(2))];
    let mut k = base();
    k.needs = Some(&sorted);
    assert!(check_key_v1(&k).is_ok(), "bytewise: A before a");

    let unsorted = [("os", "x"), ("arch", "y")];
    let twice = [("os", "x"), ("os", "y")];
    for pairs in [&unsorted[..], &twice[..]] {
        let mut k = base();
        k.variants = Some(pairs);
        assert_eq!(check_key_v1(&k), Err(KeyError::Unsorted("variant values")));
        let mut k = base();
        k.variables = Some(pairs);
        assert_eq!(check_key_v1(&k), Err(KeyError::Unsorted("variables")));
    }

    for labels in [&["b", "a"][..], &["a", "a"][..]] {
        let mut k = base();
        k.labels = Some(labels);
        assert_eq!(check_key_v1(&k), Err(KeyError::Unsorted("labels")));
    }
}

/// Entries come in bytewise path order, no path twice: `a-b` before `a/c`, as bytes.
#[test]
fn entries_must_be_sorted_and_unique() {
    let a = ("a-b", LeafKind::File, id(1));
    let b = ("a/c", LeafKind::File, id(2));
    assert!(input_digest_v1(&CheckInputs::Entries(&[a, b])).is_ok());
    for entries in [[b, a], [a, a]] {
        assert_eq!(
            input_digest_v1(&CheckInputs::Entries(&entries)),
            Err(KeyError::Unsorted("entries"))
        );
    }
    // The same path with another kind or id is still a path twice.
    let twice = [("p", LeafKind::File, id(1)), ("p", LeafKind::Exec, id(1))];
    assert_eq!(
        input_digest_v1(&CheckInputs::Entries(&twice)),
        Err(KeyError::Unsorted("entries"))
    );
}

#[test]
fn too_many_entries_is_refused() {
    let names: Vec<String> = (0..=MAX_KEY_INPUT_ENTRIES)
        .map(|n| format!("{n:06}"))
        .collect();
    let entries: Vec<(&str, LeafKind, [u8; 32])> = names
        .iter()
        .map(|name| (name.as_str(), LeafKind::File, id(1)))
        .collect();
    assert_eq!(entries.len(), 100_001);
    assert_eq!(
        input_digest_v1(&CheckInputs::Entries(&entries)),
        Err(KeyError::TooManyEntries(100_001))
    );
    assert!(input_digest_v1(&CheckInputs::Entries(&entries[..100_000])).is_ok());
}

/// A check file's key always has tag 2, even of all-zero bytes; an outside result's has none.
#[test]
fn outside_key_differs_from_every_check_file_key() {
    let inputs = digest(&CheckInputs::Whole { tree: id(5) });
    let outside = key(&CheckKeyV1::new("build", None, inputs));
    let zero = key(&CheckKeyV1::new("build", Some([0; 32]), inputs));
    let some = key(&CheckKeyV1::new("build", Some(id(0x31)), inputs));
    assert_ne!(outside, zero);
    assert_ne!(outside, some);
    assert_ne!(zero, some);
}

#[test]
fn domains_differ_from_every_existing_domain() {
    let existing: [&[u8]; 11] = [
        b"swarmops:blob:v1\0",
        b"swarmops:tree:v1\0",
        b"swarmops:changeset:v1\0",
        b"swarmops:entity:v1\0",
        b"swarmops:refname:v1\0",
        b"swarmops:derived:v1\0",
        b"swarmops:check-definition:v0\0",
        b"swarmops:check-dir:v0\0",
        b"swarmops:serve-pack:v2\0",
        b"swarmops:serve-land:v1\0",
        b"swarmops:sync-land:v1\0",
    ];
    assert_eq!(INPUT_DIGEST_DOMAIN, b"swarmops:check-inputs:v1\0");
    assert_eq!(CHECK_KEY_DOMAIN, b"swarmops:check-key:v1\0");
    for domain in [INPUT_DIGEST_DOMAIN, CHECK_KEY_DOMAIN] {
        assert!(!existing.contains(&domain));
    }
    assert_ne!(INPUT_DIGEST_DOMAIN, CHECK_KEY_DOMAIN);
}

#[test]
fn max_key_input_entries_is_pinned() {
    assert_eq!(MAX_KEY_INPUT_ENTRIES, 100_000);
}

/// A symlink input keys its blob, the link's text: the entry's id, whatever it points at, is
/// all that goes in, and its kind is a byte of its own.
#[test]
fn a_symlink_is_keyed_by_its_blob_and_its_kind() {
    let file = digest(&CheckInputs::Entries(&[("l", LeafKind::File, id(1))]));
    let link = digest(&CheckInputs::Entries(&[("l", LeafKind::Symlink, id(1))]));
    let other = digest(&CheckInputs::Entries(&[("l", LeafKind::Symlink, id(2))]));
    assert!(file != link && link != other);
}
