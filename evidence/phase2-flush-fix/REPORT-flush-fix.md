# 阶段 2 可靠性修复报告：停服丢写（SIGTERM 优雅停机 + 显式 sled flush）

> 修复分支：`phase2/flush-fix`（新 ref，普通 push，未 force、未改/删任何既有远端 ref）
> 基线提交：`5ca1ec8f62ee3df1af3fa9ec580be20929dfe378`（`origin/phase2/integration-final`）
> 修复提交：`eabec33a7011294166884342c5ab3a2b9b6a726f`
> 独立克隆：`flush-fix-clone/`（本轮自建，未碰其他会话的检出目录或工作树）
> 工具链：`cargo 1.100.1` / `rustc 1.100.1`（rustup stable，`/root/.cargo/bin`）
> 全程仅 debug 构建；`find -type d -name release` 结果为 0；编译前 `flock /root/.build.lock`，编完 `rm -rf target`
> 报告时间：2026-12-03（+0800）

---

## 0. 结论一览

| 项目 | 结果 | 证据来源 |
| --- | --- | --- |
| 修复前复现（写 8 条后立刻 SIGTERM） | **8/8 丢失**：停服 9ms 退出，重启后 `p2_logs` 仍为预置 3 条 | 本机 debug 实跑，`evidence/phase2-flush-fix/10-before-repro/` |
| 修复后同一脚本复测 | **8/8 全部在库**，逐条 id / user / monster / answer / at_ms / topic 全匹配，`ALL_PRESENT` | 本机 debug 实跑，`evidence/phase2-flush-fix/11-after-repro/` |
| 修复后停服耗时 | 109ms（优雅退出，SIGTERM 后进程自行收尾；未触发 15s 超时 / SIGKILL） | `evidence/phase2-flush-fix/11-after-repro/after-stop-ms.txt` |
| 单元测试 | **14 passed / 0 failed**（`cargo test -p sanguai-infrastructure --lib -- --test-threads=1`） | 本机 debug 实跑，`13-unit-tests.log` |
| 六条 E2E（`unshare -n`，无 `sleep 2` 兜底） | **FAIL_COUNT=0**，两次停服各 110ms，迁移幂等逐字段一致 | 本机 debug 实跑，`12-e2e/` |
| 真实库只读副本 | 原库 `db` sha256 前后一致（`381c9fb2…`），只对 `cp -a` 副本做只读读取 | `14-real-db-readonly/console.log` |
| Windows 包 | 仅由 GitHub Actions 出；run **46971289179**（`windows-latest`，success），产物 98,438,339 字节 / 74 个文件 | **真实 GitHub Actions 运行** |
| 数据模型 / 键空间 / 契约 | **零改动**：无任何 `data_keys`、`ConsultationRecord`、HTTP 契约变更 | `01-flush-fix.patch` |
| 盘量 | 各阶段前后记录见 §7，全程可用空间 ≥ 7.5G（高于 5G 红线） | `df -h /` |

---

## 1. 问题与根因

`origin/phase2/integration-final` @ `5ca1ec8` 的服务端**没有处理 SIGTERM/SIGINT**：
`infrastructure/src/http_server.rs::serve()` 直接 `axum::serve(...).await`，
`sanguai-server` 收到停服信号时由操作系统默认行为立即终止进程。
sled 0.34 的写入平时约 **500ms 异步 flush**，且业务写入路径（`record()` 等）不强制 flush，
因此「最后一次 flush 周期之后写入、尚未落盘」的记录会丢失。

既有证据 `evidence/phase2-merged-verify/17-flush-loss-repro-console.log` 已描述该现象；
本轮先独立复现（§2），再修复（§3），再用**同一脚本**复测（§4）。
这不是迁移幂等问题：迁移在 `migrate()` 末尾显式 `db.flush()`，重启前后元信息逐字段一致（§4.3）。

---

## 2. 修复前独立复现（本机 debug 实跑）

脚本：`evidence/phase2-flush-fix/run-flush-repro.sh`（同一脚本修复前后各跑一次）
流程：预置阶段 1 形状库（`seedlegacy`，3 条 legacy 记录）→ 启动 debug server →
`write-burst` 写 8 条咨询并记录每条的 id / user / monster / answer / at_ms / topic →
**写入完成后立即 SIGTERM**（不 sleep）→ 等进程退出（最多 15s，超时才 SIGKILL）→
`readmeta` 直接读库 → 重启 → `verify-after-restart` 逐条核对。

修复前原始输出（`10-before-repro/console.log`，节选）：

```text
write-burst exit=0 {"scenario":"write-burst","pass":true,"n":8, ...
  "storage_before":{"logs":3,...},"storage_after_write":{"logs":11,...}}
stop elapsed ms: 9
readmeta after kill: {"p2_logs":3,"p2_sessions":0,"p2_devices":0,"legacy_chatlog_keys":1,...}
verify-after-restart exit=1 {"scenario":"verify-after-restart","pass":false,
  "checks":{"expected_n":8,"missing":8,"mismatch":0,"storage_logs":3,"storage_logs_expected":11}, ...}
before repro done verdict=LOST_RECORDS
```

- 进程内视图：写前 3 条 → 写后 11 条（8 条全部被 API 接受）。
- SIGTERM 后 **9ms** 进程即退出，库内 `p2_logs` 仍是 **3**——8 条全部丢失。
- 修复前服务日志只有一行 `sanguai-server 监听 0.0.0.0:8642`，没有任何停机收尾（`before-burst.log`）。

---

## 3. 修复内容（最小、可解释）

提交 `eabec33`，代码改动 4 个文件、+84/−6 行（另加 `Cargo.lock` 1 行、证据与文档）。

### 3.1 `infrastructure/src/http_server.rs`（+49/−1）

- 新增 `pub trait ShutdownHook: Send + Sync { fn on_shutdown(&self); }`（第 26 行）与
  `NoopShutdown`（第 31 行）——基础设施层不依赖 sled，具体落盘动作由调用方注入。
- 新增 `serve_with_shutdown_hook(services, addr, hook)`（第 426 行）：
  ```rust
  axum::serve(listener, router(services))
      .with_graceful_shutdown(shutdown_signal())
      .await?;
  println!("sanguai-server 已停止接收请求，正在落盘数据…");
  hook.on_shutdown();
  println!("sanguai-server 数据已落盘，退出。");
  ```
  语义：收到信号后 **先停止接受新连接**（无 keep-alive 的连接随即断开，有 keep-alive 的最多等在途请求完成），
  然后调用 `hook.on_shutdown()` **显式落盘**，最后才返回 / 退出。
- `shutdown_signal()`（第 443 行）：Unix 下 `tokio::signal::unix` 监听 **SIGTERM + SIGINT**
  （与生产停服、Ctrl-C 一致）；非 Unix 平台用 `std::future::pending()` 保持永不触发
  （Windows 没有可捕获的 SIGTERM 语义，进程被结束时无法收尾，故不加平台专属处理）。
- **保留原 `serve()` 签名**（第 416 行），内部转调新函数并注入 `NoopShutdown`，既有调用方零破坏。

### 3.2 `infrastructure/src/sled_store.rs`（+19）

- 新增 `pub fn flush(&self) -> Result<(), StoreError>`（第 824 行）：显式 `self.db.flush()`
  并等待完成，错误映射为 `StoreError`。
- 新增 `impl crate::http_server::ShutdownHook for SledPlatformStore`（第 871 行，`#[cfg(feature = "http-server")]`）：
  调用 `flush()`，成功打印 `后台数据库已显式 flush 完成`，失败打印错误（不 panic，保证进程仍能退出）。
- 没有改任何写路径：正常请求仍走 sled 自己的异步 flush，**只在停机时**补一次同步落盘。

### 3.3 `server/src/main.rs`（+14/−4）

- 启动时构造 `Arc<dyn ShutdownHook>`（即同一个 `store`，第 43 行）。
- **两条启动路径都改用** `serve_with_shutdown_hook`：
  - headless（`--headless` / `SANGUAI_HEADLESS=1`，第 46 行）；
  - GUI 模式的后台 API 线程（第 60 行）。
  保证无论哪种运行方式，SIGTERM 都走同一套「优雅停机 + 显式 flush」。

### 3.4 `infrastructure/Cargo.toml` + `Cargo.lock`（+1/+1）

- tokio 增加既有 feature `signal`（Unix 信号；不加新 crate 版本）。
- `Cargo.lock` 唯一变化：`tokio` 的依赖列表新增 `signal-hook-registry`（该包本就在锁文件中，
  由 `async-signal` 引入，无新增第三方包、无版本变化）。**不是 `tokio` 的 `full` feature**。

### 3.5 明确未改

- 数据模型 / 键空间 / `data_keys` / 迁移逻辑：零改动。
- HTTP 契约（路由、请求/响应结构、状态码）：零改动。
- 原 `serve()` 函数签名：保留，其它调用方（若有）无需改动。
- `docs/phase2-merged-verification.md` §4 仅追加 6 行「后续修复」说明（文档，非契约）。

---

## 4. 修复后验证（本机 debug 实跑）

### 4.1 同一复现脚本复测

原始输出（`11-after-repro/console.log`，节选）：

```text
write-burst exit=0 {"scenario":"write-burst","pass":true,"n":8, ...
  "storage_before":{"logs":3,...},"storage_after_write":{"logs":11,...}}
stop elapsed ms: 109
readmeta after kill: {"p2_logs":11,"p2_sessions":0,"p2_devices":0,"legacy_chatlog_keys":1,...}
verify-after-restart exit=0 {"scenario":"verify-after-restart","pass":true,
  "checks":{"expected_n":8,"missing":0,"mismatch":0,"storage_logs":11,"storage_logs_expected":11},
  ... "records":[{...,"id_match":true,"user_match":true,"monster_match":true,
  "answer_match":true,"at_ms_match":true,"topic_match":true}, ...×8], "agg_total":11}
after repro done verdict=ALL_PRESENT
```

- 停服耗时 **109ms**：SIGTERM 后进程自行完成优雅停机与落盘，**未触发超时 / SIGKILL**。
- 重启后库内 `p2_logs=11`（预置 3 + 新写 8），8 条记录**逐条**按
  id / user / monster / answer / at_ms / topic 六项全部匹配，`missing=0`、`mismatch=0`。
- 服务日志出现完整收尾三行（`11-after-repro/after-burst.log`）：
  ```text
  sanguai-server 监听 0.0.0.0:8642
  sanguai-server 已停止接收请求，正在落盘数据…
  后台数据库已显式 flush 完成
  sanguai-server 数据已落盘，退出。
  ```

### 4.2 单元测试

命令：`cargo test -p sanguai-infrastructure --lib -- --test-threads=1`（debug，`flock` 下执行）

```text
running 14 tests
test data_keys::tests::bad_keys_are_rejected_not_panicking ... ok
test data_keys::tests::ms13_is_fixed_width_and_ordered ... ok
test data_keys::tests::range_bounds_cover_whole_millisecond ... ok
test data_keys::tests::session_key_roundtrip ... ok
test sled_store::tests::closed_session_starts_a_new_one ... ok
test sled_store::tests::consultation_record_lands_in_new_keyspace_and_legacy_keys ... ok
test sled_store::tests::device_upsert_keeps_first_seen_and_counts_discoveries ... ok
test sled_store::tests::fresh_store_migrates_and_seeds_shops ... ok
test sled_store::tests::invalid_session_inputs_are_rejected ... ok
test sled_store::tests::legacy_chatlog_migrates_and_is_readable_once ... ok
test sled_store::tests::query_filters_by_monster_device_and_paginates ... ok
test sled_store::tests::session_reuses_per_device_shop_day ... ok
test sled_store::tests::touch_updates_session_counters ... ok
test sled_store::tests::weekly_aggregate_groups_by_shop_topic_and_window ... ok

test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.27s
```

原始日志：`evidence/phase2-flush-fix/13-unit-tests.log`。

### 4.3 六条端到端回归（`unshare -n`，无 `sleep 2`）

脚本：`evidence/phase2-flush-fix/run-e2e-6.sh`（与旧脚本的唯一区别：写入后**立即** SIGTERM，
不再 `sleep 2`；停服最多等 15s，超时才 SIGKILL）。隔离：`unshare -n` + `ip link set lo up`，
断言全部走 `127.0.0.1:8642`。

| # | 场景 | 结果 | 关键断言 |
| --- | --- | --- | --- |
| 1 | 咨询增长 `chat-growth` | pass | 总量 3→4；dujiao 1→2；`storage.logs` 3→4；topic=ticket |
| 2 | 按店铺 `shops` | pass | 总量 5；unbound 3 / techang 2；店铺过滤与空店铺断言全过 |
| 3 | 时间窗 `window` | pass | 今日窗口总量 5、daily 1 天；空窗口总量 0、topics 全零 |
| 4 | 按主题 `topic` | pass | ticket 1 / legend 1 / shopping 2 / hours 1；heat 最大 1、half 0.5；topics 11 项 |
| 5 | 迁移幂等 `idempotent` | pass | 重启后 logs 6 / sessions 1 / devices 1 / shop_identities 2；`migrated_at_ms`、`server_id` 不变 |
| 6 | 聚合 `aggregate` | pass | total 6；unbound 4 / techang 2；daily 1；sessions 1 / devices 1；topics 11 |
| — | 元信息逐字段对比 | pass | 8 项字段（`migrated_at_ms` / `schema_version` / `p2_logs` / `p2_count_keys` / `p2_sessions` / `p2_devices` / `legacy_chatlog_keys` / `server_id`）重启前后完全一致 |
| — | 停服 | 110ms / 110ms | 两次 SIGTERM 均优雅退出，未触发 SIGKILL |

```text
server first stopped in 110 ms after SIGTERM
server second stopped in 110 ms after SIGTERM
FAIL_COUNT=0
```

原始输出：`evidence/phase2-flush-fix/12-e2e/console.log` 及各场景 JSON。
**迁移幂等不再需要 `sleep 2` 兜底**——这正是修复生效的直接证明。

---

## 5. Windows 包（仅 GitHub Actions）

- 触发方式：普通 `git push origin phase2/flush-fix`（无 force）。
- **Run 编号：`46971289179`**，链接 <https://github.com/monikalnbo/quzhou-daoyou/actions/runs/46971289179>，
  事件 `push`，head `eabec33a7011294166884342c5ab3a2b9b6a726f`（与本报告修复提交一致），
  workflow `Build Windows`，job `build-windows`（`runs-on: windows-latest`），
  起止 `2026-12-02T21:09:49Z → 21:15:09Z`，**结论 success**。
- 产物：`SanXiaoYao-Windows`，artifact id `15655176131`，
  **API 报告大小 98,438,339 字节（约 93.9 MiB，zip 打包后）**，`expired=false`，创建于 `21:14:19Z`。
- 已用 `gh run download 46971289179 -n SanXiaoYao-Windows` 实际下载核对：**74 个文件，解包后共 122,297,699 字节**，清单如下
  （完整逐文件清单及字节数见 `evidence/phase2-flush-fix/ACTION-RUN-46971289179.txt`）：

| 文件 | 字节 |
| --- | --- |
| `sanguai-server.exe` | 30,164,992 |
| `sanguai-merchant.exe` | 29,970,432 |
| `sanguai-visitor.exe` | 29,955,584 |
| `sanguai_infrastructure.dll` | 9,290,240 |
| `sanguai_domain.dll` | 2,006,528 |
| `sanguai_application.dll` | 110,080 |
| `std-3b7b0a042028dca8.dll`（工具链 std 动态库） | 786,432 |
| `assets/videos/*.mp4` ×3 | 6,139,020 / 4,868,564 / 4,593,700 |
| `assets/frames-{dujiao,baibu,yaguai}/*.png` ×60 | 各 57k–106k |
| `scripts/extract_frames.sh` / `gen_resource_manifest.sh` | 2,665 / 2,074 |
| `README.md` / `resource-manifest.txt` | 11,626 / 11,470 |

- 后续每个 push 都会自动触发同一 workflow，均成功，且未再改动任何代码/依赖：
  | run | head | 用途 | 结论 |
  | --- | --- | --- | --- |
  | 46971289179 | `eabec33`（修复提交） | 修复本身的 Windows 构建 | success |
  | 46972762850 | `c749e45`（+报告/证据） | 文档提交的构建 | success |
  | 46973363470 | `aa2dfde`（分支最终 tip） | 最终 tip 的构建 | success |
  三个 run 的 workflow 与产物结构相同；上表逐文件清单来自 46971289179 的实际下载。
  分支最终 tip `aa2dfde` 与修复提交 `eabec33` 的代码差异为 0 行（仅证据/文档）。
- 本报告定稿后还会随分支推送触发一次构建（内容仅为本报告文本，无代码变化），
  其结论按同一 workflow 判定，不再逐个列表。

> 说明：本机按硬约束**不跑 release 全量编译**，Windows 包只能来自 Actions；§0 表格中该行
> 的「真实 GitHub Actions 运行」指 run 46971289179，其余验证项均为本机 debug 实跑。

---

## 6. 真实库只读副本

- 原库：`runtime/run/sanguai_db`（阶段 1 形状）。
- 操作：`cp -a` 复制到 `evidence/phase2-flush-fix/14-real-db-readonly/copy/`，
  只对该副本执行 `readmeta`（只读打开）；**从未打开原库写入**。
- 原库 sha256（复制前 / 复制后 / 读副本后三次一致）：
  - `db`   `381c9fb2244b95b84f48c9a5b0584b39754437fb5398d42ba582660ef8ff16a2`
  - `conf` `916d2ae94a3f9440b0db932b60a323e5980da640ec4fb2d07d5cbd74df0497f2`
- 副本 `readmeta`：`chatlog:2026-12-02`、`legacy_chatlog_keys=1`、`legacy_count_keys=6`、
  `p2_*` 为空（符合阶段 1 形状）。
- 原始输出：`evidence/phase2-flush-fix/14-real-db-readonly/console.log`。

---

## 7. 磁盘与构建纪律

| 阶段 | `/` 可用 | 说明 |
| --- | --- | --- |
| 本轮开始（修复前构建前） | 11G（74%） | — |
| 修复前 debug 构建后 | 7.8G（81%） | `target` 含 server + 依赖 |
| 修复后 debug 构建前 | 9.8G（76%） | 已删修复前 `target` |
| 修复后 debug 构建后 | 7.8G（81%） | `cargo build -p sanguai-server` 1m02s |
| 单测后 | 7.5G（82%） | `cargo test` 29.87s |
| 删 `target` 后 | 9.9G（76%） | `rm -rf flush-fix-clone/target` |
| 报告时 | 9.9G（76%） | 全程 ≥ 7.5G，未低于 5G 红线 |

- 编译前均 `flock /root/.build.lock`；**全程无 release 构建**；
  修复后 `find flush-fix-clone -type d -name release` → 0 条。
- 独立克隆 `flush-fix-clone/`，未使用或改动其他会话的检出目录 / 工作树。

---

## 8. 回滚

修复是**单个提交** `eabec33`，回滚只需把分支指回基线（不 force 远端即可弃用该分支）：

```bash
# 1) 本地回到修复前基线（保留分支名）
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/flush-fix-clone
git reset --hard 5ca1ec8f62ee3df1af3fa9ec580be20929dfe378

# 2) 若已部署：用基线重新构建 debug server（仍不跑 release）
flock /root/.build.lock bash -c 'cd .../flush-fix-clone && PATH=/root/.cargo/bin:$PATH cargo build -p sanguai-server'

# 3) 远端回滚（不 force、不改既有 ref 的做法）：直接关闭/删除本新分支即可，
#    其他分支（含 phase2/integration-final）从未被修改
git push origin --delete phase2/flush-fix      # 仅在确认弃用本修复时执行
```

- 备份文件：修复前源码 = 提交 `5ca1ec8` 本身（`git show 5ca1ec8:<path>` 可取回任一文件）；
  修复补丁 = `evidence/phase2-flush-fix/01-flush-fix.patch`（`git apply -R` 即反向撤销）。
- 真实库备份：原库未被修改，无需恢复；只读副本位于 `evidence/phase2-flush-fix/14-real-db-readonly/copy/`。
- 无数据库 schema / 数据迁移，回滚不涉及数据。

---

## 9. 结论来源标注

| 结论 | 来源 |
| --- | --- |
| 修复前 8/8 丢失、停服 9ms | 本机 debug 实跑（修复前构建） |
| 修复后 8/8 在库、逐字段匹配、停服 109ms | 本机 debug 实跑（修复后构建） |
| 单测 14 passed / 0 failed | 本机 debug 实跑 |
| 六条 E2E + 幂等元信息、FAIL_COUNT=0、停服各 110ms | 本机 debug 实跑（`unshare -n`） |
| 真实库只读副本、原库 sha256 一致 | 本机 `cp -a` + sha256 实测 |
| Windows 包 run 46971289179 及产物 | **真实 GitHub Actions 运行**（见 §5 与 `ACTION-RUN-46971289179.txt`） |
| 「数据模型 / 键空间 / 契约零改动」 | 静态比对 `01-flush-fix.patch`（无 `data_keys` / domain / 契约文件改动） |

## 10. 未做到 / 限制

1. **本机不跑 release 全量编译**（硬约束），因此 Windows 包的最终二进制只来自 Actions。
2. Windows 侧「被结束时无法收尾」是平台限制：`shutdown_signal()` 在非 Unix 平台保持永不触发，
   本次修复的收益集中在 Linux / macOS 的 SIGTERM / SIGINT（生产停服即此路径）。
3. `cargo fmt` 未执行（工具链未安装 rustfmt 组件，未额外安装）；改动按现有文件风格人工对齐，
   未改变既有代码格式。
4. `flush()` 只保证**已进入 sled 的写入**落盘；进程被 `SIGKILL` / 断电时仍可能丢最后一段——
   这是 sled 异步模型的下界，本修复不试图消除它。
5. 修复前 server 二进制的 sha256 为构建时命令输出记录（`16-binary-sha.txt`），构建产物已按
   硬约束删除，未单独留档；修复前后的对照以**同一脚本的原始输出**为准。
