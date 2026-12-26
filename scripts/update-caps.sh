#!/bin/sh
# Refresh data/caps.json from a crush-run built from current crush-ast main.
# Usage: scripts/update-caps.sh [path/to/crush-run]   (default: crush-run on PATH)
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
"${1:-crush-run}" caps --json > "$here/data/caps.json.new"
mv "$here/data/caps.json.new" "$here/data/caps.json"
echo "data/caps.json: $(grep -c '"name"' "$here/data/caps.json") capabilities"
