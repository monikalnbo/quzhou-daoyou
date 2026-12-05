# 三小妖上岗 · C 档验收清单

> 这份清单是给**明天亲手验收**用的。每一行四列：
> **条目 / 状态 / 证据 / 怎么自己验**。
>
> - 状态只有三种：**做到**、**部分**、**没做到**。
> - 「部分」「没做到」都在最后一列和文末「没做到的地方」写明卡在哪，不做模糊表述。
> - 所有「能编 / 测试通过」的结论都来自 GitHub Actions（windows-latest），
>   文中的 `run` 编号可以直接在仓库 Actions 页面搜到。
>   本机从头到尾**没有跑过一次 `cargo build` / `cargo test`**。
>
> 本次验收对应提交：见文末「运行记录」。

---

## 一、第 1~15 项：埋点地基 + 接口契约

| 条目 | 状态 | 证据 | 怎么自己验 |
| --- | --- | --- | --- |
| 1. 事件字典只有一处定义，19 个事件一个不少 | 做到 | `infrastructure/src/telemetry/event.rs:27`（`enum EventId`）、`:53`（`ALL: [EventId; 19]`）；每行统一 7 个字段 `event/ts/session_id/user_pseudo_id/app_version/platform/props`（`:361 TelemetryEvent`），`:393 is_complete()` 必填自检；`docs/telemetry.md` 第 3 节同源 | 打开 `docs/telemetry.md` 第 3 节，数一遍是不是 19 行；再搜 `enum EventId`，只此一处；随便看一条 `events-YYYYMMDD.jsonl`，7 个字段齐全 |
| 2. 事件按天 / 按 5MB 滚动写文件 | 做到 | `telemetry/sink.rs:23 MAX_FILE_BYTES=5MB`、`:25 KEEP_FILES=30`；单测 `size_cap_rolls_to_next_shard`、`daily_rollover_uses_ts_date` | 看 Actions 的 `Unit tests (telemetry)` 步骤是否通过（见运行记录） |
| 3. 写事件不卡界面：有界队列满就丢并计数 | 做到 | `sink.rs:27 DEFAULT_CAPACITY=1024`；单测 `queue_full_drops_and_counts` | 同上步骤；这个用例灌 201 条进容量 1 的队列，断言丢 200 条 |
| 4. 写文件失败只降级，不崩、不影响聊天 | 做到 | `sink.rs` `writer_loop()` 写失败只 `write_fails += 1`；单测 `write_failure_degrades_without_panic` | 同上步骤 |
| 5. 事件日志可以导出成文件 | 做到 | `telemetry/sink.rs:361 export_copy()`；设置抽屉「隐私与日志」→「事件日志 · 导出」 | 双击 `visitor\sanguai-visitor.exe`，右下角设置 → 「事件日志」那一行点「导出」，出现「已导出到 …」 |
| 6. 数据上报**默认关闭**，可以手动开 | 做到 | `prefs.rs:55 telemetry_enabled: false`；`uploader.rs:42 UploadConfig::disabled()`；CI「Runtime telemetry check」断言默认关闭时不生成 `pending-events.jsonl` | 解压包后随便聊聊，看 `visitor\logs` 旁边的数据目录里没有 `pending-events.jsonl` 即可（默认不发） |
| 7. 接口契约只有一份文档 | 做到 | `docs/api-contract.md` 是唯一一份；工作流只把它和 `docs/telemetry.md` 拷进 `dist/docs/` | 解压包 `docs\` 里只有这两份 |
| 8. 所有接口统一外壳 `{code,message,data,request_id}` | 做到 | `api_contract.rs:109 struct Envelope`；中间件 `http_server.rs:76` | 浏览器开 `http://127.0.0.1:8642/api/ping`，返回体四个字段齐全 |
| 9. 错误码集中在 `code::` 常量里，不散落字面量 | 做到 | `api_contract.rs:25 pub mod code` | 上面那次 `ping` 返回 `"code":0`；乱打一个不存在路径看是不是 `40401` |
| 10. 每次请求都有 `request_id`（响应头 + 响应体一致） | 做到 | `api_contract.rs:145 new_request_id()`；`http_server.rs` 中间件写 `X-Request-Id` | 浏览器 F12 → Network 看 `/api/ping` 的响应头 `X-Request-Id` 与响应体里的 `request_id` 一模一样 |
| 11. 端口只有一个来源（8642）；被占用时给可读中文错误、不 panic | 做到 | `infrastructure/src/lib.rs:42 pub const SERVER_PORT: u16 = 8642`；`http_server.rs:1144 resolve_port()`（唯一读取点，可用 `SANGUAI_PORT` 覆盖）；绑定失败走 `:1165 bind_error_text()` 返回「端口已被占用…请设 SANGUAI_PORT」；后台窗口不只在日志里写，概览页也会标红显示原因（`server/src/main.rs:82`、`:309`）；用例 `busy_port_error_is_readable_not_panicking` | 先开一个后台占住 8642，再双击第二个 `server\sanguai-server.exe`：概览页红字写「端口已被占用」并提示换端口，不会闪退；`--headless` 模式则打印同一句后退出 |
| 12. `/healthz` 只对本机开放，且不吐版本号 | 做到 | `http_server.rs:111`（`:114 ConnectInfo` 判回环） | 本机开 `http://127.0.0.1:8642/healthz` 返回 `{"data":{"ok":true}}`；用手机通过局域网访问同一个地址应拿不到 200 |
| 13. 新路径 `/v1` 与旧 `/api` 同时可用 | 做到 | `http_server.rs:999 business_routes()`（同时挂 `/v1` 与 `/api`） | `http://127.0.0.1:8642/v1/ping` 和 `http://127.0.0.1:8642/api/ping` 都返回同样的东西 |
| 14. 编译、测试、打包全在 Actions 上真跑，四个一级文件夹各自独立 | 做到 | `.github/workflows/build-windows.yml`：`Build release` → `Stage distribution files (four folders)` → 8 个测试/自检步骤 → `Upload exes + dlls`；每步都用 pwsh 断言「真有输出 / 用例数够」，0 用例也算失败 | 打开 Actions → 最新一次绿色运行，逐步骤看是不是全是绿勾 |
| 15. artifact 解压后贴真实目录树 | 做到 | 本次运行 `Upload exes + dlls` 步骤 + 下方「三、artifacts 真实目录树」 | 自己下一次 `SanXiaoYao-Windows-A-内嵌输入法` / `-B-仅系统输入法` artifact 解压，对照第三节 |

---

## 二、第 16~30 项：客服端 + 计费（mock 支付）

| 条目 | 状态 | 证据 | 怎么自己验 |
| --- | --- | --- | --- |
| 16. 客服账号体系：密码存哈希、不进日志；与商家权限隔离 | 做到 | `infrastructure/src/support.rs`（PBKDF2 现算哈希比较）、`:266 TOKEN_TTL_MS`（12h）；`http_server.rs:640 support_auth`；`support/src/main.rs:387` 界面上写明隔离 | 起后台 → 开客服端 → 用 `kefu` / `sanxiao123` 登录；再看 `support\logs` 里的日志，密码不会出现 |
| 17. `GET /v1/support/pending` 按等待时长倒序 | 部分 | 形状断言在 `tests/support_billing.rs:570 pending_list_shape_is_stable`；**精确排序**只在 `support.rs` 单测里，CI 集成没硬断言（Windows 计时抖动） | 客服端登录后看「待接待」列表；但「先来的一定在前」这一条 CI 没有硬证据 |
| 18. 转人工状态机 + 非法迁移返回确定错误码 | 做到 | `api_contract::code::{HANDOFF_ILLEGAL_STATE 40902, HANDOFF_ALREADY_CLAIMED 40903}`；用例 `illegal_state_transitions_are_rejected_with_codes` | 看 `Integration tests (support + billing)` 步骤通过即可 |
| 19. 客服回复能推回游客端 | 做到 | `/v1/support/{session_id}/reply` → 游客端 `/v1/visitor/messages`；用例 `full_chain_visitor_handoff_support_reply_visitor_receives` | 按第四节演示：游客说「转人工」，客服端接单后回一句，游客端 2 秒内出现「人工客服」气泡 |
| 20. 一个会话只能一个客服接单；客服离线/超时自动回到待接待 | 做到 | `support.rs:23 CLAIM_TIMEOUT_MS=5min`、`:715 reap_offline()`；用例 `claim_is_mutually_exclusive_across_two_agents`、单测 `offline_support_is_requeued_not_stuck` | 开两个客服端接同一个会话，第二个点「接单」会失败并给提示 |
| 21. 第四个一级文件夹 `support\`：登录 / 待接待 / 对话 / 状态 | 做到 | `support/src/main.rs:373 view_login`、`:454 view_desk`、`:467 待接待`、`:541 接单`、`:612 view_conversation`、`:708 先接单才能回复` | 解压后应该看到四个文件夹 `visitor\ merchant\ server\ support\`（不是三个） |
| 22. 套餐 free(20 次) / pro(2000 次, 99 元)；额度在服务端算；用尽给确定错误码 | 做到 | `support.rs:781 default_plans()`、`:920 consume_one()`；`code::QUOTA_EXHAUSTED 40201`；用例 `quota_exhausted_returns_central_code` | 游客端连续聊到额度用完，会看到「今天的免费次数用完了，明天再来吧。」 |
| 23. 订单状态 pending→paid→refunded/cancelled 写进契约 | 做到 | `docs/api-contract.md` §3.6「订单状态机」 | 打开 `docs/api-contract.md` 搜「订单状态机」 |
| 24. `mock-pay` 幂等（连点只入账一次）+ `mock-fail` | 做到 | `support.rs:991 mock_pay()` 返回 `(OrderView, bool)`；用例 `mock_pay_is_idempotent_credits_once` | 看 `Integration tests (support + billing)` 步骤通过 |
| 25. 额度入账与回调原子，重复回调安全 | 做到 | `mock_pay` 在 `Mutex` 内先读订单状态再改；第二次调用走「已支付」分支 | 同 24 |
| 26. 计费埋点 5 个事件（下单 / 支付 / 失败 / 额度用尽 / 换套餐），金额用整数分 | 做到 | `telemetry/event.rs:27/:53`；金额字段 `i64` 分 | 见 `docs/telemetry.md` 第 3 节 |
| 27. 契约文档与实现同步，不许第二份 | 做到 | `docs/api-contract.md` §3.5 客服、§3.6 计费；`dist/docs/` 只放这一份 | 解压包 `docs\` 里只有 `api-contract.md` 和 `telemetry.md` |
| 28. 六条关键路径有真集成测试（真起 HTTP 服务、真发请求） | 做到 | `infrastructure/tests/support_billing.rs` 11 个用例 + `api_contract.rs` 6 个用例，全部 `--features http-server` 真起 axum | Actions 的 `Integration tests` 两个步骤 |
| 29. 四个文件夹各有 exe + dll + 怎么运行.txt，并且自检 | 做到 | 工作流 `Per-folder run instructions + self-check`：断言 exe / 三个业务 dll / `std-*.dll` / `怎么运行.txt` 都在，且 txt 里写了 logs 与 LOCALAPPDATA | 解压后每个文件夹里都有 `怎么运行.txt`，双击 `sanguai-*.exe` 能开 |
| 30. 安全底线：密码 / token / 手机号不进日志和错误信息；mock 支付标明仅演示 | 做到 | `applog::mask()`；`docs/api-contract.md` §6「上线前必须处理的演示项」；CI 断言日志里有打码 token 且**没有**原文 | 随便起一个端，打开它的 `logs\*.log`，token 只显示成 `sa******mo` 这种；`docs/api-contract.md` 第 6 节写着 mock-pay 仅演示 |

### 客服 / 计费集成测试清单（11 个，少于 11 个 CI 直接判失败）

`support_login_requires_valid_credentials_and_token` ·
`claim_is_mutually_exclusive_across_two_agents` ·
`illegal_state_transitions_are_rejected_with_codes` ·
`mock_pay_is_idempotent_credits_once` ·
`quota_exhausted_returns_central_code` ·
`full_chain_visitor_handoff_support_reply_visitor_receives` ·
`plans_and_quota_are_admin_only` ·
`mock_fail_and_cancel_follow_order_state_machine` ·
`visitor_token_cannot_reach_admin_endpoints` ·
`visitor_surface_equals_whitelist` ·
`pending_list_shape_is_stable`

---

## 三、游客端最小化

| 条目 | 状态 | 证据 | 怎么自己验 |
| --- | --- | --- | --- |
| 只保留头像台 / 聊天区 / 输入框 / 必要的状态与额度提示 | 做到 | `visitor/src/main.rs`：历史栏 `SidePanel("visitor-history")`、头像台 `kit::avatar_header`（`visitor-top` 面板内）、聊天区 `CentralPanel` → `kit::chat_history`、输入框 `TopBottomPanel("visitor-compose")` → `kit::chat_compose`；状态/额度在页眉右侧 | 双击 `visitor\sanguai-visitor.exe`，界面上从上到下就是：历史按钮、名字与状态、头像台、聊天气泡、输入框 |
| 不出现套餐 / 价格 / 充值 / 会员 | 做到 | 源码里 `充值 / 会员 / 价格 / 专业版` 命中 0 处；`套餐` 只在 `:1781` 一句注释里出现（UI 不渲染） | 自己看界面：没有任何价格、套餐、购买入口 |
| 不出现客服工作台 / 工单 | 做到 | 源码 `工单 / support/pending` 命中 0 处 | 界面上没有「工单」「待接待」这些词 |
| 不出现商家管理项 | 做到 | 游客端只有 `VisitorClient` 那 5 个接口（`http_client.rs:318`） | 游客端界面上没有店铺、商品、报表 |
| 不出现健康检查 / 接口调试 | 做到 | `healthz` 在游客端源码命中 0 处；`/healthz` 也不在白名单里；抽屉里**没有**任何「测试连接」控件（连接表单已整段删除，不是门控） | 界面上没有「检查后台」「测试连接」之类按钮，任何环境变量都变不出来 |
| 游客端只有上报开关 + 隐私说明 + 版本信息 | 做到 | `visitor/src/main.rs` `fn drawer` 的「隐私与日志」组：`上传使用数据` 开关、隐私说明一句、`事件日志 · 导出`、`版本 v… · 游客端` | 双击打开 → 右下角设置 → 「隐私与日志」里就这四项 |
| 不出现开发者区块（不是灰掉/折叠/门控，而是不渲染） | 做到 | 连接表单（原 `if self.dev_mode` 段）已从源码**整体删除**；`dev_mode` 字段与 `SANXIAOYAO_DEV` 读取一并删除（`grep dev_mode` 命中 0；`SANXIAOYAO_DEV` 只剩模块注释 `:275` 里一句「不渲染…之类的开关」，无任何读取或 UI） | 用 `set SANXIAOYAO_DEV=1` 再启动，抽屉里也不会出现「后台连接」或日志目录 |
| 不出现端口号 / 接口地址 / request_id / 日志路径 | 做到 | 抽屉里不再渲染 `telemetry::sink::default_dir()` 路径；`token` 表单已删除；源码 `8642 / request_id / http://` 仅出现在网络层（`conn()` 等），不出现在任何 UI 文案 | 界面上（含错误提示）搜不到 `8642`、`http://` 或 `%APPDATA%` |
| 游客端接口收窄到 5 条白名单，且真访问不到管理接口 | 做到 | `http_client.rs:318 ALLOWED_PATHS`（5 条）；`:334 assert_whitelisted`；用例 `visitor_token_cannot_reach_admin_endpoints`（10 个管理端点全 401+40103）、`visitor_surface_equals_whitelist` | 看 `Integration tests (support + billing)` 里这两条通过 |
| `/v1/quota` 对游客只回 `remaining`，不泄露已用次数与套餐 | 做到 | `api_contract.rs:564 VisitorQuotaView`（唯一字段 `remaining`）；`http_server.rs:875 quota_get` 按 token 分叉 | 浏览器带 `X-App-Token: sanguai-demo` 开 `/v1/quota`，`data` 里只有 `remaining` |
| 额度用尽不绕过计费 | 做到 | `visitor/src/main.rs:806` 只提示一句人话，不再切离线知识库 | 把额度聊完，看到提示后继续发还是同样的提示，不会「绕过」得到回答 |

游客端没有开发者模式：源码里没有 `dev_mode` 字段，也不读 `SANXIAOYAO_DEV`。
设置抽屉固定只有「小妖 / 找小妖问问 / 通用 / 隐私与日志」四组，连接表单与日志目录
路径都不渲染。日志需要人工排查时，直接看 `%APPDATA%\SanXiaoYao\logs\`。

### 游客端现在到底画了哪些区块（逐个，对应 `visitor/src/main.rs`）

（行号为提交 `3453cc8` 的当前源码；本轮只加了一行模块注释，此后全局 +1 行。）

| # | 区块 | 位置 | 说明 |
| --- | --- | --- | --- |
| 1 | 左侧对话历史栏 `SidePanel::left("visitor-history")` | `:1706`，列表 `kit::history_panel` `:1732` | 宽窗口常驻，`‹` 折叠；窄窗口走 `Area("history-drawer")` `:1903`（列表 `:1933`）的浮层 |
| 2 | 顶栏 `TopBottomPanel::top("visitor-top")` | `:1745` | 页眉「三小妖上岗」`:1772` + `☰ 历史`、状态「暂时连不上 / 离线模式」、剩余次数「今天还能问 N 次」`:1787`、「游客端 · 导览」`:1792` |
| 3 | 头像台 `kit::avatar_header` | `:1798` | 圆头像 + 名字 + 状态，已验收体验，未改 |
| 4 | 底部输入区 `TopBottomPanel::bottom("visitor-compose")` | `:1808` → `kit::chat_compose` `:1828` | 输入框 / 发送 / 讲个故事 / 打卡线 |
| 5 | 消息流 `CentralPanel` | `:1857` → `kit::chat_history` `:1869`，空态 `kit::empty_state` `:1867` | 气泡 + 「人工客服」标签 |
| 6 | 右下角设置按钮 `kit::settings_fab` | `:1992` | 打开抽屉 |
| 7 | 首次引导层 `fn guide` | `:2053` | 只在首次打开出现一次，三只小妖三张卡 |
| 8 | 设置抽屉 `fn drawer` | `:1350` | 见下 8.1~8.4 |

抽屉四组（`fn drawer`）：

| 组 | 行号 | 内容 |
| --- | --- | --- |
| ① 小妖 | `:1382` | 选小妖（一行一只，点头像/整行切换） |
| ② 找小妖问问 | `:1450` | 3 条快捷问 + 自由输入 + 发送 / 讲个故事 / 打卡线 |
| ③ 通用 | `:1552` | 音量 `:1552`、动画 `:1570` |
| ④ 隐私与日志 | `:1588` | 上传使用数据开关 `:1590`（默认关）、隐私说明 `:1602`、事件日志导出 `:1610`、版本信息 `:1631` |
| 底部 | `:1643` | 清空当前对话 / 清空全部历史 |

**不存在**（源码里连渲染代码都没有，不是灰掉或门控）：后台连接表单（地址 / token）、
事件日志目录路径、健康检查 / 测试连接、套餐 / 计费 / 额度明细 / 账单、工单 / 待接待队列、
商家会话列表、开发者调试区块、`request_id` / 端口号等运维信息。

---

## 四、artifacts 真实目录树

来自 run **47154847704**（提交 `b6d48d2`，游客端区块收窄后的定稿，结论 **success**，
24 个步骤全绿，含上传 artifact）的 A 版 `SanXiaoYao-Windows-A-内嵌输入法` artifact（B 版同结构、无 rime.dll），解压后逐项
`find`/`ls` 的**真实结果**（本地证据文件：`evidence/artifact-tree-47154847704.txt`、
`evidence/run-47154847704-full.log`；更早的全绿运行见
`evidence/artifact-tree-47151770782.txt`、`evidence/artifact-tree-47147918844.txt`）。

```
SanXiaoYao-Windows-A-内嵌输入法/
├── visitor/     sanguai-visitor.exe   30342144 B
│                sanguai_domain.dll     2006528 B
│                sanguai_application.dll  111104 B
│                sanguai_infrastructure.dll 13277184 B
│                std-1f187c4060916d30.dll  863744 B
│                怎么运行.txt             1614 B
├── merchant/    sanguai-merchant.exe + 同四件 dll + 怎么运行.txt
├── server/      sanguai-server.exe   + 同四件 dll + 怎么运行.txt
├── support/     sanguai-support.exe  + 同四件 dll + 怎么运行.txt
├── docs/        api-contract.md、telemetry.md
├── assets/      videos/、frames-dujiao/、frames-baibu/、frames-yaguai/
├── scripts/     extract_frames.sh、gen_resource_manifest.sh
├── README.md、README-WINDOWS-快速开始.md、resource-manifest.txt
```

- 四个 exe 的 PE `subsystem=2`（GUI，双击不弹黑窗），PE machine=`0x8664`（x86-64）。
- 每个子文件夹里各自带 **3 个业务 dll + 1 个 `std-<hash>.dll`**，且 exe 导入表点名的
  那份 std dll 名字对得上（工作流 `Stage distribution files` 硬校验）。
- 共 **94 个文件**、解压后约 **188 MB**（run 47154847704 实测）。
- **分发包已无 CI 运行残留**：这份包里 `visitor/` 下**没有** `logs/`、`*.log`、
  `sanguai_*_db`（本地 `find` 命中 0 条）。早期 run 47147918844 的包曾混进
  自检产生的 `sanguai_visitor_db/`，提交 `02d9ca7` 新增 `Strip CI run state from dist`
  步骤显式删除并列入自检黑名单；run 47154847704 第 18 步输出
  `dist/visitor/sanguai_visitor_db` → `==== dist 已清理：无 logs / *.log / sanguai_*_db ====`，
  整次运行 `completed success`。**明天演示请下载 47154847704 这一包。**

---

## 五、明天怎么演示（从头到尾，照抄）

### 1. 下载安装包

1. 浏览器打开 `https://github.com/monikalnbo/quzhou-daoyou/actions`。
2. 点最新一次带绿色对勾的 `Build Windows`（**run 47154847704**，提交 `b6d48d2`，`completed success`）。
3. 页面拉到最下面 **Artifacts** → 点 **SanXiaoYao-Windows-A-内嵌输入法**（或 B 版）下载。
4. 解压到全英文无空格路径，例如 `D:\sanxiaoyao`（必须整个压缩包解压，不要只拖 exe）。

解压后应有**四个**子文件夹（注意是四个，不是三个）：

```
SanXiaoYao-Windows-A-内嵌输入法\
├── visitor\     游客端  → sanguai-visitor.exe
├── merchant\    商家端  → sanguai-merchant.exe
├── server\      后台    → sanguai-server.exe   ← 先开这个
└── support\     客服端  → sanguai-support.exe
```

每个文件夹里都要有：`sanguai-*.exe`、`sanguai_domain.dll`、`sanguai_application.dll`、
`sanguai_infrastructure.dll`、`std-<一串字母数字>.dll`、`怎么运行.txt`。

### 2. 启动顺序（后台 → 商家 / 客服 / 游客）

1. **先**进 `server\`，双击 `sanguai-server.exe`。
   - 会开一个「三小妖上岗 · 后台」窗口，同时在 **8642** 端口开 HTTP 服务。
   - 这个窗口**不要关**，关了后台就停了。
2. 打开 `http://127.0.0.1:8642/api/ping`，看到 `{"code":0,...}` 就说明后台活着。
3. 进 `visitor\`，双击 `sanguai-visitor.exe`（游客端）。
4. 进 `merchant\`，双击 `sanguai-merchant.exe`（商家端；首次会要求绑定店铺）。
5. 进 `support\`，双击 `sanguai-support.exe`（客服端）。

三个客户端默认都连 `http://127.0.0.1:8642`，默认后台口令 `sanguai-demo`
（后台总览窗口里也显示同一个值）。本机演示不需要配置任何东西。

### 3. 走一遍主流程（大约 2 分钟）

1. 游客端输入框里打一句普通问题（例如「衢州有什么好吃的」），回车 → 小妖回一段回答。
2. 再打一句带「**人工**」的话（例如「我要找人工」），回车 → 游客端会提示已进入人工队列。
3. 切到客服端，用账号 **`kefu`** / 密码 **`sanxiao123`** 登录。
4. 左侧「待接待」里能看到刚才那个会话，点「**接单**」。
5. 在该会话下方的回复框里打「您好，我是人工客服」，点发送。
6. 切回游客端，2 秒内会出现一个标着「**人工客服**」的气泡。

### 4. 看埋点（可选，给技术同学看）

直接双击 `visitor\sanguai-visitor.exe` → 右下角设置 → 「隐私与日志」→ 「事件日志」点「导出」，
会复制一份事件文件并显示导出路径。默认上报是**关闭**的，不会往外发任何数据。
设置抽屉里不显示日志目录，也没有任何开发者开关。

### 5. 常见问题

- **端口被占用**：`netstat -ano | findstr :8642` 找到 PID，`taskkill /PID <PID> /F`。
- **缺 dll**：说明只拷了 exe，把整个子文件夹一起拷。
- **连不上**：先确认后台窗口还开着，再确认防火墙放行了 8642（本机 127.0.0.1 不需要）。

---

## 六、没做到 / 仍然受限的地方（直说）

1. **计费和客服会话都是内存态**：后台进程一重启，订单、套餐和累计额度全部清零，
   没有落库。这是按 C 档「先跑通」的范围做的，`docs/api-contract.md` §6 已列为
   「上线前必须处理的演示项」。
2. **`mock-pay` / `mock-fail` 没有独立开关**：拿到客服 token 就能调通。
   文档已写明「仅演示用，上线前必须删除或加开关」。
3. **客服账号是硬编码演示账号**（`kefu` / `sanxiao123`），密码只存哈希、不进日志，
   但账号本身没有管理界面，也不能自助改密。
4. **`pending` 列表的精确排序**没有在 CI 集成里硬断言（Windows 计时抖动会让
   「谁先来」在毫秒级上不稳），只断言了列表形状；精确顺序靠 `support.rs` 单测。
   → 所以第 17 项标的是「部分」，不是「做到」。
5. **商家端顶部的额度**用的是游客同款收窄视图，商家 / 服务端的管理视图只在
   客服端与接口层提供。

---

## 七、运行记录（全部 GitHub Actions windows-latest）

| run | 提交 | 结论 |
| --- | --- | --- |
| 47074244714 | f9d21fa | ✅ 第 1~15 项全绿（历史） |
| 47145607899 | e68cf6d | ❌ failure（但第 1~17 步全绿，含「埋点真跑 5 条事件」；第 19 步分发自检挂在 dist 里混进 logs） |
| 47146336297 / 47146418993 / 47146937330 | 913797e / 2e7033d / 3194c11 | ⏹ 中途取消（已由后续提交取代） |
| 47147176251 | 2023231 | ❌ 第 19 步：业务 dll 检查找错位置（查到 dist 根目录） |
| 47147918844 | c001226 | ✅ success：20 个步骤全绿，产出 artifact（该包 `visitor/` 里混了 `sanguai_visitor_db/`，已由 02d9ca7 修掉） |
| 47149424418 | 02d9ca7 | ✅ success：24 个步骤全绿，第 18 步 `Strip CI run state from dist` 通过，artifact 94 文件、无残留 |
| 47151770782 | 7e956e8 | ✅ success：24 个步骤全绿；telemetry 单测 25（含 `queue_full_drops_and_counts ... ok`）、契约 6、客服/计费 11；artifact 94 文件、无残留 |
| 47154726263 | 3d33e38 | ✅ success：游客端删除开发者区块后的第一次全绿，24 个步骤非绿 0（此提交只多一处注释，被 b6d48d2 取代） |
| **47154847704** | **b6d48d2** | ✅ **success：24 个步骤全绿（`completed success`），非绿步骤 0 个；telemetry 单测 25（含 `queue_full_drops_and_counts ... ok`）、契约 6（含 `busy_port_error_is_readable_not_panicking`）、客服/计费 11；四个 exe 均 subsystem=2；artifact 94 文件、无 logs/*.log/sanguai_*_db。`visitor/怎么运行.txt` 已无 `SANXIAOYAO_DEV` / 「后台连接」字样。本文第四节即此包，明天演示用它** |
| 47156675474 | f124f81 | ✅ success：清单补「游客端区块清单」两表（仅文档）；日志已确认 `怎么运行.txt` 用的是收窄后的新文案 |
| 47156945751 | 3453cc8 | ✅ success：行号表对齐到本次提交（源码只改模块注释）；后两次提交（8490e0b、dd426cd）只改文档 |
| 47138055625 / 47139589067 / 47140742182 / 47142730657 / 47143844145 / 47144696080 | — | ❌ 失败，逐条原因见验收报告「六、运行记录」 |
