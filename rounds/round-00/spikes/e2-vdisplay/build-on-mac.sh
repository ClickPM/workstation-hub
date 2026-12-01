#!/bin/bash
# Run ON the Mac. Builds WSVDisplay.app and signs it with rcodesign using the
# existing self-signed identity (~/.ws-e7/identity.pem; rule 8).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="${1:-/tmp/e2-build}"
keydir="$HOME/.ws-e7"
rm -rf "$out" && mkdir -p "$out/WSVDisplay.app/Contents/MacOS"
swiftc -O -import-objc-header "$here/CGVirtualDisplayPrivate.h" \
  -o "$out/WSVDisplay.app/Contents/MacOS/WSVDisplay" "$here/main.swift"
cp "$here/Info.plist" "$out/WSVDisplay.app/Contents/Info.plist"
rcodesign sign --pem-file "$keydir/identity.pem" --timestamp-url none --code-signature-flags runtime "$out/WSVDisplay.app"
codesign -dv "$out/WSVDisplay.app" 2>&1 | grep -E "Identifier|Authority|Signature|flags"
