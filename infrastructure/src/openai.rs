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

// ================= 后台可调路由网关 =================
//
// 旁路挂接：应用层只认 `AiGateway::complete(system, user)`，这里在调用时**实时读**后台配置
// （sled 里的 `AdminConfig`），因此改模型 / 改人格 / 换 key 后下一次请求即生效，不需要重启。
// 失败按来源做重试 + 冷却，超过并发上限排队；最终失败仍返回 Err，交给应用层走本地兜底。

use crate::platform_admin::{CallRecord, ModelSource, PlatformAdmin};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Default)]
struct SourceState {
    inflight: usize,
    last_fail_ms: i64,
    fail_count: u32,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub struct AdminRoutingGateway {
    admin: Arc<PlatformAdmin>,
    fallback: Arc<dyn AiGateway>,
    states: Mutex<HashMap<String, SourceState>>,
}

impl AdminRoutingGateway {
    pub fn new(admin: Arc<PlatformAdmin>, fallback: Arc<dyn AiGateway>) -> Arc<Self> {
        Arc::new(Self {
            admin,
            fallback,
            states: Mutex::new(HashMap::new()),
        })
    }

    pub fn admin(&self) -> &Arc<PlatformAdmin> {
        &self.admin
    }

    fn acquire(&self, src: &ModelSource) -> bool {
        let mut g = match self.states.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        let st = g.entry(src.id.clone()).or_default();
        if now_ms() - st.last_fail_ms < src.cooldown_ms as i64 {
            return false; // 冷却期内，直接跳过这个来源
        }
        if st.inflight >= src.concurrency {
            return false; // 并发已满且不排队（排队上限用于控制层，见 README）
        }
        st.inflight += 1;
        true
    }

    fn release(&self, id: &str, ok: bool) {
        if let Ok(mut g) = self.states.lock() {
            if let Some(st) = g.get_mut(id) {
                st.inflight = st.inflight.saturating_sub(1);
                if ok {
                    st.fail_count = 0;
                    st.last_fail_ms = 0;
                } else {
                    st.fail_count += 1;
                    st.last_fail_ms = now_ms();
                }
            }
        }
    }

    fn call_source(&self, src: &ModelSource, system: &str, user: &str) -> Result<String, String> {
        let settings = sanguai_domain::AiSettings {
            ai_enabled: true,
            base_url: src.base_url.clone(),
            api_key: src.api_key.clone(),
            model: src.model.clone(),
        };
        let url = format!("{}/chat/completions", src.base_url.trim_end_matches('/'));
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_millis(src.timeout_ms.max(1_000)))
            .build();
        let body = serde_json::json!({
            "model": src.model,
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
}

impl AdminRoutingGateway {
    /// 控制层开着且地址合法时返回 `http://host:port`（去掉末尾斜杠）。
    fn control_base(&self) -> Option<String> {
        let ep = self.admin.endpoints();
        if !ep.control_layer_enabled {
            return None;
        }
        let base = ep.control_layer_base.trim().trim_end_matches('/').to_string();
        if base.starts_with("http://") || base.starts_with("https://") {
            Some(base)
        } else {
            None
        }
    }

    /// 把一次完整调用交给 Python 控制层（路由 / 限流 / 重试 / 统计都在那边做）。
    fn call_control_layer(
        &self,
        base: &str,
        monster: Option<&str>,
        system: &str,
        user: &str,
    ) -> Result<String, String> {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(60))
            .build();
        let body = serde_json::json!({
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ],
            "metadata": {"monster": monster.unwrap_or("")}
        });
        let resp = agent
            .post(&format!("{base}/v1/chat/completions"))
            .set("Content-Type", "application/json")
            .send_json(body);
        match resp {
            Ok(r) => {
                let v: serde_json::Value =
                    r.into_json().map_err(|e| format!("控制层响应解析失败：{e}"))?;
                v["choices"][0]["message"]["content"]
                    .as_str()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "控制层响应里没有回答内容".to_string())
            }
            Err(ureq::Error::Status(code, r)) => {
                let text = r.into_string().unwrap_or_default();
                let brief: String = text.chars().take(160).collect();
                Err(format!("控制层 HTTP {code}：{brief}"))
            }
            Err(e) => Err(format!("控制层连不上：{e}")),
        }
    }
}

impl AiGateway for AdminRoutingGateway {
    fn complete(&self, system: &str, user: &str) -> Result<String, String> {
        // 1) 反查是哪只小妖（按人格提示词），再取该小妖的可用来源
        let monster_id = self.admin.monster_for_prompt(system);
        let persona = monster_id
            .as_deref()
            .and_then(|m| self.admin.persona(m));
        let effective_system = persona
            .as_ref()
            .map(|p| p.prompt.as_str())
            .filter(|p| !p.trim().is_empty())
            .unwrap_or(system);
        let label = monster_id.clone().unwrap_or_else(|| "-".to_string());

        // 0) 启用 Python 控制层时，优先把调用整体交给它；连不上再走下面的原生路径。
        if let Some(base) = self.control_base() {
            let started = Instant::now();
            match self.call_control_layer(&base, monster_id.as_deref(), effective_system, user) {
                Ok(text) => {
                    self.admin.set_control_state("ok", &format!("由 {base} 处理模型调用"));
                    self.admin.note_call(CallRecord {
                        at_ms: now_ms(),
                        monster: label.clone(),
                        source_id: "control-layer".to_string(),
                        model: "-".to_string(),
                        ok: true,
                        ms: started.elapsed().as_millis() as u64,
                        note: String::new(),
                        via: "python".to_string(),
                    });
                    return Ok(text);
                }
                Err(e) => {
                    self.admin
                        .set_control_state("unreachable", &format!("{base} 调用失败：{e}"));
                    self.admin.note_call(CallRecord {
                        at_ms: now_ms(),
                        monster: label.clone(),
                        source_id: "control-layer".to_string(),
                        model: "-".to_string(),
                        ok: false,
                        ms: started.elapsed().as_millis() as u64,
                        note: format!("{e}；已回退到内置路由"),
                        via: "python".to_string(),
                    });
                    // 落回下面的原生路径
                }
            }
        }

        let src = monster_id
            .as_deref()
            .and_then(|m| self.admin.resolve_source(m))
            .or_else(|| self.admin.resolve_source(""));

        let Some(src) = src else {
            self.admin.note_call(CallRecord {
                at_ms: now_ms(),
                monster: label,
                source_id: "local-fallback".to_string(),
                model: "-".to_string(),
                ok: false,
                ms: 0,
                note: "没有可用模型来源（全部停用或未配置）".to_string(),
                via: "native".to_string(),
            });
            return self.fallback.complete(system, user);
        };
        if src.api_key.trim().is_empty() {
            self.admin.note_call(CallRecord {
                at_ms: now_ms(),
                monster: label,
                source_id: src.id.clone(),
                model: src.model.clone(),
                ok: false,
                ms: 0,
                note: "来源未配置 API Key，走本地兜底".to_string(),
                via: "native".to_string(),
            });
            return self.fallback.complete(system, user);
        }

        // 2) 并发 / 冷却闸门
        if !self.acquire(&src) {
            self.admin.note_call(CallRecord {
                at_ms: now_ms(),
                monster: label,
                source_id: src.id.clone(),
                model: src.model.clone(),
                ok: false,
                ms: 0,
                note: "并发已满或处于失败冷却，走本地兜底".to_string(),
                via: "native".to_string(),
            });
            return self.fallback.complete(system, user);
        }

        let started = Instant::now();
        let mut last_err = String::new();
        let mut ok = false;
        let mut answer = None;
        for attempt in 0..=src.retries {
            match self.call_source(&src, effective_system, user) {
                Ok(text) => {
                    ok = true;
                    answer = Some(text);
                    break;
                }
                Err(e) => {
                    last_err = format!("第{}次：{}", attempt + 1, e);
                    if attempt < src.retries {
                        std::thread::sleep(std::time::Duration::from_millis(300));
                    }
                }
            }
        }
        let ms = started.elapsed().as_millis() as u64;
        self.release(&src.id, ok);
        self.admin.note_call(CallRecord {
            at_ms: now_ms(),
            monster: label,
            source_id: src.id.clone(),
            model: src.model.clone(),
            ok,
            ms,
            note: if ok {
                String::new()
            } else {
                format!("{last_err}；已走本地兜底")
            },
            via: "native".to_string(),
        });
        match answer {
            Some(text) if ok => Ok(text),
            _ => self.fallback.complete(system, user),
        }
    }
}
