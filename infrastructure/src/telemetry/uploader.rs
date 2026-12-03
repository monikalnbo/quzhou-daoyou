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
    if !cfg.enabled {
        return Err("上报开关未打开".to_string());
    }
    if batch.is_empty() {
        return Ok(());
    }
    let events: Vec<serde_json::Value> = batch
        .iter()
        .map(|e| redact_value(&serde_json::to_value(e).unwrap_or_default()))
        .collect();
    let body = serde_json::json!({ "events": events });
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
    let v: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("上报响应解析失败：{e}"))?;
    match v.get("code").and_then(|c| c.as_i64()) {
        Some(0) => Ok(()),
        Some(c) => Err(format!(
            "上报被拒绝：code={c} {}",
            v.get("message").and_then(|m| m.as_str()).unwrap_or("")
        )),
        None => Ok(()), // 兼容旧后台：没有外壳就当成功
    }
}

/// 带指数退避的重试（`sleep` 可注入，测试里传空实现）。
pub fn send_with_retry(
    cfg: &UploadConfig,
    batch: &[TelemetryEvent],
    mut sleep: impl FnMut(Duration),
) -> Result<(), String> {
    let mut last = String::new();
    for attempt in 0..MAX_ATTEMPTS {
        match send_batch(cfg, batch) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = e;
                if attempt + 1 < MAX_ATTEMPTS {
                    sleep(backoff_delay(attempt));
                }
            }
        }
    }
    Err(last)
}

/// 待补发队列（JSONL，一行一条；写失败只返回错误，不 panic）。
#[derive(Clone, Debug)]
pub struct PendingQueue {
    path: PathBuf,
}

impl PendingQueue {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(PENDING_FILE),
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

    /// 真起一个本地 TCP 服务：第一次返回 500，第二次返回 200。
    /// 验证「失败 → 退避 → 重试成功」，不依赖任何测试框架的 HTTP 工具。
    #[test]
    fn retries_after_server_error_then_succeeds() {
        use std::io::{Read, Write as IoWrite};
        use std::net::TcpListener;

        // 服务端**只监听一个端口**，用一个小状态机决定每次连接回什么：
        // 第 1 次 500（模拟后台故障），之后都是 200（模拟恢复）。
        //
        // 踩过的坑（run 47136976406）：Windows 上连续两笔立刻重连时，偶尔会吃到
        // `WSAECONNREFUSED`（目标机器主动拒绝）。那条是**产品代码里真实会遇到的**
        // 传输层失败，`send_with_retry` 本来就会重试，所以这里让服务端多接几笔，
        // 断言的是「重试之后最终成功」而不是「第二笔一定连得上」。
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let mut hits = 0;
            // 上限比 MAX_ATTEMPTS 多 2，保证客户端重试用完了这边还在听。
            while hits < 7 {
                let Ok((mut s, _peer)) = listener.accept() else {
                    break;
                };
                // 读到请求头结束即可（body 不重要）。
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                hits += 1;
                let (status, body) = if hits == 1 {
                    (
                        "500 Internal Server Error",
                        r#"{"code":50001,"message":"boom","data":null,"request_id":"r1"}"#,
                    )
                } else {
                    (
                        "200 OK",
                        r#"{"code":0,"message":"ok","data":{"accepted":1},"request_id":"r2"}"#,
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.flush();
                // 回完 200 就收摊，否则 join 会一直等 accept。
                if hits > 1 {
                    break;
                }
            }
            hits
        });

        let cfg = UploadConfig::from_parts(true, &format!("http://{addr}"), "tok");
        let mut slept = Vec::new();
        let r = send_with_retry(&cfg, &[ev(1)], |d| slept.push(d));
        assert!(r.is_ok(), "服务端恢复后应成功：{r:?}");
        assert_eq!(
            slept.first().copied(),
            Some(Duration::from_secs(1)),
            "第一次收到 500 后应按指数退避，首档 1 秒；实际 slept={slept:?}"
        );
        assert!(
            slept.iter().all(|d| *d <= Duration::from_secs(8)),
            "重试间隔不应超过 8 秒：{slept:?}"
        );
        assert!(slept.len() <= 3, "最多重试几次就够，实际 slept={slept:?}");
        let hits = handle.join().unwrap();
        assert!(
            hits >= 2,
            "服务端至少应收到 1 次失败请求 + 1 次成功请求，实际 {hits}"
        );
    }
}
