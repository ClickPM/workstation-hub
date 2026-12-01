#!/bin/bash
# Run ON the Mac. Builds WSClipProbe.app and signs it with rcodesign using a
# self-signed identity kept outside the repo (~/.ws-e7/, 0700; rule 8).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="${1:-/tmp/e7-build}"
keydir="$HOME/.ws-e7"
rm -rf "$out" && mkdir -p "$out/WSClipProbe.app/Contents/MacOS"
swiftc -O -o "$out/WSClipProbe.app/Contents/MacOS/WSClipProbe" "$here/main.swift"
cp "$here/Info.plist" "$out/WSClipProbe.app/Contents/Info.plist"
if [ ! -f "$keydir/identity.pem" ]; then
  (umask 077; mkdir -p "$keydir")
  rcodesign generate-self-signed-certificate --person-name "WorkStationHub E7 Probe (self-signed)" \
    --pem-unified-file "$keydir/identity.pem" >/dev/null
  chmod 600 "$keydir/identity.pem"
fi
rcodesign sign --pem-file "$keydir/identity.pem" --timestamp-url none --code-signature-flags runtime "$out/WSClipProbe.app"
codesign -dv "$out/WSClipProbe.app" 2>&1 | grep -E "Identifier|Authority|Signature|flags"
