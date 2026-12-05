#!/usr/bin/env bash
# 只用 find 复演 v0.5.4 清理语句的失败形态：同一批里父目录和子文件都在时，
# 按「浅→深」删才不会碰到已消失的路径。这是对 CI PowerShell 逻辑的等价推演，
# 不是 pwsh 实测（本机没有 pwsh）。
set -u
root=$(mktemp -d)
mkdir -p "$root/dist-b/server/data/sanguai_admin_db" "$root/dist-b/server/logs" "$root/dist-b/control_layer"
echo x > "$root/dist-b/server/logs/server-20261205-170927.log"
echo y > "$root/dist-b/server/data/sanguai_admin_db/db"

echo "== 清理前 =="
find "$root/dist-b" -mindepth 1 | sort | sed "s#$root/##"

# 等价于修好后的逻辑：先列出来，按路径深度排序，删之前 Test-Path。
mapfile -t junk < <(find "$root/dist-b" -depth \( -name 'sanguai*_db' -o -name logs -o -name '*.log' \) -print | awk -F/ '{print NF"\t"$0}' | sort -n | cut -f2-)
for p in "${junk[@]}"; do
  [ -e "$p" ] || { echo "跳过（已随父目录删除）：${p#$root/}"; continue; }
  echo "清理：${p#$root/}"
  rm -rf "$p"
done

left=$(find "$root/dist-b" \( -name 'sanguai*_db' -o -name logs -o -name '*.log' \) -print)
echo "== 清理后残留 =="
if [ -z "$left" ]; then echo "（无）"; else echo "$left"; fi
[ -z "$left" ] || exit 1
rm -rf "$root"
echo "PASS：父目录与子文件同批时按深度删除不留残、不报错"
