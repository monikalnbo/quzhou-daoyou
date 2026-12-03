#!/usr/bin/env bash
# 生成 Windows 分发包的资源清单：dist/resource-manifest.txt
# 用法：在仓库根目录执行  bash scripts/gen_resource_manifest.sh [dist 目录]
# 清单内容：路径、大小、sha256，并标注资源是“编进 exe”还是“随包附带”。
set -euo pipefail
cd "$(dirname "$0")/.."
DIST="${1:-dist}"
mkdir -p "$DIST"
OUT="$DIST/resource-manifest.txt"

emit() {
    local path="$1" note="$2"
    if [[ -f "$path" ]]; then
        local size sha
        size=$(stat -c %s "$path" 2>/dev/null || stat -f %z "$path")
        sha=$(sha256sum "$path" 2>/dev/null | cut -d' ' -f1 || shasum -a 256 "$path" | cut -d' ' -f1)
        printf '%-56s %10s  %s  %s\n' "$path" "$size" "$sha" "$note" >>"$OUT"
    fi
}

{
    echo "# 《三小妖上岗》Windows 分发包资源清单"
    echo "# 生成时间：$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
    echo "# 列：路径  字节  sha256  说明"
    echo "# 说明中 [embedded] = 编译期 include_bytes! 编进 exe（运行不依赖外部文件）"
    echo "#        [bundled]  = 随包附带，供复现抽取/核对源视频"
    echo
} >"$OUT"

for f in dujiao baibu yaguai; do
    emit "assets/videos/${f}.mp4" "[bundled] 源视频 10s/24fps/960x960 h264"
done
for d in dujiao baibu yaguai; do
    n=$(ls assets/frames-"$d"/*.png 2>/dev/null | wc -l)
    for i in $(seq -w 1 "$n"); do
        emit "assets/frames-${d}/f${i}.png" "[embedded] 动画帧 ${d} #${i}"
    done
done
emit "scripts/extract_frames.sh" "[bundled] 帧抽取脚本"
emit "README.md" "[bundled] 说明文档"
emit "README-WINDOWS-快速开始.md" "[bundled] Windows 小白安装/运行/卸载说明"

{
    echo
    echo "## 资源与程序的对应关系"
    echo "动画帧 assets/frames-*/f01..f20.png 由 ui/src/frames.rs 的 include_bytes! 在编译时"
    echo "打进 sanguai-visitor.exe / sanguai-merchant.exe / sanguai-server.exe，因此 exe 单独拷走"
    echo "也能正常播放动画；assets/videos/*.mp4 仅用于重新抽帧，随包附带便于复现。"
} >>"$OUT"

echo "已写入 $OUT（$(grep -vc '^#' "$OUT") 行资源记录）"
