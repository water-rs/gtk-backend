#!/usr/bin/env bash
# Pre-realizes the Nix flake devShell and fontconfig closure used by headless
# e2e runs (`flake.nix#default` + `flake.nix#runtime-fonts-conf`).
#
# In GitHub Actions, workflows call `.github/actions/setup-linux-deps` directly
# (which installs Nix, restores Magic Nix Cache, and exports the environment).
# Locally, run this script to warm the store, then enter `nix develop`.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
if ! command -v nix >/dev/null 2>&1; then
    echo "nix is required to provision Linux e2e dependencies from ${repo_root}/flake.nix" >&2
    exit 1
fi

nix print-dev-env --json "path:${repo_root}#default" >/dev/null
nix build --no-link --print-out-paths "path:${repo_root}#runtime-fonts-conf" >/dev/null
