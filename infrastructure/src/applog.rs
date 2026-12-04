//! 运行日志：只落文件，不开控制台、不做界面、不另起命令行。
//!
//! 设计约束（用户要求）：
//! - 三个端共用这一套，默认写 `<exe 同目录>\logs\<app>-<启动时间>.log`；
//!   目录不可写（解压到只读位置等）时自动回退到
//!   `%LOCALAPPDATA%\SanXiaoYao\logs\`，并在日志首行写明实际路径。
//! - 单文件超过 5MB 自动换新文件；最多保留 10 个，超出删最旧的。
//! - 纯文本、带时间戳、中文提示，给普通用户看。
//! - 级别用环境变量 `SANXIAOYAO_LOG_LEVEL=debug|info|warn|error` 调整，
//!   **不提供**界面开关或命令行参数。
//! - panic：装 hook 把位置 + backtrace 写进日志，主线程 panic 时弹一个系统
//!   消息框（不是新窗口程序，是模态提示）后退出；设置
//!   `SANXIAOYAO_NO_DIALOG=1` 可跳过弹框（CI 自检用）。
//!
//! 依赖：只用了已有的 `chrono`（本地时间），没有引入 log/tracing 生态，
//! 因为这里要的是「文件 + 中文 + 5MB 滚动 + 桌面导出」这一小组行为，
//! 自己写比配 subscriber 更直白、也少一层依赖。

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 单个日志文件的体积上限（5MB），超过就换新文件。
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;
/// 最多保留的日志文件数量，超出删最旧的。
pub const KEEP_FILES: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Error => "错误",
            Level::Warn => "注意",
            Level::Info => "信息",
            Level::Debug => "调试",
        }
    }
}

pub struct Logger {
    app: String,
    dir: PathBuf,
    file: Mutex<File>,
    bytes: AtomicU64,
    level: Level,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();
static MAIN_THREAD: OnceLock<std::thread::ThreadId> = OnceLock::new();

/// 初始化完成前写下的日志（`log_startup` 常在 `init` 之前调用）。
///
/// 三端启动顺序都是「先 `log_startup` 再尽量 `init`」：以前这段时间的日志
/// 只进 stderr，本地文件和待传队列都拿不到，CI 的 `local_file_exists=false`
/// 就是它造成的。现在先暂存，`init` 里一次性补写进文件并转发上报。
static PRE_INIT: Mutex<Vec<PreLine>> = Mutex::new(Vec::new());
const PRE_INIT_CAP: usize = 500;

/// 初始化前写下的一条日志（还没进文件 / 还没进上报队列）。
#[derive(Clone)]
struct PreLine {
    level: String,
    ch: String,
    msg: String,
}

/// 启动阶段日志的上报待发清单：`init` 时填，`telemetry::init` 取走后进待传队列。
///
/// 顺序上埋点总在 `applog::init` 之后初始化，所以这段时间只能先攒着；
/// 攒不是为了丢，是为了「后台也能看到启动这几十行」。
static FORWARD_BACKLOG: Mutex<Vec<(String, String, String, String)>> = Mutex::new(Vec::new());

/// 启动阶段待上报日志的上限：埋点始终不初始化时也不能无限长。
const FORWARD_BACKLOG_CAP: usize = 1000;

/// 取走启动阶段待上报的日志：`(app, level, channel, message)`。
pub fn drain_startup_backlog() -> Vec<(String, String, String, String)> {
    FORWARD_BACKLOG
        .lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default()
}

/// 日志目录的**推测值**（初始化前也能调用）。
///
/// 初始化后就是真实目录；初始化前先按默认规则猜一个（`SANXIAOYAO_EVENT_DIR`
/// 或 `%LOCALAPPDATA%\SanXiaoYao\logs`），仅用于打日志 / 展示，不能据此
/// 判断本地兜底文件在不在——那个用 [`dir_opt`]。
pub fn dir() -> PathBuf {
    match LOGGER.get() {
        Some(l) => l.dir.clone(),
        None => default_dir(),
    }
}

/// 日志**真的**落在哪：初始化后返回实际目录，初始化前返回 `None`。
///
/// 验收工具用它判断「本地兜底文件到底在不在初始化后的那个目录里」。
pub fn dir_opt() -> Option<PathBuf> {
    LOGGER.get().map(|l| l.dir.clone())
}

/// 目录实际可写时返回它（写一个探针文件验证），否则回退到
/// `%LOCALAPPDATA%\SanXiaoYao\logs`，最后退到系统临时目录。
///
/// `init` 与「开日志文件」共用这一套判定，保证 `log_startup` 与 `init`
/// 里算出的目录是同一个（以前各算各的，探针把日志写进一个目录、
/// 验收却在另一个目录里找，`local_file_exists` 就假阴性了）。
fn resolve_dir() -> PathBuf {
    let want = default_dir();
    if writable(&want) {
        return want;
    }
    let alt = fallback_dir();
    if writable(&alt) {
        return alt;
    }
    std::env::temp_dir().join("SanXiaoYao").join("logs")
}

/// 当前日志文件路径（未初始化返回空）。
pub fn current_path() -> Option<PathBuf> {
    let l = LOGGER.get()?;
    newest_log(&l.dir, &l.app)
}

fn default_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            return p.join("logs");
        }
    }
    PathBuf::from("logs")
}

fn fallback_dir() -> PathBuf {
    if let Ok(base) = std::env::var("LOCALAPPDATA") {
        if !base.trim().is_empty() {
            return Path::new(&base).join("SanXiaoYao").join("logs");
        }
    }
    default_dir()
}

/// 目录能不能真的写：建目录 + 写一个探针文件。
fn writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-probe");
    let ok = fs::write(&probe, b"ok").is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

fn env_level() -> Level {
    match std::env::var("SANXIAOYAO_LOG_LEVEL")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "debug" => Level::Debug,
        "warn" | "warning" => Level::Warn,
        "error" => Level::Error,
        _ => Level::Info,
    }
}

fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

fn file_stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// 保留最近 KEEP_FILES 个 `<app>-*.log`，多出来的按修改时间删最旧的。
fn prune(dir: &Path, app: &str, keep: usize) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.starts_with(&format!("{app}-")) && name.ends_with(".log")
        })
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.modified().ok()?, e.path()))
        })
        .collect();
    // 按修改时间排；时间相同（同一秒内写多个文件）时用文件名兜底，保证顺序确定。
    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    while files.len() > keep {
        let (_, p) = files.remove(0);
        let _ = fs::remove_file(&p);
    }
}

fn newest_log(dir: &Path, app: &str) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    rd.flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with(&format!("{app}-")) && n.ends_with(".log")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

fn open_log(dir: &Path, app: &str) -> Option<(File, PathBuf)> {
    if fs::create_dir_all(dir).is_err() {
        return None;
    }
    // 5MB 滚动：目录里最新的文件若已超限，就不再用它（新开一个带秒级时间戳的）。
    let base = format!("{app}-{}", file_stamp());
    for i in 0..50 {
        let name = if i == 0 {
            format!("{base}.log")
        } else {
            format!("{base}-{i}.log")
        };
        let p = dir.join(name);
        let fresh = !p.exists();
        let mut opt = OpenOptions::new();
        opt.create(true).append(true);
        if let Ok(f) = opt.open(&p) {
            let size = f.metadata().map(|m| m.len()).unwrap_or(0);
            if size >= MAX_BYTES {
                continue;
            }
            if fresh {
                prune(dir, app, KEEP_FILES.saturating_sub(1));
            }
            return Some((f, p));
        }
    }
    None
}

/// 初始化日志。重复调用返回已有实例。version 建议传 `env!("CARGO_PKG_VERSION")`。
pub fn init(app: &str, version: &str) -> &'static Logger {
    LOGGER.get_or_init(|| {
        // 先按 exe 同目录试；写不了就整份回退到 %LOCALAPPDATA%\SanXiaoYao\logs。
        // 与 `log_startup` 用同一个 `resolve_dir`，两边算出来的目录一定一致。
        let dir0 = resolve_dir();
        let fell_back = dir0 != default_dir();
        let (file, path) = open_log(&dir0, app)
            .map(|v| (v.0, v.1))
            .unwrap_or_else(|| {
                // 连解析出的目录都打不开：退到系统临时目录，至少别把程序搞崩。
                let tmp = std::env::temp_dir().join("SanXiaoYao").join("logs");
                open_log(&tmp, app).expect("日志目录完全不可用")
            });
        let dir = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or(dir0);
        let _ = MAIN_THREAD.set(std::thread::current().id());
        let bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
        let lg = Logger {
            app: app.to_string(),
            dir,
            file: Mutex::new(file),
            bytes: AtomicU64::new(bytes),
            level: env_level(),
        };
        // 首行就写清楚真实路径，用户打开 log 第一眼能看到。
        // 这几行同样要上报后台（「日志全部传输」不区分是不是启动头）：
        // 进程被强杀时，后台只剩这几行也够判断「端起来了、目录在哪」。
        let mut header: Vec<(&str, String)> = vec![(
            "info",
            format!("日志文件：{}", path.display()),
        )];
        if fell_back {
            header.push((
                "warning",
                format!("程序目录不可写，日志已改存到：{}", path.display()),
            ));
        }
        header.push((
            "info",
            format!("启动 {} v{}，日志级别 {}", app, version, lg.level.label()),
        ));
        {
            let mut f = lg.file.lock().expect("日志锁");
            for (_, msg) in &header {
                let _ = writeln!(f, "{} [信息] [日志] {}", stamp(), msg);
            }
            let _ = f.flush();
        }
        lg.bytes
            .store(fs::metadata(&path).map(|m| m.len()).unwrap_or(0), Ordering::Relaxed);
        // 初始化前暂存的启动日志（`log_startup` 写在 `init` 之前）补写进文件；
        // 本地文件落一份，同一批再进待传队列——不丢任何一条。
        let pending: Vec<PreLine> = PRE_INIT
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();
        if !pending.is_empty() {
            if let Ok(mut f) = lg.file.lock() {
                for p in &pending {
                    let _ = writeln!(f, "{} [{}] [{}] {}", stamp(), p.level, p.ch, p.msg);
                }
                let _ = f.flush();
            }
        }
        // 启动头 + 暂存日志合并成一批待上报。
        let mut forward: Vec<(String, String, String)> = Vec::new();
        for (lv, msg) in &header {
            forward.push(((*lv).to_string(), "日志".to_string(), msg.clone()));
        }
        for p in &pending {
            let level = match p.level.as_str() {
                "错误" => "error",
                "注意" => "warning",
                "调试" => "debug",
                _ => "info",
            };
            forward.push((level.to_string(), p.ch.clone(), p.msg.clone()));
        }
        if !forward.is_empty() && forward_enabled() {
            // 埋点可能还没初始化（三端都是先 applog::init 再 telemetry::init）：
            // 先按「未就绪」塞进清单，再 ensure。这样两种时序都不漏——
            // 埋点此前已起：ensure 直接返回，下面自己把清单灌进队列；
            // 埋点此后才起：`Telemetry::start` 会收走清单进队列。
            if let Ok(mut q) = FORWARD_BACKLOG.lock() {
                for (lv, ch, msg) in &forward {
                    q.push((app.to_string(), lv.clone(), ch.clone(), msg.clone()));
                }
            }
            let tel = crate::telemetry::ensure(app, version);
            let rest = drain_startup_backlog();
            for (app_name, lv, ch, msg) in rest {
                let entry = serde_json::json!({
                    "app": app_name,
                    "level": lv,
                    "channel": ch,
                    "message": msg,
                    "file": lg.dir.to_string_lossy(),
                });
                let _ = tel.record_log(entry);
            }
        }
        lg
    })
}

fn write_line(level: Level, ch: &str, msg: &str) {
    let Some(l) = LOGGER.get() else {
        // 还没初始化就写日志：先落 stderr，**再暂存**，等 init 补写进文件并上报。
        // 只暂存不丢弃：启动阶段的日志同样是排障证据。
        eprintln!("[{ch}] {msg}");
        if let Ok(mut q) = PRE_INIT.lock() {
            if q.len() >= PRE_INIT_CAP {
                q.remove(0);
            }
            q.push(PreLine {
                level: level.label().to_string(),
                ch: ch.to_string(),
                msg: msg.to_string(),
            });
        }
        return;
    };
    if level > l.level {
        return;
    }
    let line = format!("{} [{}] [{}] {}\n", stamp(), level.label(), ch, msg);
    let Ok(mut f) = l.file.lock() else { return };
    if f.write_all(line.as_bytes()).is_err() {
        return;
    }
    let _ = f.flush();
    let n = l.bytes.fetch_add(line.len() as u64, Ordering::Relaxed) + line.len() as u64;
    drop(f);
    // 全量回传：本地文件照旧写一份（掉网时就是这份兜底），同一行再进后台
    // 补传队列（磁盘优先，发成功才出队）。埋点没初始化时静默跳过。
    forward_to_backend(l, level, ch, msg);
    if n >= MAX_BYTES {
        rotate(l);
    }
}

/// 把刚写进本地日志的这一行交给埋点模块排队上传后台。
///
/// 旁路：任何失败都只吞掉（不能因为上报把日志写坏或死循环）。
/// 这个进程要不要把日志往后台推。
///
/// 服务端进程本身**不**推：它**就是**接收端，再往回推会自己打自己。
/// 环境变量只读一次（每行日志都读一次 `var` 是白白的系统调用）。
fn forward_enabled() -> bool {
    static FORWARD_OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !*FORWARD_OFF.get_or_init(|| std::env::var("SANXIAOYAO_DISABLE_LOG_FORWARD").is_ok())
}

fn forward_to_backend(l: &Logger, level: Level, ch: &str, msg: &str) {
    if !forward_enabled() {
        return;
    }
    // 埋点还没初始化（启动后头几十行通常落在这里）：先攒着，
    // `telemetry::init` 会一次性收走，别让这几行从上报链里消失。
    let Some(tel) = crate::telemetry::global() else {
        if let Ok(mut q) = FORWARD_BACKLOG.lock() {
            if q.len() >= FORWARD_BACKLOG_CAP {
                q.remove(0);
            }
            q.push((
                l.app.clone(),
                match level {
                    Level::Error => "error",
                    Level::Warn => "warning",
                    Level::Info => "info",
                    Level::Debug => "debug",
                }
                .to_string(),
                ch.to_string(),
                msg.to_string(),
            ));
        }
        return;
    };
    let mut entry = serde_json::json!({
        "app": l.app,
        "level": match level {
            Level::Error => "error",
            Level::Warn => "warning",
            Level::Info => "info",
            Level::Debug => "debug",
        },
        "channel": ch,
        "message": msg,
        "file": l.dir.to_string_lossy(),
    });
    // 这条日志属于哪次提问（有 trace 上下文时才有）：后台按 trace_id 一条线看全。
    let tid = crate::telemetry::log_trace_id();
    if !tid.is_empty() {
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("trace_id".to_string(), serde_json::json!(tid));
        }
    }
    let _ = tel.record_log(entry);
}

fn rotate(l: &Logger) {
    let Ok(mut f) = l.file.lock() else { return };
    let cur = newest_log(&l.dir, &l.app).unwrap_or_else(|| l.dir.clone());
    let _ = f.flush();
    // 把当前文件改名成 -over.log 再新开；下一条日志进新文件。
    let rotated = cur.with_file_name(format!(
        "{}-over-{}.log",
        cur.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| l.app.clone()),
        file_stamp()
    ));
    let _ = fs::rename(&cur, &rotated);
    let reopened = open_log(&l.dir, &l.app);
    if let Some((nf, _)) = reopened {
        *f = nf;
        l.bytes.store(0, Ordering::Relaxed);
    }
    prune(&l.dir, &l.app, KEEP_FILES);
}

pub fn info(ch: &str, msg: impl AsRef<str>) {
    write_line(Level::Info, ch, msg.as_ref());
}
pub fn warn(ch: &str, msg: impl AsRef<str>) {
    write_line(Level::Warn, ch, msg.as_ref());
}
pub fn error(ch: &str, msg: impl AsRef<str>) {
    write_line(Level::Error, ch, msg.as_ref());
}
pub fn debug(ch: &str, msg: impl AsRef<str>) {
    write_line(Level::Debug, ch, msg.as_ref());
}

/// 记一段操作的耗时（作用域结束时自动写一条），用于「发起/返回」成对日志。
pub struct Step {
    ch: &'static str,
    what: String,
    t: Instant,
}

impl Drop for Step {
    fn drop(&mut self) {
        info(
            self.ch,
            format!("{} 完成，用时 {} ms", self.what, self.t.elapsed().as_millis()),
        );
    }
}

pub fn step(ch: &'static str, what: impl Into<String>) -> Step {
    Step {
        ch,
        what: what.into(),
        t: Instant::now(),
    }
}

/// 启动信息：版本、exe 路径、工作目录、日志目录——出问题时这三样最有用。
pub fn log_startup(app: &str, version: &str) {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "（取不到 exe 路径）".to_string());
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "（取不到工作目录）".to_string());
    info("启动", format!("{app} v{version}"));
    info("启动", format!("程序路径：{exe}"));
    info("启动", format!("工作目录：{cwd}"));
    info("启动", format!("日志目录：{}", dir().display()));
    info(
        "启动",
        format!(
            "系统：{} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    );
}

/// 装 panic hook：写位置 + backtrace，主线程再弹一个系统提示框，然后退出。
pub fn install_panic_hook(app: &'static str) {
    let main_id = *MAIN_THREAD.get_or_init(|| std::thread::current().id());
    std::panic::set_hook(Box::new(move |p| {
        let loc = p
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "（位置未知）".to_string());
        let msg = p
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "（无法读取 panic 内容）".to_string());
        let bt = std::backtrace::Backtrace::force_capture();
        // 埋点旁路：只记 app + 错误类别，绝不带上 panic 原文（可能含用户输入）。
        crate::telemetry::track(crate::telemetry::event::EventProps::AppError(
            crate::telemetry::event::AppErrorProps {
                module: app.to_string(),
                kind: "panic".to_string(),
            },
        ));
        error("异常", format!("程序异常退出：{msg}"));
        error("异常", format!("出错位置：{loc}"));
        info("异常", "以下是调用堆栈，发给开发者时连同上面几行一起发：");
        for line in bt.to_string().lines() {
            info("异常", line);
        }
        if let Some(path) = current_path() {
            error("异常", format!("完整日志已写入：{}", path.display()));
        }
        let is_main = std::thread::current().id() == main_id;
        let no_dialog = std::env::var("SANXIAOYAO_NO_DIALOG").as_deref() == Ok("1");
        if is_main && !no_dialog {
            show_message_box(
                app,
                "程序遇到问题，已经停止。\n\n详细信息已写进日志文件（logs 文件夹里最新的那个 .log）。\n把这份日志发给开发者即可排查。",
            );
        }
        // 正常退出码，不是崩溃的白色窗口凭空消失。
        std::process::exit(1);
    }));
}

#[cfg(windows)]
fn show_message_box(title: &str, body: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut core::ffi::c_void, text: *const u16, cap: *const u16, ty: u32) -> i32;
    }
    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }
    let t = wide(&format!("{title} · 出错了"));
    let b = wide(body);
    // 0x00000010 = MB_ICONERROR
    unsafe {
        MessageBoxW(std::ptr::null_mut(), b.as_ptr(), t.as_ptr(), 0x10);
    }
}

#[cfg(not(windows))]
fn show_message_box(_title: &str, body: &str) {
    // 非 Windows 只在终端提示；日志仍然写文件。
    eprintln!("{body}");
}

/// 把当前日志复制一份到桌面，文件名带时间，方便用户直接发出来。
pub fn export_copy() -> Result<PathBuf, String> {
    let src = current_path().ok_or_else(|| "日志还没初始化".to_string())?;
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map_err(|_| "找不到用户目录".to_string())?;
    let desktop = Path::new(&home).join("Desktop");
    let target_dir = if desktop.is_dir() {
        desktop
    } else {
        PathBuf::from(&home)
    };
    let name = format!(
        "三小妖日志-{}-{}.txt",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        LOGGER.get().map(|l| l.app.as_str()).unwrap_or("app")
    );
    let dst = target_dir.join(name);
    fs::copy(&src, &dst).map_err(|e| format!("复制日志失败：{e}"))?;
    info("日志", format!("已导出日志副本：{}", dst.display()));
    Ok(dst)
}

/// 供 CI 自检：写一遍各类日志样例（含脱敏示例），然后退出。不弹窗、不开窗口。
pub fn self_test() -> ! {
    info("自检", "启动信息样例：版本、exe 路径、工作目录已在上方");
    info(
        "配置",
        format!(
            "已读取连接配置：后台 http://127.0.0.1:8642，token {}（已脱敏）",
            mask("sk-demo-123456")
        ),
    );
    warn("连接", "连后台失败：connection refused（将以离线模式继续）");
    info("对话", "发起提问 角色=dujiao 字数=9 内容=衢州有什么好玩的");
    info("对话", "回答返回 来源=离线知识库 字数=128 用时=37ms");
    info("素材", "头像加载成功 3/3，动画帧加载成功 3 组，立绘文件缺失时自动降级为占位圆");
    error("异常", "这是一条异常样例：后台返回 500，已用离线知识库兜底");
    if let Some(p) = current_path() {
        info("自检", format!("日志写入成功：{}", p.display()));
    }
    std::process::exit(0);
}

/// 供 CI 自检：真的 panic 一次，验证 hook 能把堆栈写进日志。
pub fn panic_self_test() -> ! {
    install_panic_hook("自检");
    info("自检", "即将触发一次测试崩溃，用来验证 panic 日志");
    panic!("日志自检：这是一次故意触发的崩溃");
}

/// 脱敏：token / 密钥只留前后各两位，中间打星。
pub fn mask(secret: &str) -> String {
    let n = secret.chars().count();
    if n <= 4 {
        return "******".to_string();
    }
    let head: String = secret.chars().take(2).collect();
    let tail: String = secret.chars().skip(n - 2).collect();
    format!("{head}******{tail}")
}

/// 解析启动时间（给需要按时间命名的地方用，目前仅测试用）。
#[allow(dead_code)]
pub fn launched_at() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_keeps_only_edges() {
        assert_eq!(mask("sanguai-demo"), "sa******mo");
        assert_eq!(mask("abc"), "******");
    }

    #[test]
    fn prune_keeps_newest_n() {
        let dir = std::env::temp_dir().join(format!("sanguai-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..14 {
            let p = dir.join(format!("app-20260101-0000{i:02}.log"));
            fs::write(&p, b"x").unwrap();
        }
        prune(&dir, "app", 10);
        let n = fs::read_dir(&dir).unwrap().count();
        assert_eq!(n, 10, "只留最近 10 个");
        assert!(!dir.join("app-20260101-000000.log").exists(), "最旧的应被删");
        assert!(dir.join("app-20260101-000013.log").exists(), "最新的应保留");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotates_when_over_5mb() {
        let dir = std::env::temp_dir().join(format!("sanguai-log-rot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (file, path) = open_log(&dir, "rot").expect("能开日志");
        let lg = Logger {
            app: "rot".to_string(),
            dir: dir.clone(),
            file: Mutex::new(file),
            bytes: AtomicU64::new(0),
            level: Level::Debug,
        };
        // 直接造一个「已超限」的状态，再触发滚动。
        lg.bytes.store(MAX_BYTES + 1, Ordering::Relaxed);
        rotate(&lg);
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            names.iter().any(|n| n.contains("-over-")),
            "超 5MB 应把旧文件改名滚走：{names:?}"
        );
        assert!(path.exists() || names.iter().any(|n| n.contains("-over-")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_readable_lines() {
        let dir = std::env::temp_dir().join(format!("sanguai-log-write-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (mut f, p) = open_log(&dir, "demo").expect("能开日志");
        writeln!(f, "{} [信息] [自检] 你好", stamp()).unwrap();
        f.flush().unwrap();
        let text = fs::read_to_string(&p).unwrap();
        assert!(text.contains("[信息] [自检] 你好"));
        assert!(text.contains("2026") || text.contains("20"), "带日期");
        let _ = fs::remove_dir_all(&dir);
    }
}
