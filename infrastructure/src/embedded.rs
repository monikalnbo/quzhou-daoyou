//! 内嵌知识仓储（游客端离线模式）：种子知识全在二进制里，
//! 同一个 OfflineStore 实现各仓储 trait，咨询不落盘、配置用默认值。
//! 这样游客端离线时跑的是与后台完全相同的应用层用例，只是换了仓储实现。
//!
//! 阶段 2 起会话 / 设备也只存在内存里（离线单机场景重启即清空），
//! 但接口行为与 sled 实现保持一致，保证应用层用例无需分支。

use crate::load_seed;
use chrono::TimeZone;
use sanguai_domain::*;
use std::sync::{Arc, Mutex, RwLock};

pub struct OfflineStore {
    visitor: Vec<QaEntry>,
    stories: Vec<Story>,
    shops: Vec<Shop>,
    settings: RwLock<AiSettings>,
    token: RwLock<String>,
    sessions: Mutex<Vec<ChatSession>>,
    devices: Mutex<Vec<DeviceProfile>>,
    identities: Mutex<Vec<ShopIdentity>>,
}

impl OfflineStore {
    pub fn new() -> Arc<Self> {
        let seed = load_seed();
        let identities = seed
            .shops
            .iter()
            .map(|s| ShopIdentity {
                shop_id: s.id.clone(),
                name: s.name.clone(),
                monster: s.monster.clone(),
                typ: s.typ.clone(),
                updated_at_ms: 0,
            })
            .collect();
        Arc::new(Self {
            visitor: seed.visitor,
            stories: seed.stories,
            shops: seed.shops,
            settings: RwLock::new(AiSettings::default()),
            token: RwLock::new(crate::DEFAULT_TOKEN.to_string()),
            sessions: Mutex::new(Vec::new()),
            devices: Mutex::new(Vec::new()),
            identities: Mutex::new(identities),
        })
    }

    fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    fn day_of(at_ms: i64) -> String {
        chrono::Local
            .timestamp_millis_opt(at_ms)
            .single()
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_default()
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

    fn query(&self, _q: &ConsultationQuery) -> Vec<ConsultationRecord> {
        Vec::new()
    }

    fn weekly_aggregate(&self, q: &AggregateQuery) -> WeeklyAggregate {
        aggregate_records(&[], q)
    }
}

impl SessionRepository for OfflineStore {
    fn start_or_resume(&self, start: &SessionStart) -> Result<ChatSession, StoreError> {
        let channel = if start.channel.trim().is_empty() {
            "visitor".to_string()
        } else {
            start.channel.trim().to_string()
        };
        if channel != "visitor" && channel != "shop" {
            return Err(StoreError::invalid(format!("未知渠道：{channel}")));
        }
        let device_id = if start.device_id.trim().is_empty() {
            new_id("dev")
        } else {
            start.device_id.trim().to_string()
        };
        // 显式指定的小妖参与会话归属：换小妖 = 换会话；未指定（空串）时不参与匹配，
        // 仍按设备·渠道·店铺·天复用，并与店铺配置一致。
        let requested_monster = start.monster.trim().to_string();
        let monster = if requested_monster.is_empty() {
            self.shops
                .iter()
                .find(|s| start.shop_id.as_deref() == Some(s.id.as_str()))
                .map(|s| s.monster.clone())
                .unwrap_or_else(|| "dujiao".to_string())
        } else {
            requested_monster.clone()
        };
        if monster_by_id(&monster).id != monster {
            return Err(StoreError::invalid(format!("未知小妖：{monster}")));
        }
        let now = Self::now_ms();
        let day = Self::day_of(now);
        let mut list = self.sessions.lock().unwrap();
        if let Some(s) = list.iter_mut().find(|s| {
            !s.closed
                && s.device_id == device_id
                && s.channel == channel
                && s.shop_id == start.shop_id
                && s.day == day
                // 显式小妖不同 → 不复用，另开一段会话（同小妖同设备同店铺当天仍复用）
                && (requested_monster.is_empty() || s.monster == requested_monster)
        }) {
            s.turn_count += 1;
            s.last_active_ms = now;
            s.monster = monster;
            return Ok(s.clone());
        }
        let session = ChatSession {
            id: new_id("sess"),
            channel,
            device_id,
            shop_id: start.shop_id.clone(),
            monster,
            started_at_ms: now,
            last_active_ms: now,
            turn_count: 1,
            closed: false,
            day,
        };
        list.push(session.clone());
        Ok(session)
    }

    fn touch(&self, session_id: &str, monster: &str) -> Result<ChatSession, StoreError> {
        let mut list = self.sessions.lock().unwrap();
        let s = list
            .iter_mut()
            .find(|s| s.id == session_id)
            .ok_or_else(|| StoreError::not_found(format!("会话不存在：{session_id}")))?;
        if s.closed {
            return Err(StoreError::conflict(format!("会话已关闭：{session_id}")));
        }
        if !monster.trim().is_empty() {
            s.monster = monster.trim().to_string();
        }
        s.last_active_ms = Self::now_ms();
        s.turn_count += 1;
        Ok(s.clone())
    }

    fn get(&self, session_id: &str) -> Option<ChatSession> {
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.id == session_id)
            .cloned()
    }

    fn list(&self, q: &SessionQuery) -> Result<Vec<ChatSession>, StoreError> {
        let mut list: Vec<ChatSession> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|s| {
                q.channel.as_ref().map(|c| &s.channel == c).unwrap_or(true)
                    && q.shop_id.as_ref().map(|id| s.shop_id.as_ref() == Some(id)).unwrap_or(true)
                    && q.device_id.as_ref().map(|d| &s.device_id == d).unwrap_or(true)
                    && q.monster.as_ref().map(|m| &s.monster == m).unwrap_or(true)
                    && q.from_ms.map(|f| s.started_at_ms >= f).unwrap_or(true)
                    && q.to_ms.map(|t| s.started_at_ms <= t).unwrap_or(true)
            })
            .cloned()
            .collect();
        list.sort_by(|a, b| b.last_active_ms.cmp(&a.last_active_ms).then(b.id.cmp(&a.id)));
        list.truncate(q.limit.unwrap_or(100).min(1000));
        Ok(list)
    }

    fn close(&self, session_id: &str) -> Result<ChatSession, StoreError> {
        let mut list = self.sessions.lock().unwrap();
        let s = list
            .iter_mut()
            .find(|s| s.id == session_id)
            .ok_or_else(|| StoreError::not_found(format!("会话不存在：{session_id}")))?;
        s.closed = true;
        Ok(s.clone())
    }
}

impl DeviceRepository for OfflineStore {
    fn upsert(&self, reg: &DeviceRegistration) -> Result<DeviceProfile, StoreError> {
        let now = Self::now_ms();
        let device_id = if reg.device_id.trim().is_empty() {
            new_id("dev")
        } else {
            reg.device_id.trim().to_string()
        };
        let mut list = self.devices.lock().unwrap();
        if let Some(p) = list.iter_mut().find(|p| p.device_id == device_id) {
            if !reg.name.trim().is_empty() {
                p.name = reg.name.trim().to_string();
            }
            if !reg.channel.trim().is_empty() {
                p.channel = reg.channel.trim().to_string();
            }
            if reg.shop_id.is_some() {
                p.shop_id = reg.shop_id.clone();
            }
            p.last_seen_ms = now;
            p.discoveries += 1;
            return Ok(p.clone());
        }
        let profile = DeviceProfile {
            name: if reg.name.trim().is_empty() {
                "游客设备".to_string()
            } else {
                reg.name.trim().to_string()
            },
            device_id,
            channel: reg.channel.clone(),
            shop_id: reg.shop_id.clone(),
            first_seen_ms: now,
            last_seen_ms: now,
            discoveries: 1,
        };
        list.push(profile.clone());
        Ok(profile)
    }

    fn get(&self, device_id: &str) -> Option<DeviceProfile> {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.device_id == device_id)
            .cloned()
    }

    fn list(&self) -> Vec<DeviceProfile> {
        self.devices.lock().unwrap().clone()
    }
}

impl ShopIdentityRepository for OfflineStore {
    fn upsert(&self, identity: ShopIdentity) -> Result<(), StoreError> {
        let mut list = self.identities.lock().unwrap();
        if let Some(existing) = list.iter_mut().find(|s| s.shop_id == identity.shop_id) {
            *existing = identity;
        } else {
            list.push(identity);
        }
        Ok(())
    }

    fn get(&self, shop_id: &str) -> Option<ShopIdentity> {
        self.identities
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.shop_id == shop_id)
            .cloned()
    }

    fn list(&self) -> Vec<ShopIdentity> {
        self.identities.lock().unwrap().clone()
    }
}

impl PlatformMetaRepository for OfflineStore {
    fn migrate(&self) -> Result<MigrationReport, StoreError> {
        Ok(MigrationReport {
            migrated: false,
            legacy_records: 0,
            shop_identities: self.identities.lock().unwrap().len() as u64,
            from_version: SCHEMA_VERSION,
            to_version: SCHEMA_VERSION,
        })
    }

    fn schema_info(&self) -> Result<SchemaInfo, StoreError> {
        Ok(SchemaInfo {
            version: SCHEMA_VERSION,
            server_id: "offline".to_string(),
            migrated_at_ms: 0,
            logs: 0,
            sessions: self.sessions.lock().unwrap().len() as u64,
            devices: self.devices.lock().unwrap().len() as u64,
            shop_identities: self.identities.lock().unwrap().len() as u64,
        })
    }

    fn server_id(&self) -> String {
        "offline".to_string()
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
