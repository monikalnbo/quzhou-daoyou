//! OpenAI 协议网关（基础设施层）：实现应用层的 AiGateway 端口。
//! 任何兼容 OpenAI 协议的服务都能接：官方、国内中转、自建网关均可。

use sanguai_application::AiGateway;
use sanguai_domain::{AiSettings, ConfigRepository};
use std::sync::Arc;
use std::time::Duration;

pub struct OpenAiGateway {
    config: Arc<dyn ConfigRepository>,
}

impl OpenAiGateway {
    pub fn new(config: Arc<dyn ConfigRepository>) -> Arc<Self> {
        Arc::new(Self { config })
    }
}

/// 直接按给定配置调一次 chat/completions（设置页“测试连接”也用它）
pub fn call_chat_completion(settings: &AiSettings, system: &str, user: &str) -> Result<String, String> {
    let base = settings.base_url.trim_end_matches('/');
    let url = format!("{base}/chat/completions");
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(25))
        .build();
    let body = serde_json::json!({
        "model": settings.model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ],
        "temperature": 0.7
    });
    let resp = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {}", settings.api_key))
        .set("Content-Type", "application/json")
        .send_json(body);
    match resp {
        Ok(r) => {
            let v: serde_json::Value =
                r.into_json().map_err(|e| format!("响应解析失败：{e}"))?;
            v["choices"][0]["message"]["content"]
                .as_str()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "响应里没有回答内容".to_string())
        }
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            let brief: String = text.chars().take(160).collect();
            Err(format!("HTTP {code}：{brief}"))
        }
        Err(e) => Err(format!("网络错误：{e}")),
    }
}

impl AiGateway for OpenAiGateway {
    fn complete(&self, system: &str, user: &str) -> Result<String, String> {
        let settings = self.config.ai_settings();
        call_chat_completion(&settings, system, user)
    }
}
