# 第 2 阶段 · 第 1 段：现状与视频探测

分支：`phase2/gui-polish`（基于 main 的 `afd9456 补三小妖动画视频`）
记录时间：2026-12-02

## 代码期望的视频路径

全仓搜索 `assets/videos` 的引用只出现在：

- `scripts/extract_frames.sh`：`assets/videos/<小妖>.mp4` → 抽帧到 `assets/frames-<小妖>/`
- `ui/src/frames.rs` / `ui/src/lib.rs` 的注释（说明帧的来源）

**运行时不读 mp4**：三个 exe 里的图片/动画帧全部由 `include_bytes!` 编进二进制，
mp4 只是“抽帧的源文件”。因此不存在“代码路径与实际资源不一致”的问题，无需改路径。

## 三个 mp4 探测（ffprobe，原始结果见 `evidence/mp4-probe.txt`）

| 文件 | 大小 | 编码 | 分辨率 | 帧率 | 帧数 | 时长 | 容器 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| assets/videos/dujiao.mp4 | 4,868,564 B (4.6 MiB) | h264 | 960×960 | 24/1 | 240 | 10.000 s | mp4 |
| assets/videos/baibu.mp4 | 6,139,020 B (5.9 MiB) | h264 | 960×960 | 24/1 | 240 | 10.000 s | mp4 |
| assets/videos/yaguai.mp4 | 4,593,700 B (4.4 MiB) | h264 | 960×960 | 24/1 | 240 | 10.000 s | mp4 |

结论：三个文件都能被 ffprobe 正常解析，H.264 960×960、24fps、整段 10 秒、240 帧，可正常解码。

## 抽帧策略（只算一次，结果入库复用）

`scripts/extract_frames.sh` 以 `fps=2, scale=260:260` 抽出每只 20 帧
（2fps × 10s），再把米白底抠成透明，写入 `assets/frames-<小妖>/f01..f20.png`。
帧图入库后，CI/本地构建直接 `include_bytes!`，不再重复抽帧。
