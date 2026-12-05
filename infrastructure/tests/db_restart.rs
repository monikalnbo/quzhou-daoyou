//! 跨进程重启落库验收（v0.3.0 数据库落地，问题 1）。
//!
//! 只做一件事：**起真后台进程 → 写状态 → 杀进程 → 用同一个数据目录重启 →
//! 把状态读回来**。全程三样东西都是真的：真 exe、真 HTTP、真 sled 文件；
//! 测试进程本身不持有任何内存状态，所以「重启后还在」只可能来自磁盘。
//!
//! 覆盖四块原先只在内存里的状态：
//! * 客服登录 token（重启后原 token 仍有效）；
//! * 客服会话状态机（`waiting_human → human` 重启后仍是 `human`，且属于原客服）；
//! * 计费额度（按 `shop_id` 记的已用次数重启后还是 1）；
//! * 商家工单队列（已接受的工单重启后仍在，状态 `accepted`）。
//!
//! 两次启动用的是**同一个 `SANXIAOYAO_DATA_DIR`**、**不同端口**；
//! 第二次启动不报错即证明迁移幂等（`SCHEMA_VERSION` 门闩 + 只增不改的键）。
//!
//! exe 路径由环境变量给出（与三进程链路同一套约定）：
//! `SANGUAI_CHAIN_SERVER_EXE`。未设置时跳过并说明（本机不编译，CI 才跑）。

#![cfg(feature = "http-server")]

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const APP_TOKEN: &str = "sanguai-demo";

fn server_exe() -> String {
    match std::env::var("SANGUAI_CHAIN_SERVER_EXE") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            eprintln!("跳过跨进程重启验收：没有设置 SANGUAI_CHAIN_SERVER_EXE（CI 里指向分发包里的 exe）");
            std::process::exit(0);
        }
    }
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let p = l.local_addr().unwrap().port();
    drop(l);
    p
}

fn wait_healthy(port: u16, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(resp) = ureq::get(&format!("http://127.0.0.1:{port}/healthz"))
            .timeout(Duration::from_millis(500))
            .call()
        {
            if resp.status() == 200 {
                return true;
            }
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// 读子进程输出前三行：起不来时把原因带进断言，别只留一句「没就绪」。
fn log_text(log: &std::path::Path) -> String {
    let raw = std::fs::read_to_string(log).unwrap_or_else(|_| "<没有输出文件>".to_string());
    let tail: String = raw.lines().take(5).collect::<Vec<_>>().join("\n");
    if tail.trim().is_empty() {
        "<空>".to_string()
    } else {
        tail
    }
}

/// 起一个 `sanguai-server --headless`，数据目录固定、端口随机。
/// 输出写文件而不是管道：进程先写满管道缓冲区再退出会卡死。
fn boot(exe: &str, data_dir: &std::path::Path, port: u16, log: &std::path::Path) -> Child {
    let out = std::fs::File::create(log).expect("创建 server 输出文件失败");
    let err = out.try_clone().expect("复制输出文件句柄失败");
    Command::new(exe)
        .arg("--headless")
        .env("SANGUAI_PORT", port.to_string())
        .env("SANXIAOYAO_DATA_DIR", data_dir)
        // `cargo test` 会给**测试进程**设 `LD_LIBRARY_PATH=target/debug/deps`，
        // 子进程会继承它，于是分发包里的 exe 去加载 debug 版 `libsanguai_*.so`，
        // 和 release 版二进制混搭后起不来（CI 上表现为「60 秒没就绪」且日志为空）。
        // 分发包的 exe 本来就靠 rpath（`$ORIGIN`）找同目录 .so，这里显式清掉即可。
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("LD_PRELOAD")
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .spawn()
        .unwrap_or_else(|e| panic!("起不了 server 子进程 {exe}：{e}"))
}

/// 停机并返回它写出来的日志原文。
///
/// Unix 发 SIGTERM（走 `ShutdownHook` 优雅刷盘）；Windows 用 `taskkill /F` 强杀，
/// 这反而更严格：每次写操作都已同步 flush，不靠「停机时补刷」也必须在盘上。
fn stop(child: &mut Child, name: &str, log: &std::path::Path) -> String {
    let pid = child.id();
    #[cfg(unix)]
    {
        let status = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .expect("发送 SIGTERM 失败");
        assert!(status.success(), "kill -TERM {pid} 失败");
    }
    #[cfg(windows)]
    {
        let status = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .status()
            .expect("taskkill 失败");
        assert!(status.success(), "taskkill /F {pid} 失败");
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait().expect("等待 server 退出失败") {
            Some(_) => break,
            None if Instant::now() > deadline => {
                let _ = child.kill();
                panic!("{name} 收到停机信号后 20 秒没退出");
            }
            None => {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    std::fs::read_to_string(log).unwrap_or_default()
}

fn read(resp: Result<ureq::Response, ureq::Error>) -> (u16, serde_json::Value) {
    let (status, text) = match resp {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(c, r)) => (c, r.into_string().unwrap_or_default()),
        Err(e) => panic!("传输错误：{e}"),
    };
    let v: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| panic!("响应不是 JSON（HTTP {status}）：{text}"));
    (status, v)
}

fn get(port: u16, path: &str) -> (u16, serde_json::Value) {
    read(
        ureq::get(&format!("http://127.0.0.1:{port}{path}"))
            .set("X-App-Token", APP_TOKEN)
            .call(),
    )
}

fn get_support(port: u16, path: &str, token: &str) -> (u16, serde_json::Value) {
    read(
        ureq::get(&format!("http://127.0.0.1:{port}{path}"))
            .set("X-App-Token", APP_TOKEN)
            .set("X-Support-Token", token)
            .call(),
    )
}

fn post(port: u16, path: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    read(
        ureq::post(&format!("http://127.0.0.1:{port}{path}"))
            .set("X-App-Token", APP_TOKEN)
            .send_json(body),
    )
}

fn post_support(port: u16, path: &str, token: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    read(
        ureq::post(&format!("http://127.0.0.1:{port}{path}"))
            .set("X-App-Token", APP_TOKEN)
            .set("X-Support-Token", token)
            .send_json(body),
    )
}

#[test]
fn state_survives_real_process_restart_on_same_data_dir() {
    let exe = server_exe();
    let tmp = std::env::temp_dir().join(format!(
        "sanguai_db_restart_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let data_dir = tmp.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    eprintln!(
        "==== 跨进程重启验收：exe={exe} 数据目录={} ====",
        data_dir.display()
    );

    let shop_id = "shop-restart";
    let session_key = "sess-restart-40402";
    let port1 = free_port();
    let port2 = free_port();
    let port3 = free_port();
    let log1 = tmp.join("boot1.log");
    let log2 = tmp.join("boot2.log");
    let log3 = tmp.join("boot3.log");

    // ---------------- 第一次启动：写入状态 ----------------
    eprintln!("==== 第 1 次启动（端口 {port1}）：登录 → 转人工 → 接单 → 用工单 → 耗 1 次额度 ====");
    let mut srv = boot(&exe, &data_dir, port1, &log1);
    assert!(
        wait_healthy(port1, Duration::from_secs(60)),
        "第 1 次启动 60 秒内没有就绪；子进程输出：\n{}",
        log_text(&log1)
    );

    // 额度：POST /v1/quota/consume?shop_id=...（带客服 token，走 billing_admin_routes）。
    // 先把 token 拿到手，再按真实接线调用。
    let (st, login) = post(
        port1,
        "/v1/support/login",
        serde_json::json!({ "username": "kefu", "password": "sanxiao123" }),
    );
    assert_eq!(st, 200, "客服登录失败：{login}");
    let token = login["data"]["token"]
        .as_str()
        .expect("登录响应里没有 token")
        .to_string();

    let (st, req) = post(
        port1,
        "/v1/support/request",
        serde_json::json!({
            "session_key": session_key,
            "shop_id": shop_id,
            "channel": "visitor",
            "visitor_pseudo": "pseudo-restart",
            "message": "我要找人工"
        }),
    );
    assert_eq!(st, 200, "转人工失败：{req}");
    assert_eq!(req["data"]["state"], "waiting_human", "转人工后状态不对：{req}");

    let (st, claimed) = post_support(
        port1,
        "/v1/support/claim",
        &token,
        serde_json::json!({ "session_id": session_key }),
    );
    assert_eq!(st, 200, "接单失败：{claimed}");
    assert_eq!(claimed["data"]["state"], "human", "接单后状态不对：{claimed}");
    assert_eq!(claimed["data"]["assigned_to"], "kefu");

    let (st, quota) = post_support(
        port1,
        &format!("/v1/quota/consume?shop_id={shop_id}"),
        &token,
        serde_json::json!({}),
    );
    assert_eq!(st, 200, "消耗额度失败：{quota}");
    assert_eq!(quota["data"]["quota_used"], 1);

    let (st, ticket) = post(
        port1,
        "/v1/handoffs",
        serde_json::json!({
            "session_id": session_key,
            "shop_id": shop_id,
            "reason": "user_request"
        }),
    );
    assert_eq!(st, 200, "建工单失败：{ticket}");
    let ticket_id = ticket["data"]["ticket_id"]
        .as_str()
        .expect("工单响应里没有 ticket_id")
        .to_string();
    let (st, accepted) = post(
        port1,
        "/v1/handoffs/accept",
        serde_json::json!({ "ticket_id": ticket_id }),
    );
    assert_eq!(st, 200, "接受工单失败：{accepted}");
    assert_eq!(accepted["data"]["status"], "accepted");

    let out1 = stop(&mut srv, "第 1 次启动", &log1);
    eprintln!("[第 1 次启动退出输出]\n{out1}");

    // ---------------- 第二次启动：同一数据目录、不同端口 ----------------
    eprintln!("==== 第 2 次启动（端口 {port2}，同一数据目录）：读回状态 ====");
    let mut srv2 = boot(&exe, &data_dir, port2, &log2);
    assert!(
        wait_healthy(port2, Duration::from_secs(60)),
        "第 2 次启动 60 秒内没有就绪（同目录重启失败）；子进程输出：\n{}",
        log_text(&log2)
    );

    // 1) 登录态：原 token 仍有效，且对应账号还是 kefu。
    let (st, mine) = get_support(port2, "/v1/support/mine", &token);
    assert_eq!(st, 200, "重启后原客服 token 失效了：{mine}");

    // 2) 会话状态机：仍是 human，仍属于 kefu，且不在待接待队列里。
    let (st, conv) = get_support(port2, &format!("/v1/support/{session_key}"), &token);
    assert_eq!(st, 200, "重启后读不到会话：{conv}");
    assert_eq!(conv["data"]["state"], "human", "重启后会话状态没保住：{conv}");
    assert_eq!(conv["data"]["assigned_to"], "kefu", "重启后接单客服丢了：{conv}");
    let (st, pending) = get_support(port2, "/v1/support/pending", &token);
    assert_eq!(st, 200);
    assert!(
        !pending["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["session_id"] == session_key),
        "重启后 human 会话被错误地退回待接待：{pending}"
    );

    // 3) 计费额度：按店记的已用次数还是 1。
    let (st, quota) = get(port2, &format!("/v1/merchant/quota?shop_id={shop_id}"));
    assert_eq!(st, 200, "重启后读额度失败：{quota}");
    assert_eq!(
        quota["data"]["quota_used"], 1,
        "重启后额度已用次数不对：{quota}"
    );

    // 4) 工单队列：工单还在，状态 accepted。
    let (st, list) = get(port2, &format!("/v1/handoffs?shop_id={shop_id}"));
    assert_eq!(st, 200, "重启后读工单失败：{list}");
    let found = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["ticket_id"] == ticket_id.as_str())
        .unwrap_or_else(|| panic!("重启后工单 {ticket_id} 不见了：{list}"));
    assert_eq!(found["status"], "accepted", "工单状态没保住：{found}");

    let out2 = stop(&mut srv2, "第 2 次启动", &log2);
    eprintln!("[第 2 次启动输出]\n{out2}");

    // ---------------- 第三次启动：迁移幂等，重复启动不报错 ----------------
    eprintln!("==== 第 3 次启动（端口 {port3}，同一数据目录）：迁移幂等 ====");
    let mut srv3 = boot(&exe, &data_dir, port3, &log3);
    assert!(
        wait_healthy(port3, Duration::from_secs(60)),
        "第 3 次启动失败（迁移不幂等？）；子进程输出：\n{}",
        log_text(&log3)
    );
    // 数据仍在（说明第 2 次启动没有把库重建 / 清空）。
    let (st, again) = get_support(port3, &format!("/v1/support/{session_key}"), &token);
    assert_eq!(st, 200, "第 3 次启动后会话丢了：{again}");
    assert_eq!(again["data"]["state"], "human");
    let out3 = stop(&mut srv3, "第 3 次启动", &log3);
    eprintln!("[第 3 次启动输出]\n{out3}");

    eprintln!(
        "跨进程重启验收通过：token 有效 / 会话 state=human（kefu）/ 额度已用=1 / 工单 accepted / 三次启动均正常"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}
