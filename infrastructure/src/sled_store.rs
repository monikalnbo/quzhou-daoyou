//! sled 仓储实现（平台上下文）：一个 SledPlatformStore 同时实现
//! 知识库 / 店铺 / 咨询 / 配置四个领域仓储 trait，数据全在后台一处。

use crate::{db_get_json, db_put_json, load_seed, DEFAULT_TOKEN};
use sanguai_domain::*;
use std::sync::Arc;

pub struct SledPlatformStore {
    db: sled::Db,
}

impl SledPlatformStore {
    pub fn open(path: std::path::PathBuf) -> Arc<Self> {
        let db = sled::open(path).expect("后台数据库打开失败");
        let store = Arc::new(Self { db });
        store.seed_if_empty();
        store
    }

    pub fn seed_if_empty(&self) {
        if self.db.contains_key("seeded").unwrap_or(false) {
            return;
        }
        let seed = load_seed();
        db_put_json(&self.db, "kb_visitor", &seed.visitor);
        db_put_json(&self.db, "kb_stories", &seed.stories);
        db_put_json(&self.db, "shops", &seed.shops);
        db_put_json(&self.db, "settings", &AiSettings::default());
        db_put_json(&self.db, "app_token", &DEFAULT_TOKEN.to_string());
        db_put_json(&self.db, "advertise_addr", &String::new());
        let _ = self.db.insert("seeded", "1");
    }

    fn today() -> String {
        chrono::Local::now().format("%Y-%m-%d").to_string()
    }

    fn bump(&self, key: &str) {
        let cur: u64 = db_get_json(&self.db, key).unwrap_or(0);
        db_put_json(&self.db, key, &(cur + 1));
    }

    fn count(&self, key: &str) -> u64 {
        db_get_json(&self.db, key).unwrap_or(0)
    }
}

impl KnowledgeRepository for SledPlatformStore {
    fn visitor_entries(&self) -> Vec<QaEntry> {
        db_get_json(&self.db, "kb_visitor").unwrap_or_default()
    }

    fn stories(&self) -> Vec<Story> {
        db_get_json(&self.db, "kb_stories").unwrap_or_default()
    }
}

impl ShopRepository for SledPlatformStore {
    fn list_shops(&self) -> Vec<Shop> {
        db_get_json(&self.db, "shops").unwrap_or_default()
    }

    fn get_shop(&self, id: &str) -> Option<Shop> {
        self.list_shops().into_iter().find(|s| s.id == id)
    }

    fn save_shop(&self, shop: Shop) {
        let mut shops = self.list_shops();
        if let Some(existing) = shops.iter_mut().find(|s| s.id == shop.id) {
            *existing = shop;
        } else {
            shops.push(shop);
        }
        db_put_json(&self.db, "shops", &shops);
    }
}

impl ConsultationRepository for SledPlatformStore {
    fn record(&self, mut rec: ConsultationRecord) {
        let day = Self::today();
        if rec.ts.is_empty() {
            rec.ts = chrono::Local::now().format("%H:%M:%S").to_string();
        }
        self.bump(&format!("count:total:{day}"));
        self.bump(&format!("count:monster:{}:{day}", rec.monster));
        if let Some(id) = &rec.shop_id {
            self.bump(&format!("count:shop:{id}:{day}"));
            self.bump(&format!("count:shopmonster:{id}:{}:{day}", rec.monster));
        }
        let key = format!("chatlog:{day}");
        let mut logs: Vec<ConsultationRecord> = db_get_json(&self.db, &key).unwrap_or_default();
        logs.push(rec);
        if logs.len() > 200 {
            let skip = logs.len() - 200;
            logs.drain(0..skip);
        }
        db_put_json(&self.db, &key, &logs);
    }

    fn today_stats(&self, shop_id: Option<&str>) -> DailyStats {
        let day = Self::today();
        let by_monster = monsters()
            .iter()
            .map(|m| {
                let key = match shop_id {
                    Some(id) => format!("count:shopmonster:{id}:{}:{day}", m.id),
                    None => format!("count:monster:{}:{day}", m.id),
                };
                MonsterCount {
                    monster: m.id.to_string(),
                    count: self.count(&key),
                }
            })
            .collect();
        DailyStats {
            total: self.count(&format!("count:total:{day}")),
            by_monster,
        }
    }

    fn today_shop_total(&self, shop_id: &str) -> u64 {
        self.count(&format!("count:shop:{shop_id}:{}", Self::today()))
    }

    fn today_logs(&self) -> Vec<ConsultationRecord> {
        db_get_json(&self.db, &format!("chatlog:{}", Self::today())).unwrap_or_default()
    }
}

impl ConfigRepository for SledPlatformStore {
    fn ai_settings(&self) -> AiSettings {
        db_get_json(&self.db, "settings").unwrap_or_default()
    }

    fn save_ai_settings(&self, settings: &AiSettings) {
        db_put_json(&self.db, "settings", settings);
    }

    fn app_token(&self) -> String {
        db_get_json(&self.db, "app_token").unwrap_or_else(|| DEFAULT_TOKEN.to_string())
    }

    fn save_app_token(&self, token: &str) {
        db_put_json(&self.db, "app_token", &token.to_string());
    }

    fn advertise_addr(&self) -> String {
        db_get_json(&self.db, "advertise_addr").unwrap_or_default()
    }

    fn save_advertise_addr(&self, addr: &str) {
        db_put_json(&self.db, "advertise_addr", &addr.to_string());
    }
}
