# 阶段 2 真实数据实测记录

> 被测代码：`phase2/db-layer` @ `ee12733`（本轮仅新增文档提交，代码未变）。
> 测试库：`runtime/sanguai_db` 的**副本**（原库未动，sha256 前后一致）。
> 运行方式：独立网络命名空间（`unshare -n`），排除同时段 GUI 那一路游客端
> 进程的干扰；端口 8642 只对本机会环开放。
> 原始输出：`/root/work/db-phase2-real/evidence-clean/`（01–32 号文件）。

## 0. 环境与可复现命令

```bash
# 原库与副本校验（同一 sha256）
sha256sum runtime/sanguai_db/db
# 57fddec0744143d31cf54cb6c82b7823fc9323e61b54d37d0dc4372e6cd62749

# 实测脚本（在副本上跑，不碰原库）
unshare -n bash -c 'ip link set lo up; /root/work/db-phase2-real/scripts/phase2-e2e.sh'
```

阶段 1 基线对照使用同一份原库副本 + 阶段 1 二进制
（`runtime/run/sanguai-server`，20:33 构建）：

```bash
unshare -n bash -c 'ip link set lo up; /root/work/db-phase2-real/scripts/phase1-baseline.sh'
```

## 1. 迁移后基线（阶段 2，同一副本）

```json
// GET /api/storage/info
{"version":2,"server_id":"srv-1a23776de34-0000","migrated_at_ms":1796226866740,
 "logs":3,"sessions":0,"devices":0,"shop_identities":2}
// GET /api/stats/today
{"total":3,"by_monster":[{"monster":"dujiao","count":1},
 {"monster":"baibu","count":1},{"monster":"yaguai","count":1}],"shop_total":null}
// GET /api/logs/today → 3 条，id 均为 legacy-*
["legacy-2026-12-02-0000","legacy-2026-12-02-0001","legacy-2026-12-02-0002"]
```

阶段 1 旧键 `chatlog:2026-12-02` 的 3 条记录迁移进 `p2_logs`，旧键保留未删；
`count:*` 旧计数保持 3。

## 2. 新增一条咨询：3 → 4

请求（阶段 1 兼容路径，不带 device/session）：

```json
POST /api/chat
{"context":"visitor","monster":"dujiao","message":"江郎山门票多少钱"}
```

响应（新增 `session_id` / `topic` 字段，旧字段不变）：

```json
{"answer":"本小妖答你：门票和开放时间会随季节与官方政策调整……",
 "source":"local","suggestions":[],"session_id":null,"topic":"ticket"}
```

| 口径 | 新增前 | 新增后 |
| --- | --- | --- |
| `/api/stats/today` total | **3** | **4** |
| `by_monster.dujiao` | **1** | **2** |
| `/api/storage/info` logs | **3** | **4** |
| `/api/logs/today` 条数 | **3**（全 legacy） | **4**（3 legacy + `rec-1a23776e701-0001`） |

## 3. 周报聚合（三种查询，真实返回）

### 3.1 按店铺（`GET /api/report/aggregate?days=7`）

```json
{"total":4,"sessions":0,"devices":0,
 "by_monster":[{"monster":"dujiao","count":2},{"monster":"baibu","count":1},
               {"monster":"yaguai","count":1}],
 "by_source":[{"source":"local","count":4}],
 "shops":[{"shop_id":null,"total":3,"by_monster":[...],
           "by_source":[{"source":"local","count":3}]},
          {"shop_id":"techang","total":1,"by_monster":[...],
           "by_source":[{"source":"local","count":1}]}],
 "daily":[{"day":"2026-12-02","total":4}]}
```

- `GET ...&shop_id=techang` → `total=1`，`topics` 中仅 `shopping=1`
- `GET ...&shop_id=minsu` → `total=0`，`shops=[]`，`daily=[]`

### 3.2 按时间窗（`from_ms` / `to_ms` 闭区间）

```json
// 今天 00:00–23:59:59.999 (1796140800000–1796227199999)
{"total":4,"daily":[{"day":"2026-12-02","total":4}],
 "by_monster":[{"monster":"dujiao","count":2},{"monster":"baibu","count":1},
               {"monster":"yaguai","count":1}]}

// 2020-01-01 (1577836800000–1577923199999)
{"total":0,"by_monster":[{...count:0}],"by_source":[],"shops":[],"daily":[]}
```

### 3.3 按提问主题（`GET /api/logs/query?topic=...` + 聚合 `topics[]`）

```json
// topic=ticket   → 1 条：rec-1a23776e701-0001「江郎山门票多少钱」
// topic=legend   → 1 条：legacy-2026-12-02-0000「衢州三怪是哪三小妖」
// topic=shopping → 1 条：legacy-2026-12-02-0002「胡柚多少钱一箱」
```

聚合里的主题热度（`asked / 窗口内最高 asked`）：

```json
[{"topic":"legend","asked":1,"heat":1.0},{"topic":"other","asked":1,"heat":1.0},
 {"topic":"shopping","asked":1,"heat":1.0},{"topic":"ticket","asked":1,"heat":1.0},
 其余 7 个主题 asked=0, heat=0.0]
```

旧形状 `GET /api/report/weekly` 同样可用：4 条有真实提问（`asked>0`），
主题字段正确回填。

## 4. 兼容验证：旧 `chatlog:<day>` 与 `count:*` 不重复计数

同一份原库副本，分别用阶段 1 二进制与阶段 2 二进制跑同样的“看现状 + 加一条提问”：

| 步骤 | 阶段 1（旧二进制） | 阶段 2（新二进制） |
| --- | --- | --- |
| 启动后 stats total | 3 | 3 |
| 启动后 logs/today 条数 | 3（无 id 字段） | 3（id 均为 `legacy-*`） |
| 加一条 ticket 提问后 stats total | **4** | **4** |
| 加一条后 logs/today 条数 | 4（无 id） | 4（3 legacy + 1 `rec-*`） |
| 旧 `count:*` 是否被改写/删除 | — | 否，旧键继续累加 |

结论：迁移把旧日志搬进 `p2_logs` 时给了 `legacy-*` id；查询时按 id 去重，
所以同一批 3 条旧记录在迁移前后只算一次。阶段 2 写入新咨询时旧键与新键同步
累加，两边数字一致（4 = 3 + 1），没有出现 3 → 6/7 的双计。

### 重启幂等

同一库副本重启阶段 2 服务（第二次 `SledPlatformStore::open`）：

```json
{"version":2,"server_id":"srv-1a23776de34-0000","migrated_at_ms":1796226866740,
 "logs":4,"sessions":0,"devices":0,"shop_identities":2}
{"total":4,...}
logs_today 4 ['legacy-...0000','legacy-...0001','legacy-...0002','rec-...0001']
```

`migrated_at_ms` 与重启前一致，日志仍是 4 条，没有二次迁移。

## 5. 会话路径验证（GUI 那一路对齐用）

带 `device_id` 的提问会自动开会话、登记设备：

```json
POST /api/chat
{"context":"visitor","monster":"baibu","message":"廿八都古镇怎么走",
 "device_id":"dev-test-0001","device_name":"实测游客机"}
→ {"session_id":"sess-1a23776f513-0000","topic":"route",...}

GET /api/storage/info → {"logs":5,"sessions":1,"devices":1,"shop_identities":2}
GET /api/sessions      → 1 条：sess-1a23776f513-0000
GET /api/devices       → 1 条：dev-test-0001「实测游客机」discoveries=1
GET /api/report/aggregate?days=7 → {"total":5,"sessions":1,"devices":1}
```

## 6. 构建与单测原始输出

```text
$ flock -w 1200 /root/.build.lock ~/.cargo/bin/cargo test -p sanguai-infrastructure --lib
running 14 tests
test data_keys::tests::session_key_roundtrip ... ok
test data_keys::tests::bad_keys_are_rejected_not_panicking ... ok
test data_keys::tests::ms13_is_fixed_width_and_ordered ... ok
test data_keys::tests::range_bounds_cover_whole_millisecond ... ok
test sled_store::tests::closed_session_starts_a_new_one ... ok
test sled_store::tests::device_upsert_keeps_first_seen_and_counts_discoveries ... ok
test sled_store::tests::session_reuses_per_device_shop_day ... ok
test sled_store::tests::invalid_session_inputs_are_rejected ... ok
test sled_store::tests::consultation_record_lands_in_new_keyspace_and_legacy_keys ... ok
test sled_store::tests::fresh_store_migrates_and_seeds_shops ... ok
test sled_store::tests::touch_updates_session_counters ... ok
test sled_store::tests::legacy_chatlog_migrates_and_is_readable_once ... ok
test sled_store::tests::query_filters_by_monster_device_and_paginates ... ok
test sled_store::tests::weekly_aggregate_groups_by_shop_topic_and_window ... ok

test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

```text
$ flock -w 1800 /root/.build.lock ~/.cargo/bin/cargo build --release --workspace
    Finished `release` profile [optimized] target(s) in 4m 13s
（仅基线既有 warning：visitor/merchant 的 float_literal_f32_fallback 等）
```

实测所用二进制 sha256：

```text
44169d52abdee0c1fdbf4ff743e4b3c16635331623758407a9f67a2d07ef8b42  sanguai-server
```

（构建后已 `rm -rf target` 回收空间，磁盘稳定在 18G 可用。）

## 7. 回滚（大白话，可直接复制）

### 7.1 只回滚代码

```bash
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/repo
git switch phase1/audit-and-gap-fixes   # 或 git switch main
# 阶段 2 的数据键不会被旧代码读取，但也不会损坏旧键；需要清库见 7.2
```

### 7.2 回滚数据（恢复阶段 2 之前的整库快照）

```bash
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/runtime
kill "$(cat run/server.pid 2>/dev/null)" 2>/dev/null || true
mv run/sanguai_db "run/sanguai_db.phase2.$(date +%Y%m%d-%H%M%S)"
tar -xzf backup/sanguai_db_pre_phase2_20261202-212743.tgz run/sanguai_db
cd run && ./sanguai-server --headless &
# 注意：runtime/sanguai_db/db 是单个文件，不存在 db/p2_* 目录可单独删。
```

### 7.3 只清阶段 2 新数据（保留阶段 1 旧键）

sled 的命名树在同一个 `db` 文件里，没有独立目录；最稳妥是先按 7.2 恢复快照，
或者用阶段 2 提供的只读口径确认旧键仍在：

```bash
# 旧键仍在、计数仍从旧 count:* 读取
curl -s -H 'X-App-Token: sanguai-demo' http://127.0.0.1:8642/api/stats/today
```
