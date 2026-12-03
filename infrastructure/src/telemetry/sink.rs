//! 本地落盘（JSONL，按天滚动 + 单文件体积上限滚动）。
//!
//! 路径：`%APPDATA%\SanXiaoYao\logs\events-YYYYMMDD.jsonl`
//! （可用环境变量 `SANXIAOYAO_EVENT_DIR` 覆盖目录，测试 / 自检用）。
//!
//! 硬约束：
//! * 后台线程 + 有界队列：业务线程只做 `try_send`，队列满了就丢并计数，
//!   **绝不阻塞界面**。
//! * 任何写失败（权限 / 磁盘满 / 目录不可建）都只累加内部计数，绝不 panic、
//!   不影响主流程；后续写入会自动重试同一目录。
//! * 丢弃数、写失败数、成功写入数都可查询（[`EventSink::counters`]）。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// 单文件体积上限：超过就换 `-2`、`-3` 分卷。
pub const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// 目录里最多保留的事件文件数，超出删最旧的。
pub const KEEP_FILES: usize = 30;
/// 队列默认容量。
pub const DEFAULT_CAPACITY: usize = 1024;
/// 事件目录覆盖环境变量（CI / 自检用）。
pub const DIR_ENV: &str = "SANXIAOYAO_EVENT_DIR";

/// 计数器快照。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// 队列满 / 通道断开而丢弃的事件数
    pub dropped: u64,
    /// 写文件失败次数
    pub write_fails: u64,
    /// 成功写入行数
    pub written: u64,
}

struct Shared {
    dropped: AtomicU64,
    write_fails: AtomicU64,
    written: AtomicU64,
    /// 收到「收摊」信号：写入线程每个轮询周期检查一次，队列满也能退出。
    stopped: AtomicBool,
}

/// 写入线程的轮询周期：只在「等消息」时用，平时被 `recv` 唤醒不受影响。
const POLL: Duration = Duration::from_millis(100);

enum Msg {
    Line(String),
    /// 刷盘确认。用 `Sender`（非阻塞）而不是 `SyncSender`：确认通道只带一个
    /// `()`，不需要同步通道的容量语义，也避免 flush 在消费线程卡住时被拖死。
    Flush(Sender<()>),
}

/// 事件写入器（持有后台线程）。
pub struct EventSink {
    tx: SyncSender<Msg>,
    shared: Arc<Shared>,
    handle: Mutex<Option<JoinHandle<()>>>,
    dir: PathBuf,
}

/// 进程内的事件目录覆盖（只给测试用：`init` 是全局一次的，测试必须在自己
/// 调 `init` 之前指定目录，改环境变量则要跨线程同步，Windows 上还和别处并发
/// 改 env 有竞态。这里用进程内状态，`init` 时当场取走）。
static DIR_OVERRIDE: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// 测试用：把事件目录固定到 `dir`（必须在 `telemetry::init` 之前调用）。
pub fn override_dir(dir: impl Into<std::path::PathBuf>) {
    if let Ok(mut g) = DIR_OVERRIDE.lock() {
        *g = Some(dir.into());
    }
}

/// 事件目录：进程内覆盖 → 环境变量 → `%APPDATA%\SanXiaoYao\logs`。
pub fn default_dir() -> PathBuf {
    if let Ok(g) = DIR_OVERRIDE.lock() {
        if let Some(d) = g.as_ref() {
            return d.clone();
        }
    }
    if let Some(d) = std::env::var_os(DIR_ENV) {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    crate::prefs::prefs_base(std::env::var_os("APPDATA").as_deref())
        .join("SanXiaoYao")
        .join("logs")
}

fn file_name(day: &str, shard: u32) -> String {
    if shard <= 1 {
        format!("events-{day}.jsonl")
    } else {
        format!("events-{day}-{shard}.jsonl")
    }
}

impl EventSink {
    /// 启动写入线程。目录不可建也不会失败——降级为「全丢 + 计数」。
    pub fn spawn(dir: PathBuf, capacity: usize) -> Self {
        let (tx, rx) = sync_channel::<Msg>(capacity.max(1));
        let shared = Arc::new(Shared {
            dropped: AtomicU64::new(0),
            write_fails: AtomicU64::new(0),
            written: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
        });
        let thread_shared = shared.clone();
        let thread_dir = dir.clone();
        let handle = std::thread::Builder::new()
            .name("telemetry-sink".to_string())
            .spawn(move || writer_loop(thread_dir, rx, thread_shared))
            .ok();
        Self {
            tx,
            shared,
            handle: Mutex::new(handle),
            dir,
        }
    }

    /// 默认目录 + 默认容量。
    pub fn open_default() -> Self {
        Self::spawn(default_dir(), DEFAULT_CAPACITY)
    }

    /// 仅测试：不拉起消费线程（接收端被故意遗忘），让队列满载行为可确定地断言。
    #[cfg(test)]
    pub fn spawn_muted(dir: PathBuf, capacity: usize) -> Self {
        let (tx, rx) = sync_channel::<Msg>(capacity.max(1));
        std::mem::forget(rx);
        Self {
            tx,
            shared: Arc::new(Shared {
                dropped: AtomicU64::new(0),
                write_fails: AtomicU64::new(0),
                written: AtomicU64::new(0),
                stopped: AtomicBool::new(false),
            }),
            handle: Mutex::new(None),
            dir,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 非阻塞投递一行。队列满 / 通道关闭 → 丢弃并计数，返回 false。
    pub fn try_write(&self, line: String) -> bool {
        match self.tx.try_send(Msg::Line(line)) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    pub fn counters(&self) -> Counters {
        Counters {
            dropped: self.shared.dropped.load(Ordering::Relaxed),
            write_fails: self.shared.write_fails.load(Ordering::Relaxed),
            written: self.shared.written.load(Ordering::Relaxed),
        }
    }

    /// 阻塞等待队列里已有事件全部落盘（退出前调用；最多等 `timeout`）。
    pub fn flush(&self, timeout: Duration) -> bool {
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        // 必须用 try_send：sync_channel 的 send 在队列满时会一直阻塞。
        // `spawn_muted`（测试：故意没有消费者、容量 1）下 flush 若用 send 会永久挂住
        // —— 真实跑过就是卡在埋点那一步（run 47111992456 / 47114176717）。
        // 队列满说明还有积压没落盘，直接返回 false（调用方本来就要容忍超时）。
        match self.tx.try_send(Msg::Flush(done_tx)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => return false,
        }
        done_rx.recv_timeout(timeout).is_ok()
    }

    /// 等写入线程把积压写完并退出。
    ///
    /// 不能只靠「丢掉 `tx` 让 `recv()` 返回 Err」：`Drop` 跑的时候 `tx` 要到
    /// 字段析构才真正释放，而队列满时（`queue_full_drops_and_counts` 用容量 1
    /// 且没有消费者）任何消息都塞不进去，写入线程会一直卡在 `recv()`，
    /// Windows CI 上直接挂到工作流超时（run 47131617225，15 分钟零输出）。
    /// `SyncSender::send_timeout` 是不稳定 API（run 47135474095：E0658）。
    ///
    /// 所以：`stopped` 标志 + 写入线程用 `recv_timeout` 轮询（见 [`POLL`]），
    /// 队列满也能在 ~100ms 内收摊。`flush` 已尽力把队列里的事件写完；
    /// 队列满时剩下的积压在这里按「丢弃」处理（本来就会在下一个 `try_send`
    /// 里被丢掉，这里只是提前收摊）。
    pub fn shutdown(&self) {
        self.flush(Duration::from_secs(2));
        self.shared.stopped.store(true, Ordering::SeqCst);
        if let Ok(mut g) = self.handle.lock() {
            if let Some(h) = g.take() {
                let _ = h.join();
            }
        }
    }
}

impl Drop for EventSink {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 取下一个消息：队列空时最多等 [`POLL`]，顺便检查「收摊」标志。
///
/// 用 `recv_timeout` 而不是 `recv`：队列满时信号塞不进来，写入线程
/// 也能在一个轮询周期内看到 `stopped` 并退出，`join` 不会被拖到超时。
/// 队列里还剩的事件不再处理：它们本来就会在下一次 `try_send` 时被计入丢弃。
fn next_msg(rx: &Receiver<Msg>, shared: &Shared) -> Option<Msg> {
    loop {
        if shared.stopped.load(Ordering::SeqCst) {
            return None;
        }
        match rx.recv_timeout(POLL) {
            Ok(m) => return Some(m),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn writer_loop(dir: PathBuf, rx: Receiver<Msg>, shared: Arc<Shared>) {
    // 目录建不出来就静默降级：下一条写入照样尝试，失败只记数。
    let _ = fs::create_dir_all(&dir);
    // 连目录本身都不是目录（比如事件目录被指到某个普通文件下面）：
    // 继续「每条都打开一次必然失败的路径」只会白耗 IO，且 drop 时的 flush
    // 可能在 CI 上被拖到超时（run 47123485026 卡在埋点单测这一步）。
    // 直接收摊：后面每条消息都按「写失败」计数 —— 行为不变，只是不再空转。
    if dir.exists() && !dir.is_dir() {
        while let Some(msg) = next_msg(&rx, &shared) {
            match msg {
                Msg::Line(_) => {
                    shared.write_fails.fetch_add(1, Ordering::Relaxed);
                }
                Msg::Flush(ack) => {
                    let _ = ack.send(());
                }
            }
        }
        return;
    }
    let mut cur: Option<(PathBuf, u64)> = None;
    while let Some(msg) = next_msg(&rx, &shared) {
        match msg {
            Msg::Line(line) => {
                let day = day_of(&line).unwrap_or_else(|| chrono::Local::now().format("%Y%m%d").to_string());
                match append_line(&dir, &day, &line, &mut cur) {
                    Ok(()) => {
                        shared.written.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(_) => {
                        shared.write_fails.fetch_add(1, Ordering::Relaxed);
                        cur = None; // 下次重开文件，避免一个坏句柄拖死后续写入
                    }
                }
            }
            Msg::Flush(ack) => {
                let _ = ack.send(());
            }
        }
    }
}

/// 从事件 JSON 行里取 UTC 日期（按本地时区滚动，与 `%APPDATA%` 用户视角一致）。
fn day_of(line: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let ms = v.get("ts")?.as_i64()?;
    let dt = chrono::TimeZone::timestamp_millis_opt(&chrono::Utc, ms).single()?;
    Some(dt.with_timezone(&chrono::Local).format("%Y%m%d").to_string())
}

fn append_line(
    dir: &Path,
    day: &str,
    line: &str,
    cur: &mut Option<(PathBuf, u64)>,
) -> std::io::Result<()> {
    let line_len = line.len() as u64 + 1;
    loop {
        let need_new = match cur {
            Some((p, bytes)) => {
                !p.ends_with(file_name(day, shard_of(p, day))) || *bytes + line_len > MAX_FILE_BYTES
            }
            None => true,
        };
        if need_new {
            let path = next_path(dir, day)?;
            let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            *cur = Some((path, size));
            prune(dir);
        }
        let Some((path, bytes)) = cur.as_mut() else {
            return Err(std::io::Error::new(std::io::ErrorKind::Other, "no path"));
        };
        let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
        f.write_all(line.as_bytes())?;
        f.write_all(b"\n")?;
        *bytes += line_len;
        return Ok(());
    }
}

/// 当前文件是该日第几卷（由文件名反推，1 表示无后缀）。
fn shard_of(path: &Path, day: &str) -> u32 {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let base = format!("events-{day}.jsonl");
    if name == base {
        return 1;
    }
    let prefix = format!("events-{day}-");
    if let Some(rest) = name.strip_prefix(&prefix) {
        if let Some(num) = rest.strip_suffix(".jsonl") {
            return num.parse().unwrap_or(1);
        }
    }
    0
}

/// 选下一个可写文件：当天最后一卷没满就续写，满了换下一卷。
fn next_path(dir: &Path, day: &str) -> std::io::Result<PathBuf> {
    for shard in 1..=999u32 {
        let p = dir.join(file_name(day, shard));
        let size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        if size < MAX_FILE_BYTES {
            return Ok(p);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::Other,
        "当天事件文件卷数超限",
    ))
}

/// 只保留最近 [`KEEP_FILES`] 个事件文件（按修改时间），删除失败忽略。
fn prune(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("events-")
        })
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().unwrap_or(std::time::UNIX_EPOCH), e.path()))
        })
        .collect();
    if files.len() <= KEEP_FILES {
        return;
    }
    files.sort_by_key(|(t, _)| *t);
    let remove = files.len() - KEEP_FILES;
    for (_, p) in files.into_iter().take(remove) {
        let _ = fs::remove_file(p);
    }
}

/// 导出事件日志（离线分析用）：把当前事件目录里的 jsonl 文件复制到桌面
/// （没有桌面就放用户主目录）下一个带时间戳的文件夹里，返回该文件夹路径。
pub fn export_copy() -> Result<PathBuf, String> {
    let dir = default_dir();
    if !dir.is_dir() {
        return Err(format!("还没有事件日志：{}", dir.display()));
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map_err(|_| "找不到用户目录".to_string())?;
    let desktop = Path::new(&home).join("Desktop");
    let base = if desktop.is_dir() {
        desktop
    } else {
        PathBuf::from(&home)
    };
    let target = base.join(format!(
        "三小妖事件日志-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    fs::create_dir_all(&target).map_err(|e| format!("创建导出目录失败：{e}"))?;
    let mut n = 0usize;
    for e in fs::read_dir(&dir).map_err(|e| format!("读取事件目录失败：{e}"))? {
        let Ok(e) = e else { continue };
        let name = e.file_name();
        if !name.to_string_lossy().starts_with("events-") {
            continue;
        }
        fs::copy(e.path(), target.join(&name)).map_err(|err| format!("复制事件文件失败：{err}"))?;
        n += 1;
    }
    if n == 0 {
        return Err(format!("事件目录里还没有日志文件：{}", dir.display()));
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sanguai_events_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample(ts: i64, n: usize) -> String {
        format!(r#"{{"event":"chat_send","ts":{ts},"session_id":"s{n}","user_pseudo_id":"p","app_version":"1.0.0","platform":"windows","props":{{"role":"visitor","channel":"visitor","length":{n},"offline":false}}}}"#)
    }

    #[test]
    fn writes_jsonl_and_flushes() {
        let dir = tmpdir("write");
        let sink = EventSink::spawn(dir.clone(), 64);
        assert!(sink.try_write(sample(1_700_000_000_000, 1)));
        sink.flush(Duration::from_secs(5));
        let files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        assert_eq!(files.len(), 1, "应只写一个当天文件：{files:?}");
        let text = std::fs::read_to_string(&files[0]).unwrap();
        assert_eq!(text.lines().count(), 1);
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(v["event"], "chat_send");
        assert_eq!(sink.counters().written, 1);
        assert_eq!(sink.counters().dropped, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queue_full_drops_and_counts() {
        let dir = tmpdir("drop");
        // 容量 1 且没有消费者：第 1 条进队列，之后每条都必须被丢弃并计数。
        let sink = EventSink::spawn_muted(dir.clone(), 1);
        assert!(sink.try_write(sample(1_700_000_000_000, 0)), "第一条应入队");
        let mut drops = 0;
        for n in 1..=200 {
            if !sink.try_write(sample(1_700_000_000_000, n)) {
                drops += 1;
            }
        }
        let c = sink.counters();
        assert_eq!(drops, 200, "队列满后 200 条必须全部丢弃");
        assert_eq!(c.dropped, 200, "丢弃计数必须等于实际丢弃数");
        assert_eq!(c.written, 0, "没有消费者就不该有写入");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_failure_degrades_without_panic() {
        let dir = tmpdir("fail");
        // 事件目录指向一个「普通文件」路径：create_dir_all 必然失败，写入必然失败。
        let bad = dir.join("a_file");
        std::fs::write(&bad, b"x").unwrap();
        let sink = EventSink::spawn(bad.join("events"), 8);
        for n in 0..5 {
            sink.try_write(sample(1_700_000_000_000, n));
        }
        sink.flush(Duration::from_secs(5));
        let c = sink.counters();
        assert_eq!(c.written, 0, "不可写目录不应有成功写入");
        assert!(c.write_fails >= 1, "写失败必须被计数：{c:?}");
        // 程序还活着（没 panic），计数可查。
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_cap_rolls_to_next_shard() {
        let dir = tmpdir("roll");
        let sink = EventSink::spawn(dir.clone(), 64);
        // 造一行超过 5MB 的记录，逼出第二卷。
        let big = format!(
            r#"{{"event":"app_start","ts":1700000000000,"pad":"{}"}}"#,
            "x".repeat(MAX_FILE_BYTES as usize + 10)
        );
        sink.try_write(big.clone());
        sink.try_write(big);
        sink.flush(Duration::from_secs(10));
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string()))
            .collect();
        assert_eq!(names.len(), 2, "超过 5MB 应换卷：{names:?}");
        assert!(names.iter().any(|n| n.contains("-2.jsonl")), "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn daily_rollover_uses_ts_date() {
        let dir = tmpdir("day");
        let sink = EventSink::spawn(dir.clone(), 64);
        // 2023-11-14 UTC 与 2023-11-15 UTC：至少两个文件名（时区偏移可能不同日）。
        sink.try_write(sample(1_699_920_000_000, 1));
        sink.try_write(sample(1_700_006_400_000, 2));
        sink.flush(Duration::from_secs(5));
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string()))
            .collect();
        assert_eq!(names.len(), 2, "跨天必须滚动：{names:?}");
        assert!(names.iter().all(|n| n.starts_with("events-")), "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
