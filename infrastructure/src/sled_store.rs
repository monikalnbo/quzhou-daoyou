//! sled 仓储实现（平台上下文）：一个 SledPlatformStore 同时实现
//! 知识库 / 店铺 / 咨询 / 配置 / 会话 / 设备 / 店铺标识 / 迁移元信息八个领域仓储 trait，
//! 数据全在后台一处。
//!
//! 阶段 2 起采用「命名树 + 有序键」新键空间（见 `data_keys`），旧默认树里的
//! `chatlog:<day>` / `count:*` 只读兼容、不删除；首次打开时做一次幂等迁移。

use crate::data_keys as K;
use crate::{db_get_json, db_put_json, load_seed, DEFAULT_TOKEN};
use chrono::TimeZone;
use sanguai_domain::*;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::Arc;

/// 旧键兼容读取的上限（与阶段 1 的 chatlog 截断保持一致）。
const LEGACY_LOG_CAP: usize = 200;
/// 单次查询默认 / 最大返回条数。
const QUERY_DEFAULT_LIMIT: usize = 200;
const QUERY_MAX_LIMIT: usize = 5000;

fn tree_get<T: DeserializeOwned>(tree: &sled::Tree, key: &str) -> Option<T> {
    tree.get(key)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_slice(&v).ok())
}

fn tree_put<T: Serialize>(tree: &sled::Tree, key: &str, val: &T) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(val)
        .map_err(|e| StoreError::io(format!("序列化失败（{key}）：{e}")))?;
    tree.insert(key, bytes)
        .map(|_| ())
        .map_err(|e| StoreError::io(format!("写入失败（{key}）：{e}")))
}

pub struct SledPlatformStore {
    db: sled::Db,
    t_meta: sled::Tree,
    t_sessions: sled::Tree,
    t_logs: sled::Tree,
    t_devices: sled::Tree,
    t_shops: sled::Tree,
    t_count: sled::Tree,
}

impl SledPlatformStore {
    pub fn open(path: std::path::PathBuf) -> Arc<Self> {
        let db = sled::open(path).expect("后台数据库打开失败");
        let tree = |name: &str| db.open_tree(name).expect("后台数据库命名树打开失败");
        let store = Arc::new(Self {
            t_meta: tree(K::TREE_META),
            t_sessions: tree(K::TREE_SESSIONS),
            t_logs: tree(K::TREE_LOGS),
            t_devices: tree(K::TREE_DEVICES),
            t_shops: tree(K::TREE_SHOPS),
            t_count: tree(K::TREE_COUNT),
            db,
        });
        store.seed_if_empty();
        // 幂等迁移：老库升级 / 新库建基线都走这里，重复调用无副作用。
        let _ = store.migrate();
        store
    }

    /// 同一个库的句柄（sled 内部是 Arc，clone 很便宜）。
    ///
    /// 客服 / 计费 / 商家 / 工单这几块状态要和平台业务数据落在**同一个库文件**里，
    /// 所以由服务端开一次库，再把句柄交给 [`crate::support::SupportStore::open_db`] 等。
    /// sled 同一路径不能开两次（会锁失败），必须共用这一个句柄。
    pub fn db(&self) -> &sled::Db {
        &self.db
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

    fn day_of(at_ms: i64) -> String {
        chrono::Local
            .timestamp_millis_opt(at_ms)
            .single()
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_else(Self::today)
    }

    fn fmt_ts(at_ms: i64) -> String {
        chrono::Local
            .timestamp_millis_opt(at_ms)
            .single()
            .map(|dt| dt.format("%H:%M:%S").to_string())
            .unwrap_or_default()
    }

    /// 把旧记录的 `day + ts(HH:MM:SS)` 还原成毫秒时间戳；解析失败按当天 0 点。
    fn legacy_at_ms(day: &str, ts: &str) -> i64 {
        use chrono::NaiveDate;
        let date = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok();
        let Some(date) = date else { return 0 };
        let time = chrono::NaiveTime::parse_from_str(ts, "%H:%M:%S")
            .unwrap_or_else(|_| chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap());
        let ndt = date.and_time(time);
        chrono::Local
            .from_local_datetime(&ndt)
            .single()
            .map(|dt| dt.timestamp_millis())
            .unwrap_or(0)
    }

    fn bump(&self, key: &str) {
        let cur: u64 = db_get_json(&self.db, key).unwrap_or(0);
        db_put_json(&self.db, key, &(cur + 1));
    }

    fn count(&self, key: &str) -> u64 {
        db_get_json(&self.db, key).unwrap_or(0)
    }

    fn bump_tree(&self, tree: &sled::Tree, key: &str) -> Result<u64, StoreError> {
        let out = tree
            .update_and_fetch(key, |old| {
                let cur: u64 = old
                    .and_then(|b| serde_json::from_slice::<u64>(b).ok())
                    .unwrap_or(0);
                serde_json::to_vec(&(cur + 1)).ok()
            })
            .map_err(|e| StoreError::io(format!("计数写入失败（{key}）：{e}")))?;
        Ok(out
            .and_then(|b| serde_json::from_slice::<u64>(&b).ok())
            .unwrap_or(0))
    }

    fn count_tree(&self, key: &str) -> u64 {
        tree_get::<u64>(&self.t_count, key).unwrap_or(0)
    }

    fn session_key_of(&self, session_id: &str) -> Option<String> {
        self.t_sessions
            .iter()
            .values()
            .flatten()
            .find_map(|v| {
                let s: ChatSession = serde_json::from_slice(&v).ok()?;
                (s.id == session_id).then(|| K::session_key(s.started_at_ms, &s.id))
            })
    }

    fn save_session(&self, s: &ChatSession) -> Result<(), StoreError> {
        tree_put(
            &self.t_sessions,
            &K::session_key(s.started_at_ms, &s.id),
            s,
        )
    }

    fn legacy_days_in_window(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Vec<String> {
        // 没有时间窗：把所有旧 chatlog:<day> 都读进来（数量很少）。
        if from_ms.is_none() && to_ms.is_none() {
            return self
                .db
                .scan_prefix("chatlog:")
                .keys()
                .flatten()
                .filter_map(|k| String::from_utf8(k.to_vec()).ok())
                .map(|k| k.trim_start_matches("chatlog:").to_string())
                .collect();
        }
        let start = from_ms.map(Self::day_of).unwrap_or_else(|| "1970-01-01".to_string());
        let end = to_ms.map(Self::day_of).unwrap_or_else(Self::today);
        let parse = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
        let (Some(mut cur), Some(end)) = (parse(&start), parse(&end)) else {
            return Vec::new();
        };
        let mut days = Vec::new();
        // 最多回看 366 天，避免异常时间窗把循环拉爆。
        for _ in 0..366 {
            days.push(cur.format("%Y-%m-%d").to_string());
            if cur >= end {
                break;
            }
            match cur.succ_opt() {
                Some(next) => cur = next,
                None => break,
            }
        }
        days
    }

    /// 读取旧 `chatlog:<day>` 并转换成新记录形状（id 与迁移时保持一致，
    /// 从而能和已迁入 p2_logs 的同一批记录去重）。
    fn legacy_records(&self, from_ms: Option<i64>, to_ms: Option<i64>) -> Vec<ConsultationRecord> {
        let mut out = Vec::new();
        for day in self.legacy_days_in_window(from_ms, to_ms) {
            let logs: Vec<ConsultationRecord> =
                db_get_json(&self.db, &format!("chatlog:{day}")).unwrap_or_default();
            for (idx, mut rec) in logs.into_iter().enumerate() {
                let at_ms = Self::legacy_at_ms(&day, &rec.ts);
                // 记录自带 id（阶段 2 写入的兼容副本）就沿用，才能和 p2_logs 去重；
                // 纯阶段 1 数据没有 id，用稳定的 legacy-{day}-{idx} 兜底。
                if rec.id.as_deref().map(|s| s.is_empty()).unwrap_or(true) {
                    rec.id = Some(format!("legacy-{day}-{idx:04}"));
                }
                rec.at_ms = Some(at_ms);
                rec.day = Some(day.clone());
                rec.channel = rec.channel.or_else(|| Some(rec.context.clone()));
                if rec.topic.is_none() {
                    rec.topic = Some(TopicService::classify(&rec.user).to_string());
                }
                out.push(rec);
            }
        }
        out
    }

    fn all_p2_logs(&self) -> Vec<ConsultationRecord> {
        self.t_logs
            .iter()
            .values()
            .flatten()
            .filter_map(|v| serde_json::from_slice::<ConsultationRecord>(&v).ok())
            .collect()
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
        let stored = shop;
        if let Some(existing) = shops.iter_mut().find(|s| s.id == stored.id) {
            *existing = stored.clone();
        } else {
            shops.push(stored.clone());
        }
        db_put_json(&self.db, "shops", &shops);
        // 阶段 2：同步店铺标识，自动发现/设备绑定能立即看到这家店。
        let _ = ShopIdentityRepository::upsert(self, ShopIdentity {
            shop_id: stored.id.clone(),
            name: stored.name.clone(),
            monster: stored.monster.clone(),
            typ: stored.typ.clone(),
            updated_at_ms: sanguai_domain::now_ms(),
        });
    }
}

impl ConsultationRepository for SledPlatformStore {
    fn record(&self, mut rec: ConsultationRecord) {
        let at_ms = rec.at_ms.unwrap_or_else(sanguai_domain::now_ms);
        let day = rec
            .day
            .clone()
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| Self::day_of(at_ms));
        if rec.ts.is_empty() {
            rec.ts = Self::fmt_ts(at_ms);
        }
        if rec.id.as_deref().map(|s| s.is_empty()).unwrap_or(true) {
            rec.id = Some(new_id("rec"));
        }
        if rec.channel.is_none() {
            rec.channel = Some(rec.context.clone());
        }
        if rec.topic.is_none() {
            rec.topic = Some(TopicService::classify(&rec.user).to_string());
        }
        rec.at_ms = Some(at_ms);
        rec.day = Some(day.clone());
        let record_id = rec.id.clone().unwrap_or_else(|| new_id("rec"));

        // ---- 旧键兼容：阶段 1 的统计键与今日日志照旧维护（只增不改） ----
        self.bump(&format!("count:total:{day}"));
        self.bump(&format!("count:monster:{}:{day}", rec.monster));
        if let Some(id) = &rec.shop_id {
            self.bump(&format!("count:shop:{id}:{day}"));
            self.bump(&format!("count:shopmonster:{id}:{}:{day}", rec.monster));
        }
        let legacy_key = format!("chatlog:{day}");
        let mut logs: Vec<ConsultationRecord> =
            db_get_json(&self.db, &legacy_key).unwrap_or_default();
        logs.push(rec.clone());
        if logs.len() > LEGACY_LOG_CAP {
            let skip = logs.len() - LEGACY_LOG_CAP;
            logs.drain(0..skip);
        }
        db_put_json(&self.db, &legacy_key, &logs);

        // ---- 新键空间：有序日志 + 计数镜像（写入失败只记录，不影响旧路径） ----
        let log_key = K::log_key(at_ms, &record_id);
        let _ = tree_put(&self.t_logs, &log_key, &rec);
        let _ = self.bump_tree(&self.t_count, &K::count_total(&day));
        let _ = self.bump_tree(&self.t_count, &K::count_monster(&rec.monster, &day));
        if let Some(id) = &rec.shop_id {
            let _ = self.bump_tree(&self.t_count, &K::count_shop(id, &day));
            let _ = self.bump_tree(
                &self.t_count,
                &K::count_shop_monster(id, &rec.monster, &day),
            );
        }
        if let Some(id) = rec.device_id.as_deref().filter(|s| !s.is_empty()) {
            let _ = self.bump_tree(&self.t_count, &K::count_device(id, &day));
        }
        if let Some(id) = rec.session_id.as_deref().filter(|s| !s.is_empty()) {
            let _ = self.bump_tree(&self.t_count, &K::count_session(id, &day));
        }
    }

    fn today_stats(&self, shop_id: Option<&str>) -> DailyStats {
        let day = Self::today();
        let by_monster = monsters()
            .iter()
            .map(|m| {
                // 旧 count:* 键是阶段 1 兼容口径；万一旧键缺失（只写过新库），
                // 回退到 p2_count 镜像，保证数字不凭空变 0。
                let (legacy, mirror) = match shop_id {
                    Some(id) => (
                        format!("count:shopmonster:{id}:{}:{day}", m.id),
                        K::count_shop_monster(id, &m.id, &day),
                    ),
                    None => (
                        format!("count:monster:{}:{day}", m.id),
                        K::count_monster(&m.id, &day),
                    ),
                };
                let count = self.count(&legacy);
                MonsterCount {
                    monster: m.id.to_string(),
                    count: if count == 0 {
                        self.count_tree(&mirror)
                    } else {
                        count
                    },
                }
            })
            .collect();
        let legacy_total = self.count(&format!("count:total:{day}"));
        DailyStats {
            total: if legacy_total == 0 {
                self.count_tree(&K::count_total(&day))
            } else {
                legacy_total
            },
            by_monster,
        }
    }

    fn today_shop_total(&self, shop_id: &str) -> u64 {
        let day = Self::today();
        let legacy = self.count(&format!("count:shop:{shop_id}:{day}"));
        if legacy == 0 {
            self.count_tree(&K::count_shop(shop_id, &day))
        } else {
            legacy
        }
    }

    fn today_logs(&self) -> Vec<ConsultationRecord> {
        let day = Self::today();
        let start = Self::legacy_at_ms(&day, "00:00:00");
        let mut logs = self.query(&ConsultationQuery {
            from_ms: Some(start),
            to_ms: Some(sanguai_domain::now_ms()),
            limit: Some(QUERY_MAX_LIMIT),
            ..Default::default()
        });
        // 与阶段 1 相同：按时间正序返回（界面再倒序展示最近 50 条）。
        logs.reverse();
        logs
    }

    fn query(&self, q: &ConsultationQuery) -> Vec<ConsultationRecord> {
        let mut records = self.all_p2_logs();
        let p2_ids: std::collections::BTreeSet<String> = records
            .iter()
            .filter_map(|r| r.id.clone())
            .collect();
        for rec in self.legacy_records(q.from_ms, q.to_ms) {
            if let Some(id) = &rec.id {
                if p2_ids.contains(id) {
                    continue; // 已迁移进新树，避免重复
                }
            }
            records.push(rec);
        }

        let mut filtered: Vec<ConsultationRecord> = records
            .into_iter()
            .filter(|r| {
                if let Some(shop) = &q.shop_id {
                    if r.shop_id.as_deref() != Some(shop.as_str()) {
                        return false;
                    }
                }
                if let Some(m) = &q.monster {
                    if &r.monster != m {
                        return false;
                    }
                }
                if let Some(c) = &q.context {
                    if &r.context != c {
                        return false;
                    }
                }
                if let Some(d) = &q.device_id {
                    if r.device_id.as_deref() != Some(d.as_str()) {
                        return false;
                    }
                }
                if let Some(s) = &q.session_id {
                    if r.session_id.as_deref() != Some(s.as_str()) {
                        return false;
                    }
                }
                if let Some(t) = &q.topic {
                    let topic = r
                        .topic
                        .clone()
                        .unwrap_or_else(|| TopicService::classify(&r.user).to_string());
                    if &topic != t {
                        return false;
                    }
                }
                if let Some(from) = q.from_ms {
                    match r.at_ms {
                        Some(at) if at >= from => {}
                        _ => return false,
                    }
                }
                if let Some(to) = q.to_ms {
                    match r.at_ms {
                        Some(at) if at <= to => {}
                        _ => return false,
                    }
                }
                true
            })
            .collect();

        // 最近优先；at_ms 缺失的排最后，同毫秒按 id 稳定排序。
        filtered.sort_by(|a, b| {
            b.at_ms
                .unwrap_or(i64::MIN)
                .cmp(&a.at_ms.unwrap_or(i64::MIN))
                .then_with(|| b.id.cmp(&a.id))
        });
        let limit = q
            .limit
            .unwrap_or(QUERY_DEFAULT_LIMIT)
            .min(QUERY_MAX_LIMIT);
        let offset = q.offset.unwrap_or(0);
        filtered.into_iter().skip(offset).take(limit).collect()
    }

    fn weekly_aggregate(&self, q: &AggregateQuery) -> WeeklyAggregate {
        let cq = ConsultationQuery {
            shop_id: q.shop_id.clone(),
            monster: q.monster.clone(),
            from_ms: q.from_ms,
            to_ms: q.to_ms,
            limit: Some(QUERY_MAX_LIMIT),
            ..Default::default()
        };
        aggregate_records(&self.query(&cq), q)
    }
}

impl SessionRepository for SledPlatformStore {
    fn start_or_resume(&self, start: &SessionStart) -> Result<ChatSession, StoreError> {
        let channel = if start.channel.trim().is_empty() {
            "visitor".to_string()
        } else {
            start.channel.trim().to_string()
        };
        if channel != "visitor" && channel != "shop" {
            return Err(StoreError::invalid(format!(
                "未知渠道：{channel}（只能是 visitor / shop）"
            )));
        }
        let device_id = if start.device_id.trim().is_empty() {
            new_id("dev")
        } else {
            start.device_id.trim().to_string()
        };
        // 显式指定的小妖参与会话归属：换小妖 = 换会话；未指定（空串）时不参与匹配，
        // 仍按设备·渠道·店铺·天复用，并与店铺配置一致。
        let requested_monster = start.monster.trim().to_string();
        let mut monster = requested_monster.clone();
        if monster.is_empty() {
            monster = match &start.shop_id {
                Some(id) => self
                    .get_shop(id)
                    .map(|s| s.monster)
                    .unwrap_or_else(|| "dujiao".to_string()),
                None => "dujiao".to_string(),
            };
        }
        if monster_by_id(&monster).id != monster {
            return Err(StoreError::invalid(format!("未知小妖：{monster}")));
        }
        let now = sanguai_domain::now_ms();
        let day = Self::day_of(now);

        let existing = self
            .t_sessions
            .iter()
            .values()
            .flatten()
            .filter_map(|v| serde_json::from_slice::<ChatSession>(&v).ok())
            .filter(|s| {
                !s.closed
                    && s.device_id == device_id
                    && s.channel == channel
                    && s.shop_id == start.shop_id
                    && s.day == day
                    // 显式小妖不同 → 不复用，另开一段会话（同小妖同设备同店铺当天仍复用）
                    && (requested_monster.is_empty() || s.monster == requested_monster)
            })
            .max_by_key(|s| s.last_active_ms);

        let mut session = match existing {
            Some(mut s) => {
                s.last_active_ms = now;
                s.turn_count += 1;
                s.monster = monster.clone();
                s
            }
            None => {
                let s = ChatSession {
                    id: new_id("sess"),
                    channel: channel.clone(),
                    device_id: device_id.clone(),
                    shop_id: start.shop_id.clone(),
                    monster: monster.clone(),
                    started_at_ms: now,
                    last_active_ms: now,
                    turn_count: 1,
                    closed: false,
                    day: day.clone(),
                };
                // 每个新会话计一次（按天），后台可看“今天开始了多少段会话”。
                let _ = self.bump_tree(&self.t_count, &K::count_session(&s.id, &day));
                s
            }
        };
        session.monster = monster;
        self.save_session(&session)?;
        Ok(session)
    }

    fn touch(&self, session_id: &str, monster: &str) -> Result<ChatSession, StoreError> {
        let key = self
            .session_key_of(session_id)
            .ok_or_else(|| StoreError::not_found(format!("会话不存在：{session_id}")))?;
        let mut session: ChatSession = tree_get(&self.t_sessions, &key)
            .ok_or_else(|| StoreError::not_found(format!("会话不存在：{session_id}")))?;
        if session.closed {
            return Err(StoreError::conflict(format!("会话已关闭：{session_id}")));
        }
        if !monster.trim().is_empty() {
            session.monster = monster.trim().to_string();
        }
        session.last_active_ms = sanguai_domain::now_ms();
        session.turn_count += 1;
        self.save_session(&session)?;
        Ok(session)
    }

    fn get(&self, session_id: &str) -> Option<ChatSession> {
        let key = self.session_key_of(session_id)?;
        tree_get(&self.t_sessions, &key)
    }

    fn list(&self, q: &SessionQuery) -> Result<Vec<ChatSession>, StoreError> {
        let limit = q.limit.unwrap_or(100).min(1000);
        let mut list: Vec<ChatSession> = self
            .t_sessions
            .iter()
            .values()
            .flatten()
            .filter_map(|v| serde_json::from_slice::<ChatSession>(&v).ok())
            .filter(|s| {
                q.channel.as_ref().map(|c| &s.channel == c).unwrap_or(true)
                    && q.shop_id.as_ref().map(|id| s.shop_id.as_ref() == Some(id)).unwrap_or(true)
                    && q.device_id.as_ref().map(|d| &s.device_id == d).unwrap_or(true)
                    && q.monster.as_ref().map(|m| &s.monster == m).unwrap_or(true)
                    && q.from_ms.map(|f| s.started_at_ms >= f).unwrap_or(true)
                    && q.to_ms.map(|t| s.started_at_ms <= t).unwrap_or(true)
            })
            .collect();
        list.sort_by(|a, b| {
            b.last_active_ms
                .cmp(&a.last_active_ms)
                .then_with(|| b.id.cmp(&a.id))
        });
        list.truncate(limit);
        Ok(list)
    }

    fn close(&self, session_id: &str) -> Result<ChatSession, StoreError> {
        let key = self
            .session_key_of(session_id)
            .ok_or_else(|| StoreError::not_found(format!("会话不存在：{session_id}")))?;
        let mut session: ChatSession = tree_get(&self.t_sessions, &key)
            .ok_or_else(|| StoreError::not_found(format!("会话不存在：{session_id}")))?;
        session.closed = true;
        self.save_session(&session)?;
        Ok(session)
    }
}

impl DeviceRepository for SledPlatformStore {
    fn upsert(&self, reg: &DeviceRegistration) -> Result<DeviceProfile, StoreError> {
        let now = sanguai_domain::now_ms();
        let device_id = if reg.device_id.trim().is_empty() {
            new_id("dev")
        } else {
            reg.device_id.trim().to_string()
        };
        let mut profile = tree_get::<DeviceProfile>(&self.t_devices, &device_id).unwrap_or_else(|| DeviceProfile {
            device_id: device_id.clone(),
            name: String::new(),
            channel: reg.channel.clone(),
            shop_id: reg.shop_id.clone(),
            first_seen_ms: now,
            last_seen_ms: now,
            discoveries: 0,
        });
        if !reg.name.trim().is_empty() {
            profile.name = reg.name.trim().to_string();
        }
        if profile.name.is_empty() {
            profile.name = if reg.channel == "shop" {
                "商家设备".to_string()
            } else {
                "游客设备".to_string()
            };
        }
        if !reg.channel.trim().is_empty() {
            profile.channel = reg.channel.trim().to_string();
        }
        if reg.shop_id.is_some() {
            profile.shop_id = reg.shop_id.clone();
        }
        profile.last_seen_ms = now;
        profile.discoveries += 1;
        tree_put(&self.t_devices, &device_id, &profile)?;
        Ok(profile)
    }

    fn get(&self, device_id: &str) -> Option<DeviceProfile> {
        tree_get(&self.t_devices, device_id)
    }

    fn list(&self) -> Vec<DeviceProfile> {
        self.t_devices
            .iter()
            .values()
            .flatten()
            .filter_map(|v| serde_json::from_slice::<DeviceProfile>(&v).ok())
            .collect()
    }
}

impl ShopIdentityRepository for SledPlatformStore {
    fn upsert(&self, identity: ShopIdentity) -> Result<(), StoreError> {
        tree_put(&self.t_shops, &identity.shop_id, &identity)
    }

    fn get(&self, shop_id: &str) -> Option<ShopIdentity> {
        tree_get(&self.t_shops, shop_id)
    }

    fn list(&self) -> Vec<ShopIdentity> {
        self.t_shops
            .iter()
            .values()
            .flatten()
            .filter_map(|v| serde_json::from_slice::<ShopIdentity>(&v).ok())
            .collect()
    }
}

impl PlatformMetaRepository for SledPlatformStore {
    fn migrate(&self) -> Result<MigrationReport, StoreError> {
        let from_version = tree_get::<u32>(&self.t_meta, K::KEY_SCHEMA_VERSION).unwrap_or(0);
        if from_version >= SCHEMA_VERSION {
            return Ok(MigrationReport {
                migrated: false,
                legacy_records: 0,
                shop_identities: 0,
                from_version,
                to_version: from_version,
            });
        }

        // 1) 旧 chatlog:<day> → p2_logs（新 id = legacy-{day}-{idx}，可重复执行不重复写）
        let mut migrated_logs = 0u64;
        for item in self.db.scan_prefix("chatlog:") {
            let Ok((key, value)) = item else { continue };
            let Ok(key) = String::from_utf8(key.to_vec()) else {
                continue;
            };
            let day = key.trim_start_matches("chatlog:").to_string();
            let Ok(logs) = serde_json::from_slice::<Vec<ConsultationRecord>>(&value) else {
                continue;
            };
            for (idx, mut rec) in logs.into_iter().enumerate() {
                let at_ms = Self::legacy_at_ms(&day, &rec.ts);
                let id = rec
                    .id
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("legacy-{day}-{idx:04}"));
                let log_key = K::log_key(at_ms, &id);
                if self.t_logs.contains_key(&log_key).unwrap_or(false) {
                    continue;
                }
                rec.id = Some(id);
                rec.at_ms = Some(at_ms);
                rec.day = Some(day.clone());
                rec.channel = rec.channel.or_else(|| Some(rec.context.clone()));
                if rec.topic.is_none() {
                    rec.topic = Some(TopicService::classify(&rec.user).to_string());
                }
                if rec.ts.is_empty() {
                    rec.ts = Self::fmt_ts(at_ms);
                }
                tree_put(&self.t_logs, &log_key, &rec)?;
                // 计数镜像（与 record() 的写入保持一致；旧 count 键不动）
                let _ = self.bump_tree(&self.t_count, &K::count_total(&day));
                let _ = self.bump_tree(&self.t_count, &K::count_monster(&rec.monster, &day));
                if let Some(shop_id) = &rec.shop_id {
                    let _ = self.bump_tree(&self.t_count, &K::count_shop(shop_id, &day));
                    let _ = self.bump_tree(
                        &self.t_count,
                        &K::count_shop_monster(shop_id, &rec.monster, &day),
                    );
                }
                migrated_logs += 1;
            }
        }

        // 2) 现有店铺 → p2_shops 设备/发现标识
        let mut shop_identities = 0u64;
        for shop in self.list_shops() {
            let identity = ShopIdentity {
                shop_id: shop.id.clone(),
                name: shop.name.clone(),
                monster: shop.monster.clone(),
                typ: shop.typ.clone(),
                updated_at_ms: sanguai_domain::now_ms(),
            };
            tree_put(&self.t_shops, &identity.shop_id, &identity)?;
            shop_identities += 1;
        }

        // 3) 元信息：版本 / server_id / 迁移时刻
        let mut server_id = tree_get::<String>(&self.t_meta, K::KEY_SERVER_ID)
            .unwrap_or_else(|| new_id("srv"));
        if server_id.is_empty() {
            server_id = new_id("srv");
        }
        tree_put(&self.t_meta, K::KEY_SERVER_ID, &server_id)?;
        tree_put(&self.t_meta, K::KEY_SCHEMA_VERSION, &SCHEMA_VERSION)?;
        tree_put(&self.t_meta, K::KEY_MIGRATED_AT, &sanguai_domain::now_ms())?;
        self.db
            .flush()
            .map_err(|e| StoreError::io(format!("迁移落盘失败：{e}")))?;

        Ok(MigrationReport {
            migrated: true,
            legacy_records: migrated_logs,
            shop_identities,
            from_version,
            to_version: SCHEMA_VERSION,
        })
    }

    fn schema_info(&self) -> Result<SchemaInfo, StoreError> {
        let version = tree_get::<u32>(&self.t_meta, K::KEY_SCHEMA_VERSION).unwrap_or(0);
        Ok(SchemaInfo {
            version,
            server_id: self.rust_server_id(),
            migrated_at_ms: tree_get::<i64>(&self.t_meta, K::KEY_MIGRATED_AT).unwrap_or(0),
            logs: self.t_logs.len() as u64,
            sessions: self.t_sessions.len() as u64,
            devices: self.t_devices.len() as u64,
            shop_identities: self.t_shops.len() as u64,
        })
    }

    fn server_id(&self) -> String {
        self.rust_server_id()
    }
}

impl SledPlatformStore {
    /// 把 sled 尚未落盘的写入立即刷入磁盘并等待完成。
    /// 停机收尾时调用：sled 平时约 500ms 异步 flush，进程直接退出会丢掉最后一小段写入。
    pub fn flush(&self) -> Result<(), StoreError> {
        self.db
            .flush()
            .map(|_| ())
            .map_err(|e| StoreError::io(format!("数据库落盘失败：{e}")))
    }

    /// `PlatformMetaRepository::server_id` 的底层实现（避免与 trait 方法同名递归）。
    fn rust_server_id(&self) -> String {
        if let Some(id) = tree_get::<String>(&self.t_meta, K::KEY_SERVER_ID) {
            if !id.is_empty() {
                return id;
            }
        }
        let id = new_id("srv");
        let _ = tree_put(&self.t_meta, K::KEY_SERVER_ID, &id);
        id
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

#[cfg(feature = "http-server")]
impl crate::http_server::ShutdownHook for SledPlatformStore {
    fn on_shutdown(&self) {
        match self.flush() {
            Ok(()) => println!("后台数据库已显式 flush 完成"),
            Err(e) => eprintln!("后台数据库 flush 失败：{}", e.message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sanguai-{tag}-{}", new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open_store(tag: &str) -> (Arc<SledPlatformStore>, PathBuf) {
        let dir = temp_dir(tag);
        let store = SledPlatformStore::open(dir.clone());
        (store, dir)
    }

    fn close_store(store: Arc<SledPlatformStore>, dir: PathBuf) {
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn sample_record(shop: Option<&str>, monster: &str, user: &str, at_ms: i64) -> ConsultationRecord {
        ConsultationRecord {
            ts: String::new(),
            context: if shop.is_some() { "shop" } else { "visitor" }.to_string(),
            shop_id: shop.map(str::to_string),
            monster: monster.to_string(),
            user: user.to_string(),
            answer: "测试答案".to_string(),
            source: "local".to_string(),
            id: Some(new_id("rec")),
            session_id: Some("sess-test-0001".to_string()),
            device_id: Some("dev-test-0001".to_string()),
            channel: None,
            at_ms: Some(at_ms),
            topic: None,
            day: None,
        }
    }

    #[test]
    fn fresh_store_migrates_and_seeds_shops() {
        let (store, dir) = open_store("migrate");
        let report = store.migrate().unwrap();
        assert!(!report.migrated, "第二次迁移必须是幂等的空操作");
        assert_eq!(report.to_version, SCHEMA_VERSION);
        let info = store.schema_info().unwrap();
        assert_eq!(info.version, SCHEMA_VERSION);
        assert!(!info.server_id.is_empty());
        assert!(info.shop_identities >= 2, "种子店铺应写入店铺标识");
        assert!(store.get_shop("techang").is_some());
        close_store(store, dir);
    }

    #[test]
    fn session_reuses_per_device_shop_day() {
        let (store, dir) = open_store("session");
        let start = SessionStart {
            channel: "visitor".to_string(),
            device_id: "dev-abc".to_string(),
            shop_id: None,
            monster: "dujiao".to_string(),
            device_name: String::new(),
        };
        let s1 = store.start_or_resume(&start).unwrap();
        let s2 = store.start_or_resume(&start).unwrap();
        assert_eq!(s1.id, s2.id, "同设备同日应复用会话");
        assert_eq!(s2.turn_count, 2);
        assert_eq!(SessionRepository::list(&*store, &SessionQuery::default()).unwrap().len(), 1);
        close_store(store, dir);
    }

    #[test]
    fn closed_session_starts_a_new_one() {
        let (store, dir) = open_store("session-close");
        let start = SessionStart {
            channel: "shop".to_string(),
            device_id: "dev-shop".to_string(),
            shop_id: Some("techang".to_string()),
            monster: String::new(),
            device_name: "商家前台".to_string(),
        };
        let s1 = store.start_or_resume(&start).unwrap();
        assert_eq!(s1.monster, "baibu", "店铺会话小妖以店铺设置为准");
        store.close(&s1.id).unwrap();
        let s2 = store.start_or_resume(&start).unwrap();
        assert_ne!(s1.id, s2.id);
        assert_eq!(SessionRepository::list(&*store, &SessionQuery::default()).unwrap().len(), 2);
        close_store(store, dir);
    }

    #[test]
    fn touch_updates_session_counters() {
        let (store, dir) = open_store("session-touch");
        let s = store
            .start_or_resume(&SessionStart {
                channel: "visitor".to_string(),
                device_id: "dev-touch".to_string(),
                monster: "baibu".to_string(),
                ..Default::default()
            })
            .unwrap();
        let touched = store.touch(&s.id, "yaguai").unwrap();
        assert_eq!(touched.monster, "yaguai");
        assert_eq!(touched.turn_count, 2);
        assert!(store.touch("sess-missing", "dujiao").is_err());
        close_store(store, dir);
    }

    #[test]
    fn consultation_record_lands_in_new_keyspace_and_legacy_keys() {
        let (store, dir) = open_store("record");
        let now = sanguai_domain::now_ms();
        store.record(sample_record(Some("techang"), "dujiao", "江郎山门票多少钱", now));
        store.record(sample_record(Some("techang"), "baibu", "民宿能带宠物吗", now + 1));

        let all = store.query(&ConsultationQuery::default());
        assert_eq!(all.len(), 2);
        assert_eq!(store.schema_info().unwrap().logs, 2, "新树应有两条");
        assert_eq!(store.today_stats(None).total, 2, "旧 count:* 同步维护");

        let tickets = store.query(&ConsultationQuery {
            topic: Some("ticket".to_string()),
            ..Default::default()
        });
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0].user, "江郎山门票多少钱");

        let shop_only = store.query(&ConsultationQuery {
            shop_id: Some("techang".to_string()),
            ..Default::default()
        });
        assert_eq!(shop_only.len(), 2);
        close_store(store, dir);
    }

    #[test]
    fn weekly_aggregate_groups_by_shop_topic_and_window() {
        let (store, dir) = open_store("aggregate");
        let now = sanguai_domain::now_ms();
        store.record(sample_record(Some("techang"), "dujiao", "门票多少钱", now));
        store.record(sample_record(Some("techang"), "dujiao", "门票有优惠吗", now - 60_000));
        store.record(sample_record(Some("minsu"), "baibu", "带宠物和小孩可以吗", now - 120_000));
        store.record(sample_record(None, "yaguai", "鸭头哪家好吃", now - 180_000));

        let week = store.weekly_aggregate(&AggregateQuery::last_days(7, now));
        assert_eq!(week.total, 4);
        assert_eq!(week.sessions, 1, "同一 session_id 只算一段");
        assert_eq!(week.devices, 1);
        assert_eq!(week.shops.len(), 3, "两家店 + 游客端");
        assert_eq!(week.shops[0].shop_id.as_deref(), Some("techang"));
        assert_eq!(week.shops[0].total, 2);

        let top = &week.topics[0];
        assert_eq!(top.topic, "ticket");
        assert_eq!(top.asked, 2);
        assert!((top.heat - 1.0).abs() < f32::EPSILON);
        let pet = week.topics.iter().find(|t| t.topic == "family").unwrap();
        assert_eq!(pet.asked, 1);
        assert_eq!(week.daily.len(), 1);

        let shop_week = store.weekly_aggregate(&AggregateQuery {
            shop_id: Some("minsu".to_string()),
            ..AggregateQuery::last_days(7, now)
        });
        assert_eq!(shop_week.total, 1);
        assert_eq!(shop_week.shops.len(), 1);

        let ancient = store.weekly_aggregate(&AggregateQuery {
            from_ms: Some(now - 30 * DAY_MS),
            to_ms: Some(now - 20 * DAY_MS),
            ..Default::default()
        });
        assert_eq!(ancient.total, 0, "时间窗之外不应计入");
        close_store(store, dir);
    }

    #[test]
    fn legacy_chatlog_migrates_and_is_readable_once() {
        let dir = temp_dir("legacy");
        {
            // 先造一个阶段 1 形状的旧库：默认树 + chatlog:<day>，没有任何 p2 树。
            let db = sled::open(&dir).unwrap();
            let day = "2026-11-20";
            let logs = vec![
                ConsultationRecord {
                    ts: "10:00:00".to_string(),
                    context: "visitor".to_string(),
                    shop_id: None,
                    monster: "dujiao".to_string(),
                    user: "衢州有什么好玩的".to_string(),
                    answer: "老答案".to_string(),
                    source: "local".to_string(),
                    id: None,
                    session_id: None,
                    device_id: None,
                    channel: None,
                    at_ms: None,
                    topic: None,
                    day: None,
                },
                ConsultationRecord {
                    ts: "10:01:00".to_string(),
                    context: "shop".to_string(),
                    shop_id: Some("techang".to_string()),
                    monster: "baibu".to_string(),
                    user: "门票多少钱".to_string(),
                    answer: "老答案".to_string(),
                    source: "local".to_string(),
                    id: None,
                    session_id: None,
                    device_id: None,
                    channel: None,
                    at_ms: None,
                    topic: None,
                    day: None,
                },
            ];
            db.insert("seeded", "1").unwrap();
            db.insert("shops", serde_json::to_vec(&load_seed().shops).unwrap())
                .unwrap();
            db.insert(format!("chatlog:{day}"), serde_json::to_vec(&logs).unwrap())
                .unwrap();
            db.insert(
                "settings",
                serde_json::to_vec(&AiSettings::default()).unwrap(),
            )
            .unwrap();
            db.insert("app_token", serde_json::to_vec(&"sanguai-demo".to_string()).unwrap())
                .unwrap();
            db.insert("advertise_addr", serde_json::to_vec(&String::new()).unwrap())
                .unwrap();
            db.flush().unwrap();
        }
        let store = SledPlatformStore::open(dir.clone());
        let info = store.schema_info().unwrap();
        assert_eq!(info.version, SCHEMA_VERSION);
        assert_eq!(info.logs, 2, "旧 chatlog 应迁入 p2_logs");

        let all = store.query(&ConsultationQuery {
            limit: Some(100),
            ..Default::default()
        });
        assert_eq!(all.len(), 2, "迁移后旧记录只出现一次（去重）");
        let ticket = store.query(&ConsultationQuery {
            topic: Some("ticket".to_string()),
            ..Default::default()
        });
        assert_eq!(ticket.len(), 1);
        assert_eq!(ticket[0].shop_id.as_deref(), Some("techang"));
        assert!(ticket[0].at_ms.unwrap() > 0);

        let report = store.migrate().unwrap();
        assert!(!report.migrated);
        assert_eq!(store.query(&ConsultationQuery::default()).len(), 2);
        close_store(store, dir);
    }

    #[test]
    fn query_filters_by_monster_device_and_paginates() {
        let (store, dir) = open_store("query");
        let now = sanguai_domain::now_ms();
        for i in 0..5 {
            let mut rec = sample_record(Some("techang"), "dujiao", "门票怎么买", now + i);
            rec.device_id = Some(format!("dev-{i}"));
            store.record(rec);
        }
        let dujiao = store.query(&ConsultationQuery {
            monster: Some("dujiao".to_string()),
            ..Default::default()
        });
        assert_eq!(dujiao.len(), 5);
        let dev2 = store.query(&ConsultationQuery {
            device_id: Some("dev-2".to_string()),
            ..Default::default()
        });
        assert_eq!(dev2.len(), 1);
        let first_page = store.query(&ConsultationQuery {
            limit: Some(2),
            ..Default::default()
        });
        let second_page = store.query(&ConsultationQuery {
            limit: Some(2),
            offset: Some(2),
            ..Default::default()
        });
        assert_eq!(first_page.len(), 2);
        assert_eq!(second_page.len(), 2);
        assert_ne!(first_page[0].id, second_page[0].id);
        close_store(store, dir);
    }

    #[test]
    fn device_upsert_keeps_first_seen_and_counts_discoveries() {
        let (store, dir) = open_store("device");
        let d1 = DeviceRepository::upsert(
            &*store,
            &DeviceRegistration {
                device_id: "dev-xyz".to_string(),
                name: "小王的手机".to_string(),
                channel: "visitor".to_string(),
                shop_id: None,
            })
            .unwrap();
        let d2 = DeviceRepository::upsert(
            &*store,
            &DeviceRegistration {
                device_id: "dev-xyz".to_string(),
                name: String::new(),
                channel: "visitor".to_string(),
                shop_id: None,
            })
            .unwrap();
        assert_eq!(d1.first_seen_ms, d2.first_seen_ms);
        assert_eq!(d2.discoveries, 2);
        assert_eq!(d2.name, "小王的手机", "空名不覆盖已有设备名");
        let auto = DeviceRepository::upsert(
            &*store,
            &DeviceRegistration {
                channel: "visitor".to_string(),
                ..Default::default()
            })
            .unwrap();
        assert!(auto.device_id.starts_with("dev-"));
        assert_eq!(DeviceRepository::list(&*store).len(), 2);
        close_store(store, dir);
    }

    #[test]
    fn invalid_session_inputs_are_rejected() {
        let (store, dir) = open_store("invalid");
        assert_eq!(
            store
                .start_or_resume(&SessionStart {
                    channel: "alien".to_string(),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            StoreErrorCode::InvalidInput
        );
        assert_eq!(
            store
                .start_or_resume(&SessionStart {
                    channel: "visitor".to_string(),
                    monster: "unknown".to_string(),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            StoreErrorCode::InvalidInput
        );
        assert_eq!(
            store.close("sess-missing").unwrap_err().code,
            StoreErrorCode::NotFound
        );
        close_store(store, dir);
    }

    #[test]
    fn monster_switch_starts_new_session_same_monster_reuses() {
        let (store, dir) = open_store("session-monster");
        let start = SessionStart {
            channel: "visitor".to_string(),
            device_id: "dev-monster".to_string(),
            shop_id: Some("techang".to_string()),
            monster: "dujiao".to_string(),
            device_name: String::new(),
        };
        let s1 = store.start_or_resume(&start).unwrap();
        let s_other = store
            .start_or_resume(&SessionStart {
                monster: "baibu".to_string(),
                ..start.clone()
            })
            .unwrap();
        let s1_again = store.start_or_resume(&start).unwrap();
        let s_other_again = store
            .start_or_resume(&SessionStart {
                monster: "baibu".to_string(),
                ..start.clone()
            })
            .unwrap();
        assert_ne!(s1.id, s_other.id, "换小妖应开新会话");
        assert_eq!(s1.id, s1_again.id, "同一小妖同设备同店铺当天复用");
        assert_eq!(s_other.id, s_other_again.id, "同上");
        assert_eq!(s1_again.turn_count, 2);
        assert_eq!(s_other_again.turn_count, 2);
        assert_eq!(s_other.monster, "baibu");
        assert_eq!(
            SessionRepository::list(&*store, &SessionQuery::default())
                .unwrap()
                .len(),
            2,
            "两段会话，不是一问一段"
        );
        // 不带 monster 时仍按设备·渠道·店铺·天复用（兼容旧客户端）：
        // 空 monster 按店铺配置取 baibu，因此落回已存在的 baibu 会话，不新开。
        let s_empty = store
            .start_or_resume(&SessionStart {
                monster: String::new(),
                ..start.clone()
            })
            .unwrap();
        assert_eq!(s_empty.monster, "baibu");
        assert_eq!(s_empty.id, s_other.id);
        assert_eq!(
            SessionRepository::list(&*store, &SessionQuery::default())
                .unwrap()
                .len(),
            2
        );
        close_store(store, dir);
    }
}
