# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Packs the programs of the Rattle build as a release archive.

    python3 -I scripts/rattle-dist.py <programs> <out dir> --rattle <dir> [--mtime <seconds>]
                                      [--no-run]

<programs> is OUT/programs of `rattle/build.sh OUT`: `swarmops` and `so`, linked by Rattle for
x86-64 Linux. The script writes `swarmops-<version>-x86_64-unknown-linux-gnu.tar.gz` and its
`.sha256` into the out directory, in the layout of the release workflow's archives, so that
scripts/packages.py and the installer read it as they read those: the directory, both programs,
CHANGELOG.md, LICENSE, README.md and THIRD-PARTY-LICENSES; entries in byte order of their names,
owned by 0:0, dated alike, with fixed modes, and a gzip header without name or time. The same
programs, tree and date give the same bytes.

Two things differ from the archive that the release workflow builds with cargo, and the
archive's THIRD-PARTY-LICENSES says both before the committed file, which follows whole:

1. What the programs need to run. Rattle's link leaves zstd's library and the C library to the
   system (`foreign` in rattle/build.sh), where cargo's build compiles zstd in. The script reads
   each program's ELF dynamic section and writes the libraries it names and the newest glibc
   version it needs; a library scripts/packages.py knows no package for fails the run.
2. What the programs are made of. They hold Rattle's library instead of Rust's, the stand-ins
   of rattle/shims instead of some crates, and only the crates that `crates` of rattle/build.sh
   compiles from their own sources. The script reads that table, and adds the license and
   notice files of Rattle (--rattle, the folder build.sh takes as RATTLE), of each stand-in and
   crate of the workspace the programs hold, and of rattle/expand, whose output they hold.

The entries' date is --mtime, else SOURCE_DATE_EPOCH, else the date of the checkout's commit, as
the release workflow dates them. On x86-64 Linux the script runs each packed program's
`--version`, which must print the workspace's version; --no-run leaves that out. Exit 1 on a
refusal, with nothing written.
"""

import argparse
import gzip
import hashlib
import importlib.util
import io
import os
import platform
import re
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "rattle" / "build.sh"
NOTICES = ROOT / "THIRD-PARTY-LICENSES"
TARGET = "x86_64-unknown-linux-gnu"
PROGRAMS = ("so", "swarmops")
DOCUMENTS = ("CHANGELOG.md", "LICENSE", "README.md")
NOTICES_NAME = "THIRD-PARTY-LICENSES"
MODE_PROGRAM = 0o755
MODE_DOCUMENT = 0o644
WIDTH = 100
RULE = "=" * WIDTH

# A file name that can carry a license or a notice, wherever the word is in it.
NOTICE_NAME = re.compile(r"(?i)licen[cs]e|copying|copyright|notice")
# Rattle's own files of that kind, in the folder build.sh takes as RATTLE: both must be there.
RATTLE_FILES = ("LICENSE", "NOTICE")
RATTLE_LICENSE = "Apache-2.0"
# A folder of CRATES, NAME-VERSION.
OUTSIDE = re.compile(r"(?P<name>.+?)-(?P<version>\d[^-]*(?:-.*)?)")


class Failure(Exception):
    """A refusal: printed as an `::error::` line, exit 1."""


def load(name: str):
    """A script beside this one, as a module: its file name is no module name. No bytecode is
    written beside it."""
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), ROOT / "scripts" / name)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


packages = load("packages.py")


def table(script: str, name: str) -> list[list[str]]:
    """The lines of build.sh's table `name`, each as its words."""
    found = re.search(rf"^{name}\(\) \{{\n  cat <<'EOF'\n(.*?)^EOF$", script, re.M | re.S)
    if found is None:
        raise Failure(f"rattle/build.sh has no table {name}")
    return [line.split() for line in found[1].splitlines() if line.strip()]


def held(script: str) -> list[tuple[str, str]]:
    """Each crate the programs hold, (name, root), in the table's order."""
    crates = {words[0]: (words[1], words[2:]) for words in table(script, "crates")}
    queue = [crate for words in table(script, "programs") for crate in words[2:]]
    seen = set()
    while queue:
        crate = queue.pop()
        if crate in seen:
            continue
        if crate not in crates:
            raise Failure(f"rattle/build.sh's programs need {crate}, which crates does not list")
        seen.add(crate)
        queue += crates[crate][1]
    return [(name, root) for name, (root, _) in crates.items() if name in seen]


def notice_files(folder: Path) -> list[Path]:
    """The license and notice files at the top of `folder`, by name."""
    return sorted(p for p in folder.iterdir() if p.is_file() and NOTICE_NAME.search(p.name))


def clean(text: str) -> str:
    """`text` with LF line ends, no trailing spaces and no blank line at either end."""
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").split("\n")]
    while lines and not lines[0]:
        lines.pop(0)
    while lines and not lines[-1]:
        lines.pop()
    return "\n".join(lines)


def wrap(text: str, indent: str = "") -> list[str]:
    """`text` in lines of at most WIDTH, the lines after the first indented."""
    lines, line = [], ""
    for word in text.split():
        if line and len(line) + 1 + len(word) > WIDTH:
            lines.append(line)
            line = indent + word
        else:
            line = f"{line} {word}" if line else word
    return lines + [line]


def runtime(elves: list) -> tuple[list[str], str]:
    """The shared libraries the programs name, and the newest glibc version they need."""
    needed = sorted({library for elf in elves for library in elf.needed})
    unknown = [library for library in needed if library not in packages.LIBRARIES]
    if unknown:
        raise Failure(f"the programs need {', '.join(unknown)}, which scripts/packages.py maps"
                      " to no package: add it to LIBRARIES there, and read what it brings")
    versions = sorted({need for elf in elves for need in elf.versions})
    return needed, packages.newest_glibc(versions)


def rattle_notices(version: str, elves: list, rattle: Path) -> str:
    """The archive's THIRD-PARTY-LICENSES: what this build changes, then the committed file."""
    script = BUILD.read_text(encoding="utf-8")
    committed = NOTICES.read_text(encoding="utf-8")
    needed, glibc = runtime(elves)

    # 1. What the programs hold, by the kind of each crate's root in build.sh's table.
    shims, own, outside, texts = [], [], [], []
    expanded = False

    def take(what: str, folder: Path, shown: str) -> None:
        for path in notice_files(folder):
            texts.append((what, f"{shown}/{path.name}", clean(path.read_text(encoding="utf-8"))))

    for name in RATTLE_FILES:
        path = rattle / name
        if not path.is_file():
            raise Failure(f"{rattle} has no {name}: --rattle is the folder build.sh takes as"
                          " RATTLE")
        texts.append(("Rattle's library", name, clean(path.read_text(encoding="utf-8"))))
    for name, root in held(script):
        expanded |= root.startswith("expanded:")
        path = root.removeprefix("expanded:")
        if path.startswith("outside:"):
            found = OUTSIDE.fullmatch(path.removeprefix("outside:"))
            if found is None:
                raise Failure(f"rattle/build.sh: {path} is not outside:NAME-VERSION")
            crate = f"{found['name']} {found['version']}"
            if not re.search(rf"^{re.escape(crate)}[ :]", committed, re.M):
                raise Failure(f"{NOTICES_NAME} lists no {crate}, which rattle/build.sh compiles:"
                              " Cargo.lock and build.sh name two versions")
            outside.append(crate)
        elif path.startswith("rattle/shims/"):
            folder = Path(*Path(path).parts[:3])
            # The crate as the committed file spells it (imara-diff for imara_diff), or a crate
            # of the workspace, which that file does not list.
            spelled = "[-_]".join(re.escape(part) for part in re.split("[-_]", name))
            listed = re.search(rf"^({spelled}) \d", committed, re.M)
            if listed is not None:
                shims.append(listed[1])
            elif (ROOT / "crates" / name.replace("_", "-")).is_dir():
                own.append(name.replace("_", "-"))
            else:
                raise Failure(f"rattle/build.sh: the stand-in {name} is for no crate that"
                              f" {NOTICES_NAME} lists and for none of the workspace")
            take(f"the stand-in for {name}", ROOT / folder, folder.as_posix())
        elif path.startswith("crates/"):
            folder = Path(*Path(path).parts[:2])
            take(f"SwarmOps' {folder.name}", ROOT / folder, folder.as_posix())
        elif path.startswith("rattle/expand/"):
            pass  # the expander itself, which the programs do not hold; its output is below
        else:
            raise Failure(f"rattle/build.sh: {name}'s root {root} is of no kind this script reads")
    if expanded:
        take("the derives rattle/expand writes out", ROOT / "rattle" / "expand", "rattle/expand")

    # 2. The page before the committed file.
    title = f"The Rattle build of SwarmOps {version} for {TARGET}"
    paragraphs = [
        "`swarmops` and `so` in this archive are the Rattle build's: rattle/build.sh compiled"
        " and linked them with Rattle (https://github.com/anthropics/rattle), not cargo. This"
        " page says what that changes; the file the cargo build's archives carry follows it,"
        " whole.",
        "To run, the programs need these shared libraries of the system, which the archive does"
        f" not hold, glibc at {glibc} or newer:",
        "\n".join(f"    {library}  ({packages.LIBRARIES[library]} on Debian and Ubuntu)"
                  for library in needed),
        "The cargo build's programs hold zstd's C library themselves; these use the system's.",
        f"The programs hold Rattle's library, under {RATTLE_LICENSE}, where a cargo build holds"
        " Rust's; its license and its notice are the first texts below. In the line format of"
        " the list further down:",
        f"rattle library: {RATTLE_LICENSE}; used under {RATTLE_LICENSE} [R1], [R2]",
        f"Of the crates that list names, the programs hold these {len(outside)}, compiled from"
        " their own sources at the versions named, with the changes of rattle/patches: "
        + ", ".join(outside) + ".",
        f"For these {len(shims)} they hold a stand-in written for this repository"
        " (rattle/shims), under SwarmOps' own license, and nothing of the crate, but for a"
        " stand-in that a text below is from: " + ", ".join(shims) + ". The other crates of the"
        " list are not in these programs.",
    ]
    if own:
        paragraphs.append(
            "A stand-in of rattle/shims is in them too for each of these crates of SwarmOps' own,"
            " which the list does not name: " + ", ".join(own) + ".")
    lines = [title, "=" * len(title), ""]
    for paragraph in paragraphs:
        verbatim = paragraph.startswith(("    ", "rattle library:"))
        lines += (paragraph.split("\n") if verbatim else wrap(paragraph)) + [""]
    heading = f"Texts of the Rattle build ({len(texts)})"
    lines += ["", heading, "-" * len(heading), ""]
    for number, (what, where, text) in enumerate(texts, start=1):
        lines += [RULE, *wrap(f"[R{number}] {what} ({where})", "    "), RULE, "", text, "", ""]
    lines += [RULE, "What follows is THIRD-PARTY-LICENSES as the cargo build's archives carry it.",
              RULE, "", ""]
    return "\n".join(lines) + committed


def workspace_version() -> str:
    """The version of the workspace, as rattle/build.sh reads it."""
    manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    section = re.search(r"^\[workspace\.package\]$(.*?)(?=^\[|\Z)", manifest, re.M | re.S)
    found = re.search(r'^version = "(.*)"$', section[1], re.M) if section else None
    if found is None:
        raise Failure("Cargo.toml names no version of the workspace")
    return found[1]


def entries_date(given: int | None) -> int:
    """The date of every entry: --mtime, SOURCE_DATE_EPOCH, or the checkout's commit's."""
    if given is not None:
        return given
    epoch = os.environ.get("SOURCE_DATE_EPOCH", "")
    if epoch:
        if not epoch.isdigit():
            raise Failure(f"SOURCE_DATE_EPOCH is '{epoch}', not a number of seconds")
        return int(epoch)
    asked = subprocess.run(["git", "-C", str(ROOT), "log", "-1", "--format=%ct"],
                           capture_output=True, text=True, check=False)
    if asked.returncode != 0 or not asked.stdout.strip().isdigit():
        raise Failure("no date for the entries: this is no git checkout, so give --mtime or set"
                      " SOURCE_DATE_EPOCH to the commit's date")
    return int(asked.stdout)


def pack(name: str, files: dict[str, tuple[bytes, int]], mtime: int) -> bytes:
    """The archive's bytes: the release workflow's layout, as its macOS job writes it."""
    def entry(path: str, kind: bytes, mode: int, size: int) -> tarfile.TarInfo:
        info = tarfile.TarInfo(path)
        info.type, info.mode, info.size, info.mtime = kind, mode, size, mtime
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        return info

    out = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", compresslevel=9, fileobj=out, mtime=0) as packed:
        with tarfile.open(fileobj=packed, mode="w", format=tarfile.GNU_FORMAT) as tar:
            tar.addfile(entry(name, tarfile.DIRTYPE, MODE_PROGRAM, 0))
            for member in sorted(files):
                data, mode = files[member]
                tar.addfile(entry(f"{name}/{member}", tarfile.REGTYPE, mode, len(data)),
                            io.BytesIO(data))
    return out.getvalue()


def run_versions(archive: bytes, name: str, version: str) -> None:
    """Unpacks the archive and runs each program's `--version`, which must print the version."""
    with tempfile.TemporaryDirectory(prefix="rattle-dist-") as scratch:
        with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
            tar.extractall(scratch, filter="data")
        for program in PROGRAMS:
            asked = subprocess.run(
                [str(Path(scratch) / name / program), "--version"], capture_output=True,
                text=True, check=False, env={**os.environ, "SWARMOPS_AUTO_UPDATE": "off"},
            )
            printed = asked.stdout.strip()
            if asked.returncode != 0 or re.fullmatch(
                    rf"swarmops {re.escape(version)}(\+[0-9a-f]+)?", printed) is None:
                raise Failure(f"{program} --version exited {asked.returncode} and printed"
                              f" '{printed}', not 'swarmops {version}': {asked.stderr.strip()}")
            print(f"{program}: '{printed}'")


def build(programs: Path, out: Path, rattle: Path, mtime: int | None, run: bool) -> None:
    """Reads and checks everything, then writes the archive and its checksum."""
    version = workspace_version()
    packages.package_version(version)
    name = f"swarmops-{version}-{TARGET}"
    machine = packages.TARGETS[TARGET].machine

    # 1. The programs: both there, x86-64 ELF files with a dynamic section.
    files, elves = {}, []
    for program in PROGRAMS:
        path = programs / program
        if not path.is_file():
            raise Failure(f"{path} is no file: is {programs} OUT/programs of rattle/build.sh?")
        data = path.read_bytes()
        elf = packages.read_elf(program, data)
        if elf.machine != machine:
            raise Failure(f"{program} is for ELF machine {elf.machine}, not {TARGET}'s ({machine})")
        files[program] = (data, MODE_PROGRAM)
        elves.append(elf)

    # 2. The documents, and the notices of this build.
    for document in DOCUMENTS:
        files[document] = ((ROOT / document).read_bytes(), MODE_DOCUMENT)
    files[NOTICES_NAME] = (rattle_notices(version, elves, rattle).encode(), MODE_DOCUMENT)

    # 3. The archive, read back: exactly its directory and six files, the programs' bytes kept.
    archive = pack(name, files, entries_date(mtime))
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        read = {m.name: tar.extractfile(m).read() if m.isfile() else None for m in tar}
    if read != {name: None} | {f"{name}/{member}": data for member, (data, _) in files.items()}:
        raise Failure(f"{name}.tar.gz does not read back as it was packed")
    if run:
        if (platform.system(), platform.machine()) == ("Linux", "x86_64"):
            run_versions(archive, name, version)
        else:
            print("the programs were not run: this host is not x86-64 Linux")

    out.mkdir(parents=True, exist_ok=True)
    (out / f"{name}.tar.gz").write_bytes(archive)
    digest = hashlib.sha256(archive).hexdigest()
    (out / f"{name}.tar.gz.sha256").write_text(f"{digest}  {name}.tar.gz\n", encoding="utf-8")
    needed, glibc = runtime(elves)
    print(f"{digest}  {name}.tar.gz")
    print(f"needs {', '.join(needed)}; glibc {glibc} or newer")


def main() -> int:
    parser = argparse.ArgumentParser(prog="rattle-dist.py", description=__doc__.splitlines()[0])
    parser.add_argument("programs", type=Path, help="OUT/programs of rattle/build.sh")
    parser.add_argument("out", type=Path, help="where the archive and its .sha256 go")
    parser.add_argument("--rattle", type=Path, required=True,
                        help="the folder build.sh takes as RATTLE, for its LICENSE and NOTICE")
    parser.add_argument("--mtime", type=int, help="the entries' date, in seconds")
    parser.add_argument("--no-run", dest="run", action="store_false",
                        help="do not run the packed programs' --version")
    args = parser.parse_args()
    try:
        build(args.programs, args.out, args.rattle, args.mtime, args.run)
    except (Failure, packages.Failure, OSError, UnicodeDecodeError, tarfile.TarError) as error:
        print(f"::error::{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
