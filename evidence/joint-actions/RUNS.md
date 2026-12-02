# GitHub Actions 真实 run 汇总（全部成功）

| run | head | 分支 | 耗时 | artifact |
| --- | --- | --- | --- | --- |
| **46931730882**（最新，HEAD `ba22dea`） | ba22dea | phase2/gui-polish | 17:07:42 → 17:10:56 UTC（约 3m14s） | SanXiaoYao-Windows, 98,413,008 B（已下载解压核对） |
| 46931238402 | 52f25c9 | phase2/gui-polish | 17:04:16 → 17:06:48 UTC（约 2m32s） | SanXiaoYao-Windows, 98,413,007 B |
| 46931168655 | 3b64f07 | phase2/gui-polish | 约 2m+ | SanXiaoYao-Windows |
| 46929656942 | e2de785 | phase2/gui-polish | 1m51s | SanXiaoYao-Windows, 98,413,007 B（已下载解压核对） |
| 46928349739 | eff1acc | phase2/gui-polish | 2m09s | SanXiaoYao-Windows, 98,413,012 B（已下载解压核对） |
| 46923321262 | 0b6826f | phase2/gui-polish | 2m20s | SanXiaoYao-Windows |

- 最新 run：https://github.com/monikalnbo/quzhou-daoyou/actions/runs/46931730882
- 这几次 run 的 head 提交之间只差 evidence 文档，代码与资源完全相同，因此产物结构一致。
- 产物清单（exe / dll / 三只 mp4 / 60 帧 / scripts / manifest）以
  `artifact-listing-final.txt`（run 46929656942 解压结果）、`artifact-listing-eff1acc.txt`
  （run 46928349739 解压结果）和 `artifact-listing-ba22dea.txt`（最新 run 46931730882 解压结果，本机实际下载）为准；
  三者文件与字节数逐一相同（`diff` 无输出）。
- 最新 run 解压目录内三只 mp4 的 sha256 与仓库源文件逐一相同：
  dujiao `581b809a…14e9`、baibu `69a39264…b873`、yaguai `24972e34…c7c1`。
