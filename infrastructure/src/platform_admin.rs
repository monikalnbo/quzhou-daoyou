//! 后台总控制端的配置存储（旁路挂接，不改动既有业务仓储）。
//!
//! 这一层只解决「可调项」：模型来源、路由（全局默认 + 每只小妖）、小妖人格、
//! 集中端点、管理员密码、控制层地址。持久化单独开一个 sled 库（`sanguai_admin_db`），
//! 与业务库（`sanguai_db`）互不影响；测试 / 无盘场景用 [`PlatformAdmin::demo`] 纯内存。
//!
//! 安全口径：
//! * API Key **只存在本机**，对外快照一律打码（`sk-****abcd`）；
//! * 管理员密码只存「盐 + 迭代哈希」，校验走常数时间比较；
//! * 写操作逐条进审计（谁 / 做了什么 / 对象 / 何时），审计里不放密钥、不放密码。
//!
//! 审计与配置都在同一把锁里改，写入失败（磁盘满等）时返回错误、内存与磁盘保持一致：
//! 每次变更先落盘、成功后才替换内存值。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::api_contract::{code, ApiError};
use crate::support::{hash_password, new_salt, verify_password};

/// 管理员登录有效期（演示口径：8 小时）。
pub const ADMIN_TOKEN_TTL_MS: i64 = 8 * 60 * 60 * 1000;
/// 审计日志在内存里保留的条数（磁盘同样保留最近 500 条）。
pub const AUDIT_CAP: usize = 500;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 打码：保留前 3 位与后 4 位，中间固定 `****`。空 key 返回空串。
pub fn mask_key(key: &str) -> String {
    let k = key.trim();
    if k.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = k.chars().collect();
    if chars.len() <= 7 {
        return "****".to_string();
    }
    let head: String = chars.iter().take(3).collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

// ================= 模型来源 =================

/// 一个模型来源（OpenAI 兼容协议）。`id` 是稳定标识，路由只引用 id。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ModelSource {
    pub id: String,
    /// 展示名（可以叫「豆包-主力」这类业务名）
    pub name: String,
    pub base_url: String,
    /// 只在本机保存；对外快照一律用 [`mask_key`]
    pub api_key: String,
    /// 实际下发给上游的模型名
    pub model: String,
    /// 模型别名（界面上显示给运营看）
    #[serde(default)]
    pub alias: String,
    /// 计费倍率（相对基准价，仅展示 / 统计用）
    #[serde(default = "one")]
    pub multiplier: f64,
    /// 同时在途请求上限
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    /// 排队上限（0 = 不排队，超并发直接拒绝）
    #[serde(default)]
    pub queue_limit: usize,
    /// 单次请求超时（毫秒）
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    /// 失败重试次数（不含首次）
    #[serde(default)]
    pub retries: u32,
    /// 失败冷却（毫秒）：冷却期内不再打这个来源
    #[serde(default = "default_cooldown")]
    pub cooldown_ms: u64,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn one() -> f64 {
    1.0
}
fn default_concurrency() -> usize {
    4
}
fn default_timeout() -> u64 {
    25_000
}
fn default_cooldown() -> u64 {
    30_000
}
fn yes() -> bool {
    true
}

impl ModelSource {
    /// 对外视图：key 打码，其余原样。
    pub fn masked(&self) -> ModelSource {
        let mut s = self.clone();
        s.api_key = mask_key(&self.api_key);
        s
    }
}

/// 来源 id 归一：去空白、转小写、空白换 `-`（路由 / 小妖配置里引用的是这个值）。
pub fn normalize_id(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

/// 保存时的校验：不合法就整批拒绝（不会出现「存了一半」）。
pub fn validate_sources(sources: &[ModelSource]) -> Result<(), ApiError> {
    if sources.is_empty() {
        return Err(ApiError::bad_request(
            code::BAD_REQUEST,
            "至少要保留一个模型来源",
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for s in sources {
        let id = s.id.trim();
        if id.is_empty() {
            return Err(ApiError::bad_request(code::BAD_REQUEST, "模型来源 id 不能为空"));
        }
        if !seen.insert(id.to_string()) {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                format!("模型来源 id 重复：{id}"),
            ));
        }
        let base = s.base_url.trim();
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                format!("模型来源 {id} 的 base_url 必须以 http:// 或 https:// 开头"),
            ));
        }
        if s.model.trim().is_empty() {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                format!("模型来源 {id} 的模型名不能为空"),
            ));
        }
        if s.concurrency == 0 || s.concurrency > 128 {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                format!("模型来源 {id} 的并发上限必须在 1~128 之间"),
            ));
        }
        if s.timeout_ms < 1_000 || s.timeout_ms > 300_000 {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                format!("模型来源 {id} 的超时必须在 1000~300000 毫秒之间"),
            ));
        }
        if s.retries > 10 {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                format!("模型来源 {id} 的重试次数不能超过 10"),
            ));
        }
        if !(s.multiplier.is_finite()) || s.multiplier < 0.0 || s.multiplier > 100.0 {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                format!("模型来源 {id} 的倍率必须在 0~100 之间"),
            ));
        }
    }
    Ok(())
}

// ================= 路由 / 人格 / 端点 =================

/// 路由：一条全局默认，加上「每只小妖单独指定」。
/// 值为来源 id；空串表示「跟随全局默认」。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RoutingConfig {
    pub default_source: String,
    /// 小妖 id → 模型来源 id（空 = 跟随默认）
    #[serde(default)]
    pub monsters: BTreeMap<String, String>,
}

/// 小妖人格：名字 + 提示词 + 允许使用的模型来源（空 = 不限）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PersonaConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub role: String,
    pub prompt: String,
    /// 这只小妖可选的来源 id 列表；空表示全部已启用来源都可用。
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// 控制层默认地址（与控制层 / start.sh 的默认端口 8650 一致）。
///
/// 唯一来源：首次播种的端点配置、老配置迁移、后台「集中端点」页的预填值都用它。
/// 以前界面把地址放在输入框的 hint 里，值其实是空字符串，用户不改直接保存就被
/// 「启用控制层时必须填写控制层地址」拦下——预填值和保存校验必须是同一份状态。
pub fn default_control_layer_base() -> String {
    "http://127.0.0.1:8650".to_string()
}

/// 集中端点配置：四处客户端 + 控制层，全部由后台一处改。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EndpointConfig {
    pub api_base: String,
    pub support_base: String,
    pub merchant_base: String,
    pub visitor_base: String,
    /// Python 控制层地址（空 = 未接入，走 Rust 原生调用）
    pub control_layer_base: String,
    #[serde(default)]
    pub control_layer_enabled: bool,
    /// 是否由后台自动拉起控制层进程
    #[serde(default)]
    pub control_layer_autostart: bool,
}

/// 控制层对外状态（后台诊断页显示）。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ControlLayerStatus {
    pub enabled: bool,
    pub autostart: bool,
    pub base_url: String,
    /// 最近一次探测结果：ok / unreachable / not_started
    pub state: String,
    pub detail: String,
    pub checked_ms: i64,
}

/// 一次调用的观测记录（后台「实际生效模型」用）。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct CallRecord {
    pub at_ms: i64,
    pub monster: String,
    pub source_id: String,
    pub model: String,
    pub ok: bool,
    pub ms: u64,
    /// 失败原因 / 回退原因（已脱敏，不含 key）
    pub note: String,
    /// native / control_layer
    pub via: String,
}

/// 模型调用统计（内存计数，重启清零；控制层另有自己的持久统计）。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct CallStats {
    pub total: u64,
    pub ok: u64,
    pub failed: u64,
    pub fallback_local: u64,
    pub by_source: BTreeMap<String, u64>,
    pub last: Option<CallRecord>,
}

// ================= 审计 =================

/// 后台审计条目。`AdminAuditEntry` 是给接口层 / 后台窗口用的别名
/// （`api_contract::AdminAuditEntry` 也 re-export 同一个类型）。
pub type AdminAuditEntry = AuditEntry;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub seq: u64,
    pub at_ms: i64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: String,
}

/// 完整配置快照（持久化格式，**含明文 key**，只在磁盘 / 本进程内使用）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AdminConfig {
    pub sources: Vec<ModelSource>,
    pub routing: RoutingConfig,
    pub personas: Vec<PersonaConfig>,
    pub endpoints: EndpointConfig,
    pub password_hash: String,
    pub audit: Vec<AuditEntry>,
    pub audit_seq: u64,
    /// 全链路追踪配置（开关 / 目录 / 容量 / 保留天数 / 脱敏）。
    /// `serde(default)`：老配置文件没有这一节时按默认值补上，不炸。
    #[serde(default)]
    pub traces: crate::trace::TraceConfig,
}

impl AdminConfig {
    fn seed() -> Self {
        let sources = vec![ModelSource {
            id: "default".to_string(),
            name: "默认模型源".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: String::new(),
            model: "gpt-4o-mini".to_string(),
            alias: "GPT-4o mini".to_string(),
            multiplier: 1.0,
            concurrency: 4,
            queue_limit: 8,
            timeout_ms: 25_000,
            retries: 1,
            cooldown_ms: 30_000,
            enabled: true,
        }];
        let routing = RoutingConfig {
            default_source: "default".to_string(),
            monsters: BTreeMap::new(),
        };
        let personas = sanguai_domain::monsters()
            .into_iter()
            .map(|m| PersonaConfig {
                id: m.id.to_string(),
                name: m.name.to_string(),
                role: m.role.to_string(),
                prompt: m.system.to_string(),
                source_ids: Vec::new(),
                enabled: true,
            })
            .collect();
        let port = crate::SERVER_PORT;
        let endpoints = EndpointConfig {
            api_base: format!("http://127.0.0.1:{port}"),
            support_base: format!("http://127.0.0.1:{port}"),
            merchant_base: format!("http://127.0.0.1:{port}"),
            visitor_base: format!("http://127.0.0.1:{port}"),
            control_layer_base: default_control_layer_base(),
            control_layer_enabled: false,
            control_layer_autostart: false,
        };
        Self {
            sources,
            routing,
            personas,
            endpoints,
            password_hash: String::new(),
            audit: Vec::new(),
            audit_seq: 0,
            traces: crate::trace::TraceConfig::default(),
        }
    }
}

// ================= 存储 =================

struct AdminInner {
    cfg: AdminConfig,
    tokens: BTreeMap<String, i64>,
    stats: CallStats,
    /// 控制层探测结果（运行态，不落盘）：(state, detail, checked_ms)
    control: (String, String, i64),
}

/// 后台配置存储。
///
/// `db = None` 时纯内存（测试 / 演示）；`db = Some` 时每次变更先写盘再改内存。
pub struct PlatformAdmin {
    inner: Mutex<AdminInner>,
    db: Option<sled::Db>,
}

impl PlatformAdmin {
    /// 内存版（测试 / 没有磁盘权限的演示）。
    pub fn demo() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(AdminInner {
                cfg: Self::seed_with_password(demo_password()),
                tokens: BTreeMap::new(),
                stats: CallStats::default(),
                control: ("disabled".to_string(), String::new(), 0),
            }),
            db: None,
        })
    }

    /// 磁盘版：读回上次配置；首次启动按「环境变量 → 同目录密码文件 → 演示默认」播种。
    pub fn open(path: std::path::PathBuf, seed_password: Option<String>) -> Arc<Self> {
        let db = sled::open(path).ok();
        let mut cfg = db
            .as_ref()
            .and_then(|d| d.get("admin_config").ok().flatten())
            .and_then(|v| serde_json::from_slice::<AdminConfig>(&v).ok())
            .unwrap_or_else(|| Self::seed_with_password(seed_password.clone().unwrap_or_else(demo_password)));
        if cfg.password_hash.is_empty() {
            cfg.password_hash = hash_password(&seed_password.unwrap_or_else(demo_password));
        }
        // 老配置里控制层地址可能是空串（那时界面只把默认地址画在 hint 里）。
        // 读盘时补成默认地址，否则用户一启用控制层就撞校验。
        if cfg.endpoints.control_layer_base.trim().is_empty() {
            cfg.endpoints.control_layer_base = default_control_layer_base();
        }
        let store = Arc::new(Self {
            inner: Mutex::new(AdminInner {
                cfg,
                tokens: BTreeMap::new(),
                stats: CallStats::default(),
                control: ("unknown".to_string(), String::new(), 0),
            }),
            db,
        });
        let _ = store.persist();
        store
    }

    fn seed_with_password(password: String) -> AdminConfig {
        let mut cfg = AdminConfig::seed();
        cfg.password_hash = hash_password(&password);
        cfg
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, AdminInner>, ApiError> {
        self.inner
            .lock()
            .map_err(|_| ApiError::internal("后台配置锁失败"))
    }

    /// 把当前内存配置整体写盘（调用方已改内存，写盘失败返回错误）。
    fn persist(&self) -> Result<(), ApiError> {
        if let Some(db) = &self.db {
            let bytes = {
                let g = self.lock()?;
                serde_json::to_vec(&g.cfg)
                    .map_err(|e| ApiError::internal(format!("后台配置序列化失败：{e}")))?
            };
            db.insert("admin_config", bytes)
                .map_err(|e| ApiError::internal(format!("后台配置写盘失败：{e}")))?;
            db.flush()
                .map_err(|e| ApiError::internal(format!("后台配置刷盘失败：{e}")))?;
        }
        Ok(())
    }

    fn with_write<T>(
        &self,
        actor: &str,
        action: &str,
        target: &str,
        detail: String,
        apply: impl FnOnce(&mut AdminConfig) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let mut g = self.lock()?;
        let mut next = g.cfg.clone();
        let out = apply(&mut next)?;
        g.cfg.audit_seq += 1;
        let seq = g.cfg.audit_seq;
        next.audit_seq = seq;
        next.audit.push(AuditEntry {
            seq,
            at_ms: now_ms(),
            actor: actor.to_string(),
            action: action.to_string(),
            target: target.to_string(),
            detail,
        });
        if next.audit.len() > AUDIT_CAP {
            let drop = next.audit.len() - AUDIT_CAP;
            next.audit.drain(0..drop);
        }
        // 先写盘（用 next），成功后才替换内存。
        if let Some(db) = &self.db {
            let bytes = serde_json::to_vec(&next)
                .map_err(|e| ApiError::internal(format!("后台配置序列化失败：{e}")))?;
            db.insert("admin_config", bytes)
                .map_err(|e| ApiError::internal(format!("后台配置写盘失败：{e}")))?;
            db.flush()
                .map_err(|e| ApiError::internal(format!("后台配置刷盘失败：{e}")))?;
        }
        g.cfg = next;
        Ok(out)
    }

    /// 不改配置、只追加审计（用于「登录」「调用失败」等观测）。
    pub fn audit(&self, actor: &str, action: &str, target: &str, detail: impl Into<String>) {
        if let Err(e) = self.with_write(actor, action, target, detail.into(), |_| Ok(())) {
            crate::applog::warn("后台", format!("审计写入失败：{}", e.message));
        }
    }

    // ---------- 读 ----------

    pub fn sources(&self) -> Vec<ModelSource> {
        self.inner
            .lock()
            .map(|g| g.cfg.sources.clone())
            .unwrap_or_default()
    }

    /// 对外快照（key 打码）。
    pub fn sources_masked(&self) -> Vec<ModelSource> {
        self.sources().iter().map(|s| s.masked()).collect()
    }

    pub fn routing(&self) -> RoutingConfig {
        self.inner
            .lock()
            .map(|g| g.cfg.routing.clone())
            .unwrap_or_else(|_| AdminConfig::seed().routing)
    }

    pub fn personas(&self) -> Vec<PersonaConfig> {
        self.inner
            .lock()
            .map(|g| g.cfg.personas.clone())
            .unwrap_or_default()
    }

    pub fn endpoints(&self) -> EndpointConfig {
        self.inner
            .lock()
            .map(|g| g.cfg.endpoints.clone())
            .unwrap_or_else(|_| AdminConfig::seed().endpoints)
    }

    pub fn traces(&self) -> crate::trace::TraceConfig {
        self.inner
            .lock()
            .map(|g| g.cfg.traces.clone())
            .unwrap_or_default()
    }

    /// 保存追踪配置（后台界面）：先写盘再换内存，并同步到运行中的 TraceStore。
    pub fn save_traces(
        &self,
        actor: &str,
        cfg: crate::trace::TraceConfig,
    ) -> Result<crate::trace::TraceConfig, ApiError> {
        let detail = format!(
            "enabled={} dir={} max_file={}MB retention={}天 redact={} limit={} archive_dir={} keep={} archive_max={}MB every={}h disk_alert={}",
            cfg.enabled,
            if cfg.dir.trim().is_empty() { "默认" } else { cfg.dir.as_str() },
            cfg.max_file_bytes / (1024 * 1024),
            cfg.retention_days,
            cfg.redact,
            cfg.memory_limit,
            if cfg.archive_dir.trim().is_empty() { "默认 archive/" } else { cfg.archive_dir.as_str() },
            cfg.archive_keep_level.as_str(),
            cfg.archive_max_bytes / (1024 * 1024),
            cfg.prune_every_hours,
            cfg.disk_alert
        );
        let saved = cfg.clone();
        self.with_write(actor, "traces.save", "traces", detail, move |next| {
            next.traces = cfg;
            Ok(())
        })?;
        Ok(saved)
    }

    pub fn stats(&self) -> CallStats {
        self.inner
            .lock()
            .map(|g| g.stats.clone())
            .unwrap_or_default()
    }

    pub fn audit_tail(&self, limit: usize) -> Vec<AuditEntry> {
        let limit = limit.clamp(1, AUDIT_CAP);
        self.inner
            .lock()
            .map(|g| {
                let v = &g.cfg.audit;
                v[v.len().saturating_sub(limit)..].to_vec()
            })
            .unwrap_or_default()
    }

    pub fn export_json(&self) -> String {
        let cfg = self
            .inner
            .lock()
            .map(|g| g.cfg.clone())
            .unwrap_or_else(|_| AdminConfig::seed());
        // 导出仍打码：导出的文件要能贴给别人看，不能带 key 出去。
        let out = serde_json::json!({
            "sources": cfg.sources.iter().map(|s| s.masked()).collect::<Vec<_>>(),
            "routing": cfg.routing,
            "personas": cfg.personas,
            "endpoints": cfg.endpoints,
        });
        serde_json::to_string_pretty(&out).unwrap_or_default()
    }

    // ---------- 写 ----------

    /// 保存整批模型来源。空 key 表示「沿用原 key」（界面只显示打码值）。
    pub fn save_sources(&self, actor: &str, mut sources: Vec<ModelSource>) -> Result<Vec<ModelSource>, ApiError> {
        let old = self.sources();
        for s in sources.iter_mut() {
            s.id = normalize_id(&s.id);
            if mask_key(&s.api_key) == s.api_key || s.api_key.trim().is_empty() || s.api_key.contains("****") {
                if let Some(prev) = old.iter().find(|p| p.id == s.id) {
                    s.api_key = prev.api_key.clone();
                } else if s.api_key.contains("****") {
                    return Err(ApiError::bad_request(
                        code::BAD_REQUEST,
                        format!("新增来源 {} 必须填写完整 API Key", s.id),
                    ));
                }
            }
        }
        validate_sources(&sources)?;
        let detail = format!(
            "共 {} 个来源：{}",
            sources.len(),
            sources
                .iter()
                .map(|s| format!("{}({}/{})", s.id, s.model, if s.enabled { "启用" } else { "停用" }))
                .collect::<Vec<_>>()
                .join("，")
        );
        self.with_write(actor, "models.save", "model_sources", detail, |cfg| {
            cfg.sources = sources.clone();
            Ok(())
        })?;
        Ok(self.sources_masked())
    }

    /// JSON 导入：先解析 + 校验，出错不改任何线上值。
    pub fn import_json(&self, actor: &str, raw: &str) -> Result<Vec<ModelSource>, ApiError> {
        #[derive(Deserialize)]
        struct ImportDoc {
            sources: Vec<ModelSource>,
        }
        let doc: ImportDoc = serde_json::from_str(raw).map_err(|e| {
            ApiError::bad_request(code::BAD_REQUEST, format!("JSON 解析失败，线上配置未改动：{e}"))
        })?;
        if let Err(e) = validate_sources(&doc.sources) {
            return Err(ApiError::bad_request(
                e.code,
                format!("{}（线上配置未改动）", e.message),
            ));
        }
        self.save_sources(actor, doc.sources)
    }

    pub fn set_routing(&self, actor: &str, routing: RoutingConfig) -> Result<RoutingConfig, ApiError> {
        let sources = self.sources();
        if !sources
            .iter()
            .any(|s| s.id == routing.default_source && s.enabled)
        {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                format!("默认来源不存在或已停用：{}", routing.default_source),
            ));
        }
        for (m, sid) in &routing.monsters {
            if sid.trim().is_empty() {
                continue;
            }
            if !sources.iter().any(|s| &s.id == sid) {
                return Err(ApiError::bad_request(
                    code::BAD_REQUEST,
                    format!("小妖 {m} 指定的来源不存在：{sid}"),
                ));
            }
        }
        let detail = format!(
            "默认={}；单独指定={:?}",
            routing.default_source, routing.monsters
        );
        self.with_write(actor, "routing.save", "routing", detail, |cfg| {
            cfg.routing = routing.clone();
            Ok(())
        })?;
        Ok(self.routing())
    }

    pub fn set_personas(&self, actor: &str, personas: Vec<PersonaConfig>) -> Result<Vec<PersonaConfig>, ApiError> {
        if personas.is_empty() {
            return Err(ApiError::bad_request(code::BAD_REQUEST, "至少要保留一只小妖"));
        }
        let source_ids: std::collections::BTreeSet<String> =
            self.sources().into_iter().map(|s| s.id).collect();
        for p in &personas {
            if p.id.trim().is_empty() || p.name.trim().is_empty() {
                return Err(ApiError::bad_request(code::BAD_REQUEST, "小妖 id / 名字不能为空"));
            }
            if p.prompt.trim().is_empty() {
                return Err(ApiError::bad_request(
                    code::BAD_REQUEST,
                    format!("小妖 {} 的提示词不能为空", p.id),
                ));
            }
            for sid in &p.source_ids {
                if !source_ids.contains(sid) {
                    return Err(ApiError::bad_request(
                        code::BAD_REQUEST,
                        format!("小妖 {} 指定的来源不存在：{sid}", p.id),
                    ));
                }
            }
        }
        let detail = personas
            .iter()
            .map(|p| format!("{}={}字", p.id, p.prompt.chars().count()))
            .collect::<Vec<_>>()
            .join("，");
        self.with_write(actor, "personas.save", "personas", detail, |cfg| {
            cfg.personas = personas.clone();
            Ok(())
        })?;
        Ok(self.personas())
    }

    pub fn set_endpoints(&self, actor: &str, mut endpoints: EndpointConfig) -> Result<EndpointConfig, ApiError> {
        for (name, value) in [
            ("api_base", &endpoints.api_base),
            ("support_base", &endpoints.support_base),
            ("merchant_base", &endpoints.merchant_base),
            ("visitor_base", &endpoints.visitor_base),
        ] {
            if !(value.trim().starts_with("http://") || value.trim().starts_with("https://")) {
                return Err(ApiError::bad_request(
                    code::BAD_REQUEST,
                    format!("{name} 必须以 http:// 或 https:// 开头"),
                ));
            }
        }
        // 控制层地址两边空白去掉再存：界面回显与探测都按存下来的值走。
        endpoints.control_layer_base = endpoints.control_layer_base.trim().to_string();
        if endpoints.control_layer_enabled {
            let base = endpoints.control_layer_base.as_str();
            if !(base.starts_with("http://") || base.starts_with("https://")) {
                return Err(ApiError::bad_request(
                    code::BAD_REQUEST,
                    "启用控制层时必须填写控制层地址（http:// 开头）",
                ));
            }
        }
        let detail = format!(
            "api={} control={} enabled={}",
            endpoints.api_base, endpoints.control_layer_base, endpoints.control_layer_enabled
        );
        self.with_write(actor, "endpoints.save", "endpoints", detail, |cfg| {
            cfg.endpoints = endpoints.clone();
            Ok(())
        })?;
        Ok(self.endpoints())
    }

    /// 管理员登录：成功发一个随机 token（内存，重启失效）。
    pub fn login(&self, username: &str, password: &str) -> Result<(String, i64), ApiError> {
        if username.trim() != ADMIN_USER {
            return Err(ApiError::unauthorized(code::UNAUTHORIZED, "管理员账号或密码不正确"));
        }
        let stored = {
            let g = self.lock()?;
            g.cfg.password_hash.clone()
        };
        if !verify_password(&stored, password) {
            self.audit("admin", "admin.login_failed", "admin", "密码不正确");
            return Err(ApiError::unauthorized(code::UNAUTHORIZED, "管理员账号或密码不正确"));
        }
        let token = random_token();
        let expires = now_ms() + ADMIN_TOKEN_TTL_MS;
        self.lock()?.tokens.insert(token.clone(), expires);
        self.audit("admin", "admin.login", "admin", "登录成功");
        Ok((token, expires))
    }

    pub fn verify_token(&self, token: &str) -> Option<String> {
        let t = token.trim();
        if t.is_empty() {
            return None;
        }
        let g = self.inner.lock().ok()?;
        match g.tokens.get(t) {
            Some(exp) if *exp > now_ms() => Some(ADMIN_USER.to_string()),
            _ => None,
        }
    }

    pub fn logout(&self, token: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.tokens.remove(token.trim());
        }
    }

    /// 改管理员密码：先验旧密码，再存新哈希；新密码至少 6 位。
    pub fn change_password(&self, actor: &str, old: &str, new: &str) -> Result<(), ApiError> {
        if new.chars().count() < 6 {
            return Err(ApiError::bad_request(code::BAD_REQUEST, "新密码至少 6 位"));
        }
        {
            let g = self.lock()?;
            if !verify_password(&g.cfg.password_hash, old) {
                return Err(ApiError::unauthorized(code::UNAUTHORIZED, "原密码不正确"));
            }
        }
        let hash = hash_password(new);
        self.with_write(actor, "admin.password", "admin", "管理员密码已修改".to_string(), |cfg| {
            cfg.password_hash = hash;
            Ok(())
        })?;
        // 改密后旧 token 全部失效，必须重新登录。
        self.lock()?.tokens.clear();
        Ok(())
    }

    /// 管理员密码哈希（**只在服务端内部用**：游客端退出要输入的就是这个密码）。
    /// 不对外暴露明文，也不通过接口下发；锁失败时返回 `None`。
    pub fn password_hash(&self) -> Option<String> {
        let g = self.inner.lock().ok()?;
        if g.cfg.password_hash.is_empty() {
            None
        } else {
            Some(g.cfg.password_hash.clone())
        }
    }

    /// 后台配置库句柄（真实部署时给退出密码校验等旁路配置用）。
    pub fn db(&self) -> Option<sled::Db> {
        self.db.clone()
    }

    pub fn check_password(&self, password: &str) -> Result<bool, ApiError> {
        let g = self.lock()?;
        Ok(verify_password(&g.cfg.password_hash, password))
    }

    // ---------- 路由解析（Rust 侧界面显示同一套规则；真正调用由控制层执行） ----------

    /// 解析某只小妖实际生效的来源：小妖单独指定 > 全局默认；跳过停用来源。
    /// 找不到可用来源返回 `None`。
    pub fn resolve_source(&self, monster_id: &str) -> Option<ModelSource> {
        let _ = monster_id;
        let g = self.inner.lock().ok()?;
        let enabled: Vec<&ModelSource> = g.cfg.sources.iter().filter(|s| s.enabled).collect();
        let by_id = |id: &str| enabled.iter().copied().find(|s| s.id == id).cloned();
        let want = g
            .cfg
            .routing
            .monsters
            .get(monster_id)
            .map(|s| s.as_str())
            .unwrap_or("");
        let want: &str = if monster_id.is_empty() { "" } else { want };
        if !want.is_empty() {
            if let Some(s) = by_id(want) {
                return Some(s);
            }
        }
        by_id(&g.cfg.routing.default_source)
            .or_else(|| enabled.first().map(|s| (*s).clone()))
    }

    /// 按提示词反查小妖 id（应用层只把 system 文本交给网关，这里用配置里的人格反查）。
    pub fn monster_for_prompt(&self, system: &str) -> Option<String> {
        let g = self.inner.lock().ok()?;
        g.cfg
            .personas
            .iter()
            .find(|p| p.enabled && p.prompt.trim() == system.trim())
            .map(|p| p.id.clone())
            .or_else(|| {
                sanguai_domain::monsters()
                    .into_iter()
                    .find(|m| m.system.trim() == system.trim())
                    .map(|m| m.id.to_string())
            })
    }

    /// 某只小妖的人格（覆盖默认拼装）。
    pub fn persona(&self, monster_id: &str) -> Option<PersonaConfig> {
        let g = self.inner.lock().ok()?;
        g.cfg
            .personas
            .iter()
            .find(|p| p.enabled && p.id == monster_id)
            .cloned()
    }

    /// 记一次调用（内存统计；不落盘，避免高频写磁盘）。
    pub fn note_call(&self, rec: CallRecord) {
        if let Ok(mut g) = self.inner.lock() {
            g.stats.total += 1;
            if rec.ok {
                g.stats.ok += 1;
            } else {
                g.stats.failed += 1;
            }
            if rec.source_id == "local-fallback" {
                g.stats.fallback_local += 1;
            }
            if !rec.source_id.is_empty() {
                *g.stats.by_source.entry(rec.source_id.clone()).or_insert(0) += 1;
            }
            g.stats.last = Some(rec);
        }
    }

    pub fn set_control_state(&self, state: &str, detail: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.control = (state.to_string(), detail.to_string(), now_ms());
        }
    }

    pub fn control_status(&self) -> ControlLayerStatus {
        let ep = self.endpoints();
        let (state, detail, checked) = self
            .inner
            .lock()
            .map(|g| g.control.clone())
            .unwrap_or_else(|_| ("unknown".to_string(), String::new(), 0));
        ControlLayerStatus {
            enabled: ep.control_layer_enabled,
            autostart: ep.control_layer_autostart,
            base_url: ep.control_layer_base,
            state: if !ep.control_layer_enabled {
                "disabled".to_string()
            } else if state == "disabled" {
                "unknown".to_string()
            } else {
                state
            },
            detail,
            checked_ms: checked,
        }
    }
}

/// 管理员账号名（固定 `admin`；密码才是配置项）。
pub const ADMIN_USER: &str = "admin";

/// 演示默认密码：仅当环境变量 `SANGUAI_ADMIN_PASSWORD` 与同目录密码文件都没有时才用，
/// 启动日志 / 后台界面都会明确提示「这是演示默认值」。
pub fn demo_password() -> String {
    if let Some(p) = std::env::var("SANGUAI_ADMIN_PASSWORD")
        .ok()
        .filter(|s| s.chars().count() >= 6)
    {
        return p;
    }
    if let Some(p) = read_password_file() {
        return p;
    }
    "admin123".to_string()
}

/// 密码文件候选：可执行文件同目录，然后是当前工作目录。文件名固定 `admin_password.txt`，
/// 第一行非空内容即密码（至少 6 个字符）。
fn read_password_file() -> Option<String> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("admin_password.txt"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("admin_password.txt"));
    }
    candidates
        .into_iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| text.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string))
        .filter(|s| s.chars().count() >= 6)
}

fn random_token() -> String {
    let salt = new_salt();
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update(now_ms().to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn admin() -> Arc<PlatformAdmin> {
        PlatformAdmin::demo()
    }

    #[test]
    fn mask_keeps_only_edges() {
        assert_eq!(mask_key("sk-abcdefgh1234"), "sk-****1234");
        assert_eq!(mask_key("short"), "****");
        assert_eq!(mask_key(""), "");
    }

    #[test]
    fn demo_login_and_password_change() {
        let a = admin();
        assert!(a.login("admin", "wrong").is_err());
        let (token, _) = a.login("admin", "admin123").unwrap();
        assert!(a.verify_token(&token).is_some());
        assert!(a.change_password("admin", "admin123", "newpass1").is_ok());
        // 改密后旧 token 失效
        assert!(a.verify_token(&token).is_none());
        assert!(a.check_password("newpass1").unwrap());
    }

    #[test]
    fn invalid_json_import_does_not_touch_live_config() {
        let a = admin();
        let before = a.sources();
        assert!(a.import_json("admin", "{not json").is_err());
        assert_eq!(a.sources(), before);
        // 合法结构但非法的 base_url：同样整批拒绝
        let bad = r#"{"sources":[{"id":"x","name":"x","base_url":"ftp://x","api_key":"k","model":"m"}]}"#;
        assert!(a.import_json("admin", bad).is_err());
        assert_eq!(a.sources(), before);
    }

    #[test]
    fn masked_key_is_preserved_on_save() {
        let a = admin();
        let mut list = a.sources();
        list[0].api_key = "sk-secret-123456".to_string();
        a.save_sources("admin", list.clone()).unwrap();
        let mut round = a.sources_masked();
        assert_eq!(round[0].api_key, "sk-****3456");
        // 界面回存打码值：必须保留原 key
        a.save_sources("admin", round.clone()).unwrap();
        assert_eq!(a.sources()[0].api_key, "sk-secret-123456");
        // 新来源用打码值必须被拒绝
        round.push(ModelSource {
            id: "new".to_string(),
            api_key: "sk-****9999".to_string(),
            ..list[0].clone()
        });
        assert!(a.save_sources("admin", round).is_err());
    }

    #[test]
    fn endpoints_seed_fills_default_control_base() {
        let a = admin();
        assert_eq!(a.endpoints().control_layer_base, default_control_layer_base());
    }

    #[test]
    fn endpoints_untouched_save_succeeds_and_roundtrips() {
        // 界面打开时拿到的就是已保存的配置；用户只勾「启用控制层」不改地址，
        // 直接保存必须成功（预填值与保存校验是同一份状态）。
        let a = admin();
        let mut ep = a.endpoints();
        assert_eq!(ep.control_layer_base, "http://127.0.0.1:8650");
        ep.control_layer_enabled = true;
        let saved = a.set_endpoints("admin", ep.clone()).unwrap();
        assert!(saved.control_layer_enabled);
        assert_eq!(saved.control_layer_base, "http://127.0.0.1:8650");
        assert_eq!(a.endpoints(), saved);
    }

    #[test]
    fn endpoints_disabled_keeps_custom_base() {
        // 控制层关着时允许留空或自定义地址，不能被默认值覆盖。
        let a = admin();
        let mut ep = a.endpoints();
        ep.control_layer_base = "  http://10.0.0.5:8651  ".to_string();
        let saved = a.set_endpoints("admin", ep).unwrap();
        assert_eq!(saved.control_layer_base, "http://10.0.0.5:8651");
    }

    #[test]
    fn open_migrates_empty_control_base() {
        // 老配置里控制层地址是空串：读盘后补默认值，否则一启用就撞校验。
        let dir = std::env::temp_dir().join(format!(
            "sanguai-admin-migrate-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut old = AdminConfig::seed();
        old.endpoints.control_layer_base = String::new();
        {
            let db = sled::open(&dir).unwrap();
            db.insert("admin_config", serde_json::to_vec(&old).unwrap()).unwrap();
            db.flush().unwrap();
        }
        let a = PlatformAdmin::open(dir.clone(), Some("admin123".to_string()));
        assert_eq!(a.endpoints().control_layer_base, default_control_layer_base());
        drop(a);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn routing_prefers_monster_then_default() {
        let a = admin();
        let mut list = a.sources();
        let mut second = list[0].clone();
        second.id = "night".to_string();
        second.name = "夜班模型".to_string();
        list.push(second);
        a.save_sources("admin", list).unwrap();
        // 默认=default，单独给 yaguai 指 night
        let routing = RoutingConfig {
            default_source: "default".to_string(),
            monsters: BTreeMap::from([("yaguai".to_string(), "night".to_string())]),
        };
        a.set_routing("admin", routing).unwrap();
        assert_eq!(a.resolve_source("yaguai").unwrap().id, "night");
        assert_eq!(a.resolve_source("dujiao").unwrap().id, "default");
    }

    #[test]
    fn audit_records_no_plaintext_keys() {
        let a = admin();
        let mut list = a.sources();
        list[0].api_key = "sk-super-secret".to_string();
        a.save_sources("admin", list).unwrap();
        let audit = a.audit_tail(10);
        assert!(!audit.is_empty());
        let dump = serde_json::to_string(&audit).unwrap();
        assert!(!dump.contains("sk-super-secret"));
        assert!(dump.contains("models.save"));
    }
}
