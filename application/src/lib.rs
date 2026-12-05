//! 《三小妖上岗》应用层（crate: sanguai-application）。
//!
//! DDD 分层：本层只做用例编排——游客提问、商家提问、讲故事、生成打卡线、
//! 雇小妖注册、商家维护问答、周报、今日统计、会话与设备登记。
//! 只调用领域层与仓储 trait，不碰 sled / HTTP / 框架细节。
//!
//! 三个限界上下文：
//! - 导览上下文（游客端）：VisitorGuide 用例
//! - 商家上下文（商家端）：MerchantDesk 用例
//! - 平台上下文（后台）：PlatformOps 用例（知识库、AI 网关、数据汇总）
//! 上下文之间只通过本层的 DTO 契约通信。

use sanguai_domain::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// 跨上下文 DTO 契约定义在领域层 crate（共享内核的契约类型），
// 本层只做转出，保持 `sanguai_application::ChatRequest` 等路径可用。
// 这样应用层对外部的依赖只剩领域层一个动态库，不引任何 rlib 依赖——
// 否则链式 dylib 会因 std/serde 重复出现被 rustc 拒绝（only shows up once）。
pub use sanguai_domain::{
    ChatRequest, ChatResponse, RegisterShopRequest, StatsToday, WeeklyAggregate, WeeklyItem,
};

// ================= 出站端口 =================

/// AI 网关端口：应用层定义接口，基础设施层用 OpenAI 兼容协议实现。
pub trait AiGateway: Send + Sync {
    fn complete(&self, system: &str, user: &str) -> Result<String, String>;
}

/// 永远失败的网关（离线模式占位：本地回答不依赖它）。
pub struct UnavailableAiGateway;

impl AiGateway for UnavailableAiGateway {
    fn complete(&self, _system: &str, _user: &str) -> Result<String, String> {
        Err("AI 网关不可用".to_string())
    }
}

/// 当前时刻（Unix 毫秒）。时钟只在应用层读取，仓储与领域聚合只收时间参数。
fn now_ms() -> i64 {
    sanguai_domain::now_ms()
}

// ================= 用例门面 =================

/// 三端共用的应用服务门面。后端进程里由基础设施仓储实现驱动；
/// 游客端离线模式则换上内嵌知识仓储 + 不可用网关，行为一致。
pub struct SanGuaiServices {
    kb: Arc<dyn KnowledgeRepository>,
    shops: Arc<dyn ShopRepository>,
    consult: Arc<dyn ConsultationRepository>,
    config: Arc<dyn ConfigRepository>,
    ai: Arc<dyn AiGateway>,
    sessions: Arc<dyn SessionRepository>,
    devices: Arc<dyn DeviceRepository>,
    identities: Arc<dyn ShopIdentityRepository>,
    meta: Arc<dyn PlatformMetaRepository>,
    counters: Mutex<HashMap<String, usize>>,
}

impl SanGuaiServices {
    /// 组装门面。前五个参数是阶段 1 的既有仓储；后四个是阶段 2 新增的
    /// 会话 / 设备 / 店铺标识 / 迁移元信息仓储（离线实现可共用同一个 OfflineStore）。
    #[allow(clippy::too_many_arguments)]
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
    ) -> Self {
        Self {
            kb,
            shops,
            consult,
            config,
            ai,
            sessions,
            devices,
            identities,
            meta,
            counters: Mutex::new(HashMap::new()),
        }
    }

    pub fn config(&self) -> &Arc<dyn ConfigRepository> {
        &self.config
    }

    fn next_counter(&self, scope: &str) -> usize {
        let mut map = self.counters.lock().unwrap();
        let e = map.entry(scope.to_string()).or_insert(0);
        let v = *e;
        *e += 1;
        v
    }

    // ---------- 导览上下文 ----------

    /// 用例：游客提问（本地匹配 → AI 增强 → 失败回退本地；全程记录咨询）
    pub fn ask_visitor(&self, monster_id: &str, message: &str) -> ChatResponse {
        let entries = self.kb.visitor_entries();
        self.ask(&entries, monster_id, "visitor", None, message)
    }

    /// 用例：游客提问（带会话）：先开始/恢复会话，再回答并记录。
    /// 会话与设备在同一仓储事务边界内登记；失败返回数据层错误码。
    ///
    /// 店铺归属：请求带的 `shop_id`（游客端配置 / 自动发现时选定的店铺）原样落到
    /// 会话与咨询记录，这样游客在该店提问会计入该店的周报；只有确实没带店铺
    /// （或只给了空白串）时才记 null（纯导览）。店铺归属不是必填项。
    pub fn ask_visitor_session(
        &self,
        start: &SessionStart,
        message: &str,
    ) -> Result<ChatResponse, StoreError> {
        let entries = self.kb.visitor_entries();
        let shop_id = start.shop_id.clone().filter(|s| !s.trim().is_empty());
        self.ask_session(&entries, start, shop_id.as_deref(), message)
    }

    /// 用例：讲故事（按小妖轮换故事卡）
    pub fn tell_story(&self, monster_id: &str, rotate: usize) -> Option<Story> {
        let mine: Vec<Story> = self
            .kb
            .stories()
            .into_iter()
            .filter(|s| s.monster == monster_id)
            .collect();
        if mine.is_empty() {
            return None;
        }
        Some(mine[rotate % mine.len()].clone())
    }

    /// 用例：生成三小妖打卡线
    pub fn route_card(&self) -> String {
        "三小妖打卡线（全程步行，约1.5–2小时）\n\
         1. 钟楼底街 · 独角小妖：看省级文保钟楼，听魁星朱笔的故事\n\
         2. 县学街 · 白布小妖：县学塘边，找观音腰带落下的地方\n\
         3. 蛟池塘街 · 鸭小妖：当年夜里听鸭叫的地方，如今只叫人吃宵夜\n\
         4. 水亭门收尾：城墙夜景，再吃一顿三头一掌\n\
         三处地名都在老城，跟着走就行。"
            .to_string()
    }

    // ---------- 商家上下文 ----------

    /// 用例：顾客在本店提问
    pub fn ask_shop(&self, shop_id: &str, message: &str) -> Result<ChatResponse, String> {
        let shop = self
            .shops
            .get_shop(shop_id)
            .ok_or_else(|| format!("店铺不存在：{shop_id}"))?;
        Ok(self.ask(&shop.qa, &shop.monster.clone(), "shop", Some(shop_id), message))
    }

    /// 用例：顾客在本店提问（带会话）。小妖与店铺以服务端聚合为准，
    /// 客户端传的 monster 只作为无店铺时的兜底。
    pub fn ask_shop_session(
        &self,
        start: &SessionStart,
        message: &str,
    ) -> Result<ChatResponse, StoreError> {
        let shop_id = start
            .shop_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| StoreError::invalid("shop 上下文需要 shop_id"))?;
        let shop = self
            .shops
            .get_shop(&shop_id)
            .ok_or_else(|| StoreError::not_found(format!("店铺不存在：{shop_id}")))?;
        self.ask_session(&shop.qa, start, Some(&shop_id), message)
    }

    /// 用例：雇小妖注册（生成店铺聚合，老板的问题转占位问答）
    pub fn register_shop(&self, req: &RegisterShopRequest, new_id: String) -> Result<Shop, String> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err("店铺名不能为空".to_string());
        }
        let shop = Shop {
            id: new_id,
            name,
            monster: req.monster.clone(),
            typ: req.typ.clone(),
            phone: if req.phone.trim().is_empty() {
                None
            } else {
                Some(req.phone.trim().to_string())
            },
            qa: placeholder_qa(&req.questions, &req.phone),
        };
        self.shops.save_shop(shop.clone());
        // 阶段 2：同步店铺标识，自动发现才能列出这家新店
        let _ = self.identities.upsert(ShopIdentity {
            shop_id: shop.id.clone(),
            name: shop.name.clone(),
            monster: shop.monster.clone(),
            typ: shop.typ.clone(),
            updated_at_ms: now_ms(),
        });
        Ok(shop)
    }

    /// 用例：商家维护本店问答（增 / 改 / 删，都以本店聚合为界）
    pub fn add_qa(&self, shop_id: &str, qa: QaEntry) -> Result<Shop, String> {
        let mut shop = self.must_shop(shop_id)?;
        shop.qa.push(qa);
        self.shops.save_shop(shop.clone());
        Ok(shop)
    }

    pub fn update_qa(&self, shop_id: &str, idx: usize, qa: QaEntry) -> Result<Shop, String> {
        let mut shop = self.must_shop(shop_id)?;
        if idx >= shop.qa.len() {
            return Err("问答下标越界".to_string());
        }
        shop.qa[idx] = qa;
        self.shops.save_shop(shop.clone());
        Ok(shop)
    }

    pub fn delete_qa(&self, shop_id: &str, idx: usize) -> Result<Shop, String> {
        let mut shop = self.must_shop(shop_id)?;
        if idx >= shop.qa.len() {
            return Err("问答下标越界".to_string());
        }
        shop.qa.remove(idx);
        self.shops.save_shop(shop.clone());
        Ok(shop)
    }

    /// 用例：商家换本店值班小妖（哪只上岗，哪只的人设就负责自动回复）。
    ///
    /// 走既有 `ShopRepository::save_shop` 聚合保存，并同步店铺标识，
    /// 让游客端的自动发现列表与后台店铺列表同时看到新小妖。
    pub fn switch_monster(&self, shop_id: &str, monster: &str) -> Result<Shop, String> {
        if !monsters().iter().any(|m| m.id == monster) {
            return Err(format!("不认识的小妖：{monster}"));
        }
        let mut shop = self.must_shop(shop_id)?;
        if shop.monster == monster {
            return Ok(shop);
        }
        shop.monster = monster.to_string();
        self.shops.save_shop(shop.clone());
        let _ = self.identities.upsert(ShopIdentity {
            shop_id: shop.id.clone(),
            name: shop.name.clone(),
            monster: shop.monster.clone(),
            typ: shop.typ.clone(),
            updated_at_ms: now_ms(),
        });
        Ok(shop)
    }

    fn must_shop(&self, shop_id: &str) -> Result<Shop, String> {
        self.shops
            .get_shop(shop_id)
            .ok_or_else(|| format!("店铺不存在：{shop_id}"))
    }

    // ---------- 平台上下文 ----------

    /// 用例：店铺公开列表（只给摘要，不给别家问答）
    pub fn list_public_shops(&self) -> Vec<ShopSummary> {
        self.shops.list_shops().iter().map(ShopSummary::from).collect()
    }

    /// 用例：读一家店的完整聚合（商家端维护自己问答用）
    pub fn get_shop(&self, shop_id: &str) -> Result<Shop, String> {
        self.must_shop(shop_id)
    }

    /// 用例：店铺标识列表（自动发现 / 后台运维用）
    pub fn shop_identities(&self) -> Vec<ShopIdentity> {
        self.identities.list()
    }

    /// 用例：生成周报（真实数据优先）。
    ///
    /// 取最近 7 天（含今天）全部咨询，按提问主题聚合；窗口内没有任何咨询时
    /// 回退到样例数据（`asked = 0`），保证首次部署时界面不空白。
    pub fn weekly_report(&self) -> Vec<WeeklyItem> {
        let q = AggregateQuery::last_days(7, now_ms());
        let agg = self.consult.weekly_aggregate(&q);
        if agg.total == 0 {
            return sample_weekly_items();
        }
        Self::weekly_items_from(&agg)
    }

    /// 用例：按查询条件生成周报条目（店铺 / 时间窗 / 小妖）。
    /// 带过滤条件时不做样例回退，空就是空，避免把样例数据误当成某店的真实数据。
    pub fn weekly_items(&self, q: &AggregateQuery) -> Vec<WeeklyItem> {
        let agg = self.consult.weekly_aggregate(q);
        if agg.total == 0 && q.shop_id.is_none() && q.monster.is_none() {
            return sample_weekly_items();
        }
        Self::weekly_items_from(&agg)
    }

    fn weekly_items_from(agg: &WeeklyAggregate) -> Vec<WeeklyItem> {
        agg.topics
            .iter()
            .filter(|t| t.asked > 0)
            .map(|t| WeeklyItem {
                q: t.label.clone(),
                heat: t.heat,
                asked: t.asked,
                topic: Some(t.topic.clone()),
            })
            .collect()
    }

    /// 用例：存储迁移状态（后台运维视图）。
    pub fn schema_info(&self) -> Result<SchemaInfo, StoreError> {
        self.meta.schema_info()
    }

    /// 用例：本后台实例稳定 id（自动发现响应里带出）。
    pub fn server_id(&self) -> String {
        self.meta.server_id()
    }

    /// 用例：周报完整聚合（按店铺 / 时间窗 / 主题 / 趋势）
    pub fn weekly_aggregate(&self, q: &AggregateQuery) -> WeeklyAggregate {
        self.consult.weekly_aggregate(q)
    }

    /// 用例：咨询检索（新键空间；旧 chatlog 兼容并入）
    pub fn query_consultations(&self, q: &ConsultationQuery) -> Vec<ConsultationRecord> {
        self.consult.query(q)
    }

    /// 用例：今日统计（可按店过滤）
    pub fn today_stats(&self, shop_id: Option<&str>) -> StatsToday {
        let daily = self.consult.today_stats(shop_id);
        StatsToday {
            total: daily.total,
            by_monster: daily.by_monster,
            shop_total: shop_id.map(|id| self.consult.today_shop_total(id)),
        }
    }

    /// 用例：今日咨询记录（后台汇总）
    pub fn today_logs(&self) -> Vec<ConsultationRecord> {
        self.consult.today_logs()
    }

    // ---------- 会话与设备 ----------

    /// 用例：开始/恢复会话（不提问，仅登记设备与会话）。
    pub fn start_session(&self, start: &SessionStart) -> Result<ChatSession, StoreError> {
        let reg = self.register_device_for(start)?;
        let mut start = start.clone();
        start.device_id = reg.device_id;
        self.sessions.start_or_resume(&start)
    }

    pub fn get_session(&self, id: &str) -> Option<ChatSession> {
        self.sessions.get(id)
    }

    pub fn list_sessions(&self, q: &SessionQuery) -> Result<Vec<ChatSession>, StoreError> {
        self.sessions.list(q)
    }

    pub fn close_session(&self, id: &str) -> Result<ChatSession, StoreError> {
        self.sessions.close(id)
    }

    pub fn register_device(&self, reg: &DeviceRegistration) -> Result<DeviceProfile, StoreError> {
        self.devices.upsert(reg)
    }

    pub fn list_devices(&self) -> Vec<DeviceProfile> {
        self.devices.list()
    }

    fn register_device_for(&self, start: &SessionStart) -> Result<DeviceProfile, StoreError> {
        self.devices.upsert(&DeviceRegistration {
            device_id: start.device_id.trim().to_string(),
            name: start.device_name.trim().to_string(),
            channel: start.channel.clone(),
            shop_id: start.shop_id.clone(),
        })
    }

    // ---------- 内部：统一问答编排 ----------

    fn ask(
        &self,
        entries: &[QaEntry],
        monster_id: &str,
        context: &str,
        shop_id: Option<&str>,
        message: &str,
    ) -> ChatResponse {
        self.ask_inner(entries, monster_id, context, shop_id, message, None, None)
    }

    fn ask_session(
        &self,
        entries: &[QaEntry],
        start: &SessionStart,
        shop_id: Option<&str>,
        message: &str,
    ) -> Result<ChatResponse, StoreError> {
        let device = self.register_device_for(start)?;
        let mut start = start.clone();
        start.device_id = device.device_id.clone();
        let session = self.sessions.start_or_resume(&start)?;
        Ok(self.ask_inner(
            entries,
            &session.monster,
            &start.channel,
            shop_id,
            message,
            Some(&device.device_id),
            Some(&session.id),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn ask_inner(
        &self,
        entries: &[QaEntry],
        monster_id: &str,
        context: &str,
        shop_id: Option<&str>,
        message: &str,
        device_id: Option<&str>,
        session_id: Option<&str>,
    ) -> ChatResponse {
        let scope = format!("{}:{}:{}", context, shop_id.unwrap_or(""), monster_id);
        let counter = self.next_counter(&scope);
        let monster = monster_by_id(monster_id);
        let settings = self.config.ai_settings();
        let use_ai = settings.ai_enabled && !settings.api_key.trim().is_empty();
        let threshold = clamp_confidence_threshold(settings.answer_confidence_threshold);
        // 三级问答链（互斥，命中即止）：
        //   1. 知识库最高分 ≥ 阈值 → 只答那一条事实（source=kb）；
        //      AI 开着也只许润色，失败就用原文，事实绝不改。
        //   2. 未达阈值、AI 开着 → 让 AI 直接答（source=ai），
        //      提示词里**不带任何知识库条目**，避免张冠李戴。
        //   3. 未达阈值、AI 关着或失败 → 固定兜底话术（source=fallback），
        //      不拼凑相近知识、不编造。
        let (answer, source, suggestions) = match QuestionAnsweringService::answer_local(
            entries, monster_id, message, counter, threshold,
        ) {
            LocalAnswer::Answered { text, .. } => {
                if use_ai {
                    let prompt = format!(
                        "用户问题：{message}\n\n请把下面这段回答润色得更口语、更自然，只改语气，不能增加、减少或改动任何事实：\n{text}"
                    );
                    match self.ai.complete(monster.system, &prompt) {
                        Ok(ai_text) if !ai_text.trim().is_empty() => {
                            (ai_text, AnswerPolicy::SOURCE_KB.to_string(), Vec::new())
                        }
                        _ => (text, AnswerPolicy::SOURCE_KB.to_string(), Vec::new()),
                    }
                } else {
                    (text, AnswerPolicy::SOURCE_KB.to_string(), Vec::new())
                }
            }
            LocalAnswer::NoMatch { suggestions, .. } => {
                if use_ai {
                    match self.ai.complete(monster.system, message) {
                        Ok(ai_text) if !ai_text.trim().is_empty() => {
                            (ai_text, AnswerPolicy::SOURCE_AI.to_string(), Vec::new())
                        }
                        _ => (
                            AnswerPolicy::FALLBACK_TEXT.to_string(),
                            AnswerPolicy::SOURCE_FALLBACK.to_string(),
                            Vec::new(),
                        ),
                    }
                } else {
                    (
                        AnswerPolicy::FALLBACK_TEXT.to_string(),
                        AnswerPolicy::SOURCE_FALLBACK.to_string(),
                        suggestions,
                    )
                }
            }
        };
        let topic = TopicService::classify(message);
        self.consult.record(ConsultationRecord {
            ts: String::new(), // 时间戳由仓储实现打（领域/应用层不依赖时钟来源）
            context: context.to_string(),
            shop_id: shop_id.map(|s| s.to_string()),
            monster: monster_id.to_string(),
            user: message.to_string(),
            answer: answer.clone(),
            source: source.clone(),
            id: None, // 仓储生成
            session_id: session_id.map(str::to_string),
            device_id: device_id.map(str::to_string),
            channel: Some(context.to_string()),
            at_ms: Some(now_ms()),
            topic: Some(topic.to_string()),
            day: None, // 仓储按 at_ms 补
        });
        let resp = ChatResponse {
            answer,
            source,
            suggestions,
            session_id: session_id.map(str::to_string),
            topic: Some(topic.to_string()),
        };
        resp
    }
}

/// 周报样例数据（窗口内没有真实咨询时的占位，明确标注 asked = 0）。
fn sample_weekly_items() -> Vec<WeeklyItem> {
    [
        ("胡柚怎么保存", 0.96),
        ("民宿能不能带宠物", 0.92),
        ("江郎山门票多少钱", 0.89),
        ("鸭头哪家好吃", 0.85),
        ("三小妖打卡线怎么走", 0.82),
        ("胡柚怎么挑", 0.76),
        ("能不能开发票", 0.71),
        ("雨天玩什么", 0.66),
        ("加床多少钱", 0.58),
        ("免费游活动还有吗", 0.52),
    ]
    .iter()
    .map(|(q, heat)| WeeklyItem {
        q: q.to_string(),
        heat: *heat,
        asked: 0,
        topic: None,
    })
    .collect()
}

/// 雇小妖注册时：把老板的问题转成占位问答（答案待商家补充，先给转人工话术）
pub fn placeholder_qa(questions: &[String], phone: &str) -> Vec<QaEntry> {
    let phone_txt = if phone.trim().is_empty() {
        "（店家未留电话）".to_string()
    } else {
        phone.trim().to_string()
    };
    let mut qa = Vec::new();
    for q in questions {
        let q = q.trim().to_string();
        if q.is_empty() {
            continue;
        }
        let mut keys = vec![q.clone()];
        for seg in q.split(['，', '、', '？', '?', ' ', '。', ',']) {
            let seg = seg.trim().to_string();
            if seg.chars().count() >= 2 && !keys.contains(&seg) {
                keys.push(seg);
            }
        }
        qa.push(QaEntry {
            k: keys,
            q: q.clone(),
            a: format!(
                "这个问题老板还没来得及补充详细答案，我先记下了。（待商家补充）您可以直接拨打店家电话 {phone_txt} 咨询，或留下联系方式，老板看到后第一时间回复您。"
            ),
        });
    }
    qa
}
