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
        self.call_source_detailed(src, system, user).0.map_err(|e| e.0)
    }

    /// 一次模型调用 + 详细采集（HTTP 状态 / usage / reasoning / 耗时）。
    ///
    /// 返回 `(结果, 采集数据)`。`Reasoning` 只在接口真的返回了字段时才填，
    /// 否则明确标 `no_reasoning`，绝不编造。
    fn call_source_detailed(
        &self,
        src: &ModelSource,
        system: &str,
        user: &str,
    ) -> (Result<String, (String, u16)>, CallSample) {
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
        // 原始请求原文：不含 Authorization 头（密钥根本不进这里），
        // 与真正发出去的 body 一致，落库前还会过一遍打码。
        let raw_request = serde_json::to_string(&body).unwrap_or_default();
        let resp = agent
            .post(&url)
            .set("Authorization", &format!("Bearer {}", src.api_key))
            .set("Content-Type", "application/json")
            .send_json(body);
        match resp {
            Ok(r) => {
                let status = r.status();
                // 先拿原始响应文本，再解析 —— 解析失败时也能把原文留给后台看。
                let raw_text = r.into_string().unwrap_or_default();
                let v: serde_json::Value = match serde_json::from_str(&raw_text) {
                    Ok(v) => v,
                    Err(e) => {
                        return (
                            Err((format!("响应解析失败：{e}"), status)),
                            CallSample {
                                http_status: status,
                                raw_request,
                                raw_response: cap_raw(raw_text),
                                ..Default::default()
                            },
                        )
                    }
                };
                let mut sample = CallSample {
                    http_status: status,
                    usage: v.get("usage").filter(|u| !u.is_null()).cloned(),
                    raw_request,
                    raw_response: cap_raw(raw_text),
                    ..Default::default()
                };
                // reasoning / thinking：不同服务字段名不一样，按优先级找。
                for field in ["reasoning_content", "reasoning", "thinking"] {
                    if let Some(t) = v["choices"][0]["message"][field].as_str() {
                        if !t.trim().is_empty() {
                            sample.reasoning = crate::trace::Reasoning {
                                returned: true,
                                text: t.to_string(),
                                field: field.to_string(),
                            };
                            break;
                        }
                    }
                }
                if !sample.reasoning.returned {
                    sample.reasoning = crate::trace::Reasoning::none();
                }
                let answer = v["choices"][0]["message"]["content"]
                    .as_str()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                match answer {
                    Some(text) => {
                        sample.raw_answer = text.clone();
                        (Ok(text), sample)
                    }
                    None => (
                        Err(("响应里没有回答内容".to_string(), status)),
                        sample,
                    ),
                }
            }
            Err(ureq::Error::Status(code, r)) => {
                let text = r.into_string().unwrap_or_default();
                let brief: String = text.chars().take(160).collect();
                (
                    Err((format!("HTTP {code}：{brief}"), code)),
                    CallSample {
                        http_status: code,
                        raw_request,
                        raw_response: cap_raw(text),
                        ..Default::default()
                    },
                )
            }
            Err(e) => (
                Err((format!("网络错误：{e}"), 0)),
                // 网络层就断了：响应体为空，但请求原文要留住（能看清发没发出去）。
                CallSample {
                    raw_request,
                    raw_response: format!("网络错误：{e}"),
                    ..Default::default()
                },
            ),
        }
    }
}

/// 原始请求 / 响应体积上限：正常回复几 KB，异常时也别把追踪库撑爆。
fn cap_raw(s: String) -> String {
    const MAX: usize = 20_000;
    if s.chars().count() <= MAX {
        return s;
    }
    let mut out: String = s.chars().take(MAX).collect();
    out.push_str("…（已截断）");
    out
}

/// 一次模型调用的原始采集数据（拼 `ModelCall` 用）。
#[derive(Default)]
struct CallSample {
    http_status: u16,
    usage: Option<serde_json::Value>,
    reasoning: crate::trace::Reasoning,
    raw_answer: String,
    /// 实际发出的请求体 JSON 原文（脱敏前；落库前统一打码）。
    raw_request: String,
    /// 模型返回的响应体 JSON 原文（HTTP 报错时是错误响应体）。
    raw_response: String,
}

/// system 提示词版本号：内容哈希前 12 位（判断「是不是人设/提示词改过」）。
fn prompt_version(system: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(system.as_bytes());
    let d = h.finalize();
    d.iter().take(6).map(|b| format!("{b:02x}")).collect()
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
        // 只在有追踪上下文时采集（应用层完全无感知）。
        let tracing = crate::trace::trace_active();
        let system_version = prompt_version(effective_system);

        // 追踪明细里要带的小妖名（按人格反查）。
        // `base_url` 默认空：只有真的决定请求某个模型地址时才填（见下面的调用点），
        // 这样「控制层 / 本地兜底」不会在追踪里凭空出现一个模型地址。
        let trace_base = |model: &str, source_id: &str, source_kind: &str, via: &str| {
            crate::trace::ModelCall {
                at_ms: now_ms(),
                model: model.to_string(),
                source_id: source_id.to_string(),
                source_kind: source_kind.to_string(),
                via: via.to_string(),
                base_url: String::new(),
                system_version: system_version.clone(),
                system_prompt: effective_system.to_string(),
                user_prompt: user.to_string(),
                ..Default::default()
            }
        };
        // 0) 启用 Python 控制层时，优先把调用整体交给它；连不上再走下面的原生路径。
        if let Some(base) = self.control_base() {
            let started = Instant::now();
            match self.call_control_layer(&base, monster_id.as_deref(), effective_system, user) {
                Ok(text) => {
                    self.admin.set_control_state("ok", &format!("由 {base} 处理模型调用"));
                    let ms = started.elapsed().as_millis() as u64;
                    self.admin.note_call(CallRecord {
                        at_ms: now_ms(),
                        monster: label.clone(),
                        source_id: "control-layer".to_string(),
                        model: "-".to_string(),
                        ok: true,
                        ms,
                        note: String::new(),
                        via: "python".to_string(),
                    });
                    if tracing {
                        let mut c = trace_base("-", "control-layer", "control_layer", "python");
                        c.base_url = format!("{base}/v1/chat/completions");
                        c.first_attempt_ms = ms;
                        c.total_ms = ms;
                        c.http_status = 200;
                        c.ok = true;
                        c.answer = text.clone();
                        crate::trace::trace_call(c);
                    }
                    return Ok(text);
                }
                Err(e) => {
                    self.admin
                        .set_control_state("unreachable", &format!("{base} 调用失败：{e}"));
                    let ms = started.elapsed().as_millis() as u64;
                    self.admin.note_call(CallRecord {
                        at_ms: now_ms(),
                        monster: label.clone(),
                        source_id: "control-layer".to_string(),
                        model: "-".to_string(),
                        ok: false,
                        ms,
                        note: format!("{e}；已回退到内置路由"),
                        via: "python".to_string(),
                    });
                    if tracing {
                        let mut c = trace_base("-", "control-layer", "control_layer", "python");
                        c.base_url = format!("{base}/v1/chat/completions");
                        c.first_attempt_ms = ms;
                        c.total_ms = ms;
                        c.ok = false;
                        c.error = e.clone();
                        crate::trace::trace_call(c);
                    }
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
            if tracing {
                let mut c = trace_base("-", "local-fallback", "local_fallback", "local");
                c.ok = false;
                c.error = "没有可用模型来源（全部停用或未配置）".to_string();
                crate::trace::trace_call(c);
            }
            return self.fallback.complete(system, user);
        };
        // 该小妖有没有被单独指定来源 —— 用于区分「专属模型」与「全局默认」。
        let source_kind = if monster_id.is_some() && self.admin.routing().monsters.contains_key(monster_id.as_deref().unwrap_or("")) {
            "dedicated"
        } else {
            "global_default"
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
            if tracing {
                let mut c = trace_base(&src.model, &src.id, source_kind, "native");
                c.base_url = format!("{}/chat/completions", src.base_url.trim_end_matches('/'));
                c.ok = false;
                c.error = "来源未配置 API Key，走本地兜底".to_string();
                crate::trace::trace_call(c);
            }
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
            if tracing {
                let mut c = trace_base(&src.model, &src.id, source_kind, "native");
                c.base_url = format!("{}/chat/completions", src.base_url.trim_end_matches('/'));
                c.ok = false;
                c.error = "并发已满或处于失败冷却，走本地兜底".to_string();
                crate::trace::trace_call(c);
            }
            return self.fallback.complete(system, user);
        }

        let started = Instant::now();
        let mut last_err = String::new();
        let mut ok = false;
        let mut answer = None;
        let mut first_attempt_ms = 0u64;
        let mut sample = CallSample::default();
        let mut attempts = 0u32;
        for attempt in 0..=src.retries {
            attempts = attempt + 1;
            let t = Instant::now();
            let (res, s) = self.call_source_detailed(&src, effective_system, user);
            if attempt == 0 {
                first_attempt_ms = t.elapsed().as_millis() as u64;
            }
            sample = s;
            match res {
                Ok(text) => {
                    ok = true;
                    answer = Some(text);
                    break;
                }
                Err((e, _)) => {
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
        if tracing {
            let mut c = trace_base(&src.model, &src.id, source_kind, "native");
            c.base_url = format!("{}/chat/completions", src.base_url.trim_end_matches('/'));
            c.first_attempt_ms = first_attempt_ms;
            c.total_ms = ms;
            c.http_status = sample.http_status;
            c.ok = ok;
            c.retries = attempts.saturating_sub(1);
            // 后面的运行日志还要读 token 用量，这里克隆一份，别把 sample 搬走。
            c.usage = sample.usage.clone();
            c.reasoning = sample.reasoning;
            c.answer = sample.raw_answer;
            c.raw_request = cap_raw(sample.raw_request);
            c.raw_response = sample.raw_response;
            if !ok {
                c.error = last_err.clone();
            }
            crate::trace::trace_call(c);
        }
        // 运行日志也记一条模型调用结果：后台「日志 / 轨迹」不切到追踪详情，
        // 也能直接看到模型名、地址、状态码、耗时、token 和失败原因，
        // 而不是只有一句「失败」。地址里不含 key（key 只在 Authorization 头）
        // 且落盘前还会过一遍打码。
        let url = format!("{}/chat/completions", src.base_url.trim_end_matches('/'));
        let tokens = sample
            .usage
            .as_ref()
            .map(|u| {
                format!(
                    "输入{} 输出{}",
                    u.get("prompt_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
                    u.get("completion_tokens").and_then(|v| v.as_u64()).unwrap_or(0)
                )
            })
            .unwrap_or_else(|| "未返回".to_string());
        if ok {
            crate::applog::info(
                "模型调用",
                format!(
                    "模型调用成功 模型={} 地址={} 状态码={} 耗时={}ms token={}",
                    src.model, url, sample.http_status, ms, tokens
                ),
            );
        } else {
            crate::applog::warn(
                "模型调用",
                format!(
                    "模型调用失败 模型={} 地址={} 状态码={} 耗时={}ms 重试={} 原因={}；已走本地兜底",
                    src.model, url, sample.http_status, ms, attempts.saturating_sub(1), last_err
                ),
            );
        }
        match answer {
            Some(text) if ok => Ok(text),
            _ => self.fallback.complete(system, user),
        }
    }
}
