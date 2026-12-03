//! 商业化漏斗**串联**的端到端回归（用户第 1 条要求）。
//!
//! 目标：把客户端会话 id 贯到服务端补记的漏斗事件里，使
//! `handoff_to_human_requested → handoff_accepted → support_reply_sent → session_end`
//! 能按**同一个 session_id** 还原先后顺序；这里用真服务、真请求、真落盘来断言。
//!
//! 做法：
//! 1. 起真 HTTP 服务（`router_with_stores`），`SANXIAOYAO_RECEIVED_EVENT_DIR` 指到临时目录；
//! 2. 游客端转人工（`/v1/support/request`，带 `client_ts`）→ 客服登录 / 接单 / 回复；
//! 3. 另走一遍商家工单（`/v1/handoffs` → `/v1/handoffs/accept`）覆盖 `handoff_accepted`；
//! 4. 客户端本地事件（`chat_send` / `session_end`）随 `/v1/events` 真实上报；
//! 5. 只读服务端落盘的 `received-events.jsonl`，按 `event.session_id` 分组、
//!    `event.ts` 升序还原时间线，逐条断言顺序与字段。
//!
//! 时钟：转人工的「真实时刻」来自客户端的 `client_ts`（不是服务端处理时刻），
//! 所以这里的 ts 全部能确定地排出顺序；接单 / 回复用服务端当前时刻（一定晚于
//! 前面给过去的 client_ts）。另外塞一条**别的会话**的干扰事件，证明是按
//! session_id 分组还原的，不会串到一起。
#![cfg(feature = "http-server")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::{router_with_stores, RECEIVED_EVENT_DIR_ENV};
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{hash_password, Accounts, BillingStore, SupportStore};
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::DEFAULT_TOKEN;

const SESSION: &str = "sess-funnel-1";
const SHOP: &str = "shop-funnel-1";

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
        "sanguai_funnel_{tag}_{}_{}",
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
        "kefu-a".to_string(),
        "客服甲".to_string(),
        hash_password("pass-a"),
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

fn get_support(addr: &str, path: &str, token: &str) -> (u16, serde_json::Value) {
    do_read(
        ureq::get(&format!("http://{addr}{path}"))
            .set("X-App-Token", DEFAULT_TOKEN)
            .set("X-Support-Token", token)
            .call(),
    )
}

/// 读服务端本机埋点落盘（`telemetry` sink 的 `events-*.jsonl`，可能是多个分卷 /
/// 多天的文件），返回与 [`read_received`] 同形状的列表。
fn read_local_events(dir: &std::path::Path) -> Vec<(String, i64, String, serde_json::Value)> {
    let mut out = Vec::new();
    let Ok(it) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut files: Vec<std::path::PathBuf> = it
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension().and_then(|x| x.to_str()) == Some("jsonl")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("events-"))
                    .unwrap_or(false)
        })
        .collect();
    files.sort();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            if let Ok(ev) = serde_json::from_str::<serde_json::Value>(l) {
                out.push((
                    ev["event"].as_str().unwrap_or_default().to_string(),
                    ev["ts"].as_i64().unwrap_or(0),
                    ev["session_id"].as_str().unwrap_or_default().to_string(),
                    ev["props"].clone(),
                ));
            }
        }
    }
    out
}

/// 读服务端落盘的事件行，返回 `(event_name, ts, session_id, props)` 列表。
fn read_received(dir: &std::path::Path) -> Vec<(String, i64, String, serde_json::Value)> {
    let path = dir.join("received-events.jsonl");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("读不到服务端落盘文件 {}：{e}", path.display()));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let row: serde_json::Value =
                serde_json::from_str(l).unwrap_or_else(|e| panic!("落盘行不是 JSON：{e}\n{l}"));
            let ev = &row["event"];
            (
                ev["event"].as_str().unwrap_or_default().to_string(),
                ev["ts"].as_i64().unwrap_or(0),
                ev["session_id"].as_str().unwrap_or_default().to_string(),
                ev["props"].clone(),
            )
        })
        .collect()
}

#[test]
fn funnel_steps_share_one_session_id_and_restore_in_order() {
    let recv_dir = tmp_dir("recv");
    let evt_dir = tmp_dir("telemetry_events");
    // 服务端落盘目录由进程级环境变量决定；本文件只有一个用例，不会互相干扰。
    std::env::set_var(RECEIVED_EVENT_DIR_ENV, &recv_dir);
    // 服务端补记漏斗事件走 `telemetry::track_in_session`，而它依赖进程级
    // `telemetry::init`；没初始化就静默丢弃。所以这里在起服务之前先定向到临时目录
    // 再初始化（本文件只放一个用例，避免 OnceLock / 环境变量互相干扰）。
    std::env::set_var(telemetry::sink::DIR_ENV, &evt_dir);
    std::env::set_var("SANXIAOYAO_CONFIG_DIR", tmp_dir("telemetry_identity"));
    telemetry::init("server-test", "1.0.0-test");

    let srv = start_server("order");
    let base = now_ms();
    // 客户端侧时刻（都落在服务端处理之前，保证与服务端补记事件可确定性排序）。
    let ts_chat = base - 10_000;
    let ts_request_support = base - 9_000;
    let ts_request_handoff = base - 8_000;
    let ts_end = base + 60_000;

    // 0) 游客端本地：一条 chat_send（随 /v1/events 真实上报）。
    let (s, v) = post(
        &srv.addr,
        "/v1/events",
        serde_json::json!({
            "events": [{
                "event": "chat_send",
                "ts": ts_chat,
                "session_id": SESSION,
                "user_pseudo_id": "pseudo-anon-1234",
                "app_version": "1.0.0",
                "platform": "windows",
                "props": {"role": "visitor", "channel": "visitor", "length": 12, "offline": false}
            }, {
                // 干扰项：另一个会话，必须被分组排除。
                "event": "chat_send",
                "ts": ts_chat + 1,
                "session_id": "sess-other",
                "user_pseudo_id": "pseudo-anon-9999",
                "app_version": "1.0.0",
                "platform": "windows",
                "props": {"role": "visitor", "channel": "visitor", "length": 3, "offline": false}
            }]
        }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["accepted"], 2, "{v}");

    // 1) 游客转人工：带 client_ts（客户端点按钮的真实时刻）。
    let (s, v) = post(
        &srv.addr,
        "/v1/support/request",
        serde_json::json!({
            "session_key": SESSION,
            "shop_id": SHOP,
            "channel": "visitor",
            "visitor_pseudo": "pseudo-anon-1234",
            "message": "我要找人工",
            "client_ts": ts_request_support
        }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "waiting_human", "{v}");
    assert_eq!(v["data"]["session_id"], SESSION, "{v}");

    // 2) 商家工单链路：发起 + 接受（覆盖 handoff_accepted 的 session_id 下贯）。
    let (s, v) = post(
        &srv.addr,
        "/v1/handoffs",
        serde_json::json!({
            "session_id": SESSION,
            "shop_id": SHOP,
            "channel": "visitor",
            "reason": "user_request",
            "client_ts": ts_request_handoff
        }),
    );
    assert_eq!(s, 200, "{v}");
    let ticket_id = v["data"]["ticket_id"].as_str().unwrap().to_string();
    assert_eq!(v["data"]["session_id"], SESSION, "{v}");
    let (s, v) = post(
        &srv.addr,
        "/v1/handoffs/accept",
        serde_json::json!({ "ticket_id": ticket_id }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["status"], "accepted", "{v}");

    // 3) 客服登录 → 接单 → 回复。
    let (s, v) = post(
        &srv.addr,
        "/v1/support/login",
        serde_json::json!({ "username": "kefu-a", "password": "pass-a" }),
    );
    assert_eq!(s, 200, "{v}");
    let tok = v["data"]["token"].as_str().unwrap().to_string();
    let (s, v) = post_support(
        &srv.addr,
        "/v1/support/claim",
        &tok,
        serde_json::json!({ "session_id": SESSION }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "human", "{v}");
    let (s, v) = post_support(
        &srv.addr,
        &format!("/v1/support/{SESSION}/reply"),
        &tok,
        serde_json::json!({ "text": "您好，我是人工客服" }),
    );
    assert_eq!(s, 200, "{v}");

    // 4) 游客端本地：会话结束事件。
    let (s, v) = post(
        &srv.addr,
        "/v1/events",
        serde_json::json!({
            "events": [{
                "event": "session_end",
                "ts": ts_end,
                "session_id": SESSION,
                "user_pseudo_id": "pseudo-anon-1234",
                "app_version": "1.0.0",
                "platform": "windows",
                "props": {"reason": "user_clear", "rounds": 1, "duration_ms": 9000, "session_id": SESSION}
            }]
        }),
    );
    assert_eq!(s, 200, "{v}");

    // ---- 断言：读「客户端上报落盘」+「服务端本机埋点落盘」两份真实文件，合并还原 ----
    // 客户端事件（chat_send / session_end）经 /v1/events 落到 received-events.jsonl；
    // 服务端补记的漏斗事件走 telemetry 有界队列，落到服务端本机 events-*.jsonl。
    // 两者都按事件顶层 session_id 关联——这正是分析侧的真实取数方式。
    // 服务端补记是异步写盘，请求返回 ≠ 已经写完，所以先显式 flush（最多 5 秒）。
    let flushed = telemetry::global()
        .map(|t| t.flush(Duration::from_secs(5)))
        .unwrap_or(false);
    assert!(flushed, "服务端埋点队列 5 秒内没刷完盘");
    if let Some(t) = telemetry::global() {
        let c = t.counters();
        eprintln!(
            "埋点落盘计数：written={} write_fails={} dropped={}",
            c.written, c.write_fails, c.dropped
        );
        assert_eq!(c.write_fails, 0, "服务端埋点写盘失败：{c:?}");
    }
    let mut rows = read_received(&recv_dir);
    let local_rows = read_local_events(&evt_dir);
    eprintln!("客户端上报落盘 {} 行；服务端本机埋点 {} 行", rows.len(), local_rows.len());
    rows.extend(local_rows);
    assert!(
        rows.len() >= 5,
        "两份事件文件合计行数太少：{rows:#?}"
    );

    // 全部转人工/接单/回复事件都必须带同一个客户端 session_id（顶层）。
    let funnel: Vec<_> = rows
        .iter()
        .filter(|r| r.2 == SESSION)
        .cloned()
        .collect();
    assert!(
        !funnel.is_empty(),
        "按 session_id={SESSION} 一条都没对上，串联失败：{rows:#?}"
    );
    // 干扰会话不许混进来。
    assert!(
        !funnel.iter().any(|r| r.2 == "sess-other"),
        "分组把别的会话混进来了：{funnel:#?}"
    );

    // 按 ts 升序还原顺序（同一时刻用原始落盘先后兜底）。
    let mut ordered = funnel.clone();
    ordered.sort_by_key(|r| r.1);
    // 只看漏斗要点；support_login 之类属于客服自己的会话，不在这条游客会话的时间线上。
    ordered.retain(|r| {
        matches!(
            r.0.as_str(),
            "chat_send"
                | "handoff_to_human_requested"
                | "handoff_accepted"
                | "support_reply_sent"
                | "session_end"
        )
    });
    let names: Vec<&str> = ordered.iter().map(|r| r.0.as_str()).collect();
    // 两次转人工（游客 /v1/support/request + 商家 /v1/handoffs）、两次接单
    // （商家接受工单 + 客服抢单）都会补记；顺序上必须仍然「请求 → 接单 → 回复 → 结束」。
    assert_eq!(
        names,
        vec![
            "chat_send",
            "handoff_to_human_requested",
            "handoff_to_human_requested",
            "handoff_accepted",
            "handoff_accepted",
            "support_reply_sent",
            "session_end",
        ],
        "同一 session_id 下的事件顺序不对：{ordered:#?}"
    );

    // 每一段的 props 也冗余带 session_id，且转人工的时刻就是客户端给的那个。
    let first_req = &ordered[1].3;
    assert_eq!(first_req["session_id"], SESSION, "{first_req}");
    assert_eq!(first_req["ts"].as_i64(), Some(ts_request_support), "{first_req}");
    assert_eq!(first_req["shop_id"], SHOP, "{first_req}");
    let second_req = &ordered[2].3;
    assert_eq!(second_req["ts"].as_i64(), Some(ts_request_handoff), "{second_req}");
    // 商家接受的那张工单，就是 /v1/handoffs 返回的 ticket_id。
    let accepted = ordered
        .iter()
        .find(|r| r.0 == "handoff_accepted" && r.3["ticket_id"] == ticket_id.as_str())
        .unwrap_or_else(|| panic!("没找到 ticket_id={ticket_id} 的 handoff_accepted：{ordered:#?}"));
    assert_eq!(accepted.3["session_id"], SESSION, "{accepted:#?}");
    // 接单不能早于第二次转人工请求。
    assert!(
        accepted.1 >= ordered[2].1,
        "接单时刻早于转人工请求：{accepted:#?}"
    );
    let replied = &ordered[5].3;
    assert_eq!(replied["session_id"], SESSION, "{replied}");
    assert!(replied["length"].as_u64().unwrap_or(0) > 0, "{replied}");
    // 回复必须晚于所有接单。
    assert!(
        ordered[5].1 >= accepted.1,
        "回复早于接单：{ordered:#?}"
    );

    // 首次响应时长（接受工单 → 首次回复）必须非负，可被 metrics 直接算出来。
    let first_response_ms = ordered[5].1 - accepted.1;
    assert!(
        first_response_ms >= 0,
        "首次响应时长为负：accepted={} replied={}",
        accepted.1,
        ordered[5].1
    );

    // 会话结束事件的 props 也带同一个 session_id。
    assert_eq!(ordered[6].3["session_id"], SESSION, "{:#?}", ordered[6]);

    std::env::remove_var(RECEIVED_EVENT_DIR_ENV);
}
