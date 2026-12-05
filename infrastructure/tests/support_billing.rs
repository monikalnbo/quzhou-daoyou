//! 客服 / 计费真实 HTTP 集成测试（第 16~30 项）。
//!
//! 起真服务、发真请求、看真响应，覆盖：
//! * 客服登录鉴权（错密码 / 无 token / 假 token）；
//! * 抢单互斥（两个不同客服账号抢同一会话，只有一个成功）；
//! * 非法状态迁移被拒（确定错误码，不静默）；
//! * mock 支付幂等（连打三次只入账一次）；
//! * 额度用尽错误码；
//! * 全链路：游客转人工 → 客服看见 → 回复 → 游客收到。
#![cfg(feature = "http-server")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::api_contract::code;
use sanguai_infrastructure::http_server::router_with_stores;
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{hash_password, Accounts, BillingStore, SupportStore};
use sanguai_infrastructure::DEFAULT_TOKEN;

struct TestServer {
    addr: String,
}

fn tmp_db(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_sb_{tag}_{}_{}",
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

/// 两个演示客服账号：kefu-a / kefu-b（用来验证抢单互斥）。
fn two_accounts() -> Accounts {
    Accounts::from_hashes([
        (
            "kefu-a".to_string(),
            "客服甲".to_string(),
            hash_password("pass-a"),
        ),
        (
            "kefu-b".to_string(),
            "客服乙".to_string(),
            hash_password("pass-b"),
        ),
    ])
}

fn start_server(tag: &str) -> TestServer {
    let services = make_services(tag);
    let support = Arc::new(SupportStore::new(two_accounts()));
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
            // /healthz 只对本机回环开放，需要 ConnectInfo；测试探活来自 127.0.0.1。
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

fn get(addr: &str, path: &str) -> (u16, serde_json::Value) {
    do_read(
        ureq::get(&format!("http://{addr}{path}"))
            .set("X-App-Token", DEFAULT_TOKEN)
            .call(),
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

fn login(addr: &str, user: &str, pass: &str) -> (u16, serde_json::Value) {
    // 登录成功 / 失败都必须走统一外壳（`{code,message,data,request_id}`）；
    // 若拿到非 JSON 响应，这里会直接 panic，把响应体打出来。
    post(
        addr,
        "/v1/support/login",
        serde_json::json!({ "username": user, "password": pass }),
    )
}

fn token_of(v: &serde_json::Value) -> String {
    v["data"]["token"].as_str().unwrap().to_string()
}

/// 转人工（游客端）。
fn request_human(addr: &str, key: &str, shop: &str) -> (u16, serde_json::Value) {
    post(
        addr,
        "/v1/support/request",
        serde_json::json!({
            "session_key": key,
            "shop_id": shop,
            "channel": "visitor",
            "visitor_pseudo": "pseudo-anon-1234",
            "message": "我要找人工"
        }),
    )
}

#[test]
fn support_login_requires_valid_credentials_and_token() {
    let srv = start_server("login");
    // 错密码：401 + 统一错误码，message 里不能带密码。
    let (s, v) = login(&srv.addr, "kefu-a", "wrong");
    assert_eq!(s, 401);
    assert_eq!(v["code"], code::SUPPORT_LOGIN_FAILED);
    assert!(!v.to_string().contains("wrong"), "错误信息不能回显密码：{v}");

    // 对：拿到 token，且响应里没有密码哈希。
    let (s, v) = login(&srv.addr, "kefu-a", "pass-a");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["role"], "support");
    let tok = token_of(&v);
    assert_eq!(tok.len(), 64);
    assert!(!v.to_string().contains("pbkdf2"), "响应不能带哈希：{v}");

    // 无 token 访问管理接口：401 token invalid。
    let (s, v) = get(&srv.addr, "/v1/support/pending");
    assert_eq!(s, 401);
    assert_eq!(v["code"], code::SUPPORT_TOKEN_INVALID);
    // 假 token 同样 401。
    let (s, v) = get_support(&srv.addr, "/v1/support/pending", "fake-token");
    assert_eq!(s, 401);
    assert_eq!(v["code"], code::SUPPORT_TOKEN_INVALID);
    // 真 token 能进。
    let (s, _v) = get_support(&srv.addr, "/v1/support/pending", &tok);
    assert_eq!(s, 200);
}

#[test]
fn claim_is_mutually_exclusive_across_two_agents() {
    let srv = start_server("claim");
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let (_, vb) = login(&srv.addr, "kefu-b", "pass-b");
    let (ta, tb) = (token_of(&va), token_of(&vb));

    request_human(&srv.addr, "sess-claim-1", "shop-1");

    let (s, v) = post_support(
        &srv.addr,
        "/v1/support/claim",
        &ta,
        serde_json::json!({ "session_id": "sess-claim-1" }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "human");

    // 第二个客服抢同一会话：409 + 已接单错误码。
    let (s, v) = post_support(
        &srv.addr,
        "/v1/support/claim",
        &tb,
        serde_json::json!({ "session_id": "sess-claim-1" }),
    );
    assert_eq!(s, 409);
    assert_eq!(v["code"], code::HANDOFF_ALREADY_CLAIMED);
}

#[test]
fn illegal_state_transitions_are_rejected_with_codes() {
    let srv = start_server("illegal");
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let tok = token_of(&va);

    // 第一次转人工：200。
    let (s, _) = request_human(&srv.addr, "sess-illegal-1", "shop-1");
    assert_eq!(s, 200);
    // 第二次转人工（已经 waiting_human）：409 + 非法迁移码，不能静默。
    let (s, v) = request_human(&srv.addr, "sess-illegal-1", "shop-1");
    assert_eq!(s, 409);
    assert_eq!(v["code"], code::HANDOFF_ILLEGAL_STATE);

    // 未接单就回复（waiting_human）：409 非法迁移（状态先于归属判断）。
    let (s, v) = post_support(
        &srv.addr,
        "/v1/support/sess-illegal-1/reply",
        &tok,
        serde_json::json!({ "text": "还没接单就回" }),
    );
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["code"], code::HANDOFF_ILLEGAL_STATE);

    // 接单后结束：200；再回复 → 409 非法迁移。
    let (_, _) = post_support(
        &srv.addr,
        "/v1/support/claim",
        &tok,
        serde_json::json!({ "session_id": "sess-illegal-1" }),
    );
    let (s, _) = post_support(
        &srv.addr,
        "/v1/support/sess-illegal-1/close",
        &tok,
        serde_json::json!({}),
    );
    assert_eq!(s, 200);
    let (s, v) = post_support(
        &srv.addr,
        "/v1/support/sess-illegal-1/reply",
        &tok,
        serde_json::json!({ "text": "已关闭还回" }),
    );
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["code"], code::HANDOFF_ILLEGAL_STATE);
}

#[test]
fn mock_pay_is_idempotent_credits_once() {
    let srv = start_server("pay");
    // 计费管理是管理动作：先拿客服 token（游客端连调用面都没有）。
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let tok = token_of(&va);
    // 下单也是管理动作（support_admin_routes 内），必须带客服 token；
    // 只带 X-App-Token 会按设计返回 401 + SUPPORT_TOKEN_INVALID。
    let (s, v) = post_support(
        &srv.addr,
        "/v1/billing/orders",
        &tok,
        serde_json::json!({ "plan_id": "pro" }),
    );
    assert_eq!(s, 200, "{v}");
    let order = v["data"]["order_id"].as_str().unwrap().to_string();
    assert_eq!(v["data"]["status"], "pending");
    assert_eq!(v["data"]["amount_cents"], 9900);

    // 第一次支付：入账。
    let (s, v) = post_support(
        &srv.addr,
        &format!("/v1/billing/orders/{order}/mock-pay"),
        &tok,
        serde_json::json!({}),
    );
    assert_eq!(s, 200);
    assert_eq!(v["data"]["status"], "paid");
    assert_eq!(v["data"]["credited"], true);
    // 第二、三次：订单仍是 paid、`credited` 仍是「已入账」这个事实（契约 §3.6），
    // 但不会再次入账；「这一次有没有入账」在 order_paid 埋点的 `credited` 字段里
    // （单测 `mock_pay_is_idempotent_and_credits_once` 断言了 false）。
    // 幂等真正的证据：`paid_ms` 不被后续回调改写，且下面额度没有翻倍（重置为 2000）。
    let paid_ms = v["data"]["paid_ms"].clone();
    for _ in 0..2 {
        let (s, v) = post_support(
            &srv.addr,
            &format!("/v1/billing/orders/{order}/mock-pay"),
            &tok,
            serde_json::json!({}),
        );
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["data"]["status"], "paid");
        assert_eq!(v["data"]["paid_ms"], paid_ms, "重复回调不能改写支付时间：{v}");
    }
    // 入账后套餐为 pro，额度已重置为 0 已用（管理视图才看得到内部计数）。
    let (_, q) = get_support(&srv.addr, "/v1/quota", &tok);
    assert_eq!(q["data"]["plan_id"], "pro");
    assert_eq!(q["data"]["quota_used"], 0);
    // 游客端同一路径只拿 `{remaining}`：没有套餐标识、总额度、已用计数。
    let (s, q) = get(&srv.addr, "/v1/quota");
    assert_eq!(s, 200);
    assert!(q["data"].get("plan_id").is_none(), "游客端不能看到套餐标识：{q}");
    assert!(q["data"].get("quota_used").is_none(), "游客端不能看到内部计数：{q}");
    assert_eq!(q["data"]["remaining"], 2000);
}

#[test]
fn quota_exhausted_returns_central_code() {
    let srv = start_server("quota");
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let tok = token_of(&va);
    // free 上限 20：连消耗 20 次成功，第 21 次 402 + QUOTA_EXHAUSTED。
    for i in 0..20 {
        let (s, v) = post_support(&srv.addr, "/v1/quota/consume", &tok, serde_json::json!({}));
        assert_eq!(s, 200, "第 {i} 次消耗失败：{v}");
    }
    let (s, v) = post_support(&srv.addr, "/v1/quota/consume", &tok, serde_json::json!({}));
    assert_eq!(s, 402);
    assert_eq!(v["code"], code::QUOTA_EXHAUSTED);
    // UI 能直接读提示。
    assert!(v["message"].as_str().unwrap().contains("额度"));
    // 游客端查额度：只剩 `{remaining}`，用尽就是 0，且不带内部计数。
    let (s, q) = get(&srv.addr, "/v1/quota");
    assert_eq!(s, 200, "{q}");
    assert_eq!(q["data"]["remaining"], 0);
    assert!(q["data"].get("quota_used").is_none(), "游客端不该看到内部计数：{q}");
}

#[test]
fn full_chain_visitor_handoff_support_reply_visitor_receives() {
    let srv = start_server("chain");
    // 1) 游客转人工。
    let (s, v) = request_human(&srv.addr, "sess-chain-1", "shop-1");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "waiting_human");

    // 2) 客服登录 + 待接待列表里看得见（按等待时长倒序，含摘要）。
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let tok = token_of(&va);
    let (s, v) = get_support(&srv.addr, "/v1/support/pending", &tok);
    assert_eq!(s, 200, "{v}");
    let items = v["data"].as_array().unwrap();
    let hit = items
        .iter()
        .find(|it| it["session_id"] == "sess-chain-1")
        .expect("待接待列表里应有这条会话");
    assert_eq!(hit["last_message_summary"], "我要找人工");
    assert_eq!(hit["visitor_pseudo"], "pseudo-anon-1234");
    assert!(hit["wait_ms"].as_i64().unwrap() >= 0);

    // 3) 接单 + 回复。
    let (s, v) = post_support(
        &srv.addr,
        "/v1/support/claim",
        &tok,
        serde_json::json!({ "session_id": "sess-chain-1" }),
    );
    assert_eq!(s, 200, "{v}");
    let (s, v) = post_support(
        &srv.addr,
        "/v1/support/sess-chain-1/reply",
        &tok,
        serde_json::json!({ "text": "您好，我是人工客服，请讲" }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["seq"], 1);

    // 3b) 客服端会话详情：游客摘要 + 已发出的回复（客服端对话界面就是读这个）。
    let (s, v) = get_support(&srv.addr, "/v1/support/sess-chain-1", &tok);
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "human");
    assert_eq!(v["data"]["visitor_summary"], "我要找人工");
    assert_eq!(v["data"]["assigned_to"], "kefu-a");
    assert_eq!(v["data"]["visitor_pseudo"], "pseudo-anon-1234");
    let rep = v["data"]["replies"].as_array().unwrap();
    assert_eq!(rep.len(), 1);
    assert_eq!(rep[0]["text"], "您好，我是人工客服，请讲");
    assert_eq!(v["data"]["next_after"], 1);

    // 4) 游客轮询收到（增量 after=0），状态 human。
    let (s, v) = get(&srv.addr, "/v1/visitor/messages?session_key=sess-chain-1&after=0");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "human");
    let msgs = v["data"]["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["text"], "您好，我是人工客服，请讲");
    assert_eq!(v["data"]["next_after"], 1);

    // 5) 再用 after=1 轮询：拿不到旧消息（增量语义，不重复刷屏）。
    let (_, v) = get(&srv.addr, "/v1/visitor/messages?session_key=sess-chain-1&after=1");
    assert!(v["data"]["messages"].as_array().unwrap().is_empty());
}

#[test]
fn plans_and_quota_are_admin_only() {
    let srv = start_server("plans");
    // 没有客服 token：游客端 / 商家端都进不去（不是靠界面藏入口）。
    let (s, v) = get(&srv.addr, "/v1/plans");
    assert_eq!(s, 401, "游客端不能读套餐列表：{v}");
    assert_eq!(v["code"], code::SUPPORT_TOKEN_INVALID);
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let tok = token_of(&va);
    let (s, v) = get_support(&srv.addr, "/v1/plans", &tok);
    assert_eq!(s, 200);
    let plans = v["data"].as_array().unwrap();
    assert!(plans.iter().any(|p| p["plan_id"] == "free"));
    assert!(plans.iter().any(|p| p["plan_id"] == "pro"));
    // 金额一律整数分（9900 = 99.00 元）。
    let pro = plans.iter().find(|p| p["plan_id"] == "pro").unwrap();
    assert_eq!(pro["price_cents"], 9900);
}

#[test]
fn mock_fail_and_cancel_follow_order_state_machine() {
    let srv = start_server("fail");
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let tok = token_of(&va);
    let (_, v) = post_support(
        &srv.addr,
        "/v1/billing/orders",
        &tok,
        serde_json::json!({ "plan_id": "pro" }),
    );
    let order = v["data"]["order_id"].as_str().unwrap().to_string();
    // mock-fail 后仍 pending（可重试）。
    let (s, v) = post_support(
        &srv.addr,
        &format!("/v1/billing/orders/{order}/mock-fail"),
        &tok,
        serde_json::json!({}),
    );
    assert_eq!(s, 200);
    assert_eq!(v["data"]["status"], "pending");
    // 取消 → cancelled；再支付 → 409 非法状态。
    let (s, v) = post_support(
        &srv.addr,
        &format!("/v1/billing/orders/{order}/cancel"),
        &tok,
        serde_json::json!({}),
    );
    assert_eq!(s, 200);
    assert_eq!(v["data"]["status"], "cancelled");
    let (s, v) = post_support(
        &srv.addr,
        &format!("/v1/billing/orders/{order}/mock-pay"),
        &tok,
        serde_json::json!({}),
    );
    assert_eq!(s, 409);
    assert_eq!(v["code"], code::ORDER_ILLEGAL_STATE);
}

/// 游客端只有 `X-App-Token`：客服管理 / 计费管理接口一律 401（确定错误码），
/// 证明「界面藏入口」不是唯一防线 —— 调用面本身就进不去。
#[test]
fn visitor_token_cannot_reach_admin_endpoints() {
    let srv = start_server("visitor-deny");
    let cases = [
        ("GET", "/v1/support/pending"),
        ("GET", "/v1/support/mine"),
        ("GET", "/v1/support/sess-x"),
        ("GET", "/v1/plans"),
        ("POST", "/v1/quota/consume"),
        ("POST", "/v1/billing/plan"),
        ("POST", "/v1/billing/orders"),
        ("GET", "/v1/billing/orders/o-x"),
        ("POST", "/v1/billing/orders/o-x/mock-pay"),
        ("POST", "/v1/billing/orders/o-x/cancel"),
    ];
    for (method, path) in cases {
        let (s, v) = if method == "GET" {
            get(&srv.addr, path)
        } else {
            post(&srv.addr, path, serde_json::json!({}))
        };
        assert_eq!(s, 401, "{method} {path} 游客端不应可达：{v}");
        assert_eq!(v["code"], code::SUPPORT_TOKEN_INVALID, "{method} {path}");
    }

    // 游客端真正需要的接口照常可用：转人工、轮询回复、查剩余次数。
    let (s, v) = request_human(&srv.addr, "sess-vd-1", "shop-1");
    assert_eq!(s, 200, "{v}");
    let (s, v) = get(&srv.addr, "/v1/visitor/messages?session_key=sess-vd-1&after=0");
    assert_eq!(s, 200, "{v}");
    let (s, v) = get(&srv.addr, "/v1/quota");
    assert_eq!(s, 200, "{v}");
    assert!(v["data"].get("quota_used").is_none(), "游客端不该看到内部计数：{v}");
    assert!(v["data"].get("plan_id").is_none(), "游客端不该看到套餐标识：{v}");
}

/// 游客端调用面 = 白名单（唯一一处在 `VisitorClient::ALLOWED_PATHS`）：
/// 客服 / 计费 / 健康检查 / 商家管理路径都不在白名单里。
#[test]
fn visitor_surface_equals_whitelist() {
    use sanguai_infrastructure::http_client::VisitorClient;
    for p in [
        "/v1/ping",
        "/v1/chat",
        "/v1/support/request",
        "/v1/visitor/messages",
        "/v1/quota",
    ] {
        assert!(VisitorClient::allows_path(p), "白名单漏了 {p}");
    }
    for p in [
        "/healthz",
        "/v1/support/login",
        "/v1/support/pending",
        "/v1/support/mine",
        "/v1/support/claim",
        "/v1/support/sess-1/reply",
        "/v1/plans",
        "/v1/quota/consume",
        "/v1/billing/plan",
        "/v1/billing/orders",
        "/v1/billing/orders/o-1/mock-pay",
        "/v1/shops",
        "/v1/report/weekly",
        "/v1/events",
    ] {
        assert!(!VisitorClient::allows_path(p), "游客端不该有 {p} 这条调用面");
    }
    // 查询串不影响判定（增量拉回复带 ?session_key=&after=）。
    assert!(VisitorClient::allows_path(
        "/v1/visitor/messages?session_key=s&after=0"
    ));
}

/// 待接待列表排序：等得久的在前。这里只做形状断言（CI 时间抖动大，
/// 精确排序由 support.rs 的单元测试覆盖）。
#[test]
fn pending_list_shape_is_stable() {
    let srv = start_server("shape");
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let tok = token_of(&va);
    request_human(&srv.addr, "sess-s1", "shop-1");
    request_human(&srv.addr, "sess-s2", "shop-2");
    let (s, v) = get_support(&srv.addr, "/v1/support/pending", &tok);
    assert_eq!(s, 200);
    let items = v["data"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for it in items {
        for key in [
            "session_id",
            "visitor_pseudo",
            "wait_ms",
            "last_message_summary",
            "shop_id",
            "shop_name",
            "state",
            "created_ms",
        ] {
            assert!(it.get(key).is_some(), "待接待项缺字段 {key}：{it}");
        }
        assert_eq!(it["state"], "waiting_human");
    }
}

// ---------------- 商家上下文（单商家自营，旁路挂接） ----------------
//
// 这条用例是「商家端点真的写回后台」的闭环证据：注册一家店 → 读额度（数字来自
// 计费存储）→ 换小妖并读回 → 问一句生成自动回复 → 商家端看得到自动回复 →
// 转人工（bot → waiting_human）→ 人工回复（waiting_human → human，首次回复自动接单）
// → 商家端与客服端看到**同一份**会话状态。

fn put(addr: &str, path: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    do_read(
        ureq::put(&format!("http://{addr}{path}"))
            .set("X-App-Token", DEFAULT_TOKEN)
            .send_json(body),
    )
}

#[test]
fn merchant_endpoints_write_back_to_backend() {
    let srv = start_server("merchant");
    // 1) 注册一家店（商家自营）。
    let (s, v) = post(
        &srv.addr,
        "/v1/shops",
        serde_json::json!({
            "name": "商家对接测试铺",
            "type": "特产零售",
            "monster": "baibu",
            "phone": "0570-1234567",
            "questions": ["几点开门", "能寄快递吗"]
        }),
    );
    assert_eq!(s, 200, "{v}");
    let shop_id = v["data"]["id"].as_str().unwrap().to_string();
    assert_eq!(v["data"]["monster"], "baibu");

    // 2) 商家额度：套餐名 / 总额 / 已用 / 剩余都来自后台计费存储。
    //    额度按店记，所以商家端带本店 id 拉。
    let (s, v) = get(&srv.addr, &format!("/v1/merchant/quota?shop_id={shop_id}"));
    assert_eq!(s, 200, "{v}");
    let total = v["data"]["quota_total"].as_u64().unwrap();
    let used = v["data"]["quota_used"].as_u64().unwrap();
    let remain = v["data"]["quota_remaining"].as_u64().unwrap();
    assert!(!v["data"]["plan_name"].as_str().unwrap().is_empty());
    assert_eq!(total, used + remain, "剩余 + 已用必须等于总额：{v}");

    // 3) 换小妖：写回店铺聚合，再读回来是新的那只。
    let (s, v) = put(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/monster"),
        serde_json::json!({ "monster": "yaguai" }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["monster"], "yaguai");
    let (_, v) = get(&srv.addr, &format!("/v1/shops/{shop_id}"));
    assert_eq!(v["data"]["monster"], "yaguai", "店铺聚合里的小妖应已改：{v}");
    let (_, v) = get(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/monster"),
    );
    assert_eq!(v["data"]["monster"], "yaguai");
    assert!(v["data"]["options"].as_array().unwrap().len() >= 3);
    // 不认识的小妖要给确定错误码，不能静默接受。
    let (s, v) = put(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/monster"),
        serde_json::json!({ "monster": "不存在的妖" }),
    );
    assert_eq!(s, 400, "{v}");
    assert_eq!(v["code"].as_u64().unwrap(), code::BAD_REQUEST as u64);

    // 4) 本店问一句 → 落咨询记录 → 商家端「自动回复记录」看得到。
    let (s, v) = post(
        &srv.addr,
        "/v1/chat",
        serde_json::json!({
            "context": "shop",
            "shop_id": shop_id,
            "monster": "yaguai",
            "message": "能寄快递吗"
        }),
    );
    assert_eq!(s, 200, "{v}");
    assert!(!v["data"]["answer"].as_str().unwrap().is_empty());
    let (s, v) = get(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/auto-replies?limit=20"),
    );
    assert_eq!(s, 200, "{v}");
    let recs = v["data"].as_array().unwrap();
    let hit = recs
        .iter()
        .find(|r| r["user"] == "能寄快递吗")
        .expect("商家端应看得到本店自动回复记录");
    assert_eq!(hit["shop_id"], shop_id);
    assert!(!hit["answer"].as_str().unwrap().is_empty());

    // 5) 未开会话时 GET 会话是 bot（合成视图），不是 404。
    let (s, v) = get(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/session"),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "bot");

    // 6) 点转人工：bot → waiting_human。后台状态必须真的变了。
    let (s, v) = post(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/session"),
        serde_json::json!({ "shop_id": shop_id, "message": "能寄快递吗" }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "waiting_human");
    assert_eq!(v["data"]["last_message_summary"], "能寄快递吗");
    let (_, v) = get(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/session"),
    );
    assert_eq!(v["data"]["state"], "waiting_human");
    // 客服端待接待列表里也应出现这条（同一份 SupportStore）。
    let (_, va) = login(&srv.addr, "kefu-a", "pass-a");
    let tok = token_of(&va);
    let (_, v) = get_support(&srv.addr, "/v1/support/pending", &tok);
    assert!(
        v["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["session_id"] == format!("shop-{shop_id}")),
        "客服端应看得到商家转的人工会话：{v}"
    );

    // 7) 商家发第一句：waiting_human → human（自动接单），后台回写并读得回来。
    let (s, v) = post(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/reply"),
        serde_json::json!({ "text": "能寄，顺丰次日达" }),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "human");
    let replies = v["data"]["replies"].as_array().unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["text"], "能寄，顺丰次日达");
    let (_, v) = get(
        &srv.addr,
        &format!("/v1/merchant/shops/{shop_id}/session"),
    );
    assert_eq!(v["data"]["state"], "human");

    // 8) 消费者（客服端会话详情）看到的是同一条会话、同一句回复。
    let (s, v) = get_support(
        &srv.addr,
        &format!("/v1/support/shop-{shop_id}"),
        &tok,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["state"], "human");
    assert_eq!(v["data"]["replies"][0]["text"], "能寄，顺丰次日达");

    // 9) 商家端点不在游客白名单里（不是靠界面藏入口）。
    use sanguai_infrastructure::http_client::VisitorClient;
    assert!(!VisitorClient::allows_path("/v1/merchant/quota"));
    assert!(!VisitorClient::allows_path(&format!(
        "/v1/merchant/shops/{shop_id}/session"
    )));
}

/// 额度按店拆分：A 店把额度打满后，B 店照样能问，
/// 两家的「已用」各记各的——这是「跨店不再互相占用额度」的证据。
#[test]
fn quota_is_isolated_between_shops() {
    let srv = start_server("quota_per_shop");
    // 两家店各注册一次。
    //
    // 注意：`POST /v1/shops` 生成的店铺 id 精确到秒（`custom-<年月日时分秒>`），
    // 同一秒内注册两家会拿到同一个 id，后面的店直接覆盖前面的店——那样测的
    // 就不是「两家店」了。这里故意跨过一秒再注册第二家，确保确实是两家店。
    let mut ids = Vec::new();
    for (i, name) in ["跨店验证甲铺", "跨店验证乙铺"].iter().enumerate() {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(1100));
        }
        let (s, v) = post(
            &srv.addr,
            "/v1/shops",
            serde_json::json!({
                "name": name,
                "type": "特产零售",
                "monster": "baibu",
                "phone": "0570-0000000",
                "questions": ["几点开门"]
            }),
        );
        assert_eq!(s, 200, "注册店铺失败：{v}");
        assert_eq!(v["data"]["name"], *name, "返回的应是刚注册的这家店：{v}");
        ids.push(v["data"]["id"].as_str().unwrap().to_string());
    }
    let (shop_a, shop_b) = (ids[0].clone(), ids[1].clone());
    assert_ne!(
        shop_a, shop_b,
        "两家店必须拿到不同的 id，否则这条用例证明不了「跨店隔离」"
    );

    // A 店连着提问，直到额度用完（演示套餐每店 20 次）。
    let mut a_ok = 0;
    let mut exhausted = None;
    for i in 0..40 {
        let (s, v) = post(
            &srv.addr,
            "/v1/chat",
            serde_json::json!({
                "context": "shop",
                "shop_id": shop_a,
                "monster": "baibu",
                "message": format!("几点开门（第 {} 次）", i + 1)
            }),
        );
        if s == 200 {
            a_ok += 1;
        } else {
            exhausted = Some((s, v));
            break;
        }
    }
    let (es, ev) = exhausted.expect("A 店额度应该有打满的时候");
    assert_eq!(es, 402, "额度用尽应回 402：{ev}");
    assert_eq!(ev["code"].as_u64().unwrap(), code::QUOTA_EXHAUSTED as u64);
    assert_eq!(a_ok, 20, "每店每天 20 次：A 店应正好问满 20 次，实际 {a_ok}");

    // A 店已用 20、剩余 0。
    let (s, v) = get(&srv.addr, &format!("/v1/merchant/quota?shop_id={shop_a}"));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["quota_used"], 20, "A 店应记满 20 次：{v}");
    assert_eq!(v["data"]["quota_remaining"], 0);

    // B 店没问过：额度一点没被占，仍然能正常提问。
    let (s, v) = get(&srv.addr, &format!("/v1/merchant/quota?shop_id={shop_b}"));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["quota_used"], 0, "B 店不应被 A 店占额度：{v}");
    assert_eq!(
        v["data"]["quota_remaining"], 20,
        "B 店额度应完整保留：{v}"
    );
    let (s, v) = post(
        &srv.addr,
        "/v1/chat",
        serde_json::json!({
            "context": "shop",
            "shop_id": shop_b,
            "monster": "baibu",
            "message": "几点开门"
        }),
    );
    assert_eq!(s, 200, "A 店打满后 B 店必须还能问：{v}");
    let (s, v) = get(&srv.addr, &format!("/v1/merchant/quota?shop_id={shop_b}"));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["quota_used"], 1, "B 店只该记自己这 1 次：{v}");

    // A 店还是满的，不会被 B 店「蹭」出额度。
    let (s, v) = get(&srv.addr, &format!("/v1/merchant/quota?shop_id={shop_a}"));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"]["quota_used"], 20, "A 店应保持 20：{v}");
}
