//! 后台 HTTP 客户端（基础设施层传输实现）：游客端 / 商家端用它调后台用例契约。
//! 普通 HTTP/JSON over TCP，可跑在 Tailscale 虚拟局域网、普通局域网或本机回环上。
//!
//! **按端分层（游客端最小面）**：
//! * [`HttpBackendClient`] 是商家端 / 服务端客户端（店铺、问答、报表、会话……）。
//! * [`VisitorClient`] 只给游客端用，**只暴露游客真正需要的那几个接口**；游客程序的
//!   依赖里根本没有客服 / 计费管理 / 埋点上报 / 健康检查的调用入口。
//! * 计费管理（套餐 / 额度 / 下单 / 模拟支付）只在 [`SupportClient`] 上，
//!   且服务端要求客服 token —— 游客端与商家端都没有这条调用面。
//! * [`SupportClient`] 是客服端客户端（登录后带客服 token）。

use crate::ConnConfig;
use sanguai_application::*;
use sanguai_domain::{QaEntry, Shop, ShopSummary};
use std::time::Duration;

pub struct HttpBackendClient {
    base: String,
    token: String,
}

impl HttpBackendClient {
    pub fn new(conn: &ConnConfig) -> Self {
        Self {
            base: conn.base_url.trim_end_matches('/').to_string(),
            token: conn.token.clone(),
        }
    }

    fn agent(&self) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            .build()
    }

    /// 错误文本：优先从统一外壳里取 `message` + `request_id`（可与后台日志对上号）。
    fn err_text(e: ureq::Error) -> String {
        match e {
            ureq::Error::Status(401, _) => "鉴权失败：token 不对，请在设置里检查".to_string(),
            ureq::Error::Status(code, r) => {
                let text = r.into_string().unwrap_or_default();
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(msg) = v.get("message").and_then(|m| m.as_str()) {
                        let c = v.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
                        let rid = v.get("request_id").and_then(|x| x.as_str()).unwrap_or("-");
                        return format!("后台返回 HTTP {code}：{msg}（code={c}，request_id={rid}）");
                    }
                }
                let brief: String = text.chars().take(120).collect();
                format!("后台返回 HTTP {code}：{brief}")
            }
            ureq::Error::Transport(t) => format!("连不上后台：{t}"),
        }
    }

    /// 把响应体按统一外壳取业务数据（无 `code` 字段的旧后台整包透传）。
    fn decode<T: for<'de> serde::Deserialize<'de>>(v: serde_json::Value) -> Result<T, String> {
        crate::api_contract::unwrap_envelope(v)
    }

    fn get<T: for<'de> serde::Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        let v: serde_json::Value = self
            .agent()
            .get(&url)
            .set("X-App-Token", &self.token)
            .call()
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        Self::decode(v)
    }

    fn post<B: serde::Serialize, T: for<'de> serde::Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        let v: serde_json::Value = self
            .agent()
            .post(&url)
            .set("X-App-Token", &self.token)
            .send_json(serde_json::to_value(body).map_err(|e| e.to_string())?)
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        Self::decode(v)
    }

    fn put<B: serde::Serialize, T: for<'de> serde::Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        let v: serde_json::Value = self
            .agent()
            .request("PUT", &url)
            .set("X-App-Token", &self.token)
            .send_json(serde_json::to_value(body).map_err(|e| e.to_string())?)
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        Self::decode(v)
    }

    fn delete<T: for<'de> serde::Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        let v: serde_json::Value = self
            .agent()
            .request("DELETE", &url)
            .set("X-App-Token", &self.token)
            .call()
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        Self::decode(v)
    }

    pub fn ping(&self) -> Result<(), String> {
        let _: serde_json::Value = self.get("/v1/ping")?;
        Ok(())
    }

    pub fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, String> {
        self.post("/v1/chat", req)
    }

    /// 问小妖，并带上客户端生成的 `x-trace-id`（客户端全链路追踪用）。
    ///
    /// 后台会用同一个值回传，因此商家端记的追踪与服务端记的是同一个 id。
    pub fn chat_with_trace(
        &self,
        req: &ChatRequest,
        trace_id: &str,
    ) -> Result<ChatResponse, String> {
        let url = format!("{}/v1/chat", self.base);
        let v: serde_json::Value = self
            .agent()
            .post(&url)
            .set("X-App-Token", &self.token)
            .set("X-Trace-Id", trace_id)
            .send_json(serde_json::to_value(req).map_err(|e| e.to_string())?)
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        Self::decode(v)
    }

    /// 店铺公开列表（只有 id / 店名 / 类型 / 值班小妖）
    pub fn shops(&self) -> Result<Vec<ShopSummary>, String> {
        self.get("/v1/shops")
    }

    /// 本店完整聚合（商家端维护自己的问答用）
    pub fn shop_full(&self, id: &str) -> Result<Shop, String> {
        self.get(&format!("/v1/shops/{id}"))
    }

    pub fn register_shop(&self, req: &RegisterShopRequest) -> Result<Shop, String> {
        self.post("/v1/shops", req)
    }

    pub fn add_qa(&self, shop_id: &str, qa: &QaEntry) -> Result<Shop, String> {
        self.post(&format!("/v1/shops/{shop_id}/qa"), qa)
    }

    pub fn update_qa(&self, shop_id: &str, idx: usize, qa: &QaEntry) -> Result<Shop, String> {
        self.put(&format!("/v1/shops/{shop_id}/qa/{idx}"), qa)
    }

    pub fn delete_qa(&self, shop_id: &str, idx: usize) -> Result<Shop, String> {
        self.delete(&format!("/v1/shops/{shop_id}/qa/{idx}"))
    }

    pub fn weekly(&self) -> Result<Vec<WeeklyItem>, String> {
        self.get("/v1/report/weekly")
    }

    pub fn stats(&self, shop_id: Option<&str>) -> Result<StatsToday, String> {
        match shop_id {
            Some(id) => self.get(&format!("/v1/stats/today?shop_id={id}")),
            None => self.get("/v1/stats/today"),
        }
    }

    // ---------------- 阶段 2：会话 / 设备 / 聚合 ----------------

    /// 完整周报聚合（店铺 / 时间窗 / 主题维度）。
    pub fn weekly_aggregate(
        &self,
        shop_id: Option<&str>,
        days: i64,
    ) -> Result<WeeklyAggregate, String> {
        let mut path = format!("/v1/report/aggregate?days={days}");
        if let Some(id) = shop_id {
            path.push_str(&format!("&shop_id={id}"));
        }
        self.get(&path)
    }

    /// 咨询检索（新键空间 + 旧 chatlog 兼容）。
    pub fn query_logs(
        &self,
        shop_id: Option<&str>,
        topic: Option<&str>,
        limit: usize,
    ) -> Result<Vec<sanguai_domain::ConsultationRecord>, String> {
        let mut path = format!("/v1/logs/query?limit={limit}");
        if let Some(id) = shop_id {
            path.push_str(&format!("&shop_id={id}"));
        }
        if let Some(t) = topic {
            path.push_str(&format!("&topic={t}"));
        }
        self.get(&path)
    }

    pub fn start_session(
        &self,
        start: &sanguai_domain::SessionStart,
    ) -> Result<sanguai_domain::ChatSession, String> {
        self.post("/v1/sessions", start)
    }

    pub fn get_session(
        &self,
        id: &str,
    ) -> Result<sanguai_domain::ChatSession, String> {
        self.get(&format!("/v1/sessions/{id}"))
    }

    pub fn close_session(
        &self,
        id: &str,
    ) -> Result<sanguai_domain::ChatSession, String> {
        self.delete(&format!("/v1/sessions/{id}"))
    }

    pub fn sessions(
        &self,
        shop_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<sanguai_domain::ChatSession>, String> {
        let mut path = format!("/v1/sessions?limit={limit}");
        if let Some(id) = shop_id {
            path.push_str(&format!("&shop_id={id}"));
        }
        self.get(&path)
    }

    pub fn devices(&self) -> Result<Vec<sanguai_domain::DeviceProfile>, String> {
        self.get("/v1/devices")
    }

    pub fn register_device(
        &self,
        reg: &sanguai_domain::DeviceRegistration,
    ) -> Result<sanguai_domain::DeviceProfile, String> {
        self.post("/v1/devices", reg)
    }

    /// 自动发现数据：后台实例 id + 店铺标识列表。
    pub fn discovery_info(&self) -> Result<sanguai_domain::DiscoveryInfo, String> {
        self.get("/v1/discovery/info")
    }

    /// 存储迁移状态。
    pub fn schema_info(&self) -> Result<sanguai_domain::SchemaInfo, String> {
        self.get("/v1/storage/info")
    }

    // ---------------- 契约 v1：转人工 / 埋点上报 ----------------

    /// 访客请求转人工。
    pub fn request_handoff(
        &self,
        req: &crate::api_contract::HandoffRequest,
    ) -> Result<crate::api_contract::HandoffTicket, String> {
        self.post("/v1/handoffs", req)
    }

    /// 商家待处理工单。
    pub fn handoffs(
        &self,
        shop_id: Option<&str>,
    ) -> Result<Vec<crate::api_contract::HandoffTicket>, String> {
        match shop_id {
            Some(id) => self.get(&format!("/v1/handoffs?shop_id={id}")),
            None => self.get("/v1/handoffs"),
        }
    }

    /// 商家接受工单。
    pub fn accept_handoff(
        &self,
        ticket_id: &str,
    ) -> Result<crate::api_contract::HandoffTicket, String> {
        let req = crate::api_contract::AcceptHandoff {
            ticket_id: ticket_id.to_string(),
        };
        self.post("/v1/handoffs/accept", &req)
    }

    /// 上报一批埋点事件（开关打开时才调用）。
    pub fn post_events(
        &self,
        events: &[serde_json::Value],
    ) -> Result<serde_json::Value, String> {
        let body = crate::api_contract::EventBatch {
            events: events.to_vec(),
            trace: None,
        };
        self.post("/v1/events", &body)
    }

    /// 上报一批事件，顺带带一条客户端侧全链路追踪。
    /// 服务端按 `trace_id` 幂等落盘 —— 网络抖动重传同一条不会重复入库。
    pub fn post_events_with_trace(
        &self,
        events: &[serde_json::Value],
        trace: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        let body = crate::api_contract::EventBatch {
            events: events.to_vec(),
            trace: trace.cloned(),
        };
        self.post("/v1/events", &body)
    }

    // ---------------- 商家上下文（旁路：单商家自营） ----------------

    /// 商家端顶部额度：套餐名 + 剩余 / 已用 / 总额（全部来自后台，前端不硬编码）。
    ///
    /// 额度按店记，必须带本店 `shop_id`，否则看到的会是「未绑定」那一格。
    pub fn merchant_quota(&self, shop_id: &str) -> Result<crate::api_contract::MerchantQuotaView, String> {
        self.get(&format!("/v1/merchant/quota?shop_id={shop_id}"))
    }

    /// 本店小妖配置（当前值班小妖 + 全量候选）。
    pub fn merchant_monster(
        &self,
        shop_id: &str,
    ) -> Result<crate::api_contract::MerchantMonsterView, String> {
        self.get(&format!("/v1/merchant/shops/{shop_id}/monster"))
    }

    /// 换本店值班小妖（写回后台店铺聚合）。
    pub fn set_merchant_monster(
        &self,
        shop_id: &str,
        monster: &str,
    ) -> Result<crate::api_contract::MerchantMonsterView, String> {
        let req = crate::api_contract::MonsterSelectRequest {
            monster: monster.to_string(),
        };
        self.put(&format!("/v1/merchant/shops/{shop_id}/monster"), &req)
    }

    /// 本店当前会话状态（自动回复中 / 转人工中 / 人工回复中）。
    pub fn merchant_session(
        &self,
        shop_id: &str,
    ) -> Result<crate::api_contract::MerchantSessionView, String> {
        self.get(&format!("/v1/merchant/shops/{shop_id}/session"))
    }

    /// 商家点「转人工」：`bot → waiting_human`。
    pub fn merchant_handoff(
        &self,
        shop_id: &str,
        message: &str,
    ) -> Result<crate::api_contract::MerchantSessionView, String> {
        let req = crate::api_contract::MerchantHandoffRequest {
            shop_id: shop_id.to_string(),
            message: message.to_string(),
            client_ts: Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0),
            ),
        };
        self.post(&format!("/v1/merchant/shops/{shop_id}/session"), &req)
    }

    /// 商家人工回复（首次回复即接单，之后追加）。
    pub fn merchant_reply(
        &self,
        shop_id: &str,
        text: &str,
    ) -> Result<crate::api_contract::MerchantSessionView, String> {
        let req = crate::api_contract::MerchantReplyRequest {
            text: text.to_string(),
        };
        self.post(&format!("/v1/merchant/shops/{shop_id}/reply"), &req)
    }

    /// 本店自动回复记录（游客问 + 小妖答），最近优先。
    pub fn merchant_auto_replies(
        &self,
        shop_id: &str,
        limit: usize,
    ) -> Result<Vec<sanguai_domain::ConsultationRecord>, String> {
        self.get(&format!(
            "/v1/merchant/shops/{shop_id}/auto-replies?limit={limit}"
        ))
    }
}

/// 游客端客户端：**只有游客真正需要的接口**。
///
/// 这里刻意不提供客服 / 计费管理 / 埋点上报 / 健康检查入口 —— 「界面上没按钮」
/// 不是安全措施，调用面本身就没这些东西才是。游客目录树里也没有别的 HTTP 客户端。
pub struct VisitorClient {
    base: String,
    token: String,
}

impl VisitorClient {
    pub fn new(conn: &ConnConfig) -> Self {
        Self {
            base: conn.base_url.trim_end_matches('/').to_string(),
            token: conn.token.clone(),
        }
    }

    /// 游客端接口白名单：**唯一一份**定义（`pub`，测试也读它）。
    ///
    /// 加新方法时必须同步加到这里；`visitor_surface_equals_whitelist` 测试会
    /// 逐条比对文档白名单，防止「后天又长出一个游客不该有的调用面」。
    pub const ALLOWED_PATHS: [&'static str; 5] = [
        "/v1/ping",
        "/v1/chat",
        "/v1/support/request",
        "/v1/visitor/messages",
        "/v1/quota",
    ];

    /// 这个路径是否属于游客端白名单。
    pub fn allows_path(path: &str) -> bool {
        let p = path.split('?').next().unwrap_or(path);
        Self::ALLOWED_PATHS.contains(&p)
    }

    /// 调试构建里再兜一层：万一以后有人给游客端加了白名单外的调用，
    /// 这里会当场炸（`visitor_surface_equals_whitelist` 也会一起报）。
    fn assert_whitelisted(path: &str) {
        debug_assert!(
            Self::allows_path(path),
            "游客端调用了白名单外的接口：{path}"
        );
    }

    fn agent(&self) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            .build()
    }

    fn get<T: for<'de> serde::Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        Self::assert_whitelisted(path);
        let url = format!("{}{}", self.base, path);
        let v: serde_json::Value = self
            .agent()
            .get(&url)
            .set("X-App-Token", &self.token)
            .call()
            .map_err(HttpBackendClient::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        HttpBackendClient::decode(v)
    }

    fn post<B: serde::Serialize, T: for<'de> serde::Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, String> {
        Self::assert_whitelisted(path);
        let url = format!("{}{}", self.base, path);
        let v: serde_json::Value = self
            .agent()
            .post(&url)
            .set("X-App-Token", &self.token)
            .send_json(serde_json::to_value(body).map_err(|e| e.to_string())?)
            .map_err(HttpBackendClient::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        HttpBackendClient::decode(v)
    }

    /// 退出前问后台：这个口令能不能关窗（后台管理员密码 / 配置项 `exit_password_hash`）。
    ///
    /// 走已白名单的 `/v1/ping`，只是多带 `exit_check=1&pwd=…`；后台有外包装时
    /// [`crate::exit_gate::parse_reply`] 会先剥壳。网络不通返回 `Err`，调用方按
    /// 「后台连不上」处理（见 `exit_gate::judge`），**不能**当成口令正确。
    pub fn exit_check(&self, pwd: &str) -> Result<crate::exit_gate::ExitCheck, String> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(2500))
            .timeout(Duration::from_secs(6))
            .build();
        let url = format!(
            "{}/v1/ping?exit_check=1&pwd={}",
            self.base,
            crate::exit_gate::encode_query(pwd)
        );
        let v: serde_json::Value = agent
            .get(&url)
            .set("X-App-Token", &self.token)
            .call()
            .map_err(HttpBackendClient::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        let v = HttpBackendClient::decode::<serde_json::Value>(v)?;
        crate::exit_gate::parse_reply(&v)
    }

    /// 在线指示灯：走鉴权过的 `/v1/ping`（连接超时 1.5 秒、整体 2 秒），
    /// 不再碰 `/healthz` —— 健康检查端点对游客端关闭。
    pub fn quick_ping(&self) -> Result<(), String> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(1500))
            .timeout(Duration::from_secs(2))
            .build();
        let url = format!("{}/v1/ping", self.base);
        let v: serde_json::Value = agent
            .get(&url)
            .set("X-App-Token", &self.token)
            .call()
            .map_err(HttpBackendClient::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        HttpBackendClient::decode::<serde_json::Value>(v).map(|_| ())
    }

    /// 问小妖（唯一的内容接口，服务端在其中完成额度扣减）。
    pub fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, String> {
        self.post("/v1/chat", req)
    }

    /// 问小妖，并带上客户端生成的 `x-trace-id`（客户端全链路追踪用）。
    ///
    /// 仍是白名单里的 `/v1/chat`，只多一个请求头；后台会用同一个值回传，
    /// 因此客户端记的追踪和服务端记的追踪是同一个 id。
    pub fn chat_with_trace(
        &self,
        req: &ChatRequest,
        trace_id: &str,
    ) -> Result<ChatResponse, String> {
        Self::assert_whitelisted("/v1/chat");
        let url = format!("{}/v1/chat", self.base);
        let v: serde_json::Value = self
            .agent()
            .post(&url)
            .set("X-App-Token", &self.token)
            .set("X-Trace-Id", trace_id)
            .send_json(serde_json::to_value(req).map_err(|e| e.to_string())?)
            .map_err(HttpBackendClient::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        HttpBackendClient::decode(v)
    }

    /// 游客请求转人工：`bot → waiting_human`。
    pub fn support_request(
        &self,
        req: &crate::api_contract::SupportHandoffRequest,
    ) -> Result<crate::api_contract::SupportSessionView, String> {
        self.post("/v1/support/request", req)
    }

    /// 增量拉取人工客服回复。
    pub fn visitor_messages(
        &self,
        session_key: &str,
        after: u64,
    ) -> Result<crate::api_contract::VisitorMessagesResponse, String> {
        self.get(&format!(
            "/v1/visitor/messages?session_key={}&after={after}",
            urlencode(session_key)
        ))
    }

    /// 只读自己的剩余可用次数（数据层已收窄成 `{remaining}`，见 `VisitorQuotaView`）。
    pub fn quota(&self) -> Result<crate::api_contract::VisitorQuotaView, String> {
        self.get("/v1/quota")
    }
}

/// 极简 URL 编码：只处理会破坏查询串的字符（够用且不引额外依赖）。
fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 客服端专用客户端（额外的 `X-Support-Token` 头 + 客服 / 计费管理端点）。
pub struct SupportClient {
    base: String,
    app_token: String,
    support_token: String,
}

impl SupportClient {
    pub fn new(conn: &ConnConfig) -> Self {
        Self {
            base: conn.base_url.trim_end_matches('/').to_string(),
            app_token: conn.token.clone(),
            support_token: String::new(),
        }
    }

    pub fn with_support_token(mut self, token: impl Into<String>) -> Self {
        self.support_token = token.into();
        self
    }

    fn agent(&self) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .build()
    }

    fn get<T: for<'de> serde::Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        let v: serde_json::Value = self
            .agent()
            .get(&url)
            .set("X-App-Token", &self.app_token)
            .set("X-Support-Token", &self.support_token)
            .call()
            .map_err(HttpBackendClient::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        HttpBackendClient::decode(v)
    }

    fn post<B: serde::Serialize, T: for<'de> serde::Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        let v: serde_json::Value = self
            .agent()
            .post(&url)
            .set("X-App-Token", &self.app_token)
            .set("X-Support-Token", &self.support_token)
            .send_json(serde_json::to_value(body).map_err(|e| e.to_string())?)
            .map_err(HttpBackendClient::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))?;
        HttpBackendClient::decode(v)
    }

    /// 客服登录（不需要 support token，但要 app token）。
    pub fn login(
        &self,
        username: &str,
        password: &str,
    ) -> Result<crate::api_contract::SupportLoginResponse, String> {
        let req = crate::api_contract::SupportLoginRequest {
            username: username.to_string(),
            password: password.to_string(),
        };
        self.post("/v1/support/login", &req)
    }

    /// 待接待列表（按等待时长倒序）。
    pub fn pending(&self) -> Result<Vec<crate::api_contract::SupportPendingItem>, String> {
        self.get("/v1/support/pending")
    }

    /// 我正在接待的会话。
    pub fn mine(&self) -> Result<Vec<crate::api_contract::SupportSessionView>, String> {
        self.get("/v1/support/mine")
    }

    /// 会话详情（游客摘要 + 已发出的回复）。
    pub fn conversation(
        &self,
        session_id: &str,
    ) -> Result<crate::api_contract::SupportConversationView, String> {
        self.get(&format!("/v1/support/{}", urlencode(session_id)))
    }

    /// 接单。
    pub fn claim(&self, session_id: &str) -> Result<crate::api_contract::SupportSessionView, String> {
        let req = crate::api_contract::SupportClaimRequest {
            session_id: session_id.to_string(),
        };
        self.post("/v1/support/claim", &req)
    }

    /// 回复游客。
    pub fn reply(
        &self,
        session_id: &str,
        text: &str,
    ) -> Result<crate::api_contract::SupportReplyResponse, String> {
        let req = crate::api_contract::SupportReplyRequest {
            text: text.to_string(),
        };
        self.post(&format!("/v1/support/{session_id}/reply"), &req)
    }

    /// 结束会话。
    pub fn close(&self, session_id: &str) -> Result<crate::api_contract::SupportSessionView, String> {
        self.post(
            &format!("/v1/support/{session_id}/close"),
            &serde_json::json!({}),
        )
    }

    /// 套餐列表（管理视图：含价格与额度上限，仅客服 / 商家管理端可调）。
    pub fn plans(&self) -> Result<Vec<crate::api_contract::PlanView>, String> {
        self.get("/v1/plans")
    }

    /// 当前套餐额度（管理视图：含内部计数，仅客服 / 商家管理端可调）。
    pub fn quota(&self) -> Result<crate::api_contract::QuotaView, String> {
        self.get("/v1/quota")
    }
}
