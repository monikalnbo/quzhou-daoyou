#![cfg_attr(windows, windows_subsystem = "windows")]
// Windows 上以 GUI 子系统链接：双击运行不弹黑色控制台窗口。
// 日志走文件（见 infrastructure/src/applog.rs），不需要控制台；
// 从已有的控制台/CI 启动时，标准输出仍会接过去。
//! 《三小妖上岗》游客端（导览上下文，sanguai-visitor）。
//! 只做界面与协议适配：聊天优先走后台 API；后台连不上时，自动用内嵌知识库
//! 跑同一套应用层用例（离线模式，界面小字标注）。不含任何商家 / 后台功能。
//!
//! 首页信息架构（本轮重构）：
//!   左：可折叠对话历史 | 顶：头像台（固定） | 中：消息流 / 空态 | 底：输入框
//!   右下角常驻齿轮 → 右侧滑出设置抽屉（小妖 / 找小妖问问 / 通用）。
//! 「选择小妖」「找小妖问问」只存在于设置抽屉，首页不再出现。
//!
//! 自检：SANXIAOYAO_SELFTEST=1 → 走 API 问一句并把结果写 /tmp/visitor_selftest.json 后退出；
//!       SANXIAOYAO_SELFTEST_OFFLINE=1 → 同上，但强制离线用例。

use eframe::egui;
use egui::RichText;
use sanguai_application::{ChatRequest, ChatResponse, SanGuaiServices, UnavailableAiGateway};
use sanguai_domain::*;
use sanguai_infrastructure::embedded::OfflineStore;
use sanguai_infrastructure::http_client::VisitorClient;
use sanguai_infrastructure::api_contract::VisitorMessagesResponse;
use sanguai_infrastructure::prefs::{self, Prefs};
use sanguai_infrastructure::telemetry::event::*;
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::{applog, load_seed, ConnConfig, LocalStore};
use sanguai_ui as kit;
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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([init_w, init_h])
            .with_min_inner_size([720.0, 600.0])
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
            // 截图脚本用：启动即展开抽屉 / 历史浮层（不影响正常使用）。
            if std::env::var("SANXIAOYAO_UI_DRAWER").as_deref() == Ok("1") {
                app.drawer_open = true;
            }
            if std::env::var("SANXIAOYAO_UI_HIST").as_deref() == Ok("1") {
                app.hist_open = true;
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
    /// 窄窗口下左侧历史浮层的开合。
    hist_open: bool,
    /// 宽窗口下左侧历史栏的开合（Ctrl+B / 栏头按钮）。
    side_open: bool,
    hist_anim: f32,
    /// 设置抽屉里的「找小妖问问」自由输入。
    ask_input: String,
    /// 通用设置。
    anim_on: bool,
    volume: f32,
    confirm_clear_chat: bool,
    confirm_clear_all: bool,
    /// 无头演示脚本（SANXIAOYAO_DEMO）；未设置时恒为 None，行为与原来一致。
    demo: Option<kit::DemoPlan>,
    demo_sent: bool,
    demo_switched: bool,
    demo_busy_until: f64,
    tx: Sender<Pending>,
    rx: Receiver<Pending>,
    // 后台连接表单
    base_url: String,
    token: String,
    conn_status: String,
    /// 「隐私与日志」里导出结果的一行提示。
    log_status: String,
    /// 隐藏的开发者开关（`SANXIAOYAO_DEV=1`）：默认关，界面上完全看不见。
    /// 打开后才出现「后台连接」与「隐私与日志」（埋点开关 / 事件日志路径）两组。
    dev_mode: bool,
    /// 上次落盘的偏好值，避免每帧写文件。
    last_anim_on: bool,
    last_volume: f32,
    last_telemetry: bool,

    // ── 本轮新增：文件配置 / 历史列表交互 / 键盘 / 离线 / 首次引导 ──────────
    /// 设置项（小妖 / 音量 / 动画 / 是否已完成首次引导），落本地配置文件。
    prefs: Prefs,
    /// 配置文件真实路径（启动时打日志，验收时直接看这一行）。
    #[allow(dead_code)]
    prefs_path: PathBuf,
    /// 历史侧栏的搜索 / 筛选 / 删除确认状态。
    hist_ui: kit::HistoryUi,
    /// 窄窗口下历史浮层自己的搜索状态（两个入口各自独立，避免互相串味）。
    hist_ui_narrow: kit::HistoryUi,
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

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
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
            hist_open: false,
            side_open: true,
            hist_anim: 0.0,
            ask_input: String::new(),
            anim_on: pf.anim,
            volume: pf.volume,
            confirm_clear_chat: false,
            confirm_clear_all: false,
            demo: kit::DemoPlan::from_env(),
            demo_sent: false,
            demo_switched: false,
            demo_busy_until: 0.0,
            tx,
            rx,
            base_url: conn.base_url,
            token: conn.token,
            conn_status: String::new(),
            log_status: String::new(),
            dev_mode: std::env::var("SANXIAOYAO_DEV").ok().as_deref() == Some("1"),
            last_anim_on: pf.anim,
            last_volume: pf.volume,
            last_telemetry: pf.telemetry_enabled,
            prefs: pf,
            prefs_path: pf_path,
            hist_ui: kit::HistoryUi::default(),
            hist_ui_narrow: kit::HistoryUi::default(),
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
        self.track_session_end("role_switch");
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
    fn track_session_end(&self, reason: &str) {
        let (rounds, duration_ms) = telemetry::global()
            .map(|t| (t.rounds(), t.uptime_ms()))
            .unwrap_or((0, 0));
        telemetry::track(EventProps::SessionEnd(SessionEndProps {
            reason: reason.to_string(),
            rounds,
            duration_ms,
        }));
    }

    fn clear_current(&mut self) {
        let sess = self.cur_sess.clone();
        let monster = self.cur.clone();
        self.track_session_end("user_clear");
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

    fn clear_all(&mut self) {
        telemetry::track(EventProps::SessionEnd(SessionEndProps {
            reason: "user_clear".to_string(),
            rounds: telemetry::global().map(|t| t.rounds()).unwrap_or(0),
            duration_ms: telemetry::global().map(|t| t.uptime_ms()).unwrap_or(0),
        }));
        for meta in &self.history {
            self.store.put(&format!("chat:visitor:{}", meta.id), &Vec::<ChatMessage>::new());
        }
        self.history.clear();
        self.chats.clear();
        let m = self.cur.clone();
        self.new_session(m);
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
        telemetry::track(EventProps::ChatSend(ChatSendProps {
            role: "visitor".to_string(),
            channel: "visitor".to_string(),
            length: text.chars().count() as u64,
            offline: false,
        }));
        // 埋点旁路：访客话里明确要人工（含「人工/真人/找老板」），
        // 访客端不知道店铺 id，这里留空，服务端收到转人工请求时会带真实 shop_id。
        if text.contains("人工") || text.contains("真人") || text.contains("找老板") {
            telemetry::track(EventProps::HandoffToHumanRequested(
                HandoffToHumanRequestedProps {
                    role: "visitor".to_string(),
                    shop_id: String::new(),
                },
            ));
        }
        self.maybe_request_human(&sess, &text);
        self.thinking = true;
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
            let pending = match client.chat(&req) {
                Ok(resp) => {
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
            let source = if p.offline {
                "local"
            } else if p.resp.source == "ai" {
                "ai"
            } else {
                "local"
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
            } else {
                "本地知识库"
            };
            if let Some(st) = self.chats.get_mut(&sess) {
                st.suggestions = p.resp.suggestions.clone();
                // 契约 ChatResponse.topic / session_id：展示话题中文名与会话尾号。
                st.last_meta = Some((p.resp.topic.clone(), p.resp.session_id.clone()));
            }
            self.push_bot(&sess, p.resp.answer.clone(), Some(tag.to_string()));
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

    /// 键盘：Ctrl+, 抽屉 / Ctrl+B 历史 / Esc 按层级关闭。
    ///
    /// 修饰键组合只在「ctrl/cmd 按下」时匹配，普通字母仍照常进入输入框；
    /// Esc 用层级栈决定关哪个（抽屉在最上、历史浮层次之），且只消化一次。
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let (comma, b, esc, tab) = ctx.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            (
                cmd && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::Comma),
                cmd && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::B),
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Tab),
            )
        });
        // 抽屉打开时的 Tab：记下方向，等抽屉画完再在抽屉内部挪焦点。
        // （egui 自己的 Tab 是按「上一帧所有控件」排序找下一个，抽屉一打开
        //  焦点会跑到主区的控件上；这里接管，保证焦点只在抽屉里循环。）
        if tab && self.drawer_open {
            self.drawer_focus_cycle = Some(ctx.input(|i| i.modifiers.shift));
        }
        if comma {
            self.toggle_drawer(ctx);
        }
        if b {
            // 宽窗口折叠/展开左侧历史栏；窄窗口控制左上角浮层。
            if ctx.screen_rect().width() >= kit::WIDE_MIN {
                self.side_open = !self.side_open;
            } else {
                self.hist_open = !self.hist_open;
            }
        }
        // ── Esc：按层级，一次只关最上面的那个；引导层必须选小妖，不响应 Esc ────
        // 层级（上→下）：设置抽屉 > 窄窗历史浮层。
        // 注意不要用两个独立 if：否则两层都开着时一次 Esc 全关掉，和「只关最上层」矛盾。
        if esc && !self.guide_open {
            if self.drawer_open {
                self.close_drawer(ctx);
            } else if self.hist_open && ctx.screen_rect().width() < kit::WIDE_MIN {
                self.hist_open = false;
            }
        }
    }


    /// 没配后台是产品默认的本地知识库模式（第 4 轮的语义），不该被当成离线锁死。
    fn input_offline(&self) -> bool {
        if self.base_url.trim().is_empty() {
            return false;
        }
        self.offline_now || !self.online
    }

    /// 打开设置时（无论是 FAB / 快捷键）统一清掉二次确认状态。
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
        self.confirm_clear_chat = false;
        self.confirm_clear_all = false;
        self.drawer_focus_cycle = None;
    }

    /// 关抽屉的唯一入口：清二次确认状态，并把焦点还给打开前的控件。
    ///
    /// 之前 Esc / 点空白 / 点收起 / 发消息四条路径各自 `drawer_open = false`，
    /// 焦点就留在了看不见的抽屉控件上。收敛到一个函数后行为一致。
    fn close_drawer(&mut self, ctx: &egui::Context) {
        self.drawer_open = false;
        self.confirm_clear_chat = false;
        self.confirm_clear_all = false;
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

    /// 会话标题：取第一条用户提问；还没问过就用小妖问候语。
    fn sess_title(&self, id: &str) -> String {
        let st = self.chats.get(id);
        let first_user = st.and_then(|s| {
            s.msgs
                .iter()
                .find(|m| matches!(m.role, Role::User))
                .map(|m| m.text.clone())
        });
        // 只做一处粗上限（40 字），真正的按宽度截断交给 `kit::line_that_fits`，
        // 避免「源码截 14 字 + 宽度再截一次」的双重省略号。
        let t = first_user.unwrap_or_else(|| "新对话".to_string());
        t.chars().take(40).collect()
    }

    /// 历史侧栏的数据投影：供 `kit::history_panel` 搜索 / 筛选 / 分组 / 删除。
    /// `date` 取会话 id 里的创建时刻，`haystack` 是该会话所有消息正文。
    fn history_items(&self) -> Vec<kit::HistItem> {
        self.history
            .iter()
            .map(|m| {
                let hay = self
                    .chats
                    .get(&m.id)
                    .map(|s| {
                        s.msgs
                            .iter()
                            .map(|msg| msg.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                kit::HistItem::new(
                    m.id.clone(),
                    self.sess_title(&m.id),
                    monster_by_id(&m.monster).name.to_string(),
                    kit::sess_secs(&m.id),
                    hay,
                )
            })
            .collect()
    }

    /// 删除一条历史：盘上消息、内存会话、元信息三处一起清。
    /// 删的是当前会话时，自动落到剩余最新的一条（没有就新建一个）。
    fn delete_session(&mut self, id: &str) {
        if self.cur_sess == id {
            self.track_session_end("user_clear");
        }
        self.store.put(&format!("chat:visitor:{id}"), &Vec::<ChatMessage>::new());
        self.store.put(&format!("session:visitor:{id}"), &String::new());
        self.chats.remove(id);
        self.history.retain(|m| m.id != id);
        if self.cur_sess == id {
            if let Some(first) = self.history.first() {
                self.cur_sess = first.id.clone();
                self.cur = first.monster.clone();
                self.switch_t = now_secs();
            } else {
                let m = self.cur.clone();
                self.new_session(m);
            }
            self.thinking = false;
        }
        self.persist_history();
        applog::info("历史", format!("已删除会话 {id}"));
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

    /// 打开一个已有会话：切当前会话 + 把头像台切到该会话的小妖。
    fn open_session(&mut self, id: String) {
        self.cur_sess = id.clone();
        if let Some(meta) = self.history.iter().find(|m| m.id == id) {
            self.cur = meta.monster.clone();
        }
        self.thinking = false;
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
    /// 设置抽屉内容：三组（小妖 / 找小妖问问 / 通用）。
    ///
    /// 收纳规则：整个抽屉只有 `drawer_frame` 这一级边框，组与组之间只用
    /// SP5 留白 + 一条 hline 分隔，**不做卡片套卡片**。
    fn drawer(&mut self, ui: &mut egui::Ui) -> Option<kit::ChatAction> {
        let mut action = None;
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

                // ── ① 小妖：一行一只，行高 H_ROW，头像 32 ─────────────────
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

                // ── ② 找小妖问问：说明 + 整行快捷问 + 输入框 + 两个次操作 ────
                //    这里也走同一个「能不能发」判断：离线 / 正回着上一条时置灰，
                //    否则抽屉里能绕过首页输入区的置灰把话发出去。
                kit::setting_group(ui, "找小妖问问", false);
                let can_ask = !self.thinking && !self.input_offline();
                ui.label(
                    RichText::new(if self.thinking {
                        format!("{} 正回着上一条，说完再问。", monster_by_id(&self.cur).name)
                    } else if self.input_offline() {
                        // 游客不该看到「后台」这种技术词。
                        "当前连不上，这里的快捷问也发不出去。".to_string()
                    } else {
                        format!("问{}点什么，发送后回到对话区。", monster_by_id(&self.cur).name)
                    })
                    .size(kit::T_AUX)
                    .color(if can_ask { kit::C_GREY } else { kit::C_GOLD }),
                );
                ui.add_space(kit::SP3);
                let presets: Vec<String> = self
                    .seed_visitor
                    .iter()
                    .take(3)
                    .map(|qa| qa.q.clone())
                    .collect();
                for q in presets {
                    // 整行快捷问：与输入框同高（H_CTRL），超宽截断成一行不换行。
                    // 抽屉本身已经是一层卡片边框，这行不再加描边——只在悬停时铺一层
                    // 淡底，避免「卡片里再套一格卡片」，也少一道视觉噪点。
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(full_w, kit::H_CTRL),
                        egui::Sense::click(),
                    );
                    // 不能发的时候不登记 Tab 停靠点：否则焦点停在一个点了没反应的
                    // 控件上，键盘用户会以为界面卡住。
                    if can_ask {
                        self.tab_stop(resp.id);
                    }
                    if resp.hovered() && can_ask {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        ui.painter().rect_filled(rect, kit::R_SM, kit::C_FILL_HOVER);
                    }
                    let label = kit::line_that_fits(
                        ui,
                        &q,
                        egui::FontId::new(kit::T_BODY, egui::FontFamily::Proportional),
                        rect.width() - kit::SP4 * 2.0,
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + kit::SP2, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::new(kit::T_BODY, egui::FontFamily::Proportional),
                        if can_ask { kit::C_INK } else { kit::C_GREY },
                    );
                    if resp.clicked() && can_ask {
                        action = Some(kit::ChatAction::Send(q));
                    }
                }
                ui.add_space(kit::SP2);
                // 「能不能发」和首页输入区完全一致：置灰 + 提示已在上面那行说明，
                // 这里把输入框和三个按钮一起禁用，点击不产生任何动作。
                ui.add_enabled_ui(can_ask, |ui| {
                    let resp = ui.add_sized(
                        [full_w, kit::H_CTRL],
                        egui::TextEdit::singleline(&mut self.ask_input)
                            .hint_text("或者直接写你想问的…")
                            .margin(egui::vec2(kit::SP3, kit::SP2)),
                    );
                    if can_ask {
                        self.tab_stop(resp.id);
                    }
                    let mut submit = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(kit::SP2);
                    let mut stop_ids = Vec::new();
                    ui.horizontal(|ui| {
                        let r = kit::primary_button(ui, "发送", kit::C_TEAL);
                        stop_ids.push(r.id);
                        if r.clicked() {
                            submit = true;
                        }
                        ui.add_space(kit::SP2);
                        let r = kit::ghost_button(ui, "讲个故事");
                        stop_ids.push(r.id);
                        if r.clicked() {
                            action = Some(kit::ChatAction::Story);
                        }
                        let r = kit::ghost_button(ui, "打卡线");
                        stop_ids.push(r.id);
                        if r.clicked() {
                            action = Some(kit::ChatAction::Route);
                        }
                    });
                    if can_ask {
                        for id in stop_ids {
                            self.tab_stop(id);
                        }
                    }
                    if submit && !self.ask_input.trim().is_empty() {
                        action = Some(kit::ChatAction::Send(self.ask_input.trim().to_string()));
                    }
                });

                // ── ③ 通用：音量 / 动画 / 后台连接 / 清空 ───────────────────
                kit::setting_group(ui, "通用", false);
                let mut vol_id = None;
                kit::setting_row(ui, "音量", |ui| {
                    let r = ui.add(
                        egui::Slider::new(&mut self.volume, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    );
                    vol_id = Some(r.id);
                });
                if let Some(id) = vol_id {
                    self.tab_stop(id);
                }
                ui.label(
                    RichText::new("当前版本没有语音播报，音量只记录偏好。")
                        .size(kit::T_AUX)
                        .color(kit::C_GREY),
                );
                ui.add_space(kit::SP3);
                let mut anim_id = None;
                kit::setting_row(ui, "动画", |ui| {
                    anim_id = Some(ui.checkbox(&mut self.anim_on, "").id);
                });
                if let Some(id) = anim_id {
                    self.tab_stop(id);
                }
                ui.label(
                    RichText::new("关掉后头像台只显示静态立绘，不再播放帧动画。")
                        .size(kit::T_AUX)
                        .color(kit::C_GREY),
                );
                // 后台连接与上面两项同属「通用」组：不再单独起一节标题，
                // 否则抽屉里会出现「通用 / 后台连接」两个同级小节，层级多一级。
                // 只有隐藏开发者开关打开时才画：正常游客看不到接口地址 / token 表单，
                // 也看不到埋点开关与日志路径。
                if self.dev_mode {
                ui.add_space(kit::SP3);
                let mut conn_ids: Vec<egui::Id> = Vec::new();
                let saved = kit::conn_form_flat_ids(
                    ui,
                    &mut self.base_url,
                    &mut self.token,
                    &self.conn_status,
                    |ids| {
                        conn_ids = ids.to_vec();
                    },
                );
                for id in conn_ids {
                    self.tab_stop(id);
                }
                if saved {
                    let conn = ConnConfig {
                        base_url: self.base_url.trim().to_string(),
                        token: self.token.trim().to_string(),
                    };
                    self.store.put("conn", &conn);
                    applog::info(
                        "配置",
                        format!("保存连接配置：{}，token {}", conn.base_url, applog::mask(&conn.token)),
                    );
                    self.conn_status = match VisitorClient::new(&conn).quick_ping() {
                        Ok(()) => {
                            self.offline_now = false;
                            applog::info("连接", "后台连接成功");
                            "连接成功：后台在线，聊天将走后台。".to_string()
                        }
                        Err(e) => {
                            applog::warn("连接", format!("后台连接失败：{e}（将用离线模式）"));
                            format!("已保存，但暂时连不上：{e}（聊天时会自动切离线模式）")
                        }
                    };
                }
                // ── ④ 隐私与日志：埋点上报开关（默认关） + 导出事件日志 ─────
                ui.add_space(kit::SP5);
                kit::hline(ui);
                ui.add_space(kit::SP1);
                kit::setting_group(ui, "隐私与日志", true);
                let mut tel_id = None;
                kit::setting_row(ui, "上传使用数据", |ui| {
                    tel_id = Some(
                        ui.checkbox(&mut self.prefs.telemetry_enabled, "")
                            .on_hover_text("匿名使用数据，留言内容不会上传")
                            .id,
                    );
                });
                if let Some(id) = tel_id {
                    self.tab_stop(id);
                }
                ui.label(
                    RichText::new(
                        "默认关闭。开启后只上传匿名计数（使用次数、耗时、报错类别），\
                         不含聊天原文、手机号、身份证和精确位置。",
                    )
                    .size(kit::T_AUX)
                    .color(kit::C_GREY),
                );
                ui.add_space(kit::SP3);
                let mut exp_id = None;
                kit::setting_row(ui, "事件日志", |ui| {
                    let r = kit::mini_button(ui, "导出");
                    exp_id = Some(r.id);
                    if r.clicked() {
                        self.log_status = match telemetry::export_copy() {
                            Ok(p) => format!("已导出到 {}", p.display()),
                            Err(e) => format!("导出失败：{e}"),
                        };
                        applog::info("埋点", &self.log_status);
                    }
                });
                if let Some(id) = exp_id {
                    self.tab_stop(id);
                }
                ui.label(
                    RichText::new(format!(
                        "事件日志目录：{}",
                        telemetry::sink::default_dir().display()
                    ))
                    .size(kit::T_AUX)
                    .color(kit::C_GREY),
                );
                if !self.log_status.is_empty() {
                    ui.label(
                        RichText::new(&self.log_status).size(kit::T_AUX).color(kit::C_GREY),
                    );
                }
                } // dev_mode：开发者开关关闭时不画连接表单与隐私日志
                ui.add_space(kit::SP5);
                kit::hline(ui);
                ui.add_space(kit::SP3);
                let mut stop_ids = Vec::new();
                ui.horizontal(|ui| {
                    let rb = kit::danger_button_resp(ui, "清空当前对话", self.confirm_clear_chat);
                    stop_ids.push(rb.id);
                    if rb.clicked() {
                        if self.confirm_clear_chat {
                            self.clear_current();
                            self.confirm_clear_chat = false;
                        } else {
                            self.confirm_clear_chat = true;
                        }
                    }
                    let rb = kit::danger_button_resp(ui, "清空全部历史", self.confirm_clear_all);
                    stop_ids.push(rb.id);
                    if rb.clicked() {
                        if self.confirm_clear_all {
                            self.clear_all();
                            self.confirm_clear_all = false;
                        } else {
                            self.confirm_clear_all = true;
                        }
                    }
                });
                ui.add_space(kit::SP5);
            });
        action
    }
}

impl eframe::App for VisitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.poll_ping(ctx);
        self.poll_quota(ctx);
        self.poll_handoff(ctx);
        self.run_demo(ctx);
        if self.thinking {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        // 抽屉滑出进度：egui 没有内置动画，用 animate_value_with_time 逐帧插值。
        let target = if self.drawer_open { 1.0 } else { 0.0 };
        self.drawer_anim = ctx.animate_value_with_time(
            egui::Id::new("drawer-anim"),
            target,
            if self.drawer_open { 0.18 } else { 0.14 },
        );
        // 通用设置改动 → 当场写配置文件（同值不重复写）。
        if self.anim_on != self.last_anim_on
            || (self.volume - self.last_volume).abs() > f32::EPSILON
            || self.prefs.telemetry_enabled != self.last_telemetry
        {
            self.save_prefs();
        }

        // ── 快捷键：Ctrl+, 设置抽屉 / Ctrl+B 历史 / Esc 分层关闭 ──
        // 都是带修饰键的组合或 Esc，不会和正常打字冲突（Ctrl+, 打不出逗号）。
        self.handle_shortcuts(ctx);

        // 宽窄断点：< WIDE_MIN(900) 时左侧历史收起成左上角「☰ 历史」浮层，正文列吃满。
        // 最窄 720（窗口 min_inner_size）时，历史栏完全不占宽度。
        let wide = ctx.screen_rect().width() >= kit::WIDE_MIN;

        // ① 左侧：对话历史（宽窗口常驻，可折叠；窄窗口折叠成左上角按钮）。
        //    exact_width 固定，resizable(false)：窄窗口下不会被压缩变形。
        if wide && self.side_open {
            egui::SidePanel::left("visitor-history")
                .exact_width(kit::HISTORY_W)
                .resizable(false)
                .frame(
                    egui::Frame::none()
                        .fill(kit::C_BG)
                        .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP4)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("对话历史").size(kit::T_BODY).strong().color(kit::C_TEAL));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // 折叠成一条窄栏：只留左上角一个按钮（Ctrl+B 同效）
                            if kit::mini_button(ui, "‹").clicked() {
                                self.side_open = false;
                            }
                            ui.add_space(kit::SP1);
                            if kit::mini_button(ui, "＋ 新对话").clicked() {
                                let m = self.cur.clone();
                                self.new_session(m);
                            }
                        });
                    });
                    ui.add_space(kit::SP2);
                    let now = now_secs();
                    let items = self.history_items();
                    let out = kit::history_panel(ui, &mut self.hist_ui, &items, &self.cur_sess, now);
                    if let Some(id) = self.hist_ui.delete.take() {
                        self.delete_session(&id);
                    }
                    if let Some(id) = out.picked {
                        self.open_session(id);
                    }
                });
        }

        // ② 顶部：页眉 + 身份行（圆头像 + 名字 + 状态一行小字）。
        let monster = monster_by_id(&self.cur);
        let presence = self.presence();
        egui::TopBottomPanel::top("visitor-top")
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP2)),
            )
            .show(ctx, |ui| {
                // 页眉与身份行走同一个限宽正文列，左边缘对齐。
                kit::page_column(ui, |ui| {
                    // 页眉行：窄窗口时高度固定成 H_SM，和宽窗口的纯文字标题同高，
                    // 避免「☰ 历史」按钮把整块往下撑、通知气泡顶到顶部。
                    ui.horizontal(|ui| {
                        if !wide || !self.side_open {
                            // 历史收起后的入口：左上角一个小按钮，不挤压头像行
                            ui.add_sized(
                                [ui.available_width().min(72.0), kit::H_SM],
                                egui::Button::new(
                                    RichText::new("☰ 历史").size(kit::T_AUX).color(kit::C_TEAL),
                                )
                                .fill(kit::C_CARD)
                                .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                                .rounding(egui::Rounding::same(kit::R_PILL)),
                            )
                            .clicked()
                            .then(|| self.hist_open = !self.hist_open);
                            ui.add_space(kit::SP2);
                        }
                        ui.label(RichText::new("三小妖上岗").size(kit::T_BODY).strong().color(kit::C_TEAL));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if self.input_offline() {
                                // 「后台」是技术词，游客只需要知道现在发不出去。
                                ui.label(RichText::new("暂时连不上").size(kit::T_AUX).color(kit::C_GOLD));
                            } else if self.offline_now {
                                // 本轮这一句是离线回答的标注（后台请求失败、走了本地知识库）
                                ui.label(RichText::new("离线模式").size(kit::T_AUX).color(kit::C_GREY));
                            }
                            // 第 22 项：剩余次数轮询展示。游客端只说「还能问几次」，
                            // 不出现套餐名、总额度、已用计数等内部信息。
                            if let Some(q) = &self.quota {
                                let (txt, color) = if q.remaining == 0 {
                                    ("今天的免费次数用完了".to_string(), kit::C_RED)
                                } else {
                                    (format!("今天还能问 {} 次", q.remaining), kit::C_GREY)
                                };
                                ui.label(RichText::new(txt).size(kit::T_AUX).color(color));
                                ui.add_space(kit::SP2);
                            }
                            ui.label(RichText::new("游客端 · 导览").size(kit::T_AUX).color(kit::C_GREY));
                        });
                    });
                    ui.add_space(kit::SP3);
                    // 头像台：小圆头像 + 名字 + 状态，全部挤在同一行（高度 H_CTRL=40）。
                    // 名字与状态并排，窄窗口不会出现「名字压在头像上」或顶部被撑高。
                    kit::avatar_header(ui, &self.assets, &monster, presence, kit::H_CTRL);
                    // 顶部与中部之间的分隔线：只用 1px 细线，不用色块/卡片
                    ui.add_space(kit::SP3);
                    kit::hline(ui);
                });
            });

        // ③ 底部：输入框。先声明，中间区域吃剩余高度。
        let mut action = None;
        let sess = self.cur_sess.clone();
        egui::TopBottomPanel::bottom("visitor-compose")
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    // 右边多留一格「设置按钮」通道，输入行和右下角圆按钮不并排挤在一起
                    .inner_margin(egui::Margin {
                        left: kit::SP4,
                        right: kit::SP4 + kit::FAB + kit::SP2,
                        top: kit::SP2,
                        bottom: kit::SP2,
                    }),
            )
            .show(ctx, |ui| {
                kit::page_column(ui, |ui| {
                    kit::hline(ui);
                    ui.add_space(kit::SP2);
                    let offline = self.input_offline();
                    // 「回复中」也算不可用：传小妖名进去，输入区置灰并写明是谁在回。
                    let busy = if self.thinking { Some(monster.name) } else { None };
                    if let Some(st) = self.chats.get_mut(&sess) {
                        action = kit::chat_compose(ui, st, &self.seed_visitor, true, offline, busy);
                    }
                });
            });
        match action {
            Some(kit::ChatAction::Send(t)) => {
                // 别把焦点还回输入框：发送后正等着回复，焦点还回去反而像「还能打」。
                self.drawer_prev_focus = None;
                self.close_drawer(ctx);
                self.ask_input.clear();
                self.do_send(t);
            }
            Some(kit::ChatAction::Story) => {
                self.drawer_prev_focus = None;
                self.close_drawer(ctx);
                self.do_story()
            }
            Some(kit::ChatAction::Route) => {
                self.drawer_prev_focus = None;
                self.close_drawer(ctx);
                self.do_route()
            }
            None => {}
        }

        // ④ 中间：消息流 / 空态。不套卡片——气泡本身就是卡片，再包一层就是
        //    「卡片里套卡片」的视觉噪音。
        let avatar = self.assets.avatar(&self.cur).cloned();
        let empty = self.is_empty_chat();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP2)),
            )
            .show(ctx, |ui| {
                kit::page_column(ui, |ui| {
                    if empty {
                        // 空态只有一句提示，不再有「建议问题」按钮（入口统一收进设置抽屉）。
                        let _ = kit::empty_state(ui, &self.assets, &monster, presence, &[]);
                    } else if let Some(st) = self.chats.get_mut(&sess) {
                        kit::chat_history(
                            ui,
                            &format!("visitor-{sess}"),
                            st,
                            avatar.as_ref(),
                            self.thinking,
                            kit::SP3,
                        );
                    }
                });
            });

        let screen = ctx.screen_rect();
        let narrow = screen.width() < kit::WIDE_MIN;

        // ⑤ 窄窗口：左上角按钮打开左侧浮层历史（不占正文宽度）。
        self.hist_anim = ctx.animate_value_with_time(
            egui::Id::new("hist-anim"),
            if self.hist_open && narrow { 1.0 } else { 0.0 },
            0.16,
        );
        if self.hist_anim > 0.001 {
            let w = kit::HISTORY_W.min(screen.width() - kit::SP7);
            let x = screen.left() - w + w * self.hist_anim;
            // 浮层当前实际占的屏幕矩形：点「它外面」的空白就收起。
            let overlay_rect = egui::Rect::from_min_size(
                egui::pos2(x, screen.top()),
                egui::vec2(w, screen.height()),
            );
            let mut picked = None;
            let mut deleted = None;
            let mut fresh = false;
            let now = now_secs();
            let items = self.history_items();
            egui::Area::new(egui::Id::new("history-drawer"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, screen.top()))
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(kit::C_CARD)
                        .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                        .shadow(egui::epaint::Shadow {
                            offset: egui::vec2(kit::SP1, 0.0),
                            blur: 24.0,
                            spread: 0.0,
                            color: egui::Color32::from_black_alpha(40),
                        })
                        .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP4))
                        .show(ui, |ui| {
                            ui.set_width(w - kit::SP4 * 2.0);
                            // 浮层是 Area，不参与 panel 布局：高度按整屏减去自身内边距算，
                            // 不能用 ui.available_height()（它已经被面板吃掉一部分）。
                            ui.set_min_height(screen.height() - kit::SP4 * 2.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("对话历史").size(kit::T_BODY).strong().color(kit::C_TEAL),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if kit::mini_button(ui, "＋").clicked() {
                                        fresh = true;
                                    }
                                });
                            });
                            ui.add_space(kit::SP2);
                            let out = kit::history_panel(
                                ui,
                                &mut self.hist_ui_narrow,
                                &items,
                                &self.cur_sess,
                                now,
                            );
                            picked = out.picked;
                            deleted = self.hist_ui_narrow.delete.take();
                        });
                });
            if fresh {
                let m = self.cur.clone();
                self.new_session(m);
                self.hist_open = false;
            }
            if let Some(id) = deleted {
                // 浮层里删完不自动收起：可能还要接着删下一条。
                self.delete_session(&id);
            }
            if let Some(id) = picked {
                self.open_session(id);
                self.hist_open = false;
            }
            // 点浮层外面的空白处收起。点左缘（浮层还在滑出、没铺满历史栏宽度）
            // 的时候也能关。
            //
            // 用「这一帧新产生的点击」而不是 `pointer.any_click()`：后者会把
            // 鼠标按下算进来，浮层刚被 ☰ 按钮打开的那一帧会拿左上角按钮的点击
            // 把自己立刻关掉。
            let profile = ctx.input(|i| i.pointer.button_clicked(egui::PointerButton::Primary));
            let pos = ctx.input(|i| i.pointer.interact_pos());
            if profile {
                if let Some(p) = pos {
                    let inside = overlay_rect.expand2(egui::vec2(kit::SP2, 0.0)).contains(p);
                    let over_fab = !narrow && p.y >= screen.bottom() - kit::FAB - kit::SP6;
                    if !inside && !over_fab {
                        self.hist_open = false;
                    }
                }
            }
        }

        // ⑥ 抽屉打开时：主区压暗（全屏 scrim，顺带吃掉误触主区的点击）。
        //    放在抽屉之前声明，保证抽屉画在它上面（Order::Foreground > Middle）。
        if self.drawer_anim > 0.001 {
            if kit::scrim(ctx, self.drawer_anim) {
                self.close_drawer(ctx);
            }
        }

        // ⑦ 右下角常驻圆形设置按钮 + 右侧滑出抽屉。
        egui::Area::new(egui::Id::new("settings-fab"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                screen.right() - kit::FAB - kit::SP4,
                screen.bottom() - kit::FAB - kit::SP4,
            ))
            .show(ctx, |ui| {
                if kit::settings_fab(ui, self.drawer_open) {
                    self.toggle_drawer(ctx);
                }
            });

        if self.drawer_anim > 0.001 {
            // 抽屉宽度：400 上限；最窄 720 时仍是 400，内容靠 ScrollArea 纵向滚动。
            let w = kit::DRAWER_W.min(screen.width() - kit::SP5);
            let x = screen.right() - w * self.drawer_anim;
            let mut drawer_action = None;
            egui::Area::new(egui::Id::new("settings-drawer"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, screen.top()))
                .show(ctx, |ui| {
                    kit::drawer_frame()
                        .show(ui, |ui| {
                            ui.set_width(w - kit::SP4 * 2.0);
                            // 抽屉内容是 ScrollArea：高度按整屏减去自身内边距给，
                            // 720px 矮窗口里也能一路滚到底，不会把「清空历史」裁掉。
                            ui.set_min_height(screen.height() - kit::SP4 * 2.0);
                            drawer_action = self.drawer(ui);
                        });
                });
            match drawer_action {
                Some(kit::ChatAction::Send(t)) => {
                    self.drawer_prev_focus = None;
                    self.close_drawer(ctx);
                    self.ask_input.clear();
                    self.do_send(t);
                }
                Some(kit::ChatAction::Story) => {
                    self.drawer_prev_focus = None;
                    self.close_drawer(ctx);
                    self.do_story()
                }
                Some(kit::ChatAction::Route) => {
                    self.drawer_prev_focus = None;
                    self.close_drawer(ctx);
                    self.do_route()
                }
                None => {}
            }
        }
        // 抽屉画完了：Tab 的焦点在这里结算（只能在抽屉内循环）。
        if self.drawer_open {
            self.drawer_tab_trap(ctx);
        } else {
            self.release_drawer_focus(ctx);
        }

        // ⑧ 首次打开引导：没有配置也没有历史时，直接用一层选小妖。
        //    选完写 guide_done=true，之后不再出现（只出现一次）。
        if self.guide_open {
            self.guide(ctx);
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
