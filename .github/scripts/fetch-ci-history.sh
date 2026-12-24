#!/usr/bin/env bash
set -euo pipefail

checkout_sha="$(git rev-parse HEAD)"
head_sha="${HEAD_SHA:?}"

for attempt in 1 2; do
  depth=()
  if [[ "$(git rev-parse --is-shallow-repository)" == true ]]; then
    depth=(--unshallow)
  fi
  if timeout --kill-after=5s 45s git fetch --filter=blob:none --no-tags --no-recurse-submodules --no-auto-maintenance \
    "${depth[@]}" origin "$checkout_sha" "$head_sha" +refs/heads/main:refs/remotes/origin/main; then
    exit 0
  fi
  echo "Comparison history fetch attempt $attempt failed" >&2
done
exit 1
