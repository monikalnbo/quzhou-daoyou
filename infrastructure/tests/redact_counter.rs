//! 脱敏**反证**测试（用户第 1 条要求）：构造含手机号 / 身份证 / 精确经纬度 /
//! 密钥的事件，断言**两处真实落盘文件**里都搜不到原文：
//!
//! 1. 客户端本地落盘 `events-*.jsonl`（走真实 `telemetry::init` → `track` → sink）；
//! 2. 服务端落盘 `received-events.jsonl`（真实上报函数 `send_batch` 真正 POST
//!    到真服务，服务端再落盘）。
//!
//! 正向单测（`redact.rs` 里的 `redact_text` 用例）证明规则本身对；这里证明
//! **真实链路上**原文没有从任何一条出口漏出去。
//!
//! 为了让「搜不到」不是假绿，每个用例先打印**脱敏前**的事件，证明原文确实
//! 进了链路，再逐处打印文件全文与「每条原文命中数 = 0」。
#![cfg(feature = "http-server")]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::{router_with_stores, RECEIVED_EVENT_DIR_ENV};
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{BillingStore, SupportStore};
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::telemetry::event::{
    ApiErrorProps, AppErrorProps, AppStartProps, ChatSendProps, EventProps, TelemetryEvent,
};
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

/// 含明文隐私字段的 props（模拟「有人把自由文本 / 定位塞进来」）。
/// 全部走真实业务 props 类型，不是伪造 JSON。
fn dirty_props() -> Vec<EventProps> {
    vec![
        EventProps::ChatSend(ChatSendProps {
            role: format!("联系我 {RAW_PHONE}"),
            channel: "visitor".to_string(),
            length: 12,
            offline: false,
        }),
        EventProps::ApiError(ApiErrorProps {
            endpoint: format!("身份证 {RAW_ID}"),
            method: "GET".to_string(),
            status: 500,
            code: 50001,
        }),
        EventProps::AppError(AppErrorProps {
            module: format!("位置 {RAW_GEO_LAT},{RAW_GEO_LNG}"),
            kind: format!("key {RAW_SK}"),
        }),
        EventProps::AppError(AppErrorProps {
            module: "store".to_string(),
            kind: format!("sig {RAW_HEX}"),
        }),
    ]
}

/// 打印逐条原文在文本里的命中数（这就是「grep 实际输出」的机器版）。
fn print_hits(where_: &str, text: &str) -> usize {
    let mut total = 0;
    for raw in RAWS {
        let n = text.matches(raw).count();
        total += n;
        eprintln!("grep {raw} {where_} → {n} 命中");
    }
    total
}

fn assert_no_raw(where_: &str, text: &str) {
    let hits = print_hits(where_, text);
    assert_eq!(hits, 0, "{where_} 里出现了 {hits} 处明文！内容：\n{text}");
}

fn assert_placeholders(where_: &str, text: &str) {
    for ph in ["[phone]", "[id_card]", "[geo]", "[secret]"] {
        assert!(text.contains(ph), "{where_} 缺少占位符 {ph}：{text}");
    }
    eprintln!("{where_}：占位符 [phone]/[id_card]/[geo]/[secret] 齐全");
}

/// 起一个只负责「收上报、记住请求体、回 code=0」的假后台。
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
    loop {
        if std::net::TcpStream::connect(&addr).is_ok() {
            break;
        }
        if Instant::now() > deadline {
            panic!("假接收端 10 秒内没起来：{addr}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    (format!("http://{addr}"), captured)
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
            return format!("http://{addr}");
        }
        if Instant::now() > deadline {
            panic!("服务在 10 秒内没起来：{addr}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 两个用例都要改进程级环境变量（事件目录 / 服务端落盘目录），且
/// `telemetry::init` 是全局一次性的，所以整个文件串行跑。
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 第一处：客户端本地落盘 `events-*.jsonl`。
#[test]
fn local_event_file_contains_no_raw_pii() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let evt_dir = tmp_dir("local_events");
    let cfg_dir = tmp_dir("local_cfg");
    // 事件目录必须在 `telemetry::init` **之前**定下来（`init` 是全局一次性的）。
    // 用进程内覆盖而不是环境变量：别的用例（如 port_config）也会改 env，
    // Windows 上并发改 env 有竞态（run 47177975740 就是这么啃到真实用户目录的）。
    telemetry::sink::override_dir(&evt_dir);
    std::env::set_var("SANXIAOYAO_CONFIG_DIR", &cfg_dir);

    let props = dirty_props();
    // 脱敏前：用与 track 完全相同的构造路径打印出来，证明原文真的进了链路。
    let before: Vec<TelemetryEvent> = props
        .iter()
        .map(|p| TelemetryEvent::build(p, now_ms(), "sess-redact-1", "pseudo-1", "1.0.0"))
        .collect();
    for ev in &before {
        eprintln!("脱敏前事件（内存中）：{}", serde_json::to_string(ev).unwrap());
    }
    let before_text = serde_json::to_string(&before).unwrap();
    assert_eq!(
        print_hits("脱敏前事件(内存)", &before_text),
        6,
        "构造有问题：脱敏前事件应命中全部 6 条原文"
    );

    let t = telemetry::init("redact-counter-test", "1.0.0-test");
    // 顶层 session_id 也塞原文（客户端上报的 session_id 是调用方给的）。
    t.track_in_session(
        EventProps::AppStart(AppStartProps {
            site: format!("visitor {RAW_PHONE}"),
        }),
        &format!("sess-{RAW_PHONE}"),
        now_ms(),
    );
    for p in props {
        t.track(p);
    }
    assert!(t.flush(Duration::from_secs(5)), "本地埋点队列 5 秒内没刷完盘");
    let counters = t.counters();
    eprintln!(
        "本地落盘计数：written={} write_fails={} dropped={}",
        counters.written, counters.write_fails, counters.dropped
    );
    assert_eq!(counters.write_fails, 0, "本地埋点写盘失败：{counters:?}");
    assert_eq!(counters.dropped, 0, "本地埋点有丢弃：{counters:?}");
    assert_eq!(counters.written, 5, "本地落盘行数应等于 track 次数：{counters:?}");

    let mut files: Vec<_> = std::fs::read_dir(&evt_dir)
        .expect("读不到本地事件目录")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("events-") && n.ends_with(".jsonl"))
                .unwrap_or(false)
        })
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "本地事件目录里没有 events-*.jsonl：{}",
        evt_dir.display()
    );
    let mut local_text = String::new();
    for f in &files {
        eprintln!("--- 本地事件文件 {} ---", f.display());
        let body = std::fs::read_to_string(f).expect("读不到本地事件文件");
        for line in body.lines().filter(|l| !l.trim().is_empty()) {
            eprintln!("{line}");
        }
        local_text.push_str(&body);
    }
    assert_eq!(
        local_text.lines().filter(|l| !l.trim().is_empty()).count(),
        5,
        "本地文件行数不对：{local_text}"
    );
    assert_no_raw("本地落盘 events-*.jsonl", &local_text);
    assert_placeholders("本地落盘 events-*.jsonl", &local_text);
    // 非隐私字段不能误伤（匿名标识原样保留）；顶层 session_id 里的原文明文要被抹掉。
    let pseudo = t.pseudo_id().to_string();
    assert_eq!(pseudo.len(), 36, "匿名标识应为 36 字符 UUID：{pseudo}");
    assert!(local_text.contains(&pseudo), "匿名标识被误伤：{local_text}");
    assert!(local_text.contains("sess-[phone]"), "{local_text}");

    std::env::remove_var("SANXIAOYAO_CONFIG_DIR");
}

/// 第二处：真实上报后服务端落盘 `received-events.jsonl`。
#[test]
fn upload_payload_and_server_file_contain_no_raw_pii() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 先证明上报源头确实是原文。
    let ts = now_ms();
    let events: Vec<TelemetryEvent> = dirty_props()
        .iter()
        .map(|p| TelemetryEvent::build(p, ts, "sess-redact-1", "pseudo-1", "1.0.0"))
        .collect();
    let events_text = serde_json::to_string(&events).unwrap();
    eprintln!("上报前事件（内存中）：{events_text}");
    assert_eq!(
        print_hits("上报前事件(内存)", &events_text),
        6,
        "构造有问题：上报前事件应命中全部 6 条原文"
    );

    let (sink_base, captured) = start_capture_sink();
    let cfg = UploadConfig::from_parts(true, &sink_base, DEFAULT_TOKEN);
    send_batch(&cfg, &events).expect("上报应成功（假后台回 code=0）");
    let payload = {
        let g = captured.lock().unwrap();
        assert_eq!(g.len(), 1, "假后台应只收到 1 次上报，实际 {}", g.len());
        g[0].clone()
    };
    eprintln!("捕获到的上报 payload：{payload}");
    assert_no_raw("上报 payload", &payload);
    assert_placeholders("上报 payload", &payload);
    assert!(payload.contains("sess-redact-1"), "{payload}");

    // 服务端落盘。
    let recv_dir = tmp_dir("recv");
    std::env::set_var(RECEIVED_EVENT_DIR_ENV, &recv_dir);
    let srv = start_real_server("redact");
    let resp = ureq::post(&format!("{srv}/v1/events"))
        .set("X-App-Token", DEFAULT_TOKEN)
        .set("Content-Type", "application/json")
        .send_string(&payload)
        .expect("真服务应接受这份 payload");
    assert_eq!(resp.status(), 200);
    let v: serde_json::Value = resp.into_json().expect("响应应为 JSON");
    assert_eq!(v["code"], 0, "{v}");
    assert_eq!(v["data"]["accepted"], 4, "{v}");

    let path = recv_dir.join("received-events.jsonl");
    let persisted = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("读不到服务端落盘 {}：{e}", path.display()));
    eprintln!("--- 服务端落盘 {} ---", path.display());
    for line in persisted.lines().filter(|l| !l.trim().is_empty()) {
        eprintln!("{line}");
    }
    assert_eq!(
        persisted.lines().filter(|l| !l.trim().is_empty()).count(),
        4,
        "落盘行数不对：{persisted}"
    );
    assert_no_raw("服务端落盘 received-events.jsonl", &persisted);
    assert_placeholders("服务端落盘 received-events.jsonl", &persisted);

    std::env::remove_var(RECEIVED_EVENT_DIR_ENV);

    eprintln!(
        "脱敏反证通过：本地 events-*.jsonl 与服务端 received-events.jsonl 均无原文，占位符齐全"
    );
}
