#!/bin/bash
# Runs ON Windows (Git Bash). E8 rehearsal: ship the signed probe app built on
# the Mac back to Windows as an artifact, then deliver it over ssh like
# `ws hosts bootstrap` would. Usage: deploy-from-rog.sh <ssh-target>
set -euo pipefail
target="${1:?ssh target}"
case "$target" in -*) echo "refusing target starting with '-'" >&2; exit 2;; esac
here="$(cd "$(dirname "$0")" && pwd)"
work="${TMPDIR:-/tmp}/e8-artifact"; mkdir -p "$work"
ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -- "$target" tar -C /tmp/e7-build -czf - WSClipProbe.app > "$work/probe.tgz"
sha=$(sha256sum "$work/probe.tgz" | cut -d' ' -f1)
echo "artifact sha256 $sha ($(stat -c %s "$work/probe.tgz") bytes)"
ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -- "$target" mkdir -p .ws-staging
ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -- "$target" dd of=.ws-staging/probe.tgz status=none < "$work/probe.tgz"
ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -- "$target" sh -s -- "$sha" < "$here/remote-install.sh"
