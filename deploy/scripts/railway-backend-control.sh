#!/usr/bin/env bash

validate_production_target() {
  local status_json services_json environment_config_json
  status_json="$(railway status "${railway_scope[@]}" --json)"
  services_json="$(railway service list "${railway_scope[@]}" --json)"
  environment_config_json="$(railway environment config --environment "$environment" --json)"
  RAILWAY_STATUS_JSON="$status_json" RAILWAY_SERVICES_JSON="$services_json" \
    RAILWAY_ENVIRONMENT_CONFIG_JSON="$environment_config_json" \
    node deploy/scripts/railway-production-target.mjs
}

service_state_field() {
  local services_json
  services_json="$(railway service list "${railway_scope[@]}" --json)"
  jq -r --arg service "$1" --arg field "$2" '
    first(.[] | select(.id == $service or .name == $service))
    | {running: (.replicas.running // 0), id: (.deploymentId // "")}[$field]
  ' <<< "$services_json"
}

running_replicas() {
  service_state_field "$1" running || true
}

service_has_deployment_history() {
  local deployments_json
  deployments_json="$(railway_read deployment list "${railway_scope[@]}" --service "$1" --limit 1 --json)" || return $?
  jq -er 'if type == "array" then (if length > 0 then 1 else 0 end)
    else error("Railway deployment inventory must be an array.") end' <<< "$deployments_json"
}

deployment_id() {
  local id
  id="$(service_state_field "$1" id)"
  if [[ -z "$id" ]]; then
    echo "Railway service $1 has no active deployment to control." >&2
    return 1
  fi
  printf '%s\n' "$id"
}

deployment_action() {
  local action="$1"
  local service_name="$2"
  local expected_deployment_id="${3:-}"
  local id request response
  id="$(deployment_id "$service_name")"
  if [[ -n "$expected_deployment_id" && "$id" != "$expected_deployment_id" ]]; then
    echo "Refusing to $action $service_name: active deployment $id does not match expected deployment $expected_deployment_id." >&2
    return 1
  fi
  request="$(jq -cn --arg action "$action" --arg id "$id" \
    '{query: "mutation deployment\($action)($id: String!) { deployment\($action)(id: $id) }", variables: {id: $id}}')"
  response="$(
    printf 'Authorization: Bearer %s\nContent-Type: application/json\n' "$railway_api_token" \
      | curl --silent --show-error --fail-with-body \
        --request POST \
        --url https://backboard.railway.com/graphql/v2 \
        --header @- \
        --data-binary "$request"
  )"
  jq -e --arg field "deployment$action" '.data[$field] == true' <<< "$response" >/dev/null 2>&1 || {
    echo "Railway deployment$action mutation failed$(jq -r '[.errors[]?.message // empty] | join("; ") | if . == "" then "." else ": \(.)" end' <<< "$response" 2>/dev/null || echo .)" >&2
    return 1
  }
}

restart_service() {
  local service_name="$1"
  local expected_deployment_id="$2"
  deployment_action Restart "$service_name" "$expected_deployment_id"
  wait_for_service_health "$service_name" "$expected_deployment_id"
}
