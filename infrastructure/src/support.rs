//! 客服上下文（16~21 项）：账号 / token / 会话状态机 / 抢单互斥 / 回复投递。
//!
//! 设计要点（全部为**旁路新增**，不改动既有 domain/application 业务逻辑）：
//! * 密码用成熟哈希库（`sha2`）做加盐 PBKDF2 风格迭代，**绝不明文落库、绝不进日志**。
//! * token 是进程内不透明随机串（32 字节 hex），只看内存表，登出即失效。
//! * 会话状态机唯一真源在 [`crate::api_contract::SessionState`]，这里只管存储与并发。
//! * 抢单互斥：所有状态读改都在**同一把锁**里完成（条件更新语义），
//!   两个客服并发抢同一会话，只有一个能拿到 `human`。
//! * 客服掉线 / 接单超时：`reap_offline` 把 `human` 且客服不在线的会话退回
//!   `waiting_human`（不卡死）。演示里还提供显式接口主动触发。
//!
//! 存储：默认内存（演示 / 单测）；服务端通过 [`SupportStore::open_db`] 接上
//! 已有的 sled 库后，账号、token、会话状态机、回复、额度、订单、商家选择与
//! 工单队列全部落盘——**每次写操作在返回成功前同步写库并 flush**，
//! 重启后从同一个库回灌，客户端拿到成功即代表数据可读。

use crate::api_contract::{
    code, ApiError, HandoffTicket, OrderState, OrderView, PlanView, QuotaView, SessionState,
    SupportLoginRequest, SupportLoginResponse, SupportPendingItem, SupportReplyResponse,
    SupportSessionView,
};
use crate::{db_put_json, db_get_json};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

/// 接单后多久没有活动就视为超时（毫秒）。超时后自动回 `waiting_human`。
pub const CLAIM_TIMEOUT_MS: i64 = 5 * 60 * 1000;

/// 最近一条消息摘要最多保留的字数。
pub const SUMMARY_MAX_CHARS: usize = 40;

/// 密码哈希迭代次数。演示机器上单次登录 < 50ms，足够挡住暴力枚举的廉价尝试。
pub const PBKDF2_ROUNDS: u32 = 20_000;

// ================= 密码哈希（成熟库 sha2） =================

/// 生成随机盐（16 字节 hex）。不依赖系统随机源：时间和进程号混合，
/// 盐只用于「同密码不同哈希」，不承担密钥强度。
pub fn new_salt() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u128)
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) as u128;
    let pid = std::process::id() as u128;
    let mut x = nanos
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(seq << 64)
        .wrapping_add(pid);
    let mut out = String::with_capacity(32);
    for _ in 0..2 {
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 29;
        out.push_str(&format!("{:016x}", (x & 0xFFFF_FFFF_FFFF_FFFF) as u64));
    }
    out
}

fn digest(salt: &str, password: &str, rounds: u32) -> String {
    use sha2::{Digest, Sha256};
    let mut material = format!("{salt}:{password}").into_bytes();
    let mut h = Sha256::digest(&material);
    for _ in 1..rounds {
        let mut d = Sha256::new();
        d.update(h);
        d.update(&material);
        h = d.finalize();
    }
    material.clear();
    let hex: String = h.iter().map(|b| format!("{b:02x}")).collect();
    hex
}

/// 计算「盐 + 迭代哈希」的存储形态：`pbkdf2-sha256$<rounds>$<salt>$<hex>`。
/// 解析方只看这个字符串，不接触明文。
pub fn hash_password(password: &str) -> String {
    hash_password_with(password, &new_salt(), PBKDF2_ROUNDS)
}

/// 可指定盐 / 轮数（单测用固定参数，保证确定性）。
pub fn hash_password_with(password: &str, salt: &str, rounds: u32) -> String {
    format!("pbkdf2-sha256${rounds}${salt}${}", digest(salt, password, rounds))
}

/// 校验密码：常数时间比较（长度不同直接 false，但不会提前泄露前缀）。
pub fn verify_password(stored: &str, password: &str) -> bool {
    let mut parts = stored.split('$');
    let scheme = parts.next().unwrap_or("");
    let rounds: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let salt = parts.next().unwrap_or("");
    let want = parts.next().unwrap_or("");
    if scheme != "pbkdf2-sha256" || rounds == 0 || salt.is_empty() || want.is_empty() {
        return false;
    }
    let got = digest(salt, password, rounds);
    if got.len() != want.len() {
        return false;
    }
    // 逐字节异或累加：不因第一位不同就 return。
    let mut diff = 0u8;
    for (a, b) in got.as_bytes().iter().zip(want.as_bytes()) {
        diff |= a ^ b;
    }
    diff == 0
}

// ================= 账号 =================

/// 内置客服账号（演示用）。密码只在**启动时**算一次哈希，明文不进任何日志 / 响应。
pub const DEMO_SUPPORT_USER: &str = "kefu";
/// 演示密码。仅在文档与演示启动脚本里出现；上线前必须改成真实账号体系。
pub const DEMO_SUPPORT_PASSWORD: &str = "sanxiao123";

#[derive(Clone, Serialize, Deserialize)]
struct Account {
    username: String,
    display_name: String,
    password_hash: String,
}

/// 客服账号表：用户名 → 账号。密码哈希在构造时算好。
pub struct Accounts {
    by_name: HashMap<String, Account>,
    /// 未知用户名也跑一次哈希校验，避免「账号不存在」比「密码错」快得多（时序侧信道）。
    dummy_hash: String,
}

impl Accounts {
    pub fn demo() -> Self {
        let mut by_name = HashMap::new();
        let acct = Account {
            username: DEMO_SUPPORT_USER.to_string(),
            display_name: "演示客服".to_string(),
            password_hash: hash_password(DEMO_SUPPORT_PASSWORD),
        };
        by_name.insert(acct.username.clone(), acct);
        Self {
            by_name,
            dummy_hash: hash_password("dummy-not-a-real-password"),
        }
    }

    /// 用给定的（用户名，密码哈希）构造（单测 / 后续真实账号体系用）。
    pub fn from_hashes(items: impl IntoIterator<Item = (String, String, String)>) -> Self {
        let mut by_name = HashMap::new();
        for (username, display_name, password_hash) in items {
            by_name.insert(
                username.clone(),
                Account {
                    username,
                    display_name,
                    password_hash,
                },
            );
        }
        Self {
            by_name,
            dummy_hash: hash_password("dummy-not-a-real-password"),
        }
    }

    /// 校验登录。失败统一 [`code::SUPPORT_LOGIN_FAILED`]（不区分账号不存在 / 密码错）。
    pub fn authenticate(&self, req: &SupportLoginRequest) -> Result<AccountView, ApiError> {
        let username = req.username.trim();
        match self.by_name.get(username) {
            Some(a) => {
                if verify_password(&a.password_hash, &req.password) {
                    Ok(AccountView {
                        username: a.username.clone(),
                        display_name: a.display_name.clone(),
                    })
                } else {
                    Err(ApiError::unauthorized(
                        code::SUPPORT_LOGIN_FAILED,
                        "账号或密码不正确",
                    ))
                }
            }
            None => {
                // 仍然算一次（结果丢弃），把耗时拉平。
                let _ = verify_password(&self.dummy_hash, &req.password);
                Err(ApiError::unauthorized(
                    code::SUPPORT_LOGIN_FAILED,
                    "账号或密码不正确",
                ))
            }
        }
    }

    pub fn exists(&self, username: &str) -> bool {
        self.by_name.contains_key(username)
    }
}

/// 登录成功后的账号视图（不含任何哈希 / 明文）。
#[derive(Clone)]
pub struct AccountView {
    pub username: String,
    pub display_name: String,
}

// ================= 会话 =================

/// 一条人工会话（内存态）。
#[derive(Clone)]
#[derive(Serialize, Deserialize)]
struct SupportSession {
    session_id: String,
    state: SessionState,
    shop_id: String,
    visitor_pseudo: String,
    ticket_id: String,
    /// 当前接单客服用户名；`waiting_human` / `closed` 时清空。
    assigned_to: Option<String>,
    /// 进入 waiting_human 的时刻（算等待时长 / 超时）。
    queued_ms: i64,
    /// 接单时刻（算接单超时）。
    claimed_ms: i64,
    /// 客服最近一次操作时刻（回复也算活动）。
    last_activity_ms: i64,
    created_ms: i64,
    updated_ms: i64,
    last_message_summary: String,
    /// 客服回复（游客端增量拉取）。
    replies: Vec<SupportReplyResponse>,
    /// 游客消息（占位 / 来自 chat 端点时可追加摘要用）。
    _visitor_messages: Vec<String>,
}

fn next_seq(replies: &[SupportReplyResponse]) -> u64 {
    replies.last().map(|r| r.seq + 1).unwrap_or(1)
}

fn summary_of(text: &str) -> String {
    let t = text.trim().replace(['\n', '\r'], " ");
    if t.chars().count() <= SUMMARY_MAX_CHARS {
        t
    } else {
        let mut s: String = t.chars().take(SUMMARY_MAX_CHARS).collect();
        s.push('…');
        s
    }
}

/// 会话状态机错误：带确定错误码。
fn illegal(from: SessionState, to: SessionState) -> ApiError {
    SessionState::illegal(from, to)
}

/// 客服上下文存储。
///
/// * `db: None` —— 纯内存（演示 / 单测）。
/// * `db: Some(..)` —— 与服务端同一个 sled 库；**所有写操作在返回成功前落库并 flush**，
///   启动时从库里回灌 token / 会话 / 回复（账号表本身是启动时从库读的，见 [`Self::open_db`]）。
pub struct SupportStore {
    accounts: Accounts,
    inner: Mutex<SupportInner>,
    db: Option<sled::Db>,
}

struct SupportInner {
    /// token → 用户名（登出即删）。
    tokens: HashMap<String, String>,
    /// token 签发时刻（毫秒），用于展示 / 过期。
    token_issued: HashMap<String, i64>,
    /// session_id → 会话。
    sessions: HashMap<String, SupportSession>,
    /// session_id 的插入顺序（待接待排序稳定用）。
    order: Vec<String>,
}

/// 客服存储的键前缀（与服务端平台库共用一个 sled 库，按前缀分区）。
pub const K_ACCOUNT: &str = "svc_acct:";
/// token 签发记录：`svc_issued:<token>` → `(用户名, 签发时刻)`。
pub const K_ISSUED: &str = "svc_issued:";
pub const K_SESSION: &str = "svc_sess:";
/// 会话插入顺序（一个 JSON 数组，待接待排序稳定用）。
pub const K_ORDER: &str = "svc_order";

/// token 有效期（演示口径 12 小时）。
pub const TOKEN_TTL_MS: i64 = 12 * 60 * 60 * 1000;

fn now_ms() -> i64 {
    sanguai_domain::now_ms()
}

fn new_token() -> String {
    // 32 字节 = 64 hex。混入时间 / 进程 / 计数器 + sha256 展开。
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let seed = format!(
        "{}:{}:{}:{}",
        now_ms(),
        std::process::id(),
        n,
        new_salt()
    );
    use sha2::{Digest, Sha256};
    let a = Sha256::digest(seed.as_bytes());
    let b = Sha256::digest(&a);
    let mut out = String::with_capacity(64);
    for byte in a.iter().chain(b.iter()) {
        out.push_str(&format!("{byte:02x}"));
    }
    out.truncate(64);
    out
}

impl SupportStore {
    pub fn new(accounts: Accounts) -> Self {
        Self {
            accounts,
            inner: Mutex::new(SupportInner {
                tokens: HashMap::new(),
                token_issued: HashMap::new(),
                sessions: HashMap::new(),
                order: Vec::new(),
            }),
            db: None,
        }
    }

    pub fn demo() -> Self {
        Self::new(Accounts::demo())
    }

    /// 接上服务端平台库：账号、token、会话从库里回灌；写操作同步落库。
    ///
    /// 账号表：库里没有 `svc_acct:*` 时，把传进来的 `seed`（演示账号）**写进去**
    /// 作为基线，以后改号 / 加号都改库，不靠代码里写死。
    pub fn open_db(db: sled::Db, seed: Accounts) -> Self {
        let mut stored: Vec<Account> = Vec::new();
        for item in db.scan_prefix(K_ACCOUNT) {
            let Ok((_, v)) = item else { continue };
            if let Ok(a) = serde_json::from_slice::<Account>(&v) {
                stored.push(a);
            }
        }
        let accounts = if stored.is_empty() {
            for item in seed.by_name.values() {
                db_put_json(&db, &format!("{K_ACCOUNT}{}", item.username), item);
            }
            seed
        } else {
            Accounts::from_hashes(stored.into_iter().map(|a| {
                (a.username, a.display_name, a.password_hash)
            }))
        };

        let mut inner = SupportInner {
            tokens: HashMap::new(),
            token_issued: HashMap::new(),
            sessions: HashMap::new(),
            order: Vec::new(),
        };
        for item in db.scan_prefix(K_ISSUED) {
            let Ok((k, v)) = item else { continue };
            let Ok(key) = std::str::from_utf8(&k) else {
                continue;
            };
            let Ok((user, ts)) = serde_json::from_slice::<(String, i64)>(&v) else {
                continue;
            };
            let token = key.trim_start_matches(K_ISSUED).to_string();
            inner.tokens.insert(token.clone(), user);
            inner.token_issued.insert(token, ts);
        }
        for item in db.scan_prefix(K_SESSION) {
            let Ok((_, v)) = item else { continue };
            if let Ok(s) = serde_json::from_slice::<SupportSession>(&v) {
                inner.sessions.insert(s.session_id.clone(), s);
            }
        }
        inner.order = db_get_json::<Vec<String>>(&db, K_ORDER).unwrap_or_default();
        let _ = db.flush();

        let account_count = accounts.by_name.len();
        let token_count = inner.tokens.len();
        let session_count = inner.sessions.len();
        crate::applog::info(
            "存储",
            format!(
                "客服状态已从库回灌：账号 {account_count} 个 / 登录 token {token_count} 个 / 会话 {session_count} 条"
            ),
        );
        Self {
            accounts,
            inner: Mutex::new(inner),
            db: Some(db),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, SupportInner>, ApiError> {
        self.inner
            .lock()
            .map_err(|_| ApiError::internal("客服存储锁失败"))
    }

    /// 写库并等待落盘（`db: None` 时什么都不做）。
    ///
    /// 所有改动状态的路径都按「改内存 → 写库 → flush → 返回成功」执行，
    /// 保证接口成功返回时数据已经能扛住进程重启。
    fn persist(&self, key: &str, val: &impl Serialize) -> Result<(), ApiError> {
        // 先序列化再写：`db.insert` 的错误要能原样报给调用方，
        // 不能用吞错的 `db_put_json`（它只适合「尽力而为」的场景）。
        let bytes = serde_json::to_vec(val)
            .map_err(|e| ApiError::internal(format!("客服状态序列化失败：{e}")))?;
        if let Some(db) = &self.db {
            db.insert(key, bytes)
                .map_err(|e| ApiError::internal(format!("客服状态落盘失败：{e}")))?;
            db.flush()
                .map_err(|e| ApiError::internal(format!("客服状态落盘失败：{e}")))?;
        }
        Ok(())
    }

    fn persist_remove(&self, key: &str) -> Result<(), ApiError> {
        if let Some(db) = &self.db {
            db.remove(key)
                .map_err(|e| ApiError::internal(format!("客服状态落盘失败：{e}")))?;
            db.flush()
                .map_err(|e| ApiError::internal(format!("客服状态落盘失败：{e}")))?;
        }
        Ok(())
    }

    fn persist_session(&self, s: &SupportSession) -> Result<(), ApiError> {
        self.persist(&format!("{K_SESSION}{}", s.session_id), s)
    }

    fn persist_order(&self, order: &[String]) -> Result<(), ApiError> {
        self.persist(K_ORDER, &order.to_vec())
    }

    // ---------- 登录 / token ----------

    pub fn login(&self, req: &SupportLoginRequest) -> Result<SupportLoginResponse, ApiError> {
        let acct = self.accounts.authenticate(req)?;
        let token = new_token();
        {
            let mut g = self.lock()?;
            g.tokens.insert(token.clone(), acct.username.clone());
            g.token_issued.insert(token.clone(), now_ms());
            self.persist(
                &format!("{K_ISSUED}{token}"),
                &(acct.username.clone(), now_ms()),
            )?;
        }
        // 日志里只记用户名，绝不带 token 与密码。
        crate::applog::info("客服", format!("登录成功：{}", acct.username));
        Ok(SupportLoginResponse {
            token,
            username: acct.username,
            display_name: acct.display_name,
            role: "support".to_string(),
        })
    }

    /// 校验 token，返回用户名。过期 / 无效 → [`code::SUPPORT_TOKEN_INVALID`]。
    pub fn verify_token(&self, token: &str) -> Result<String, ApiError> {
        if token.trim().is_empty() {
            return Err(ApiError::unauthorized(
                code::SUPPORT_TOKEN_INVALID,
                "缺少客服 token",
            ));
        }
        let mut g = self.lock()?;
        let Some(username) = g.tokens.get(token).cloned() else {
            return Err(ApiError::unauthorized(
                code::SUPPORT_TOKEN_INVALID,
                "客服登录已失效，请重新登录",
            ));
        };
        let issued = g.token_issued.get(token).copied().unwrap_or(0);
        if now_ms().saturating_sub(issued) > TOKEN_TTL_MS {
            g.tokens.remove(token);
            g.token_issued.remove(token);
            let _ = self.persist_remove(&format!("{K_ISSUED}{token}"));
            return Err(ApiError::unauthorized(
                code::SUPPORT_TOKEN_INVALID,
                "客服登录已过期，请重新登录",
            ));
        }
        Ok(username)
    }

    pub fn logout(&self, token: &str) {
        if let Ok(mut g) = self.inner.lock() {
            if let Some(u) = g.tokens.remove(token) {
                g.token_issued.remove(token);
                let _ = self.persist_remove(&format!("{K_ISSUED}{token}"));
                crate::applog::info("客服", format!("登出：{u}"));
            }
        }
    }

    /// 该客服是否在线（有未过期 token）。
    pub fn is_online(&self, username: &str) -> bool {
        let Ok(g) = self.inner.lock() else {
            return false;
        };
        let now = now_ms();
        g.tokens.iter().any(|(t, u)| {
            u == username
                && now.saturating_sub(g.token_issued.get(t).copied().unwrap_or(0)) <= TOKEN_TTL_MS
        })
    }

    // ---------- 会话：创建 / 转人工 ----------

    /// 访客/商家请求转人工：`bot → waiting_human`。
    ///
    /// 已存在会话时按状态机校验（非法迁移 → 409 + 确定错误码）；
    /// 找不到则新建（初始状态 bot，然后立即迁移到 waiting_human）。
    pub fn request_human(
        &self,
        session_id: &str,
        shop_id: &str,
        visitor_pseudo: &str,
        summary: &str,
    ) -> Result<SupportSessionView, ApiError> {
        // 生产路径：排队时刻用真实时钟。
        self.request_human_at(session_id, shop_id, visitor_pseudo, summary, now_ms())
    }

    /// 同 [`Self::request_human`]，但把「进入 waiting_human 的时刻」显式给定。
    ///
    /// 待接待列表按等待时长倒序，等待时长来自 `queued_ms`。线上用真实时钟即可，
    /// 但测试要断言**精确顺序**时不能靠 `sleep` 拉开毫秒差——一是慢，二是机器
    /// 负载下可能落到同一毫秒，顺序就不确定了。这里让测试能直接写死排队时刻，
    /// 把排序规则本身钉死。
    pub fn request_human_at(
        &self,
        session_id: &str,
        shop_id: &str,
        visitor_pseudo: &str,
        summary: &str,
        queued_ms: i64,
    ) -> Result<SupportSessionView, ApiError> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Err(ApiError::bad_request(
                code::BAD_REQUEST,
                "转人工需要 session_id",
            ));
        }
        let mut g = self.lock()?;
        let now = now_ms();
        if !g.sessions.contains_key(session_id) {
            let s = SupportSession {
                session_id: session_id.to_string(),
                state: SessionState::Bot,
                shop_id: shop_id.to_string(),
                visitor_pseudo: visitor_pseudo.to_string(),
                ticket_id: format!("t-{now}"),
                assigned_to: None,
                queued_ms: 0,
                claimed_ms: 0,
                last_activity_ms: now,
                created_ms: now,
                updated_ms: now,
                last_message_summary: summary_of(summary),
                replies: Vec::new(),
                _visitor_messages: Vec::new(),
            };
            g.sessions.insert(session_id.to_string(), s);
        }
        // 同时借两个字段：会话本体与排队顺序（否则 `order` 与 `sessions` 会打架）。
        let SupportInner { sessions, order, .. } = &mut *g;
        {
            let s = sessions.get_mut(session_id).expect("刚插入的会话一定在");
            if !shop_id.trim().is_empty() {
                s.shop_id = shop_id.to_string();
            }
            if !visitor_pseudo.trim().is_empty() {
                s.visitor_pseudo = visitor_pseudo.to_string();
            }
            if !summary.trim().is_empty() {
                s.last_message_summary = summary_of(summary);
            }
            if !SessionState::transition_allowed(s.state, SessionState::WaitingHuman) {
                return Err(illegal(s.state, SessionState::WaitingHuman));
            }
            s.state = SessionState::WaitingHuman;
            s.assigned_to = None;
            s.queued_ms = queued_ms;
            s.updated_ms = now;
            if !order.iter().any(|o| o == session_id) {
                order.push(session_id.to_string());
            }
        }
        {
            let snapshot = sessions.get(session_id).expect("刚迁移的会话一定在").clone();
            let order_snapshot = order.clone();
            self.persist_session(&snapshot)?;
            self.persist_order(&order_snapshot)?;
        }
        let view = g
            .sessions
            .get(session_id)
            .expect("刚插入或已存在的会话一定在")
            .view();
        Ok(view)
    }

    /// 会话是否已存在。
    pub fn has_session(&self, session_id: &str) -> bool {
        self.inner
            .lock()
            .map(|g| g.sessions.contains_key(session_id))
            .unwrap_or(false)
    }

    /// 记录游客最新一条消息摘要（不改变状态；用于待接待列表「最近一条消息」）。
    pub fn note_visitor_message(&self, session_id: &str, summary: &str) {
        if summary.trim().is_empty() {
            return;
        }
        if let Ok(mut g) = self.inner.lock() {
            if let Some(s) = g.sessions.get_mut(session_id) {
                s.last_message_summary = summary_of(summary);
                s.last_activity_ms = now_ms();
                s.updated_ms = now_ms();
                let snapshot = s.clone();
                let _ = self.persist_session(&snapshot);
            }
        }
    }

    // ---------- 待接待列表 ----------

    /// 待接待列表：只列 `waiting_human`，按等待时长倒序（等最久的排第一）。
    pub fn pending(&self, shop_names: &HashMap<String, String>) -> Result<Vec<SupportPendingItem>, ApiError> {
        let g = self.lock()?;
        let now = now_ms();
        let mut items: Vec<SupportPendingItem> = g
            .sessions
            .values()
            .filter(|s| s.state == SessionState::WaitingHuman)
            .map(|s| SupportPendingItem {
                session_id: s.session_id.clone(),
                visitor_pseudo: s.visitor_pseudo.clone(),
                wait_ms: now.saturating_sub(s.queued_ms),
                last_message_summary: s.last_message_summary.clone(),
                shop_id: s.shop_id.clone(),
                shop_name: shop_names
                    .get(&s.shop_id)
                    .cloned()
                    .unwrap_or_else(|| s.shop_id.clone()),
                state: s.state.as_str().to_string(),
                created_ms: s.created_ms,
            })
            .collect();
        // 等得久的在前（`wait_ms` 大 = 排队早）；等待时长相同再比创建时刻，
        // 最后用 `session_id` 兜底 —— 三个键合起来是**全序**，同一批会话在
        // 任何机器、任何系统时钟精度下顺序都完全一样（不依赖 HashMap 迭代顺序）。
        items.sort_by(|a, b| {
            b.wait_ms
                .cmp(&a.wait_ms)
                .then(a.created_ms.cmp(&b.created_ms))
                .then(a.session_id.cmp(&b.session_id))
        });
        Ok(items)
    }

    // ---------- 接单（互斥） ----------

    /// 客服接单：`waiting_human → human`，并把 `assigned_to` 写成当前客服。
    ///
    /// **抢单互斥**：查找 + 判断 + 写在同一次锁持有内完成（条件更新语义）。
    /// 已被别人接走 → [`code::HANDOFF_ALREADY_CLAIMED`]；状态不对 → [`code::HANDOFF_ILLEGAL_STATE`]。
    pub fn claim(&self, session_id: &str, username: &str) -> Result<SupportSessionView, ApiError> {
        let mut g = self.lock()?;
        let now = now_ms();
        let s = g
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| ApiError::not_found(code::SUPPORT_SESSION_NOT_FOUND, "会话不存在"))?;
        if s.state == SessionState::Human {
            if s.assigned_to.as_deref() == Some(username) {
                // 重复接单自己已接的会话：幂等成功。
                return Ok(s.view());
            }
            return Err(ApiError::conflict(
                code::HANDOFF_ALREADY_CLAIMED,
                format!(
                    "这条会话已被客服 {} 接单",
                    s.assigned_to.clone().unwrap_or_default()
                ),
            ));
        }
        if !SessionState::transition_allowed(s.state, SessionState::Human) {
            return Err(illegal(s.state, SessionState::Human));
        }
        s.state = SessionState::Human;
        s.assigned_to = Some(username.to_string());
        s.claimed_ms = now;
        s.last_activity_ms = now;
        s.updated_ms = now;
        let snapshot = s.clone();
        let view = snapshot.view();
        self.persist_session(&snapshot)?;
        Ok(view)
    }

    /// 客服自己结束会话：`human → closed`（必须是自己接的单）。
    pub fn close_by_support(&self, session_id: &str, username: &str) -> Result<SupportSessionView, ApiError> {
        let mut g = self.lock()?;
        let now = now_ms();
        let s = g
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| ApiError::not_found(code::SUPPORT_SESSION_NOT_FOUND, "会话不存在"))?;
        if s.assigned_to.as_deref() != Some(username) {
            return Err(ApiError::forbidden(
                code::SUPPORT_FORBIDDEN_SESSION,
                "这条会话不属于当前客服",
            ));
        }
        if !SessionState::transition_allowed(s.state, SessionState::Closed) {
            return Err(illegal(s.state, SessionState::Closed));
        }
        s.state = SessionState::Closed;
        s.assigned_to = None;
        s.updated_ms = now;
        let snapshot = s.clone();
        let view = snapshot.view();
        self.persist_session(&snapshot)?;
        Ok(view)
    }

    /// 访客主动结束 / 取消排队：任意未结束状态 → closed。
    pub fn close_by_visitor(&self, session_id: &str) -> Result<SupportSessionView, ApiError> {
        let mut g = self.lock()?;
        let now = now_ms();
        let s = g
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| ApiError::not_found(code::SUPPORT_SESSION_NOT_FOUND, "会话不存在"))?;
        if !SessionState::transition_allowed(s.state, SessionState::Closed) {
            return Err(illegal(s.state, SessionState::Closed));
        }
        s.state = SessionState::Closed;
        s.assigned_to = None;
        s.updated_ms = now;
        let snapshot = s.clone();
        let view = snapshot.view();
        self.persist_session(&snapshot)?;
        Ok(view)
    }

    // ---------- 客服回复 ----------

    /// 客服回复：必须是自己接单的 `human` 会话。
    /// 返回带 seq 的回复对象，游客端按 seq 增量拉取。
    ///
    /// 错误优先级：先看状态机（未接单 / 已关闭 → [`code::HANDOFF_ILLEGAL_STATE`]），
    /// 再看归属（别人接的单 → [`code::SUPPORT_FORBIDDEN_SESSION`]）。这样「还没接单就回复」
    /// 报的是状态问题，而不是误导成「不属于当前客服」。
    pub fn reply(
        &self,
        session_id: &str,
        username: &str,
        text: &str,
    ) -> Result<SupportReplyResponse, ApiError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(ApiError::bad_request(code::BAD_REQUEST, "回复内容不能为空"));
        }
        let mut g = self.lock()?;
        let now = now_ms();
        let s = g
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| ApiError::not_found(code::SUPPORT_SESSION_NOT_FOUND, "会话不存在"))?;
        if s.state != SessionState::Human {
            return Err(illegal(s.state, SessionState::Human));
        }
        if s.assigned_to.as_deref() != Some(username) {
            return Err(ApiError::forbidden(
                code::SUPPORT_FORBIDDEN_SESSION,
                "这条会话不属于当前客服",
            ));
        }
        let seq = next_seq(&s.replies);
        let reply = SupportReplyResponse {
            session_id: s.session_id.clone(),
            seq,
            text: text.to_string(),
            created_ms: now,
        };
        s.replies.push(reply.clone());
        s.last_activity_ms = now;
        s.updated_ms = now;
        let snapshot = s.clone();
        self.persist_session(&snapshot)?;
        Ok(reply)
    }

    /// 游客端拉取客服回复：`after` 之后的（严格大于）。同时把会话状态带回。
    pub fn visitor_messages(
        &self,
        session_id: &str,
        after: u64,
    ) -> Result<(SessionState, Vec<SupportReplyResponse>, u64), ApiError> {
        let g = self.lock()?;
        let s = g
            .sessions
            .get(session_id)
            .ok_or_else(|| ApiError::not_found(code::SUPPORT_SESSION_NOT_FOUND, "会话不存在"))?;
        let messages: Vec<SupportReplyResponse> = s
            .replies
            .iter()
            .filter(|r| r.seq > after)
            .cloned()
            .collect();
        let next_after = s.replies.last().map(|r| r.seq).unwrap_or(after);
        Ok((s.state, messages, next_after))
    }

    pub fn session_view(&self, session_id: &str) -> Option<SupportSessionView> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.sessions.get(session_id).map(|s| s.view()))
    }

    // ---------- 客服端视角：我的会话 ----------

    /// 当前客服正在接待的会话（`human` 且 `assigned_to == username`）。
    pub fn my_sessions(&self, username: &str) -> Result<Vec<SupportSessionView>, ApiError> {
        let g = self.lock()?;
        let mut v: Vec<SupportSessionView> = g
            .sessions
            .values()
            .filter(|s| s.state == SessionState::Human && s.assigned_to.as_deref() == Some(username))
            .map(|s| s.view())
            .collect();
        v.sort_by_key(|s| s.updated_ms);
        Ok(v)
    }

    /// 会话里的客服回复（客服端回看自己发出的）。
    pub fn replies(&self, session_id: &str) -> Vec<SupportReplyResponse> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.sessions.get(session_id).map(|s| s.replies.clone()))
            .unwrap_or_default()
    }

    /// 客服端回看整段会话：游客摘要 + 客服回复（带顺序号）。
    ///
    /// 只返回「游客最近一条消息摘要」这条游客侧信息——后台不保存游客聊天原文
    /// （埋点 / 隐私约束），客服能看到的是摘要与已发出的回复。
    pub fn conversation(
        &self,
        session_id: &str,
    ) -> Result<crate::api_contract::SupportConversationView, ApiError> {
        let g = self.lock()?;
        let s = g
            .sessions
            .get(session_id)
            .ok_or_else(|| ApiError::not_found(code::SUPPORT_SESSION_NOT_FOUND, "会话不存在"))?;
        Ok(crate::api_contract::SupportConversationView {
            session_id: s.session_id.clone(),
            state: s.state.as_str().to_string(),
            shop_id: s.shop_id.clone(),
            visitor_pseudo: s.visitor_pseudo.clone(),
            visitor_summary: s.last_message_summary.clone(),
            assigned_to: s.assigned_to.clone(),
            replies: s.replies.clone(),
            next_after: s.replies.last().map(|r| r.seq).unwrap_or(0),
        })
    }

    // ---------- 超时 / 掉线回收 ----------

    /// 回收：把「接单客服已离线」或「超过 [`CLAIM_TIMEOUT_MS`] 没动静」的 `human`
    /// 会话退回 `waiting_human`。返回被回收的会话 id 列表（便于埋点 / 日志）。
    ///
    /// 幂等：多次调用只会回收仍然超时的那几条。
    pub fn reap_offline(&self, now: i64) -> Vec<String> {
        let Ok(mut g) = self.inner.lock() else {
            return Vec::new();
        };
        // 先在锁内算出「哪些客服在线」，避免再次加锁。
        let mut online: HashMap<String, bool> = HashMap::new();
        for (t, u) in g.tokens.iter() {
            let issued = g.token_issued.get(t).copied().unwrap_or(0);
            let ok = now.saturating_sub(issued) <= TOKEN_TTL_MS;
            let entry = online.entry(u.clone()).or_insert(false);
            *entry = *entry || ok;
        }
        let mut reaped = Vec::new();
        let mut snapshots = Vec::new();
        for s in g.sessions.values_mut() {
            if s.state != SessionState::Human {
                continue;
            }
            let owner = s.assigned_to.clone().unwrap_or_default();
            let gone = !online.get(&owner).copied().unwrap_or(false);
            let idle = now.saturating_sub(s.last_activity_ms) > CLAIM_TIMEOUT_MS;
            let since_claim = now.saturating_sub(s.claimed_ms) > CLAIM_TIMEOUT_MS;
            if gone || idle || since_claim {
                // human → waiting_human 在状态机白名单内。
                s.state = SessionState::WaitingHuman;
                s.assigned_to = None;
                s.queued_ms = now;
                s.updated_ms = now;
                reaped.push(s.session_id.clone());
                snapshots.push(s.clone());
            }
        }
        drop(g);
        for snap in &snapshots {
            let _ = self.persist_session(snap);
        }
        for id in &reaped {
            crate::applog::info("客服", format!("会话 {id} 超过接单时限或客服离线，自动退回待接待队列"));
        }
        reaped
    }
}

impl SupportSession {
    fn view(&self) -> SupportSessionView {
        SupportSessionView {
            session_id: self.session_id.clone(),
            state: self.state.as_str().to_string(),
            shop_id: self.shop_id.clone(),
            assigned_to: self.assigned_to.clone(),
            ticket_id: self.ticket_id.clone(),
            created_ms: self.created_ms,
            updated_ms: self.updated_ms,
        }
    }
}

// ================= 计费（22~26 项） =================

/// 套餐定义（唯一真源）。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub plan_id: String,
    pub name: String,
    /// 额度上限（次数）
    pub quota_total: u64,
    /// 升级价格（整数分）；free 为 0
    pub price_cents: i64,
}

/// 内置套餐：free / pro。
pub fn default_plans() -> Vec<Plan> {
    vec![
        Plan {
            plan_id: "free".to_string(),
            name: "免费版".to_string(),
            quota_total: 20,
            price_cents: 0,
        },
        Plan {
            plan_id: "pro".to_string(),
            name: "专业版".to_string(),
            quota_total: 2000,
            price_cents: 9900,
        },
    ]
}

struct BillingInner {
    plan_id: String,
    /// 每店各记各的已用次数：键是 `shop_id`，值是这家店今天已用几次。
    /// 不带的店（游客纯导览提问、后台没给店铺的请求）统一落空串键，
    /// 这样「跨店不再互相占用额度」——A 店打满不影响 B 店。
    used_by_shop: HashMap<String, u64>,
    orders: HashMap<String, Order>,
    order_seq: u64,
}

/// 请求没带店铺时统一用它归账（与记录落库时的空串口径一致）。
pub const UNBOUND_SHOP: &str = "";

#[derive(Serialize, Deserialize, Clone)]
struct Order {
    order_id: String,
    plan_id: String,
    amount_cents: i64,
    status: OrderState,
    created_ms: i64,
    paid_ms: Option<i64>,
    refunded_ms: Option<i64>,
    credited: bool,
}

impl Order {
    fn view(&self) -> OrderView {
        OrderView {
            order_id: self.order_id.clone(),
            plan_id: self.plan_id.clone(),
            amount_cents: self.amount_cents,
            status: self.status.as_str().to_string(),
            created_ms: self.created_ms,
            paid_ms: self.paid_ms,
            refunded_ms: self.refunded_ms,
            credited: self.credited,
        }
    }
}

/// 店铺键归一：去掉首尾空白；没带店铺的统一落空串，与落库口径一致。
fn shop_key(shop_id: &str) -> String {
    shop_id.trim().to_string()
}

/// 某店已用次数（没记过就是 0）。
fn used_of(g: &BillingInner, shop_id: &str) -> u64 {
    g.used_by_shop.get(&shop_key(shop_id)).copied().unwrap_or(0)
}

/// 计费上下文存储（内存；额度在服务端，已用次数只增不减）。
pub struct BillingStore {
    /// 套餐表（后台可改总量 / 名称，用锁保护）。
    plans: Mutex<Vec<Plan>>,
    inner: Mutex<BillingInner>,
    /// `Some` 时所有改动同步落库（与客服状态同一个 sled 库）。
    db: Option<sled::Db>,
}

/// 计费存储的键前缀。
pub const K_BILL_STATE: &str = "bill_state";
pub const K_BILL_PLANS: &str = "bill_plans";
pub const K_BILL_ORDER: &str = "bill_order:";

impl BillingStore {
    pub fn new(plans: Vec<Plan>) -> Self {
        Self {
            plans: Mutex::new(plans),
            inner: Mutex::new(BillingInner {
                plan_id: "free".to_string(),
                used_by_shop: HashMap::new(),
                orders: HashMap::new(),
                order_seq: 0,
            }),
            db: None,
        }
    }

    pub fn demo() -> Self {
        Self::new(default_plans())
    }

    /// 接上服务端平台库：套餐 / 已用额度 / 订单 / 序号从库里回灌。
    ///
    /// 库里没有套餐表时，把内置套餐（free / pro）写进去作基线。
    pub fn open_db(db: sled::Db) -> Self {
        let plans: Vec<Plan> = db_get_json(&db, K_BILL_PLANS).unwrap_or_else(|| {
            let p = default_plans();
            db_put_json(&db, K_BILL_PLANS, &p);
            p
        });
        let mut inner = BillingInner {
            plan_id: "free".to_string(),
            used_by_shop: HashMap::new(),
            orders: HashMap::new(),
            order_seq: 0,
        };
        if let Some((plan_id, used, seq)) =
            db_get_json::<(String, HashMap<String, u64>, u64)>(&db, K_BILL_STATE)
        {
            inner.plan_id = plan_id;
            inner.used_by_shop = used;
            inner.order_seq = seq;
        }
        for item in db.scan_prefix(K_BILL_ORDER) {
            let Ok((_, v)) = item else { continue };
            if let Ok(o) = serde_json::from_slice::<Order>(&v) {
                inner.orders.insert(o.order_id.clone(), o);
            }
        }
        let _ = db.flush();
        crate::applog::info(
            "存储",
            format!(
                "计费状态已从库回灌：套餐 {} 个 / 有额度的店 {} 家 / 订单 {} 笔",
                plans.len(),
                inner.used_by_shop.len(),
                inner.orders.len()
            ),
        );
        Self {
            plans: Mutex::new(plans),
            inner: Mutex::new(inner),
            db: Some(db),
        }
    }

    /// 同步落盘（`db: None` 时什么都不做）。
    fn persist(&self, key: &str, val: &impl Serialize) -> Result<(), ApiError> {
        let bytes = serde_json::to_vec(val)
            .map_err(|e| ApiError::internal(format!("计费状态序列化失败：{e}")))?;
        if let Some(db) = &self.db {
            db.insert(key, bytes)
                .map_err(|e| ApiError::internal(format!("计费状态落盘失败：{e}")))?;
            db.flush()
                .map_err(|e| ApiError::internal(format!("计费状态落盘失败：{e}")))?;
        }
        Ok(())
    }

    /// 把「当前套餐 + 各店已用 + 订单序号」整体写库。
    ///
    /// 三样数据在业务上是一体的（换套餐会清空已用），一起写避免半新半旧。
    fn persist_state(&self, g: &BillingInner) -> Result<(), ApiError> {
        self.persist(
            K_BILL_STATE,
            &(g.plan_id.clone(), g.used_by_shop.clone(), g.order_seq),
        )
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, BillingInner>, ApiError> {
        self.inner
            .lock()
            .map_err(|_| ApiError::internal("计费存储锁失败"))
    }

    fn plans_guard(&self) -> Result<std::sync::MutexGuard<'_, Vec<Plan>>, ApiError> {
        self.plans
            .lock()
            .map_err(|_| ApiError::internal("套餐表锁失败"))
    }

    pub fn plan(&self, plan_id: &str) -> Option<Plan> {
        self.plans
            .lock()
            .ok()?
            .iter()
            .find(|p| p.plan_id == plan_id)
            .cloned()
    }

    pub fn plans(&self) -> Vec<Plan> {
        self.plans_guard().map(|g| g.clone()).unwrap_or_default()
    }

    /// 当前套餐（套餐表里找不到时退回第一条）。
    fn current_plan(&self, inner: &BillingInner) -> Plan {
        let g = self.plans_guard();
        match g {
            Ok(g) => g
                .iter()
                .find(|p| p.plan_id == inner.plan_id)
                .cloned()
                .or_else(|| g.first().cloned())
                .unwrap_or_else(|| {
                    Plan {
                        plan_id: "free".to_string(),
                        name: "免费版".to_string(),
                        quota_total: 0,
                        price_cents: 0,
                    }
                }),
            Err(_) => Plan {
                plan_id: "free".to_string(),
                name: "免费版".to_string(),
                quota_total: 0,
                price_cents: 0,
            },
        }
    }

    /// 后台改套餐总量（商家下次轮询 `/merchant/quota` 就能拉到新值）。
    pub fn set_plan_quota(&self, plan_id: &str, quota_total: u32) -> Result<(), ApiError> {
        let mut g = self.plans_guard()?;
        let p = g
            .iter_mut()
            .find(|p| p.plan_id == plan_id)
            .ok_or_else(|| ApiError::bad_request(code::PLAN_UNKNOWN, format!("套餐不存在：{plan_id}")))?;
        p.quota_total = quota_total as u64;
        let snapshot = g.clone();
        drop(g);
        self.persist(K_BILL_PLANS, &snapshot)
    }

    /// 后台改套餐名 / 价格（总量走 [`Self::set_plan_quota`]）。
    pub fn set_plan_meta(&self, plan_id: &str, name: Option<String>, price_cents: Option<i64>) -> Result<(), ApiError> {
        let mut g = self.plans_guard()?;
        let p = g
            .iter_mut()
            .find(|p| p.plan_id == plan_id)
            .ok_or_else(|| ApiError::bad_request(code::PLAN_UNKNOWN, format!("套餐不存在：{plan_id}")))?;
        if let Some(n) = name {
            if !n.trim().is_empty() {
                p.name = n;
            }
        }
        if let Some(v) = price_cents {
            if v < 0 {
                return Err(ApiError::bad_request(code::ORDER_AMOUNT_INVALID, "价格不能为负数"));
            }
            p.price_cents = v;
        }
        let snapshot = g.clone();
        drop(g);
        self.persist(K_BILL_PLANS, &snapshot)
    }

    /// 当前套餐 + **这家店**的额度（每店各算各的）。
    pub fn quota(&self, shop_id: &str) -> Result<QuotaView, ApiError> {
        let g = self.lock()?;
        let p = self.current_plan(&g);
        let used = used_of(&g, shop_id);
        Ok(QuotaView {
            plan_id: p.plan_id,
            quota_total: p.quota_total,
            quota_used: used,
            quota_remaining: p.quota_total.saturating_sub(used),
        })
    }

    pub fn plan_view(&self, shop_id: &str) -> Result<PlanView, ApiError> {
        let g = self.lock()?;
        let p = self.current_plan(&g);
        let used = used_of(&g, shop_id);
        Ok(PlanView {
            plan_id: p.plan_id,
            name: p.name,
            quota_total: p.quota_total,
            quota_used: used,
            quota_remaining: p.quota_total.saturating_sub(used),
            price_cents: p.price_cents,
        })
    }

    pub fn all_plans(&self, shop_id: &str) -> Vec<PlanView> {
        let g = match self.inner.lock() {
            Ok(g) => g,
            Err(_) => return Vec::new(),
        };
        let used = used_of(&g, shop_id);
        let plans = match self.plans_guard() {
            Ok(g) => g.clone(),
            Err(_) => Vec::new(),
        };
        plans
            .iter()
            .map(|p| PlanView {
                plan_id: p.plan_id.clone(),
                name: p.name.clone(),
                quota_total: p.quota_total,
                quota_used: used,
                quota_remaining: p.quota_total.saturating_sub(used),
                price_cents: p.price_cents,
            })
            .collect()
    }

    /// **这家店**消耗一次额度：用尽返回 [`code::QUOTA_EXHAUSTED`]
    /// （**先判断后自增，锁内完成**）。只动本店那一格，别家不受影响。
    pub fn consume_one(&self, shop_id: &str) -> Result<QuotaView, ApiError> {
        let mut g = self.lock()?;
        let p = self.current_plan(&g);
        let used = used_of(&g, shop_id);
        if used >= p.quota_total {
            return Err(ApiError::new(
                402,
                code::QUOTA_EXHAUSTED,
                format!("本套餐额度已用尽（{} / {}）", used, p.quota_total),
            ));
        }
        let now_used = used + 1;
        g.used_by_shop.insert(shop_key(shop_id), now_used);
        self.persist_state(&g)?;
        Ok(QuotaView {
            plan_id: p.plan_id,
            quota_total: p.quota_total,
            quota_used: now_used,
            quota_remaining: p.quota_total.saturating_sub(now_used),
        })
    }

    /// 直接设**这家店**的额度已用（单测 / 演示把额度打满用）。
    pub fn set_quota_used(&self, shop_id: &str, used: u64) -> Result<(), ApiError> {
        let mut g = self.lock()?;
        g.used_by_shop.insert(shop_key(shop_id), used);
        self.persist_state(&g)
    }

    /// 所有有记录的店各用了多少（后台展示用；空串键代表未绑定店铺）。
    ///
    /// 按店铺 id 排序返回，界面/日志每次顺序一致。
    pub fn usage_by_shop(&self) -> Vec<serde_json::Value> {
        let g = match self.inner.lock() {
            Ok(g) => g,
            Err(_) => return Vec::new(),
        };
        let mut rows: Vec<(String, u64)> = g
            .used_by_shop
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows.into_iter()
            .map(|(shop_id, used)| {
                serde_json::json!({
                    "shop_id": shop_id,
                    "label": if shop_id.is_empty() { "未绑定店铺" } else { &shop_id },
                    "quota_used": used,
                })
            })
            .collect()
    }

    /// 创建订单：`pending`。金额必须为正整数分；省略则取套餐定价。
    pub fn create_order(&self, plan_id: &str, amount_cents: Option<i64>) -> Result<OrderView, ApiError> {
        let plan = self
            .plan(plan_id)
            .ok_or_else(|| ApiError::bad_request(code::PLAN_UNKNOWN, format!("套餐不存在：{plan_id}")))?
            .clone();
        let amount = amount_cents.unwrap_or(plan.price_cents);
        if amount <= 0 {
            return Err(ApiError::bad_request(
                code::ORDER_AMOUNT_INVALID,
                "订单金额必须是正整数（单位：分）",
            ));
        }
        let mut g = self.lock()?;
        g.order_seq += 1;
        let now = now_ms();
        let order_id = format!("ord-{now}-{}", g.order_seq);
        let order = Order {
            order_id: order_id.clone(),
            plan_id: plan.plan_id,
            amount_cents: amount,
            status: OrderState::Pending,
            created_ms: now,
            paid_ms: None,
            refunded_ms: None,
            credited: false,
        };
        let view = order.view();
        self.persist(&format!("{K_BILL_ORDER}{order_id}"), &order)?;
        g.orders.insert(order_id, order);
        self.persist_state(&g)?;
        Ok(view)
    }

    pub fn order(&self, order_id: &str) -> Result<OrderView, ApiError> {
        let g = self.lock()?;
        g.orders
            .get(order_id)
            .map(|o| o.view())
            .ok_or_else(|| ApiError::not_found(code::ORDER_NOT_FOUND, "订单不存在"))
    }

    /// 模拟支付（**幂等**）：第一次把 `pending → paid` 并原子入账；
    /// 之后再打多少次都只返回已 paid 的订单，不再入账。
    ///
    /// 「回调与入账原子」：状态改写与额度入账在同一次锁内完成，
    /// 中途失败不会出现「订单已 paid 但额度没到」。
    pub fn mock_pay(&self, order_id: &str) -> Result<(OrderView, bool), ApiError> {
        let mut g = self.lock()?;
        let now = now_ms();
        // 先拿套餐额度（不改 g 之外的东西），再改订单。
        let order = g
            .orders
            .get_mut(order_id)
            .ok_or_else(|| ApiError::not_found(code::ORDER_NOT_FOUND, "订单不存在"))?;
        match order.status {
            OrderState::Paid => {
                // 幂等：重复回调只生效一次。
                return Ok((order.view(), false));
            }
            OrderState::Pending => {
                // 合法迁移；入账在同一锁内，失败就不改状态。
                if !OrderState::transition_allowed(order.status, OrderState::Paid) {
                    return Err(ApiError::conflict(
                        code::ORDER_ILLEGAL_STATE,
                        "订单当前状态不允许支付",
                    ));
                }
                order.status = OrderState::Paid;
                order.paid_ms = Some(now);
                order.credited = true;
                // 先把订单的视图和套餐取出来（此时对 g.orders 的可变借用到此结束），
                // 再去改 g 上的套餐/额度字段。MutexGuard 的 DerefMut 借的是整个 g，
                // 先算 view 再改字段，否则会报 E0499（run 47122922192 实测）。
                let view = order.view();
                let next_plan = order.plan_id.clone();
                let snapshot = order.clone();
                // 升级到订单里的套餐（额度重置语义：换套餐即按新套餐上限重新计）。
                // 套餐是全平台级的，所以这里所有店铺的已用一起归零。
                g.plan_id = next_plan;
                g.used_by_shop.clear();
                self.persist(
                    &format!("{K_BILL_ORDER}{}", snapshot.order_id),
                    &snapshot,
                )?;
                self.persist_state(&g)?;
                return Ok((view, true));
            }
            other => {
                return Err(ApiError::conflict(
                    code::ORDER_ILLEGAL_STATE,
                    format!("订单状态 {} 不允许支付", other.as_str()),
                ));
            }
        }
    }

    /// 模拟支付失败：订单保持 `pending`（可重试），返回确定状态。
    pub fn mock_fail(&self, order_id: &str) -> Result<OrderView, ApiError> {
        let g = self.lock()?;
        let order = g
            .orders
            .get(order_id)
            .ok_or_else(|| ApiError::not_found(code::ORDER_NOT_FOUND, "订单不存在"))?;
        if order.status != OrderState::Pending {
            return Err(ApiError::conflict(
                code::ORDER_ILLEGAL_STATE,
                format!("订单状态 {} 不能模拟支付失败", order.status.as_str()),
            ));
        }
        Ok(order.view())
    }

    /// 取消订单：`pending → cancelled`。
    pub fn cancel(&self, order_id: &str) -> Result<OrderView, ApiError> {
        let mut g = self.lock()?;
        let now = now_ms();
        let order = g
            .orders
            .get_mut(order_id)
            .ok_or_else(|| ApiError::not_found(code::ORDER_NOT_FOUND, "订单不存在"))?;
        if !OrderState::transition_allowed(order.status, OrderState::Cancelled) {
            return Err(ApiError::conflict(
                code::ORDER_ILLEGAL_STATE,
                format!("订单状态 {} 不允许取消", order.status.as_str()),
            ));
        }
        order.status = OrderState::Cancelled;
        order.refunded_ms = Some(now); // 不做退款，只记时间戳便于演示观察
        let snapshot = order.clone();
        let view = snapshot.view();
        self.persist(&format!("{K_BILL_ORDER}{}", snapshot.order_id), &snapshot)?;
        Ok(view)
    }

    /// 切换套餐（演示）：换套餐会清空所有店铺的已用额度（套餐是全平台级的）。
    pub fn change_plan(&self, plan_id: &str) -> Result<PlanView, ApiError> {
        let plan = self
            .plan(plan_id)
            .ok_or_else(|| ApiError::bad_request(code::PLAN_UNKNOWN, format!("套餐不存在：{plan_id}")))?
            .clone();
        let mut g = self.lock()?;
        g.plan_id = plan.plan_id.clone();
        g.used_by_shop.clear();
        self.persist_state(&g)?;
        Ok(PlanView {
            plan_id: plan.plan_id,
            name: plan.name,
            quota_total: plan.quota_total,
            quota_used: 0,
            quota_remaining: plan.quota_total,
            price_cents: plan.price_cents,
        })
    }
}

// ================= 商家上下文（旁路挂接：单商家自营） =================
//
// 商家端「一个老板守一家店」：既不是客服（没有客服 token / 账号体系），
// 又要能转人工、回复、选小妖。这里用旁路结构承接，不改动上面的
// `SupportStore` / `BillingStore` 语义：
//
// * `MerchantStore` 只按 `shop_id` 记两件事：本店选中的小妖、本店标记了 / 转人工了的会话键。
// * 会话本身仍落在 `SupportStore`（复用同一套状态机与回复序号），
//   商家用自己的「本店会话键」直接驱动 `bot → waiting_human → human → closed`。

/// 商家上下文存储：默认内存，服务端用 [`Self::open_db`] 接上 sled 后落盘。
pub struct MerchantStore {
    inner: Mutex<MerchantInner>,
    db: Option<sled::Db>,
}

/// 商家上下文键前缀。
pub const K_MCH_MONSTER: &str = "mch_monster:";
pub const K_MCH_SESSION: &str = "mch_session:";

struct MerchantInner {
    /// shop_id → 选中的小妖 id
    monsters: HashMap<String, String>,
    /// shop_id → 本店的转人工会话键（最近一次）
    active_session: HashMap<String, String>,
}

impl MerchantStore {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(MerchantInner {
                monsters: HashMap::new(),
                active_session: HashMap::new(),
            }),
            db: None,
        }
    }

    pub fn demo() -> Self {
        Self::new()
    }

    /// 接上服务端平台库：本店小妖选择 / 活动会话键从库里回灌。
    pub fn open_db(db: sled::Db) -> Self {
        let mut inner = MerchantInner {
            monsters: HashMap::new(),
            active_session: HashMap::new(),
        };
        for item in db.scan_prefix(K_MCH_MONSTER) {
            let Ok((k, _)) = item else { continue };
            let Ok(key) = std::str::from_utf8(&k) else {
                continue;
            };
            if let Some(v) = db_get_json::<String>(&db, key) {
                inner
                    .monsters
                    .insert(key.trim_start_matches(K_MCH_MONSTER).to_string(), v);
            }
        }
        for item in db.scan_prefix(K_MCH_SESSION) {
            let Ok((k, _)) = item else { continue };
            let Ok(key) = std::str::from_utf8(&k) else {
                continue;
            };
            if let Some(v) = db_get_json::<String>(&db, key) {
                inner
                    .active_session
                    .insert(key.trim_start_matches(K_MCH_SESSION).to_string(), v);
            }
        }
        let _ = db.flush();
        crate::applog::info(
            "存储",
            format!(
                "商家状态已从库回灌：店铺小妖选择 {} 家 / 活动会话 {} 家",
                inner.monsters.len(),
                inner.active_session.len()
            ),
        );
        Self {
            inner: Mutex::new(inner),
            db: Some(db),
        }
    }

    fn persist(&self, key: &str, val: &impl Serialize) -> Result<(), ApiError> {
        let bytes = serde_json::to_vec(val)
            .map_err(|e| ApiError::internal(format!("商家状态序列化失败：{e}")))?;
        if let Some(db) = &self.db {
            db.insert(key, bytes)
                .map_err(|e| ApiError::internal(format!("商家状态落盘失败：{e}")))?;
            db.flush()
                .map_err(|e| ApiError::internal(format!("商家状态落盘失败：{e}")))?;
        }
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, MerchantInner>, ApiError> {
        self.inner
            .lock()
            .map_err(|_| ApiError::internal("商家存储锁失败"))
    }

    /// 本店当前选中的小妖；没选过返回 `None`（调用方回落到 `Shop.monster`）。
    pub fn monster_of(&self, shop_id: &str) -> Option<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.monsters.get(shop_id).cloned())
    }

    /// 写回本店选中的小妖（已由调用方校验过 id 合法）。
    pub fn set_monster(&self, shop_id: &str, monster: &str) -> Result<(), ApiError> {
        let mut g = self.lock()?;
        g.monsters
            .insert(shop_id.to_string(), monster.to_string());
        self.persist(
            &format!("{K_MCH_MONSTER}{shop_id}"),
            &monster.to_string(),
        )
    }

    /// 本店当前转人工的会话键（没有返回 `None`）。
    pub fn active_session_of(&self, shop_id: &str) -> Option<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.active_session.get(shop_id).cloned())
    }

    /// 记住本店这次操作的是哪条会话。
    pub fn set_active_session(&self, shop_id: &str, session_id: &str) -> Result<(), ApiError> {
        let mut g = self.lock()?;
        g.active_session
            .insert(shop_id.to_string(), session_id.to_string());
        self.persist(
            &format!("{K_MCH_SESSION}{shop_id}"),
            &session_id.to_string(),
        )
    }
}

impl Default for MerchantStore {
    fn default() -> Self {
        Self::new()
    }
}

// ================= 转人工工单队列 =================

/// 转人工工单队列：默认内存，服务端用 [`Self::open_db`] 接上 sled 后落盘。
///
/// 一个 JSON 数组存全部工单（最多 [`HANDOFF_CAP`] 条），先进先出。
pub struct HandoffQueue {
    inner: Mutex<Vec<HandoffTicket>>,
    db: Option<sled::Db>,
}

/// 队列上限：与原先内存版的 500 条口径一致。
pub const HANDOFF_CAP: usize = 500;
/// 工单队列的键。
pub const K_HANDOFFS: &str = "ho_tickets";

impl HandoffQueue {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Vec::new()),
            db: None,
        }
    }

    /// 接上服务端平台库：已有工单从库里回灌。
    pub fn open_db(db: sled::Db) -> Self {
        let tickets = db_get_json::<Vec<HandoffTicket>>(&db, K_HANDOFFS).unwrap_or_default();
        crate::applog::info("存储", format!("工单队列已从库回灌：{} 条", tickets.len()));
        Self {
            inner: Mutex::new(tickets),
            db: Some(db),
        }
    }

    fn persist(&self, tickets: &[HandoffTicket]) -> Result<(), ApiError> {
        let bytes = serde_json::to_vec(&tickets.to_vec())
            .map_err(|e| ApiError::internal(format!("工单队列序列化失败：{e}")))?;
        if let Some(db) = &self.db {
            db.insert(K_HANDOFFS, bytes)
                .map_err(|e| ApiError::internal(format!("工单队列落盘失败：{e}")))?;
            db.flush()
                .map_err(|e| ApiError::internal(format!("工单队列落盘失败：{e}")))?;
        }
        Ok(())
    }

    /// 新工单入队（超过上限丢最旧的），返回入库后的快照。
    pub fn push(&self, ticket: HandoffTicket) -> Result<Vec<HandoffTicket>, ApiError> {
        let mut g = self
            .inner
            .lock()
            .map_err(|_| ApiError::internal("工单队列锁失败"))?;
        g.push(ticket);
        if g.len() > HANDOFF_CAP {
            g.remove(0);
        }
        self.persist(&g)?;
        Ok(g.clone())
    }

    /// 按店铺过滤列出工单（`None` 列出全部）。
    pub fn list(&self, shop_id: Option<&str>) -> Vec<HandoffTicket> {
        self.inner
            .lock()
            .map(|g| {
                g.iter()
                    .filter(|t| shop_id.map(|s| s == t.shop_id).unwrap_or(true))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 接单：把工单状态改成 accepted 并落库。找不到 → 404。
    pub fn accept(&self, ticket_id: &str) -> Result<HandoffTicket, ApiError> {
        let mut g = self
            .inner
            .lock()
            .map_err(|_| ApiError::internal("工单队列锁失败"))?;
        let t = g
            .iter_mut()
            .find(|t| t.ticket_id == ticket_id)
            .ok_or_else(|| {
                ApiError::not_found(code::NOT_FOUND, format!("工单不存在：{ticket_id}"))
            })?;
        t.status = "accepted".to_string();
        let out = t.clone();
        self.persist(&g)?;
        Ok(out)
    }
}

impl Default for HandoffQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_never_contains_plaintext_and_verifies() {
        let h = hash_password("sanxiao123");
        assert!(h.starts_with("pbkdf2-sha256$"));
        assert!(!h.contains("sanxiao123"), "哈希里绝不能出现明文");
        assert!(verify_password(&h, "sanxiao123"));
        assert!(!verify_password(&h, "sanxiao124"));
        // 同一个密码两次哈希不一样（盐不同）。
        assert_ne!(h, hash_password("sanxiao123"));
    }

    #[test]
    fn verify_rejects_garbage_hash() {
        for bad in ["", "plain", "pbkdf2-sha256$0$a$b", "md5$1$a$b"] {
            assert!(!verify_password(bad, "x"), "坏哈希 {bad:?} 应校验失败");
        }
    }

    #[test]
    fn login_failure_is_uniform_and_has_no_token() {
        let store = SupportStore::demo();
        let err = store
            .login(&SupportLoginRequest {
                username: DEMO_SUPPORT_USER.to_string(),
                password: "wrong".to_string(),
            })
            .unwrap_err();
        assert_eq!(err.code, code::SUPPORT_LOGIN_FAILED);
        let err2 = store
            .login(&SupportLoginRequest {
                username: "nobody".to_string(),
                password: "whatever".to_string(),
            })
            .unwrap_err();
        assert_eq!(err2.code, err.code, "不存在的账号和密码错必须返回同一个错误码");
        assert_eq!(err2.message, err.message);
    }

    #[test]
    fn login_issues_opaque_token_that_can_be_verified() {
        let store = SupportStore::demo();
        let resp = store
            .login(&SupportLoginRequest {
                username: DEMO_SUPPORT_USER.to_string(),
                password: DEMO_SUPPORT_PASSWORD.to_string(),
            })
            .unwrap();
        assert_eq!(resp.token.len(), 64);
        assert!(!resp.token.contains(DEMO_SUPPORT_PASSWORD));
        assert_eq!(store.verify_token(&resp.token).unwrap(), DEMO_SUPPORT_USER);
        assert_eq!(
            store.verify_token("nope").unwrap_err().code,
            code::SUPPORT_TOKEN_INVALID
        );
        store.logout(&resp.token);
        assert_eq!(
            store.verify_token(&resp.token).unwrap_err().code,
            code::SUPPORT_TOKEN_INVALID
        );
    }

    #[test]
    fn state_machine_rejects_illegal_transitions_with_code() {
        let store = SupportStore::demo();
        // bot → waiting_human 合法
        store.request_human("s1", "shop-1", "pseudo-1", "我要找人工").unwrap();
        // 再次转人工（waiting_human → waiting_human）非法
        let e = store.request_human("s1", "shop-1", "pseudo-1", "再转").unwrap_err();
        assert_eq!(e.code, code::HANDOFF_ILLEGAL_STATE);
        // 直接给 bot 会话回消息：不存在会话 → 404 而不是静默
        let e = store.reply("missing", "kefu", "hi").unwrap_err();
        assert_eq!(e.code, code::SUPPORT_SESSION_NOT_FOUND);
        // 未接单（waiting_human）就回复：状态先于归属，409 而不是 403。
        let e = store.reply("s1", "kefu", "hi").unwrap_err();
        assert_eq!(e.code, code::HANDOFF_ILLEGAL_STATE);
    }

    #[test]
    fn claim_is_mutually_exclusive() {
        let store = SupportStore::demo();
        store.request_human("s2", "shop-1", "pseudo-2", "人工").unwrap();
        // 同一把锁下条件更新：第一次成功，第二次被拒。
        store.claim("s2", "kefu-a").unwrap();
        let e = store.claim("s2", "kefu-b").unwrap_err();
        assert_eq!(e.code, code::HANDOFF_ALREADY_CLAIMED);
        // 自己重复接单是幂等成功。
        assert_eq!(store.claim("s2", "kefu-a").unwrap().state, "human");
    }

    #[test]
    fn pending_sorted_by_wait_desc() {
        let store = SupportStore::demo();
        // 用不同 queued_ms 制造等待时长差：先建的在前面等得更久。
        store.request_human("old", "shop-1", "p", "第一条").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        store.request_human("new", "shop-2", "p", "第二条").unwrap();
        let items = store.pending(&HashMap::new()).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].session_id, "old", "等最久的排第一");
        assert!(items[0].wait_ms >= items[1].wait_ms);
        assert_eq!(items[0].last_message_summary, "第一条");
    }

    /// 待接待列表的**精确顺序**：不靠 sleep，直接给定排队时刻，把全序钉死。
    ///
    /// 覆盖三种键：等待时长倒序 → 创建时刻正序 → session_id 字典序。
    /// 反复取 20 次，每次结果必须一模一样（不依赖 HashMap 迭代顺序）。
    #[test]
    fn pending_order_is_exact_and_repeatable() {
        let store = SupportStore::demo();
        let now = now_ms();
        let queued = |ago_ms: i64| now - ago_ms;
        // 排队先后：a(最久) / b / c / d / e / f
        store
            .request_human_at("sess-a", "shop-1", "p", "a", queued(6000))
            .unwrap();
        store
            .request_human_at("sess-b", "shop-1", "p", "b", queued(5000))
            .unwrap();
        store
            .request_human_at("sess-c", "shop-1", "p", "c", queued(4000))
            .unwrap();
        store
            .request_human_at("sess-d", "shop-1", "p", "d", queued(2000))
            .unwrap();
        store
            .request_human_at("sess-e", "shop-1", "p", "e", queued(2000))
            .unwrap();
        store
            .request_human_at("sess-f", "shop-1", "p", "f", queued(2000))
            .unwrap();
        // 已接单的不该出现在待接待列表里。
        store.request_human("sess-claimed", "shop-1", "p", "x").unwrap();
        store.claim("sess-claimed", "kefu-a").unwrap();

        let mut first: Option<Vec<String>> = None;
        for round in 0..20 {
            let items = store.pending(&HashMap::new()).unwrap();
            let ids: Vec<String> = items.iter().map(|i| i.session_id.clone()).collect();
            assert_eq!(
                ids,
                vec!["sess-a", "sess-b", "sess-c", "sess-d", "sess-e", "sess-f"],
                "第 {round} 次取待接待列表顺序不对：{ids:?}"
            );
            // 等待时长必须严格递减（同排队时刻的 d/e/f 用后两个键分先后）。
            let waits: Vec<i64> = items.iter().map(|i| i.wait_ms).collect();
            for w in waits.windows(2) {
                assert!(w[0] >= w[1], "等待时长必须不增：{waits:?}");
            }
            match &first {
                None => first = Some(ids),
                Some(f) => assert_eq!(f, &ids, "同一批会话两次取列表顺序不一致"),
            }
        }
        // 等待时长的绝对值也对得上（允许取列表时时钟走 ~几十毫秒）。
        let items = store.pending(&HashMap::new()).unwrap();
        let delta = (items[0].wait_ms - 6000).abs();
        assert!(delta < 2000, "最久的那条等待时长应约为 6000ms，实际 {}", items[0].wait_ms);
    }

    #[test]
    fn reply_requires_ownership_and_delivers_to_visitor() {
        let store = SupportStore::demo();
        store.request_human("s3", "shop-1", "p", "人工").unwrap();
        store.claim("s3", "kefu-a").unwrap();
        // 别的客服不能替他回。
        assert_eq!(
            store.reply("s3", "kefu-b", "抢答").unwrap_err().code,
            code::SUPPORT_FORBIDDEN_SESSION
        );
        let r = store.reply("s3", "kefu-a", "您好，我是人工客服").unwrap();
        assert_eq!(r.seq, 1);
        let (state, msgs, next) = store.visitor_messages("s3", 0).unwrap();
        assert_eq!(state, SessionState::Human);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].text, "您好，我是人工客服");
        assert_eq!(next, 1);
        // after=1 拉不到旧消息（增量语义）
        let (_, msgs2, _) = store.visitor_messages("s3", 1).unwrap();
        assert!(msgs2.is_empty());
    }

    #[test]
    fn offline_support_is_requeued_not_stuck() {
        let store = SupportStore::demo();
        store.request_human("s4", "shop-1", "p", "人工").unwrap();
        store.claim("s4", "kefu-a").unwrap();
        // 现在是 offline（没有该客服 token），reap 应退回 waiting_human。
        let reaped = store.reap_offline(now_ms());
        assert_eq!(reaped, vec!["s4".to_string()]);
        assert_eq!(store.session_view("s4").unwrap().state, "waiting_human");
        // 回到队列后能被另一个客服接。
        store.claim("s4", "kefu-b").unwrap();
    }

    #[test]
    fn billing_quota_exhausts_with_central_code() {
        let b = BillingStore::demo();
        assert_eq!(b.quota("shop-a").unwrap().quota_remaining, 20);
        for _ in 0..20 {
            b.consume_one("shop-a").unwrap();
        }
        let e = b.consume_one("shop-a").unwrap_err();
        assert_eq!(e.code, code::QUOTA_EXHAUSTED);
        assert_eq!(e.status, 402);
    }

    /// 额度按店记：A 店打满不影响 B 店；没带店铺的落未绑定那一格。
    #[test]
    fn billing_quota_is_per_shop() {
        let b = BillingStore::demo();
        for _ in 0..20 {
            b.consume_one("shop-a").unwrap();
        }
        assert_eq!(b.consume_one("shop-a").unwrap_err().status, 402);
        // B 店还是整份额度。
        assert_eq!(b.quota("shop-b").unwrap().quota_remaining, 20);
        assert_eq!(b.consume_one("shop-b").unwrap().quota_remaining, 19);
        // 未绑定店铺另算一格，也不受 A 店影响。
        assert_eq!(b.quota("").unwrap().quota_remaining, 20);
        assert_eq!(b.consume_one("").unwrap().quota_remaining, 19);
        // 首尾空白按同一家店归账。
        b.set_quota_used(" shop-b ", 5).unwrap();
        assert_eq!(b.quota("shop-b").unwrap().quota_used, 5);
        // 各店用量能一次列出来。
        let usage = b.usage_by_shop();
        assert_eq!(usage.len(), 3, "应有三格：{usage:?}");
        assert_eq!(usage[0]["shop_id"], "");
        // 未绑定那格只在上面问过 1 次，已用是 1（不是剩余 19）。
        assert_eq!(usage[0]["quota_used"], 1, "未绑定格应记 1 次：{usage:?}");
        assert_eq!(usage[1]["shop_id"], "shop-a");
        assert_eq!(usage[1]["quota_used"], 20);
        assert_eq!(usage[2]["shop_id"], "shop-b");
        assert_eq!(usage[2]["quota_used"], 5);
    }

    #[test]
    fn mock_pay_is_idempotent_and_credits_once() {
        let b = BillingStore::demo();
        let order = b.create_order("pro", None).unwrap();
        assert_eq!(order.status, "pending");
        assert_eq!(order.amount_cents, 9900);
        let (paid, credited) = b.mock_pay(&order.order_id).unwrap();
        assert!(credited);
        assert_eq!(paid.status, "paid");
        // 连打两次：都返回已 paid，但不再入账。
        let (again1, c1) = b.mock_pay(&order.order_id).unwrap();
        let (again2, c2) = b.mock_pay(&order.order_id).unwrap();
        assert!(!c1 && !c2);
        assert_eq!(again1.status, "paid");
        assert_eq!(again2.status, "paid");
        // 入账后套餐已是 pro、额度 0 已用。
        let q = b.quota("shop-a").unwrap();
        assert_eq!(q.plan_id, "pro");
        assert_eq!(q.quota_used, 0);
    }

    #[test]
    fn order_amount_must_be_positive_cents() {
        let b = BillingStore::demo();
        assert_eq!(
            b.create_order("pro", Some(0)).unwrap_err().code,
            code::ORDER_AMOUNT_INVALID
        );
        assert_eq!(
            b.create_order("nope", None).unwrap_err().code,
            code::PLAN_UNKNOWN
        );
    }

    #[test]
    fn mock_fail_leaves_order_pending() {
        let b = BillingStore::demo();
        let o = b.create_order("free", None).unwrap_err();
        // free 价格 0 → 非法金额（演示口径：免费套餐不开单）
        assert_eq!(o.code, code::ORDER_AMOUNT_INVALID);
        let o = b.create_order("pro", None).unwrap();
        assert_eq!(b.mock_fail(&o.order_id).unwrap().status, "pending");
    }

    // ---------- 落库：关库再用同一文件打开，状态必须回灌 ----------

    fn temp_db(tag: &str) -> (sled::Db, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "sanguai-support-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        (sled::open(&dir).expect("打开临时 sled 库失败"), dir)
    }

    #[test]
    fn support_store_reopens_with_login_token_and_session_state() {
        let (db, dir) = temp_db("reopen");
        let token;
        {
            let s = SupportStore::open_db(db.clone(), Accounts::demo());
            let login = s
                .login(&SupportLoginRequest {
                    username: DEMO_SUPPORT_USER.to_string(),
                    password: DEMO_SUPPORT_PASSWORD.to_string(),
                })
                .expect("登录失败");
            token = login.token.clone();
            s.request_human_at("sess-unit-1", "shop-u", "pseudo", "要人工", now_ms())
                .expect("转人工失败");
            s.claim("sess-unit-1", DEMO_SUPPORT_USER).expect("接单失败");
        }
        db.flush().unwrap();
        drop(db);

        // 同一个路径重新打开 = 模拟进程重启（sled 同一路径不能同时开两次，所以先 drop）。
        let db2 = sled::open(&dir).expect("重新打开 sled 库失败");
        let again = SupportStore::open_db(db2, Accounts::demo());
        let mine = again.my_sessions(DEMO_SUPPORT_USER).expect("重启后读不到我的会话");
        assert_eq!(mine.len(), 1, "重启后会话数不对：{mine:?}");
        assert_eq!(mine[0].session_id, "sess-unit-1");
        assert_eq!(mine[0].state, "human", "重启后会话状态丢了");
        assert_eq!(mine[0].assigned_to.as_deref(), Some(DEMO_SUPPORT_USER));
        // 原 token 在内存里已清空，但库里还在，重新登录不是必须的：
        assert_eq!(
            again.verify_token(&token).expect("重启后原客服 token 应仍然有效"),
            DEMO_SUPPORT_USER
        );
        again.logout(&token);
        assert!(again.verify_token(&token).is_err(), "登出后 token 应失效");
    }

    #[test]
    fn billing_store_reopens_with_per_shop_quota_and_orders() {
        let (db, dir) = temp_db("billing-reopen");
        let order_id;
        {
            let b = BillingStore::open_db(db.clone());
            b.consume_one("shop-a").unwrap();
            b.consume_one("shop-a").unwrap();
            b.consume_one("shop-b").unwrap();
            order_id = b.create_order("pro", None).unwrap().order_id;
        }
        db.flush().unwrap();
        drop(db);

        let db2 = sled::open(&dir).expect("重新打开 sled 库失败");
        let again = BillingStore::open_db(db2);
        // 按店铺各算各的，重启后必须还是 2 / 1。
        assert_eq!(again.quota("shop-a").unwrap().quota_used, 2);
        assert_eq!(again.quota("shop-b").unwrap().quota_used, 1);
        // 未支付订单也要还在。
        let order = again.order(&order_id).expect("重启后订单丢了");
        assert_eq!(order.status, "pending");
        // 支付后再开一次：套餐变 pro、额度清零、订单 paid 都要从库里读回来。
        let (paid, credited) = again.mock_pay(&order_id).unwrap();
        assert!(credited);
        assert_eq!(paid.status, "paid");
        drop(again);
        let db3 = sled::open(&dir).expect("第三次打开 sled 库失败");
        let third = BillingStore::open_db(db3);
        assert_eq!(third.quota("shop-a").unwrap().plan_id, "pro");
        assert_eq!(third.quota("shop-a").unwrap().quota_used, 0);
        assert_eq!(third.order(&order_id).unwrap().status, "paid");
    }

    #[test]
    fn handoff_queue_reopens_with_accepted_ticket() {
        let (db, dir) = temp_db("handoff-reopen");
        let tid;
        {
            let q = HandoffQueue::open_db(db.clone());
            let t = HandoffTicket {
                ticket_id: "t-unit-1".to_string(),
                status: "pending".to_string(),
                shop_id: "shop-h".to_string(),
                session_id: "sess-h".to_string(),
                channel: "visitor".to_string(),
                reason: "user_request".to_string(),
                created_ms: now_ms(),
            };
            tid = t.ticket_id.clone();
            q.push(t).unwrap();
            q.accept(&tid).expect("接工单失败");
        }
        db.flush().unwrap();
        drop(db);

        let db2 = sled::open(&dir).expect("重新打开 sled 库失败");
        let again = HandoffQueue::open_db(db2);
        let list = again.list(Some("shop-h"));
        assert_eq!(list.len(), 1, "重启后工单数不对：{list:?}");
        assert_eq!(list[0].status, "accepted", "重启后工单状态丢了");
    }
}
