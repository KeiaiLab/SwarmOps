# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Tests scripts/rattle-dist.py, offline and on any host.

    python3 -I scripts/test-rattle-dist.py

Each case packs fake programs, minimal ELF files that name the libraries the Rattle build's
programs name (scripts/test-packages.py makes them), with a stand-in for Rattle's folder, over
this tree's own rattle/build.sh and documents, and reads the archive back: its layout as the
release workflow's archives have it, the page of its THIRD-PARTY-LICENSES that says what the
Rattle build needs and holds, the committed file after it, and the .deb scripts/packages.py makes
of it. The programs are never run. The refusals check that nothing is written. Prints a summary;
exit 1 on a failure.
"""

import gzip
import hashlib
import importlib.util
import io
import re
import subprocess
import sys
import tarfile
import tempfile
from collections.abc import Callable
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "scripts" / "rattle-dist.py"
MTIME = 1_760_000_000
TARGET = "x86_64-unknown-linux-gnu"
RATTLE_LICENSE = "The license of the stand-in for Rattle\n"
RATTLE_NOTICE = "The notice of the stand-in for Rattle\n"
# What the Rattle build's programs name: zstd's library and the C library, glibc 2.34 at most.
NEEDED = ["libzstd.so.1", "libc.so.6"]


def load(name: str):
    """A script beside this one, as a module: its file name is no module name. No bytecode is
    written beside it."""
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), ROOT / "scripts" / name)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


fakes = load("test-packages.py")


def version() -> str:
    """The workspace's version, read here apart from the script."""
    manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    return re.search(r'^\[workspace\.package\]\n(?:[^\[]*\n)?version = "([^"]+)"', manifest,
                     re.M)[1]


NAME = f"swarmops-{version()}-{TARGET}"


def program(name: str, needed: list[str] = NEEDED, machine: int = 62) -> bytes:
    """The fake program `name`: its libraries, glibc's version needs, and its name in the data."""
    return fakes.elf(machine, needed, [("libc.so.6", fakes.GLIBC_NEEDS)]) + name.encode()


def tree(scratch: Path, programs: dict[str, bytes] | None = None) -> tuple[Path, Path]:
    """A programs folder and a stand-in for Rattle's folder under `scratch`."""
    folder, rattle = scratch / "programs", scratch / "rattle"
    folder.mkdir()
    rattle.mkdir()
    for name, data in (programs or {n: program(n) for n in ("so", "swarmops")}).items():
        (folder / name).write_bytes(data)
    (rattle / "LICENSE").write_text(RATTLE_LICENSE)
    (rattle / "NOTICE").write_text(RATTLE_NOTICE)
    return folder, rattle


def run(folder: Path, out: Path, rattle: Path, *more: str) -> subprocess.CompletedProcess:
    """Runs the script, dated at MTIME, without running the programs."""
    return subprocess.run(
        [sys.executable, "-I", str(SCRIPT), str(folder), str(out), "--rattle", str(rattle),
         "--mtime", str(MTIME), "--no-run", *more],
        capture_output=True, text=True, check=False,
    )


def packed(scratch: Path) -> tuple[Path, bytes]:
    """The archive the script writes of the fake programs: its path and bytes."""
    folder, rattle = tree(scratch)
    out = scratch / "dist"
    done = run(folder, out, rattle)
    assert done.returncode == 0, done.stderr
    names = sorted(p.name for p in out.iterdir())
    assert names == [f"{NAME}.tar.gz", f"{NAME}.tar.gz.sha256"], names
    return out / f"{NAME}.tar.gz", (out / f"{NAME}.tar.gz").read_bytes()


def members(archive: bytes) -> list[tuple[tarfile.TarInfo, bytes | None]]:
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        return [(m, tar.extractfile(m).read() if m.isfile() else None) for m in tar]


def layout(scratch: Path) -> None:
    """The release workflow's layout: seven entries in byte order, root's, dated alike."""
    path, archive = packed(scratch)
    read = members(archive)
    files = ("CHANGELOG.md", "LICENSE", "README.md", "THIRD-PARTY-LICENSES", "so", "swarmops")
    assert [m.name for m, _ in read] == [NAME] + [f"{NAME}/{f}" for f in files], read
    for member, data in read:
        assert (member.uid, member.gid, member.uname, member.gname) == (0, 0, "", ""), member
        assert member.mtime == MTIME, member
        executable = member.isdir() or member.name.endswith(("/so", "/swarmops"))
        assert member.mode == (0o755 if executable else 0o644), member
        assert member.isdir() == (data is None), member
    by_name = {m.name.removeprefix(f"{NAME}/"): data for m, data in read}
    for name in ("so", "swarmops"):
        assert by_name[name] == program(name), name
    for name in ("CHANGELOG.md", "LICENSE", "README.md"):
        assert by_name[name] == (ROOT / name).read_bytes(), name

    # The gzip header: no name, no time (RFC 1952: FLG at 3, MTIME at 4..8).
    assert archive[3] == 0 and archive[4:8] == bytes(4), archive[:10]
    assert gzip.decompress(archive)[:len(NAME)] == NAME.encode()
    digest = hashlib.sha256(archive).hexdigest()
    assert path.with_name(path.name + ".sha256").read_text() == f"{digest}  {NAME}.tar.gz\n"


def notices(scratch: Path) -> None:
    """THIRD-PARTY-LICENSES: what the programs need and hold, then the committed file, whole."""
    _, archive = packed(scratch)
    text = dict((m.name, d) for m, d in members(archive))[f"{NAME}/THIRD-PARTY-LICENSES"].decode()
    committed = (ROOT / "THIRD-PARTY-LICENSES").read_text(encoding="utf-8")
    assert text.endswith(committed), "the committed file is not at the end, whole"
    page = text[: -len(committed)]
    assert page.startswith(f"The Rattle build of SwarmOps {version()} for {TARGET}\n"), page[:80]

    # 1. What they need to run: each library named, and the newest glibc that is not weak.
    assert "glibc at 2.34 or newer" in page, page[:1500]
    for library, package in (("libc.so.6", "libc6"), ("libzstd.so.1", "libzstd1")):
        assert f"    {library}  ({package} on Debian and Ubuntu)\n" in page, library

    # 2. Rattle's license and notice, first, and its line in the crates' format.
    assert "rattle library: Apache-2.0; used under Apache-2.0 [R1], [R2]\n" in page
    first, second = page.index("[R1] Rattle's library (LICENSE)"), page.index("[R2] ")
    assert RATTLE_LICENSE in page[first:second] and RATTLE_NOTICE in page[second:], page[first:]

    # 3. The notices of code this tree holds as a port and the programs hold: sha1dc's license
    # (swarmops-git) and imara-diff's (the stand-in), each whole.
    for file in ("crates/swarmops-git/sha1dc-LICENSE-MIT", "crates/swarmops-git/NOTICE.md",
                 "rattle/shims/imara-diff/LICENSE", "rattle/expand/NOTICE.md"):
        body = "\n".join(line.rstrip() for line in (ROOT / file).read_text().strip().split("\n"))
        assert f"({file})" in page and body in page, f"{file} is not in the page"
    # A stand-in the programs do not hold, the tests' alone, brings nothing.
    assert "rattle/shims/diffy" not in page

    # 4. The crates compiled from their own sources are named as the committed file names them.
    named = re.search(r"the programs hold these (\d+), compiled.*?rattle/patches: (.*?)\.\n\n",
                      page, re.S)
    crates = " ".join(named[2].split()).split(", ")
    assert crates and len(crates) == int(named[1]), crates
    for crate in crates:
        assert re.search(rf"^{re.escape(crate)}[ :]", committed, re.M), crate

    # 5. Each crate a stand-in is said to replace is one the committed file lists, by its name
    # there; a stand-in for a crate of the workspace is named apart, as SwarmOps' own.
    named = re.search(r"For these (\d+) they hold a stand-in.*?is from: (.*?)\. The other", page,
                      re.S)
    shims = " ".join(named[2].split()).split(", ")
    assert shims and len(shims) == int(named[1]), shims
    for crate in shims:
        assert re.search(rf"^{re.escape(crate)} \d", committed, re.M), crate
    own = re.search(r"crates of SwarmOps' own, which the list does not name: (.*?)\. ",
                    " ".join(page.split()) + " ")
    for crate in own[1].split(", ") if own else []:
        assert (ROOT / "crates" / crate).is_dir(), crate
        assert not re.search(rf"^{re.escape(crate)} \d", committed, re.M), crate


def deterministic(scratch: Path) -> None:
    """The same programs, tree and date give the same bytes; another date, others."""
    (scratch / "a").mkdir()
    (scratch / "b").mkdir()
    _, first = packed(scratch / "a")
    _, second = packed(scratch / "b")
    assert first == second
    folder, rattle = tree(scratch)
    done = run(folder, scratch / "c", rattle, "--mtime", str(MTIME + 1))
    assert done.returncode == 0, done.stderr
    assert (scratch / "c" / f"{NAME}.tar.gz").read_bytes() != first


def packages_read_it(scratch: Path) -> None:
    """scripts/packages.py makes the .deb of the archive, which depends on zstd's library too."""
    path, _ = packed(scratch)
    deb, _ = fakes.built(path, scratch / "packages")
    control, data = fakes.deb_parts(deb)
    fields = fakes.deb_fields(control)
    assert fields["Depends"] == "libc6 (>= 2.34), libzstd1", fields
    assert data["/usr/bin/so"][1] == program("so")


# The refusals: (label, the programs or None for the usual ones, a change to the stand-in for
# Rattle's folder or None, a line of the error).
REFUSALS = (
    ("a library no package has",
     {"so": program("so", ["libc.so.6", "libssl.so.3"]), "swarmops": program("swarmops")}, None,
     "libssl.so.3, which scripts/packages.py maps to no package"),
    ("a program missing", {"swarmops": program("swarmops")}, None, "is no file"),
    ("the other machine's program",
     {"so": program("so", machine=183), "swarmops": program("swarmops")}, None,
     "for ELF machine 183"),
    ("a static program",
     {"so": fakes.elf(62, [], [], dynamic=False), "swarmops": program("swarmops")}, None,
     "has no dynamic section"),
    ("not an ELF file", {"so": b"#!/bin/sh\n", "swarmops": program("swarmops")}, None,
     "is not a 64-bit little-endian ELF file"),
    ("Rattle's folder without its notice", None, lambda rattle: (rattle / "NOTICE").unlink(),
     "has no NOTICE"),
)


def refusals(scratch: Path) -> None:
    """Each refusal exits 1 with its `::error::` line and writes nothing."""
    for i, (label, programs, change, message) in enumerate(REFUSALS):
        case = scratch / str(i)
        case.mkdir()
        folder, rattle = tree(case, programs)
        if change:
            change(rattle)
        out = case / "dist"
        done = run(folder, out, rattle)
        assert done.returncode == 1, f"{label}: exited {done.returncode}: {done.stderr}"
        assert "::error::" in done.stderr and message in done.stderr, f"{label}: {done.stderr}"
        assert not out.exists(), f"{label}: wrote {list(out.iterdir())}"


CASES: tuple[tuple[str, Callable[[Path], None]], ...] = (
    ("the archive's layout", layout),
    ("the Rattle build's notices", notices),
    ("byte for byte", deterministic),
    ("packages.py reads it", packages_read_it),
    (f"{len(REFUSALS)} refusals", refusals),
)


def main() -> int:
    failures = []
    for label, case in CASES:
        with tempfile.TemporaryDirectory(prefix="test-rattle-dist-") as scratch:
            try:
                case(Path(scratch))
            except Exception as error:  # a case's crash is its failure, not the run's
                failures.append(f"{label}: {type(error).__name__}: {error}")

    print(f"test-rattle-dist: {len(CASES) - len(failures)} of {len(CASES)} cases passed")
    for failure in failures:
        print(f"test-rattle-dist: FAILED {failure}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
