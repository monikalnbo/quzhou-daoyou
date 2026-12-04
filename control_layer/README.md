# 控制层（Python）

《三小妖上岗》的「模型调用 / 路由 / 限流 / 统计」都收在这一层。它只用 Python 标准库，
自带 HTTP 服务，不装任何第三方包就能跑；也可以在 Actions 里用 PyInstaller 打成单个 exe。

## 它管什么、不管什么

| 归 Python 控制层 | 仍留在 Rust |
| --- | --- |
| 调上游大模型（OpenAI 兼容 `/chat/completions`） | 三端界面（egui） |
| 按「小妖 → 来源 id → 别名 / 模型名 → 全局默认」选来源 | 业务调度：客服抢单、订单、额度落库、转人工 |
| 并发上限、排队上限、失败冷却、超时、重试 | 本地兜底回复（上游不可用时的离线文案） |
| 调用统计（总数 / 成功 / 失败 / 按来源 / 最近一次） | 审计日志、管理员密码、配置持久化（sled） |
| 配置校验、JSON 导入导出、自己的审计 | 对游客 / 商家 / 客服暴露的 `/v1` `/api` 接口 |

为什么调度不搬：抢单互斥、额度扣减这些是领域规则，已经在 `domain/`、`application/`
里被测试覆盖，搬过去等于重写。控制层用「旁路挂接」：Rust 的 `AdminRoutingGateway`
在「集中端点」里打开控制层后，把整次调用 `POST {control_layer_base}/v1/chat/completions`
交给它；控制层连不上就自动回退内置路由，不会让聊天挂掉。

## 怎么跑

```bash
python main.py                    # 默认 127.0.0.1:8650，配置写同目录 config.json
python main.py --port 8651        # 换端口
python main.py --config D:/data/config.json
python main.py --print-token      # 打印管理 token
python main.py --selftest         # CI 自检，不联网、不依赖 Rust
```

打包后的 exe 用法一样：`sanguai-control.exe --port 8650`。
双击 exe 不会弹窗口，是正常的（它是后台服务）；要停就关掉那个命令行窗口或 Ctrl+C。

默认端口：

| 服务 | 端口 | 说明 |
| --- | --- | --- |
| Rust 后台 | 8642 | `SANGUAI_PORT` 可改 |
| Python 控制层 | 8650 | `--port` 或配置里的 `port` 可改 |

## 通信方式

**本地 HTTP（回环地址）**，不用 stdin/stdout。原因：Rust 要并发调用、要能超时中断，
curl / 浏览器 / 后台界面也要能直接验证；stdin/stdout 只能一对一，一次卡住整条管道都卡。
所有监听默认 `127.0.0.1`，不对外网开放。

启动时生成管理 token 写进 `config.json` 的 `control_token`。改配置、看审计必须带
`X-Control-Token`；`/healthz`、`/info`、`/stats`、`/v1/chat/completions` 不需要。

## 接口

| 方法 | 路径 | 鉴权 | 作用 |
| --- | --- | --- | --- |
| GET | `/healthz` | 否 | 存活检查，附带 `rust_reachable` |
| GET | `/info` | 否 | 当前来源（密钥打码）、路由、统计 |
| GET | `/stats` | 否 | 调用统计 |
| POST | `/v1/chat/completions` | 否 | 模型调用（OpenAI 兼容） |
| GET | `/config` | 是 | 读配置（密钥打码） |
| PUT | `/config` | 是 | 整批替换配置（先校验后生效） |
| POST | `/config/import` | 是 | `{"json": "<配置文件全文>"}` 导入 |
| GET | `/audit` | 是 | 最近 200 条配置审计 |
| 其他 | `/v1/*`、`/api/*` | 透传 | 反向代理给 Rust 后台 |

`/v1/chat/completions` 请求示例（`metadata.monster` 决定用哪只小妖的来源）：

```json
{"messages":[{"role":"system","content":"你是..."},{"role":"user","content":"来份攻略"}],
 "metadata":{"monster":"xiaobai"}}
```

返回标准 `choices[0].message.content`，额外带 `_route.source_id` 方便排查。
失败码：`429`（并发满 / 冷却中）、`502`（上游失败且重试用尽）、`503`（没有可用来源）。

### 配置字段（`config.json`）

```json
{
  "listen_host": "127.0.0.1",
  "port": 8650,
  "rust_base": "http://127.0.0.1:8642",
  "app_token": "sanguai-demo",
  "control_token": "启动时自动生成",
  "sources": [{
    "id": "default", "name": "默认模型源",
    "base_url": "https://api.openai.com/v1", "api_key": "",
    "model": "gpt-4o-mini", "alias": "GPT-4o mini", "multiplier": 1.0,
    "concurrency": 4, "queue_limit": 8, "timeout_ms": 25000,
    "retries": 1, "cooldown_ms": 30000, "enabled": true
  }],
  "routing": {"default_source": "default", "monsters": {"xiaobai": "default"}},
  "personas": []
}
```

`api_key` 留空就不带 `Authorization` 头（自建代理常见）。配置文件里可以写密钥，
但**代码里不写死任何密钥**；界面上读取到的永远是打码值。

## 打包方式：选 onefile

Actions 里用 `pyinstaller --onefile`，产物是单个 `sanguai-control.exe`：

* 交付要求「自包含」，onefile 只有一个文件，拷给非技术同学最不容易丢东西；
* 代价是每次启动要先解压到临时目录，冷启动约 2~4 秒（onedir 更快，但会是一整个文件夹）。
  控制层是常驻服务，只启动一次，这几秒可以接受。

## 失败与退出

| 情况 | 表现 | 处理 |
| --- | --- | --- |
| 端口被占 | 启动打印「端口 8650 起不来」，退出码 3，不会抛异常栈 | `--port 8651`，或关掉占用进程 |
| 配置文件坏了 | `--config` 指向的文件不是合法 JSON 时启动失败 | 删掉/改名后重跑，会重新生成默认配置 |
| Rust 后台没起 | `/healthz` 仍 200，但 `rust_reachable: false`；`/v1/*` 透传返回 502 | 先起 Rust 后台；聊天本身仍可用（控制层直连模型） |
| Ctrl+C / 关窗口 | 打印「正在退出」，关闭监听并退出 0 | — |

## 自检

`python main.py --selftest` 会：起一个临时端口 → 打 `/healthz`（故意让 Rust 打不通，仍须 200）
→ 用非法配置 `{"sources": []}` 试写入（必须被拒且生效值不变）→ 检查密钥打码。
Actions 的 `control-layer` job 会分别对源码和 PyInstaller 产物各跑一次。
