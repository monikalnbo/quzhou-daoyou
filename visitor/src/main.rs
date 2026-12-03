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
use sanguai_infrastructure::http_client::HttpBackendClient;
use sanguai_infrastructure::{applog, load_seed, ConnConfig, LocalStore};
use sanguai_ui as kit;
use std::collections::HashMap;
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
        match HttpBackendClient::new(&conn).chat(&ChatRequest {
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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([720.0, 600.0])
            .with_title("三小妖上岗 · 游客端"),
        ..Default::default()
    };
    eframe::run_native(
        "三小妖上岗 · 游客端",
        options,
        Box::new(move |cc| {
            kit::setup_fonts(&cc.egui_ctx);
            kit::setup_style(&cc.egui_ctx);
            Ok(Box::new(VisitorApp::new(&cc.egui_ctx)))
        }),
    )
    .map_err(|e| -> Box<dyn std::error::Error> { format!("窗口运行失败：{e}").into() })
}

struct Pending {
    resp: ChatResponse,
    offline: bool,
    sess: String,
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
    /// 窄窗口下左侧历史面板的开合。
    hist_open: bool,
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
    /// 上次落盘的偏好值，避免每帧写库。
    last_anim_on: bool,
    last_volume: f32,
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
        let cur_sess = if let Some(first) = history.first() {
            first.id.clone()
        } else {
            let id = format!("sess-{}", now_secs() as i64);
            let monster = "dujiao".to_string();
            history.push(SessionMeta { id: id.clone(), monster: monster.clone() });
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
        let cur = history
            .iter()
            .find(|m| m.id == cur_sess)
            .map(|m| m.monster.clone())
            .unwrap_or_else(|| "dujiao".to_string());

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
        let mut app = Self {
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
            hist_open: false,
            hist_anim: 0.0,
            ask_input: String::new(),
            anim_on: true,
            volume: 0.8,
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
            last_anim_on: true,
            last_volume: 0.8,
        };
        app.anim_on = app.store.get::<bool>("pref_anim").unwrap_or(true);
        app.volume = app.store.get::<f64>("pref_volume").unwrap_or(0.8) as f32;
        app.last_anim_on = app.anim_on;
        app.last_volume = app.volume;
        app.persist_history();
        app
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
        self.cur = monster;
        self.switch_t = now_secs();
        self.thinking = false;
        self.save_chat(&id);
        self.persist_history();
    }

    /// 切换小妖：优先回到这只小妖最近的会话，没有就新建一个。
    fn select_monster(&mut self, monster: String) {
        if monster == self.cur {
            return;
        }
        if let Some(meta) = self.history.iter().find(|m| m.monster == monster).cloned() {
            self.cur_sess = meta.id;
            self.cur = monster;
            self.switch_t = now_secs();
            self.thinking = false;
        } else {
            self.new_session(monster);
        }
    }

    fn clear_current(&mut self) {
        let sess = self.cur_sess.clone();
        let monster = self.cur.clone();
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
        if text.is_empty() || self.thinking {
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
            let client = HttpBackendClient::new(&conn);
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
                    Pending { resp, offline: false, sess }
                }
                Err(e) => {
                    applog::warn(
                        "对话",
                        format!("后台请求失败：{e}（{}ms），改用离线知识库", t0.elapsed().as_millis()),
                    );
                    Pending {
                        resp: services.ask_visitor(&mid, &text),
                        offline: true,
                        sess,
                    }
                }
            };
            let _ = tx.send(pending);
        });
    }

    fn poll(&mut self) {
        while let Ok(p) = self.rx.try_recv() {
            self.thinking = false;
            self.offline_now = p.offline;
            let sess = p.sess;
            // 记住服务端分配的会话 id，下一轮提问带上它延续同一段会话。
            if let Some(sid) = p.resp.session_id.as_deref().filter(|s| !s.is_empty()) {
                self.store
                    .put(&format!("session:visitor:{sess}"), &sid.to_string());
            }
            let tag = if p.offline {
                "离线模式"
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
        } else if self.offline_now {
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
        let t = first_user.unwrap_or_else(|| "新对话".to_string());
        let t: String = t.chars().take(14).collect();
        if t.chars().count() >= 14 {
            format!("{t}…")
        } else {
            t
        }
    }

    fn suggestions_for(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .seed_visitor
            .iter()
            .take(3)
            .map(|qa| qa.q.clone())
            .collect();
        if let Some(st) = self.chats.get(&self.cur_sess) {
            for s in st.suggestions.iter().take(3) {
                if !v.contains(s) {
                    v.push(s.clone());
                }
            }
        }
        v.truncate(3);
        v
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
    /// 设置抽屉内容：三组，留白 + 细分割线分区，不堆色块。
    fn drawer(&mut self, ui: &mut egui::Ui) -> Option<kit::ChatAction> {
        let mut action = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("设置").size(19.0).strong().color(kit::C_TEAL));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::ghost_button(ui, "收起").clicked() {
                    self.drawer_open = false;
                }
            });
        });
        ui.add_space(4.0);

        egui::ScrollArea::vertical()
            .id_salt("drawer-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                // ① 小妖
                kit::setting_group(ui, "小妖");
                let ms = monsters();
                for m in &ms {
                    let selected = m.id == self.cur;
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(ui.available_width(), 66.0), egui::Sense::click());
                    if resp.hovered() && !selected {
                        ui.painter().rect_filled(rect, 10.0, egui::Color32::from_rgb(0xFD, 0xFB, 0xF6));
                    }
                    let c = egui::pos2(rect.left() + 30.0, rect.center().y);
                    let r = 22.0;
                    ui.painter().circle_filled(c, r, kit::C_IMG_BG);
                    match self.assets.avatar(m.id).cloned() {
                        Some(t) => kit::circle_image(ui.painter(), &t, c, r),
                        None => {
                            ui.painter().text(
                                c,
                                egui::Align2::CENTER_CENTER,
                                m.name.chars().next().unwrap_or('妖'),
                                egui::FontId::new(r * 0.9, egui::FontFamily::Proportional),
                                kit::C_TEAL,
                            );
                        }
                    }
                    ui.painter().circle_stroke(
                        c,
                        r,
                        egui::Stroke::new(1.0_f32, kit::C_LINE),
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + 62.0, rect.top() + 22.0),
                        egui::Align2::LEFT_CENTER,
                        m.name,
                        egui::FontId::new(15.0, egui::FontFamily::Proportional),
                        kit::C_TEAL,
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + 62.0, rect.top() + 44.0),
                        egui::Align2::LEFT_CENTER,
                        format!("专管{}", m.role),
                        egui::FontId::new(12.0, egui::FontFamily::Proportional),
                        kit::C_GREY,
                    );
                    if selected {
                        ui.painter().text(
                            egui::pos2(rect.right() - 10.0, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            "当前",
                            egui::FontId::new(12.0, egui::FontFamily::Proportional),
                            kit::C_TEAL,
                        );
                    }
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.clicked() && !selected {
                        self.select_monster(m.id.to_string());
                    }
                    ui.add_space(2.0);
                }

                // ② 找小妖问问
                kit::setting_group(ui, "找小妖问问");
                ui.label(
                    RichText::new(format!("问{}点什么，发送后回到对话区。", monster_by_id(&self.cur).name))
                        .size(12.5)
                        .color(kit::C_GREY),
                );
                ui.add_space(6.0);
                let presets: Vec<String> = self
                    .seed_visitor
                    .iter()
                    .take(4)
                    .map(|qa| qa.q.clone())
                    .collect();
                for q in presets {
                    if kit::chip(ui, &q) {
                        action = Some(kit::ChatAction::Send(q));
                    }
                    ui.add_space(2.0);
                }
                ui.add_space(6.0);
                let w = ui.available_width();
                let resp = ui.add_sized(
                    [w, 38.0],
                    egui::TextEdit::singleline(&mut self.ask_input)
                        .hint_text("或者直接写你想问的…")
                        .margin(egui::vec2(10.0, 8.0)),
                );
                let mut submit = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if kit::primary_button(ui, "发送", kit::C_TEAL).clicked() {
                        submit = true;
                    }
                    if kit::ghost_button(ui, "讲个故事").clicked() {
                        action = Some(kit::ChatAction::Story);
                    }
                    if kit::ghost_button(ui, "三小妖打卡线").clicked() {
                        action = Some(kit::ChatAction::Route);
                    }
                });
                if submit && !self.ask_input.trim().is_empty() {
                    action = Some(kit::ChatAction::Send(self.ask_input.trim().to_string()));
                }

                // ③ 通用
                kit::setting_group(ui, "通用");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("音量").size(13.5).color(kit::C_INK));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Slider::new(&mut self.volume, 0.0..=1.0)
                                .show_value(false)
                                .trailing_fill(true),
                        );
                    });
                });
                ui.label(
                    RichText::new("当前版本没有语音播报，音量只记录偏好。")
                        .size(11.5)
                        .color(kit::C_GREY),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("动画").size(13.5).color(kit::C_INK));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(&mut self.anim_on, "");
                    });
                });
                ui.label(
                    RichText::new("关掉后头像台只显示静态立绘，不再播放帧动画。")
                        .size(11.5)
                        .color(kit::C_GREY),
                );
                ui.add_space(14.0);
                ui.label(RichText::new("后台连接").size(13.5).strong().color(kit::C_INK));
                ui.add_space(6.0);
                if kit::conn_form(ui, &mut self.base_url, &mut self.token, &self.conn_status) {
                    let conn = ConnConfig {
                        base_url: self.base_url.trim().to_string(),
                        token: self.token.trim().to_string(),
                    };
                    self.store.put("conn", &conn);
                    applog::info(
                        "配置",
                        format!("保存连接配置：{}，token {}", conn.base_url, applog::mask(&conn.token)),
                    );
                    self.conn_status = match HttpBackendClient::new(&conn).ping() {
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
                ui.add_space(16.0);
                ui.horizontal_wrapped(|ui| {
                    if kit::danger_button(ui, "清空当前对话", self.confirm_clear_chat) {
                        if self.confirm_clear_chat {
                            self.clear_current();
                            self.confirm_clear_chat = false;
                        } else {
                            self.confirm_clear_chat = true;
                        }
                    }
                    if kit::danger_button(ui, "清空全部历史", self.confirm_clear_all) {
                        if self.confirm_clear_all {
                            self.clear_all();
                            self.confirm_clear_all = false;
                        } else {
                            self.confirm_clear_all = true;
                        }
                    }
                });
                ui.add_space(24.0);
            });
        action
    }
}

impl eframe::App for VisitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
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
        if self.anim_on != self.last_anim_on {
            self.last_anim_on = self.anim_on;
            self.store.put("pref_anim", &self.anim_on);
        }
        if (self.volume - self.last_volume).abs() > f32::EPSILON {
            self.last_volume = self.volume;
            self.store.put("pref_volume", &(self.volume as f64));
        }

        let wide = ctx.screen_rect().width() >= 900.0;

        // ① 左侧：对话历史（宽窗口常驻；窄窗口折叠成左上角按钮）。
        if wide {
            egui::SidePanel::left("visitor-history")
                .exact_width(236.0)
                .resizable(false)
                .frame(
                    egui::Frame::none()
                        .fill(kit::C_BG)
                        .inner_margin(egui::Margin::symmetric(16.0, 16.0)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("对话历史").size(14.0).strong().color(kit::C_TEAL));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if kit::ghost_button(ui, "＋ 新对话").clicked() {
                                let m = self.cur.clone();
                                self.new_session(m);
                            }
                        });
                    });
                    ui.add_space(8.0);
                    let now = now_secs();
                    let items: Vec<(String, String, String)> = self
                        .history
                        .iter()
                        .map(|m| {
                            let title = self.sess_title(&m.id);
                            let mon = monster_by_id(&m.monster).name.to_string();
                            (m.id.clone(), title, mon)
                        })
                        .collect();
                    if let Some(id) = kit::history_list(ui, &items, &self.cur_sess, now) {
                        self.cur_sess = id.clone();
                        if let Some(meta) = self.history.iter().find(|m| m.id == id) {
                            self.cur = meta.monster.clone();
                        }
                        self.thinking = false;
                    }
                });
        }

        // ② 顶部固定：页眉 + 头像台。首页不再有「选择小妖 / 找小妖问问」入口。
        let monster = monster_by_id(&self.cur);
        egui::TopBottomPanel::top("visitor-top")
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 10.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if !wide {
                        if kit::ghost_button(ui, "☰ 历史").clicked() {
                            self.hist_open = !self.hist_open;
                        }
                        ui.add_space(6.0);
                    }
                    ui.label(RichText::new("三小妖上岗").size(20.0).strong().color(kit::C_TEAL));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.offline_now {
                            ui.label(
                                RichText::new("离线模式")
                                    .size(11.5)
                                    .color(kit::C_GREY),
                            );
                        }
                        ui.label(RichText::new("游客端 · 导览").size(12.0).color(kit::C_GREY));
                    });
                });
                ui.add_space(4.0);
                kit::avatar_stage2(
                    ui,
                    &self.assets,
                    &monster,
                    self.thinking,
                    self.anim_on,
                    self.switch_t,
                    if self.offline_now { Some("离开") } else { None },
                );
            });

        // ③ 底部固定：输入框。先声明，中间区域吃剩余高度。
        let mut action = None;
        let sess = self.cur_sess.clone();
        egui::TopBottomPanel::bottom("visitor-compose")
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 10.0)))
            .show(ctx, |ui| {
                if let Some(st) = self.chats.get_mut(&sess) {
                    action = kit::chat_compose(ui, st, &self.seed_visitor, true);
                }
            });
        match action {
            Some(kit::ChatAction::Send(t)) => {
                self.drawer_open = false;
                self.ask_input.clear();
                self.do_send(t);
            }
            Some(kit::ChatAction::Story) => {
                self.drawer_open = false;
                self.do_story()
            }
            Some(kit::ChatAction::Route) => {
                self.drawer_open = false;
                self.do_route()
            }
            None => {}
        }

        // ④ 中间：空态（放大当前小妖 + 引导语 + 建议问题）或消息流。
        let avatar = self.assets.avatar(&self.cur).cloned();
        let presence = self.presence();
        let empty = self.is_empty_chat();
        let mut from_suggestion = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 8.0)))
            .show(ctx, |ui| {
                ui.set_width(ui.available_width());
                if empty {
                    let qs = self.suggestions_for();
                    from_suggestion =
                        kit::empty_state(ui, &self.assets, &monster, presence, &qs);
                } else if let Some(st) = self.chats.get_mut(&sess) {
                    kit::card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        kit::chat_history(
                            ui,
                            &format!("visitor-{sess}"),
                            st,
                            avatar.as_ref(),
                            self.thinking,
                            12.0,
                        );
                    });
                }
            });
        if let Some(q) = from_suggestion {
            self.do_send(q);
        }

        let screen = ctx.screen_rect();

        // ⑤ 窄窗口：左上角按钮打开左侧浮层历史（不占对话宽度）。
        self.hist_anim = ctx.animate_value_with_time(
            egui::Id::new("hist-anim"),
            if self.hist_open && !wide { 1.0 } else { 0.0 },
            0.16,
        );
        if self.hist_anim > 0.001 {
            let w = 260.0_f32.min(screen.width() - 48.0);
            let x = screen.left() - w + w * self.hist_anim;
            let mut picked = None;
            let mut fresh = false;
            let now = now_secs();
            let items: Vec<(String, String, String)> = self
                .history
                .iter()
                .map(|m| {
                    let title = self.sess_title(&m.id);
                    let mon = monster_by_id(&m.monster).name.to_string();
                    (m.id.clone(), title, mon)
                })
                .collect();
            egui::Area::new(egui::Id::new("history-drawer"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, screen.top()))
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(kit::C_CARD)
                        .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                        .shadow(egui::epaint::Shadow {
                            offset: egui::vec2(4.0, 0.0),
                            blur: 18.0,
                            spread: 0.0,
                            color: egui::Color32::from_black_alpha(28),
                        })
                        .inner_margin(egui::Margin::symmetric(14.0, 14.0))
                        .show(ui, |ui| {
                            ui.set_width(w - 28.0);
                            ui.set_min_height(screen.height() - 28.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("对话历史").size(14.0).strong().color(kit::C_TEAL));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if kit::ghost_button(ui, "＋").clicked() {
                                        fresh = true;
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            picked = kit::history_list(ui, &items, &self.cur_sess, now);
                        });
                });
            if fresh {
                let m = self.cur.clone();
                self.new_session(m);
                self.hist_open = false;
            }
            if let Some(id) = picked {
                self.cur_sess = id.clone();
                if let Some(meta) = self.history.iter().find(|m| m.id == id) {
                    self.cur = meta.monster.clone();
                }
                self.thinking = false;
                self.hist_open = false;
            }
        }

        // ⑥ 右下角常驻设置按钮 + 右侧滑出抽屉。
        egui::Area::new(egui::Id::new("settings-fab"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(screen.right() - 68.0, screen.bottom() - 68.0))
            .show(ctx, |ui| {
                if kit::settings_fab(ui, self.drawer_open) {
                    self.drawer_open = !self.drawer_open;
                    self.confirm_clear_chat = false;
                    self.confirm_clear_all = false;
                }
            });

        if self.drawer_anim > 0.001 {
            let w = 380.0_f32.min(screen.width() - 24.0);
            let x = screen.right() - w * self.drawer_anim;
            let mut drawer_action = None;
            egui::Area::new(egui::Id::new("settings-drawer"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, screen.top()))
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(kit::C_CARD)
                        .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                        .shadow(egui::epaint::Shadow {
                            offset: egui::vec2(-4.0, 0.0),
                            blur: 18.0,
                            spread: 0.0,
                            color: egui::Color32::from_black_alpha(28),
                        })
                        .inner_margin(egui::Margin::symmetric(20.0, 16.0))
                        .show(ui, |ui| {
                            ui.set_width(w - 40.0);
                            ui.set_min_height(screen.height() - 32.0);
                            drawer_action = self.drawer(ui);
                        });
                });
            match drawer_action {
                Some(kit::ChatAction::Send(t)) => {
                    self.drawer_open = false;
                    self.ask_input.clear();
                    self.do_send(t);
                }
                Some(kit::ChatAction::Story) => {
                    self.drawer_open = false;
                    self.do_story()
                }
                Some(kit::ChatAction::Route) => {
                    self.drawer_open = false;
                    self.do_route()
                }
                None => {}
            }
        }
    }
}
