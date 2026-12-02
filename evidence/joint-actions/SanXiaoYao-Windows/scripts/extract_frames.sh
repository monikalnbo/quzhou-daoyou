#!/usr/bin/env bash
# 从 assets/videos/<小妖>.mp4 重新抽取头像台动画帧。
#
# 产物：assets/frames-<小妖>/f01.png … f20.png（2fps × 10 秒 = 20 帧，260×260，透明背景）
# 用法：在仓库根目录执行  bash scripts/extract_frames.sh
# 依赖：ffmpeg（带 h264 解码器）、ImageMagick（convert）
#
# 步骤：
#   1) ffmpeg 按 2fps 抽 20 帧并缩放到 260×260；
#   2) 视频是米白底，用 ImageMagick 把“从四角连通的底色”抠成透明，
#      这样头像台深色背景上不会出现色块方块；
#   3) 抠像只影响与外圈连通的底色，角色内部的浅色区域保持不透明。
#
# 注意：
#   1) 抽完帧后如果帧数变化，需要同步改 ui/src/frames.rs 的 include_bytes! 清单，
#      否则编译说明资源缺失——这是故意的，宁可编译期报错，也不要运行时黑屏。
#   2) 帧图会在 compile 时被 include_bytes! 打进三个 exe（不再依赖外部文件），
#      因此 assets/frames-*/ 就是 Windows 包里的动画资源。
set -euo pipefail

cd "$(dirname "$0")/.."

for id in dujiao baibu yaguai; do
    src="assets/videos/${id}.mp4"
    dst="assets/frames-${id}"
    if [[ ! -f "$src" ]]; then
        echo "缺少视频：$src" >&2
        exit 1
    fi
    mkdir -p "$dst"
    rm -f "$dst"/*.png
    ffmpeg -v error -y -i "$src" -vf "fps=2,scale=260:260" "$dst/f%02d.png"

    # 取第一帧左上角的像素作为这一只的底色，再逐帧把连通底色抠透明。
    bg=$(convert "$dst/f01.png" -format "%[pixel:p{1,1}]" info:)
    tmp="$(mktemp -d)"
    for f in "$dst"/*.png; do
        convert "$f" \
            -bordercolor "$bg" -border 2 \
            -fuzz 9% -fill none -draw "alpha 0,0 floodfill" \
            -shave 2x2 "PNG32:$tmp/$(basename "$f")"
    done
    mv "$tmp"/*.png "$dst"/
    rmdir "$tmp"
    echo "${id}: $(ls "$dst" | wc -l) 帧 -> $dst（底色 $bg 已抠透明）"
done

# 静态立绘同理抠掉米白底：头像台深色舞台上不会出现方块，
# 白卡片/聊天气泡等浅色区域不受影响（透明处显示底色即可）。
for id in dujiao baibu yaguai; do
    src="assets/${id}.png"
    [[ -f "$src" ]] || { echo "缺少立绘：$src" >&2; exit 1; }
    bg=$(convert "$src" -format "%[pixel:p{2,2}]" info:)
    convert "$src" \
        -bordercolor "$bg" -border 2 \
        -fuzz 9% -fill none -draw "alpha 0,0 floodfill" \
        -shave 2x2 "PNG32:$src"
    echo "${id}: 静态立绘 $src（底色 $bg 已抠透明）"
done

echo "完成。若帧数有变化，请同步更新 ui/src/frames.rs。"
