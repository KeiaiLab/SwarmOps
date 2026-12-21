#!/usr/bin/env bash
# Builds with Rattle, with no proofs, every crate of the first list below, links the programs
# (`swarmops` and `so`, as OUT/programs/NAME), runs the tests of the second list, and links the
# benches (as OUT/benches/NAME) and runs each once, as `cargo test --benches` does. It uses no
# package manager and no build system: it calls the compiler once per step, as Rattle's own
# bootstrap does.
#
#   RATTLE=<checkout>/rattle CRATES=<folder> rattle/build.sh [OUT]
#
# RATTLE is the `rattle` folder of a checkout of https://github.com/anthropics/rattle whose
# `bootstrap.sh` has run: it holds the compiler (`build/rattle`) and the standard library that
# compiler was built with (`build/stage5`). OUT is where the results go (default: a temporary
# folder, removed at the end). x86-64 Linux only, as Rattle is.
#
# CRATES holds the sources of the crates of crates.io that the build compiles from their own
# sources (`outside:` below), one folder NAME-VERSION each, at the versions of Cargo.lock: Cargo's
# registry (~/.cargo/registry/src/*) is such a folder, and so is what `cargo vendor
# --versioned-dirs` writes. The build copies them and applies rattle/patches to the copy.
#
# Four shims call foreign code (`foreign` below), so the build also needs the system's C compiler
# (`cc`) and `libzstd.so.1`, and a program that holds one of them needs that library to run.
#
# A test has TEST_SECONDS to end, 60 unless set: a loaded machine may need more. A bench, which
# builds its stores before it runs, has BENCH_SECONDS, 10800 unless set; it builds them under
# SWARMOPS_BENCH_DIR, OUT/bench unless set.
#
# CODEGEN chooses how the crates' code is made: o3 (the default), dev or baseline (below, and
# rattle/README.md). PROGRAMS_ONLY=1 stops once the programs are linked, as a release needs:
# no build with the test hooks, no tests, no benches.
set -euo pipefail
# A function that fails inside `$( )` stops the build too.
shopt -s inherit_errexit

cd "$(dirname "$0")/.."
: "${RATTLE:?set RATTLE to the rattle folder of a bootstrapped checkout}"
[ -x "$RATTLE/build/rattle" ] || { echo "error: $RATTLE/build/rattle is no executable" >&2; exit 1; }
: "${CRATES:?set CRATES to the folder that holds the sources of the outside crates}"

if [ $# -ge 1 ]; then
  out=$1
  mkdir -p "$out"
else
  out=$(mktemp -d)
  trap 'rm -rf "$out"' EXIT
fi

# A test that panics, as some have to, would leave a core file.
ulimit -c 0

library=(core os access heap global alloc std)

# CODEGEN is how the crates' code is made: `o3` (the default) runs every pass, as for a release;
# `dev` is Rattle's dev build, which compiles faster; `baseline` uses only its baseline
# generator, the fastest to compile and the slowest to run.
codegen=${CODEGEN:-o3}
case $codegen in
  (o3) optimizer=-O3 ;;
  (dev | baseline) optimizer= ;;
  (*) echo "error: CODEGEN is o3, dev or baseline, not $codegen" >&2; exit 1 ;;
esac

# NAME ROOT DEPENDENCY.., a crate after those it depends on. A shim has the name of the crate it
# stands in for. A root `outside:FOLDER` is src/lib.rs of that folder of CRATES, patched; a root
# `expanded:PATH` is PATH in the copy of crates/ whose derives are written out.
crates() {
  cat <<'EOF'
blake3 rattle/shims/blake3/src/lib.rs
hex rattle/shims/hex/src/lib.rs
imara_diff rattle/shims/imara-diff/src/lib.rs
diffy rattle/shims/diffy/src/lib.rs
base64 rattle/shims/base64/src/lib.rs
crc32fast rattle/shims/crc32fast/src/lib.rs
getrandom rattle/shims/getrandom/src/lib.rs
libc rattle/shims/libc/src/lib.rs
uuid rattle/shims/uuid/src/lib.rs
rayon rattle/shims/rayon/src/lib.rs
tempfile rattle/shims/tempfile/src/lib.rs
proptest rattle/shims/proptest/src/lib.rs
swarmops_process rattle/shims/process/src/lib.rs
rustix rattle/shims/rustix/src/lib.rs swarmops_process
assert_cmd rattle/shims/assert_cmd/src/lib.rs swarmops_process
ignore rattle/shims/ignore/src/lib.rs
tar rattle/shims/tar/src/lib.rs
quick_xml rattle/shims/quick-xml/src/lib.rs
signal_hook rattle/shims/signal-hook/src/lib.rs
zstd rattle/shims/zstd/src/lib.rs
criterion rattle/shims/criterion/src/lib.rs
swarmops_expand rattle/expand/src/lib.rs
swarmops_core crates/swarmops-core/src/lib.rs blake3 hex
swarmops_merge crates/swarmops-merge/src/lib.rs swarmops_core imara_diff
swarmops_store crates/swarmops-store/src/lib.rs swarmops_core swarmops_process blake3 crc32fast getrandom libc rayon tempfile zstd rustix
memchr rattle/shims/memchr/src/lib.rs
serde_core outside:serde_core-1.0.229
serde outside:serde-1.0.229 serde_core
itoa outside:itoa-1.0.18
zmij outside:zmij-1.0.23
serde_json outside:serde_json-1.0.154 serde_core itoa zmij memchr
insta rattle/shims/insta/src/lib.rs serde serde_core
cobs outside:cobs-0.3.0
postcard outside:postcard-1.1.3 serde cobs
toml_datetime outside:toml_datetime-1.1.2+spec-1.1.0 serde_core
serde_spanned outside:serde_spanned-1.1.2 serde_core
toml_writer outside:toml_writer-1.1.3+spec-1.1.0
winnow outside:winnow-1.0.4
toml_parser outside:toml_parser-1.1.5+spec-1.1.0 winnow
toml outside:toml-1.1.8+spec-1.1.0 serde_core serde_spanned toml_datetime toml_parser toml_writer winnow
schemars outside:schemars-1.2.3 serde serde_json serde_core
utf8parse outside:utf8parse-0.2.2
colorchoice outside:colorchoice-1.0.5
is_terminal_polyfill outside:is_terminal_polyfill-1.70.2
anstyle outside:anstyle-1.0.14
anstyle_query outside:anstyle-query-1.1.5
anstyle_parse outside:anstyle-parse-1.0.0 utf8parse
anstream outside:anstream-1.0.0 anstyle anstyle_parse anstyle_query colorchoice is_terminal_polyfill utf8parse
strsim outside:strsim-0.11.1
clap_lex outside:clap_lex-1.1.1
clap_builder outside:clap_builder-4.6.7 anstyle anstream clap_lex strsim anstyle_parse anstyle_query colorchoice is_terminal_polyfill utf8parse
clap outside:clap-4.6.7 clap_builder anstyle anstream clap_lex strsim anstyle_parse anstyle_query colorchoice is_terminal_polyfill utf8parse
swarmops_api expanded:crates/swarmops-api/src/lib.rs serde serde_json serde_core schemars
swarmops_repo expanded:crates/swarmops-repo/src/lib.rs swarmops_core swarmops_merge swarmops_store swarmops_process blake3 postcard serde
swarmops_testkit expanded:crates/swarmops-testkit/src/lib.rs swarmops_core swarmops_process swarmops_repo swarmops_store base64 serde serde_json tar tempfile
swarmops_ws expanded:crates/swarmops-ws/src/lib.rs swarmops_api swarmops_core swarmops_merge swarmops_store swarmops_process rayon base64 serde serde_json blake3 tempfile ignore uuid rustix
swarmops_git expanded:crates/swarmops-git/src/lib.rs swarmops_core swarmops_repo swarmops_store swarmops_process base64 blake3 rayon serde
swarmops_ops expanded:crates/swarmops-ops/src/lib.rs swarmops_api swarmops_core swarmops_git swarmops_repo swarmops_store swarmops_ws swarmops_process base64 blake3 libc quick_xml rustix serde serde_json tempfile toml uuid
swarmops_cli expanded:crates/swarmops-cli/src/lib.rs swarmops_api swarmops_ops swarmops_process swarmops_ws base64 clap clap_builder getrandom rustix serde serde_json signal_hook
EOF
}

# NAME EDITION FEATURE.., what Cargo would tell the compiler of a crate: its edition (`-` for the
# compiler's own) and the features this workspace turns on, the default ones of its own crates
# among them.
manifests() {
  cat <<'EOF'
serde_core 2021 std result alloc
serde 2021 std
itoa 2021
zmij 2021
serde_json 2021 std raw_value
cobs 2021 alloc
postcard 2021 use-std alloc
toml_datetime 2021 std alloc serde
serde_spanned 2021 std alloc serde
toml_writer 2021 std alloc
winnow 2021 std alloc
toml_parser 2021 std alloc
toml 2021 parse display serde std
schemars 2021 std
utf8parse 2018
colorchoice 2021
is_terminal_polyfill 2021
anstyle 2021 std
anstyle_query 2021
anstyle_parse 2021 utf8
anstream 2021 auto wincon
strsim 2015
clap_lex -
clap_builder - std color help usage error-context suggestions
clap - std color help usage error-context suggestions
swarmops_testkit - cli git repo
EOF
}

# NAME, the crates and the sets of tests that have the feature `test-hooks`, which lets a test
# make the store fail or stop at a chosen call. Such a crate is compiled twice: as it ships, and
# with the feature, in OUT/hooks, where every crate above one of them is compiled again too. The
# tests run over the second, as they do under `cargo test --all-features`.
hooks() {
  cat <<'EOF'
swarmops_store
swarmops_repo
swarmops_testkit
swarmops_ws
swarmops_git
swarmops_ops
swarmops_cli
store_tests
repo_tests
ops_tests
ws_tests
git_tests
cli_tests
ws_unit_tests
EOF
}

# NAME ARGUMENT.., the crates that have an `extern "C"` block: a program that holds one is
# linked with an image, which the system's linker makes of what they import. The arguments are
# what that linker needs beside the C library, which it always has.
foreign() {
  cat <<'EOF'
rustix
signal_hook
swarmops_process
zstd -l:libzstd.so.1
EOF
}

# NAME ROOT MANIFEST DEPENDENCY.., the tests that run: the crate ROOT again with its tests kept,
# under the name NAME. With the name of a crate above, they are that crate's unit tests; else
# ROOT is a file of tests. MANIFEST is what `env!("CARGO_MANIFEST_DIR")` gives it, or `-`.
# `swarmops-ws`'s unit tests open a store through `swarmops-ops`, which depends on
# `swarmops-ws` itself: they take another name (`ws_unit_tests`), so that the crate they make
# and the `swarmops_ws` that `swarmops_ops` holds are two, as Cargo builds them.
tests() {
  cat <<'EOF'
swarmops_core crates/swarmops-core/src/lib.rs - blake3 hex
swarmops_merge crates/swarmops-merge/src/lib.rs - swarmops_core imara_diff proptest
core_tests crates/swarmops-core/tests/all.rs crates/swarmops-core swarmops_core blake3 hex proptest
proptest_tests rattle/shims/proptest/tests/invariants.rs - proptest
merge_tests crates/swarmops-merge/tests/all.rs crates/swarmops-merge swarmops_merge swarmops_core imara_diff proptest base64 diffy memchr serde_json serde_core
rustix_tests rattle/shims/rustix/tests/behaviour.rs - rustix swarmops_process
zstd_tests rattle/shims/zstd/tests/behaviour.rs - zstd
process_tests rattle/shims/process/tests/behaviour.rs - swarmops_process
process_signal_tests rattle/shims/process/tests/signals.rs - swarmops_process
assert_cmd_tests rattle/shims/assert_cmd/tests/behaviour.rs - assert_cmd swarmops_process
ignore_tests rattle/shims/ignore/tests/behaviour.rs - ignore
tar_tests rattle/shims/tar/tests/behaviour.rs crates/swarmops-testkit tar
signal_hook_tests rattle/shims/signal-hook/tests/behaviour.rs - signal_hook rustix
insta_tests rattle/shims/insta/tests/all.rs rattle/shims/insta insta serde serde_json serde_core
swarmops_expand rattle/expand/src/lib.rs -
swarmops_store crates/swarmops-store/src/lib.rs crates/swarmops-store swarmops_core blake3 crc32fast getrandom libc rayon tempfile zstd rustix proptest swarmops_process
swarmops_api expanded:crates/swarmops-api/src/lib.rs crates/swarmops-api serde serde_json serde_core schemars
api_tests expanded:crates/swarmops-api/tests/all.rs crates/swarmops-api swarmops_api serde serde_json serde_core schemars
swarmops_repo expanded:crates/swarmops-repo/src/lib.rs crates/swarmops-repo swarmops_core swarmops_merge swarmops_store swarmops_process blake3 postcard serde tempfile
store_tests expanded:crates/swarmops-store/tests/all.rs crates/swarmops-store swarmops_store swarmops_core swarmops_testkit swarmops_process proptest blake3 crc32fast getrandom libc rayon tempfile zstd rustix
repo_tests expanded:crates/swarmops-repo/tests/all.rs crates/swarmops-repo swarmops_repo swarmops_core swarmops_merge swarmops_store swarmops_testkit swarmops_process proptest tempfile blake3 postcard serde
ws_unit_tests expanded:crates/swarmops-ws/src/lib.rs crates/swarmops-ws swarmops_api swarmops_core swarmops_merge swarmops_store swarmops_process rayon base64 serde serde_json blake3 tempfile ignore uuid rustix swarmops_testkit proptest swarmops_ops swarmops_git swarmops_repo
swarmops_git expanded:crates/swarmops-git/src/lib.rs crates/swarmops-git swarmops_core swarmops_repo swarmops_store swarmops_process base64 blake3 rayon serde swarmops_testkit proptest tempfile serde_json
swarmops_ops expanded:crates/swarmops-ops/src/lib.rs crates/swarmops-ops swarmops_api swarmops_core swarmops_git swarmops_repo swarmops_store swarmops_ws swarmops_process base64 blake3 libc quick_xml rustix serde serde_json tempfile toml uuid proptest schemars swarmops_testkit
ops_tests expanded:crates/swarmops-ops/tests/all.rs crates/swarmops-ops swarmops_ops swarmops_api swarmops_core swarmops_git swarmops_repo swarmops_store swarmops_ws swarmops_process base64 blake3 libc quick_xml rustix serde serde_json tempfile toml uuid proptest schemars swarmops_testkit
ws_tests expanded:crates/swarmops-ws/tests/all.rs crates/swarmops-ws swarmops_ws swarmops_ops swarmops_api swarmops_core swarmops_merge swarmops_store swarmops_repo swarmops_git swarmops_process rayon base64 serde serde_json blake3 tempfile ignore uuid rustix swarmops_testkit proptest
swarmops_cli expanded:crates/swarmops-cli/src/lib.rs crates/swarmops-cli swarmops_api swarmops_ops swarmops_process swarmops_ws base64 clap clap_builder getrandom rustix serde serde_json signal_hook swarmops_core swarmops_git swarmops_repo swarmops_store swarmops_testkit rayon tempfile
git_tests expanded:crates/swarmops-git/tests/all.rs crates/swarmops-git swarmops_git swarmops_core swarmops_repo swarmops_store swarmops_process base64 blake3 rayon serde swarmops_testkit proptest tempfile serde_json
cli_tests expanded:crates/swarmops-cli/tests/all.rs crates/swarmops-cli swarmops_cli swarmops_api swarmops_ops swarmops_process swarmops_ws base64 clap clap_builder getrandom rustix serde serde_json signal_hook swarmops_core swarmops_git swarmops_repo swarmops_store swarmops_testkit rayon tempfile insta assert_cmd
EOF
}

# told NAME FOLDER BUILD: the options that tell the crate NAME of the workspace, whose package is
# in FOLDER, what Cargo tells it, for the build in BUILD (OUT, or OUT/hooks): its folder and its version; for the command line's crate and its
# tests, also the build's commit and channel when the environment sets them (as Cargo's build
# reads SWARMOPS_BUILD_COMMIT and SWARMOPS_BUILD_CHANNEL from its own), and the programs of BUILD.
told() {
  local name=$1 folder=$2 build=$3 variable program
  echo "--env $name/CARGO_MANIFEST_DIR=$PWD/$folder"
  echo "--env $name/CARGO_PKG_VERSION=$version"
  [ "$folder" = crates/swarmops-cli ] || return 0
  for variable in SWARMOPS_BUILD_COMMIT SWARMOPS_BUILD_CHANNEL; do
    [ -z "${!variable:-}" ] || echo "--env $name/$variable=${!variable}"
  done
  while read -r program _; do
    echo "--env $name/CARGO_BIN_EXE_$program=$build/programs/$program"
  done < <(programs)
}

# NAME ROOT DEPENDENCY.., the programs: ROOT is the file that holds `main`, and the program is
# linked as OUT/programs/NAME.
programs() {
  cat <<'EOF'
swarmops crates/swarmops-cli/src/main.rs swarmops_cli
so crates/swarmops-cli/src/bin/so.rs swarmops_cli
EOF
}

# NAME PACKAGE DEPENDENCY.., the benches: each is the file PACKAGE/benches/NAME.rs, which holds
# its `main` (`criterion_main!`), linked as OUT/benches/NAME over the build as it ships, as
# `cargo bench` builds it. `criterion` is the shim.
benches() {
  cat <<'EOF'
fsync_latency crates/swarmops-store criterion swarmops_testkit tempfile
put_batch crates/swarmops-store criterion swarmops_core swarmops_store swarmops_testkit tempfile
index_lookup crates/swarmops-store criterion swarmops_core swarmops_store swarmops_testkit tempfile
fsync_fanout crates/swarmops-store criterion swarmops_core swarmops_store swarmops_testkit tempfile
read_snapshot crates/swarmops-store criterion swarmops_core swarmops_repo swarmops_store swarmops_testkit tempfile
compaction crates/swarmops-store criterion swarmops_core swarmops_store swarmops_testkit tempfile
history crates/swarmops-store criterion swarmops_core swarmops_store swarmops_testkit tempfile
remerge crates/swarmops-repo criterion swarmops_core swarmops_repo swarmops_store swarmops_testkit tempfile
commit_latency crates/swarmops-repo criterion swarmops_core swarmops_repo swarmops_store swarmops_testkit tempfile
ancestry crates/swarmops-repo criterion swarmops_core swarmops_repo swarmops_store swarmops_testkit tempfile
ws_commit crates/swarmops-ws criterion swarmops_api swarmops_core swarmops_ops swarmops_store swarmops_testkit swarmops_ws tempfile
EOF
}

# root_of NAME ROOT: the file ROOT names, made first if it is a copy.
root_of() {
  local name=$1 root=$2 folder
  case $root in
    outside:*)
      folder=${root#outside:}
      if [ ! -e "$out/outside/$folder" ]; then
        [ -d "$CRATES/$folder/src" ] || { echo "error: CRATES has no $folder" >&2; exit 1; }
        mkdir -p "$out/outside/$folder"
        cp -R "$CRATES/$folder/src" "$out/outside/$folder/src"
        if [ -e "rattle/patches/$folder.diff" ]; then
          # git, which any checkout of this repository has, applies a patch outside a repository too.
          git -C "$out/outside/$folder" apply -p1 "$PWD/rattle/patches/$folder.diff" >&2
        fi
      fi
      echo "$out/outside/$folder/src/lib.rs"
      ;;
    expanded:*)
      if [ ! -e "$out/expanded" ]; then
        # Rattle has no procedural macros: rattle/expand writes the derives out, in a copy.
        compile "$out" expand rattle/expand/src/main.rs -- swarmops_expand
        link "$out" expand "$out/swarmops_expand.object" "$out/expand.object"
        mkdir "$out/expanded"
        cp -R crates "$out/expanded/crates"
        # `update` holds the installer, which is outside its crate's folder, where Rattle
        # includes no file: the copy has it beside the file that includes it.
        cp scripts/install.sh "$out/expanded/crates/swarmops-cli/src/commands/install.sh"
        "$out/expand" --tree "$out/expanded/crates" "$out/expanded/crates" | sed "s/^/    derives: /" >&2
      fi
      echo "$out/expanded/${root#expanded:}"
      ;;
    *)
      echo "$root"
      ;;
  esac
}

# options_of NAME: the options of `manifests` for that crate, if it is there.
options_of() {
  local name=$1 crate edition features feature
  while read -r crate edition features; do
    [ "$crate" = "$name" ] || continue
    [ "$edition" = - ] || echo "--edition $name/$edition"
    for feature in $features; do echo "--feature $name/$feature"; done
  done < <(manifests)
}

# hook_of NAME: the option that turns the test hooks on in that crate, if it has them.
hook_of() {
  if hooks | grep -qxF "$1"; then echo "--feature $1/test-hooks"; fi
}

# closure NAME..: those crates and every crate below them, each once.
closure() {
  local name line
  for name; do
    echo "$name"
    line=$(crates | grep "^$name " | cut -d' ' -f3-)
    # shellcheck disable=SC2086  # The dependencies are words.
    [ -z "$line" ] || closure $line
  done | sort -u
}

# step FOLDER STEP NAME ARGUMENT..: one step of the compiler, its output FOLDER/NAME.STEP.
step() {
  "$RATTLE/build/rattle" "$2" --library-crates "$(IFS=,; echo "${library[*]}")" \
    --crate-name "$3" --output "$1/$3.$2" "${@:4}"
}

# where FOLDER CRATE: the folder whose build of that crate a step in FOLDER uses: FOLDER's own,
# else the one with the test hooks unless FOLDER is the plain build or holds its programs or its
# benches, else the plain one.
where() {
  local folder
  for folder in "$1" "$out/hooks"; do
    case $1 in
      ("$out" | "$out/programs" | "$out/benches") [ "$folder" = "$1" ] || continue ;;
    esac
    if [ -e "$folder/$2.interface" ]; then
      echo "$folder"
      return
    fi
  done
  echo "$out"
}

# below FOLDER DEPENDENCY..: the options that name the interfaces of the library and of those
# crates, each crate's from the folder `where` gives.
below() {
  local start=$1 folder crate
  shift
  for crate in "${library[@]}"; do
    echo "--interface $RATTLE/build/stage5/$crate.interface"
    echo "--codegen-interface $RATTLE/build/stage5/$crate.codegen-interface"
  done
  for crate; do
    folder=$(where "$start" "$crate")
    echo "--interface $folder/$crate.interface"
    echo "--codegen-interface $folder/$crate.codegen-interface"
  done
}

# beneath FOLDER CRATE..: those crates and every crate below them, each once, as a step in FOLDER
# finds them: below a crate are its dependencies in `crates`, but in OUT/tests-NAME, where
# `where` gives that folder's own build of NAME, NAME's are those of its line of `tests`.
beneath() {
  local folder=$1 queue seen=" " crate
  shift
  queue=("$@")
  while [ ${#queue[@]} -gt 0 ]; do
    crate=${queue[0]}
    queue=("${queue[@]:1}")
    case $seen in (*" $crate "*) continue ;; esac
    seen+="$crate "
    echo "$crate"
    if [ "$folder" = "$out/tests-$crate" ]; then
      # shellcheck disable=SC2207  # The dependencies are words.
      queue+=($(tests | awk -v name="$crate" '$1 == name { for (i = 4; i <= NF; i++) print $i }'))
    else
      # shellcheck disable=SC2207
      queue+=($(crates | awk -v name="$crate" '$1 == name { for (i = 3; i <= NF; i++) print $i }'))
    fi
  done
}

# compile FOLDER NAME ROOT OPTION.. -- DEPENDENCY..: the crate's interfaces and its code.
compile() {
  local folder=$1 name=$2 root=$3 options=() interfaces
  shift 3
  while [ "$1" != -- ]; do options+=("$1"); shift; done
  shift
  mapfile -t interfaces < <(below "$folder" "$@" | tr ' ' '\n')
  step "$folder" interface "$name" "${options[@]}" "${interfaces[@]}" "$root"
  step "$folder" codegen-interface "$name" "${options[@]}" "${interfaces[@]}" "$root"
  if [ "$codegen" = baseline ]; then
    step "$folder" object "$name" "${options[@]}" --baseline "${interfaces[@]}" "$root"
    return
  fi
  # A dev build or O3, as Rattle's bootstrap makes them: the crate's bodies, then its code, which
  # may inline any function of the crates below it, the library's included.
  local bodies=() crate
  step "$folder" bodies "$name" "${options[@]}" "${interfaces[@]}" "$root"
  for crate in "${library[@]}"; do bodies+=("$RATTLE/build/stage5/$crate.bodies"); done
  for crate in $(beneath "$folder" "$@"); do bodies+=("$(where "$folder" "$crate")/$crate.bodies"); done
  # shellcheck disable=SC2086  # The optimizer's options are words, or none.
  step "$folder" object "$name" $optimizer "$folder/$name.bodies" "${bodies[@]}" 2>&1 |
    sed '/no theorem covers it/d' >&2
}

# image FOLDER NAME OBJECT..: if one of those objects is a foreign crate's, the image
# FOLDER/NAME.image that the system's linker makes of what all of them import, and the option
# that names it to the link.
image() {
  local folder=$1 name=$2 crate arguments object needed=() found=
  shift 2
  while read -r crate arguments; do
    for object; do
      [ "$(basename "$object")" = "$crate.object" ] || continue
      found=1
      # shellcheck disable=SC2206  # The arguments are words.
      needed+=($arguments)
    done
  done < <(foreign)
  [ -n "$found" ] || return 0
  step "$folder" imports "$name" "$@"
  cc "$folder/$name.imports" "${needed[@]}" -o "$folder/$name.image"
  echo "--image $folder/$name.image"
}

# link FOLDER NAME OBJECT..: an executable FOLDER/NAME of those objects and the library's.
link() {
  local folder=$1 name=$2 objects=() crate image
  shift 2
  for crate in "${library[@]}"; do objects+=("$RATTLE/build/stage5/$crate.object"); done
  objects+=("$@")
  image=$(image "$folder" "$name" "${objects[@]}")
  # shellcheck disable=SC2086  # The image's option is two words, or none.
  step "$folder" link "$name" --unproved $image "${objects[@]}" 2>&1 | sed '/no theorem covers it/d' >&2
  mv --no-target-directory "$folder/$name.link" "$folder/$name"
  chmod +x "$folder/$name"
}

# run_tests NAME ROOT MANIFEST DEPENDENCY..: one line of `tests`, each test in a process of its
# own under Rattle's harness.
run_tests() {
  local name=$1 root=$2 manifest=$3 tests=$out/tests-$1 options=(--tests) interfaces objects=() crate
  shift 3
  mapfile -t -O 1 options < <({ options_of "$name"; hook_of "$name"; } | tr ' ' '\n')
  # The tests run over the build with the test hooks, and so over its programs.
  # shellcheck disable=SC2207  # The options are words.
  [ "$manifest" = - ] || options+=($(told "$name" "$manifest" "$out/hooks") --env "$name/CARGO_TARGET_TMPDIR=$tests/tmp")
  # Cargo names a crate of tests after its file, and tells the crate that name: a snapshot's
  # file is named after it.
  crate=$(basename "$root" .rs)
  [ "$crate" != lib ] || crate=$name
  options+=(--env "$name/CARGO_CRATE_NAME=$crate")
  root=$(root_of "$name" "$root")
  mkdir -p "$tests/tmp"
  mapfile -t interfaces < <(below "$tests" "$@" | tr ' ' '\n')
  step "$tests" test-list "$name" "${options[@]}" "${interfaces[@]}" "$root"
  compile "$tests" "$name" "$root" "${options[@]}" -- "$@"
  compile "$tests" harness rattle/harness.rs --env "harness/TEST_LIST=$tests/$name.test-list" -- "$name"
  for crate in $(closure "$@"); do objects+=("$(where "$tests" "$crate")/$crate.object"); done
  link "$tests" harness "${objects[@]}" "$tests/$name.object" "$tests/harness.object"
  # The harness is this build's own (rattle/harness.rs): a test may run it again as a child.
  # The second one is for tests with `io` clauses, and these crates have none.
  run_list "$tests" "$tests/$name.test-list"
}

# run_list FOLDER LIST: runs the tests of LIST with FOLDER's harness, in TEST_JOBS processes at a
# time (1 unless set), each over every TEST_JOBS-th line of the list; fails if any test fails.
run_list() {
  local folder=$1 list=$2 jobs=${TEST_JOBS:-1} k pids=() status=0 passed=0 failed=0 counts
  case $jobs in
    ('' | *[!0-9]* | 0*) echo "error: TEST_JOBS is $jobs, not a whole number from 1" >&2; exit 1 ;;
  esac
  if [ "$jobs" = 1 ]; then
    bash "$RATTLE/bazel/run_tests.sh" "$folder/harness" "$folder/harness" "$list" "${TEST_SECONDS:-60}" |
      grep -v '^ok ' | sed "s/^/    /"
    return
  fi
  for ((k = 0; k < jobs; k++)); do
    awk -v jobs="$jobs" -v k="$k" 'NR % jobs == k' "$list" >"$folder/list.$k"
    if [ -s "$folder/list.$k" ]; then
      bash "$RATTLE/bazel/run_tests.sh" "$folder/harness" "$folder/harness" "$folder/list.$k" \
        "${TEST_SECONDS:-60}" >"$folder/run.$k" 2>&1 &
      pids+=($!)
    else
      : >"$folder/run.$k"
    fi
  done
  for k in "${pids[@]}"; do wait "$k" || status=1; done
  for ((k = 0; k < jobs; k++)); do
    grep -v '^ok \|^[0-9]* passed, [0-9]* failed$' "$folder/run.$k" | sed "s/^/    /" || true
    counts=$(sed -n 's/^\([0-9]*\) passed, \([0-9]*\) failed$/\1 \2/p' "$folder/run.$k")
    [ -z "$counts" ] || { passed=$((passed + ${counts% *})); failed=$((failed + ${counts#* })); }
  done
  echo "    $passed passed, $failed failed"
  return $status
}

# The version of the workspace, which every crate of it has (`version.workspace = true`).
version=$(sed -n '/^\[workspace\.package\]$/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
[ -n "$version" ] || { echo "error: Cargo.toml names no version of the workspace" >&2; exit 1; }

# compile_line FOLDER NAME ROOT DEPENDENCY..: a line of `crates`, compiled into FOLDER; with the
# test hooks, where the crate has them, unless FOLDER is the plain build.
compile_line() {
  local folder=$1 name=$2 root=$3 path options
  shift 3
  mapfile -t options < <({
    options_of "$name"
    if [ "$folder" != "$out" ]; then hook_of "$name"; fi
    # A crate of the workspace is told what Cargo tells it.
    path=${root#expanded:}
    case $path in
      (crates/*/src/lib.rs) told "$name" "${path%/src/lib.rs}" "$folder" ;;
    esac
  } | tr ' ' '\n')
  root=$(root_of "$name" "$root")
  compile "$folder" "$name" "$root" "${options[@]}" -- "$@"
}

# link_programs FOLDER: the programs, over the build in FOLDER, as FOLDER/programs/NAME.
link_programs() {
  local folder=$1 name root dependencies options objects crate
  mkdir -p "$folder/programs"
  while read -r name root dependencies; do
    echo "  $name"
    mapfile -t options < <(told "$name" crates/swarmops-cli "$folder" | tr ' ' '\n')
    # shellcheck disable=SC2086  # The dependencies are words.
    compile "$folder/programs" "$name" "$root" "${options[@]}" -- $dependencies
    objects=()
    # shellcheck disable=SC2086
    for crate in $(closure $dependencies); do
      objects+=("$(where "$folder/programs" "$crate")/$crate.object")
    done
    link "$folder/programs" "$name" "${objects[@]}" "$folder/programs/$name.object"
  done < <(programs)
}

echo "compiling"
while read -r name root dependencies; do
  echo "  $name"
  # shellcheck disable=SC2086  # The dependencies are words.
  compile_line "$out" "$name" "$root" $dependencies
done < <(crates)

if [ -n "${PROGRAMS_ONLY:-}" ]; then
  echo "linking"
  link_programs "$out"
  echo "built with Rattle, with no proofs: $(crates | wc -l) crates, the programs alone"
  exit 0
fi

echo "compiling with the test hooks"
mkdir -p "$out/hooks"
while read -r name root dependencies; do
  # Those that have the hooks, and those above one that has.
  [ -n "$(closure "$name" | grep -xFf <(hooks) || true)" ] || continue
  echo "  $name"
  # shellcheck disable=SC2086
  compile_line "$out/hooks" "$name" "$root" $dependencies
done < <(crates)

echo "linking"
link_programs "$out"
echo "linking with the test hooks"
link_programs "$out/hooks"

# run_benches: each bench of `benches`, linked into OUT/benches and run once with `--test`, as
# `cargo test --benches` runs it: each of its benchmarks runs its routine once, between
# `Testing ID` and `Success`. A bench that fails, ends late or runs no benchmark stops the build.
run_benches() {
  local folder=$out/benches name package dependencies options objects crate log tested passed
  mkdir -p "$folder" "${SWARMOPS_BENCH_DIR:=$out/bench}"
  export SWARMOPS_BENCH_DIR
  while read -r name package dependencies; do
    echo "  $name"
    mapfile -t options < <(told "$name" "$package" "$out" | tr ' ' '\n')
    # shellcheck disable=SC2086  # The dependencies are words.
    compile "$folder" "$name" "$package/benches/$name.rs" "${options[@]}" -- $dependencies
    objects=()
    # shellcheck disable=SC2086
    for crate in $(closure $dependencies); do
      objects+=("$(where "$folder" "$crate")/$crate.object")
    done
    link "$folder" "$name" "${objects[@]}" "$folder/$name.object"
    log=$folder/$name.log
    if ! timeout "${BENCH_SECONDS:-10800}" "$folder/$name" --test >"$log" 2>&1; then
      sed "s/^/    /" "$log" >&2
      echo "error: the bench $name failed or did not end in time" >&2
      exit 1
    fi
    tested=$(grep -c '^Testing ' "$log" || true)
    passed=$(grep -cx 'Success' "$log" || true)
    if [ "$tested" -eq 0 ] || [ "$tested" -ne "$passed" ]; then
      sed "s/^/    /" "$log" >&2
      echo "error: the bench $name ran $tested benchmarks and $passed passed" >&2
      exit 1
    fi
    grep '^Testing ' "$log" | sed "s/^Testing /    ok /"
  done < <(benches)
}

echo "testing"
while read -r name root manifest dependencies; do
  echo "  $name"
  # shellcheck disable=SC2086
  run_tests "$name" "$root" "$manifest" $dependencies
done < <(tests)
echo "running the benches once"
run_benches
echo "built with Rattle, with no proofs: $(crates | wc -l) crates, $(tests | wc -l) sets of tests, $(benches | wc -l) benches"
