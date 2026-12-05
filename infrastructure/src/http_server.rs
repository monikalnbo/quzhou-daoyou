//! 后台 HTTP 服务端（基础设施层传输实现，feature = "http-server"）。
//! 只做协议适配：鉴权、JSON 编解码、把请求翻译成应用层用例调用。
//!
//! 契约（唯一代码真源见 [`crate::api_contract`]）：
//! * 所有业务路由同时挂在 `/v1/...`（新版）与 `/api/...`（旧版别名）下，
//!   旧客户端不改一行也能继续用。
//! * 除 `/healthz` 外的请求校验 `X-App-Token`。
//! * 每个响应都由中间件包成 `{code,message,data,request_id}`，
//!   `request_id` 同时写进响应头 `X-Request-Id` 和后台日志。

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderValue, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use sanguai_application::*;
use sanguai_domain::{
    AggregateQuery, ConsultationQuery, DeviceRegistration, SchemaInfo, SessionStart,
};
use std::sync::{Arc, Mutex};

use crate::api_contract::{
    envelope_bytes, new_request_id, AcceptHandoff, ApiError, CreateOrderRequest, EventBatch,
    HandoffRequest, HandoffTicket, LogBatch, MerchantHandoffRequest, MerchantQuotaView,
    MerchantReplyRequest, MerchantSessionView, MonsterSelectRequest, PlanChangeRequest,
    SupportClaimRequest, SupportLoginRequest, SupportReplyRequest, VisitorMessagesResponse,
};
use crate::support::{BillingStore, MerchantStore, SupportStore, UNBOUND_SHOP};
use crate::telemetry::event::{
    EventProps, HandoffAcceptedProps, HandoffToHumanRequestedProps, OrderCreatedProps,
    OrderFailedProps, OrderPaidProps, PlanChangedProps, QuotaExhaustedProps, SupportLoginProps,
    SupportReplySentProps, SupportSessionRequeuedProps,
};

/// 请求级 id（由 [`envelope`] 中间件写入请求扩展；端点和落盘文件共用同一个值）。
#[derive(Clone, Debug)]
pub struct ReqId(pub String);

#[derive(Clone)]
pub struct ServerState {
    pub services: Arc<SanGuaiServices>,
    /// 转人工工单队列（内存或落库，由调用方决定；见 [`crate::support::HandoffQueue`]）。
    pub handoffs: Arc<crate::support::HandoffQueue>,
    /// 客服上下文（16~21 项）：账号 / token / 会话状态机 / 抢单。
    pub support: Arc<SupportStore>,
    /// 计费上下文（22~26 项）：套餐 / 额度 / 订单。
    pub billing: Arc<BillingStore>,
    /// 商家上下文（旁路）：本店选中的小妖 + 本店转人工会话键。
    pub merchant: Arc<MerchantStore>,
    /// 后台总控制端配置（模型来源 / 路由 / 人设 / 端点 / 审计）。
    ///
    /// 界面与 HTTP 共用同一个实例：后台改了，商家端下一次请求就能拉到。
    pub admin: Arc<crate::platform_admin::PlatformAdmin>,
    /// 全链路追踪存储（服务端 /v1/events 收上报 + 后台查询/导出共用）。
    pub traces: Arc<crate::trace::TraceStore>,
}

/// 停机收尾钩子：HTTP 服务优雅停机（停止接新请求、等在途请求处理完）之后调用。
/// 由持有持久化的调用方实现，用于把尚未落盘的数据显式刷入磁盘。
pub trait ShutdownHook: Send + Sync {
    fn on_shutdown(&self);
}

/// 不关心持久化时的空钩子。
pub struct NoopShutdown;

impl ShutdownHook for NoopShutdown {
    fn on_shutdown(&self) {}
}

async fn auth(State(st): State<ServerState>, req: Request<axum::body::Body>, next: Next) -> Response {
    let token = req
        .headers()
        .get("x-app-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if token != st.services.config().app_token() {
        return (StatusCode::UNAUTHORIZED, "invalid X-App-Token").into_response();
    }
    next.run(req).await
}

/// 统一外壳 + 请求 id：每个响应带 `X-Request-Id` 头，响应体包成
/// `{code,message,data,request_id}`，并写一行访问日志（便于与埋点关联）。
async fn envelope(req: Request<axum::body::Body>, next: Next) -> Response {
    let rid = new_request_id();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let mut req = req;
    // 把请求 id 放进 extensions：需要把「同一个 id」回给调用方 / 写进落盘文件的
    // 端点（如 /v1/events）能直接取到，而不是各自再生成一个。
    req.extensions_mut().insert(ReqId(rid.clone()));
    let resp = next.run(req).await;
    let status = resp.status();
    let (mut parts, body) = resp.into_parts();
    let bytes = axum::body::to_bytes(body, 8 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let body = envelope_bytes(status.as_u16(), &rid, &bytes);
    if let Ok(v) = HeaderValue::from_str(&rid) {
        parts.headers.insert("x-request-id", v);
    }
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    crate::applog::info(
        "接口",
        format!(
            "{method} {path} -> {} request_id={rid}",
            status.as_u16()
        ),
    );
    Response::from_parts(parts, axum::body::Body::from(body))
}

/// 探活端点：**只对本机回环开放**（反向代理 / 桌面端「在本机自己探活」用）。
///
/// 远端调用一律 404 —— 游客端、商家端、客服端都不通过它判在线（各自走鉴权过的
/// `/v1/ping` 或管理接口），健康检查也不再是任何一端可用的「接口面」。
/// 响应里只留存活事实，不公开版本、店铺数等部署细节。
async fn healthz(State(_st): State<ServerState>, req: Request<axum::body::Body>) -> Response {
    let from_loopback = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip().is_loopback())
        .unwrap_or(false);
    if !from_loopback {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// 访客请求转人工：进内存队列，返回工单。
async fn request_handoff(
    State(st): State<ServerState>,
    Json(req): Json<HandoffRequest>,
) -> Result<Json<HandoffTicket>, (StatusCode, String)> {
    let session_id = req.session_id.unwrap_or_default();
    let shop_id = req.shop_id.unwrap_or_default();
    if session_id.trim().is_empty() || shop_id.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "转人工需要 session_id 和 shop_id".to_string(),
        ));
    }
    let client_ts = req.client_ts.unwrap_or_else(now_ms);
    let ticket = HandoffTicket {
        ticket_id: format!("t-{}", now_ms()),
        status: "pending".to_string(),
        shop_id,
        session_id,
        channel: req.channel.unwrap_or_else(|| "visitor".to_string()),
        reason: req.reason.unwrap_or_else(|| "user_request".to_string()),
        created_ms: now_ms(),
    };
    if let Err(e) = st.handoffs.push(ticket.clone()) {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.message));
    }
    crate::applog::info(
        "转人工",
        format!("新工单 {} 店铺={}", ticket.ticket_id, ticket.shop_id),
    );
    // 埋点旁路：只记结构化字段，队列满/未初始化都会静默忽略，不影响请求。
    // 漏斗串联：顶层 session_id / ts 用客户端的，分析按同一 session_id 还原顺序。
    crate::telemetry::track_in_session(
        EventProps::HandoffToHumanRequested(HandoffToHumanRequestedProps {
            role: "visitor".to_string(),
            shop_id: ticket.shop_id.clone(),
            session_id: ticket.session_id.clone(),
            ts: client_ts,
        }),
        &ticket.session_id,
        client_ts,
    );
    Ok(Json(ticket))
}

/// 商家待处理工单（按店铺过滤）。
async fn list_handoffs(
    State(st): State<ServerState>,
    Query(q): Query<HandoffQuery>,
) -> Json<Vec<HandoffTicket>> {
    Json(st.handoffs.list(q.shop_id.as_deref()))
}

/// 商家接受工单。
async fn accept_handoff(
    State(st): State<ServerState>,
    Json(req): Json<AcceptHandoff>,
) -> Result<Json<HandoffTicket>, (StatusCode, String)> {
    let out = st.handoffs.accept(&req.ticket_id).map_err(|e| {
        if e.code == crate::api_contract::code::NOT_FOUND {
            (StatusCode::NOT_FOUND, e.message)
        } else {
            (StatusCode::INTERNAL_SERVER_ERROR, e.message)
        }
    })?;
    crate::applog::info("转人工", format!("工单已接受 {}", out.ticket_id));
    // 埋点旁路：商家接受工单；漏斗串联用客户端的 session_id。
    let ts = now_ms();
    crate::telemetry::track_in_session(
        EventProps::HandoffAccepted(HandoffAcceptedProps {
            ticket_id: out.ticket_id.clone(),
            shop_id: out.shop_id.clone(),
            session_id: out.session_id.clone(),
            ts,
        }),
        &out.session_id,
        ts,
    );
    Ok(Json(out))
}

#[derive(serde::Deserialize, Default)]
struct HandoffQuery {
    shop_id: Option<String>,
}

/// 服务端接收事件落盘目录（环境变量覆盖；默认 `<exe 同目录>/logs`）。
///
/// 落地一份原始事件文件，商业分析才有真数据可查：默认 `received-events.jsonl`，
/// 可用 `SANXIAOYAO_RECEIVED_EVENT_DIR` 把目录换到别处（CI 指 RUNNER_TEMP）。
pub const RECEIVED_EVENT_DIR_ENV: &str = "SANXIAOYAO_RECEIVED_EVENT_DIR";

pub fn received_event_dir() -> std::path::PathBuf {
    if let Some(d) = std::env::var_os(RECEIVED_EVENT_DIR_ENV) {
        if !d.is_empty() {
            return std::path::PathBuf::from(d);
        }
    }
    crate::applog::dir()
}

/// 追加一行到 `received-events.jsonl`；失败返回中文错误（调用方转 500，不静默丢数据）。
fn append_received_event(dir: &std::path::Path, line: &str) -> std::io::Result<()> {
    append_jsonl(dir, "received-events.jsonl", line)
}

/// 追加一行到指定 JSONL 落盘文件（事件 / 日志共用）。
fn append_jsonl(dir: &std::path::Path, file: &str, line: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(file);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(line.as_bytes())?;
    f.write_all(b"\n")?;
    f.flush()
}

/// 接收上报批次：逐条追加到 `received-events.jsonl`，再计数。
///
/// 每行是 `{"received_ms": ..., "request_id": "...", "event": {...}}`，
/// 其中 `event` 就是客户端上报上来的原始事件（服务端不再二次脱敏，客户端已做）。
/// 响应把服务端 `request_id` 一并回给调用方，可由它去日志里逐条对上。
async fn ingest_events(
    State(st): State<ServerState>,
    req: Request<axum::body::Body>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // 鉴权已由中间件完成。
    // 用 envelope 中间件放进来的同一个 request_id：落盘行、响应 data、
    // 响应头 X-Request-Id、后台访问日志四处是同一个值，日志可逐条对上。
    let rid = req
        .extensions()
        .get::<ReqId>()
        .map(|r| r.0.clone())
        .unwrap_or_else(crate::api_contract::new_request_id);
    let body = axum::body::to_bytes(req.into_body(), 8 * 1024 * 1024)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("上报体读取失败：{e}")))?;
    let batch: EventBatch = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("上报体解析失败：{e}")))?;
    let n = batch.events.len();
    // 客户端追踪（可选）：按 trace_id 幂等，重复上报直接忽略。
    let mut trace_state = "none";
    if let Some(tv) = &batch.trace {
        match serde_json::from_value::<crate::trace::TraceRecord>(tv.clone()) {
            Ok(mut rec) => {
                if rec.received_ms == 0 {
                    rec.received_ms = now_ms();
                }
                if rec.client.trim().is_empty() {
                    rec.client = "client".to_string();
                }
                match st.traces.append_if_new(rec) {
                    Ok(state) => trace_state = state,
                    Err(e) => {
                        // 追踪写失败不能影响事件上报结果（也不影响对话）。
                        crate::applog::warn("追踪", format!("客户端追踪落盘失败：{e}"));
                        trace_state = "failed";
                    }
                }
            }
            Err(e) => {
                crate::applog::warn("追踪", format!("客户端追踪解析失败：{e}"));
                trace_state = "invalid";
            }
        }
    }
    let received_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let dir = received_event_dir();
    for ev in &batch.events {
        let line = serde_json::json!({
            "received_ms": received_ms,
            "request_id": rid,
            "event": ev,
        });
        append_received_event(&dir, &line.to_string()).map_err(|e| {
            (StatusCode::INTERNAL_SERVER_ERROR, format!("事件落盘失败：{e}"))
        })?;
    }
    crate::applog::info(
        "埋点",
        format!(
            "收到事件批次 {n} 条 落盘={} request_id={rid}",
            dir.join("received-events.jsonl").display()
        ),
    );
    Ok(Json(serde_json::json!({
        "accepted": n,
        "request_id": rid,
        "stored_path": dir.join("received-events.jsonl").display().to_string(),
        "trace": trace_state,
    })))
}

/// 接收客户端**运行日志**批次：逐条追加到 `received-logs.jsonl`。
///
/// 用户硬要求「日志要全部传输到后端」。这里的纪律：
/// * 服务端**不静默成功**：落盘失败就返回 500，客户端会把这一批原样留队补传；
/// * 内容原样保存（客户端已脱敏），后台日志视图直接读这个文件；
/// * 汇总信息（按端 / 级别计数）回给调用方，方便端上自检「传出去没有」。
async fn ingest_logs(
    State(_st): State<ServerState>,
    req: Request<axum::body::Body>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let rid = req
        .extensions()
        .get::<ReqId>()
        .map(|r| r.0.clone())
        .unwrap_or_else(crate::api_contract::new_request_id);
    let body = axum::body::to_bytes(req.into_body(), 8 * 1024 * 1024)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("日志体读取失败：{e}")))?;
    let batch: LogBatch = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("日志体解析失败：{e}")))?;
    let n = batch.logs.len();
    let received_ms = now_ms();
    let dir = received_event_dir();
    let mut by_app: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut by_level: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    for lg in &batch.logs {
        let app = lg
            .get("app")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let level = lg
            .get("level")
            .and_then(|v| v.as_str())
            .unwrap_or("info")
            .to_string();
        *by_app.entry(app).or_insert(0) += 1;
        *by_level.entry(level).or_insert(0) += 1;
        let line = serde_json::json!({
            "received_ms": received_ms,
            "request_id": rid,
            "log": lg,
        });
        append_jsonl(&dir, "received-logs.jsonl", &line.to_string())
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("日志落盘失败：{e}")))?;
    }
    if n > 0 {
        crate::applog::info(
            "日志接收",
            format!(
                "收到运行日志 {n} 条 落盘={} request_id={rid}",
                dir.join("received-logs.jsonl").display()
            ),
        );
    }
    Ok(Json(serde_json::json!({
        "accepted": n,
        "by_app": by_app,
        "by_level": by_level,
        "request_id": rid,
        "stored_path": dir.join("received-logs.jsonl").display().to_string(),
    })))
}

fn err_status(msg: String) -> (StatusCode, String) {
    if msg.contains("不存在") {
        (StatusCode::NOT_FOUND, msg)
    } else {
        (StatusCode::BAD_REQUEST, msg)
    }
}

/// 数据层错误 → HTTP 状态码（400 / 404 / 409 / 500）。
fn store_status(err: sanguai_domain::StoreError) -> (StatusCode, String) {
    let code = StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (code, err.message)
}

/// `/v1/ping` 的查询参数。普通探活不带任何字段；游客端点「退出」时多带
/// `exit_check=1&pwd=…`，走同一条路由做管理员密码旁路校验（不新增路由）。
#[derive(serde::Deserialize, Default)]
struct PingQuery {
    #[serde(default)]
    exit_check: Option<String>,
    #[serde(default)]
    pwd: Option<String>,
}

async fn ping(
    State(st): State<ServerState>,
    Query(q): Query<PingQuery>,
) -> Json<serde_json::Value> {
    let mut body = serde_json::json!({"ok": true, "service": "sanguai-server"});
    // 退出校验是**旁路字段**：不带 exit_check 时回包和以前一模一样（老客户端不受影响）。
    let asked = q
        .exit_check
        .as_deref()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    if asked {
        // 两个密码来源都算「后台定义的密码」：后台管理员密码（管理员可改），
        // 以及部署方在后台配置库里手工写的 exit_password_hash。
        let mut hashes: Vec<String> = Vec::new();
        if let Some(h) = st.admin.password_hash() {
            hashes.push(h);
        }
        let cfg_db = st.admin.db();
        let cfg_hash = cfg_db
            .as_ref()
            .and_then(|db| crate::exit_gate::read_config(db, crate::exit_gate::EXIT_PASSWORD_FIELD));
        if let Some(h) = cfg_hash.clone() {
            hashes.push(h);
        }
        let require_raw = cfg_db
            .as_ref()
            .and_then(|db| crate::exit_gate::read_config(db, crate::exit_gate::EXIT_REQUIRE_FIELD));
        let check = crate::exit_gate::verify_any(
            &hashes,
            require_raw.as_deref(),
            q.pwd.as_deref().unwrap_or(""),
        );
        if let Some(obj) = body.as_object_mut() {
            obj.insert("exit_ok".to_string(), serde_json::json!(check.exit_ok));
            obj.insert("exit_set".to_string(), serde_json::json!(check.exit_set));
            obj.insert(
                "exit_require".to_string(),
                serde_json::json!(check.exit_require),
            );
        }
        // 审计：只记「谁在什么时候试退出、结果」，不记用户输入的明文口令。
        crate::applog::info(
            "窗口",
            format!(
                "退出密码校验 结果={} 已设密码={}",
                if check.exit_ok { "通过" } else { "未通过" },
                check.exit_set
            ),
        );
    }
    Json(body)
}

async fn chat(
    State(st): State<ServerState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ChatRequest>,
) -> Result<Response, (StatusCode, String)> {
    // 全链路追踪：客户端可用 X-Trace-Id 传入（没有就服务端生成），
    // 客户端标识（游客/商家/客服）用 X-Client，缺省按 context 推断。
    let trace_id = headers
        .get("x-trace-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(crate::api_contract::new_request_id);
    let client = headers
        .get("x-client")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match req.context.as_str() {
            "shop" => "merchant".to_string(),
            _ => "visitor".to_string(),
        });
    let message = req.message.trim().to_string();
    if message.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "message 不能为空".to_string()));
    }
    let traces = st.traces.clone();
    // 额度旁路（22 项）：每次提问消耗一次额度；用尽返回确定错误码（402），
    // UI 可直接把 message 弹给用户。额度判断与自增在计费存储的同一把锁里完成。
    //
    // 额度按店记：带 shop_id 的提问只扣这家店的，没带的（游客端不知道店铺）
    // 落到 `UNBOUND_SHOP` 这一格，互不影响。
    let quota_shop = req.shop_id.as_deref().unwrap_or(UNBOUND_SHOP).to_string();
    if let Err(e) = st.billing.consume_one(&quota_shop) {
        if e.code == crate::api_contract::code::QUOTA_EXHAUSTED {
            let q = st.billing.quota(&quota_shop).ok();
            crate::telemetry::track(EventProps::QuotaExhausted(QuotaExhaustedProps {
                plan_id: q.as_ref().map(|v| v.plan_id.clone()).unwrap_or_default(),
                quota_total: q.as_ref().map(|v| v.quota_total).unwrap_or(0),
                quota_used: q.as_ref().map(|v| v.quota_used).unwrap_or(0),
            }));
            // 失败也要留痕：额度用尽是一次「有提问、没调模型」的失败链路。
            let mut rec = crate::trace::TraceRecord::new(&trace_id);
            rec.session_id = req.session_id.clone().unwrap_or_default();
            rec.merchant_id = req.shop_id.clone().unwrap_or_default();
            rec.client = client.clone();
            rec.context = req.context.clone();
            rec.monster = req.monster.clone();
            rec.question = message.clone();
            rec.question_ms = now_ms();
            rec.received_ms = now_ms();
            rec.answer_source = "quota_exhausted".to_string();
            rec.redact = st.traces.config().redact;
            rec.failed = true;
            rec.error = "今天的免费次数用完了".to_string();
            if let Err(e) = traces.append_if_new(rec) {
                crate::applog::warn("追踪", format!("额度失败链路落盘失败：{e}"));
            }
            // 客户端回执随后到，会把这条记录合并成一条更完整的 trace。
            // message 只给人话（「本套餐额度已用尽」），不拼堆栈 / 诊断信息。
            //
            // 注意：`Err((status, 字符串))` 走的是 axum 默认的纯文本响应，
            // 外壳中间件会按状态码补一个通用 code，402 不在 `from_status`
            // 的显式映射里，会被归成 40001。所以这里自己把契约外壳拼好：
            // 状态码 402、`code=40201`，message 仍是给游客看的那句人话
            // （与 `/quota/consume` 返回的错误码一致，只是文案面向游客）。
            let body = serde_json::to_vec(
                &crate::api_contract::Envelope::<serde_json::Value>::err(
                    crate::api_contract::code::QUOTA_EXHAUSTED,
                    "今天的免费次数用完了，明天再来吧",
                    trace_id.as_str(),
                ),
            )
            .unwrap_or_default();
            return Ok((StatusCode::PAYMENT_REQUIRED, axum::body::Body::from(body)).into_response());
        }
        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.message));
    }
    let services = st.services.clone();
    // 服务端也记一条：上下文 / 角色 / 字数 / 原话（不记设备 id 等标识）。
    // 带上 trace_id：后台能把这条日志与同一次提问的追踪串起来。
    // 只在这一行日志前后临时挂上 / 还原，别把这根线程后面的别的请求串上。
    let prev_tid = crate::telemetry::log_trace_id();
    crate::telemetry::set_log_trace_id(&trace_id);
    crate::applog::info(
        "对话",
        format!(
            "收到提问 上下文={} 角色={} 字数={} 内容={}",
            req.context,
            req.monster,
            message.chars().count(),
            message
        ),
    );
    crate::telemetry::set_log_trace_id(&prev_tid);
    // 追踪要用的字段先拷出来（spawn_blocking 会移动 req）。
    let trace_ctx = crate::trace::TraceCtx {
        trace_id: trace_id.clone(),
        session_id: req.session_id.clone().unwrap_or_default(),
        merchant_id: req.shop_id.clone().unwrap_or_default(),
        client: client.clone(),
        context: req.context.clone(),
        monster: req.monster.clone(),
        monster_name: String::new(),
        question: message.clone(),
        question_ms: now_ms(),
        redact: st.traces.config().redact,
    };
    let t0 = std::time::Instant::now();
    let resp = tokio::task::spawn_blocking(move || -> Result<ChatResponse, (StatusCode, String)> {
        // 在这个阻塞线程里开追踪上下文；应用层与网关都不改签名，
        // 网关读线程局部上下文把每次模型调用明细挂在同一 trace 上。
        crate::trace::trace_begin(trace_ctx.clone());
        // 同一线程上写的运行日志（模型调用失败 / 兜底等）也带上这个 trace_id。
        crate::telemetry::set_log_trace_id(&trace_ctx.trace_id);
        let out = run_chat(services, req, message);
        let (ctx, calls) = crate::trace::trace_finish();
        if let Some(ctx) = ctx {
            let (answer, source, ok) = match &out {
                Ok(r) => (r.answer.clone(), r.source.clone(), true),
                Err(_) => (String::new(), "error".to_string(), false),
            };
            let mut rec = crate::trace::build_record(&ctx, calls, &answer, &source);
            rec.timings.server_ms = t0.elapsed().as_millis() as u64;
            if !ok {
                rec.failed = true;
                if let Err((_, msg)) = &out {
                    rec.error = msg.clone();
                }
            }
            // 追踪写失败不能拖垮对话 —— 只记日志。
            // 用「按 trace_id 合并写入」：客户端断网重试会带同一个 X-Trace-Id
            // 再打一次，纯重复不写新行；客户端回执先到、服务端记录后到时，
            // 两边合并成一条（观感 + 模型轨迹都在），后台按 trace_id 一条线看全。
            match traces.append_if_new(rec) {
                Ok(_) => {}
                Err(e) => {
                    // 追踪库自己写不进去：至少让排查人知道「这一段断的是服务端落盘」。
                    // 记一条 error 日志（会随日志回传到后台）＋ 一份旁路落盘，别静默。
                    crate::applog::error("追踪", format!("服务端追踪落盘失败：{e}"));
                    record_store_fault(&ctx, &e);
                }
            }
        }
        // 阻塞线程会被复用：用完清掉，别让这一次提问的 trace_id 串到
        // 同一线程上后面别的任务写的日志里。
        crate::telemetry::set_log_trace_id("");
        out
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("任务失败：{e}")))
    .and_then(|r| r)
    .inspect({
        let tid = trace_id.clone();
        move |r| {
            // 这两个回调跑在 tokio 工作线程上，而且任务可能换线程poll：
            // 先临时挂 trace_id 写日志，写完还原成原来的值（通常是空），
            // 既不丢这一行的 trace_id，也不会串到同线程别的请求上。
            let prev = crate::telemetry::log_trace_id();
            crate::telemetry::set_log_trace_id(&tid);
            crate::applog::info(
                "对话",
                format!(
                    "回答返回 字数={} 来源={} 用时={}ms",
                    r.answer.chars().count(),
                    r.source,
                    t0.elapsed().as_millis()
                ),
            );
            crate::telemetry::set_log_trace_id(&prev);
        }
    })
    .inspect_err({
        let tid = trace_id.clone();
        move |(code, msg)| {
            let prev = crate::telemetry::log_trace_id();
            crate::telemetry::set_log_trace_id(&tid);
            crate::applog::error(
                "对话",
                format!("回答失败 HTTP {}：{}（{}ms）", code.as_u16(), msg, t0.elapsed().as_millis()),
            );
            crate::telemetry::set_log_trace_id(&prev);
        }
    })
    .map(|j| {
        // 把 trace_id 回给客户端：客户端可带在同一次提问的后续事件里，
        // 后台就能按同一个 id 把「客户端 → 服务端 → 模型」串起来。
        let mut r = Json(j).into_response();
        if let Ok(v) = axum::http::HeaderValue::from_str(&trace_id) {
            r.headers_mut().insert("x-trace-id", v);
        }
        r
    });
    resp
}

/// chat 的业务主体（放在独立函数里，便于在 spawn_blocking 内部开/关追踪上下文）。
fn run_chat(
    services: Arc<SanGuaiServices>,
    req: ChatRequest,
    message: String,
) -> Result<ChatResponse, (StatusCode, String)> {
    // 阶段 2：带设备 / 会话标识的请求走会话用例（自动开始或恢复会话）；
    // 不带时保持阶段 1 行为（只记咨询，不建会话），旧客户端零改动。
    let session_aware = req
        .device_id
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || req
            .session_id
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);

    if !session_aware {
        return match req.context.as_str() {
            "shop" => {
                let id = req
                    .shop_id
                    .clone()
                    .ok_or_else(|| (StatusCode::BAD_REQUEST, "shop 上下文需要 shop_id".to_string()))?;
                services.ask_shop(&id, &message).map_err(err_status)
            }
            _ => Ok(services.ask_visitor(&req.monster, &message)),
        };
    }

    // 只给了 session_id 时，用会话里记录的设备 / 店铺 / 小妖补全入参。
    let mut start = SessionStart {
        channel: req.context.clone(),
        device_id: req.device_id.clone().unwrap_or_default(),
        shop_id: req.shop_id.clone(),
        monster: req.monster.clone(),
        device_name: req.device_name.clone().unwrap_or_default(),
    };
    if let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        if let Some(existing) = services.get_session(sid) {
            if start.device_id.trim().is_empty() {
                start.device_id = existing.device_id.clone();
            }
            if start.shop_id.is_none() {
                start.shop_id = existing.shop_id.clone();
            }
            if start.monster.trim().is_empty() {
                start.monster = existing.monster.clone();
            }
            if start.channel.trim().is_empty() {
                start.channel = existing.channel.clone();
            }
        }
    }

    if start.channel == "shop" {
        services
            .ask_shop_session(&start, &message)
            .map_err(store_status)
    } else {
        services
            .ask_visitor_session(&start, &message)
            .map_err(store_status)
    }
}

async fn list_shops(State(st): State<ServerState>) -> Json<Vec<sanguai_domain::ShopSummary>> {
    Json(st.services.list_public_shops())
}

async fn get_shop(
    State(st): State<ServerState>,
    Path(id): Path<String>,
) -> Result<Json<sanguai_domain::Shop>, (StatusCode, String)> {
    st.services.get_shop(&id).map(Json).map_err(err_status)
}

async fn register_shop(
    State(st): State<ServerState>,
    Json(req): Json<RegisterShopRequest>,
) -> Result<Json<sanguai_domain::Shop>, (StatusCode, String)> {
    let new_id = format!("custom-{}", chrono::Local::now().format("%Y%m%d%H%M%S"));
    st.services
        .register_shop(&req, new_id)
        .map(Json)
        .map_err(err_status)
}

async fn add_qa(
    State(st): State<ServerState>,
    Path(id): Path<String>,
    Json(qa): Json<sanguai_domain::QaEntry>,
) -> Result<Json<sanguai_domain::Shop>, (StatusCode, String)> {
    st.services.add_qa(&id, qa).map(Json).map_err(err_status)
}

async fn update_qa(
    State(st): State<ServerState>,
    Path((id, idx)): Path<(String, usize)>,
    Json(qa): Json<sanguai_domain::QaEntry>,
) -> Result<Json<sanguai_domain::Shop>, (StatusCode, String)> {
    st.services
        .update_qa(&id, idx, qa)
        .map(Json)
        .map_err(err_status)
}

async fn delete_qa(
    State(st): State<ServerState>,
    Path((id, idx)): Path<(String, usize)>,
) -> Result<Json<sanguai_domain::Shop>, (StatusCode, String)> {
    st.services
        .delete_qa(&id, idx)
        .map(Json)
        .map_err(err_status)
}

#[derive(serde::Deserialize, Default)]
struct ReportQuery {
    shop_id: Option<String>,
    monster: Option<String>,
    /// 最近 N 天（与 from_ms / to_ms 二选一；默认 7）
    days: Option<i64>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
}

fn to_aggregate(q: &ReportQuery) -> AggregateQuery {
    if q.from_ms.is_some() || q.to_ms.is_some() {
        return AggregateQuery {
            shop_id: q.shop_id.clone(),
            monster: q.monster.clone(),
            from_ms: q.from_ms,
            to_ms: q.to_ms,
        };
    }
    AggregateQuery {
        shop_id: q.shop_id.clone(),
        monster: q.monster.clone(),
        ..AggregateQuery::last_days(q.days.unwrap_or(7), now_ms())
    }
}

/// 追踪库落盘失败时的旁路留痕：一条 `server_store` 分段的记录写进
/// `received-logs.jsonl` 同目录的 `trace-store-faults.jsonl`。
///
/// 为什么不用 TraceStore 自己写：这次失败的正是它。排查人要看得出
/// 「对话回去了，但服务端没把追踪留下来」，不能静默。
fn record_store_fault(ctx: &crate::trace::TraceCtx, err: &str) {
    let dir = received_event_dir();
    let row = serde_json::json!({
        "ts": now_ms(),
        "trace_id": ctx.trace_id,
        "client": ctx.client,
        "context": ctx.context,
        "monster": ctx.monster,
        "merchant_id": ctx.merchant_id,
        "question": ctx.question,
        "fault_stage": "server_store",
        "fault_hint": format!("服务端追踪没写进库：{err}"),
        "error": err,
    });
    if let Err(e) = append_jsonl(&dir, "trace-store-faults.jsonl", &row.to_string()) {
        crate::applog::error("追踪", format!("服务端落盘故障旁路也写不进去：{e}"));
    }
}

fn now_ms() -> i64 {
    sanguai_domain::now_ms()
}

/// 旧接口，保持 `Vec<WeeklyItem>` 响应形状；支持可选的店铺 / 天窗过滤。
async fn weekly(
    State(st): State<ServerState>,
    Query(q): Query<ReportQuery>,
) -> Json<Vec<WeeklyItem>> {
    Json(st.services.weekly_items(&to_aggregate(&q)))
}

/// 阶段 2：完整周报聚合（按店铺 / 时间窗 / 主题 / 每日趋势）。
async fn weekly_aggregate(
    State(st): State<ServerState>,
    Query(q): Query<ReportQuery>,
) -> Json<WeeklyAggregate> {
    Json(st.services.weekly_aggregate(&to_aggregate(&q)))
}

#[derive(serde::Deserialize)]
struct StatsQuery {
    shop_id: Option<String>,
}

async fn stats(State(st): State<ServerState>, Query(q): Query<StatsQuery>) -> Json<StatsToday> {
    Json(st.services.today_stats(q.shop_id.as_deref()))
}

async fn logs_today(
    State(st): State<ServerState>,
) -> Json<Vec<sanguai_domain::ConsultationRecord>> {
    Json(st.services.today_logs())
}

#[derive(serde::Deserialize, Default)]
struct LogQuery {
    shop_id: Option<String>,
    monster: Option<String>,
    context: Option<String>,
    device_id: Option<String>,
    session_id: Option<String>,
    topic: Option<String>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: Option<usize>,
    offset: Option<usize>,
}

impl From<LogQuery> for ConsultationQuery {
    fn from(q: LogQuery) -> Self {
        Self {
            shop_id: q.shop_id,
            monster: q.monster,
            context: q.context,
            device_id: q.device_id,
            session_id: q.session_id,
            topic: q.topic,
            from_ms: q.from_ms,
            to_ms: q.to_ms,
            limit: q.limit,
            offset: q.offset,
        }
    }
}

async fn logs_query(
    State(st): State<ServerState>,
    Query(q): Query<LogQuery>,
) -> Json<Vec<sanguai_domain::ConsultationRecord>> {
    Json(st.services.query_consultations(&q.into()))
}

#[derive(serde::Deserialize)]
struct SessionListQuery {
    channel: Option<String>,
    shop_id: Option<String>,
    device_id: Option<String>,
    monster: Option<String>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: Option<usize>,
}

impl From<SessionListQuery> for sanguai_domain::SessionQuery {
    fn from(q: SessionListQuery) -> Self {
        Self {
            channel: q.channel,
            shop_id: q.shop_id,
            device_id: q.device_id,
            monster: q.monster,
            from_ms: q.from_ms,
            to_ms: q.to_ms,
            limit: q.limit,
        }
    }
}

async fn start_session(
    State(st): State<ServerState>,
    Json(start): Json<SessionStart>,
) -> Result<Json<sanguai_domain::ChatSession>, (StatusCode, String)> {
    st.services.start_session(&start).map(Json).map_err(store_status)
}

async fn list_sessions(
    State(st): State<ServerState>,
    Query(q): Query<SessionListQuery>,
) -> Result<Json<Vec<sanguai_domain::ChatSession>>, (StatusCode, String)> {
    st.services.list_sessions(&q.into()).map(Json).map_err(store_status)
}

async fn get_session(
    State(st): State<ServerState>,
    Path(id): Path<String>,
) -> Result<Json<sanguai_domain::ChatSession>, (StatusCode, String)> {
    st.services
        .get_session(&id)
        .map(Json)
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("会话不存在：{id}")))
}

async fn close_session(
    State(st): State<ServerState>,
    Path(id): Path<String>,
) -> Result<Json<sanguai_domain::ChatSession>, (StatusCode, String)> {
    st.services.close_session(&id).map(Json).map_err(store_status)
}

async fn register_device(
    State(st): State<ServerState>,
    Json(reg): Json<DeviceRegistration>,
) -> Result<Json<sanguai_domain::DeviceProfile>, (StatusCode, String)> {
    st.services.register_device(&reg).map(Json).map_err(store_status)
}

async fn list_devices(State(st): State<ServerState>) -> Json<Vec<sanguai_domain::DeviceProfile>> {
    Json(st.services.list_devices())
}

/// 自动发现数据（UDP 发现服务由阶段 1 提供，这里给 HTTP 等价视图）：
/// 后台实例 id + 本后台的店铺标识列表。
async fn discovery_info(State(st): State<ServerState>) -> Json<sanguai_domain::DiscoveryInfo> {
    Json(sanguai_domain::DiscoveryInfo {
        server_id: st.services.server_id(),
        shops: st.services.shop_identities(),
    })
}

async fn storage_info(
    State(st): State<ServerState>,
) -> Result<Json<SchemaInfo>, (StatusCode, String)> {
    st.services.schema_info().map(Json).map_err(store_status)
}

// ================= 客服上下文（16~21 项） =================

/// 统一把 [`ApiError`] 转成「HTTP 状态 + 统一外壳」的响应。
/// 后台管理路由（`admin_api`）在同一个 crate 里复用。
pub(crate) fn api_err(e: ApiError) -> Response {
    let rid = new_request_id();
    let status =
        StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = axum::body::Body::from(serde_json::to_vec(&e.to_envelope(&rid)).unwrap_or_default());
    (status, body).into_response()
}

/// 客服 token 取法：`X-Support-Token` 优先，其次 `Authorization: Bearer <token>`。
pub(crate) fn support_token(req: &Request<axum::body::Body>) -> String {
    if let Some(v) = req
        .headers()
        .get("x-support-token")
        .and_then(|v| v.to_str().ok())
    {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    if let Some(v) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(rest) = v.trim().strip_prefix("Bearer ") {
            return rest.trim().to_string();
        }
    }
    String::new()
}

/// 客服鉴权中间件（只挂在客服 / 计费管理路由上）：
/// 校验不通过 → 401 + [`crate::api_contract::code::SUPPORT_TOKEN_INVALID`]。
async fn support_auth(
    State(st): State<ServerState>,
    req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let token = support_token(&req);
    match st.support.verify_token(&token) {
        Ok(username) => {
            // 把当前客服用户名塞进请求扩展，处理器直接取，不重复解析 token。
            let mut req = req;
            req.extensions_mut().insert(SupportCaller(username));
            next.run(req).await
        }
        Err(e) => api_err(e),
    }
}

/// 当前请求的客服身份（中间件写入）。
#[derive(Clone)]
struct SupportCaller(String);

async fn support_login(
    State(st): State<ServerState>,
    Json(req): Json<SupportLoginRequest>,
) -> Response {
    match st.support.login(&req) {
        Ok(resp) => {
            crate::telemetry::track(EventProps::SupportLogin(SupportLoginProps {
                site: "support".to_string(),
                outcome: "ok".to_string(),
            }));
            Json(resp).into_response()
        }
        Err(e) => {
            crate::telemetry::track(EventProps::SupportLogin(SupportLoginProps {
                site: "support".to_string(),
                outcome: "failed".to_string(),
            }));
            // 登录失败**不进 applog**（日志里不碰密码，连用户名都不写，避免被当成账号枚举线索）。
            //
            // 必须是统一外壳：之前这里返回 `(StatusCode, String)`，文本被外壳中间件
            // 当成「非 JSON 旧端点错误」按 HTTP 状态反推 code，401 一律变成 40101，
            // 把 `SUPPORT_LOGIN_FAILED(40102)` 吞掉了。改走 [`api_err`] 后
            // 状态 / code / message 与其余客服端点完全一致。
            api_err(e)
        }
    }
}

async fn support_pending(
    State(st): State<ServerState>,
) -> Result<Json<Vec<crate::api_contract::SupportPendingItem>>, (StatusCode, String)> {
    // 回收：接单客服离线 / 超时的先退回队列，保证列表不是死的。
    let reaped = st.support.reap_offline(now_ms());
    for id in &reaped {
        crate::telemetry::track(EventProps::SupportSessionRequeued(
            SupportSessionRequeuedProps {
                session_id: id.clone(),
                reason: "offline".to_string(),
            },
        ));
    }
    let mut names = std::collections::HashMap::new();
    for s in st.services.list_public_shops() {
        names.insert(s.id.clone(), s.name.clone());
    }
    st.support
        .pending(&names)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.message))
}

async fn support_claim(
    State(st): State<ServerState>,
    req: Request<axum::body::Body>,
) -> Response {
    let caller = req
        .extensions()
        .get::<SupportCaller>()
        .map(|c| c.0.clone())
        .unwrap_or_default();
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return api_err(ApiError::bad_request(
                crate::api_contract::code::BAD_REQUEST,
                "请求体读取失败",
            ))
        }
    };
    let parsed: SupportClaimRequest = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return api_err(ApiError::bad_request(
                crate::api_contract::code::BAD_REQUEST,
                "请求体必须是 {session_id}",
            ))
        }
    };
    match st.support.claim(&parsed.session_id, &caller) {
        Ok(v) => {
            let ts = now_ms();
            crate::telemetry::track_in_session(
                EventProps::HandoffAccepted(HandoffAcceptedProps {
                    ticket_id: v.ticket_id.clone(),
                    shop_id: v.shop_id.clone(),
                    session_id: v.session_id.clone(),
                    ts,
                }),
                &v.session_id,
                ts,
            );
            Json(v).into_response()
        }
        Err(e) => api_err(e),
    }
}

async fn support_reply(
    State(st): State<ServerState>,
    Path(session_id): Path<String>,
    req: Request<axum::body::Body>,
) -> Response {
    let caller = req
        .extensions()
        .get::<SupportCaller>()
        .map(|c| c.0.clone())
        .unwrap_or_default();
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return api_err(ApiError::bad_request(
                crate::api_contract::code::BAD_REQUEST,
                "请求体读取失败",
            ))
        }
    };
    let parsed: SupportReplyRequest = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return api_err(ApiError::bad_request(
                crate::api_contract::code::BAD_REQUEST,
                "请求体必须是 {text}",
            ))
        }
    };
    match st.support.reply(&session_id, &caller, &parsed.text) {
        Ok(r) => {
            let ts = now_ms();
            crate::telemetry::track_in_session(
                EventProps::SupportReplySent(SupportReplySentProps {
                    session_id: session_id.clone(),
                    length: r.text.chars().count() as u64,
                    ts,
                }),
                &session_id,
                ts,
            );
            Json(r).into_response()
        }
        Err(e) => api_err(e),
    }
}

async fn support_close(
    State(st): State<ServerState>,
    Path(session_id): Path<String>,
    req: Request<axum::body::Body>,
) -> Response {
    let caller = req
        .extensions()
        .get::<SupportCaller>()
        .map(|c| c.0.clone())
        .unwrap_or_default();
    match st.support.close_by_support(&session_id, &caller) {
        Ok(v) => Json(v).into_response(),
        Err(e) => api_err(e),
    }
}

/// 客服端会话详情：`GET /v1/support/{session_id}`（需要客服 token）。
async fn support_conversation(
    State(st): State<ServerState>,
    Path(session_id): Path<String>,
) -> Response {
    match st.support.conversation(&session_id) {
        Ok(v) => Json(v).into_response(),
        Err(e) => api_err(e),
    }
}

async fn support_mine(
    State(st): State<ServerState>,
    req: Request<axum::body::Body>,
) -> Response {
    let caller = req
        .extensions()
        .get::<SupportCaller>()
        .map(|c| c.0.clone())
        .unwrap_or_default();
    match st.support.my_sessions(&caller) {
        Ok(v) => Json(v).into_response(),
        Err(e) => api_err(e),
    }
}

/// 游客端轮询人工回复：`GET /v1/visitor/messages?session_key=..&after=0`。
async fn visitor_messages(
    State(st): State<ServerState>,
    Query(q): Query<VisitorMsgQuery>,
) -> Response {
    let key = q.session_key.trim();
    if key.is_empty() {
        return api_err(ApiError::bad_request(
            crate::api_contract::code::BAD_REQUEST,
            "需要 session_key",
        ));
    }
    match st.support.visitor_messages(key, q.after.unwrap_or(0)) {
        Ok((state, messages, next_after)) => Json(VisitorMessagesResponse {
            session_id: key.to_string(),
            state: state.as_str().to_string(),
            messages,
            next_after,
        })
        .into_response(),
        Err(e) => api_err(e),
    }
}

#[derive(serde::Deserialize, Default)]
struct VisitorMsgQuery {
    session_key: String,
    after: Option<u64>,
}

// ================= 计费上下文（22~26 项） =================

async fn plans_list(
    State(st): State<ServerState>,
    Query(q): Query<QuotaQuery>,
) -> Json<Vec<crate::api_contract::PlanView>> {
    Json(st.billing.all_plans(q.shop_id.as_deref().unwrap_or(UNBOUND_SHOP)))
}

/// 额度接口的店铺参数：带 `?shop_id=` 就看这家店的额度，不带按未绑定归账。
#[derive(serde::Deserialize)]
struct QuotaQuery {
    #[serde(default)]
    shop_id: Option<String>,
}

/// `/v1/quota`：同一路径，按调用身份给不同视图。
///
/// * 只有 `X-App-Token`（游客端 / 商家端）→ 只回 `{remaining}`（`VisitorQuotaView`）；
/// * 带客服 token（管理端）→ 完整的 `QuotaView`（含套餐标识与内部计数）。
///
/// 这样游客端「能调用的接口」里根本没有拿到内部计数的路径，而不是靠界面上不显示。
///
/// 额度按店算：`?shop_id=` 缺省就是未绑定那一格。游客端界面问的是「今天还能问几次」，
/// 不带店铺时看的就是它自己的那格。
async fn quota_get(
    State(st): State<ServerState>,
    Query(q): Query<QuotaQuery>,
    req: Request<axum::body::Body>,
) -> Response {
    let is_admin = st.support.verify_token(&support_token(&req)).is_ok();
    let shop = q.shop_id.as_deref().unwrap_or(UNBOUND_SHOP);
    match st.billing.quota(shop) {
        Ok(q) if is_admin => Json(q).into_response(),
        Ok(q) => Json(crate::api_contract::VisitorQuotaView::from(&q)).into_response(),
        Err(e) => api_err(e),
    }
}

/// 消耗一次额度（真实业务里由「产生一次付费能力调用」触发；演示里给显式入口）。
async fn quota_consume(State(st): State<ServerState>, Query(q): Query<QuotaQuery>) -> Response {
    let shop = q.shop_id.as_deref().unwrap_or(UNBOUND_SHOP);
    match st.billing.consume_one(shop) {
        Ok(q) => Json(q).into_response(),
        Err(e) => {
            if e.code == crate::api_contract::code::QUOTA_EXHAUSTED {
                let q = st.billing.quota(shop).ok();
                crate::telemetry::track(EventProps::QuotaExhausted(QuotaExhaustedProps {
                    plan_id: q.as_ref().map(|v| v.plan_id.clone()).unwrap_or_default(),
                    quota_total: q.as_ref().map(|v| v.quota_total).unwrap_or(0),
                    quota_used: q.as_ref().map(|v| v.quota_used).unwrap_or(0),
                }));
            }
            api_err(e)
        }
    }
}

/// 游客端错误文案：只回一句人话。
///
/// 外壳仍是 `{code,message,data,request_id}`（由 envelope 统一包），但游客界面
/// 不该出现 `code=40201`、堆栈、内部诊断信息，所以这里不给 message 拼接码值。
#[allow(dead_code)]
fn visitor_err(e: ApiError) -> Response {
    let msg = if e.code == crate::api_contract::code::QUOTA_EXHAUSTED {
        "今天的免费次数用完了，明天再来吧".to_string()
    } else {
        "刚刚没连上小妖，稍后再试".to_string()
    };
    (StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), msg).into_response()
}

async fn create_order(
    State(st): State<ServerState>,
    Json(req): Json<CreateOrderRequest>,
) -> Response {
    match st.billing.create_order(&req.plan_id, req.amount_cents) {
        Ok(o) => {
            crate::telemetry::track(EventProps::OrderCreated(OrderCreatedProps {
                order_id: o.order_id.clone(),
                plan_id: o.plan_id.clone(),
                amount_cents: o.amount_cents,
            }));
            Json(o).into_response()
        }
        Err(e) => api_err(e),
    }
}

async fn get_order(State(st): State<ServerState>, Path(id): Path<String>) -> Response {
    match st.billing.order(&id) {
        Ok(o) => Json(o).into_response(),
        Err(e) => api_err(e),
    }
}

async fn mock_pay(State(st): State<ServerState>, Path(id): Path<String>) -> Response {
    match st.billing.mock_pay(&id) {
        Ok((o, credited)) => {
            crate::telemetry::track(EventProps::OrderPaid(OrderPaidProps {
                order_id: o.order_id.clone(),
                plan_id: o.plan_id.clone(),
                amount_cents: o.amount_cents,
                channel: "mock".to_string(),
                credited,
            }));
            Json(o).into_response()
        }
        Err(e) => {
            crate::telemetry::track(EventProps::OrderFailed(OrderFailedProps {
                order_id: id.clone(),
                reason: "illegal_state".to_string(),
                code: e.code,
            }));
            api_err(e)
        }
    }
}

async fn mock_fail(State(st): State<ServerState>, Path(id): Path<String>) -> Response {
    match st.billing.mock_fail(&id) {
        Ok(o) => {
            crate::telemetry::track(EventProps::OrderFailed(OrderFailedProps {
                order_id: id.clone(),
                reason: "mock_fail".to_string(),
                code: 0,
            }));
            Json(o).into_response()
        }
        Err(e) => api_err(e),
    }
}

async fn cancel_order(State(st): State<ServerState>, Path(id): Path<String>) -> Response {
    match st.billing.cancel(&id) {
        Ok(o) => Json(o).into_response(),
        Err(e) => api_err(e),
    }
}

async fn change_plan(State(st): State<ServerState>, Json(req): Json<PlanChangeRequest>) -> Response {
    let from = st.billing.quota(UNBOUND_SHOP).map(|q| q.plan_id).unwrap_or_default();
    match st.billing.change_plan(&req.plan_id) {
        Ok(p) => {
            crate::telemetry::track(EventProps::PlanChanged(PlanChangedProps {
                from_plan: from,
                to_plan: p.plan_id.clone(),
            }));
            Json(p).into_response()
        }
        Err(e) => api_err(e),
    }
}

/// 业务路由（相对路径）：同一份路由同时挂 `/v1` 与 `/api` 两个前缀。
fn business_routes() -> Router<ServerState> {
    Router::new()
        .route("/ping", get(ping))
        .route("/chat", post(chat))
        .route("/shops", get(list_shops).post(register_shop))
        .route("/shops/:id", get(get_shop))
        .route("/shops/:id/qa", post(add_qa))
        .route("/shops/:id/qa/:idx", axum::routing::put(update_qa).delete(delete_qa))
        .route("/report/weekly", get(weekly))
        .route("/report/aggregate", get(weekly_aggregate))
        .route("/stats/today", get(stats))
        .route("/logs/today", get(logs_today))
        .route("/logs/query", get(logs_query))
        .route("/sessions", get(list_sessions).post(start_session))
        .route(
            "/sessions/:id",
            get(get_session).delete(delete_session_router_close),
        )
        .route("/devices", get(list_devices).post(register_device))
        .route("/discovery/info", get(discovery_info))
        .route("/storage/info", get(storage_info))
        .route("/handoffs", get(list_handoffs).post(request_handoff))
        .route("/handoffs/accept", post(accept_handoff))
        .route("/events", post(ingest_events))
        // 运行日志全量回传（客户端 -> 后台），落盘 received-logs.jsonl。
        .route("/logs", post(ingest_logs))
        // ---- 客服（16~21 项）：登录 / 游客转人工 / 游客轮询 ----
        .route("/support/login", post(support_login))
        // ---- 后台总控制端登录（同吃 X-App-Token；换管理员 token 后再调 /admin/*） ----
        .route("/admin/login", post(crate::admin_api::admin_login))
        .route("/support/request", post(support_request_handler))
        .route("/visitor/messages", get(visitor_messages))
        // ---- 额度（22 项）：游客端 / 商家端都走这一条，按调用身份返回不同视图 ----
        //     同一个路径绝不把套餐标识、总额度、已用计数下发给游客。
        .route("/quota", get(quota_get))
        // ---- 商家上下文（旁路）：单商家自营，全部按 shop_id 取本店数据 ----
        //     不带客服 token：商家不是客服，不排队、不抢单，只看自己这一家。
        .route("/merchant/quota", get(merchant_quota))
        .route(
            "/merchant/shops/:shop_id/monster",
            get(merchant_monster_get).put(merchant_monster_put),
        )
        .route(
            "/merchant/shops/:shop_id/session",
            get(merchant_session_get).post(merchant_session_open),
        )
        .route(
            "/merchant/shops/:shop_id/reply",
            post(merchant_session_reply),
        )
        .route(
            "/merchant/shops/:shop_id/auto-replies",
            get(merchant_auto_replies),
        )
}

/// 计费管理路由（套餐列表 / 额度消耗 / 下单 / 模拟支付）。
///
/// **必须带客服 token**（挂在 [`support_admin_routes`] 下）：
/// 这些是管理动作，游客端没有调用面，商家端也没有 —— 与「界面不显示」无关。
fn billing_admin_routes() -> Router<ServerState> {
    Router::new()
        .route("/plans", get(plans_list))
        .route("/quota/consume", post(quota_consume))
        .route("/billing/plan", post(change_plan))
        .route("/billing/orders", post(create_order))
        .route("/billing/orders/:id", get(get_order))
        .route("/billing/orders/:id/mock-pay", post(mock_pay))
        .route("/billing/orders/:id/mock-fail", post(mock_fail))
        .route("/billing/orders/:id/cancel", post(cancel_order))
}

/// 客服管理路由（**必须带客服 token**，由 [`support_auth`] 中间件把关）。
fn support_admin_routes() -> Router<ServerState> {
    Router::new()
        .route("/support/pending", get(support_pending))
        .route("/support/mine", get(support_mine))
        .route("/support/claim", post(support_claim))
        .route("/support/:session_id", get(support_conversation))
        .route("/support/:session_id/reply", post(support_reply))
        .route("/support/:session_id/close", post(support_close))
        .merge(billing_admin_routes())
}

/// 游客/商家转人工：`bot → waiting_human`（走状态机，非法迁移给确定错误码）。
async fn support_request_handler(
    State(st): State<ServerState>,
    Json(req): Json<crate::api_contract::SupportHandoffRequest>,
) -> Response {
    let key = req.session_key.trim().to_string();
    if key.is_empty() {
        return api_err(ApiError::bad_request(
            crate::api_contract::code::BAD_REQUEST,
            "转人工需要 session_key",
        ));
    }
    match st.support.request_human(
        &key,
        req.shop_id.as_deref().unwrap_or(""),
        &req.visitor_pseudo,
        &req.message,
    ) {
        Ok(v) => {
            // 漏斗串联：顶层 session_id 用游客端的会话键，ts 用客户端点「转人工」的时刻。
            let ts = req.client_ts.unwrap_or_else(now_ms);
            crate::telemetry::track_in_session(
                EventProps::HandoffToHumanRequested(HandoffToHumanRequestedProps {
                    role: req.channel.unwrap_or_else(|| "visitor".to_string()),
                    shop_id: v.shop_id.clone(),
                    session_id: v.session_id.clone(),
                    ts,
                }),
                &v.session_id,
                ts,
            );
            Json(v).into_response()
        }
        Err(e) => api_err(e),
    }
}

// ================= 商家上下文（旁路挂接） =================

/// 商家端顶部额度：套餐名 + 剩余 / 已用 / 总额。
///
/// 与游客那条 `/quota` 不同：这里给商家看完整套餐信息（这家店自己的账）。
/// 额度按店记，所以必须带 `?shop_id=`；缺省按未绑定那一格。
/// 数据全部来自服务端 `BillingStore`，前端不硬编码任何数字。
async fn merchant_quota(State(st): State<ServerState>, Query(q): Query<QuotaQuery>) -> Response {
    let shop = q.shop_id.as_deref().unwrap_or(UNBOUND_SHOP);
    match (st.billing.plan_view(shop), st.billing.quota(shop)) {
        (Ok(p), Ok(q)) => Json(MerchantQuotaView {
            plan_id: p.plan_id,
            plan_name: p.name,
            quota_total: q.quota_total,
            quota_used: q.quota_used,
            quota_remaining: q.quota_remaining,
        })
        .into_response(),
        (Err(e), _) | (_, Err(e)) => api_err(e),
    }
}

/// 后台改了人格名字时，小妖 id 不变，显示名要跟着变。
fn monster_display(st: &ServerState, id: &str) -> String {
    st.admin
        .persona(id)
        .map(|p| p.name)
        .unwrap_or_else(|| sanguai_domain::monster_by_id(id).name.to_string())
}

/// 小妖候选：后台人格表为真源（id + 名字），没有配置时退回内置三只。
fn monster_options(st: &ServerState) -> Vec<crate::api_contract::MerchantOption> {
    let personas = st.admin.personas();
    if personas.is_empty() {
        return sanguai_domain::monsters()
            .into_iter()
            .map(|m| crate::api_contract::MerchantOption {
                id: m.id.to_string(),
                name: m.name.to_string(),
            })
            .collect();
    }
    personas
        .into_iter()
        .filter(|p| p.enabled)
        .map(|p| crate::api_contract::MerchantOption {
            id: p.id,
            name: p.name,
        })
        .collect()
}

/// 本店小妖配置：读回当前值班小妖 + 全量候选。
async fn merchant_monster_get(
    State(st): State<ServerState>,
    Path(shop_id): Path<String>,
) -> Response {
    match st.services.get_shop(&shop_id) {
        Ok(shop) => {
            let current = st
                .merchant
                .monster_of(&shop_id)
                .unwrap_or_else(|| shop.monster.clone());
            let name = monster_display(&st, &current);
            let options = monster_options(&st);
            Json(crate::api_contract::MerchantMonsterView {
                shop_id,
                monster: current,
                monster_name: name,
                options,
            })
            .into_response()
        }
        Err(msg) => api_err(ApiError::not_found(
            crate::api_contract::code::NOT_FOUND,
            msg,
        )),
    }
}

/// 本店换小妖：写回后台店铺聚合（游客自动回复人设随之切换）。
async fn merchant_monster_put(
    State(st): State<ServerState>,
    Path(shop_id): Path<String>,
    Json(req): Json<MonsterSelectRequest>,
) -> Response {
    match st.services.switch_monster(&shop_id, req.monster.trim()) {
        Ok(shop) => {
            let _ = st.merchant.set_monster(&shop_id, &shop.monster);
            crate::applog::info(
                "商家",
                format!("店铺 {shop_id} 值班小妖切到 {}（已写回后台）", shop.monster),
            );
            let current = shop.monster.clone();
            let options = sanguai_domain::monsters()
                .into_iter()
                .map(|m| crate::api_contract::MonsterOption {
                    id: m.id.to_string(),
                    name: m.name.to_string(),
                })
                .collect();
            Json(crate::api_contract::MerchantMonsterView {
                shop_id,
                monster_name: sanguai_domain::monster_by_id(&current).name.to_string(),
                monster: current,
                options,
            })
            .into_response()
        }
        Err(msg) => api_err(ApiError::bad_request(
            crate::api_contract::code::BAD_REQUEST,
            msg,
        )),
    }
}

/// 本店会话键：`shop-{shop_id}`。一条店一条会话，不排队、不接别人。
fn merchant_session_key(shop_id: &str) -> String {
    format!("shop-{shop_id}")
}

fn merchant_session_view(
    st: &ServerState,
    shop_id: &str,
    session_id: &str,
) -> Result<MerchantSessionView, ApiError> {
    match st.support.conversation(session_id) {
        Ok(c) => Ok(MerchantSessionView {
            session_id: c.session_id,
            shop_id: c.shop_id,
            state: c.state,
            updated_ms: 0,
            replies: c.replies,
            next_after: c.next_after,
            last_message_summary: c.visitor_summary,
        }),
        // 还没开过会话：返回一个「未开始」的 bot 视图，而不是 404。
        Err(e) if e.code == crate::api_contract::code::SUPPORT_SESSION_NOT_FOUND => {
            Ok(MerchantSessionView {
                session_id: session_id.to_string(),
                shop_id: shop_id.to_string(),
                state: "bot".to_string(),
                updated_ms: 0,
                replies: Vec::new(),
                next_after: 0,
                last_message_summary: String::new(),
            })
        }
        Err(e) => Err(e),
    }
}

/// 本店当前会话状态（自动回复中 / 转人工中 / 人工回复中）。
async fn merchant_session_get(
    State(st): State<ServerState>,
    Path(shop_id): Path<String>,
) -> Response {
    let session_id = merchant_session_key(&shop_id);
    match merchant_session_view(&st, &shop_id, &session_id) {
        Ok(v) => Json(v).into_response(),
        Err(e) => api_err(e),
    }
}

/// 商家点「转人工」：`bot → waiting_human`（复用客服同一套状态机）。
async fn merchant_session_open(
    State(st): State<ServerState>,
    Path(shop_id): Path<String>,
    Json(req): Json<MerchantHandoffRequest>,
) -> Response {
    let session_id = merchant_session_key(&shop_id);
    let pseudo = format!("merchant:{shop_id}");
    match st
        .support
        .request_human(&session_id, &shop_id, &pseudo, &req.message)
    {
        Ok(_) => {
            let _ = st.merchant.set_active_session(&shop_id, &session_id);
            crate::applog::info(
                "商家",
                format!("店铺 {shop_id} 点转人工 → 后台会话 {session_id} 进入 waiting_human"),
            );
            match merchant_session_view(&st, &shop_id, &session_id) {
                Ok(v) => Json(v).into_response(),
                Err(e) => api_err(e),
            }
        }
        Err(e) => api_err(e),
    }
}

/// 商家回复：`waiting_human → human`（首次回复即接单），之后 `human → human` 追加。
async fn merchant_session_reply(
    State(st): State<ServerState>,
    Path(shop_id): Path<String>,
    Json(req): Json<MerchantReplyRequest>,
) -> Response {
    let session_id = merchant_session_key(&shop_id);
    let owner = format!("merchant:{shop_id}");
    let text = req.text.trim();
    if text.is_empty() {
        return api_err(ApiError::bad_request(
            crate::api_contract::code::BAD_REQUEST,
            "回复内容不能为空",
        ));
    }
    // 第一次人工回复 = 自动接单（waiting_human → human）。
    if let Some(view) = st.support.session_view(&session_id) {
        if view.state == "waiting_human" {
            let _ = st.support.claim(&session_id, &owner);
        }
    }
    match st.support.reply(&session_id, &owner, text) {
        Ok(_) => {
            let _ = st.merchant.set_active_session(&shop_id, &session_id);
            crate::applog::info(
                "商家",
                format!(
                    "店铺 {shop_id} 人工回复会话 {session_id} 字数={}",
                    text.chars().count()
                ),
            );
            match merchant_session_view(&st, &shop_id, &session_id) {
                Ok(v) => Json(v).into_response(),
                Err(e) => api_err(e),
            }
        }
        Err(e) => api_err(e),
    }
}

#[derive(serde::Deserialize)]
struct MerchantAutoReplyQuery {
    #[serde(default)]
    limit: Option<usize>,
}

/// 本店自动回复记录：该店铺被问过的问题 + 小妖答的原文（来自咨询日志，
/// 不分游客问还是商家自测问——本店的自动回复都该被商家看到）。
async fn merchant_auto_replies(
    State(st): State<ServerState>,
    Path(shop_id): Path<String>,
    Query(q): Query<MerchantAutoReplyQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    // 不按 context 过滤：凡是挂在本店的咨询（游客问 / 商家自测问）都是
    // 小妖给出的自动回复，商家都该看得见。
    let cq = ConsultationQuery {
        shop_id: Some(shop_id),
        limit: Some(limit),
        ..Default::default()
    };
    Json(st.services.query_consultations(&cq)).into_response()
}

pub fn router(services: Arc<SanGuaiServices>) -> Router {
    router_with_state(ServerState {
        services,
        handoffs: Arc::new(crate::support::HandoffQueue::new()),
        support: Arc::new(SupportStore::demo()),
        billing: Arc::new(BillingStore::demo()),
        merchant: Arc::new(MerchantStore::demo()),
        admin: crate::platform_admin::PlatformAdmin::demo(),
        traces: crate::trace::TraceStore::with_dir(crate::db_path("traces")),
    })
}

/// 真实部署：存储全部由调用方持有（界面也要读写同一个计费 / 后台配置实例）。
pub fn router_with_stores_and_admin(
    services: Arc<SanGuaiServices>,
    support: Arc<SupportStore>,
    billing: Arc<BillingStore>,
    merchant: Arc<MerchantStore>,
    admin: Arc<crate::platform_admin::PlatformAdmin>,
) -> Router {
    // 用后台配置里的目录 / 容量 / 保留天数开追踪存储（不写死路径）。
    let traces = crate::trace::TraceStore::open(admin.traces());
    router_with_stores_admin_traces(services, support, billing, merchant, admin, traces)
}

/// 同 [`router_with_stores_and_admin`]，但追踪存储由调用方传入
/// （后台界面也要读同一份追踪数据，所以必须共用同一个实例）。
pub fn router_with_stores_admin_traces(
    services: Arc<SanGuaiServices>,
    support: Arc<SupportStore>,
    billing: Arc<BillingStore>,
    merchant: Arc<MerchantStore>,
    admin: Arc<crate::platform_admin::PlatformAdmin>,
    traces: Arc<crate::trace::TraceStore>,
) -> Router {
    router_full(
        services,
        support,
        billing,
        merchant,
        Arc::new(crate::support::HandoffQueue::new()),
        admin,
        traces,
    )
}

/// 全量注入：客服 / 计费 / 商家 / 工单队列 / 后台 / 追踪全部由调用方持有。
///
/// 服务端重启后要读回同一份数据（客服登录态、会话状态机、额度、工单），
/// 这些实例必须由 `server/src/main.rs` 从**同一个 sled 库**构造后传进来。
pub fn router_full(
    services: Arc<SanGuaiServices>,
    support: Arc<SupportStore>,
    billing: Arc<BillingStore>,
    merchant: Arc<MerchantStore>,
    handoffs: Arc<crate::support::HandoffQueue>,
    admin: Arc<crate::platform_admin::PlatformAdmin>,
    traces: Arc<crate::trace::TraceStore>,
) -> Router {
    router_with_state(ServerState {
        services,
        handoffs,
        support,
        billing,
        merchant,
        admin,
        traces,
    })
}

/// 自定义客服账号 / 套餐（真实部署或测试用）；其余保持默认。
pub fn router_with_stores(
    services: Arc<SanGuaiServices>,
    support: Arc<SupportStore>,
    billing: Arc<BillingStore>,
) -> Router {
    router_with_state(ServerState {
        services,
        handoffs: Arc::new(crate::support::HandoffQueue::new()),
        support,
        billing,
        merchant: Arc::new(MerchantStore::demo()),
        admin: crate::platform_admin::PlatformAdmin::demo(),
        traces: crate::trace::TraceStore::with_dir(crate::db_path("traces")),
    })
}

/// 用调用方给定的状态建路由（测试 / 已有状态复用）。
pub fn router_with_state(state: ServerState) -> Router {
    // 客服管理路由：先过应用 token，再过客服 token（两层独立）。
    let support_protected = Router::new()
        .nest("/v1", support_admin_routes())
        .nest("/api", support_admin_routes())
        .layer(middleware::from_fn_with_state(state.clone(), support_auth));
    // 后台管理路由：管理员 token 或客服 token 均可。
    let admin_protected = Router::new()
        .nest("/v1", crate::admin_api::admin_routes())
        .nest("/api", crate::admin_api::admin_routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::admin_api::admin_or_support_auth,
        ));
    let protected = Router::new()
        .nest("/v1", business_routes())
        .nest("/api", business_routes())
        .merge(support_protected)
        .merge(admin_protected)
        .layer(middleware::from_fn_with_state(state.clone(), auth));
    Router::new()
        .route("/healthz", get(healthz))
        .merge(protected)
        .layer(middleware::from_fn(envelope))
        .with_state(state)
}

/// `DELETE /api/sessions/:id` 关闭会话（单独命名避免与 `delete` 导入混淆）。
async fn delete_session_router_close(
    state: State<ServerState>,
    path: Path<String>,
) -> Result<Json<sanguai_domain::ChatSession>, (StatusCode, String)> {
    close_session(state, path).await
}

/// 端口配置（唯一默认值来源）：默认端口见 [`crate::SERVER_PORT`]，
/// 可用环境变量 `SANGUAI_PORT` 覆盖（纯数字才认）。所有「默认地址」都从这里算，
/// 不在界面 / 文档里再写死一份。
pub fn resolve_port() -> u16 {
    std::env::var("SANGUAI_PORT")
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| *p != 0)
        .unwrap_or(crate::SERVER_PORT)
}

/// 监听地址：`0.0.0.0:<resolve_port()>`。
pub fn resolve_addr() -> String {
    format!("0.0.0.0:{}", resolve_port())
}

pub async fn serve(
    services: Arc<SanGuaiServices>,
    addr: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    serve_with_shutdown_hook(services, addr, Arc::new(NoopShutdown)).await
}

/// 调用方自带 router 的版本：界面 / 测试要在同一进程里共享计费、后台配置和
/// 商家存储实例，不能再让函数内部 `router(services)` 重新造一份。
pub async fn serve_with_shutdown_hook_router(
    app: axum::Router,
    addr: &str,
    hook: Arc<dyn ShutdownHook>,
) -> Result<(), Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| -> Box<dyn std::error::Error> { bind_error_text(addr, &e).into() })?;
    println!("sanguai-server 监听 {addr}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    println!("sanguai-server 已停止接收请求，正在落盘数据…");
    hook.on_shutdown();
    println!("sanguai-server 数据已落盘，退出。");
    Ok(())
}

/// 端口被占用等绑定失败时，返回一句人能看懂的中文错误（而不是 panic / 裸 io 错误）。
pub fn bind_error_text(addr: &str, err: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match err.kind() {
        ErrorKind::AddrInUse => format!(
            "端口已被占用：{addr} 已经有程序在监听。请关掉占用者，或设环境变量 SANGUAI_PORT 换一个端口。"
        ),
        ErrorKind::PermissionDenied => format!(
            "没有权限绑定 {addr}（1024 以下端口通常需要管理员权限）。请改用 SANGUAI_PORT 指定高端口。"
        ),
        _ => format!("无法在 {addr} 上启动服务：{err}"),
    }
}

/// 带停机收尾钩子的 HTTP 服务：收到 SIGTERM / SIGINT 后先停止接受新连接
/// （无 keep-alive 的连接随即断开，有 keep-alive 的最多等在途请求处理完），
/// 再调用 `hook.on_shutdown()`（调用方在这里显式 flush 数据库），最后返回。
pub async fn serve_with_shutdown_hook(
    services: Arc<SanGuaiServices>,
    addr: &str,
    hook: Arc<dyn ShutdownHook>,
) -> Result<(), Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| -> Box<dyn std::error::Error> { bind_error_text(addr, &e).into() })?;
    println!("sanguai-server 监听 {addr}");
    // ConnectInfo：/healthz 靠它判断「是不是本机」，远端一律 404。
    axum::serve(
        listener,
        router(services).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    println!("sanguai-server 已停止接收请求，正在落盘数据…");
    hook.on_shutdown();
    println!("sanguai-server 数据已落盘，退出。");
    Ok(())
}

/// 等待终止信号：Unix 下为 SIGTERM / SIGINT（与生产停服、Ctrl-C 一致）。
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("注册 SIGTERM 处理器失败");
        let mut int = signal(SignalKind::interrupt()).expect("注册 SIGINT 处理器失败");
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        // Windows 没有 SIGTERM 语义：进程被结束时无法再执行收尾，这里保持永不触发。
        std::future::pending::<()>().await
    }
}
