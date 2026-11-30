//! The required list (M32-15): which checks a land onto a target needs. `rules.toml` lies in the
//! store's root, beside `access.toml`, and is read as the access file is, through the store's
//! filesystem seam: at most 1 MiB, UTF-8, unknown keys refused, a refusal with its line and no
//! path.
//!
//! ```toml
//! version = 1
//!
//! [[target]]                       # zero or more; the first table whose ref matches decides, so a
//!                                  # ref pattern an earlier table has is refused
//! ref = ["main", "release/*"]      # 1 to 64 patterns, the access file's grammar; a first
//!                                  # segment `tags`, `remote`, `*` or `**` is refused
//! stage = "before-land"            # optional, default "before-land": one of the six stages
//! require = ["tests", "lint"]      # 1 to 64 names; each 1 to 128 bytes, no control character,
//!                                  # no space, no name twice
//! definition_change = "refuse"     # optional, "refuse" (default) | "allow"
//! ```
//!
//! No file: nothing is named, and every check of the stage is required. A file this build does
//! not read is `E_POLICY_DENIED` `rules_file_invalid`.

use std::collections::BTreeSet;

use serde::Deserialize;
use swarmops_api::{CheckStage, ErrorCode, OpError};
use toml::Spanned;

use super::{MAX_RULE_NAME_BYTES, MAX_RULE_REFS, MAX_RULE_REQUIRE, MAX_RULES_BYTES};
use crate::LocalOps;
use crate::error::{self, line_of};
use crate::pattern::Pattern;
use crate::serve::access::{Capped, read_present};
use crate::serve::refused;
use crate::signing::file::UNJUDGED;

/// The file's name in the store's root.
pub(crate) const RULES_TOML: &str = "rules.toml";

/// The `details.reason` of every refusal of the file.
const REASON: &str = "rules_file_invalid";

/// The only `version` of `rules.toml` this build reads.
const VERSION: i64 = 1;

/// What a land does with a check whose definition a change alters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum DefinitionChange {
    /// A land that changes a required check's definition is refused. The default.
    Refuse,
    /// It is not.
    Allow,
}

/// One `[[target]]`: the refs it names and the checks a land onto them needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetRule {
    /// The ref patterns.
    pub(crate) patterns: Vec<Pattern>,
    /// The stage whose results are required.
    pub(crate) stage: CheckStage,
    /// The names of the required checks, in file order.
    pub(crate) require: Vec<String>,
    /// What a change to a required check's definition does.
    #[allow(dead_code, reason = "the landing gate reads it; check status does not")]
    pub(crate) definition_change: DefinitionChange,
}

impl TargetRule {
    /// Whether the table names the ref `name`.
    fn names(&self, name: &str) -> bool {
        self.patterns.iter().any(|pattern| pattern.matches(name))
    }
}

/// A store's required lists, as `rules.toml` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rules {
    /// Every `[[target]]`, in file order.
    targets: Vec<TargetRule>,
}

impl Rules {
    /// The rules of the store `ops` serves, read now: measured through the store's filesystem
    /// seam, its bytes read on a handle of its own, at most one past the limit. Nothing at the
    /// path is `Ok(None)`; anything there that does not read as a regular file (a dangling
    /// symlink, a directory, a read error) is the store's I/O refusal (`E_IO`, or
    /// `E_STORE_CORRUPT` for a path that is no regular file; `details.store_file`); a file this build does not read is `E_POLICY_DENIED`
    /// `rules_file_invalid`, with its line and no path.
    pub(crate) fn load(ops: &LocalOps) -> Result<Option<Rules>, OpError> {
        // 1. The bytes, bounded before and while they are read. Only nothing at the path is no
        // rule: whatever is there and does not read is refused.
        let fs = ops.repo.store_fs();
        let path = fs.root().join(RULES_TOML);
        let Some(bytes) = read_present(&fs, &path, &CAPPED)? else {
            return Ok(None);
        };

        // 2. The rules they give.
        parse(&bytes).map(Some)
    }

    /// Each `[[target]]` as its number of ref patterns, its stage and its required names.
    #[cfg(feature = "fuzzing")]
    pub(crate) fn summary(&self) -> Vec<(usize, CheckStage, Vec<String>)> {
        (self.targets.iter())
            .map(|t| (t.patterns.len(), t.stage, t.require.clone()))
            .collect()
    }

    /// The first `[[target]]` that names the ref `name`, which decides.
    pub(crate) fn rule(&self, name: &str) -> Option<&TargetRule> {
        self.targets.iter().find(|target| target.names(name))
    }
}

/// `rules.toml` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileText {
    version: Spanned<i64>,
    #[serde(default)]
    target: Vec<TargetText>,
}

/// One `[[target]]` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetText {
    #[serde(rename = "ref")]
    refs: Spanned<Vec<Spanned<String>>>,
    stage: Option<Spanned<String>>,
    require: Spanned<Vec<Spanned<String>>>,
    definition_change: Option<Spanned<String>>,
}

/// What `rules.toml` is read as.
const CAPPED: Capped = Capped {
    name: RULES_TOML,
    limit: MAX_RULES_BYTES,
    too_large,
};

/// The rules `bytes` give, whatever their number: the size is [`Rules::load`]'s to bound.
pub(crate) fn parse(bytes: &[u8]) -> Result<Rules, OpError> {
    // 1. Text, then the shape and the version.
    let text = std::str::from_utf8(bytes)
        .map_err(|e| invalid(line_of(bytes, e.valid_up_to()), "is not UTF-8"))?;
    let file: FileText = toml::from_str(text).map_err(|e| {
        let at = e.span().map_or(0, |span| span.start);
        invalid(line_of(bytes, at), e.message())
    })?;
    if *file.version.get_ref() != VERSION {
        let line = line_of(bytes, file.version.span().start);
        let found = file.version.get_ref();
        return Err(invalid(
            line,
            &format!("has version {found}, not {VERSION}"),
        ));
    }

    // 2. Each target.
    let mut targets = Vec::with_capacity(file.target.len());
    for table in file.target {
        let target = target_of(bytes, &table, &targets)?;
        targets.push(target);
    }
    Ok(Rules { targets })
}

/// The target `table` gives, after the `earlier` ones: the first table whose pattern matches a ref
/// decides, so a pattern an earlier table already has could never apply, and is refused.
fn target_of(
    text: &[u8],
    table: &TargetText,
    earlier: &[TargetRule],
) -> Result<TargetRule, OpError> {
    // 1. The refs: 1 to 64, each a pattern.
    let refs_line = line_of(text, table.refs.span().start);
    let count = table.refs.get_ref().len();
    if count == 0 {
        return Err(invalid(refs_line, "has an empty ref"));
    }
    if count > MAX_RULE_REFS {
        let what = format!("has {count} refs, more than {MAX_RULE_REFS}");
        return Err(invalid(refs_line, &what));
    }
    let patterns = (table.refs.get_ref().iter())
        .map(|item| {
            let line = line_of(text, item.span().start);
            let pattern = Pattern::parse(item.get_ref())
                .ok_or_else(|| invalid(line, &format!("has a bad pattern {:?}", item.get_ref())))?;
            let first = pattern.segments().first().map(String::as_str);
            if first.is_some_and(|first| UNJUDGED.contains(&first)) {
                let what = format!(
                    "has a target ref {:?} that can name a tag or a tracking ref",
                    item.get_ref()
                );
                return Err(invalid(line, &what));
            }
            if earlier.iter().any(|rule| rule.patterns.contains(&pattern)) {
                let what = format!(
                    "has the ref {:?} of an earlier [[target]]: the first table that matches \
                     decides, so this one could never apply to it",
                    item.get_ref()
                );
                return Err(invalid(line, &what));
            }
            Ok(pattern)
        })
        .collect::<Result<Vec<_>, _>>()?;

    // 2. The stage.
    let stage = match &table.stage {
        None => CheckStage::BeforeLand,
        Some(word) => CheckStage::parse(word.get_ref()).ok_or_else(|| {
            let line = line_of(text, word.span().start);
            invalid(
                line,
                &format!("has stage {:?}, which is no stage", word.get_ref()),
            )
        })?,
    };

    // 3. The names: 1 to 64, each well formed, none twice.
    let require_line = line_of(text, table.require.span().start);
    let count = table.require.get_ref().len();
    if count == 0 {
        return Err(invalid(require_line, "has an empty require"));
    }
    if count > MAX_RULE_REQUIRE {
        let what = format!("has {count} required names, more than {MAX_RULE_REQUIRE}");
        return Err(invalid(require_line, &what));
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut require = Vec::with_capacity(count);
    for item in table.require.get_ref() {
        let line = line_of(text, item.span().start);
        let name = item.get_ref();
        if !is_rule_name(name) {
            let what = format!(
                "has a required name {name:?}: 1 to {MAX_RULE_NAME_BYTES} bytes, no control \
                 character, no format or bidirectional control character, no space"
            );
            return Err(invalid(line, &what));
        }
        if !seen.insert(name.as_str()) {
            return Err(invalid(
                line,
                &format!("has the required name {name:?} twice"),
            ));
        }
        require.push(name.clone());
    }

    // 4. What a change to a required definition does.
    let definition_change = match &table.definition_change {
        None => DefinitionChange::Refuse,
        Some(word) => match word.get_ref().as_str() {
            "refuse" => DefinitionChange::Refuse,
            "allow" => DefinitionChange::Allow,
            other => {
                let line = line_of(text, word.span().start);
                let what = format!("has definition_change {other:?}, not \"refuse\" or \"allow\"");
                return Err(invalid(line, &what));
            }
        },
    };
    Ok(TargetRule {
        patterns,
        stage,
        require,
        definition_change,
    })
}

/// Whether `name` may be required: 1 to [`MAX_RULE_NAME_BYTES`] bytes, no control character, no
/// space, no Unicode format or bidirectional control character (general category Cf).
///
/// The check file's own name grammar (`is_check_name`) is ASCII only, so it refuses these too, but
/// a required name may also be an outside one (`github/lint`, upper case), which that grammar does
/// not allow: this is the one validator for names the rules require.
fn is_rule_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_RULE_NAME_BYTES
        && !name
            .chars()
            .any(|c| c.is_control() || c == ' ' || is_format_char(c))
}

/// Whether `c` is in Unicode's general category Cf (format characters: the bidirectional
/// controls, zero-width characters, the byte order mark, the tag characters). The ranges are those
/// of the Unicode character database, as of Unicode 16.
fn is_format_char(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD
        | 0x0600..=0x0605
        | 0x061C
        | 0x06DD
        | 0x070F
        | 0x0890..=0x0891
        | 0x08E2
        | 0x180E
        | 0x200B..=0x200F
        | 0x202A..=0x202E
        | 0x2060..=0x2064
        | 0x2066..=0x206F
        | 0xFEFF
        | 0xFFF9..=0xFFFB
        | 0x110BD
        | 0x110CD
        | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A
        | 0xE0001
        | 0xE0020..=0xE007F
    )
}

/// `E_POLICY_DENIED` `rules_file_invalid`: `rules.toml` `what`, at `line`.
fn invalid(line: u64, what: &str) -> OpError {
    let message = error::one_line(format!("{RULES_TOML} {what} (line {line})"));
    let mut error = refused(ErrorCode::PolicyDenied, REASON, message).with_hint(format!(
        "the operator fixes {RULES_TOML} in the store's root: version = 1, then one [[target]] \
         per set of refs (ref, stage, require, definition_change)"
    ));
    error.details.insert("line".to_owned(), line.into());
    error
}

/// `E_POLICY_DENIED` `rules_file_invalid` for a file of `len` bytes, over the limit. It is not
/// read, so it names the limit instead of a line.
fn too_large(len: u64) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        REASON,
        format!("{RULES_TOML} is {len} bytes, more than {MAX_RULES_BYTES}"),
    )
    .with_hint(format!(
        "the operator shortens {RULES_TOML} in the store's root"
    ));
    error.details.insert("bytes".to_owned(), len.into());
    error
        .details
        .insert("limit".to_owned(), MAX_RULES_BYTES.into());
    error
}

#[cfg(test)]
mod tests;
