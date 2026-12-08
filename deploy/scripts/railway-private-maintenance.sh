#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/railway-private-command.sh"
environment="${1:?Maintenance environment is required}"
command="${2:?Maintenance command is required}"
[[ "$#" == 2 ]]
case "$command" in
  plan|verify) private_command=railway_private_read ;;
  apply|reset-preview) private_command=railway_private_write ;;
  *) echo 'Unsupported private maintenance command.' >&2; exit 2 ;;
esac
if [[ "$command" == reset-preview ]]; then
  [[ -n "${SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID:-}" && "$environment" == "$SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID" ]] || {
    echo 'Preview database reset applies only to the preview environment.' >&2; exit 2; }
  [[ -n "${RAILWAY_TOKEN:-}" && -z "${RAILWAY_API_TOKEN:-}" ]] || {
    echo 'Preview database reset requires only a preview-scoped RAILWAY_TOKEN.' >&2; exit 2; }
  printf '%s\n' \
    'BEGIN;' \
    "SET LOCAL lock_timeout = '15s';" \
    "SET LOCAL statement_timeout = '120s';" \
    'DROP SCHEMA public CASCADE;' \
    'CREATE SCHEMA public;' \
    'COMMIT;' | "$private_command" "$environment" sh -ceu 'exec psql "$DATABASE_URL" -X -v ON_ERROR_STOP=1' >/dev/null
  exit 0
fi
if [[ -n "${SCOPE_ROLE_GRANTS_SQL:-}" ]]; then
  [[ -n "${SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID:-}" && "$environment" == "$SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID" ]] || {
    echo 'Prepared role grants apply only to the preview environment.' >&2; exit 2; }
  grants() { cat -- "$SCOPE_ROLE_GRANTS_SQL"; }
else
  grants() { node deploy/postgres/runtime-roles.mjs --grants-only; }
fi
binary="${SCOPE_MAINTENANCE_BINARY:-./target/release/scope-maintenance}"
prepared="${SCOPE_PREPARED_RELEASE_PATH:?Prepared release manifest is required}"
node "$(dirname "${BASH_SOURCE[0]}")/railway-artifact.mjs" verify-maintenance "$prepared" "$binary" >/dev/null
digest="$(jq -er '.maintenanceSha256' "$prepared")"
manifest="${SCOPE_DEPLOYMENT_MANIFEST:-.github/deployment-services.json}"
lock="$(jq -er '.releasePolicy.migrationLockTimeoutSeconds | select(type == "number" and . > 0 and floor == .)' "$manifest")"
statement="$(jq -er '.releasePolicy.migrationStatementTimeoutSeconds | select(type == "number" and . > 0 and floor == .)' "$manifest")"
"$private_command" "$environment" sh -ceu '
  umask 077
  directory=$(mktemp -d /tmp/scope-maintenance.XXXXXXXX)
  trap '\''rm -rf -- "$directory"'\'' EXIT
  trap "exit 1" HUP INT TERM
  cat > "$directory/scope-maintenance"
  printf "%s  %s\n" "$1" "$directory/scope-maintenance" | sha256sum --check --status
  chmod 0700 "$directory/scope-maintenance"
  export SCOPE_DATA_DIR="$directory/data"
  export SCOPE_MIGRATION_LOCK_TIMEOUT_SECONDS="$3"
  export SCOPE_MIGRATION_STATEMENT_TIMEOUT_SECONDS="$4"
  "$directory/scope-maintenance" "$2"
' scope-maintenance "$digest" "$command" "$lock" "$statement" < "$binary"
if [[ "$command" == apply ]]; then
  grants | railway_private_write "$environment" sh -ceu 'exec psql "$DATABASE_URL" -X -v ON_ERROR_STOP=1' >/dev/null
fi
