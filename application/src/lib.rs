//! 《三小妖上岗》应用层（crate: sanguai-application）。
//!
//! DDD 分层：本层只做用例编排——游客提问、商家提问、讲故事、生成打卡线、
//! 雇小妖注册、商家维护问答、周报、今日统计。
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

// 跨上下文 DTO 契约（ChatRequest / ChatResponse / RegisterShopRequest /
// WeeklyItem / StatsToday）定义在领域层 crate（共享内核的契约类型），
// 本层只做转出，保持 `sanguai_application::ChatRequest` 等路径可用。
// 这样应用层对外部的依赖只剩领域层一个动态库，不引任何 rlib 依赖——
// 否则链式 dylib 会因 std/serde 重复出现被 rustc 拒绝（only shows up once）。
pub use sanguai_domain::{ChatRequest, ChatResponse, RegisterShopRequest, StatsToday, WeeklyItem};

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

// ================= 用例门面 =================

/// 三端共用的应用服务门面。后端进程里由基础设施仓储实现驱动；
/// 游客端离线模式则换上内嵌知识仓储 + 不可用网关，行为一致。
pub struct SanGuaiServices {
    kb: Arc<dyn KnowledgeRepository>,
    shops: Arc<dyn ShopRepository>,
    consult: Arc<dyn ConsultationRepository>,
    config: Arc<dyn ConfigRepository>,
    ai: Arc<dyn AiGateway>,
    counters: Mutex<HashMap<String, usize>>,
}

impl SanGuaiServices {
    pub fn new(
        kb: Arc<dyn KnowledgeRepository>,
        shops: Arc<dyn ShopRepository>,
        consult: Arc<dyn ConsultationRepository>,
        config: Arc<dyn ConfigRepository>,
        ai: Arc<dyn AiGateway>,
    ) -> Self {
        Self {
            kb,
            shops,
            consult,
            config,
            ai,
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
        Ok(self.ask(
            &shop.qa,
            &shop.monster.clone(),
            "shop",
            Some(shop_id),
            message,
        ))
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

    /// 用例：生成周报（样例热度数据）
    pub fn weekly_report(&self) -> Vec<WeeklyItem> {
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
        })
        .collect()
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

    // ---------- 内部：统一问答编排 ----------

    fn ask(
        &self,
        entries: &[QaEntry],
        monster_id: &str,
        context: &str,
        shop_id: Option<&str>,
        message: &str,
    ) -> ChatResponse {
        let scope = format!("{}:{}:{}", context, shop_id.unwrap_or(""), monster_id);
        let counter = self.next_counter(&scope);
        let monster = monster_by_id(monster_id);
        let (answer, source, suggestions) =
            match QuestionAnsweringService::answer_local(entries, monster_id, message, counter) {
                LocalAnswer::NoMatch {
                    fallback_text,
                    suggestions,
                } => (fallback_text, "local".to_string(), suggestions),
                LocalAnswer::Answered { text, top } => {
                    let settings = self.config.ai_settings();
                    let use_ai = settings.ai_enabled && !settings.api_key.trim().is_empty();
                    if use_ai {
                        let ctx = top
                            .iter()
                            .map(|e| format!("问：{}\n答：{}", e.q, e.a))
                            .collect::<Vec<_>>()
                            .join("\n");
                        let prompt = format!(
                            "已知知识（只能依据这些回答）：\n{ctx}\n\n用户问题：{message}\n请依据已知知识回答，不要编造。"
                        );
                        match self.ai.complete(monster.system, &prompt) {
                            Ok(ai_text) => (ai_text, "ai".to_string(), Vec::new()),
                            Err(_) => (text, "local".to_string(), Vec::new()),
                        }
                    } else {
                        (text, "local".to_string(), Vec::new())
                    }
                }
            };
        self.consult.record(ConsultationRecord {
            ts: String::new(), // 时间戳由仓储实现打（领域/应用层不依赖时钟来源）
            context: context.to_string(),
            shop_id: shop_id.map(|s| s.to_string()),
            monster: monster_id.to_string(),
            user: message.to_string(),
            answer: answer.clone(),
            source: source.clone(),
        });
        ChatResponse {
            answer,
            source,
            suggestions,
        }
    }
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
