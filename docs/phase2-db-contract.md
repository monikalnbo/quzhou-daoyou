# 阶段 2 数据层契约（phase2/db-layer）

> 本文是阶段 2 数据层的**对外契约**：函数签名、输入输出字段、错误类型、键空间 DDL、
> 迁移与回滚步骤。所有签名与字段均以仓库真实代码为准（`domain/src/data_layer.rs`、
> `domain/src/lib.rs`、`infrastructure/src/data_keys.rs`、`infrastructure/src/sled_store.rs`）。
>
> 兼容原则：旧 `chatlog:<day>` 与 `count:*` **只读兼容、不删除、不改写历史**；
> 迁移幂等，可重复执行；旧客户端请求零改动可用。

---

## 1. 分层与职责

| 层 | 文件 | 职责 |
| --- | --- | --- |
| 领域 | `domain/src/data_layer.rs` | 实体、仓储 trait、错误类型、主题分类、纯聚合 `aggregate_records` |
| 领域 | `domain/src/lib.rs` | 既有 `ConsultationRepository`（新增 `query` / `weekly_aggregate` 默认方法） |
| 基础设施 | `infrastructure/src/data_keys.rs` | 键空间唯一事实来源（树名 / 键编码） |
| 基础设施 | `infrastructure/src/sled_store.rs` | sled 实现（`SledPlatformStore`），含迁移 |
| 基础设施 | `infrastructure/src/embedded.rs` | 离线实现（`OfflineStore`，内存版，契约一致） |
| 应用 | `application/src/lib.rs` | 用例门面 `SanGuaiServices`（三端共用） |
| 接口 | `infrastructure/src/http_server.rs` | HTTP 适配（axum），错误码映射 |

依赖方向：`domain ← application ← infrastructure ← server/visitor/merchant`。
领域层不依赖 sled / axum / chrono；时钟只在应用层与基础设施层读取。

---

## 2. 键空间 DDL（sled 命名树）

所有新数据写入独立命名树，与旧默认树（`chatlog:<day>` / `count:*` / `shops` / `kb_*` /
`app_token` 等）分开。树名常量见 `infrastructure/src/data_keys.rs`。

| 树 | 键格式 | 值 | 说明 |
| --- | --- | --- | --- |
| `p2_meta` | `schema_version` | `u32`（JSON） | 迁移版本，当前 `2` |
| `p2_meta` | `server_id` | `String`（JSON） | 本后台稳定 id（`srv-*`），自动发现用 |
| `p2_meta` | `migrated_at_ms` | `i64`（JSON） | 最近迁移完成时刻 |
| `p2_sessions` | `{started_at_ms:013}:{session_id}` | `ChatSession` JSON | 会话键空间；13 位零填充毫秒保证字节序 = 时间序 |
| `p2_logs` | `{at_ms:013}:{record_id}` | `ConsultationRecord` JSON | 咨询记录键空间；时间窗 `range()` 剪枝 |
| `p2_devices` | `{device_id}` | `DeviceProfile` JSON | 设备标识（游客端自动发现） |
| `p2_shops` | `{shop_id}` | `ShopIdentity` JSON | 店铺标识（自动发现应答） |
| `p2_count` | `total:{day}` | `u64`（sled 原生大端） | 计数镜像 |
| `p2_count` | `monster:{monster}:{day}` | `u64` | 按小妖 |
| `p2_count` | `shop:{shop_id}:{day}` | `u64` | 按店铺 |
| `p2_count` | `shopmonster:{shop_id}:{monster}:{day}` | `u64` | 店铺 × 小妖 |
| `p2_count` | `device:{device_id}:{day}` | `u64` | 按设备（阶段 2 新增） |
| `p2_count` | `session:{session_id}:{day}` | `u64` | 按会话（阶段 2 新增） |

键编码函数（`data_keys.rs`，直接可复用）：

```rust
pub fn ms13(ms: i64) -> String;                          // {:013}，负数按 0
pub fn session_key(started_at_ms: i64, session_id: &str) -> String;
pub fn log_key(at_ms: i64, record_id: &str) -> String;
pub fn split_ts_key(key: &str) -> Option<(i64, &str)>;   // 坏键返回 None，不 panic
pub fn ts_range_start(from_ms: i64) -> String;           // "{ms13}:"
pub fn ts_range_end(to_ms: i64) -> String;               // "{ms13}:\u{10FFFF}"
pub fn count_total(day: &str) -> String;
pub fn count_monster(monster: &str, day: &str) -> String;
pub fn count_shop(shop_id: &str, day: &str) -> String;
pub fn count_shop_monster(shop_id: &str, monster: &str, day: &str) -> String;
pub fn count_device(device_id: &str, day: &str) -> String;
pub fn count_session(session_id: &str, day: &str) -> String;
```

旧键（默认树，兼容读取、不删除）：

| 键 | 值 | 来源 |
| --- | --- | --- |
| `chatlog:<day>` | `Vec<ConsultationRecord>` JSON，最多 200 条/天（`LEGACY_LOG_CAP`） | 阶段 1 今日日志；阶段 2 `record()` 继续追加 |
| `count:total:<day>` | `u64` JSON | 阶段 1 今日计数；阶段 2 继续累加 |
| `count:monster:<monster>:<day>` | `u64` JSON | 同上 |
| `count:shop:<shop_id>:<day>` | `u64` JSON | 同上 |
| `count:shopmonster:<shop_id>:<monster>:<day>` | `u64` JSON | 同上 |

时间基准：`at_ms` = Unix 毫秒；`day` = 本地时区 `%Y-%m-%d`（chrono `Local`）。
旧记录没有 `at_ms` 时，迁移按 `day + ts`（`%H:%M:%S`）还原为本地毫秒。

---

## 3. 错误类型

```rust
pub enum StoreErrorCode {
    InvalidInput, // → HTTP 400
    NotFound,     // → HTTP 404
    Conflict,     // → HTTP 409
    Io,           // → HTTP 500
    Schema,       // → HTTP 500
}

pub struct StoreError {
    pub code: StoreErrorCode,
    pub message: String,
}

impl StoreError {
    pub fn invalid(message: impl Into<String>) -> Self;
    pub fn not_found(message: impl Into<String>) -> Self;
    pub fn conflict(message: impl Into<String>) -> Self;
    pub fn io(message: impl Into<String>) -> Self;
    pub fn schema(message: impl Into<String>) -> Self;
    pub fn http_status(&self) -> u16;
}
```

序列化形状：`{"code":"invalid_input","message":"..."}`（`snake_case`）；
`StoreError` 实现 `Display` + `std::error::Error`。

各方法的错误约定：

| 方法 | 错误 |
| --- | --- |
| `SessionRepository::start_or_resume` | `InvalidInput`：channel 非 visitor/shop、monster 未知；`Io`：写盘失败 |
| `SessionRepository::touch` | `NotFound`：会话不存在；`Conflict`：会话已关闭 |
| `SessionRepository::list` | 只读，不校验时间窗（`from_ms`/`to_ms` 各按 `started_at_ms` 单边过滤） |
| `SessionRepository::close` | `NotFound`：会话不存在（已关闭再关仍成功，幂等） |
| `DeviceRepository::upsert` | 不校验 channel（空 channel 保留原值）；`Io`：写盘失败 |
| `ShopIdentityRepository::upsert` | `Io`：写盘失败（不做空 shop_id 校验，调用方保证） |
| `PlatformMetaRepository::migrate` | `Io`：迁移落盘失败 |
| `PlatformMetaRepository::schema_info` | `Io` |
| `ConsultationRepository::query` / `weekly_aggregate` | 不返回 `Result`（只读，坏键跳过） |

HTTP 映射在 `infrastructure/src/http_server.rs::store_status`：
`InvalidInput→400`、`NotFound→404`、`Conflict→409`、`Io/Schema→500`；
响应体是纯文本 `message`（与阶段 1 的 `err_status` 一致）。

---

## 4. 对外函数签名

### 4.1 会话仓储（三只小妖的会话键空间）

```rust
/// domain/src/data_layer.rs
pub struct ChatSession {
    pub id: String,            // sess-{ms:x}-{seq:x}
    pub channel: String,       // visitor | shop
    pub device_id: String,
    pub shop_id: Option<String>, // 请求所带店铺原样值；未带店铺为 None（空白串会原样保留）
    pub monster: String,       // dujiao | baibu | yaguai
    pub started_at_ms: i64,
    pub last_active_ms: i64,
    pub turn_count: u64,       // 含首次提问；复用时 +1
    pub closed: bool,
    pub day: String,           // %Y-%m-%d（本地时区）
}

pub struct SessionStart {
    pub channel: String,       // visitor | shop；空则 visitor
    pub device_id: String,     // 空则仓储生成 dev-*（每次新生成 = 每次新会话）
    pub shop_id: Option<String>, // 参与复用键的原样值；咨询记录侧空白串会被归为 None
    pub monster: String,       // 空则店铺小妖 / dujiao；非空时参与复用键
    pub device_name: String,   // 空则不覆盖设备已有名
}

pub struct SessionQuery {
    pub channel: Option<String>,
    pub shop_id: Option<String>,
    pub device_id: Option<String>,
    pub monster: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub limit: Option<usize>,  // 默认 100，上限 1000
}

pub trait SessionRepository: Send + Sync {
    fn start_or_resume(&self, start: &SessionStart) -> Result<ChatSession, StoreError>;
    fn touch(&self, session_id: &str, monster: &str) -> Result<ChatSession, StoreError>;
    fn get(&self, session_id: &str) -> Option<ChatSession>;
    fn list(&self, q: &SessionQuery) -> Result<Vec<ChatSession>, StoreError>;
    fn close(&self, session_id: &str) -> Result<ChatSession, StoreError>;
}
```

`start_or_resume` 语义（以 `infrastructure/src/sled_store.rs` / `embedded.rs` 实现为准）：
过滤条件为 **未关闭 + `device_id`（trim 后）+ `channel`（trim 后）+ `shop_id`（原样比较）
+ `day`（本地时区 `%Y-%m-%d`）+ 小妖条件**，命中则复用（`turn_count += 1`、刷新
`last_active_ms`，并把 `monster` 刷成本次解析值）；否则新建（`turn_count = 1`）。
小妖优先级：入参 `monster`（trim 后）> 店铺配置 `Shop.monster` > `dujiao`（店铺 id 不存在
时也回退 `dujiao`，真正的「店铺不存在」`NotFound` 由应用层 `ask_shop_session` 返回，空白
`shop_id` 的 shop 请求为 `InvalidInput`）。未知小妖 → `InvalidInput`。

会话归属按小妖区分（2026-12-03 修正）：
- **入参 `monster` 非空**（游客在头像台切了某只小妖，或商家端指定）：`monster` 参与复用键，
  **换小妖即开新会话**，会话 id 随之改变；切回旧小妖时，若那段旧会话仍未关闭且仍是当天，
  会复用**旧会话**（不是再开一段，`turn_count` 继续累加）。
- **入参 `monster` 为空**（旧客户端未带小妖）：不参与复用键，按上面的优先级解析出实际小妖后
  照旧按「设备·渠道·店铺·天」复用（结果与店铺配置一致）；
- 因此同一小妖 · 同设备 · 同渠道 · 同店铺 · 当天仍只有一段活跃会话（不会退化成一问一段），
  不同小妖各自一段。`close` 幂等；关闭后再 `start_or_resume` 会新建会话。

`shop_id` 比较是**原样 `Option<String>` 比较**：`None` 与 `Some("   ")`（空白串）是两把
不同的复用键，会各开一段会话；空白串只在下游咨询记录 / 统计里被当作「无店铺」（见 §4.5）。
设备 `device_id` 为空时每次调用都会生成新的 `dev-*`，等于每次都开新会话，调用方必须自行
持久化 `device_id`。

`SledPlatformStore` 的实现位置：`infrastructure/src/sled_store.rs`（`impl SessionRepository`）。
`OfflineStore`（`embedded.rs`）提供内存等价实现（会话仅存内存，进程退出即失）。

### 4.2 设备与店铺标识（游客端自动发现）

```rust
pub struct DeviceProfile {
    pub device_id: String,     // dev-{ms:x}-{seq:x}
    pub name: String,          // 空名不覆盖已有名
    pub channel: String,       // visitor | shop
    pub shop_id: Option<String>,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    pub discoveries: u64,
}

pub struct DeviceRegistration {
    pub device_id: String,     // 空则服务端生成
    pub name: String,
    pub channel: String,
    pub shop_id: Option<String>,
}

pub trait DeviceRepository: Send + Sync {
    fn upsert(&self, reg: &DeviceRegistration) -> Result<DeviceProfile, StoreError>;
    fn get(&self, device_id: &str) -> Option<DeviceProfile>;
    fn list(&self) -> Vec<DeviceProfile>;
}

pub struct ShopIdentity {
    pub shop_id: String,
    pub name: String,
    pub monster: String,
    #[serde(rename = "type")] pub typ: String,
    pub updated_at_ms: i64,
}

pub trait ShopIdentityRepository: Send + Sync {
    fn upsert(&self, identity: ShopIdentity) -> Result<(), StoreError>;
    fn get(&self, shop_id: &str) -> Option<ShopIdentity>;
    fn list(&self) -> Vec<ShopIdentity>;
}

pub struct DiscoveryInfo {
    pub server_id: String,
    pub shops: Vec<ShopIdentity>,
}
```

设备 upsert 语义：已存在则保留 `first_seen_ms`、`discoveries += 1`、刷新
`last_seen_ms`；`name` 为空不覆盖旧名（新设备空名落为「游客设备 / 商家设备」）；空
`device_id` 生成 `dev-*`；空 `channel` 不覆盖已有值。`ShopRepository::save_shop` 会同步写 `p2_shops`，所以新注册店铺立刻出现在
`GET /api/discovery/info` 与 `shop_identities()` 中。

自动发现的两种通道：
- HTTP（阶段 2 提供）：`GET /api/discovery/info` 返回上述 `DiscoveryInfo`；
- UDP（阶段 1 分支提供，magic `SANGUAI-DISCOVER-V1`、端口 8643）：广播前缀
  `SANGUAI-DISCOVER-V1` + `server_id` + `advertise_addr`，两端共用 `server_id` 与店铺标识
  这一最小数据形状，可互相对接。

### 4.3 咨询检索与周报聚合

```rust
pub struct ConsultationQuery {
    pub shop_id: Option<String>,
    pub monster: Option<String>,
    pub context: Option<String>,   // visitor | shop
    pub device_id: Option<String>,
    pub session_id: Option<String>,
    pub topic: Option<String>,
    pub from_ms: Option<i64>,      // 闭区间
    pub to_ms: Option<i64>,
    pub limit: Option<usize>,      // 默认 200，上限 5000
    pub offset: Option<usize>,
}

impl ConsultationQuery {
    pub fn last_days(days: i64, now_ms: i64) -> Self;
    pub fn into_aggregate(self) -> AggregateQuery;
}

pub trait ConsultationRepository: Send + Sync {
    fn record(&self, rec: ConsultationRecord);
    fn today_stats(&self, shop_id: Option<&str>) -> DailyStats;
    fn today_shop_total(&self, shop_id: &str) -> u64;
    fn today_logs(&self) -> Vec<ConsultationRecord>;
    fn query(&self, q: &ConsultationQuery) -> Vec<ConsultationRecord>;
    fn weekly_aggregate(&self, q: &AggregateQuery) -> WeeklyAggregate; // 默认实现
}

pub struct AggregateQuery {
    pub shop_id: Option<String>,
    pub monster: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
}

impl AggregateQuery {
    pub fn last_days(days: i64, now_ms: i64) -> Self;
}

pub struct WeeklyAggregate {
    pub from_ms: i64,
    pub to_ms: i64,
    pub total: u64,
    pub sessions: u64,     // 去重 session_id 数
    pub devices: u64,      // 去重 device_id 数
    pub by_monster: Vec<MonsterCount>,
    pub by_source: Vec<SourceCount>, // local / ai
    pub shops: Vec<ShopStat>,
    pub topics: Vec<TopicStat>,
    pub daily: Vec<DailyCount>,
}

pub struct ShopStat {
    pub shop_id: Option<String>, // None = 游客端导览
    pub total: u64,
    pub by_monster: Vec<MonsterCount>,
    pub by_source: Vec<SourceCount>,
}

pub struct TopicStat {
    pub topic: String,
    pub label: String,
    pub keywords: Vec<String>,
    pub asked: u64,
    pub heat: f32, // asked / 最高主题 asked，最高者 = 1.0
}

pub struct DailyCount { pub day: String, pub total: u64 }

pub fn aggregate_records(records: &[ConsultationRecord], q: &AggregateQuery) -> WeeklyAggregate;
```

查询语义：
- `query` 返回**最近优先**（`at_ms` 降序，同毫秒按 id 降序），带 `limit/offset` 分页；
- `weekly_aggregate` 在 `SledPlatformStore` 中覆盖默认实现：先 `query`（上限 5000）再
  `aggregate_records`；离线实现直接 `aggregate_records(&[], q)`；
- `today_logs` 等价于 `query({from_ms: 今天0点, to_ms: now, limit: 5000})` 后**反转为旧→新**
  （与阶段 1 的 `today_logs` 顺序一致）；
- `today_stats` / `today_shop_total` 优先读旧 `count:*`（阶段 1 口径），旧值为 0 时回退
  `p2_count` 镜像，保证「只写过新库」和「只写过旧库」两种库都不会凭空变 0。

主题表（`topics()`，11 项，顺序即展示顺序）：

| id | 中文名 | 关键词（节选） |
| --- | --- | --- |
| `ticket` | 门票与优惠 | 门票 / 票价 / 优惠 / 免费 / 学生票 / 半价 / 预约 |
| `route` | 交通与路线 | 怎么走 / 路线 / 停车 / 公交 / 打车 / 导航 / 多远 / 地址 |
| `food` | 美食推荐 | 好吃 / 吃什么 / 美食 / 小吃 / 鸭头 / 烤饼 / 夜宵 / 饭店 |
| `stay` | 住宿与民宿 | 民宿 / 住宿 / 酒店 / 房间 / 加床 / 入住 / 退房 / 早餐 |
| `shopping` | 特产与购物 | 特产 / 胡柚 / 伴手礼 / 哪里买 / 带走 / 购物 / 礼盒 |
| `hours` | 开放时间 | 几点 / 开放 / 营业 / 关门 / 时间 / 开到 / 周一 |
| `family` | 亲子与宠物 | 宠物 / 带狗 / 小孩 / 亲子 / 儿童 / 推车 / 老人 |
| `invoice` | 发票与支付 | 发票 / 开票 / 付款 / 支付 / 微信 / 支付宝 / 现金 |
| `weather` | 天气与应急 | 下雨 / 天气 / 雨天 / 医疗 / 急救 / 投诉 / 厕所 / 丢失 |
| `legend` | 传说与打卡 | 传说 / 故事 / 打卡 / 三小妖 / 钟楼 / 白布 / 鸭小妖 / 独角 |
| `other` | 其他 | 兜底 |

分类规则（`TopicService::classify`）：关键词命中数最多者胜，平票按表顺序；无命中归
`other`。记录自带 `topic` 时优先使用，不再重算。

### 4.4 迁移元信息

```rust
pub const SCHEMA_VERSION: u32 = 2;

pub struct SchemaInfo {
    pub version: u32,
    pub server_id: String,
    pub migrated_at_ms: i64,
    pub logs: u64,
    pub sessions: u64,
    pub devices: u64,
    pub shop_identities: u64,
}

pub struct MigrationReport {
    pub migrated: bool,        // 本次调用是否真的执行了迁移
    pub legacy_records: u64,   // 从 chatlog:<day> 迁入的条数
    pub shop_identities: u64,  // 迁入/刷新的店铺标识数
    pub from_version: u32,
    pub to_version: u32,
}

pub trait PlatformMetaRepository: Send + Sync {
    fn migrate(&self) -> Result<MigrationReport, StoreError>;
    fn schema_info(&self) -> Result<SchemaInfo, StoreError>;
    fn server_id(&self) -> String;
}
```

### 4.5 应用层门面（`application/src/lib.rs`）

```rust
impl SanGuaiServices {
    pub fn new(
        kb: Arc<dyn KnowledgeRepository>,
        shops: Arc<dyn ShopRepository>,
        consult: Arc<dyn ConsultationRepository>,
        config: Arc<dyn ConfigRepository>,
        ai: Arc<dyn AiGateway>,
        sessions: Arc<dyn SessionRepository>,
        devices: Arc<dyn DeviceRepository>,
        identities: Arc<dyn ShopIdentityRepository>,
        meta: Arc<dyn PlatformMetaRepository>,
    ) -> Self;

    pub fn ask_visitor(&self, monster_id: &str, message: &str) -> ChatResponse;
    pub fn ask_visitor_session(&self, start: &SessionStart, message: &str)
        -> Result<ChatResponse, StoreError>;
    pub fn ask_shop(&self, shop_id: &str, message: &str) -> Result<ChatResponse, String>;
    pub fn ask_shop_session(&self, start: &SessionStart, message: &str)
        -> Result<ChatResponse, StoreError>;

    pub fn shop_identities(&self) -> Vec<ShopIdentity>;
    pub fn get_shop(&self, shop_id: &str) -> Result<Shop, String>;
    pub fn weekly_report(&self) -> Vec<WeeklyItem>;
    pub fn weekly_items(&self, q: &AggregateQuery) -> Vec<WeeklyItem>;
    pub fn weekly_aggregate(&self, q: &AggregateQuery) -> WeeklyAggregate;
    pub fn query_consultations(&self, q: &ConsultationQuery) -> Vec<ConsultationRecord>;
    pub fn today_stats(&self, shop_id: Option<&str>) -> StatsToday;
    pub fn today_logs(&self) -> Vec<ConsultationRecord>;
    pub fn schema_info(&self) -> Result<SchemaInfo, StoreError>;
    pub fn server_id(&self) -> String;

    pub fn start_session(&self, start: &SessionStart) -> Result<ChatSession, StoreError>;
    pub fn get_session(&self, id: &str) -> Option<ChatSession>;
    pub fn list_sessions(&self, q: &SessionQuery) -> Result<Vec<ChatSession>, StoreError>;
    pub fn close_session(&self, id: &str) -> Result<ChatSession, StoreError>;
    pub fn register_device(&self, reg: &DeviceRegistration) -> Result<DeviceProfile, StoreError>;
    pub fn list_devices(&self) -> Vec<DeviceProfile>;
}
```

`weekly_report()` / `weekly_items()` 的样例回退规则：窗口内真实咨询为 0 且未带
店铺/小妖过滤时，才回退阶段 1 的样例条目（`asked = 0`），避免把样例误当某店真实数据。

游客会话的店铺归属（2026-12-03 修正，以代码为准）：

- `ask_visitor_session` 先做 `shop_id.clone().filter(|s| !s.trim().is_empty())` 得到
  「有效店铺」，再交给 `ask_session`：
  - **咨询记录**（`ConsultationRecord.shop_id`）与周报 / 今日统计用的是这个有效店铺：
    缺失、`null`、空白串一律落 `None`（纯导览，统计进 `shop_id: null` 桶）；
  - **会话**（`ChatSession.shop_id`）由仓储 `start_or_resume` 落的是
    `SessionStart.shop_id` **原样值**，所以显式传空白串时会话里会保留 `"   "`；
  - **设备**（`DeviceProfile.shop_id`）同样保留注册时传入的原样值。
- 传了非空白 `shop_id`（游客端配置 / 自动发现所选店铺）：咨询记录、会话都落该店，该店按
  店铺筛选的周报（`weekly_aggregate(shop_id)`）与今日统计（`today_shop_total`）能看到这条咨询。
- 不传 / 传 `null` / 传空白串：**不强制必填**、照常提问与回答，咨询记录记 `null`。
- 旧行为（本次修复前）：应用层把游客咨询的 `shop_id` 写死为 `None`，导致游客咨询永远归到
  `(null)` 桶，按店铺筛选的周报 / 今日统计恒为 0。

> 易错项：不要把「空白串」当成规范用法——会话键与设备档案会保留空白串（见 §4.1），
> 它只会在咨询统计侧被归为无店铺。客户端要么不传 `shop_id`，要么传真实店铺 id。

### 4.6 HTTP 接口（`infrastructure/src/http_server.rs`）

除 `GET /api/ping` 外均要求请求头 `X-App-Token`（默认 `sanguai-demo`，可后台修改）。

| 方法 | 路径 | 入参 | 出参 |
| --- | --- | --- | --- |
| GET | `/api/ping` | — | `{"ok":true,"service":"sanguai-server"}` |
| POST | `/api/chat` | `ChatRequest{context,shop_id?,monster,message,device_id?,device_name?,session_id?}` | `ChatResponse{answer,source,suggestions,session_id?,topic?}` |
| GET | `/api/shops` | — | `Vec<ShopSummary>` |
| POST | `/api/shops` | `RegisterShopRequest` | `Shop` |
| GET | `/api/shops/:id` | — | `Shop` |
| POST | `/api/shops/:id/qa` | `QaEntry` | `Shop` |
| PUT/DELETE | `/api/shops/:id/qa/:idx` | `QaEntry` / — | `Shop` |
| GET | `/api/report/weekly` | `?shop_id&monster&days&from_ms&to_ms` | `Vec<WeeklyItem>`（旧形状） |
| GET | `/api/report/aggregate` | `?shop_id&monster&days&from_ms&to_ms` | `WeeklyAggregate` |
| GET | `/api/stats/today` | `?shop_id` | `StatsToday{total,by_monster,shop_total?}`；**作用域**：`total` 恒为全站今日总数，只有 `by_monster`（按小妖明细）与 `shop_total`（该店今日总数）是 `shop_id` 口径；不带 `shop_id` 时 `shop_total: null` |
| GET | `/api/logs/today` | — | `Vec<ConsultationRecord>` |
| GET | `/api/logs/query` | `?shop_id&monster&context&device_id&session_id&topic&from_ms&to_ms&limit&offset` | `Vec<ConsultationRecord>` |
| GET/POST | `/api/sessions` | 查询：`SessionListQuery`；创建：`SessionStart` | `Vec<ChatSession>` / `ChatSession` |
| GET/DELETE | `/api/sessions/:id` | — | `ChatSession`（DELETE = 关闭） |
| GET/POST | `/api/devices` | — / `DeviceRegistration` | `Vec<DeviceProfile>` / `DeviceProfile` |
| GET | `/api/discovery/info` | — | `DiscoveryInfo{server_id,shops}` |
| GET | `/api/storage/info` | — | `SchemaInfo` |

`POST /api/chat` 兼容行为（`infrastructure/src/http_server.rs` 的 `chat` 处理）：
- `device_id` 与 `session_id` 都为空（含只传空白串）：走阶段 1 用例（`ask_visitor` /
  `ask_shop`），**不建会话**，响应 `session_id` 为 `null`；旧客户端零改动。
- 带了任一个非空：走会话用例（自动开始/恢复会话、登记设备、记录咨询并回填
  `session_id` 与 `topic`）。
- `session_id` 非空时，先按 id 查旧会话，**只补空缺**：`device_id` 为空补旧会话的、
  `shop_id` 为 `None` 补旧会话的、`monster` 为空补旧会话的、`channel` 为空补旧会话的；
  显式传入的值优先，不会被旧会话覆盖。
- 由此有两种均可的客户端用法：① 只持续传 `session_id`，让服务端补全设备/店铺/小妖；
  ② 同时传 `device_id` + 当前小妖 + 店铺，由服务端按 §4.1 的复用键决定复用还是新开。
  两种方式下，**以响应里的 `session_id` 为准**更新本地保存值。
- 游客（`context=visitor`）显式带 `shop_id`：会话 / 咨询记录的落库差异见 §4.5；
  `monster` 非空时参与会话归属，换小妖即换会话（见 §4.1）。
- 反例（不要这样用）：客户端先 `DELETE /api/sessions/:old` 关闭旧会话，紧接着仍拿
  `:old` 当 `session_id` 发问。旧会话已关闭，`start_or_resume` 不会复用它，但补全逻辑仍会
  把旧会话的 `monster` 填进来，结果是在同设备同店铺同小妖下**新开一段会话**：`turn_count`
  从 1 重新计，统计里的 `sessions` 被放大。切小妖只需换 `monster`（或只带旧 `session_id`
  不换小妖），无需也不应先 DELETE。

---

## 5. 迁移步骤（幂等、自动执行）

实现：`SledPlatformStore::open(db_path("sanguai_db"))` → `seed_if_empty()` → `migrate()`。
迁移失败不影响旧路径（`open()` 里 `let _ = store.migrate();`，错误不 panic），可通过
`GET /api/storage/info` 或再次调用 `migrate()` 重试。

`migrate()` 的步骤：

1. 读 `p2_meta.schema_version`；`>= SCHEMA_VERSION(2)` → 直接返回
   `MigrationReport{migrated:false, from_version:2, to_version:2}`（幂等空操作）。
2. 扫默认树 `chatlog:` 前缀：逐天反序列化旧 `Vec<ConsultationRecord>`，为每条补
   `id`（原有 id 优先，否则 `legacy-{day}-{idx:04}`）、`at_ms`（`day + ts` 本地时区还原）、
   `day`、`channel`（缺省取 `context`）、`topic`（缺省现场分类），写入 `p2_logs`
   （键 `{at_ms:013}:{id}`）；同键已存在则跳过（重复执行不重复写）；同时把同日计数
   镜像累加进 `p2_count`。**旧 `count:*` 不读不写、不修改。**
3. 遍历现有 `shops`，写入 `p2_shops`（`ShopIdentity`）。
4. 生成/复用 `server_id`，写 `p2_meta.schema_version = 2`、`migrated_at_ms`，`db.flush()`。
5. 返回 `MigrationReport`（`migrated:true`、`legacy_records`、`shop_identities`）。

幂等与去重：
- `schema_version` 门闩保证正常情况下只迁一次；
- 即使门闩被手工清掉，`log_key` 已存在则跳过，`legacy-{day}-{idx}` 稳定 id 保证不重复；
- 读取侧 `query()` 用「新树全量 + 旧 chatlog 按 id 去重」合并：阶段 2 的 `record()`
  同时写新旧两边且沿用同一个 `id`，所以迁移前后、迁移中都不会双计。

手工触发/验证（需服务运行且同一工作目录）：

```bash
curl -s -H "X-App-Token: sanguai-demo" http://127.0.0.1:8642/api/storage/info
```

---

## 6. 回滚步骤（可复制执行）

数据层回滚分三层，按需选择；**旧键从未被删改**，所以回到阶段 1 的代码可直接读旧数据。

### 6.1 回滚代码（推荐，最彻底）

```bash
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/repo
git switch main
git branch -D phase2/db-layer        # 只在确认不需要该分支时执行
```

### 6.2 回滚数据（恢复阶段 2 之前的整库快照）

阶段 2 动手前已备份：`runtime/backup/sanguai_db_pre_phase2_20261202-212743.tgz`
（内含 `sanguai_db/` 和 `run/sanguai_db/` 两份，均为阶段 1 原样，sha256 一致性已核对）。
注意：后台的库是**可执行文件同目录**下的 `sanguai_db/`，即 `runtime/run/sanguai_db/`。
sled 的 `db` 是**单个文件**（不是目录），命名树都在这个文件里，无法按树单独删文件。

```bash
cd /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/runtime
# 1) 停服务（pid 文件在 run/ 下；若进程不在，kill 报错可忽略）
kill "$(cat run/server.pid 2>/dev/null)" 2>/dev/null || true
# 2) 当前库整目录改名留档（不删除）
mv run/sanguai_db "run/sanguai_db.phase2.$(date +%Y%m%d-%H%M%S)"
# 3) 解回阶段 2 之前的快照（包内自带 run/sanguai_db/ 路径）
tar -xzf backup/sanguai_db_pre_phase2_20261202-212743.tgz run/sanguai_db
# 4) 重启（必须 cd 到可执行文件所在目录，库路径是 exe 相对路径）
cd run && ./sanguai-server --headless &
```

### 6.3 只清阶段 2 新数据（保留阶段 1 旧键）

sled 的命名树在磁盘上不是独立目录（`db` 是单个文件），**不能**用 `rm -rf db/p2_*`。
两种可行做法：

- **推荐**：按 6.2 恢复阶段 1 快照，再启动，让 `migrate()` 从旧 `chatlog:<day>` 重新迁移；
- 只让元信息门闩失效以重跑迁移：用仓库里的 sled 工具（或临时小程序）删掉
  `p2_meta.schema_version` 这一个键，再重启服务；`migrate()` 会因
  `log_key` 已存在而跳过重复记录，不会双计。
- 想从零重来：停服务后把 `runtime/run/sanguai_db/` 整个改名留档，新建空目录启动；
  旧 `chatlog:<day>` 也就没了（因为它和被清的库在同一个文件里），不属于"保留旧键"。

## 7. 单元测试覆盖（`infrastructure/src/sled_store.rs` 的 `#[cfg(test)] mod tests`）

| 测试 | 覆盖点 |
| --- | --- |
| `fresh_store_migrates_and_seeds_shops` | 首次打开自动迁移、种子店铺写入 `p2_shops`、`schema_version=2` |
| `session_reuses_per_device_shop_day` | 同设备·店铺·天复用会话，`turn_count` 累加 |
| `monster_switch_starts_new_session_same_monster_reuses` | 换小妖开新会话；同小妖同设备同店铺当天复用；不带小妖仍复用 |
| `closed_session_starts_a_new_one` | 关闭后同设备新建会话；店铺小妖以店铺配置为准 |
| `touch_updates_session_counters` | `touch` 更新 `last_active_ms`/`turn_count`/monster；不存在报错 |
| `consultation_record_lands_in_new_keyspace_and_legacy_keys` | 新旧键双写、`query` 去重、`today_stats` 兼容 |
| `weekly_aggregate_groups_by_shop_topic_and_window` | 按店铺/主题/时间窗/每日聚合、热度归一、过滤与空窗 |
| `legacy_chatlog_migrates_and_is_readable_once` | 阶段 1 形状旧库 → 自动迁移、只读一次、旧计数不变 |
| `query_filters_by_monster_device_and_paginates` | 小妖/设备过滤、分页、时间窗 |
| `device_upsert_keeps_first_seen_and_counts_discoveries` | 设备首见保留、发现次数、空名不覆盖 |
| `invalid_session_inputs_are_rejected` | 非法 channel / 未知 monster 返回 `InvalidInput` |
| `data_keys.rs` 4 项 | 键宽/排序/解析容错/范围边界 |

运行：

```bash
~/.cargo/bin/cargo test -p sanguai-infrastructure --lib -- --test-threads=1
```

---

## 8. 阶段 2 变更清单（供 GUI 那一路对齐）

> 只列**对外可见**的新增 / 变化；已有函数与字段未列出即未变。所有新增字段均带
> `#[serde(default)]`，旧 JSON 反序列化不受影响；所有新增 HTTP 查询参数均可省略。

### 8.1 新增类型（`domain/src/data_layer.rs`）

| 类型 | 关键字段 | 用途 |
| --- | --- | --- |
| `StoreError` | `code: StoreErrorCode`、`message: String` | 仓储统一错误；`code` → 400/404/409/500 映射见 §3 |
| `ChatSession` | `id, channel, device_id, shop_id?, monster, started_at_ms, last_active_ms, turn_count, closed, day` | 会话 |
| `SessionStart` | `channel, device_id?, shop_id?, monster?, device_name?` | 开始/恢复会话入参 |
| `SessionQuery` | `channel?, shop_id?, device_id?, monster?, from_ms?, to_ms?, limit?`（默认 100，上限 1000） | 会话列表入参 |
| `DeviceProfile` | `device_id, name, channel, shop_id?, first_seen_ms, last_seen_ms, discoveries` | 设备档案 |
| `DeviceRegistration` | `device_id?, name?, channel?, shop_id?` | 设备注册/更新入参 |
| `ShopIdentity` | `shop_id, name, monster, typ, updated_at_ms` | 游客端自动发现用的店铺标识 |
| `ConsultationQuery` | `shop_id?, monster?, context?, device_id?, session_id?, topic?, from_ms?, to_ms?, limit?, offset?`（`limit` 默认 200，上限 5000） | 咨询检索入参 |
| `TopicStat` | `topic, label, keywords, asked, heat` | 按主题统计；`heat = asked / 窗口内最高 asked`，0.0–1.0 |
| `SourceCount` | `source, count` | `local` / `ai` 来源分布 |
| `ShopStat` | `shop_id?, total, by_monster, by_source` | 按店铺统计；`shop_id: null` = 游客端未绑定店铺导览 |
| `DailyCount` | `day, total` | 按天趋势 |
| `WeeklyAggregate` | `from_ms, to_ms, total, sessions, devices, by_monster, by_source, shops, topics, daily` | “按店铺 / 时间窗 / 主题”三合一聚合结果 |
| `SchemaInfo` | `version, server_id, migrated_at_ms, logs, sessions, devices, shop_identities` | 存储状态 |
| `MigrationReport` | `migrated, legacy_records, shop_identities, from_version, to_version` | 迁移结果（幂等标记）；字段与 §4.4 一致 |
| `DiscoveryInfo` | `server_id, shops: Vec<ShopIdentity>` | `GET /api/discovery/info` 出参 |

阶段 1 已存在、阶段 2 仍对外可见的统计类型（非新增，列出避免漏查）：

| 类型 | 关键字段 | 用途 |
| --- | --- | --- |
| `DailyStats` | `total, by_monster` | `ConsultationRepository::today_stats` 返回值（`domain/src/lib.rs`） |
| `StatsToday` | `total, by_monster, shop_total?` | 门面 `today_stats` / `GET /api/stats/today` 返回值；作用域见 §4.6 |

> 复核修正（2026-12-03）：本表 `StoreError.code` 类型、`MigrationReport` 字段名已按实际代码
> 更正，并补列 `DailyStats` / `StatsToday`；依据与 commit 见
> `docs/phase2-merged-verification.md` §6.3。

### 8.2 新增仓储 trait 与方法（默认实现已给，GUI 无需自实现）

| trait | 方法 | 默认实现 |
| --- | --- | --- |
| `SessionRepository` | `start_or_resume / touch / get / list / close` | 无（sled 实现） |
| `DeviceRepository` | `upsert / get / list` | 无（sled 实现） |
| `ShopIdentityRepository` | `upsert / get / list` | 无（sled 实现） |
| `PlatformMetaRepository` | `schema_info / server_id / migrate` | 无（sled 实现） |
| `ConsultationRepository` | `query` | 无（sled 实现，旧键去重合并） |
| `ConsultationRepository` | `weekly_aggregate` | **有默认实现**：`query` + `aggregate_records`；sled 覆盖为同语义 |
| `ConsultationRepository` | `record / today_stats / today_shop_total / today_logs` | 原有，语义未变 |

### 8.3 `SanGuaiServices` 构造签名变化（**破坏性**）

```rust
// 阶段 1（5 参） → 阶段 2（9 参）；server/src/main.rs 已按 9 参组装
SanGuaiServices::new(kb, shops, consult, config, ai,
                     sessions, devices, identities, meta)
```

新增门面方法（GUI 可直接调）：`start_session / get_session / list_sessions /
close_session / register_device / list_devices / shop_identities / get_shop /
weekly_aggregate / query_consultations / schema_info / server_id`。
`ask_visitor_session / ask_shop_session` 为带会话的提问入口，返回
`Result<ChatResponse, StoreError>`。

### 8.4 既有结构体的新增字段（全部 `#[serde(default)]`，旧调用零改动）

| 结构体 | 新增字段 | 说明 |
| --- | --- | --- |
| `ConsultationRecord` | `id?, session_id?, device_id?, channel?, at_ms?, topic?, day?` | 旧记录缺省时 `channel` 按 `context` 推断、`topic` 按 `user` 现场分类 |
| `ChatRequest` | `device_id?, device_name?, session_id?` | 三个都不带 = 阶段 1 行为 |
| `ChatResponse` | `session_id?, topic?` | 旧路径返回 `null` |
| `WeeklyItem` | `topic: Option<String>` | 样例条目 `topic = null`；`asked` 取自 phase1/audit-and-gap-fixes（基线 afd9456 没有），语义未变 |

### 8.5 HTTP 接口变化

| 变化 | 内容 |
| --- | --- |
| 新增路由 | `GET/POST /api/sessions`、`GET/DELETE /api/sessions/:id`、`GET/POST /api/devices`、`GET /api/discovery/info`、`GET /api/storage/info`、`GET /api/report/aggregate`、`GET /api/logs/query` |
| `POST /api/chat` | 请求体可带 `device_id/device_name/session_id`；带了任一个走会话用例，响应回填 `session_id/topic` |
| 错误响应 | 新增 `StoreError` 映射：`InvalidInput`→400、`NotFound`→404、`Conflict`→409、`Io/Schema`→500 |
| 鉴权 | 所有新路由同样要求 `X-App-Token`；`/api/ping` 除外 |

### 8.6 GUI 侧接入建议（不改界面代码，仅给调用顺序）

1. 启动：`GET /api/discovery/info` 取 `server_id + shops`，展示“已自动连接后台”。
2. 游客首次运行：本地持久化 `device_id`（`dev-*`），之后 `POST /api/chat` 带上
   `device_id + device_name`，从响应取 `session_id` 继续会话。
3. 头像台切小妖：下一步提问直接换 `monster`；**换小妖会开新会话**（会话 id 变化），
   同一小妖连续提问按 `device + channel + shop + day + monster` 自动复用，无需手动开
   新会话；客户端以响应里的 `session_id` 为准即可。**不要**在切小妖时先
   `DELETE /api/sessions/:id` 再把旧 id 传回去——旧会话关闭后服务端会新开一段，导致
   `turn_count` 归 1、统计 `sessions` 被放大（见 §4.6 反例）。旧会话保留在库里可查，
   本来就是按小妖分段的预期形状。
4. 店铺归属：游客选中店铺后，提问带真实 `shop_id`（不要传空白串）；该店周报与今日统计
   才能看到这条咨询（见 §4.5）。不选店铺就不传，不影响提问，统计进 `shop_id: null` 桶。
5. 统计面板：`GET /api/report/aggregate?days=7`（按店铺看 `shops[]`，按主题看
   `topics[]`，按时间窗传 `from_ms/to_ms`）。注意 `GET /api/stats/today` 的 `total`
   恒为全站今日总数，`shop_id` 只作用于 `by_monster` 与 `shop_total`（见 §4.6）。
6. 会话/设备调试页：`GET /api/sessions`、`GET /api/devices`。列表类接口都有默认条数/上限：
   会话列表 `limit` 默认 100、上限 1000；咨询检索 `limit` 默认 200、上限 5000；
   阶段 1 的 `chatlog:<day>` 每日最多保留 200 条（`LEGACY_LOG_CAP`）。传超限值会被截到上限，
   不会报错。
