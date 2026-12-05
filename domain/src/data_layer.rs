//! 阶段 2 数据层契约（仍属领域层，不依赖任何框架）。
//!
//! 本模块定义：
//! - 会话实体 `ChatSession` 与 `SessionRepository`（三只小妖的会话键空间）；
//! - 设备标识 `DeviceProfile` 与 `DeviceRepository`（游客端自动发现的身份）；
//! - 咨询检索 `ConsultationQuery`、周报聚合 `WeeklyAggregate`（按店铺 / 时间窗 / 主题）；
//! - 存储错误 `StoreError`、迁移元信息 `SchemaInfo` / `MigrationReport`；
//! - 纯领域聚合与主题分类（基础设施层只负责读写，聚合规则集中在领域层，三端一致）。
//!
//! 兼容原则：所有新字段都带 `serde(default)`，旧版 JSON（旧 sled 键、旧客户端请求）
//! 仍能反序列化；旧 `chatlog:<day>` / `count:*` 键不删除、不改写。

use crate::{monsters, ConsultationRecord, MonsterCount};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

// ================= 错误类型 =================

/// 存储错误码（HTTP 适配时映射为状态码，见 `StoreError::http_status`）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StoreErrorCode {
    /// 入参不合法（空 device_id、时间窗倒置等）→ 400
    InvalidInput,
    /// 目标不存在（session / device 查无此 id）→ 404
    NotFound,
    /// 状态冲突（重复启动、会话已关闭等）→ 409
    Conflict,
    /// 底层 IO / 编解码失败 → 500
    Io,
    /// 数据版本不兼容 → 500
    Schema,
}

/// 数据层统一错误（各仓储新方法都返回它，接口层不再解析字符串）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct StoreError {
    pub code: StoreErrorCode,
    pub message: String,
}

impl StoreError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: StoreErrorCode::InvalidInput,
            message: message.into(),
        }
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            code: StoreErrorCode::NotFound,
            message: message.into(),
        }
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            code: StoreErrorCode::Conflict,
            message: message.into(),
        }
    }
    pub fn io(message: impl Into<String>) -> Self {
        Self {
            code: StoreErrorCode::Io,
            message: message.into(),
        }
    }
    pub fn schema(message: impl Into<String>) -> Self {
        Self {
            code: StoreErrorCode::Schema,
            message: message.into(),
        }
    }

    /// HTTP 状态码映射（供 axum 适配层直接使用）。
    pub fn http_status(&self) -> u16 {
        match self.code {
            StoreErrorCode::InvalidInput => 400,
            StoreErrorCode::NotFound => 404,
            StoreErrorCode::Conflict => 409,
            StoreErrorCode::Io | StoreErrorCode::Schema => 500,
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for StoreError {}

// ================= 会话 =================

/// 会话实体：一台设备在一家店（或游客导览）与一只小妖的一段连续对话。
///
/// 键空间（sled 树 `p2_sessions`）：`{started_at_ms:013}:{session_id}`。
/// 同一设备、同一渠道、同一店铺、同一天再次提问时由仓储复用未关闭的会话
/// （`start_or_resume`），因此会话数按“设备·店铺·天”收敛，一条提问不再算一段会话。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ChatSession {
    /// `sess-{ms:x}-{seq:x}`，服务端生成，全局唯一
    pub id: String,
    /// 渠道：`visitor`（游客端）/ `shop`（商家端）
    pub channel: String,
    /// 设备标识（客户端首次运行生成并持久化，游客端自动发现后随请求上报）
    pub device_id: String,
    /// 店铺标识；游客端导览会话为 None
    #[serde(default)]
    pub shop_id: Option<String>,
    /// 当前值班小妖：dujiao / baibu / yaguai
    pub monster: String,
    /// 首次提问时刻（Unix 毫秒）
    pub started_at_ms: i64,
    /// 最近一次提问时刻（Unix 毫秒）
    pub last_active_ms: i64,
    /// 窗口内提问轮数
    pub turn_count: u64,
    /// 是否已关闭（关闭后同一设备再次提问会新建会话）
    #[serde(default)]
    pub closed: bool,
    /// 会话归属日（本地时区 `%Y-%m-%d`，便于按天归档与迁移）
    #[serde(default)]
    pub day: String,
}

/// 启动/恢复会话的入参。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SessionStart {
    /// `visitor` | `shop`
    pub channel: String,
    /// 客户端持久化的设备标识；为空时仓储生成一个
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub shop_id: Option<String>,
    /// 小妖 id；为空按独角处理
    #[serde(default)]
    pub monster: String,
    /// 客户端建议的设备名（首次注册时展示用）
    #[serde(default)]
    pub device_name: String,
}

/// 会话列表查询条件（全部可选，条件之间是 AND）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SessionQuery {
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub shop_id: Option<String>,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub monster: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// 最多返回多少条（默认 100，上限 1000）
    #[serde(default)]
    pub limit: Option<usize>,
}

/// 会话仓储：三只小妖的会话键空间。
pub trait SessionRepository: Send + Sync {
    /// 开始或恢复会话：
    /// 同 device_id + channel + shop_id + day 且未关闭 → 复用并 `turn_count += 1`；
    /// 否则新建。`device_id` 为空时自动生成。
    fn start_or_resume(&self, start: &SessionStart) -> Result<ChatSession, StoreError>;

    /// 按 session_id 追加一轮提问（更新 last_active_ms / turn_count / monster）。
    fn touch(&self, session_id: &str, monster: &str) -> Result<ChatSession, StoreError>;

    fn get(&self, session_id: &str) -> Option<ChatSession>;

    /// 按条件倒序（最近活跃优先）列出会话。
    fn list(&self, q: &SessionQuery) -> Result<Vec<ChatSession>, StoreError>;

    /// 关闭会话（幂等：已关闭再关仍返回当前状态）。
    fn close(&self, session_id: &str) -> Result<ChatSession, StoreError>;
}

// ================= 设备标识 =================

/// 设备档案：游客端 / 商家端自动发现时的稳定身份。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DeviceProfile {
    /// `dev-{ms:x}-{seq:x}`
    pub device_id: String,
    #[serde(default)]
    pub name: String,
    /// `visitor` | `shop`
    pub channel: String,
    /// 最近绑定的店铺（游客端为 None）
    #[serde(default)]
    pub shop_id: Option<String>,
    /// 首次出现 / 最近出现（Unix 毫秒）
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    /// 该设备发起过的自动发现次数（客户端上报或服务端累计）
    #[serde(default)]
    pub discoveries: u64,
}

/// 设备注册（upsert）入参。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DeviceRegistration {
    /// 为空则服务端生成
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub shop_id: Option<String>,
}

/// 设备仓储：游客端自动发现所需的设备标识。
pub trait DeviceRepository: Send + Sync {
    /// 注册或更新设备；已存在则保留 first_seen_ms，刷新 last_seen_ms。
    fn upsert(&self, reg: &DeviceRegistration) -> Result<DeviceProfile, StoreError>;
    fn get(&self, device_id: &str) -> Option<DeviceProfile>;
    fn list(&self) -> Vec<DeviceProfile>;
}

// ================= 店铺标识（自动发现用） =================

/// 店铺标识（值对象）：自动发现响应只暴露“找得到店”所需的最小字段。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ShopIdentity {
    pub shop_id: String,
    pub name: String,
    pub monster: String,
    #[serde(rename = "type")]
    pub typ: String,
    pub updated_at_ms: i64,
}

/// 店铺标识仓储：发现服务从这里取“本后台有哪些店”。
pub trait ShopIdentityRepository: Send + Sync {
    fn upsert(&self, identity: ShopIdentity) -> Result<(), StoreError>;
    fn get(&self, shop_id: &str) -> Option<ShopIdentity>;
    fn list(&self) -> Vec<ShopIdentity>;
}

/// 自动发现应答（HTTP 等价视图；UDP 广播由阶段 1 的发现服务提供，
/// 两者共用 `server_id` + `shops` 这一最小数据形状）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DiscoveryInfo {
    pub server_id: String,
    pub shops: Vec<ShopIdentity>,
}

// ================= 咨询检索 =================

/// 咨询检索条件（全部可选，条件之间是 AND）。
/// 时间窗按 `at_ms`（Unix 毫秒，闭区间）；旧记录迁移时会补算 `at_ms`。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ConsultationQuery {
    #[serde(default)]
    pub shop_id: Option<String>,
    #[serde(default)]
    pub monster: Option<String>,
    /// `visitor` | `shop`
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    /// 主题 id（见 `topics()`），如 ticket / route / food
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// 默认 200，上限 5000
    #[serde(default)]
    pub limit: Option<usize>,
    /// 跳过最近 N 条（分页）
    #[serde(default)]
    pub offset: Option<usize>,
}

impl ConsultationQuery {
    /// 最近 `days` 天（含今天）的时间窗；`now_ms` 由调用方提供，领域层不读时钟。
    pub fn last_days(days: i64, now_ms: i64) -> Self {
        let span = days.max(1) * DAY_MS;
        Self {
            from_ms: Some(now_ms - span + 1),
            to_ms: Some(now_ms),
            ..Default::default()
        }
    }
}

/// 一天的毫秒数。
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;

// ================= 主题分类 =================

/// 主题定义（值对象）：稳定 id + 中文名 + 触发关键词。
#[derive(Serialize, Clone, Debug)]
pub struct TopicDef {
    pub id: &'static str,
    pub label: &'static str,
    pub keywords: &'static [&'static str],
}

/// 周报主题表：顺序即展示顺序，`other` 兜底。
pub fn topics() -> Vec<TopicDef> {
    vec![
        TopicDef {
            id: "ticket",
            label: "门票与优惠",
            keywords: &["门票", "票价", "优惠", "免费", "学生票", "半价", "预约"],
        },
        TopicDef {
            id: "route",
            label: "交通与路线",
            keywords: &["怎么走", "路线", "停车", "公交", "打车", "导航", "多远", "地址"],
        },
        TopicDef {
            id: "food",
            label: "美食推荐",
            keywords: &["好吃", "吃什么", "美食", "小吃", "鸭头", "烤饼", "夜宵", "饭店"],
        },
        TopicDef {
            id: "stay",
            label: "住宿与民宿",
            keywords: &["民宿", "住宿", "酒店", "房间", "加床", "入住", "退房", "早餐"],
        },
        TopicDef {
            id: "shopping",
            label: "特产与购物",
            keywords: &["特产", "胡柚", "伴手礼", "哪里买", "带走", "购物", "礼盒"],
        },
        TopicDef {
            id: "hours",
            label: "开放时间",
            keywords: &["几点", "开放", "营业", "关门", "时间", "开到", "周一"],
        },
        TopicDef {
            id: "family",
            label: "亲子与宠物",
            keywords: &["宠物", "带狗", "小孩", "亲子", "儿童", "推车", "老人"],
        },
        TopicDef {
            id: "invoice",
            label: "发票与支付",
            keywords: &["发票", "开票", "付款", "支付", "微信", "支付宝", "现金"],
        },
        TopicDef {
            id: "weather",
            label: "天气与应急",
            keywords: &["下雨", "天气", "雨天", "医疗", "急救", "投诉", "厕所", "丢失"],
        },
        TopicDef {
            id: "legend",
            label: "传说与打卡",
            keywords: &["传说", "故事", "打卡", "三小妖", "钟楼", "白布", "鸭小妖", "独角"],
        },
        TopicDef {
            id: "other",
            label: "其他",
            keywords: &[],
        },
    ]
}

/// 主题分类领域服务：关键词命中数最多者胜，平票按主题表顺序；无命中归 `other`。
pub struct TopicService;

impl TopicService {
    pub fn classify(text: &str) -> &'static str {
        let text = text.trim();
        if text.is_empty() {
            return "other";
        }
        let mut best: (&'static str, usize) = ("other", 0);
        for t in topics() {
            if t.id == "other" {
                continue;
            }
            let hits = t
                .keywords
                .iter()
                .filter(|k| !k.is_empty() && text.contains(**k))
                .count();
            if hits > best.1 {
                best = (t.id, hits);
            }
        }
        best.0
    }

    /// 主题中文名（未知 id 原样返回）。
    pub fn label(id: &str) -> String {
        topics()
            .into_iter()
            .find(|t| t.id == id)
            .map(|t| t.label.to_string())
            .unwrap_or_else(|| id.to_string())
    }

    /// 主题关键词（用于契约文档与前端提示）。
    pub fn keywords(id: &str) -> Vec<String> {
        topics()
            .into_iter()
            .find(|t| t.id == id)
            .map(|t| t.keywords.iter().map(|s| s.to_string()).collect())
            .unwrap_or_default()
    }
}

// ================= 聚合 =================

/// 单主题统计。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct TopicStat {
    pub topic: String,
    pub label: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub asked: u64,
    /// 相对热度：asked / 窗口内最高主题 asked，0.0–1.0
    pub heat: f32,
}

/// 按回答来源统计（`local` / `ai`）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SourceCount {
    pub source: String,
    pub count: u64,
}

/// 单店铺统计。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ShopStat {
    /// None 表示游客端导览（未绑定店铺）
    #[serde(default)]
    pub shop_id: Option<String>,
    pub total: u64,
    pub by_monster: Vec<MonsterCount>,
    pub by_source: Vec<SourceCount>,
}

/// 按天计数（趋势）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DailyCount {
    pub day: String,
    pub total: u64,
}

/// 周报聚合结果（一次查询返回，按店铺 / 时间窗 / 主题三个维度）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct WeeklyAggregate {
    /// 实际生效的时间窗（Unix 毫秒，闭区间）
    pub from_ms: i64,
    pub to_ms: i64,
    pub total: u64,
    /// 窗口内有提问的会话数
    pub sessions: u64,
    /// 窗口内出现的设备数
    pub devices: u64,
    pub by_monster: Vec<MonsterCount>,
    pub by_source: Vec<SourceCount>,
    pub shops: Vec<ShopStat>,
    pub topics: Vec<TopicStat>,
    pub daily: Vec<DailyCount>,
}

/// 聚合查询条件。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AggregateQuery {
    #[serde(default)]
    pub shop_id: Option<String>,
    /// 只看某只小妖（可选）
    #[serde(default)]
    pub monster: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
}

impl AggregateQuery {
    /// 最近 `days` 天（含今天），`now_ms` 由调用方提供。
    pub fn last_days(days: i64, now_ms: i64) -> Self {
        ConsultationQuery::last_days(days, now_ms).into_aggregate()
    }
}

impl ConsultationQuery {
    pub fn into_aggregate(self) -> AggregateQuery {
        AggregateQuery {
            shop_id: self.shop_id,
            monster: None,
            from_ms: self.from_ms,
            to_ms: self.to_ms,
        }
    }
}

/// 纯领域聚合：把一批已带 `at_ms` / `day` / `topic` 的咨询记录汇总成周报。
///
/// 规则：
/// - 时间窗按 `at_ms` 闭区间过滤（缺失 `at_ms` 的旧记录不参与带窗查询，但仍计入无窗查询）；
/// - 主题：记录自带 `topic` 优先，缺失时现场调用 `TopicService::classify(user)`；
/// - 热度：`asked / 最高主题 asked`，最高者恒为 1.0；
/// - `sessions` / `devices` 按去重后的 id 计数（空 id 不计）。
pub fn aggregate_records(records: &[ConsultationRecord], q: &AggregateQuery) -> WeeklyAggregate {
    let mut out = WeeklyAggregate {
        from_ms: q.from_ms.unwrap_or(i64::MIN),
        to_ms: q.to_ms.unwrap_or(i64::MAX),
        ..Default::default()
    };
    let mut monster_counts: std::collections::BTreeMap<String, u64> =
        std::collections::BTreeMap::new();
    let mut source_counts: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut topic_counts: std::collections::BTreeMap<String, u64> =
        std::collections::BTreeMap::new();
    let mut day_counts: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut shops: std::collections::BTreeMap<Option<String>, Vec<&ConsultationRecord>> =
        std::collections::BTreeMap::new();
    let mut sessions: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut devices: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    for rec in records {
        if let Some(from) = q.from_ms {
            match rec.at_ms {
                Some(at) if at >= from => {}
                _ => continue,
            }
        }
        if let Some(to) = q.to_ms {
            match rec.at_ms {
                Some(at) if at <= to => {}
                _ => continue,
            }
        }
        if let Some(shop) = &q.shop_id {
            if rec.shop_id.as_deref() != Some(shop.as_str()) {
                continue;
            }
        }
        if let Some(monster) = &q.monster {
            if rec.monster != *monster {
                continue;
            }
        }
        out.total += 1;
        *monster_counts.entry(rec.monster.clone()).or_insert(0) += 1;
        *source_counts.entry(rec.source.clone()).or_insert(0) += 1;
        let topic = match rec.topic.as_deref() {
            Some(t) if !t.is_empty() => t.to_string(),
            _ => TopicService::classify(&rec.user).to_string(),
        };
        *topic_counts.entry(topic).or_insert(0) += 1;
        if let Some(day) = rec.day.as_deref().filter(|d| !d.is_empty()) {
            *day_counts.entry(day.to_string()).or_insert(0) += 1;
        }
        if let Some(id) = rec.session_id.as_deref().filter(|s| !s.is_empty()) {
            sessions.insert(id.to_string());
        }
        if let Some(id) = rec.device_id.as_deref().filter(|s| !s.is_empty()) {
            devices.insert(id.to_string());
        }
        shops
            .entry(rec.shop_id.clone())
            .or_default()
            .push(rec);
    }

    out.sessions = sessions.len() as u64;
    out.devices = devices.len() as u64;

    let canonical: Vec<String> = monsters().iter().map(|m| m.id.to_string()).collect();
    out.by_monster = canonical
        .iter()
        .map(|id| MonsterCount {
            monster: id.clone(),
            count: *monster_counts.get(id).unwrap_or(&0),
        })
        .chain(
            monster_counts
                .iter()
                .filter(|(id, _)| !canonical.contains(id))
                .map(|(id, count)| MonsterCount {
                    monster: id.clone(),
                    count: *count,
                }),
        )
        .collect();

    let mut source_list: Vec<SourceCount> = source_counts
        .into_iter()
        .map(|(source, count)| SourceCount { source, count })
        .collect();
    source_list.sort_by(|a, b| b.count.cmp(&a.count).then(a.source.cmp(&b.source)));
    out.by_source = source_list;

    let build_by_monster = |recs: &[&ConsultationRecord]| {
        let mut m: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
        for r in recs {
            *m.entry(r.monster.clone()).or_insert(0) += 1;
        }
        canonical
            .iter()
            .map(|id| MonsterCount {
                monster: id.clone(),
                count: *m.get(id).unwrap_or(&0),
            })
            .collect::<Vec<_>>()
    };
    let build_by_source = |recs: &[&ConsultationRecord]| {
        let mut m: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
        for r in recs {
            *m.entry(r.source.clone()).or_insert(0) += 1;
        }
        let mut v: Vec<SourceCount> = m
            .into_iter()
            .map(|(source, count)| SourceCount { source, count })
            .collect();
        v.sort_by(|a, b| b.count.cmp(&a.count).then(a.source.cmp(&b.source)));
        v
    };

    let mut shop_list: Vec<ShopStat> = shops
        .into_iter()
        .map(|(shop_id, recs)| ShopStat {
            shop_id,
            total: recs.len() as u64,
            by_monster: build_by_monster(&recs),
            by_source: build_by_source(&recs),
        })
        .collect();
    shop_list.sort_by(|a, b| b.total.cmp(&a.total).then(a.shop_id.cmp(&b.shop_id)));
    out.shops = shop_list;

    let max_asked = topic_counts.values().copied().max().unwrap_or(0);
    let mut topic_list: Vec<TopicStat> = topics()
        .into_iter()
        .map(|t| {
            let asked = *topic_counts.get(t.id).unwrap_or(&0);
            TopicStat {
                topic: t.id.to_string(),
                label: t.label.to_string(),
                keywords: t.keywords.iter().map(|s| s.to_string()).collect(),
                asked,
                heat: if max_asked == 0 {
                    0.0
                } else {
                    asked as f32 / max_asked as f32
                },
            }
        })
        .collect();
    // 未在主题表里的历史主题（理论上不会出现）追加在后面
    for (id, asked) in topic_counts.iter() {
        if !topic_list.iter().any(|t| t.topic == *id) {
            topic_list.push(TopicStat {
                topic: id.clone(),
                label: id.clone(),
                keywords: Vec::new(),
                asked: *asked,
                heat: if max_asked == 0 {
                    0.0
                } else {
                    *asked as f32 / max_asked as f32
                },
            });
        }
    }
    topic_list.sort_by(|a, b| b.asked.cmp(&a.asked).then(a.topic.cmp(&b.topic)));
    out.topics = topic_list;

    out.daily = day_counts
        .into_iter()
        .map(|(day, total)| DailyCount { day, total })
        .collect();
    out
}

// ================= 迁移元信息 =================

/// 当前数据层 schema 版本。
///
/// * 2：阶段 2 的命名树 + 有序键（会话 / 日志 / 设备 / 店铺 / 计数）。
/// * 3：客服 / 计费 / 商家 / 工单状态落进同一个库（`svc_*` / `bill_*` / `mch_*` / `ho_*`），
///   见 `infrastructure/src/support.rs`。只新增键，不动旧键。
///
/// 迁移幂等：`p2_meta.schema_version >= SCHEMA_VERSION` 时直接跳过，不删除任何旧键。
pub const SCHEMA_VERSION: u32 = 3;

/// 存储 schema 概览（后台/运维查看迁移状态）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SchemaInfo {
    pub version: u32,
    /// 本后台实例的稳定 id（自动发现响应里带出）
    pub server_id: String,
    /// 最近一次迁移完成时刻（Unix 毫秒；未迁移为 0）
    pub migrated_at_ms: i64,
    pub logs: u64,
    pub sessions: u64,
    pub devices: u64,
    pub shop_identities: u64,
}

/// 迁移报告（`migrate()` 返回值）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct MigrationReport {
    /// 相对本次调用前是否真的执行了迁移
    pub migrated: bool,
    /// 从旧 `chatlog:<day>` 迁入的新日志条数
    pub legacy_records: u64,
    /// 迁入/刷新的店铺标识数
    pub shop_identities: u64,
    pub from_version: u32,
    pub to_version: u32,
}

/// 平台存储元信息仓储：迁移状态与运维视图。
pub trait PlatformMetaRepository: Send + Sync {
    /// 幂等迁移：旧键只读、不删除；可重复调用。
    fn migrate(&self) -> Result<MigrationReport, StoreError>;
    fn schema_info(&self) -> Result<SchemaInfo, StoreError>;
    fn server_id(&self) -> String;
}

// ================= id 生成 =================

static ID_SEQ: AtomicU64 = AtomicU64::new(0);

fn now_ms_internal() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 生成 `{prefix}-{毫秒:x}-{序号:x}` 形式的 id。
/// 领域层不引随机数依赖；毫秒 + 进程内自增序号，演示级唯一性足够。
pub fn new_id(prefix: &str) -> String {
    let ms = now_ms_internal();
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed) & 0xffff;
    format!("{prefix}-{ms:x}-{seq:04x}")
}
