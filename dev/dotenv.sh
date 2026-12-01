read_dotenv_value() {
  local path="$1"
  local key="$2"
  [[ -f "$path" ]] || return 0

  awk -v key="$key" '
    /^[[:space:]]*#/ { next }
    /^[[:space:]]*$/ { next }
    {
      split($0, parts, "=")
      name = parts[1]
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", name)
      if (name != key) {
        next
      }
      value = substr($0, index($0, "=") + 1)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", value)
      if ((substr(value, 1, 1) == "\"" && substr(value, length(value), 1) == "\"") ||
          (substr(value, 1, 1) == "'"'"'" && substr(value, length(value), 1) == "'"'"'")) {
        value = substr(value, 2, length(value) - 2)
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
