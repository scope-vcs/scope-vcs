#!/usr/bin/env bash

together() (
  steps=("$@")
  pids=()
  failed=()
  logs="$(mktemp -d)" || exit
  trap 'rm -rf -- "$logs"' EXIT
  trap 'stop_steps "${pids[@]}"; exit 130' INT TERM
  for index in "${!steps[@]}"; do
    bash -euo pipefail -c "${steps[index]}" >"$logs/$index" 2>&1 &
    pids+=("$!")
  done
  for index in "${!steps[@]}"; do
    if wait "${pids[index]}"; then
      cat "$logs/$index"
    else
      failed+=("$index")
    fi
  done
  (( ${#failed[@]} )) || exit 0
  for index in "${failed[@]}"; do
    printf '\nFailed: %s\n' "${steps[index]}" >&2
    cat "$logs/$index" >&2
  done
  printf '\n%d of %d checks failed.\n' "${#failed[@]}" "${#steps[@]}" >&2
  exit 1
)

stop_steps() {
  local pid
  for pid; do
    # shellcheck disable=SC2046
    stop_steps $(pgrep -P "$pid" || true)
    kill "$pid" 2>/dev/null || true
  done
}
