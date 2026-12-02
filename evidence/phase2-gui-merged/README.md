# 阶段 2 · 头像台四张截图（合并后代码实拍）

代码：`phase2/gui-polish` @ `33abecd`（已含数据层 `ee7398f`，合并后 HEAD）
构建：本机独立目录 `/root/p2repo2`，`cargo build --workspace`（debug，单进程），
产物在 `/root/p2repo2/bin`；**未在本机做任何 release 构建**，target 已删除。
环境：Xvfb `:98` 1280x860x24（本任务独占），无窗口管理器。

| 文件 | 运行命令（演示脚本） | 截取时刻 | 角标文字 | 状态行 |
| --- | --- | --- | --- | --- |
| 01-idle.png | `SANXIAOYAO_DEMO="exit@30"`（全新本地库） | 窗口出现后 11s | `动画 20 帧 · 待机` | `导览讲解 · 在线` |
| 02-replying.png | `SANXIAOYAO_DEMO="send@2,exit@40" SANXIAOYAO_DEMO_BUSY=20`（全新本地库） | 15s（回复已到，busy 保持） | `动画 20 帧 · 播放中` | `上场中…` |
| 03-after-switch.png | `SANXIAOYAO_DEMO="send@2,switch@7:baibu,exit@40" SANXIAOYAO_DEMO_BUSY=3`（全新本地库） | 16s（切换后 9s） | `动画 20 帧 · 播放中` | `上场中…`（白布小妖，卡片高亮已切到白布） |
| 04-missing-assets.png | `SANXIAOYAO_HIDE_ASSETS=1 SANXIAOYAO_DEMO="exit@30"` | 11s | `静态立绘` | `导览讲解 · 在线`（占位圆盘 + 名字首字“独”） |

## 每张对应的运行日志（同目录）

- `visitor-01-idle.log` → `[assets] dujiao: 静态立绘 已加载，动画帧 20/20`（三只都 20/20）
- `visitor-02-replying.log` → 同上
- `visitor-03-after-switch.log` → 同上
- `visitor-04-missing-assets.log` → `[assets] 模拟资源缺失（SANXIAOYAO_HIDE_ASSETS=1）：全部走占位降级`

## 截图方法与已知环境限制（据实说明）

本机 `:98` 无窗口管理器，Xvfb 的 GLX 呈现要等窗口出现后约 7 秒才把帧真正呈现给 X；
早于此时抓屏只会得到 1 色空图。四张图均在“窗口出现后 ≥9 秒”再抓，且抓屏前做一次
无声的指针移动（不点击）推动 egui 呈现最新帧；指针停在聊天面板空白处（约 700,640），
避免像 02/03 旧版那样因悬停建议按钮而出现“按下态”高亮。然后 `import -window root`
整屏抓取、按 `xwininfo` 的窗口几何裁切成 1180x800。窗口绝对位置为 +0+0。
02、03 两张于 2026-12-02 18:52–18:54 UTC 重拍（此前的版本悬停残留已作废）。

未使用旧的 `evidence/phase2-gui/*.png` 或 `evidence/01..11*.png`，四张均为本次合并后代码新拍。
