//! 端口配置与启动失败（用户第 6 条要求），**三条确定性断言**：
//!
//! 1. 默认端口 8642 生效（不设 `SANGUAI_PORT`）；
//! 2. `SANGUAI_PORT` 覆盖生效（也覆盖非法值回退默认）；
//! 3. 端口被占用时，启动失败给**中文可读错误**且**不 panic**——用在同一端口上
//!    先占一个监听器的方式确定性构造，不依赖「正好撞上系统分配」的竞态。
//!
//! 这些用例都要改进程级环境变量 `SANGUAI_PORT`，所以本文件**合并成一个用例**
//! 顺序执行（并额外加锁，防止以后有人往本文件加用例串环境）。
#![cfg(feature = "http-server")]

use std::sync::Arc;

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::{bind_error_text, resolve_addr, resolve_port, serve};
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::SERVER_PORT;

static PORT_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn tmp_db(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_port_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make_services() -> Arc<SanGuaiServices> {
    let store = SledPlatformStore::open(tmp_db("svc"));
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

/// 服务在 `addr` 上起不来时，返回值（不 panic）必须是中文可读提示。
///
/// 超过 15 秒还没返回说明「端口被占用」这个前置条件没成立（服务真的起来了），
/// 直接判失败，避免 CI 卡到 job 超时。
fn expect_bind_error(addr: &str) -> String {
    let rt = tokio::runtime::Runtime::new().unwrap();
    match rt.block_on(async {
        match tokio::time::timeout(
            std::time::Duration::from_secs(15),
            serve(make_services(), addr),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => panic!("服务不该在 {addr} 上成功启动（15 秒都没报绑定失败）"),
        }
    }) {
        Ok(()) => panic!("服务不该在 {addr} 上启动成功（该端口已被占住）"),
        Err(e) => format!("{e}"),
    }
}

#[test]
fn port_defaults_override_and_busy_error() {
    let _guard = PORT_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let orig = std::env::var_os("SANGUAI_PORT");

    // ---- 断言 1：默认端口 8642 生效 ----
    std::env::remove_var("SANGUAI_PORT");
    assert_eq!(SERVER_PORT, 8642, "默认端口常量必须是 8642");
    assert_eq!(resolve_port(), 8642, "不设 SANGUAI_PORT 时必须用 8642");
    assert_eq!(resolve_addr(), "0.0.0.0:8642", "监听地址必须由 8642 算出");
    eprintln!("默认端口：SERVER_PORT={SERVER_PORT} resolve_port()={}", resolve_port());

    // ---- 断言 2：环境变量覆盖生效（非法值回退默认） ----
    std::env::set_var("SANGUAI_PORT", "18642");
    assert_eq!(resolve_port(), 18642, "SANGUAI_PORT 必须覆盖默认值");
    assert_eq!(resolve_addr(), "0.0.0.0:18642");
    eprintln!("覆盖端口：SANGUAI_PORT=18642 → resolve_port()={}", resolve_port());

    std::env::set_var("SANGUAI_PORT", " 18999 ");
    assert_eq!(resolve_port(), 18999, "两端空格应被 trim 掉");

    for bad in ["abc", "0", "", "70000", "-1"] {
        std::env::set_var("SANGUAI_PORT", bad);
        assert_eq!(
            resolve_port(),
            8642,
            "非法值 {bad:?} 必须回退默认 8642，而不是 panic 或绑到 0"
        );
    }
    eprintln!("非法值回退：abc/0/空/70000/-1 全部回退到 8642");

    // ---- 断言 3：端口被占用 → 中文可读错误，且不 panic ----
    // 确定性构造：先自己占住一个端口，再让服务往同一地址绑。
    let hold = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = hold.local_addr().unwrap().port();
    let busy_addr = format!("127.0.0.1:{busy_port}");
    let msg = expect_bind_error(&busy_addr);
    assert!(msg.contains("端口已被占用"), "错误必须是中文可读提示：{msg}");
    assert!(
        msg.contains("SANGUAI_PORT"),
        "错误里要告诉用户怎么换端口：{msg}"
    );
    assert!(
        msg.contains(&busy_addr),
        "错误里要带上具体地址，用户才知道是哪条：{msg}"
    );
    eprintln!("端口占用错误原文：{msg}");

    // 同一份判定在「中文可读」之外还要经得起 std 错误类型的直接调用。
    let io_err = std::io::Error::new(std::io::ErrorKind::AddrInUse, "in use");
    let direct = bind_error_text(&busy_addr, &io_err);
    assert!(direct.contains("端口已被占用") && direct.contains("SANGUAI_PORT"));
    let perm = bind_error_text("0.0.0.0:80", &std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "denied",
    ));
    assert!(
        perm.contains("没有权限") && perm.contains("SANGUAI_PORT"),
        "{perm}"
    );
    eprintln!("权限不足错误原文：{perm}");

    drop(hold);
    match orig {
        Some(v) => std::env::set_var("SANGUAI_PORT", v),
        None => std::env::remove_var("SANGUAI_PORT"),
    }
}
