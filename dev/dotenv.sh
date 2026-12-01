read_dotenv_value() {
  local path="$1"
  local key="$2"
  [[ -f "$path" ]] || return 0

  awk -v key="$key" '
    /^[[:space:]]*#/ { next }
    /^[[:space:]]*$/ { next }
    {
      eq = index($0, "=")
      if (eq == 0) {
        next
      }
      name = substr($0, 1, eq - 1)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", name)
      sub(/^export[[:space:]]+/, "", name)
      if (name != key) {
        next
      }
      value = substr($0, eq + 1)
      sub(/\r$/, "", value)
      sub(/^[[:space:]]+/, "", value)
      quote = substr(value, 1, 1)
      if (quote == "\"" || quote == "'"'"'") {
        rest = substr(value, 2)
        close_pos = index(rest, quote)
        if (close_pos > 0 && substr(rest, close_pos + 1) ~ /^[[:space:]]*(#.*)?$/) {
          value = substr(rest, 1, close_pos - 1)
        } else {
          sub(/[[:space:]]+$/, "", value)
        }
      } else {
        sub(/[[:space:]]*#.*$/, "", value)
        sub(/[[:space:]]+$/, "", value)
      }
      print value
      exit
    }
  ' "$path"
}

dotenv_path() {
  local path="$1/$2" common
  if [[ ! -f "$path" ]] && common="$(git -C "$1" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" &&
    [[ -f "$(dirname "$common")/$2" ]]; then
    path="$(dirname "$common")/$2"
  fi
  printf '%s\n' "$path"
}
