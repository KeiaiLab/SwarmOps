//! What a curl printed for a forge's request (M41-2) never panics the reader, and an answer it
//! takes holds at most `MAX_FORGE_ANSWER_BYTES` of body and a three-digit status:
//!
//! ```text
//! bytes ─▶ ForgeAnswer::of_printed ─▶ None, or (status 0..=999, body <= MAX) ─▶ json() never panics
//! ```
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_ops::forge::{ForgeAnswer, MAX_FORGE_ANSWER_BYTES};

fuzz_target!(|data: &[u8]| {
    let Some(answer) = ForgeAnswer::of_printed(data) else {
        return;
    };
    assert!(answer.body().len() <= MAX_FORGE_ANSWER_BYTES);
    assert!(answer.status() <= 999);
    assert_eq!(&data[..answer.body().len()], answer.body());
    let _ = answer.json();
});
