//! 三端跨进程链路验证用小工具（只服务验收，不参与三端产品）。
//!
//! 与 `prefs_probe` 同一套路：它本身就是一个**独立进程**，不跑在 CI 的测试
//! 进程里。CI 会用分发包里真实构建出来的三类 exe 同时起三个进程：
//!
//! ```text
//!   sanguai-server.exe --headless   （第 1 个进程：后台，独立窗口）
//!   chain_probe visitor ...         （第 2 个进程：游客）
//!   chain_probe support ...         （第 3 个进程：客服）
//! ```
//!
//! 三个进程之间只有 HTTP / TCP 一条通路。`chain_probe` 不直接读 server 的内存，
//! 走的是和界面完全相同的客户端：游客用 [`VisitorClient`]（白名单里就那 5 个
//! 接口），客服端用 [`SupportClient`]（`X-Support-Token`）。所以「游客转人工 →
//! 客服看见 → 客服回复 → 游客收到」这条链路能跑通，就说明真实的两个界面也能。
//!
//! 用法（都是打印 JSON，CI 再解析断言）：
//!   chain_probe visitor <base_url> <session_key> <message>
//!   chain_probe support <base_url> <session_key> <reply_text>
//!
//! 退出码：0 = 整条链路按顺序跑通；非 0 = 某一步失败（stderr 有人话）。

use std::time::{Duration, Instant};

use sanguai_infrastructure::api_contract::{
    SupportHandoffRequest, SupportSessionView, VisitorMessagesResponse,
};
use sanguai_infrastructure::http_client::{SupportClient, VisitorClient};
use sanguai_infrastructure::{ConnConfig, DEFAULT_TOKEN};

const STEP_TIMEOUT: Duration = Duration::from_secs(20);

fn conn(base_url: &str) -> ConnConfig {
    ConnConfig {
        base_url: base_url.trim_end_matches('/').to_string(),
        token: DEFAULT_TOKEN.to_string(),
    }
}

fn fail(msg: impl AsRef<str>) -> ! {
    eprintln!("链路失败：{}", msg.as_ref());
    std::process::exit(1);
}

/// 游客进程：真登录式探活 → 转人工 → 轮询直到收到客服回复 → 校验内容。
fn visitor(base_url: &str, session_key: &str, message: &str) {
    let client = VisitorClient::new(&conn(base_url));

    client
        .quick_ping()
        .unwrap_or_else(|e| fail(format!("游客端探活 /v1/ping 失败：{e}")));
    eprintln!("[游客进程] 探活成功：/v1/ping");

    let view: SupportSessionView = client
        .support_request(&SupportHandoffRequest {
            session_key: session_key.to_string(),
            shop_id: Some("shop-chain".to_string()),
            channel: Some("visitor".to_string()),
            visitor_pseudo: "pseudo-chain-visitor".to_string(),
            message: message.to_string(),
            client_ts: Some(now_ms()),
        })
        .unwrap_or_else(|e| fail(format!("游客端转人工失败：{e}")));
    if view.state != "waiting_human" {
        fail(format!("转人工后状态应为 waiting_human，实际 {}", view.state));
    }
    eprintln!(
        "[游客进程] 已转人工：session_id={} state={} ticket={}",
        view.session_id, view.state, view.ticket_id
    );

    // 轮询人工回复（真实 UI 也是这么增量拉的：after = 上次 next_after）。
    let deadline = Instant::now() + STEP_TIMEOUT;
    let mut after = 0u64;
    loop {
        let resp: VisitorMessagesResponse = client
            .visitor_messages(session_key, after)
            .unwrap_or_else(|e| fail(format!("游客端拉取人工回复失败：{e}")));
        if !resp.messages.is_empty() {
            let text = &resp.messages[0].text;
            eprintln!(
                "[游客进程] 收到客服回复：session_id={} seq={} state={} text={:?}",
                resp.session_id, resp.messages[0].seq, resp.state, text
            );
            println!(
                "{}",
                serde_json::json!({
                    "role": "visitor",
                    "session_key": session_key,
                    "session_id": resp.session_id,
                    "state": resp.state,
                    "received_seq": resp.messages[0].seq,
                    "received_text": text,
                })
            );
            return;
        }
        if Instant::now() > deadline {
            fail(format!(
                "游客进程等了 {} 秒没收到客服回复（after={after}，state={}）",
                STEP_TIMEOUT.as_secs(),
                resp.state
            ));
        }
        after = resp.next_after;
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// 客服进程：登录 → 待接待列表里看见这条 → 接单 → 回复。
fn support(base_url: &str, session_key: &str, reply_text: &str) {
    let client = SupportClient::new(&conn(base_url));
    let login = client
        .login("kefu", "sanxiao123")
        .unwrap_or_else(|e| fail(format!("客服端登录失败：{e}")));
    eprintln!(
        "[客服进程] 登录成功：username={} display_name={} role={}",
        login.username, login.display_name, login.role
    );
    let client = client.with_support_token(login.token);

    // 待接待列表会轮询刷新：游客进程可能刚发完转人工，这里给它一点时间出现
    // （真实客服台也是这样按刷新间隔重拉，不是一次定生死）。
    let deadline = Instant::now() + STEP_TIMEOUT;
    let item = loop {
        let pending = client
            .pending()
            .unwrap_or_else(|e| fail(format!("客服端取待接待列表失败：{e}")));
        if let Some(hit) = pending.iter().find(|p| p.session_id == session_key) {
            break hit.clone();
        }
        if Instant::now() > deadline {
            fail(format!(
                "待接待列表里等了 {} 秒仍没有 {session_key}（实际 {} 条：{:?}）",
                STEP_TIMEOUT.as_secs(),
                pending.len(),
                pending.iter().map(|p| &p.session_id).collect::<Vec<_>>()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    eprintln!(
        "[客服进程] 待接待列表看见会话：session_id={} wait_ms={} summary={:?} pseudo={}",
        item.session_id, item.wait_ms, item.last_message_summary, item.visitor_pseudo
    );
    if item.last_message_summary.is_empty() {
        fail("待接待列表里这条的最近消息摘要为空");
    }

    let claimed = client
        .claim(session_key)
        .unwrap_or_else(|e| fail(format!("客服端接单失败：{e}")));
    if claimed.state != "human" {
        fail(format!("接单后状态应为 human，实际 {}", claimed.state));
    }
    eprintln!(
        "[客服进程] 已接单：session_id={} state={} assigned_to={:?}",
        claimed.session_id, claimed.state, claimed.assigned_to
    );

    let sent = client
        .reply(session_key, reply_text)
        .unwrap_or_else(|e| fail(format!("客服端回复失败：{e}")));
    eprintln!(
        "[客服进程] 已回复：session_id={} seq={} text={:?}",
        sent.session_id, sent.seq, sent.text
    );

    // 客服这边也回看一次整段会话，确认回复真的落在服务端（不是只在本地）。
    let conv = client
        .conversation(session_key)
        .unwrap_or_else(|e| fail(format!("客服端回看会话失败：{e}")));
    if !conv.replies.iter().any(|r| r.text == reply_text) {
        fail(format!(
            "客服端回看会话里没有刚发的回复（replies={:?}）",
            conv.replies.iter().map(|r| &r.text).collect::<Vec<_>>()
        ));
    }
    eprintln!(
        "[客服进程] 回看会话确认回复已入库：state={} replies={}",
        conv.state,
        conv.replies.len()
    );

    println!(
        "{}",
        serde_json::json!({
            "role": "support",
            "session_key": session_key,
            "session_id": sent.session_id,
            "state": conv.state,
            "reply_seq": sent.seq,
            "reply_text": sent.text,
            "pending_seen": true,
        })
    );
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match (args.first().map(|s| s.as_str()), args.len()) {
        (Some("visitor"), 4) => visitor(&args[1], &args[2], &args[3]),
        (Some("support"), 4) => support(&args[1], &args[2], &args[3]),
        _ => {
            eprintln!("用法: chain_probe visitor <base_url> <session_key> <message>");
            eprintln!("      chain_probe support <base_url> <session_key> <reply_text>");
            std::process::exit(2);
        }
    }
}
