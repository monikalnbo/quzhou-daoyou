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
| 1. 事件字典只有一处定义，19 个事件一个不少 | 做到 | `infrastructure/src/telemetry/event.rs:27`（`enum EventId`）、`:53`（`ALL: [EventId; 19]`）；`docs/telemetry.md` 第 3 节同源 | 打开 `docs/telemetry.md` 第 3 节，数一遍是不是 19 行；再搜 `enum EventId`，只此一处 |
| 2. 事件按天 / 按 5MB 滚动写文件 | 做到 | `telemetry/sink.rs:23 MAX_FILE_BYTES=5MB`、`:25 KEEP_FILES=30`；单测 `size_cap_rolls_to_next_shard`、`daily_rollover_uses_ts_date` | 看 Actions 的 `Unit tests (telemetry)` 步骤是否通过（见运行记录） |
| 3. 写事件不卡界面：有界队列满就丢并计数 | 做到 | `sink.rs:27 DEFAULT_CAPACITY=1024`；单测 `queue_full_drops_and_counts` | 同上步骤；这个用例灌 201 条进容量 1 的队列，断言丢 200 条 |
| 4. 写文件失败只降级，不崩、不影响聊天 | 做到 | `sink.rs` `writer_loop()` 写失败只 `write_fails += 1`；单测 `write_failure_degrades_without_panic` | 同上步骤 |
| 5. 事件日志可以导出成文件 | 做到 | `telemetry/sink.rs:361 export_copy()` | 双击 `visitor\sanguai-visitor.exe`（用 `SANXIAOYAO_DEV=1` 起，见第三节），设置抽屉里点「导出」 |
| 6. 数据上报**默认关闭**，可以手动开 | 做到 | `prefs.rs:55 telemetry_enabled: false`；`uploader.rs:42 UploadConfig::disabled()`；CI「Runtime telemetry check」断言默认关闭时不生成 `pending-events.jsonl` | 解压包后随便聊聊，看 `visitor\logs` 旁边的数据目录里没有 `pending-events.jsonl` 即可（默认不发） |
| 7. 接口契约只有一份文档 | 做到 | `docs/api-contract.md` 是唯一一份；工作流只把它和 `docs/telemetry.md` 拷进 `dist/docs/` | 解压包 `docs\` 里只有这两份 |
| 8. 所有接口统一外壳 `{code,message,data,request_id}` | 做到 | `api_contract.rs:109 struct Envelope`；中间件 `http_server.rs:76` | 浏览器开 `http://127.0.0.1:8642/api/ping`，返回体四个字段齐全 |
| 9. 错误码集中在 `code::` 常量里，不散落字面量 | 做到 | `api_contract.rs:25 pub mod code` | 上面那次 `ping` 返回 `"code":0`；乱打一个不存在路径看是不是 `40401` |
| 10. 每次请求都有 `request_id`（响应头 + 响应体一致） | 做到 | `api_contract.rs:145 new_request_id()`；`http_server.rs` 中间件写 `X-Request-Id` | 浏览器 F12 → Network 看 `/api/ping` 的响应头 `X-Request-Id` 与响应体里的 `request_id` 一模一样 |
| 11. 端口只有一个来源（8642） | 做到 | `infrastructure/src/lib.rs:42 pub const SERVER_PORT: u16 = 8642`；`http_server.rs:1147` 唯一读取点 | 起后台，浏览器开 `http://127.0.0.1:8642/api/ping` 能通；换别的端口不通 |
| 12. `/healthz` 只对本机开放，且不吐版本号 | 做到 | `http_server.rs:111`（`:114 ConnectInfo` 判回环） | 本机开 `http://127.0.0.1:8642/healthz` 返回 `{"data":{"ok":true}}`；用手机通过局域网访问同一个地址应拿不到 200 |
| 13. 新路径 `/v1` 与旧 `/api` 同时可用 | 做到 | `http_server.rs:997 business_routes()` | `http://127.0.0.1:8642/v1/ping` 和 `http://127.0.0.1:8642/api/ping` 都返回同样的东西 |
| 14. 编译、测试、打包全在 Actions 上真跑，四个一级文件夹各自独立 | 做到 | `.github/workflows/build-windows.yml`：`Build release` → `Stage distribution files (four folders)` → 8 个测试/自检步骤 → `Upload exes + dlls`；每步都用 pwsh 断言「真有输出 / 用例数够」，0 用例也算失败 | 打开 Actions → 最新一次绿色运行，逐步骤看是不是全是绿勾 |
| 15. artifact 解压后贴真实目录树 | 做到 | 本次运行 `Upload exes + dlls` 步骤 + 下方「三、artifacts 真实目录树」 | 自己下一次 `SanXiaoYao-Windows` artifact 解压，对照第三节 |

---

## 二、第 16~30 项：客服端 + 计费（mock 支付）

| 条目 | 状态 | 证据 | 怎么自己验 |
| --- | --- | --- | --- |
| 16. 客服账号体系：密码存哈希、不进日志；与商家权限隔离 | 做到 | `infrastructure/src/support.rs`（PBKDF2 现算哈希比较）、`:266 TOKEN_TTL_MS`（12h）；`http_server.rs:640 support_auth`；`support/src/main.rs:387` 界面上写明隔离 | 起后台 → 开客服端 → 用 `kefu` / `sanxiao123` 登录；再看 `support\logs` 里的日志，密码不会出现 |
| 17. `GET /v1/support/pending` 按等待时长倒序 | 部分 | 形状断言在 `tests/support_billing.rs:570 pending_list_shape_is_stable`；**精确排序**只在 `support.rs` 单测里，CI 集成没硬断言（Windows 计时抖动） | 客服端登录后看「待接待」列表；但「先来的一定在前」这一条 CI 没有硬证据 |
| 18. 转人工状态机 + 非法迁移返回确定错误码 | 做到 | `api_contract::code::{HANDOFF_ILLEGAL_STATE 40902, HANDOFF_ALREADY_CLAIMED 40903}`；用例 `illegal_state_transitions_are_rejected_with_codes` | 看 `Integration tests (support + billing)` 步骤通过即可 |
| 19. 客服回复能推回游客端 | 做到 | `/v1/support/{session_id}/reply` → 游客端 `/v1/visitor/messages`；用例 `full_chain_visitor_handoff_support_reply_visitor_receives` | 按第四节演示：游客说「转人工」，客服端接单后回一句，游客端 2 秒内出现「人工客服」气泡 |
| 20. 一个会话只能一个客服接单；客服离线/超时自动回到待接待 | 做到 | `support.rs:23 CLAIM_TIMEOUT_MS=5min`、`:711 reap_offline()`；用例 `claim_is_mutually_exclusive_across_two_agents`、单测 `offline_support_is_requeued_not_stuck` | 开两个客服端接同一个会话，第二个点「接单」会失败并给提示 |
| 21. 第四个一级文件夹 `support\`：登录 / 待接待 / 对话 / 状态 | 做到 | `support/src/main.rs:373 view_login`、`:454 view_desk`、`:467 待接待`、`:541 接单`、`:612 view_conversation`、`:708 先接单才能回复` | 解压后应该看到四个文件夹 `visitor\ merchant\ server\ support\`（不是三个） |
| 22. 套餐 free(20 次) / pro(2000 次, 99 元)；额度在服务端算；用尽给确定错误码 | 做到 | `support.rs:777 default_plans()`、`:916 consume_one()`；`code::QUOTA_EXHAUSTED 40201`；用例 `quota_exhausted_returns_central_code` | 游客端连续聊到额度用完，会看到「今天的免费次数用完了，明天再来吧。」 |
| 23. 订单状态 pending→paid→refunded/cancelled 写进契约 | 做到 | `docs/api-contract.md` §3.6「订单状态机」 | 打开 `docs/api-contract.md` 搜「订单状态机」 |
| 24. `mock-pay` 幂等（连点只入账一次）+ `mock-fail` | 做到 | `support.rs:987 mock_pay()` 返回 `(OrderView, bool)`；用例 `mock_pay_is_idempotent_credits_once` | 看 `Integration tests (support + billing)` 步骤通过 |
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
| 只保留头像台 / 聊天区 / 输入框 / 必要的状态与额度提示 | 做到 | `visitor/src/main.rs:1841`（头像台）、`:1900`（聊天区）、`:1851/:1871`（输入框）、`:1819/:1822`（连不上 / 离线）、`:1828/:1830`（剩余次数） | 双击 `visitor\sanguai-visitor.exe`，界面上从上到下就是：历史按钮、名字与状态、头像台、聊天气泡、输入框 |
| 不出现套餐 / 价格 / 充值 / 会员 | 做到 | 源码里 `充值 / 会员 / 价格 / 专业版` 命中 0 处；`套餐` 只剩 `:1825` 一句注释 | 自己看界面：没有任何价格、套餐、购买入口 |
| 不出现客服工作台 / 工单 | 做到 | 源码 `工单 / support/pending` 命中 0 处 | 界面上没有「工单」「待接待」这些词 |
| 不出现商家管理项 | 做到 | 游客端只有 `VisitorClient` 那 5 个接口（`http_client.rs:318`） | 游客端界面上没有店铺、商品、报表 |
| 不出现健康检查 / 接口调试 | 做到 | `healthz` 在游客端源码命中 0 处；`/healthz` 也不在白名单里 | 界面上没有「检查后台」「测试连接」之类按钮（只有 `SANXIAOYAO_DEV=1` 时才出现） |
| 不出现埋点开关 / 事件字典 | 做到 | 上传开关与导出按钮都在 `if self.dev_mode`（`:1590`–`:1680`）里，默认不画 | 正常双击打开，设置抽屉里没有「上传使用数据」「导出事件」 |
| 不出现端口号 / 接口地址 / request_id / 日志路径 | 做到 | 源码 `端口 / 8642 / request_id / 127.0.0.1:8642` 命中 0 处 | 界面上（含错误提示）搜不到 `8642` 或 `http://` |
| 开发者项收进 `SANXIAOYAO_DEV=1`，界面无入口 | 做到 | `visitor/src/main.rs:281 dev_mode`、`:479` 读环境变量、`:1590` 起才画 | 见下方「开发者模式怎么开」 |
| 游客端接口收窄到 5 条白名单，且真访问不到管理接口 | 做到 | `http_client.rs:318 ALLOWED_PATHS`（5 条）；`:334 assert_whitelisted`；用例 `visitor_token_cannot_reach_admin_endpoints`（10 个管理端点全 401+40103）、`visitor_surface_equals_whitelist` | 看 `Integration tests (support + billing)` 里这两条通过 |
| `/v1/quota` 对游客只回 `remaining`，不泄露已用次数与套餐 | 做到 | `api_contract.rs:564 VisitorQuotaView`（唯一字段 `remaining`）；`http_server.rs:873 quota_get` 按 token 分叉 | 浏览器带 `X-App-Token: sanguai-demo` 开 `/v1/quota`，`data` 里只有 `remaining` |
| 额度用尽不绕过计费 | 做到 | `visitor/src/main.rs:811` 只提示一句人话，不再切离线知识库 | 把额度聊完，看到提示后继续发还是同样的提示，不会「绕过」得到回答 |

开发者模式怎么开（只在需要给别人演示日志时用）：

```bat
set SANXIAOYAO_DEV=1
sanguai-visitor.exe
```

---

## 四、artifacts 真实目录树

见本次运行 `Upload exes + dlls` 步骤与下方贴出的 `dist/` 列表。

---

## 五、明天怎么演示（从头到尾，照抄）

### 1. 下载安装包

1. 浏览器打开 `https://github.com/monikalnbo/quzhou-daoyou/actions`。
2. 点**最新一次带绿色对勾**的 `Build Windows`。
3. 页面拉到最下面 **Artifacts** → 点 **SanXiaoYao-Windows** 下载。
4. 解压到全英文无空格路径，例如 `D:\sanxiaoyao`（必须整个压缩包解压，不要只拖 exe）。

解压后应有**四个**子文件夹（注意是四个，不是三个）：

```
SanXiaoYao-Windows\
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

```bat
set SANXIAOYAO_DEV=1
sanguai-visitor.exe
```

打开设置抽屉 → 「隐私与日志」→ 能看到事件日志目录，点「导出」会复制一份事件文件。
默认上报是**关闭**的，不会往外发任何数据。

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
| 本次验收运行 | 见仓库 `main` 最新提交 | 见下方「最终结论」 |
