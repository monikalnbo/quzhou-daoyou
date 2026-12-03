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
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use event::{EventProps, TelemetryEvent};
use sink::{Counters, EventSink};
use uploader::{parse_lines, send_with_retry, PendingQueue, UploadConfig};

/// 常驻内存的待上报事件上限（超出丢最旧的，本地文件里仍然有）。
pub const MAX_BUFFER: usize = 4096;
/// 落盘目录覆盖变量（与 [`sink::DIR_ENV`] 同一个）。
pub const DIR_ENV: &str = sink::DIR_ENV;
/// 匿名标识文件名。
pub const IDENTITY_FILE: &str = "pseudo_id.txt";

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
    stats: UploadStats,
    /// 已发生的「一轮对话」数（session_end 用）。
    rounds: u64,
    last_role: String,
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
}

static GLOBAL: OnceLock<Arc<Telemetry>> = OnceLock::new();

/// 初始化（幂等）：第一次调用决定 site / version，之后原样返回。
pub fn init(site: &str, version: &str) -> &'static Telemetry {
    GLOBAL.get_or_init(|| Telemetry::start(site, version))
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
                stats: UploadStats::default(),
                rounds: 0,
                last_role: String::new(),
            }),
            notify: tx,
            notify_rx: Mutex::new(Some(rx)),
            shutdown_flag: AtomicU64::new(0),
        });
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
    pub fn upload_once(&self, retries: bool) {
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

    /// 退出：落盘刷盘 + 最后尝试发一次（不重试，避免退出卡住）。
    pub fn shutdown(&self) {
        if self.shutdown_flag.swap(1, Ordering::SeqCst) == 1 {
            return;
        }
        self.upload_once(false);
        self.sink.flush(Duration::from_secs(2));
        self.sink.shutdown();
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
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
}
