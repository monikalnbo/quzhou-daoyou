# 阶段 2 收口报告（rust gui）

## 构建路线（硬要求）

- **release 编译与 Windows 打包全部在 GitHub Actions（windows-latest）完成**。本机没有跑过任何
  `cargo build --release` / `--workspace`。
- 本机只做过一次最小 **debug** 编译（`cargo build`），用于在 Linux 无头环境把界面跑起来截图；
  截图结束已 `rm -rf target`（见 `DISK.md`）。

## 分支与提交

- 分支：`phase2/gui-polish`（从 `main` = `afd9456` 切出；`phase1/audit-and-gap-fixes` 未动）
- 提交（本分支相对 main）：
  - `be41bd1` 阶段 2-1 确认基线、探测三只小妖视频
  - `398e81b` 阶段 2-2 头像台接入三只小妖动画、UI 美化与优雅降级
  - `a7d57a1` 阶段 2-3 真实播放截图、构建输出、资源清单
  - `1c56774` 阶段 2-4 对齐数据层契约 `ee12733`
  - `9953f99` 合并 `origin/phase2/db-layer`
  - `ee7398f` 合并 `origin/phase2/db-layer-evidence`（仅文档：契约 §8 变更清单）
  - `0b6826f` 阶段 2-5 周报聚合接入按店铺拆分（契约 §8.1 ShopStat）
  - `eff1acc` 收口：四态截图、联合实测数据、Actions 产物清单留档
  - `e2de785` 收口报告；`3b64f07` 产物清单留档；`52f25c9` 报告更新为最终 run；
    `ba22dea` 报告与 run 汇总更新到最新 run；`638bf84` 收口补正（截图换正确帧 + 产物留档）；
    `ffac7c5` 最终 run 清单与报告定稿；`8d5e1c7` 起为纯 evidence 文档提交，末端 `f10e910`（当前 HEAD）

## GitHub Actions 真实 run

- **分支末端 run：`46934595603`**（HEAD `f10e910`） https://github.com/monikalnbo/quzhou-daoyou/actions/runs/46934595603
  - job `build-windows`（windows-latest）成功，17:47:32 → 17:49:48 UTC（约 2m16s）
  - artifact：`SanXiaoYao-Windows`，98,413,010 字节；清单见 `artifact-listing-f10e910.txt`，与 `artifact-listing-8d5e1c7.txt` 完全一致；**已在本机实际下载解压核对**，
    清单见 `evidence/joint-actions/artifact-listing-8d5e1c7.txt`，与前几次产物文件/字节数一致
- 前一次 run：`46933776010`（a9a068b，1m55s，98,413,014 B）；更早：`46933457720`（8d5e1c7，1m36s，98,413,013 B，已解压核对）、`46933039576`（ffac7c5，2m8s，98,413,012 B）、`46932696245`（638bf84，2m15s，98,413,010 B）、
  `46931730882`（ba22dea，3m14s，98,413,008 B）
- 已完成并核对过的 run：`46931238402`（head `52f25c9`，2m32s）、`46929656942`（head `e2de785`，1m51s）、
  `46928349739`（head `eff1acc`，2m09s）——artifact 均已实际下载解压，文件与字节数逐一相同；
  `46931168655`（3b64f07）、`46923321262`（head `0b6826f`，2m20s）同样成功、结构相同。
  完整列表见 `evidence/joint-actions/RUNS.md`。
- 这几次 head 之间只差 evidence 文档，代码与资源未变，所以产物等价；真实解压清单见
  `evidence/joint-actions/artifact-listing-final.txt`（46929656942）、`artifact-listing-ba22dea.txt`（46931730882）、
  `artifact-listing-638bf84.txt`（46932696245）、`artifact-listing-ffac7c5.txt`（46933039576）与
  `artifact-listing-8d5e1c7.txt`（46933457720），五份清单 `diff` 均无差异。末端包内三只 mp4 的 sha256 与仓库源文件逐一相同。
  （exe/dll 每次重编因 PE 构建时间戳不同而哈希不同，因此按文件清单与字节数比对，不按 exe 哈希比对。）

产物解压后同一个目录，**三个 exe + dll 齐备**：

| 文件 | 字节 |
| --- | --- |
| sanguai-server.exe | 30,114,816 |
| sanguai-visitor.exe | 29,956,608 |
| sanguai-merchant.exe | 29,970,432 |
| sanguai_domain.dll | 2,006,528 |
| sanguai_application.dll | 110,080 |
| sanguai_infrastructure.dll | 9,264,640 |
| std-3b7b0a042028dca8.dll | 786,432 |
| resource-manifest.txt | 11,470 |

**三只 mp4 确实在 Windows 包里**（`assets/videos/`）：

- dujiao.mp4 4,868,564
- baibu.mp4 6,139,020
- yaguai.mp4 4,593,700

另有 `assets/frames-{dujiao,baibu,yaguai}/f01..f20.png`（各 20 帧）与 `scripts/`。完整清单见
`evidence/joint-actions/artifact-listing-f10e910.txt`（分支末端 run 实际下载，与 8d5e1c7 那次完全一致）。

## 头像台 + 四态截图（本机最小 debug 运行）

| 状态 | 截图 |
| --- | --- |
| 空闲 | `/root/p2repo/evidence/phase2-gui/01-idle.png` |
| 回复中（20 帧动画在播） | `/root/p2repo/evidence/phase2-gui/02-replying.png` |
| 切换后（白布小妖） | `/root/p2repo/evidence/phase2-gui/03-after-switch.png` |
| 素材缺失降级 | `/root/p2repo/evidence/phase2-gui/04-missing-assets.png` |

- 空闲：右上角「动画 20 帧 · 待机」，状态行「导览讲解 · 在线」。
- 回复中：右上角「动画 20 帧 · 播放中」（金色），字幕「上场中…」，回复气泡带「本地知识库」来源标签。
- 切换后：点击白布小妖卡片后立即可见，名字/角色/会话尾号一起换，「贴心答疑 · 在线」。
- 降级：`SANXIAOYAO_HIDE_ASSETS=1` 时头像框显示名字首字圆盘，角标「静态立绘」，不崩、不空白。

说明：01/02 已按同一轮真实 debug 运行的原始帧重新挑选留档（`01b-reply-done`、`01-replying`），
保证「空闲」图角标确为「动画 20 帧 · 待机」、「回复中」图角标为「播放中」且同时可见思考点与来源标签；
03/04 为切换后与降级态。四张均为 1280×860 实拍，无手工修图。

## 数据层实测（本机 debug 后端真实跑通）

原始 JSON 在 `evidence/joint-e2e/`：

- 起始：`logs:0 sessions:0 devices:0`（`01-storage-before.json`），今日统计 `total:0`
- 游客发问两条 → `session_id` 复用同一段会话（`sess-…-0001`，turn 2）
- 店铺侧提问一条 → 新会话 `sess-…-0004`（shop `techang`）
- 之后：`logs:3 sessions:2 devices:1`（`17-storage-after.json`）
- 今日统计（全局）：`total:3`，dujiao 2 / baibu 1 / yaguai 0
- 按店铺：`techang` 今日 `shop_total:1`，dujiao 0 / baibu 1 / yaguai 0
- 周报聚合（7 天）：`total:3 sessions:2 devices:1`，`shops` 含 `null`（游客未绑定）2 条与 `techang` 1 条
- 时间窗：2020 年窗口返回空聚合（`11-agg-window-2020-empty.json`）
- 主题：`ticket` / `shopping` / `hours` 三类日志均可按主题检索（`12..14`）
- 商户端截图：`g8-merchant-stats1.png`、`g8-merchant-weekly.png`

## 三端启动 / 零配置 / 401

- 后端 `sanguai-server --headless` 起在 `0.0.0.0:8642`，游客端与商户端默认配置可直接连上。
- 无口令访问：`HTTP/1.1 401 Unauthorized`，body `invalid X-App-Token`
- 带口令：`HTTP/1.1 200 OK`

## 盘量

见 `DISK.md`：编译前 18G 可用 → 编译后 15G → 删 target 后 18G。

## 回滚

```bash
git checkout phase2/gui-polish
git reset --hard ee7398f     # 回到合并数据层文档之后、UI 改动之前
# 或只回退最后两个功能提交（保留报告/截图留档）：
git revert --no-edit eff1acc 0b6826f
```

本分支最终 HEAD 为 `f10e910`（分支上最后若干提交只改 evidence 文档），相对 `main`（`afd9456`）共 19 个提交；数据层合并点
`ee7398f`（= `origin/phase2/db-layer-evidence` 的 `ab0727f`）及其之后均为 GUI/报告提交。
