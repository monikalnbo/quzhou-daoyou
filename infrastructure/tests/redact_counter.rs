//! 脱敏**反证**测试（用户第 3 条要求）：构造含手机号 / 身份证 / 经纬度 / 密钥
//! 的事件，走真实上报函数，断言：
//!
//! 1. **上报 payload**（`uploader::send_batch` 真正 POST 出去的请求体）里搜不到原文；
//! 2. 把这份 payload 真的投给**真服务**，服务端落盘的 `received-events.jsonl` 里
//!    也搜不到原文（服务端按设计不再二次脱敏，所以这一步证明的是「客户端上传前
//!    已经把原文抹掉了」，而不是「服务端兜住了」）。
//!
//! 口径说明（必须诚实）：本地 sink 的 `events-*.jsonl` 写的是**客户端原始事件**，
//! 不做脱敏；脱敏发生在 [`sanguai_infrastructure::telemetry::uploader::send_batch`]
//! 发请求之前。本测试覆盖的是「离开本机的那份数据」，不含本地文件。
#![cfg(feature = "http-server")]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::{router_with_stores, RECEIVED_EVENT_DIR_ENV};
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{BillingStore, SupportStore};
use sanguai_infrastructure::telemetry::event::TelemetryEvent;
use sanguai_infrastructure::telemetry::uploader::{send_batch, UploadConfig};
use sanguai_infrastructure::DEFAULT_TOKEN;

// 每条都是必须被抹掉的原文。
const RAW_PHONE: &str = "13812345678";
const RAW_ID: &str = "330802199001011234";
const RAW_GEO_LAT: &str = "28.941234";
const RAW_GEO_LNG: &str = "118.872145";
const RAW_SK: &str = "sk-live-abcdef123456";
const RAW_HEX: &str = "0123456789abcdef0123456789abcdef";

const RAWS: [&str; 6] = [RAW_PHONE, RAW_ID, RAW_GEO_LAT, RAW_GEO_LNG, RAW_SK, RAW_HEX];

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_redact_{tag}_{}_{}",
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

/// 含明文隐私字段的事件（模拟「有人把自由文本 / 定位塞进 props」）。
fn dirty_events() -> Vec<TelemetryEvent> {
    let ts = now_ms();
    let mk = |props: serde_json::Value| TelemetryEvent {
        event: "chat_send".to_string(),
        ts,
        session_id: "sess-redact-1".to_string(),
        user_pseudo_id: "pseudo-redact-0001".to_string(),
        app_version: "1.0.0".to_string(),
        platform: "windows".to_string(),
        props,
    };
    vec![
        mk(serde_json::json!({
            "phone": format!("联系我 {RAW_PHONE}"),
            "id_card": format!("身份证 {RAW_ID}"),
        })),
        mk(serde_json::json!({
            "note": format!("位置 {RAW_GEO_LAT},{RAW_GEO_LNG}"),
            "token": format!("key {RAW_SK}"),
            "hex": format!("sig {RAW_HEX}"),
            // 嵌套结构也必须扫到
            "nested": {"list": [format!("{RAW_PHONE}"), 3, true]},
        })),
    ]
}

/// 起一个只负责「收上报、记住请求体、回 code=0」的假后台。
/// 返回 (地址, 捕获到的请求体列表)。
fn start_capture_sink() -> (String, Arc<Mutex<Vec<String>>>) {
    let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let store = captured.clone();
    let app = axum::Router::new().route(
        "/v1/events",
        axum::routing::post(move |body: String| {
            let store = store.clone();
            async move {
                if let Ok(mut g) = store.lock() {
                    g.push(body);
                }
                axum::Json(serde_json::json!({
                    "code": 0, "message": "ok", "data": null, "request_id": "req-capture"
                }))
            }
        }),
    );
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
            axum::serve(listener, app).await
        });
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if std::net::TcpStream::connect(&addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    (addr, captured)
}

/// 起真服务（用于「服务端落盘」那一层）。
fn start_real_server(tag: &str) -> String {
    let services = make_services(tag);
    let app = router_with_stores(
        services,
        Arc::new(SupportStore::demo()),
        Arc::new(BillingStore::demo()),
    );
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
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if ureq::get(&format!("http://{addr}/healthz"))
            .timeout(Duration::from_millis(500))
            .call()
            .is_ok()
        {
            return addr;
        }
        if Instant::now() > deadline {
            panic!("服务在 10 秒内没起来：{addr}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 服务端落盘目录是**进程级**环境变量。本文件只有这一个用例，但仍加锁，
/// 万一以后有人往本文件加用例也不会互相串目录。
static RECV_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn assert_no_raw(where_: &str, text: &str) {
    for raw in RAWS {
        assert!(
            !text.contains(raw),
            "{where_} 里出现了明文 {raw}！内容：\n{text}"
        );
    }
}

#[test]
fn upload_payload_and_server_file_contain_no_raw_pii() {
    // ---- 第一层：真实发送函数 → 捕获 payload ----
    let (sink_addr, captured) = start_capture_sink();
    let cfg = UploadConfig::from_parts(true, &sink_addr, DEFAULT_TOKEN);
    send_batch(&cfg, &dirty_events()).expect("上报应成功（假后台回 code=0）");

    let payload = {
        let g = captured.lock().unwrap();
        assert_eq!(g.len(), 1, "假后台应只收到 1 次上报，实际 {}", g.len());
        g[0].clone()
    };
    assert_no_raw("上报 payload", &payload);
    // 正向对照：占位符确实出现了（否则「搜不到原文」可能只是什么都没发）。
    for ph in ["[phone]", "[id_card]", "[geo]", "[secret]"] {
        assert!(payload.contains(ph), "payload 缺少占位符 {ph}：{payload}");
    }
    // 事件本身的结构字段（非隐私）不应被误伤。
    assert!(payload.contains("sess-redact-1"), "{payload}");
    assert!(payload.contains("\"event\":\"chat_send\""), "{payload}");

    // ---- 第二层：把真实 payload 投给真服务 → 落盘文件 ----
    let _env_guard = RECV_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let recv_dir = tmp_dir("recv");
    std::env::set_var(RECEIVED_EVENT_DIR_ENV, &recv_dir);
    let srv = start_real_server("redact");
    let resp = ureq::post(&format!("http://{srv}/v1/events"))
        .set("X-App-Token", DEFAULT_TOKEN)
        .set("Content-Type", "application/json")
        .send_string(&payload)
        .expect("真服务应接受这份 payload");
    assert_eq!(resp.status(), 200);
    let v: serde_json::Value = resp.into_json().expect("响应应为 JSON");
    assert_eq!(v["code"], 0, "{v}");
    assert_eq!(v["data"]["accepted"], 2, "{v}");

    let path = recv_dir.join("received-events.jsonl");
    let persisted = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("读不到服务端落盘 {}：{e}", path.display()));
    assert_eq!(
        persisted.lines().filter(|l| !l.trim().is_empty()).count(),
        2,
        "落盘行数不对：{persisted}"
    );
    assert_no_raw("服务端落盘文件", &persisted);
    for ph in ["[phone]", "[id_card]", "[geo]", "[secret]"] {
        assert!(persisted.contains(ph), "落盘文件缺少占位符 {ph}：{persisted}");
    }

    std::env::remove_var(RECEIVED_EVENT_DIR_ENV);
}
