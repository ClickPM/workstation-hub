#!/usr/bin/env bash
# 按 pins/upstream.json 拉取钉版本的 Capati/odin-imgui 到 client-odin/vendor/imgui。
# 不依赖 python / jq，兼容 ROG Git Bash；不在上游源码里改代码（规则 5）。
#
# 用法：scripts/fetch-imgui.sh
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

pins="pins/upstream.json"
dest="client-odin/vendor/imgui"
[ -f "$pins" ] || { echo "缺少 $pins" >&2; exit 1; }

block="$(awk '/"odin-imgui"[[:space:]]*:/ { in_block=1 } in_block { print } in_block && /^  }/ { exit }' "$pins")"
repo="$(printf '%s\n' "$block" | sed -n 's/.*"repo"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
commit="$(printf '%s\n' "$block" | sed -n 's/.*"commit"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"

if ! printf '%s' "$commit" | grep -qE '^[0-9a-f]{40}$'; then
  echo "pins/upstream.json 里 odin-imgui.commit 缺失或不是 40 位小写十六进制" >&2
  exit 1
fi
case "$repo" in
  https://github.com/*) ;;
  *) echo "pins/upstream.json 里 odin-imgui.repo 必须以 https://github.com/ 开头" >&2; exit 1 ;;
esac

if [ -e "$dest/.git" ]; then
  origin="$(git -C "$dest" remote get-url origin 2>/dev/null || true)"
  if [ "$origin" != "$repo" ]; then
    echo "$dest 的 origin 是 '$origin'，与 pins 的 '$repo' 不一致" >&2
    exit 1
  fi
  if [ -n "$(git -C "$dest" status --porcelain)" ]; then
    echo "$dest 有本地改动，拒绝覆盖；规则 5 不在上游源码里改代码" >&2
    exit 1
  fi
  if ! git -C "$dest" cat-file -e "$commit^{commit}" 2>/dev/null; then
    git -C "$dest" fetch --depth 1 origin "$commit"
  fi
  git -C "$dest" checkout -q --detach "$commit"
else
  if [ -d "$dest" ] && [ -n "$(ls -A "$dest" 2>/dev/null)" ]; then
    echo "$dest 已存在、不是 git 仓库且非空；拒绝删除或覆盖" >&2
    exit 1
  fi
  mkdir -p "$dest"
  git -C "$dest" init -q
  git -C "$dest" remote add origin "$repo"
  git -C "$dest" fetch --depth 1 origin "$commit"
  git -C "$dest" checkout -q --detach FETCH_HEAD
fi

head_commit="$(git -C "$dest" rev-parse HEAD)"
if [ "$head_commit" != "$commit" ]; then
  echo "校验失败：$dest HEAD 是 $head_commit，应为 $commit" >&2
  exit 1
fi

echo "odin-imgui @ $commit → $dest"
