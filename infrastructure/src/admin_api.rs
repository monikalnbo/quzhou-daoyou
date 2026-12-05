//! 后台总控制端 HTTP 路由（`/v1/admin/*` 与 `/api/admin/*`）。
//!
//! 只做协议适配：鉴权、JSON 编解码、把请求翻译成 [`PlatformAdmin`] / [`BillingStore`] 调用。
//! 业务逻辑一概不在这里，方便控制层（Python）以后原样接管同一批语义。

use axum::{
    extract::{Path, Query, State},
    http::Request,
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;

use crate::api_contract::{code, AdminLoginRequest, AdminLoginResponse, AdminPasswordRequest,
    AdminQuotaRequest, ApiError};
use crate::http_server::{api_err, support_token, ServerState};
use crate::support::UNBOUND_SHOP;

/// 当前管理员身份（中间件写入请求扩展）。
#[derive(Clone)]
pub struct AdminCaller {
    pub name: String,
    /// true = 用管理员 token 进来的；false = 用客服 token 进来的
    pub is_admin: bool,
}

/// 管理员鉴权中间件：`X-Admin-Token` / `Bearer`，也接受客服 token。
pub async fn admin_or_support_auth(
    State(st): State<ServerState>,
    mut req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let raw = token_of(&req);
    if let Some(name) = st.admin.verify_token(&raw) {
        req.extensions_mut().insert(AdminCaller {
            name,
            is_admin: true,
        });
        return next.run(req).await;
    }
    if let Ok(username) = st.support.verify_token(&support_token(&req)) {
        req.extensions_mut().insert(AdminCaller {
            name: format!("support:{username}"),
            is_admin: false,
        });
        return next.run(req).await;
    }
    api_err(ApiError::unauthorized(code::UNAUTHORIZED, "管理员未登录或登录已过期"))
}

fn token_of(req: &Request<axum::body::Body>) -> String {
    if let Some(v) = req.headers().get("x-admin-token").and_then(|v| v.to_str().ok()) {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let bearer = auth.strip_prefix("Bearer ").unwrap_or("");
    st_trim(bearer)
}

fn st_trim(s: &str) -> String {
    s.trim().to_string()
}

/// 取出中间件写入的调用者（理论上一定存在）。
fn caller(req: &Request<axum::body::Body>) -> AdminCaller {
    req.extensions()
        .get::<AdminCaller>()
        .cloned()
        .unwrap_or(AdminCaller {
            name: "admin".to_string(),
            is_admin: true,
        })
}

/// 后台管理路由（挂在 `admin_or_support_auth` 中间件下）。
pub fn admin_routes() -> Router<ServerState> {
    Router::new()
        .route("/admin/session", get(admin_session))
        .route("/admin/logout", post(admin_logout))
        .route("/admin/password", post(admin_password))
        .route("/admin/models", get(admin_models_get).put(admin_models_put))
        .route("/admin/models/export", get(admin_models_export))
        .route("/admin/models/import", post(admin_models_import))
        .route("/admin/routing", get(admin_routing_get).put(admin_routing_put))
        .route("/admin/personas", get(admin_personas_get).put(admin_personas_put))
        .route("/admin/endpoints", get(admin_endpoints_get).put(admin_endpoints_put))
        .route("/admin/quota", get(admin_quota_get).put(admin_quota_put))
        .route("/admin/plans", get(admin_plans_get))
        .route("/admin/audit", get(admin_audit))
        .route("/admin/stats", get(admin_stats))
        .route("/admin/control", get(admin_control))
        .route("/admin/effective/:monster_id", get(admin_effective))
        // 全链路追踪：列表 / 详情 / 导出 / 配置（配置也走同一批语义，方便控制层接管）。
        .route("/admin/traces", get(admin_traces_list))
        .route("/admin/traces/config", get(admin_traces_config_get).put(admin_traces_config_put))
        .route("/admin/traces/export", get(admin_traces_export))
        .route("/admin/traces/prune", post(admin_traces_prune))
        .route("/admin/traces/:trace_id", get(admin_traces_get))
        // 日志 / 轨迹视图：客户端回传的运行日志（按端 / 级别 / 关键字筛）。
        .route("/admin/logs", get(admin_logs_list))
}

/// 从查询串里解析追踪筛选条件（可选参数，全部缺省即可）。
fn trace_query_of(uri: &axum::http::Uri) -> crate::trace::TraceQuery {
    let mut q = crate::trace::TraceQuery::default();
    if let Some(pairs) = uri.query() {
        for (k, v) in urlencoded_pairs(pairs) {
            let v = if v.is_empty() { continue } else { v };
            match k.as_str() {
                "trace_id" => q.trace_id = Some(v),
                "session_id" => q.session_id = Some(v),
                "merchant_id" => q.merchant_id = Some(v),
                "client" => q.client = Some(v),
                "monster" => q.monster = Some(v),
                "model" => q.model = Some(v),
                "failed" | "failed_only" => {
                    q.failed_only = Some(matches!(v.as_str(), "1" | "true" | "yes"))
                }
                "since_ms" => q.since_ms = v.parse().ok(),
                "until_ms" => q.until_ms = v.parse().ok(),
                "limit" => q.limit = v.parse().ok(),
                "archive" => q.archive = Some(matches!(v.as_str(), "1" | "true" | "yes")),
                "min_level" | "level" => q.min_level = Some(v),
                _ => {}
            }
        }
    }
    q
}

/// 极简 `k=v&k=v` 解析（只用于本组只读筛选，不引入额外依赖）。
fn urlencoded_pairs(s: &str) -> Vec<(String, String)> {
    s.split('&')
        .filter_map(|kv| {
            let mut it = kv.splitn(2, '=');
            let k = it.next()?.trim();
            let v = it.next().unwrap_or("").trim();
            if k.is_empty() {
                return None;
            }
            Some((urldecode(k), urldecode(v)))
        })
        .collect()
}

fn urldecode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// `GET /admin/traces`：列表 + 筛选（分块摘要：问题 / 模型 / 耗时 / 是否失败）。
async fn admin_traces_list(State(st): State<ServerState>, uri: axum::http::Uri) -> Response {
    let q = trace_query_of(&uri);
    let items: Vec<serde_json::Value> = st.traces.query(&q).iter().map(|r| r.summary()).collect();
    Json(serde_json::json!({
        "items": items,
        "count": items.len(),
        "stats": st.traces.stats(),
    }))
    .into_response()
}

/// `GET /admin/traces/:trace_id`：一条完整 trace（用户问题 / 模型思考 / 模型回答 / 耗时 / 报错）。
async fn admin_traces_get(State(st): State<ServerState>, Path(trace_id): Path<String>) -> Response {
    match st.traces.get(&trace_id) {
        Some(rec) => Json(rec).into_response(),
        None => (
            axum::http::StatusCode::NOT_FOUND,
            Json(serde_json::json!({"code": 40401, "message": "trace 不存在"})),
        )
            .into_response(),
    }
}

/// `GET /admin/traces/export`：按当前筛选导出 JSONL。
///
/// 业务接口统一要过 `{code,message,data,request_id}` 外壳，所以这里把文件内容
/// 放进 `data.jsonl`（和模型配置导出 `{json}` 同一口径），调用方自己落盘即可。
async fn admin_traces_export(State(st): State<ServerState>, uri: axum::http::Uri) -> Response {
    let q = trace_query_of(&uri);
    let jsonl = st.traces.export_jsonl(&q);
    let count = jsonl.lines().filter(|l| !l.trim().is_empty()).count();
    let name = format!("traces-{}.jsonl", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    Json(serde_json::json!({
        "filename": name,
        "count": count,
        "jsonl": jsonl,
    }))
    .into_response()
}

/// `POST /admin/traces/prune`：立刻跑一轮归档清理（后台「按保留天数清理一次」）。
/// 返回本轮报告：清了多少条、留了多少条、时间切点、归档体积。
async fn admin_traces_prune(State(st): State<ServerState>) -> Response {
    let report = st.traces.prune();
    Json(serde_json::json!({
        "report": report,
        "stats": st.traces.stats(),
    }))
    .into_response()
}

async fn admin_traces_config_get(State(st): State<ServerState>) -> Response {
    Json(serde_json::json!({
        "config": st.traces.config(),
        "stats": st.traces.stats(),
    }))
    .into_response()
}

async fn admin_traces_config_put(
    State(st): State<ServerState>,
    req: Request<axum::body::Body>,
) -> Response {
    let c = caller(&req);
    let cfg = match read_json::<crate::trace::TraceConfig>(req).await {
        Ok(v) => v,
        Err(e) => return api_err(e),
    };
    match st.admin.save_traces(&c.name, cfg) {
        Ok(saved) => {
            // 立刻同步到运行中的存储（目录/保留天数/开关即时生效）。
            st.traces.set_config(saved.clone());
            Json(serde_json::json!({"config": saved, "stats": st.traces.stats()}))
                .into_response()
        }
        Err(e) => api_err(e),
    }
}

/// `GET /admin/logs`：客户端回传的运行日志（`received-logs.jsonl`）。
///
/// 筛选：`app`（哪个端）、`level`（最低级别，含更严重的）、`q`（关键字，匹配
/// 频道 / 正文）或 `trace_id`（只看某一次提问）、`since_ms` / `until_ms`、
/// `limit`（默认 500，最新优先）。
/// 一行对应客户端写的一条日志，`received_ms` 是服务端收到的时刻。
async fn admin_logs_list(State(_st): State<ServerState>, uri: axum::http::Uri) -> Response {
    let mut f = ReceivedLogQuery::default();
    if let Some(pairs) = uri.query() {
        for (k, v) in urlencoded_pairs(pairs) {
            match k.as_str() {
                "app" | "client" => f.app = v,
                "level" | "min_level" => f.min_level = v,
                "q" | "kw" => f.q = v,
                "trace_id" => f.trace_id = v,
                "since_ms" => f.since_ms = v.parse().ok(),
                "until_ms" => f.until_ms = v.parse().ok(),
                "limit" => {
                    if let Ok(n) = v.parse::<usize>() {
                        f.limit = n.clamp(1, 5000);
                    }
                }
                _ => {}
            }
        }
    }
    Json(query_received_logs(&f)).into_response()
}

/// 运行日志筛选条件（HTTP 查询串与后台界面共用）。
#[derive(Debug, Clone, Default)]
pub struct ReceivedLogQuery {
    /// 哪个端：`visitor` / `merchant` / `support` / `server`；空 = 全部。
    pub app: String,
    /// 最低级别：`debug` / `info` / `warning` / `error`；空 = 全部。
    pub min_level: String,
    /// 关键字（匹配频道 / 正文 / 端）。
    pub q: String,
    /// 只查某一次提问的日志（把端侧日志与同一条 trace 串起来）；空 = 全部。
    pub trace_id: String,
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    /// 最多返回多少条（默认 500，上限 5000）。
    pub limit: usize,
}

/// 读 `received-logs.jsonl` 并按条件筛选，最新优先。
///
/// 后台界面和 `/admin/logs` 走同一份实现，保证两边看到的完全一样。
pub fn query_received_logs(f: &ReceivedLogQuery) -> serde_json::Value {
    let app = f.app.trim();
    let min_level = f.min_level.trim();
    let q = f.q.trim();
    let tid = f.trace_id.trim();
    let limit = if f.limit == 0 { 500 } else { f.limit.min(5000) };
    let since_ms = f.since_ms;
    let until_ms = f.until_ms;
    let path = crate::http_server::received_event_dir().join("received-logs.jsonl");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let rank = |l: &str| match l {
        "debug" => 0,
        "info" => 1,
        "warning" | "warn" => 2,
        "error" | "critical" | "fatal" => 3,
        _ => 1,
    };
    let floor = rank(&min_level);
    let kw = q.to_ascii_lowercase();
    let mut items: Vec<serde_json::Value> = Vec::new();
    let mut scanned = 0usize;
    // 从文件尾往前扫（最新优先），最多回看 5 万行，避免超大文件一次读爆内存。
    for line in text.lines().rev().take(50_000) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        scanned += 1;
        let Ok(row) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let log = row.get("log").cloned().unwrap_or(serde_json::Value::Null);
        let app_v = log.get("app").and_then(|v| v.as_str()).unwrap_or("");
        let lvl = log.get("level").and_then(|v| v.as_str()).unwrap_or("info");
        let received = row.get("received_ms").and_then(|v| v.as_i64()).unwrap_or(0);
        let ts = log.get("ts").and_then(|v| v.as_i64()).unwrap_or(received);
        if !app.is_empty() && app_v != app {
            continue;
        }
        // 按 trace_id 精确筛：同一次提问从端到后台的所有日志一条线拉出来。
        if !tid.is_empty() && log.get("trace_id").and_then(|v| v.as_str()).unwrap_or("") != tid {
            continue;
        }
        if !min_level.is_empty() && rank(lvl) < floor {
            continue;
        }
        if let Some(s) = since_ms {
            if ts < s {
                continue;
            }
        }
        if let Some(u) = until_ms {
            if ts > u {
                continue;
            }
        }
        if !kw.is_empty() {
            let hay = format!(
                "{} {} {}",
                log.get("channel").and_then(|v| v.as_str()).unwrap_or(""),
                log.get("message").and_then(|v| v.as_str()).unwrap_or(""),
                app_v
            )
            .to_ascii_lowercase();
            if !hay.contains(&kw) {
                continue;
            }
        }
        items.push(serde_json::json!({
            "ts": ts,
            "received_ms": received,
            "app": app_v,
            "level": lvl,
            "channel": log.get("channel").and_then(|v| v.as_str()).unwrap_or(""),
            "message": log.get("message").and_then(|v| v.as_str()).unwrap_or(""),
            "session_id": log.get("session_id").and_then(|v| v.as_str()).unwrap_or(""),
            "trace_id": log.get("trace_id").and_then(|v| v.as_str()).unwrap_or(""),
            "request_id": row.get("request_id").and_then(|v| v.as_str()).unwrap_or(""),
        }));
        if items.len() >= limit {
            break;
        }
    }
    serde_json::json!({
        "items": items,
        "count": items.len(),
        "scanned": scanned,
        "stored_path": path.display().to_string(),
    })
}

/// 管理员登录（只校验 `X-App-Token`，挂在业务路由里）。
pub async fn admin_login(
    State(st): State<ServerState>,
    Json(req): Json<AdminLoginRequest>,
) -> Response {
    match st.admin.login(&req.username, &req.password) {
        Ok((token, expires_ms)) => Json(AdminLoginResponse {
            token,
            username: crate::platform_admin::ADMIN_USER.to_string(),
            expires_ms,
        })
        .into_response(),
        Err(e) => api_err(e),
    }
}

async fn admin_session(State(st): State<ServerState>, req: Request<axum::body::Body>) -> Response {
    let c = caller(&req);
    let ends = st
        .admin
        .sources()
        .into_iter()
        .filter(|s| s.enabled)
        .count();
    Json(serde_json::json!({
        // 契约字段（docs/api-contract.md：`{username, sources, personas, control}`）。
        "username": c.name.clone(),
        "actor": c.name,
        "is_admin": c.is_admin,
        "admin_username": crate::platform_admin::ADMIN_USER,
        "sources_enabled": ends,
        "control": st.admin.control_status(),
        "python_control_layer": serde_json::json!({
            "enabled": st.admin.endpoints().control_layer_enabled,
            "base_url": st.admin.endpoints().control_layer_base,
        }),
        "password_hint": if st.admin.check_password("admin123").unwrap_or(false) {
            "当前仍是演示默认密码，请在「管理员密码」里尽快修改"
        } else {
            ""
        },
    }))
    .into_response()
}

async fn admin_logout(State(st): State<ServerState>, req: Request<axum::body::Body>) -> Response {
    st.admin.logout(&token_of(&req));
    st.admin.audit("admin", "admin.logout", "admin", "退出登录");
    Json(serde_json::json!({"ok": true})).into_response()
}

async fn admin_password(
    State(st): State<ServerState>,
    req: Request<axum::body::Body>,
) -> Response {
    let c = caller(&req);
    let body = match read_json::<AdminPasswordRequest>(req).await {
        Ok(b) => b,
        Err(e) => return api_err(e),
    };
    match st.admin.change_password(&c.name, &body.old_password, &body.new_password) {
        Ok(()) => Json(serde_json::json!({
            "ok": true,
            "message": "密码已修改，请用新密码重新登录",
        }))
        .into_response(),
        Err(e) => api_err(e),
    }
}

async fn admin_models_get(State(st): State<ServerState>) -> Response {
    Json(serde_json::json!({
        "sources": st.admin.sources_masked(),
        "routing": st.admin.routing(),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct SourcesBody {
    sources: Vec<crate::platform_admin::ModelSource>,
}

async fn admin_models_put(State(st): State<ServerState>, req: Request<axum::body::Body>) -> Response {
    let c = caller(&req);
    let body = match read_json::<SourcesBody>(req).await {
        Ok(b) => b,
        Err(e) => return api_err(e),
    };
    match st.admin.save_sources(&c.name, body.sources) {
        Ok(sources) => Json(serde_json::json!({
            "sources": sources,
            "message": "已保存，下一次请求即生效（无需重启）",
        }))
        .into_response(),
        Err(e) => api_err(e),
    }
}

async fn admin_models_export(State(st): State<ServerState>) -> Response {
    let text = st.admin.export_json();
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        text,
    )
        .into_response()
}

#[derive(Deserialize)]
struct ImportBody {
    json: String,
}

async fn admin_models_import(State(st): State<ServerState>, req: Request<axum::body::Body>) -> Response {
    let c = caller(&req);
    let body = match read_json::<ImportBody>(req).await {
        Ok(b) => b,
        Err(e) => return api_err(e),
    };
    match st.admin.import_json(&c.name, &body.json) {
        Ok(sources) => Json(serde_json::json!({
            "sources": sources,
            "message": "导入成功，已生效",
        }))
        .into_response(),
        Err(e) => api_err(e),
    }
}

async fn admin_routing_get(State(st): State<ServerState>) -> Response {
    Json(st.admin.routing()).into_response()
}

async fn admin_routing_put(State(st): State<ServerState>, req: Request<axum::body::Body>) -> Response {
    let c = caller(&req);
    let body = match read_json::<crate::platform_admin::RoutingConfig>(req).await {
        Ok(b) => b,
        Err(e) => return api_err(e),
    };
    match st.admin.set_routing(&c.name, body) {
        Ok(r) => Json(r).into_response(),
        Err(e) => api_err(e),
    }
}

async fn admin_personas_get(State(st): State<ServerState>) -> Response {
    Json(serde_json::json!({
        "personas": st.admin.personas(),
        "sources": st.admin.sources_masked(),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PersonasBody {
    personas: Vec<crate::platform_admin::PersonaConfig>,
}

async fn admin_personas_put(State(st): State<ServerState>, req: Request<axum::body::Body>) -> Response {
    let c = caller(&req);
    let body = match read_json::<PersonasBody>(req).await {
        Ok(b) => b,
        Err(e) => return api_err(e),
    };
    match st.admin.set_personas(&c.name, body.personas) {
        Ok(p) => Json(serde_json::json!({"personas": p})).into_response(),
        Err(e) => api_err(e),
    }
}

async fn admin_endpoints_get(State(st): State<ServerState>) -> Response {
    Json(serde_json::json!({
        "endpoints": st.admin.endpoints(),
        "control": st.admin.control_status(),
    }))
    .into_response()
}

async fn admin_endpoints_put(State(st): State<ServerState>, req: Request<axum::body::Body>) -> Response {
    let c = caller(&req);
    let body = match read_json::<crate::platform_admin::EndpointConfig>(req).await {
        Ok(b) => b,
        Err(e) => return api_err(e),
    };
    match st.admin.set_endpoints(&c.name, body) {
        Ok(ep) => Json(serde_json::json!({"endpoints": ep})).into_response(),
        Err(e) => api_err(e),
    }
}

/// 额度视图：套餐表 + 当前套餐 + 已用。
///
/// 已用按店记：`shop_id` 决定 `current` / `quota` 看哪家店；
/// `usage` 一次列出所有有记录的店，后台能一眼看到各店各用了多少。
fn quota_view(st: &ServerState, shop_id: &str) -> Result<serde_json::Value, ApiError> {
    let plan = st.billing.plan_view(shop_id)?;
    let quota = st.billing.quota(shop_id)?;
    let plans = st.billing.all_plans(shop_id);
    Ok(serde_json::json!({
        "shop_id": shop_id,
        "current": plan,
        "quota": quota,
        "plans": plans,
        "usage": st.billing.usage_by_shop(),
        "updated_ms": now_ms(),
    }))
}

/// 后台额度接口的店铺参数：`?shop_id=` 看/改这家店；不带 = 未绑定那一格。
#[derive(serde::Deserialize)]
struct AdminQuotaQuery {
    #[serde(default)]
    shop_id: Option<String>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

async fn admin_quota_get(State(st): State<ServerState>, Query(q): Query<AdminQuotaQuery>) -> Response {
    let shop = q.shop_id.as_deref().unwrap_or(UNBOUND_SHOP);
    match quota_view(&st, shop) {
        Ok(v) => Json(v).into_response(),
        Err(e) => api_err(e),
    }
}

async fn admin_quota_put(
    State(st): State<ServerState>,
    Query(q): Query<AdminQuotaQuery>,
    req: Request<axum::body::Body>,
) -> Response {
    let shop = q.shop_id.as_deref().unwrap_or(UNBOUND_SHOP).to_string();
    let c = caller(&req);
    let body = match read_json::<AdminQuotaRequest>(req).await {
        Ok(b) => b,
        Err(e) => return api_err(e),
    };
    let mut detail = Vec::new();
    if let Some(total) = body.quota_total {
        if let Some(plan_id) = &body.plan_id {
            match st.billing.set_plan_quota(plan_id, total) {
                Ok(()) => detail.push(format!("套餐 {plan_id} 总量改为 {total}")),
                Err(e) => return api_err(e),
            }
        } else {
            return api_err(ApiError::bad_request(
                code::BAD_REQUEST,
                "改套餐总量必须同时给 plan_id",
            ));
        }
    }
    if let Some(used) = body.quota_used {
        let used = used as u64;
        // 已用是按店的：`?shop_id=` 改哪家就是哪家，不带就是未绑定那一格。
        match st.billing.set_quota_used(&shop, used) {
            Ok(()) => detail.push(format!("店铺「{}」已用改为 {used}", shop_label(&shop))),
            Err(e) => return api_err(e),
        }
    }
    if let Some(plan_id) = &body.plan_id {
        if body.quota_total.is_none() {
            match st.billing.change_plan(plan_id) {
                Ok(view) => detail.push(format!("当前套餐改为 {}", view.plan_id)),
                Err(e) => return api_err(e),
            }
        }
    }
    if detail.is_empty() {
        return api_err(ApiError::bad_request(code::BAD_REQUEST, "没有要修改的字段"));
    }
    st.admin
        .audit(&c.name, "quota.update", "billing", detail.join("；"));
    // 商家端最多 15 秒轮询一次 `/merchant/quota`，这里改完下一次轮询就能拉到。
    match quota_view(&st, &shop) {
        Ok(v) => Json(v).into_response(),
        Err(e) => api_err(e),
    }
}

/// 审计/回包里的店铺展示名：空串统一显示成「未绑定店铺」，别在日志里留空白。
fn shop_label(shop_id: &str) -> &str {
    if shop_id.trim().is_empty() {
        "未绑定店铺"
    } else {
        shop_id
    }
}

async fn admin_plans_get(
    State(st): State<ServerState>,
    Query(q): Query<AdminQuotaQuery>,
) -> Response {
    let shop = q.shop_id.as_deref().unwrap_or(UNBOUND_SHOP);
    Json(serde_json::json!({
        "plans": st.billing.all_plans(shop),
        "current_plan_id": st.billing.plan_view(shop).map(|p| p.plan_id).unwrap_or_default(),
        "quota": st.billing.quota(shop).ok(),
        "usage": st.billing.usage_by_shop(),
    }))
    .into_response()
}

async fn admin_audit(State(st): State<ServerState>) -> Response {
    Json(serde_json::json!({
        "entries": st.admin.audit_tail(200),
    }))
    .into_response()
}

async fn admin_stats(State(st): State<ServerState>) -> Response {
    Json(st.admin.stats()).into_response()
}

async fn admin_control(State(st): State<ServerState>) -> Response {
    Json(serde_json::json!({
        "control": st.admin.control_status(),
        "endpoints": st.admin.endpoints(),
    }))
    .into_response()
}

async fn admin_effective(
    State(st): State<ServerState>,
    Path(monster_id): Path<String>,
) -> Response {
    match st.admin.resolve_source(&monster_id) {
        Some(src) => {
            let persona = st.admin.persona(&monster_id);
            Json(serde_json::json!({
                "monster": monster_id,
                "source": {
                    "id": src.id,
                    "name": src.name,
                    "model": src.model,
                    "alias": src.alias,
                    "base_url": src.base_url,
                    "api_key": crate::platform_admin::mask_key(&src.api_key),
                    "enabled": src.enabled,
                    "timeout_ms": src.timeout_ms,
                    "retries": src.retries,
                    "cooldown_ms": src.cooldown_ms,
                    "concurrency": src.concurrency,
                },
                "persona": persona.map(|p| serde_json::json!({
                    "name": p.name,
                    "enabled": p.enabled,
                    "prompt_len": p.prompt.chars().count(),
                })),
                "note": "这是下一次请求会用到的来源；改配置后立即生效，无需重启",
            }))
            .into_response()
        }
        None => api_err(ApiError::not_found(
            code::NOT_FOUND,
            format!("小妖 {monster_id} 当前没有可用模型来源（全部停用或未配置）"),
        )),
    }
}

/// 读 JSON body，解析失败统一给 400 + 中文原因（不把内部类型名漏给前端）。
async fn read_json<T: serde::de::DeserializeOwned>(
    req: Request<axum::body::Body>,
) -> Result<T, ApiError> {
    let bytes = axum::body::to_bytes(req.into_body(), 1 << 20)
        .await
        .map_err(|e| ApiError::bad_request(code::BAD_REQUEST, format!("读取请求体失败：{e}")))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ApiError::bad_request(code::BAD_REQUEST, format!("请求体不是合法 JSON：{e}")))
}
