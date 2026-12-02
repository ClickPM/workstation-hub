#!/bin/sh
# Workstation Hub 远端原子安装与回滚脚本（04 § 1.1、规则 7 / 9）。
# 强制约束：
# 1. 只从 stdin 读取扁平 JSON 参数，绝不接收或拼接命令行参数。
# 2. 先校验 staging 构件 SHA-256，不一致立即非零退出且不触碰任何目标目录。
# 3. install_root 必须为绝对路径、位于 $HOME 之内且不含 .. 或控制字符。
# 4. macOS 原子替换 WorkStationDaemon.app（保留 .bak），Linux 原子切换 current 符号链接。

set -eu

if [ "$#" -ne 0 ]; then
    echo "install.sh: command-line arguments are forbidden; pass JSON on stdin" >&2
    exit 2
fi

if [ -z "${HOME:-}" ]; then
    echo "install.sh: HOME is not set" >&2
    exit 2
fi

# 读取 stdin JSON 并严格校验（优先 python3；无 python3 时走安全降级校验）。
parse_stdin_json() {
    if command -v python3 >/dev/null 2>&1; then
        python3 -c '
import json, os, re, sys

raw = sys.stdin.read(65536)
if not raw.strip():
    sys.stderr.write("install.sh: empty stdin JSON\n")
    sys.exit(2)
try:
    obj = json.loads(raw)
except Exception as e:
    sys.stderr.write(f"install.sh: invalid JSON: {e}\n")
    sys.exit(2)
if not isinstance(obj, dict):
    sys.stderr.write("install.sh: JSON root must be an object\n")
    sys.exit(2)

allowed = {
    "action", "version", "artifact_name", "expected_sha256",
    "staging_dir", "install_root", "register_service", "listen_port",
}
unknown = set(obj.keys()) - allowed
if unknown:
    sys.stderr.write(f"install.sh: unknown JSON fields: {sorted(unknown)}\n")
    sys.exit(2)

home = os.path.normpath(os.environ["HOME"])
if not home.startswith("/"):
    sys.stderr.write("install.sh: HOME must be absolute\n")
    sys.exit(2)

def check_no_ctrl(name, val):
    for ch in val:
        if ord(ch) < 0x20 or ord(ch) == 0x7f:
            sys.stderr.write(f"install.sh: control character in {name}\n")
            sys.exit(2)

def check_abs_path(name, val, must_under_home=False):
    if not isinstance(val, str) or not val:
        sys.stderr.write(f"install.sh: {name} must be non-empty string\n")
        sys.exit(2)
    check_no_ctrl(name, val)
    if not re.match(r"^/[A-Za-z0-9._/@ -]+$", val):
        sys.stderr.write(f"install.sh: illegal characters in {name}\n")
        sys.exit(2)
    if ".." in val.split("/"):
        sys.stderr.write(f"install.sh: path traversal rejected in {name}\n")
        sys.exit(2)
    norm = os.path.normpath(val)
    if must_under_home and norm != home and not norm.startswith(home + "/"):
        sys.stderr.write(f"install.sh: {name} must stay within HOME\n")
        sys.exit(2)
    return norm

action = obj.get("action")
if action not in ("install", "rollback"):
    sys.stderr.write("install.sh: action must be install or rollback\n")
    sys.exit(2)

staging_dir = check_abs_path("staging_dir", obj.get("staging_dir"), must_under_home=False)
install_root = obj.get("install_root")
if install_root is None or install_root == "":
    install_root = home
else:
    install_root = check_abs_path("install_root", install_root, must_under_home=True)

reg = obj.get("register_service", True)
if not isinstance(reg, bool):
    sys.stderr.write("install.sh: register_service must be boolean\n")
    sys.exit(2)

port = obj.get("listen_port", 7443)
if not isinstance(port, int) or isinstance(port, bool) or not (1 <= port <= 65535):
    sys.stderr.write("install.sh: listen_port must be 1..=65535\n")
    sys.exit(2)

version = obj.get("version", "")
artifact_name = obj.get("artifact_name", "")
expected_sha256 = obj.get("expected_sha256", "")

if action == "install":
    if not isinstance(version, str) or not re.match(r"^[A-Za-z0-9._-]+$", version):
        sys.stderr.write("install.sh: invalid version\n")
        sys.exit(2)
    if not isinstance(artifact_name, str) or not re.match(r"^[A-Za-z0-9._-]+$", artifact_name):
        sys.stderr.write("install.sh: invalid artifact_name\n")
        sys.exit(2)
    if not isinstance(expected_sha256, str) or not re.match(r"^[0-9a-f]{64}$", expected_sha256):
        sys.stderr.write("install.sh: invalid expected_sha256\n")
        sys.exit(2)
else:
    if version and (not isinstance(version, str) or not re.match(r"^[A-Za-z0-9._-]+$", version)):
        sys.stderr.write("install.sh: invalid version\n")
        sys.exit(2)

print("ACTION=" + action)
print("VERSION=" + version)
print("ARTIFACT_NAME=" + artifact_name)
print("EXPECTED_SHA256=" + expected_sha256)
print("STAGING_DIR=" + staging_dir)
print("INSTALL_ROOT=" + install_root)
print("REGISTER_SERVICE=" + ("true" if reg else "false"))
print("LISTEN_PORT=" + str(port))
'
    else
        # 降级安全解析：POSIX 标准两参 match + substr（兼容 macOS BSD awk / mawk / gawk），无 eval。
        awk '
        function extract_str(s, key,   pat, sub_s) {
            pat = "\"" key "\"[ ]*:[ ]*\"[^\"]*\""
            if (match(s, pat)) {
                sub_s = substr(s, RSTART, RLENGTH)
                sub(/^"[^"]*"[ ]*:[ ]*"/, "", sub_s)
                sub(/"$/, "", sub_s)
                return sub_s
            }
            return ""
        }
        function extract_bool(s, key, defv,   pat, sub_s) {
            pat = "\"" key "\"[ ]*:[ ]*(true|false)"
            if (match(s, pat)) {
                sub_s = substr(s, RSTART, RLENGTH)
                sub(/^"[^"]*"[ ]*:[ ]*/, "", sub_s)
                return sub_s
            }
            return defv
        }
        function extract_int(s, key, defv,   pat, sub_s) {
            pat = "\"" key "\"[ ]*:[ ]*[0-9]+"
            if (match(s, pat)) {
                sub_s = substr(s, RSTART, RLENGTH)
                sub(/^"[^"]*"[ ]*:[ ]*/, "", sub_s)
                return sub_s
            }
            return defv
        }
        BEGIN { raw = "" }
        { raw = raw " " $0 }
        END {
            gsub(/[\r\n\t]/, " ", raw)
            print "ACTION=" extract_str(raw, "action")
            print "VERSION=" extract_str(raw, "version")
            print "ARTIFACT_NAME=" extract_str(raw, "artifact_name")
            print "EXPECTED_SHA256=" extract_str(raw, "expected_sha256")
            print "STAGING_DIR=" extract_str(raw, "staging_dir")
            print "INSTALL_ROOT=" extract_str(raw, "install_root")
            print "REGISTER_SERVICE=" extract_bool(raw, "register_service", "true")
            print "LISTEN_PORT=" extract_int(raw, "listen_port", "7443")
        }'
    fi
}

PARSED="$(parse_stdin_json)"
ACTION=""
VERSION=""
ARTIFACT_NAME=""
EXPECTED_SHA256=""
STAGING_DIR=""
INSTALL_ROOT=""
REGISTER_SERVICE="true"
LISTEN_PORT="7443"

while IFS= read -r line; do
    key="${line%%=*}"
    val="${line#*=}"
    case "$key" in
        ACTION) ACTION="$val" ;;
        VERSION) VERSION="$val" ;;
        ARTIFACT_NAME) ARTIFACT_NAME="$val" ;;
        EXPECTED_SHA256) EXPECTED_SHA256="$val" ;;
        STAGING_DIR) STAGING_DIR="$val" ;;
        INSTALL_ROOT) INSTALL_ROOT="$val" ;;
        REGISTER_SERVICE) REGISTER_SERVICE="$val" ;;
        LISTEN_PORT) LISTEN_PORT="$val" ;;
    esac
done <<EOF
$PARSED
EOF

if [ -z "$INSTALL_ROOT" ]; then
    INSTALL_ROOT="$HOME"
fi

# 二次防御：即使走降级解析，也严格校验关键字段与 $HOME 边界。
case "$ACTION" in
    install|rollback) ;;
    *) echo "install.sh: unsupported action" >&2; exit 2 ;;
esac
case "$STAGING_DIR" in
    /*) ;;
    *) echo "install.sh: staging_dir must be absolute" >&2; exit 2 ;;
esac
case "/$STAGING_DIR/" in
    */../*) echo "install.sh: path traversal in staging_dir" >&2; exit 2 ;;
esac
case "$INSTALL_ROOT" in
    "$HOME"|"$HOME"/*) ;;
    *) echo "install.sh: install_root must be inside HOME" >&2; exit 2 ;;
esac
case "/$INSTALL_ROOT/" in
    */../*) echo "install.sh: path traversal in install_root" >&2; exit 2 ;;
esac
case "$REGISTER_SERVICE" in
    true|false) ;;
    *) echo "install.sh: register_service must be true or false" >&2; exit 2 ;;
esac
case "$LISTEN_PORT" in
    ""|*[!0-9]*) echo "install.sh: invalid listen_port" >&2; exit 2 ;;
esac
if [ "${#LISTEN_PORT}" -gt 5 ] || [ "$LISTEN_PORT" -lt 1 ] || [ "$LISTEN_PORT" -gt 65535 ]; then
    echo "install.sh: listen_port out of range 1..=65535" >&2
    exit 2
fi

validate_safe_token() {
    tok_name="$1"
    tok_val="$2"
    case "$tok_val" in
        ""|*[!A-Za-z0-9._-]*|*..*)
            echo "install.sh: invalid ${tok_name}" >&2
            exit 2
            ;;
    esac
}

if [ "$ACTION" = "install" ]; then
    validate_safe_token "version" "$VERSION"
    validate_safe_token "artifact_name" "$ARTIFACT_NAME"
    case "$EXPECTED_SHA256" in
        *[!0-9a-f]*)
            echo "install.sh: invalid expected_sha256" >&2
            exit 2
            ;;
    esac
    if [ "${#EXPECTED_SHA256}" -ne 64 ]; then
        echo "install.sh: invalid expected_sha256 length" >&2
        exit 2
    fi
elif [ -n "$VERSION" ]; then
    validate_safe_token "version" "$VERSION"
fi

OS_NAME="$(uname -s)"

compute_sha256() {
    target_file="$1"
    if [ "$OS_NAME" = "Darwin" ]; then
        shasum -a 256 "$target_file" | awk '{print tolower($1)}'
    elif command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$target_file" | awk '{print tolower($1)}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$target_file" | awk '{print tolower($1)}'
    else
        echo "install.sh: neither sha256sum nor shasum found" >&2
        exit 11
    fi
}

write_macos_info_plist() {
    plist_path="$1"
    cat >"$plist_path" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>dev.workstationhub.daemon</string>
    <key>CFBundleName</key>
    <string>WorkStationDaemon</string>
    <key>CFBundleDisplayName</key>
    <string>WorkStationDaemon</string>
    <key>CFBundleExecutable</key>
    <string>ws-daemon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSUIElement</key>
    <true/>
    <key>LSMinimumSystemVersion</key>
    <string>15.4</string>
    <key>NSLocalNetworkUsageDescription</key>
    <string>WorkStationDaemon answers control connections from your Workstation Hub controller on the local network.</string>
</dict>
</plist>
EOF
}

write_macos_launch_agent() {
    la_plist="$1"
    cat >"$la_plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>dev.workstationhub.daemon</string>
    <key>ProgramArguments</key>
    <array>
        <string>${INSTALL_ROOT}/Applications/WorkStationDaemon.app/Contents/MacOS/ws-daemon</string>
        <string>run</string>
    </array>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>AssociatedBundleIdentifiers</key>
    <array>
        <string>dev.workstationhub.daemon</string>
    </array>
    <key>StandardOutPath</key>
    <string>${INSTALL_ROOT}/Library/Logs/WorkstationHub/ws-daemon.log</string>
    <key>StandardErrorPath</key>
    <string>${INSTALL_ROOT}/Library/Logs/WorkstationHub/ws-daemon.log</string>
    <key>ThrottleInterval</key>
    <integer>10</integer>
</dict>
</plist>
EOF
}

write_linux_systemd_unit() {
    unit_path="$1"
    cat >"$unit_path" <<EOF
[Unit]
Description=Workstation Hub daemon (ws-daemon)

[Service]
Type=simple
ExecStart=${INSTALL_ROOT}/.local/lib/workstation-hub/current/ws-daemon run
Restart=on-failure
RestartSec=5s
NoNewPrivileges=yes
UMask=0077

[Install]
WantedBy=default.target
EOF
}

cleanup_staging_safe() {
    case "$STAGING_DIR" in
        *workstation-hub-staging*)
            if [ -d "$STAGING_DIR" ]; then
                rm -rf "$STAGING_DIR"
            fi
            ;;
    esac
}

do_install_macos() {
    artifact="$1"
    apps_dir="${INSTALL_ROOT}/Applications"
    app_final="${apps_dir}/WorkStationDaemon.app"
    app_new="${apps_dir}/WorkStationDaemon.app.new"
    app_bak="${apps_dir}/WorkStationDaemon.app.bak"

    mkdir -p "$apps_dir"
    rm -rf "$app_new"

    case "$ARTIFACT_NAME" in
        *.tar.gz|*.tgz|*.tar)
            extract_dir="${STAGING_DIR}/extract"
            rm -rf "$extract_dir"
            mkdir -p "$extract_dir"
            tar -xf "$artifact" -C "$extract_dir"
            if [ -d "${extract_dir}/WorkStationDaemon.app" ]; then
                mv "${extract_dir}/WorkStationDaemon.app" "$app_new"
            elif [ -f "${extract_dir}/ws-daemon" ]; then
                mkdir -p "${app_new}/Contents/MacOS"
                cp "${extract_dir}/ws-daemon" "${app_new}/Contents/MacOS/ws-daemon"
                chmod 0755 "${app_new}/Contents/MacOS/ws-daemon"
                write_macos_info_plist "${app_new}/Contents/Info.plist"
            else
                echo "install.sh: tar artifact missing WorkStationDaemon.app or ws-daemon" >&2
                rm -rf "$app_new"
                exit 12
            fi
            ;;
        *)
            mkdir -p "${app_new}/Contents/MacOS"
            cp "$artifact" "${app_new}/Contents/MacOS/ws-daemon"
            chmod 0755 "${app_new}/Contents/MacOS/ws-daemon"
            write_macos_info_plist "${app_new}/Contents/Info.plist"
            ;;
    esac

    if [ ! -x "${app_new}/Contents/MacOS/ws-daemon" ]; then
        echo "install.sh: assembled bundle missing executable ws-daemon" >&2
        rm -rf "$app_new"
        exit 12
    fi

    state_file="${STAGING_DIR}/.install_state"
    had_prev=0
    if [ -e "$app_final" ]; then
        printf 'upgraded\n' >"$state_file"
        rm -rf "$app_bak"
        mv "$app_final" "$app_bak"
        had_prev=1
    else
        printf 'fresh\n' >"$state_file"
    fi

    if ! mv "$app_new" "$app_final"; then
        rm -rf "$app_new"
        if [ "$had_prev" -eq 1 ] && [ -e "$app_bak" ]; then
            mv "$app_bak" "$app_final" || true
        fi
        echo "install.sh: atomic swap of WorkStationDaemon.app failed" >&2
        exit 13
    fi

    echo "installed_bin=${app_final}/Contents/MacOS/ws-daemon"

    if [ "$REGISTER_SERVICE" = "true" ]; then
        la_dir="${INSTALL_ROOT}/Library/LaunchAgents"
        log_dir="${INSTALL_ROOT}/Library/Logs/WorkstationHub"
        la_plist="${la_dir}/dev.workstationhub.daemon.plist"
        mkdir -p "$la_dir" "$log_dir"
        write_macos_launch_agent "$la_plist"
        uid="$(id -u)"
        if launchctl print "gui/${uid}" >/dev/null 2>&1; then
            launchctl bootout "gui/${uid}/dev.workstationhub.daemon" >/dev/null 2>&1 || true
            if ! launchctl bootstrap "gui/${uid}" "$la_plist" >/dev/null 2>&1; then
                echo "todo: macOS LaunchAgent written to ${la_plist}; run on desktop session: launchctl bootstrap gui/${uid} ${la_plist}"
            fi
        else
            echo "todo: macOS Aqua session not active; LaunchAgent ${la_plist} will start on next desktop login"
        fi
    fi
}

do_install_linux() {
    artifact="$1"
    lib_base="${INSTALL_ROOT}/.local/lib/workstation-hub"
    ver_dir="${lib_base}/${VERSION}"
    ver_new="${lib_base}/${VERSION}.new.$$"
    ver_bak="${lib_base}/${VERSION}.bak"
    cur_link="${lib_base}/current"
    prev_file="${lib_base}/.current.prev"

    mkdir -p "$lib_base"
    if [ "$INSTALL_ROOT" != "$HOME" ]; then
        mkdir -p "${INSTALL_ROOT}/.config" "${INSTALL_ROOT}/run"
        chmod 0700 "${INSTALL_ROOT}/run"
    fi

    rm -rf "$ver_new"
    mkdir -p "$ver_new"
    cp "$artifact" "${ver_new}/ws-daemon"
    chmod 0755 "${ver_new}/ws-daemon"

    state_file="${STAGING_DIR}/.install_state"
    if [ -L "$cur_link" ] || [ -e "$ver_dir" ]; then
        printf 'upgraded\n' >"$state_file"
    else
        printf 'fresh\n' >"$state_file"
    fi
    if [ -L "$cur_link" ]; then
        readlink "$cur_link" >"$prev_file"
    fi

    had_ver_prev=0
    if [ -e "$ver_dir" ]; then
        rm -rf "$ver_bak"
        mv "$ver_dir" "$ver_bak"
        had_ver_prev=1
    fi

    if ! mv "$ver_new" "$ver_dir"; then
        rm -rf "$ver_new"
        if [ "$had_ver_prev" -eq 1 ] && [ -e "$ver_bak" ]; then
            mv "$ver_bak" "$ver_dir" || true
        fi
        echo "install.sh: atomic install of ${ver_dir} failed" >&2
        exit 13
    fi

    tmp_link="${lib_base}/.current.tmp.$$"
    rm -f "$tmp_link"
    ln -s "$ver_dir" "$tmp_link"
    if ! mv -Tf "$tmp_link" "$cur_link"; then
        rm -f "$tmp_link"
        echo "install.sh: atomic switch of current symlink failed" >&2
        exit 13
    fi

    echo "installed_bin=${cur_link}/ws-daemon"

    if [ "$REGISTER_SERVICE" = "true" ]; then
        unit_dir="${INSTALL_ROOT}/.config/systemd/user"
        unit_path="${unit_dir}/ws-daemon.service"
        mkdir -p "$unit_dir"
        write_linux_systemd_unit "$unit_path"
        if command -v systemctl >/dev/null 2>&1; then
            if ! (systemctl --user daemon-reload && systemctl --user enable --now ws-daemon.service) >/dev/null 2>&1; then
                echo "todo: systemd user bus unavailable; run after login: systemctl --user daemon-reload && systemctl --user enable --now ws-daemon.service"
            fi
        else
            echo "todo: systemctl not found; start ws-daemon manually from ${cur_link}/ws-daemon"
        fi
        if command -v loginctl >/dev/null 2>&1; then
            user_name="$(id -un)"
            if ! loginctl enable-linger "$user_name" >/dev/null 2>&1; then
                echo "todo: polkit denied enable-linger over SSH; run once locally: sudo loginctl enable-linger ${user_name}"
            fi
        fi
    fi
}

do_rollback_macos() {
    state_file="${STAGING_DIR}/.install_state"
    if [ ! -f "$state_file" ]; then
        cleanup_staging_safe
        echo "rollback=noop"
        return 0
    fi
    install_state="$(cat "$state_file")"
    apps_dir="${INSTALL_ROOT}/Applications"
    app_final="${apps_dir}/WorkStationDaemon.app"
    app_new="${apps_dir}/WorkStationDaemon.app.new"
    app_bak="${apps_dir}/WorkStationDaemon.app.bak"
    la_plist="${INSTALL_ROOT}/Library/LaunchAgents/dev.workstationhub.daemon.plist"
    uid="$(id -u)"
    rm -rf "$app_new"
    if [ "$install_state" = "fresh" ]; then
        if [ "$REGISTER_SERVICE" = "true" ]; then
            launchctl bootout "gui/${uid}" "$la_plist" >/dev/null 2>&1 || true
            rm -f "$la_plist"
        fi
        rm -rf "$app_final"
    elif [ "$install_state" = "upgraded" ]; then
        if [ -e "$app_bak" ]; then
            rm -rf "$app_final"
            mv "$app_bak" "$app_final"
        fi
        if [ "$REGISTER_SERVICE" = "true" ] && [ -f "$la_plist" ] && launchctl print "gui/${uid}" >/dev/null 2>&1; then
            launchctl bootout "gui/${uid}/dev.workstationhub.daemon" >/dev/null 2>&1 || true
            launchctl bootstrap "gui/${uid}" "$la_plist" >/dev/null 2>&1 || true
        fi
    fi
    cleanup_staging_safe
    echo "rollback=ok"
}

do_rollback_linux() {
    state_file="${STAGING_DIR}/.install_state"
    if [ ! -f "$state_file" ]; then
        cleanup_staging_safe
        echo "rollback=noop"
        return 0
    fi
    install_state="$(cat "$state_file")"
    lib_base="${INSTALL_ROOT}/.local/lib/workstation-hub"
    cur_link="${lib_base}/current"
    prev_file="${lib_base}/.current.prev"
    unit_path="${INSTALL_ROOT}/.config/systemd/user/ws-daemon.service"
    rm -rf "${lib_base}"/*.new.* 2>/dev/null || true
    if [ "$install_state" = "fresh" ]; then
        if [ "$REGISTER_SERVICE" = "true" ]; then
            if command -v systemctl >/dev/null 2>&1; then
                systemctl --user disable --now ws-daemon.service >/dev/null 2>&1 || true
            fi
            rm -f "$unit_path"
            if command -v systemctl >/dev/null 2>&1; then
                systemctl --user daemon-reload >/dev/null 2>&1 || true
            fi
        fi
        rm -f "$cur_link" "$prev_file"
        if [ -n "$VERSION" ]; then
            rm -rf "${lib_base}/${VERSION}"
        fi
    elif [ "$install_state" = "upgraded" ]; then
        if [ -n "$VERSION" ]; then
            ver_dir="${lib_base}/${VERSION}"
            ver_bak="${lib_base}/${VERSION}.bak"
            if [ -e "$ver_bak" ]; then
                rm -rf "$ver_dir"
                mv "$ver_bak" "$ver_dir"
            elif [ ! -f "$prev_file" ] && [ -L "$cur_link" ] && [ "$(readlink "$cur_link")" = "$ver_dir" ]; then
                rm -f "$cur_link"
                rm -rf "$ver_dir"
            fi
        fi
        if [ -f "$prev_file" ]; then
            prev_target="$(cat "$prev_file")"
            case "$prev_target" in
                "${lib_base}"/*)
                    if [ -d "$prev_target" ]; then
                        tmp_link="${lib_base}/.current.rollback.$$"
                        rm -f "$tmp_link"
                        ln -s "$prev_target" "$tmp_link"
                        mv -Tf "$tmp_link" "$cur_link"
                    fi
                    ;;
            esac
            rm -f "$prev_file"
        fi
        if [ "$REGISTER_SERVICE" = "true" ] && command -v systemctl >/dev/null 2>&1; then
            systemctl --user try-restart ws-daemon.service >/dev/null 2>&1 || true
        fi
    fi
    cleanup_staging_safe
    echo "rollback=ok"
}

if [ "$ACTION" = "rollback" ]; then
    case "$OS_NAME" in
        Darwin) do_rollback_macos ;;
        Linux) do_rollback_linux ;;
        *) echo "install.sh: unsupported OS ${OS_NAME}" >&2; exit 14 ;;
    esac
    exit 0
fi

# action == install
artifact_path="${STAGING_DIR}/${ARTIFACT_NAME}"
if [ ! -f "$artifact_path" ] || [ -L "$artifact_path" ]; then
    echo "install.sh: artifact missing or symlink: ${artifact_path}" >&2
    exit 9
fi

actual_sha="$(compute_sha256 "$artifact_path")"
if [ "$actual_sha" != "$EXPECTED_SHA256" ]; then
    echo "install.sh: sha256 mismatch (expected=${EXPECTED_SHA256}, actual=${actual_sha})" >&2
    exit 10
fi

case "$OS_NAME" in
    Darwin) do_install_macos "$artifact_path" ;;
    Linux) do_install_linux "$artifact_path" ;;
    *) echo "install.sh: unsupported OS ${OS_NAME}" >&2; exit 14 ;;
esac

echo "listen_port=${LISTEN_PORT}"
echo "install=ok"
