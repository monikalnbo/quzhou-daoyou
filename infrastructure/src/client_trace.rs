//! 客户端侧全链路追踪（游客端 / 商家端调完 `/v1/chat` 后补一份本地追踪）。
//!
//! 为什么客户端还要记一份：后台只在**服务端能拿到的东西**上做追踪（模型请求、
//! 提示词、人设、耗时、模型返回）。但「用户在哪一端、问的是哪家店、网络这一段
//! 花了多久、最后弹给用户的是哪句话」只有客户端知道。两边用同一个 `trace_id`
//! 串起来，后台才能按 trace_id 一眼看完整条链路。
//!
//! 约定（与服务端 `tr/src/trace.rs` 的 `TraceRecord` 对齐）：
//! * **旁路**：这些函数永不 panic、永不返回错误，失败只写日志；
//! * **幂等**：服务端按 `trace_id` 去重，重复上报不会重复入库；
//! * **敏感信息**：问题 / 回答在 [`crate::telemetry::record_trace`] 里统一按后台
//!   可配的同一套规则脱敏，这里不重复实现；
//! * **不伪造模型细节**：客户端拿不到模型原始返回、reasoning、token 用量，
//!   因此只写客户端观感，`answer_source = "client_echo"`、`model_calls = []`，
//!   模型轨迹以服务端同 `trace_id` 的那条记录为准。

use serde_json::{json, Value};

/// 客户端追踪的字段（名字必须能被服务端 `TraceRecord` 直接反序列化）。
#[derive(Clone, Debug)]
pub struct ClientTrace {
    pub trace_id: String,
    /// 端：`visitor` / `merchant` / `support`。
    pub client: String,
    /// 渠道：`visitor` / `shop`。
    pub context: String,
    /// 商家 / 店铺 id（可空）。
    pub merchant_id: String,
    pub monster: String,
    pub question: String,
    pub session_id: String,
    /// 发起请求的本地时间（UTC 毫秒）。
    pub question_ms: i64,
    /// 收到响应的本地时间（UTC 毫秒）。
    pub received_ms: i64,
    /// 网络 + 服务端一段的总耗时（客户端观感）。
    pub client_ms: u64,
    pub ok: bool,
    pub error: String,
    pub answer: String,
    pub answer_source: String,
    /// 客户端沿途检查点（`HH:MM:SS.mmm 步骤：结果`），用来判断「端发出去没有 /
    /// 服务端回没回」。后台按 trace_id 合并时和服务端记录拼成一条时间线。
    pub hops: Vec<String>,
}

impl ClientTrace {
    /// 组装成服务端 `TraceRecord` 兼容的 JSON。
    pub fn to_value(&self) -> Value {
        json!({
            "trace_id": self.trace_id,
            "session_id": self.session_id,
            "merchant_id": self.merchant_id,
            "client": self.client,
            "context": self.context,
            "monster": self.monster,
            "monster_name": "",
            "question": self.question,
            "question_ms": self.question_ms,
            "received_ms": self.received_ms,
            "timings": { "model_ms": 0, "server_ms": self.client_ms },
            "answer_source": self.answer_source,
            "answer": self.answer,
            "failed": !self.ok,
            "error": self.error,
            // 故障分段留空：服务端拿到本条后按事实自己判（客户端不猜）。
            "fault_stage": "",
            "fault_hint": "",
            "client_hops": self.hops,
            // 客户端没有模型调用明细：空数组，不伪造一条。
            "model_calls": [],
            "notes": ["client_echo：本记录只含客户端观感，模型的思考 / 提示词 / token 以服务端同 trace_id 记录为准"],
            "redact": false,
        })
    }

    /// 记一条（未初始化埋点时静默丢弃，绝不影响对话）。
    pub fn record(&self) {
        if let Some(tel) = crate::telemetry::global() {
            tel.record_trace(self.to_value());
        }
    }
}

/// 把下面这些日志都认成「这一次提问」的（同线程后续写日志自动带 trace_id）。
///
/// 三端发起提问都在自己的工作线程里：调用点在 `client_trace::start` 之后，
/// 之后同一线程写的「发起提问 / 后台回答返回 / 后台请求失败」就都带上同一个
/// trace_id。**只往日志条目里加字段**，不改页面逻辑；线程退出时随线程一起消失，
/// 不会串到别的提问上。
pub fn bind_thread(id: &str) {
    crate::telemetry::set_log_trace_id(id);
}

/// 开一次客户端追踪：生成本地 `trace_id` 并记下起点时间。
///
/// 这个 id 会作为 `X-Trace-Id` 发给后台，后台**原样回传**，因此两端一致。
pub fn start(
    client: &str,
    context: &str,
    merchant_id: &str,
    monster: &str,
    question: &str,
    session_id: &str,
) -> ClientTrace {
    ClientTrace {
        trace_id: crate::api_contract::new_request_id(),
        client: client.to_string(),
        context: context.to_string(),
        merchant_id: merchant_id.to_string(),
        monster: monster.to_string(),
        question: question.to_string(),
        session_id: session_id.to_string(),
        question_ms: now_ms(),
        received_ms: 0,
        client_ms: 0,
        ok: true,
        error: String::new(),
        answer: String::new(),
        answer_source: "client_echo".to_string(),
        hops: vec![format!("{} 发起提问：端={} 小妖={} 问题 {} 字", stamp(), client, monster, question.chars().count())],
    }
}

impl ClientTrace {
    /// 请求成功：填回答与耗时，落一条。
    ///
    /// 只借用 `&self`：调用点常在 `Result::map` / `unwrap_or_else` 两个闭包里
    /// 各用一次，按值消费会导致「值已被移动」编译错误。
    pub fn ok(&self, answer: &str, source: &str, client_ms: u64) {
        let mut rec = self.clone();
        rec.ok = true;
        rec.answer = answer.to_string();
        rec.answer_source = format!("client_echo:{source}");
        rec.client_ms = client_ms;
        rec.received_ms = now_ms();
        rec.hops.push(format!(
            "{} 收到回答：来源 {}, 端到端 {} ms, 回答 {} 字",
            stamp(),
            source,
            client_ms,
            answer.chars().count()
        ));
        rec.record();
    }

    /// 请求失败：保留错误原文，落一条（`failed = true`）。
    ///
    /// 失败也要记，否则「用户点了但后台没收到」这类故障在后台完全看不到。
    pub fn failed(&self, error: &str, client_ms: u64) {
        let mut rec = self.clone();
        rec.ok = false;
        rec.error = error.to_string();
        rec.client_ms = client_ms;
        rec.received_ms = now_ms();
        rec.hops
            .push(format!("{} 请求失败：{}（端等待 {} ms）", stamp(), error, client_ms));
        rec.record();
    }
}

/// 客户端本地时间戳（时分秒毫秒），只用于给人看的时间线。
fn stamp() -> String {
    chrono::Local::now().format("%H:%M:%S%.3f").to_string()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ClientTrace {
        ClientTrace {
            trace_id: "tr-1".to_string(),
            client: "visitor".to_string(),
            context: "visitor".to_string(),
            merchant_id: "shop-1".to_string(),
            monster: "baibu".to_string(),
            question: "营业时间？".to_string(),
            session_id: "s-1".to_string(),
            question_ms: 1_700_000_000_000,
            received_ms: 1_700_000_000_525,
            client_ms: 525,
            ok: true,
            error: String::new(),
            answer: "早上十点到晚上十点。".to_string(),
            answer_source: "client_echo:local".to_string(),
            hops: vec!["10:00:00.000 发起提问：端=visitor 小妖=baibu 问题 5 字".to_string()],
        }
    }

    /// 必须能被服务端 `TraceRecord` 直接反序列化（字段名 / 类型都对得上），
    /// 且不能凭空出现模型调用。
    #[test]
    fn client_trace_deserializes_as_server_trace_record() {
        let rec: crate::trace::TraceRecord =
            serde_json::from_value(sample().to_value()).expect("必须能按服务端结构反序列化");
        assert_eq!(rec.trace_id, "tr-1");
        assert_eq!(rec.client, "visitor");
        assert_eq!(rec.merchant_id, "shop-1");
        assert_eq!(rec.question_ms, 1_700_000_000_000);
        assert_eq!(rec.received_ms, 1_700_000_000_525);
        assert_eq!(rec.timings.server_ms, 525);
        assert!(!rec.failed);
        assert!(rec.model_calls.is_empty(), "客户端不许伪造模型调用");
        assert!(rec.answer_source.starts_with("client_echo"));
        assert_eq!(rec.client_hops.len(), 1, "客户端检查点要能带到服务端记录里");
    }

    /// 失败时 `failed=true`、错误原文保留、没有回答。
    #[test]
    fn failed_client_trace_marks_failed_and_keeps_error() {
        let mut t = sample();
        t.ok = false;
        t.error = "连不上后台：连接超时".to_string();
        t.answer.clear();
        let rec: crate::trace::TraceRecord = serde_json::from_value(t.to_value()).unwrap();
        assert!(rec.failed);
        assert!(rec.error.contains("连接超时"));
        assert!(rec.answer.is_empty());
        assert!(rec.model_calls.is_empty());
    }

    /// `start` 生成的 id 非空，且 `ok` / `failed` 会补齐时间与耗时。
    #[test]
    fn start_fills_id_and_timestamps() {
        let t = start(
            "merchant",
            "shop",
            "shop-9",
            "zhaocai",
            "有没有优惠",
            "sess-3",
        );
        assert!(!t.trace_id.is_empty());
        assert!(t.question_ms > 0);
        // 只借用不消费：两个闭包里各用一次也不能编译失败。
        t.ok("有的", "ai", 120);
        t.failed("超时", 3000);
        assert!(t.ok, "ok() 不应改掉调用方持有的那份");
        assert_eq!(t.client_ms, 0);
    }
}
