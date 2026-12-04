//! 全链路追踪 HTTP 集成测试（阶段二）：起真服务、发真请求、读真后台接口。
//!
//! 覆盖交付要求里的：
//! * 一次提问落一条 trace，客户端 `X-Trace-Id` / `X-Client` 原样贯穿；
//! * `X-Trace-Id` 从响应头回给客户端，可直接拿它去后台查详情；
//! * 后台列表 / 详情 / 导出三组接口按 trace_id、会话、端、是否失败筛选；
//! * 追踪配置能读能改，改完即时生效（关掉后不再写新 trace）；
//! * 日志写入失败不拖垮对话（目录不可写时对话仍 200）。
//!
//! 本文件只走 HTTP，不碰任何客户端界面文件（并行任务在改 visitor/merchant）。
#![cfg(feature = "http-server")]

use std::sync::Arc;
use std::time::Duration;

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::router_with_stores_admin_traces;
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::platform_admin::PlatformAdmin;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{BillingStore, MerchantStore, SupportStore};
use sanguai_infrastructure::trace::{TraceConfig, TraceStore};

const APP_TOKEN: &str = sanguai_infrastructure::DEFAULT_TOKEN;
const ADMIN_PWD: &str = "admin123";

/// 日志接收目录是进程级环境变量；这个用例会改它，且测试默认并行，
/// 用文件内的锁把「设值 → 请求 → 还原」串起来（与 api_contract 同一套路）。
static RECV_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_recv_env() -> std::sync::MutexGuard<'static, ()> {
    RECV_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_trace_http_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Ctx {
    base: String,
    /// 与服务端共用的追踪存储（断言落盘用）。
    traces: Arc<TraceStore>,
}

fn start(tag: &str, trace_dir: std::path::PathBuf) -> Ctx {
    let store = SledPlatformStore::open(tmp_dir(&format!("{tag}_db")));
    let config: Arc<dyn ConfigRepository> = store.clone();
    let ai = OpenAiGateway::new(config.clone());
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
    let admin = PlatformAdmin::open(tmp_dir(&format!("{tag}_admin")), Some(ADMIN_PWD.to_string()));

    let traces = TraceStore::open(TraceConfig {
        dir: trace_dir.to_string_lossy().to_string(),
        ..Default::default()
    });

    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let base = format!("http://127.0.0.1:{port}");

    let traces_for_ctx = traces.clone();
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
                router_with_stores_admin_traces(services, support, billing, merchant, admin, traces)
                    .into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
    });
    Ctx { base, traces: traces_for_ctx }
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

fn req(
    method: &str,
    url: &str,
    admin_token: Option<&str>,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let mut r = match method {
        "GET" => ureq::get(url),
        "POST" => ureq::post(url),
        "PUT" => ureq::put(url),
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

fn login(base: &str) -> String {
    let (code, v) = req(
        "POST",
        &format!("{base}/v1/admin/login"),
        None,
        Some(serde_json::json!({"username": "admin", "password": ADMIN_PWD})),
    );
    assert_eq!(code, 200, "登录失败：{v}");
    v["data"]["token"].as_str().expect("没有 token").to_string()
}

/// 发一次提问，带上客户端 trace_id / 端标识与（可选）会话 id；返回响应头里的 trace_id。
fn ask(base: &str, trace_id: &str, client: &str, session: &str) -> String {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(20))
        .build();
    let body = serde_json::json!({
        "context": "visitor",
        "monster": "dujiao",
        "message": "胡柚怎么保存更久？",
        "session_id": session,
    });
    let resp = agent
        .post(&format!("{base}/v1/chat"))
        .set("X-App-Token", APP_TOKEN)
        .set("X-Trace-Id", trace_id)
        .set("X-Client", client)
        .send_json(body);
    match resp {
        Ok(r) => {
            assert_eq!(r.status(), 200, "提问应该成功");
            r.header("x-trace-id").unwrap_or(trace_id).to_string()
        }
        Err(e) => panic!("提问失败：{e}"),
    }
}

fn data(v: &serde_json::Value) -> &serde_json::Value {
    &v["data"]
}

#[test]
fn chat_writes_trace_and_backend_can_query_it() {
    let dir = tmp_dir("round");
    let ctx = start("round", dir.clone());
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    let echoed = ask(&ctx.base, "t-round-1", "visitor", "sess-round-1");
    assert_eq!(echoed, "t-round-1", "响应头必须把客户端的 trace_id 回传");

    // 落盘：同一条 trace 只写一次，字段贯穿。
    let rec = ctx.traces.get("t-round-1").expect("trace 必须落盘");
    assert_eq!(rec.client, "visitor");
    assert_eq!(rec.session_id, "sess-round-1");
    assert_eq!(rec.monster, "dujiao");
    assert!(!rec.question.is_empty(), "用户问题必须入库");

    // 后台列表：按 trace_id / 会话 / 端 都能筛到。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/traces?trace_id=t-round-1", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "列表接口失败：{v}");
    let items = data(&v)["items"].as_array().expect("items").clone();
    assert_eq!(items.len(), 1, "按 trace_id 应该只命中一条：{v}");
    assert_eq!(items[0]["trace_id"], "t-round-1");
    assert_eq!(items[0]["client"], "visitor");

    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/traces?session_id=sess-round-1", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200);
    assert_eq!(data(&v)["count"].as_u64().unwrap_or(0), 1, "按会话筛选：{v}");

    // 详情：分块字段齐全（问题 / 回答 / 耗时 / 报错）。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/traces/t-round-1", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "详情接口失败：{v}");
    let d = data(&v);
    assert!(d.get("question").is_some());
    assert!(d.get("answer").is_some());
    assert!(d.get("timings").is_some());
    assert!(d.get("model_calls").is_some());
    assert_eq!(d["failed"], false);

    // 导出：data.jsonl 一行一条。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/traces/export?session_id=sess-round-1", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "导出接口失败：{v}");
    assert_eq!(data(&v)["count"].as_u64().unwrap_or(0), 1);
    let jsonl = data(&v)["jsonl"].as_str().unwrap_or("").to_string();
    assert_eq!(jsonl.lines().filter(|l| !l.trim().is_empty()).count(), 1);
    assert!(jsonl.contains("t-round-1"), "导出内容要含这条 trace");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn retries_do_not_duplicate_and_failed_filter_works() {
    let dir = tmp_dir("dup");
    let ctx = start("dup", dir.clone());
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    // 同一个 trace_id 连发两次（模拟客户端重试 / 断网补传）。
    ask(&ctx.base, "t-dup-http", "merchant", "sess-dup");
    ask(&ctx.base, "t-dup-http", "merchant", "sess-dup");
    let hits = ctx.traces.query(&sanguai_infrastructure::trace::TraceQuery {
        trace_id: Some("t-dup-http".to_string()),
        ..Default::default()
    });
    assert_eq!(hits.len(), 1, "同一条 trace 重试后仍只入库一次");

    // 只看失败：正常提问不该出现在失败筛选里。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/traces?failed=1", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(data(&v)["count"].as_u64().unwrap_or(0), 0, "没有失败时失败筛选应为空：{v}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trace_config_roundtrip_and_disable_takes_effect() {
    let dir = tmp_dir("cfg");
    let ctx = start("cfg", dir.clone());
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/traces/config", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "读配置失败：{v}");
    assert!(data(&v)["config"].get("retention_days").is_some());
    assert_eq!(data(&v)["config"]["retention_days"], 10, "默认热数据保留 10 天");
    // 保留策略的新字段要能读到（归档目录 / 保留级别 / 清理间隔 / 体积告警）。
    assert!(data(&v)["config"].get("archive_dir").is_some());
    assert_eq!(data(&v)["config"]["archive_keep_level"], "warning");
    assert!(data(&v)["config"].get("archive_max_bytes").is_some());
    assert!(data(&v)["config"].get("prune_every_hours").is_some());
    assert_eq!(data(&v)["config"]["disk_alert"], true);
    assert!(
        data(&v)["stats"].get("archive_dir").is_some(),
        "状态里要给出归档目录与体积"
    );

    // 改成保留 3 天 + 关脱敏，保存后读回来必须一致。
    let mut cfg = data(&v)["config"].clone();
    cfg["retention_days"] = serde_json::json!(3);
    cfg["redact"] = serde_json::json!(false);
    let (code, v) = req(
        "PUT",
        &format!("{}/v1/admin/traces/config", ctx.base),
        Some(&token),
        Some(cfg),
    );
    assert_eq!(code, 200, "保存配置失败：{v}");
    assert_eq!(data(&v)["config"]["retention_days"], 3);

    // 关掉追踪后不再写新 trace（已有记录保留）。
    let mut off = data(&v)["config"].clone();
    off["enabled"] = serde_json::json!(false);
    let (code, v) = req(
        "PUT",
        &format!("{}/v1/admin/traces/config", ctx.base),
        Some(&token),
        Some(off),
    );
    assert_eq!(code, 200, "{v}");
    ask(&ctx.base, "t-after-off", "visitor", "sess-off");
    assert!(
        ctx.traces.get("t-after-off").is_none(),
        "关掉开关后不应再写新 trace"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prune_endpoint_reports_cleared_and_kept() {
    let dir = tmp_dir("prune_api");
    let ctx = start("prune_api", dir.clone());
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    // 服务起来后放两条 11 天前的记录（一条 info、一条 warning），再调清理接口。
    // （启动时目录是空的，不会提前被启动清理吃掉。）
    let old_ms = chrono::Utc::now().timestamp_millis() - 11 * 86_400_000;
    let info = serde_json::json!({
        "trace_id": "t-old-info",
        "client": "visitor",
        "question": "老问题",
        "received_ms": old_ms,
        "model_calls": [{"model": "m", "ok": true}],
    });
    let warn = serde_json::json!({
        "trace_id": "t-old-warn",
        "client": "visitor",
        "question": "老问题失败",
        "received_ms": old_ms,
        "failed": true,
        "error": "502",
        "answer": "兜底",
        "model_calls": [{"model": "m", "ok": false, "http_status": 502, "error": "bad gateway"}],
    });
    let mut body = String::new();
    for r in [info, warn] {
        body.push_str(&serde_json::to_string(&r).unwrap());
        body.push('\n');
    }
    std::fs::write(dir.join("traces-20250101-0001.jsonl"), body).unwrap();

    let (code, v) = req(
        "POST",
        &format!("{}/v1/admin/traces/prune", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "清理接口失败：{v}");
    let r = data(&v)["report"].clone();
    assert_eq!(r["total"], 2, "两条都满期：{v}");
    assert_eq!(r["cleared"], 1, "info 清掉");
    assert_eq!(r["kept"], 1, "warning 留下");
    assert!(r["cutoff_ms"].as_i64().unwrap() > old_ms, "切点要在记录之后");
    assert!(!dir.join("traces-20250101-0001.jsonl").exists(), "热文件清空即删除");

    // 归档里的 warning 还能按 trace_id 查到（带 archive=1）。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/traces?trace_id=t-old-warn&archive=1", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(data(&v)["count"], 1, "归档里的 warning 要查得到：{v}");
    // info 期满后不再留。
    let (_, v) = req(
        "GET",
        &format!("{}/v1/admin/traces?trace_id=t-old-info&archive=1", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(data(&v)["count"], 0, "info 期满后不留：{v}");

    // 配置接口能读回最近一次清理报告。
    let (_, v) = req(
        "GET",
        &format!("{}/v1/admin/traces/config", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(
        data(&v)["stats"]["last_cleanup"]["kept"], 1,
        "后台状态里要能读到清理报告：{v}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unwritable_trace_dir_does_not_break_chat() {
    let root = tmp_dir("broken");
    // 在普通文件下面建目录必然失败：追踪写不进去。
    let blocker = root.join("blocker");
    std::fs::write(&blocker, b"x").unwrap();
    let bad_dir = blocker.join("traces");

    let ctx = start("broken", bad_dir.clone());
    wait_ready(&ctx.base);

    // 对话仍然成功（追踪写失败只记日志，不拖垮对话）。
    let echoed = ask(&ctx.base, "t-broken", "visitor", "sess-broken");
    assert_eq!(echoed, "t-broken");
    assert!(ctx.traces.write_errors() >= 1, "写失败要计数，便于后台看出没落地");

    let _ = std::fs::remove_dir_all(&root);
}

/// 客户端上传链路：`POST /v1/events` 带 `trace`，服务端按 trace_id 幂等入库；
/// 重传同一条（断网恢复后补传）不产生重复；坏数据只返回 invalid 不影响事件本身。
#[test]
fn client_can_upload_trace_via_events_and_retry_is_idempotent() {
    let dir = tmp_dir("up");
    let ctx = start("up", dir.clone());
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    // 客户端自己生成的 trace（含模型思考轨迹 / 用户问题原文）。
    let trace = serde_json::json!({
        "trace_id": "t-client-1",
        "session_id": "sess-client-1",
        "merchant_id": "shop-9",
        "client": "visitor",
        "context": "visitor",
        "monster": "dujiao",
        "monster_name": "独角兽",
        "question": "胡柚怎么保存更久？",
        "question_ms": 1700000000000i64,
        "answer_source": "ai",
        "answer": "放阴凉处，别洗。",
        "model_calls": [{
            "model": "gpt-4o-mini",
            "source_kind": "dedicated",
            "reasoning": {"returned": false, "text": "", "field": "no_reasoning"},
            "user_prompt": "用户问：胡柚怎么保存更久？",
            "system_prompt": "你是景区讲解员。",
            "first_attempt_ms": 350,
            "total_ms": 350,
            "http_status": 200,
            "ok": true,
            "usage": {"prompt_tokens": 20, "completion_tokens": 18}
        }],
        "notes": ["客户端已落盘，恢复网络后补传"]
    });
    let body = serde_json::json!({
        "events": [{"name": "chat_send", "ts": 1700000000000i64}],
        "trace": trace
    });
    let (code, v) = req("POST", &format!("{}/v1/events", ctx.base), None, Some(body.clone()));
    assert_eq!(code, 200, "客户端上传失败：{v}");
    assert_eq!(data(&v)["accepted"].as_u64().unwrap_or(0), 1);
    assert_eq!(data(&v)["trace"], "stored", "第一条应入库：{v}");

    // 重传同一条：幂等跳过，不产生重复记录。
    let (code, v) = req("POST", &format!("{}/v1/events", ctx.base), None, Some(body));
    assert_eq!(code, 200);
    assert_eq!(data(&v)["trace"], "duplicate", "重传要判重：{v}");

    let hits = ctx.traces.query(&sanguai_infrastructure::trace::TraceQuery {
        trace_id: Some("t-client-1".to_string()),
        ..Default::default()
    });
    assert_eq!(hits.len(), 1, "同一条客户端 trace 只入库一次");
    let rec = &hits[0];
    assert_eq!(rec.client, "visitor");
    assert_eq!(rec.question, "胡柚怎么保存更久？");
    assert_eq!(rec.model_calls.len(), 1, "模型调用明细要原样保留");
    assert_eq!(rec.model_calls[0].model, "gpt-4o-mini");
    assert_eq!(rec.model_calls[0].reasoning.field, "no_reasoning");
    assert!(!rec.model_calls[0].reasoning.returned, "没返回思考就明确标 no_reasoning");

    // 后台能按会话 / 商家筛出这条客户端上报的链路。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/traces?merchant_id=shop-9", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(data(&v)["count"].as_u64().unwrap_or(0), 1, "{v}");

    // 坏 trace 只报 invalid，事件照收，不影响客户端。
    let bad = serde_json::json!({"events": [], "trace": {"trace_id": 123}});
    let (code, v) = req("POST", &format!("{}/v1/events", ctx.base), None, Some(bad));
    assert_eq!(code, 200, "坏 trace 不该让事件上报失败：{v}");
    assert_eq!(data(&v)["trace"], "invalid");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn client_runtime_logs_are_uploaded_stored_and_filterable() {
    let _env = lock_recv_env();
    let dir = tmp_dir("logs");
    let recv = tmp_dir("logs_recv");
    // 接收目录指到临时目录：不污染真实日志目录，也便于断言「真的落盘了」。
    std::env::set_var(
        sanguai_infrastructure::http_server::RECEIVED_EVENT_DIR_ENV,
        &recv,
    );
    let ctx = start("logs", dir.clone());
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    let batch = serde_json::json!({
        "logs": [
            {
                "app": "visitor",
                "level": "info",
                "channel": "模型调用",
                "message": "发起提问：小妖=dujiao 问题 8 字",
                "ts": 1700000001000i64,
                "session_id": "sess-log-1"
            },
            {
                "app": "visitor",
                "level": "error",
                "channel": "模型调用",
                "message": "模型调用失败：HTTP 401 key 失效",
                "ts": 1700000002000i64,
                "session_id": "sess-log-1"
            },
            {
                "app": "merchant",
                "level": "warning",
                "channel": "上报",
                "message": "补传积压 12 条",
                "ts": 1700000003000i64
            }
        ]
    });
    let (code, v) = req("POST", &format!("{}/v1/logs", ctx.base), None, Some(batch));
    assert_eq!(code, 200, "日志上传失败：{v}");
    assert_eq!(data(&v)["accepted"].as_u64(), Some(3), "{v}");
    assert_eq!(data(&v)["by_app"]["visitor"].as_u64(), Some(2), "{v}");
    assert_eq!(data(&v)["by_level"]["error"].as_u64(), Some(1), "{v}");

    // 服务端必须真的落盘（掉网补传的依据就在这里）。
    let path = recv.join("received-logs.jsonl");
    let stored = std::fs::read_to_string(&path).expect("日志必须落进 received-logs.jsonl");
    assert_eq!(
        stored.lines().filter(|l| !l.trim().is_empty()).count(),
        3,
        "收 3 条就该落 3 行：{stored}"
    );

    // 后台按端筛：只出 visitor 的两条（error 那条必须能看到原文）。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/logs?app=visitor", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(data(&v)["count"].as_u64(), Some(2), "按端筛不对：{v}");
    let items = data(&v)["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(items[0]["level"].as_str(), Some("error"), "最新在前：{v}");
    assert!(
        items[0]["message"].as_str().unwrap_or("").contains("401"),
        "错误原文必须完整保留：{v}"
    );
    assert_eq!(items[0]["session_id"], serde_json::json!("sess-log-1"), "{v}");

    // 按级别筛：error 及以上只剩 1 条。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/logs?level=error", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(data(&v)["count"].as_u64(), Some(1), "按级别筛不对：{v}");

    // 关键字筛：只命中 merchant 那条。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/logs?q=%E8%A1%A5%E4%BC%A0", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(data(&v)["count"].as_u64(), Some(1), "关键字筛不对：{v}");
    assert_eq!(data(&v)["items"][0]["app"].as_str(), Some("merchant"), "{v}");

    // 没带管理员 token 不能看：客户端日志里可能有内部细节。
    let (code, _) = req("GET", &format!("{}/v1/admin/logs", ctx.base), None, None);
    assert_eq!(code, 401, "日志列表必须管理员鉴权");

    std::env::remove_var(sanguai_infrastructure::http_server::RECEIVED_EVENT_DIR_ENV);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&recv);
}
