//! 商业化漏斗指标（**从真实事件算**，CI 里真跑、真实打印数字）。
//!
//! 输入是事件 JSONL 的每一行（与 [telemetry 落盘格式](crate::telemetry::event::TelemetryEvent)
//! 一致）：`event` / `ts` / `session_id` / `props`。这里不关心事件来自哪台机器，
//! 只按**事件顶层 `session_id`** 归属会话、按 `ts` 还原先后，正是分析侧的取数口径。
//!
//! 两个对外指标：
//!
//! * **转人工率** = 出现过 `handoff_to_human_requested` 的会话数 ÷ 出现过
//!   `chat_send` 的会话数（分母只算真聊过天的会话，避免把仅启动的空会话算进去）；
//! * **首次响应时长** = 同一会话里 `support_reply_sent` 的首次时刻 − 首次
//!   `handoff_to_human_requested` 的时刻（**用户感知的等待时间**）；
//!   另附「接单 → 回复」耗时（`handoff_accepted` → 首次回复），用于区分
//!   「排队没人接」和「接了回得慢」。
//!
//! 口径固定、纯函数、不读文件、不依赖时钟：给什么事件算什么数。

use std::collections::BTreeMap;

/// 单个会话里与漏斗相关的时刻（毫秒）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SessionTimes {
    chatted: bool,
    handoff_requested: Option<i64>,
    handoff_requests: u64,
    accepted: Option<i64>,
    replied: Option<i64>,
}

/// 漏斗指标结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FunnelMetrics {
    /// 聊过天的会话数（分母）
    pub chat_sessions: u64,
    /// 聊过天且请求过转人工的会话数（分子）
    pub handoff_sessions: u64,
    /// 转人工会话数 ÷ 聊天会话数；分母为 0 时为 `None`（不返回 NaN 冒充数字）
    pub handoff_rate: Option<f64>,
    /// `handoff_to_human_requested` 事件总条数（含同一会话的重复请求）
    pub handoff_requests: u64,
    /// 请求过转人工、且收到了人工回复的会话数
    pub responded_sessions: u64,
    /// 每个「请求 → 首次人工回复」的等待时长（毫秒），按会话 id 升序
    pub first_response_ms: Vec<(String, u64)>,
    /// 每个「接单 → 首次人工回复」的耗时（毫秒），按会话 id 升序
    pub accept_to_reply_ms: Vec<(String, u64)>,
}

impl FunnelMetrics {
    /// 首次响应时长均值（毫秒，整数四舍五入）；没有样本时 `None`。
    pub fn mean_first_response_ms(&self) -> Option<u64> {
        mean_u64(self.first_response_ms.iter().map(|(_, v)| *v))
    }

    /// 首次响应时长中位数（毫秒）；没有样本时 `None`。
    pub fn median_first_response_ms(&self) -> Option<u64> {
        median_u64(self.first_response_ms.iter().map(|(_, v)| *v))
    }

    /// 首次响应时长最大值（毫秒）；没有样本时 `None`。
    pub fn max_first_response_ms(&self) -> Option<u64> {
        self.first_response_ms.iter().map(|(_, v)| *v).max()
    }

    /// 转人工率（百分比，保留一位小数）；分母为 0 时 `None`。
    pub fn handoff_rate_percent(&self) -> Option<f64> {
        self.handoff_rate.map(|r| (r * 1000.0).round() / 10.0)
    }
}

/// 从事件 JSON 行计算指标。无法解析或缺少 `event` / `session_id` 的行直接跳过
/// （埋点永远不能因为脏数据让分析流程挂掉）。
pub fn compute<'a, I>(events: I) -> FunnelMetrics
where
    I: IntoIterator<Item = &'a str>,
{
    let mut by_session: BTreeMap<String, SessionTimes> = BTreeMap::new();
    for raw in events {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(name) = v.get("event").and_then(|x| x.as_str()) else {
            continue;
        };
        let Some(sid) = v.get("session_id").and_then(|x| x.as_str()) else {
            continue;
        };
        let Some(ts) = v.get("ts").and_then(|x| x.as_i64()) else {
            continue;
        };
        let entry = by_session.entry(sid.to_string()).or_default();
        match name {
            "chat_send" => entry.chatted = true,
            "handoff_to_human_requested" => {
                entry.handoff_requests += 1;
                entry.handoff_requested = Some(match entry.handoff_requested {
                    Some(prev) => prev.min(ts),
                    None => ts,
                });
            }
            "handoff_accepted" => {
                entry.accepted = Some(match entry.accepted {
                    Some(prev) => prev.min(ts),
                    None => ts,
                });
            }
            "support_reply_sent" => {
                entry.replied = Some(match entry.replied {
                    Some(prev) => prev.min(ts),
                    None => ts,
                });
            }
            _ => {}
        }
    }

    let mut out = FunnelMetrics::default();
    for (sid, t) in &by_session {
        if t.chatted {
            out.chat_sessions += 1;
        }
        out.handoff_requests += t.handoff_requests;
        let Some(requested_at) = t.handoff_requested else {
            continue;
        };
        if !t.chatted {
            // 统计口径要求「聊过天才会转人工」；脏数据不参与分子，但在下面的
            // 响应时长里仍可按会话算——这里只控制转人工率分子。
            continue;
        }
        out.handoff_sessions += 1;
        if let Some(replied_at) = t.replied {
            out.responded_sessions += 1;
            // 回复早于请求属于事件乱序/时钟漂移，按 0 计，不让指标出现负数。
            let wait = replied_at.saturating_sub(requested_at).max(0) as u64;
            out.first_response_ms.push((sid.clone(), wait));
            if let Some(accepted_at) = t.accepted {
                if accepted_at <= replied_at {
                    out.accept_to_reply_ms
                        .push((sid.clone(), (replied_at - accepted_at) as u64));
                }
            }
        }
    }
    out.handoff_rate = if out.chat_sessions == 0 {
        None
    } else {
        Some(out.handoff_sessions as f64 / out.chat_sessions as f64)
    };
    out
}

fn mean_u64<I: Iterator<Item = u64>>(it: I) -> Option<u64> {
    let (sum, n) = it.fold((0u128, 0u64), |(s, n), v| (s + v as u128, n + 1));
    if n == 0 {
        None
    } else {
        Some(((sum + (n as u128 / 2)) / n as u128) as u64)
    }
}

fn median_u64<I: Iterator<Item = u64>>(it: I) -> Option<u64> {
    let mut v: Vec<u64> = it.collect();
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        // 偶数个取中间两个的均值（整数四舍五入）
        ((v[n / 2 - 1] as u128 + v[n / 2] as u128 + 1) / 2) as u64
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(name: &str, ts: i64, sid: &str) -> String {
        format!(r#"{{"event":"{name}","ts":{ts},"session_id":"{sid}","props":{{}}}}"#)
    }

    #[test]
    fn empty_input_yields_no_nan() {
        let m = compute(std::iter::empty());
        assert_eq!(m.chat_sessions, 0);
        assert_eq!(m.handoff_rate, None);
        assert_eq!(m.mean_first_response_ms(), None);
        assert_eq!(m.median_first_response_ms(), None);
        assert_eq!(m.handoff_rate_percent(), None);
    }

    #[test]
    fn rate_and_first_response_from_real_events() {
        let lines = vec![
            // 会话 a：聊天 → 1s 后转人工 → 2s 后接单 → 再接 3s 回复
            ev("chat_send", 1_000, "a"),
            ev("handoff_to_human_requested", 2_000, "a"),
            ev("handoff_accepted", 4_000, "a"),
            ev("support_reply_sent", 7_000, "a"),
            // 会话 b：聊天 → 转人工（重复两次，只算一次会话）→ 10s 后回复（没接单记录）
            ev("chat_send", 1_000, "b"),
            ev("handoff_to_human_requested", 2_100, "b"),
            ev("handoff_to_human_requested", 2_500, "b"),
            ev("support_reply_sent", 12_100, "b"),
            // 会话 c：只聊天，没转人工
            ev("chat_send", 1_000, "c"),
            // 会话 d：只转人工没聊天（脏数据，不进分子）
            ev("handoff_to_human_requested", 1_000, "d"),
            // 非漏斗事件 / 脏行
            ev("app_start", 1, "a"),
            "not json".to_string(),
            r#"{"event":"chat_send"}"#.to_string(),
        ];
        let m = compute(lines.iter().map(|s| s.as_str()));
        assert_eq!(m.chat_sessions, 3, "chat_send 会话：a/b/c");
        assert_eq!(m.handoff_sessions, 2, "只有 a/b 既聊天又转人工");
        assert_eq!(m.handoff_requests, 3, "a 1 次 + b 2 次");
        assert_eq!(m.responded_sessions, 2);
        assert_eq!(m.handoff_rate, Some(2.0 / 3.0));
        assert_eq!(m.handoff_rate_percent(), Some(66.7));
        assert_eq!(
            m.first_response_ms,
            vec![("a".to_string(), 5_000), ("b".to_string(), 10_000)]
        );
        assert_eq!(m.mean_first_response_ms(), Some(7_500));
        assert_eq!(m.median_first_response_ms(), Some(7_500));
        assert_eq!(m.max_first_response_ms(), Some(10_000));
        assert_eq!(m.accept_to_reply_ms, vec![("a".to_string(), 3_000)]);
    }

    #[test]
    fn reply_before_request_never_goes_negative() {
        let lines = vec![
            ev("chat_send", 1_000, "x"),
            ev("support_reply_sent", 5_000, "x"),
            ev("handoff_to_human_requested", 9_000, "x"),
        ];
        let m = compute(lines.iter().map(|s| s.as_str()));
        assert_eq!(m.first_response_ms, vec![("x".to_string(), 0)]);
        assert_eq!(m.responded_sessions, 1);
    }
}
