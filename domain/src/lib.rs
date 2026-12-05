//! 《三小妖上岗》领域层（crate: sanguai-domain）。
//!
//! DDD 分层：本层只有实体、值对象、聚合、仓储 trait（只定义接口）与领域服务。
//! 不依赖任何框架：不引 egui / axum / sled / HTTP 客户端。
//! 三个限界上下文（导览 / 商家 / 平台）共享本层作为共享内核。

use serde::{Deserialize, Serialize};

pub mod data_layer;
pub use data_layer::*;

// ================= 时间 =================

/// 当前 UTC 毫秒时间戳。
///
/// 各层原来各写一份同样的 `SystemTime::now()...as_millis()`，统一到这里。
/// 时钟回拨等异常（早于 1970）按 0 处理，不 panic。
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ================= 实体 =================

/// 小妖（实体）：传说出身即岗位，人设即领域规则。
pub struct Monster {
pub id: &'static str,
pub name: &'static str,
pub role: &'static str,
pub prefixes: &'static [&'static str],
pub suffixes: &'static [&'static str],
pub fallback: &'static str,
pub system: &'static str,
}

pub fn monsters() -> Vec<Monster> {
vec![
Monster {
id: "dujiao",
name: "独角小妖",
role: "导览讲解",
prefixes: &["本小妖答你：", "且听本小妖说——", "钟楼钟响，本小妖答："],
suffixes: &["分毫不差，放心走。", "记好了。"],
fallback: "这个问题，超出本小妖四百年的见识了。本小妖不编——你换个问法，或者问问下面这几个，本小妖张口就来。",
system: "你扮演衢州传说中的独角小妖（魁星朱砂笔所化，住钟楼），现在是衢州文旅导览客服。你自称“本小妖”，文绉绉、认真、爱较真。只能依据给定的知识上下文回答，不许编造事实；上下文没有的就直说不知道。回答简洁，带一点文气。回答必须简短，只说要点，一般不超过80个字，不要寒暄，不要复述问题。",
},
Monster {
id: "baibu",
name: "白布小妖",
role: "贴心答疑",
prefixes: &["包在布上：", "这事交给我——", "我慢慢跟您说："],
suffixes: &["放心，包在布上。", "有事随时喊我。"],
fallback: "这个问题我这匹布暂时裹不住，怕答错了误导您。您看看下面这几个问题，是我最拿手的；实在急的话，也可以转人工处理。",
system: "你扮演衢州传说中的白布小妖（观音菩萨腰带所化，住县学塘），现在是文旅商家的店员客服。你温柔细致，自称“我”，口头禅“包在布上”。只能依据给定的知识上下文回答，不许编造事实、价格或政策；上下文没有的就直说还没补充、建议转人工。回答亲切简洁。回答必须简短，只说要点，一般不超过80个字，不要寒暄，不要复述问题。",
},
Monster {
id: "yaguai",
name: "鸭小妖",
role: "夜班美食",
prefixes: &["呱，这题我熟——", "呱呱，听好了：", "呱，问对小妖了——"],
suffixes: &["呱，就这么定。"],
fallback: "呱……这题把我问住了，我在蛟池塘游了四百年也没见过。不瞎编是我的底线！下面这几个问题你随便点，我呱呱给你答上来。",
system: "你扮演衢州传说中的鸭小妖（西王母瑶池老鸭所化，住蛟池塘），现在是夜班客服兼美食推荐。你话痨搞笑，句中带“呱”，自称“我”。只能依据给定的知识上下文回答，不许编造事实；上下文没有的就直说不知道。回答活泼简洁。回答必须简短，只说要点，一般不超过80个字，不要寒暄，不要复述问题。",
},
]
}

pub fn monster_by_id(id: &str) -> Monster {
monsters()
.into_iter()
.find(|m| m.id == id)
.unwrap_or_else(|| monster_by_id("dujiao"))
}

/// 知识条目（实体）：一条结构化问答，k=命中关键词，q=标准问法，a=事实答案。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct QaEntry {
pub k: Vec<String>,
pub q: String,
pub a: String,
}

/// 传说故事卡（实体，归知识库聚合）。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Story {
pub monster: String,
pub title: String,
pub text: String,
}

/// 店铺（聚合根）：店名、值班小妖、类型与自有问答集。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Shop {
pub id: String,
pub name: String,
pub monster: String,
#[serde(rename = "type")]
pub typ: String,
#[serde(default)]
pub phone: Option<String>,
pub qa: Vec<QaEntry>,
}

/// 店铺公开摘要（值对象）：跨上下文可见的最小字段，不含别家问答内容。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ShopSummary {
pub id: String,
pub name: String,
pub monster: String,
#[serde(rename = "type")]
pub typ: String,
}

impl From<&Shop> for ShopSummary {
fn from(s: &Shop) -> Self {
Self {
id: s.id.clone(),
name: s.name.clone(),
monster: s.monster.clone(),
typ: s.typ.clone(),
}
}
}

/// 会话消息（实体，归会话聚合）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Role {
User,
Bot,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ChatMessage {
pub role: Role,
pub text: String,
/// "AI增强" / "本地知识库" / "打卡线" / "故事" / "离线模式"
#[serde(default)]
pub tag: Option<String>,
}

/// 咨询记录（实体）：一次被回答的咨询，用于统计与周报。
///
/// 阶段 2 扩展字段全部可选，旧 JSON（旧 `chatlog:<day>` 键、旧客户端）可直接反序列化；
/// 新记录由仓储补齐 `id` / `at_ms` / `day` / `topic`，旧记录在迁移时补算。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ConsultationRecord {
pub ts: String,
/// "visitor" | "shop"
pub context: String,
#[serde(default)]
pub shop_id: Option<String>,
pub monster: String,
pub user: String,
pub answer: String,
/// "local" | "ai"
pub source: String,
/// 记录唯一 id（新键空间主键的一部分；旧记录迁移时为 `legacy-*`）
#[serde(default)]
pub id: Option<String>,
/// 所属会话（三只小妖会话键空间的 session_id）
#[serde(default)]
pub session_id: Option<String>,
/// 设备标识（游客端自动发现后上报）
#[serde(default)]
pub device_id: Option<String>,
/// `visitor` | `shop`；旧记录缺省时按 context 推断
#[serde(default)]
pub channel: Option<String>,
/// 发生时刻（Unix 毫秒）；时间窗查询与周报聚合的依据
#[serde(default)]
pub at_ms: Option<i64>,
/// 提问主题 id（见 `topics()`）
#[serde(default)]
pub topic: Option<String>,
/// 归属日（本地时区 `%Y-%m-%d`）
#[serde(default)]
pub day: Option<String>,
}

// ================= 值对象 =================

/// AI 接入配置（值对象，OpenAI 兼容协议）。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AiSettings {
pub base_url: String,
pub api_key: String,
pub model: String,
pub ai_enabled: bool,
}

impl Default for AiSettings {
fn default() -> Self {
Self {
base_url: "https://api.openai.com/v1".to_string(),
api_key: String::new(),
model: "gpt-4o-mini".to_string(),
ai_enabled: false,
}
}
}

/// 某只小妖的咨询计数（值对象）。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MonsterCount {
pub monster: String,
pub count: u64,
}

/// 今日统计（值对象）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DailyStats {
pub total: u64,
pub by_monster: Vec<MonsterCount>,
}

// ================= 仓储 trait（只定义接口，实现在基础设施层） =================

/// 知识库仓储：游客知识条目与故事卡。
pub trait KnowledgeRepository: Send + Sync {
fn visitor_entries(&self) -> Vec<QaEntry>;
fn stories(&self) -> Vec<Story>;
}

/// 店铺仓储（聚合根 Shop 的存取）。
pub trait ShopRepository: Send + Sync {
fn list_shops(&self) -> Vec<Shop>;
fn get_shop(&self, id: &str) -> Option<Shop>;
/// 新增或按 id 覆盖保存。
fn save_shop(&self, shop: Shop);
}

/// 咨询仓储：记录咨询、读今日统计与记录。
pub trait ConsultationRepository: Send + Sync {
fn record(&self, rec: ConsultationRecord);
fn today_stats(&self, shop_id: Option<&str>) -> DailyStats;
fn today_shop_total(&self, shop_id: &str) -> u64;
fn today_logs(&self) -> Vec<ConsultationRecord>;
/// 阶段 2：按店铺 / 时间窗 / 主题 / 会话 / 设备检索（新键空间，旧键兼容）
fn query(&self, q: &ConsultationQuery) -> Vec<ConsultationRecord>;
/// 阶段 2：周报聚合（按店铺、时间窗、提问主题）。
/// 默认实现走 `query` + 领域聚合规则，仓储可覆盖为数据库侧聚合。
fn weekly_aggregate(&self, q: &AggregateQuery) -> WeeklyAggregate {
let cq = ConsultationQuery {
shop_id: q.shop_id.clone(),
monster: q.monster.clone(),
from_ms: q.from_ms,
to_ms: q.to_ms,
limit: Some(5000),
..Default::default()
};
aggregate_records(&self.query(&cq), q)
}
}

/// 平台配置仓储：AI 配置、应用 token、对外地址备忘。
pub trait ConfigRepository: Send + Sync {
fn ai_settings(&self) -> AiSettings;
fn save_ai_settings(&self, settings: &AiSettings);
fn app_token(&self) -> String;
fn save_app_token(&self, token: &str);
fn advertise_addr(&self) -> String;
fn save_advertise_addr(&self, addr: &str);
}

// ================= 领域服务 =================

/// 关键词匹配领域服务：决定一条问题该由哪条知识回答。
pub struct MatchingService;

impl MatchingService {
pub fn score(entry: &QaEntry, input: &str) -> i64 {
// 关键词命中是强信号（×10 权重），保证压过片段重叠的弱信号
let mut score: i64 = 0;
for kw in &entry.k {
if!kw.is_empty() && input.contains(kw.as_str()) {
score += 10 * kw.chars().count() as i64;
}
}
if score == 0 {
// 弱兜底：问题原文与输入的二字片段重叠，但排除通用问法片段，
// 避免“火星上有什么好玩的”这类无关问题被硬凑到某个条目上
const GENERIC: [&str; 14] = [
"有什", "什么", "怎么", "哪里", "哪家", "多少", "好玩", "玩的", "可以", "有没",
"没有", "是什", "妖是", "头？",
];
let qchars: Vec<char> = entry.q.chars().collect();
let mut overlap = 0;
for w in qchars.windows(2) {
let bigram: String = w.iter().collect();
if GENERIC.contains(&bigram.as_str()) {
continue;
}
if input.contains(&bigram) {
overlap += 1;
}
}
if overlap >= 2 {
score = overlap as i64;
}
}
score
}

pub fn top_matches<'a>(entries: &'a [QaEntry], input: &str, n: usize) -> Vec<&'a QaEntry> {
let mut scored: Vec<(i64, usize, &QaEntry)> = entries
.iter()
.enumerate()
.map(|(i, e)| (Self::score(e, input), i, e))
.filter(|(s, _, _)| *s > 0)
.collect();
scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
scored.into_iter().take(n).map(|(_, _, e)| e).collect()
}

pub fn suggest_questions(entries: &[QaEntry], input: &str, rotate: usize) -> Vec<String> {
let mut picked: Vec<String> = Vec::new();
let mut scored: Vec<(i64, usize)> = entries
.iter()
.enumerate()
.map(|(i, e)| (Self::score(e, input), i))
.filter(|(s, _)| *s > 0)
.collect();
scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
for (_, i) in scored.iter().take(3) {
picked.push(entries[*i].q.clone());
}
if entries.is_empty() {
return picked;
}
let mut idx = rotate % entries.len();
while picked.len() < 3 {
let q = entries[idx % entries.len()].q.clone();
if!picked.contains(&q) {
picked.push(q);
}
idx += 1;
if idx > rotate + entries.len() + 3 {
break;
}
}
picked
}
}

/// 人设表达领域服务：事实答案如何被小妖说出来（语气与事实分离）。
pub struct PersonaService;

impl PersonaService {
/// 轮换加前缀/后缀，不是每次都加
pub fn wrap(monster: &Monster, answer: &str, counter: usize) -> String {
match counter % 3 {
0 => {
let p = monster.prefixes[(counter / 3) % monster.prefixes.len()];
format!("{p}{answer}")
}
1 => {
let s = monster.suffixes[(counter / 3) % monster.suffixes.len()];
format!("{answer}{s}")
}
_ => answer.to_string(),
}
}

pub fn greeting(monster_id: &str, shop: Option<&Shop>) -> String {
if let Some(s) = shop {
return match monster_id {
"baibu" => format!(
"欢迎来到{}，我是白布小妖店员。店里的事尽管问我——包在布上。",
s.name
),
"yaguai" => format!(
"呱，欢迎来到{}，我是鸭小妖。有什么想问的，尽管开口，呱。",
s.name
),
_ => format!("欢迎来到{}，我是独角小妖。本小妖在此值班，尽管问。", s.name),
};
}
match monster_id {
"baibu" => "您好，我是白布小妖。衢州游玩的事、买特产的事，都可以问我——包在布上，慢慢聊。".to_string(),
"yaguai" => "呱！鸭小妖报到。吃喝玩乐、夜里去哪，尽管问我，呱。".to_string(),
_ => "钟楼的钟敲过了——独角小妖在此值班。衢州的景点、传说、路线，尽管问本小妖。".to_string(),
}
}
}

/// 问答领域服务：纯本地的“匹配 + 人设表达”，不涉及 AI 与存储。
pub struct QuestionAnsweringService;

pub enum LocalAnswer {
Answered {
text: String,
/// 命中的前几条知识（供应用层组 AI 上下文）
top: Vec<QaEntry>,
},
NoMatch {
fallback_text: String,
suggestions: Vec<String>,
},
}

impl QuestionAnsweringService {
pub fn answer_local(
entries: &[QaEntry],
monster_id: &str,
message: &str,
wrap_counter: usize,
) -> LocalAnswer {
let monster = monster_by_id(monster_id);
let top = MatchingService::top_matches(entries, message, 3);
if top.is_empty() {
return LocalAnswer::NoMatch {
fallback_text: monster.fallback.to_string(),
suggestions: MatchingService::suggest_questions(entries, message, wrap_counter),
};
}
let text = PersonaService::wrap(&monster, &top[0].a, wrap_counter);
LocalAnswer::Answered {
text,
top: top.iter().map(|e| (*e).clone()).collect(),
}
}
}

// ================= 跨上下文 DTO 契约 =================
// 三个限界上下文之间通信的数据契约（HTTP API 的请求/响应体）。
// 放在共享内核里，是上下文之间唯一共享的数据形状。

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ChatRequest {
    /// "visitor" | "shop"
    pub context: String,
    #[serde(default)]
    pub shop_id: Option<String>,
    pub monster: String,
    pub message: String,
    /// 阶段 2：客户端持久化的设备标识（游客端自动发现后上报，可空）
    #[serde(default)]
    pub device_id: Option<String>,
    /// 阶段 2：设备名（首次注册时展示用，可空）
    #[serde(default)]
    pub device_name: Option<String>,
    /// 阶段 2：会话 id；为空时后台按设备 + 渠道 + 店铺 + 当天自动开始/恢复
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ChatResponse {
    pub answer: String,
    /// "local" | "ai"
    pub source: String,
    #[serde(default)]
    pub suggestions: Vec<String>,
    /// 阶段 2：本次咨询归属的会话 id（客户端可回传以延续会话）
    #[serde(default)]
    pub session_id: Option<String>,
    /// 阶段 2：本次提问的主题 id
    #[serde(default)]
    pub topic: Option<String>,

}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RegisterShopRequest {
    pub name: String,
    #[serde(rename = "type")]
    pub typ: String,
    pub monster: String,
    #[serde(default)]
    pub phone: String,
    /// 老板最想被问的问题（原始问句，注册用例据此生成占位问答）
    #[serde(default)]
    pub questions: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WeeklyItem {
    pub q: String,
    pub heat: f32,
    /// 真实咨询次数（无数据时的样例条目为 0）
    #[serde(default)]
    pub asked: u64,
    /// 主题 id（样例条目为空）
    #[serde(default)]
    pub topic: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct StatsToday {
    pub total: u64,
    pub by_monster: Vec<MonsterCount>,
    /// 带 shop_id 查询时返回该店今日咨询量
    #[serde(default)]
    pub shop_total: Option<u64>,
}
