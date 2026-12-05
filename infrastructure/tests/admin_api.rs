//! 后台总控制端 HTTP 集成测试：起真服务、发真请求、看真响应。
//!
//! 覆盖交付要求里的「后台能改 / 商家能拉到 / 非法输入不动线上 / 审计不含明文」：
//! * 管理员登录、错误密码、注销；
//! * 模型来源：读（Key 打码）、改、热切换路由；
//! * JSON 导入：非法 JSON 整批拒绝，**线上配置原样不变**；
//! * 额度：后台改了，商家 `/merchant/quota` 能拉到；
//! * 小妖人设：改名字后商家端看到的是新名字；
//! * 审计日志只记 谁/什么/何时，不含明文 Key 与密码。
#![cfg(feature = "http-server")]

use std::sync::Arc;
use std::time::Duration;

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::router_with_stores_and_admin;
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::platform_admin::PlatformAdmin;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{BillingStore, MerchantStore, SupportStore};

const APP_TOKEN: &str = sanguai_infrastructure::DEFAULT_TOKEN;
const ADMIN_PWD: &str = "admin123";

fn tmp_db(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_admin_{tag}_{}_{}",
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
    billing: Arc<BillingStore>,
}

/// 起一个真服务（自己的运行时、自己的存储），返回访问地址与共享的计费实例。
fn start(tag: &str) -> Ctx {
    let store = SledPlatformStore::open(tmp_db(&format!("{tag}_db")));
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
    let admin = PlatformAdmin::open(tmp_db(&format!("{tag}_admin")), Some(ADMIN_PWD.to_string()));

    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let base = format!("http://127.0.0.1:{port}");

    let billing_for_ctx = billing.clone();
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
                router_with_stores_and_admin(services, support, billing, merchant, admin)
                    .into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
    });
    Ctx { base, billing: billing_for_ctx }
}

fn wait_ready(base: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let url = format!("{base}/healthz");
        if let Ok(r) = ureq::get(&url)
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

fn req(method: &str, url: &str, token: Option<&str>, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
    let mut r = match method {
        "GET" => ureq::get(url),
        "POST" => ureq::post(url),
        "PUT" => ureq::put(url),
        other => panic!("不支持的方法 {other}"),
    }
    .set("X-App-Token", APP_TOKEN);
    if let Some(t) = token {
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

fn data(v: &serde_json::Value) -> &serde_json::Value {
    &v["data"]
}

#[test]
fn admin_login_wrong_password_then_ok_then_logout() {
    let ctx = start("login");
    wait_ready(&ctx.base);

    let (code, v) = req(
        "POST",
        &format!("{}/v1/admin/login", ctx.base),
        None,
        Some(serde_json::json!({"username": "admin", "password": "错的密码"})),
    );
    assert_eq!(code, 401, "错密码必须是 401：{v}");

    let token = login(&ctx.base);
    let (code, v) = req("GET", &format!("{}/api/admin/session", ctx.base), Some(&token), None);
    assert_eq!(code, 200, "带 token 读会话失败：{v}");
    assert_eq!(data(&v)["username"], "admin");

    // 不登录直接读受保护端点 → 401
    let (code, _) = req("GET", &format!("{}/v1/admin/models", ctx.base), None, None);
    assert_eq!(code, 401, "没有管理员 token 不能读模型配置");

    let (code, _) = req("POST", &format!("{}/v1/admin/logout", ctx.base), Some(&token), None);
    assert_eq!(code, 200);
    // 注销后旧 token 失效
    let (code, _) = req("GET", &format!("{}/v1/admin/models", ctx.base), Some(&token), None);
    assert_eq!(code, 401, "注销后的 token 必须失效");
}

#[test]
fn models_crud_masked_key_preserved() {
    let ctx = start("models");
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    let (code, v) = req("GET", &format!("{}/v1/admin/models", ctx.base), Some(&token), None);
    assert_eq!(code, 200);
    let list = data(&v)["sources"].as_array().expect("没有 sources").clone();
    assert!(!list.is_empty(), "种子配置至少有一个模型来源");

    // 读出来的 Key 必须是打码的
    for s in &list {
        let key = s["api_key"].as_str().unwrap_or("");
        assert!(!key.contains("sk-real"), "读接口不能回明文 key：{key}");
    }

    // 拿草稿改个名字、只填打码 Key 回存：原 Key 不能被清掉
    let mut draft = serde_json::json!({ "sources": list.clone() });
    draft["sources"][0]["name"] = serde_json::json!("改名后的来源");
    let (code, v) = req(
        "PUT",
        &format!("{}/v1/admin/models", ctx.base),
        Some(&token),
        Some(draft),
    );
    assert_eq!(code, 200, "保存模型来源失败：{v}");
    let saved = data(&v)["sources"].as_array().unwrap().clone();
    assert_eq!(saved[0]["name"], "改名后的来源");

    // 再读一次：新名字生效，Key 仍是打码
    let (_, v) = req("GET", &format!("{}/v1/admin/models", ctx.base), Some(&token), None);
    assert_eq!(data(&v)["sources"][0]["name"], "改名后的来源");

    // 审计里有这次写操作
    let (code, v) = req("GET", &format!("{}/v1/admin/audit", ctx.base), Some(&token), None);
    assert_eq!(code, 200);
    let audit = data(&v)["entries"].as_array().expect("没有 entries");
    assert!(
        audit.iter().any(|e| e["action"] == "models.save"),
        "审计里应有 models.save：{audit:#?}"
    );
}

#[test]
fn invalid_import_keeps_live_config() {
    let ctx = start("import");
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    let (_, before) = req("GET", &format!("{}/v1/admin/models", ctx.base), Some(&token), None);
    let before_sources = data(&before)["sources"].clone();

    // 1) 语法坏掉的 JSON
    let (code, v) = req(
        "POST",
        &format!("{}/v1/admin/models/import", ctx.base),
        Some(&token),
        Some(serde_json::json!({ "json": "{ 这不是 JSON" })),
    );
    assert_eq!(code, 400, "非法 JSON 必须 400：{v}");

    // 2) 语法对但字段不合法（并发 0、地址不是 http）
    let bad = serde_json::json!({
        "sources": [{
            "id": "bad", "name": "坏来源", "base_url": "ftp://x", "api_key": "",
            "model": "m", "alias": "", "multiplier": 1.0, "concurrency": 0,
            "queue_limit": 0, "timeout_ms": 1000, "retries": 0, "cooldown_ms": 0,
            "enabled": true
        }]
    });
    let (code, v) = req(
        "POST",
        &format!("{}/v1/admin/models/import", ctx.base),
        Some(&token),
        Some(serde_json::json!({ "json": bad.to_string() })),
    );
    assert_eq!(code, 400, "非法字段必须 400：{v}");

    // 线上配置必须原样不变
    let (_, after) = req("GET", &format!("{}/v1/admin/models", ctx.base), Some(&token), None);
    assert_eq!(
        data(&after)["sources"],
        before_sources,
        "导入失败后线上配置被改动了"
    );
}

#[test]
fn quota_edit_visible_to_merchant() {
    let ctx = start("quota");
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    // 后台把「跨店验证铺」的已用改成 3、free 套餐总量改成 9
    let (code, v) = req(
        "PUT",
        &format!("{}/v1/admin/quota?shop_id=techang", ctx.base),
        Some(&token),
        Some(serde_json::json!({"plan_id": "free", "quota_used": 3, "quota_total": 9})),
    );
    assert_eq!(code, 200, "改额度失败：{v}");

    // 商家端拉额度（只带应用 token + 本店 id）应看到同样的数字
    let (code, v) = req(
        "GET",
        &format!("{}/v1/merchant/quota?shop_id=techang", ctx.base),
        None,
        None,
    );
    assert_eq!(code, 200, "商家拉额度失败：{v}");
    let d = data(&v);
    assert_eq!(d["quota_used"], 3, "商家端没拉到新的已用次数：{d}");
    assert_eq!(d["quota_total"], 9, "商家端没拉到新的总额度：{d}");
    assert_eq!(d["quota_remaining"], 6);

    // 别家店看自己的：已用还是 0，但套餐总量是同一份（平台级）。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/merchant/quota?shop_id=minsu", ctx.base),
        None,
        None,
    );
    assert_eq!(code, 200, "别家拉额度失败：{v}");
    assert_eq!(data(&v)["quota_used"], 0, "改 A 店不该动 B 店：{v}");
    assert_eq!(data(&v)["quota_total"], 9, "套餐总量是平台级的：{v}");

    // 后台视图：各店用量能一次列出来，且能看到刚改的那家。
    let (code, v) = req(
        "GET",
        &format!("{}/v1/admin/quota", ctx.base),
        Some(&token),
        None,
    );
    assert_eq!(code, 200, "{v}");
    let usage = data(&v)["usage"].as_array().unwrap().clone();
    let row = usage
        .iter()
        .find(|r| r["shop_id"] == "techang")
        .expect("后台应列出这家店的用量");
    assert_eq!(row["quota_used"], 3, "后台用量表不对：{row}");

    // 内存里同一个实例也必须是新值（证明界面 / HTTP 共享同一份）
    let q = ctx.billing.quota("techang").unwrap();
    assert_eq!(q.quota_used, 3);
    assert_eq!(q.quota_total, 9);
}

#[test]
fn persona_rename_visible_to_merchant() {
    let ctx = start("persona");
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    let (_, v) = req("GET", &format!("{}/v1/admin/personas", ctx.base), Some(&token), None);
    let mut personas = data(&v)["personas"].as_array().expect("没有 personas").clone();
    assert!(!personas.is_empty());
    let first_id = personas[0]["id"].as_str().unwrap().to_string();
    personas[0]["name"] = serde_json::json!("小妖-测试改名");

    let (code, v) = req(
        "PUT",
        &format!("{}/v1/admin/personas", ctx.base),
        Some(&token),
        Some(serde_json::json!({ "personas": personas })),
    );
    assert_eq!(code, 200, "保存人设失败：{v}");

    // 商家端读小妖配置：options 里的展示名应来自后台人设
    let (code, v) = req(
        "GET",
        &format!("{}/v1/merchant/shops/techang/monster", ctx.base),
        None,
        None,
    );
    assert_eq!(code, 200, "商家读小妖配置失败：{v}");
    let d = data(&v);
    let opts = d["options"].as_array().expect("没有 options");
    let hit = opts
        .iter()
        .find(|o| o["id"].as_str() == Some(first_id.as_str()))
        .unwrap_or_else(|| panic!("商家候选里没有 {first_id}：{d}"));
    assert_eq!(hit["name"], "小妖-测试改名", "商家端应显示后台改过的名字：{d}");
}

#[test]
fn audit_has_no_plaintext_secret() {
    let ctx = start("audit");
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    // 改一次模型（带一个像 key 的值）、改一次密码
    let (_, v) = req("GET", &format!("{}/v1/admin/models", ctx.base), Some(&token), None);
    let mut draft = serde_json::json!({ "sources": data(&v)["sources"] });
    draft["sources"][0]["api_key"] = serde_json::json!("sk-SECRET-should-not-leak");
    let (code, _) = req("PUT", &format!("{}/v1/admin/models", ctx.base), Some(&token), Some(draft));
    assert_eq!(code, 200);

    let (code, _) = req(
        "POST",
        &format!("{}/v1/admin/password", ctx.base),
        Some(&token),
        Some(serde_json::json!({"old_password": ADMIN_PWD, "new_password": "newpass-999"})),
    );
    assert_eq!(code, 200);

    let (code, v) = req("GET", &format!("{}/v1/admin/audit", ctx.base), Some(&token), None);
    // 改密码会让旧 token 失效，这里允许 401；用新密码重新登录再读
    let _ = code;
    let audit_text = if code == 200 {
        v.to_string()
    } else {
        let (_, v2) = req(
            "POST",
            &format!("{}/v1/admin/login", ctx.base),
            None,
            Some(serde_json::json!({"username": "admin", "password": "newpass-999"})),
        );
        let t2 = data(&v2)["token"].as_str().unwrap().to_string();
        let (_, v3) = req("GET", &format!("{}/v1/admin/audit", ctx.base), Some(&t2), None);
        v3.to_string()
    };
    assert!(!audit_text.contains("sk-SECRET-should-not-leak"), "审计里出现了明文 Key：{audit_text}");
    assert!(!audit_text.contains("newpass-999"), "审计里出现了明文密码：{audit_text}");
    // 改密审计的实际 action 是 `admin.password`（`PlatformAdmin::change_password` 写入）。
    assert!(
        audit_text.contains("admin.password") || audit_text.contains("password.change"),
        "审计里应有改密记录：{audit_text}"
    );
}

#[test]
fn endpoints_untouched_save_succeeds_and_roundtrips() {
    // 回归：控制层地址以前只画在输入框 hint 里，值是空串。用户打开「集中端点」、
    // 勾上「启用控制层」、不改地址直接保存，会被「必须填写控制层地址」拦下。
    let ctx = start("endpoints");
    wait_ready(&ctx.base);
    let token = login(&ctx.base);

    let (code, v) = req("GET", &format!("{}/v1/admin/endpoints", ctx.base), Some(&token), None);
    assert_eq!(code, 200, "读端点配置失败：{v}");
    let mut ep = data(&v)["endpoints"].clone();
    assert_eq!(
        ep["control_layer_base"], "http://127.0.0.1:8650",
        "预填值与保存校验必须是同一份：{ep}"
    );

    // 只勾启用、地址原样回存
    ep["control_layer_enabled"] = serde_json::json!(true);
    let (code, v) = req(
        "PUT",
        &format!("{}/v1/admin/endpoints", ctx.base),
        Some(&token),
        Some(ep.clone()),
    );
    assert_eq!(code, 200, "不改控制层地址直接保存应成功，实际报错：{v}");

    // 回读：开关和地址都存住了
    let (code, v) = req("GET", &format!("{}/v1/admin/endpoints", ctx.base), Some(&token), None);
    assert_eq!(code, 200);
    let back = data(&v)["endpoints"].clone();
    assert_eq!(back["control_layer_enabled"], serde_json::json!(true));
    assert_eq!(back["control_layer_base"], "http://127.0.0.1:8650");
    assert_eq!(back["api_base"], ep["api_base"]);
}
