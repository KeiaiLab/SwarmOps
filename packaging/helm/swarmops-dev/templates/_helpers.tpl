{{/* The dev plane boundary. The dev plane lives inside the production namespace and is told apart from the
     production workload by release name, labels and a ServiceAccount. A devspace or helm flag can be overridden by
     a person; a helm `fail` cannot, so the chart carries it.
       · dev values render only into dev.namespace — the production namespace (swarmops)
       · dev values need a release name ending in -dev (never the production release)
       · production values never render under a -dev release name (a dev release never grows the production fleet)
     Called from templates/dev-guard.yaml so it runs even when a render has no objects of its own. */}}
{{- define "swarmops.devSuffix" -}}-dev{{- end -}}

{{- define "swarmops.devNamespaceGuard" -}}
{{- $dev := .Values.dev.namespace -}}
{{- $suffix := include "swarmops.devSuffix" . -}}
{{- if $dev -}}
  {{- if ne .Release.Namespace $dev -}}
    {{- fail (printf "the dev overlay renders only into %s (release namespace is %s)" $dev .Release.Namespace) -}}
  {{- end -}}
  {{- if not (hasSuffix $suffix .Release.Name) -}}
    {{- fail (printf "the dev overlay needs a release name ending in %s (got %s) — it must not replace the production release" $suffix .Release.Name) -}}
  {{- end -}}
{{- else if hasSuffix $suffix .Release.Name -}}
  {{- fail (printf "production values cannot render under the dev release name %s — a -dev release takes values-dev.yaml only" .Release.Name) -}}
{{- end -}}
{{- end -}}

{{/* Dev plane pods: their own name label (the production selectors and Services never match it) and the plane label
     the isolation policy and devspace select on. */}}
{{- define "swarmops.dev.labels" -}}
app.kubernetes.io/name: swarmops-dev
app.kubernetes.io/component: dev
keiailab.dev/plane: dev
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ .Chart.Name }}-{{ .Chart.Version }}
{{- end -}}

{{- define "swarmops.dev.selector" -}}
app.kubernetes.io/name: swarmops-dev
app.kubernetes.io/component: dev
keiailab.dev/plane: dev
{{- end -}}
