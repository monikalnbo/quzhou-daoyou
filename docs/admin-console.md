# 后台管理控制台使用说明

这份文档对应三件事：**怎么启动、文件在哪、出问题怎么查**。所有端口都是本机回环，
不对外开放。

## 1. 启动

### 后台（Rust，必装）

1. 解压 `SanXiaoYao-Windows.zip`，进 `server/` 文件夹；
2. 双击 `sanguai-server.exe`（或命令行运行）。Windows 会问防火墙，选「允许」；
3. 打开浏览器访问 <http://127.0.0.1:8642/healthz>，看到 `{"status":"ok"...}` 就是起来了；
4. 界面里点「后台管理」，用管理员账号登录。

管理员账号固定 `admin`；密码按这个顺序取：

1. 环境变量 `SANGUAI_ADMIN_PASSWORD`（≥ 6 位）；
2. 程序同目录（或当前目录）的 `admin_password.txt`，第一行非空内容；
3. 都没有就用演示默认 `admin123`——**正式使用请在「账号」页改掉**。

密码写进代码里的情况不存在；演示默认值只是让你第一次能进得去。

### Python 控制层（可选，但推荐）

1. 解压 `SanXiaoYao-ControlLayer`，得到 `sanguai-control.exe`；
2. 双击 `sanguai-control.exe`（或命令行运行）。第一次会在同目录生成 `config.json`，
   并打印管理 token；
3. 访问 <http://127.0.0.1:8650/healthz>，`status: ok` 即为启动成功；
4. 回后台「集中端点」页，确认「启用 Python 控制层」已勾选、地址是
   `http://127.0.0.1:8650`，保存。

之后模型调用就由控制层负责路由 / 限流 / 重试 / 统计；控制层没起来时后台自动回退到
内置路由，聊天不会中断（「集中端点」页会显示控制层状态）。

## 2. 端口与文件位置

| 东西 | 默认位置 |
| --- | --- |
| Rust 后台端口 | `8642`，环境变量 `SANGUAI_PORT` 可改 |
| Python 控制层端口 | `8650`，`--port` 或 `config.json` 的 `port` |
| 后台配置库（模型来源 / 路由 / 人设 / 端点 / 审计） | 后台可执行文件旁的 `sanguai_admin_db/` |
| 业务数据（额度 / 套餐 / 转人工） | 后台同目录的 sled 数据目录 |
| 控制层配置 | `sanguai-control.exe` 同目录的 `config.json` |
| 管理员密码文件（可选） | 后台 exe 同目录或当前目录的 `admin_password.txt` |
| 日志 | 控制台输出；Rust 后台同时写运行日志文件 |
| 全链路追踪（热数据） | 后台同目录 `logs/traces/traces-<日期>-<序号>.jsonl`（目录可在「全链路追踪」页改） |
| 全链路追踪（归档） | 默认 `logs/traces/archive/archive-<日期>-<序号>.jsonl`，只留 warning 及以上 |
| 最近一次清理报告 | `logs/traces/cleanup-report.json`（后台「最近一次清理」卡片同源） |

模型地址、模型名、API Key、倍率、并发、超时、重试、冷却、排队上限**全部在「模型来源」
页改**，支持逗号外的 JSON 导入导出；填错的 JSON 会当场报错，线上生效值不动。

## 3. 三个常见故障

### 3.1 浏览器打不开后台

- 地址是不是 `http://127.0.0.1:8642`（不是 `https`，没有 `www`）；
- 命令行窗口还开着吗？关掉窗口进程就退了；
- 先访问 `/healthz`：能返回 JSON 说明只是页面问题，返回不了说明进程没起来；
- 换过 `SANGUAI_PORT` 的话，端口就不是 8642 了。

### 3.2 端口被占（启动报「端口 8642 已被占用」）

- Windows：`netstat -ano | findstr :8642` 找到 PID，再到任务管理器结束；
- 或者换个端口：`set SANGUAI_PORT=8652` 后重新启动；
- 控制层同理：`sanguai-control.exe --port 8651`，并在后台「集中端点」里把地址一起改掉。
- 后台遇到端口占用会给中文提示并正常退出，不会闪退报错栈。

### 3.3 Python 控制层没起来

- 后台「集中端点」页的控制层状态会显示 `unreachable`，此时模型调用走内置路由，
  不影响用户聊天；
- 检查 `sanguai-control.exe` 那个窗口是否还在；单独访问
  <http://127.0.0.1:8650/healthz>；
- 常见原因：端口被占（见上）、`config.json` 被改坏（改名后重启会重新生成）、
  安全软件拦了 exe（加白名单）；
- 暂时不想用它：把「启用 Python 控制层」取消勾选并保存即可。

## 4. 验收接口（可复现）

```bash
# 登录拿 token
curl -s -X POST http://127.0.0.1:8642/v1/admin/login \
  -H "X-App-Token: sanguai-demo" -H "Content-Type: application/json" \
  -d '{"username":"admin","password":"admin123"}'

# 看模型来源（密钥一定是打码的）
curl -s http://127.0.0.1:8642/v1/admin/models \
  -H "X-App-Token: sanguai-demo" -H "X-Admin-Token: <上一步的 token>"

# 改额度后，商家端拉到的就是新值（额度按店记，shop_id 指定改哪家店）
curl -s -X PUT "http://127.0.0.1:8642/v1/admin/quota?shop_id=techang" \
  -H "X-App-Token: sanguai-demo" -H "X-Admin-Token: <token>" \
  -H "Content-Type: application/json" -d '{"quota_used":3,"quota_total":9}'
curl -s "http://127.0.0.1:8642/v1/merchant/quota?shop_id=techang" -H "X-App-Token: sanguai-demo"
```

完整接口清单见 `docs/api-contract.md` 第 3 节（`/admin/*` 段）。

### 4.1 日志保留与归档（10 天热数据）

- **热数据默认留 10 天**：10 天内全字段可查、可导出；天数在「全链路追踪」页改，保存后立即生效。
- **满期只降级不删光**：满 10 天的记录里，`warning` / `error` 写进归档目录长期留着当故障线索，
  `info` / `debug` 清掉。每条记录写入时就带级别（`debug` / `info` / `warning` / `error`），
  模型调用失败、超时、解析异常、回传失败一律 warning 或以上。
- **清理可解释**：每轮清理写一条报告（`cleanup-report.json`），后台「最近一次清理」卡片显示
  清了多少条、留了多少条、按什么时间切点清的。清理按 `prune_every_hours`（默认 24 小时）
  定时跑，跑失败只记一条 warning，不影响主进程。
- **磁盘兜底**：归档单独放 `archive/`，体积超过 `archive_max_bytes`（默认 512 MB）就删最老的归档；
  到上限 90% 就在后台标红告警。宁可先清最老的 info，也不把磁盘写满。

```bash
# 手动清一轮（返回报告：清了多少 / 留了多少 / 切点）
curl -s -X POST http://127.0.0.1:8642/v1/admin/traces/prune \
  -H "X-App-Token: sanguai-demo" -H "X-Admin-Token: <token>"

# 只看 warning 及以上（含归档）
curl -s "http://127.0.0.1:8642/v1/admin/traces?level=warning&archive=1" \
  -H "X-App-Token: sanguai-demo" -H "X-Admin-Token: <token>"
```

### 4.2 「日志 / 轨迹」视图（哪一段断了先看这里）

后台左侧导航 **「日志 / 轨迹」**：

- **运行日志**：各端（游客端 / 商家端 / 客服端 / 服务端）回传的本地运行日志，
  按时间倒序。可按 **端**、**最低级别**、**关键字** 筛；`error` 标红、`warning` 标橙。
  这一页和 `GET /admin/logs` 用同一个函数，界面与接口看到的一样。
- **全链路追踪**：同一个 trace_id 的完整时间线——用户问题原文、模型请求（system
  提示词 / 用户消息）、模型返回原文、reasoning、token、耗时、模型地址、失败原因。
  详情面板顶部会先写 **「分段：xxx」** 和一句人话提示，并列出 **端侧检查点**。

**为什么分两页**：日志回答「端有没有发出、发出后哪一步报错」；追踪回答「这一次
提问从哪个端发到模型再回来，整条线长什么样」。两者都用同一个 trace_id / 同一个
`received-logs.jsonl` 目录，可以互相对照。

#### 故障分段与五个环节一一对应

排查时先看追踪详情顶部的 `分段`，它对应链路里的一个环节：

| 环节 | 分段值 | 典型现象 |
| --- | --- | --- |
| 端侧发起 | `client_send` | 该端**一条日志都没有**（上传开关没开 / 端被关） |
| 网络传输 | `client_send` | 有「请求发起」但没有「收到回答」，且服务端没收到；本机断网 / 地址配错 |
| 后台接收 | `control_route` | 请求到了服务端，但控制层没路由成功 |
| 模型调用 | `model_key` / `model_limit` / `model_timeout` / `model_error` | `HTTP 401` / `429` / 超时 / 其它 4xx、5xx |
| 回复渲染 | `render_reply` | 模型已经答出来（`model_calls` 全成功、回答非空），但服务端返回失败、回答没交回给端 |

正常为 `ok`；服务端追踪写不进盘是 `server_store`；证据不足为 `unknown`。
`FAULT_SEGMENTS`（见 `infrastructure/src/trace.rs`）就是这份对照表，`classify_fault`
的单元测试逐段覆盖，改分段名时两处要一起改。

#### 用接口查（可复现）

```bash
# 最近 100 条 visitor 端的 warning 及以上日志
curl -s "http://127.0.0.1:8642/v1/admin/logs?app=visitor&level=warning&limit=100" \
  -H "X-App-Token: sanguai-demo" -H "X-Admin-Token: <token>"

# 只看某次故障的 trace（完整时间线 + 分段）
curl -s "http://127.0.0.1:8642/v1/admin/traces/<trace_id>" \
  -H "X-App-Token: sanguai-demo" -H "X-Admin-Token: <token>"
```

落盘位置（服务端）：`<server exe 同目录>/logs/received-logs.jsonl`（每行
`{received_ms, request_id, log}`），可用环境变量 `SANXIAOYAO_RECEIVED_EVENT_DIR`
改到别的目录。客户端待传队列在客户端本机 `logs/pending-logs.jsonl`。
