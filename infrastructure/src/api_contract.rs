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
}
