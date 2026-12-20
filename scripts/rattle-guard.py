#!/usr/bin/env python3
"""The Rattle guard: no new code that the Rattle build (rattle/) cannot take.

The Rattle build is the reference build of this repository (Cargo's makes the release binaries),
and it needs a toolchain that not every machine has. This check needs none: it counts, in every
Rust file of crates/ and rattle/, the forms Rattle refuses or cannot run, and fails when a file
holds more of one than rattle/guard-allowed.txt lets it. A use kept for Cargo's build alone, under
`#[cfg(panic = "unwind")]`, is one of those counted there; a new one is added to that file with
the change that makes it, so that a reviewer sees it.

  python3 -I scripts/rattle-guard.py            the check
  python3 -I scripts/rattle-guard.py --write    rewrite the allowed counts to the tree's
  python3 -I scripts/rattle-guard.py selftest   the check finds what it is for
"""

import os
import re
import sys

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
ALLOWED = os.path.join("rattle", "guard-allowed.txt")
SCANNED = ("crates", "rattle")

# Each form, by name, and the pattern that finds it on a line. What Rattle takes is left out:
# std::process::id, exit and ExitCode compile there; running a program goes through
# swarmops-process.
FORMS = {
    "map_or_default": re.compile(r"\.map_or_default\("),
    "box_leak": re.compile(r"\bBox::leak\("),
    "include_bytes": re.compile(r"\binclude_bytes!\("),
    "std_process": re.compile(
        r"\bstd::process::(?:Command|Stdio|Child\w*|Output|abort)\b"
        r"|\bstd::process::\{[^}]*\b(?:Command|Stdio|Child\w*|Output|abort)\b"
    ),
    "resume_unwind": re.compile(r"\bresume_unwind\("),
    "catch_unwind": re.compile(r"\bcatch_unwind\b"),
    "process_abort": re.compile(r"\bprocess::abort\(\)"),
}

INCLUDE = re.compile(r'\b(?:include_str|include)!\("([^"]+)"\)')


def crate_root(path):
    """The folder of the crate that holds `path`, by where it is: crates/NAME, rattle/shims/NAME,
    or rattle/NAME for the build's own (rattle/expand)."""
    parts = path.split(os.sep)
    if parts[:2] == ["rattle", "shims"]:
        return os.sep.join(parts[:3])
    return os.sep.join(parts[:2])


def counts_of(path, text):
    """The count of each form in `text`, the file at `path` (relative to the root)."""
    found = {}
    root = crate_root(path)
    for line in text.splitlines():
        code = line.split("//", 1)[0]
        for name, pattern in FORMS.items():
            n = len(pattern.findall(code))
            if n:
                found[name] = found.get(name, 0) + n
        for included in INCLUDE.findall(code):
            target = os.path.normpath(os.path.join(os.path.dirname(path), included))
            if os.path.relpath(target, root).startswith(".."):
                found["include_outside_crate"] = (
                    found.get("include_outside_crate", 0) + 1
                )
    return found


def tree():
    """Every Rust file scanned, relative to the root, with its counts, where it has any."""
    out = {}
    for top in SCANNED:
        for folder, dirs, files in os.walk(os.path.join(ROOT, top)):
            dirs[:] = sorted(d for d in dirs if d not in ("target", ".git"))
            for name in sorted(files):
                if not name.endswith(".rs"):
                    continue
                full = os.path.join(folder, name)
                path = os.path.relpath(full, ROOT)
                with open(full, encoding="utf-8") as f:
                    found = counts_of(path, f.read())
                if found:
                    out[path] = found
    return out


def read_allowed(text):
    """The allowed counts: lines `PATH FORM COUNT`, `#` comments and blank lines left out."""
    allowed = {}
    for line in text.splitlines():
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        path, form, count = line.split()
        allowed.setdefault(path, {})[form] = int(count)
    return allowed


def write_allowed(found):
    lines = [
        "# The uses of a form Rattle refuses that each file may hold (scripts/rattle-guard.py):",
        '# PATH FORM COUNT. Each is kept for Cargo\'s build alone, under `#[cfg(panic = "unwind")]`,',
        "# or is the shim or facade that stands in for the form.",
    ]
    for path in sorted(found):
        for form in sorted(found[path]):
            lines.append(f"{path} {form} {found[path][form]}")
    return "\n".join(lines) + "\n"


def excess(found, allowed):
    """Each file and form past what is allowed, as text."""
    out = []
    for path in sorted(found):
        for form, n in sorted(found[path].items()):
            limit = allowed.get(path, {}).get(form, 0)
            if n > limit:
                out.append(f"{path}: {n} {form}, {limit} allowed")
    return out


def selftest():
    allowed = read_allowed("crates/a/src/lib.rs catch_unwind 1\n")
    cases = [
        ("crates/a/src/lib.rs", "let x = y.map_or_default(f);\n", ["map_or_default"]),
        ("crates/a/src/lib.rs", "std::process::Command::new(p)\n", ["std_process"]),
        ("crates/a/src/lib.rs", "fn main() -> std::process::ExitCode {\n", []),
        ("crates/a/src/lib.rs", "use std::process::{Command};\n", ["std_process"]),
        ("crates/a/src/lib.rs", "let p = std::process::id();\n", []),
        ("crates/a/src/lib.rs", "// y.map_or_default(f)\n", []),
        ("crates/a/src/lib.rs", "std::panic::catch_unwind(f);\n", []),
        (
            "crates/a/src/lib.rs",
            "catch_unwind(f); catch_unwind(g);\n",
            ["catch_unwind"],
        ),
        (
            "crates/a/src/lib.rs",
            'include_str!("../../../x.md")\n',
            ["include_outside_crate"],
        ),
        ("crates/a/src/lib.rs", 'include_str!("../README.md")\n', []),
    ]
    failed = 0
    for path, text, want in cases:
        got = [
            line.split()[2].rstrip(",")
            for line in excess({path: counts_of(path, text)}, allowed)
        ]
        if got != want:
            print(f"rattle-guard selftest: {text.strip()!r} gave {got}, not {want}")
            failed += 1
    print(f"rattle-guard selftest: {len(cases) - failed} of {len(cases)} cases")
    return 1 if failed else 0


def main(args):
    if args == ["selftest"]:
        return selftest()
    found = tree()
    path = os.path.join(ROOT, ALLOWED)
    if args == ["--write"]:
        with open(path, "w", encoding="utf-8") as f:
            f.write(write_allowed(found))
        return 0
    if args:
        print(__doc__)
        return 2
    with open(path, encoding="utf-8") as f:
        allowed = read_allowed(f.read())
    over = excess(found, allowed)
    for line in over:
        print(
            f"rattle-guard: {line}: the Rattle build cannot take it (rattle/README.md)"
        )
    if over:
        print(f"rattle-guard: {len(over)} past {ALLOWED}")
    else:
        print(
            f"rattle-guard: {len(found)} files hold a form Rattle refuses, none past {ALLOWED}"
        )
    return 1 if over else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
