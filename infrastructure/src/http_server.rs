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
    body::Bytes,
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
    envelope_bytes, new_request_id, AcceptHandoff, EventBatch, HandoffRequest, HandoffTicket,
};
use crate::telemetry::event::{
    EventProps, HandoffAcceptedProps, HandoffToHumanRequestedProps,
};

#[derive(Clone)]
pub struct ServerState {
    pub services: Arc<SanGuaiServices>,
    /// 转人工工单（内存队列：满足「转人工 → 商家接受」事件链路，不落库、
    /// 不改动既有业务仓储）。
    pub handoffs: Arc<Mutex<Vec<HandoffTicket>>>,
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

/// 不做鉴权的探活端点（反向代理 / 桌面端「在线」指示灯用）。
async fn healthz(State(st): State<ServerState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "ok": true,
        "service": "sanguai-server",
        "version": crate::api_contract::API_VERSION,
        "shops": st.services.list_public_shops().len(),
    }))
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
    let ticket = HandoffTicket {
        ticket_id: format!("t-{}", now_ms()),
        status: "pending".to_string(),
        shop_id,
        session_id,
        channel: req.channel.unwrap_or_else(|| "visitor".to_string()),
        reason: req.reason.unwrap_or_else(|| "user_request".to_string()),
        created_ms: now_ms(),
    };
    if let Ok(mut q) = st.handoffs.lock() {
        q.push(ticket.clone());
        if q.len() > 500 {
            q.remove(0);
        }
    }
    crate::applog::info(
        "转人工",
        format!("新工单 {} 店铺={}", ticket.ticket_id, ticket.shop_id),
    );
    // 埋点旁路：只记结构化字段，队列满/未初始化都会静默忽略，不影响请求。
    crate::telemetry::track(EventProps::HandoffToHumanRequested(
        HandoffToHumanRequestedProps {
            role: "visitor".to_string(),
            shop_id: ticket.shop_id.clone(),
        },
    ));
    Ok(Json(ticket))
}

/// 商家待处理工单（按店铺过滤）。
async fn list_handoffs(
    State(st): State<ServerState>,
    Query(q): Query<HandoffQuery>,
) -> Json<Vec<HandoffTicket>> {
    let items = st
        .handoffs
        .lock()
        .map(|g| {
            g.iter()
                .filter(|t| q.shop_id.as_deref().map(|s| s == t.shop_id).unwrap_or(true))
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Json(items)
}

/// 商家接受工单。
async fn accept_handoff(
    State(st): State<ServerState>,
    Json(req): Json<AcceptHandoff>,
) -> Result<Json<HandoffTicket>, (StatusCode, String)> {
    let mut g = st
        .handoffs
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "工单队列锁失败".to_string()))?;
    let t = g
        .iter_mut()
        .find(|t| t.ticket_id == req.ticket_id)
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("工单不存在：{}", req.ticket_id)))?;
    t.status = "accepted".to_string();
    let out = t.clone();
    crate::applog::info("转人工", format!("工单已接受 {}", out.ticket_id));
    // 埋点旁路：商家接受工单。
    crate::telemetry::track(EventProps::HandoffAccepted(HandoffAcceptedProps {
        ticket_id: out.ticket_id.clone(),
        shop_id: out.shop_id.clone(),
    }));
    Ok(Json(out))
}

#[derive(serde::Deserialize, Default)]
struct HandoffQuery {
    shop_id: Option<String>,
}

/// 接收上报批次：计数后落「事件」日志（不保存聊天原文，隐私详见 docs/privacy）。
async fn ingest_events(
    State(_st): State<ServerState>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // 鉴权已由中间件完成；这里只做计数 + 落一行日志。
    let batch: EventBatch = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("上报体解析失败：{e}")))?;
    let n = batch.events.len();
    crate::applog::info("埋点", format!("收到事件批次 {n} 条"));
    Ok(Json(serde_json::json!({ "accepted": n })))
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

async fn ping() -> Json<serde_json::Value> {
    Json(serde_json::json!({"ok": true, "service": "sanguai-server"}))
}

async fn chat(
    State(st): State<ServerState>,
    Json(req): Json<ChatRequest>,
) -> Result<Json<ChatResponse>, (StatusCode, String)> {
    let message = req.message.trim().to_string();
    if message.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "message 不能为空".to_string()));
    }
    let services = st.services.clone();
    // 服务端也记一条：上下文 / 角色 / 字数 / 原话（不记设备 id 等标识）。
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
    let t0 = std::time::Instant::now();
    let resp = tokio::task::spawn_blocking(move || -> Result<ChatResponse, (StatusCode, String)> {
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
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("任务失败：{e}")))
    .and_then(|r| r)
    .inspect(|r| {
        crate::applog::info(
            "对话",
            format!(
                "回答返回 字数={} 来源={} 用时={}ms",
                r.answer.chars().count(),
                r.source,
                t0.elapsed().as_millis()
            ),
        );
    })
    .inspect_err(|(code, msg)| {
        crate::applog::error(
            "对话",
            format!("回答失败 HTTP {}：{}（{}ms）", code.as_u16(), msg, t0.elapsed().as_millis()),
        );
    })
    .map(Json);
    resp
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

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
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
}

pub fn router(services: Arc<SanGuaiServices>) -> Router {
    router_with_state(ServerState {
        services,
        handoffs: Arc::new(Mutex::new(Vec::new())),
    })
}

/// 用调用方给定的状态建路由（测试 / 已有状态复用）。
pub fn router_with_state(state: ServerState) -> Router {
    let protected = Router::new()
        .nest("/v1", business_routes())
        .nest("/api", business_routes())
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
    println!("sanguai-server 监听 {addr}（健康检查 http://{addr}/healthz）");
    axum::serve(listener, router(services))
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
