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
/// 回答来源：`kb` | `ai` | `fallback` | `quota` | `local`（见 [`ChatResponse::source`]）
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
#[serde(default)]
pub struct AiSettings {
pub base_url: String,
pub api_key: String,
pub model: String,
pub ai_enabled: bool,
/// 知识库命中置信度阈值（0–100，默认 [`DEFAULT_CONFIDENCE_THRESHOLD`]）。
///
/// 最高分 ≥ 阈值才用知识库作答；调高更保守（宁可交给 AI / 兜底），
/// 调低更容易命中知识库。旧配置文件没有这个字段时按默认值补齐。
pub answer_confidence_threshold: i64,
}

impl Default for AiSettings {
fn default() -> Self {
Self {
base_url: "https://api.openai.com/v1".to_string(),
api_key: String::new(),
model: "gpt-4o-mini".to_string(),
ai_enabled: false,
answer_confidence_threshold: DEFAULT_CONFIDENCE_THRESHOLD,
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

/// 本地知识命中的**置信度阈值**（0–100），对外可配、有默认值。
///
/// 匹配分（见 [`MatchingService::score`]）是这个阈值的同一量纲：
/// * ≥ 阈值的最高分 → 认为「本地知识答得上」，走知识库（`source=kb`，AI 只能润色）；
/// * < 阈值 → 认为「答不上」，**不许拿不相干条目凑答案**，进入 AI 兜底 /
///   [`AnswerPolicy::FALLBACK_TEXT`] 这两级。
///
/// 默认 30：关键词命中（2 字词即 48 分）稳稳过线；仅靠标准问法片段重合的
/// 弱命中最高 35 分，只有重合度很高时才够格。实测「你们店几点关门」「今天天气
/// 怎么样」这类无关问题得 0 分，不会作答。调高（如 60）更保守：只认很具体的
/// 命中，更多问题会落到 AI / 兜底；调低（如 10）更宽：沾一点片段就当命中，
/// 误答风险随之升高。配置项 `answer_confidence_threshold`（0–100）。
pub const DEFAULT_CONFIDENCE_THRESHOLD: i64 = 30;

/// 夹到合法区间（0–100）。配置写坏（负数 / 超大）也不会让阈值失效或全放行。
pub fn clamp_confidence_threshold(v: i64) -> i64 {
    v.clamp(0, 100)
}

/// 一次本地问答的决策结果：由纯领域逻辑算好，应用层只按它执行。
///
/// 关键约定（问题 2 的底线）：
/// * [`LocalAnswer::Answered`] 只在**最高分过阈值**时出现，携带的事实答案一定来
///   自命中的那条知识，不做拼接、不补其他条目；
/// * [`LocalAnswer::NoMatch`] 表示本地答不上，应用层要么问 AI（AI 增强开着且可用），
///   要么回 [`AnswerPolicy::FALLBACK_TEXT`]，**绝不**把不相干知识发出去。
pub enum LocalAnswer {
    Answered {
        text: String,
        /// 命中的前几条知识（供应用层组 AI 上下文；第一条就是答案来源）
        top: Vec<QaEntry>,
        /// 第一条的匹配分（追踪 / 报表用，便于解释「为什么算命中」）。
        score: i64,
    },
    NoMatch {
        /// 本地匹配到的最高分（没到阈值）。0 表示完全没沾边。
        best_score: i64,
        /// 匹配表现较弱的条目只用于「猜你想问」建议，不参与回答。
        suggestions: Vec<String>,
    },
}

/// 兜底话术与来源标记的唯一来源。
pub struct AnswerPolicy;

impl AnswerPolicy {
    /// 本地 / AI 都没答上来时的固定答复。不编造、不拼知识，超出见识就明说。
    pub const FALLBACK_TEXT: &'static str =
        "这个故事，超出本小妖的见识了。本小妖不编——你换个问法，或者去问问人工客服吧。";

    /// 本地知识高置信度命中（AI 只允许润色，事实来自知识库）。
    pub const SOURCE_KB: &'static str = "kb";
    /// 未命中知识、由 AI 增强作答。
    pub const SOURCE_AI: &'static str = "ai";
    /// 未命中知识且 AI 关着 / 失败，回的固定兜底。
    pub const SOURCE_FALLBACK: &'static str = "fallback";
}

/// 关键词匹配领域服务：决定一条问题该由哪条知识回答。
pub struct MatchingService;

impl MatchingService {
/// 短词问法的固定分：34，能过默认阈值 30，但比「关键词整词命中」的 40 低一档
/// ——短词信息量少，长词命中永远排在它前面。
pub const SHORT_WORD_SCORE: i64 = 34;

/// 算作「短词问法」的最大字数（2–4 字）。
const SHORT_QUERY_MAX_LEN: usize = 4;

/// 2–4 字但**没有实义**的问法片段：命中关键词也不给分，否则「什么」「几点」
/// 这类词会命中所有含它的关键词，等于把阈值放水。
const SHORT_QUERY_STOP: [&str; 20] = [
"什么", "怎么", "哪里", "哪家", "多少", "几点", "可以", "有没", "没有", "在哪",
"是谁", "一个", "这个", "那个", "怎么走", "多少钱", "好不好", "有没有", "为什么", "怎么样",
];

/// 输入是不是一个真正有信息量的短词（2–4 字、且不在虚词表里）。
fn is_short_query(input: &str) -> bool {
let n = input.chars().count();
(2..=Self::SHORT_QUERY_MAX_LEN).contains(&n) && !Self::SHORT_QUERY_STOP.contains(&input)
}

/// 一条知识对一句提问的匹配分，**归一化到 0–100**。
///
/// 打分规则（可解释、可调试）：
/// * 命中关键词（必须是输入里连续出现的整词）：按「命中最长的那个词」给分，
///   字数为 L 时得 `40 + 8*(L-2)`，即 2 字 40、3 字 48、5 字 64、9 字及以上
///   封顶 100——「江郎山门票」这类长词一出现就是强命中；
/// * 短词问法：输入本身是 **2–4 字、且不是虚词**（「什么」「怎么」「几点」……
///   不算），而它正好是某条知识关键词的一部分时，给 `SHORT_WORD_SCORE`（34 分，
///   略高于默认阈值 30）。这是为了让「门票」「停车」「厕所在哪」这类**短词**能
///   命中对应条目——只认「是关键词的一部分」，不认「关键词是输入的一部分」，
///   因此「你们店几点关门」不会因为含「几点」就命中「几点能入住」；
/// * 以上都不中，才看标准问法与输入的二字片段重合：**至少 3 段、且重合
///   长度占标准问法 20% 以上**才给分，最高 35 分（比默认阈值 30 略高），
///   短词 / 通用问法片段（「什么」「怎么」「哪家」……）一律不算。
///
/// 这样无关问题（「你们店几点关门」「今天天气怎么样」）拿不到分，
/// 而「胡柚怎么保存」「江郎山多少钱」「门票」「停车」这类真问题能过阈值。
pub fn score(entry: &QaEntry, input: &str) -> i64 {
let input = input.trim();
if input.is_empty() {
return 0;
}
// 1) 关键词：取命中的最长词，越长越可信。
let best_kw_len = entry
.k
.iter()
.filter(|kw| !kw.is_empty() && input.contains(kw.as_str()))
.map(|kw| kw.chars().count())
.max()
.unwrap_or(0);
if best_kw_len > 0 {
// 2 字 40 / 3 字 48 / 5 字 64 …… 9 字及以上 100。
return (40 + 8 * (best_kw_len as i64 - 2)).clamp(40, 100);
}
// 2) 短词问法：2–4 字的实词，是某条关键词的一部分就算命中（34 分）。
if Self::is_short_query(&input) && entry.k.iter().any(|kw| kw.contains(&input)) {
return Self::SHORT_WORD_SCORE;
}
// 3) 弱信号：标准问法的二字片段重叠。必须先过「至少 3 段」的硬门槛，
//    再按占比给分，避免两三个泛用片段就凑成一条「命中」。
const GENERIC: [&str; 14] = [
"有什", "什么", "怎么", "哪里", "哪家", "多少", "好玩", "玩的", "可以", "有没",
"没有", "是什", "妖是", "头？",
];
let qchars: Vec<char> = entry.q.chars().collect();
if qchars.len() < 2 {
return 0;
}
let mut overlap = 0usize;
for w in qchars.windows(2) {
let bigram: String = w.iter().collect();
if GENERIC.contains(&bigram.as_str()) {
continue;
}
if input.contains(&bigram) {
overlap += 1;
}
}
let total = qchars.len() - 1;
if overlap < 3 {
return 0;
}
// 覆盖率（百分比）→ 分：20% 给 35，每多 10% 加 5，封顶 90。
let pct = overlap * 100 / total.max(1);
if pct < 20 {
return 0;
}
let mut s = 35 + ((pct - 20) / 10) as i64 * 5;
s = s.clamp(35, 90);
s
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

impl QuestionAnsweringService {
/// 本地作答。`threshold` 是置信度阈值（见 [`DEFAULT_CONFIDENCE_THRESHOLD`]）。
///
/// 只有**最高分 ≥ 阈值**才回答，且答案只取那一条命中知识的事实原文，
/// 不拼接、不补充其他条目；低于阈值一律 [`LocalAnswer::NoMatch`]。
pub fn answer_local(
entries: &[QaEntry],
monster_id: &str,
message: &str,
wrap_counter: usize,
threshold: i64,
) -> LocalAnswer {
let monster = monster_by_id(monster_id);
let threshold = clamp_confidence_threshold(threshold);
let mut scored: Vec<(i64, usize, &QaEntry)> = entries
.iter()
.enumerate()
.map(|(i, e)| (MatchingService::score(e, message), i, e))
.filter(|(s, _, _)| *s > 0)
.collect();
scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
let best_score = scored.first().map(|(s, _, _)| *s).unwrap_or(0);
let hit = scored.iter().any(|(s, _, _)| *s >= threshold);
if!hit {
return LocalAnswer::NoMatch {
best_score,
suggestions: MatchingService::suggest_questions(entries, message, wrap_counter),
};
}
let top: Vec<QaEntry> = scored
.iter()
.take(3)
.map(|(_, _, e)| (*e).clone())
.collect();
// 事实答案固定取最高分那条；人设只负责语气，不改事实。
let text = PersonaService::wrap(&monster, &top[0].a, wrap_counter);
LocalAnswer::Answered {
text,
top,
score: best_score,
}
}
}

#[cfg(test)]
mod answer_policy_tests {
    use super::*;

    fn kb() -> Vec<QaEntry> {
        vec![
            QaEntry {
                k: vec!["胡柚".into(), "柚子".into()],
                q: "胡柚什么时候买最好？".into(),
                a: "常山胡柚秋冬上市，后熟之后更好吃。".into(),
            },
            QaEntry {
                k: vec!["江郎山门票".into(), "江郎山多少钱".into()],
                q: "江郎山门票多少钱？".into(),
                a: "门票以景区当天公告为准。".into(),
            },
            QaEntry {
                k: vec!["免费".into(), "免费游".into(), "免门票".into()],
                q: "衢州景区有免门票活动吗？".into(),
                a: "有过“全球免费游衢州”活动。".into(),
            },
        ]
    }

    #[test]
    fn unrelated_questions_never_answer_from_kb() {
        let entries = kb();
        for q in [
            "你们店几点关门",
            "今天天气怎么样",
            "有热水吗",
            "帮我订一张去北京的机票",
            "我手机没电了",
        ] {
            let got = QuestionAnsweringService::answer_local(
                &entries,
                "dujiao",
                q,
                0,
                DEFAULT_CONFIDENCE_THRESHOLD,
            );
            assert!(
                matches!(got, LocalAnswer::NoMatch { .. }),
                "无关问题「{q}」不该命中知识库"
            );
        }
    }

    #[test]
    fn real_questions_hit_with_confidence() {
        let entries = kb();
        for q in ["胡柚怎么保存", "江郎山门票多少钱", "现在还有免费游吗"] {
            let got = QuestionAnsweringService::answer_local(
                &entries,
                "dujiao",
                q,
                0,
                DEFAULT_CONFIDENCE_THRESHOLD,
            );
            match got {
                LocalAnswer::Answered { score, top, .. } => {
                    assert!(
                        score >= DEFAULT_CONFIDENCE_THRESHOLD,
                        "「{q}」分数 {score} 没过阈值"
                    );
                    assert!(!top.is_empty());
                }
                LocalAnswer::NoMatch { best_score, .. } => {
                    panic!("「{q}」应该命中，最高分只有 {best_score}")
                }
            }
        }
    }

    #[test]
    fn short_words_hit_but_vague_short_words_do_not() {
        let entries = kb();
        let answers = |q: &str| {
            matches!(
                QuestionAnsweringService::answer_local(
                    &entries,
                    "dujiao",
                    q,
                    0,
                    DEFAULT_CONFIDENCE_THRESHOLD
                ),
                LocalAnswer::Answered { .. }
            )
        };
        // 短词是关键词的一部分（「门票」⊂「江郎山门票」「免门票」）→ 命中。
        assert!(answers("门票"), "短词「门票」应命中门票相关条目");
        // 本来就是整词关键词 → 仍然稳稳命中（优先级比短词规则高）。
        assert!(answers("免费"), "关键词整词「免费」应命中");
        // 2–4 字但没有实义的虚词 → 不算短词命中，落到其它规则也不该答。
        assert!(!answers("多少钱"), "虚词「多少钱」不该靠短词规则命中");
        assert!(!answers("什么"), "虚词「什么」不该命中");
        // 1 个字不算短词问法（信息量太少），也不该靠其它规则命中。
        assert!(!answers("票"), "单字「票」不该命中");
        // 5 个字以上、又只含「门票」这一段 → 不走短词规则（大段重合的
        // 弱信号路径另算，「门票多少钱呢」本来就该命中）。
        assert!(!answers("门票到底呢"), "超过 4 字的不算短词问法");
    }

    #[test]
    fn raising_threshold_turns_hits_into_misses() {
        let entries = kb();
        // 强命中：「江郎山门票」这条长关键词（5 字 = 64 分）。
        let strong = |t: i64| {
            matches!(
                QuestionAnsweringService::answer_local(
                    &entries,
                    "dujiao",
                    "江郎山门票多少钱",
                    0,
                    t
                ),
                LocalAnswer::Answered { .. }
            )
        };
        // 弱命中：「胡柚」2 字关键词 = 40 分；「免费游」3 字关键词 = 48 分。
        let weak_huyou = |t: i64| {
            matches!(
                QuestionAnsweringService::answer_local(&entries, "dujiao", "胡柚怎么保存", 0, t),
                LocalAnswer::Answered { .. }
            )
        };
        let weak_free = |t: i64| {
            matches!(
                QuestionAnsweringService::answer_local(&entries, "dujiao", "现在还有免费游吗", 0, t),
                LocalAnswer::Answered { .. }
            )
        };
        assert!(
            strong(0) && strong(DEFAULT_CONFIDENCE_THRESHOLD),
            "强命中默认应作答"
        );
        assert!(
            weak_huyou(DEFAULT_CONFIDENCE_THRESHOLD) && weak_free(DEFAULT_CONFIDENCE_THRESHOLD),
            "弱命中默认应作答"
        );
        // 阈值 45：64 分仍在，48 分（免费游）也还在，40 分（胡柚）不再作答。
        assert!(strong(45), "64 分的命中仍应作答");
        assert!(weak_free(45), "48 分的命中在阈值 45 下仍应作答");
        assert!(!weak_huyou(45), "阈值 45 后 40 分的命中应判为答不上");
        // 阈值 50：48 分也出局 —— 这就是「调高更保守」。
        assert!(!weak_free(50), "阈值 50 后 48 分的命中应判为答不上");
        // 超出合法区间的配置被夹到 100：与显式 100 行为一致。
        assert_eq!(weak_huyou(999), weak_huyou(100), "阈值越界应被夹到 100");
    }

    #[test]
    fn answer_text_comes_only_from_the_top_hit() {
        let entries = kb();
        match QuestionAnsweringService::answer_local(&entries, "dujiao", "江郎山门票多少钱", 0, 30) {
            LocalAnswer::Answered { top, .. } => {
                assert_eq!(top[0].q, "江郎山门票多少钱？");
                // 不拼接：最高分条目的答案就是事实来源。
                assert!(top[0].a.contains("门票"));
            }
            _ => panic!("应命中江郎山门票"),
        }
    }

    #[test]
    fn old_ai_settings_without_threshold_gets_default() {
        // v0.3.0 之前落盘的配置没有 answer_confidence_threshold 字段，
        // 反序列化必须补默认值而不是报错 / 变成 0（否则等于关掉阈值，什么都答）。
        let old = r#"{"base_url":"https://api.openai.com/v1","api_key":"sk-x","model":"m","ai_enabled":false}"#;
        let settings: AiSettings = serde_json::from_str(old).expect("旧配置应能反序列化");
        assert_eq!(settings.answer_confidence_threshold, DEFAULT_CONFIDENCE_THRESHOLD);
        assert!(!settings.ai_enabled);
        // 有没有阈值字段都不影响其它字段。
        let full = r#"{"base_url":"u","api_key":"k","model":"m","ai_enabled":true,"answer_confidence_threshold":60}"#;
        let s2: AiSettings = serde_json::from_str(full).unwrap();
        assert_eq!(s2.answer_confidence_threshold, 60);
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
    /// 回答来源（三选一，互斥）：
    /// * `kb`：本地知识高置信度命中（AI 若启用只做润色，事实来自知识库）；
    /// * `ai`：本地未命中，由 AI 增强作答；
    /// * `fallback`：本地未命中且 AI 关着 / 失败，回固定兜底话术（绝不编造）。
    /// 另有旁路值 `quota`（额度用尽）与 `local`（离线模式本地直答）。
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
