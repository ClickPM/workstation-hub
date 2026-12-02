#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)
SIGNING_DIR=${WS_SIGNING_DIR:-$HOME/.config/workstation-hub-dev/signing}
RCODESIGN=${RCODESIGN:-$HOME/.cargo/bin/rcodesign}
IDENTIFIER=dev.workstationhub.daemon

fail() {
    echo "error: $*" >&2
    exit 1
}

resolve_path() {
    /usr/bin/python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$1"
}

reject_repo_signing_dir() {
    signing_resolved=$(resolve_path "$SIGNING_DIR")
    repo_resolved=$(resolve_path "$REPO_ROOT")
    case "$signing_resolved" in
        "$repo_resolved"|"$repo_resolved"/*)
            fail "WS_SIGNING_DIR resolves inside the repository: $signing_resolved"
            ;;
    esac
}

mode_of() {
    /usr/bin/stat -f %Lp "$1"
}

init_identity() {
    [ -x "$RCODESIGN" ] || fail "rcodesign not found at $RCODESIGN"
    umask 077
    /bin/mkdir -p "$SIGNING_DIR"
    /bin/chmod 700 "$SIGNING_DIR"
    [ "$(mode_of "$SIGNING_DIR")" = "700" ] || fail "signing dir must be mode 700"
    if [ -f "$SIGNING_DIR/ws-dev.p12" ] && [ -f "$SIGNING_DIR/ws-dev.p12.pass" ]; then
        echo "signing_identity: already present at $SIGNING_DIR"
        return 0
    fi
    tmpbase="$SIGNING_DIR/ws-dev-temp"
    rm -f "$tmpbase.crt" "$tmpbase.key"
    "$RCODESIGN" generate-self-signed-certificate \
        --person-name "Workstation Hub Dev" \
        --pem-filename "$tmpbase" >/dev/null
    pass=$(/usr/bin/openssl rand -hex 32)
    printf '%s' "$pass" > "$SIGNING_DIR/ws-dev.p12.pass"
    /bin/chmod 600 "$SIGNING_DIR/ws-dev.p12.pass"
    /usr/bin/openssl pkcs12 -export \
        -inkey "$tmpbase.key" \
        -in "$tmpbase.crt" \
        -out "$SIGNING_DIR/ws-dev.p12" \
        -passout "file:$SIGNING_DIR/ws-dev.p12.pass" >/dev/null 2>&1
    rm -f "$tmpbase.crt" "$tmpbase.key"
    /bin/chmod 600 "$SIGNING_DIR/ws-dev.p12"
    unset pass
    echo "signing_identity: created at $SIGNING_DIR"
}

check_identity_permissions() {
    [ -d "$SIGNING_DIR" ] || fail "signing dir missing; run sign.sh init"
    [ "$(mode_of "$SIGNING_DIR")" = "700" ] || fail "signing dir must be mode 700"
    [ -f "$SIGNING_DIR/ws-dev.p12" ] || fail "ws-dev.p12 missing; run sign.sh init"
    [ -f "$SIGNING_DIR/ws-dev.p12.pass" ] || fail "ws-dev.p12.pass missing; run sign.sh init"
    [ "$(mode_of "$SIGNING_DIR/ws-dev.p12")" = "600" ] || fail "ws-dev.p12 must be mode 600"
    [ "$(mode_of "$SIGNING_DIR/ws-dev.p12.pass")" = "600" ] || fail "ws-dev.p12.pass must be mode 600"
}

leaf_sha1() {
    certpem="$SIGNING_DIR/.leaf-cert.pem"
    /usr/bin/openssl pkcs12 -in "$SIGNING_DIR/ws-dev.p12" \
        -clcerts -nokeys \
        -passin "file:$SIGNING_DIR/ws-dev.p12.pass" \
        -out "$certpem" >/dev/null 2>&1
    /bin/chmod 600 "$certpem"
    /usr/bin/openssl x509 -in "$certpem" -outform der 2>/dev/null | /usr/bin/shasum -a 1 | /usr/bin/awk '{print $1}'
    rm -f "$certpem"
}

sign_bundle() {
    [ $# -eq 2 ] || fail "usage: sign.sh <ws-daemon binary> <out dir>"
    binary=$1
    outdir=$2
    [ -f "$binary" ] || fail "binary not found: $binary"
    [ -d "$outdir" ] || fail "out dir not found: $outdir"
    [ -x "$RCODESIGN" ] || fail "rcodesign not found at $RCODESIGN"
    check_identity_permissions

    # 只替换由本脚本管理的目标：已存在时必须是本项目的 bundle。
    app="$outdir/WorkStationDaemon.app"
    if [ -e "$app" ] || [ -L "$app" ]; then
        if [ -L "$app" ] || [ ! -d "$app" ]; then
            fail "$app exists and is not a bundle directory; refusing to replace"
        fi
        existing_id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null || true)
        [ "$existing_id" = "$IDENTIFIER" ] || fail "$app is not a $IDENTIFIER bundle (CFBundleIdentifier: ${existing_id:-none}); refusing to replace"
    fi

    # 在同一文件系统的临时目录里打包、签名、校验；全部通过后才替换目标。
    work=$(/usr/bin/mktemp -d "$outdir/.WorkStationDaemon.sign.XXXXXX")
    old=""
    trap 'if [ -n "$old" ] && [ -d "$old" ] && [ ! -e "$app" ]; then /bin/mv "$old" "$app"; fi; rm -rf "$work"' EXIT
    trap 'exit 1' HUP INT TERM
    newapp="$work/WorkStationDaemon.app"
    /bin/mkdir -p "$newapp/Contents/MacOS"
    version=$(/usr/bin/awk '/^\[workspace\.package\]/{inpkg=1; next} /^\[/{inpkg=0} inpkg && /^version = /{gsub(/"/, "", $3); print $3; exit}' "$REPO_ROOT/Cargo.toml")
    [ -n "$version" ] || fail "could not read workspace version"
    /usr/bin/sed "s/__VERSION__/$version/g" "$SCRIPT_DIR/Info.plist" > "$newapp/Contents/Info.plist"
    /bin/cp "$binary" "$newapp/Contents/MacOS/ws-daemon"
    /bin/chmod 755 "$newapp/Contents/MacOS/ws-daemon"

    sha1=$(leaf_sha1)
    requirement="identifier \"$IDENTIFIER\" and certificate leaf = H\"$sha1\""
    reqtext="$work/ws-dev-requirement.txt"
    reqbin="$work/ws-dev-requirement.bin"
    printf '%s\n' "$requirement" > "$reqtext"
    /usr/bin/csreq -r "$reqtext" -b "$reqbin"

    "$RCODESIGN" sign \
        --p12-file "$SIGNING_DIR/ws-dev.p12" \
        --p12-password-file "$SIGNING_DIR/ws-dev.p12.pass" \
        --code-requirements-file "$reqbin" \
        --code-signature-flags runtime \
        --timestamp-url none \
        "$newapp"

    "$RCODESIGN" verify "$newapp/Contents/MacOS/ws-daemon"

    # 替换：旧包先移开，新包就位；新包就位失败时把旧包放回（EXIT trap 兜底）。
    if [ -d "$app" ]; then
        old="$work/WorkStationDaemon.app.old"
        /bin/mv "$app" "$old"
    fi
    /bin/mv "$newapp" "$app"

    echo "codesign_dv:"
    /usr/bin/codesign -dv --verbose=4 "$app" 2>&1 || true
    echo "designated_requirement:"
    /usr/bin/codesign -d -r- "$app" 2>&1 || true
    echo "bundle: $app"
}

reject_repo_signing_dir

if [ $# -ge 1 ] && [ "$1" = "init" ]; then
    init_identity
elif [ $# -eq 2 ]; then
    sign_bundle "$1" "$2"
else
    echo "usage: sign.sh init | sign.sh <ws-daemon binary> <out dir>" >&2
    exit 2
fi
