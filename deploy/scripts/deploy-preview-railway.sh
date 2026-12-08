#!/usr/bin/env bash
set -euo pipefail

manifest_path="${SCOPE_DEPLOYMENT_MANIFEST:-.github/deployment-services.json}"
maintenance_binary="${SCOPE_MAINTENANCE_BINARY:?SCOPE_MAINTENANCE_BINARY is required}"
prepared_release="${SCOPE_PREPARED_RELEASE_PATH:?SCOPE_PREPARED_RELEASE_PATH is required}"
preview_environment_id="${SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID:?SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID is required}"
source_sha="${SCOPE_DEPLOYMENT_SOURCE_SHA:?SCOPE_DEPLOYMENT_SOURCE_SHA is required}"
[[ "$source_sha" =~ ^[0-9a-f]{40}$ ]] || { echo 'A full source revision is required.' >&2; exit 2; }

if [[ -z "${RAILWAY_TOKEN:-}" || -n "${RAILWAY_API_TOKEN:-}" ]]; then
  echo "Preview deployment requires only a preview-scoped RAILWAY_TOKEN." >&2
  exit 1
fi

project_id="$(jq -er '.railway.projectId' "$manifest_path")"
production_environment_id="$(jq -er '.environments.production.environmentId' "$manifest_path")"
staging_environment_id="$(jq -er '.environments.staging.environmentId' "$manifest_path")"
if [[ ! "$preview_environment_id" =~ ^[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}$ ||
  "$preview_environment_id" == "$production_environment_id" ||
  "$preview_environment_id" == "$staging_environment_id" ]]; then
  echo "Preview environment must be an explicit ID distinct from production and staging." >&2
  exit 1
fi

node deploy/scripts/railway-artifact.mjs validate "$prepared_release" "$source_sha" \
  media-api media-worker api web >/dev/null
node deploy/scripts/railway-artifact.mjs verify-maintenance "$prepared_release" "$maintenance_binary" >/dev/null

evidence_dir="$(mktemp -d)"
plan_stderr="$(mktemp)"
trap 'rm -rf "$evidence_dir" "$plan_stderr"' EXIT

run_maintenance() {
  bash deploy/scripts/railway-private-maintenance.sh "$preview_environment_id" "$1"
}
plan_status=0
run_maintenance plan >/dev/null 2>"$plan_stderr" || plan_status=$?
cat "$plan_stderr" >&2
if [[ "$plan_status" != 0 ]]; then
  if grep -Fq 'Scope metadata migration ledger is not a canonical prefix:' "$plan_stderr"; then
    echo "Preview migration ledger diverged from this branch; resetting disposable preview schema." >&2
    run_maintenance reset-preview
    run_maintenance plan >/dev/null
  else
    exit "$plan_status"
  fi
fi
run_maintenance apply
run_maintenance verify

export RAILWAY_PROJECT_ID="$project_id"
export SCOPE_RAILWAY_ENVIRONMENT_ID="$preview_environment_id"

for component in media-api media-worker api web; do
  service="$(jq -er --arg component "$component" '.services[$component].id' "$manifest_path")"
  export SCOPE_DEPLOYMENT_COMPONENT="$component"
  export SCOPE_DEPLOYMENT_EVIDENCE_PATH="$evidence_dir/$component.jsonl"
  if [[ "$component" == media-worker ]]; then
    node deploy/scripts/deploy-railway-image.mjs configure-registry "$service"
    node deploy/scripts/deploy-railway-image.mjs "$service" \
      "$(jq -er '.components["media-worker"].image' "$prepared_release")"
  else
    bash deploy/scripts/deploy-railway.sh "$service"
  fi
done
