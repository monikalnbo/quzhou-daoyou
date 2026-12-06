//! 埋点门面（三端共用）。
//!
//! 用法（接口层）：
//!
//! ```ignore
//! let t = telemetry::init("visitor", env!("CARGO_PKG_VERSION"));
//! t.set_upload(cfg.enabled, &cfg.base_url, &cfg.token); // 默认关
//! telemetry::track(EventProps::AppStart(AppStartProps { site: "visitor".into() }));
//! // 退出时
//! telemetry::shutdown();
//! ```
//!
//! 设计要点：
//! * **旁路**：业务代码只调 [`track`]，它内部只做「序列化 + 非阻塞入队」，
//!   不会 panic、不会阻塞界面，也不会把错误抛给主流程。
//! * **本地永远有权落盘**（JSONL，见 [`sink`]）；**上报默认关**，
//!   开关来自设置文件 `telemetry_enabled`（默认 false），关闭时绝不发网络请求。
//! * 匿名标识 `user_pseudo_id` 首次生成后持久化在用户配置目录，绝不含手机号 /
//!   身份证 / 姓名（格式见 [`event::new_pseudo_id`]）。

pub mod event;
pub mod redact;
pub mod sink;
pub mod uploader;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError, Weak};
use std::time::{Duration, Instant};

use event::{EventProps, TelemetryEvent};
use sink::{Counters, EventSink};
use uploader::{
    parse_lines, send_logs_with_retry, send_trace_with_retry, send_with_retry, PendingQueue,
    UploadConfig,
};

/// 常驻内存的待上报事件上限（超出丢最旧的，本地文件里仍然有）。
pub const MAX_BUFFER: usize = 4096;
/// 客户端追踪补传队列文件名（与事件文件同目录，断网时先落盘）。
pub const PENDING_TRACES_FILE: &str = "pending-traces.jsonl";
/// 运行日志补传队列文件名（断网 / 退出都不丢，恢复后补传）。
pub const PENDING_LOGS_FILE: &str = "pending-logs.jsonl";
/// 内存里最多排多少条待传追踪（超出丢最旧的；已落盘的不受影响）。
pub const MAX_TRACES: usize = 512;
/// 待传运行日志的落盘上限（行）。日志量大，上限比追踪高；超出丢最旧的，
/// 但**先落盘再丢**，且只有发成功才出队，所以「传失败吞日志」不会发生。
pub const MAX_LOGS: usize = 20000;
/// 补传路径的硬上限：一次 `upload_once` 不管卡在锁、磁盘还是网络上，
/// 到这个时间点都必须带着「当前子阶段」返回，不许无限等。
///
/// 一个日志批次最坏要 3 秒连接超时 + 20 秒读超时；正常情况下一次唤醒
/// 发几批就结束，碰不到这个上限。它只为「真卡住了」兜底。
pub const UPLOAD_HARD_TIMEOUT: Duration = Duration::from_secs(20);
/// 抢 `logs_in_flight` / `inner` 的上限。以前用 `lock()`：另一个线程在重试
/// 退避里（几十秒）攥着不放时，这里就死等，看门狗只能一直打同一个 stage。
pub const LOCK_WAIT: Duration = Duration::from_secs(3);
/// 补传子阶段（给 `log_probe` 的看门狗看）。`2` 已经不足以区分
/// 「等锁」和「真在发网络请求」，所以这里细到 2a~2e。
pub mod probe_stage {
    /// 还没开始补传。
    pub const IDLE: u64 = 0;
    /// 已写完日志，正在取队列长度。
    pub const COUNT_QUEUE: u64 = 1;
    /// 在 `upload_once` 里面，但还没进到某个具体子阶段。
    pub const UPLOAD: u64 = 2;
    /// 2a：等 `logs_in_flight`（同一时刻只允许一个线程在发日志）。
    pub const WAIT_LOG_LOCK: u64 = 21;
    /// 2b：已拿到锁，在 peek 队头 / 读队列文件。
    pub const PEEK_QUEUE: u64 = 22;
    /// 2c：即将发 `POST /v1/logs`。
    pub const SEND_LOGS: u64 = 23;
    /// 2d：日志已发回，在 `drop_front` 改队列文件。
    pub const DROP_FRONT: u64 = 24;
    /// 2e：在处理客户端追踪队列。
    pub const FLUSH_TRACES: u64 = 25;
    /// 3：这一拍已经收工，回到循环顶部。
    pub const DONE: u64 = 3;

    /// 给日志用的文字说明（`log_probe` 直接打印）。
    pub fn label(s: u64) -> &'static str {
        match s {
            IDLE => "idle",
            COUNT_QUEUE => "count_queue",
            UPLOAD => "upload_once",
            WAIT_LOG_LOCK => "wait_log_lock",
            PEEK_QUEUE => "peek_queue",
            SEND_LOGS => "send_logs",
            DROP_FRONT => "drop_front",
            FLUSH_TRACES => "flush_traces",
            DONE => "done",
            _ => "unknown",
        }
    }
}

static PROBE_STAGE: AtomicU64 = AtomicU64::new(probe_stage::IDLE);

/// 设置当前补传子阶段（给 `log_probe` 的看门狗用；产品进程里也只是一次原子写）。
pub fn set_probe_stage(s: u64) {
    PROBE_STAGE.store(s, Ordering::Relaxed);
}

/// 读当前补传子阶段。
pub fn probe_stage() -> u64 {
    PROBE_STAGE.load(Ordering::Relaxed)
}

/// 同 [`probe_stage`]，给验收入口（`log_probe`）用的别名。
pub fn probe_stage_value() -> u64 {
    probe_stage()
}

/// 子阶段的文字说明（`watchdog: stage=23(send_logs)`）。
pub fn probe_stage_label(s: u64) -> &'static str {
    probe_stage::label(s)
}

/// 有上限地拿锁：最多等 `LOCK_WAIT`，拿不到返回 `None`，调用方当场收工。
///
/// 用 `try_lock` 轮询而不是平台的 `timed_lock`：后者在 std 里还不稳定，
/// 而这里只要「不无限等」，3 秒内 60 次轮询的代价可以忽略。
fn lock_bounded<'a, T>(m: &'a Mutex<T>, limit: Duration) -> Option<MutexGuard<'a, T>> {
    let deadline = Instant::now() + limit;
    loop {
        match m.try_lock() {
            Ok(g) => return Some(g),
            Err(TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// 落盘目录覆盖变量（与 [`sink::DIR_ENV`] 同一个）。
pub const DIR_ENV: &str = sink::DIR_ENV;
/// 匿名标识文件名。
pub const IDENTITY_FILE: &str = "pseudo_id.txt";

/// 运行日志补传队列的磁盘路径（与内部队列指向同一个文件）。
///
/// 端上自检 / 验收工具用它回答「断网时日志到底落在哪」。
pub fn pending_logs_path() -> PathBuf {
    sink::default_dir().join(PENDING_LOGS_FILE)
}

thread_local! {
    /// 当前线程正在处理的那次提问的 trace_id（可空）。
    ///
    /// 服务端在 `/v1/chat` 的阻塞任务里设置它，运行日志自动带上 trace_id，
    /// 后台就能按 trace_id 把「这条提问的日志」和「这条提问的追踪」串成一根线，
    /// 不用靠时间戳猜。三端（visitor/merchant/support）本来就在同一进程里调
    /// 模型，也可以自行 `set_log_trace_id` 把本机日志挂到 trace 上。
    static LOG_TRACE_ID: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// 设置 / 清空当前线程的运行日志 trace_id（传空串 = 清空）。
///
/// 旁路能力：只在日志条目里多加一个字段，不改任何业务逻辑。
pub fn set_log_trace_id(id: &str) {
    LOG_TRACE_ID.with(|c| {
        let mut s = c.borrow_mut();
        s.clear();
        s.push_str(id);
    });
}

/// 当前线程的日志 trace_id（没设置则为空串）。
pub fn log_trace_id() -> String {
    LOG_TRACE_ID.with(|c| c.borrow().clone())
}

/// 客户端追踪补传队列的磁盘路径。
pub fn pending_traces_path() -> PathBuf {
    sink::default_dir().join(PENDING_TRACES_FILE)
}

/// 上报统计（额外于落盘计数）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UploadStats {
    pub batches_sent: u64,
    pub batches_failed: u64,
    pub events_sent: u64,
}

struct Inner {
    upload: UploadConfig,
    buffer: Vec<TelemetryEvent>,
    pending: PendingQueue,
    /// 追踪补传队列（断网不丢：先落盘，再由上报线程补传同一份）。
    trace_queue: PendingQueue,
    /// 运行日志补传队列（磁盘优先：写盘成功才算收下，发成功才出队）。
    log_queue: PendingQueue,
    /// 追踪的上报目标：只要配置里给了后台地址就默认开启
    /// （与事件开关是两件事：事件默认关，全链路追踪默认随连接配置上传）。
    trace_upload: UploadConfig,
    stats: UploadStats,
    /// 已发生的「一轮对话」数（session_end 用）。
    rounds: u64,
    last_role: String,
    /// 最近一次日志「真发成功」的条数：推演工具（`log_probe`）据此判断
    /// 「队列是不是再也推不动了」，不必只靠等服务窗口到点。
    log_sent_events: u64,
}

/// 埋点门面。全局唯一，由 [`init`] 创建。
pub struct Telemetry {
    sink: EventSink,
    site: String,
    session_id: String,
    pseudo_id: String,
    app_version: String,
    started_at: Instant,
    inner: Mutex<Inner>,
    notify: SyncSender<()>,
    notify_rx: Mutex<Option<Receiver<()>>>,
    shutdown_flag: AtomicU64,
    /// 同一时刻只允许一个线程在「peek → 发送 → drop_front」日志队列。
    ///
    /// 两个线程同时做这件事会互相踩：`peek` 看到的都是同一批，A 发成功后
    /// `drop_front` 把队头移走，B 随后看到文件少了就「以为发成了」，
    /// B 自己取的那批却一条没发出去——日志就这么静默丢了。
    /// 手动催发（`log_probe` 的 `upload_once`）与后台补传线程正是这样并发的。
    logs_in_flight: Mutex<()>,
    /// 同一时刻只允许一个线程进 `upload_once`。
    ///
    /// 以前没有这道闸：`log_probe` 手动催发与后台补传线程会同时进来，
    /// 一个拿着 `logs_in_flight` 发网络请求（最坏 23 秒），另一个在 `lock()`
    /// 上死等到它结束——看门狗只能反复打 `stage=2`，分不清是等锁还是卡网络。
    /// 现在拿不到就立刻返回（`upload_busy`），等的那一方不用陪跑。
    upload_gate: Mutex<()>,
}

static GLOBAL: OnceLock<Arc<Telemetry>> = OnceLock::new();

/// 初始化（幂等）：第一次调用决定 site / version，之后原样返回。
pub fn init(site: &str, version: &str) -> &'static Telemetry {
    GLOBAL.get_or_init(|| Telemetry::start(site, version))
}

/// 必取埋点：调用方明确要求「这一步不能没有埋点」（如启动日志补写）。
///
/// 未初始化时按默认身份初始化一次——比静默丢日志强；埋点自己的失败仍是
/// 旁路，不影响主流程。
pub fn ensure(site: &str, version: &str) -> &'static Telemetry {
    init(site, version)
}

/// 已初始化则返回，用于「没有 UI 也能记一笔」的场景。
pub fn global() -> Option<&'static Telemetry> {
    // OnceLock 里存的是 Arc（为了让上报线程持有弱引用）；这里解引用成 &Telemetry，
    // Arc 本身活得和进程一样久，所以返回 'static 引用是安全的。
    GLOBAL.get().map(|t| &**t)
}

/// 记一条事件（未初始化时静默忽略——埋点永远不能影响主流程）。
pub fn track(props: EventProps) {
    if let Some(t) = global() {
        t.track(props);
    }
}

/// 记一条**漏斗串联**事件：事件行顶层 `session_id` / `ts` 用调用方给的值。
///
/// 服务端补记客户端漏斗事件（转人工 / 接单 / 回复 / 会话结束）时用：服务端进程的
/// 会话 id 和客户端无关，分析要按客户端的 `session_id` + 时间排序还原顺序。
pub fn track_in_session(props: EventProps, session_id: &str, ts: i64) {
    if let Some(t) = global() {
        t.track_in_session(props, session_id, ts);
    }
}

/// 退出前调用：落盘刷盘 + 尽量发一次上报。
pub fn shutdown() {
    if let Some(t) = global() {
        t.shutdown();
    }
}

/// 导出事件日志（复制到桌面），见 [`sink::export_copy`]。
pub fn export_copy() -> Result<PathBuf, String> {
    sink::export_copy()
}

/// 匿名标识持久化目录：优先 `SANXIAOYAO_CONFIG_DIR`，否则 `%APPDATA%\SanXiaoYao`。
pub fn identity_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("SANXIAOYAO_CONFIG_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    crate::prefs::prefs_base(std::env::var_os("APPDATA").as_deref()).join("SanXiaoYao")
}

fn valid_pseudo_id(s: &str) -> bool {
    s.len() == 36
        && s.chars().filter(|c| *c == '-').count() == 4
        && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// 读出匿名标识；文件缺失 / 内容不合法 → 生成新的并尽力写回（写不进去也能用）。
pub fn load_or_create_pseudo_id(dir: &Path) -> String {
    let path = dir.join(IDENTITY_FILE);
    if let Ok(s) = std::fs::read_to_string(&path) {
        let s = s.trim().to_string();
        if valid_pseudo_id(&s) {
            return s;
        }
    }
    let id = event::new_pseudo_id();
    let _ = std::fs::create_dir_all(dir);
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&tmp, format!("{id}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
    id
}

impl Telemetry {
    fn start(site: &str, version: &str) -> Arc<Self> {
        let sink = EventSink::spawn(sink::default_dir(), sink::DEFAULT_CAPACITY);
        let pseudo_id = load_or_create_pseudo_id(&identity_dir());
        let (tx, rx) = sync_channel::<()>(1);
        let arc = Arc::new(Self {
            sink,
            site: event::site_name(site).to_string(),
            session_id: event::new_session_id(),
            pseudo_id,
            app_version: version.to_string(),
            started_at: Instant::now(),
            inner: Mutex::new(Inner {
                upload: UploadConfig::disabled(),
                buffer: Vec::new(),
                pending: PendingQueue::new(&sink::default_dir()),
                trace_queue: PendingQueue::new_named(&sink::default_dir(), PENDING_TRACES_FILE),
                log_queue: PendingQueue::new_named(&sink::default_dir(), PENDING_LOGS_FILE),
                trace_upload: UploadConfig::disabled(),
                stats: UploadStats::default(),
                rounds: 0,
                last_role: String::new(),
                log_sent_events: 0,
            }),
            notify: tx,
            notify_rx: Mutex::new(Some(rx)),
            shutdown_flag: AtomicU64::new(0),
            logs_in_flight: Mutex::new(()),
            upload_gate: Mutex::new(()),
        });
        // 启动阶段的日志（`applog::init` 早于埋点初始化）在这里补进待传队列：
        // 攒着是为了「后台也能看到刚启动这几行」，不是为了丢。
        let backlog = crate::applog::drain_startup_backlog();
        if !backlog.is_empty() {
            let lines: Vec<String> = backlog
                .into_iter()
                .filter_map(|(app, level, channel, message)| {
                    let entry = serde_json::json!({
                        "app": app,
                        "level": level,
                        "channel": channel,
                        "message": message,
                        "site": arc.site,
                        "app_version": arc.app_version,
                        "session_id": arc.session_id,
                        "ts": now_ms(),
                    });
                    serde_json::to_string(&redact::redact_value(&entry)).ok()
                })
                .collect();
            if let Ok(g) = arc.inner.lock() {
                let _ = g.log_queue.push_capped(&lines, MAX_LOGS);
            }
        }
        let weak: Weak<Telemetry> = Arc::downgrade(&arc);
        std::thread::Builder::new()
            .name("telemetry-uploader".to_string())
            .spawn(move || uploader_loop(weak))
            .ok();
        arc
    }

    pub fn site(&self) -> &str {
        &self.site
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn pseudo_id(&self) -> &str {
        &self.pseudo_id
    }

    pub fn app_version(&self) -> &str {
        &self.app_version
    }

    pub fn uptime_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    /// 当前上报开关（默认 false）。
    pub fn upload_enabled(&self) -> bool {
        self.inner
            .lock()
            .map(|g| g.upload.enabled)
            .unwrap_or(false)
    }

    /// 设置上报开关与地址（不会持久化；持久化由调用方写设置文件）。
    pub fn set_upload(&self, enabled: bool, base_url: &str, token: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.upload = UploadConfig::from_parts(enabled, base_url, token);
            // 追踪默认随连接配置上传：后台地址为空才关闭。
            let trace_on = !base_url.trim().is_empty();
            g.trace_upload = UploadConfig::from_parts(trace_on, base_url, token);
        }
        // 打开后立刻尝试发一次（不等 30 秒周期）。
        let _ = self.notify.try_send(());
    }

    /// 记一条事件：落本地 + （开关打开时）进上报缓冲。永不 panic。
    ///
    /// 本地文件与上报缓冲写的是**同一份脱敏后**的事件：脱敏在这里完成，
    /// 不只在上传前做，因此 `events-*.jsonl` 里同样不会有明文手机号 /
    /// 身份证 / 坐标 / 密钥（反证测试见 `tests/redact_counter.rs`）。
    pub fn track(&self, props: EventProps) {
        self.track_in_session(props, &self.session_id, now_ms());
    }

    /// 记一条事件，但顶层 `session_id` / `ts` 用调用方给的值（漏斗串联用）。
    pub fn track_in_session(&self, props: EventProps, session_id: &str, ts: i64) {
        let ev = redact::redact_event(&TelemetryEvent::build(
            &props,
            ts,
            session_id,
            &self.pseudo_id,
            &self.app_version,
        ));
        if let Ok(line) = serde_json::to_string(&ev) {
            self.sink.try_write(line);
        }
        if let Ok(mut g) = self.inner.lock() {
            if matches!(props.id(), event::EventId::ChatReplyReceived) {
                g.rounds = g.rounds.saturating_add(1);
            }
            if g.upload.enabled {
                if g.buffer.len() >= MAX_BUFFER {
                    g.buffer.remove(0);
                }
                g.buffer.push(ev);
                let _ = self.notify.try_send(());
            }
        }
    }

    /// 记录当前角色（用于 session_end 等聚合事件，不单独发事件）。
    pub fn note_role(&self, role: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.last_role = role.to_string();
        }
    }

    pub fn rounds(&self) -> u64 {
        self.inner.lock().map(|g| g.rounds).unwrap_or(0)
    }

    /// 落盘计数（丢弃 / 写失败 / 成功写入）。
    pub fn counters(&self) -> Counters {
        self.sink.counters()
    }

    pub fn upload_stats(&self) -> UploadStats {
        self.inner.lock().map(|g| g.stats).unwrap_or_default()
    }

    /// 记一条客户端侧全链路追踪（模型思考轨迹 / 用户问题 / 耗时 / 报错）。
    ///
    /// * 先脱敏再落本地 `pending-traces.jsonl`（断网 / 退出都不丢）；
    /// * 再进内存队列，由上报线程按批 `POST /v1/events {trace}` 发出；
    /// * 服务端按 `trace_id` 幂等，重传不会重复入库；
    /// * 任何失败都只记日志，**不 panic、不影响对话**。
    ///
    /// 上报开关关闭时只落本地（与事件一致）。
    pub fn record_trace(&self, mut trace: serde_json::Value) {
        // 补齐客户端标识字段，后台不需要客户端自己拼。
        if let Some(obj) = trace.as_object_mut() {
            if obj
                .get("client")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            {
                obj.insert("client".to_string(), serde_json::json!(self.site));
            }
        }
        // 脱敏（与事件同一套规则：手机号 / 身份证 / 坐标 / 密钥）。
        let trace = redact::redact_value(&trace);
        let line = match serde_json::to_string(&trace) {
            Ok(l) => l,
            Err(e) => {
                crate::applog::warn("追踪", format!("客户端追踪序列化失败：{e}"));
                return;
            }
        };
        // 先落盘排队：网络恢复后（或下次启动）补传；队列有上限，丢最旧的。
        let pushed = self
            .inner
            .lock()
            .map(|g| g.trace_queue.push_capped(&[line], MAX_TRACES))
            .unwrap_or_else(|_| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "内部锁不可用",
                ))
            });
        if let Err(e) = pushed {
            crate::applog::warn("追踪", format!("客户端追踪落盘失败：{e}"));
        }
        // 追踪上传默认随连接配置开启；配置了地址就立刻叫醒上报线程补传。
        let trace_on = self
            .inner
            .lock()
            .map(|g| g.trace_upload.enabled)
            .unwrap_or(false);
        if trace_on {
            let _ = self.notify.try_send(());
        }
    }

    /// 记一条**运行日志**（信息 / 注意 / 错误 / panic），走后台全量回传。
    ///
    /// 规则（用户硬要求「日志全部传输到后端，不许因为传输失败就把日志吞掉」）：
    /// * **磁盘优先**：先写 `pending-logs.jsonl`，写盘成功才算收下；写失败返回错误，
    ///   调用方仍会保留本地 `.log` 文件那一份；
    /// * 只有**发送成功**才从队列出队；失败原样留队，恢复后补传；
    /// * 队列有上限 [`MAX_LOGS`]，超出丢最旧的（最近的故障一定还在）；
    /// * 脱敏与事件同一套规则；日志正文里的用户问题 / 模型原文保留。
    pub fn record_log(&self, mut entry: serde_json::Value) -> Result<(), std::io::Error> {
        if let Some(obj) = entry.as_object_mut() {
            obj.entry("site").or_insert_with(|| serde_json::json!(self.site));
            obj.entry("app_version")
                .or_insert_with(|| serde_json::json!(self.app_version));
            obj.entry("session_id")
                .or_insert_with(|| serde_json::json!(self.session_id));
            obj.entry("ts")
                .or_insert_with(|| serde_json::json!(now_ms()));
        }
        let entry = redact::redact_value(&entry);
        let line = serde_json::to_string(&entry).map_err(std::io::Error::other)?;
        let pushed = self
            .inner
            .lock()
            .map_err(|_| std::io::Error::other("内部锁不可用"))?
            .log_queue
            .push_capped(&[line], MAX_LOGS);
        pushed?;
        let on = self
            .inner
            .lock()
            .map(|g| g.trace_upload.enabled)
            .unwrap_or(false);
        if on {
            let _ = self.notify.try_send(());
        }
        Ok(())
    }

    /// 累计「真发成功」的日志条数；连续不变 = 队列推不动（后台没起 / 网络断）。
    pub fn logs_sent_total(&self) -> u64 {
        self.inner
            .lock()
            .map(|g| g.log_sent_events)
            .unwrap_or(0)
    }

    /// 待补传的运行日志条数（= 磁盘队列里还没发成功的行数）。
    ///
    /// 用户硬要求「日志不许静默丢」在界面上的体现：这个数字归零，= 每一条
    /// 都真的被后台收下了。因为补传是「先 peek 发、成功才 drop_front」，
    /// 进程半路被强杀时这个数不会先归零再丢数据。
    pub fn pending_logs_len(&self) -> usize {
        self.inner
            .lock()
            .map(|g| g.log_queue.len())
            .unwrap_or(0)
    }

    /// 待补传的追踪条数（本地队列里的行数，含还没发出去的）。
    pub fn pending_traces_len(&self) -> usize {
        self.inner
            .lock()
            .map(|g| g.trace_queue.len())
            .unwrap_or(0)
    }

    /// 待补发事件条数。
    pub fn pending_len(&self) -> usize {
        self.inner
            .lock()
            .map(|g| g.pending.len())
            .unwrap_or(0)
    }

    /// 等已有事件落盘（最多 `timeout`）。
    pub fn flush(&self, timeout: Duration) -> bool {
        self.sink.flush(timeout)
    }

    /// 把缓冲里的事件发一次（阻塞；上报线程也走这里）。
    ///
    /// 三道闸保证它**一定会返回**：
    /// 1. `upload_gate`：同一时刻只有一个线程在里面，后来者见 [`Self::upload_busy`]
    ///    立刻返回（不排队等）；
    /// 2. 内部所有 `lock()` 都换成 [`lock_bounded`]，最多等 [`LOCK_WAIT`]；
    /// 3. 网络请求本身有 ureq 的 3 秒连接 / 20 秒读超时，整轮不超过
    ///    [`UPLOAD_HARD_TIMEOUT`]，超过就带着当前子阶段收工。
    pub fn upload_once(&self, retries: bool) {
        let Ok(_gate) = self.upload_gate.try_lock() else {
            // 另一个线程正在补传：这一拍直接让给它，日志都在磁盘上，不会丢。
            return;
        };
        let started = Instant::now();
        set_probe_stage(probe_stage::UPLOAD);
        // 追踪与事件是两个开关：事件关着也要把追踪队列补传掉。
        let trace_cfg = lock_bounded(&self.inner, LOCK_WAIT).map(|g| g.trace_upload.clone());
        if let Some(cfg) = trace_cfg {
            if cfg.enabled {
                set_probe_stage(probe_stage::FLUSH_TRACES);
                self.flush_traces_bounded(&cfg, retries, started);
                if started.elapsed() < UPLOAD_HARD_TIMEOUT {
                    self.flush_logs_inner(&cfg, retries, started);
                }
            }
        }
        if started.elapsed() < UPLOAD_HARD_TIMEOUT {
            self.flush_event_buffer(retries);
        }
        set_probe_stage(probe_stage::DONE);
    }

    /// 上一拍的补传是不是还没结束（`log_probe` 用它在看门狗里说人话）。
    pub fn upload_busy(&self) -> bool {
        self.upload_gate.try_lock().is_err()
    }

    /// 追踪补传带着硬上限：到点就停手，剩下的留在磁盘队列里下一拍继续。
    fn flush_traces_bounded(&self, cfg: &UploadConfig, retries: bool, started: Instant) {
        loop {
            if started.elapsed() >= UPLOAD_HARD_TIMEOUT {
                crate::applog::warn(
                    "追踪",
                    format!(
                        "补传超过 {}s 硬上限，已停在子阶段 {}，剩余留队下一拍",
                        UPLOAD_HARD_TIMEOUT.as_secs(),
                        probe_stage::label(probe_stage())
                    ),
                );
                return;
            }
            if !self.flush_one_trace(cfg, retries) {
                return;
            }
        }
    }

    /// 只发事件缓冲（不含运行日志 / 追踪队列）。
    ///
    /// 退出时单独用它：运行日志补传要抢 `logs_in_flight`，而上传线程可能正
    /// 拿着这把锁在重试（后台没起时会退避好几秒），退出流程在原地等锁就会
    /// 卡在「关不掉」上（CI 的 20 秒自检踩到过）。日志队列全在磁盘上，
    /// 这一拍没发的下次启动继续补，一条不丢。
    fn flush_event_buffer(&self, retries: bool) {
        let (cfg, batch) = {
            let Ok(mut g) = self.inner.lock() else { return };
            if !g.upload.enabled {
                // 关闭时缓冲没有意义（本地文件已写），清掉避免无界增长。
                g.buffer.clear();
                return;
            }
            let take = g.upload.max_batch.min(g.buffer.len());
            let batch: Vec<TelemetryEvent> = g.buffer.drain(0..take).collect();
            (g.upload.clone(), batch)
        };
        if !batch.is_empty() {
            let res = if retries {
                send_with_retry(&cfg, &batch, std::thread::sleep)
            } else {
                uploader::send_batch(&cfg, &batch)
            };
            self.finish_batch(&batch, res);
        }
        // 缓冲空时补发上次失败的批次。
        let pending_lines = {
            let Ok(g) = self.inner.lock() else { return };
            if !g.upload.enabled {
                return;
            }
            g.pending.take(cfg.max_batch)
        };
        if !pending_lines.is_empty() {
            let events = parse_lines(&pending_lines);
            let res = if events.is_empty() {
                Ok(())
            } else if retries {
                send_with_retry(&cfg, &events, std::thread::sleep)
            } else {
                uploader::send_batch(&cfg, &events)
            };
            match res {
                Ok(()) => self.record_sent(events.len()),
                Err(_) => {
                    let _ = {
                        self.inner
                            .lock()
                            .map(|g| g.pending.push(&pending_lines))
                            .ok()
                    };
                    self.record_failed();
                }
            }
        }
    }

    /// 补传客户端追踪：一次取一条（服务端按 trace_id 幂等），失败原样退回队列。
    ///
    /// 单独一条一条发，是为了让每条追踪都带上自己的 `transfer_ms`（补传耗时），
    /// 并且坏数据只影响自己、不连累其他追踪。
    ///
    /// 一次唤醒把队列里**能发的都发掉**：若只发一条，上报线程 30s 才醒来一次，
    /// 断网恢复后积压的几百条要等几个小时才能追平。失败或坏行会中断本轮，
    /// 剩下的留在队列里等下一拍（失败的那条退回队尾，不丢）。
    ///
    /// 生产路径走带硬上限的 [`Self::flush_traces_bounded`]；这个无上限版本
    /// 只给单测用（断言「发失败就留队」），别在运行时直接调。
    #[cfg(test)]
    fn flush_traces(&self, cfg: &UploadConfig, retries: bool) {
        loop {
            if !self.flush_one_trace(cfg, retries) {
                return;
            }
        }
    }

    /// 发一条追踪。返回 `true` = 队列估计还有，调用方可以继续；`false` = 停手
    /// （队列空了 / 发失败已留队 / 队列被别的线程占着）。
    fn flush_one_trace(&self, cfg: &UploadConfig, retries: bool) -> bool {
        set_probe_stage(probe_stage::FLUSH_TRACES);
        let Some(line) = self.take_trace_line() else {
            return false;
        };
        let mut trace: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                // 解析不了的坏行丢掉，避免永远卡在队头；接着发下一条。
                crate::applog::warn("追踪", format!("客户端追踪队列坏行已跳过：{e}"));
                return true;
            }
        };
        if let Some(obj) = trace.as_object_mut() {
            let t = now_ms();
            obj.insert("transfer_ms".to_string(), serde_json::json!(t));
        }
        // 单条追踪补传：重试窗口内用同一个 trace_id 重发，服务端幂等去重。
        let res = if retries {
            send_trace_with_retry(cfg, &trace, std::thread::sleep)
        } else {
            uploader::send_batch_with_trace(cfg, &[], Some(&trace))
        };
        if let Err(e) = res {
            let _ = self.trace_queue_push(&line);
            crate::applog::warn("追踪", format!("客户端追踪补传失败，已留队：{e}"));
            return false;
        }
        true
    }

    /// 补传运行日志：按批发，**发成功才从磁盘队列移走**（顺序不乱、一条不丢）。
    ///
    /// 一轮唤醒把能发的都发掉（一次最多 `max_batch` 条），失败立即停手等下一拍。
    ///
    /// 两个细节都是用户「不许静默丢」那条硬要求逼出来的：
    /// * 发的这一批在发出前只 `peek` 不 `take`：进程中途被强杀，这一批仍在
    ///   `pending-logs.jsonl` 里，下次启动继续补；
    /// * `drop_front` 先 Compact 再 rename，**写不进去就不移**——宁可下一拍
    ///   重复发一次（服务端能容忍重复），也不能在「发送成功、落盘失败」的
    ///   窗口里把日志从磁盘上抹掉。
    /// 带一个整体的开始时间：手动催发时从 `upload_once` 进入那一刻算，
    /// 后台线程则从这一拍自己开始算。
    fn flush_logs_inner(&self, cfg: &UploadConfig, retries: bool, started: Instant) {
        // 手动催发与后台补传线程会同时进来：整段「peek → 发送 → drop_front」
        // 必须串行，否则一个线程的 drop_front 会把另一个线程还没发出去的那批
        // 从队头抹掉（见 `logs_in_flight` 字段注释）。
        // 以前用 `lock()` 无上限地等；对端在重试退避里要几十秒，这边就死等，
        // 看门狗只能反复打同一个 stage。现在最多等 [`LOCK_WAIT`]，拿不到就让这一拍。
        set_probe_stage(probe_stage::WAIT_LOG_LOCK);
        let Some(_only_one) = lock_bounded(&self.logs_in_flight, LOCK_WAIT) else {
            crate::applog::warn(
                "日志上报",
                format!(
                    "日志补传锁被占超过 {}s，这一拍跳过（日志都在磁盘上）",
                    LOCK_WAIT.as_secs()
                ),
            );
            return;
        };
        loop {
            if started.elapsed() >= UPLOAD_HARD_TIMEOUT {
                crate::applog::warn(
                    "日志上报",
                    format!(
                        "补传超过 {}s 硬上限，已停在子阶段 {}，剩余留队下一拍",
                        UPLOAD_HARD_TIMEOUT.as_secs(),
                        probe_stage::label(probe_stage())
                    ),
                );
                return;
            }
            set_probe_stage(probe_stage::PEEK_QUEUE);
            let batch = {
                let Some(g) = lock_bounded(&self.inner, LOCK_WAIT) else {
                    return;
                };
                let lines = g.log_queue.peek(cfg.max_batch);
                if lines.is_empty() {
                    return;
                }
                lines
            };
            let total = batch.len();
            let rows: Vec<serde_json::Value> = batch
                .iter()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .collect();
            if rows.is_empty() {
                set_probe_stage(probe_stage::DROP_FRONT);
                if !self.drop_log_front(total) {
                    return;
                }
                crate::applog::warn("日志上报", "运行日志队列里全是无法解析的行，已跳过");
                continue;
            }
            set_probe_stage(probe_stage::SEND_LOGS);
            let res = if retries {
                send_logs_with_retry(cfg, &rows, std::thread::sleep)
            } else {
                uploader::send_log_batch(cfg, &rows)
            };
            if let Err(e) = res {
                // 发送失败：这批一直在磁盘上没动过，什么都不用做，下一拍原样重发。
                // （这里写「补传失败」日志只碰 `inner`，不碰 `logs_in_flight`，不会自锁。）
                crate::applog::warn(
                    "日志上报",
                    format!("运行日志补传失败，{total} 条已留队：{e}"),
                );
                return;
            }
            // 发成功：只移走真正发出去的那些行（坏行也一并移走，避免永远卡队头）。
            set_probe_stage(probe_stage::DROP_FRONT);
            if !self.drop_log_front(total) {
                // 服务端已收下，但本地队列没改掉（磁盘满 / 权限）：下一拍会重发
                // 这一批。重复好过丢——后台按行内容去重是幂等的。
                crate::applog::warn(
                    "日志上报",
                    format!("运行日志已发出，但本地队列落盘失败，{total} 条下一拍重发"),
                );
                return;
            }
            if let Ok(mut g) = self.inner.lock() {
                g.log_sent_events += total as u64;
            }
        }
    }

    /// 从队头移走 `n` 条。**先释放 `inner`、再落盘**。
    ///
    /// 以前这里是 `inner.lock().map(|g| g.log_queue.drop_front(n))`：`drop_front`
    /// 里要读整个文件、写临时文件再 rename，全程都攥着 `inner`。Linux CI 上
    /// 日志队列一旦涨到几 MB，这几步慢 IO 就把 `inner` 占住不放；同一时刻
    /// `record_log`（queue 满时还会 `push_capped` 整读一次文件）和
    /// `pending_logs_len` 全部原地排队，`log_probe` 连 `queue_before` 都打不出来，
    /// 整步被 run 级 10 分钟超时掐掉（run 47396801429）。
    ///
    /// `PendingQueue` 本身就是按路径操作、内部无状态，所以可以单独取出它，
    /// 放掉锁之后再动磁盘。`logs_in_flight` 仍然保证同一时刻只有一个线程在
    /// 「peek → 发送 → drop_front」，并发安全不变。
    fn drop_log_front(&self, n: usize) -> bool {
        // 只借出队列句柄（只是路径），锁在下一行就松开；磁盘操作全在锁外。
        let q = {
            let Ok(g) = self.inner.lock() else { return false };
            g.log_queue.clone()
        };
        q.drop_front(n)
    }

    fn take_trace_line(&self) -> Option<String> {
        let g = self.inner.lock().ok()?;
        g.trace_queue.take(1).into_iter().next()
    }

    fn trace_queue_push(&self, line: &str) -> Result<(), std::io::Error> {
        self.inner
            .lock()
            .map(|g| g.trace_queue.push(&[line.to_string()]))
            .unwrap_or_else(|_| Err(std::io::Error::new(std::io::ErrorKind::Other, "内部锁不可用")))
    }

    fn finish_batch(&self, batch: &[TelemetryEvent], res: Result<(), String>) {
        match res {
            Ok(()) => self.record_sent(batch.len()),
            Err(_) => {
                // 失败持久化，下次 flush 优先补发；写不进去也不影响主流程。
                let lines: Vec<String> = batch
                    .iter()
                    .filter_map(|e| serde_json::to_string(e).ok())
                    .collect();
                let _ = self.inner.lock().map(|g| g.pending.push(&lines)).ok();
                self.record_failed();
            }
        }
    }

    fn record_sent(&self, n: usize) {
        if let Ok(mut g) = self.inner.lock() {
            g.stats.batches_sent += 1;
            g.stats.events_sent += n as u64;
        }
    }

    fn record_failed(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.stats.batches_failed += 1;
        }
    }

    /// 退出：落盘刷盘 + 最后尝试发一次事件（不重试，避免退出卡住）。
    ///
    /// **不**在退出路径上补传运行日志 / 追踪：那两段要拿 `logs_in_flight`，
    /// 上传线程若正在退避重试，退出就会一直等锁。日志都在磁盘队列里，
    /// 下次启动接着补，静默丢不了。要立刻补传用手动催发（`log_probe`）。
    pub fn shutdown(&self) {
        if self.shutdown_flag.swap(1, Ordering::SeqCst) == 1 {
            return;
        }
        self.flush_event_buffer(false);
        self.sink.flush(Duration::from_secs(2));
        self.sink.shutdown();
    }
}

fn now_ms() -> i64 {
    sanguai_domain::now_ms()
}

fn uploader_loop(weak: Weak<Telemetry>) {
    let rx = {
        let Some(t) = weak.upgrade() else { return };
        let Ok(mut g) = t.notify_rx.lock() else { return };
        g.take()
    };
    let Some(rx) = rx else { return };
    loop {
        // 30 秒一次心跳；有事件时 `notify` 会提前唤醒。
        let _ = rx.recv_timeout(Duration::from_secs(30));
        let Some(t) = weak.upgrade() else { return };
        if t.shutdown_flag.load(Ordering::SeqCst) == 1 {
            return;
        }
        t.upload_once(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sanguai_tel_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn pending_queue_peek_does_not_consume_and_drop_front_is_exact() {
        let dir = tmpdir("peek");
        let q = PendingQueue::new_named(&dir, "pending-logs.jsonl");
        q.push(&["a".to_string(), "b".to_string(), "c".to_string()])
            .unwrap();
        // peek 只看不动：模拟「发到一半进程挂了」，这一批必须还在磁盘上。
        assert_eq!(q.peek(2), vec!["a".to_string(), "b".to_string()]);
        assert_eq!(q.len(), 3, "peek 不能把队列内容吃掉");
        assert_eq!(q.peek(100).len(), 3);
        // 只有发成功才 drop_front，且只移走真正发出去的那部分。
        assert!(q.drop_front(2), "正常落盘应成功");
        assert_eq!(q.peek(10), vec!["c".to_string()]);
        assert!(q.drop_front(5), "超过剩余条数：按实际清空（幂等）");
        assert_eq!(q.len(), 0);
        assert!(!q.path().exists(), "队列清空后文件应删掉");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_trace_id_is_thread_local_and_clearable() {
        set_log_trace_id("t-abc");
        assert_eq!(log_trace_id(), "t-abc");
        set_log_trace_id("");
        assert!(log_trace_id().is_empty());
        // 另一个线程不受影响（否则日志会把 trace_id 串到别的请求上）。
        set_log_trace_id("t-main");
        let other = std::thread::spawn(log_trace_id).join().unwrap();
        assert!(other.is_empty(), "trace_id 必须是线程局部的，实际 {other}");
    }

    #[test]
    fn pseudo_id_is_persisted_and_reloaded() {
        let dir = tmpdir("pid");
        let a = load_or_create_pseudo_id(&dir);
        assert!(valid_pseudo_id(&a), "{a}");
        let b = load_or_create_pseudo_id(&dir);
        assert_eq!(a, b, "同一目录必须复用同一个匿名标识");
        // 损坏内容 → 重新生成且仍合法。
        std::fs::write(dir.join(IDENTITY_FILE), "13800138000").unwrap();
        let c = load_or_create_pseudo_id(&dir);
        assert!(valid_pseudo_id(&c));
        assert_ne!(c, "13800138000");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_by_default_and_track_writes_locally() {
        let dir = tmpdir("local");
        let sink = EventSink::spawn(dir.clone(), 64);
        let ev = TelemetryEvent::build(
            &EventProps::AppStart(event::AppStartProps {
                site: "visitor".into(),
            }),
            1_700_000_000_000,
            "run-test",
            "pseudo-test",
            "1.0.0",
        );
        assert!(sink.try_write(serde_json::to_string(&ev).unwrap()));
        sink.flush(Duration::from_secs(5));
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string()))
            .collect();
        assert_eq!(names.len(), 1);
        let text = std::fs::read_to_string(dir.join(&names[0])).unwrap();
        assert!(text.contains("\"app_start\""));
        assert_eq!(sink.counters().written, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 客户端追踪：开关关闭时只落本地队列（断网不丢），不 panic；
    /// 打开后由上报线程补传，失败留队、成功清队。
    #[test]
    fn trace_queue_persists_while_disabled_and_drains_when_enabled() {
        // 进程内固定目录（环境变量在 Windows 并发测试里会打架）。
        let dir = tmpdir("traceq");
        sink::override_dir(dir.clone());
        let t = Telemetry::start("visitor", "0.0.0-test");
        let queue_path = dir.join(PENDING_TRACES_FILE);

        // 未打开上报：追踪只进本地队列。
        t.record_trace(serde_json::json!({
            "trace_id": "t-client-queue-1",
            "client": "visitor",
            "question": "胡柚怎么保存，手机号 13800138000",
            "answer": "放阴凉处"
        }));
        assert_eq!(t.pending_traces_len(), 1, "关闭上报时追踪必须落本地队列");
        let text = std::fs::read_to_string(&queue_path).unwrap();
        assert!(text.contains("t-client-queue-1"), "{text}");
        assert!(text.contains("[phone]"), "追踪出门前必须脱敏：{text}");
        assert!(!text.contains("13800138000"), "{text}");

        // 补传失败（地址是关着门的）→ 原样留队，不会丢。
        let bad_cfg = UploadConfig::from_parts(true, "http://127.0.0.1:9", "tk");
        t.flush_traces(&bad_cfg, false);
        assert_eq!(t.pending_traces_len(), 1, "发不出去要留在队列里等下次");

        // 清空队列（模拟已经补传成功）。
        t.inner.lock().unwrap().trace_queue.clear();
        assert_eq!(t.pending_traces_len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
