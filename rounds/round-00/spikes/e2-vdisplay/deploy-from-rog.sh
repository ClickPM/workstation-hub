#!/bin/bash
# Runs ON Windows (Git Bash). Ships spike sources to the Mac, builds there,
# installs the LaunchAgent. Usage: deploy-from-rog.sh <ssh-target>
set -euo pipefail
target="${1:?ssh target}"
case "$target" in -*) echo "refusing target starting with '-'" >&2; exit 2;; esac
here="$(cd "$(dirname "$0")" && pwd)"
ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -- "$target" 'rm -rf ~/ws-e2-src && mkdir -p ~/ws-e2-src'
scp -o BatchMode=yes -q "$here/main.swift" "$here/CGVirtualDisplayPrivate.h" "$here/Info.plist" "$here/build-on-mac.sh" "$here/remote-install.sh" "$target:ws-e2-src/"
ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -- "$target" 'export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"; sh ~/ws-e2-src/build-on-mac.sh && sh ~/ws-e2-src/remote-install.sh'
