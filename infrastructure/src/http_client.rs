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

    fn err_text(e: ureq::Error) -> String {
        match e {
            ureq::Error::Status(401, _) => "鉴权失败：token 不对，请在设置里检查".to_string(),
            ureq::Error::Status(code, r) => {
                let text = r.into_string().unwrap_or_default();
                let brief: String = text.chars().take(120).collect();
                format!("后台返回 HTTP {code}：{brief}")
            }
            ureq::Error::Transport(t) => format!("连不上后台：{t}"),
        }
    }

    fn get<T: for<'de> serde::Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        self.agent()
            .get(&url)
            .set("X-App-Token", &self.token)
            .call()
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))
    }

    fn post<B: serde::Serialize, T: for<'de> serde::Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        self.agent()
            .post(&url)
            .set("X-App-Token", &self.token)
            .send_json(serde_json::to_value(body).map_err(|e| e.to_string())?)
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))
    }

    fn put<B: serde::Serialize, T: for<'de> serde::Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        self.agent()
            .request("PUT", &url)
            .set("X-App-Token", &self.token)
            .send_json(serde_json::to_value(body).map_err(|e| e.to_string())?)
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))
    }

    fn delete<T: for<'de> serde::Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        self.agent()
            .request("DELETE", &url)
            .set("X-App-Token", &self.token)
            .call()
            .map_err(Self::err_text)?
            .into_json()
            .map_err(|e| format!("响应解析失败：{e}"))
    }

    pub fn ping(&self) -> Result<(), String> {
        let _: serde_json::Value = self.get("/api/ping")?;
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
        let url = format!("{}/api/ping", self.base);
        agent
            .get(&url)
            .set("X-App-Token", &self.token)
            .call()
            .map_err(Self::err_text)?;
        Ok(())
    }

    pub fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, String> {
        self.post("/api/chat", req)
    }

    /// 店铺公开列表（只有 id / 店名 / 类型 / 值班小妖）
    pub fn shops(&self) -> Result<Vec<ShopSummary>, String> {
        self.get("/api/shops")
    }

    /// 本店完整聚合（商家端维护自己的问答用）
    pub fn shop_full(&self, id: &str) -> Result<Shop, String> {
        self.get(&format!("/api/shops/{id}"))
    }

    pub fn register_shop(&self, req: &RegisterShopRequest) -> Result<Shop, String> {
        self.post("/api/shops", req)
    }

    pub fn add_qa(&self, shop_id: &str, qa: &QaEntry) -> Result<Shop, String> {
        self.post(&format!("/api/shops/{shop_id}/qa"), qa)
    }

    pub fn update_qa(&self, shop_id: &str, idx: usize, qa: &QaEntry) -> Result<Shop, String> {
        self.put(&format!("/api/shops/{shop_id}/qa/{idx}"), qa)
    }

    pub fn delete_qa(&self, shop_id: &str, idx: usize) -> Result<Shop, String> {
        self.delete(&format!("/api/shops/{shop_id}/qa/{idx}"))
    }

    pub fn weekly(&self) -> Result<Vec<WeeklyItem>, String> {
        self.get("/api/report/weekly")
    }

    pub fn stats(&self, shop_id: Option<&str>) -> Result<StatsToday, String> {
        match shop_id {
            Some(id) => self.get(&format!("/api/stats/today?shop_id={id}")),
            None => self.get("/api/stats/today"),
        }
    }

    // ---------------- 阶段 2：会话 / 设备 / 聚合 ----------------

    /// 完整周报聚合（店铺 / 时间窗 / 主题维度）。
    pub fn weekly_aggregate(
        &self,
        shop_id: Option<&str>,
        days: i64,
    ) -> Result<WeeklyAggregate, String> {
        let mut path = format!("/api/report/aggregate?days={days}");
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
        let mut path = format!("/api/logs/query?limit={limit}");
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
        self.post("/api/sessions", start)
    }

    pub fn get_session(
        &self,
        id: &str,
    ) -> Result<sanguai_domain::ChatSession, String> {
        self.get(&format!("/api/sessions/{id}"))
    }

    pub fn close_session(
        &self,
        id: &str,
    ) -> Result<sanguai_domain::ChatSession, String> {
        self.delete(&format!("/api/sessions/{id}"))
    }

    pub fn sessions(
        &self,
        shop_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<sanguai_domain::ChatSession>, String> {
        let mut path = format!("/api/sessions?limit={limit}");
        if let Some(id) = shop_id {
            path.push_str(&format!("&shop_id={id}"));
        }
        self.get(&path)
    }

    pub fn devices(&self) -> Result<Vec<sanguai_domain::DeviceProfile>, String> {
        self.get("/api/devices")
    }

    pub fn register_device(
        &self,
        reg: &sanguai_domain::DeviceRegistration,
    ) -> Result<sanguai_domain::DeviceProfile, String> {
        self.post("/api/devices", reg)
    }

    /// 自动发现数据：后台实例 id + 店铺标识列表。
    pub fn discovery_info(&self) -> Result<sanguai_domain::DiscoveryInfo, String> {
        self.get("/api/discovery/info")
    }

    /// 存储迁移状态。
    pub fn schema_info(&self) -> Result<sanguai_domain::SchemaInfo, String> {
        self.get("/api/storage/info")
    }
}
