//! 商业化指标**从真实事件算出来**（用户第 2 条要求）。
//!
//! 不是把期望数字写死成「算出来的结果」：这里先跑一段真实业务（四个会话：
//! 两个转人工并拿到人工回复、一个只聊天、一个只转人工没人回），把真实落盘的
//! 事件文件交给 [`sanguai_infrastructure::metrics::compute`]，把算出来的
//! 转人工率 / 首次响应时长打印到 CI 日志里，再和「本脚本自己制造的场景」对照。
//!
//! 待测值由**墙钟等待**制造（`thread::sleep` 650ms / 900ms），所以首次响应
//! 时长的期望区间是「≥ 制造时的等待、< 一个宽松上限」；转人工率则是确定的
//! 2/4 = 50.0%。任何一项对不上都直接失败。
#![cfg(feature = "http-server")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::{router_with_stores, RECEIVED_EVENT_DIR_ENV};
use sanguai_infrastructure::metrics;
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{hash_password, Accounts, BillingStore, SupportStore};
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::DEFAULT_TOKEN;

const SHOP: &str = "shop-metrics";

// 四个会话：a/b 转人工并回复，c 只聊天，d 转人工但没人回。
const A: &str = "sess-metrics-a";
const B: &str = "sess-metrics-b";
const C: &str = "sess-metrics-c";
const D: &str = "sess-metrics-d";

// 人工制造的真实等待（毫秒），决定首次响应时长的期望区间。
const WAIT_A_MS: u64 = 650;
const WAIT_B_MS: u64 = 900;
// 宽松上限：CI 机器再慢也不该超过这个数，超过说明计算口径错了。
const WAIT_SLACK_MS: u64 = 15_000;

struct TestServer {
    addr: String,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_metrics_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make_services(tag: &str) -> Arc<SanGuaiServices> {
    let store = SledPlatformStore::open(tmp_dir(tag));
    let config: Arc<dyn ConfigRepository> = store.clone();
    let ai = OpenAiGateway::new(config.clone());
    Arc::new(SanGuaiServices::new(
        store.clone(),
        store.clone(),
        store.clone(),
        config,
        ai,
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
    ))
}

fn start_server(tag: &str) -> TestServer {
    let services = make_services(tag);
    let support = Arc::new(SupportStore::new(Accounts::from_hashes([(
        "kefu-m".to_string(),
        "客服指标".to_string(),
        hash_password("pass-m"),
    )])));
    let billing = Arc::new(BillingStore::demo());
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let addr = format!("127.0.0.1:{port}");
    let listen = addr.clone();
    std::thread::spawn(move || {
        let room = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let _ = room.block_on(async move {
            let listener = tokio::net::TcpListener::bind(&listen).await?;
            axum::serve(
                listener,
                router_with_stores(services, support, billing)
                    .into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
    });
    let srv = TestServer { addr };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if ureq::get(&format!("http://{}/healthz", srv.addr))
            .timeout(Duration::from_millis(500))
            .call()
            .is_ok()
        {
            return srv;
        }
        if Instant::now() > deadline {
            panic!("服务在 10 秒内没起来：{}", srv.addr);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn do_read(resp: Result<ureq::Response, ureq::Error>) -> (u16, serde_json::Value) {
    let (status, text) = match resp {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(c, r)) => (c, r.into_string().unwrap_or_default()),
        Err(e) => panic!("传输错误：{e}"),
    };
    let v: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| panic!("响应不是 JSON（HTTP {status}）：{text}"));
    (status, v)
}

fn post(addr: &str, path: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    do_read(
        ureq::post(&format!("http://{addr}{path}"))
            .set("X-App-Token", DEFAULT_TOKEN)
            .send_json(body),
    )
}

fn post_support(addr: &str, path: &str, token: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    do_read(
        ureq::post(&format!("http://{addr}{path}"))
            .set("X-App-Token", DEFAULT_TOKEN)
            .set("X-Support-Token", token)
            .send_json(body),
    )
}

/// 客户端上报一条本地事件（走 `/v1/events`，落到服务端 received-events.jsonl）。
fn report_event(addr: &str, name: &str, sid: &str, ts: i64, props: serde_json::Value) {
    let (s, v) = post(
        addr,
        "/v1/events",
        serde_json::json!({
            "events": [{
                "event": name,
                "ts": ts,
                "session_id": sid,
                "user_pseudo_id": "pseudo-metrics-0001",
                "app_version": "1.0.0",
                "platform": "windows",
                "props": props
            }]
        }),
    );
    assert_eq!(s, 200, "{v}");
}

/// 读目录下所有事件 JSONL（received-events.jsonl + events-*.jsonl），拼接成行。
fn collect_all_lines(dirs: &[&std::path::Path]) -> Vec<String> {
    let mut lines = Vec::new();
    for dir in dirs {
        let Ok(it) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<std::path::PathBuf> = it
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("jsonl"))
            .collect();
        files.sort();
        for f in files {
            if let Ok(text) = std::fs::read_to_string(&f) {
                for l in text.lines().filter(|l| !l.trim().is_empty()) {
                    // received-events.jsonl 的外层是 `{received_ms, request_id, event}`，
                    // 它的 event 字段才是客户端那份事件；本机 events-*.jsonl 则是平铺事件。
                    match serde_json::from_str::<serde_json::Value>(l) {
                        Ok(v) if v.get("event").map(|e| e.is_object()).unwrap_or(false) => {
                            if let Ok(s) = serde_json::to_string(&v["event"]) {
                                lines.push(s);
                            }
                        }
                        _ => lines.push(l.to_string()),
                    }
                }
            }
        }
    }
    lines
}

#[test]
fn metrics_are_computed_from_real_events() {
    let recv_dir = tmp_dir("recv");
    let evt_dir = tmp_dir("telemetry_events");
    std::env::set_var(RECEIVED_EVENT_DIR_ENV, &recv_dir);
    std::env::set_var(telemetry::sink::DIR_ENV, &evt_dir);
    std::env::set_var("SANXIAOYAO_CONFIG_DIR", tmp_dir("telemetry_identity"));
    telemetry::init("server-test", "1.0.0-test");

    let srv = start_server("metrics");
    let base = now_ms();

    // ---- 制造真实场景 ----
    // c：只聊过天，不转人工。
    report_event(
        &srv.addr,
        "chat_send",
        C,
        base - 20_000,
        serde_json::json!({"role": "visitor", "channel": "visitor", "length": 8, "offline": false}),
    );

    // d：聊过天、转人工，但没人回复（只走 /v1/handoffs，不进客服队列）。
    report_event(
        &srv.addr,
        "chat_send",
        D,
        base - 19_000,
        serde_json::json!({"role": "visitor", "channel": "visitor", "length": 5, "offline": false}),
    );
    let (s, v) = post(
        &srv.addr,
        "/v1/handoffs",
        serde_json::json!({
            "session_id": D,
            "shop_id": SHOP,
            "channel": "visitor",
            "reason": "user_request",
            "client_ts": now_ms()
        }),
    );
    assert_eq!(s, 200, "{v}");

    // 客服登录一次，后面接 a、b 两个会话。
    let (s, v) = post(
        &srv.addr,
        "/v1/support/login",
        serde_json::json!({ "username": "kefu-m", "password": "pass-m" }),
    );
    assert_eq!(s, 200, "{v}");
    let tok = v["data"]["token"].as_str().unwrap().to_string();

    // a / b：聊天 → 转人工 → 客服接单 → 真等 WAIT_*_MS → 回复。
    for (sid, wait_ms) in [(A, WAIT_A_MS), (B, WAIT_B_MS)] {
        report_event(
            &srv.addr,
            "chat_send",
            sid,
            now_ms(),
            serde_json::json!({"role": "visitor", "channel": "visitor", "length": 6, "offline": false}),
        );
        let (s, v) = post(
            &srv.addr,
            "/v1/support/request",
            serde_json::json!({
                "session_key": sid,
                "shop_id": SHOP,
                "channel": "visitor",
                "visitor_pseudo": "pseudo-metrics-0001",
                "message": "我要找人工",
                "client_ts": now_ms()
            }),
        );
        assert_eq!(s, 200, "{v}");
        let (s, v) = post_support(
            &srv.addr,
            "/v1/support/claim",
            &tok,
            serde_json::json!({ "session_id": sid }),
        );
        assert_eq!(s, 200, "{v}");
        std::thread::sleep(Duration::from_millis(wait_ms));
        let (s, v) = post_support(
            &srv.addr,
            &format!("/v1/support/{sid}/reply"),
            &tok,
            serde_json::json!({ "text": "您好，人工客服为您服务" }),
        );
        assert_eq!(s, 200, "{v}");
    }

    // 等服务端补记事件刷盘。
    let flushed = telemetry::global()
        .map(|t| t.flush(Duration::from_secs(5)))
        .unwrap_or(false);
    assert!(flushed, "服务端埋点队列 5 秒内没刷完盘");

    // ---- 从真实落盘事件算指标 ----
    let lines = collect_all_lines(&[&recv_dir, &evt_dir]);
    assert!(lines.len() >= 8, "事件行数太少：{lines:#?}");
    let m = metrics::compute(lines.iter().map(|s| s.as_str()));

    // 把真实算出来的数打印到 CI 日志（这就是「贴出来的数」）。
    eprintln!("==== 商业化漏斗指标（来自 {} 行真实事件） ====", lines.len());
    eprintln!(
        "聊天会话数 = {}；转人工会话数 = {}；转人工事件数 = {}",
        m.chat_sessions, m.handoff_sessions, m.handoff_requests
    );
    eprintln!(
        "转人工率 = {}/{} = {:.1}%",
        m.handoff_sessions,
        m.chat_sessions,
        m.handoff_rate_percent().unwrap_or(f64::NAN)
    );
    eprintln!("首次响应时长样本 = {:?} ms", m.first_response_ms);
    eprintln!(
        "首次响应时长：均值 {:?} ms，中位数 {:?} ms，最大 {:?} ms",
        m.mean_first_response_ms(),
        m.median_first_response_ms(),
        m.max_first_response_ms()
    );
    eprintln!("接单 → 回复耗时样本 = {:?} ms", m.accept_to_reply_ms);
    eprintln!("==============================================");

    // ---- 与「本脚本制造的场景」对照 ----
    assert_eq!(m.chat_sessions, 4, "四个会话都聊过天（a/b/c/d）");
    assert_eq!(m.handoff_sessions, 3, "a/b/d 转人工");
    assert_eq!(m.handoff_requests, 3, "每个会话只请求一次");
    assert_eq!(m.responded_sessions, 2, "a/b 拿到人工回复，d 没有");
    assert_eq!(m.handoff_rate_percent(), Some(75.0), "3/4 = 75.0%");
    assert_eq!(m.first_response_ms.len(), 2);

    // 首次响应时长的下界来自真实等待；上界只是防口径错误。
    for (sid, ms) in &m.first_response_ms {
        let expect_min = match sid.as_str() {
            A => WAIT_A_MS,
            B => WAIT_B_MS,
            other => panic!("出现没制造的会话：{other}"),
        };
        assert!(
            *ms >= expect_min,
            "{sid} 的首次响应时长 {ms}ms 小于实际等待 {expect_min}ms"
        );
        assert!(
            *ms < expect_min + WAIT_SLACK_MS,
            "{sid} 的首次响应时长 {ms}ms 明显超出实际等待 {expect_min}ms（口径可能有误）"
        );
    }
    // 「接单 → 回复」的耗时也必须覆盖真实等待（接单在 sleep 之前）。
    assert_eq!(m.accept_to_reply_ms.len(), 2);
    for (sid, ms) in &m.accept_to_reply_ms {
        let expect_min = match sid.as_str() {
            A => WAIT_A_MS,
            B => WAIT_B_MS,
            other => panic!("出现没制造的会话：{other}"),
        };
        assert!(*ms >= expect_min, "{sid} 接单→回复 {ms}ms 小于实际等待 {expect_min}ms");
    }
    // 两样本的均值 / 中位数都必须落在真实等待的最小值和（最大等待 + 余量）之间。
    for v in [m.mean_first_response_ms(), m.median_first_response_ms()] {
        let v = v.expect("必须有两个响应时长样本");
        assert!(
            v >= WAIT_A_MS && v < WAIT_B_MS + WAIT_SLACK_MS,
            "均值 / 中位数 {v}ms 不在真实等待区间内：{m:#?}"
        );
    }

    std::env::remove_var(RECEIVED_EVENT_DIR_ENV);
}
