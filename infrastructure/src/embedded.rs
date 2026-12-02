//! 内嵌知识仓储（游客端离线模式）：种子知识全在二进制里，
//! 同一个 OfflineStore 实现四个仓储 trait，咨询不落盘、配置用默认值。
//! 这样游客端离线时跑的是与后台完全相同的应用层用例，只是换了仓储实现。

use crate::load_seed;
use sanguai_domain::*;
use std::sync::{Arc, RwLock};

pub struct OfflineStore {
    visitor: Vec<QaEntry>,
    stories: Vec<Story>,
    shops: Vec<Shop>,
    settings: RwLock<AiSettings>,
    token: RwLock<String>,
}

impl OfflineStore {
    pub fn new() -> Arc<Self> {
        let seed = load_seed();
        Arc::new(Self {
            visitor: seed.visitor,
            stories: seed.stories,
            shops: seed.shops,
            settings: RwLock::new(AiSettings::default()),
            token: RwLock::new(crate::DEFAULT_TOKEN.to_string()),
        })
    }
}

impl KnowledgeRepository for OfflineStore {
    fn visitor_entries(&self) -> Vec<QaEntry> {
        self.visitor.clone()
    }

    fn stories(&self) -> Vec<Story> {
        self.stories.clone()
    }
}

impl ShopRepository for OfflineStore {
    fn list_shops(&self) -> Vec<Shop> {
        self.shops.clone()
    }

    fn get_shop(&self, id: &str) -> Option<Shop> {
        self.shops.iter().find(|s| s.id == id).cloned()
    }

    fn save_shop(&self, _shop: Shop) {
        // 离线模式只读，不落盘
    }
}

impl ConsultationRepository for OfflineStore {
    fn record(&self, _rec: ConsultationRecord) {
        // 离线咨询不汇总到后台
    }

    fn today_stats(&self, _shop_id: Option<&str>) -> DailyStats {
        DailyStats::default()
    }

    fn today_shop_total(&self, _shop_id: &str) -> u64 {
        0
    }

    fn today_logs(&self) -> Vec<ConsultationRecord> {
        Vec::new()
    }
}

impl ConfigRepository for OfflineStore {
    fn ai_settings(&self) -> AiSettings {
        self.settings.read().unwrap().clone()
    }

    fn save_ai_settings(&self, settings: &AiSettings) {
        *self.settings.write().unwrap() = settings.clone();
    }

    fn app_token(&self) -> String {
        self.token.read().unwrap().clone()
    }

    fn save_app_token(&self, token: &str) {
        *self.token.write().unwrap() = token.to_string();
    }

    fn advertise_addr(&self) -> String {
        String::new()
    }

    fn save_advertise_addr(&self, _addr: &str) {}
}
