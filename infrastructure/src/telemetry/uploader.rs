//! 上报链路（可关）。
//!
//! * 默认**关闭**：开关来自设置文件 `telemetry_enabled`（默认 false），
//!   关闭时事件只落本地，不发任何网络请求。
//! * 打开后按批 `POST {base_url}/v1/events`，请求体 `{ "events": [...] }`，
//!   走统一响应外壳（`code == 0` 才算成功）。
//! * 失败按指数退避重试（1s、2s、4s…，上限 60s，最多 [`MAX_ATTEMPTS`] 次）；
//!   最终仍失败就把这一批写进 `pending-events.jsonl`，下次 flush 优先补发。
//! * 上传前对每条事件跑一遍脱敏（见 [`super::redact`]）。
//!
//! 压缩是可选项：当前实现不加压缩（事件 JSON 很小），协议上服务端两种都接受。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::event::TelemetryEvent;
use super::redact::redact_value;

/// 补发文件名（与事件文件同目录）。
pub const PENDING_FILE: &str = "pending-events.jsonl";
/// 单批最多送多少条。
pub const MAX_BATCH: usize = 200;
/// 最多重试几次。
pub const MAX_ATTEMPTS: u32 = 5;
/// 退避上限。
pub const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// 上报配置（由设置文件 + 连接配置组装）。
#[derive(Clone, Debug, PartialEq)]
pub struct UploadConfig {
    /// 总开关（默认 false）
    pub enabled: bool,
    /// 后台地址，例如 `http://127.0.0.1:8642`
    pub base_url: String,
    /// X-App-Token
    pub token: String,
    pub max_batch: usize,
}

impl UploadConfig {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            base_url: String::new(),
            token: String::new(),
            max_batch: MAX_BATCH,
        }
    }

    pub fn from_parts(enabled: bool, base_url: &str, token: &str) -> Self {
        Self {
            enabled,
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            max_batch: MAX_BATCH,
        }
    }
}

/// 第 `attempt` 次重试前的等待时长：1s、2s、4s、8s…上限 60s。
pub fn backoff_delay(attempt: u32) -> Duration {
    let secs = 1u64.checked_shl(attempt.min(6)).unwrap_or(64);
    Duration::from_secs(secs.min(MAX_BACKOFF.as_secs()))
}

/// 用 ureq 发一批（已脱敏）。`Ok(())` 表示服务端确认 `code == 0`。
pub fn send_batch(cfg: &UploadConfig, batch: &[TelemetryEvent]) -> Result<(), String> {
    send_batch_with_trace(cfg, batch, None)
}

/// 发一批事件，并可顺带带一条客户端侧全链路追踪。
///
/// 服务端按 `trace.trace_id` 幂等落盘：重试 / 断网补传同一条不会产生重复记录。
pub fn send_batch_with_trace(
    cfg: &UploadConfig,
    batch: &[TelemetryEvent],
    trace: Option<&serde_json::Value>,
) -> Result<(), String> {
    let mut body = serde_json::json!({ "events": Vec::<serde_json::Value>::new() });
    if let Some(t) = trace {
        // 追踪里的用户问题 / 模型原文同样先脱敏再出门（与事件口径一致）。
        body["trace"] = redact_value(t);
    }
    post_envelope(cfg, batch, body)
}

/// 向**白名单内的** `/v1/events` 发一个带统一外壳的请求体。
///
/// 游客端传 `{trace}`（端上追踪上报）；商家 / 客服端事件上报走 [`send_batch`]。
/// 白名单判定在调用点完成（`VisitorClient::allows_path("/v1/events")`）。
pub fn post_envelope(
    cfg: &UploadConfig,
    batch: &[TelemetryEvent],
    mut body: serde_json::Value,
) -> Result<(), String> {
    if !cfg.enabled {
        return Err("上报开关未打开".to_string());
    }
    if batch.is_empty() && body.get("trace").is_none() {
        // 空事件 + 空追踪：没有可发的（保留原语义：不空转网络）。
        if body
            .get("events")
            .and_then(|e| e.as_array())
            .map(|a| a.is_empty())
            .unwrap_or(true)
        {
            return Ok(());
        }
    }
    let events: Vec<serde_json::Value> = batch
        .iter()
        .map(|e| redact_value(&serde_json::to_value(e).unwrap_or_default()))
        .collect();
    body["events"] = serde_json::Value::Array(events);
    let url = format!("{}/v1/events", cfg.base_url);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(20))
        .build();
    let resp = agent
        .post(&url)
        .set("X-App-Token", &cfg.token)
        .send_json(body)
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("上报返回 HTTP {code}"),
            ureq::Error::Transport(t) => format!("上报连不上后台：{t}"),
        })?;
    let rid = resp
        .header("x-request-id")
        .map(|h| h.to_string())
        .unwrap_or_else(|| "-".to_string());
    let v: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("上报响应解析失败：{e}"))?;
    match v.get("code").and_then(|c| c.as_i64()) {
        Some(0) => Ok(()),
        Some(c) => Err(format!(
            "上报被拒绝：code={c} {} request_id={rid}",
            v.get("message").and_then(|m| m.as_str()).unwrap_or("")
        )),
        None => Ok(()), // 兼容旧后台：没有外壳就当成功
    }
}

/// 发一批**运行日志**到 `POST {base_url}/v1/logs`，请求体 `{ "logs": [...] }`。
///
/// 与事件上报是两条独立通道：事件默认关，运行日志随后台地址配置自动上传
/// （用户硬要求：日志要全部回传到后端，方便判断故障）。失败绝不丢：
/// 由调用方把这一批退回本地 `pending-logs.jsonl`，下一拍再发。
pub fn send_log_batch(cfg: &UploadConfig, logs: &[serde_json::Value]) -> Result<(), String> {
    if !cfg.enabled {
        return Err("上报开关未打开".to_string());
    }
    if logs.is_empty() {
        return Ok(());
    }
    let redacted: Vec<serde_json::Value> = logs.iter().map(redact_value).collect();
    let body = serde_json::json!({ "logs": redacted });
    let url = format!("{}/v1/logs", cfg.base_url);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(20))
        .build();
    let resp = agent
        .post(&url)
        .set("X-App-Token", &cfg.token)
        .send_json(body)
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("日志上报返回 HTTP {code}"),
            ureq::Error::Transport(t) => format!("日志上报连不上后台：{t}"),
        })?;
    let rid = resp
        .header("x-request-id")
        .map(|h| h.to_string())
        .unwrap_or_else(|| "-".to_string());
    let v: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("日志上报响应解析失败：{e}"))?;
    match v.get("code").and_then(|c| c.as_i64()) {
        Some(0) => Ok(()),
        Some(c) => Err(format!(
            "日志上报被拒绝：code={c} {} request_id={rid}",
            v.get("message").and_then(|m| m.as_str()).unwrap_or("")
        )),
        None => Ok(()), // 兼容旧后台：没有外壳就当成功
    }
}

/// 带指数退避重试地补传一批日志。
pub fn send_logs_with_retry(
    cfg: &UploadConfig,
    logs: &[serde_json::Value],
    sleep: impl FnMut(Duration),
) -> Result<(), String> {
    retry_loop(|| send_log_batch(cfg, logs), sleep).0
}

/// 重试的实际流程：`send` 负责发一次、`sleep` 负责退避等待，
/// 两者都可注入 —— 生产用 [`send_with_retry`]，测试可以换掉 `send`，
/// 不依赖真实端口，避免 Windows 上 TCP backlog / 端口复用的时序抖动。
fn retry_loop(
    mut send: impl FnMut() -> Result<(), String>,
    mut sleep: impl FnMut(Duration),
) -> (Result<(), String>, usize) {
    let mut last = String::new();
    let mut attempts = 0usize;
    for attempt in 0..MAX_ATTEMPTS {
        attempts += 1;
        match send() {
            Ok(()) => return (Ok(()), attempts),
            Err(e) => {
                last = e;
                if attempt + 1 < MAX_ATTEMPTS {
                    sleep(backoff_delay(attempt));
                }
            }
        }
    }
    (Err(last), attempts)
}

/// 带指数退避的重试（`sleep` 可注入，测试里传空实现）。
pub fn send_with_retry(
    cfg: &UploadConfig,
    batch: &[TelemetryEvent],
    sleep: impl FnMut(Duration),
) -> Result<(), String> {
    retry_loop(|| send_batch(cfg, batch), sleep).0
}

/// 只补传一条客户端追踪（带指数退避）。服务端幂等，重试用同一个 trace_id 是安全的。
pub fn send_trace_with_retry(
    cfg: &UploadConfig,
    trace: &serde_json::Value,
    sleep: impl FnMut(Duration),
) -> Result<(), String> {
    retry_loop(|| send_batch_with_trace(cfg, &[], Some(trace)), sleep).0
}

/// 待补发队列（JSONL，一行一条；写失败只返回错误，不 panic）。
#[derive(Clone, Debug)]
pub struct PendingQueue {
    path: PathBuf,
}

impl PendingQueue {
    pub fn new(dir: &Path) -> Self {
        Self::new_named(dir, PENDING_FILE)
    }

    /// 同目录下另一个补传队列（例如客户端追踪 [`super::PENDING_TRACES_FILE`]）。
    pub fn new_named(dir: &Path, file: &str) -> Self {
        Self {
            path: dir.join(file),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 追加一批（失败的事件原样留到下次）。
    pub fn push(&self, lines: &[String]) -> std::io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        for l in lines {
            f.write_all(l.as_bytes())?;
            f.write_all(b"\n")?;
        }
        f.flush()
    }

    /// 追加并保证文件里最多 `cap` 条：超出时丢**最旧**的，保留最新。
    ///
    /// 客户端追踪用它：断网很久时队列不能无限涨（上限见
    /// [`super::MAX_TRACES`]），但丢的是最旧的，最近的故障一定还在。
    pub fn push_capped(&self, lines: &[String], cap: usize) -> std::io::Result<()> {
        self.push(lines)?;
        if cap == 0 {
            return Ok(());
        }
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Ok(());
        };
        let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if all.len() <= cap {
            return Ok(());
        }
        let keep = &all[all.len() - cap..];
        let tmp = self.path.with_extension("jsonl.tmp");
        std::fs::write(&tmp, keep.join("\n") + "\n")?;
        std::fs::rename(&tmp, &self.path)
    }

    /// 只读看队头最多 `max` 条（**不删**）。
    ///
    /// 给「发成功才出队」用：网络请求期间这个文件要一直保留整批，进程被
    /// 强杀 / 掉电也不会丢；发成功后再用 [`Self::drop_front`] 精确移走。
    /// 以前 `take` 是先移除再发，发到一半进程挂了，这一批就从磁盘上消失了——
    /// 违反用户「不许因为传输失败就把日志吞掉」的硬要求。
    pub fn peek(&self, max: usize) -> Vec<String> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .take(max)
            .map(|s| s.to_string())
            .collect()
    }

    /// 发成功后从队头移走 `n` 行；文件里不足就按实际清空（幂等）。
    ///
    /// 返回「队列确实改掉了」。写临时文件或改名失败时返回 `false` 且原文件
    /// 保持不动——调用方据此继续把这批算在待补传里，宁可重发也不丢。
    pub fn drop_front(&self, n: usize) -> bool {
        if n == 0 {
            return true;
        }
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            // 文件不存在 = 本来就没有待补传，算成功。
            return true;
        };
        let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let rest: Vec<&str> = all.iter().skip(n).cloned().collect();
        if rest.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                Err(_) => false,
            };
        }
        let tmp = self.path.with_extension("jsonl.tmp");
        if std::fs::write(&tmp, rest.join("\n") + "\n").is_err() {
            return false;
        }
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        true
    }

    /// 取最多 `max` 条并清空文件（先读后清，失败保持原样）。
    pub fn take(&self, max: usize) -> Vec<String> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let mut lines: Vec<String> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|s| s.to_string())
            .collect();
        if lines.is_empty() {
            let _ = std::fs::remove_file(&self.path);
            return Vec::new();
        }
        let rest = if lines.len() > max {
            lines.split_off(max)
        } else {
            Vec::new()
        };
        // 先写回剩余，再返回本次要发的；写回失败就不发，避免丢数据。
        let write_rest = || -> std::io::Result<()> {
            if rest.is_empty() {
                let _ = std::fs::remove_file(&self.path);
                Ok(())
            } else {
                let body = rest.join("\n") + "\n";
                let tmp = self.path.with_extension("jsonl.tmp");
                std::fs::write(&tmp, body)?;
                std::fs::rename(&tmp, &self.path)
            }
        };
        if write_rest().is_err() {
            return Vec::new();
        }
        lines
    }

    pub fn len(&self) -> usize {
        std::fs::read_to_string(&self.path)
            .map(|t| t.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 行 → 事件（解析失败的行直接跳过，坏数据不阻塞整批）。
pub fn parse_lines(lines: &[String]) -> Vec<TelemetryEvent> {
    lines
        .iter()
        .filter_map(|l| serde_json::from_str::<TelemetryEvent>(l).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::event::{AppStartProps, EventProps};

    fn ev(n: usize) -> TelemetryEvent {
        let props = EventProps::AppStart(AppStartProps {
            site: "visitor".into(),
        });
        let mut e = TelemetryEvent::build(&props, 1_700_000_000_000 + n as i64, "s", "p", "1.0.0");
        e.props["seq"] = serde_json::json!(n);
        e
    }

    #[test]
    fn backoff_is_exponential_and_capped() {
        assert_eq!(backoff_delay(0), Duration::from_secs(1));
        assert_eq!(backoff_delay(1), Duration::from_secs(2));
        assert_eq!(backoff_delay(2), Duration::from_secs(4));
        assert_eq!(backoff_delay(3), Duration::from_secs(8));
        assert_eq!(backoff_delay(10), MAX_BACKOFF);
    }

    #[test]
    fn disabled_config_sends_nothing() {
        let cfg = UploadConfig::disabled();
        let err = send_batch(&cfg, &[ev(1)]).unwrap_err();
        assert!(err.contains("未打开"), "{err}");
    }

    #[test]
    fn pending_queue_roundtrip_and_partial_take() {
        let dir = std::env::temp_dir().join(format!(
            "sanguai_pending_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let q = PendingQueue::new(&dir);
        assert!(q.is_empty());
        let lines: Vec<String> = (0..5)
            .map(|n| serde_json::to_string(&ev(n)).unwrap())
            .collect();
        q.push(&lines).unwrap();
        assert_eq!(q.len(), 5);
        let got = q.take(2);
        assert_eq!(got.len(), 2, "一次最多取 max 条");
        assert_eq!(q.len(), 3, "剩下的留到下次");
        let rest = q.take(10);
        assert_eq!(rest.len(), 3);
        assert!(q.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 有上限的队列：超出上限丢最旧的，最新的（往往是刚出故障的那次）一定留着。
    #[test]
    fn capped_queue_keeps_newest_lines() {
        let dir = std::env::temp_dir().join(format!(
            "sanguai_capped_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let q = PendingQueue::new_named(&dir, "pending-traces.jsonl");
        for n in 0..6 {
            q.push_capped(&[format!("trace-{n}")], 3).unwrap();
        }
        assert_eq!(q.len(), 3, "上限 3 条");
        let kept = q.take(10);
        assert_eq!(
            kept,
            vec!["trace-3", "trace-4", "trace-5"],
            "保留最新的 3 条"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 重试节奏：前两次失败、第三次成功。`retry_loop` 的 `send` / `sleep`
    /// 都可注入，这里完全不碰网络 —— 上一版真起 TCP 服务，在 Windows 上
    /// 偶发 `WSAECONNREFUSED`（run 47139589067），是测试写法问题，不是产品问题。
    #[test]
    fn retries_after_server_error_then_succeeds() {
        let mut calls = 0;
        let mut slept = Vec::new();
        let (r, attempts) = retry_loop(
            || {
                calls += 1;
                if calls < 3 {
                    Err(format!("上报返回 HTTP 500（第 {} 次）", calls))
                } else {
                    Ok(())
                }
            },
            |d| slept.push(d),
        );
        assert!(r.is_ok(), "第三次应成功：{r:?}");
        assert_eq!(attempts, 3, "应重试到第三次成功");
        assert_eq!(calls, 3, "send 实际被调用 3 次，实际 {calls}");
        assert_eq!(
            slept,
            vec![Duration::from_secs(1), Duration::from_secs(2)],
            "每次失败后按 1s、2s 退避；实际 slept={slept:?}"
        );
    }

    /// 五次都失败：返回最后一次错误，且正好试满 `MAX_ATTEMPTS` 次。
    #[test]
    fn retries_give_up_after_max_attempts() {
        let mut calls = 0;
        let mut slept = Vec::new();
        let (r, attempts) = retry_loop(
            || {
                calls += 1;
                Err(format!("第 {} 次失败", calls))
            },
            |d| slept.push(d),
        );
        assert!(r.is_err(), "全失败应返回错误");
        assert_eq!(attempts as u32, MAX_ATTEMPTS);
        assert_eq!(calls as u32, MAX_ATTEMPTS);
        assert_eq!(slept.len() as u32, MAX_ATTEMPTS - 1, "最后一次失败后不再等待");
        assert!(
            r.unwrap_err().ends_with(&format!("第 {MAX_ATTEMPTS} 次失败")),
            "应返回最后一次的错误"
        );
    }
}
