# 阶段 2 数据层合并后复核（`phase2/db-merged-verify`）

> 复核对象：`phase2/gui-polish` @ `33abecd`（数据层分支 `phase2/db-layer-evidence` 已经由
> 合并提交 `ee7398f` 并入；`ee12733` 为合并进 HEAD 的数据层提交）。
> 复核时间：2026-12-03 02:06 – 02:44（+0800）。
> 独立克隆：`merged-verify-clone/`（本轮自建，未使用共享工作树，未改动他人检出）。
> 工具链：`cargo 1.100.1` / `rustc 1.100.1`（rustup stable）。
> 原始证据：本仓库 `evidence/phase2-merged-verify/`（下称 `evidence/`）。
> 追补（2026-12-03 02:51，+0800）：按复核结论修正契约文档 4 处，**仅改文档、代码零改动**，
> 见 §6.3；修正提交 `116b6e2`。

## 0. 结论

| 项目 | 结果 |
| --- | --- |
| 单测（`cargo test -p sanguai-infrastructure --lib`） | **14 passed / 0 failed**（`test result: ok. 14 passed`） |
| 端到端 6 条 | **6/6 通过**，`OVERALL_FAIL=0` |
| 迁移幂等 | 通过：重启后记录数、`migrated_at_ms`、`server_id`、旧键均不变 |
| `get_shop` 契约 | **完全一致**（`Result<Shop, String>`；不存在 → HTTP 404，文案一致） |
| `ConsultationQuery.limit` 契约 | **完全一致**（默认 200 / 上限 5000，实测符合） |
| 契约文档问题 | 复核发现 4 处（§8.1 两处字段错误、1 处类型遗漏、1 处作用域未写明），**已修复**：commit `116b6e2`（仅文档，代码零改动；详见 §6.3） |
| 真实库 | 只读副本复核；原库 sha256 前后一致，未做任何改动 |
| release 全量编译 | **未执行**；全程仅 debug，详见 §7 |

> 数字口径：本文件凡标注「**合并后代码实跑**」的结果，都是 HEAD `33abecd` 的 debug 版
> `sanguai-server` 在 `unshare -n` 网络命名空间里真实启动、真实写出/读回的；凡标注
> 「静态阅读」的，来自 HEAD 源码或契约文档本身，没有运行。

## 1. 复核对象与隔离

### 1.1 合并关系（静态阅读 + git 命令）

```
HEAD: 33abecd9e3cbb91faa426298352ccccb0e20bbbc 收口：末端 run 46934879314 产物清单留档与报告定稿
commit ee7398f Merge remote-tracking branch 'origin/phase2/db-layer-evidence' into phase2/gui-polish
  parents: 1c56774（GUI 一路）, ab0727f（数据层实测记录）
commit ee12733 数据层落地：会话/咨询/设备/店铺标识与周报聚合（阶段 2）
```

- `ee7398f` 是 HEAD 的祖先；`ab0727f`、`ee12733`、`1c56774` 均为 HEAD 祖先（`git merge-base --is-ancestor` 逐项验证）。
- `git diff ee12733 HEAD -- domain application infrastructure server` **输出为空**：
  合并后 HEAD 在数据层四个 crate 上与已验证的 `ee12733` 代码完全一致。
- HEAD 上 `docs/phase2-db-contract.md` 的 blob 为 `b6add5dae9e37b118a7eb2d62ed01a0322073e0a`，
  sha256 `ccc8e135…b0a612`，与 `db-phase2-delivery/docs/phase2-db-contract.md` 逐字节一致。
  该 blob 是复核对象（`33abecd`）上的文档；修正提交 `116b6e2` 后，本复核分支上改为
  `7562b81`（看 `116b6e2^..116b6e2` 的差异即可）。**复核对象 `33abecd` 未变**。

原始记录：`evidence/03-ancestry-and-diff.txt`。

### 1.2 隔离方式

- 服务端与客户端同处一个 `unshare -n` 网络命名空间，**只有 loopback**；宿主机上另一路
  `0.0.0.0:8642` 的进程（`/root/p2repo2/bin/sanguai-server`）在该命名空间内不可见，
  不会写脏复核库。
- 新命名空间的 `lo` 默认 DOWN，脚本开头 `ip link set lo up`，否则连 127.0.0.1 也不通。
- 服务端库路径是「可执行文件同目录/sanguai_db」，因此 run 目录里放 server + dylib + 库副本。
- `evidence/19-netns-lo.txt`：`lo UNKNOWN 127.0.0.1/8 ::1/128`。

## 2. 单测

命令（debug、单线程、只测 infrastructure lib，不触发 UI/server 构建）：

```bash
cd merged-verify-clone
cargo test -p sanguai-infrastructure --lib -- --test-threads=1
```

原始输出（`evidence/10-cargo-test.log` 第 86–102 行，**合并后代码实跑**）：

```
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

test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s
```

构建与运行日志开头为 `Finished \`test\` profile [unoptimized + debuginfo] target(s) in 50.57s`，
证明是 debug test profile，不是 release。

## 3. 端到端（6 条场景）

### 3.0 方法与数据来源

- 客户端：独立复核工具 `merged-verify-tools/`（不属于被测仓库，只用 `serde_json` + `sled 0.34`
  + `chrono`，外加 std 手写 HTTP/1.1；二进制 `mvt`）。它只按 HTTP 契约调用服务端，不链接被测 crate。
- 测试库：以「阶段 1 形状的真实库同源副本」为底（保留 `seeded`/`kb`/`shops`/`app_token`），
  用 `mvt seedlegacy` 清掉旧 `chatlog:*`/`count:*`，改写 3 条 `chatlog:2026-12-03` 记录
  （ts 为当时往前约 10 分钟）与阶段 1 的 6 个 `count:*` 键，并清空 `p2_*` 树与迁移门闩
  （产物 `merged-verify-run/seedgen/db-p1`，sha256
  `8f453ec89d4441d37143b505dada140b2a7c4e18180c5a935ef8f30314893e18`）。
  服务端启动时走真实 `migrate()` 把它们迁进 `p2_logs`。
- **注意**：6 条 E2E 的数字是「**合并后代码处理构造数据**」实跑出来的，不是真实库数据；
  真实库只读副本的实跑结果单独见 §5。这样安排是因为真实库的记录日期是 2026-12-02，
  无法稳定构造「今天/空窗」等断言。
- 每条场景以一行 JSON 落盘，客户端 `pass:false` 时进程退出 1；脚本汇总 `OVERALL_FAIL`。

运行命令：

```bash
unshare -n bash evidence/phase2-merged-verify/run-e2e.sh \
  <run_dir> <mvt> <evidence/phase2-merged-verify>
unshare -n bash evidence/phase2-merged-verify/run-contract-checks.sh \
  <run_dir> <mvt> <evidence/phase2-merged-verify>
```

原始控制台：`evidence/30-e2e-console.log`（`OVERALL_FAIL=0`）、`evidence/33-contract-console.log`。

### 3.1 咨询数增长（发一条提问后 total +1、对应小妖 +1）— 通过

**合并后代码实跑**（`evidence/21-chat-growth.json`，节选；其余 check/detail 字段略）：

```json
{"scenario":"chat-growth","pass":true,"checks":[
 {"check":"total_before_3","ok":true},{"check":"total_after_4","ok":true},
 {"check":"dujiao_before_1","ok":true},{"check":"dujiao_after_2","ok":true},
 {"check":"storage_logs_before_3","ok":true},{"check":"storage_logs_after_4","ok":true},
 {"check":"chat_topic_ticket","ok":true},{"check":"chat_session_null_legacy_path","ok":true}],
 "detail":{"before_stats":{"by_monster":[
   {"count":1,"monster":"dujiao"},{"count":1,"monster":"baibu"},{"count":1,"monster":"yaguai"}],
   "shop_total":null,"total":3},
 "after_stats":{"by_monster":[
   {"count":2,"monster":"dujiao"},{"count":1,"monster":"baibu"},{"count":1,"monster":"yaguai"}],
   "shop_total":null,"total":4},
 "chat":{"session_id":null,"source":"local","topic":"ticket"},
 "storage_after":{"devices":0,"logs":4,"sessions":0,"shop_identities":2,"version":2}}}
```

要点：`POST /api/chat`（阶段 1 兼容路径，不带 device/session）后 `total` 3→4、`dujiao` 1→2、
`/api/storage/info` 的 `logs` 3→4，响应 `topic:"ticket"`、`session_id:null`。

### 3.2 按店铺（含未绑定店铺）— 通过

**合并后代码实跑**（`evidence/22-shops.json`，节选）：

```json
{"scenario":"shops","pass":true,
 "detail":{"aggregate_all":{
   "total":5,
   "shops":[{"shop_id":null,"total":3,
             "by_monster":[{"count":2,"monster":"dujiao"},{"count":0,"monster":"baibu"},{"count":1,"monster":"yaguai"}]},
            {"shop_id":"techang","total":2,
             "by_monster":[{"count":0,"monster":"dujiao"},{"count":2,"monster":"baibu"},{"count":0,"monster":"yaguai"}]}],
   "daily":[{"day":"2026-12-03","total":5}]},
 "aggregate_techang":{"total":2,
   "shops":[{"shop_id":"techang","total":2,"by_monster":[{"count":0,"monster":"dujiao"},{"count":2,"monster":"baibu"},{"count":0,"monster":"yaguai"}]}]},
 "aggregate_minsu":{"total":0,"shops":[],"daily":[],"by_source":[]}}}
```

要点：未绑定店铺的 3 条以 `shop_id:null` 独立成组；`?shop_id=techang` 只返回该店 2 条；
`?shop_id=minsu`（真实库有该店但无咨询）返回 0 且 `shops[]`/`daily[]` 为空，不伪造样例。

### 3.3 按时间窗（今天 / 空窗）— 通过

**合并后代码实跑**（`evidence/23-window.json`，节选）：

```json
{"scenario":"window","pass":true,
 "detail":{"today_window":{"total":5,"from_ms":1796227200000,"to_ms":1796313599999,
   "daily":[{"day":"2026-12-03","total":5}],
   "shops":[{"shop_id":null,"total":3},{"shop_id":"techang","total":2}]},
 "empty_window":{"total":0,"from_ms":1577836800000,"to_ms":1577923199999,
   "daily":[],"shops":[],"by_source":[],
   "topics":[{"topic":"ticket","asked":0,"heat":0.0},{"topic":"shopping","asked":0,"heat":0.0}]}}}
```

要点：今天窗口（本地 00:00:00.000–23:59:59.999）收 5 条且只 1 天；2020-01-01 窗口收 0 条，
`daily[]`/`shops[]`/`by_source[]` 为空，11 个主题 `asked` 全 0、`heat` 全 0.0。

### 3.4 按提问主题 — 通过

**合并后代码实跑**（`evidence/24-topic.json`，节选）：

```json
{"scenario":"topic","pass":true,"checks":[
  {"check":"topic_ticket_1","ok":true},{"check":"topic_legend_1","ok":true},
  {"check":"topic_shopping_2","ok":true},{"check":"topic_hours_1","ok":true},
  {"check":"agg_ticket_1","ok":true},{"check":"agg_legend_1","ok":true},
  {"check":"agg_shopping_2","ok":true},{"check":"agg_heat_max_1","ok":true},
  {"check":"agg_heat_half","ok":true},{"check":"agg_topics_11","ok":true}],
 "detail":{"ticket_logs":["江郎山门票多少钱"],
  "legend_logs":["衢州三怪是哪三小妖"],
  "shopping_logs":["胡柚多少钱一箱","胡柚多少钱一箱"],
  "agg":{"topics":[
    {"topic":"shopping","asked":2,"heat":1.0},
    {"topic":"hours","asked":1,"heat":0.5},
    {"topic":"legend","asked":1,"heat":0.5},
    {"topic":"ticket","asked":1,"heat":0.5}]}}}
```

要点：`/api/logs/query?topic=` 逐主题返回 1/1/2（另补测 `hours` 为 1）；聚合里
`asked` 与日志条数一致，`heat = asked / 窗口内最高 asked`（shopping 2/2=1.0，其余 1/2=0.5）；
主题表共 11 项。

### 3.5 迁移幂等（重启后不重复计数）— 通过

**合并后代码实跑**：第一次启动完成迁移并写入新咨询，停服重启后（`evidence/28-idempotent-http.json`）：

```json
{"scenario":"idempotent","pass":true,"checks":[
 {"check":"storage_migrated","ok":true},{"check":"storage_logs_still_6","ok":true},
 {"check":"storage_sessions_1","ok":true},{"check":"storage_devices_1","ok":true},
 {"check":"storage_shop_identities_2","ok":true},{"check":"stats_total_still_6","ok":true},
 {"check":"logs_today_still_6","ok":true},{"check":"agg_total_still_6","ok":true}],
 "detail":{"storage":{"devices":1,"logs":6,"migrated_at_ms":1796236254567,
   "server_id":"srv-1a238061d67-0000","sessions":1,"shop_identities":2,"version":2},
 "stats":{"total":6},"logs_count":6,"aggregate_total":6}}
```

直接读库对比（`evidence/27-db-meta-before-restart.json` 与 `29-db-meta-after-restart.json` 完全相同）：

```json
{"scenario":"readmeta","schema_version":2,"migrated_at_ms":1796236254567,
 "server_id":"srv-1a238061d67-0000","seeded":true,"chatlog_days":["2026-12-03"],
 "p2_logs":6,"p2_count_keys":8,"p2_sessions":1,"p2_devices":1,
 "legacy_chatlog_keys":1,"legacy_count_keys":6}
```

`evidence/2a-idempotent-meta.json`：

```json
{"scenario":"idempotent-meta","pass":true,"checks":[
 {"check":"migrated_at_ms_unchanged","ok":true},{"check":"p2_logs_unchanged","ok":true},
 {"check":"p2_count_unchanged","ok":true},{"check":"legacy_keys_untouched","ok":true},
 {"check":"server_id_stable","ok":true}],
 "migrated_at_ms_before":1796236254567,"migrated_at_ms_after":1796236254567}
```

要点：第二次启动命中 `schema_version >= 2` 门闩，`migrate()` 为空操作；记录数、计数键、
旧 `chatlog`/`count` 键、`server_id`、`migrated_at_ms` 全部不变，未重复计数。

### 3.6 `/api/report/aggregate` 按店铺拆分 — 通过

**合并后代码实跑**：全量、单店、空店三种查询见 §3.2；追加会话/设备后（`evidence/25-session-path.json`）：

```json
{"scenario":"session-path","pass":true,"checks":[
 {"check":"chat_session_id_present","ok":true},{"check":"chat_topic_route","ok":true},
 {"check":"session_listed","ok":true},{"check":"device_listed","ok":true},
 {"check":"agg_total_6","ok":true},{"check":"agg_sessions_1","ok":true},
 {"check":"agg_devices_1","ok":true}],
 "detail":{"chat":{"session_id":"sess-1a238061e8d-0003","topic":"route"},
 "sessions":[{"id":"sess-1a238061e8d-0003","device_id":"dev-merged-verify-0001"}],
 "devices":[{"device_id":"dev-merged-verify-0001","discoveries":1}],
 "aggregate":{"total":6,"sessions":1,"devices":1,
   "shops":[{"shop_id":null,"total":4},{"shop_id":"techang","total":2}]}}}
```

要点：带 `device_id` 的提问走会话路径，`aggregate` 的 `total` 6 与 `shops` 拆分（4+2）自洽，
`sessions`/`devices` 去重后各 1。

### 3.7 契约补充场景（第三轮只读，同一库）

- `stats-shop`（`evidence/31-stats-shop.json`）：`?shop_id=techang` 时 `total:6`（全站）、
  `shop_total:2`、`by_monster` 中 `baibu:2`、其余 0；`?shop_id=minsu` 时 `total:6`、
  `shop_total:0`、`by_monster` 全 0。
- `shop-contract`（`evidence/31b-shop-contract.json`）：`GET /api/shops/techang` → 200，
  `id:"techang"`、`name:"南孔有礼特产铺"`；`GET /api/shops/no-such-shop-xyz` → **404**，
  响应体纯文本 `店铺不存在：no-such-shop-xyz`。
- `query-limits`（`evidence/32-query-limits.json`）：默认返回 6 条；`limit=2` → 2；
  `offset=1&limit=1` → 1；`limit=9999` → 6（被夹到上限，不报错）。

## 4. 迁移幂等之外的运维注意：sled 异步 flush

第一次完整 E2E 曾出现**幂等场景假阴性**：停止服务端用 SIGTERM，sled 0.34 默认约 500ms
异步 flush，刚写入的 3 条新咨询/会话/设备尚未落盘就被杀；重启后 `p2_logs=3`、`sessions=0`、
`devices=0`，于是 `storage_logs_still_6` 等断言失败。迁移数据本身在（`migrate()` 末尾显式
`db.flush()`），失败的只是「迁移后新增、尚未 flush」的记录。

修正测试操作（停服前 `sleep 2`）后全量重跑通过。为确认这不是迁移 bug，另做了独立复现实验
（`evidence/repro-flush-loss.sh`，**合并后代码实跑**）：

```json
chat post 后内存视图: storage.logs=4
readmeta after kill:  {"p2_logs":3,"p2_sessions":0,"p2_devices":0}   ← 重启后新增那条丢了
state after restart:  {"logs_count":3,"aggregate_total":3}
```

原始输出：`evidence/17b-chat-before-kill.json`、`17c-readmeta-after-kill.json`、
`17e-state-after-restart.json`、`17-flush-loss-repro-console.log`。

结论：这是**服务端没有优雅停机、`record()` 不强制 flush** 的可靠性缺口（最多丢约 500ms
写入），不是迁移幂等问题。复核脚本据此在停服前等待 2s；生产环境建议补优雅停机或写入后
同步 flush——本轮只做复核，未改代码。

> **后续修复（`phase2/flush-fix`）**：该缺口已用最小改动修复——服务端在 SIGTERM / SIGINT
> 上先停止接受新请求（`axum` 优雅停机），再显式 `sled::Db::flush()`，最后退出。修复后同一
> 「写入后立刻 SIGTERM」脚本复测：8/8 条记录全部在库，逐条 id / user / monster / answer /
> at_ms / topic 全匹配；六条 E2E 不再需要 `sleep 2` 兜底。证据见 `evidence/phase2-flush-fix/`，
> 数据模型、键空间与契约文档均未改动。

## 5. 真实库只读副本复核

真实库：`runtime/run/sanguai_db`（阶段 1 形状，`schema_version` 为空、`chatlog:2026-12-02`
共 13 条）。全程只 `cp -a` 到临时目录，再用合并后 server 打开副本；原库 sha256 前后一致。

```bash
# 只读副本（原库不打开、不写入）
cp -a runtime/run/sanguai_db /tmp/realcopy.XXXX/server/sanguai_db
```

**合并后代码实跑**（`evidence/18-real-copy-console.log`、`18c-real-baseline.json`）：

```json
{"scenario":"baseline","storage":{"logs":13,"sessions":0,"devices":0,
 "shop_identities":2,"version":2,"server_id":"srv-1a238116551-0000",
 "migrated_at_ms":1796236993873},"stats":{"total":0},"logs_count":0}
```

- 迁移把真实库的 13 条旧记录全部搬进 `p2_logs`，id 为 `legacy-2026-12-02-0000` … `-0012`；
  全时间窗查询 `evidence/18i-real-logs-all.json`：13 条，按天直方图 `2026-12-02 13`；
  聚合 `evidence/18j-real-agg-all.json`：`total:13`、`daily:[{"day":"2026-12-02","total":13}]`、
  `by_monster: dujiao 11 / baibu 1 / yaguai 1`。
- 因为复核当天是 2026-12-03，`/api/stats/today` 与 `/api/logs/today` 为 0 属预期
  （`18k-real-logs-today.json`），不是丢数据。
- 重启后 direct-read 元信息逐字段不变（`18d`/`18g`），`18h-real-copy-idempotent-meta.json`
  `pass:true`、`migrated_at_ms` 稳定；原库 sha 前后均为
  `381c9fb2244b95b84f48c9a5b0584b39754437fb5398d42ba582660ef8ff16a2`。

## 6. 契约一致性核对（`docs/phase2-db-contract.md`）

### 6.1 `get_shop` — 一致

- 契约 §4.4：`pub fn get_shop(&self, shop_id: &str) -> Result<Shop, String>;`
  （`docs/phase2-db-contract.md` 第 399 行）。
- 代码：`application/src/lib.rs:253-255`，返回 `Result<Shop, String>`，内部 `must_shop` →
  `format!("店铺不存在：{shop_id}")`（`application/src/lib.rs:239-243`）。
- HTTP：`infrastructure/src/http_server.rs:135-140`，错误经 `err_status` 映射；实测 404 文案
  与代码一致（§3.7）。
- trait 侧 `ShopRepository::get_shop(&self, id: &str) -> Option<Shop>`（`domain/src/lib.rs:216`）
  在契约 §8.2 未列出，但**不构成矛盾**（门面签名才是 GUI 依赖面），仅记录为「未列出」。

### 6.2 `ConsultationQuery.limit` — 一致

- 契约 §4.3：`limit: Option<usize>, // 默认 200，上限 5000`（第 255 行）；§8.1 表格同值（第 569 行）。
- 代码：`QUERY_DEFAULT_LIMIT = 200`、`QUERY_MAX_LIMIT = 5000`
  （`infrastructure/src/sled_store.rs:19-20`），应用处 `.unwrap_or(QUERY_DEFAULT_LIMIT).min(QUERY_MAX_LIMIT)`
  （同文件 477-478）；`weekly_aggregate` 覆盖实现取 `Some(QUERY_MAX_LIMIT)`（483-492）。
- 实测（§3.7）：默认、`limit=2`、`offset+limit`、`limit=9999` 的行为与上述一致。
- 顺带核对 `SessionQuery.limit` 默认 100 / 上限 1000（`sled_store.rs:598`）与 §8.1 一致。

### 6.3 发现的契约文档问题（4 处，**已修复**：commit `116b6e2`）

> 修复提交：`116b6e20f0c23739edc0f71a614ca6f9a013e157`（2026-12-03 02:51，+0800），
> 只改 `docs/phase2-db-contract.md` 一个文件（`git show --numstat 116b6e2` → `14 3`），
> **被测代码一行未动**，因此未重跑单测 / E2E（没有触发重跑的条件）。
> 上述行号修正前后相同（436 / 562 / 576，均为一对一替换）；#3 的 11 行插在旧第 578 行之后，
> 新文档中占 579-589 行（`DailyStats` 在 583、`StatsToday` 在 584）。

| # | 位置（修正后行号） | 修正前文档写法 | 合并后代码 / 实测依据 | 修复内容 | 状态 |
| --- | --- | --- | --- | --- | --- |
| 1 | §8.1 表格 `MigrationReport` 行（第 576 行） | `from_version, to_version, migrated_logs, already_current` | `domain/src/data_layer.rs:711-720`：`migrated, legacy_records, shop_identities, from_version, to_version`（§4.4 第 360-366 行本来就正确，同一文档自相矛盾） | 字段改为与代码一致的 5 个，并注明「字段与 §4.4 一致」 | **已修复** |
| 2 | §8.1 表格 `StoreError` 行（第 562 行） | `code: ErrorCode` | `domain/src/data_layer.rs:38-40`：`pub code: StoreErrorCode`（枚举定义在同文件 23-34；§3 第 85 行本来就正确） | 改为 `code: StoreErrorCode` | **已修复** |
| 3 | §8.1 类型清单（第 578 行后新增） | 未列 `DailyStats` / `StatsToday` | `domain/src/lib.rs:200`：`DailyStats{total, by_monster}`（仓储 `today_stats` 返回）；`domain/src/lib.rs:477-484`：`StatsToday{total, by_monster, shop_total?}`（`shop_total` 带 `#[serde(default)]`，门面 / HTTP 出参） | 新增 11 行「阶段 1 已存在、阶段 2 仍对外可见的统计类型」小表，附复核修正注 | **已修复** |
| 4 | §4.6 `/api/stats/today` 行（第 436 行） | 只写 `?shop_id` → `StatsToday{total,by_monster,shop_total?}`，未说明作用域 | `application/src/lib.rs:319-326`：`total`/`by_monster` 来自全站的 `today_stats()`，`shop_total` 仅在带 `shop_id` 时填 `today_shop_total(id)`；实测见 §6.3.1-A/B（techang `total:6` / `baibu:2` / `shop_total:2`） | 补「作用域」说明：`total` 恒为全站，`by_monster`/`shop_total` 才是该店口径；不带 `shop_id` 时 `shop_total: null` | **已修复** |

另外：`get_shop` 门面签名、`ConsultationQuery.limit` 200/5000、`SessionQuery.limit` 100/1000
三处**完全一致**，无出入，无需修改。

#### 6.3.1 字段名依据（复用复核存档的实跑输出）

> 单测与 E2E **未重跑**（`116b6e2` 只含 1 个 `.md` 文件，无代码变更）。下列响应体全部摘自
> 复核轮「合并后代码实跑」的存档（`evidence/`）；`curl` 命令行是按 MVT 客户端实际发出的
> `GET <path>` + `X-App-Token` 头写成的**等价复现命令**，本次没有重新执行（复核用的
> `merged-verify-run/` 与 MVT 二进制在复核结束清理磁盘时已删除）。响应体保留存档原文，
> 仅把多行 JSON 折行排版；MVT 工具用 `serde_json::Value` 二次序列化，键序为字母序，字段值未改。

**A. `/api/stats/today?shop_id` 的作用域（问题 3、4 的出参字段 + 问题 4 的实测）**

```bash
curl -s -H 'X-App-Token: sanguai-demo' \
  'http://127.0.0.1:8642/api/stats/today?shop_id=techang'
# {"by_monster":[{"count":0,"monster":"dujiao"},{"count":2,"monster":"baibu"},
#  {"count":0,"monster":"yaguai"}],"shop_total":2,"total":6}
curl -s -H 'X-App-Token: sanguai-demo' \
  'http://127.0.0.1:8642/api/stats/today?shop_id=minsu'
# {"by_monster":[{"count":0,"monster":"dujiao"},{"count":0,"monster":"baibu"},
#  {"count":0,"monster":"yaguai"}],"shop_total":0,"total":6}
```

`total` 两次都是 6（全站今日总数）；techang 的 2 只落在 `by_monster.baibu` 与 `shop_total`；
minsu 从未绑定过咨询，`by_monster` 全 0、`shop_total:0`，但 `total` 仍是 6。
来源：`evidence/31-stats-shop.json` 的 `detail.techang` / `detail.minsu`（同库 6 条构造数据，§3.7）。

**B. 不带 `shop_id` 时 `shop_total: null`（问题 3 的 `Option` 与问题 4 补充句）**

```bash
curl -s -H 'X-App-Token: sanguai-demo' 'http://127.0.0.1:8642/api/stats/today'
# {"by_monster":[{"count":0,"monster":"dujiao"},{"count":0,"monster":"baibu"},
#  {"count":0,"monster":"yaguai"}],"shop_total":null,"total":0}
```

来源：`evidence/18f-real-baseline-after-restart.json` 的 `stats` 字段（真实库只读副本迁移后
重启，§5；当天是 12-03 而数据都在 12-02，故 `total:0`，与字段形状无关）。

**C. `/api/logs/query` 与 `/api/report/aggregate`（全时间窗、真实库只读副本）**

```bash
curl -s -H 'X-App-Token: sanguai-demo' \
  'http://127.0.0.1:8642/api/logs/query?limit=5000&from_ms=0&to_ms=9999999999999' \
  | jq -c '{n:length, first:.[0]}'
# {"n":13,"first":{"ts":"22:02:47","context":"visitor","shop_id":null,
#  "monster":"dujiao","user":"衢州有什么好玩的","answer":"…","source":"local",
#  "id":"legacy-2026-12-02-0012","session_id":null,"device_id":null,
#  "channel":"visitor","at_ms":1796220167000,"topic":"other","day":"2026-12-02"}}
curl -s -H 'X-App-Token: sanguai-demo' \
  'http://127.0.0.1:8642/api/report/aggregate?from_ms=0&to_ms=9999999999999' \
  | jq -c '{total,daily,by_monster}'
# {"total":13,"daily":[{"day":"2026-12-02","total":13}],
#  "by_monster":[{"monster":"dujiao","count":11},{"monster":"baibu","count":1},
#  {"monster":"yaguai","count":1}]}
```

来源：`evidence/18i-real-logs-all.json`、`18j-real-agg-all.json`；上面两行 `{...}` 与
`evidence/18m-real-dates-console.log` 中 `inspect-real-copy-dates.sh` 用 `jq` 打印的
「first record」「aggregate all window」两行逐字一致（§5）。第一条记录里的 `answer` 在
本次引用中缩为 `…`，存档全文未删。

**D. 为什么问题 1、2 只能用源码佐证，不能贴 curl**

```bash
curl -s -H 'X-App-Token: sanguai-demo' 'http://127.0.0.1:8642/api/shops/no-such-shop-xyz'
# 店铺不存在：no-such-shop-xyz          （HTTP 404；来源 evidence/31b-shop-contract.json）
```

- `StoreError` 经 `infrastructure/src/http_server.rs:46-49` 的 `store_status` 只输出纯文本
  `message`（`(code, err.message)`），`code` 字段不进 HTTP 响应——所以「`code: StoreErrorCode`」
  只能以 `domain/src/data_layer.rs:23-40` 与 §3（契约第 85 行，本来就对）为依据。
- **没有任何 HTTP 路由返回 `MigrationReport`**：`/api/storage/info` 返回的是 `SchemaInfo`
  （`http_server.rs:362-363`）；`migrate()` 只在 `SledPlatformStore::open()` 内部调用一次
  （`sled_store.rs:62`；server 入口 `server/src/main.rs:20`）——所以「`MigrationReport` 五个
  字段」只能以 `domain/src/data_layer.rs:711-720` 与 §4.4（契约第 360-366 行，本来就对）为依据。
- 旁证：单测 `fresh_store_migrates_and_seeds_shops`（`infrastructure/src/sled_store.rs:903-914`）
  直接断言 `report.migrated` 与 `report.to_version`，14/14 通过（§2）说明代码里就是这两个
  字段名，旧文档写法与代码不符。

## 7. 磁盘、构建边界与清理

铁律：禁止 `cargo build --release` / `--workspace` / `--all-targets`；只做 debug、单进程串行；
前后各报 `df -h /`；低于 5G 停手。

- 复核前：`/dev/vda1 40G 24G 17G 59% /`（`evidence/00-env.txt`）。
- 复核后：`/dev/vda1 40G 25G 16G 62% /`（`evidence/16-final-state.txt`）。
- 全程 cargo 调用只有两条：`cargo test -p sanguai-infrastructure --lib -- --test-threads=1`
  （`Finished \`test\` profile`）与 `cargo build -p sanguai-server`（`Finished \`dev\` profile`，
  3m51s）；日志见 `evidence/10-cargo-test.log`、`evidence/11-cargo-build-server-debug.log`。
- `find merged-verify-clone merged-verify-tools -type d -name release` 输出为空；
  克隆内 `target/` 已删除（单测后立即 `rm -rf target`）；工具 crate 仅有 `target/debug`（155M，
  复核结束后清理）。
- 独立克隆内 `git status` 只有新增的 `evidence/phase2-merged-verify/` + 本文档。
- 追补（契约文档修正 + 本报告更新）：`/dev/vda1 40G 25G 16G 61% /`；**零 cargo 调用**，
  未生成/残留任何 `target/`（`find` 复核为空），只改了 `docs/` 下两个 `.md`。

## 8. 复现步骤与恢复命令

```bash
# 1) 独立克隆（不复用共享工作树）
git clone <repo> merged-verify-clone && cd merged-verify-clone
git checkout 33abecd

# 2) 单测（debug、串行），跑完删 target
cargo test -p sanguai-infrastructure --lib -- --test-threads=1
rm -rf target

# 3) 构造复核库并跑 6 条 E2E（网络隔离）
unshare -n bash evidence/phase2-merged-verify/run-e2e.sh \
  /path/to/merged-verify-run /path/to/mvt evidence/phase2-merged-verify

# 4) 契约补充检查（同一库、只读）
unshare -n bash evidence/phase2-merged-verify/run-contract-checks.sh \
  /path/to/merged-verify-run /path/to/mvt evidence/phase2-merged-verify

# 5) 真实库只读副本（原库 sha 前后应一致）
unshare -n bash evidence/phase2-merged-verify/repro-real-copy.sh \
  /path/to/merged-verify-run /path/to/runtime/run/sanguai_db /path/to/mvt \
  evidence/phase2-merged-verify

# 6) flush 丢失复现（可选）
unshare -n bash evidence/phase2-merged-verify/repro-flush-loss.sh \
  /path/to/merged-verify-run /path/to/mvt evidence/phase2-merged-verify
```

真实库若需回滚到阶段 2 之前（本轮**未触发**，仅备查）：

```bash
cd runtime
kill "$(cat run/server.pid 2>/dev/null)" 2>/dev/null || true
mv run/sanguai_db "run/sanguai_db.phase2.$(date +%Y%m%d-%H%M%S)"
tar -xzf backup/sanguai_db_pre_phase2_20261202-212743.tgz run/sanguai_db
cd run && ./sanguai-server --headless &
```

备份包内容已核对：含 `run/sanguai_db/`（阶段 2 前整目录）及 `sanguai_db/` 顶层副本。

## 9. 证据文件清单（`evidence/phase2-merged-verify/`）

| 文件 | 内容 |
| --- | --- |
| `00-env.txt` / `12-toolchain.txt` / `16-final-state.txt` | 开始/工具链/结束状态，含盘量 |
| `01-live-db-sha-before.txt` / `16-final-state.txt` | 真实库 sha 前后 |
| `02-binaries-and-copy-sha.txt` | 复核用 server 与库副本 sha |
| `03-ancestry-and-diff.txt` | 合并关系、代码 diff 为空、契约 blob |
| `10-cargo-test.log` | 单测原始日志（14 passed） |
| `11-cargo-build-server-debug.log` | debug server 构建日志 |
| `15-disk-and-no-release.txt` | 盘量、release 目录搜索为空 |
| `19-netns-lo.txt` | 隔离命名空间 loopback |
| `20-baseline.json` … `26-read-state-before-restart.json` | 第一轮 6 条场景 + 重启前状态 |
| `27-db-meta-before-restart.json` / `29-db-meta-after-restart.json` | 直接读库元信息对比 |
| `28-idempotent-http.json` / `2a-idempotent-meta.json` | 重启后幂等断言 |
| `30-e2e-console.log` | 第一轮完整控制台（`OVERALL_FAIL=0`） |
| `31-stats-shop.json` / `31b-shop-contract.json` / `32-query-limits.json` / `33-contract-console.log` | 契约补充场景 |
| `17-*.json` / `17-flush-loss-repro-console.log` | flush 丢失复现 |
| `18*-*.json` / `18-real-copy-console.log` / `18m-real-dates-console.log` | 真实库只读副本实跑 |
| `run-e2e.sh` / `run-contract-checks.sh` / `repro-flush-loss.sh` / `repro-real-copy.sh` / `inspect-real-copy-dates.sh` | 可复现脚本 |

## 10. 未做到 / 限制

1. **6 条 E2E 用的是构造数据**（阶段 1 形状 + `seedlegacy` 写入的 3 条），不是真实库数据；
   真实库数据只做了「只读副本迁移 + 幂等」实跑（§5）。原因是真实库记录都在 2026-12-02，
   无法构造「今天 / 空窗 / 新提问增长」这类断言。此点在 §3.0 已标注，勿把构造数字当真实业务量。
2. **未跑 release 全量编译**，这是铁律要求，不是遗漏；未跑 `--workspace` / `--all-targets`。
3. **未修改被测代码**：本轮只复核。flush 可靠性问题**仍未修**（只记录 + 复现，§4）；
   契约文档 4 处问题已按复核结论修正（commit `116b6e2`，仅 `docs/phase2-db-contract.md`，
   代码零改动，§6.3）。修正时未重跑单测 / E2E——提交里只有 1 个 `.md`，没有可被影响的代码。
4. 真实库未做恢复操作（无需恢复：原库 sha 前后一致，未被打开写入）。
