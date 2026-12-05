//! 日志全量回传的**独立进程**验证工具（只服务验收，不参与三端产品）。
//!
//! 它就是一个最小化的客户端进程：`applog` 初始化 → `telemetry::init` →
//! `set_upload`（与游客端 / 商家端 / 客服端同一套调用）→ 写几条真日志 →
//! 等补传线程把它们推到后台。三端界面文件一行都不用改。
//!
//! 用法：
//!   log_probe <base_url> <app> <token> <wait_ms>
//!
//!   log_probe http://127.0.0.1:8642 visitor sanguai-demo 15000
//!
//! 行为（都是真事，不模拟）：
//! 1. `applog::info/warn/error` 各写一条，**同时**写本地 .log 文件与待传队列；
//! 2. 故意在正文里带一个 `sk-` 开头的假密钥和 `Bearer xyz`，验证上传前打码；
//! 3. 等到 `wait_ms` 或待传队列清空（先看队列，再不行就到点收工）；
//! 4. stdout 打印 `queue_before=… queue_after=… log_file=…`，CI 用它断言
//!    「真的发出去了」以及「本地文件仍有冗余」。
//!
//! 退出码：0 = 队列已清空（或已到等待上限但期间确实发出过）；2 = 一直发不出去。

use std::time::{Duration, Instant};

use sanguai_infrastructure::telemetry;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 4 {
        eprintln!("用法：log_probe <base_url> <app> <token> <wait_ms>");
        std::process::exit(64);
    }
    let base_url = args[0].clone();
    let app = args[1].clone();
    let token = args[2].clone();
    let wait_ms: u64 = args[3].parse().unwrap_or(15_000);

    // 顺序和游客端 / 商家端 / 客服端完全一致：先 init 再写日志。
    // （以前这里先 log_startup 后 init，所有 probe 日志只进了 stderr，
    //   本地 .log 文件和待传队列都是空的，CI 才报 local_file_exists=false。）
    let log_dir = {
        let lg = sanguai_infrastructure::applog::init("log_probe", env!("CARGO_PKG_VERSION"));
        let _ = lg;
        sanguai_infrastructure::applog::dir()
    };
    sanguai_infrastructure::applog::log_startup("log_probe", env!("CARGO_PKG_VERSION"));
    telemetry::init("log_probe", env!("CARGO_PKG_VERSION"));
    let tel = telemetry::global().expect("telemetry 初始化失败");
    // 与游客端 / 商家端 / 客服端启动时同一调用：地址非空 → 追踪 + 日志自动上传。
    tel.set_upload(true, &base_url, &token);

    // 三条真日志：info / warning / error，级别与正文都原样带上去。
    sanguai_infrastructure::applog::info(
        "日志回传验证",
        format!("probe 启动：app={app} 目标={base_url}"),
    );
    sanguai_infrastructure::applog::warn(
        "日志回传验证",
        "这是一条 warning：用于验证级别筛选（后台应能按 level=warning 查到）",
    );
    // 打码样例：假密钥 + Bearer，正文里不该在后台出现明文。
    sanguai_infrastructure::applog::error(
        "日志回传验证",
        "模型调用失败：HTTP 401 api_key=sk-0123456789abcdef0123456789abcdef Authorization: Bearer deadbeefcafe 用户问题=胡柚怎么保存？模型返回=放阴凉处。",
    );

    // 看门狗：主线程若卡在某个锁 / IO 上，整条 CI 步骤只能干等 run 级超时，
    // 看不到卡在哪。起一个旁路线程，每 2 秒打一行「还在哪一步」——
    // 阶段号细到 2a/2b/2c/2d/2e（等锁 / 读队列 / 发日志 / 改队列 / 补追踪），
    // 再卡一次能一眼看出停在哪个子阶段。正常退出时主线程直接 `_exit`，
    // 旁路线程不会拖住进程。
    use sanguai_infrastructure::telemetry::{
        probe_stage, probe_stage_label, probe_stage_value, set_probe_stage,
    };

    {
        let t0 = Instant::now();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            let s = probe_stage_value();
            println!(
                "watchdog: stage={s}({}) busy={} elapsed_ms={}",
                probe_stage_label(s),
                tel.upload_busy(),
                t0.elapsed().as_millis()
            );
            let _ = std::io::Write::flush(&mut std::io::stdout());
        });
    }

    set_probe_stage(probe_stage::COUNT_QUEUE);
    let queue_before = tel.pending_logs_len();
    println!("queue_before={queue_before}");
    println!("app={app}");
    println!("log_dir={}", log_dir.display());

    let started = Instant::now();
    let deadline = started + Duration::from_millis(wait_ms);
    let mut last = queue_before;
    let mut failures = 0u32;
    let mut attempts = 0u32;
    let mut last_sent = tel.logs_sent_total();
    while Instant::now() < deadline {
        let now = tel.pending_logs_len();
        if now != last {
            println!("queue_now={now}");
            last = now;
        }
        if now == 0 {
            break;
        }
        // 补传线程 30 秒一拍，这里主动催一次，让 CI 不用真等半分钟。
        // 单次发送、不在循环里指数退避重试：后台真没起来时 retries=true 会在
        // 这里睡满 1+2+4+8 秒，把 CI 的等待窗口整个吃掉，还没法每 300ms 看队列。
        tel.upload_once(false);
        set_probe_stage(probe_stage::DONE);
        attempts += 1;
        let sent = tel.logs_sent_total();
        if sent == last_sent {
            // 一拍没发出去：后台没起或网络不通，继续等（不慌）。
            failures += 1;
        } else {
            last_sent = sent;
        }
        // 第一段（后台没起）只用来证明「落盘 + 留队」：本地文件和待传队列
        // 一写就有，连试两拍、确认一条都发不出去就可以收工，不白等 2 秒。
        if attempts >= 2 && tel.logs_sent_total() == 0 {
            println!("give_up=backend_unreachable");
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    println!("upload_failures={failures}");
    println!("logs_sent_total={}", tel.logs_sent_total());
    let queue_after = tel.pending_logs_len();

    // 本地队列文件（pending-logs.jsonl）也要在：断网时靠它补传。
    let pending_path = sanguai_infrastructure::telemetry::pending_logs_path();
    println!("pending_logs_file={}", pending_path.display());
    println!("pending_logs_exists={}", pending_path.exists());
    println!("queue_after={queue_after}");
    println!("elapsed_ms={}", started.elapsed().as_millis());

    // 本地文件必须还在：断网时靠它兜底。
    //
    // 不能只看 init 时记下的那一个目录：Windows 上 `%LOCALAPPDATA%` 不可写时
    // `applog` 会退到 exe 同级的 `logs/`，再看一眼埋点目录，三个地方都找不到
    // 才算真的没有本地文件（宁可多找，不给假阴性）。
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(d) = sanguai_infrastructure::applog::dir_opt() {
        candidates.push(d);
    }
    if let Ok(dir) = std::env::current_exe() {
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("logs"));
        }
    }
    if let Some(pred) = pending_path.parent() {
        candidates.push(pred.to_path_buf());
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut local_files: Vec<std::path::PathBuf> = Vec::new();
    let mut scanned: Vec<String> = Vec::new();
    for dir in candidates {
        if !seen.insert(dir.clone()) {
            continue;
        }
        let mut hits: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .map(|it| {
                it.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.extension().map(|x| x == "log").unwrap_or(false))
                    .collect()
            })
            .unwrap_or_default();
        hits.sort();
        scanned.push(format!(
            "{}={}",
            dir.display(),
            if hits.is_empty() { "空/无".to_string() } else { format!("{} 个", hits.len()) }
        ));
        local_files.extend(hits);
    }
    let local_ok = !local_files.is_empty();
    println!("local_file_scan={}", scanned.join(" ; "));
    println!("local_file_count={}", local_files.len());
    println!("local_file_exists={local_ok}");

    // 退出路径只能尽量收尾：`telemetry::shutdown` 要等写入线程把积压写完
    // （`sink.flush(2s)` + `join`）。队列大时 join 偶尔会被 CI 的慢 IO 拖住，
    // probe 已经把自己该验的东西都打印完了，没必要为一次收尾再赌整步超时。
    // 用 `_exit`（直接 syscall，不跑析构）保证「打印过的一定能拿到」。
    let shutdown = std::thread::spawn(|| telemetry::shutdown());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !shutdown.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if !shutdown.is_finished() {
        println!("shutdown=timeout（10 秒没收完，直接退出；磁盘队列不受影响）");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        std::process::exit(if queue_after == 0 { 0 } else { 2 });
    }
    if queue_after == 0 {
        println!("shutdown=ok");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        std::process::exit(0);
    }
    eprintln!("待传队列还有 {queue_after} 条没发出去（后台没收到）");
    std::process::exit(2);
}
