//! 埋点事件字典（**单一定义源**）。
//!
//! 事件名一律 snake_case，只能通过 [`EventId`] 引用；每条事件的属性都用独立
//! 结构体描述并用 [`EventProps`] 包装，编译期就能保证「字段不漏、类型不错」。
//! 不允许在业务代码里手写事件名字符串。
//!
//! 统一字段（落盘 JSONL 的每一行）：
//!
//! | 字段 | 说明 |
//! |---|---|
//! | `event` | 事件名，见 [`EventId`] |
//! | `ts` | UTC 毫秒时间戳 |
//! | `session_id` | 本次运行（进程）内的匿名会话 id |
//! | `user_pseudo_id` | 本机匿名标识（首次生成后持久化，绝不含手机号 / 身份证 / 姓名） |
//! | `app_version` | 应用版本 |
//! | `platform` | windows / macos / linux / unknown |
//! | `props` | 事件属性对象，字段 snake_case，定义见本文件 |
//!
//! 属性里只允许「计数 / 枚举 / 布尔 / 时长 / 本地 id」，**不允许**放聊天原文、
//! 手机号、身份证号、坐标（上传前还会再跑一次 [`super::redact`] 兜底）。

use serde::{Deserialize, Serialize};
use serde_json::json;

/// 事件名枚举（单一定义源）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventId {
    AppStart,
    AppExit,
    RoleSelect,
    ChatSend,
    ChatReplyReceived,
    HandoffToHumanRequested,
    HandoffAccepted,
    MerchantReplySent,
    SessionEnd,
    ApiError,
    AppError,
    // ---- 客服上下文（16~21 项）----
    SupportLogin,
    SupportReplySent,
    SupportSessionRequeued,
    // ---- 计费上下文（22~26 项）----
    OrderCreated,
    OrderPaid,
    OrderFailed,
    QuotaExhausted,
    PlanChanged,
}

impl EventId {
    /// 全部事件（字典自检 / 文档生成用）。
    pub const ALL: [EventId; 19] = [
        EventId::AppStart,
        EventId::AppExit,
        EventId::RoleSelect,
        EventId::ChatSend,
        EventId::ChatReplyReceived,
        EventId::HandoffToHumanRequested,
        EventId::HandoffAccepted,
        EventId::MerchantReplySent,
        EventId::SessionEnd,
        EventId::ApiError,
        EventId::AppError,
        EventId::SupportLogin,
        EventId::SupportReplySent,
        EventId::SupportSessionRequeued,
        EventId::OrderCreated,
        EventId::OrderPaid,
        EventId::OrderFailed,
        EventId::QuotaExhausted,
        EventId::PlanChanged,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EventId::AppStart => "app_start",
            EventId::AppExit => "app_exit",
            EventId::RoleSelect => "role_select",
            EventId::ChatSend => "chat_send",
            EventId::ChatReplyReceived => "chat_reply_received",
            EventId::HandoffToHumanRequested => "handoff_to_human_requested",
            EventId::HandoffAccepted => "handoff_accepted",
            EventId::MerchantReplySent => "merchant_reply_sent",
            EventId::SessionEnd => "session_end",
            EventId::ApiError => "api_error",
            EventId::AppError => "app_error",
            EventId::SupportLogin => "support_login",
            EventId::SupportReplySent => "support_reply_sent",
            EventId::SupportSessionRequeued => "support_session_requeued",
            EventId::OrderCreated => "order_created",
            EventId::OrderPaid => "order_paid",
            EventId::OrderFailed => "order_failed",
            EventId::QuotaExhausted => "quota_exhausted",
            EventId::PlanChanged => "plan_changed",
        }
    }

    pub fn parse(s: &str) -> Option<EventId> {
        Self::ALL.into_iter().find(|e| e.as_str() == s)
    }
}

/// 运行平台（枚举，不采集任何设备型号 / 系统版本）。
pub fn current_platform() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unknown"
    }
}

// ================= 各事件的属性结构（字段 snake_case） =================

/// 三端的代号。
pub fn site_name(site: &str) -> &str {
    match site {
        "visitor" | "merchant" | "server" | "support" => site,
        _ => "unknown",
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AppStartProps {
    /// visitor / merchant / server
    pub site: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AppExitProps {
    pub site: String,
    /// 本次运行时长（毫秒）
    pub uptime_ms: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct RoleSelectProps {
    /// 新选中的小妖 id（dujiao / baibu / yaguai）
    pub role: String,
    /// 之前的小妖 id（首次选择为空串）
    pub previous: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ChatSendProps {
    /// 提问方：visitor / shop
    pub role: String,
    /// 渠道：visitor / shop
    pub channel: String,
    /// 字数（不记录内容）
    pub length: u64,
    /// 是否离线兜底
    pub offline: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ChatReplyReceivedProps {
    pub role: String,
    /// local / ai
    pub source: String,
    /// 回答字数
    pub length: u64,
    /// 从发出到收到答案的耗时（毫秒）
    pub latency_ms: u64,
    pub offline: bool,
}

// ---- 转人工漏斗：顶层字段 + 漏斗串联字段 ----
//
// `ts` 与 `session_id` 是给漏斗串联用的冗余字段：事件行顶层本来就有这两个字段，
// 但不同端 / 不同进程各自写顶层 `ts`、`session_id`，服务端补记的事件没法知道
// 「游客端是在哪一刻、哪个客户端会话里发起的」。所以漏斗相关事件的 `props` 里
// 再带一份：
// * 客户端自己产生的事件（游客端 / 商家端 / 客服端）填**本地时间**与**本地会话 id**；
// * 服务端补记的事件填**客户端请求带来的 ts**（见 `ReqId`，请求到达时间）与
//   **客户端会话 id**（转人工请求里的 session_key / session_id）。
// 分析时按 `props.session_id` 分组、`props.ts` 排序，就能把同一条会话的
// handoff_requested → handoff_accepted → support_reply_sent → session_end 还原顺序。

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct HandoffToHumanRequestedProps {
    pub role: String,
    pub shop_id: String,
    /// 客户端本地会话 id（服务端补记时取请求里的会话 id）
    pub session_id: String,
    /// 客户端时间（UTC 毫秒）
    pub ts: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct HandoffAcceptedProps {
    pub ticket_id: String,
    pub shop_id: String,
    /// 客户端本地会话 id
    pub session_id: String,
    /// 客户端时间（UTC 毫秒）
    pub ts: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MerchantReplySentProps {
    pub shop_id: String,
    pub length: u64,
    /// 商家端本地会话 id（没有的话为空串）
    pub session_id: String,
    /// 商家端时间（UTC 毫秒）
    pub ts: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SessionEndProps {
    /// user_clear / role_switch / app_exit
    pub reason: String,
    pub rounds: u64,
    pub duration_ms: u64,
    /// 结束的是哪个客户端会话（用户清空 / 删除会话时有值）
    pub session_id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ApiErrorProps {
    /// 逻辑端点名（chat / shops / healthz …），不含查询串
    pub endpoint: String,
    /// GET / POST / PUT / DELETE
    pub method: String,
    /// HTTP 状态码；连不上时为 0
    pub status: u16,
    /// 契约里的业务错误码（来自统一 response envelope）
    pub code: i32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AppErrorProps {
    /// 模块名：store / ui / telemetry …
    pub module: String,
    /// 错误类别（简短枚举）
    pub kind: String,
}

// ---- 客服事件属性 ----

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SupportLoginProps {
    /// support
    pub site: String,
    /// 成功 / 失败（不记录用户名以外的账号信息，也不记录密码）
    pub outcome: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SupportReplySentProps {
    pub session_id: String,
    /// 回复字数（不记录内容）
    pub length: u64,
    /// 回复时刻（UTC 毫秒）
    pub ts: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SupportSessionRequeuedProps {
    pub session_id: String,
    /// offline / timeout
    pub reason: String,
}

// ---- 计费事件属性（金额一律整数分） ----

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct OrderCreatedProps {
    pub order_id: String,
    pub plan_id: String,
    /// 整数分
    pub amount_cents: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct OrderPaidProps {
    pub order_id: String,
    pub plan_id: String,
    /// 整数分
    pub amount_cents: i64,
    /// mock / real（当前只有 mock）
    pub channel: String,
    /// 本次是否真的入账（重复回调为 false）
    pub credited: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct OrderFailedProps {
    pub order_id: String,
    /// mock_fail / illegal_state
    pub reason: String,
    pub code: i32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct QuotaExhaustedProps {
    pub plan_id: String,
    pub quota_total: u64,
    pub quota_used: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct PlanChangedProps {
    pub from_plan: String,
    pub to_plan: String,
}

/// 强类型事件属性：事件名与属性结构体一一对应，业务代码只能从这里进。
#[derive(Debug, Clone)]
pub enum EventProps {
    AppStart(AppStartProps),
    AppExit(AppExitProps),
    RoleSelect(RoleSelectProps),
    ChatSend(ChatSendProps),
    ChatReplyReceived(ChatReplyReceivedProps),
    HandoffToHumanRequested(HandoffToHumanRequestedProps),
    HandoffAccepted(HandoffAcceptedProps),
    MerchantReplySent(MerchantReplySentProps),
    SessionEnd(SessionEndProps),
    ApiError(ApiErrorProps),
    AppError(AppErrorProps),
    SupportLogin(SupportLoginProps),
    SupportReplySent(SupportReplySentProps),
    SupportSessionRequeued(SupportSessionRequeuedProps),
    OrderCreated(OrderCreatedProps),
    OrderPaid(OrderPaidProps),
    OrderFailed(OrderFailedProps),
    QuotaExhausted(QuotaExhaustedProps),
    PlanChanged(PlanChangedProps),
}

impl EventProps {
    pub fn id(&self) -> EventId {
        match self {
            EventProps::AppStart(_) => EventId::AppStart,
            EventProps::AppExit(_) => EventId::AppExit,
            EventProps::RoleSelect(_) => EventId::RoleSelect,
            EventProps::ChatSend(_) => EventId::ChatSend,
            EventProps::ChatReplyReceived(_) => EventId::ChatReplyReceived,
            EventProps::HandoffToHumanRequested(_) => EventId::HandoffToHumanRequested,
            EventProps::HandoffAccepted(_) => EventId::HandoffAccepted,
            EventProps::MerchantReplySent(_) => EventId::MerchantReplySent,
            EventProps::SessionEnd(_) => EventId::SessionEnd,
            EventProps::ApiError(_) => EventId::ApiError,
            EventProps::AppError(_) => EventId::AppError,
            EventProps::SupportLogin(_) => EventId::SupportLogin,
            EventProps::SupportReplySent(_) => EventId::SupportReplySent,
            EventProps::SupportSessionRequeued(_) => EventId::SupportSessionRequeued,
            EventProps::OrderCreated(_) => EventId::OrderCreated,
            EventProps::OrderPaid(_) => EventId::OrderPaid,
            EventProps::OrderFailed(_) => EventId::OrderFailed,
            EventProps::QuotaExhausted(_) => EventId::QuotaExhausted,
            EventProps::PlanChanged(_) => EventId::PlanChanged,
        }
    }

    pub fn to_value(&self) -> serde_json::Value {
        match self {
            EventProps::AppStart(p) => json!(p),
            EventProps::AppExit(p) => json!(p),
            EventProps::RoleSelect(p) => json!(p),
            EventProps::ChatSend(p) => json!(p),
            EventProps::ChatReplyReceived(p) => json!(p),
            EventProps::HandoffToHumanRequested(p) => json!(p),
            EventProps::HandoffAccepted(p) => json!(p),
            EventProps::MerchantReplySent(p) => json!(p),
            EventProps::SessionEnd(p) => json!(p),
            EventProps::ApiError(p) => json!(p),
            EventProps::AppError(p) => json!(p),
            EventProps::SupportLogin(p) => json!(p),
            EventProps::SupportReplySent(p) => json!(p),
            EventProps::SupportSessionRequeued(p) => json!(p),
            EventProps::OrderCreated(p) => json!(p),
            EventProps::OrderPaid(p) => json!(p),
            EventProps::OrderFailed(p) => json!(p),
            EventProps::QuotaExhausted(p) => json!(p),
            EventProps::PlanChanged(p) => json!(p),
        }
    }
}

/// 落盘的完整事件行（统一字段）。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct TelemetryEvent {
    pub event: String,
    /// UTC 毫秒
    pub ts: i64,
    pub session_id: String,
    pub user_pseudo_id: String,
    pub app_version: String,
    pub platform: String,
    pub props: serde_json::Value,
}

impl TelemetryEvent {
    /// 用统一字段构造一条事件（内部使用；业务代码走 `Telemetry::track`）。
    pub fn build(
        props: &EventProps,
        ts: i64,
        session_id: &str,
        user_pseudo_id: &str,
        app_version: &str,
    ) -> Self {
        Self {
            event: props.id().as_str().to_string(),
            ts,
            session_id: session_id.to_string(),
            user_pseudo_id: user_pseudo_id.to_string(),
            app_version: app_version.to_string(),
            platform: current_platform().to_string(),
            props: props.to_value(),
        }
    }

    /// 自检：必填字段齐全且非空（测试与 CI 用）。
    pub fn is_complete(&self) -> bool {
        !self.event.is_empty()
            && self.ts > 0
            && !self.session_id.is_empty()
            && !self.user_pseudo_id.is_empty()
            && !self.app_version.is_empty()
            && !self.platform.is_empty()
            && self.props.is_object()
    }
}

/// 匿名用户标识：本机首次生成、之后持久化。格式为 UUID v4 形状的 32 位十六进制，
/// 由时间 + 进程号 + 计数器拼成，不带任何个人信息。
pub fn new_pseudo_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    // 简单混合：不追求密码学强度，只要求「本机唯一、不可反推个人身份」。
    let mut a = nanos
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let mut b = (pid << 32) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ nanos;
    let mut hex = String::with_capacity(32);
    for _ in 0..4 {
        hex.push_str(&format!("{a:016x}"));
        std::mem::swap(&mut a, &mut b);
        b = b.rotate_left(17) ^ a;
    }
    hex.truncate(32);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// 本次运行的会话 id（进程内唯一，不落盘）。
pub fn new_session_id() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("run-{ms}-{}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_has_a_snake_case_name_and_roundtrips() {
        for id in EventId::ALL {
            let name = id.as_str();
            assert!(
                name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "事件名必须 snake_case：{name}"
            );
            assert_eq!(EventId::parse(name), Some(id));
        }
        // 清单与要求逐条对上（防止漏事件）。
        for want in [
            "app_start",
            "app_exit",
            "role_select",
            "chat_send",
            "chat_reply_received",
            "handoff_to_human_requested",
            "handoff_accepted",
            "merchant_reply_sent",
            "session_end",
            "api_error",
            "app_error",
            // 16~26 项新增
            "support_login",
            "support_reply_sent",
            "support_session_requeued",
            "order_created",
            "order_paid",
            "order_failed",
            "quota_exhausted",
            "plan_changed",
        ] {
            assert!(EventId::parse(want).is_some(), "缺少事件：{want}");
        }
    }

    #[test]
    fn billing_events_use_integer_cents() {
        let v = EventProps::OrderPaid(OrderPaidProps {
            order_id: "ord-1".into(),
            plan_id: "pro".into(),
            amount_cents: 9900,
            channel: "mock".into(),
            credited: true,
        })
        .to_value();
        assert_eq!(v["amount_cents"], 9900);
        assert!(v["amount_cents"].is_i64() || v["amount_cents"].is_u64(), "金额必须是整数分，不能是浮点：{v}");
        let q = EventProps::QuotaExhausted(QuotaExhaustedProps {
            plan_id: "free".into(),
            quota_total: 20,
            quota_used: 20,
        })
        .to_value();
        assert_eq!(q["quota_used"], 20);
    }

    #[test]
    fn support_site_is_recognised() {
        assert_eq!(site_name("support"), "support");
        assert_eq!(site_name("bogus"), "unknown");
    }

    #[test]
    fn props_serialize_with_snake_case_fields() {
        let p = EventProps::ChatReplyReceived(ChatReplyReceivedProps {
            role: "visitor".into(),
            source: "ai".into(),
            length: 42,
            latency_ms: 120,
            offline: false,
        });
        let v = p.to_value();
        for key in ["role", "source", "length", "latency_ms", "offline"] {
            assert!(v.get(key).is_some(), "属性缺字段 {key}: {v}");
        }
        assert_eq!(p.id(), EventId::ChatReplyReceived);
    }

    #[test]
    fn event_has_all_unified_fields() {
        let props = EventProps::AppStart(AppStartProps {
            site: "visitor".into(),
        });
        let ev = TelemetryEvent::build(&props, 1_700_000_000_000, "run-1", "pseudo-1", "1.0.0");
        assert!(ev.is_complete());
        let v = serde_json::to_value(&ev).unwrap();
        for key in [
            "event",
            "ts",
            "session_id",
            "user_pseudo_id",
            "app_version",
            "platform",
            "props",
        ] {
            assert!(v.get(key).is_some(), "统一字段缺 {key}: {v}");
        }
        assert_eq!(v["event"], "app_start");
        assert_eq!(v["props"]["site"], "visitor");
    }

    #[test]
    fn pseudo_id_is_unique_and_anonymous_shape() {
        let a = new_pseudo_id();
        let b = new_pseudo_id();
        assert_ne!(a, b);
        assert_eq!(a.len(), 36, "应是 UUID 形状：{a}");
        assert_eq!(a.chars().filter(|c| *c == '-').count(), 4);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    }
}
