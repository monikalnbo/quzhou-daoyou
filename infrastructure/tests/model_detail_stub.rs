//! 模型调用明细的**确定性**验证：不依赖外网、不依赖任何 API key。
//!
//! 做法：在本机起一个极小的 `TcpListener` 桩，充当 OpenAI 兼容模型源，
//! 返回一条**固定**响应（含 `reasoning_content` 与 `usage`）。生产接线方式
//! 与服务端一致：应用层只认 `AiGateway::complete`，真正调用由
//! `AdminRoutingGateway` 完成 —— 它读后台配置（`PlatformAdmin`）里的模型来源。
//!
//! 断言一次提问后落盘的 trace 里真的拿到了：
//! * 用户问题原话；
//! * 模型思考轨迹（原样保留，`field = reasoning_content`）；
//! * 模型调用详情：模型名、请求地址（打码，不含 key）、耗时、token、状态码；
//! * 贯穿的 trace_id（客户端传入 → 服务端落盘 → 后台详情接口）；
//! * 模型返回原文、原始请求 / 原始响应。
//!
//! 本文件只走 HTTP + 真网关，不碰任何客户端界面文件。
#![cfg(feature = "http-server")]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::router_with_stores_admin_traces;
use sanguai_infrastructure::openai::{AdminRoutingGateway, OpenAiGateway};
use sanguai_infrastructure::platform_admin::PlatformAdmin;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{BillingStore, MerchantStore, SupportStore};
use sanguai_infrastructure::trace::{TraceConfig, TraceStore};

const APP_TOKEN: &str = sanguai_infrastructure::DEFAULT_TOKEN;
const ADMIN_PWD: &str = "admin123";
/// 桩模型源用的密钥：只用来证明「密钥不会进追踪明细」，不是真 key。
const STUB_KEY: &str = "sk-stub-0123456789abcdef";
const STUB_MODEL: &str = "stub-thinking-model";
const STUB_REASONING: &str = "用户问的是胡柚保存，先想温度：常温、阴凉通风；再看湿度：别闷袋。";
const STUB_ANSWER: &str = "胡柚放在阴凉通风处，别装进密封袋，能多存两三周。";
/// 必须**不命中**内置知识库的提问：v0.3.0 起应用层只在本地没答上来时才把提问
/// 交给模型网关（见 `ask_inner`），命中知识库时模型只做润色、来源仍是 `kb`。
/// 这条问句不含任何 KB 关键词、也没有够格的二字片段重合（score = 0），
/// 所以会走到 AI 作答，来源是 `ai`。
const QUESTION: &str = "你们店几点关门？";

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_model_stub_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 起一个桩模型源：只处理 `POST /chat/completions`，返回固定 JSON。
/// 返回 `(base_url, 收到的请求数)`。
fn start_stub() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_thread = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            hits_for_thread.fetch_add(1, Ordering::SeqCst);
            // 读到空行为止拿请求头，再按 Content-Length 把请求体读干净，
            // 免得客户端还没写完 body 就收到 close（ureq 会报连接错误）。
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut content_length = 0usize;
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
            if content_length > 0 {
                let mut body = vec![0u8; content_length];
                let _ = std::io::Read::read_exact(&mut reader, &mut body);
            }
            // 固定延迟：本机桩通常毫秒级以内就返回，耗时会被记成 0。
            // 睡一下让「耗时必须有记录」这条断言在 CI 上也确定成立。
            std::thread::sleep(Duration::from_millis(15));
            let body = serde_json::json!({
                "id": "stub-1",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": STUB_ANSWER,
                        "reasoning_content": STUB_REASONING
                    },
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 123, "completion_tokens": 45, "total_tokens": 168}
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}/v1"), hits)
}

/// 组装与服务端一致的接线：应用层只拿到 `AiGateway`，真正调用走 `AdminRoutingGateway`。
fn wire(tag: &str) -> (String, Arc<TraceStore>, Arc<PlatformAdmin>) {
    let store = SledPlatformStore::open(tmp_dir(&format!("{tag}_db")));
    // 应用层只有在「AI 已开启且 key 非空」时才把提问交给模型网关；这里用桩 key
    // 写入配置仓储，等价于后台「AI 配置」里打开开关（不依赖任何外部 key）。
    store.save_ai_settings(&sanguai_domain::AiSettings {
        base_url: "http://stub.invalid/v1".to_string(),
        api_key: STUB_KEY.to_string(),
        model: STUB_MODEL.to_string(),
        ai_enabled: true,
        answer_confidence_threshold: sanguai_domain::DEFAULT_CONFIDENCE_THRESHOLD,
    });
    let config: Arc<dyn ConfigRepository> = store.clone();
    // 密码定死成本文件里的 ADMIN_PWD：不读环境变量 / 磁盘上的密码文件，
    // 避免 CI 机器上残留的配置让登录断言随机失败。
    let admin = PlatformAdmin::open(tmp_dir(&format!("{tag}_admin")), Some(ADMIN_PWD.to_string()));
    let ai = AdminRoutingGateway::new(admin.clone(), OpenAiGateway::new(config.clone()));
    let services = Arc::new(SanGuaiServices::new(
        store.clone(),
        store.clone(),
        store.clone(),
        config,
        ai,
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
    ));
    let support = Arc::new(SupportStore::demo());
    let billing = Arc::new(BillingStore::demo());
    let merchant = Arc::new(MerchantStore::demo());

    let traces = TraceStore::open(TraceConfig {
        dir: tmp_dir(&format!("{tag}_traces")).to_string_lossy().to_string(),
        ..Default::default()
    });

    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let base = format!("http://127.0.0.1:{port}");
    let traces_for_ctx = traces.clone();
    let admin_for_srv = admin.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let _ = rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
            axum::serve(
                listener,
                router_with_stores_admin_traces(
                    services,
                    support,
                    billing,
                    merchant,
                    admin_for_srv,
                    traces,
                )
                    .into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
    });
    wait_ready(&base);
    (base, traces_for_ctx, admin)
}

fn wait_ready(base: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(r) = ureq::get(&format!("{base}/healthz"))
            .timeout(Duration::from_millis(400))
            .call()
        {
            if r.status() == 200 {
                return;
            }
        }
        assert!(std::time::Instant::now() < deadline, "服务 10 秒内没起来");
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn login(base: &str) -> String {
    let resp = ureq::post(&format!("{base}/v1/admin/login"))
        .set("X-App-Token", APP_TOKEN)
        .send_json(serde_json::json!({"username": "admin", "password": ADMIN_PWD}))
        .expect("管理员登录失败");
    let v: serde_json::Value = resp.into_json().unwrap();
    v["data"]["token"].as_str().expect("没有 token").to_string()
}

/// 用后台接口配一个指向桩的模型源（key 走真实保存路径，不是写死进配置）。
fn configure_stub_source(base: &str, token: &str, stub_base: &str) {
    let body = serde_json::json!({
        "sources": [{
            "id": "stub",
            "name": "本地桩模型",
            "base_url": stub_base,
            "api_key": STUB_KEY,
            "model": STUB_MODEL,
            "alias": "Stub",
            "multiplier": 1.0,
            "concurrency": 4,
            "queue_limit": 8,
            "timeout_ms": 5000,
            "retries": 0,
            "cooldown_ms": 1000,
            "enabled": true
        }]
    });
    let (code, v) = req("PUT", &format!("{base}/v1/admin/models"), Some(token), Some(body));
    assert_eq!(code, 200, "保存模型来源失败：{v}");
}

fn req(
    method: &str,
    url: &str,
    admin_token: Option<&str>,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let mut r = match method {
        "GET" => ureq::get(url),
        "PUT" => ureq::put(url),
        "POST" => ureq::post(url),
        other => panic!("不支持的方法 {other}"),
    }
    .set("X-App-Token", APP_TOKEN);
    if let Some(t) = admin_token {
        r = r.set("X-Admin-Token", t);
    }
    let resp = match body {
        Some(b) => r.send_json(b),
        None => r.call(),
    };
    match resp {
        Ok(resp) => {
            let status = resp.status();
            let v: serde_json::Value = resp.into_json().unwrap_or(serde_json::Value::Null);
            (status, v)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let v: serde_json::Value = resp.into_json().unwrap_or(serde_json::Value::Null);
            (code, v)
        }
        Err(e) => panic!("请求失败 {url}：{e}"),
    }
}

/// 桩模型源 → trace 记录带上完整模型调用明细（用户原话 / 思考轨迹 / 模型名 /
/// 地址打码 / 耗时 / token / 状态码 / trace_id 全链路贯穿）。
#[test]
fn stub_model_source_produces_full_model_call_detail() {
    let stub = start_stub();
    let (base, traces, _admin) = wire("detail");
    let stub_hits = stub.1;

    // 通过后台保存路径配好模型源（等价于运营在后台填地址 / key）。
    let admin_token = login(&base);
    configure_stub_source(&base, &admin_token, &stub.0);

    // 提问：客户端传 trace_id / 端标识。
    let tid = "t-stub-detail-1";
    let resp = ureq::post(&format!("{base}/v1/chat"))
        .set("X-App-Token", APP_TOKEN)
        .set("X-Trace-Id", tid)
        .set("X-Client", "visitor")
        .timeout(Duration::from_secs(20))
        .send_json(serde_json::json!({
            "context": "visitor",
            "monster": "dujiao",
            "message": QUESTION,
            "session_id": "sess-stub-1",
        }))
        .expect("提问应该成功");
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.header("x-trace-id").unwrap_or(""),
        tid,
        "响应头必须原样回传客户端 trace_id"
    );

    // 落盘记录里逐项断言（不看后台接口，先看事实）。
    let rec = traces.get(tid).expect("trace 必须落盘");
    assert_eq!(rec.trace_id, tid, "trace_id 必须贯穿到落盘记录");
    assert_eq!(rec.question, QUESTION, "用户问题原话必须入库");
    assert_eq!(rec.client, "visitor");
    assert_eq!(rec.session_id, "sess-stub-1");
    assert_eq!(rec.answer, STUB_ANSWER, "回答原文必须原样保留");
    assert_eq!(rec.answer_source, "ai", "走桩模型源时回答来源应是 ai");
    assert!(!rec.failed, "桩返回 200，不应判失败");

    assert_eq!(
        rec.model_calls.len(),
        1,
        "应恰好一次模型调用，实际：{:#?}",
        rec.model_calls
    );
    let mc = &rec.model_calls[0];
    assert!(mc.ok, "模型调用应成功：{}", mc.error);
    assert_eq!(mc.model, STUB_MODEL, "模型名必须是真下发的那个");
    assert_eq!(mc.source_id, "stub");
    assert_eq!(mc.source_kind, "global_default");
    assert_eq!(mc.via, "native");
    assert_eq!(mc.http_status, 200, "状态码必须记下");
    assert_eq!(mc.retries, 0);
    assert!(mc.total_ms > 0 || mc.first_attempt_ms > 0, "耗时必须有记录");
    // 人设提示词与真下发的用户消息都要留档，才看得出「模型看到了什么」。
    assert!(!mc.system_prompt.is_empty(), "系统提示词不能为空");
    assert!(!mc.system_version.is_empty(), "系统提示词版本不能为空");
    assert!(
        mc.user_prompt.contains(QUESTION),
        "模型调用明细里丢了用户问题原文：{}",
        mc.user_prompt
    );

    // 思考轨迹：原样保留，且标明来自哪个字段（未返回时不伪造）。
    assert!(mc.reasoning.returned, "桩返回了 reasoning_content，应标 returned");
    assert_eq!(mc.reasoning.field, "reasoning_content");
    assert_eq!(mc.reasoning.text, STUB_REASONING, "思考轨迹必须原样保留");

    // token 用量。
    let usage = mc.usage.as_ref().expect("token 用量不能丢");
    assert_eq!(usage["prompt_tokens"], 123);
    assert_eq!(usage["completion_tokens"], 45);

    // 模型地址：是桩的地址、且不含密钥。
    assert!(mc.base_url.starts_with(&stub.0), "地址应是桩基址：{}", mc.base_url);
    assert!(
        mc.base_url.ends_with("/chat/completions"),
        "地址应指向 chat/completions：{}",
        mc.base_url
    );
    assert!(!mc.base_url.contains(STUB_KEY), "地址里不许出现密钥");

    // 原始请求 / 原始响应：后台能看原文，且不含密钥。
    assert!(mc.raw_request.contains(STUB_MODEL), "原始请求里要有模型名");
    assert!(mc.raw_request.contains(QUESTION), "原始请求里要有用户问题");
    assert!(!mc.raw_request.contains(STUB_KEY), "原始请求里不许出现密钥");
    assert!(
        mc.raw_response.contains(STUB_REASONING),
        "原始响应里要有思考轨迹原文"
    );

    // 桩真的被打到了一次。
    assert_eq!(stub_hits.load(Ordering::SeqCst), 1, "桩模型源应收到 1 次请求");

    // 后台详情接口：同一条 trace 里字段都能拿到（密钥打码、轨迹原文完整）。
    let (code, v) = req(
        "GET",
        &format!("{base}/v1/admin/traces/{tid}"),
        Some(&admin_token),
        None,
    );
    assert_eq!(code, 200, "详情接口失败：{v}");
    let d = &v["data"];
    let d = if d.get("trace").is_some() { &d["trace"] } else { d };
    assert_eq!(d["trace_id"], tid);
    assert_eq!(d["question"], QUESTION);
    assert_eq!(d["model_calls"][0]["model"], STUB_MODEL);
    assert_eq!(d["model_calls"][0]["http_status"], 200);
    assert_eq!(d["model_calls"][0]["reasoning"]["text"], STUB_REASONING);
    let body_text = v.to_string();
    assert!(
        !body_text.contains(STUB_KEY),
        "后台接口响应里不许出现明文密钥"
    );
}
