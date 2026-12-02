# GitHub Actions 真实 run 汇总（全部成功）

| run | head | 分支 | 耗时 | artifact |
| --- | --- | --- | --- | --- |
| **46931238402**（最新，HEAD `52f25c9`） | 52f25c9 | phase2/gui-polish | 17:04:16 → 17:06:48 UTC（约 2m32s） | SanXiaoYao-Windows, 98,413,007 B |
| 46931168655 | 3b64f07 | phase2/gui-polish | 约 2m+ | SanXiaoYao-Windows |
| 46929656942 | e2de785 | phase2/gui-polish | 1m51s | SanXiaoYao-Windows, 98,413,007 B（已下载解压核对） |
| 46928349739 | eff1acc | phase2/gui-polish | 2m09s | SanXiaoYao-Windows, 98,413,012 B（已下载解压核对） |
| 46923321262 | 0b6826f | phase2/gui-polish | 2m20s | SanXiaoYao-Windows |

- 最新 run：https://github.com/monikalnbo/quzhou-daoyou/actions/runs/46931238402
- 这五次 run 的 head 提交之间只差 evidence 文档，代码与资源完全相同，因此产物结构一致。
- 产物清单（exe / dll / 三只 mp4 / 60 帧 / scripts / manifest）以
  `artifact-listing-final.txt`（run 46929656942 解压结果）与 `artifact-listing-eff1acc.txt`
  （run 46928349739 解压结果）为准；两者文件与字节数逐一相同。
