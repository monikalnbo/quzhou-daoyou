//! 统一 API 契约（唯一代码真源；文档真源是 `docs/api-contract.md`）。
//!
//! 三端（游客 / 商家 / 后台）所有 HTTP 调用共用这一份响应外壳与错误码：
//!
//! ```json
//! { "code": 0, "message": "ok", "data": ..., "request_id": "req-..." }
//! ```
//!
//! * `code`：0 表示成功；非 0 由 [`code`] 里的常量集中定义，任何端点不得自创。
//! * `message`：给人看的中文说明（成功时固定 "ok"）。
//! * `data`：业务数据；失败时为 null。
//! * `request_id`：每个请求现场生成，同时写进响应头 `X-Request-Id` 与后台日志，
//!   用于把「用户看到的报错」和「后台日志 / 埋点」对上号。
//!
//! 版本：路径统一 `/v1` 前缀。不兼容变更 → 新增 `/v2`，旧 `/v1` 至少保留一个
//! 发布周期（见 docs/api-contract.md「版本策略」）。

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

/// 当前契约版本前缀（路径用：`/v1/...`）。
pub const API_VERSION: &str = "v1";

/// 统一的业务 / 协议错误码。**只在这里定义**。
pub mod code {
    pub const OK: i32 = 0;
    pub const BAD_REQUEST: i32 = 40001;
    pub const UNAUTHORIZED: i32 = 40101;
    pub const FORBIDDEN: i32 = 40301;
    pub const NOT_FOUND: i32 = 40401;
    pub const CONFLICT: i32 = 40901;
    pub const RATE_LIMITED: i32 = 42901;
    pub const INTERNAL: i32 = 50001;
    pub const STORAGE: i32 = 50002;

    // ---- 客服上下文（16~21 项）----
    /// 账号或密码不对（不区分「账号不存在」与「密码错」——避免账号探测）。
    pub const SUPPORT_LOGIN_FAILED: i32 = 40102;
    /// 客服 token 无效 / 过期 / 已登出。
    pub const SUPPORT_TOKEN_INVALID: i32 = 40103;
    /// 已登录客服无权操作这条会话（不属于自己）。
    pub const SUPPORT_FORBIDDEN_SESSION: i32 = 40302;
    /// 会话当前状态不允许这次操作（状态机拒绝）。
    pub const HANDOFF_ILLEGAL_STATE: i32 = 40902;
    /// 已被别的客服接单（抢单互斥失败）。
    pub const HANDOFF_ALREADY_CLAIMED: i32 = 40903;
    /// 会话不存在。
    pub const SUPPORT_SESSION_NOT_FOUND: i32 = 40402;

    // ---- 计费上下文（22~26 项）----
    /// 额度用尽（游客端 / 商家端都要能读到这句）。
    pub const QUOTA_EXHAUSTED: i32 = 40201;
    /// 订单不存在。
    pub const ORDER_NOT_FOUND: i32 = 40403;
    /// 订单当前状态不允许这次操作（幂等重复支付按成功处理，不算错误）。
    pub const ORDER_ILLEGAL_STATE: i32 = 40904;
    /// 套餐 id 不认识。
    pub const PLAN_UNKNOWN: i32 = 40004;
    /// 金额非法（必须正整数分）。
    pub const ORDER_AMOUNT_INVALID: i32 = 40005;

    /// HTTP 状态码 → 契约错误码（集中映射，端点不自创）。
    pub fn from_status(status: u16) -> i32 {
        match status {
            200..=299 => OK,
            400..=499 => match status {
                401 => UNAUTHORIZED,
                403 => FORBIDDEN,
                404 => NOT_FOUND,
                409 => CONFLICT,
                429 => RATE_LIMITED,
                _ => BAD_REQUEST,
            },
            500 => INTERNAL,
            _ => INTERNAL,
        }
    }

    /// 错误码 → 默认中文说明（响应 message 为空时兜底）。
    pub fn text(code: i32) -> &'static str {
        match code {
            OK => "ok",
            BAD_REQUEST => "请求参数不合法",
            UNAUTHORIZED => "鉴权失败：X-App-Token 不正确",
            FORBIDDEN => "没有权限访问该资源",
            NOT_FOUND => "资源不存在",
            CONFLICT => "资源冲突",
            RATE_LIMITED => "请求过于频繁，请稍后再试",
            INTERNAL => "服务内部错误",
            STORAGE => "存储错误",
            SUPPORT_LOGIN_FAILED => "账号或密码不正确",
            SUPPORT_TOKEN_INVALID => "客服登录已失效，请重新登录",
            SUPPORT_FORBIDDEN_SESSION => "这条会话不属于当前客服",
            HANDOFF_ILLEGAL_STATE => "会话当前状态不允许该操作",
            HANDOFF_ALREADY_CLAIMED => "这条会话已被其他客服接单",
            SUPPORT_SESSION_NOT_FOUND => "会话不存在",
            QUOTA_EXHAUSTED => "本套餐额度已用尽，请升级套餐",
            ORDER_NOT_FOUND => "订单不存在",
            ORDER_ILLEGAL_STATE => "订单当前状态不允许该操作",
            PLAN_UNKNOWN => "套餐不存在",
            ORDER_AMOUNT_INVALID => "金额必须是正整数（单位：分）",
            _ => "未知错误",
        }
    }
}

/// 统一响应外壳。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Envelope<T> {
    pub code: i32,
    pub message: String,
    pub data: Option<T>,
    pub request_id: String,
}

impl<T> Envelope<T> {
    pub fn ok(data: T, request_id: impl Into<String>) -> Self {
        Self {
            code: code::OK,
            message: "ok".to_string(),
            data: Some(data),
            request_id: request_id.into(),
        }
    }

    pub fn err(code: i32, message: impl Into<String>, request_id: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            code,
            message: if message.trim().is_empty() {
                code::text(code).to_string()
            } else {
                message
            },
            data: None,
            request_id: request_id.into(),
        }
    }
}

static REQ_SEQ: AtomicU64 = AtomicU64::new(0);

/// 生成一个请求 id：`req-<UTC 毫秒>-<进程内序号>`。
/// 不放进任何业务标识，只用于日志关联。
pub fn new_request_id() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let n = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("req-{ms}-{n:04}")
}

/// 客户端解析响应：优先按统一外壳取 `data`；`code != 0` 返回可读错误。
///
/// 兼容期：如果响应体没有 `code` 字段（旧版后台），把整个 body 当业务数据。
pub fn unwrap_envelope<T: for<'de> Deserialize<'de>>(
    value: serde_json::Value,
) -> Result<T, String> {
    let Some(code) = value.get("code").and_then(|c| c.as_i64()) else {
        return serde_json::from_value(value).map_err(|e| format!("响应解析失败：{e}"));
    };
    if code != code::OK as i64 {
        let rid = value
            .get("request_id")
            .and_then(|v| v.as_str())
            .unwrap_or("-");
        let msg = value
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| code::text(code as i32));
        return Err(format!("{msg}（code={code}，request_id={rid}）"));
    }
    let data = value
        .get("data")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    serde_json::from_value(data).map_err(|e| format!("响应解析失败：{e}"))
}

/// 服务端中间件用：把处理器产出的响应体统一包成外壳。
///
/// * body 本来就是外壳（自带 `code`）→ 只补上本次 `request_id`（缺才补）。
/// * body 是合法 JSON 业务数据 → `{code:0,message:"ok",data:<body>,request_id}`。
/// * body 不是 JSON（旧端点的纯文本错误）→ 按 `status` 映射错误码，文本进 message。
pub fn envelope_bytes(status: u16, rid: &str, body: &[u8]) -> Vec<u8> {
    let parsed: Option<serde_json::Value> = serde_json::from_slice(body).ok();
    let out = match parsed {
        Some(serde_json::Value::Object(mut map)) if map.contains_key("code") => {
            if !map.get("request_id").map(|v| v.is_string()).unwrap_or(false) {
                map.insert(
                    "request_id".to_string(),
                    serde_json::Value::String(rid.to_string()),
                );
            }
            serde_json::Value::Object(map)
        }
        Some(v) => serde_json::to_value(Envelope::ok(v, rid)).unwrap_or_default(),
        None => {
            let text = String::from_utf8_lossy(body).trim().to_string();
            let msg = if text.is_empty() {
                code::text(code::from_status(status)).to_string()
            } else {
                text
            };
            serde_json::to_value(Envelope::<serde_json::Value>::err(
                code::from_status(status),
                msg,
                rid,
            ))
            .unwrap_or_default()
        }
    };
    serde_json::to_vec(&out).unwrap_or_default()
}

impl ApiError {
    /// 转成统一外壳。`request_id` 与 `X-Request-Id` 头一致。
    ///
    /// 安全底线：错误 message 只写人能看懂的原因，**绝不带 token / 密码 / 手机号**。
    pub fn to_envelope(&self, rid: &str) -> Envelope<serde_json::Value> {
        Envelope::err(self.code, self.message.clone(), rid)
    }
}

// ---------------- 可转人工（handoff）契约对象 ----------------

/// 请求转人工。
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct HandoffRequest {
    pub session_id: Option<String>,
    pub shop_id: Option<String>,
    /// visitor / shop
    pub channel: Option<String>,
    /// 触发原因（简短枚举，不放聊天原文）
    pub reason: Option<String>,
    /// 客户端发起时刻（UTC 毫秒），服务端补记埋点时用。
    #[serde(default)]
    pub client_ts: Option<i64>,
}

/// 人工工单。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct HandoffTicket {
    pub ticket_id: String,
    /// pending / accepted / closed
    pub status: String,
    pub shop_id: String,
    pub session_id: String,
    pub channel: String,
    pub reason: String,
    pub created_ms: i64,
}

/// 商家接受转人工。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AcceptHandoff {
    pub ticket_id: String,
}

/// 埋点批次上报（POST /v1/events）。
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct EventBatch {
    #[serde(default)]
    pub events: Vec<serde_json::Value>,
    /// 可选：随批次一起上报的一条全链路追踪（客户端侧的那一段）。
    /// 服务端按 `trace_id` 幂等落盘，重试/重传不会产生重复记录。
    #[serde(default)]
    pub trace: Option<serde_json::Value>,
}

/// 运行日志批次上报（POST /v1/logs）。
///
/// 每条 `logs` 是一个自包含的日志行（含 `app` / `level` / `channel` /
/// `message` / `ts`），服务端只追加落盘，不改写内容。
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct LogBatch {
    #[serde(default)]
    pub logs: Vec<serde_json::Value>,
}

/// 从错误文本里尽量提取 HTTP 状态（埋点 api_error 用；拿不到记 0）。
pub fn status_from_error_text(text: &str) -> u16 {
    let marker = "HTTP ";
    if let Some(pos) = text.find(marker) {
        let rest = &text[pos + marker.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        return digits.parse().unwrap_or(0);
    }
    0
}

// ---------------- 客服 / 计费契约对象（16~30 项） ----------------

/// 会话状态机（转人工）：`bot → waiting_human → human → closed`。
/// 只允许白名单里的迁移，其余一律 [`code::HANDOFF_ILLEGAL_STATE`]。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// 机器人自动答复中。
    Bot,
    /// 访客已请求人工，排队等客服接单。
    WaitingHuman,
    /// 已有客服接单，人工对话中。
    Human,
    /// 已结束（客服结束或访客离开）。
    Closed,
}

impl SessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Bot => "bot",
            SessionState::WaitingHuman => "waiting_human",
            SessionState::Human => "human",
            SessionState::Closed => "closed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bot" => Some(SessionState::Bot),
            "waiting_human" => Some(SessionState::WaitingHuman),
            "human" => Some(SessionState::Human),
            "closed" => Some(SessionState::Closed),
            _ => None,
        }
    }

    /// 合法迁移白名单（**唯一真源**，文档与实现都指这里）。
    ///
    /// * bot → waiting_human（访客点「转人工」）
    /// * waiting_human → human（客服接单）
    /// * waiting_human → closed（访客取消 / 队列超时放弃）
    /// * human → closed（客服结束 / 访客离开）
    /// * human → waiting_human（客服掉线或超时，自动回队列）
    pub fn transition_allowed(from: SessionState, to: SessionState) -> bool {
        matches!(
            (from, to),
            (SessionState::Bot, SessionState::WaitingHuman)
                | (SessionState::WaitingHuman, SessionState::Human)
                | (SessionState::WaitingHuman, SessionState::Closed)
                | (SessionState::Human, SessionState::Closed)
                | (SessionState::Human, SessionState::WaitingHuman)
        )
    }

    /// 迁移被拒时统一返回这个错误（**不静默吞**）。
    pub fn illegal(from: SessionState, to: SessionState) -> ApiError {
        ApiError::new(
            409,
            code::HANDOFF_ILLEGAL_STATE,
            format!(
                "状态迁移被拒绝：{} → {} 不是合法迁移（允许：bot→waiting_human、waiting_human→human、waiting_human→closed、human→closed、human→waiting_human）",
                from.as_str(),
                to.as_str()
            ),
        )
    }
}

/// 订单状态机：`pending → paid → refunded`，或 `pending → cancelled`。
/// 重复支付（已 paid 再打 mock-pay）按**幂等成功**处理，不是非法迁移。
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrderState {
    Pending,
    Paid,
    Refunded,
    Cancelled,
}

impl OrderState {
    pub fn as_str(self) -> &'static str {
        match self {
            OrderState::Pending => "pending",
            OrderState::Paid => "paid",
            OrderState::Refunded => "refunded",
            OrderState::Cancelled => "cancelled",
        }
    }

    pub fn transition_allowed(from: OrderState, to: OrderState) -> bool {
        matches!(
            (from, to),
            (OrderState::Pending, OrderState::Paid)
                | (OrderState::Pending, OrderState::Cancelled)
                | (OrderState::Paid, OrderState::Refunded)
        )
    }
}

/// 带确定业务错误码的接口错误。处理器统一返回它，由 HTTP 层转成外壳。
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub code: i32,
    pub message: String,
}

impl ApiError {
    pub fn new(status: u16, code: i32, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            status,
            code,
            message: if message.trim().is_empty() {
                crate::api_contract::code::text(code).to_string()
            } else {
                message
            },
        }
    }

    pub fn bad_request(code: i32, message: impl Into<String>) -> Self {
        Self::new(400, code, message)
    }

    pub fn unauthorized(code: i32, message: impl Into<String>) -> Self {
        Self::new(401, code, message)
    }

    pub fn forbidden(code: i32, message: impl Into<String>) -> Self {
        Self::new(403, code, message)
    }

    pub fn not_found(code: i32, message: impl Into<String>) -> Self {
        Self::new(404, code, message)
    }

    pub fn conflict(code: i32, message: impl Into<String>) -> Self {
        Self::new(409, code, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, code::INTERNAL, message)
    }
}

/// 客服登录请求（密码只在内存里比对，绝不落日志）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SupportLoginRequest {
    pub username: String,
    pub password: String,
}

/// 客服登录成功返回：不透明随机 token。
///
/// v0.3.0 起服务端把签发记录落库（`svc_issued:<token>`），**进程重启后 token 仍然有效**
/// （有效期 12 小时，登出即删）。

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SupportLoginResponse {
    pub token: String,
    pub username: String,
    pub display_name: String,
    /// support（与商家账号权限隔离）
    pub role: String,
}

/// 待接待列表项（按 `wait_ms` 倒序返回）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SupportPendingItem {
    pub session_id: String,
    /// 游客匿名标识（埋点里的 user_pseudo_id，绝不含手机号 / 姓名）
    pub visitor_pseudo: String,
    pub wait_ms: i64,
    /// 最近一条消息摘要（截断，最多 40 字）
    pub last_message_summary: String,
    pub shop_id: String,
    pub shop_name: String,
    pub state: String,
    pub created_ms: i64,
}

/// 客服回复。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SupportReplyRequest {
    pub text: String,
}

/// 客服接单请求。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SupportClaimRequest {
    pub session_id: String,
}

/// 游客 / 商家请求转人工（客服上下文入口）。
///
/// `visitor_pseudo` 只能是匿名标识（埋点同款 user_pseudo_id），
/// **不允许**带手机号 / 身份证 / 姓名。
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct SupportHandoffRequest {
    /// 游客端会话键（客户端本地会话 id）
    pub session_key: String,
    #[serde(default)]
    pub shop_id: Option<String>,
    /// visitor / merchant
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub visitor_pseudo: String,
    /// 最近一条消息摘要（截断后展示，不是全文归档）
    #[serde(default)]
    pub message: String,
    /// 客户端点击「转人工」的时刻（UTC 毫秒）。服务端补记埋点时用它，
    /// 这样漏斗事件的时间就是游客真实发起的时间，而不是服务端处理的时间。
    #[serde(default)]
    pub client_ts: Option<i64>,
}

/// 回复成功返回（SEQ 供游客端增量拉取）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SupportReplyResponse {
    pub session_id: String,
    pub seq: u64,
    pub text: String,
    pub created_ms: i64,
}

/// 会话状态视图（客服端 / 游客端共用）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SupportSessionView {
    pub session_id: String,
    pub state: String,
    pub shop_id: String,
    pub assigned_to: Option<String>,
    pub ticket_id: String,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// 客服端回看整段会话：会话状态 + 游客最近一条消息摘要 + 已发出的回复。
/// 后台不保存游客聊天原文，客服端只展示摘要（隐私约束）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SupportConversationView {
    pub session_id: String,
    pub state: String,
    pub shop_id: String,
    /// 游客匿名标识（埋点里的 user_pseudo_id，不含手机号 / 姓名）
    pub visitor_pseudo: String,
    /// 游客最近一条消息摘要（截断）
    pub visitor_summary: String,
    pub assigned_to: Option<String>,
    /// 客服回复，按 seq 递增
    pub replies: Vec<SupportReplyResponse>,
    /// 下次轮询该传的 after
    pub next_after: u64,
}

/// 游客端轮询人工消息：`after` 为上次收到的 seq（默认 0）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct VisitorMessagesResponse {
    pub session_id: String,
    pub state: String,
    /// 客服回复（只含人工客服发的，不含 bot）
    pub messages: Vec<SupportReplyResponse>,
    /// 下次轮询该传的 after
    pub next_after: u64,
}

/// 套餐（free / pro）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PlanView {
    pub plan_id: String,
    pub name: String,
    /// 额度上限（次数）
    pub quota_total: u64,
    pub quota_used: u64,
    pub quota_remaining: u64,
    /// 升级价格（整数分）；free 为 0
    pub price_cents: i64,
}

/// 额度视图（管理视图：商家端 / 服务端）。
///
/// 含套餐标识与内部计数；**不下发给游客端** —— 游客端只看 `VisitorQuotaView`。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct QuotaView {
    pub plan_id: String,
    pub quota_total: u64,
    pub quota_used: u64,
    pub quota_remaining: u64,
}

/// 游客端额度视图：只回答「现在还能问几次」，不暴露套餐标识、总额度、
/// 已用计数等内部字段。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct VisitorQuotaView {
    /// 还能问几次（0 = 今天免费次数用完了）
    pub remaining: u64,
}

impl From<&QuotaView> for VisitorQuotaView {
    fn from(q: &QuotaView) -> Self {
        Self {
            remaining: q.quota_remaining,
        }
    }
}

/// 创建订单。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CreateOrderRequest {
    pub plan_id: String,
    /// 金额（整数分）。省略时取套餐定价；给了必须 > 0。
    pub amount_cents: Option<i64>,
}

/// 订单视图。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct OrderView {
    pub order_id: String,
    pub plan_id: String,
    /// 整数分（**全系统金额只用整数分**）
    pub amount_cents: i64,
    pub status: String,
    pub created_ms: i64,
    pub paid_ms: Option<i64>,
    pub refunded_ms: Option<i64>,
    /// 额度是否已入账（幂等标记：重复回调只生效一次）
    pub credited: bool,
}

/// 切换套餐。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PlanChangeRequest {
    pub plan_id: String,
}

// ================= 商家上下文（旁路挂接：单商家自营） =================
//
// 商家端是「一个老板守一家店」的单人视图：不排队、不抢单、不切号。
// 这里的接口全部只按 `shop_id` 取本店数据，不引入客服账号体系；
// 复用既有的统一外壳、错误码与会话状态机，不改动客服 / 计费存储。

/// 商家额度视图：商家端顶部要显示「套餐名 · 今日剩余 N 次（已用 M / 共 T 次）」。
///
/// 比游客受控视图多出套餐标识与内部计数，但**不带客服管理面的订单字段**，
/// 也不会出现在游客白名单里（游客只看 `VisitorQuotaView`）。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct MerchantQuotaView {
    pub plan_id: String,
    /// 套餐展示名（「免费版」「专业版」）
    pub plan_name: String,
    pub quota_total: u64,
    pub quota_used: u64,
    pub quota_remaining: u64,
}

impl MerchantQuotaView {
    /// 由计费存储的当前套餐 + 额度算出（唯一来源在服务端，客户端只展示）。
    pub fn from_parts(plan: &crate::support::Plan, used: u64) -> Self {
        Self {
            plan_id: plan.plan_id.clone(),
            plan_name: plan.name.clone(),
            quota_total: plan.quota_total,
            quota_used: used,
            quota_remaining: plan.quota_total.saturating_sub(used),
        }
    }
}

/// 商家端小妖选择：把「这家店值班的是哪只小妖」写回后台。
///
/// `monster` 取 `monsters()` 里的 id（巡街独角怪 / 县学塘白布怪 / 蛟池塘鸭怪）。
/// 选中哪只，游客来问时的自动回复人设就是哪只（人设由 domain 的 PersonaService 决定）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MonsterSelectRequest {
    pub monster: String,
}

/// 商家端小妖配置视图（读回来用）。
///
/// `monster` 是当前值班小妖；`options` 是全量可选小妖（id + 名字 + 逗号分隔的别名），
/// 让商家端不必把三只小妖的名字硬编码在界面里——后台改了一个名字，前端下次拉取即变。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MerchantMonsterView {
    pub shop_id: String,
    pub monster: String,
    pub monster_name: String,
    pub options: Vec<MonsterOption>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MonsterOption {
    pub id: String,
    pub name: String,
}

/// 商家端发起的转人工：`bot → waiting_human`。
///
/// 与游客的 `/support/request` 复用同一张 `SupportSessionView` 和同一套状态机，
/// 只是商家端没有「游客会话键」，会话键由本店 `shop_id` 派生（见服务端处理函数）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MerchantHandoffRequest {
    pub shop_id: String,
    /// 点「转人工」那一刻看到的本店自动回复摘要（截断展示，不归档原文）
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub client_ts: Option<i64>,
}

/// 商家端回复：`human → human`（同一会话内追加一条人工回复）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MerchantReplyRequest {
    pub text: String,
}

/// 商家端「当前会话」视图：状态机三态 + 会话键 + 已发出的人工回复。
///
/// `state` 仍是 `bot | waiting_human | human | closed`（与客服侧同一真源），
/// 商家界面据此进入 `自动回复中 → 转人工中 → 人工回复中` 三态。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MerchantSessionView {
    pub session_id: String,
    pub shop_id: String,
    pub state: String,
    pub updated_ms: i64,
    /// 本会话里已发出的人工回复，按 seq 递增
    pub replies: Vec<SupportReplyResponse>,
    /// 下次轮询会话该传的 after（目前整段返回，字段留着给增量对接）
    pub next_after: u64,
    /// 当前会话的最近一条消息摘要（本店最近一条问题的截断摘要）
    pub last_message_summary: String,
}


// ================= 后台总控制端（旁路挂接：可调项集中在这里） =================
//
// 鉴权分两档：
// * `/admin/login` 挂在业务路由上（只校验 `X-App-Token`），用于拿管理员 token；
// * 其余 `/admin/*` 同时接受**管理员 token** 与**客服 token**（两把钥匙都行，
//   方便客服在后台顺手改额度），由 `admin_or_support_auth` 中间件把关。

/// 管理员登录请求。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AdminLoginRequest {
    pub username: String,
    pub password: String,
}

/// 管理员登录结果：不透明 token（内存，重启失效）+ 过期时刻（UTC 毫秒）。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AdminLoginResponse {
    pub token: String,
    pub username: String,
    pub expires_ms: i64,
}

/// 改管理员密码：必须带原密码。
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AdminPasswordRequest {
    pub old_password: String,
    pub new_password: String,
}

/// 改额度 / 套餐的请求。字段省略 = 不改。
///
/// `quota_used` 是商家侧「已用次数」，`quota_total` 改的是套餐总量（套餐表里对应项）。
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct AdminQuotaRequest {
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub quota_used: Option<u32>,
    #[serde(default)]
    pub quota_total: Option<u32>,
}

/// 与 [`MonsterOption`] 同构；商家接口历史上用的名字是 `MonsterOption`，
/// 这里保留别名便于后台 / 控制层复用同一份视图。
pub type MerchantOption = MonsterOption;

/// 审计日志条目（对外视图，与存储结构一致；不含密钥 / 密码）。
pub use crate::platform_admin::AuditEntry as AdminAuditEntry;

/// 路由配置（全局默认 + 每只小妖）。
pub use crate::platform_admin::RoutingConfig as AdminRoutingView;

/// 模型来源（对外快照：`api_key` 已打码）。
pub use crate::platform_admin::ModelSource as AdminModelSource;

/// 小妖人格配置。
pub use crate::platform_admin::PersonaConfig as AdminPersona;

/// 集中端点配置。
pub use crate::platform_admin::EndpointConfig as AdminEndpoints;

/// 一次调用的观测记录。
pub use crate::platform_admin::CallRecord as AdminCallRecord;

/// 调用统计。
pub use crate::platform_admin::CallStats as AdminCallStats;

/// 控制层状态。
pub use crate::platform_admin::ControlLayerStatus as AdminControlStatus;


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_roundtrip() {
        let e = Envelope::ok(vec![1, 2, 3], "req-1");
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["code"], 0);
        assert_eq!(v["message"], "ok");
        assert_eq!(v["request_id"], "req-1");
        assert_eq!(v["data"], serde_json::json!([1, 2, 3]));
        let got: Vec<i32> = unwrap_envelope(v).unwrap();
        assert_eq!(got, vec![1, 2, 3]);
    }

    #[test]
    fn envelope_error_is_readable() {
        let e: Envelope<serde_json::Value> =
            Envelope::err(code::NOT_FOUND, "店铺不存在：x", "req-9");
        let msg = unwrap_envelope::<serde_json::Value>(serde_json::to_value(&e).unwrap())
            .unwrap_err();
        assert!(msg.contains("店铺不存在"), "{msg}");
        assert!(msg.contains("40401"), "{msg}");
    }

    #[test]
    fn legacy_body_without_envelope_still_parses() {
        let got: Vec<i32> = unwrap_envelope(serde_json::json!([1, 2])).unwrap();
        assert_eq!(got, vec![1, 2]);
    }

    #[test]
    fn request_ids_are_unique_and_shaped() {
        let a = new_request_id();
        let b = new_request_id();
        assert!(a.starts_with("req-"));
        assert_ne!(a, b);
    }

    #[test]
    fn status_mapping_is_central() {
        assert_eq!(code::from_status(200), code::OK);
        assert_eq!(code::from_status(400), code::BAD_REQUEST);
        assert_eq!(code::from_status(401), code::UNAUTHORIZED);
        assert_eq!(code::from_status(404), code::NOT_FOUND);
        assert_eq!(code::from_status(409), code::CONFLICT);
        assert_eq!(code::from_status(500), code::INTERNAL);
    }

    #[test]
    fn session_state_machine_whitelist() {
        use SessionState::*;
        // 合法迁移
        assert!(SessionState::transition_allowed(Bot, WaitingHuman));
        assert!(SessionState::transition_allowed(WaitingHuman, Human));
        assert!(SessionState::transition_allowed(WaitingHuman, Closed));
        assert!(SessionState::transition_allowed(Human, Closed));
        assert!(SessionState::transition_allowed(Human, WaitingHuman));
        // 非法迁移必须被拒
        assert!(!SessionState::transition_allowed(Bot, Human));
        assert!(!SessionState::transition_allowed(Bot, Closed));
        assert!(!SessionState::transition_allowed(WaitingHuman, Bot));
        assert!(!SessionState::transition_allowed(Human, Bot));
        assert!(!SessionState::transition_allowed(Closed, Human));
        assert!(!SessionState::transition_allowed(Closed, WaitingHuman));
        // 被拒时有确定错误码，而不是静默吞
        let e = SessionState::illegal(Closed, Human);
        assert_eq!(e.code, code::HANDOFF_ILLEGAL_STATE);
        assert_eq!(e.status, 409);
        assert!(e.message.contains("closed → human"), "{}", e.message);
    }

    #[test]
    fn order_state_machine_whitelist() {
        use OrderState::*;
        assert!(OrderState::transition_allowed(Pending, Paid));
        assert!(OrderState::transition_allowed(Pending, Cancelled));
        assert!(OrderState::transition_allowed(Paid, Refunded));
        assert!(!OrderState::transition_allowed(Paid, Pending));
        assert!(!OrderState::transition_allowed(Paid, Cancelled));
        assert!(!OrderState::transition_allowed(Refunded, Paid));
        assert!(!OrderState::transition_allowed(Cancelled, Paid));
    }

    #[test]
    fn session_state_serde_is_snake_case() {
        for (s, name) in [
            (SessionState::Bot, "bot"),
            (SessionState::WaitingHuman, "waiting_human"),
            (SessionState::Human, "human"),
            (SessionState::Closed, "closed"),
        ] {
            assert_eq!(s.as_str(), name);
            assert_eq!(SessionState::parse(name), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), serde_json::json!(name));
        }
        assert_eq!(SessionState::parse("nope"), None);
    }
}
