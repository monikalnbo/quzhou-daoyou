#![cfg_attr(windows, windows_subsystem = "windows")]
// Windows 上以 GUI 子系统链接：双击运行不弹黑色控制台窗口。
// 日志走文件（见 infrastructure/src/applog.rs），不需要控制台；
// 从已有的控制台/CI 启动时，标准输出仍会接过去。
//! 《三小妖上岗》游客端（导览上下文，sanguai-visitor）。
//! 只做界面与协议适配：聊天优先走后台 API；后台连不上时，自动用内嵌知识库
//! 跑同一套应用层用例（离线模式，界面小字标注）。不含任何商家 / 后台功能。
//!
//! 首页信息架构（本版）：
//!   顶：只有一团**悬浮圆形头像**（名字 + 状态），没有通栏 | 中：消息流 / 空态
//!   底：胶囊形输入条 | 左上：圆形设置按钮 → **左侧**抽屉（小妖 / 字体大小 / 退出）
//!   右上：全屏切换。**退出入口在抽屉里**（不显眼），点了先要管理员密码。
//!
//! 景区公用机（kiosk）：默认全屏无标题栏、没有键盘。**ESC 免密直接退出**（现场应急）；
//! 鼠标点「退出」会弹密码卡，配一个屏幕虚拟键盘（点着输、掩码显示），连错 5 次锁 30 秒。
//! 对话历史仍然落盘，但界面上**不再有历史列表**（没有侧栏、没有搜索、没有删除入口）；
//! 每次启动接着上一次那段会话继续聊。
//! 游客端没有后台连接表单、开发者开关、日志目录路径，也没有任何商家 / 计费界面。
//!
//! 上下文收起：小妖答完一句后 2 分钟没有新问题，就把当前这页的对话从「正在聊」
//! 挪到归档（见 [`CONTEXT_IDLE_RESET_SECS`] 与 `VisitorApp::archive_context`）。
//!
//! 自检：SANXIAOYAO_SELFTEST=1 → 走 API 问一句并把结果写 /tmp/visitor_selftest.json 后退出；
//!       SANXIAOYAO_SELFTEST_OFFLINE=1 → 同上，但强制离线用例。

use eframe::egui;
use egui::RichText;
use sanguai_application::{ChatRequest, ChatResponse, SanGuaiServices, UnavailableAiGateway};
use sanguai_domain::*;
use sanguai_infrastructure::api_contract::VisitorMessagesResponse;
use sanguai_infrastructure::client_trace;
use sanguai_infrastructure::embedded::OfflineStore;
use sanguai_infrastructure::exit_gate::{self, ExitVerdict};
use sanguai_infrastructure::http_client::VisitorClient;
use sanguai_infrastructure::prefs::{self, Prefs};
use sanguai_infrastructure::telemetry::event::*;
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::{applog, load_seed, ConnConfig, LocalStore};
use sanguai_ui as kit;
use sanguai_ui::input_mode::{self as imode, InputMode, InputPath};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

fn offline_services() -> Arc<SanGuaiServices> {
    let store = OfflineStore::new();
    Arc::new(SanGuaiServices::new(
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
        Arc::new(UnavailableAiGateway),
        store.clone(),
        store.clone(),
        store.clone(),
        store,
    ))
}

fn selftest(offline: bool) -> ! {
    let store = LocalStore::open("sanguai_visitor_db");
    let conn: ConnConfig = store.get("conn").unwrap_or_default();
    let result = if offline {
        offline_services()
            .ask_visitor("dujiao", "衢州有什么好玩的")
            .answer
            .clone()
    } else {
        match VisitorClient::new(&conn).chat(&ChatRequest {
            context: "visitor".to_string(),
            shop_id: None,
            monster: "dujiao".to_string(),
            message: "衢州有什么好玩的".to_string(),
            device_id: None,
            device_name: None,
            session_id: None,
        }) {
            Ok(resp) => resp.answer,
            Err(e) => format!("ERROR: {e}"),
        }
    };
    let out = serde_json::json!({"offline": offline, "result": result});
    let _ = std::fs::write("/tmp/visitor_selftest.json", out.to_string());
    println!("{out}");
    std::process::exit(0);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 日志自检（CI 用）：写样例 / 故意崩溃，只落文件不弹窗。
    if std::env::var("SANXIAOYAO_LOG_SELFTEST").as_deref() == Ok("1") {
        applog::init("visitor", env!("CARGO_PKG_VERSION"));
        applog::log_startup("visitor", env!("CARGO_PKG_VERSION"));
        applog::self_test();
    }
    if std::env::var("SANXIAOYAO_LOG_PANIC").as_deref() == Ok("1") {
        applog::init("visitor", env!("CARGO_PKG_VERSION"));
        applog::log_startup("visitor", env!("CARGO_PKG_VERSION"));
        applog::panic_self_test();
    }
    // 正常启动：先开日志、装 panic hook，再开窗口。
    applog::init("visitor", env!("CARGO_PKG_VERSION"));
    applog::install_panic_hook("游客端");
    applog::log_startup("visitor", env!("CARGO_PKG_VERSION"));
    // 埋点（旁路）：本地事件日志永远可用；是否上报由设置文件决定（默认关）。
    let tel = telemetry::init("visitor", env!("CARGO_PKG_VERSION"));
    let (tel_prefs, _tel_path) = prefs::load("visitor");
    let tel_conn: ConnConfig = LocalStore::open("sanguai_visitor_db")
        .get("conn")
        .unwrap_or_default();
    tel.set_upload(tel_prefs.telemetry_enabled, &tel_conn.base_url, &tel_conn.token);
    applog::info(
        "埋点",
        format!(
            "事件日志目录={} 上报={} 匿名标识={}",
            telemetry::sink::default_dir().display(),
            if tel_prefs.telemetry_enabled { "开" } else { "关（只落本地）" },
            tel.pseudo_id()
        ),
    );
    telemetry::track(EventProps::AppStart(AppStartProps {
        site: "visitor".to_string(),
    }));
    // 埋点自检（CI 用）：真走一遍有界队列 + 后台写盘，再落 a_exit 后退出。
    // 用 SANXIAOYAO_EVENT_DIR 指到临时目录，不碰真实用户 APPDATA。
    if std::env::var("SANXIAOYAO_EVENT_SELFTEST").as_deref() == Ok("1") {
        telemetry::track(EventProps::RoleSelect(RoleSelectProps {
            role: "baibu".to_string(),
            previous: "dujiao".to_string(),
        }));
        telemetry::track(EventProps::ChatSend(ChatSendProps {
            role: "visitor".to_string(),
            channel: "visitor".to_string(),
            length: 12,
            offline: false,
        }));
        telemetry::track(EventProps::ChatReplyReceived(ChatReplyReceivedProps {
            role: "visitor".to_string(),
            source: "ai".to_string(),
            length: 64,
            latency_ms: 120,
            offline: false,
        }));
        if let Some(t) = telemetry::global() {
            let c = t.counters();
            telemetry::track(EventProps::AppExit(AppExitProps {
                site: "visitor".to_string(),
                uptime_ms: t.uptime_ms(),
            }));
            telemetry::shutdown();
            // GUI 子系统进程可能没有控制台，写 stdout 失败也不能 panic。
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stdout(),
                "埋点自检 目录={} 写入={} 丢弃={} 写失败={} 匿名标识={}",
                telemetry::sink::default_dir().display(),
                c.written,
                c.dropped,
                c.write_fails,
                t.pseudo_id()
            );
        }
        std::process::exit(0);
    }
    if std::env::var("SANXIAOYAO_SELFTEST").map(|v| v == "1").unwrap_or(false) {
        selftest(false);
    }
    if std::env::var("SANXIAOYAO_SELFTEST_OFFLINE").map(|v| v == "1").unwrap_or(false) {
        selftest(true);
    }
    // 资源自查：不开窗口，打印内嵌动画帧的解码结果后退出。
    if kit::verify_cli() {
        return Ok(());
    }
    // 窗口尺寸可用环境变量覆盖（截图脚本按 1180 / 860 / 720 三档拍摄）。
    // 只影响初始窗口大小，不改变 min_inner_size 的产品下限。
    let env_f = |k: &str, d: f32| -> f32 {
        std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok()).filter(|v| *v > 0.0).unwrap_or(d)
    };
    let init_w = env_f("SANXIAOYAO_UI_WIDTH", 1180.0);
    let init_h = env_f("SANXIAOYAO_UI_HEIGHT", 800.0);
    // 默认全屏打开：`ViewportBuilder::with_fullscreen(true)`（eframe/egui 0.29）。
    // 截图脚本可用 `SANXIAOYAO_UI_WINDOWED=1` 改成窗口模式（只影响取证，不影响产品默认值）。
    let start_windowed = std::env::var("SANXIAOYAO_UI_WINDOWED").as_deref() == Ok("1");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([init_w, init_h])
            .with_min_inner_size([720.0, 600.0])
            .with_fullscreen(!start_windowed)
            // 产品形态是全屏 kiosk：全屏时不画标题栏；只有截图用的窗口模式才带边框。
            .with_decorations(start_windowed)
            .with_title("三小妖上岗 · 游客端"),
        ..Default::default()
    };
    let result = eframe::run_native(
        "三小妖上岗 · 游客端",
        options,
        Box::new(move |cc| {
            kit::setup_fonts(&cc.egui_ctx);
            kit::setup_style(&cc.egui_ctx);
            let mut app = VisitorApp::new(&cc.egui_ctx);
            // 启动就把配置文件里的字号应用到整块界面（设置里改字号走同一个函数）。
            kit::apply_font_scale(&cc.egui_ctx, app.prefs.font_body);
            // 截图脚本用：启动即展开设置抽屉（不影响正常使用）。
            if std::env::var("SANXIAOYAO_UI_DRAWER").as_deref() == Ok("1") {
                app.drawer_open = true;
            }
            if std::env::var("SANXIAOYAO_UI_SEED").as_deref() == Ok("1") {
                app.seed_demo_history();
            }
            Ok(Box::new(app))
        }),
    );
    // 窗口正常关闭（含 run_demo 的 process::exit 之外的路径）：记 app_exit 并刷盘。
    let tel = telemetry::global();
    if let Some(t) = tel {
        telemetry::track(EventProps::AppExit(AppExitProps {
            site: "visitor".to_string(),
            uptime_ms: t.uptime_ms(),
        }));
    }
    telemetry::shutdown();
    result.map_err(|e| -> Box<dyn std::error::Error> { format!("窗口运行失败：{e}").into() })
}

struct Pending {
    resp: ChatResponse,
    offline: bool,
    sess: String,
    /// 从发出到收到答案的耗时（毫秒），只用于埋点。
    latency_ms: u64,
    /// 后台请求失败的原因；有值说明这一轮是离线兜底。
    err: Option<String>,
}

/// 会话元信息：id（`sess-<秒>`）决定排序与「新对话在上」，monster 决定头像。
#[derive(Clone)]
struct SessionMeta {
    id: String,
    monster: String,
}

struct VisitorApp {
    assets: kit::Assets,
    store: LocalStore,
    /// 本机稳定设备标识（首次运行生成并持久化，自动发现 / 会话都靠它）
    device_id: String,
    services: Arc<SanGuaiServices>,
    seed_visitor: Vec<QaEntry>,
    cur: String,
    /// 最近一次切换小妖的时刻（秒）；头像台据此做 0.45 秒淡入过渡。
    switch_t: f64,
    /// 会话历史（新在前） + 每个会话的消息状态。
    history: Vec<SessionMeta>,
    cur_sess: String,
    chats: HashMap<String, kit::ChatState>,
    story_idx: HashMap<String, usize>,
    thinking: bool,
    offline_now: bool,
    /// 设置抽屉开合 + 滑出进度（0..1）。
    drawer_open: bool,
    drawer_anim: f32,
    /// 抽屉的 Tab 焦点陷阱：按下 Tab/Shift+Tab 的这一帧先记下来，
    /// 等抽屉画完、拿到本帧控件清单后再决定焦点给谁。
    drawer_focus_cycle: Option<bool>, // Some(shift) = 这一帧要挪焦点
    /// 抽屉内可聚焦控件的顺序清单（每帧按绘制顺序重建）。
    drawer_stops: Vec<egui::Id>,
    /// 抽屉**打开前**焦点所在的控件 id。关抽屉时把焦点还给它（egui 0.29 的
    /// `surrender_focus` 只清焦点不会自动回位，不记这里焦点就丢了）。
    drawer_prev_focus: Option<egui::Id>,
    /// 通用设置：动画开关与音量（沿用原配置项，界面只保留小妖 / 字号 / 退出）。
    anim_on: bool,
    volume: f32,
    /// 当前是否全屏（启动默认全屏；F11 / Esc 切换）。
    fullscreen: bool,
    /// 退出确认层（管理员密码）。
    exit_open: bool,
    /// 管理员密码（明文只活在内存里，上屏走 `TextEdit::password` + 自绘键盘）
    exit_pwd: String,
    /// 密码输入框的光标位置（字符下标）：自绘键盘按真实光标插字，
    /// 和 `ask_cursor` 同一套做法（见 [`Self::store_exit_cursor`]）。
    exit_cursor: usize,
    /// 密码输入框这一帧的 egui id：键盘改完文本把光标写回去。
    exit_te_id: Option<egui::Id>,
    exit_msg: String,
    exit_busy: bool,
    /// 鼠标退出密码门：连续错误计数与 30 秒冷却（纯规则在 `sanguai_visitor::kiosk`）。
    exit_gate: Gate,
    /// 虚拟键盘的大小写开关（公用机没有 Shift，靠屏幕上的「大写」键）。
    vk_shift: bool,
    /// 虚拟键盘的符号层开关（true = 显示符号行，false = 显示字母数字行）。
    vk_sym: bool,
    /// ── 游客提问的输入框 + 上滑虚拟键盘（微信式）─────────────────────────
    /// 输入框里的草稿：真正的文字输入框绑这一份（原来「点一句直接问」只有按钮）。
    ask_text: String,
    /// 键盘是否展开（目标态）；实际高度用下面的 `kbd_anim` 插值滑出。
    kbd_open: bool,
    /// 键盘滑出进度 0..1（`animate_value_with_time`，时长见 kiosk_input::ANIM_SECS）。
    kbd_anim: f32,
    /// 当前键盘层：字母数字 / 符号（含中文标点）/ 常用词。
    kbd_layer: AskLayer,
    /// 输入框这一帧的屏幕矩形：判断「点在空白处」时用。
    compose_rect: Option<egui::Rect>,
    /// 键盘面板这一帧的屏幕矩形（按目标高度算，动画中也用它判点击）。
    kbd_rect: Option<egui::Rect>,
    /// 提问键盘的大小写开关（和退出密码键盘的 `vk_shift` 分开，互不影响）。
    ask_shift: bool,
    /// 输入框的光标位置（字符下标）。键盘 / 候选按它插字，
    /// 每帧从 `TextEdit` 的 state 读出、写回，见 [`Self::apply_ask_key`]。
    ask_cursor: usize,
    /// 系统输入法的组字状态（纯状态机在 `sanguai_visitor::ime_guard`）：
    /// 组字中按回车不发送、不收起键盘，免得把半截拼音发出去。
    ime_frame: ime_guard::ImeFrame,
    /// 本帧是否禁止提交（出现过 IME 事件就禁止，含 commit 收尾的当帧）。
    ime_block_submit: bool,
    /// 输入框的 egui id：键盘改完文本要把光标写回它的 state。
    ask_te_id: Option<egui::Id>,
    /// 内置键盘的中/英模式（Windows 系统路径恒为 En，中文交给系统输入法）。
    cn_phase: CnPhase,
    /// 中文引擎（librime）或自带词库的统一出口；起不来也一定有个能出字的兜底。
    cn: CnBackend,
    /// 这一帧的候选（引擎模式是「本页 5 条」，自带词库同页数）。
    cn_candidates: Vec<ImeCandidate>,
    /// 这一帧有没有上一页 / 下一页（翻页按钮据此出现）。
    cn_has_prev: bool,
    cn_has_next: bool,
    /// 这一帧是否「有拼音正在组字、有候选可上屏」（空格/数字键据此改成上屏）。
    cn_composing: bool,
    /// 输入法策略结论：系统输入法（普通输入框 + 系统软键盘）还是内置自绘键盘。
    /// 启动时由 `sanguai_ui::input_mode::decide` 算一次，探测失败/拉起失败会回落内置。
    input_path: InputPath,
    /// 系统软键盘程序路径（只有系统路径才有）。
    osk_path: Option<PathBuf>,
    exit_tx: Sender<Result<sanguai_infrastructure::exit_gate::ExitCheck, String>>,
    exit_rx: Receiver<Result<sanguai_infrastructure::exit_gate::ExitCheck, String>>,
    /// 上一次真正应用过的正文字号：滑条变化时才重排界面、落盘。
    last_font: f32,
    /// 当前这句回答**完成**的时刻（None = 还没回答 / 已经收起）。
    /// 计时从这里开始：2 分钟没有新问题就把这页上下文归档。
    ctx_answered_at: Option<f64>,
    /// 已经归档过几次（只用于日志与取证，不显示在界面上）。
    ctx_archived: u64,
    /// 无头演示脚本（SANXIAOYAO_DEMO）；未设置时恒为 None，行为与原来一致。
    demo: Option<kit::DemoPlan>,
    demo_sent: bool,
    demo_switched: bool,
    demo_busy_until: f64,
    tx: Sender<Pending>,
    rx: Receiver<Pending>,
    /// 后台地址：只从配置文件读取，游客界面上没有任何入口
    /// （不渲染连接表单，也没有 `SANXIAOYAO_DEV` 之类的开关）。
    /// token 和它一起存在配置里，由 `conn()` 直接读，不留在 UI 状态上。
    base_url: String,
    /// 上次落盘的偏好值，避免每帧写文件。
    last_anim_on: bool,
    last_volume: f32,
    last_telemetry: bool,

    // ── 本轮新增：文件配置 / 键盘 / 离线 / 首次引导 ─────────────────────────
    /// 设置项（小妖 / 音量 / 动画 / 字号 / 是否已完成首次引导），落本地配置文件。
    prefs: Prefs,
    /// 配置文件真实路径（启动时打日志，验收时直接看这一行）。
    #[allow(dead_code)]
    prefs_path: PathBuf,
    /// 首次打开（没有配置、也没有历史）→ 先选一只小妖，只出现一次。
    guide_open: bool,
    /// 后台探活：独立的快速 ping（1.5s 连接超时），结果走 channel 回主线程。
    online: bool,
    ping_tx: Sender<bool>,
    ping_rx: Receiver<bool>,
    ping_inflight: bool,
    next_ping: f64,
    /// 已转人工的会话：会话 id → 上次收到的客服回复 seq（增量轮询用）。
    handoff_sent: std::collections::HashSet<String>,
    handoff_after: HashMap<String, u64>,
    handoff_tx: Sender<(String, VisitorMessagesResponse)>,
    handoff_rx: Receiver<(String, VisitorMessagesResponse)>,
    handoff_inflight: bool,
    next_handoff_poll: f64,
    /// 还能问几次（服务端只下发 `{remaining}`；界面只说次，不暴露内部计数）。
    quota: Option<sanguai_infrastructure::api_contract::VisitorQuotaView>,
    quota_tx: Sender<sanguai_infrastructure::api_contract::VisitorQuotaView>,
    quota_rx: Receiver<sanguai_infrastructure::api_contract::VisitorQuotaView>,
    next_quota_poll: f64,
    /// 上次看到的剩余额度：用尽那一刻只记一次 quota_exhausted。
    last_quota_remaining: Option<u64>,
}

/// 上下文自动收起的时限（秒）：规则与纯函数都在 [`sanguai_visitor::idle`] 里，
/// 单独成 lib 是为了让 CI 能单测（bin 在 Windows 上是 GUI 子系统，测试输出不可靠）。
/// 这里留一个短别名，界面代码读起来短一点。
pub use sanguai_visitor::idle::{idle_limit_secs as context_idle_reset_secs, RESET_SECS as CONTEXT_IDLE_RESET_SECS};

use sanguai_visitor::idle::should_archive as context_should_archive;
use sanguai_visitor::kiosk::{self, Gate, Key as VKey};
use sanguai_visitor::cn_input::{self, Phase as CnPhase};
// 候选条统一走 `CnBackend`。B 版（`--no-default-features`）里 `rime` 模块
// 换成一组空实现（见 `rime/mod.rs`），界面这边一行不用改。
use sanguai_visitor::rime::{Candidate as ImeCandidate, CnBackend};
use sanguai_visitor::kiosk_input::{self, AskKey, Layer as AskLayer};
use sanguai_visitor::ime_guard;
use sanguai_visitor::exit_guard;

/// 启动时判断走哪条输入路：**有系统输入法用系统，没有才用内置键盘**。
///
/// 判定规则与全部兜底分支都在 `sanguai_ui::input_mode::decide`（纯逻辑、CI 单测），
/// 这里只负责把真实环境喂进去：
///
/// * 平台：`imode::current_platform()`（编译期）；
/// * 后台开关：环境变量 `SANXIAOYAO_INPUT_MODE`（`auto` 默认 / `system` / `builtin`），
///   写错按 `auto` —— 管理员手滑也不会让游客打不了字；
/// * 系统软键盘：Windows 上按**文件是否存在**探测
///   `%SystemRoot%\System32\osk.exe` → `%CommonProgramFiles%\microsoft shared\ink\TabTip.exe`。
///
/// 探测失败（环境变量缺失 / IO 报错）一律按「没有」处理 → 内置键盘。
/// 所以两条路里总有一条能用，不存在「两边都没有」的死角。
fn resolve_input_decision() -> (InputMode, imode::Decision) {
    let mode = InputMode::from_env();
    let platform = imode::current_platform();
    let probe = if platform == imode::Platform::Windows {
        imode::probe_osk(
            std::env::var_os("SystemRoot").as_deref(),
            std::env::var_os("CommonProgramFiles").as_deref(),
            |p| p.is_file(),
        )
    } else {
        imode::Probe::Unsupported
    };
    (mode, imode::decide(platform, mode, &probe))
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// UTC 毫秒（漏斗事件的 props.ts，与服务端补记的时间同一基准）。
fn now_ms() -> i64 {
    sanguai_domain::now_ms()
}

impl VisitorApp {
    fn new(ctx: &egui::Context) -> Self {
        let store = LocalStore::open("sanguai_visitor_db");
        applog::info("配置", "本地存储已打开：sanguai_visitor_db");
        // 设置项走独立的本地配置文件（用户配置目录，不写在 exe 旁边）。
        let (pf, pf_path) = prefs::load("visitor");
        let fresh_install = !pf_path.is_file();
        applog::info(
            "配置",
            format!(
                "设置文件：{}（{}）小妖={} 音量={:.2} 动画={} 引导完成={}",
                pf_path.display(),
                if fresh_install { "首次运行，使用默认值" } else { "已载入" },
                pf.monster,
                pf.volume,
                pf.anim,
                pf.guide_done
            ),
        );
        // 输入法策略：启动算一次并落日志 —— 现场排障先看这一行。
        let (input_mode, input_decision) = resolve_input_decision();
        applog::info(
            "输入法",
            format!(
                "策略={}；{}；软键盘={}",
                input_mode.label(),
                input_decision.describe(),
                input_decision
                    .osk
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "无".into())
            ),
        );
        let conn: ConnConfig = store.get("conn").unwrap_or_default();
        applog::info(
            "配置",
            format!(
                "连接配置：后台 {}，token {}",
                conn.base_url,
                applog::mask(&conn.token)
            ),
        );
        let seed = load_seed();

        // 旧版按小妖存了一份聊天（chat:visitor:<monster>），首次升级时导入成会话。
        let mut history: Vec<SessionMeta> = store
            .get::<Vec<(String, String)>>("history")
            .unwrap_or_default()
            .into_iter()
            .map(|(id, monster)| SessionMeta { id, monster })
            .collect();
        // 盘上是否有过任何会话：没有=可以走首次引导。
        let nodata = history.is_empty();
        let mut chats: HashMap<String, kit::ChatState> = HashMap::new();
        let mut legacy_msgs: Option<Vec<ChatMessage>> = None;
        if history.is_empty() {
            for m in monsters() {
                let key = format!("chat:visitor:{}", m.id);
                let msgs: Vec<ChatMessage> = store.get(&key).unwrap_or_default();
                if !msgs.is_empty() && m.id == "dujiao" {
                    legacy_msgs = Some(msgs);
                }
            }
        }
        // 既没有配置也没有历史 = 真·首次打开：先让用户选一只小妖（只出现一次）。
        let first_run = nodata && !pf_path.is_file();
        // 设置文件里的「当前小妖」优先：重启后仍停在上次那只。
        let cur_monster = if monsters().iter().any(|m| m.id == pf.monster) {
            pf.monster.clone()
        } else {
            prefs::DEFAULT_MONSTER.to_string()
        };
        let cur_sess = if let Some(first) = history.first() {
            first.id.clone()
        } else {
            let id = format!("sess-{}", now_secs() as i64);
            history.push(SessionMeta { id: id.clone(), monster: cur_monster.clone() });
            id
        };
        // 载入所有会话的消息（含旧版导入）。
        for meta in &history {
            let key = format!("chat:visitor:{}", meta.id);
            let mut msgs: Vec<ChatMessage> = store.get(&key).unwrap_or_default();
            if msgs.is_empty() {
                if let Some(lm) = legacy_msgs.take() {
                    msgs = lm;
                } else {
                    msgs.push(ChatMessage {
                        role: Role::Bot,
                        text: PersonaService::greeting(meta.monster.as_str(), None),
                        tag: None,
                    });
                }
            }
            chats.insert(meta.id.clone(), kit::ChatState { msgs, ..Default::default() });
        }
        let cur = if first_run {
            // 还没选过就先用默认小妖垫着，引导层会立刻盖上来。
            cur_monster.clone()
        } else {
            history
                .iter()
                .find(|m| m.id == cur_sess)
                .map(|m| m.monster.clone())
                .unwrap_or(cur_monster.clone())
        };

        // 设备标识：首次运行生成，之后一直复用（清库才会变）。
        let device_id: String = match store.get::<String>("device_id") {
            Some(id) if !id.trim().is_empty() => id,
            _ => {
                let id = new_id("dev");
                store.put("device_id", &id);
                id
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let (ping_tx, ping_rx) = std::sync::mpsc::channel::<bool>();
        let (handoff_tx, handoff_rx) = std::sync::mpsc::channel();
        let (quota_tx, quota_rx) = std::sync::mpsc::channel();
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        applog::info(
            "引导",
            if first_run {
                "首次打开（无配置、无历史），先进入选小妖引导".to_string()
            } else {
                format!("非首次打开：历史 {} 条，引导已完成={}", history.len(), pf.guide_done)
            },
        );
        let app = Self {
            assets: kit::Assets::load(ctx),
            store,
            device_id,
            services: offline_services(),
            seed_visitor: seed.visitor,
            cur,
            switch_t: -1.0,
            history,
            cur_sess,
            chats,
            story_idx: HashMap::new(),
            thinking: false,
            offline_now: false,
            drawer_open: false,
            drawer_anim: 0.0,
            drawer_focus_cycle: None,
            drawer_stops: Vec::new(),
            drawer_prev_focus: None,
            anim_on: pf.anim,
            volume: pf.volume,
            // 默认就是全屏打开（见 main() 的 `with_fullscreen(true)`）。
            fullscreen: std::env::var("SANXIAOYAO_UI_WINDOWED").as_deref() != Ok("1"),
            exit_open: false,
            exit_pwd: String::new(),
            exit_cursor: 0,
            exit_te_id: None,
            exit_msg: String::new(),
            exit_busy: false,
            exit_gate: Gate::new(),
            vk_shift: false,
            vk_sym: false,
            ask_text: String::new(),
            kbd_open: false,
            kbd_anim: 0.0,
            kbd_layer: AskLayer::Alpha,
            compose_rect: None,
            kbd_rect: None,
            ask_shift: false,
            ask_cursor: 0,
            ime_frame: ime_guard::ImeFrame::default(),
            ime_block_submit: false,
            ask_te_id: None,
            cn_phase: CnPhase::En,
            cn: CnBackend::open(),
            cn_candidates: Vec::new(),
            cn_has_prev: false,
            cn_has_next: false,
            cn_composing: false,
            input_path: input_decision.path,
            osk_path: input_decision.osk,
            exit_tx,
            exit_rx,
            last_font: pf.font_body,
            ctx_answered_at: None,
            ctx_archived: 0,
            demo: kit::DemoPlan::from_env(),
            demo_sent: false,
            demo_switched: false,
            demo_busy_until: 0.0,
            tx,
            rx,
            base_url: conn.base_url,
            last_anim_on: pf.anim,
            last_volume: pf.volume,
            last_telemetry: pf.telemetry_enabled,
            prefs: pf,
            prefs_path: pf_path,
            guide_open: first_run,
            online: false,
            ping_tx,
            ping_rx,
            ping_inflight: false,
            // 启动后 0.4 秒做第一次探活
            next_ping: now_secs() + 0.4,
            handoff_sent: std::collections::HashSet::new(),
            handoff_after: HashMap::new(),
            handoff_tx,
            handoff_rx,
            handoff_inflight: false,
            next_handoff_poll: 0.0,
            quota: None,
            quota_tx,
            quota_rx,
            next_quota_poll: 0.0,
            last_quota_remaining: None,
        };
        app.persist_history();
        app
    }

    /// 把内存里的设置项写回本地配置文件（临时文件 + rename 的原子写法在 prefs 里）。
    fn save_prefs(&mut self) {
        self.prefs.monster = self.cur.clone();
        self.prefs.volume = self.volume;
        self.prefs.anim = self.anim_on;
        let p = self.prefs.clone();
        match prefs::save("visitor", &p) {
            Ok(path) => applog::info(
                "配置",
                format!(
                    "设置已保存 {}：小妖={} 音量={:.2} 动画={} 引导完成={} 埋点上报={}",
                    path.display(),
                    p.monster,
                    p.volume,
                    p.anim,
                    p.guide_done,
                    p.telemetry_enabled
                ),
            ),
            Err(e) => applog::warn("配置", format!("设置保存失败：{e}")),
        }
        // 开关一变就同步到埋点门面（关闭时立即不再发网络请求）。
        let conn = self.conn();
        if let Some(t) = telemetry::global() {
            t.set_upload(self.prefs.telemetry_enabled, &conn.base_url, &conn.token);
        }
        self.last_anim_on = self.anim_on;
        self.last_volume = self.volume;
        self.last_telemetry = self.prefs.telemetry_enabled;
    }

    fn conn(&self) -> ConnConfig {
        self.store.get("conn").unwrap_or_default()
    }

    fn persist_history(&self) {
        let v: Vec<(String, String)> = self
            .history
            .iter()
            .map(|m| (m.id.clone(), m.monster.clone()))
            .collect();
        self.store.put("history", &v);
    }

    fn save_chat(&self, sess: &str) {
        if let Some(st) = self.chats.get(sess) {
            self.store.put(&format!("chat:visitor:{sess}"), &st.msgs);
        }
    }

    fn push_bot(&mut self, sess: &str, text: String, tag: Option<String>) {
        if let Some(st) = self.chats.get_mut(sess) {
            st.msgs.push(ChatMessage {
                role: Role::Bot,
                text,
                tag,
            });
        }
        self.save_chat(sess);
    }

    fn new_session(&mut self, monster: String) {
        let id = format!("sess-{}", now_secs() as i64);
        // 同一秒内连续新建时加序号，保证 id 唯一
        let mut id = id;
        let mut n = 1;
        while self.history.iter().any(|m| m.id == id) {
            id = format!("sess-{}-{n}", now_secs() as i64);
            n += 1;
        }
        self.history.insert(0, SessionMeta { id: id.clone(), monster: monster.clone() });
        self.chats.insert(
            id.clone(),
            kit::ChatState {
                msgs: vec![ChatMessage {
                    role: Role::Bot,
                    text: PersonaService::greeting(monster.as_str(), None),
                    tag: None,
                }],
                ..Default::default()
            },
        );
        self.cur_sess = id.clone();
        let previous = std::mem::replace(&mut self.cur, monster.clone());
        self.switch_t = now_secs();
        self.thinking = false;
        self.save_chat(&id);
        self.persist_history();
        self.track_role(&monster, &previous);
    }

    /// 演示 / 截图用：造 4 条历史会话。标题刻意长短不一，用来核对列表行只占
    /// 一行、超宽截断加省略号，而不是换行把行撑高。
    fn seed_demo_history(&mut self) {
        let now = now_secs() as i64;
        let demos = [
            (now - 300, "dujiao", "衢州三怪是哪三小妖？各自管什么"),
            (now - 1800, "baibu", "白布小妖是什么来头，为什么会出现在孔庙附近的老街"),
            (now - 7200, "yaya", "夜里十一点从水亭门走到北门街安不安全"),
            (now - 90000, "dujiao", "住民宿要注意什么"),
        ];
        for (t, mon, first) in demos {
            let id = format!("sess-{t}");
            if self.history.iter().any(|m| m.id == id) {
                continue;
            }
            self.history.push(SessionMeta { id: id.clone(), monster: mon.to_string() });
            let mut st = kit::ChatState::default();
            st.msgs = vec![
                ChatMessage {
                    role: Role::Bot,
                    text: PersonaService::greeting(mon, None),
                    tag: None,
                },
                ChatMessage { role: Role::User, text: first.to_string(), tag: None },
                ChatMessage {
                    role: Role::Bot,
                    text: "这是演示用的历史记录，只为截图核对列表截断效果。".to_string(),
                    tag: None,
                },
            ];
            self.chats.insert(id, st);
        }
        // id 是 sess-<秒>，越大越新：新的排在上面，和「新对话在上」一致
        self.history.sort_by(|a, b| b.id.cmp(&a.id));
    }

    /// 切换小妖：优先回到这只小妖最近的会话，没有就新建一个。
    fn select_monster(&mut self, monster: String) {
        if monster == self.cur {
            return;
        }
        self.track_session_end("role_switch", &self.cur_sess);
        if let Some(meta) = self.history.iter().find(|m| m.monster == monster).cloned() {
            self.cur_sess = meta.id;
            let previous = std::mem::replace(&mut self.cur, monster.clone());
            self.switch_t = now_secs();
            self.thinking = false;
            self.track_role(&monster, &previous);
        } else {
            self.new_session(monster);
        }
        // 当前选中的小妖是设置项：切换当场落盘，重启后仍是这只。
        self.save_prefs();
    }

    /// 埋点：换小妖时记一条 role_select（同一只不重复记）。
    fn track_role(&self, role: &str, previous: &str) {
        if role == previous {
            return;
        }
        telemetry::track(EventProps::RoleSelect(RoleSelectProps {
            role: role.to_string(),
            previous: previous.to_string(),
        }));
    }

    /// 埋点：一段对话结束（清空 / 换小妖 / 删会话 / 退出窗口）。
    /// `sess` 是结束的那段客户端会话：顶层 session_id 用它，漏斗才能串到转人工。
    fn track_session_end(&self, reason: &str, sess: &str) {
        let (rounds, duration_ms) = telemetry::global()
            .map(|t| (t.rounds(), t.uptime_ms()))
            .unwrap_or((0, 0));
        telemetry::track_in_session(
            EventProps::SessionEnd(SessionEndProps {
                reason: reason.to_string(),
                rounds,
                duration_ms,
                session_id: sess.to_string(),
            }),
            sess,
            now_ms(),
        );
    }

    // 待接线：GUI 上目前没有「清空」入口（archive_context 走空档归档），
    // 这两个方法保留了埋点语义，等界面加按钮后接上；先别当死代码删。
    #[allow(dead_code)]
    fn clear_current(&mut self) {
        let sess = self.cur_sess.clone();
        let monster = self.cur.clone();
        self.track_session_end("user_clear", &sess);
        if let Some(st) = self.chats.get_mut(&sess) {
            st.msgs = vec![ChatMessage {
                role: Role::Bot,
                text: PersonaService::greeting(monster.as_str(), None),
                tag: None,
            }];
            st.suggestions.clear();
            st.last_meta = None;
            st.input.clear();
        }
        self.save_chat(&sess);
        self.thinking = false;
    }

    #[allow(dead_code)]
    fn clear_all(&mut self) {
        let sess = self.cur_sess.clone();
        self.track_session_end("user_clear", &sess);
        for meta in &self.history {
            self.store.put(&format!("chat:visitor:{}", meta.id), &Vec::<ChatMessage>::new());
        }
        self.history.clear();
        self.chats.clear();
        let m = self.cur.clone();
        self.new_session(m);
    }

    /// 上滑虚拟键盘：自绘按键铺满键盘面板（不用系统输入法）。
    ///
    /// 布局全部来自 [`kiosk_input`]（字母/符号/常用词三层 + 功能行），
    /// 这里只负责画和收点击，返回被按下的键。`kbd_h` 是**动画中的**面板高度：
    /// 按键按目标高度排版、整块从面板底部推上来，所以滑出的过程是连续的。
    fn draw_ask_keyboard(&mut self, ui: &mut egui::Ui) -> Option<AskKey> {
        let screen_h = ui.ctx().screen_rect().height();
        let extra = self.ask_extra_h();
        let target_h = kiosk_input::panel_height_with(screen_h, self.kbd_layer, extra);
        let mut pressed = None;
        // 内置中文模式：先把光标前的拼音同步给引擎，再取当前页候选。
        // 同步是整段重放（见 `rime::engine::RimeEngine::set_input`），
        // 退格 / 清空 / 光标移到句子中间都不会让引擎状态和文本对不上。
        if self.cn_zh_builtin() {
            let typed = self.cn_typed();
            self.cn.sync(&typed);
            let snap = self.cn.snapshot();
            self.cn_composing = !snap.candidates.is_empty();
            self.cn_candidates = snap.candidates;
            self.cn_has_prev = snap.has_prev;
            self.cn_has_next = snap.has_next;
        } else {
            self.cn_composing = false;
            self.cn_candidates.clear();
            self.cn_has_prev = false;
            self.cn_has_next = false;
        }
        let mut cand_click = None;
        // 面板高度是动画中的 kbd_h，内容却按完整的 target_h 排版、贴面板底往上长：
        // 面板还矮的时候上半截被裁掉，看上去就是从底边连续推上来的。
        let panel = ui.max_rect();
        let content = egui::Rect::from_min_max(
            egui::pos2(panel.left(), panel.bottom() - target_h),
            panel.right_bottom(),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(content)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(panel);
        let ui = &mut child;
        // 键盘专用方键：比密码键盘矮一点的高亮区块，行高固定，横向铺满。
        // `h` 就是视觉键高：egui 按钮的最终高度 = max(min_size.y, 文字高 + 2×padding)，
        // 所以把行高交给 `min_size` 当**下限**，排出来就是 `kiosk_input` 算的那一行。
        let key = |ui: &mut egui::Ui, label: &str, disabled: bool, w: f32, h: f32| {
            ui.add_enabled(
                !disabled,
                egui::Button::new(RichText::new(label).size(kit::T_BODY).color(kit::C_INK))
                    .wrap_mode(egui::TextWrapMode::Extend)
                    .min_size(egui::vec2(w.max(24.0), h))
                    .fill(kit::C_BG)
                    .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                    .rounding(egui::Rounding::same(kit::R_XS)),
            )
            .clicked()
        };
        egui::Frame::none()
            .fill(kit::C_CARD)
            .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
            .inner_margin(egui::Margin::symmetric(kiosk_input::PAD_X, kiosk_input::PAD))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let layer = self.kbd_layer;
                // 纵向间距统一成 egui 的真实 `item_spacing.y`（`V_GAP` = SP2 = 8）：
                // 每放完一行，egui 会**自动**再走这么一段，所以这里不再用
                // `add_space(GAP)` 额外补空（旧代码那样会变成 8+6=14 px，把总高撑大、
                // 把最底的功能行挤出面板——就是 v0.5.8 矮屏上「发送只露一半」的根因）。
                ui.spacing_mut().item_spacing.y = kiosk_input::V_GAP;
                // egui 的 child ui 一出生就占着整块可用高度（`min_rect` 初值是 max_rect），
                // 内容比它矮时 Frame 的底边就停在可用区底沿、不会贴着最后一行的底。
                // 收窄成「内容真实高度」后，底板和功能行一起贴底，既不裁也不露空。
                let content_h = kiosk_input::content_height_with(screen_h, layer, extra);
                ui.set_max_height(content_h.min(ui.available_height()));
                // 行宽必须在进 horizontal 之前取：横向布局里的 available_width
                // 是「加完当前控件后的剩余」，拿它算每个键的宽度会越算越窄。
                let row_w = ui.available_width();
                // 行高按当前屏幕能给的键盘高度算：矮屏（被 45% 上限压下来）时
                // 字符行会矮一点，但「发送 / 收起」等功能键永远完整可点。
                let key_h = kiosk_input::key_row_height_with(screen_h, layer, extra);
                // 自绘键盘只在「内置路径」出现；系统路径下这个函数根本不会被调用，
                // 这里的 `cn` 只是再一次按输入路判定（与 `builtin_input` 同一结论）。
                let cn = self.builtin_input();
                // 内置路径中文：候选条放在字符键上面（键盘最上一行）。
                // 候选条这一行后面由 egui 自动补一个 `item_spacing.y`，不再手动 add_space。
                if cn && self.cn_zh_builtin() {
                    if let Some(i) = self.draw_cn_candidates(ui, row_w) {
                        cand_click = Some(i);
                    }
                }
                for row in kiosk_input::rows_for(layer) {
                    // 横向间距也必须和算键宽时一致：以前公式按 3 算、实际间距是 8，
                    // 10 个键的行比可用宽度多出 45 px，最右一列被挤出面板点不到。
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = kiosk_input::H_GAP;
                        let w = kiosk_input::key_width(row_w, row.len());
                        match layer {
                            AskLayer::Word => {
                                for k in row {
                                    if let AskKey::Phrase(i) = k {
                                        let label = kiosk_input::WORDS.get(i).copied().unwrap_or("");
                                        if key(ui, label, false, w, key_h) {
                                            pressed = Some(k);
                                        }
                                    }
                                }
                            }
                            _ => {
                                for k in row {
                                    if let AskKey::Char(c) = k {
                                        // 符号层不受「大写」影响。
                                        let shown = if layer == AskLayer::Alpha && self.ask_shift {
                                            c.to_ascii_uppercase()
                                        } else {
                                            c
                                        };
                                        if key(ui, &shown.to_string(), false, w, key_h) {
                                            pressed = Some(k);
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
                // ── 功能行：层切换 / 大写 / 空格 / 退格 / 清空 / 收起 / 发送 ──
                // 内置路径再多一个「中/英」键，功能行切成 9 个键位。
                let can_send = !self.thinking && !self.input_offline()
                    && !self.ask_text.trim().is_empty();
                let n_func = if cn { 9.0 } else { 8.0 };
                let w = kiosk_input::key_width(row_w, n_func as usize);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = kiosk_input::H_GAP;
                    let fh = kiosk_input::FUNC_H;
                    let alpha_label = if self.kbd_layer == AskLayer::Symbol { "字母" } else { "符号" };
                    if key(ui, alpha_label, false, w, fh) {
                        pressed = Some(AskKey::Sym);
                    }
                    if key(ui, "常用词", self.kbd_layer == AskLayer::Word, w, fh) {
                        pressed = Some(AskKey::Word);
                    }
                    if cn && key(ui, self.cn_phase.label(), false, w, fh) {
                        pressed = Some(AskKey::Lang);
                    }
                    if key(ui, if self.ask_shift { "小写" } else { "大写" }, false, w, fh) {
                        pressed = Some(AskKey::Shift);
                    }
                    if key(ui, "空格", false, w, fh) {
                        pressed = Some(AskKey::Space);
                    }
                    if key(ui, "退格", false, w, fh) {
                        pressed = Some(AskKey::Back);
                    }
                    if key(ui, "清空", false, w, fh) {
                        pressed = Some(AskKey::Clear);
                    }
                    if key(ui, "收起", false, w, fh) {
                        pressed = Some(AskKey::Hide);
                    }
                    if key(ui, "发送", !can_send, w, fh) {
                        pressed = Some(AskKey::Send);
                    }
                });
            });
        // 候选条被点中时，在这里直接上屏（要改输入框文本和光标，键盘绘制函数只认得键）。
        if let Some(pos) = cand_click {
            let ctx = ui.ctx().clone();
            self.commit_cn_candidate(&ctx, pos);
        }
        pressed
    }

    /// 自绘键盘收到一个「不改内容」以外的键：统一在光标处改文本，再把光标写回输入框。
    ///
    /// 键盘 / 候选和 `TextEdit` 抢同一份 `ask_text` 时，光标必须同步：
    /// 这里改完文本立刻把 `ask_cursor` 写进 `TextEdit` 的 state，
    /// 下一帧 `TextEdit` 画出来的光标就在词后面，不会跳回末尾。
    fn apply_ask_key(&mut self, ctx: &egui::Context, key: AskKey) {
        // 内置中文、拼音正在组字时，空格和数字键是「选字」而不是「打字符」：
        // 这和所有输入法的习惯一致，也避免空格把拼音硬拼进句子里。
        if self.cn_zh_builtin() && self.cn_composing {
            match key {
                AskKey::Space => {
                    self.commit_cn_candidate(ctx, 0);
                    return;
                }
                AskKey::Char(c) if c.is_ascii_digit() => {
                    let n = c.to_digit(10).unwrap_or(0) as usize;
                    if (1..=self.cn_candidates.len()).contains(&n) {
                        self.commit_cn_candidate(ctx, n - 1);
                    }
                    return;
                }
                _ => {}
            }
        }
        if kiosk_input::apply_at(&mut self.ask_text, &mut self.ask_cursor, key, &mut self.ask_shift) {
            self.ask_cursor = self.ask_cursor.min(self.ask_text.chars().count());
            self.store_ask_cursor(ctx);
        }
    }

    /// 退出密码框的光标写回 `TextEdit` 的 state（自绘键盘改过 `exit_pwd` 后必须调）。
    ///
    /// 和 [`Self::store_ask_cursor`] 同一套做法：键盘只改字符串，
    /// 光标位置由这里落进 `TextEditState`，下一帧光标才不会跑回开头。
    fn store_exit_cursor(&self, ctx: &egui::Context) {
        let Some(id) = self.exit_te_id else { return };
        let mut st =
            egui::widgets::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        st.cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(self.exit_cursor),
            )));
        st.store(ctx, id);
    }

    /// 光标位置写回 `TextEdit` 的 state（键盘改过文本后必须调）。
    fn store_ask_cursor(&self, ctx: &egui::Context) {
        let Some(id) = self.ask_te_id else { return };
        let mut st =
            egui::widgets::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        st.cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(self.ask_cursor),
            )));
        st.store(ctx, id);
    }

    /// 光标前是不是还挂着一小段没上屏的拼音。
    ///
    /// * Windows：系统输入法组字时 egui 会发 `ImeEvent::Preedit` / `Commit`，
    ///   状态机 `ime_guard` 在 `update` 里逐帧算出 [`Self::ime_frame`]；
    /// * Linux：自绘输入没有 preedit，判断按「光标前连着的字母串能在词库里查到候选」。
    ///
    /// 两种情况下回车/发送都不该把半截拼音当成问题发出去。
    fn ask_pending_pinyin(&self) -> bool {
        if self.ime_block_submit {
            return true;
        }
        if self.cn_zh_builtin() {
            // 光标前有字母、且引擎/词库给出了候选，就当「还在组字」：
            // 这时回车 / 发送是选字，不是发问题。没有候选的字母串（比如在
            // 中文模式下敲英文缩写）不拦，游客照样能发。
            let typed = self.cn_typed();
            let has_letters = typed.chars().any(|c| c.is_ascii_alphabetic());
            // 键盘收起时候选不刷新，`cn_composing` 可能停在上一帧；
            // 这时退回「这段字母在自带词库里查得到词」的老判断，宁可拦一下，
            // 也不把 `nihao` 这样的半截拼音当问题发出去。
            return has_letters && (self.cn_composing || cn_input::first(&typed).is_some());
        }
        false
    }

    /// 自绘键盘 / 自绘拼音是否在这一轮生效（内置路径）。
    ///
    /// 系统路径下自绘键盘一律不画，「中/英」键也不出现 —— 中文交给系统输入法。
    fn builtin_input(&self) -> bool {
        self.input_path == InputPath::Builtin
    }

    /// 「自绘键盘 + 中文拼音候选」这一档是否生效。
    ///
    /// B 版是编译期的空实现，候选永远为空，所以再点「中」也只会让键盘打出
    /// 英文字母 —— 与其画一个永远没候选的条，不如直接不给这一档。
    fn cn_zh_builtin(&self) -> bool {
        cfg!(feature = "embedded-ime")
            && self.builtin_input()
            && self.cn_phase == CnPhase::Zh
    }

    /// 系统路径：点输入框时拉起系统软键盘（Windows：`osk.exe` 或触控键盘 `TabTip.exe`）。
    ///
    /// 拉起失败（程序不见了 / `CreateProcess` 报错）就**当场回落内置键盘** ——
    /// 这是「判定失败兜底必须是内置键盘」的最后一道闸：哪怕启动时的探测错了，
    /// 游客点输入框也一定能打字，不会出现「两边都没有」的死角。
    fn ensure_system_keyboard(&mut self, ctx: &egui::Context) {
        if self.input_path == InputPath::Builtin {
            self.kbd_open = true;
            return;
        }
        let Some(path) = self.osk_path.clone() else {
            self.fallback_to_builtin("系统软键盘路径为空");
            return;
        };
        match std::process::Command::new(&path).spawn() {
            Ok(_) => {
                applog::info("输入法", format!("已拉起系统软键盘：{}", path.display()));
                // 拉起是别的进程，界面这边只需要把输入条抬上去。
                ctx.request_repaint();
            }
            Err(e) => self.fallback_to_builtin(&format!("拉起 {} 失败：{e}", path.display())),
        }
    }

    /// 系统路径不可用时切回内置键盘（同时把状态清干净，避免两路并存）。
    fn fallback_to_builtin(&mut self, why: &str) {
        applog::warn("输入法", format!("{why}；回落内置键盘"));
        self.input_path = InputPath::Builtin;
        self.osk_path = None;
        self.kbd_open = true;
    }

    /// 把光标前的拼音换成候选词 / 句子（内置中文路径的上屏动作）。
    ///
    /// `index` 是**当前页内**的下标：引擎和自带词库都按页给候选，
    /// 上屏文本由 `CnBackend` 决定（引擎走 `select_candidate_on_current_page`
    /// + `get_commit`，自带词库按页号换算词条）。
    fn commit_cn_candidate(&mut self, ctx: &egui::Context, index: usize) {
        let typed = self.cn_typed();
        let Some(word) = self.cn.commit(index) else {
            return;
        };
        // 拼音段里可能夹着分隔符（`'` / 空格），删的时候按**实际字符数**删，
        // 不能按规范化后的字母数删（否则会少删掉分隔符）。
        let typed_len = typed.chars().count();
        self.ask_cursor = cn_input::commit_at(
            &mut self.ask_text,
            self.ask_cursor,
            typed_len,
            &word,
            kiosk_input::MAX_ASK_LEN,
        );
        self.store_ask_cursor(ctx);
        // 上屏后引擎的 composition 没了，这一帧的候选要跟着清掉，
        // 否则按上一帧的下标再点一次会重复上屏。
        self.cn_candidates.clear();
        self.cn_has_prev = false;
        self.cn_has_next = false;
    }

    /// 内置键盘最上面那行候选条：拼音回显 + 候选 + 翻页 + 当前词库标签。
    ///
    /// 返回被点中的候选下标（在 [`Self::cn_candidates`] 里的位置）。
    /// 翻页按钮只改引擎页号，候选由下一次绘制重新取（`sync` 输入没变，不会重放）。
    fn draw_cn_candidates(&mut self, ui: &mut egui::Ui, row_w: f32) -> Option<usize> {
        let typed = self.cn_typed();
        let mut clicked = None;
        let mut retry_engine = false;
        let h = kiosk_input::CAND_H;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = kiosk_input::H_GAP;
            // 左边固定放「拼音回显」，让游客看得见自己打的是哪几个音。
            let echo = if typed.is_empty() { "中".to_string() } else { typed.clone() };
            let mut tag = egui::RichText::new(echo).size(kit::T_AUX);
            tag = if typed.is_empty() { tag.color(kit::C_GREY) } else { tag.color(kit::C_TEAL) };
            let echo_w = (row_w * 0.15).clamp(48.0, 200.0);
            ui.add_sized([echo_w, h], egui::Label::new(tag).truncate());
            // 词库来源（引擎 / 自带）——现场排查时一眼看出走的是哪一档。
            // 引擎没起来时它是可点的「重试」：现场把库装上（或换机器）后，
            // 游客/管理员不用重启整个程序，点一下就能重新部署。
            let mode_label = self.cn.mode().label();
            let mode_btn = if self.cn.failure.is_some() {
                egui::Button::new(
                    egui::RichText::new(format!("{mode_label}·重试"))
                        .size(kit::T_AUX)
                        .color(kit::C_TEAL),
                )
                .fill(egui::Color32::TRANSPARENT)
                .stroke(egui::Stroke::new(1.0_f32, kit::C_TEAL))
                .rounding(egui::Rounding::same(kit::R_XS))
            } else {
                egui::Button::new(
                    egui::RichText::new(mode_label)
                        .size(kit::T_AUX)
                        .color(kit::C_GREY),
                )
                .fill(egui::Color32::TRANSPARENT)
                .stroke(egui::Stroke::NONE)
            };
            let hint = self
                .cn
                .failure
                .as_deref()
                .map(sanguai_visitor::rime::startup_hint)
                .unwrap_or_else(|| "当前用 librime 拼音引擎".to_string());
            if ui.add(mode_btn).on_hover_text(hint).clicked() && self.cn.failure.is_some() {
                retry_engine = true;
            }
            if typed.is_empty() {
                ui.label(
                    egui::RichText::new("点字母打拼音，右边选字；常用词在「常用词」层")
                        .size(kit::T_AUX)
                        .color(kit::C_GREY),
                );
                return;
            }
            if self.cn_candidates.is_empty() {
                ui.label(
                    egui::RichText::new("没这个词：换几个音，或切「英」打英文")
                        .size(kit::T_AUX)
                        .color(kit::C_GREY),
                );
                return;
            }
            // 翻页：只有真有上一页/下一页才占位置，第一页不白占宽度。
            let nav_w = 40.0;
            if self.cn_has_prev {
                if ui
                    .add_sized(
                        [nav_w, h],
                        egui::Button::new(egui::RichText::new("‹").size(kit::T_BODY))
                            .fill(kit::C_CARD)
                            .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                            .rounding(egui::Rounding::same(kit::R_XS)),
                    )
                    .clicked()
                {
                    self.cn.page(-1);
                    // 翻页只改引擎页号，候选要下一帧重画才更新；显式要一帧，
                    // 点完马上看到新候选，不用等下一次输入。
                    ui.ctx().request_repaint();
                }
            }
            let n = self.cn_candidates.len() as f32;
            let nav_total = if self.cn_has_prev { 1.0 } else { 0.0 }
                + if self.cn_has_next { 1.0 } else { 0.0 };
            let rest = (ui.available_width()
                - nav_w * if self.cn_has_next { 1.0 } else { 0.0 }
                - kiosk_input::H_GAP * (n + nav_total - 1.0))
                .max(24.0);
            let w = (rest / n).max(24.0);
            for (i, e) in self.cn_candidates.iter().enumerate() {
                // 候选前带数字，和实体键盘 1–5 的习惯一致，也让游客知道点哪儿。
                let label = format!("{} {}", i + 1, e.text);
                if ui
                    .add_sized(
                        [w, h],
                        egui::Button::new(
                            egui::RichText::new(label).size(kit::T_BODY).color(kit::C_INK),
                        )
                        .fill(kit::C_BG)
                        .stroke(egui::Stroke::new(1.0_f32, kit::C_TEAL))
                        .rounding(egui::Rounding::same(kit::R_XS)),
                    )
                    .clicked()
                {
                    clicked = Some(i);
                }
            }
            if self.cn_has_next {
                if ui
                    .add_sized(
                        [nav_w, h],
                        egui::Button::new(egui::RichText::new("›").size(kit::T_BODY))
                            .fill(kit::C_CARD)
                            .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                            .rounding(egui::Rounding::same(kit::R_XS)),
                    )
                    .clicked()
                {
                    self.cn.page(1);
                    ui.ctx().request_repaint();
                }
            }
        });
        if retry_engine {
            self.retry_cn_engine();
        }
        clicked
    }

    /// 现场恢复：重新加载 librime 并部署词库。
    ///
    /// 成功 → 候选条标签变回「引擎词库」，输入立刻走真引擎；
    /// 失败 → 仍然留在自带词库（能打字），并再写一条日志说明为什么还是不行。
    fn retry_cn_engine(&mut self) {
        match self.cn.reopen(None) {
            Ok(v) => {
                self.cn_composing = false;
                self.cn_candidates.clear();
                self.cn_has_prev = false;
                self.cn_has_next = false;
                applog::info("输入法", format!("按用户操作重试：librime {v} 已恢复"));
            }
            Err(e) => {
                applog::warn("输入法", format!("按用户操作重试仍失败：{e}"));
            }
        }
    }

    /// 键盘里除字符行以外的额外一行高度（候选条）。
    fn ask_extra_h(&self) -> f32 {
        if self.cn_zh_builtin() {
            kiosk_input::CAND_H
        } else {
            0.0
        }
    }

    /// 光标前正在组的拼音（已经进输入框的那段），候选条据此出词。
    fn cn_typed(&self) -> String {
        if self.cn_phase != CnPhase::Zh {
            return String::new();
        }
        cn_input::typed_before_cursor(&self.ask_text, self.ask_cursor)
    }

    fn do_send(&mut self, text: String) {
        let text = text.trim().to_string();
        // 空句 / 小妖正在回上一条 / 后台离线，三种情况都不发。
        // 界面上输入区此时是置灰的，这里再兜一层，保证任何调用路径都发不出去。
        if text.is_empty() || self.thinking || self.input_offline() {
            return;
        }
        let sess = self.cur_sess.clone();
        let mid = self.cur.clone();
        if let Some(st) = self.chats.get_mut(&sess) {
            st.msgs.push(ChatMessage {
                role: Role::User,
                text: text.clone(),
                tag: None,
            });
            st.input.clear();
            st.suggestions.clear();
        }
        self.save_chat(&sess);
        // 漏斗串联：chat_send / handoff_to_human_requested 都记在游客端当前会话上，
        // 顶层 session_id = self.cur_sess，这样同一段对话的顺序能还原。
        telemetry::track_in_session(
            EventProps::ChatSend(ChatSendProps {
                role: "visitor".to_string(),
                channel: "visitor".to_string(),
                length: text.chars().count() as u64,
                offline: false,
            }),
            &sess,
            now_ms(),
        );
        // 埋点旁路：访客话里明确要人工（含「人工/真人/找老板」），
        // 访客端不知道店铺 id，这里留空，服务端收到转人工请求时会带真实 shop_id。
        if text.contains("人工") || text.contains("真人") || text.contains("找老板") {
            let ts = now_ms();
            telemetry::track_in_session(
                EventProps::HandoffToHumanRequested(HandoffToHumanRequestedProps {
                    role: "visitor".to_string(),
                    shop_id: String::new(),
                    session_id: sess.clone(),
                    ts,
                }),
                &sess,
                ts,
            );
        }
        self.maybe_request_human(&sess, &text);
        self.thinking = true;
        // 又提了新问题：把这句旧回答的「空闲计时」清掉，不归档。
        self.ctx_answered_at = None;
        let conn = self.conn();
        let services = self.services.clone();
        let tx = self.tx.clone();
        // 设备标识 + 会话 id 随请求上报：后台据此复用同一段会话并累计轮数。
        let device_id = self.device_id.clone();
        let session_id: Option<String> = self.store.get(&format!("session:visitor:{sess}"));
        let tail: String = device_id
            .chars()
            .skip(device_id.chars().count().saturating_sub(4))
            .collect();
        let device_name = format!("游客设备 {tail}");
        std::thread::spawn(move || {
            let client = VisitorClient::new(&conn);
            let req = ChatRequest {
                context: "visitor".to_string(),
                shop_id: None,
                monster: mid.clone(),
                message: text.clone(),
                device_id: Some(device_id),
                device_name: Some(device_name),
                session_id,
            };
            applog::info(
                "对话",
                format!(
                    "发起提问 角色={} 字数={} 内容={}",
                    mid,
                    text.chars().count(),
                    text
                ),
            );
            let t0 = std::time::Instant::now();
            // 全链路追踪（旁路）：本地 id 随 X-Trace-Id 发给后台，后台原样回传，
            // 所以这里和服务端写的是同一个 trace_id。
            let trace = client_trace::start(
                "visitor",
                "visitor",
                req.shop_id.as_deref().unwrap_or(""),
                &mid,
                &text,
                req.session_id.as_deref().unwrap_or(""),
            );
            // 旁路：这个工作线程之后写的日志都挂到本次 trace_id 上（后台按 trace_id
            // 把「端发起 → 后台 → 模型 → 回答」串成一根线），不改界面逻辑。
            client_trace::bind_thread(&trace.trace_id);
            let pending = match client.chat_with_trace(&req, &trace.trace_id) {
                Ok(resp) => {
                    trace.ok(
                        &resp.answer,
                        &resp.source,
                        t0.elapsed().as_millis() as u64,
                    );
                    applog::info(
                        "对话",
                        format!(
                            "后台回答返回 字数={} 来源={} 用时={}ms",
                            resp.answer.chars().count(),
                            resp.source,
                            t0.elapsed().as_millis()
                        ),
                    );
                    Pending {
                        resp,
                        offline: false,
                        sess,
                        latency_ms: t0.elapsed().as_millis() as u64,
                        err: None,
                    }
                }
                Err(e) => {
                    // 失败也记一条（否则「点了但后台没收到」在后台完全看不到）。
                    trace.failed(&e, t0.elapsed().as_millis() as u64);
                    // 第 22 项：额度用尽（402 / 40201）不是「连不上后台」，
                    // 不能悄悄改用离线知识库绕过计费，只给一句可读提示。
                    let exhausted = e.contains("40201") || e.contains("额度已用尽");
                    let (resp, offline) = if exhausted {
                        applog::warn(
                            "对话",
                            format!("后台额度已用尽：{e}（{}ms）", t0.elapsed().as_millis()),
                        );
                        (
                            ChatResponse {
                                answer: "今天的免费次数用完了，明天再来吧。".to_string(),
                                source: "quota".to_string(),
                                suggestions: Vec::new(),
                                session_id: None,
                                topic: None,
                            },
                            false,
                        )
                    } else {
                        applog::warn(
                            "对话",
                            format!("后台请求失败：{e}（{}ms），改用离线知识库", t0.elapsed().as_millis()),
                        );
                        (services.ask_visitor(&mid, &text), true)
                    };
                    Pending {
                        resp,
                        offline,
                        sess,
                        latency_ms: t0.elapsed().as_millis() as u64,
                        err: Some(e),
                    }
                }
            };
            let _ = tx.send(pending);
        });
    }

    /// 人工客服回复：与 bot 气泡走同一套渲染，但 tag 标明「人工客服」，一眼可区分。
    fn push_human(&mut self, sess: &str, text: String) {
        if let Some(st) = self.chats.get_mut(sess) {
            st.msgs.push(ChatMessage {
                role: Role::Bot,
                text,
                tag: Some("人工客服".to_string()),
            });
        }
        self.save_chat(sess);
    }

    /// 转人工（18/19 项）：话里明确要人工时，真的走 HTTP 把会话推到
    /// `waiting_human` 队列，之后每 2 秒增量拉客服回复。同一会话只转一次，
    /// 失败了也不影响原对话（只是没有人工回复）。
    fn maybe_request_human(&mut self, sess: &str, text: &str) {
        let wants_human =
            text.contains("人工") || text.contains("真人") || text.contains("找老板");
        if !wants_human || self.handoff_sent.contains(sess) {
            return;
        }
        self.handoff_sent.insert(sess.to_string());
        let conn = self.conn();
        let key = sess.to_string();
        let pseudo = self.device_id.clone();
        let summary = text.to_string();
        let tx = self.handoff_tx.clone();
        std::thread::spawn(move || {
            let req = sanguai_infrastructure::api_contract::SupportHandoffRequest {
                session_key: key.clone(),
                shop_id: None,
                channel: Some("visitor".to_string()),
                visitor_pseudo: pseudo,
                message: summary,
                // 服务端补记 handoff_to_human_requested 时用这个时刻，
                // 保证漏斗时间线是游客真实发起的时间。
                client_ts: Some(now_ms()),
            };
            let client = VisitorClient::new(&conn);
            match client.support_request(&req) {
                Ok(v) => applog::info(
                    "转人工",
                    format!("已进入人工队列：{} 状态={}", v.session_id, v.state),
                ),
                Err(e) => applog::warn("转人工", format!("转人工失败：{e}")),
            }
            // 立刻拉一次：客服要是已经回了能马上看到。
            if let Ok(r) = client.visitor_messages(&key, 0) {
                let _ = tx.send((key, r));
            }
        });
    }

    /// 人工回复轮询：只轮询已转人工的会话，2 秒一轮，增量 `after` 不重复刷屏。
    fn poll_handoff(&mut self, ctx: &egui::Context) {
        while let Ok((sess, r)) = self.handoff_rx.try_recv() {
            self.handoff_inflight = false;
            let mut got = false;
            for m in &r.messages {
                self.push_human(&sess, m.text.clone());
                got = true;
            }
            self.handoff_after.insert(sess.clone(), r.next_after);
            if r.state == "closed" {
                if got {
                    self.push_human(&sess, "（人工客服已结束本次会话）".to_string());
                } else {
                    self.push_human(&sess, "（本次人工会话已结束，可以继续问小妖）".to_string());
                }
                // 结束就不再轮询这个会话；再次说「人工」会重新排队。
                self.handoff_sent.remove(&sess);
                self.handoff_after.remove(&sess);
            }
        }
        let now = now_secs();
        if self.online
            && !self.handoff_inflight
            && !self.handoff_sent.is_empty()
            && now >= self.next_handoff_poll
        {
            self.handoff_inflight = true;
            self.next_handoff_poll = now + 2.0;
            let conn = self.conn();
            let tx = self.handoff_tx.clone();
            let jobs: Vec<(String, u64)> = self
                .handoff_sent
                .iter()
                .map(|k| (k.clone(), self.handoff_after.get(k).copied().unwrap_or(0)))
                .collect();
            std::thread::spawn(move || {
                let client = VisitorClient::new(&conn);
                for (k, after) in jobs {
                    if let Ok(r) = client.visitor_messages(&k, after) {
                        let _ = tx.send((k, r));
                    }
                }
                let _ = tx;
            });
        }
        if !self.handoff_sent.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    fn poll(&mut self) {
        while let Ok(p) = self.rx.try_recv() {
            self.thinking = false;
            self.offline_now = p.offline;
            let sess = p.sess;
            // 上报来源与服务端保持同一套词：kb / ai / fallback（离线本地直答仍是 local）。
            let source = if p.offline {
                "local"
            } else if p.resp.source == "ai" {
                "ai"
            } else if p.resp.source == "fallback" {
                "fallback"
            } else {
                "kb"
            };
            telemetry::track(EventProps::ChatReplyReceived(ChatReplyReceivedProps {
                role: "visitor".to_string(),
                source: source.to_string(),
                length: p.resp.answer.chars().count() as u64,
                latency_ms: p.latency_ms,
                offline: p.offline,
            }));
            // 后台请求失败：记 api_error（不含任何提问 / 回答原文）。
            // 402/40201 是业务结果（额度用尽），不是接口故障：记成 api_error
            // 会把额度耗尽混进错误率，所以这里不记，由 quota_exhausted 单独记录。
            if p.err.is_some() && p.resp.source != "quota" {
                telemetry::track(EventProps::ApiError(ApiErrorProps {
                    endpoint: "chat".to_string(),
                    method: "POST".to_string(),
                    status: 0,
                    code: 0,
                }));
            }
            // 记住服务端分配的会话 id，下一轮提问带上它延续同一段会话。
            if let Some(sid) = p.resp.session_id.as_deref().filter(|s| !s.is_empty()) {
                self.store
                    .put(&format!("session:visitor:{sess}"), &sid.to_string());
            }
            let tag = if p.offline {
                "离线模式"
            } else if p.resp.source == "quota" {
                "额度提示"
            } else if p.resp.source == "ai" {
                "AI增强"
            } else if p.resp.source == "fallback" {
                "未命中·不硬答"
            } else {
                "本地知识库"
            };
            if let Some(st) = self.chats.get_mut(&sess) {
                st.suggestions = p.resp.suggestions.clone();
                // 契约 ChatResponse.topic / session_id：展示话题中文名与会话尾号。
                st.last_meta = Some((p.resp.topic.clone(), p.resp.session_id.clone()));
            }
            self.push_bot(&sess, p.resp.answer.clone(), Some(tag.to_string()));
            // 计时起点 = 这句回答**完成**的时刻（不是发问时刻）。
            // 从现在起 2 分钟没有新问题，`tick_context_idle` 就会把这页归档。
            if sess == self.cur_sess {
                self.ctx_answered_at = Some(now_secs());
            }
        }
    }

    /// 后台探活：独立的轻量线程（连接 1.5s / 整体 2s 超时），4 秒一轮。
    /// 回来后只改状态，不重启、不重建任何界面——置灰/解除置灰都是同一帧生效。
    fn poll_ping(&mut self, ctx: &egui::Context) {
        while let Ok(ok) = self.ping_rx.try_recv() {
            self.ping_inflight = false;
            if ok != self.online {
                applog::info(
                    "连接",
                    if ok { "探活成功：后台在线（输入区自动解除置灰）" } else { "探活失败：后台离线（输入区置灰）" },
                );
            }
            self.online = ok;
            if ok {
                self.offline_now = false;
            }
        }
        let now = now_secs();
        if !self.ping_inflight && now >= self.next_ping {
            self.ping_inflight = true;
            self.next_ping = now + 4.0;
            let conn = self.conn();
            let tx = self.ping_tx.clone();
            std::thread::spawn(move || {
                let ok = VisitorClient::new(&conn).quick_ping().is_ok();
                let _ = tx.send(ok);
            });
        }
        // 探活靠时间推进，不是用户操作驱动：每秒请求一次重绘。
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }

    /// 第 22 项：后台算额度，游客端只查询展示。额度查询走独立线程，
    /// 只认成功结果；连不上就保留上次值，不给用户弹错误。
    fn poll_quota(&mut self, ctx: &egui::Context) {
        while let Ok(q) = self.quota_rx.try_recv() {
            if q.remaining == 0 && self.last_quota_remaining != Some(0) {
                // 埋点照旧只落本地 jsonl（内容不回显到界面）。
                telemetry::track(EventProps::QuotaExhausted(QuotaExhaustedProps {
                    plan_id: String::new(),
                    quota_total: 0,
                    quota_used: 0,
                }));
                applog::info("额度", "免费次数已用完");
            }
            self.last_quota_remaining = Some(q.remaining);
            self.quota = Some(q);
        }
        let now = now_secs();
        if self.online && now >= self.next_quota_poll {
            self.next_quota_poll = now + 15.0;
            let conn = self.conn();
            let tx = self.quota_tx.clone();
            std::thread::spawn(move || {
                if let Ok(q) = VisitorClient::new(&conn).quota() {
                    let _ = tx.send(q);
                }
            });
        }
        if self.quota.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_secs(15));
        }
    }

    /// 键盘：Ctrl+, 抽屉 / F11 全屏 / Esc 按层级关闭。
    ///
    /// 修饰键组合只在「ctrl/cmd 按下」时匹配，普通字母仍照常进入输入框；
    /// Esc 用层级栈决定关哪个，且只消化一次。
    /// 退出确认层开着的时候，全局快捷键一律不响应（只在它自己的框里认 Esc）。
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let (comma, f11, esc, tab) = ctx.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            // ESC 免密退出的**唯一入口**：只认真实物理键盘的 Esc。
            // 这里不读 `i.key_pressed(Key::Escape)` —— 那会把软键盘 / 输入法
            // 塞进来的逻辑 Esc 也放行，等于给游客留了一个绕过密码门的后门。
            // 判定在 `sanguai_visitor::exit_guard::exit_from_physical_esc`（CI 单测），
            // 要求 `physical_key == Some(Escape)` 且不带任何组合修饰。
            // 自绘键盘（密码键盘 / 提问键盘）根本产生不了 `Event::Key`，
            // 它们的键走 `kiosk::Key` / `AskKey` 通道，没有 Esc 映射。
            let esc = i.events.iter().any(|e| match e {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } => exit_guard::exit_from_physical_esc(*key, *physical_key, *modifiers),
                _ => false,
            });
            (
                cmd && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::Comma),
                i.key_pressed(egui::Key::F11),
                esc,
                i.key_pressed(egui::Key::Tab),
            )
        });

        // ── ESC：现场应急退出（景区公用机没有键盘，工作人员插上实体键盘一按 ESC 就回桌面）──
        // 免密码、不弹确认；游戏引导层没结束时先不动（游客还在选小妖，不是工作人员）。
        // 引导层结束后任何时刻（含密码弹窗 / 抽屉打开）都直接退出，不漏给下层。
        // 游客用鼠标 / 屏幕键盘永远触发不了这条 —— 它只认物理键位。
        if esc && !self.guide_open {
            self.force_exit(ctx, "ESC 免密退出");
            return;
        }

        // 抽屉打开时的 Tab：记下方向，等抽屉画完再在抽屉内部挪焦点。
        if tab && self.drawer_open {
            self.drawer_focus_cycle = Some(ctx.input(|i| i.modifiers.shift));
        }
        if f11 {
            self.toggle_fullscreen(ctx);
        }
        if comma {
            self.toggle_drawer(ctx);
        }
        // 抽屉 / 全屏的关闭都走鼠标：右上圆按钮、抽屉里的「收起」、左侧 scrim。
        // Esc 只做一件事——退出程序（上面已处理），不再兼职关抽屉 / 退全屏。
    }

    /// 没配后台是产品默认的本地知识库模式（第 4 轮的语义），不该被当成离线锁死。
    fn input_offline(&self) -> bool {
        if self.base_url.trim().is_empty() {
            return false;
        }
        self.offline_now || !self.online
    }

    /// 打开 / 收起设置抽屉（左上圆形按钮与 Ctrl+, 共用）。
    fn toggle_drawer(&mut self, ctx: &egui::Context) {
        if self.drawer_open {
            self.close_drawer(ctx);
            return;
        }
        // 开之前记下焦点落在哪个控件上：关抽屉时按原路还回去。
        // 焦点在抽屉自己的控件里（上一轮没清干净）不记，免得把自己还给自己。
        let prev = ctx.memory(|m| m.focused());
        self.drawer_prev_focus = prev.filter(|id| !self.drawer_stops.contains(id));
        self.drawer_open = true;
        self.drawer_focus_cycle = None;
    }

    /// 关抽屉的唯一入口：把焦点还给打开前的控件。
    fn close_drawer(&mut self, ctx: &egui::Context) {
        self.drawer_open = false;
        self.drawer_focus_cycle = None;
        if let Some(id) = self.drawer_prev_focus.take() {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    /// 抽屉关掉后，如果焦点还停在抽屉里的控件上，释放掉（否则 Tab 会指向看不见的控件）。
    ///
    /// 焦点回位在 [`Self::close_drawer`] 里做（`drawer_prev_focus` 在那里就被取走），
    /// 这里只剩「打开前本来就没有焦点」时的兜底释放。
    fn release_drawer_focus(&mut self, ctx: &egui::Context) {
        if self.drawer_open || self.drawer_stops.is_empty() {
            return;
        }
        self.drawer_prev_focus = None;
        let stops = self.drawer_stops.clone();
        ctx.memory_mut(|m| {
            if let Some(cur) = m.focused() {
                if stops.contains(&cur) {
                    m.surrender_focus(cur);
                }
            }
        });
    }

    /// 抽屉的 Tab 焦点陷阱（在抽屉画完之后调用）。
    ///
    /// egui 0.29 不公开「本帧所有可聚焦控件」，所以这里显式维护一张有序清单：
    /// 抽屉里每个可聚焦控件画完就登记自己的 id（顺序即代码顺序 = 视觉顺序）。
    /// 按 Tab 时取当前焦点的下一个、Shift+Tab 取上一个，到头回绕。
    /// 焦点永远只在这张清单里，主区控件轮不到。
    fn drawer_tab_trap(&mut self, ctx: &egui::Context) {
        let Some(shift) = self.drawer_focus_cycle.take() else {
            return;
        };
        // 基准 = 上一帧还在抽屉里的那个焦点。egui 在本帧开头已经用 Tab 挪过一次，
        // 它可能挪去了主区的控件；用户真正看着的上一帧焦点才是起点。
        let cur = ctx.memory(|m| {
            self.drawer_stops
                .iter()
                .copied()
                .find(|id| m.had_focus_last_frame(*id))
        });
        if let Some(id) = kit::tab_next(&self.drawer_stops, cur, shift) {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    /// 登记一个「Tab 能停」的控件（按钮 / 输入框 / 滑条）。纯文字标题不登记。
    fn tab_stop(&mut self, id: egui::Id) {
        if !self.drawer_stops.contains(&id) {
            self.drawer_stops.push(id);
        }
    }

    fn do_story(&mut self) {
        let sess = self.cur_sess.clone();
        let mid = self.cur.clone();
        let idx = *self.story_idx.get(&mid).unwrap_or(&0);
        self.story_idx.insert(mid.clone(), idx + 1);
        match self.services.tell_story(&mid, idx) {
            Some(story) => self.push_bot(
                &sess,
                format!("{}\n{}", story.title, story.text),
                Some("故事".to_string()),
            ),
            None => self.push_bot(&sess, "这只小妖的故事还没写好。".to_string(), None),
        }
    }

    fn do_route(&mut self) {
        let sess = self.cur_sess.clone();
        let text = self.services.route_card();
        self.push_bot(&sess, text, Some("打卡线".to_string()));
    }

    fn presence(&self) -> kit::Presence {
        if self.thinking {
            kit::Presence::Replying
        } else if self.input_offline() {
            kit::Presence::Away
        } else {
            kit::Presence::Online
        }
    }

    /// 静默归档当前页上下文（产品要求：不在界面上展示历史，只落本地存档）。
    ///
    /// 存两处：
    /// * `ctxarch:visitor:<会话>:<时间戳>` —— 整段消息的只读快照（JSON 数组）；
    /// * `chat:visitor:<会话>` —— 当前页清成只有问候语，之后提问不会再带旧上下文。
    /// 后台那边同一段对话用新会话 id 重新开始（见 [`Self::do_send`] 的会话映射）。
    fn archive_context(&mut self) {
        let sess = self.cur_sess.clone();
        let monster = self.cur.clone();
        let msgs = self
            .chats
            .get(&sess)
            .map(|s| s.msgs.clone())
            .unwrap_or_default();
        let has_user = msgs.iter().any(|m| matches!(m.role, Role::User));
        if !has_user {
            // 只有问候语的一页没有内容可收，直接不动。
            self.ctx_answered_at = None;
            return;
        }
        let key = format!("ctxarch:visitor:{sess}:{}", now_secs() as i64);
        self.store.put(&key, &msgs);
        // 当前页清空：留一条问候语，界面上与「刚打开」一致。
        if let Some(st) = self.chats.get_mut(&sess) {
            st.msgs = vec![ChatMessage {
                role: Role::Bot,
                text: PersonaService::greeting(monster.as_str(), None),
                tag: None,
            }];
            st.suggestions.clear();
            st.last_meta = None;
        }
        self.save_chat(&sess);
        // 下一句提问开新的后台会话，旧上下文不会再被模型看到。
        self.store.put(&format!("session:visitor:{sess}"), &String::new());
        self.thinking = false;
        self.ctx_answered_at = None;
        self.ctx_archived += 1;
        applog::info(
            "上下文",
            format!(
                "回答结束已满 {:.0} 秒没有新问题：归档到 {key}，当前页已重置（第 {} 次）",
                context_idle_reset_secs(),
                self.ctx_archived
            ),
        );
    }

    /// 每帧检查「这句回答结束多久了」。到点就归档；
    /// 还在回复或已经清零时什么也不做（判断本身在 [`context_should_archive`]）。
    fn tick_context_idle(&mut self, ctx: &egui::Context) {
        let limit = context_idle_reset_secs();
        if context_should_archive(self.ctx_answered_at, now_secs(), limit, self.thinking, false) {
            self.archive_context();
        }
        if let Some(t) = self.ctx_answered_at {
            if !self.thinking {
                // 只睡到「该收的那一刻」，不逐帧轮询。
                let left = (limit - (now_secs() - t)).max(0.05);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.min(1.0)));
            }
        }
    }

    /// 应急退出：先清会话状态，再走 eframe 的正常关窗路径（不是 `process::exit`）。
    ///
    /// 清什么：正在等回答的标记、退出弹窗里已输入的密码；再把当前这页对话落盘
    /// （`save_chat` + `persist_history` 都是 sled 的原子写，退出中途断电也不会
    /// 留下半条记录）。程序自己不在 exe 旁边写锁文件，所以关窗即可重新打开。
    fn force_exit(&mut self, ctx: &egui::Context, why: &str) {
        let sess = self.cur_sess.clone();
        self.track_session_end("app_exit", &sess);
        self.thinking = false;
        self.exit_pwd.clear();
        self.exit_cursor = 0;
        self.exit_msg.clear();
        self.exit_open = false;
        self.save_chat(&sess);
        self.persist_history();
        applog::info("窗口", format!("退出程序（{why}）：会话已落盘，走正常关窗路径"));
        telemetry::track(EventProps::AppExit(AppExitProps {
            site: "visitor".to_string(),
            uptime_ms: telemetry::global().map(|t| t.uptime_ms()).unwrap_or(0),
        }));
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// 全屏 / 窗口切换。F11 与右上角圆按钮都走这里，抽屉不受影响。
    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        applog::info(
            "窗口",
            if self.fullscreen { "切换为全屏" } else { "切回窗口模式" },
        );
    }

    /// 点「退出」：先起一个后台校验，不卡界面。
    fn start_exit_check(&mut self) {
        if self.exit_busy {
            return;
        }
        // 连续输错进入冷却：冷却期间「确定」直接不干活（界面上也是灰的）。
        let left = self.exit_gate.locked_left(now_secs());
        if left > 0.0 {
            self.exit_msg = format!(
                "错误次数太多，请等 {} 秒再试，或按 ESC 由工作人员退出。",
                left.ceil() as i64
            );
            return;
        }
        self.exit_busy = true;
        self.exit_msg.clear();
        let pwd = self.exit_pwd.clone();
        let conn = self.conn();
        let tx = self.exit_tx.clone();
        std::thread::spawn(move || {
            let r = match VisitorClient::new(&conn).exit_check(&pwd) {
                Ok(c) => Ok(c),
                Err(e) => Err(e),
            };
            let _ = tx.send(r);
        });
    }

    /// 收退出校验结果：正确就关窗，错误/连不上就只提示（窗不关）。
    fn poll_exit(&mut self, ctx: &egui::Context) {
        while let Ok(r) = self.exit_rx.try_recv() {
            self.exit_busy = false;
            let verdict = match r {
                Ok(c) => exit_gate::judge(Some(&c)),
                Err(_) => ExitVerdict::BackendUnreachable,
            };
            match verdict {
                ExitVerdict::Allow => {
                    applog::info("窗口", "退出密码通过，关闭窗口");
                    self.force_exit(ctx, "管理员密码通过");
                }
                other => {
                    // 输错 → 记一次；连错 5 次锁 30 秒（规则在 sanguai_visitor::kiosk）。
                    let now = now_secs();
                    let just_locked = self.exit_gate.fail(now);
                    self.exit_pwd.clear();
                    self.exit_cursor = 0;
                    self.exit_msg = if just_locked {
                        format!(
                            "密码错误，连续错 {} 次已锁定 {} 秒。也可以按 ESC 由工作人员退出。",
                            kiosk::MAX_TRIES,
                            kiosk::COOLDOWN_SECS as i64
                        )
                    } else {
                        format!(
                            "{}（还可试 {} 次）",
                            exit_gate::message(&other),
                            self.exit_gate.tries_left()
                        )
                    };
                    applog::warn("窗口", format!("退出被拒：{}", self.exit_msg));
                }
            }
        }
        if self.exit_busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        } else if self.exit_open {
            // 冷却倒计时要在界面上走下去。
            let left = self.exit_gate.locked_left(now_secs());
            if left > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
    }

    /// 首次打开引导里选定一只小妖：切过去、记下「引导已完成」并立刻落盘，
    /// 之后不会再出现。
    fn finish_guide(&mut self, monster: String) {
        self.select_monster(monster);
        self.guide_open = false;
        self.prefs.guide_done = true;
        self.save_prefs();
        applog::info("引导", format!("首次引导完成，已选小妖={}", self.cur));
    }

    /// 当前会话是否还没开始聊（只有小妖的问候）。
    fn is_empty_chat(&self) -> bool {
        self.chats
            .get(&self.cur_sess)
            .map(|s| !s.msgs.iter().any(|m| matches!(m.role, Role::User)))
            .unwrap_or(true)
    }
}

impl VisitorApp {
    /// 无头演示：按 SANXIAOYAO_DEMO 的时间点自动发问、切换小妖、退出。
    /// 期间用 busy_hold 让“回复中”动画保持可见，便于截图取证。
    fn run_demo(&mut self, ctx: &egui::Context) {
        let Some(plan) = self.demo.clone() else { return };
        let now = ctx.input(|i| i.time);
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
        if let Some(t) = plan.send_at {
            if !self.demo_sent && now >= t {
                self.demo_sent = true;
                self.demo_busy_until = now + plan.busy_hold;
                self.do_send("衢州有什么好玩的".to_string());
            }
        }
        if let Some((t, id)) = &plan.switch_at {
            if !self.demo_switched && now >= *t {
                self.demo_switched = true;
                if *id != self.cur {
                    self.select_monster(id.clone());
                }
            }
        }
        // 回复到达后 poll() 会把 thinking 置回 false；演示期间继续压住，
        // 保证头像台持续播放动画帧供截图。
        if now < self.demo_busy_until && !self.thinking {
            self.thinking = true;
        }
        if let Some(t) = plan.exit_at {
            if now >= t {
                eprintln!("[demo] 演示结束，退出（t={now:.1}s）");
                std::process::exit(0);
            }
        }
    }
}

impl VisitorApp {
    /// 设置抽屉内容：只留三样 —— 小妖 / 字体大小 / 退出。
    ///
    /// 历史列表、搜索、清空、音量、动画、隐私日志这些区块**整个删掉**了，
    /// 不是藏起来或加开关：游客端这一版只暴露这三项（字号写配置文件，
    /// 小妖写配置文件，退出走管理员密码）。
    /// 收纳规则：整块只有 `drawer_frame_left` 这一级边框，组与组之间只用
    /// SP5 留白 + 一条 hline 分隔，不做卡片套卡片。
    fn drawer(&mut self, ui: &mut egui::Ui) {
        // 每帧重建 Tab 焦点清单：顺序 = 下面的绘制顺序 = 视觉顺序（从上到下）。
        self.drawer_stops.clear();

        // 抽屉标题行：固定，不参与滚动。
        ui.horizontal(|ui| {
            ui.label(RichText::new("设置").size(kit::T_TITLE).strong().color(kit::C_TEAL));
            let mut close_id = None;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let r = kit::mini_button(ui, "收起");
                close_id = Some(r.id);
                if r.clicked() {
                    self.close_drawer(ui.ctx());
                }
            });
            if let Some(id) = close_id {
                self.tab_stop(id);
            }
        });
        ui.add_space(kit::SP3);
        kit::hline(ui);
        ui.add_space(kit::SP1);

        let full_w = ui.available_width();
        egui::ScrollArea::vertical()
            .id_salt("drawer-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(full_w);

                // ── ① 小妖：一行一只，点一下就换 ────────────────────────────
                kit::setting_group(ui, "小妖", true);
                for m in &monsters() {
                    let selected = m.id == self.cur;
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), kit::H_ROW),
                        egui::Sense::click(),
                    );
                    self.tab_stop(resp.id);
                    if resp.hovered() && !selected {
                        ui.painter().rect_filled(rect, kit::R_SM, kit::C_FILL_HOVER);
                    }
                    let r = kit::SP4;
                    let c = egui::pos2(rect.left() + r + kit::SP3, rect.center().y);
                    ui.painter().circle_filled(c, r, kit::C_IMG_BG);
                    match self.assets.avatar(m.id).cloned() {
                        Some(t) => kit::circle_image(ui.painter(), &t, c, r),
                        None => {
                            ui.painter().text(
                                c,
                                egui::Align2::CENTER_CENTER,
                                m.name.chars().next().unwrap_or('妖'),
                                egui::FontId::new(kit::T_BODY, egui::FontFamily::Proportional),
                                kit::C_TEAL,
                            );
                        }
                    }
                    ui.painter()
                        .circle_stroke(c, r, egui::Stroke::new(1.0_f32, kit::C_LINE));
                    let text_x = c.x + r + kit::SP3;
                    ui.painter().text(
                        egui::pos2(text_x, rect.center().y - kit::SP3 * 0.7),
                        egui::Align2::LEFT_CENTER,
                        &m.name,
                        egui::FontId::new(kit::T_BODY, egui::FontFamily::Proportional),
                        kit::C_TEAL,
                    );
                    ui.painter().text(
                        egui::pos2(text_x, rect.center().y + kit::SP3 * 0.85),
                        egui::Align2::LEFT_CENTER,
                        kit::line_that_fits(
                            ui,
                            &format!("专管{}", m.role),
                            egui::FontId::new(kit::T_AUX, egui::FontFamily::Proportional),
                            rect.width() - (text_x - rect.left()) - kit::SP7,
                        ),
                        egui::FontId::new(kit::T_AUX, egui::FontFamily::Proportional),
                        kit::C_GREY,
                    );
                    if selected {
                        ui.painter().text(
                            egui::pos2(rect.right() - kit::SP1, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            "当前",
                            egui::FontId::new(kit::T_AUX, egui::FontFamily::Proportional),
                            kit::C_TEAL,
                        );
                    }
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.clicked() && !selected {
                        self.select_monster(m.id.to_string());
                    }
                }

                // ── ② 字体大小：14–22，拖动即时生效并当场落盘 ────────────────
                kit::setting_group(ui, "字体大小", false);
                let mut font_id = None;
                let mut font = self.prefs.font_body;
                kit::setting_row(ui, "正文字号", |ui| {
                    let r = ui.add(
                        egui::Slider::new(
                            &mut font,
                            prefs::FONT_BODY_MIN..=prefs::FONT_BODY_MAX,
                        )
                        .step_by(0.5)
                        .show_value(true)
                        .trailing_fill(true),
                    );
                    font_id = Some(r.id);
                });
                if let Some(id) = font_id {
                    self.tab_stop(id);
                }
                if (font - self.prefs.font_body).abs() > f32::EPSILON {
                    self.prefs.font_body = font;
                    kit::apply_font_scale(ui.ctx(), font);
                }
                ui.label(
                    RichText::new("调到看着舒服就行，下次打开还是这个大小。")
                        .size(kit::T_AUX)
                        .color(kit::C_GREY),
                );

                // ── ③ 退出：要管理员密码（后台配置，前端不存明文）────────────
                ui.add_space(kit::SP5);
                kit::hline(ui);
                ui.add_space(kit::SP3);
                let r = kit::danger_button_resp(ui, "退出", false);
                self.tab_stop(r.id);
                if r.clicked() {
                    self.exit_open = true;
                    // 退出密码门是独立一层，先把提问键盘收起来，免得两层叠着。
                    self.kbd_open = false;
                    self.exit_pwd.clear();
                    self.exit_cursor = 0;
                    self.exit_te_id = None;
                    self.exit_msg.clear();
                    self.vk_shift = false;
                    self.vk_sym = false;
                }
                ui.add_space(kit::SP5);
            });
    }
}

impl eframe::App for VisitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.poll_ping(ctx);
        self.poll_quota(ctx);
        self.poll_handoff(ctx);
        self.poll_exit(ctx);
        // ── 系统输入法组字状态（Windows 主交付平台）──────────────────────
        // egui-winit 把 winit 的 `WindowEvent::Ime` 原样转成 `egui::Event::Ime`：
        //   Preedit / Enabled → 正在组字（拼音还没上屏）
        //   Commit / Disabled → 组字结束
        // 组字中回车必须交给输入法上屏，不能当「发送」（见下面的发送判定）。
        // 注意：这些事件只用于「能不能发」这一个开关，真正的 preedit 渲染与
        // commit 插字由 egui 自己的 `TextEdit` 处理（见 tests/ime_input.rs）。
        // 状态机是纯函数（`sanguai_visitor::ime_guard`），CI 单测覆盖。
        let ime_frame = ctx.input(|i| {
            sanguai_visitor::ime_guard::step(
                self.ime_frame,
                i.events.iter().filter_map(|ev| match ev {
                    egui::Event::Ime(ime) => Some(match ime {
                        egui::ImeEvent::Enabled => ime_guard::ImeSignal::Enabled,
                        egui::ImeEvent::Preedit(t) => ime_guard::ImeSignal::Preedit(!t.is_empty()),
                        egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled => {
                            ime_guard::ImeSignal::Finish
                        }
                    }),
                    _ => None,
                }),
            )
        });
        self.ime_frame = ime_frame;
        // 本帧出现过 IME 事件就不许提交（上面的 Enter 判定会在本帧之前读到它）。
        self.ime_block_submit = ime_frame.blocks_submit();
        self.run_demo(ctx);
        if self.thinking {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        // 回答结束 2 分钟没有新问题 → 归档当前页（见 tick_context_idle）。
        self.tick_context_idle(ctx);
        // 抽屉滑出进度：egui 没有内置动画，用 animate_value_with_time 逐帧插值。
        let target = if self.drawer_open { 1.0 } else { 0.0 };
        self.drawer_anim = ctx.animate_value_with_time(
            egui::Id::new("drawer-anim"),
            target,
            if self.drawer_open { 0.18 } else { 0.14 },
        );
        // 提问键盘滑出 / 收起：同样是逐帧插值，时长见 kiosk_input::ANIM_SECS。
        // 键盘面板高度 = 目标高度 × 进度，输入条自动往上让位（bottom 面板顺序决定的）。
        //
        // 只有内置路径才展开自绘键盘；系统路径下 `kbd_open` 永远是假
        // （`visible` 这一道闸保证两路不会同时出现）。
        let kbd_target = if imode::builtin_keyboard_visible(self.input_path, self.kbd_open) {
            1.0
        } else {
            0.0
        };
        self.kbd_anim = ctx.animate_value_with_time(
            egui::Id::new("ask-kb-anim"),
            kbd_target,
            kiosk_input::ANIM_SECS,
        );
        // 字号变化 → 当场写配置文件（同值不重复写）。
        if (self.prefs.font_body - self.last_font).abs() > f32::EPSILON {
            self.save_prefs();
            self.last_font = self.prefs.font_body;
        }

        // ── 快捷键：Ctrl+, 设置抽屉 / F11 全屏 / Esc 分层关闭 ──
        self.handle_shortcuts(ctx);

        // 退出密码门 / 设置抽屉 / 首次引导盖上来时，提问键盘一律先收起，
        // 免得两层键盘叠在一起、或者被半透明遮罩挡住一半。
        if self.exit_open || self.drawer_open || self.guide_open {
            self.kbd_open = false;
        }

        // 退出确认层打开时：底下整块不接收输入（用一层全屏交互层吃掉点击）。
        if self.exit_open {
            egui::Area::new(egui::Id::new("exit-block"))
                .order(egui::Order::Middle)
                .fixed_pos(ctx.screen_rect().min)
                .show(ctx, |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                    ui.painter()
                        .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(96));
                });
        }

        // 顶部头像栏用到的数据先取好：吸顶栏和中间消息流共用同一份。
        let screen = ctx.screen_rect();
        let narrow = screen.width() < kit::WIDE_MIN;
        // 评审第 9 项：1600×1000 这类大屏上正文 18–20px 起；窄屏保持基准字号。
        let big = screen.width() >= 1500.0;
        let body_k = if big { 1.18 } else { 1.0 };
        let monster = monster_by_id(&self.cur);
        let presence = self.presence();
        let avatar = self.assets.avatar(&self.cur).cloned();
        let empty = self.is_empty_chat();

        // ① 顶部吸顶栏（评审第 1 项）：不透明米白底，独占一条高度，
        //    消息流从它下方开始滚。原来它是浮在消息之上的 Foreground 浮层，
        //    第一条欢迎消息的上沿被头像和「在线」压掉一截。
        let top_d = kit::H_CTRL;
        let avatar_d = if narrow { kit::SP6 + kit::SP1 } else { kit::SP7 + kit::SP2 };
        egui::TopBottomPanel::top("visitor-topbar")
            .exact_height(avatar_d + kit::SP2 * 2.0)
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP2)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    // 左：设置（三条杠）→ 左侧抽屉
                    if kit::circle_button(ui, kit::CircleIcon::Bars, self.drawer_open, top_d)
                        .clicked()
                    {
                        self.toggle_drawer(ctx);
                    }
                    // 中：圆头像 + 名字 + 状态；按剩余宽度居中，窄窗口也压不到左右按钮。
                    let avatar_w = avatar_d + kit::SP3 + 110.0;
                    let gap = ((ui.available_width() - avatar_w) * 0.5).max(kit::SP2);
                    ui.add_space(gap);
                    kit::floating_avatar_animated(
                        ui,
                        &self.assets,
                        &monster,
                        presence,
                        self.thinking,
                        self.anim_on,
                        self.switch_t,
                        avatar_d,
                    );
                    // 右：只留全屏切换。退出入口在设置抽屉里（要管理员密码）。
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if kit::circle_button(
                                ui,
                                kit::CircleIcon::Fullscreen,
                                self.fullscreen,
                                top_d,
                            )
                            .clicked()
                            {
                                self.toggle_fullscreen(ctx);
                            }
                        },
                    );
                });
            });

        // ② 底部：输入条 + 上滑虚拟键盘（微信式）。
        //    先声明键盘（bottom，贴屏幕底），再声明输入条（bottom，排在键盘上方），
        //    最后的消息区（CentralPanel）自然只剩中间 —— 键盘一升，消息区随之变矮。
        let mut action = None;
        let sess = self.cur_sess.clone();
        let target_h = kiosk_input::panel_height_with(screen.height(), self.kbd_layer, self.ask_extra_h());
        // 系统路径：自绘键盘一帧都不画（哪怕动画进度里还剩一点余量）。
        // 这是「两路不能打架」的界面侧硬闸，策略侧同一判断在 `input_mode::builtin_keyboard_visible`。
        let kbd_h = if self.input_path == InputPath::Builtin {
            target_h * self.kbd_anim
        } else {
            0.0
        };
        // 系统路径：输入框有焦点时，在输入条下方留一块抬升区给系统软键盘
        // （osk.exe / 触控键盘是另一个进程的窗口，我们读不到它的几何，
        //  这块固定安全区保证输入条不被盖住；触控键盘停靠时系统还会再改我们的窗口尺寸）。
        // 没有焦点（游客在看消息）就一点不占。
        let te_focused = self
            .ask_te_id
            .map(|id| ctx.memory(|m| m.has_focus(id)))
            .unwrap_or(false);
        if self.input_path == InputPath::System {
            let lift = imode::system_lift_h(screen.height(), te_focused);
            if lift > 0.5 {
                egui::TopBottomPanel::bottom("visitor-system-lift")
                    .exact_height(lift)
                    .frame(egui::Frame::none().fill(kit::C_BG))
                    .show(ctx, |_ui| {});
            }
        }
        self.kbd_rect = if kbd_h > 0.001 {
            Some(egui::Rect::from_min_max(
                egui::pos2(screen.left(), screen.bottom() - target_h),
                screen.max,
            ))
        } else {
            None
        };
        if kbd_h > 0.5 {
            egui::TopBottomPanel::bottom("visitor-keyboard")
                .exact_height(kbd_h)
                .frame(egui::Frame::none().fill(kit::C_BG))
                .show(ctx, |ui| {
                    if let Some(k) = self.draw_ask_keyboard(ui) {
                        match k {
                            AskKey::Send => {
                                // 还有拼音没上屏时，第一下「发送」先把首选词打上去，
                                // 第二下才发问题 —— 游客不用先找候选条再按发送。
                                if self.cn_zh_builtin()
                                    && self.cn_composing
                                {
                                    self.commit_cn_candidate(ctx, 0);
                                } else {
                                    let t = self.ask_text.trim().to_string();
                                    // 系统输入法正在组字时发送键也不生效，别把半截拼音发出去。
                                    if !t.is_empty()
                                        && !self.thinking
                                        && !self.input_offline()
                                        && !self.ask_pending_pinyin()
                                    {
                                        action = Some(kit::ChatAction::Send(t));
                                    }
                                }
                            }
                            // 收起键：键盘滑回去，输入框跟着落到底部。
                            AskKey::Hide => self.kbd_open = false,
                            AskKey::Sym => {
                                self.kbd_layer = if self.kbd_layer == AskLayer::Symbol {
                                    AskLayer::Alpha
                                } else {
                                    AskLayer::Symbol
                                };
                            }
                            AskKey::Word => {
                                self.kbd_layer = if self.kbd_layer == AskLayer::Word {
                                    AskLayer::Alpha
                                } else {
                                    AskLayer::Word
                                };
                            }
                            AskKey::Shift => self.ask_shift = !self.ask_shift,
                            // 中/英切换（Linux 自绘输入用）：切到英文只影响字母键去哪，
                            // 输入框里已经打好的字一个不动。
                            AskKey::Lang => {
                                self.cn_phase = self.cn_phase.toggled();
                                self.cn_candidates.clear();
                                self.cn_composing = false;
                                self.cn_has_prev = false;
                                self.cn_has_next = false;
                                self.cn.clear_synced();
                                // 切回英文时把还没上屏的拼音留在输入框里，游客能看见、
                                // 能退格；这里不替他删（删不删是游客自己的事）。
                            }
                            other => {
                                // 按真实光标插字：键盘和候选、系统输入法共用同一套编辑规则。
                                self.apply_ask_key(ctx, other);
                            }
                        }
                    }
                });
        }

        let can_ask = !self.input_offline() && !self.thinking;
        let compose = egui::TopBottomPanel::bottom("visitor-compose")
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP2)),
            )
            .show(ctx, |ui| {
                kit::page_column(ui, |ui| {
                    // ── 真正的文字输入框（两路共用同一个 `TextEdit`）──────────
                    // 输入法策略：**有系统输入法用系统，没有才用内置键盘**。
                    // * 系统路径（Windows 自动探测到 osk.exe / 触控键盘）：点框拉起系统
                    //   软键盘，中文交给系统输入法（`ImeEvent::Commit` 直接进这个 `TextEdit`），
                    //   自绘键盘一帧都不画，只给输入条留一块抬升区；
                    // * 内置路径（没探测到 / Linux / 管理员强制）：点框滑出自绘键盘，
                    //   由 [`Self::apply_ask_key`] / [`Self::commit_cn_candidate`] 改同一份
                    //   `ask_text`；插入点、退格、选区、清空、粘贴仍走 `TextEdit` 自己那套，
                    //   写完把光标写回 state，两套实现不会打架。
                    ui.horizontal(|ui| {
                        let send_w = 104.0;
                        let te_w = (ui.available_width() - send_w - kit::SP2).max(120.0);
                        // `id_salt` 固定输入框的 Id：自绘键盘改完文本后要按这个 Id
                        // 把光标位置写回去（`store_ask_cursor`），否则下一帧光标会跳回末尾。
                        // 先把提示语算出来：`singleline(&mut self.ask_text)` 已对 self 做可变借用，
                        // 后面就不能再调 `self.builtin_input()` 读 self（借用冲突）。
                        let hint = if self.builtin_input() {
                            "点这里打字问小妖"
                        } else {
                            "点这里，用系统键盘打字问小妖"
                        };
                        let out = egui::TextEdit::singleline(&mut self.ask_text)
                            .id_salt("visitor-ask-input")
                            .hint_text(hint)
                            .font(egui::TextStyle::Body)
                            .margin(egui::vec2(kit::SP3, kit::SP2))
                            .char_limit(kiosk_input::MAX_ASK_LEN)
                            .desired_width(te_w)
                            .min_size(egui::vec2(te_w, kit::H_CTRL))
                            .show(ui);
                        let resp = out.response;
                        self.ask_te_id = Some(resp.id);
                        // 把真实的插入点同步给键盘：Linux 候选按「光标前这段拼音」出词，
                        // 所以游客先把光标点到句子中间再打字也能对上。
                        if let Some(r) = out.cursor_range {
                            self.ask_cursor =
                                r.primary.ccursor.index.min(self.ask_text.chars().count());
                        }
                        // 点框 → 按当前输入路给出「键盘」：
                        // * 系统路径：拉起系统软键盘（osk.exe / 触控键盘），自绘键盘不出现；
                        //   拉不起来就当场回落内置键盘（保证一定能打字）。
                        // * 内置路径：微信式规则 —— 点开；键盘开着且框是空的，再点一下收起
                        //   （判定函数在 kiosk_input 里单测过）。
                        if resp.clicked() || resp.gained_focus() {
                            if self.builtin_input() {
                                let has_text = !self.ask_text.trim().is_empty();
                                self.kbd_open = kiosk_input::input_click_toggles_open(
                                    self.kbd_open,
                                    has_text,
                                );
                            } else {
                                self.ensure_system_keyboard(ctx);
                            }
                        }
                        // 工作人员插了实体键盘：回车直接发送（和点「发送」同一路径）。
                        // 单行 TextEdit 收到回车会交出焦点，所以用 lost_focus + 同帧回车判定，
                        // 与 egui 官方文档推荐的写法一致。
                        // IME 正在组字时回车是「上屏」，不是「发送」：半截拼音不许发出去。
                        // `ime_block_submit` 在 commit 的当帧也为真，等下一帧再放行。
                        if !self.ime_block_submit
                            && resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && !self.ask_pending_pinyin()
                        {
                            let t = self.ask_text.trim().to_string();
                            if !t.is_empty() && can_ask {
                                action = Some(kit::ChatAction::Send(t));
                            }
                        }
                        // 组字中按回车是「上屏」，这一帧不能顺手把问题发出去。
                        //
                        // 实现上的取舍：回车交给 egui 自己处理（它组字时会吃掉回车、
                        // 把首选词 commit 进框），本帧 `lost_focus` 大概率不成立，
                        // 所以只信 `lost_focus + 同帧 Enter`；但万一输入法把回车透传成
                        // Key 事件，`lost_focus` 会为真 —— 这时键盘上按过回车
                        // （`key_pressed`，不是 `key_released`）就绝不能发。
                        // 为了兼顾「用鼠标点了发送键」这种不影响焦点的路径，这里不分
                        // 平台统一按 `ime_block_submit` + 光标拼音判断，见 `ask_pending_pinyin`。
                        let send_live = can_ask
                            && !self.ask_text.trim().is_empty()
                            && !self.ask_pending_pinyin();
                        let send = ui.add_enabled(
                            send_live,
                            egui::Button::new(
                                RichText::new("发送").size(kit::T_BODY).color(egui::Color32::WHITE),
                            )
                            .min_size(egui::vec2(send_w, kit::H_CTRL))
                            .fill(if send_live { kit::C_TEAL } else { kit::C_LINE })
                            .stroke(egui::Stroke::NONE)
                            .rounding(egui::Rounding::same(kit::R_SM)),
                        );
                        if send.clicked() {
                            let t = self.ask_text.trim().to_string();
                            if !t.is_empty() && can_ask && !self.ask_pending_pinyin() {
                                action = Some(kit::ChatAction::Send(t));
                            }
                        }
                    });
                    // ① 点着问：只留一小排常用问句做辅助（不再是唯一输入方式）。
                    let mut quick: Vec<String> = self
                        .seed_visitor
                        .iter()
                        .take(2)
                        .map(|qa| qa.q.clone())
                        .collect();
                    if quick.is_empty() {
                        quick = ["衢州有什么好玩的", "附近有什么好吃的"]
                            .iter()
                            .map(|s| s.to_string())
                            .collect();
                    }
                    // ② 上次回答给了追问建议时，再补两粒（点着问，辅助）。
                    let sugg: Vec<String> = self
                        .chats
                        .get(&sess)
                        .map(|st| st.suggestions.iter().take(2).cloned().collect())
                        .unwrap_or_default();
                    quick.extend(sugg);
                    // 键盘展开时收起这排辅助胶囊：给键盘让高度，输入条只留一行。
                    if !quick.is_empty() && can_ask && !self.kbd_open {
                        ui.add_space(kit::SP1);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("也可以点：")
                                    .size(kit::T_AUX)
                                    .color(kit::C_GREY),
                            );
                            let (q_size, q_h) = if big { (17.0, 56.0) } else { (kit::T_AUX, 32.0) };
                            for q in quick.iter().take(4) {
                                let r = ui.add_enabled(
                                    can_ask,
                                    egui::Button::new(
                                        RichText::new(q).size(q_size).color(kit::C_TEAL),
                                    )
                                    .min_size(egui::vec2(0.0, q_h))
                                    .truncate()
                                    .fill(kit::C_CARD)
                                    .stroke(egui::Stroke::new(1.0_f32, kit::C_TEAL))
                                    .rounding(egui::Rounding::same(kit::R_PILL)),
                                );
                                if r.clicked() {
                                    action = Some(kit::ChatAction::Send(q.clone()));
                                }
                            }
                        });
                    }
                });
            });
        self.compose_rect = Some(compose.response.rect);

        // ③ 键盘开着时点「键盘 + 输入条」以外的空白处 → 收起（点按事件，已单测判定）。
        //    退出确认层 / 设置抽屉 / 首次引导盖在上面的情况不算，免得误收。
        if self.kbd_open && !self.exit_open && !self.drawer_open && !self.guide_open {
            let tap = ctx.input(|i| {
                if i.pointer.any_pressed() {
                    i.pointer.interact_pos()
                } else {
                    None
                }
            });
            if let (Some(pos), Some(kb), Some(cp)) =
                (tap, self.kbd_rect, self.compose_rect)
            {
                let t = |r: egui::Rect| (r.min.x, r.min.y, r.max.x, r.max.y);
                if kiosk_input::tap_is_outside((pos.x, pos.y), t(kb), t(cp)) {
                    self.kbd_open = false;
                }
            }
        }

        match action {
            Some(kit::ChatAction::Send(t)) => {
                self.drawer_prev_focus = None;
                self.close_drawer(ctx);
                // 发送后清空输入并收起键盘（和微信一致）：公用机上游客问完就走，
                // 键盘留着只会挡住下一句话；想接着问再点一下输入框就回来。
                self.ask_text.clear();
                self.kbd_open = false;
                self.do_send(t);
            }
            Some(kit::ChatAction::Story) => self.do_story(),
            Some(kit::ChatAction::Route) => self.do_route(),
            None => {}
        }

        // ③ 中间：消息流 / 空态。不套卡片——气泡本身就是卡片。
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP2)),
            )
            .show(ctx, |ui| {
                kit::page_column(ui, |ui| {
                    if empty {
                        let _ = kit::empty_state_scaled(ui, &monster, body_k);
                    } else if let Some(st) = self.chats.get_mut(&sess) {
                        kit::chat_history_sized(
                            ui,
                            &format!("visitor-{sess}"),
                            st,
                            avatar.as_ref(),
                            self.thinking,
                            kit::SP3,
                            kit::T_BODY * body_k,
                            24.0 * body_k,
                        );
                    }
                });
            });

        // ④ 抽屉打开时：主区压暗（全屏 scrim，顺带吃掉误触主区的点击）。
        if self.drawer_anim > 0.001 {
            if kit::scrim(ctx, self.drawer_anim) {
                self.close_drawer(ctx);
            }
        }

        // ⑤ 左侧滑出抽屉（设置从左上圆形按钮滑出）：宽度 400 上限。
        if self.drawer_anim > 0.001 {
            let w = kit::DRAWER_W.min(screen.width() - kit::SP5);
            let x = screen.left() - w + w * self.drawer_anim;
            egui::Area::new(egui::Id::new("settings-drawer"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, screen.top()))
                .show(ctx, |ui| {
                    kit::drawer_frame_left().show(ui, |ui| {
                        ui.set_width(w - kit::SP4 * 2.0);
                        ui.set_min_height(screen.height() - kit::SP4 * 2.0);
                        self.drawer(ui);
                    });
                });
        }
        // 抽屉画完了：Tab 的焦点在这里结算（只能在抽屉内循环）。
        if self.drawer_open {
            self.drawer_tab_trap(ctx);
        } else {
            self.release_drawer_focus(ctx);
        }

        // ⑥ 退出确认层：要管理员密码（后台配置），输错只提示、窗不关。
        if self.exit_open {
            self.exit_modal(ctx);
        }

        // ⑦ 首次打开引导：没有配置也没有历史时，直接用一层选小妖。
        if self.guide_open {
            self.guide(ctx);
        }
    }
}

/// 虚拟键盘上的一个方键：返回 true 表示被点了。
fn vkey(ui: &mut egui::Ui, label: &str, disabled: bool, w: f32) -> bool {
    ui.add_enabled(
        !disabled,
        egui::Button::new(RichText::new(label).size(kit::T_BODY).color(kit::C_TEAL))
            .min_size(egui::vec2(w.max(kit::H_CTRL * 0.9), kit::H_CTRL * 0.9))
            .fill(kit::C_CARD)
            .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
            .rounding(egui::Rounding::same(kit::R_XS)),
    )
    .clicked()
}

impl VisitorApp {
    /// 退出确认层：一个居中小卡，输入管理员密码 → 后台核对 → 通过才关窗。
    fn exit_modal(&mut self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let now = now_secs();
        let locked_left = self.exit_gate.locked_left(now);
        let mut submit = false;
        let mut cancel = false;
        let mut press: Option<VKey> = None;
        egui::Area::new(egui::Id::new("exit-modal"))
            .order(egui::Order::Tooltip)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.allocate_exact_size(screen.size(), egui::Sense::click());
                let card_w = (screen.width() - kit::SP6 * 2.0).min(440.0);
                // 高度按内容给足：标题 + 提示 + 掩码框 + 4 行字母 + 功能行 + 两个按钮。
                let area = egui::Rect::from_center_size(
                    screen.center(),
                    egui::vec2(card_w, (screen.height() - kit::SP6 * 2.0).min(560.0)),
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(area)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                egui::Frame::none()
                    .fill(kit::C_CARD)
                    .rounding(egui::Rounding::same(kit::R_MD))
                    .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, kit::SP1),
                        blur: 32.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(70),
                    })
                    .inner_margin(egui::Margin::symmetric(kit::SP5, kit::SP4))
                    .show(&mut child, |ui| {
                        ui.set_width(card_w - kit::SP5 * 2.0);
                        ui.label(
                            RichText::new("退出要管理员密码")
                                .size(kit::T_TITLE)
                                .strong()
                                .color(kit::C_TEAL),
                        );
                        ui.add_space(kit::SP1);
                        ui.label(
                            RichText::new("密码由管理员在后台设置，问一下店里的人即可。接实体键盘可直接敲；没有键盘就点下面的键盘输。")
                                .size(kit::T_AUX)
                                .color(kit::C_GREY),
                        );
                        ui.add_space(kit::SP2);

                        // ── 真正的密码输入框：掩码只出圆点，不回显明文 ──────
                        // 用 `TextEdit::password(true)`（而不是画一行 `mask()` 文本）：
                        //   1. 游客接实体键盘时可以直接往里敲密码；
                        //   2. 屏幕上自绘键盘改 `exit_pwd` 后写回同一个 `TextEdit`，
                        //      掩码由 egui 自己按 `PASSWORD_REPLACEMENT_CHAR = '•'` 画，
                        //      与 `kiosk::mask` 的字符一致；
                        //   3. 点框时按当前输入路拉起键盘 —— 系统路拉系统软键盘，
                        //      拉不起来当场回落内置键盘（判定失败也有内置键盘兜底）。
                        // 提示语先算出来：`singleline(&mut self.exit_pwd)` 已可变借用 self。
                        let hint = if self.builtin_input() {
                            "点下面键盘输入管理员密码"
                        } else {
                            "点这里，用系统键盘输入管理员密码"
                        };
                        let out = egui::TextEdit::singleline(&mut self.exit_pwd)
                            .id_salt("visitor-exit-input")
                            .password(true)
                            .hint_text(hint)
                            .font(egui::TextStyle::Body)
                            .margin(egui::vec2(kit::SP3, kit::SP2))
                            .char_limit(kiosk::MAX_PWD_LEN)
                            .desired_width(ui.available_width())
                            .min_size(egui::vec2(ui.available_width(), kit::H_CTRL))
                            .show(ui);
                        let resp = out.response;
                        self.exit_te_id = Some(resp.id);
                        // 游客用实体键盘/系统软键盘移动光标后，自绘键盘要跟着在光标处编辑。
                        if let Some(r) = out.cursor_range {
                            self.exit_cursor = r
                                .primary
                                .ccursor
                                .index
                                .min(self.exit_pwd.chars().count());
                        }
                        // 系统路：点框拉起系统软键盘；拉不起来 `ensure_system_keyboard`
                        // 会把 `input_path` 当场切回内置路径，下面的内置键盘继续可用。
                        if (resp.clicked() || resp.gained_focus()) && !self.builtin_input() {
                            self.ensure_system_keyboard(ui.ctx());
                        }
                        ui.label(
                            RichText::new(format!("（{} 位）", self.exit_pwd.chars().count()))
                                .size(kit::T_AUX)
                                .color(kit::C_GREY),
                        );

                        // ── 虚拟键盘：数字 / 字母 / 符号 / 退格 / 清空 / 取消 ─
                        // 后台改密码不限制字符集，所以除了字母数字，还要有一层
                        // 符号（含空格），保证后台配成任意密码都能在这儿点出来。
                        ui.add_space(kit::SP2);
                        let disabled = self.exit_busy || locked_left > 0.0;
                        let key_w = (ui.available_width() - kit::SP1 * 9.0) / 10.0;
                        let rows = if self.vk_sym {
                            kiosk::symbol_rows()
                        } else {
                            kiosk::char_rows()
                        };
                        for row in rows {
                            ui.horizontal(|ui| {
                                for k in row {
                                    if let VKey::Char(c0) = k {
                                        // 符号层不受「大写」影响。
                                        let label = if !self.vk_sym && self.vk_shift {
                                            c0.to_ascii_uppercase()
                                        } else {
                                            c0
                                        };
                                        if vkey(ui, &label.to_string(), disabled, key_w) {
                                            press = Some(k);
                                        }
                                    }
                                }
                            });
                            ui.add_space(kit::SP1);
                        }
                        ui.horizontal(|ui| {
                            let wfun = (ui.available_width() - kit::SP1 * 5.0) / 6.0;
                            if !self.vk_sym
                                && vkey(ui, if self.vk_shift { "小写" } else { "大写" }, disabled, wfun)
                            {
                                press = Some(VKey::Shift);
                            }
                            if vkey(ui, if self.vk_sym { "字母" } else { "符号" }, disabled, wfun) {
                                press = Some(VKey::Sym);
                            }
                            if vkey(ui, "空格", disabled, wfun) {
                                press = Some(VKey::Char(' '));
                            }
                            if vkey(ui, "退格", disabled, wfun) {
                                press = Some(VKey::Back);
                            }
                            if vkey(ui, "清空", disabled, wfun) {
                                press = Some(VKey::Clear);
                            }
                            if vkey(ui, "取消", false, wfun) {
                                cancel = true;
                            }
                        });

                        // ── 状态行：错误提示 / 冷却倒计时 / 已试次数 ────────
                        ui.add_space(kit::SP2);
                        if locked_left > 0.0 {
                            ui.label(
                                RichText::new(format!(
                                    "错误次数过多，已锁定，{} 秒后可再试。",
                                    locked_left.ceil() as i64
                                ))
                                .size(kit::T_AUX)
                                .color(kit::C_RED),
                            );
                        } else if !self.exit_msg.is_empty() {
                            ui.label(
                                RichText::new(&self.exit_msg)
                                    .size(kit::T_AUX)
                                    .color(kit::C_RED),
                            );
                        } else {
                            ui.label(
                                RichText::new(
                                    "输错 5 次会锁 30 秒；工作人员插上实体键盘按 ESC 可直接退出（屏幕键盘没有 ESC）。",
                                )
                                .size(kit::T_AUX)
                                .color(kit::C_GREY),
                            );
                        }

                        ui.add_space(kit::SP2);
                        let ok = self.exit_pwd.chars().count() >= 4;
                        let can = !self.exit_busy && locked_left <= 0.0 && ok;
                        let txt = if self.exit_busy { "核对中…" } else { "确定退出" };
                        if kit::primary_button(ui, txt, kit::C_TEAL).clicked() && can {
                            submit = true;
                        }
                    });
            });
        if let Some(k) = press {
            if kiosk::apply(&mut self.exit_pwd, k, &mut self.vk_shift) {
                self.exit_msg.clear();
                // 自绘键盘在末尾改文本：光标跟到末尾并写回 `TextEdit` 的 state，
                // 下一帧掩码框画出来的光标就在最后一位后面，不会跳回开头。
                self.exit_cursor = self.exit_pwd.chars().count();
                self.store_exit_cursor(ctx);
            }
        }
        if submit {
            self.start_exit_check();
        }
        if cancel {
            self.exit_open = false;
            self.exit_pwd.clear();
            self.exit_cursor = 0;
            self.exit_msg.clear();
        }
    }
}
impl VisitorApp {
    /// 首次打开引导：居中一层，三只小妖各一张卡，点哪只就用哪只开始。
    /// 这一层没有「跳过」——产品要求是「直接引导到选小妖」。
    fn guide(&mut self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let mut chosen: Option<String> = None;
        egui::Area::new(egui::Id::new("guide-layer"))
            .order(egui::Order::Tooltip)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::hover());
                // 背景压暗（比抽屉的 scrim 更深：这是全屏引导，不是侧栏）
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(90));
                let card_w = (screen.width() - kit::SP6 * 2.0).min(520.0);
                let center = screen.center();
                let area = egui::Rect::from_center_size(
                    center,
                    egui::vec2(card_w, kit::SP7 * 4.6),
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(area)
                        .layout(egui::Layout::top_down(egui::Align::Center)),
                );
                egui::Frame::none()
                    .fill(kit::C_CARD)
                    .rounding(egui::Rounding::same(kit::R_MD))
                    .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, kit::SP1),
                        blur: 32.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(60),
                    })
                    .inner_margin(egui::Margin::symmetric(kit::SP5, kit::SP5))
                    .show(&mut child, |ui| {
                        ui.set_width(card_w - kit::SP5 * 2.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("先选一只小妖")
                                    .size(kit::T_TITLE)
                                    .strong()
                                    .color(kit::C_TEAL),
                            );
                            ui.add_space(kit::SP1);
                            ui.label(
                                RichText::new("三只小妖分管不同的事，选好就能直接开聊。之后随时能在设置里换。")
                                    .size(kit::T_AUX)
                                    .color(kit::C_GREY),
                            );
                        });
                        ui.add_space(kit::SP4);
                        let row_w = ui.available_width();
                        ui.horizontal(|ui| {
                            let gap = kit::SP3;
                            let cw = (row_w - gap * 2.0) / 3.0;
                            for m in &monsters() {
                                let (r, resp) = ui.allocate_exact_size(
                                    egui::vec2(cw, kit::SP7 * 2.4),
                                    egui::Sense::click(),
                                );
                                let hovered = resp.hovered();
                                ui.painter().rect(
                                    r,
                                    kit::R_SM,
                                    if hovered { kit::C_FILL_HOVER } else { kit::C_BG },
                                    egui::Stroke::new(1.0_f32, if hovered { kit::C_TEAL } else { kit::C_LINE }),
                                );
                                let c = egui::pos2(r.center().x, r.top() + kit::H_CTRL);
                                let rad = kit::SP5 * 0.7;
                                ui.painter().circle_filled(c, rad, kit::C_IMG_BG);
                                if let Some(t) = self.assets.avatar(m.id).cloned() {
                                    kit::circle_image(ui.painter(), &t, c, rad);
                                }
                                ui.painter().text(
                                    egui::pos2(r.center().x, c.y + rad + kit::SP3),
                                    egui::Align2::CENTER_CENTER,
                                    m.name,
                                    egui::FontId::new(kit::T_BODY, egui::FontFamily::Proportional),
                                    kit::C_TEAL,
                                );
                                let role = kit::line_that_fits(
                                    ui,
                                    &format!("专管{}", m.role),
                                    egui::FontId::new(kit::T_AUX, egui::FontFamily::Proportional),
                                    cw - kit::SP2,
                                );
                                ui.painter().text(
                                    egui::pos2(r.center().x, c.y + rad + kit::SP3 + kit::SP4),
                                    egui::Align2::CENTER_CENTER,
                                    role,
                                    egui::FontId::new(kit::T_AUX, egui::FontFamily::Proportional),
                                    kit::C_GREY,
                                );
                                if hovered {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() {
                                    chosen = Some(m.id.to_string());
                                }
                                ui.add_space(gap);
                            }
                        });
                    });
            });
        if let Some(id) = chosen {
            self.finish_guide(id);
        }
    }
}

