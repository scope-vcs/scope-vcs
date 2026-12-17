#!/usr/bin/env bash

worktree_tmp() {
  export TMPDIR="${TMPDIR:-$1/.tmp/scratch}"
  mkdir -p "$TMPDIR"
  if (( $(df -Pk "$TMPDIR" | awk 'END {print $4}') < 1048576 )); then
    echo "Less than 1 GiB free under $TMPDIR. Set TMPDIR to a larger filesystem before building." >&2
  fi
}

check_python() {
  if ! python3 -c 'import tomllib, yaml' 2>/dev/null; then
    echo "Guardrails need Python 3.11+ with PyYAML. In a virtual environment, run python3 -m pip install -r dev/licensing/requirements.txt" >&2
    return 1
  fi
}

check_postgres() {
  local bin initdb tool
  local -a candidates missing errors=()
  if (( EUID == 0 )); then
    echo "Run PostgreSQL tests as a non-root user. initdb cannot run as root." >&2
    return 1
  fi
  if [[ ${SCOPE_TEST_POSTGRES_BIN+x} ]]; then
    candidates=("$SCOPE_TEST_POSTGRES_BIN")
  else
    initdb="$(type -P initdb || true)"
    candidates=("$(pg_config --bindir 2>/dev/null || true)" "${initdb%/*}" /usr/lib/postgresql/18/bin)
  fi
  for bin in "${candidates[@]}"; do
    [[ -n "$bin" ]] || continue
    missing=()
    for tool in postgres initdb pg_ctl psql "$@"; do
      [[ -f "$bin/$tool" && -x "$bin/$tool" ]] || missing+=("$tool")
    done
    if (( ${#missing[@]} == 0 )); then
      [[ "$bin" == /* ]] || bin="$PWD/$bin"
      export SCOPE_TEST_POSTGRES_BIN="$bin"
      return 0
    fi
    errors+=("  $bin missing executable tools: ${missing[*]}")
  done
  echo "Install PostgreSQL server and client tools together and set SCOPE_TEST_POSTGRES_BIN to their bin directory." >&2
  printf '%s\n' "${errors[@]}" >&2
  return 1
}
