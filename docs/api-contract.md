# 三小妖上岗 · 统一 API 契约（唯一文档真源）

本文档是四个端（`visitor/` 游客、`merchant/` 商家、`server/` 后台、`support/` 客服）所有 HTTP 调用的
**唯一契约真源**。代码里对应的唯一真源是
[`infrastructure/src/api_contract.rs`](../infrastructure/src/api_contract.rs)：
响应外壳、错误码、请求 id 只在那一处定义，端点不得自创。

> 改动流程：先改本文档 + `api_contract.rs`，再改服务端与客户端。
> 二者出现分歧时，以 `api_contract.rs` 为准并立刻修本文档。

---

## 1. 基础约定

| 项目 | 约定 |
| --- | --- |
| 传输 | HTTP/1.1，报文 `application/json; charset=utf-8` |
| 版本前缀 | 业务路由统一 `/v1/...`；`/api/...` 作为**旧版兼容别名**保留（同一份路由挂两次） |
| 鉴权 | 除 `/healthz`（仅本机回环可达）外，全部请求必须带 `X-App-Token: <app_token>`；管理端点另需 `X-Support-Token`，缺/错返回 401 |
| 请求 id | 每个请求由服务端现场生成 `request_id`：写进响应头 `X-Request-Id`、响应体 `request_id`、后台日志 |
| 端口 | 默认 `8642`（代码唯一默认值 `SERVER_PORT`），可用环境变量 `SANGUAI_PORT` 覆盖（纯数字才认）；监听 `0.0.0.0:<port>` |
| 保留字段 | `code` / `message` / `data` / `request_id` 为外壳保留字段，业务数据只能放在 `data` 里 |

### 端口配置与启动失败

- 默认端口只有一个来源：`infrastructure/src/lib.rs` 的 `SERVER_PORT`，
  经 `http_server::resolve_port()` 解析（`SANGUAI_PORT` > 默认值）。
- 端口被占用时**不 panic**，返回一行中文错误：
  `端口已被占用：0.0.0.0:8642 已经有程序在监听。请关掉占用者，或设环境变量 SANGUAI_PORT 换一个端口。`
- 无权限绑定低端口时同样给中文提示（见 `bind_error_text()`）。

### 健康检查 `GET /healthz`（仅本机回环）

```json
{ "code": 0, "message": "ok", "data": { "ok": true }, "request_id": "req-1764672000000-0000" }
```

- 只有**来自本机回环地址**（`127.0.0.1` / `::1`）的请求能拿到 200；远端一律 **404**。
  它不是任何一端可用的「接口面」，游客端 / 商家端 / 客服端判在线都走各自鉴权过的
  `/v1/ping` 或管理接口。
- `data` 只留存活事实 `{ "ok": true }`，不再公开版本号、店铺数等部署细节。

---

## 2. 统一响应外壳

所有响应（成功与失败）都是下面这个形状：

```json
{
  "code": 0,
  "message": "ok",
  "data": {},
  "request_id": "req-1764672000000-0007"
}
```

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `code` | int | `0` 成功；非 0 见第 3 节错误码，任何端点不得自创 |
| `message` | string | 给人看的中文说明；成功固定 `"ok"`，失败为空时按错误码兜底成默认文案 |
| `data` | any \| null | 业务数据；失败时为 `null` |
| `request_id` | string | 本请求 id（`req-<UTC 毫秒>-<进程内序号>`），用于把用户报错对到日志与埋点 |

客户端解析统一走 `api_contract::unwrap_envelope()`：
取 `data`；`code != 0` 转成可读错误（带 `request_id`）。
**兼容期**：老版本后台响应体若没有 `code` 字段，客户端把整个 body 当业务数据，行为不变。

### 状态码 → 错误码映射（集中在 `code::from_status`）

| HTTP | `code` | 含义 |
| --- | --- | --- |
| 200–299 | `0` `OK` | 成功 |
| 400 / 其他 4xx | `40001` `BAD_REQUEST` | 请求参数不合法 |
| 401 | `40101` `UNAUTHORIZED` | `X-App-Token` 不正确 |
| 403 | `40301` `FORBIDDEN` | 无权限 |
| 404 | `40401` `NOT_FOUND` | 资源不存在 |
| 409 | `40901` `CONFLICT` | 资源冲突（如重复注册） |
| 429 | `42901` `RATE_LIMITED` | 请求过频 |
| 500 | `50001` `INTERNAL` | 服务内部错误 |
| 存储层错误 | `50002` `STORAGE` | 数据库 / 落盘错误 |
| 401 | `40102` `SUPPORT_LOGIN_FAILED` | 客服账号或密码不对（不区分账号不存在 / 密码错，防账号探测） |
| 401 | `40103` `SUPPORT_TOKEN_INVALID` | 客服 token 无效 / 过期 / 已登出 |
| 403 | `40302` `SUPPORT_FORBIDDEN_SESSION` | 这条会话不属于当前客服 |
| 404 | `40402` `SUPPORT_SESSION_NOT_FOUND` | 客服会话不存在 |
| 409 | `40902` `HANDOFF_ILLEGAL_STATE` | 会话状态机拒绝这次迁移（不静默吞） |
| 409 | `40903` `HANDOFF_ALREADY_CLAIMED` | 已被其他客服接单（抢单互斥） |
| 402 | `40201` `QUOTA_EXHAUSTED` | 套餐额度用尽（UI 直接展示 message） |
| 404 | `40403` `ORDER_NOT_FOUND` | 订单不存在 |
| 409 | `40904` `ORDER_ILLEGAL_STATE` | 订单状态不允许该操作 |
| 400 | `40004` `PLAN_UNKNOWN` | 套餐 id 不认识 |
| 400 | `40005` `ORDER_AMOUNT_INVALID` | 金额必须是正整数（单位：分） |

错误码常量定义位置：`infrastructure/src/api_contract.rs` 的 `pub mod code`。

---

## 3. 业务端点（`/v1`，`/api` 下同一套）

| 方法 | 路径（相对） | 说明 | `data` |
| --- | --- | --- | --- |
| GET | `/ping` | 连通性 | `{ok, service}` |
| POST | `/chat` | 提问 `{context: visitor\|shop, shop_id?, monster, message}` | `{answer, source: local\|ai, suggestions}` |
| GET | `/shops` | 店铺公开列表 | `[ShopSummary]` |
| POST | `/shops` | 雇小妖注册 | `Shop` |
| GET | `/shops/{id}` | 一家店的完整数据 | `Shop` |
| POST | `/shops/{id}/qa` | 本店问答新增 | `Shop` |
| PUT / DELETE | `/shops/{id}/qa/{idx}` | 本店问答改 / 删 | `Shop` |
| GET | `/report/weekly` | 周报十件事 | `WeeklyReport` |
| GET | `/report/aggregate` | 周报聚合 | `[WeeklyReport]` |
| GET | `/stats/today?shop_id=` | 今日统计 | `TodayStats` |
| GET | `/logs/today` | 今日咨询记录 | `[ConsultLog]` |
| GET | `/logs/query?day=&shop_id=&q=&limit=` | 咨询记录检索 | `[ConsultLog]` |
| GET / POST | `/sessions` | 会话列表 / 开新会话 | `[ChatSession]` / `ChatSession` |
| GET / DELETE | `/sessions/{id}` | 会话详情 / 关闭 | `ChatSession` |
| GET / POST | `/devices` | 设备列表 / 注册 | `[Device]` / `Device` |
| GET | `/discovery/info` | 组网发现（后台 id + 店铺标识） | `{server_id, shops}` |
| GET | `/storage/info` | 存储概览 | `SchemaInfo` |
| GET / POST | `/handoffs` | 待处理转人工工单 / 发起转人工 | `[HandoffTicket]` / `HandoffTicket` |
| POST | `/handoffs/accept` | 商家接受工单 | `HandoffTicket` |
| POST | `/events` | 埋点批量上报（服务端逐条落盘 `received-events.jsonl`） | `{accepted: n, request_id, stored_path}` |
| POST | `/logs` | 运行日志批量回传（服务端逐条落盘 `received-logs.jsonl`，失败返回 500 让端上留队补传） | `{accepted: n, by_app, by_level, request_id, stored_path}` |
| POST | `/support/login` | 客服登录（用户名 + 密码） | `{token, username, display_name, role}` |
| POST | `/support/request` | 游客 / 商家转人工 `bot → waiting_human` | `SupportSessionView` |
| GET | `/support/pending` | **需客服 token**：待接待列表（按等待时长倒序） | `[SupportPendingItem]` |
| GET | `/support/mine` | **需客服 token**：我在接待的会话 | `[SupportSessionView]` |
| GET | `/support/{session_id}` | **需客服 token**：会话详情（游客摘要 + 已发回复） | `SupportConversationView` |
| POST | `/support/claim` | **需客服 token**：接单 `waiting_human → human`（抢单互斥） | `SupportSessionView` |
| POST | `/support/{session_id}/reply` | **需客服 token**：回复游客 | `SupportReplyResponse` |
| POST | `/support/{session_id}/close` | **需客服 token**：结束会话 `→ closed` | `SupportSessionView` |
| GET | `/visitor/messages?session_key=&after=` | 游客端增量拉取人工回复 | `VisitorMessagesResponse` |
| GET | `/quota?shop_id=` | 按调用身份返回：游客/商家 → `VisitorQuotaView`（只有 `remaining`）；带客服 token → `QuotaView`。**额度按店记**，`shop_id` 缺省 = 未绑定店铺那一格 | `VisitorQuotaView` / `QuotaView` |
| GET | `/merchant/quota?shop_id=` | 商家端顶部额度（套餐名 + 剩余 / 已用 / 总额）；按 `shop_id` 取本店那一格 | `MerchantQuotaView` |
| GET / PUT | `/merchant/shops/{shop_id}/monster` | 本店值班小妖配置：读回 / 换一只（写回店铺聚合） | `MerchantMonsterView` |
| GET / POST | `/merchant/shops/{shop_id}/session` | 本店会话状态 / 点「转人工」（`bot → waiting_human`） | `MerchantSessionView` |
| POST | `/merchant/shops/{shop_id}/reply` | 本店人工回复（首次即接单，`waiting_human → human`） | `MerchantSessionView` |
| GET | `/merchant/shops/{shop_id}/auto-replies?limit=` | 本店自动回复记录（游客问 + 小妖答，最近优先） | `[ConsultationRecord]` |
| GET | `/plans` | **需客服 token**：套餐列表（free / pro，含价格整数分与额度） | `[PlanView]` |
| POST | `/quota/consume?shop_id=` | **需客服 token**：扣一次额度（用尽 → 402/`40201`）；只扣 `shop_id` 那家店 | `QuotaView` |
| POST | `/billing/plan` | **需客服 token**：切换套餐 | `PlanView` |
| POST | `/billing/orders` | **需客服 token**：创建订单（`pending`） | `OrderView` |
| GET | `/billing/orders/{id}` | **需客服 token**：查订单 | `OrderView` |
| POST | `/billing/orders/{id}/mock-pay` | **需客服 token，仅演示用**：模拟支付（幂等） | `OrderView` |
| POST | `/billing/orders/{id}/mock-fail` | **需客服 token，仅演示用**：模拟支付失败 | `OrderView` |
| POST | `/billing/orders/{id}/cancel` | **需客服 token**：取消订单 | `OrderView` |

| POST | `/admin/login` | 管理员登录（账号 + 密码，密码来自配置不写死） | `{token, username, expires_ms}` |
| GET | `/admin/session` | **需管理员/客服 token**：当前会话与配置摘要 | `{username, sources, personas, control}` |
| POST | `/admin/logout` | **需管理员 token**：注销当前 token | `{logged_out}` |
| POST | `/admin/password` | **需管理员 token**：改管理员密码（≥6 位，旧 token 全部失效） | `{ok}` |
| GET / PUT | `/admin/models` | **需管理员 token**：模型来源列表（Key 打码）/ 整批保存 | `[ModelSource]` |
| GET | `/admin/models/export` | **需管理员 token**：导出配置 JSON（Key 打码） | `{json}` |
| POST | `/admin/models/import` | **需管理员 token**：导入 JSON（非法整批拒绝、线上不变） | `[ModelSource]` |
| GET / PUT | `/admin/routing` | **需管理员 token**：全局默认 + 每只小妖路由 | `RoutingConfig` |
| GET / PUT | `/admin/personas` | **需管理员 token**：小妖人设（名字 / 提示词 / 可用模型） | `[PersonaConfig]` |
| GET / PUT | `/admin/endpoints` | **需管理员 token**：三端 + 控制层集中端点 | `EndpointConfig` |
| GET / PUT | `/admin/quota?shop_id=` | **需管理员 token / 客服 token**：读 / 改额度与套餐；`shop_id` 决定看/改哪家店的已用，另回 `usage`（各店已用列表） | `{shop_id, current, quota, plans, usage}` |
| GET | `/admin/plans?shop_id=` | **需管理员/客服 token**：套餐列表（`quota_used` 取该店） | `[PlanView]` |
| GET | `/admin/audit` | **需管理员 token**：审计日志（不含密钥 / 密码） | `[AuditEntry]` |
| GET | `/admin/stats` | **需管理员 token**：调用统计（成功 / 失败 / 回退 / 按来源） | `CallStats` |
| GET | `/admin/control` | **需管理员 token**：Python 控制层状态 | `ControlLayerStatus` |
| GET | `/admin/effective/{monster_id}` | **需管理员 token**：某只小妖实际生效模型（打码） | `{source, persona}` |
| GET | `/admin/traces/config` | **需管理员 token**：追踪存储配置（开关 / 目录 / 单文件上限 / 保留天数 / 归档目录 / 归档级别 / 体积上限 / 清理间隔 / 脱敏） | `{config, stats}` |
| PUT | `/admin/traces/config` | **需管理员 token**：改追踪配置（即时生效并落盘，保留天数变了立刻跑一轮清理） | `{config, stats}` |
| GET | `/admin/traces?trace_id=&session_id=&merchant_id=&client=&monster=&model=&failed=&since_ms=&until_ms=&level=&archive=&limit=` | **需管理员/客服 token**：全链路追踪列表（摘要，最新优先；`level` = 只看该级别及以上，`archive=1` = 连归档一起查） | `{items, count, stats}` |
| GET | `/admin/traces/export?…同筛选…` | **需管理员 token**：按筛选导出 JSONL 文本 | `{filename, count, jsonl}` |
| POST | `/admin/traces/prune` | **需管理员 token**：立刻跑一轮归档清理，返回本轮报告（清了多少条 / 留了多少条 / 切点 / 归档体积） | `{report, stats}` |
| GET | `/admin/logs?app=&level=&q=&trace_id=&since_ms=&until_ms=&limit=` | **需管理员/客服 token**：客户端回传的运行日志（最新优先；`level` = 只看该级别及以上；`trace_id` = 只看某一次提问） | `{items, count, scanned, stored_path}` |
| GET | `/admin/traces/{trace_id}` | **需管理员/客服 token**：一条完整 trace（问题 / 思考 / 回答 / 耗时 / 报错 / 级别） | `TraceRecord` |

`TraceRecord.level` 取值 `debug` / `info` / `warning` / `error`，写入时按记录事实定死：

| 级别 | 什么时候记 |
| --- | --- |
| `error` | 失败且带服务端错误（5xx / 连接失败 / 重试耗尽）；或有模型调用报错且连兜底回答都没有 |
| `warning` | 模型调用失败但有兜底回答、有重试、或返回失败状态码；回传失败也记 warning |
| `info` | 正常问答（含直接命中本地知识库） |
| `debug` | 没有问题、也没调过模型的空记录（自检 / 探测） |

`stats.last_cleanup` 是最近一次清理报告：

```json
{
  "at_ms": 1767225600000, "cutoff_ms": 1766361600000,
  "total": 1200, "cleared": 1100, "kept": 100,
  "files_removed": 3, "files_rewritten": 2,
  "archive_files": 8, "archive_bytes": 1048576, "archive_records": 900,
  "archive_alert": false, "disk_cleared": 0, "note": ""
}
```

**保留策略**：热数据默认保留 10 天（`retention_days`，后台可调，改完立即生效）。
满期的记录走归档：`warning` 及以上（`archive_keep_level`，可调成 `error`）写进归档目录
（`archive_dir`，默认 `<落盘目录>/archive/`）长期保留，`info` / `debug` 清掉。归档体积超过
`archive_max_bytes`（默认 512 MB）时删最老的归档兜底，达到上限 90% 就在后台告警
（`archive_alert`）。清理按 `prune_every_hours`（默认 24 小时）定时跑，失败只记一条 warning，不影响主进程。

### 转人工（handoff）

`POST /v1/handoffs`

```json
{ "session_id": "run-...", "shop_id": "shop-...", "channel": "visitor", "reason": "user_request" }
```

`data` 返回：

```json
{
  "ticket_id": "t-1764672000000",
  "status": "pending",
  "shop_id": "shop-...",
  "session_id": "run-...",
  "channel": "visitor",
  "reason": "user_request",
  "created_ms": 1764672000000
}
```

`session_id` 或 `shop_id` 为空 → `400` / `code=40001`。
工单暂存在后台内存队列（上限 500，超出丢最旧），不改动既有业务仓储。

`POST /v1/handoffs/accept` 请求体 `{ "ticket_id": "t-..." }`，返回被接受的工单，
`status` 变为 `accepted`；工单不存在 → `404` / `code=40401`。

### 埋点上报 `POST /v1/events`

客户端默认**不上报**；用户开启后才调用。请求体是事件数组（批量，客户端上限 200 条/批）：

```json
{ "events": [ { "event": "app_start", "ts": 1764672000000, "...": "..." } ] }
```

服务端解析、逐条落盘 `received-events.jsonl`，返回：

```json
{ "accepted": n, "request_id": "…", "stored_path": "…\received-events.jsonl", "trace": "none" }
```

`trace` 取值：`none`（本批没带追踪）/ `stored`（已入库）/ `duplicate`（同一 `trace_id`
已存在，幂等忽略）/ `failed`（落盘失败，**不影响事件结果**）/ `invalid`（追踪结构不合法）。
请求体不是合法 JSON → `400` / `code=40001`。

#### 客户端全链路追踪（可选字段 `trace`）

客户端可以在这同一个请求里带一条 `trace`（一次提问一条），服务端按 `trace_id`
**幂等入库**——断网补传 / 重试用同一个 id 安全：

```json
{
  "events": [],
  "trace": {
    "trace_id": "t-1764672000000-ab12",
    "session_id": "sess-…",
    "merchant_id": "shop-…",
    "client": "visitor",
    "context": "visitor",
    "monster": "baibu",
    "question": "营业时间？",
    "question_ms": 1764672000000,
    "received_ms": 1764672000512,
    "timings": { "model_ms": 0, "server_ms": 512 },
    "answer_source": "client_echo:local",
    "answer": "早上十点到晚上十点。",
    "failed": false,
    "error": "",
    "model_calls": [],
    "notes": ["client_echo：…"]
  }
}
```

客户端只上报**自己看得到的东西**（问题、回答、端、网络耗时）；模型调用明细 /
reasoning / token 用量由服务端在同一 `trace_id` 下另行记录，客户端**不伪造**
（`model_calls` 为空即表示「客户端没有模型轨迹」）。客户端追踪在发之前和入库时
都按后台配置的同一套规则脱敏。

两端的 `trace_id` 是同一个值：客户端把自己的 id 放进 `X-Trace-Id` 请求头调
`/v1/chat`，后台在响应头 `X-Trace-Id` 原样回传。

事件字段与隐私规则见 [docs/telemetry.md](telemetry.md)。

### 运行日志回传 `POST /v1/logs`

客户端把**运行日志 / 错误日志 / 关键操作事件**按批推到这里，服务端逐条落盘
`received-logs.jsonl`（与事件同一个目录，`SANXIAOYAO_RECEIVED_EVENT_DIR` 可改）。

**什么时候发**：与追踪同一条规则——只要后台地址非空（`trace_upload` 配置）就
自动上传，不需要用户另外开关；游客端 / 商家端 / 客服端启动时由各自的
`telemetry::set_upload` 接上，界面文件不用动。

请求体（客户端每批最多 200 条，`app`/`ts`/`session_id` 由客户端补齐）：

```json
{
  "logs": [
    {
      "app": "visitor",
      "level": "error",
      "channel": "模型调用",
      "message": "模型调用失败：HTTP 401 key 失效",
      "ts": 1764672002000,
      "session_id": "sess-…",
      "site": "visitor-main",
      "app_version": "0.1.0"
    }
  ]
}
```

- `level`：`debug` / `info` / `warning` / `error`（客户端 `applog` 的级别直传）。
- `channel`：写日志的模块（如 `模型调用`、`追踪`、`上报`），方便在后台按频道筛。
- `message`：正文，**不截断**；用户问题与模型返回的原文会在这里出现（要求看
  故障原文），只对密钥 / 手机号等做打码，规则见下文「打码字段」。
- `trace_id`（可选）：这条日志属于哪次提问。服务端处理 `/v1/chat` 时给自己那条
  提问日志自动打上，后台就能按 `trace_id` 把「这条提问的日志」和「这条提问的追踪」
  串成一根线；不在这条链路上的普通日志不带该字段。

响应：

```json
{ "accepted": n, "by_app": {"visitor": 2}, "by_level": {"error": 1}, "request_id": "…", "stored_path": "…\\received-logs.jsonl" }
```

落盘失败返回 `500`（客户端把这一批留在 `pending-logs.jsonl` 里，网络恢复后按
1/2/4/8/16 秒退避重传，**不因为传不上去就吞日志**）。请求体不是合法 JSON → `400`。

**客户端队列语义（磁盘优先，发成功才出队）**：每条日志先落
`pending-logs.jsonl`（与 `pending-events.jsonl` 同目录，`SANXIAOYAO_EVENT_DIR` 可改），
后台回 `code=0` 才从队头移走。网络中断 / 后台没起来 / 进程被杀，这批日志**原样留在
磁盘上**，下一次启动或补传线程（每 30 秒一拍）继续发；只有真的传成功才出队，不存在
「发送途中丢一批」的窗口。超上限（20000 行）时丢最旧的，且**先落盘再丢**。
本地 `.log` 文件同时照写一份（用户自己也能看），两处冗余。

每行落盘格式：

```json
{"received_ms":1764672002100,"request_id":"req-…","log":{ "...客户端原始日志..." }}
```

后台查看：`GET /admin/logs`（需管理员/客服 token，最新优先）：

| 参数 | 含义 |
| --- | --- |
| `app` | 只看某个端：`visitor` / `merchant` / `support` / `server` |
| `level` | 最低级别，只看该级别及以上（`warning` = warning + error） |
| `q` | 关键字，匹配频道 / 正文 / 端 |
| `trace_id` | 只看某一次提问的日志（与 `/admin/traces/{trace_id}` 的 id 同一个） |
| `since_ms` / `until_ms` | 时间范围（UTC 毫秒，含端点） |
| `limit` | 最多返回多少条（默认 500，上限 5000） |

后台界面「日志 / 轨迹」页同样是这几个筛选项（时间 / 端 / trace_id / 关键字 / 最低级别；
「时间」可选 全部 / 近 10 分钟 / 近 1 小时 / 今天，换算成 `since_ms`），
点任意一行展开详情：日志正文、`trace_id`、「只看这次提问的日志」按钮，以及该行的
**完整原文 JSON**。模型侧的**原始请求 / 原始响应**在「全链路追踪」详情里每条模型调用
下按「原始请求（JSON，密钥已打码）」「原始响应（JSON，密钥已打码）」折叠展示。

返回 `{items, count, scanned, stored_path}`，每条 item 是
`{ts, received_ms, app, level, channel, message, session_id, request_id, trace_id?}`。
后台界面「日志 / 轨迹」用的就是这个函数（`admin_api::query_received_logs`），
界面和接口看到的完全一样。

### 打码字段（只打码这几类，其余原文保留）

上传前统一跑 `telemetry::redact`；**用户问题原文、模型返回原文、system 提示词
全文一律完整保留**，只替换下面这些命中模式（替换成 `[secret]` / 手机号等掩码）：

| 类型 | 命中的样子 |
| --- | --- |
| 手机号 | 11 位、1 开头、第二位 3–9 |
| 身份证 | 18 位或 15 位 |
| 经纬度 | 2–3 位整数 + 4 位以上小数 |
| 模型密钥 | `sk-…` / 32 位以上十六进制串 |
| Bearer 令牌 | `Bearer <值>` 后面的值 |
| 键值令牌 | `api_key=` / `apikey:` / `token=` / `password=` / `secret=` 等键后面的值（键名保留） |
| 请求头令牌 | `Authorization` / `X-App-Token` / `X-Admin-Token` 后面的值（头名保留） |

管理员密码单独处理：后台接口返回的密码字段永远是掩码，日志里不会出现明文。


---

## 3.5 客服上下文（第 16~21 项）

### 鉴权（与商家账号权限隔离）

- 客服账号存在后台内存的账号表里（`infrastructure/src/support.rs`），密码只保存
  **PBKDF2-SHA256（20000 轮）哈希**，格式 `pbkdf2-sha256$<rounds>$<salt>$<hex>`；
  密码明文不进库、不进日志、不进错误 `message`。
- `POST /v1/support/login` 成功返回 **不透明 token**（64 位十六进制，内存态，12 小时有效）；
  登录失败统一返回 `401` / `40102`（不区分「账号不存在」与「密码错」）。
- 客服管理端点（`/support/pending`、`/support/mine`、`/support/{id}`、`/support/claim`、
  `/support/{id}/reply`、`/support/{id}/close`）必须带 **`X-Support-Token: <token>`**
  （或 `Authorization: Bearer <token>`）；缺失 / 无效 → `401` / `40103`。
  `X-App-Token` 仍然照常需要（两层鉴权叠加）。
- 客服 token 拿不到任何商家管理端点权限；商家 token 也拿不到客服端点。

演示账号：`kefu` / `sanxiao123`（**正式上线前必须换掉**，见第 6 节）。

### 会话状态机（唯一真源：`api_contract::SessionState`）

四个状态：`bot`（机器人）→ `waiting_human`（排队等人工）→ `human`（人工接待中）→ `closed`（结束）。

| 迁移 | 触发端点 | 是否合法 |
| --- | --- | --- |
| `bot → waiting_human` | `POST /support/request` | ✅（记 `handoff_to_human_requested`） |
| `waiting_human → human` | `POST /support/claim` | ✅（记 `handoff_accepted`） |
| `waiting_human → closed` | `POST /support/{id}/close` | ✅ |
| `human → closed` | `POST /support/{id}/close` | ✅ |
| `human → waiting_human` | 接单超时 / 客服离线自动回收 | ✅（记 `support_session_requeued`） |
| 其余一切迁移 | — | ❌ `409` / `40902`，错误 `message` 说明当前状态 |

**抢单互斥**：`claim` 的「查状态 + 写 assigned_to」在同一次锁持有内完成
（条件更新语义）。两个客服同时抢同一会话，只有一个拿到 `200`，
另一个拿到 `409` / `40903`。
**超时回收**：`human` 会话超过 5 分钟没有任何客服活动，或接单客服已离线（token 失效），
在下一次 `GET /support/pending` 时自动退回 `waiting_human`（`assigned_to` 清空），
不会卡死。

### 请求 / 响应

`POST /v1/support/login`

```json
{ "username": "kefu", "password": "sanxiao123" }
```

`data`：

```json
{ "token": "a1b2…（64 hex）", "username": "kefu", "display_name": "演示客服", "role": "support" }
```

`POST /v1/support/request`（游客 / 商家转人工）

```json
{
  "session_key": "sess-1764672000",
  "shop_id": "shop-...",
  "channel": "visitor",
  "visitor_pseudo": "dev-...（匿名设备标识，绝不含手机号 / 姓名）",
  "message": "我要找人工"
}
```

`data` = `SupportSessionView`：

```json
{
  "session_id": "sess-1764672000",
  "state": "waiting_human",
  "shop_id": "shop-...",
  "assigned_to": null,
  "ticket_id": "t-1764672000123",
  "created_ms": 1764672000000,
  "updated_ms": 1764672000000
}
```

`GET /v1/support/pending` → `data` 是数组，**按 `wait_ms` 倒序**（等最久的在前）：

```json
[{
  "session_id": "sess-1764672000",
  "visitor_pseudo": "dev-...",
  "wait_ms": 42000,
  "last_message_summary": "我要找人工",
  "shop_id": "shop-...",
  "shop_name": "衢州老字号",
  "state": "waiting_human",
  "created_ms": 1764672000000
}]
```

`last_message_summary` 最多 40 字（超出截断加 `…`）。

`GET /v1/support/{session_id}` → `SupportConversationView`（客服端对话界面用）：

```json
{
  "session_id": "sess-1764672000",
  "state": "human",
  "shop_id": "shop-...",
  "visitor_pseudo": "dev-...",
  "visitor_summary": "我要找人工",
  "assigned_to": "kefu",
  "replies": [ { "session_id": "sess-1764672000", "seq": 1, "text": "您好，我是人工客服", "created_ms": 1764672005000 } ],
  "next_after": 1
}
```

> 后台**不保存游客聊天原文**（隐私约束），客服端只能看到「游客最近一条消息摘要」
> 与自己发出的回复。

`POST /v1/support/claim` 请求体 `{ "session_id": "sess-..." }` → `SupportSessionView`

`POST /v1/support/{session_id}/reply` 请求体 `{ "text": "您好…" }` → `data`：

```json
{ "session_id": "sess-...", "seq": 1, "text": "您好…", "created_ms": 1764672005000 }
```

空 `text` → `400` / `40001`；会话不属于当前客服 → `403` / `40302`；
状态不是 `human` → `409` / `40902`。

`POST /v1/support/{session_id}/close` → `SupportSessionView`（`state = closed`）

`GET /v1/visitor/messages?session_key=sess-...&after=0`（游客端轮询，增量）：

```json
{
  "session_id": "sess-...",
  "state": "human",
  "messages": [ { "session_id": "sess-...", "seq": 1, "text": "您好…", "created_ms": 1764672005000 } ],
  "next_after": 1
}
```

`messages` 只含**人工客服**发的（不含 bot 回答）；`after` 传上次的 `next_after`，
只返回 `seq > after` 的，不重复刷屏。

---

### 商家上下文（单商家自营，旁路挂接）

商家端是「一个老板守一家店」的单人视图：不排队、不抢单、不切号，也不使用客服账号体系。
所以 `/merchant/...` 这组端点**只带 `X-App-Token`**，按 `shop_id` 取本店数据：

* **额度** `GET /v1/merchant/quota?shop_id=<本店>` → `{plan_id, plan_name, quota_total, quota_used, quota_remaining}`。
  额度**按店记**：每家店各有一份「已用」，A 店打满不影响 B 店；套餐总量是平台级的，各店同一上限。
  数字全部由服务端 `BillingStore` 现算，前端一个都不写死。
* **小妖** `GET|PUT /v1/merchant/shops/{shop_id}/monster` → `{shop_id, monster, monster_name, options:[{id,name}]}`。
  PUT 请求体 `{ "monster": "dujiao|baibu|yaguai" }`，写回 `Shop` 聚合并同步店铺标识；
  不认识的小妖 → `400` / `code=40001`。
* **会话** `GET|POST /v1/merchant/shops/{shop_id}/session`。会话键由店铺派生（`shop-{shop_id}`），
  状态仍是客服侧同一套 `SessionState`：`bot`（自动回复中）→ `waiting_human`（转人工中）
  → `human`（人工回复中）→ `closed`。POST 即「转人工」，请求体 `{shop_id, message, client_ts}`。
* **回复** `POST /v1/merchant/shops/{shop_id}/reply` 请求体 `{ "text": "..." }`。
  第一次回复自动完成 `waiting_human → human`，之后统一追加；空文本 → `400` / `code=40001`。
* **自动回复记录** `GET /v1/merchant/shops/{shop_id}/auto-replies?limit=` →
  `[ConsultationRecord]`（按 `shop_id` 过滤，不分游客问还是商家自测问，最近优先），
  商家借此看到小妖实际答了什么，而不只是人工回复。

这组端点复用统一外壳、统一错误码与会话状态机，不改动 `SupportStore` / `BillingStore` 既有语义，
也不进游客白名单（游客调用面仍是 §4.1 那 5 条）。

## 3.6 计费上下文（第 22~26 项，mock 支付）

### 套餐与额度

| 套餐 | `plan_id` | 额度上限（次） | 价格（整数分） |
| --- | --- | --- | --- |
| 免费 | `free` | 20 | 0 |
| 专业 | `pro` | 2000 | 9900（= 99.00 元） |

- 用量在**服务端**（`BillingStore`），**按店分开记账**（键是 `shop_id`；没带店铺的请求落「未绑定」那一格）。
  `GET /v1/quota?shop_id=` 按调用身份返回不同视图：
  游客端 / 商家端（只有 `X-App-Token`）拿 `{ "remaining": 17 }`；客服 token 才拿到
  含 `plan_id` / `quota_total` / `quota_used` 的完整管理视图。
- 每次 `POST /v1/chat` 先扣一次额度；用尽 → **`402` / `40201`**。错误 body 的
  `message` 对游客端只给一句人话（「今天的免费次数用完了，明天再来吧」），
  不拼接 `code=`。
- 游客端页面只显示「今天还能问 N 次 / 今天的免费次数用完了」，**不出现**套餐名、
  总额度、已用计数、升级引导；用尽那一帧把文字变红并写一条 `quota_exhausted`
  事件（本地 jsonl，不回显界面）。收到 402 时聊天区给一句人话提示，**不会**悄悄
  改用离线知识库绕过计费。
- 套餐 / 计费管理（`/v1/plans`、`/v1/billing/*`、`/v1/quota/consume`）**全部需要
  客服 token**；游客端程序里连这些调用入口都没有（见下文「游客端接口白名单」）。
- **全系统金额只用整数分**（`amount_cents: i64`），任何地方都不出现浮点元。

`GET /v1/plans?shop_id=` → `[PlanView]`（`quota_used` 是该店已用）：

```json
[
  { "plan_id": "free", "name": "免费版", "quota_total": 20, "quota_used": 3, "quota_remaining": 17, "price_cents": 0 },
  { "plan_id": "pro",  "name": "专业版", "quota_total": 2000, "quota_used": 0, "quota_remaining": 2000, "price_cents": 9900 }
]
```

`GET /v1/quota`（游客 / 商家，`shop_id` 缺省 = 未绑定那一格）→ `{ "remaining": 17 }`

`GET /v1/quota`（带客服 token）→ `{ "plan_id": "free", "quota_total": 20, "quota_used": 3, "quota_remaining": 17 }`

### 订单状态机

`pending` → `paid` → `refunded`（预留）；`pending` → `cancelled`。

| 迁移 | 端点 | 说明 |
| --- | --- | --- |
| （新建）→ `pending` | `POST /billing/orders` | 订单号 `ord-<毫秒>-<序号>` |
| `pending → paid` | `POST /billing/orders/{id}/mock-pay` | **幂等**：重复调用只入账一次 |
| `pending → cancelled` | `POST /billing/orders/{id}/cancel` | |
| `pending → failed` | `POST /billing/orders/{id}/mock-fail` | 记 `order_failed` |
| 其他 | — | `409` / `40904` |

`POST /v1/billing/orders`

```json
{ "plan_id": "pro", "amount_cents": null }
```

`amount_cents` 省略时取套餐定价；显式给了必须是正整数，否则 `400` / `40005`。
`plan_id` 不认识 → `400` / `40004`。
`data` = `OrderView`：

```json
{
  "order_id": "ord-1764672000123-1",
  "plan_id": "pro",
  "amount_cents": 9900,
  "status": "pending",
  "created_ms": 1764672000123,
  "paid_ms": null,
  "refunded_ms": null,
  "credited": false
}
```

`POST /v1/billing/orders/{id}/mock-pay` → 同一个 `OrderView`，第一次调用后
`status = paid`、`paid_ms` 非空、`credited = true`，并**原子**把套餐切成该订单的套餐、
重置用量（支付回调与额度入账在同一把锁内完成；入账失败不会把订单标成 `paid`）。
连续调用三次：第一次 `credited=true`，第二次 / 第三次返回同样的订单且 `credited=true`、
用量**不再重复增加**（幂等）。

> ⚠️ **`mock-pay` / `mock-fail` 仅演示用，不接真钱、不接第三方支付 SDK。
> 上线前必须删除这两个端点，或加开关默认关闭。**

`POST /v1/billing/orders/{id}/cancel` → `OrderView`（`status = cancelled`）；
已 `paid` 的订单取消 → `409` / `40904`。

计费事件：`order_created` / `order_paid` / `order_failed` / `quota_exhausted` / `plan_changed`，
字段沿用统一格式，金额一律整数分（见 `docs/telemetry.md`）。

---

## 4. 版本策略（不兼容变更要升版本）

1. **`/v1` 内只做兼容性演进**：新增字段、新增端点、放宽校验都允许；
   客户端必须忽略不认识的字段。
2. **任何不兼容变更**（删字段、改类型、改语义、改错误码含义）→ 必须新开 `/v2/...`，
   旧 `/v1` 至少保留一个发布周期（码级：`business_routes()` 再挂一次 `/v2`）。
3. 错误码只增不改：废弃的码保留常量，标注「已废弃」，不复用。
4. 升级版本时同步改三处：本文档、`api_contract.rs` 的 `API_VERSION`、
   服务端 `router_with_state()` 的 `nest` 列表。

---

## 4.1 游客端接口白名单（visitor）

游客端程序（`visitor/`）只用 [`VisitorClient`](../infrastructure/src/http_client.rs)，
方法只有下面 5 个，别的一概没有调用面：

| 方法 | 路径 | 鉴权 | 用途 |
| --- | --- | --- | --- |
| `quick_ping` | `GET /v1/ping` | `X-App-Token` | 在线指示灯 |
| `chat` / `chat_with_trace` | `POST /v1/chat` | `X-App-Token`（`chat_with_trace` 另带 `X-Trace-Id`） | 问答；后者只是同一个端点 + 一个请求头 |
| `support_request` | `POST /v1/support/request` | `X-App-Token` | 转人工 |
| `visitor_messages` | `GET /v1/visitor/messages` | `X-App-Token` | 增量拉人工回复 |
| `quota` | `GET /v1/quota` | `X-App-Token` | 只剩 `{remaining}` |

不在白名单里的东西：客服工作台（`/v1/support/pending|claim|reply|close|mine`）、
计费管理（`/v1/plans`、`/v1/quota/consume`、`/v1/billing/*`）、商家管理
（`/v1/shops*`、`/v1/report*`、`/v1/stats*`、`/v1/logs*`）、健康检查 `/healthz`。
**`/v1/events` 也刻意不在白名单里**：客户端追踪的上传通道在
`infrastructure/src/telemetry/uploader.rs`（`send_batch_with_trace` / `post_envelope`），
不经过 `VisitorClient`；要放开必须同时改白名单常量和
`visitor_surface_equals_whitelist` 测试，是一次有意的策略变更，不能顺手加。

这些**服务端同样会拒**：管理端点缺客服 token 返回 `401 / 40103`，`/healthz` 非本机
一律 404。测试用例 `visitor_token_cannot_reach_admin_endpoints`
（`infrastructure/tests/support_billing.rs`）逐条打了一遍。

---

## 5. 契约测试（在 GitHub Actions 上真跑）

`infrastructure/tests/api_contract.rs`（`--features http-server`）会真起一个
axum 服务、绑真实本地端口、用真 HTTP 请求验证：

- `/healthz` 只对本机回环开放且带统一外壳（远端 404）；
- `/v1/...` 与 `/api/...` 两个前缀都能用；
- 鉴权失败 → 401 且 `code=40101`；
- 不存在的路径 → 404 且 `code=40401`；
- 转人工往返 + 事件上报落到 `data`；
- 端口被占用时给可读错误、不 panic。

`infrastructure/tests/support_billing.rs`（同样 `--features http-server`）另起真服务覆盖：

- 客服登录鉴权（错密码 / 无 token / 假 token）；
- 抢单互斥（两个客服抢同一会话只有一个成功）；
- 非法状态迁移被拒（确定错误码）；
- mock 支付幂等（连打三次只入账一次）；
- 额度用尽返回 `40201`；
- 全链路「游客转人工 → 客服看见 → 回复 → 游客收到」；
- 游客端（只有 `X-App-Token`）打客服 / 计费管理端点一律 401（`visitor_token_cannot_reach_admin_endpoints`）；
- 游客端 `/v1/quota` 只有 `{remaining}`，不含套餐标识与内部计数。

```powershell
cargo test -p sanguai-infrastructure --test support_billing --features http-server
```

运行命令（CI 里执行，勿在本地跑编译）：

```powershell
cargo test -p sanguai-infrastructure --test api_contract --features http-server
```

---

## 6. 上线前必须处理的演示项

| 项目 | 现状 | 上线前 |
| --- | --- | --- |
| 客服演示账号 `kefu` / `sanxiao123` | 硬编码在 `support.rs` | 换成真实账号管理，删除硬编码 |
| `mock-pay` / `mock-fail` | 需客服 token；无独立开关，直接可用 | 删除或加开关（默认关） |
| 客服 token | 内存态，进程重启失效 | 换成持久化会话 / 刷新机制 |
| 套餐额度 | 内存态 | 落库 + 计费对账 |
