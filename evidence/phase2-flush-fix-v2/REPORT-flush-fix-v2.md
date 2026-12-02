# 阶段 2 收口修复报告 v2：优雅停机丢写 + 数据层会话归属结论

> 基线：`phase2/integration-final` @ `5ca1ec8f62ee3df1af3fa9ec580be20929dfe378`
> 分支：`phase2/flush-fix-v2`（新建 ref，普通 push；未 force、未改动/删除任何既有远端 ref）
> 修复 commit：`d81464658aa109103d81666f56b9238b51b3caa4`
> 证据 commit：`00a430794cd6e7a6e83a8401c606b5b7e323add3`（其后只回写证据/报告，不再改源码）；分支 tip 与报告所在提交以 `git rev-parse origin/phase2/flush-fix-v2` 为准
> 独立克隆：`/root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/flush-fix-v2-clone/`
> 证据目录：同克隆内 `evidence/phase2-flush-fix-v2/`（本报告定稿副本也放这里）

## 0. 结论先行（含证据来源）

| 事项 | 结论 | 证据来源 |
| --- | --- | --- |
| 停服丢写（必须修） | 已修：二进制内置 SIGTERM/SIGINT 优雅停机，停接新请求后显式 `sled.flush()`，再退出 | 代码 + 本机 debug 实跑 |
| 同一脚本前后对照 | 修复前 **8/8 丢失**；修复后 **8/8 在库**，六字段逐条匹配 | 本机 debug 实跑（`10-*` / `11-*`） |
| 迁移幂等 | 未破坏：重启前后 8 个元信息字段逐字段一致 | 本机 debug 实跑（`12-e2e/21-idempotent-meta.json`） |
| 14 个单测 | 14 passed / 0 failed | 本机 debug 实跑（`13-unit-tests.log`） |
| 6 条端到端 | 全过，`FAIL_COUNT=0` | 本机 debug 实跑（`12-e2e-console.log`） |
| Windows release 构建 | 走 GitHub Actions `Build Windows`，真实 run 见 §8 | Actions（非本机） |
| 数据层问题 3（游客 shop_id） | 文档写的是「游客未绑定」设计，实测存在**三层缺口**；给出最小改动方案，未改产品行为 | 文档 + 代码 + 本机 probe |
| 数据层问题 4（切小妖复用会话） | 确认是实现如此（复用键不含 monster）；给出两种最小改法 | 代码 + 单测 + 本机 probe |

> **来源区分（硬要求）**：§1–§7、§9 的运行时结论全部来自**本机 debug 构建**（`cargo build -p sanguai-server`，dev profile；本机从未执行 `cargo build --release`，也未执行 `--workspace`）。§8 的构建/产物结论只来自 **GitHub Actions 真实 run**，run 未完成前不写任何结论。

---

## 1. 改了什么（4 个源码文件 + 锁文件）

修复范围**只有停机路径**：没有改任何业务写入路径、数据模型、键空间、HTTP 契约或迁移逻辑。

| 文件 | 改动 | 位置 |
| --- | --- | --- |
| `infrastructure/src/http_server.rs` | 新增 `ShutdownHook` trait / `NoopShutdown`；新增 `serve_with_shutdown_hook()`：`axum::serve(...).with_graceful_shutdown(shutdown_signal())` → 等优雅停机完成后调用 `hook.on_shutdown()` → 返回；`shutdown_signal()` 在 Unix 同时监听 SIGTERM 与 SIGINT，非 Unix 保持 `pending()`。原 `serve()` 签名保留并转调 | trait 在 26 行；`serve_with_shutdown_hook` 在 426 行 |
| `infrastructure/src/sled_store.rs` | 新增 `pub fn flush()`（824 行）显式 `self.db.flush()`；`#[cfg(feature = "http-server")] impl ShutdownHook for SledPlatformStore`：成功打印「后台数据库已显式 flush 完成」，失败打印错误但不 panic（保证进程仍能退出） | 824 行起 |
| `server/src/main.rs` | 把 `store` 作为 `Arc<dyn ShutdownHook>` 注入；headless 与 GUI 后台线程两条启动路径都改走 `serve_with_shutdown_hook` | 42–67 行 |
| `infrastructure/Cargo.toml` | tokio features 增加 `signal`（无新增第三方包） | 22 行 |
| `Cargo.lock` | 同步登记 `signal-hook-registry 1.4.8`（该包原本就在锁文件里，仅补 feature 依赖边） | — |

合计 `5 files changed, 84 insertions(+), 6 deletions(-)`；完整补丁：`evidence/phase2-flush-fix-v2/01-flush-fix.patch`。

**为什么能修好**：sled 0.34 平时约 500ms 异步 flush，原代码进程收到 SIGTERM 直接退出，最后一段写入没落盘。现在进程自己捕获信号 → 停接新连接、等在途请求结束 → 显式 flush 并等待完成 → 再退出。**不依赖任何外部 sleep**。

**停机日志（修复后实测，每次停服都完整四行）**：
```text
sanguai-server 监听 0.0.0.0:8642
sanguai-server 已停止接收请求，正在落盘数据…
后台数据库已显式 flush 完成
sanguai-server 数据已落盘，退出。
```

---

## 2. 成功长什么样：同一脚本、同一份数据，修复前 vs 修复后

脚本：`evidence/phase2-flush-fix-v2/run-flush-repro.sh`（同一份脚本两次运行）：
预置阶段 1 形状库（`seedlegacy`，3 条旧记录）→ 启动 debug server → 用 `mvt write-burst` 写 8 条咨询 → **立即 SIGTERM（没有任何 sleep）**，最多等 15s，超时才 SIGKILL 并如实记 `TIMEOUT` → 两个进程都退出后 `readmeta` 读库 → 重启 → `verify-after-restart` 逐条比对。

| 指标 | 修复前（baseline `5057457c…`） | 修复后（fixed `ba4deb8f…`） |
| --- | --- | --- |
| 写入后进程内视图 | 3 → 11 条（8 条都被 API 接受） | 3 → 11 条 |
| SIGTERM 后退出耗时 | 114 ms（未做收尾） | 140 ms（收尾含 flush） |
| 停服后库内 `p2_logs` | **3**（预置值，8 条全丢） | **11**（8 条全在） |
| 重启后逐条核对 | `missing=8, mismatch=0`，`pass=false` | `missing=0, mismatch=0`，8 条 id/user/monster/answer/at_ms/topic **全匹配**，`pass=true` |
| 结论 | `verdict=LOST_RECORDS` | `verdict=ALL_PRESENT` |

> 与任务里引用的旧复现（`evidence/phase2-merged-verify/17-flush-loss-repro-console.log`）同源：那份是「写 1 条后立刻杀」丢 1 条（`p2_logs` 3→3）；本轮用同一机制把写入放大到 8 条在同一停服动作里一起丢，量级更直观。原始输出：`10-before-console.log` / `11-after-console.log` 及各自 `*-repro/` 子目录。

**停服日志对照**：修复前两次停服都只有「监听」一行；修复后每次停服都有完整四行（`11-after-repro/after-burst.log`、`after-restart.log`）。

---

## 3. 迁移幂等未破坏

同一份 E2E 里，重启前后对 `sanguai_db` 做 `readmeta` 逐字段对比，8 个字段全部一致：

| 字段 | 重启前 | 重启后 |
| --- | --- | --- |
| `schema_version` | 2 | 2 |
| `migrated_at_ms` | 1796247757109 | 1796247757109 |
| `server_id` | `srv-1a238b5a135-0000` | `srv-1a238b5a135-0000` |
| `app_token` | `sanguai-demo` | `sanguai-demo` |
| `seeded` | true | true |
| `p2_logs` | 6 | 6 |
| `p2_count_keys` | 8 | 8 |
| `p2_sessions` / `p2_devices` | 1 / 1 | 1 / 1 |
| `legacy_chatlog_keys` / `legacy_count_keys` | 1 / 6 | 1 / 6 |

`21-idempotent-meta.json`：`"pass":true`；HTTP 视图 `18-idempotent-http.json`：8 项断言全 `ok`（存储计数、统计、日志、聚合都不变）。另：迁移本身在 `migrate()` 末尾已有显式 `db.flush()`，本轮改动只发生在停机路径，不触碰迁移。

---

## 4. 测试：14 个单测 + 6 条端到端

### 4.1 单测（debug，`flock` 串行）
命令：`cargo test -p sanguai-infrastructure --lib -- --test-threads=1`
结果：`14 passed; 0 failed; 0 ignored`（28.82s 编译 + 0.24s 运行）。原始日志：`13-unit-tests.log`。
14 个测试名逐一在日志里可见，含 `sled_store::tests::session_reuses_per_device_shop_day`、`closed_session_starts_a_new_one`、`fresh_store_migrates_and_seeds_shops`、`legacy_chatlog_migrates_and_is_readable_once` 等。

### 4.2 六条端到端（`unshare -n` 隔离，停服不加 `sleep`）
脚本：`run-e2e-6.sh`；每次停服都是「写完立即 SIGTERM」，两次停服耗时 108 ms / 109 ms，均优雅退出（日志四行完整，无 `TIMEOUT`）。

| # | 场景 | 结果 | 关键断言 |
| --- | --- | --- | --- |
| 1 | `chat-growth` 咨询增长 | pass | 总数 3→4、dujiao 1→2、存储 logs 3→4、topic=ticket、旧路径 `session_id=null` |
| 2 | `shops` 按店铺 | pass | 全店 5；未绑定桶 3；`techang` 2；过滤 only-shop；`minsu` 0 |
| 3 | `window` 时间窗 | pass | 今日窗 5、daily=1；空窗全 0 |
| 4 | `topic` 按主题 | pass | ticket/legend/shopping×2/hours 各 1；聚合 heat 与 top topics 一致 |
| 5 | `session-path` 会话路径 | pass | 会话/设备落库、`agg_sessions=1`、`agg_devices=1` |
| 6 | `migrate-idempotent` + `aggregate` | pass | 重启后存储/统计/日志/聚合全不变；聚合总数 6、未绑定 4、`techang` 2、daily=1、topics=11 |

原始输出：`12-e2e-console.log`（含每个场景一行 JSON）与 `12-e2e/`（19 个文件）。`FAIL_COUNT=0`。

---

## 5. 数据层问题 3：游客 `shop_id` 恒为 None —— 设计还是缺绑定？

**结论：文档口径是「游客端未绑定店铺」的既定设计，但实测存在三层缺口；服务端数据模型本身已完整支持店铺归属，当前缺的是「游客端发」和「应用层收」这两段。**

三层事实链（逐层实测，原始输出在 `15-datamodel/console*.log`）：

1. **客户端不发**：`visitor/src/main.rs:46` 与 `:243` 都写死 `shop_id: None`；游客端没有店铺发现/绑定入口（`GET /api/shops` 存在，游客端未用）。
2. **服务端能收**：`/api/chat` 的 `ChatRequest.shop_id` 会原样进入 `SessionStart`；带 `session_id` 时还会从既有会话补全 `shop_id`。P7a–P7c 实测：visitor 请求带 `shop_id=techang`，**会话** `shop_id` 成功写成 `techang`。
3. **应用层丢**：`application/src/lib.rs:117-123` 的 `ask_visitor_session()` 调 `ask_session(&entries, start, None, message)` —— **记录用的 shop_id 写死 None**，而 `ask_shop_session()`（164-178 行）是校验店铺后传 `Some(&shop_id)`。P7d 实测：会话 `shop_id=techang`，但咨询记录 `shop_id=null`；`stats?shop_id=techang` 的 `shop_total` 仍为 0、`aggregate?shop_id=techang` 为空。

对商户端默认口径的影响（P4 实测）：游客咨询只进「未绑定/null」桶；商户端 `merchant/src/main.rs:570` 周报 = `weekly_aggregate(bound, 7)`、`:600` 今日统计 = `stats(bound)`，都只按 `bound` 过滤，所以游客咨询不出现在商户默认周报。**设计如此**，不是统计 bug。

### 最小改动方案（未实施，按任务要求先写清）

| 层 | 改动 | 行数估计 |
| --- | --- | --- |
| 应用层（必须） | `ask_visitor_session()`：`self.ask_session(&entries, start, start.shop_id.as_deref(), message)`；若 `shop_id` 非空，用与 `ask_shop_session` 相同的 `self.shops.get_shop(&id)` 校验存在（不存在返回 `not_found`），防止写入不存在店铺 | ~6 行 |
| 游客端（必须） | 增加可选「导览店铺」绑定（设置项或从 `GET /api/shops` 选），把 `shop_id: Some(..)` 填进 `ChatRequest`（46/243 两处）；切店铺时同步关闭旧会话 | ~30–40 行 UI + 存储 |
| 接口/字段 | **不需要**：`ChatRequest.shop_id`、`ChatSession.shop_id`、`ConsultationRecord.shop_id` 均已存在（`domain/src/data_layer.rs:102` 起） | 0 |
| 键空间/迁移 | **不需要**：店铺归属只是给已有字段赋值，`p2_*` 键形状不变；旧数据（null 桶）继续按 null 读 | 0 |
| 店铺问答库 | 归属后走「该店知识库」（`ask_shop_session` 语义）还是「游客通用库 + 店铺归属」需产品决策；最小方案建议保持游客通用库，只改归属记录 | 0（按上面默认） |

**影响面**：游客带店铺会话的复用维度变成 `device+channel+shop+day`（不同店铺各自建会话，符合直觉）；商户统计/周报新增「游客归属」流量，未绑定游客行为完全不变；`null` 桶继续保留给未绑定场景。**验证口径**：改完用现有 6 条 E2E 的 `shops`/`aggregate` 场景加一条「游客带 shop_id → `shop_total` +1」即可，不需要新迁移测试。

---

## 6. 数据层问题 4：切小妖不换会话 —— 确认是实现如此

**结论：确认。会话复用键是「设备 + 渠道 + 店铺 + 当天」，不含小妖；切小妖只覆盖会话的 `monster` 字段，`session_id` 不变。**

- `infrastructure/src/sled_store.rs:529-543`：复用条件 `!closed && device_id == .. && channel == .. && shop_id == start.shop_id && day == day`；命中后 `s.monster = monster`、`turn_count += 1`。
- `infrastructure/src/embedded.rs:142-148`：离线实现同一逻辑（同样不含 monster）。
- 单测 `session_reuses_per_device_shop_day`（936 行）固化了该行为。
- 本机 probe 实测：同设备同渠道先问 dujiao 再问 baibu，两次返回**同一个** `session_id`，会话记录 `monster=baibu, turn_count=2`，只有 1 个会话。
- 会话 id 形状 `sess-{ms}-{seq}` 的尾号是会话创建序号，不随小妖变化。

### 若要让「切小妖 = 新会话」，需要动的地方

**方案 A（数据层，推荐，改动最小）**：复用条件加 `monster`。
- 改 `sled_store.rs:529-543` 与 `embedded.rs:142-148` 两处过滤条件，加 `&& s.monster == monster`（注意：`shop` 渠道的 monster 以店铺设置为准，需在比较时用「实际生效的 monster」）。
- 测试：改 `session_reuses_per_device_shop_day` 的断言，新增「同设备换 monster → 新会话、旧会话保留」用例。
- 影响面：会话数变多（每设备每天每小妖 1 个）；`turn_count` 语义从「设备当天对话轮次」变成「该小妖当天轮次」；后台 `p2_sessions` 统计口径变化；**无需迁移**（旧会话照常读，新会话照常写）。

**方案 B（客户端，零数据层改动）**：切小妖时先 `DELETE /api/sessions/{当前id}`（路由已存在）关闭旧会话，再发新问题。
- 本机 probe 已验证可行：关闭后**带旧 `session_id`** 再问，服务端不复用已关闭会话，自动开出新会话（实测 `sess-…-0001` → `sess-…-0003`，旧会话 `closed=true`）。
- 影响面：会话数同样变多；需要客户端在切小妖时拿到当前会话 id（游客端已有 `session_id` 状态）；好处是数据层/统计口径代码零改动。

> 两个方案都**不需要**接口字段或数据库迁移；区别只在「会话边界由数据层定义」还是「由客户端显式关闭」。按任务要求，本次未实施。

---

## 7. 同类问题：本机发现重复修复，已并入 Action 复核

本任务启动时，工作区已有另一独立克隆 `flush-fix-clone/` 对同一基线做了同一缺口的修复并推送 `phase2/flush-fix`（commit `eabec33`，sha 不同、补丁语义一致：同样新增 `ShutdownHook` + `serve_with_shutdown_hook` + `SledPlatformStore::flush()`）。按「不改别人的工作树与分支」的约束，本任务**没有** touch 那个克隆或分支，只在自己的 `phase2/flush-fix-v2` 上独立重做并复验。两条分支可互相对照；`phase2/flush-fix` 的 refs 在推送前后 sha 未变（`8a58ffd…`，见 `09-remote-refs-before/after.txt`）。

---

## 8. GitHub Actions（真实 run，非本机）

- 触发：普通 `git push -u origin phase2/flush-fix-v2`（无 force）；workflow 「Build Windows」`on: push`，`runs-on: windows-latest`，执行 `cargo build --release --workspace` 并上传 `SanXiaoYao-Windows`。
- 本分支自创建以来共触发 3 个真实 run（都是 `push`，无 force）。**源码修复只在 `d814646`**；`00a4307` 起之后的所有提交只动 `evidence/`，`git diff --name-only 00a4307 <tip>` 无任何源码文件：

| run | head | 内容 | 结论 | job 耗时 | artifact |
| --- | --- | --- | --- | --- | --- |
| `46979677920` | `00a4307`（修复+证据） | 源码+证据提交 | **success** | 3m25s（21:56:11→21:59:36Z） | `SanXiaoYao-Windows` id `15660036097`，98,438,389B |
| `46981137774` | `5c114c3` | 相对上一条只改 `evidence/`（0 个源码文件变化） | **success** | 2m16s（22:04:29→22:06:45Z） | `SanXiaoYao-Windows` id `15659277117`，98,438,390B |
| `46982251283` | `992db64` | 相对 `5c114c3` 只改 `evidence/`（0 个源码文件变化） | **success** | 2m24s（22:10:48→22:13:12Z） | `SanXiaoYao-Windows` id `15661405268`，98,438,392B |

- 构建证据：三次日志都有 `Run cargo build --release --workspace` → `Finished release profile [optimized] target(s) in 1m 43s` / `1m 22s` / `1m 05s`；全 workspace 编译通过（无 error；唯一警告是既有的 `LINK : warning LNK4044: unrecognized option '/Wl,-rpath,$ORIGIN'; ignored`——`.cargo/config.toml` 的 rpath 参数在 Windows 链接器上被忽略，与本次修复无关，分发靠同目录 DLL 已兜住）。
- 产物内容（三次一致，共 74 个文件、解包 117MB）：`sanguai-server.exe` / `sanguai-visitor.exe` / `sanguai-merchant.exe`（各约 30MB）+ `sanguai_{application,domain,infrastructure}.dll` + `std-3b7b0a042028dca8.dll` + `README.md` + `resource-manifest.txt` + `scripts/` + 3 个 mp4 + 60 帧 png。
- 逐文件字节数 + sha256：`ACTION-RUN-46979677920.txt`、`ACTION-RUN-46981137774.txt`、`ACTION-RUN-46982251283.txt`；run 原始元数据：`17-actions-run-raw.txt`、`18-actions-run-tip-raw.txt`、`19-actions-run-final-raw.txt`。
- 说明：三个 run 源码完全相同，但 exe/dll 的 sha256 **不同**（MSVC 构建含非确定的时间戳/路径元数据）；`std-3b7b0a042028dca8.dll` 三次一致（`472d05cc…`）。同一 run 内的 exe 与 dll 是同一批、配套分发，跨 run 不要混用文件。

> 硬约束执行：本机全程**未执行** `cargo build --release`、未执行 `--workspace`；debug 只构建 `-p sanguai-server`（dev profile）用于起服务验证，测完即删 `target`（`df` 记录见 §10）。Windows release 构建只认 Actions 的真实 run，不用本机猜测代替。

**Actions 结论（均在各 run 完成后核对，非本机推测）**：三个 run 全部 `success`；`cargo build --release --workspace` 于 windows-latest 真实执行并产出 3 个 exe + 3 个分层 dll + 工具链 std dll，已附每个 artifact 的逐文件清单与 sha256。三个 run 的源码相同（修复提交 `d814646`，证据-only 提交不改源码），因此**任取其一都验证了同一份修复源码的 Windows release 构建**；若需与「报告最终版」严格对齐，以 `origin/phase2/flush-fix-v2` 当前 tip 所对应的 run 为准（`git rev-parse origin/phase2/flush-fix-v2` → 查 §8 表）。本机未跑 release，本报告所有 release/Windows 结论均以此为唯一来源。

> 说明：分支首次推送前远端尚无该 ref，所以 GitHub 每次 push 都会为新 head 触发一个新的 `Build Windows` run；`phase2/flush-fix` 上的既有 run（如 `46971289179`、`46973363470`）属于另一分支/另一 commit，未被本轮 push 影响（refs 对照见 `09-remote-refs-before/after.txt`）。

---

## 9. 怎么退（可复制回滚）

**场景 1：只撤销「停机 flush」修复，保留本分支证据**
```bash
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/flush-fix-v2-clone
git revert --no-edit d81464658aa109103d81666f56b9238b51b3caa4
git push origin phase2/flush-fix-v2
```

**场景 2：整个分支作废（远端删除新 ref；不影响任何既有分支）**
```bash
git push origin --delete phase2/flush-fix-v2
# 本地（可选）
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d
rm -rf flush-fix-v2-clone flush-fix-v2-base
```

**场景 3：只想回到基线代码（不动远端）**
```bash
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/flush-fix-v2-clone
git checkout 5ca1ec8f62ee3df1af3fa9ec580be20929dfe378 -- .
# 或新开 worktree：git worktree add ../flush-fix-v2-rollback 5ca1ec8
```

> 三种回滚都不需要 force push，不触碰 `main` / `phase2/integration-final` / `phase2/flush-fix` / `phase2/gui-*` 等既有 ref。

---

## 10. 磁盘与隔离（硬约束核对）

| 时点 | 可用空间 | 说明 |
| --- | --- | --- |
| 编译前 | 12G（73%） | `df-build-before.txt` |
| 删 `target` 后 | 11G（75%） | 两个克隆的 debug `target` 均已删除 |
| 本轮取证结束 | 9.9G（76%） | 全程 >5G，未触发停手线 |

- 全程只在独立克隆 `flush-fix-v2-clone/` 与 `flush-fix-v2-base/`（同克隆的 `git worktree`）操作；未改其他会话的检出目录、工作树或分支。
- 无 `target/release` 目录（`find -name release` 为空）；无 `--workspace` 构建。
- 本机 debug 二进制 sha256：baseline `5057457c7f0d6fe729ec5591028fb0f8cd74a6be1a9ecc7887f44fbb9021987f`、fixed `ba4deb8f394776d6d5fceda6e8c706699f21b7e28383fb9c655ca31ad052fcbb`（`00-context.txt`）。

---

## 11. 未做到 / 边界（如实列出）

1. **Windows 没有 SIGTERM 语义**：Windows 上 `shutdown_signal()` 保持永不触发（代码注释已写明），双击关闭窗口时进程被结束仍可能丢最后一段写入。本次修复覆盖 Linux/macOS 的 SIGTERM/SIGINT（生产停服方式）；Windows 侧要覆盖需要 GUI 退出时主动调 `flush()`（可复用现有 `ShutdownHook`），未实施。
2. **SIGKILL / 断电 / 崩溃不在覆盖范围**：进程被 `kill -9` 时任何用户态 flush 都来不及执行，本次不承诺该场景。
3. **本机只跑了 debug**：release 的 Windows 产物只来自 Actions；macOS 未验证。
4. **未跑 `cargo fmt --check` / `clippy`**：改动遵循现有风格，但未做全量格式/静态检查（本机约束优先保磁盘与时间）。
5. **数据层问题未实施**：Q3/Q4 只给结论和最小方案（任务要求），未改代码；方案里的「游客归属走游客通用库还是店铺库」仍需产品拍板。
6. **E2E 的 `baseline` 场景无 `pass` 字段**：`10-baseline.json` 是只读基线探针（`pass:null`），其断言由后续场景覆盖；`FAIL_COUNT=0` 的口径是脚本按场景退出码统计的。
7. **重复修复分支**：`phase2/flush-fix`（另一克隆）语义相同的修复仍在远端；是否保留/合并由汇总人决定，本任务未动它。

---

## 12. 交付物路径速查

| 交付物 | 绝对路径 |
| --- | --- |
| 本报告（工作区根） | `/root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/REPORT-flush-fix-v2.md` |
| 本报告（仓库内定稿副本） | `flush-fix-v2-clone/evidence/phase2-flush-fix-v2/REPORT-flush-fix-v2.md` |
| 修复补丁 | `flush-fix-v2-clone/evidence/phase2-flush-fix-v2/01-flush-fix.patch` |
| 修复前复现 | `flush-fix-v2-clone/evidence/phase2-flush-fix-v2/10-before-console.log`、`10-before-repro/` |
| 修复后复测 | `flush-fix-v2-clone/evidence/phase2-flush-fix-v2/11-after-console.log`、`11-after-repro/` |
| 6 条 E2E | `flush-fix-v2-clone/evidence/phase2-flush-fix-v2/12-e2e-console.log`、`12-e2e/` |
| 14 个单测 | `flush-fix-v2-clone/evidence/phase2-flush-fix-v2/13-unit-tests.log` |
| 数据层 probe | `flush-fix-v2-clone/evidence/phase2-flush-fix-v2/15-datamodel*/`、`probe-*.sh` |
| 复现/回归脚本 | `flush-fix-v2-clone/evidence/phase2-flush-fix-v2/run-flush-repro.sh`、`run-e2e-6.sh`、`prepare-run-dir.sh` |

**分支名**：`phase2/flush-fix-v2`（远端 `origin/phase2/flush-fix-v2`）
**修复 commit**：`d81464658aa109103d81666f56b9238b51b3caa4`
**源码修复 commit**：`d81464658aa109103d81666f56b9238b51b3caa4`
**证据 commit**：`00a430794cd6e7a6e83a8401c606b5b7e323add3`（其后只回写证据/报告，不改源码）
**分支 tip**：以 `git rev-parse origin/phase2/flush-fix-v2` 为准（报告随分支交付，Actions run 记录见 §8）
**Actions run**：`46979677920`（head `00a4307…`）、`46981137774`（head `5c114c3…`）、`46982251283`（head `992db64…`）——均 `success`，artifact `SanXiaoYao-Windows` id `15660036097` / `15659277117` / `15661405268`
**Actions 证据**：`17-actions-run-raw.txt`、`18-actions-run-tip-raw.txt`、`19-actions-run-final-raw.txt`、`ACTION-RUN-46979677920.txt`、`ACTION-RUN-46981137774.txt`、`ACTION-RUN-46982251283.txt`（均在 `evidence/phase2-flush-fix-v2/`）
