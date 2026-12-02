# 磁盘记录（本机，仅用于最小 debug 编译截图）

构建路线说明：**release 全量编译与 Windows 打包全部由 GitHub Actions 完成**，本机只做了一次
最小 debug 编译（`cargo build`，无 `--release`），用于在 Linux 无头环境跑界面截图。编译进程同时
只有一个；截图结束立即删除 target。

| 时间点 | `df -h /` |
| --- | --- |
| debug 编译前 | `18G` 可用 / 40G（61% used） |
| debug 编译后（target 2.4G 存在） | `15G` 可用（64% used） |
| `rm -rf target` 之后 | `18G` 可用（58% used，23G used） |

全程可用空间均高于硬约束下限 5G。删除 target 后 `ls /root/p2repo | grep target` 为空。
