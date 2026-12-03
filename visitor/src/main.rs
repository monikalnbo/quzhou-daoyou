//! 《三小妖上岗》游客端（导览上下文，sanguai-visitor）。
//! 只做界面与协议适配：聊天优先走后台 API；后台连不上时，自动用内嵌知识库
//! 跑同一套应用层用例（离线模式，界面小字标注）。不含任何商家 / 后台功能。
//!
//! 自检：SANXIAOYAO_SELFTEST=1 → 走 API 问一句并把结果写 /tmp/visitor_selftest.json 后退出；
//!       SANXIAOYAO_SELFTEST_OFFLINE=1 → 同上，但强制离线用例。

use eframe::egui;
use egui::RichText;
use sanguai_application::{ChatRequest, ChatResponse, SanGuaiServices, UnavailableAiGateway};
use sanguai_domain::*;
use sanguai_infrastructure::embedded::OfflineStore;
use sanguai_infrastructure::http_client::HttpBackendClient;
use sanguai_infrastructure::{load_seed, ConnConfig, LocalStore};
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
            .with_min_inner_size([940.0, 640.0])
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

#[derive(PartialEq, Clone, Copy)]
enum View {
    Chat,
    Settings,
}

struct Pending {
    resp: ChatResponse,
    offline: bool,
}

struct VisitorApp {
    assets: kit::Assets,
    store: LocalStore,
    /// 本机稳定设备标识（首次运行生成并持久化，自动发现 / 会话都靠它）
    device_id: String,
    services: Arc<SanGuaiServices>,
    seed_visitor: Vec<QaEntry>,
    view: View,
    cur: String,
    /// 最近一次切换小妖的时刻（秒）；头像台据此做 0.45 秒淡入过渡。
    switch_t: f64,
    chats: HashMap<String, kit::ChatState>,
    story_idx: HashMap<String, usize>,
    thinking: bool,
    offline_now: bool,
    /// 无头演示脚本（SANXIAOYAO_DEMO）；未设置时恒为 None，行为与原来一致。
    demo: Option<kit::DemoPlan>,
    demo_sent: bool,
    demo_switched: bool,
    demo_busy_until: f64,
    tx: Sender<Pending>,
    rx: Receiver<Pending>,
    // 设置表单
    base_url: String,
    token: String,
    conn_status: String,
}

impl VisitorApp {
    fn new(ctx: &egui::Context) -> Self {
        let store = LocalStore::open("sanguai_visitor_db");
        let conn: ConnConfig = store.get("conn").unwrap_or_default();
        let seed = load_seed();
        let mut chats: HashMap<String, kit::ChatState> = HashMap::new();
        for m in monsters() {
            let key = format!("chat:visitor:{}", m.id);
            let msgs: Vec<ChatMessage> = store.get(&key).unwrap_or_default();
            let mut st = kit::ChatState {
                msgs,
                ..Default::default()
            };
            if st.msgs.is_empty() {
                st.msgs.push(ChatMessage {
                    role: Role::Bot,
                    text: PersonaService::greeting(m.id, None),
                    tag: None,
                });
            }
            chats.insert(m.id.to_string(), st);
        }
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
        Self {
            assets: kit::Assets::load(ctx),
            store,
            device_id,
            services: offline_services(),
            seed_visitor: seed.visitor,
            view: View::Chat,
            cur: "dujiao".to_string(),
            switch_t: -1.0,
            chats,
            story_idx: HashMap::new(),
            thinking: false,
            offline_now: false,
            demo: kit::DemoPlan::from_env(),
            demo_sent: false,
            demo_switched: false,
            demo_busy_until: 0.0,
            tx,
            rx,
            base_url: conn.base_url,
            token: conn.token,
            conn_status: String::new(),
        }
    }

    fn conn(&self) -> ConnConfig {
        self.store.get("conn").unwrap_or_default()
    }

    fn save_chat(&self, monster_id: &str) {
        if let Some(st) = self.chats.get(monster_id) {
            self.store
                .put(&format!("chat:visitor:{monster_id}"), &st.msgs);
        }
    }

    fn push_bot(&mut self, monster_id: &str, text: String, tag: Option<String>) {
        if let Some(st) = self.chats.get_mut(monster_id) {
            st.msgs.push(ChatMessage {
                role: Role::Bot,
                text,
                tag,
            });
        }
        self.save_chat(monster_id);
    }

    fn do_send(&mut self, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() || self.thinking {
            return;
        }
        let mid = self.cur.clone();
        if let Some(st) = self.chats.get_mut(&mid) {
            st.msgs.push(ChatMessage {
                role: Role::User,
                text: text.clone(),
                tag: None,
            });
            st.input.clear();
            st.suggestions.clear();
        }
        self.save_chat(&mid);
        self.thinking = true;
        let conn = self.conn();
        let services = self.services.clone();
        let tx = self.tx.clone();
        // 设备标识 + 会话 id 随请求上报：后台据此复用同一段会话并累计轮数。
        let device_id = self.device_id.clone();
        let session_id: Option<String> = self.store.get(&format!("session:visitor:{mid}"));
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
            let pending = match client.chat(&req) {
                Ok(resp) => Pending { resp, offline: false },
                Err(_) => Pending {
                    resp: services.ask_visitor(&mid, &text),
                    offline: true,
                },
            };
            let _ = tx.send(pending);
        });
    }

    fn poll(&mut self) {
        while let Ok(p) = self.rx.try_recv() {
            self.thinking = false;
            self.offline_now = p.offline;
            let mid = self.cur.clone();
            // 记住服务端分配的会话 id，下一轮提问带上它延续同一段会话。
            if let Some(sid) = p.resp.session_id.as_deref().filter(|s| !s.is_empty()) {
                self.store
                    .put(&format!("session:visitor:{mid}"), &sid.to_string());
            }
            let tag = if p.offline {
                "离线模式"
            } else if p.resp.source == "ai" {
                "AI增强"
            } else {
                "本地知识库"
            };
            if let Some(st) = self.chats.get_mut(&mid) {
                st.suggestions = p.resp.suggestions.clone();
                // 契约 ChatResponse.topic / session_id：展示话题中文名与会话尾号。
                st.last_meta = Some((p.resp.topic.clone(), p.resp.session_id.clone()));
            }
            self.push_bot(&mid, p.resp.answer.clone(), Some(tag.to_string()));
        }
    }

    fn do_story(&mut self) {
        let mid = self.cur.clone();
        let idx = *self.story_idx.get(&mid).unwrap_or(&0);
        self.story_idx.insert(mid.clone(), idx + 1);
        match self.services.tell_story(&mid, idx) {
            Some(story) => self.push_bot(
                &mid,
                format!("{}\n{}", story.title, story.text),
                Some("故事".to_string()),
            ),
            None => self.push_bot(&mid, "这只小妖的故事还没写好。".to_string(), None),
        }
    }

    fn do_route(&mut self) {
        let mid = self.cur.clone();
        let text = self.services.route_card();
        self.push_bot(&mid, text, Some("打卡线".to_string()));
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
                    self.switch_t = now;
                    if let Some(st) = self.chats.get_mut(id) {
                        st.suggestions.clear();
                    }
                    self.cur = id.clone();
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

impl eframe::App for VisitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.run_demo(ctx);
        if self.thinking {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        let chat = self.view == View::Chat;

        // ① 顶部固定区：页眉 / 页签 / 小妖选择卡 / 头像台。
        //    高度只由内容决定，不随聊天消息增长；窗口再矮也不会被消息挤走。
        egui::TopBottomPanel::top("visitor-top")
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 12.0)))
            .show(ctx, |ui| {
                kit::header(
                    ui,
                    "三小妖上岗",
                    "衢州的客服，是“小妖”",
                    "游客端 · 导览上下文",
                );
                ui.horizontal(|ui| {
                    for (view, label) in [(View::Chat, "找小妖问问"), (View::Settings, "设置")] {
                        let selected = self.view == view;
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .size(14.5)
                                .color(if selected { egui::Color32::WHITE } else { kit::C_TEAL }),
                        )
                        .fill(if selected { kit::C_TEAL } else { kit::C_CARD })
                        .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                        .rounding(egui::Rounding::same(10.0));
                        if ui.add(btn).clicked() {
                            self.view = view;
                        }
                    }
                    if self.offline_now {
                        ui.label(RichText::new("当前为离线模式（后台连不上，用本地知识库回答）").size(12.5).color(kit::C_RED));
                    }
                });
                ui.add_space(12.0);
                kit::hline(ui);

                if chat {
                    let ms = monsters();
                    if let Some(picked) = kit::monster_cards(ui, &self.assets, &ms, &self.cur) {
                        if picked != self.cur {
                            // 切换小妖：记录时刻，头像台做淡入过渡，并清掉上一只的推荐问
                            self.switch_t = ui.input(|i| i.time);
                            if let Some(st) = self.chats.get_mut(&picked) {
                                st.suggestions.clear();
                            }
                            self.thinking = false;
                        }
                        self.cur = picked;
                    }
                    ui.add_space(8.0);
                    let monster = monster_by_id(&self.cur);
                    // 头像台直接落在页面米白上：只有一个圆框，外面没有卡片/底板。
                    kit::avatar_stage2(
                        ui,
                        &self.assets,
                        &monster,
                        self.thinking,
                        self.switch_t,
                        if self.offline_now { Some("离线模式") } else { None },
                    );
                }
            });

        if !chat {
            // ② 设置页：单独一块滚动区，不涉及头像台。
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if kit::conn_form(ui, &mut self.base_url, &mut self.token, &self.conn_status) {
                        let conn = ConnConfig {
                            base_url: self.base_url.trim().to_string(),
                            token: self.token.trim().to_string(),
                        };
                        self.store.put("conn", &conn);
                        self.conn_status = match HttpBackendClient::new(&conn).ping() {
                            Ok(()) => {
                                self.offline_now = false;
                                "连接成功：后台在线，聊天将走后台。".to_string()
                            }
                            Err(e) => format!("已保存，但暂时连不上：{e}（聊天时会自动切离线模式）"),
                        };
                    }
                });
            });
            return;
        }

        // ③ 底部固定区：推荐/快捷 chips + 输入行。先于 CentralPanel 声明，
        //    这样中间的消息区吃掉剩余高度。
        let cur = self.cur.clone();
        let avatar = self.assets.avatar(&cur).cloned();
        let mut action = None;
        egui::TopBottomPanel::bottom("visitor-compose")
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 10.0)))
            .show(ctx, |ui| {
                if let Some(st) = self.chats.get_mut(&cur) {
                    action = kit::chat_compose(ui, st, &self.seed_visitor, true);
                }
            });
        match action {
            Some(kit::ChatAction::Send(t)) => self.do_send(t),
            Some(kit::ChatAction::Story) => self.do_story(),
            Some(kit::ChatAction::Route) => self.do_route(),
            None => {}
        }

        // ④ 中间：聊天消息区，自己滚动，头像台始终固定在上面。
        egui::CentralPanel::default().show(ctx, |ui| {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(st) = self.chats.get_mut(&cur) {
                    kit::chat_history(
                        ui,
                        &format!("visitor-{}", cur),
                        st,
                        avatar.as_ref(),
                        self.thinking,
                        12.0,
                    );
                }
            });
        });
    }
}
