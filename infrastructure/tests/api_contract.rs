//! 真实跑一遍 HTTP 契约集成测试：起真服务、发真请求、看真响应。
//!
//! 覆盖要求第 14 条：
//! * 统一外壳 `{code,message,data,request_id}` 与 `X-Request-Id` 响应头；
//! * 集中定义的错误码（401 → 40101，404 → 40401）；
//! * `/v1` 新前缀与 `/api` 旧别名同时可用（旧客户端不回归）；
//! * `/healthz` 只对本机回环开放（不鉴权，但远端一律 404）；
//! * 转人工闭环（下单 → 列表 → 接受）与埋点批次接收。
#![cfg(feature = "http-server")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::api_contract::code;
use sanguai_infrastructure::http_server::{bind_error_text, router};
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::sled_store::SledPlatformStore;

const TOKEN: &str = sanguai_infrastructure::DEFAULT_TOKEN;

/// 两个用例都要改进程级环境变量 `SANXIAOYAO_RECEIVED_EVENT_DIR`；测试默认并行，
/// 不串行的话可能读到对方指过去的目录（CI 上会偶发红）。这把锁只影响本文件。
static RECV_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_recv_env() -> std::sync::MutexGuard<'static, ()> {
    // 前一个持锁用例 panic 了也照常取锁（不影响本用例断言）。
    RECV_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// 测试服务：后台线程跑自己的 tokio 运行时，进程退出时自然结束
/// （不 join，避免测试卡在永不返回的 `axum::serve` 上）。
struct TestServer {
    addr: String,
}

fn tmp_db(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_api_{tag}_{}_{}",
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
    let store = SledPlatformStore::open(tmp_db(tag));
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
    // 先占一个空闲端口再放掉：能在 CI 上稳定拿到可用端口。
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let addr = format!("127.0.0.1:{port}");
    let listen = addr.clone();
    // 在独立线程里跑一个自己的运行时，避免测试线程被 block_on 卡住。
    std::thread::spawn(move || {
        let room = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let _ = room.block_on(async move {
            let listener = tokio::net::TcpListener::bind(&listen).await?;
            // /healthz 只对公司本机回环开放，需要 ConnectInfo（测试探活来自 127.0.0.1）。
            axum::serve(
                listener,
                router(services).into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
    });
    let srv = TestServer { addr };
    // 等服务起来（最多 10 秒）。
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

fn get(addr: &str, path: &str) -> (u16, serde_json::Value, Option<String>) {
    let resp = ureq::get(&format!("http://{addr}{path}"))
        .set("X-App-Token", TOKEN)
        .call();
    read(resp)
}

fn post(addr: &str, path: &str, body: serde_json::Value) -> (u16, serde_json::Value, Option<String>) {
    let resp = ureq::post(&format!("http://{addr}{path}"))
        .set("X-App-Token", TOKEN)
        .send_json(body);
    read(resp)
}

fn read(resp: Result<ureq::Response, ureq::Error>) -> (u16, serde_json::Value, Option<String>) {
    let (status, text, rid) = match resp {
        Ok(r) => {
            let rid = r.header("x-request-id").map(|s| s.to_string());
            (r.status(), r.into_string().unwrap(), rid)
        }
        Err(ureq::Error::Status(code, r)) => {
            let rid = r.header("x-request-id").map(|s| s.to_string());
            (code, r.into_string().unwrap_or_default(), rid)
        }
        Err(e) => panic!("传输错误：{e}"),
    };
    let v: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| panic!("响应不是 JSON（HTTP {status}）：{text}"));
    (status, v, rid)
}

#[test]
fn healthz_is_loopback_only_and_enveloped() {
    let srv = start_server("health");
    // 本机回环：200 + 统一外壳。
    let (status, v, rid) = read(ureq::get(&format!("http://{}/healthz", srv.addr)).call());
    assert_eq!(status, 200);
    assert_eq!(v["code"], 0, "健康检查也必须走统一外壳：{v}");
    assert_eq!(v["message"], "ok");
    assert!(v["data"]["ok"].as_bool().unwrap_or(false), "{v}");
    assert!(rid.as_deref().map(|s| s.starts_with("req-")).unwrap_or(false), "缺 X-Request-Id：{rid:?}");
    assert_eq!(v["request_id"].as_str(), rid.as_deref(), "body 与响应头的 request_id 必须一致");
    // 不再公开版本、店铺数等部署细节（游客端在界面/接口都看不到技术信息）。
    assert!(v["data"].get("version").is_none(), "健康检查不应公开版本号：{v}");
    assert_eq!(v["data"].as_object().map(|o| o.len()), Some(1), "{v}");
}

#[test]
fn v1_and_legacy_api_prefixes_both_work() {
    let srv = start_server("prefix");
    let (s1, v1, id1) = get(&srv.addr, "/v1/ping");
    assert_eq!(s1, 200);
    assert_eq!(v1["code"], 0);
    assert_eq!(v1["data"]["ok"], true);

    let (s2, v2, _) = get(&srv.addr, "/api/ping");
    assert_eq!(s2, 200, "旧 /api 前缀必须还能用（不能回归旧客户端）");
    assert_eq!(v2["code"], 0);
    assert_eq!(v2["data"]["ok"], true);

    let (_, _, id2) = get(&srv.addr, "/v1/ping");
    assert_ne!(id1, id2, "每个请求都应生成新的 request_id");
}

#[test]
fn auth_failure_uses_central_code() {
    let srv = start_server("auth");
    let resp = ureq::get(&format!("http://{}/v1/ping", srv.addr))
        .set("X-App-Token", "wrong")
        .call();
    let (status, v, rid) = read(resp);
    assert_eq!(status, 401);
    assert_eq!(v["code"], code::UNAUTHORIZED, "401 必须映射到统一错误码：{v}");
    assert!(v["message"].as_str().unwrap_or("").contains("X-App-Token"), "{v}");
    assert!(rid.is_some(), "失败响应也要带 request_id");
    assert!(!v["request_id"].as_str().unwrap_or("").is_empty(), "{v}");
    assert!(v["data"].is_null(), "失败时 data 必须是 null：{v}");
}

#[test]
fn not_found_uses_central_code() {
    let srv = start_server("notfound");
    let (status, v, _) = get(&srv.addr, "/v1/shops/no-such-shop");
    assert_eq!(status, 404);
    assert_eq!(v["code"], code::NOT_FOUND, "{v}");
    assert!(v["message"].as_str().unwrap_or("").contains("不存在"), "{v}");
}

/// 游客端「退出要管理员密码」：走 `/v1/ping?exit_check=1&pwd=…` 旁路校验。
///
/// * 不带 `exit_check`：回包只有 `ok/service`，老客户端 / 普通探活不受影响；
/// * 带 `exit_check`：多回 `exit_ok/exit_set/exit_require` 三个字段；
/// * 对错口令只回 `exit_ok=false`，**不**把明文口令或密码哈希写回响应。
#[test]
fn ping_exit_check_uses_admin_password_without_leaking_it() {
    // 演示后台的管理员密码默认是 admin123（`SANGUAI_ADMIN_PASSWORD` 未设时）。
    let expected = sanguai_infrastructure::platform_admin::demo_password();
    let srv = start_server("exit-gate");

    // 1) 普通探活：不带退出字段。
    let (s, v, _) = get(&srv.addr, "/v1/ping");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["ok"], true, "{v}");
    assert!(
        v["data"].get("exit_ok").is_none(),
        "没带 exit_check 不该多回退出字段：{v}"
    );

    // 2) 正确口令 → 放行。
    let ok_path = format!(
        "/v1/ping?exit_check=1&pwd={}",
        sanguai_infrastructure::exit_gate::encode_query(&expected)
    );
    let (s, ok, _) = get(&srv.addr, &ok_path);
    assert_eq!(s, 200, "{ok}");
    assert_eq!(ok["data"]["exit_ok"], true, "管理员密码应能通过：{ok}");
    assert_eq!(ok["data"]["exit_set"], true, "后台应标记「已设密码」：{ok}");
    // 回包里不能出现明文口令 / 哈希。
    let raw = ok.to_string();
    assert!(!raw.contains(&expected), "回包泄露了明文密码：{raw}");
    assert!(!raw.contains("pbkdf2"), "回包泄露了密码哈希：{raw}");

    // 3) 错口令 → 不放行，但仍是正常 200（普通探活语义不变）。
    let (s, bad, _) = get(&srv.addr, "/v1/ping?exit_check=1&pwd=definitely-wrong");
    assert_eq!(s, 200, "{bad}");
    assert_eq!(bad["data"]["exit_ok"], false, "错口令不该放行：{bad}");
    assert_eq!(bad["data"]["exit_set"], true, "{bad}");
    assert_eq!(bad["data"]["exit_require"], false, "{bad}");

    // 4) 漏了口令（只带 exit_check）→ 按空口令处理，不放行。
    let (s, empty, _) = get(&srv.addr, "/v1/ping?exit_check=1");
    assert_eq!(s, 200, "{empty}");
    assert_eq!(empty["data"]["exit_ok"], false, "{empty}");
}

#[test]
fn handoff_roundtrip_and_events_ingest() {
    let srv = start_server("handoff");
    let (s, t, _) = post(
        &srv.addr,
        "/v1/handoffs",
        serde_json::json!({
            "session_id": "sess-1",
            "shop_id": "shop-1",
            "channel": "visitor",
            "reason": "user_request"
        }),
    );
    assert_eq!(s, 200, "{t}");
    assert_eq!(t["code"], 0);
    let ticket_id = t["data"]["ticket_id"].as_str().unwrap().to_string();
    assert_eq!(t["data"]["status"], "pending");

    let (_, list, _) = get(&srv.addr, "/v1/handoffs?shop_id=shop-1");
    assert_eq!(list["data"].as_array().unwrap().len(), 1, "{list}");

    let (_, acc, _) = post(
        &srv.addr,
        "/v1/handoffs/accept",
        serde_json::json!({ "ticket_id": ticket_id }),
    );
    assert_eq!(acc["data"]["status"], "accepted", "{acc}");

    // 缺参数 → 400 + 集中错误码
    let (s2, bad, _) = post(&srv.addr, "/v1/handoffs", serde_json::json!({}));
    assert_eq!(s2, 400);
    assert_eq!(bad["code"], code::BAD_REQUEST, "{bad}");

    // 埋点批次：服务端必须真的把事件落盘，且 `data.request_id` 与响应头同一个值。
    // 落盘目录用环境变量指到临时目录（不污染 dist / 真实日志目录）。
    let evt_dir = tmp_db("events_recv");
    let _guard = lock_recv_env();
    std::env::set_var("SANXIAOYAO_RECEIVED_EVENT_DIR", &evt_dir);
    let (s3, ev, ev_rid) = post(
        &srv.addr,
        "/v1/events",
        serde_json::json!({ "events": [ {"event":"app_start"}, {"event":"chat_send"} ] }),
    );
    assert_eq!(s3, 200);
    assert_eq!(ev["code"], 0);
    assert_eq!(ev["data"]["accepted"], 2, "{ev}");
    let rid = ev_rid.expect("上报响应必须带 X-Request-Id");
    assert_eq!(
        ev["data"]["request_id"].as_str(),
        Some(rid.as_str()),
        "信封 request_id、响应头、落盘 request_id 必须是同一个：{ev}"
    );
    let stored = std::fs::read_to_string(evt_dir.join("received-events.jsonl"))
        .expect("服务端必须真的把上报事件落盘（received-events.jsonl）");
    let lines: Vec<serde_json::Value> = stored
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("每行必须是一条 JSON"))
        .collect();
    assert_eq!(lines.len(), 2, "收到 2 条就该落 2 行：{stored}");
    for (i, l) in lines.iter().enumerate() {
        assert_eq!(l["request_id"].as_str(), Some(rid.as_str()), "第 {i} 行 request_id 对不上：{l}");
        assert!(l["received_ms"].as_i64().unwrap_or(0) > 1_600_000_000_000, "{l}");
    }
    assert_eq!(lines[0]["event"]["event"], "app_start", "{}", lines[0]);
    assert_eq!(lines[1]["event"]["event"], "chat_send", "{}", lines[1]);
    std::env::remove_var("SANXIAOYAO_RECEIVED_EVENT_DIR");
}

#[test]
fn busy_port_error_is_readable_not_panicking() {
    // 占住一个端口，再让服务往同一端口绑定：错误必须是中文可读提示。
    let hold = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = hold.local_addr().unwrap().port();
    let addr = format!("127.0.0.1:{port}");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let res = rt.block_on(async {
        match tokio::net::TcpListener::bind(&addr).await {
            Ok(_) => Ok(()),
            Err(e) => Err(bind_error_text(&addr, &e)),
        }
    });
    let msg = res.unwrap_err();
    assert!(msg.contains("端口已被占用"), "{msg}");
    assert!(msg.contains("SANGUAI_PORT"), "错误里要告诉用户怎么换端口：{msg}");
}

/// 上报链路正向路径（商业化）：客户端把「打开开关 → 事件进缓冲 → 真发 HTTP」
/// 走完整一遍，服务端真实收到并落盘，同一 request_id 两端能对上。
///
/// 之前只证了默认关闭（`disabled_config_sends_nothing`）；这里补的是开着的时候。
#[test]
fn upload_enabled_client_reaches_server_and_server_persists() {
    use sanguai_infrastructure::telemetry::event::{
        ChatSendProps, EventProps, TelemetryEvent,
    };
    use sanguai_infrastructure::telemetry::uploader::{send_batch, UploadConfig};

    let srv = start_server("upload_ok");
    let evt_dir = tmp_db("upload_recv");
    let _guard = lock_recv_env();
    std::env::set_var("SANXIAOYAO_RECEIVED_EVENT_DIR", &evt_dir);

    // 构造两条真实事件（与游客端会发的那两种同形）。
    let e1 = TelemetryEvent::build(
        &EventProps::AppStart(sanguai_infrastructure::telemetry::event::AppStartProps {
            site: "visitor".to_string(),
        }),
        1_700_000_000_001,
        "run-upload-1",
        "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
        "1.0.0",
    );
    let e2 = TelemetryEvent::build(
        &EventProps::ChatSend(ChatSendProps {
            role: "visitor".to_string(),
            channel: "visitor".to_string(),
            length: 12,
            offline: false,
        }),
        1_700_000_000_002,
        "run-upload-1",
        "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
        "1.0.0",
    );

    // 客户端真实序列化 + 脱敏 + POST（走 ureq，真网络）。
    let cfg = UploadConfig::from_parts(
        true,
        &format!("http://{}", srv.addr),
        sanguai_infrastructure::DEFAULT_TOKEN,
    );
    let lines: Vec<String> = [&e1, &e2]
        .iter()
        .map(|e| serde_json::to_string(e).unwrap())
        .collect();
    let parsed: Vec<TelemetryEvent> = lines
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    send_batch(&cfg, &parsed).expect("上报必须成功（服务端 code==0）");

    // 服务端真实落盘：2 行，字段没走样，request_id 形状正确。
    let stored = std::fs::read_to_string(evt_dir.join("received-events.jsonl"))
        .expect("服务端必须收到并落盘");
    let rows: Vec<serde_json::Value> = stored
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 2, "客户端发了 2 条，服务端就该落 2 行：{stored}");
    assert_eq!(rows[0]["event"]["event"], "app_start", "{}", rows[0]);
    assert_eq!(rows[1]["event"]["event"], "chat_send", "{}", rows[1]);
    assert_eq!(rows[1]["event"]["session_id"], "run-upload-1", "{}", rows[1]);
    let rid = rows[0]["request_id"].as_str().unwrap_or("");
    assert!(rid.starts_with("req-"), "落盘行必须带 request_id：{rid:?}");
    assert_eq!(
        rows[1]["request_id"].as_str(),
        Some(rid),
        "同一批次的落盘行必须是同一个 request_id"
    );

    // 「同一个 request_id 能从服务端日志查到」由 CI 用真二进制的日志文件做
    // （本用例进程不初始化 applog，硬读日志是假证据）。
    std::env::remove_var("SANXIAOYAO_RECEIVED_EVENT_DIR");
}
