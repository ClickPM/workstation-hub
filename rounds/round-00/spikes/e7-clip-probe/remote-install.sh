#!/bin/sh
# Runs ON the Mac via `ssh -- <target> sh -s -- <sha256> < remote-install.sh`.
# The only argument is a hex digest computed on Windows; nothing else is
# interpolated into a remote command line (04 § 1.1).
set -eu
want="$1"
case "$want" in *[!0-9a-f]*|"") echo "bad digest" >&2; exit 2;; esac
[ ${#want} -eq 64 ] || { echo "bad digest length" >&2; exit 2; }
stage="$HOME/.ws-staging"
got=$(shasum -a 256 "$stage/probe.tgz" | cut -d' ' -f1)
[ "$got" = "$want" ] || { echo "sha256 mismatch: $got" >&2; exit 3; }
rm -rf "$stage/new" && mkdir -p "$stage/new"
tar -xzf "$stage/probe.tgz" -C "$stage/new"
codesign --verify --strict "$stage/new/WSClipProbe.app"
dest="$HOME/Applications/WorkStationHub"
mkdir -p "$dest"
label=dev.workstationhub.e7probe
uid=$(id -u)
launchctl bootout "gui/$uid/$label" 2>/dev/null || true
[ -d "$dest/WSClipProbe.app" ] && mv "$dest/WSClipProbe.app" "$stage/old-$(date +%s).app"
mv "$stage/new/WSClipProbe.app" "$dest/WSClipProbe.app"
plist="$HOME/Library/LaunchAgents/$label.plist"
cat > "$plist.tmp" <<PL
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>$label</string>
	<key>ProgramArguments</key><array><string>$dest/WSClipProbe.app/Contents/MacOS/WSClipProbe</string></array>
	<key>LimitLoadToSessionType</key><string>Aqua</string>
	<key>RunAtLoad</key><true/>
	<key>KeepAlive</key><true/>
	<key>AssociatedBundleIdentifiers</key><array><string>$label</string></array>
</dict>
</plist>
PL
plutil -lint "$plist.tmp" >/dev/null && mv "$plist.tmp" "$plist"
if launchctl print "gui/$uid" >/dev/null 2>&1; then
  launchctl bootstrap "gui/$uid" "$plist"
  echo "bootstrapped gui/$uid/$label"
  sleep 2
  launchctl print "gui/$uid/$label" | grep -E "^\s+(state|pid|last exit code) ="
else
  echo "no Aqua session: will take effect at next login"
fi
