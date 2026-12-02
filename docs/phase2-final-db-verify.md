# 阶段 2 终版分支数据层联合复验（`phase2/integration-final` @ `5ca1ec8`）

> 角色：数据库管理（独立复验）
> 复核对象：`monikalnbo/quzhou-daoyou` 终版分支 `phase2/integration-final`
> 复核时间：2026-12-03 04:29 – 04:45（+0800）
> 独立克隆：`/root/db-final-verify`（本轮新建；未使用共享工作树，未改动他人检出，未向他人分支推送）
> 工具链：`cargo 1.100.1 (3acc79c0c 2026-11-05)` / `rustc 1.100.1 (20ddd0171 2026-11-25)`（rustup stable）
> 原始证据：本轮全部原始输出在 `/root/db-final-verify-evidence/`（下称 `evidence/`），清单见 §9
> 报告补推 ref：`phase2/db-final-verify`（新 ref；提交内容 = 本报告 + 本轮证据，**代码零改动**）

## 0. 结论

| 项目 | 结果 |
| --- | --- |
| HEAD | `5ca1ec8f62ee3df1af3fa9ec580be20929dfe378`（与任务给出值逐字一致） |
| 单测 `cargo test -p sanguai-infrastructure --lib -- --test-threads=1` | **14 passed; 0 failed**，`EXIT=0` |
| 端到端 6 场景（debug 版 server，`unshare -n` 内） | **6/6 通过**，`FAIL_COUNT=0`，`OVERALL_FAIL=False` |
| 真实库迁移（只读 `cp -a` 副本） | 旧 `chatlog` **13/13 条全部迁入**；`by_monster` 合计 13；店铺拆分 `(null,12)/(techang,1)` |
| 真实库迁移幂等（重启） | 通过：`migrated_at_ms`、`logs`、`sessions`、`devices`、`server_id` 全部不变 |
| 真实库原件 sha256 | 迁移前 = 复制后 = 全部跑完 = `381c9fb2…f16a2`，**一致**；`stat` 大小/mtime 不变 |
| 契约文档 4 处修正 | **4/4 一致**（逐项给代码行号，§6） |
| release 全量编译 | **未执行**；`find -type d -name release` = **0**（§7） |
| 磁盘 | 开工前 40G/25G used/15G avail (63%) → 收工 40G/29G used/12G avail (71%)；全程未低于 5G 警戒线 |

> **数字口径（必读）**：本报告所有 E2E 数字分两套，来源不同，不要混用——
> - **A 套 = 构造数据**（§3）：全新空库 `sanguai_db`，日期 2026-12-03，5 条**脚本构造的**提问（含 3 条 shop 上下文、2 条游客上下文），用来打穿 6 条场景的 API 分支。这些是**测试输入**，不是业务数据。
> - **B 套 = 真实库只读副本**（§4）：来自共享工作区 `runtime/run/sanguai_db` 的 `cp -a` 副本，13 条既有 `chatlog` 记录，日期 2026-12-02。**原库未改动**，迁移是在副本上跑的，真实服务尚未迁移。
> - **C 套 = 静态阅读**：契约 4 项核对（§6）以 HEAD 源码为准，运行行为作为旁证。

## 1. 复核对象与隔离

### 1.1 HEAD（`evidence/00-head.txt` 原文）

```text
5ca1ec8f62ee3df1af3fa9ec580be20929dfe378
5ca1ec8f62ee3df1af3fa9ec580be20929dfe378 acad2b5c7ee94a0489a3ea6409f71091a3b4efc9 8c215ba5baae1a9bd11025487c9e78a9808d864f
```

- `git rev-parse HEAD` 输出与任务给出值 `5ca1ec8f62ee3df1af3fa9ec580be20929dfe378` **一致**。
- 第二行 `git show -s --format='%H %P'`：父提交 `acad2b5`（integration-r2）与 `8c215ba`（gui-polish）。
- 提交主题：`合并：并入 phase2/gui-polish（8c215ba）的界面侧复核证据`（2026-12-03 03:52:49 +0800）。
- 克隆步骤：`git clone` → `git fetch --prune --force` → `git checkout phase2/integration-final`。
- 远端快照（推证物 ref 之前，`evidence/00-remote-before.txt`）：6 个 ref 与本轮操作前一致，本轮**只新增** `phase2/db-final-verify`，未 force push、未改删任何既有 ref。

### 1.2 「代码零改动」核验（对照 `33abecd`）

```text
$ git diff --name-only 33abecd..HEAD -- ':(exclude)docs' ':(exclude)evidence'
（空）
$ git diff --name-only 33abecd..HEAD | grep -c '^evidence/'
81
$ git diff --stat 33abecd..HEAD | tail -1
83 files changed, 2575 insertions(+), 3 deletions(-)
```

- 83 个文件 = 81 个 `evidence/` 文件 + 2 个 `docs/` 文档（`phase2-db-contract.md`、`phase2-merged-verification.md`）。
- `Cargo.toml`、`Cargo.lock`、全部 `.rs` 均在 `33abecd..HEAD` 差异中**不存在**（`evidence/` 下有一个复核工具源码 `mvt-tool-src/`，是证据目录内的独立小程序，不是 workspace 成员，不影响构建；workspace members 仅 `domain/application/infrastructure/ui/server/visitor/merchant`）。
- 结论：提交描述中的「33abecd 代码 + 4 处契约文档修正 + 复核报告 + 81 证据文件，代码零改动」与 git 事实一致。

### 1.3 网络隔离与运行方式

- 所有 E2E（合成与真实库）都在 `unshare -n` 网络命名空间内执行，仅 `ip link set lo up`；服务监听 `0.0.0.0:8642`，用 `127.0.0.1` 访问。
- 每次运行前 `ping` 确认服务起来（`{"ok":true,"service":"sanguai-server"}`），跑完 `port freed`。
- 二进制：debug 构建 `target/debug/sanguai-server`，sha256 `f944b7cb0162c281993865085a0a6e9d4f2c39e2cafd2b44419c9f025bc115c5`（运行目录里的副本逐字节一致）。
- 依赖：dylib 布局（`libsanguai_{domain,application,infrastructure}.so` + `libstd-4bd8b0308e1f99f0.so`），运行前 `ldd` 0 个 not found。

## 2. 单测（铁律允许的唯一 test 命令）

命令（严格单进程串行、debug、仅此一个包）：

```bash
cargo test -p sanguai-infrastructure --lib -- --test-threads=1
```

原始尾部（`evidence/01-cargo-test-infra.log:84-104`）：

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

test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.32s

EXIT=0
```

服务端构建（仅 `-p sanguai-server`，debug）：`Finished \`dev\` profile [unoptimized + debuginfo] target(s) in 4m 12s`，`EXIT=0`（`evidence/02-cargo-build-server-debug.log`）。
**未执行** `cargo build --release` / `--workspace` / 全量编译；`target/` 在全部跑完后已 `rm -rf`。

## 3. 端到端 6 场景（A 套：构造数据）

运行环境：全新空库（`DB_BEFORE_EXISTS=no`），`unshare -n`，`DAY=2026-12-03`。
输入共 5 条提问（2 游客 + 3 店铺），全部 `source=local`、`session_id=null`（阶段 1 兼容路径）。
控制台原始输出：`evidence/e2e-console.txt`；逐项 JSON：`evidence/e2e/s*.json`；脚本：`evidence/scripts/e2e-synthetic.sh`。

| # | 场景 | 关键请求 | 关键返回（原文摘录） | 判定 |
| --- | --- | --- | --- | --- |
| S1 | 咨询增长（游客路径） | 先 `GET /api/stats/today`，再 POST 2 条 visitor chat，再查 stats | before `{"total":0,…,"shop_total":null}` → after `{"total":2,"by_monster":[{dujiao:1},{baibu:1},{yaguai:0}],"shop_total":null}`；两条 chat `session_id:null`，topic=`ticket`/`route` | 通过 |
| S2 | 按店铺（含 `shop_id:null`） | 3 条 shop chat（techang×1、minsu×2）+ 全站 aggregate(days=7) | `shops=[(null,2),(minsu,2),(techang,1)]`；`stats?shop_id=techang` → `total=5, shop_total=1`；`minsu` → `total=5, shop_total=2`；不带 `shop_id` → `shop_total:null`；不存在的店 → **HTTP 404** `店铺不存在：no-such-shop` | 通过 |
| S3 | 按时间窗（今天 vs 2020 空窗） | 写完后取样 `NOW=1796243827215`；今天 `[TODAY_START, NOW]`；2020 `from_ms=1577836800000&to_ms=1577923199999` | 今天 `total=5 daily=[{"day":"2026-12-03","total":5}]`；2020 `total=0 shops=[] daily=[]` | 通过 |
| S4 | 按提问主题与 heat | `GET /api/report/aggregate?days=7` 的 topics + `GET /api/logs/query?topic=` | `stay 2/heat 1.0`；`route 1/0.5`；`shopping 1/0.5`；`ticket 1/0.5`；其余 0/0.0；logs 检索：ticket 1、route 1、stay 2、shopping 1 | 通过 |
| S5 | 迁移幂等（重启） | 跑完后重启 server，再查 storage/stats/logs | 重启前后 `{"version":2,"server_id":"srv-1a23879a372-0000","migrated_at_ms":1796243825522,"logs":5,"sessions":0,"devices":0,"shop_identities":2}` **完全相同**；`stats.total=5`、`logs=5` 不变 | 通过 |
| S6 | report/aggregate 店铺拆分 | `GET /api/report/aggregate?shop_id=techang|minsu|（不带）` | techang `total=1 [baibu:1]`；minsu `total=2 [yaguai:2]`；全站 `total=5`，`shops` 三组与 S2 一致 | 通过 |
| — | **汇总** | — | `DAY=2026-12-03` / `FAIL_COUNT=0` / `OVERALL_FAIL=False` | **6/6** |

补充口径说明（复验中踩到的坑，已确认是脚本问题、非代码问题）：

- `AggregateQuery::last_days(days, now)` 的窗口是 `from_ms = now - days*86400000 + 1, to_ms = now`，**两端都含**；`now` 必须在全部写入**之后**取样，否则窗口右端早于记录 `at_ms`，S3 会得 0。首跑 `NOW_EARLY=1796243812890` 早于记录 `at_ms=1796243812957…3090`，修正为写入后取样 `NOW=1796243827215`，结果 5 条。
- `shops` 按 `BTreeMap<Option<String>, _>` 排序：`None` 恒在最前，然后 `Some` 字典序。断言已按实测顺序 `[(null,2),(minsu,2),(techang,1)]`。
- `ChatRequest.monster` 是**必填**字段（shop 上下文也必填，店铺配置只覆盖展示小妖），缺省会 HTTP 422 `missing field 'monster'`。

## 4. 真实库只读副本（B 套：真实数据）

### 4.1 只读副本与原件保护

```text
SRC=/root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/runtime/run/sanguai_db
cp -a "$SRC" /root/db-final-verify-real/sanguai_db     # 先复制，后只在副本上启动
```

| 检查点 | sha256 | 大小 / mtime |
| --- | --- | --- |
| 原库 before | `381c9fb2244b95b84f48c9a5b0584b39754437fb5398d42ba582660ef8ff16a2` | 138630 / 2026-12-02 22:02:48.018198124 +0800 |
| 副本（复制后） | `381c9fb2244b95b84f48c9a5b0584b39754437fb5398d42ba582660ef8ff16a2` | — |
| 原库 after copy | `381c9fb2244b95b84f48c9a5b0584b39754437fb5398d42ba582660ef8ff16a2` | 同上 |
| **原库 after all（全部跑完）** | **`381c9fb2244b95b84f48c9a5b0584b39754437fb5398d42ba582660ef8ff16a2`** | **138630 / 同上** |
| 副本 after run（迁移已落盘） | `7f6b5eea8fe2b26a71cc8dc386c9aadf9e5a3db665c5d4452669b3bab15204cf` | — |

- **原件 sha256 前后完全一致，`stat` 大小与 mtime 完全一致**：真实库未被读写（`cp -a` 不触碰源）。
- 副本变化只发生在副本上，符合预期（迁移会写 `p2_*` 命名树与 `p2_meta`）。
- 原件在启动任何服务前已有备份：`runtime/backup/sanguai_db_pre_phase2_20261202-212743.tgz`。

### 4.2 旧数据规模（独立核对，不靠推断）

| 方法 | 结果 |
| --- | --- |
| 专用只读小程序 `dump_legacy`（只 `scan_prefix("chatlog:")`） | `chatlog:2026-12-02 len=13`；`TOTAL_LEGACY_RECORDS=13`；`COUNT_KEYS=6` |
| 13 条内容 | 12 条 `shop_id:null`（dujiao 为主）+ 1 条 `shop=techang`（baibu，「胡柚怎么保存」）；**全部 `id=null`** |
| 迁移后 API 复核 | `by_monster` 合计 13、`aggregate` total 13、2026-12-02 日窗 total 13、`logs` 13——三路互证 |

原始输出：`evidence/real/00-legacy-raw.txt`；小程序源码留档 `evidence/scripts/dump_legacy.rs`（独立 example，未提交进仓库）。

### 4.3 迁移结果（真实库副本，首次启动）

```json
{"version":2,"server_id":"srv-1a2387ac965-0000","migrated_at_ms":1796243900773,"logs":13,"sessions":0,"devices":0,"shop_identities":2}
```

| 指标 | 结果 |
| --- | --- |
| `logs` | **13**（= 旧 `chatlog` 13 条，零丢失、零重复） |
| `by_monster` | `[('dujiao',11),('baibu',1),('yaguai',1)]`，合计 13 |
| `shops` 拆分 | `[(null,12),('techang',1)]` |
| `shop_identities` | 2（种子店铺 techang / minsu） |
| `aggregate?days=7` | `total=13`，窗口 `1795639101306..1796243901305`（`now` 在写入后取样） |
| 2026-12-02 日窗（`1796140800000..1796227199999`） | `total=13 daily=[{"day":"2026-12-02","total":13}]` |
| 按店 | techang `total=1 [baibu:1]`；minsu `total=0` |
| 今日（2026-12-03）`/api/stats/today` | `total=0`——**正确**：旧数据是 12-02 的，不是今天，日计数不串天 |
| topics（全站 7 天窗） | `other 10/1.0`、`food 1/0.1`、`shopping 1/0.1`、`ticket 1/0.1`——13 条真实提问里 10 条是寒暄/其他，符合朴素数据 |

### 4.4 重启幂等（真实库副本）

第二次启动（同一副本）后：

```json
{"version":2,"server_id":"srv-1a2387ac965-0000","migrated_at_ms":1796243900773,"logs":13,"sessions":0,"devices":0,"shop_identities":2}
```

- `migrated_at_ms` **不变**（`1796243900773`）、`logs` 不变（13）、`sessions`/`devices` 不变（0）、`stats.total` 不变（0）、`logs_today` 不变（0）。
- 说明 `migrate()` 的版本门闩生效：第二次启动走幂等空操作，**不双计、不重迁**。

## 5. 场景 → API → 存储路径对照（静态阅读）

| 场景 | 入口 | 用例/存储实现 | 关键行为 |
| --- | --- | --- | --- |
| 咨询增长 | `POST /api/chat` | `sled_store.rs:277-322 record()` | 旧键 `count:total/monster/shop/shopmonster:{day}` 与 `chatlog:{day}` 照旧维护，同时写 `p2_logs` 有序键与 `p2_count` 镜像 |
| 按店铺 | `GET /api/report/aggregate` | `domain/src/data_layer.rs` `aggregate_records` | `BTreeMap<Option<String>>` 分组，`None` 在前；`shop_id:null` = 游客未绑定店铺 |
| 时间窗 | `GET /api/report/aggregate?days=N` / `from_ms,to_ms` | `AggregateQuery::last_days` | `[now-N*86400000+1, now]`，两端含 |
| 主题与 heat | `GET /api/report/aggregate` topics / `GET /api/logs/query?topic=` | `domain/src/data_layer.rs:315+` 主题表 | 11 个主题，`heat = asked / 最高 asked`（样本内归一化） |
| 迁移幂等 | 启动时 `migrate()` | `sled_store.rs:707-800` | `p2_meta.schema_version` 门闩 → 扫 `chatlog:` → 种子店铺 → 写 meta/flush；已迁移则返回 `migrated:false` |
| 店铺拆分 | `GET /api/report/aggregate?shop_id=` | `aggregate_records` + `weekly_aggregate` | `weekly_aggregate` = `query(limit 5000)` + `aggregate_records` |

## 6. 契约文档 4 处修正核对（C 套：静态阅读 + 运行旁证）

核对对象：`docs/phase2-db-contract.md`（`5ca1ec8` 内版本）vs HEAD 实际代码。

| # | 契约文档处 | 文档原文要点 | 实际代码（行号） | 结论 |
| --- | --- | --- | --- | --- |
| 1 | §3 错误类型（`docs/phase2-db-contract.md:94`）、§8.1 类型表（`:562`） | `StoreError.code: StoreErrorCode` | `domain/src/data_layer.rs:38-41`：`pub struct StoreError { pub code: StoreErrorCode, pub message: String }`（字段在 `:39`）；枚举 `:21-34`（`InvalidInput/NotFound/Conflict/Io/Schema`，snake_case）；HTTP 映射 `:76-84`（400/404/409/500/500） | **一致** |
| 2 | §4.4（`:360-366`）、§8.1 类型表（`:576`） | `MigrationReport` 五字段：`migrated, legacy_records, shop_identities, from_version, to_version` | `domain/src/data_layer.rs:709-720` 结构体恰为这 5 个字段；`infrastructure/src/sled_store.rs:794-800` 的 `migrate()` 返回 `Ok(MigrationReport{migrated:true, legacy_records, shop_identities, from_version, to_version})` | **一致** |
| 3 | §8.1 阶段 1 保留类型（`:583-584`） | `DailyStats{total,by_monster}`；`StatsToday{total,by_monster,shop_total?}`；并注明来自 `domain/src/lib.rs` | `domain/src/lib.rs:200-203` `pub struct DailyStats { pub total: u64, pub by_monster: Vec<MonsterCount> }`；`:477-483` `pub struct StatsToday { pub total, pub by_monster, #[serde(default)] pub shop_total: Option<u64> }` | **一致** |
| 4 | §4.6（`:436`） | `/api/stats/today?shop_id`：`total` 恒为**全站**今日总数；只有 `by_monster` 与 `shop_total` 是 `shop_id` 口径；不带 `shop_id` 时 `shop_total:null` | 路由 `infrastructure/src/http_server.rs:231-238`；门面 `application/src/lib.rs:319-326`（`total: daily.total` 不带店铺过滤，`shop_total: shop_id.map(...)`）；存储 `sled_store.rs:337-374`（total 读 `count:total:{day}`，by_monster 按 shop 前缀）与 `:376-384`（`today_shop_total` 读 `count:shop:{shop_id}:{day}`）。运行旁证：A 套 `stats?shop_id=techang` → `total=5 / shop_total=1`；不带 shop_id → `shop_total:null` | **一致** |

补充：文档 `:586-588` 的「复核修正（2026-12-03）」注记与 `docs/phase2-merged-verification.md` §6.3 互相引用，提交链 `116b6e2`（仅文档）→ `a358693`（并入）可追溯，本轮未发现文档与代码再有出入。

## 7. 铁律执行记录

| 铁律 | 执行情况 |
| --- | --- |
| ① 禁止 release / `--workspace` 全量编译 | 全程只跑过：`cargo test -p sanguai-infrastructure --lib -- --test-threads=1`（单进程串行）、`cargo build -p sanguai-server`（debug）。无 `--release`、无 `--workspace`、无其他包构建（一次 `-p domain -p application -p infrastructure` 手工构建造成了 feature 不一致，已纠正并用 server 构建产物替换，见 §8）。`find /root/db-final-verify /root/db-final-verify-e2e /root/db-final-verify-e2e-bin /root/db-final-verify-real /root/db-final-verify-dbg2 -type d -name release` → **0 条**（`evidence/final/05-disk-release.txt`）；`target/` 已删（`TARGET_ABSENT`）。 |
| ② 独立克隆目录 | 全部工作在 `/root/db-final-verify` 及其运行目录 `/root/db-final-verify-{e2e,e2e-bin,real,dbg2}`、证据 `/root/db-final-verify-evidence`；未进共享工作树、未动他人检出。 |
| ③ 真实库只读副本 | `cp -a` 副本后只在副本上启动；原件 sha256/大小/mtime 前后一致（§4.1）；恢复命令见 §10.1。 |
| ④ 不 force push / 不改既有 ref | 只新增 `refs/heads/phase2/db-final-verify`（普通 push，非 force）；其余 6 个远端 ref 前后一致（`evidence/00-remote-before.txt` vs 推送后 §11）。 |

### 7.1 磁盘（`df -h /`）

| 时点 | Size | Used | Avail | Use% |
| --- | --- | --- | --- | --- |
| 开工前（克隆前） | 40G | 25G | **15G** | 63% |
| 克隆后 | 40G | 26G | 15G | 63% |
| debug 构建 + 全部 E2E 跑完（target 未删） | 40G | 31G | **9.6G** | 77% |
| **删除 `target` 后（收工）** | 40G | 29G | **12G** | 71% |

- 全程可用空间最低 9.6G，未触及 5G 停手线。
- 收工各目录：clone 223M（删 target 后）、`-e2e` 314M、`-e2e-bin` 314M、`-real` 315M、`-dbg2` 314M、`-evidence` 224K。这些运行目录是可复现证据，可随时删除（不影响仓库与工作区）。

## 8. 复验中发现并处理的问题（诚实记录）

| 问题 | 现象 | 定位 | 处理 |
| --- | --- | --- | --- |
| 工具链不匹配 | 系统 `/usr/bin/cargo`（rustc 1.85.1）编译失败：`icu_* 2.4.0 requires rustc 1.88`、`idna_adapter 1.2.2 requires rustc 1.86` | 系统工具链过旧 | 改用 rustup stable 1.100.1；其 libstd hash `4bd8b0308e1f99f0` 与仓库既有产物一致 |
| dylib 运行缺库 | `libstd-4bd8b0308e1f99f0.so => not found` | debug 产物未带 libstd | 从 rustup toolchain 复制到运行目录，`ldd` 0 missing |
| feature 不一致 | 手工只构建三个库时 infrastructure 未带 `http-server`（61.6MB vs 91.6MB） | 手工 `-p` 组合缺 feature | 以 `cargo build -p sanguai-server` 的产物为准，运行前 `ldd` 校验 |
| `monster` 必填 | shop 上下文 chat 返回 HTTP 422 `missing field 'monster'` | `ChatRequest.monster` 必填 | 所有 payload 补 `"monster"` |
| S3 今日窗为 0 | 首跑 `total=0` | `NOW` 在写入前取样 | 改为写入后取样；修正后 5 条 |
| 真实库条数口径 | `strings` 统计得 15（把键名出现次数当记录数） | 统计方法错 | 写只读 `dump_legacy` 小程序独立核对 = **13**，并三路 API 互证 |
| 证据路径误读 | 「今日统计为 0」自检曾误读 minsu 文件 | 脚本断言读错文件 | 补 `s2-stats-noshop.json`，重新断言 |

以上全部最终 `FAIL_COUNT=0`；无一是产品代码缺陷，均为环境/脚本问题。

## 9. 证据清单（`/root/db-final-verify-evidence/`）

```text
00-head.txt                     HEAD 原文
00-remote-before.txt            推送前远端 6 个 ref 快照
01-cargo-test-infra.log         单测完整输出（14 passed）
02-cargo-build-server-debug.log debug 构建输出
e2e-console.txt                 A 套 6 场景完整控制台（含断言与汇总）
e2e/s1-*.json … s5-*.json        A 套逐接口原始 JSON（26 个）
real-console.txt                B 套真实库完整控制台
real/00-legacy-raw.txt          旧库独立 dump（13 条）
real/01-storage-migrated.json   迁移后 storage 原文
real/02-stats-today.json …      今日/日志/7 天窗/日窗/分店/重启（11 个）
scripts/e2e-synthetic.sh        A 套脚本（可复现）
scripts/e2e-real-db.sh          B 套脚本（可复现）
scripts/dump_legacy.rs          旧库只读 dump 小工具源码
final/04-disk-history.txt       磁盘时间线
final/05-disk-release.txt       收工 df + release 目录计数
final/06-remote-after.txt       推送证物 ref 后的远端 ref 快照（既有 6 ref 未变）
```

## 10. 回滚命令

### 10.1 真实库（B 套的兜底；本轮原库未改动，仅作预案）

```bash
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/runtime
# 0) 核对原库仍为阶段 2 前状态（应为 381c9fb2…f16a2）
sha256sum run/sanguai_db/db
# 1) 停服务（pid 文件在 run/ 下；进程不在时 kill 报错可忽略）
kill "$(cat run/server.pid 2>/dev/null)" 2>/dev/null || true
# 2) 当前库整目录改名留档（不删除）
mv run/sanguai_db "run/sanguai_db.phase2.$(date +%Y%m%d-%H%M%S)"
# 3) 解回阶段 2 之前的快照（包内自带 run/sanguai_db/ 路径）
tar -xzf backup/sanguai_db_pre_phase2_20261202-212743.tgz run/sanguai_db
# 4) 重启（必须 cd 到可执行文件所在目录，库路径是 exe 相对路径）
cd run && ./sanguai-server --headless &
```

> 本轮未对 `runtime/run/sanguai_db` 执行任何写操作，上述命令只是恢复预案；若将来真实服务迁移后需回滚，按此执行即可。

### 10.2 本轮证物 ref（可选）

```bash
# 仅删除本轮新增的证物 ref（不影响任何既有分支；确认不再需要时执行）
git push origin --delete phase2/db-final-verify
# 本地克隆与运行目录可直接删除（无远端影响）
rm -rf /root/db-final-verify /root/db-final-verify-e2e /root/db-final-verify-e2e-bin /root/db-final-verify-real /root/db-final-verify-dbg2
```

## 11. 交付与复现入口

- 报告路径：`docs/phase2-final-db-verify.md`（本文件）
- 证物 ref：`phase2/db-final-verify`（基于 `5ca1ec8`，提交内容仅本报告 + `evidence/phase2-final-db-verify/`）
- 工作区副本：`/root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/db-final-verify-delivery/`
- 复现步骤：克隆 → `cargo test -p sanguai-infrastructure --lib -- --test-threads=1` → `cargo build -p sanguai-server` → `unshare -n bash evidence/scripts/e2e-synthetic.sh` / `e2e-real-db.sh`（脚本内已含空库/副本准备与断言）。

### 11.1 一句话结论

`phase2/integration-final` 在 `5ca1ec8` 上：单测 14/14、6 场景 E2E 6/6、真实库 13/13 迁移且重启幂等、原件 sha256 不变、契约 4 处修正与代码全部一致、全程无 release 编译且 `release` 目录 0 条——**数据层联合复验通过**。
