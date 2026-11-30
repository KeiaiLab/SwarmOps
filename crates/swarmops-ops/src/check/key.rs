//! The keys of a tree's checks (M32-1): what [`swarmops_core::check_key_v1`] hashes, read from a
//! store.
//!
//! ```text
//!   check ─ inputs ─ resolve ─▶ Whole | Entries ─ input digest v1 ─┐
//!   check ─ definition_digest ─────────────────────────────────────┼─▶ check key v1
//!   each need ─ its own key, first ─ (name, key) ──────────────────┘
//! ```
//!
//! A check's key holds the keys of the checks it needs, so a change under what a need reads
//! changes the key of everything that needs it. Each check is keyed once per call, its inputs
//! resolved once; nothing is kept across calls. Inputs that match more entries than the recipe
//! lists ([`MAX_KEY_INPUT_ENTRIES`]) are keyed as the whole tree.

#![allow(
    dead_code,
    reason = "`check record` and `check status` (M32-2, M32-4) call it"
)]

use std::collections::BTreeMap;

use swarmops_api::{EntryKindOut, ErrorCode, OpError, ResolveRevReq, ShowReq, StoreOps};
use swarmops_core::{
    CheckInputs, CheckKeyV1, LeafKind, MAX_KEY_INPUT_ENTRIES, ObjectId, check_key_v1,
    input_digest_v1,
};

use super::inputs::{Resolved, StoreTree, Tree, parse, resolve};
use super::{CHECK_FILE, Check, Reason, Refusal};
use crate::error;

/// One check's key, and the input digest it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Keyed {
    /// The check key, version 1.
    pub(crate) key: [u8; 32],
    /// The input digest, version 1, that went into it.
    pub(crate) inputs: [u8; 32],
}

/// The keys of the `wanted` checks of `checks`, and of every check they need, in the tree of
/// the revision `rev`, by name.
///
/// `checks` are the checks of the tree's file, as `check list` reads them. A need that names no
/// check of the file is `E_CHECK_FILE` (`details.reason` `need`, `details.check`,
/// `details.need`, as `check run` reports it), and no key is given for it or for anything that
/// needs it. A wanted name that is no check of the file is `E_INTERNAL`: the caller took it from
/// the file.
pub(crate) fn keys_of(
    store: &dyn StoreOps,
    rev: &str,
    checks: &[Check],
    wanted: &[&str],
) -> Result<BTreeMap<String, Keyed>, OpError> {
    // 1. The changeset, once, and its root tree.
    let id = store.resolve_rev(ResolveRevReq::new(rev))?.id;
    let mut show = ShowReq::new(id.as_str());
    show.max_changes = 1;
    let root = store.show(show)?.root;
    let root = ObjectId::from_hex(&root)
        .map_err(|e| error::error(ErrorCode::Internal, format!("the tree id {root:?}: {e}")))?;

    // 2. Each check, its needs first.
    keys_in(&StoreTree::new(store, id), root.0, checks, wanted)
}

/// [`keys_of`] over `tree`, whose root is `root`.
pub(super) fn keys_in(
    tree: &dyn Tree,
    root: [u8; 32],
    checks: &[Check],
    wanted: &[&str],
) -> Result<BTreeMap<String, Keyed>, OpError> {
    let mut keyer = Keyer {
        tree,
        root,
        checks,
        keyed: BTreeMap::new(),
    };
    for name in wanted {
        keyer.key(name, None)?;
    }
    Ok(keyer.keyed)
}

/// The keys made so far in one call, which are also its memory of each check's resolved inputs.
struct Keyer<'a> {
    /// The tree the inputs are resolved in.
    tree: &'a dyn Tree,
    /// Its root's id.
    root: [u8; 32],
    /// The checks of the file.
    checks: &'a [Check],
    /// The checks keyed.
    keyed: BTreeMap<String, Keyed>,
}

impl<'a> Keyer<'a> {
    /// The key of the check `name`, made once. `from` is the check that needs it, when one does.
    /// A chain of needs never leads back (the file's reader refuses a cycle), so the recursion
    /// ends.
    fn key(&mut self, name: &str, from: Option<&'a Check>) -> Result<[u8; 32], OpError> {
        if let Some(done) = self.keyed.get(name) {
            return Ok(done.key);
        }
        let checks = self.checks;
        let Some(check) = checks.iter().find(|check| check.name == name) else {
            return Err(match from {
                Some(from) => need_refused(from, name),
                None => error::error(
                    ErrorCode::Internal,
                    format!("no check {name:?} in the check file"),
                ),
            });
        };

        // 1. The needs' keys, each its own first.
        let mut needs = Vec::with_capacity(check.needs.len());
        for need in &check.needs {
            needs.push((need.as_str(), self.key(need, Some(check))?));
        }

        // 2. What it reads, and the definition's digest.
        let inputs = self.inputs_of(check)?;
        let definition = ObjectId::from_hex(&check.definition_digest())
            .map_err(|e| error::error(ErrorCode::Internal, format!("a definition digest: {e}")))?
            .0;

        // 3. The key.
        let mut k = CheckKeyV1::new(&check.name, Some(definition), inputs);
        if !needs.is_empty() {
            k.needs = Some(&needs);
        }
        let key = check_key_v1(&k).map_err(key_error)?;
        self.keyed.insert(check.name.clone(), Keyed { key, inputs });
        Ok(key)
    }

    /// The input digest of `check`, its inputs resolved in the tree.
    fn inputs_of(&self, check: &Check) -> Result<[u8; 32], OpError> {
        let patterns = parse(&check.inputs).map_err(|(at, what)| {
            error::error(
                ErrorCode::Internal,
                format!("check.{}.inputs[{at}] {what}", check.name),
            )
        })?;
        let whole = CheckInputs::Whole { tree: self.root };
        let Resolved::Entries {
            entries: resolved,
            truncated: false,
        } = resolve(self.tree, &patterns, MAX_KEY_INPUT_ENTRIES)?
        else {
            // No input, or more than the recipe lists: the whole tree.
            return input_digest_v1(&whole).map_err(key_error);
        };
        let mut listed = Vec::with_capacity(resolved.len());
        for entry in &resolved {
            let kind = match entry.kind {
                EntryKindOut::File => LeafKind::File,
                EntryKindOut::Exec => LeafKind::Exec,
                EntryKindOut::Symlink => LeafKind::Symlink,
                _ => {
                    return Err(unlisted(
                        &entry.path,
                        "is not a file, an executable or a link",
                    ));
                }
            };
            let Some(id) = &entry.id else {
                return Err(unlisted(&entry.path, "has no id"));
            };
            let id = ObjectId::from_hex(id).map_err(|e| unlisted(&entry.path, &e.to_string()))?;
            listed.push((entry.path.as_str(), kind, id.0));
        }
        input_digest_v1(&CheckInputs::Entries(&listed)).map_err(key_error)
    }
}

/// `E_INTERNAL`: an entry the walk listed that no key can take.
fn unlisted(path: &str, what: &str) -> OpError {
    error::error(ErrorCode::Internal, format!("input entry {path:?} {what}"))
}

/// `E_INTERNAL`: what the recipe refuses, which the walk and the file's reader never give it.
fn key_error(e: swarmops_core::KeyError) -> OpError {
    error::error(ErrorCode::Internal, format!("a check key: {e}"))
}

/// `E_CHECK_FILE`, `reason` `need`: `check` names `need`, which the file does not define.
fn need_refused(check: &Check, need: &str) -> OpError {
    let key = format!("check.{}.needs", check.name);
    let what = format!("has {key} {need:?}, which is no check of the file");
    let mut refusal = Refusal::new(CHECK_FILE, Reason::Need, what).key(key);
    if let Some(line) = check.line {
        refusal = refusal.at(line);
    }
    let mut error = refusal.into_error(false);
    error
        .details
        .insert("check".to_owned(), check.name.as_str().into());
    error.details.insert("need".to_owned(), need.into());
    error
}
