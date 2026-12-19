#!/usr/bin/env bash
# Builds with Rattle, with no proofs, every crate of the first list below, and runs the tests of
# the second. It takes no crate from crates.io and no build system: it calls the compiler once
# per step, as Rattle's own bootstrap does.
#
#   RATTLE=<checkout>/rattle rattle/build.sh [OUT]
#
# RATTLE is the `rattle` folder of a checkout of https://github.com/anthropics/rattle whose
# `bootstrap.sh` has run: it holds the compiler (`build/rattle`) and the standard library that
# compiler was built with (`build/stage5`). OUT is where the results go (default: a temporary
# folder, removed at the end). x86-64 Linux only, as Rattle is.
set -euo pipefail

cd "$(dirname "$0")/.."
: "${RATTLE:?set RATTLE to the rattle folder of a bootstrapped checkout}"
[ -x "$RATTLE/build/rattle" ] || { echo "error: $RATTLE/build/rattle is no executable" >&2; exit 1; }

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

# NAME ROOT DEPENDENCY.., a crate after those it depends on. A shim has the name of the crate it
# stands in for.
crates() {
  cat <<'EOF'
blake3 rattle/shims/blake3/src/lib.rs
hex rattle/shims/hex/src/lib.rs
imara_diff rattle/shims/imara-diff/src/lib.rs
base64 rattle/shims/base64/src/lib.rs
crc32fast rattle/shims/crc32fast/src/lib.rs
getrandom rattle/shims/getrandom/src/lib.rs
libc rattle/shims/libc/src/lib.rs
uuid rattle/shims/uuid/src/lib.rs
rayon rattle/shims/rayon/src/lib.rs
tempfile rattle/shims/tempfile/src/lib.rs
proptest rattle/shims/proptest/src/lib.rs
swarmops_expand rattle/expand/src/lib.rs
swarmops_core crates/swarmops-core/src/lib.rs blake3 hex
swarmops_merge crates/swarmops-merge/src/lib.rs swarmops_core imara_diff
EOF
}

# NAME ROOT MANIFEST DEPENDENCY.., the tests that run: the crate ROOT again with its tests kept,
# under the name NAME. With the name of a crate above, they are that crate's unit tests; else
# ROOT is a file of tests. MANIFEST is what `env!("CARGO_MANIFEST_DIR")` gives it, or `-`.
tests() {
  cat <<'EOF'
swarmops_core crates/swarmops-core/src/lib.rs - blake3 hex
swarmops_merge crates/swarmops-merge/src/lib.rs - swarmops_core imara_diff proptest
core_tests crates/swarmops-core/tests/all.rs crates/swarmops-core swarmops_core blake3 hex proptest
proptest_tests rattle/shims/proptest/tests/invariants.rs - proptest
swarmops_expand rattle/expand/src/lib.rs -
EOF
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

# below FOLDER DEPENDENCY..: the options that name the interfaces of the library and of those
# crates, the crates' in `out` unless FOLDER has them.
below() {
  local folder=$1 crate
  shift
  for crate in "${library[@]}"; do
    echo "--interface $RATTLE/build/stage5/$crate.interface"
    echo "--codegen-interface $RATTLE/build/stage5/$crate.codegen-interface"
  done
  for crate; do
    [ -e "$folder/$crate.interface" ] || folder=$out
    echo "--interface $folder/$crate.interface"
    echo "--codegen-interface $folder/$crate.codegen-interface"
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
  step "$folder" object "$name" "${options[@]}" --baseline "${interfaces[@]}" "$root"
}

# link FOLDER NAME OBJECT..: an executable FOLDER/NAME of those objects and the library's.
link() {
  local folder=$1 name=$2 objects=() crate
  shift 2
  for crate in "${library[@]}"; do objects+=("$RATTLE/build/stage5/$crate.object"); done
  step "$folder" link "$name" --unproved "${objects[@]}" "$@" 2>&1 | sed '/no theorem covers it/d' >&2
  mv --no-target-directory "$folder/$name.link" "$folder/$name"
  chmod +x "$folder/$name"
}

# run_tests NAME ROOT MANIFEST DEPENDENCY..: one line of `tests`, each test in a process of its
# own under Rattle's harness.
run_tests() {
  local name=$1 root=$2 manifest=$3 tests=$out/tests-$1 options=(--tests) interfaces objects=() crate
  shift 3
  [ "$manifest" = - ] || options+=(--env "$name/CARGO_MANIFEST_DIR=$PWD/$manifest")
  mkdir -p "$tests"
  mapfile -t interfaces < <(below "$out" "$@" | tr ' ' '\n')
  step "$tests" test-list "$name" "${options[@]}" "${interfaces[@]}" "$root"
  compile "$tests" "$name" "$root" "${options[@]}" -- "$@"
  compile "$tests" harness "$RATTLE/bazel/harness/plain.rt" -- "$name"
  for crate in $(closure "$@"); do objects+=("$out/$crate.object"); done
  link "$tests" harness "${objects[@]}" "$tests/$name.object" "$tests/harness.object"
  # The second harness is the one for tests with `io` clauses: these crates have none.
  bash "$RATTLE/bazel/run_tests.sh" "$tests/harness" "$tests/harness" "$tests/$name.test-list" |
    grep -v '^ok ' | sed "s/^/    /"
}

echo "compiling"
while read -r name root dependencies; do
  echo "  $name"
  # shellcheck disable=SC2086  # The dependencies are words.
  compile "$out" "$name" "$root" -- $dependencies
done < <(crates)

# Rattle has no procedural macros: the crates that derive are compiled from a copy of their
# sources in which rattle/expand has written the derives out.
echo "expanding"
compile "$out" expand rattle/expand/src/main.rs -- swarmops_expand
link "$out" expand "$out/swarmops_expand.object" "$out/expand.object"
"$out/expand" --tree crates "$out/expanded/crates" | sed "s/^/  /"

echo "testing"
while read -r name root manifest dependencies; do
  echo "  $name"
  # shellcheck disable=SC2086
  run_tests "$name" "$root" "$manifest" $dependencies
done < <(tests)
echo "  not run: crates/swarmops-merge/tests/all.rs, which needs serde_json and diffy"
echo "built with Rattle, with no proofs: $(crates | wc -l) crates, $(tests | wc -l) sets of tests"
