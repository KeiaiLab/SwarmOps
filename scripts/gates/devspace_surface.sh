#!/bin/sh
# devspace.yaml surface gate (CONTRIBUTING.md) — `just check` and ci.yml job dev-check call it. The dev plane lives in
# the production namespace as the helm release swarmops-dev, its pods labelled keiailab.dev/plane=dev. DevSpace
# deploys, attaches and purges that release and those pods only; the production objects in the same namespace are
# never a target. The chart guard (swarmops.devNamespaceGuard) holds the deploy side against CLI overrides; attach
# targets, selectors and purge are not helm's business, so this gate is their only check.
#   ① top-level keys equal an allow-list (an unknown surface such as images: or hooks: turns it red)
#   ② DEV_NAMESPACE = swarmops, and values-dev.yaml's dev.namespace is that same name
#   ③ deploy target = exactly one deployment, release swarmops-dev, in ${DEV_NAMESPACE}, values-dev.yaml only
#   ④ every attach target names ${DEV_NAMESPACE} and selects name swarmops-dev + keiailab.dev/plane: dev
#   ⑤ commands: every -n/--namespace is ${DEV_NAMESPACE}, every -l selector carries keiailab.dev/plane=dev, no direct
#      kubectl (scripts/dev-copy-back.sh selects plane=dev itself); purge removes release swarmops-dev only
#   ⑥ the dev and purge pipelines check the target context and namespace first
set -eu

DS=${1:-devspace.yaml}
DEV_VALUES=${2:-packaging/helm/swarmops-dev/values-dev.yaml}
COPY_BACK=${3:-scripts/dev-copy-back.sh}
TOPLEVEL="commands deployments dev name pipelines vars version"
RELEASE=swarmops-dev

fatal() { echo "FATAL(devspace): $*"; exit 1; }
block() { awk -v k="^$1:" '$0 ~ k {f = 1; next} f && /^[a-zA-Z]/ {f = 0} f' "$DS"; }
targets() { grep -cE '^  [A-Za-z][A-Za-z0-9_.-]*:' || true; }
pipeline() { awk -v k="^  $1:" '$0 ~ k {f = 1; next} f && /^  [a-z]/ {f = 0} f' "$DS"; }

[ -s "$DS" ] || fatal "$DS is missing"
[ -s "$DEV_VALUES" ] || fatal "$DEV_VALUES is missing"
[ -s "$COPY_BACK" ] || fatal "$COPY_BACK is missing"

# ①
keys=$(grep -E '^[a-zA-Z]' "$DS" | cut -d: -f1 | sort -u | tr '\n' ' ' | sed 's/ $//')
[ "$keys" = "$TOPLEVEL" ] || fatal "top-level keys [$keys] != [$TOPLEVEL]"

# ②
dev=$(awk '/^[[:space:]]+DEV_NAMESPACE:/ {print $2; exit}' "$DS")
vdev=$(awk '/^dev:/ {f = 1; next} f && /^[a-zA-Z]/ {f = 0} f && /^  namespace:/ {print $2; exit}' "$DEV_VALUES")
[ "$dev" = swarmops ] || fatal "DEV_NAMESPACE is [$dev], expected swarmops"
[ "$vdev" = "$dev" ] || fatal "values-dev.yaml dev.namespace [$vdev] != DEV_NAMESPACE [$dev]"

# ③
dep=$(block deployments)
n=$(printf '%s\n' "$dep" | targets)
[ "$n" = 1 ] || fatal "$n deployment targets — exactly one (release $RELEASE)"
printf '%s\n' "$dep" | grep -qE "^  $RELEASE:\$" || fatal "the deployment target is not $RELEASE"
printf '%s\n' "$dep" | grep -qx "      releaseName: $RELEASE" || fatal "the deployment's releaseName is not $RELEASE"
printf '%s\n' "$dep" | grep -qF 'namespace: ${DEV_NAMESPACE}' || fatal "the deployment does not name \${DEV_NAMESPACE}"
[ "$(printf '%s\n' "$dep" | grep -c 'namespace:' || true)" = 1 ] || fatal "the deployment names more than one namespace"
printf '%s\n' "$dep" | grep -qF 'valuesFiles: [./packaging/helm/swarmops-dev/values-dev.yaml]' ||
  fatal "the deployment does not use values-dev.yaml only"

# ④
att=$(block dev)
a=$(printf '%s\n' "$att" | targets)
a_ns=$(printf '%s\n' "$att" | grep -c 'namespace:' || true)
a_dev=$(printf '%s\n' "$att" | grep -cF 'namespace: ${DEV_NAMESPACE}' || true)
a_name=$(printf '%s\n' "$att" | grep -cx "      app.kubernetes.io/name: $RELEASE" || true)
a_plane=$(printf '%s\n' "$att" | grep -cx '      keiailab.dev/plane: dev' || true)
a_sel=$(printf '%s\n' "$att" | grep -c 'labelSelector:' || true)
{ [ "$a" -gt 0 ] && [ "$a_ns" = "$a" ] && [ "$a_dev" = "$a" ]; } ||
  fatal "$a attach targets, $a_dev name \${DEV_NAMESPACE} ($a_ns namespace lines)"
{ [ "$a_sel" = "$a" ] && [ "$a_name" = "$a" ] && [ "$a_plane" = "$a" ]; } ||
  fatal "$a attach targets, $a_name select name $RELEASE and $a_plane select keiailab.dev/plane: dev"

# ⑤
! grep -v '^[[:space:]]*#' "$DS" | grep -qF '${NAMESPACE}' || fatal "\${NAMESPACE} is referenced — the only namespace variable is \${DEV_NAMESPACE}"
cmds=$(block commands)
bad=$(printf '%s\n' "$cmds" | grep -oE '(-n|--namespace)[ =][^ ]+' | grep -vF '${DEV_NAMESPACE}' || true)
[ -z "$bad" ] || fatal "commands target a namespace other than \${DEV_NAMESPACE}: $bad"
bad=$(printf '%s\n' "$cmds" | grep -oE '(-l|--selector)[ =][^ ]+' | grep -vE '[ =,]keiailab\.dev/plane=dev(,|$)' || true)
[ -z "$bad" ] || fatal "commands select pods without keiailab.dev/plane=dev: $bad"
n_enter=$(printf '%s\n' "$cmds" | grep -c 'devspace enter' || true)
n_l=$(printf '%s\n' "$cmds" | grep 'devspace enter' | grep -cE '(-l|--selector)[ =]' || true)
[ "$n_enter" = "$n_l" ] || fatal "$n_enter devspace enter calls, $n_l pick their pod by a plane=dev selector"
! printf '%s\n' "$cmds" | grep -qE '(^|[^-])kubectl ' || fatal "commands call kubectl directly — go through devspace enter / $COPY_BACK"
! printf '%s\n' "$cmds" | grep -qE 'helm (uninstall|delete)' || fatal "commands call helm uninstall — purge goes through the purge pipeline"
grep -q -- '-l "keiailab.dev/plane=dev,' "$COPY_BACK" || fatal "$COPY_BACK does not select its pod by keiailab.dev/plane=dev"
! grep -qE '(^|[^-])kubectl .*(delete|apply|patch|scale|rollout)' "$COPY_BACK" || fatal "$COPY_BACK changes cluster objects"
purge=$(pipeline purge)
pd=$(printf '%s\n' "$purge" | grep -E 'purge_deployments' | sed 's/^[[:space:]]*//' || true)
[ "$pd" = "purge_deployments $RELEASE" ] || fatal "purge removes [$pd] — it must be purge_deployments $RELEASE only"

# ⑥
for p in dev purge; do
  body=$(pipeline "$p")
  printf '%s\n' "$body" | grep -qF '"${DEVSPACE_CONTEXT}" != "${TARGET_CONTEXT}"' &&
    printf '%s\n' "$body" | grep -qF '"${DEVSPACE_NAMESPACE}" != "${DEV_NAMESPACE}"' ||
    fatal "pipeline $p does not check the target context and namespace first"
done

echo "devspace surface OK (release $RELEASE, $a attach targets, plane=dev in $dev)"
