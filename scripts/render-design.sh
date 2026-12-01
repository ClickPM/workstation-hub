#!/usr/bin/env bash
# 把设计稿目录里的每个 `<Name>.dc.html` 渲染成同目录同名的 `<Name>.png`（验收基准）。
#
# 用法：scripts/render-design.sh [设计稿目录]        默认 design/ws-ui-v2.1
# 环境：BROWSER=<Chromium 系浏览器可执行文件>        默认依次找 Edge / Chrome / Chromium
#       RENDER_WAIT_MS=<虚拟时间预算>                 默认 8000（等 React 运行时与 Google Fonts）
#
# 为什么要起本地 HTTP 服务：`.dc.html` 依赖同目录 `_runtime/*.js`，并用 <dc-import name="Main">
# 按文件名互相引用；file:// 下浏览器会拦脚本（见该目录 EXPORT.md）。
# 尺寸取文件内 `$preview` 的 width/height（data-props），scale 1。画布自带的 PNG 导出件不作基准。
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dir="${1:-design/ws-ui-v2.1}"
case "$dir" in /*) ;; *) dir="$repo_root/$dir" ;; esac
[ -d "$dir" ] || { echo "目录不存在：$dir" >&2; exit 1; }

browser="${BROWSER:-}"
if [ -z "$browser" ]; then
  for c in \
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge" \
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "/Applications/Chromium.app/Contents/MacOS/Chromium" \
    "$(command -v msedge 2>/dev/null || true)" \
    "$(command -v google-chrome 2>/dev/null || true)" \
    "$(command -v chromium 2>/dev/null || true)"; do
    if [ -n "$c" ] && [ -x "$c" ]; then browser="$c"; break; fi
  done
fi
[ -n "$browser" ] || { echo "找不到 Chromium 系浏览器，请设置 BROWSER" >&2; exit 1; }

wait_ms="${RENDER_WAIT_MS:-8000}"
port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
profile="$(mktemp -d)"

python3 -m http.server "$port" --bind 127.0.0.1 --directory "$dir" >/dev/null 2>&1 &
server_pid=$!
disown "$server_pid"   # 退出时 kill 它不打印作业通知
trap 'kill "$server_pid" 2>/dev/null || true; rm -rf "$profile"' EXIT

for _ in $(seq 1 50); do
  curl -fsS -o /dev/null "http://127.0.0.1:$port/" 2>/dev/null && break
  sleep 0.1
done

count=0
for src in "$dir"/*.dc.html; do
  [ -e "$src" ] || continue
  name="$(basename "$src" .dc.html)"
  size="$(python3 -I - "$src" <<'PY'
import json, re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r"data-props='([^']*)'", text)
w, h = 1440, 900
if m:
    p = json.loads(m.group(1)).get("$preview", {})
    w, h = int(p.get("width", w)), int(p.get("height", h))
print(f"{w},{h}")
PY
)"
  out="$dir/$name.png"
  "$browser" --headless=new --disable-gpu --hide-scrollbars --no-first-run \
    --no-default-browser-check --user-data-dir="$profile" \
    --force-device-scale-factor=1 --window-size="$size" \
    --virtual-time-budget="$wait_ms" --run-all-compositor-stages-before-draw \
    --screenshot="$out" "http://127.0.0.1:$port/$name.dc.html" >/dev/null 2>&1
  [ -s "$out" ] || { echo "渲染失败：$name" >&2; exit 1; }
  echo "$name.dc.html → $name.png ($size)"
  count=$((count + 1))
done
[ "$count" -gt 0 ] || { echo "目录里没有 .dc.html：$dir" >&2; exit 1; }
