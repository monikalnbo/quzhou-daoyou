//! 后台 HTTP 服务端（基础设施层传输实现，feature = "http-server"）。
//! 只做协议适配：鉴权、JSON 编解码、把请求翻译成应用层用例调用。
//! 所有 /api 请求校验请求头 X-App-Token（值由平台配置仓储提供）。

use axum::{
    extract::{Path, Query, State},
    http::{Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use sanguai_application::*;
use sanguai_domain::{QaEntry, Shop};
use std::sync::Arc;

#[derive(Clone)]
pub struct ServerState {
    pub services: Arc<SanGuaiServices>,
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

fn err_status(msg: String) -> (StatusCode, String) {
    if msg.contains("不存在") {
        (StatusCode::NOT_FOUND, msg)
    } else {
        (StatusCode::BAD_REQUEST, msg)
    }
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
    let resp = tokio::task::spawn_blocking(move || match req.context.as_str() {
        "shop" => {
            let id = req
                .shop_id
                .clone()
                .ok_or_else(|| "shop 上下文需要 shop_id".to_string())?;
            services.ask_shop(&id, &message)
        }
        _ => Ok(services.ask_visitor(&req.monster, &message)),
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("任务失败：{e}")))?
    .map_err(err_status)?;
    Ok(Json(resp))
}

async fn list_shops(State(st): State<ServerState>) -> Json<Vec<sanguai_domain::ShopSummary>> {
    Json(st.services.list_public_shops())
}

async fn get_shop(
    State(st): State<ServerState>,
    Path(id): Path<String>,
) -> Result<Json<Shop>, (StatusCode, String)> {
    st.services.get_shop(&id).map(Json).map_err(err_status)
}

async fn register_shop(
    State(st): State<ServerState>,
    Json(req): Json<RegisterShopRequest>,
) -> Result<Json<Shop>, (StatusCode, String)> {
    let new_id = format!("custom-{}", chrono::Local::now().format("%Y%m%d%H%M%S"));
    st.services
        .register_shop(&req, new_id)
        .map(Json)
        .map_err(err_status)
}

async fn add_qa(
    State(st): State<ServerState>,
    Path(id): Path<String>,
    Json(qa): Json<QaEntry>,
) -> Result<Json<Shop>, (StatusCode, String)> {
    st.services.add_qa(&id, qa).map(Json).map_err(err_status)
}

async fn update_qa(
    State(st): State<ServerState>,
    Path((id, idx)): Path<(String, usize)>,
    Json(qa): Json<QaEntry>,
) -> Result<Json<Shop>, (StatusCode, String)> {
    st.services
        .update_qa(&id, idx, qa)
        .map(Json)
        .map_err(err_status)
}

async fn delete_qa(
    State(st): State<ServerState>,
    Path((id, idx)): Path<(String, usize)>,
) -> Result<Json<Shop>, (StatusCode, String)> {
    st.services
        .delete_qa(&id, idx)
        .map(Json)
        .map_err(err_status)
}

async fn weekly(State(st): State<ServerState>) -> Json<Vec<WeeklyItem>> {
    Json(st.services.weekly_report())
}

#[derive(serde::Deserialize)]
struct StatsQuery {
    shop_id: Option<String>,
}

async fn stats(
    State(st): State<ServerState>,
    Query(q): Query<StatsQuery>,
) -> Json<StatsToday> {
    Json(st.services.today_stats(q.shop_id.as_deref()))
}

async fn logs_today(
    State(st): State<ServerState>,
) -> Json<Vec<sanguai_domain::ConsultationRecord>> {
    Json(st.services.today_logs())
}

pub fn router(services: Arc<SanGuaiServices>) -> Router {
    let state = ServerState { services };
    Router::new()
        .route("/api/ping", get(ping))
        .route("/api/chat", axum::routing::post(chat))
        .route("/api/shops", get(list_shops).post(register_shop))
        .route("/api/shops/:id", get(get_shop))
        .route("/api/shops/:id/qa", axum::routing::post(add_qa))
        .route(
            "/api/shops/:id/qa/:idx",
            axum::routing::put(update_qa).delete(delete_qa),
        )
        .route("/api/report/weekly", get(weekly))
        .route("/api/stats/today", get(stats))
        .route("/api/logs/today", get(logs_today))
        .layer(middleware::from_fn_with_state(state.clone(), auth))
        .with_state(state)
}

pub async fn serve(
    services: Arc<SanGuaiServices>,
    addr: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("sanguai-server 监听 {addr}");
    axum::serve(listener, router(services)).await?;
    Ok(())
}
