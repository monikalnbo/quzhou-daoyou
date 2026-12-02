# 第 2 阶段 · GUI 与头像台动画 — 交付报告

分支：`phase2/gui-polish`（从 `main` 的 `afd9456 补三小妖动画视频` 切出）
隔离目录：`/root/p2repo`（未触碰共享工作树，未改动 `phase1/audit-and-gap-fixes`）
日期：2026-12-02

## 1. 提交记录（每段一次 commit）

| 段 | commit | 内容 |
| --- | --- | --- |
| 2-1 | `be41bd1` | 确认 main 基线 afd9456；三只 mp4 探测结果 + 代码期望路径核对 |
| 2-2 | `398e81b` | 头像台接入三小妖动画、UI 美化、优雅降级、抽帧/清单脚本、CI |
| 2-3 | 本 commit | 真实播放截图、构建原始输出、Windows 资源清单、本报告 |

## 2. 三个 mp4 的探测结果（大小 + 能否解析）

ffprobe 完整原始输出见 `evidence/mp4-probe.txt`。

| 文件 | 大小 | 编码 | 分辨率 | 帧率 | 帧数 | 时长 | 解析 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| assets/videos/dujiao.mp4 | 4,868,564 B (4.6 MiB) | h264 | 960×960 | 24/1 | 240 | 10.000 s | 正常 |
| assets/videos/baibu.mp4 | 6,139,020 B (5.9 MiB) | h264 | 960×960 | 24/1 | 240 | 10.000 s | 正常 |
| assets/videos/yaguai.mp4 | 4,593,700 B (4.4 MiB) | h264 | 960×960 | 24/1 | 240 | 10.000 s | 正常 |

## 3. 代码期望的视频路径核对

全仓搜索 `assets/videos` 只出现在：

- `scripts/extract_frames.sh`（`assets/videos/<小妖>.mp4` → 抽帧）
- `ui/src/lib.rs`、`ui/src/frames.rs` 的注释

运行时不读 mp4：动画帧由 `include_bytes!` 编进三个 exe，mp4 仅作为抽帧源文件随包附带。
因此不存在“代码路径与实际资源不一致”，无需改路径。

## 4. 改动范围

| 文件 | 改动 |
| --- | --- |
| `ui/src/lib.rs` | 设计系统（色板/字号/卡片/按钮）；`avatar_stage2` 深色双色舞台、金环头像盘、占位符；`frame()` 7fps 循环播放，缺帧回退静态立绘；0.45s 换场淡出；`DemoPlan::from_env()`；`verify_cli()` 资源自检 |
| `ui/src/frames.rs` | 三只各 20 帧的 `include_bytes!` 清单（2fps×10s，260×260） |
| `visitor/src/main.rs` | 接入 `avatar_stage2`；新增 `switch_t`；`SANXIAOYAO_DEMO` / `SANXIAOYAO_DEMO_BUSY` 确定性演示；`SANXIAOYAO_VERIFY=1` 无窗口自检 |
| `merchant/src/main.rs` | 接入 `avatar_stage2`，状态显示“值班中” |
| `assets/*.png`、`assets/frames-*/f01..f20.png` | 米白底抠成透明 PNG32（深色舞台无方块） |
| `scripts/extract_frames.sh` | 抽帧一次入库 + 连通底色抠透明 |
| `scripts/gen_resource_manifest.sh` | 生成 Windows 分发包资源清单（路径/字节/sha256/说明） |
| `.github/workflows/build-windows.yml` | 构建后暂存视频/帧/脚本，生成清单，上传 `dist/**` |
| `README.md` | 补动画资源与降级说明 |

未改动数据层任何文件（`domain`/`application`/`infrastructure` 均未改）。本阶段界面未发现需要数据层新增字段。

## 5. 成功标准与验证证据

1. **构建通过**：`cargo build --release --workspace`，EXIT=0，0 warning。
   原始输出：`evidence/build-release.log`。
2. **资源自检**：`SANXIAOYAO_VERIFY=1` 下三只均“静态立绘=OK，动画帧 20/20”，结论 PASS。
   原始输出：`evidence/verify-assets.log`。
3. **运行时加载日志**：启动后 `[assets] dujiao/baibu/yaguai: 静态立绘 已加载，动画帧 20/20`。
   `evidence/assets-load.log`。
4. **真实播放截图**（Xvfb :99 1280×860 无头运行构建产物，确定性演示 `send@4,switch@9:baibu,exit@14`）：
   - `/root/p2repo/evidence/01-visitor-idle.png` — 待机，透明立绘 + 徽标“动画 20 帧 · 待机”
   - `/root/p2repo/evidence/02-dujiao-anim-a.png` — 播放中 A 帧，“上场中…”
   - `/root/p2repo/evidence/03-dujiao-anim-b.png` — 播放中 B 帧（不同姿态），徽标“动画 20 帧 · 播放中”
   - `/root/p2repo/evidence/04-dujiao-anim-c.png` — 播放中 C 帧
   - `/root/p2repo/evidence/05-baibu-anim.png` — 切换到白布小妖
   - `/root/p2repo/evidence/06-dujiao-frames-strip.png` — 三帧并排横向对照条
5. **帧确有变化**：相邻截图 `compare -metric AE` 分别为 12720、12654 像素差异，
   且三帧姿态肉眼可见不同（`evidence/anim-diff.txt`）。

## 6. Windows 包资源清单

清单文件：`evidence/resource-manifest.txt`（CI 中由 `scripts/gen_resource_manifest.sh dist` 生成到 `dist/`）。
共 70 行资源记录：3 个源视频（`[bundled]`）、60 个动画帧（`[embedded]`，编译期进 exe）、脚本与 README。

## 7. 回滚命令

```bash
# 整段回滚（回到阶段 2 开始前 = main afd9456）
git checkout main            # 或 git reset --hard afd9456

# 只回滚某一段
git revert --no-edit 398e81b # 回滚动画接入
git revert --no-edit be41bd1 # 回滚探测记录（仅证据文件）

# 只回滚界面接入（保留资源）
git checkout afd9456 -- ui/src/lib.rs ui/src/frames.rs visitor/src/main.rs merchant/src/main.rs
```

## 8. 未完成 / 协调事项

- 本阶段全部六项要求均已完成。
- 数据层若后续新增字段，界面接入点在 `visitor/src/main.rs` / `merchant/src/main.rs` 的 `avatar_stage2` 调用处；本阶段未发现需要新增字段。
