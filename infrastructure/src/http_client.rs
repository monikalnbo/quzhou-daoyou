//! 后台 HTTP 客户端（基础设施层传输实现）：游客端 / 商家端用它调后台用例契约。
//! 普通 HTTP/JSON over TCP，可跑在 Tailscale 虚拟局域网、普通局域网或本机回环上。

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

    /// 轻量探活：连接超时 1.5 秒、整体 2 秒。
    ///
    /// 界面每隔十几秒用它判断「小妖在不在线」。不能用上面那个 30 秒超时的
    /// [`Self::ping`]：后台不在时会把探测线程挂半分钟，离线提示要等很久才出来。
    pub fn quick_ping(&self) -> Result<(), String> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(1500))
            .timeout(Duration::from_secs(2))
            .build();
        // `/healthz` 不鉴权、不吃业务压力，最适合做桌面端「在线」指示灯。
        let url = format!("{}/healthz", self.base);
        agent.get(&url).call().map_err(Self::err_text)?;
        Ok(())
    }

    pub fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, String> {
        self.post("/v1/chat", req)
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
        };
        self.post("/v1/events", &body)
    }
}
