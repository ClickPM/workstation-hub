#!/usr/bin/env bash
# 本地验证门禁。依次跑格式、lint、测试、许可证 / 依赖、架构与安全不变量门禁。
# 本脚本不得调用 git：同步到 Arch 的 worktree 可能没有可用 .git。
#
# 用法：
#   scripts/validate.sh [--quick]
#
#   --quick   只跑静态检查：fmt、架构/安全/pins/画板不变量检查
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
if ! command -v python3 >/dev/null 2>&1; then
  echo "validate: 找不到 python3" >&2
  exit 1
fi
if [ "$quick" -eq 0 ]; then
  if ! cargo deny --version >/dev/null 2>&1; then
    echo "validate: 找不到可用的 cargo-deny；请运行 cargo install --locked cargo-deny@0.22.2" >&2
    exit 1
  fi
fi

if [ "$quick" -eq 1 ]; then
  total_steps=2
else
  total_steps=5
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
run_step "repo invariants (unsafe/boundaries/pins/secrets/design)" python3 -I scripts/check-invariants.py

if [ "$quick" -eq 1 ]; then
  echo "validate: 全部 $total_steps 步通过（--quick）"
else
  echo "validate: 全部 $total_steps 步通过"
fi
