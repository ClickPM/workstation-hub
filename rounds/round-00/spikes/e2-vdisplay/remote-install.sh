#!/bin/sh
# Runs ON the Mac. Installs the built app + LaunchAgent and bootstraps it.
# Usage: sh remote-install.sh  (cwd = dir containing WSVDisplay.app)
set -eu
dest="$HOME/Applications/WorkStationHub"
mkdir -p "$dest"
label=dev.workstationhub.e2vdisplay
uid=$(id -u)
launchctl bootout "gui/$uid/$label" 2>/dev/null || true
rm -rf "$dest/WSVDisplay.app"
cp -R /tmp/e2-build/WSVDisplay.app "$dest/WSVDisplay.app"
plist="$HOME/Library/LaunchAgents/$label.plist"
cat > "$plist.tmp" <<PL
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>$label</string>
	<key>ProgramArguments</key><array>
		<string>$dest/WSVDisplay.app/Contents/MacOS/WSVDisplay</string>
		<string>--width-pt</string><string>1920</string>
		<string>--height-pt</string><string>1080</string>
		<string>--hz</string><string>60</string>
		<string>--hidpi</string><string>1</string>
		<string>--serial</string><string>1</string>
		<string>--alt-width-pt</string><string>1440</string>
		<string>--alt-height-pt</string><string>900</string>
	</array>
	<key>LimitLoadToSessionType</key><string>Aqua</string>
	<key>RunAtLoad</key><true/>
	<key>KeepAlive</key><false/>
</dict>
</plist>
PL
plutil -lint "$plist.tmp" >/dev/null && mv "$plist.tmp" "$plist"
if launchctl print "gui/$uid" >/dev/null 2>&1; then
  launchctl bootstrap "gui/$uid" "$plist"
  echo "bootstrapped gui/$uid/$label"
  sleep 2
  launchctl print "gui/$uid/$label" 2>&1 | grep -E "^\s+(state|pid|last exit code) =" || true
else
  echo "no Aqua session: will take effect at next login"
fi
