#!/usr/bin/env bash
# Linux 发布包 GLIBC 门槛校验（CI 闸门）。
#
# 用法：
#   scripts/linux-package/check-glibc.sh <上限，如 2.35> <目录或文件...>
#
# 做什么：
#   对每个 ELF 文件（可执行文件与 .so 一起查）扫描它**需要**的 GLIBC 版本符号：
#     * objdump -T：动态符号表里未定义的（*UND*）符号，带 (GLIBC_x.y) 版本；
#     * readelf --version-info：.gnu.version_r 里 NEEDED 的 GLIBC_ 版本记录。
#   两者取并集、求最大值，与上限逐个版本号比较（按数字比，不按字符串比，
#   所以 2.9 < 2.10 不会比错）。
#
#   任何一个文件超限 → 打印清单 + 退出码 1（CI 直接红）；全部通过 → 打印每个
#   文件需要的最高 GLIBC 版本与总最高值 → 退出码 0。
#
# 为什么要查 .so：四个可执行文件是 prefer-dynamic 构建，真正的实现（以及它链接的
# libc 调用）在 libsanguai_*.so 里。只查 exe 会漏掉 .so 里的高版本符号。
set -uo pipefail

LIMIT="${1:-}"
shift || true
if [ -z "$LIMIT" ] || [ "$#" -eq 0 ]; then
  echo "用法：$0 <GLIBC 上限，如 2.35> <目录或文件...>" >&2
  exit 64
fi
case "$LIMIT" in
  [0-9]*.[0-9]*) ;;
  *) echo "GLIBC 上限格式不对：$LIMIT（应形如 2.35）" >&2; exit 64 ;;
esac

# 版本号比较：vercmp 2.35 2.34 → 1（a > b）；相等 0；a < b → -1
vercmp() {
  python3 - "$1" "$2" <<'PY'
import sys
def key(v):
    return tuple(int(x) for x in v.split(".") if x.isdigit())
a, b = key(sys.argv[1]), key(sys.argv[2])
print((a > b) - (a < b))
PY
}

# 收集文件清单：目录则递归找 ELF（用 file 判定，跳过文本/脚本）
collect() {
  local p
  for p in "$@"; do
    if [ -d "$p" ]; then
      find "$p" -type f \( -perm -u+x -o -name '*.so' -o -name '*.so.*' \) -print0
    elif [ -f "$p" ]; then
      printf '%s\0' "$p"
    fi
  done
}

max_ver="0.0"
fail=0
checked=0

while IFS= read -r -d '' f; do
  # 只查 ELF
  if ! file -b "$f" | grep -q '^ELF'; then
    continue
  fi
  checked=$((checked + 1))
  # 需要的 GLIBC 版本：objdump -T 的 UND 行 + readelf 的 version needs
  vers="$(
    {
      objdump -T "$f" 2>/dev/null | awk '/\*UND\*/{for(i=1;i<=NF;i++) if($i ~ /^\(GLIBC_/) {gsub(/[()]/,"",$i); print substr($i,7)}}'
      readelf --version-info "$f" 2>/dev/null | grep -oE 'Name: GLIBC_[0-9.]+' | sed 's/Name: GLIBC_//'
    } | grep -E '^[0-9]+(\.[0-9]+)*$' | sort -uV
  )"
  if [ -z "$vers" ]; then
    printf '[?] %-52s 无 GLIBC 版本需求（静态或纯脚本）\n' "$f"
    continue
  fi
  fmax="$(printf '%s\n' "$vers" | tail -n1)"
  over=""
  while read -r v; do
    [ -z "$v" ] && continue
    if [ "$(vercmp "$v" "$LIMIT")" = "1" ]; then
      over="$over $v"
    fi
  done <<<"$vers"

  if [ -n "$over" ]; then
    printf '[X] %-52s 最高 GLIBC_%s  超限:%s\n' "$f" "$fmax" "$over"
    echo "    全部需求：$(printf '%s ' $vers)"
    fail=1
  else
    printf '[√] %-52s 最高 GLIBC_%s\n' "$f" "$fmax"
  fi
  if [ "$(vercmp "$fmax" "$max_ver")" = "1" ]; then max_ver="$fmax"; fi
done < <(collect "$@")

echo "----------------------------------------------------------------"
echo "检查了 $checked 个 ELF 文件；综合最高需求 GLIBC_$max_ver；上限 GLIBC_$LIMIT"
if [ "$checked" -eq 0 ]; then
  echo "没有找到任何 ELF 文件，校验无效（路径不对？）" >&2
  exit 2
fi
if [ "$(vercmp "$max_ver" "$LIMIT")" = "1" ]; then
  fail=1
fi
if [ "$fail" -ne 0 ]; then
  echo "GLIBC 门槛校验失败：产物要求高于 GLIBC_$LIMIT，在 Ubuntu 22.04（glibc 2.35）及以下跑不起来。" >&2
  echo "常见原因：构建跑在了 glibc 更新的 runner（如 ubuntu-latest=24.04）上。" >&2
  exit 1
fi
echo "GLIBC 门槛校验通过：最高 GLIBC_$max_ver ≤ GLIBC_$LIMIT"
exit 0
