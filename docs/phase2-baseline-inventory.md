# 阶段 2 基线结构清单（A 段核真）

> 依据：`afd9456`（main 内容，阶段 1 交付形态）与 `ee12733` 的真实代码。
> 本文件只记录“数据现在存在哪、键长什么样”，签名与字段以
> `docs/phase2-db-contract.md` 为准。

## 1. 阶段 1（基线 afd9456）的存储形态

| 位置 | 键 | 值 | 说明 |
| --- | --- | --- | --- |
| sled 默认树 | `chatlog:<day>` | `Vec<ConsultationRecord>` JSON | 当天咨询日志；每天最多保留 200 条（`LEGACY_LOG_CAP`），超出丢最旧 |
| sled 默认树 | `count:total:<day>` | `u64` JSON | 当天总咨询数 |
| sled 默认树 | `count:monster:<monster>:<day>` | `u64` JSON | 按小妖当天计数 |
| sled 默认树 | `count:shop:<shop_id>:<day>` | `u64` JSON | 按店铺当天计数 |
| sled 默认树 | `count:shopmonster:<shop_id>:<monster>:<day>` | `u64` JSON | 按店铺 × 小妖当天计数 |
| sled 默认树 | `shops` / `kb_*` / `config` 等 | JSON | 既有业务数据，阶段 2 未改 |
| 日切 | 本地时区 `%Y-%m-%d` | — | `today_stats` / `today_logs` 只读当天 |

阶段 1 的 `ConsultationRecord` 没有 `id`：同一天同一毫秒的记录无法区分，
日志按数组顺序追加，统计只靠 `count:*` 累加。周报 `weekly_report()` 直接按
`chatlog:<day>` 里的提问文本计数，返回 `WeeklyItem{q, heat, asked}`。

## 2. 阶段 2（ee12733）新增的键空间

| 树 | 键格式 | 值 | 用途 |
| --- | --- | --- | --- |
| `p2_meta` | `schema_version` / `server_id` / `migrated_at_ms` | 标量 JSON | 迁移版本与后台身份 |
| `p2_sessions` | `{started_ms:013}:{session_id}` | `ChatSession` | 三只小妖的会话 |
| `p2_logs` | `{at_ms:013}:{record_id}` | `ConsultationRecord` | 咨询记录（时间有序） |
| `p2_devices` | `{device_id}` | `DeviceProfile` | 游客端设备档案 |
| `p2_shops` | `{shop_id}` | `ShopIdentity` | 自动发现用的店铺标识 |
| `p2_count` | `total:{day}` / `monster:{m}:{day}` / `shop:{s}:{day}` / `shopmonster:{s}:{m}:{day}` / `device:{d}:{day}` / `session:{sid}:{day}` | `u64` JSON | 新计数镜像 |

13 位零填充毫秒前缀保证 sled 字节序 = 时间序，时间窗查询用 `range()` 剪枝。

## 3. 咨询记录与周报现在存哪

- **写入**：`ConsultationRepository::record` 双写——旧 `chatlog:<day>` + `count:*`
  照旧维护（兼容阶段 1 客户端），同时写 `p2_logs` 有序键与 `p2_count` 镜像。
- **读取**：`query()` 先读 `p2_logs`，再合并旧 `chatlog:<day>`，按 `id` 去重
  （迁移记录 id 为 `legacy-{day}-{idx:04}`），旧记录缺 `id` 时按位置补。
- **统计**：`today_stats` 优先读旧 `count:*`（阶段 1 口径），旧键缺失才回退
  `p2_count`，保证升级后数字不凭空变 0。
- **周报**：`weekly_aggregate` 先 `query()` 再走纯函数 `aggregate_records`，
  输出按店铺 / 按时间窗 / 按提问主题三组结果；HTTP 入口为
  `/api/report/aggregate`（新形状）与 `/api/report/weekly`（旧形状）。

## 4. 迁移与兼容（真实行为）

`SledPlatformStore::open` → `seed_if_empty` → `migrate`：

1. `p2_meta.schema_version = 2` 已存在则直接返回（幂等，重启不重复迁移）。
2. 首次迁移把 `chatlog:<day>` 中**没有自身 id** 的记录转成
   `legacy-{day}-{idx:04}` 写入 `p2_logs`，并写 `migrated_at_ms`。
3. 旧 `chatlog:<day>` / `count:*` 一个键都不删、不改写历史。
4. 旧库升级后：`query()` 中 `p2_logs` 与旧 `chatlog` 的记录按 id 去重，
   不会出现“迁移前后各算一次”。

## 5. 核真结论

| 项 | 状态 |
| --- | --- |
| 分支 `phase2/db-layer` | 已存在，本地与远端 ref 均指向 `ee12733` |
| `docs/phase2-db-contract.md` | 已存在（548 行 → 补 §8 后 632 行） |
| 键空间/仓储/聚合代码 | 已存在（`data_keys.rs`、`sled_store.rs`、`data_layer.rs`） |
| 单测 | 已存在 14 个（`sled_store.rs` 10 + `data_keys.rs` 4） |
| 构建产物 | 已存在（`/root/work/db-phase2-real/sanguai-server`，由 ee12733 构建） |
| 真实数据实测记录 | 本轮补齐（见 `docs/phase2-real-data-evidence.md`） |
