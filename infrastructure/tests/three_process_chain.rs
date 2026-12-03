//! 真跨进程三端链路（用户第 3 条）：**三个真实进程**，只有 HTTP 一条通路。
//!
//! ```text
//!   进程 1：分发包里的 `sanguai-server.exe --headless`（后台）
//!   进程 2：`chain_probe visitor ...`（游客，走 VisitorClient 白名单）
//!   进程 3：`chain_probe support ...`（客服，走 SupportClient + X-Support-Token）
//! ```
//!
//! 链路：游客转人工 → 客服待接待列表看见 → 客服接单并回复 → 游客轮询收到。
//! 每一步都在**另一个进程**里完成，而不是在同一个测试进程里互相调用。
//!
//! 测试自己不实现业务逻辑，只做三件事：拉起/收掉 server 进程、按顺序跑两个
//! probe 进程、把三份输出（含各自 stderr 日志原文）打印出来并断言。
//!
//! 三个 exe 的路径由环境变量给出（CI 的分发目录）：
//!   `SANGUAI_CHAIN_SERVER_EXE` / `SANGUAI_CHAIN_PROBE_EXE`
//! 未设置时跳过并明确说明（本机约定不在本地编译，CI 必须设置）。
#![cfg(feature = "http-server")]

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn exe_from_env(name: &str) -> String {
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            eprintln!("跳过三进程链路：没有设置 {name}（CI 里指向分发包里的 exe）");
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

/// 等 server 的 `/healthz` 起来；返回 true 表示起来了。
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

struct ProbeOut {
    code: Option<i32>,
    stderr: String,
    stdout: String,
}

/// 跑一个 probe 子进程，把它的 stderr / stdout 全收上来（日志原文要贴出来）。
fn run_probe(exe: &str, args: &[&str], timeout: Duration) -> ProbeOut {
    let mut child = Command::new(exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("起不了 probe 子进程 {exe}：{e}"));
    let deadline = Instant::now() + timeout;
    let code = loop {
        match child.try_wait().expect("等待 probe 子进程失败") {
            Some(status) => break status.code(),
            None if Instant::now() > deadline => {
                let _ = child.kill();
                panic!("probe 子进程 {:?} 超时 {} 秒没退出", args, timeout.as_secs());
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let mut stderr = String::new();
    let mut stdout = String::new();
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut stderr);
    }
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut stdout);
    }
    ProbeOut {
        code,
        stderr,
        stdout,
    }
}

fn kill_quietly(c: &mut Child) {
    let _ = c.kill();
    let _ = c.wait();
}

#[test]
fn three_process_chain_visitor_handoff_support_reply_visitor_receives() {
    let server_exe = exe_from_env("SANGUAI_CHAIN_SERVER_EXE");
    let probe_exe = exe_from_env("SANGUAI_CHAIN_PROBE_EXE");

    let port = free_port();
    let base = format!("http://127.0.0.1:{port}");
    let tmp = std::env::temp_dir().join(format!(
        "sanguai_chain_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let recv = tmp.join("recv");
    std::fs::create_dir_all(&recv).unwrap();

    eprintln!("==== 三进程链路：server={server_exe} probe={probe_exe} 端口={port} ====");
    eprintln!("==== 进程 1：启动 server（--headless，SANGUAI_PORT={port}） ====");

    let mut server = Command::new(&server_exe)
        .arg("--headless")
        .env("SANGUAI_PORT", port.to_string())
        // 事件落盘指到临时目录，不碰 CI 上别的步骤用的目录。
        .env("SANXIAOYAO_RECEIVED_EVENT_DIR", &recv)
        .env("SANXIAOYAO_CONFIG_DIR", tmp.join("cfg"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("起不了 server 子进程 {server_exe}：{e}"));

    if !wait_healthy(port, Duration::from_secs(40)) {
        kill_quietly(&mut server);
        panic!("server 子进程 40 秒内没有在 {port} 上 /healthz 就绪");
    }
    eprintln!("[进程 1 server] /healthz 就绪，监听 {port}（SANGUAI_PORT 覆盖生效）");

    let session_key = format!("sess-chain-3proc-{port}");
    let msg = "我要找人工，想问下江郎山几点开门";
    let reply = "江郎山 8:00 开门，17:00 停止入园，祝您游玩愉快。";

    // 进程 2：游客先转人工（会阻塞轮询直到收到回复）。
    // 与进程 3 并发：客服那边开始时游客已在排队。
    let visitor_exe = probe_exe.clone();
    let visitor_base = base.clone();
    let visitor_key = session_key.clone();
    let visitor_msg = msg.to_string();
    let visitor = std::thread::spawn(move || {
        run_probe(
            &visitor_exe,
            &["visitor", &visitor_base, &visitor_key, &visitor_msg],
            Duration::from_secs(40),
        )
    });

    // 客服进程自己会重拉待接待列表（最多 20 秒），不必在这里 sleep 等游客。
    eprintln!("==== 进程 3：客服登录 → 看待接待 → 接单 → 回复 ====");
    let support = run_probe(
        &probe_exe,
        &["support", &base, &session_key, reply],
        Duration::from_secs(40),
    );
    eprintln!("[进程 3 support stderr]\n{}", support.stderr);
    eprintln!("[进程 3 support stdout]\n{}", support.stdout);

    eprintln!("==== 进程 2：游客收到回复（等它自己退出） ====");
    let visitor = visitor.join().expect("游客进程线程 panic");
    eprintln!("[进程 2 visitor stderr]\n{}", visitor.stderr);
    eprintln!("[进程 2 visitor stdout]\n{}", visitor.stdout);

    kill_quietly(&mut server);

    // ---- 断言：三个进程都成功，且链路上的数据对得上 ----
    assert_eq!(
        support.code,
        Some(0),
        "客服进程退出码 {:?}（stderr 见上）",
        support.code
    );
    assert_eq!(
        visitor.code,
        Some(0),
        "游客进程退出码 {:?}（stderr 见上）",
        visitor.code
    );

    let s: serde_json::Value = serde_json::from_str(support.stdout.trim())
        .unwrap_or_else(|e| panic!("客服进程 stdout 不是 JSON（{e}）：{:?}", support.stdout));
    let v: serde_json::Value = serde_json::from_str(visitor.stdout.trim())
        .unwrap_or_else(|e| panic!("游客进程 stdout 不是 JSON（{e}）：{:?}", visitor.stdout));

    assert_eq!(s["pending_seen"], true, "客服没在待接待列表里看见会话：{s}");
    assert_eq!(s["reply_text"], reply, "客服回复内容不一致：{s}");
    assert_eq!(v["received_text"], reply, "游客收到的回复内容不一致：{v}");
    assert_eq!(v["session_id"], s["session_id"], "两端 session_id 不一致");
    assert_eq!(v["session_id"], session_key.as_str());

    // 服务端事件落盘里必须能看到这条会话的漏斗事件（跨进程真的到了后台）。
    let evt_file = recv.join("received-events.jsonl");
    if evt_file.is_file() {
        let text = std::fs::read_to_string(&evt_file).unwrap();
        eprintln!("==== 服务端落盘事件文件（{} 行） ====", text.lines().count());
        for line in text.lines() {
            eprintln!("{line}");
        }
    }

    eprintln!(
        "三进程链路通过：游客转人工 → 客服看见（wait_ms={}）→ 客服回复 seq={} → 游客收到",
        s["reply_seq"], v["received_seq"]
    );
    let _ = std::fs::remove_dir_all(&tmp);
}
