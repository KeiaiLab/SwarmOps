#!/bin/sh
# The dev chart's namespace guard and the devspace.yaml surface gate, offline (ci.yml job dev-check, `just dev-check`).
# A missing helm fails. Each case must pass or fail as stated; a guard that stops failing turns this red.
set -eu
cd "$(dirname "$0")/.."
command -v helm >/dev/null || { echo "FATAL: helm is not installed"; exit 1; }
chart=packaging/helm/swarmops-dev
dev=$chart/values-dev.yaml
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
export HELM_CACHE_HOME="$tmp/c" HELM_CONFIG_HOME="$tmp/f" HELM_DATA_HOME="$tmp/d"
fail=0
ok()   { if "$@" >"$tmp/out" 2>&1; then echo "ok    $*"; else echo "FAIL  (should pass) $*"; cat "$tmp/out"; fail=1; fi; }
must() { want=$1; shift
         if "$@" >"$tmp/out" 2>&1; then echo "FAIL  (should fail) $*"; fail=1
         elif grep -qF "$want" "$tmp/out"; then echo "ok    refused: $*"
         else echo "FAIL  (wrong refusal, want '$want') $*"; cat "$tmp/out"; fail=1; fi; }
r() { helm template swarmops-dev "$chart" "$@"; }
rp() { helm template swarmops "$chart" "$@"; }
# one document of the dev render, picked by kind and name
doc() { r -n swarmops -f "$dev" | awk -v k="$1" -v n="$2" 'BEGIN{RS="\n---\n"} $0 ~ "(^|\n)kind: "k"\n" && $0 ~ "\n  name: "n"\n" {print}'; }

# the dev render: guard passes, and the objects are the ones the overlay owns, in the production namespace
ok r -n swarmops -f "$dev"
kinds=$(r -n swarmops -f "$dev" | awk '/^kind:/ {print $2}' | sort | tr '\n' ' ')
[ "$kinds" = "CiliumNetworkPolicy CiliumNetworkPolicy Deployment ExternalSecret PersistentVolumeClaim PersistentVolumeClaim PersistentVolumeClaim ServiceAccount " ] ||
  { echo "FAIL  dev render kinds: $kinds"; fail=1; }
r -n swarmops -f "$dev" | grep -q 'livenessProbe\|readinessProbe\|startupProbe' && { echo "FAIL  dev pod has a probe"; fail=1; }
out=$(r -n swarmops -f "$dev")
has() { printf '%s\n' "$out" | grep -qF -- "$1" || { echo "FAIL  dev render lacks: $1"; fail=1; }; }
hasnt() { ! printf '%s\n' "$out" | grep -qF -- "$1" || { echo "FAIL  dev render has: $1"; fail=1; }; }
has 'claimName: swarmops-dev-target'
has 'claimName: swarmops-dev-cargo'
has 'claimName: swarmops-dev-archive'
# apart from the production workload: its own name, plane label, ServiceAccount without a token
has 'keiailab.dev/plane: dev'
has 'serviceAccountName: swarmops-dev'
has 'app.kubernetes.io/name: swarmops-dev'
! printf '%s\n' "$out" | grep -qxE '[[:space:]]*app.kubernetes.io/name: swarmops' ||
  { echo "FAIL  dev render carries the production name label"; fail=1; }
# the one mention of swarmops-server is the deny's target
[ "$(printf '%s\n' "$out" | grep -cF 'name: swarmops-server')" = 1 ] || { echo "FAIL  dev render names swarmops-server other than as the deny target"; fail=1; }
[ "$(doc ServiceAccount swarmops-dev | grep -c 'automountServiceAccountToken: false')" = 1 ] || { echo "FAIL  ServiceAccount mounts a token"; fail=1; }
# the e122 toleration, the PVC classes and sizes survive
has 'key: keiailab.dev/dedicated'
has 'value: restartable'
for want in 'storage: 200Gi' 'storage: 40Gi' 'storageClassName: ceph-rbd' 'storageClassName: nas-nfs'; do has "$want"; done
# every namespaced object lands in the release namespace, none names another by metadata.namespace
hasnt 'namespace: swarmops-dev'
# every Secret, ConfigMap and PVC the dev pod references starts with swarmops-dev (no allow-list)
refs=$(printf '%s\n' "$out" | grep -oE '(claimName|secretName|configMapName): [a-z0-9-]+|secretKeyRef: \{name: [a-z0-9-]+|configMapKeyRef: \{name: [a-z0-9-]+|secretRef: \{name: [a-z0-9-]+' | awk '{print $NF}' | sort -u)
[ -n "$refs" ] || { echo "FAIL  dev pod references no Secret/ConfigMap/PVC"; fail=1; }
for n in $refs; do case "$n" in swarmops-dev*) ;; *) echo "FAIL  dev pod references $n"; fail=1 ;; esac; done
has 'name: swarmops-dev-sccache'
# isolation: a deny policy on the plane label, every port of the production pods, no allow (and no default deny of egress added)
iso=$(doc CiliumNetworkPolicy swarmops-dev-isolation)
[ -n "$iso" ] || { echo "FAIL  no swarmops-dev-isolation policy"; fail=1; }
printf '%s\n' "$iso" | grep -qF 'keiailab.dev/plane: dev' || { echo "FAIL  isolation does not select the dev plane"; fail=1; }
printf '%s\n' "$iso" | grep -qF 'egressDeny:' || { echo "FAIL  isolation has no egressDeny"; fail=1; }
printf '%s\n' "$iso" | grep -qF 'app.kubernetes.io/name: swarmops-server' || { echo "FAIL  isolation does not deny swarmops-server"; fail=1; }
printf '%s\n' "$iso" | grep -qF 'k8s:io.kubernetes.pod.namespace: swarmops' || { echo "FAIL  isolation does not name the namespace"; fail=1; }
[ "$(printf '%s\n' "$iso" | awk '/^  egressDeny:/ {f=1} f' | grep -c 'toEndpoints:')" = 1 ] || { echo "FAIL  isolation deny has more than one peer"; fail=1; }
printf '%s\n' "$iso" | grep -qE 'toPorts|port:' && { echo "FAIL  isolation excepts a port"; fail=1; }
printf '%s\n' "$iso" | grep -qE '^  (egress|ingress):' && { echo "FAIL  isolation carries an allow rule"; fail=1; }
# the pod's own policy: nothing comes in
pol=$(doc CiliumNetworkPolicy swarmops-dev)
printf '%s\n' "$pol" | grep -qE '^  enableDefaultDeny:$' || { echo "FAIL  dev pod policy has no enableDefaultDeny"; fail=1; }
[ "$(printf '%s\n' "$pol" | awk '/^  enableDefaultDeny:/ {f=1; next} f && /^    ingress:/ {print $2; exit}')" = true ] || { echo "FAIL  enableDefaultDeny.ingress is not true"; fail=1; }
[ "$(printf '%s\n' "$pol" | awk '/^  enableDefaultDeny:/ {f=1; next} f && /^    egress:/ {print $2; exit}')" = false ] || { echo "FAIL  enableDefaultDeny.egress is not false"; fail=1; }
printf '%s\n' "$pol" | grep -qE '^  ingress:' && { echo "FAIL  dev pod policy has an ingress allow rule"; fail=1; }
# the bucket egress allow is unchanged: the RGW pods on 8080
printf '%s\n' "$pol" | grep -qF 'rook_object_store: keiailab-rgw' || { echo "FAIL  RGW egress allow missing"; fail=1; }
printf '%s\n' "$pol" | grep -qF 'egressDeny' && { echo "FAIL  dev pod policy mixes in the deny"; fail=1; }
# the dev values only render into the production namespace, under a -dev release name
must "renders only into swarmops" r -n swarmops-dev -f "$dev"
must "renders only into swarmops" r -n default -f "$dev"
must "renders only into swarmops" r -n other-dev -f "$dev"
must "release name ending in -dev" rp -n swarmops -f "$dev"
# production values under a -dev release name
must "cannot render under the dev release name" r -n swarmops
must "cannot render under the dev release name" r -n other
# production values under a production release name render nothing, in any namespace
[ -z "$(rp -n swarmops | grep '^kind:' || true)" ] || { echo "FAIL  production render is not empty"; fail=1; }
[ -z "$(rp -n swarmops-dev | grep '^kind:' || true)" ] || { echo "FAIL  production render is not empty"; fail=1; }
ok helm lint "$chart" -f "$dev" --namespace swarmops

# the surface gate: this file passes, and each broken copy is refused
ok sh scripts/gates/devspace_surface.sh devspace.yaml "$dev"
sed 's/^name: swarmops/images: {}\nname: swarmops/' devspace.yaml | awk '{gsub(/\\n/, "\n")} 1' >"$tmp/ds1.yaml"
must "top-level keys" sh scripts/gates/devspace_surface.sh "$tmp/ds1.yaml" "$dev"
sed '/^deployments:/,/^dev:/ s/namespace: \${DEV_NAMESPACE}/namespace: default/' devspace.yaml >"$tmp/ds2.yaml"
must "does not name" sh scripts/gates/devspace_surface.sh "$tmp/ds2.yaml" "$dev"
sed '/^dev:/,/^commands:/ s/namespace: \${DEV_NAMESPACE}/namespace: ${NAMESPACE}/' devspace.yaml >"$tmp/ds3.yaml"
must "attach targets" sh scripts/gates/devspace_surface.sh "$tmp/ds3.yaml" "$dev"
sed 's/-n \${DEV_NAMESPACE} -l/-n default -l/' devspace.yaml >"$tmp/ds4.yaml"
must "other than" sh scripts/gates/devspace_surface.sh "$tmp/ds4.yaml" "$dev"
sed 's/"\${DEVSPACE_NAMESPACE}" != "\${DEV_NAMESPACE}"/true/' devspace.yaml >"$tmp/ds5.yaml"
must "does not check" sh scripts/gates/devspace_surface.sh "$tmp/ds5.yaml" "$dev"
printf '  shell:\n    command: "kubectl -n ${DEV_NAMESPACE} exec x"\n' | cat devspace.yaml - >"$tmp/ds6.yaml"
must "kubectl directly" sh scripts/gates/devspace_surface.sh "$tmp/ds6.yaml" "$dev"
sed 's/purge_deployments swarmops-dev/purge_deployments --all/' devspace.yaml >"$tmp/ds7.yaml"
must "purge removes" sh scripts/gates/devspace_surface.sh "$tmp/ds7.yaml" "$dev"
sed 's/keiailab.dev\/plane=dev,//' devspace.yaml >"$tmp/ds8.yaml"
must "without keiailab.dev/plane=dev" sh scripts/gates/devspace_surface.sh "$tmp/ds8.yaml" "$dev"
sed '/keiailab.dev\/plane: dev/d' devspace.yaml >"$tmp/ds9.yaml"
must "select name swarmops-dev" sh scripts/gates/devspace_surface.sh "$tmp/ds9.yaml" "$dev"
sed 's/-l "keiailab.dev\/plane=dev,/-l "/' scripts/dev-copy-back.sh >"$tmp/cb.sh"
must "does not select its pod" sh scripts/gates/devspace_surface.sh devspace.yaml "$dev" "$tmp/cb.sh"

[ "$fail" = 0 ] && echo "dev chart and devspace surface: all cases hold" || exit 1
