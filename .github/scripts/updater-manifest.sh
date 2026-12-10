#!/usr/bin/env bash
# Prints the latest.json the app's updater reads from the newest release.
# Usage: updater-manifest.sh <tag> <owner/repo> <installer> <signature file> <notes file>
set -euo pipefail

if [ "$#" -ne 5 ]; then
  echo "usage: $0 <tag> <owner/repo> <installer> <signature file> <notes file>" >&2
  exit 2
fi

tag="$1"
repo="$2"
installer="$3"
signature_file="$4"
notes_file="$5"

asset="$(basename "$installer")"
case "$asset" in
  *" "*)
    # GitHub serves an uploaded name with a space under a dot, so the URL would not match.
    echo "the installer name must not contain a space: $asset" >&2
    exit 1
    ;;
esac

signature="$(cat "$signature_file")"
if [ -z "$signature" ]; then
  echo "the signature file is empty: $signature_file" >&2
  exit 1
fi

jq -n \
  --arg version "${tag#v}" \
  --rawfile notes "$notes_file" \
  --arg pub_date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg signature "$signature" \
  --arg url "https://github.com/${repo}/releases/download/${tag}/${asset}" \
  '{
    version: $version,
    notes: $notes,
    pub_date: $pub_date,
    platforms: {
      "windows-x86_64": { signature: $signature, url: $url }
    }
  }'
