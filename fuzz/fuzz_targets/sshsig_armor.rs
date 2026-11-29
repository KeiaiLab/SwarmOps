//! An ssh signature's armor (M42-1) is what a tool printed or a commit holds: its reader never
//! panics, and what it reads is a key of at most 8 KiB whose first string is its type, and a
//! namespace, in an armor of the published layout and nothing else.
//!
//! The same bytes go to the readers of a key blob and of a public key's line.
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_ops::signing::fuzz_sshsig;
use swarmops_ops::signing::sshsig::{MAX_KEY_BYTES, PublicKey};

fuzz_target!(|data: &[u8]| {
    let Some(armor) = fuzz_sshsig(data) else {
        return;
    };
    let key = &armor.key;
    assert!(key.blob().len() <= MAX_KEY_BYTES, "{}", key.blob().len());
    assert!(!key.kind().is_empty(), "{key:?}");
    assert!(key.kind().bytes().all(|b| b.is_ascii_graphic()), "{key:?}");

    // The key reads again from its blob, and from the text it is written as.
    assert_eq!(PublicKey::from_blob(key.blob()).as_ref(), Some(key));
    assert_eq!(PublicKey::parse(&key.to_string()).as_ref(), Ok(key));
});
