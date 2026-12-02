# GitHub Actions 真实 run 汇总（全部成功）

| run | head | 分支 | 耗时 | artifact |
| --- | --- | --- | --- | --- |
| **46934879314**（HEAD `550650b`，当前分支末端） | 550650b | phase2/gui-polish | 17:52:11 → 17:55:06 UTC（约 2m55s） | SanXiaoYao-Windows, 98,413,010 B（已下载解压核对） |
| 46934595603 | f10e910 | phase2/gui-polish | 17:47:32 → 17:49:48 UTC（约 2m16s） | SanXiaoYao-Windows, 98,413,010 B（已下载解压核对） |
| 46934355835 | 1c47c01 | phase2/gui-polish | 17:43:33 → 17:45:21 UTC（约 1m48s） | SanXiaoYao-Windows, 98,413,013 B（已下载解压核对） |
| 46934120276 | 75f7371 | phase2/gui-polish | 17:39:27 → 17:41:14 UTC（约 1m50s） | SanXiaoYao-Windows, 98,413,009 B |
| 46933969620 | 2e5c868 | phase2/gui-polish | 17:36:45 → 17:38:44 UTC（约 2m） | SanXiaoYao-Windows, 98,413,010 B |
| 46933776010 | a9a068b | phase2/gui-polish | 17:33:52 → 17:35:47 UTC（约 1m55s） | SanXiaoYao-Windows, 98,413,014 B |
| 46933457720 | 8d5e1c7 | phase2/gui-polish | 17:29:03 → 17:30:39 UTC（约 1m36s） | SanXiaoYao-Windows, 98,413,013 B（已下载解压核对） |
| 46933039576 | ffac7c5 | phase2/gui-polish | 17:22:32 → 17:24:35 UTC（约 2m8s） | SanXiaoYao-Windows, 98,413,012 B（已下载解压核对） |
| 46932696245 | 638bf84 | phase2/gui-polish | 17:17:25 → 17:19:40 UTC（约 2m15s） | SanXiaoYao-Windows, 98,413,010 B（已下载解压核对） |
| 46931730882 | ba22dea | phase2/gui-polish | 17:07:42 → 17:10:56 UTC（约 3m14s） | SanXiaoYao-Windows, 98,413,008 B（已下载解压核对） |
| 46931238402 | 52f25c9 | phase2/gui-polish | 17:04:16 → 17:06:48 UTC（约 2m32s） | SanXiaoYao-Windows, 98,413,007 B |
| 46931168655 | 3b64f07 | phase2/gui-polish | 约 2m+ | SanXiaoYao-Windows |
| 46929656942 | e2de785 | phase2/gui-polish | 1m51s | SanXiaoYao-Windows, 98,413,007 B（已下载解压核对） |
| 46928349739 | eff1acc | phase2/gui-polish | 2m09s | SanXiaoYao-Windows, 98,413,012 B（已下载解压核对） |
| 46923321262 | 0b6826f | phase2/gui-polish | 2m20s | SanXiaoYao-Windows |

- 分支末端 run：https://github.com/monikalnbo/quzhou-daoyou/actions/runs/46934879314
- 这些 run 的 head 提交之间只差 evidence 文档（截图与报告），代码与资源完全相同，因此产物结构一致。
- 产物清单（exe / dll / 三只 mp4 / 60 帧 / scripts / manifest）以
  `artifact-listing-final.txt`（46929656942）、`artifact-listing-eff1acc.txt`（46928349739）、
  `artifact-listing-ba22dea.txt`（46931730882）、`artifact-listing-638bf84.txt`（46932696245）、
  `artifact-listing-ffac7c5.txt`（46933039576）和 `artifact-listing-8d5e1c7.txt`
  （run 46933457720，分支末端、本机实际下载）为准；六份清单文件与字节数逐一相同（`diff` 无输出）。
  exe/dll 的 sha256 每次重编都会变（PE 构建时间戳），所以不同 run 之间只比文件清单与字节数，不比 exe 哈希。
- 最终 run 解压目录内三只 mp4 的 sha256 与仓库源文件逐一相同：
  dujiao `581b809a…14e9`、baibu `69a39264…b873`、yaguai `24972e34…c7c1`。
