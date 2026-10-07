#!/usr/bin/env bash
# Install an already built binary; never download or compile code as root.
set -euo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
exec python3 "$ROOT/scripts/deploy/deploy.py" install "$@"
