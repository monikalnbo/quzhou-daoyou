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

    sanguai_infrastructure::applog::log_startup("log_probe", env!("CARGO_PKG_VERSION"));
    // 本地文件目录（断网兜底的那一份就在这儿）。
    let log_dir = sanguai_infrastructure::applog::dir();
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

    let queue_before = tel.pending_logs_len();
    println!("queue_before={queue_before}");
    println!("app={app}");
    println!("log_dir={}", log_dir.display());

    let started = Instant::now();
    let deadline = started + Duration::from_millis(wait_ms);
    let mut last = queue_before;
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
        tel.upload_once(true);
        std::thread::sleep(Duration::from_millis(300));
    }
    let queue_after = tel.pending_logs_len();
    println!("queue_after={queue_after}");
    println!("elapsed_ms={}", started.elapsed().as_millis());

    // 本地文件必须还在：断网时靠它兜底。
    let local_files: Vec<_> = std::fs::read_dir(&log_dir)
        .map(|it| {
            it.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().map(|x| x == "log").unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    let local_ok = !local_files.is_empty();
    println!("local_file_count={}", local_files.len());
    println!("local_file_exists={local_ok}");

    telemetry::shutdown();
    if queue_after == 0 {
        std::process::exit(0);
    }
    eprintln!("待传队列还有 {queue_after} 条没发出去（后台没收到）");
    std::process::exit(2);
}
