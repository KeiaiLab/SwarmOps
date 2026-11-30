//! A Check fact's body (M7-C1), frozen: whatever the bytes, of whatever type, the store takes the
//! fact or refuses it without a panic, and a fact it takes decodes as a check record without a
//! panic, that record encoding again to the same fact, byte for byte, with the same record id.
//!
//! ```text
//! byte 0 ─▶ type (0..=255: 7 and past refused)   the rest ─▶ the body
//! Fact::new(Check, type, …, body)
//!   accepted: decode_check(fact) reads; record.fact() is the fact; the record id its recipe's
//!   refused:  StoreError::BadCall
//! ```
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_repo::check::{CheckState, decode_check};
use swarmops_store::{Fact, FactKind, StoreError, check_record_id};

fuzz_target!(|data: &[u8]| {
    let Some((&ty, body)) = data.split_first() else {
        return;
    };
    let made = Fact::new(
        FactKind::Check,
        ty,
        [1; 32],
        [2; 32],
        1_700_000_000,
        "agent/fuzz".to_owned(),
        body.to_vec(),
    );
    let fact = match made {
        Ok(fact) => fact,
        Err(StoreError::BadCall(_)) => return,
        Err(other) => panic!("a body is taken or refused as a bad call: {other:?}"),
    };
    assert!(ty <= 6, "type {ty} taken");
    let record = decode_check(&fact).expect("a fact the store takes decodes");
    assert_eq!(record.state, CheckState::from_code(ty).expect("a state"));
    let again = record.fact().expect("a decoded record encodes");
    assert_eq!(again, fact);
    assert_eq!(again.body(), body);
    assert_eq!(
        record.record,
        check_record_id(&fact).expect("a Check fact's id")
    );
});
