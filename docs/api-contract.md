# 三小妖上岗 · 统一 API 契约（唯一文档真源）

本文档是三端（`visitor/` 游客、`merchant/` 商家、`server/` 后台）所有 HTTP 调用的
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
| 鉴权 | 除 `/healthz` 外，全部请求必须带请求头 `X-App-Token: <app_token>`；不对返回 401 |
| 请求 id | 每个请求由服务端现场生成 `request_id`：写进响应头 `X-Request-Id`、响应体 `request_id`、后台日志 |
| 端口 | 默认 `8642`（代码唯一默认值 `SERVER_PORT`），可用环境变量 `SANGUAI_PORT` 覆盖（纯数字才认）；监听 `0.0.0.0:<port>` |
| 保留字段 | `code` / `message` / `data` / `request_id` 为外壳保留字段，业务数据只能放在 `data` 里 |

### 端口配置与启动失败

- 默认端口只有一个来源：`infrastructure/src/lib.rs` 的 `SERVER_PORT`，
  经 `http_server::resolve_port()` 解析（`SANGUAI_PORT` > 默认值）。
- 端口被占用时**不 panic**，返回一行中文错误：
  `端口已被占用：0.0.0.0:8642 已经有程序在监听。请关掉占用者，或设环境变量 SANGUAI_PORT 换一个端口。`
- 无权限绑定低端口时同样给中文提示（见 `bind_error_text()`）。

### 健康检查 `GET /healthz`（无需鉴权）

```json
{
  "code": 0,
  "message": "ok",
  "data": { "ok": true, "service": "sanguai-server", "version": "v1", "shops": 3 },
  "request_id": "req-1764672000000-0000"
}
```

（与所有端点一样包在统一外壳里；`data` 里才是探活信息。）
`/healthz` **不带** `X-App-Token` 要求，供反向代理 / 桌面端「在线」指示灯 / CI 冒烟测试用。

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
| POST | `/events` | 埋点批量上报 | `{accepted: n}` |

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

服务端只做解析、计数并写一行日志，返回 `{ "accepted": n }`。
请求体不是合法 JSON → `400` / `code=40001`。
事件字段与隐私规则见 [docs/telemetry.md](telemetry.md)。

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

## 5. 契约测试（在 GitHub Actions 上真跑）

`infrastructure/tests/api_contract.rs`（`--features http-server`）会真起一个
axum 服务、绑真实本地端口、用真 HTTP 请求验证：

- `/healthz` 免鉴权且带统一外壳；
- `/v1/...` 与 `/api/...` 两个前缀都能用；
- 鉴权失败 → 401 且 `code=40101`；
- 不存在的路径 → 404 且 `code=40401`；
- 转人工往返 + 事件上报落到 `data`；
- 端口被占用时给可读错误、不 panic。

运行命令（CI 里执行，勿在本地跑编译）：

```powershell
cargo test -p sanguai-infrastructure --test api_contract --features http-server
```
