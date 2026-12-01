#!/usr/bin/env bash
# 独立审查发起脚本（执行器中立）。流程与口径见 docs/review-workflow.md 与 AGENTS.md「开发模式」。
#
# 做四件事：验 git 范围非空 → 把 .review/review-prompt.md 实例化（填 {{RANGE}} / {{NOTE}}，review 档删 adversarial 段）
#           → 写到 .review/runs/<时间戳>-<kind>.prompt.md → 若给了 --exec，就用它拉起所有者指定的只读执行器。
#
# 用法：
#   scripts/review.sh [--scope branch|since|worktree] [--base <ref>] [--kind review|adversarial]
#                     [--note "<本轮要点>"] [--exec "<执行器命令>"] [--wait]
#
#   --scope branch    <base>...HEAD（默认；轮次前两轮的全量范围）
#   --scope since     <base>..HEAD（第 3 轮起只审整改 diff；迭代默认一轮也用它）
#   --scope worktree  未提交的改动（范围写作 HEAD，含未跟踪文件）
#   --base            默认 main
#   --exec            执行器命令，由 bash -c 执行；可用环境变量：
#                       REVIEW_PROMPT  实例化后的任务书路径
#                       REVIEW_RANGE   本次 git 范围
#                     stdout → .review/runs/<时间戳>-<kind>.out.md，stderr → 同名 .err.log
#                     也可用环境变量 REVIEW_EXEC 传入。都不给时只生成任务书、不发起（执行器须由所有者指定）。
#   --wait            前台阻塞跑（小 diff）；默认后台跑并打印 pid
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

scope=branch base=main kind=review note="" exec_cmd="${REVIEW_EXEC:-}" wait=0
while [ $# -gt 0 ]; do
  case "$1" in
    --scope) scope="$2"; shift 2 ;;
    --base)  base="$2"; shift 2 ;;
    --kind)  kind="$2"; shift 2 ;;
    --note)  note="$2"; shift 2 ;;
    --exec)  exec_cmd="$2"; shift 2 ;;
    --wait)  wait=1; shift ;;
    -h|--help) sed -n '2,24p' "$0"; exit 0 ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
done

case "$kind" in review|adversarial) ;; *) echo "--kind 只能是 review / adversarial" >&2; exit 2 ;; esac

case "$scope" in
  branch)   range="$base...HEAD" ;;
  since)    range="$base..HEAD" ;;
  worktree) range="HEAD" ;;
  *) echo "--scope 只能是 branch / since / worktree" >&2; exit 2 ;;
esac

if [ "$scope" = worktree ]; then
  if git diff --quiet HEAD && [ -z "$(git ls-files --others --exclude-standard)" ]; then
    echo "范围为空：没有未提交的改动" >&2; exit 1
  fi
else
  git rev-parse --verify --quiet "$base^{commit}" >/dev/null || { echo "基线不存在：$base" >&2; exit 1; }
  if git diff --quiet "$range"; then echo "范围为空：$range" >&2; exit 1; fi
fi

template=".review/review-prompt.md"
[ -f "$template" ] || { echo "缺任务书模板：$template" >&2; exit 1; }
mkdir -p .review/runs
stamp="$(date +%Y%m%d-%H%M%S)-$$"   # 带 pid，同一秒内多次发起不互相覆盖
prefix=".review/runs/$stamp-$kind"
prompt="$prefix.prompt.md"

python3 -I - "$template" "$prompt" "$range" "$note" "$kind" <<'PY'
import re, sys
src, dst, rng, note, kind = sys.argv[1:6]
text = open(src, encoding="utf-8").read()
text = text.replace("{{RANGE}}", rng).replace("{{NOTE}}", note or "（无）")
if kind == "review":
    text = re.sub(r"<!-- ADVERSARIAL-ONLY-START -->.*?<!-- ADVERSARIAL-ONLY-END -->\n?", "", text, flags=re.S)
open(dst, "w", encoding="utf-8").write(text)
PY

echo "范围：$range"
echo "任务书：$prompt"
git diff --stat "$range" | tail -1 || true
if [ "$scope" = worktree ]; then
  echo " 另有未跟踪文件 $(git ls-files --others --exclude-standard | wc -l | tr -d ' ') 个（同属本次范围）"
fi

if [ -z "$exec_cmd" ]; then
  cat <<EOF

未指定执行器：只生成了任务书，未发起审查。
审查执行器与模型由所有者指定（AGENTS.md「角色与执行器」），且必须只读、模型独立于开发者主会话。
- 用 CLI：scripts/review.sh <同样参数> --exec "<命令，读 \$REVIEW_PROMPT>"
- 用子代理：提示词「读 AGENTS.md 与 $prompt，严格按第 1 到 6 节执行审查；只输出第 5 节格式的结论，不修改任何文件」
EOF
  exit 0
fi

out="$prefix.out.md"
err="$prefix.err.log"
export REVIEW_PROMPT="$repo_root/$prompt" REVIEW_RANGE="$range"
echo "执行器：$exec_cmd"
echo "产物：$out（结束时一次性落地）/ $err"
if [ "$wait" = 1 ]; then
  set +e
  bash -c "$exec_cmd" >"$out" 2>"$err" </dev/null
  code=$?
  set -e
  echo "退出码：$code"
  [ -s "$out" ] || echo "警告：$out 为空——先查发起参数与 $err，再判断是否硬失败" >&2
  exit "$code"
else
  nohup bash -c "$exec_cmd" >"$out" 2>"$err" </dev/null &
  echo "后台 pid：$!（判死活看进程是否在、$out 是否非空；审查期间不要改工作树）"
fi
