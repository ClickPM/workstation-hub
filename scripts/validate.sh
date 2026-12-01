#!/usr/bin/env bash
# 本地验证门禁。依次跑格式、lint、测试、许可证 / 依赖、规则 6 与画板索引检查。
# 本脚本不得调用 git：同步到 Arch 的 worktree 可能没有可用 .git。
#
# 用法：
#   scripts/validate.sh [--quick]
#
#   --quick   只跑静态检查：fmt、unsafe 位置门、forbid 门、画板索引一致性
#   -h|--help 打印本说明
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

quick=0
while [ $# -gt 0 ]; do
  case "$1" in
    --quick) quick=1; shift ;;
    -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
done

if ! command -v cargo >/dev/null 2>&1; then
  echo "validate: 找不到 cargo；请先安装 rustup / Rust 工具链" >&2
  exit 1
fi
if [ "$quick" -eq 0 ]; then
  if ! cargo deny --version >/dev/null 2>&1; then
    echo "validate: 找不到可用的 cargo-deny；请运行 cargo install --locked cargo-deny@0.22.2" >&2
    exit 1
  fi
fi

check_unsafe_locations() {
  [ -d crates ] || { echo "crates/ 不存在" >&2; return 1; }

  local list stripped matches match line_no found file
  list="$(mktemp "${TMPDIR:-/tmp}/wsh-validate-files.XXXXXX")"
  find crates -type d -name target -prune -o -type f -name '*.rs' -print | LC_ALL=C sort > "$list"

  found=0
  while IFS= read -r file; do
    case "$file" in
      crates/ws-agent/src/win32/*|crates/ws-daemon/src/platform/*) continue ;;
    esac

    stripped="$(sed -E -e 's/"([^"\\]|\\.)*"/""/g' -e 's|//.*$||' "$file")"
    matches="$(printf '%s\n' "$stripped" | grep -nE '(^|[^[:alnum:]_])unsafe[[:space:]]*(\{|\(|(fn|impl|trait|extern|auto)([^[:alnum:]_]|$))' || true)"
    if [ -n "$matches" ]; then
      printf '%s\n' "$matches" | while IFS= read -r match; do
        line_no="${match%%:*}"
        printf '%s:%s: %s\n' "$file" "$line_no" "$(sed -n "${line_no}p" "$file")"
      done
      found=1
    fi
  done < "$list"
  rm -f "$list"

  if [ "$found" -ne 0 ]; then
    echo "规则 6：unsafe 只允许出现在 crates/ws-agent/src/win32/ 与 crates/ws-daemon/src/platform/" >&2
    return 1
  fi
}

check_forbid_gates() {
  local bad crate root has_root
  bad=0
  for crate in ws-proto ws-core ws-cli; do
    has_root=0
    for root in "crates/$crate/src/lib.rs" "crates/$crate/src/main.rs" "crates/$crate/src/bin/"*.rs; do
      [ -f "$root" ] || continue
      has_root=1
      if ! grep -qE '^[[:space:]]*#!\[forbid\([^]]*unsafe_code' "$root"; then
        echo "$root 缺少 #![forbid(unsafe_code)]"
        bad=1
      fi
    done
    if [ "$has_root" -eq 0 ]; then
      echo "crates/$crate 没有 crate 根（src/lib.rs、src/main.rs 或 src/bin/*.rs）"
      bad=1
    fi
  done
  [ "$bad" -eq 0 ]
}

check_design_index() {
  [ -f design/README.md ] || { echo "缺少 design/README.md"; return 1; }

  local tmp dc_links png_links disk_dc disk_png bad rel pair
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/wsh-validate-design.XXXXXX")"
  dc_links="$tmp/dc-links"
  png_links="$tmp/png-links"
  disk_dc="$tmp/disk-dc"
  disk_png="$tmp/disk-png"
  bad=0

  grep -oE '\]\([^)]+[.]dc[.]html\)' design/README.md 2>/dev/null | sed -E 's/^\]\(//; s/\)$//' | LC_ALL=C sort -u > "$dc_links" || true
  grep -oE '\]\([^)]+[.]png\)' design/README.md 2>/dev/null | sed -E 's/^\]\(//; s/\)$//' | LC_ALL=C sort -u > "$png_links" || true
  if [ ! -s "$dc_links" ]; then
    echo "design/README.md 没有链接任何 .dc.html"
    bad=1
  fi
  find design -type f -name '*.dc.html' ! -path '*/_runtime/*' ! -path '*/input/*' | sed -E 's|^design/||' | LC_ALL=C sort > "$disk_dc"
  find design -type f -name '*.png' ! -path '*/_runtime/*' ! -path '*/input/*' | sed -E 's|^design/||' | LC_ALL=C sort > "$disk_png"

  while IFS= read -r rel; do
    [ -n "$rel" ] || continue
    if [ ! -f "design/$rel" ]; then
      echo "README 链接的 .dc.html 不存在：design/$rel"
      bad=1
    fi
    pair="${rel%.dc.html}.png"
    if [ ! -f "design/$pair" ]; then
      echo "README 链接的 $rel 缺少同名 PNG：design/$pair"
      bad=1
    fi
    if ! grep -Fxq "$pair" "$png_links"; then
      echo "README 链接了 $rel，但未链接同名 PNG：$pair"
      bad=1
    fi
  done < "$dc_links"

  while IFS= read -r rel; do
    [ -n "$rel" ] || continue
    if [ ! -f "design/$rel" ]; then
      echo "README 链接的 .png 不存在：design/$rel"
      bad=1
    fi
    pair="${rel%.png}.dc.html"
    if [ ! -f "design/$pair" ]; then
      echo "README 链接的 $rel 缺少同名 .dc.html：design/$pair"
      bad=1
    fi
    if ! grep -Fxq "$pair" "$dc_links"; then
      echo "README 链接了 $rel，但未链接同名 .dc.html：$pair"
      bad=1
    fi
  done < "$png_links"

  while IFS= read -r rel; do
    [ -n "$rel" ] || continue
    if ! grep -Fxq "$rel" "$dc_links"; then
      echo "磁盘画板未被 README 链接：design/$rel"
      bad=1
    fi
  done < "$disk_dc"

  while IFS= read -r rel; do
    [ -n "$rel" ] || continue
    pair="${rel%.png}.dc.html"
    if [ ! -f "design/$pair" ]; then
      echo "磁盘 PNG 缺少同名 .dc.html：design/$rel"
      bad=1
    fi
  done < "$disk_png"

  rm -rf "$tmp"
  [ "$bad" -eq 0 ]
}

if [ "$quick" -eq 1 ]; then
  total_steps=4
else
  total_steps=7
fi
step_index=0

run_step() {
  local name="$1"
  shift
  step_index=$((step_index + 1))
  echo "==> [$step_index/$total_steps] $name"
  if ! "$@"; then
    echo "validate: 第 ${step_index} 步「${name}」失败" >&2
    exit 1
  fi
}

run_step "cargo fmt --check" cargo fmt --all -- --check
if [ "$quick" -eq 0 ]; then
  run_step "cargo clippy" cargo clippy --workspace --all-targets --locked -- -D warnings
  run_step "cargo test" cargo test --workspace --locked
  run_step "cargo deny check" cargo deny check
fi
run_step "unsafe 位置门" check_unsafe_locations
run_step "forbid(unsafe_code) 门" check_forbid_gates
run_step "画板索引一致性" check_design_index

if [ "$quick" -eq 1 ]; then
  echo "validate: 全部 $total_steps 步通过（--quick）"
else
  echo "validate: 全部 $total_steps 步通过"
fi
