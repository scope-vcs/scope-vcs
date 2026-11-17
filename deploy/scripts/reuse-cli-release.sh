#!/usr/bin/env bash
set -euo pipefail

tag="${1:?usage: reuse-cli-release.sh <tag> <manifest-output>}"
output="${2:?usage: reuse-cli-release.sh <tag> <manifest-output>}"
repository="${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}"
source_sha="${GITHUB_SHA:?GITHUB_SHA is required}"

if ! assets="$(gh release view "$tag" --repo "$repository" --json assets --jq '.assets[].name' 2>/dev/null)"; then
  echo "exists=false"
  exit 0
fi

while IFS= read -r expected; do
  grep -Fxq -- "$expected" <<< "$assets" || {
    echo "CLI release $tag exists but lacks $expected; delete the release before publishing it again." >&2
    exit 1
  }
done < <(jq -r '.targets[].artifact, "cli-release.json"' cli/distribution/targets.json)

directory="$(mktemp -d)"
trap 'rm -rf "$directory"' EXIT
gh release download "$tag" --repo "$repository" --pattern cli-release.json --dir "$directory"
gh attestation verify "$directory/cli-release.json" --repo "$repository" >/dev/null
jq -e --arg tag "$tag" --arg sha "$source_sha" --slurpfile targets cli/distribution/targets.json '
  .tag == $tag and .sourceSha == $sha
  and ((.artifacts | keys) == ([$targets[0].targets[].artifact] | sort))
' "$directory/cli-release.json" >/dev/null || {
  echo "CLI release $tag has a manifest that does not describe this revision." >&2
  exit 1
}
mkdir -p "$(dirname "$output")"
cp "$directory/cli-release.json" "$output"
echo "exists=true"
