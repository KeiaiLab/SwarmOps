//! Reference name rules, as git's `check-ref-format` applies them.
//!
//! Two questions are answered: whether a byte string may be the full name of a reference (such as
//! `refs/heads/main` or `HEAD`), and whether it may be a partial name (such as `main`) that is
//! still to be looked up under the usual prefixes. Any byte string is accepted as input; nothing
//! here panics or allocates.

/// The suffix git reserves for its lock files, which no path component of a name may end with.
const LOCK_SUFFIX: &[u8] = b".lock";

/// Tells whether `name` may be the full name of a reference.
///
/// On top of the rules of [`is_partial_name`], a name without any slash has to consist of ASCII
/// capital letters and underscores only, as `HEAD` or `FETCH_HEAD` do.
pub fn is_full_name(name: &[u8]) -> bool {
    if !is_partial_name(name) {
        return false;
    }
    name.contains(&b'/')
        || name
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || *byte == b'_')
}

/// Tells whether `name` may be a partial reference name.
///
/// A name is refused when it is empty, is the lone `@`, starts or ends with a slash or a dot, has
/// a path component that starts with a dot or ends with `.lock`, or contains two slashes or two
/// dots in a row, `@{`, an ASCII control byte, a space, or one of ` ^ : [ ? ~ *`.
pub fn is_partial_name(name: &[u8]) -> bool {
    has_valid_shape(name) && name != b"@"
}

/// Applies the rules that full and partial names share.
fn has_valid_shape(name: &[u8]) -> bool {
    let (Some(&first), Some(&final_byte)) = (name.first(), name.last()) else {
        return false;
    };
    if first == b'/' || final_byte == b'/' {
        return false;
    }
    let final_position = name.len() - 1;
    let mut previous = 0u8;
    // The position of the latest slash seen, or zero while there was none.
    let mut component_end = 0usize;
    for (position, &byte) in name.iter().enumerate() {
        match byte {
            b'\\' | b'^' | b':' | b'[' | b'?' | b' ' | b'~' | b'*' | 0..=0x1f | 0x7f => {
                return false;
            }
            b'.' if previous == b'.' || previous == b'/' => return false,
            b'{' if previous == b'@' => return false,
            b'/' if previous == b'/' => return false,
            _ => {
                if byte == b'/' {
                    let component = name.get(component_end..position).unwrap_or(&[]);
                    component_end = position;
                    if component.ends_with(LOCK_SUFFIX) {
                        return false;
                    }
                }
                if position == final_position {
                    let tail = name.get(component_end.saturating_add(1)..).unwrap_or(&[]);
                    if tail.ends_with(LOCK_SUFFIX) {
                        return false;
                    }
                }
            }
        }
        previous = byte;
    }
    first != b'.' && final_byte != b'.'
}

#[cfg(test)]
mod tests {
    use super::{is_full_name, is_partial_name};

    #[test]
    fn full_names() {
        for name in [
            "HEAD",
            "FETCH_HEAD",
            "refs/heads/main",
            "refs/heads/@",
            "refs/tags/v1.0",
            "a/b",
            "refs/heads/a.lockx",
            "refs/heads/{",
            "refs/heads/\u{e9}",
        ] {
            assert!(is_full_name(name.as_bytes()), "{name:?} is a full name");
            assert!(
                is_partial_name(name.as_bytes()),
                "{name:?} is a partial name"
            );
        }
        for name in ["main", "Head", "HEAD1", "v1.0", "-", "A-B"] {
            assert!(!is_full_name(name.as_bytes()), "{name:?} is no full name");
            assert!(
                is_partial_name(name.as_bytes()),
                "{name:?} is a partial name"
            );
        }
    }

    #[test]
    fn refused_names() {
        let refused: [&[u8]; 28] = [
            b"",
            b"@",
            b"/",
            b"/a",
            b"a/",
            b"a//b",
            b"a..b",
            b".a",
            b"a/.b",
            b"a.",
            b"a.lock",
            b"a.lock/b",
            b"refs/heads/x.lock",
            b"a@{b",
            b"a b",
            b"a~b",
            b"a^b",
            b"a:b",
            b"a?b",
            b"a*b",
            b"a[b",
            b"a\\b",
            b"a\0b",
            b"a\x1fb",
            b"a\x7fb",
            b"refs/heads/.",
            b"refs/./x",
            b".lock",
        ];
        for name in refused {
            assert!(!is_full_name(name), "{name:?} is no full name");
            assert!(!is_partial_name(name), "{name:?} is no partial name");
        }
    }

    #[test]
    fn high_bytes_are_allowed() {
        assert!(is_partial_name(b"\xff"));
        assert!(!is_full_name(b"\xff"));
        assert!(is_full_name(b"refs/\xff\xfe"));
    }
}
