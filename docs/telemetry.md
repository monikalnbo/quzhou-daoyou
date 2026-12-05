# 三小妖上岗 · 埋点与隐私说明（事件字典唯一文档真源）

代码唯一真源：[`infrastructure/src/telemetry/event.rs`](../infrastructure/src/telemetry/event.rs)。
事件名、每条事件的属性结构体都只在那里定义，**任何地方不得手写事件字符串**。

---

## 1. 采集什么、不采集什么（先看这段）

| | 内容 |
| --- | --- |
| **采集** | 程序生命周期（启动 / 退出）、选了哪只小妖、发了几条消息、消息字数、AI/本地来源、回复耗时、转人工与商家回复、会话结束、接口 / 程序错误 |
| **不采集** | 聊天原文、手机号、身份证号、姓名、精确地理位置、设备型号 / 序列号、IP、token、密钥、图片 |
| **匿名标识** | `user_pseudo_id` 是本机第一次运行时生成的随机 UUID（`pseudo_id.txt`），与任何账号 / 手机号无关，删掉文件即换新身份 |
| **会话标识** | `session_id` 每次启动随机生成（`run-<毫秒>-<进程号>`），不跨启动复用 |

上传前还有第二道兜底脱敏（`telemetry/redact.rs`）：所有字符串里命中的
手机号 → `[phone]`、身份证 → `[id_card]`、经纬度小数 → `[geo]`、
`sk-` 密钥 / 32 位以上十六进制串 → `[secret]`。

---

## 2. 统一事件字段（每条事件都有）

```json
{
  "event": "chat_send",
  "ts": 1764672000000,
  "session_id": "run-1764672000000-8123",
  "user_pseudo_id": "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
  "app_version": "0.1.0",
  "platform": "windows",
  "props": { "role": "visitor", "channel": "visitor", "length": 12, "offline": false }
}
```

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `event` | string | 事件名，snake_case，取值见第 3 节，只能是枚举里的 19 个之一 |
| `ts` | int | UTC 毫秒时间戳 |
| `session_id` | string | 本次运行的匿名会话 id |
| `user_pseudo_id` | string | 本地生成的匿名 UUID（36 字符） |
| `app_version` | string | `CARGO_PKG_VERSION` |
| `platform` | string | `windows` / `macos` / `linux` / `unknown` |
| `props` | object | 该事件专属属性，见第 3 节 |

---

## 3. 事件字典（19 个，一个不少）

| 事件名 | 何时触发 | `props` |
| --- | --- | --- |
| `app_start` | 端启动完成 | `site` |
| `app_exit` | 端退出 | `site`, `uptime_ms` |
| `role_select` | 切换 / 首次选中小妖（相同角色不重复记） | `role`, `previous` |
| `chat_send` | 用户发出消息 | `role`, `channel`, `length`, `offline` |
| `chat_reply_received` | 收到一答 | `role`, `source`(kb/ai/fallback，离线直答为 local), `length`, `latency_ms`, `offline` |
| `handoff_to_human_requested` | 游客请求转人工 | `role`, `shop_id`, `session_id`, `ts` |
| `handoff_accepted` | 商家接受工单 | `ticket_id`, `shop_id`, `session_id`, `ts` |
| `merchant_reply_sent` | 商家发出回复 | `shop_id`, `length`, `session_id`(商家端店铺问答为空串), `ts` |
| `session_end` | 会话结束（切换角色 / 清空 / 删除当前会话） | `reason`, `rounds`, `duration_ms`, `session_id` |
| `api_error` | 后台接口调用失败（含离线兜底） | `endpoint`, `method`, `status`, `code` |
| `app_error` | 程序内部错误 | `module`, `kind` |
| `support_login` | 客服端登录（成功 / 失败） | `site`=`support`, `outcome`=`ok`/`fail`（**不记录密码**） |
| `support_reply_sent` | 客服发出回复 | `session_id`, `length`, `ts`（**不记录回复内容**） |
| `support_session_requeued` | 接单超时 / 客服离线，会话自动退回队列 | `session_id`, `reason`=`offline`/`timeout` |
| `order_created` | 创建订单 | `order_id`, `plan_id`, `amount_cents`(整数分) |
| `order_paid` | 订单支付成功（含幂等重复回调） | `order_id`, `plan_id`, `amount_cents`, `channel`, `credited` |
| `order_failed` | 支付失败 | `order_id`, `reason`, `code` |
| `quota_exhausted` | 额度用尽 | `plan_id`, `quota_total`, `quota_used` |
| `plan_changed` | 切换套餐 | `from_plan`, `to_plan` |

- `site` 取值：`visitor` / `merchant` / `server` / `support`。
- `role` 取值：`visitor` / `shop`（`role` 专指会话角色，`site` 是端）。
- `source` 取值：`kb` / `ai` / `fallback`（v0.3.0 起；离线模式本地直答仍上报 `local`）。
- `session_end.reason` 取值：`role_switch` / `user_clear` / `delete_session`。
- 属性结构体在 `telemetry/event.rs`，字段类型用 `serde` 序列化，不允许出现自由文本。

### 漏斗串联（商业化分析）的 join key

转人工漏斗的四步——`handoff_to_human_requested` → `handoff_accepted` →
`support_reply_sent` → `session_end`——由**游客端会话 id**串起来：

- 游客端会话 id（`sess-<秒数>`）既是事件顶层的 `session_id`，也原样作为
  `session_key` / `session_id` 发到 `/v1/support/request`、`/v1/support/{id}/reply`
  等接口；服务端补记漏斗事件时用 `telemetry::track_in_session(props, session_id, ts)`
  把**客户端的**会话 id / 时刻写进事件（而不是服务端进程自己的会话 id / 处理时刻）。
- 为此五个漏斗事件的 `props` 里也冗余带了 `session_id` 和 `ts`（`session_end`
  只冗余 `session_id`，时刻就是顶层 `ts`）：
  事件顶层 `session_id` 用于分组，`props.ts` 用于排序。
- 服务端转人工接口（`HandoffRequest` / `SupportHandoffRequest`）新增可选字段
  `client_ts`（UTC 毫秒）：游客点「转人工」的**真实时刻**由客户端带上，服务端
  补记时用它，避免用服务端处理时刻导致首响时长算错。
- 还原方式：按 `event.session_id` 分组、按 `event.ts` 升序，即得到同一段会话的
  完整时间线。回归测试见 `infrastructure/tests/funnel_order.rs`。

单元测试 `event::tests` 会断言：19 个事件名齐全、全部 snake_case、字段完整、
`user_pseudo_id` 是 36 字符 UUID 形状。

---

## 4. 落盘位置与滚动

| 端 | 事件日志 |
| --- | --- |
| Windows | `%APPDATA%\SanXiaoYao\logs\events-YYYYMMDD.jsonl` |
| macOS | `~/Library/Application Support/SanXiaoYao/logs/events-YYYYMMDD.jsonl` |
| Linux | `~/.config/SanXiaoYao/logs/events-YYYYMMDD.jsonl` |

- **按天滚动**：文件名带 UTC 日期。同一天超过 **5 MB** 自动切分片：
  `events-YYYYMMDD-2.jsonl`、`-3.jsonl`……
- **总保留**：最多 30 个事件文件，超出按修改时间删最旧的。
- 每行一条 JSON（JSONL），可用任何文本编辑器 / `jq` 打开。
- 匿名标识单独存：`%APPDATA%\SanXiaoYao\pseudo_id.txt`。
- 覆盖目录（自测用）：环境变量 `SANXIAOYAO_EVENT_DIR` 指定事件目录，
  `SANXIAOYAO_CONFIG_DIR` 指定配置 / 匿名标识目录。

### 埋点绝不影响主流程

- 事件先进**有界队列**（1024 条），后台线程写盘；主线程只做 `try_write`，永不阻塞。
- 队列满 → 直接丢弃并计数（`discarded`），不会让聊天卡住。
- 写盘失败 / 没权限 → 静默降级，计数 `write_errors`，**不 panic、不弹窗**。
- 丢弃数 / 写失败数可查询：`telemetry::global().counters()`
  （`written` / `discarded` / `write_errors`）。

### 导出日志

- 设置抽屉 →「隐私与日志」→「导出」按钮：把当前事件目录里的 `events-*.jsonl`
  复制到桌面（无桌面则用户主目录）下 `三小妖事件日志-<时间戳>\`，路径显示在按钮下方。
- 也可以直接去上面的目录复制，两者内容一致。

---

## 5. 上报（默认关闭）

| 项目 | 行为 |
| --- | --- |
| 默认状态 | **关闭**。关闭时只写本地 JSONL，**不发任何网络请求** |
| 打开方式 | 设置抽屉 →「隐私与日志」→ 勾选「允许上报匿名事件」；商家端在设置页同一张卡片 |
| 持久化 | 存进设置文件（`%APPDATA%\SanXiaoYao\visitor.json` / `merchant.json` 的 `telemetry_enabled`）。设置文件损坏 / 无权限 → 回退默认值「关闭」 |
| 地址 | 复用后台地址与 token（`conn`），上报到 `POST {base}/v1/events` |
| 批量 | 最多 200 条 / 批；每 30 秒一次心跳，有新事件立即尝试 |
| 重试 | 失败按指数退避（1s、2s、4s…封顶 60s），最多 5 次 |
| 最终失败 | 这一批写进 `%APPDATA%\SanXiaoYao\logs\pending-events.jsonl`，下次优先补发 |
| 脱敏 | 上传前对整批 JSON 的所有字符串跑 `redact_text`（见第 1 节） |

关闭上报后，缓冲会被清空（本地文件不受影响），不会偷偷继续发。

### 服务端收到之后（商业化分析用的数据底座）

- `POST /v1/events` 每收到一批，就**逐条**追加到服务端目录下的
  `received-events.jsonl`（默认 `<server exe 同目录>/logs/`，可用环境变量
  `SANXIAOYAO_RECEIVED_EVENT_DIR` 指到别的目录）。
- 每行格式：

  ```json
  {"received_ms":1764672000500,"request_id":"req-1764672000499-0001","event":{ "...客户端原始事件..." }}
  ```

  `request_id` 与 HTTP 响应头 `X-Request-Id`、响应体 `data.request_id`、
  后台运行日志里的那一行是**同一个值**，可用来把「一批上报」和「一条访问日志」对上号。
- 响应体：`data = {accepted, request_id, stored_path}`；落盘失败返回 500（不静默丢数据）。
- 服务端不再二次脱敏（客户端上传前已跑过 `redact`），`event` 字段就是客户端那份。

链路验证（都跑在 GitHub Actions 上，非本地推断）：

- 集成测试 `upload_enabled_client_reaches_server_and_server_persists`
  （`infrastructure/tests/api_contract.rs`）：开关打开 → 真发 HTTP → 断言服务端落盘
  两条事件、`request_id` 一端一致。
- CI 步骤 `Upload chain e2e (server binary, ...)`：真起 `dist/server/sanguai-server.exe`
  （`SANGUAI_PORT` 指定端口），造 4 条真实事件打 `/v1/events`，断言
  `accepted=4`、落盘 4 行、`request_id` 在 server 日志里查得到。

### 运行日志回传（`POST /v1/logs`，与追踪同开关）

上面「上报」说的是**匿名埋点事件**（默认关）。**运行日志**是另一条链路，规则不同：

| 项目 | 行为 |
| --- | --- |
| 采集范围 | `applog` 写进本地文件的每一行（`info` / `warning` / `error` / `debug` 全级别），含模型调用成功/失败、追踪落盘失败、补传告警等 |
| 本地冗余 | **照旧写本地文件**，不受上传影响；掉网 / 后台没开时先落盘 |
| 待传队列 | `<logs>/pending-logs.jsonl`，封顶 20000 行（超了丢最老并计数） |
| 上传时机 | 后台地址非空即自动上传（`trace_upload` 配置），无需用户另外勾选；每个端启动时 `set_upload` 接上 |
| 批量 | 默认 200 条 / 批，攒够或心跳触发 |
| 重试 | 1s、2s、4s、8s、16s，封顶 60s，5 次；**失败就把这一批整批放回队列**，不丢 |
| 脱敏 | 上传前整条跑 `redact_value`（规则同第 1 节，见 docs/api-contract.md「打码字段」） |
| 服务端 | 逐条落 `received-logs.jsonl`；写失败返回 500，让客户端留队补传 |

「不吞日志」的含义：网络断、后台 500、token 过期都只会让日志留在
`pending-logs.jsonl` 里，恢复后继续补。**唯一的丢弃点**是队列超过 2 万行：
`push_capped` 会删掉最老的若干行（保留最新 2 万行），这是为了防止长期断网把
磁盘写满；本地文件日志不受这个上限影响，完整保留。

---

## 6. 怎么验证（都在 GitHub Actions 上跑）

```powershell
# 事件序列化 / 字段完整 / snake_case / 匿名 id 形状
cargo test -p sanguai-infrastructure --lib telemetry

# 队列满丢弃计数、写失败降级、默认关闭、脱敏规则
cargo test -p sanguai-infrastructure --lib telemetry::sink
cargo test -p sanguai-infrastructure --lib telemetry::redact
```
