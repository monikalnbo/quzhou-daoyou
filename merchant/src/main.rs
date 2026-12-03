#![cfg_attr(windows, windows_subsystem = "windows")]
// Windows 上以 GUI 子系统链接：双击运行不弹黑色控制台窗口。
// 日志走文件（见 infrastructure/src/applog.rs），不需要控制台；
// 从已有的控制台/CI 启动时，标准输出仍会接过去。
//! 《三小妖上岗》商家端（商家上下文，sanguai-merchant）。
//! 只做界面与协议适配：本店客服聊天、雇小妖注册、本店问答管理、本店统计，
//! 全部走后台 API 且只以本店 shop_id 访问——看不到其他商家的数据
//! （店铺列表接口只返回公开摘要，不含别家问答）。

use eframe::egui;
use egui::RichText;
use sanguai_application::{ChatRequest, ChatResponse, RegisterShopRequest, StatsToday};
use sanguai_domain::*;
use sanguai_infrastructure::api_contract::VisitorQuotaView;
use sanguai_infrastructure::http_client::{HttpBackendClient, VisitorClient};
use sanguai_infrastructure::prefs::{self, Prefs};
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::telemetry::event::*;
use sanguai_infrastructure::{applog, ConnConfig, LocalStore};
use sanguai_ui as kit;
use std::sync::mpsc::{Receiver, Sender};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 日志自检（CI 用）：只落文件，不开窗口。
    if std::env::var("SANXIAOYAO_LOG_SELFTEST").as_deref() == Ok("1") {
        applog::init("merchant", env!("CARGO_PKG_VERSION"));
        applog::log_startup("merchant", env!("CARGO_PKG_VERSION"));
        applog::self_test();
    }
    applog::init("merchant", env!("CARGO_PKG_VERSION"));
    applog::install_panic_hook("商家端");
    applog::log_startup("merchant", env!("CARGO_PKG_VERSION"));
    // 埋点（旁路）：本地事件日志永远可用；是否上报由设置文件决定（默认关）。
    let tel = telemetry::init("merchant", env!("CARGO_PKG_VERSION"));
    let (tel_prefs, _) = prefs::load("merchant");
    let tel_conn: ConnConfig = LocalStore::open("sanguai_merchant_db")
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
        site: "merchant".to_string(),
    }));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([940.0, 640.0])
            .with_title("三小妖上岗 · 商家端"),
        ..Default::default()
    };
    let result = eframe::run_native(
        "三小妖上岗 · 商家端",
        options,
        Box::new(move |cc| {
            kit::setup_fonts(&cc.egui_ctx);
            kit::setup_style(&cc.egui_ctx);
            Ok(Box::new(MerchantApp::new(&cc.egui_ctx)))
        }),
    );
    if let Some(t) = telemetry::global() {
        telemetry::track(EventProps::AppExit(AppExitProps {
            site: "merchant".to_string(),
            uptime_ms: t.uptime_ms(),
        }));
    }
    telemetry::shutdown();
    result.map_err(|e| -> Box<dyn std::error::Error> { format!("窗口运行失败：{e}").into() })
}

#[derive(PartialEq, Clone, Copy)]
enum View {
    Chat,
    Register,
    Qa,
    Stats,
    Settings,
}

struct MerchantApp {
    assets: kit::Assets,
    store: LocalStore,
    view: View,
    // 连接
    base_url: String,
    token: String,
    conn_status: String,
    // 绑定
    bound: Option<String>,
    shops_cache: Vec<ShopSummary>,
    shops_status: String,
    // 本店数据
    shop_full: Option<Shop>,
    shop_loaded_for: Option<String>,
    shop_error: String,
    // 聊天
    chat: kit::ChatState,
    thinking: bool,
    tx: Sender<ChatResponse>,
    rx: Receiver<ChatResponse>,
    /// 发问成功后置位：下一次界面刷新时自动重取今日统计，不用重启进程
    refresh_stats: bool,
    // 注册表单
    reg_name: String,
    reg_type: String,
    reg_monster: String,
    reg_phone: String,
    reg_q: [String; 5],
    reg_status: String,
    // 问答管理表单
    qa_q: String,
    qa_k: String,
    qa_a: String,
    qa_editing: Option<usize>,
    qa_status: String,
    // 统计
    stats: Option<StatsToday>,
    stats_status: String,
    /// 契约 §8：按店铺/时间窗/主题三合一聚合（GET /api/report/aggregate）
    weekly: Option<WeeklyAggregate>,
    /// 埋点上报开关（默认关，落在用户配置目录）。
    prefs: Prefs,
    // 套餐额度（第 22 项）：服务端算好，这里只轮询展示剩余次数。
    quota: Option<VisitorQuotaView>,
    quota_rx: Receiver<VisitorQuotaView>,
    quota_tx: Sender<VisitorQuotaView>,
    next_quota_poll: std::time::Instant,
    /// 上次看到的额度：用尽那一刻只发一次 quota_exhausted，不刷屏。
    last_quota_remaining: Option<u64>,
}

impl MerchantApp {
    fn new(ctx: &egui::Context) -> Self {
        let store = LocalStore::open("sanguai_merchant_db");
        applog::info("配置", "本地存储已打开：sanguai_merchant_db");
        let conn: ConnConfig = store.get("conn").unwrap_or_default();
        applog::info(
            "配置",
            format!(
                "连接配置：后台 {}，token {}",
                conn.base_url,
                applog::mask(&conn.token)
            ),
        );
        let bound: Option<String> = store.get("bound_shop");
        let mut chat = kit::ChatState::default();
        if let Some(id) = &bound {
            chat.msgs = store.get(&format!("chat:shop:{id}")).unwrap_or_default();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (quota_tx, quota_rx) = std::sync::mpsc::channel();
        let (pf, _) = prefs::load("merchant");
        Self {
            assets: kit::Assets::load(ctx),
            store,
            view: View::Chat,
            base_url: conn.base_url,
            token: conn.token,
            conn_status: String::new(),
            bound,
            shops_cache: Vec::new(),
            shops_status: String::new(),
            shop_full: None,
            shop_loaded_for: None,
            shop_error: String::new(),
            chat,
            thinking: false,
            tx,
            rx,
            refresh_stats: false,
            reg_name: String::new(),
            reg_type: String::new(),
            reg_monster: "baibu".to_string(),
            reg_phone: String::new(),
            reg_q: Default::default(),
            reg_status: String::new(),
            qa_q: String::new(),
            qa_k: String::new(),
            qa_a: String::new(),
            qa_editing: None,
            qa_status: String::new(),
            stats: None,
            stats_status: String::new(),
            weekly: None,
            prefs: pf,
            quota: None,
            quota_rx,
            quota_tx,
            next_quota_poll: std::time::Instant::now(),
            last_quota_remaining: None,
        }
    }

    fn client(&self) -> HttpBackendClient {
        let conn: ConnConfig = self.store.get("conn").unwrap_or_default();
        HttpBackendClient::new(&conn)
    }

    fn bind(&mut self, id: &str) {
        self.bound = Some(id.to_string());
        self.store.put("bound_shop", &id.to_string());
        self.shop_full = None;
        self.shop_loaded_for = None;
        self.shop_error.clear();
        self.chat.msgs = self
            .store
            .get(&format!("chat:shop:{id}"))
            .unwrap_or_default();
        self.chat.suggestions.clear();
        self.stats = None;
        self.weekly = None;
    }

    fn ensure_shop_loaded(&mut self) {
        let Some(id) = self.bound.clone() else {
            return;
        };
        if self.shop_loaded_for.as_deref() == Some(id.as_str()) {
            return;
        }
        self.shop_loaded_for = Some(id.clone());
        match self.client().shop_full(&id) {
            Ok(shop) => {
                if self.chat.msgs.is_empty() {
                    self.chat.msgs.push(ChatMessage {
                        role: Role::Bot,
                        text: PersonaService::greeting(&shop.monster, Some(&shop)),
                        tag: None,
                    });
                }
                self.shop_full = Some(shop);
                self.shop_error.clear();
            }
            Err(e) => {
                self.shop_error = e;
                self.shop_full = None;
            }
        }
    }

    /// 取一次今日统计（带本店 shop_id）。成功写入 `stats`，失败只更新状态行。
    fn load_stats(&mut self) {
        match self.client().stats(self.bound.as_deref()) {
            Ok(s) => {
                self.stats = Some(s);
                self.stats_status.clear();
            }
            Err(e) => self.stats_status = format!("取统计失败：{e}"),
        }
    }

    /// 取一次周报聚合（本店 / 近 7 天）。失败只更新状态行，不清掉旧数据。
    fn load_weekly(&mut self) {
        match self.client().weekly_aggregate(self.bound.as_deref(), 7) {
            Ok(agg) => {
                self.weekly = Some(agg);
                self.stats_status.clear();
            }
            Err(e) => self.stats_status = format!("取周报失败：{e}"),
        }
    }

    /// 第 22 项：后台算额度，客户端只查询展示。15 秒一轮，后台不在线就保留上次值。
    fn poll_quota(&mut self) {
        while let Ok(q) = self.quota_rx.try_recv() {
            // 用尽：商家端记一次 quota_exhausted（不刷屏）。管理视图（套餐标识、
            // 总数/已用）只能从客服管理接口拿，这里只看游客同款的 `remaining`。
            if q.remaining == 0 && self.last_quota_remaining != Some(0) {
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
        let now = std::time::Instant::now();
        if now >= self.next_quota_poll {
            self.next_quota_poll = now + std::time::Duration::from_secs(15);
            let conn: ConnConfig = self.store.get("conn").unwrap_or_default();
            let tx = self.quota_tx.clone();
            std::thread::spawn(move || {
                // 商家端顶部只显示「今天还能问几次」这种游客同款视图，
                // 所以走 VisitorClient 的收窄接口，不碰管理视图。
                if let Ok(q) = VisitorClient::new(&conn).quota() {
                    let _ = tx.send(q);
                }
            });
        }
    }

    fn save_chat(&self) {
        if let Some(id) = self.bound.clone() {
            self.store.put(&format!("chat:shop:{id}"), &self.chat.msgs);
        }
    }

    fn do_send(&mut self, text: String) {
        let text = text.trim().to_string();
        let Some(id) = self.bound.clone() else {
            return;
        };
        if text.is_empty() || self.thinking {
            return;
        }
        self.chat.msgs.push(ChatMessage {
            role: Role::User,
            text: text.clone(),
            tag: None,
        });
        self.chat.input.clear();
        self.chat.suggestions.clear();
        self.save_chat();
        telemetry::track(EventProps::ChatSend(ChatSendProps {
            role: "shop".to_string(),
            channel: "shop".to_string(),
            length: text.chars().count() as u64,
            offline: false,
        }));
        self.thinking = true;
        let client = self.client();
        let monster = self
            .shop_full
            .as_ref()
            .map(|s| s.monster.clone())
            .unwrap_or_else(|| "baibu".to_string());
        let tx = self.tx.clone();
        applog::info(
            "对话",
            format!("发起提问（商家端）字数={} 内容={}", text.chars().count(), text),
        );
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            let resp = client
                .chat(&ChatRequest {
                    context: "shop".to_string(),
                    shop_id: Some(id),
                    monster,
                    message: text,
                    device_id: None,
                    device_name: None,
                    session_id: None,
                })
                .map(|r| {
                    applog::info(
                        "对话",
                        format!(
                            "后台回答返回 字数={} 来源={} 用时={}ms",
                            r.answer.chars().count(),
                            r.source,
                            t0.elapsed().as_millis()
                        ),
                    );
                    telemetry::track(EventProps::ChatReplyReceived(ChatReplyReceivedProps {
                        role: "shop".to_string(),
                        source: if r.source == "ai" { "ai".to_string() } else { "local".to_string() },
                        length: r.answer.chars().count() as u64,
                        latency_ms: t0.elapsed().as_millis() as u64,
                        offline: false,
                    }));
                    r
                })
                .unwrap_or_else(|e| {
                    applog::warn("对话", format!("后台请求失败：{e}"));
                    telemetry::track(EventProps::ApiError(ApiErrorProps {
                        endpoint: "chat".to_string(),
                        method: "POST".to_string(),
                        status: 0,
                        code: 0,
                    }));
                    // 第 22 项：额度用尽（402 / 40201）单独给一句可读提示，
                    // 不再笼统说「暂时答不了」，也不冒充本地知识库回答。
                    if e.contains("40201") || e.contains("额度已用尽") {
                        return ChatResponse {
                            answer: "本套餐额度已用尽，暂时无法继续提问；升级套餐后即可恢复。".to_string(),
                            source: "quota".to_string(),
                            suggestions: Vec::new(),
                            session_id: None,
                            topic: None,
                        };
                    }
                    ChatResponse {
                        answer: format!("暂时答不了：{e}"),
                        source: "local".to_string(),
                        suggestions: Vec::new(),
                        session_id: None,
                        topic: None,
                    }
                });
            let _ = tx.send(resp);
        });
    }

    fn poll(&mut self) {
        while let Ok(resp) = self.rx.try_recv() {
            self.thinking = false;
            let tag = if resp.source == "ai" {
                "AI增强"
            } else if resp.source == "quota" {
                "额度提示"
            } else {
                "本地知识库"
            };
            self.chat.suggestions = resp.suggestions.clone();
            self.chat.last_meta = Some((resp.topic.clone(), resp.session_id.clone()));
            self.chat.msgs.push(ChatMessage {
                role: Role::Bot,
                text: resp.answer,
                tag: Some(tag.to_string()),
            });
            self.save_chat();
            // 回复收到了才算一次真实咨询：标记下次界面刷新自动重取统计。
            self.refresh_stats = true;
        }
    }
}

fn monster_name(id: &str) -> String {
    monsters()
        .into_iter()
        .find(|m| m.id == id)
        .map(|m| m.name.to_string())
        .unwrap_or_else(|| id.to_string())
}

/// UTC 毫秒（漏斗事件的 props.ts）。
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl eframe::App for MerchantApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.poll_quota();
        if self.refresh_stats && self.bound.is_some() {
            self.refresh_stats = false;
            self.load_stats();
        }
        if self.thinking {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        let chat = self.view == View::Chat;

        // ① 顶部固定区：页眉 / 页签（聊天页再加头像台），不随消息滚动。
        egui::TopBottomPanel::top("merchant-top")
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 12.0)))
            .show(ctx, |ui| {
                kit::header(ui, "三小妖上岗 · 商家端", "小妖替你守店", "商家上下文");
                // 第 22 项：剩余额度（服务端计数）。用尽时红色并给出可读提示。
                if let Some(q) = &self.quota {
                    let txt = if q.remaining == 0 {
                        "剩余次数已用完".to_string()
                    } else {
                        format!("今天还能问 {} 次", q.remaining)
                    };
                    let color = if q.remaining == 0 { kit::C_RED } else { kit::C_GREY };
                    ui.label(RichText::new(txt).size(kit::T_AUX).color(color));
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    for (view, label) in [
                        (View::Chat, "本店客服"),
                        (View::Register, "雇小妖"),
                        (View::Qa, "问答管理"),
                        (View::Stats, "本店统计"),
                        (View::Settings, "设置"),
                    ] {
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
                });
                ui.add_space(12.0);
                kit::hline(ui);
                if chat {
                    // 头像台跟页眉一起固定在顶部
                    self.view_chat(ui);
                    // 本店数据没就绪时 view_chat 会画提示，此时不显示输入区
                    if self.shop_full.is_none() {
                        return;
                    }
                }
            });

        if !chat {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    match self.view {
                        View::Settings => self.view_settings(ui),
                        View::Register => self.view_register(ui),
                        View::Qa => self.view_qa(ui),
                        View::Stats => self.view_stats(ui),
                        View::Chat => {}
                    }
                });
            });
            return;
        }

        // shop 数据没加载好时，聊天页只画顶部提示，不铺输入区。
        if self.shop_full.is_none() {
            egui::CentralPanel::default().show(ctx, |_ui| {});
            return;
        }

        // ② 底部固定区：快捷 chips + 输入行。
        egui::TopBottomPanel::bottom("merchant-compose")
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 10.0)))
            .show(ctx, |ui| self.view_chat_compose(ui));

        // ③ 中间：消息区自己滚动，头像台始终固定在顶部。
        egui::CentralPanel::default().show(ctx, |ui| {
            self.view_chat_messages(ui);
        });
    }
}

impl MerchantApp {
    fn bind_hint(&mut self, ui: &mut egui::Ui) {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("先绑定你的店铺").size(19.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            ui.label(
                RichText::new("商家端只访问本店数据。已有店铺就从下面选一家绑定；还没有就去「雇小妖」注册一家。")
                    .size(13.5)
                    .color(kit::C_GREY),
            );
            ui.add_space(12.0);
            if kit::ghost_button(ui, "刷新店铺列表").clicked() {
                match self.client().shops() {
                    Ok(list) => {
                        self.shops_cache = list;
                        self.shops_status = "已从后台取得公开店铺列表（只有店名与值班小妖）。".to_string();
                    }
                    Err(e) => self.shops_status = format!("取列表失败：{e}"),
                }
            }
            if !self.shops_status.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(&self.shops_status).size(13.0).color(kit::C_GREY));
            }
            ui.add_space(8.0);
            let cache = self.shops_cache.clone();
            for s in &cache {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}（{} · {}）", s.name, s.typ, monster_name(&s.monster))).size(14.5));
                    if kit::primary_button(ui, "绑定本店", kit::C_TEAL).clicked() {
                        self.bind(&s.id);
                    }
                });
                ui.add_space(4.0);
            }
        });
    }

    fn view_chat(&mut self, ui: &mut egui::Ui) {
        if self.bound.is_none() {
            self.bind_hint(ui);
            return;
        }
        self.ensure_shop_loaded();
        if !self.shop_error.is_empty() {
            ui.label(RichText::new(format!("本店数据加载失败：{}", self.shop_error)).color(kit::C_RED));
            if kit::ghost_button(ui, "重试").clicked() {
                self.shop_loaded_for = None;
            }
            ui.add_space(12.0);
        }
        let Some(shop) = self.shop_full.clone() else {
            ui.label(RichText::new("正在加载本店数据…").color(kit::C_GREY));
            return;
        };
        let monster = monster_by_id(&shop.monster);
        // 头像台直接落在页面米白上：只有一个圆框，外面没有卡片/底板。
        // 它和上方页眉/页签一起在 TopBottomPanel::top 里固定，不随消息滚动。
        kit::avatar_stage2(
            ui,
            &self.assets,
            &monster,
            self.thinking,
            true,
            -1.0,
            Some(&format!("{} · 值班中", shop.name)),
        );
    }

    /// 商家端聊天页的消息区（放在 CentralPanel 里自己滚动）。
    fn view_chat_messages(&mut self, ui: &mut egui::Ui) {
        let Some(shop) = self.shop_full.clone() else {
            return;
        };
        self.ensure_shop_loaded();
        // 头像台固定在顶部区；这里只负责消息流。
        let avatar = self.assets.avatar(&shop.monster).cloned();
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::chat_history(
                ui,
                &format!("shop-{}", shop.id),
                &self.chat,
                avatar.as_ref(),
                self.thinking,
                12.0,
            );
        });
    }

    /// 商家端聊天页的输入区（放在底部固定面板里）。
    fn view_chat_compose(&mut self, ui: &mut egui::Ui) {
        let Some(shop) = self.shop_full.clone() else {
            return;
        };
        if let Some(kit::ChatAction::Send(t)) =
            kit::chat_compose(ui, &mut self.chat, &shop.qa, false, false, None)
        {
            self.do_send(t);
        }
    }

    fn view_register(&mut self, ui: &mut egui::Ui) {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("雇小妖上岗").size(19.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            ui.label(
                RichText::new("填完提交到后台，小妖当场上岗。老板的问题会先生成占位答案，之后在「问答管理」里补成正式答案。")
                    .size(13.5)
                    .color(kit::C_GREY),
            );
            ui.add_space(16.0);
            let fw = ui.available_width().min(520.0);
            kit::form_label(ui, "店铺名");
            kit::form_input(ui, &mut self.reg_name, "例如：老街口胡柚铺", fw);
            kit::form_label(ui, "店铺类型");
            kit::form_input(ui, &mut self.reg_type, "例如：特产零售 / 民宿 / 餐饮", fw);
            kit::form_label(ui, "值班小妖");
            ui.horizontal(|ui| {
                for m in monsters() {
                    ui.radio_value(&mut self.reg_monster, m.id.to_string(), m.name);
                }
            });
            ui.add_space(12.0);
            kit::form_label(ui, "联系电话");
            kit::form_input(ui, &mut self.reg_phone, "占位答案里会留这个电话", fw);
            kit::form_label(ui, "老板最想被问的 5 个问题（可留空）");
            for i in 0..5 {
                kit::form_input(ui, &mut self.reg_q[i], &format!("问题 {}", i + 1), fw);
            }
            if kit::primary_button(ui, "提交注册，小妖上岗", kit::C_TEAL).clicked() {
                let req = RegisterShopRequest {
                    name: self.reg_name.clone(),
                    typ: self.reg_type.clone(),
                    monster: self.reg_monster.clone(),
                    phone: self.reg_phone.clone(),
                    questions: self.reg_q.to_vec(),
                };
                match self.client().register_shop(&req) {
                    Ok(shop) => {
                        let id = shop.id.clone();
                        self.reg_status = format!(
                            "注册成功！「{}」已上岗，编号 {id}，生成 {} 条占位问答。已自动绑定为本店。",
                            shop.name,
                            shop.qa.len()
                        );
                        self.bind(&id);
                    }
                    Err(e) => self.reg_status = format!("注册失败：{e}"),
                }
            }
            if !self.reg_status.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&self.reg_status).size(13.0).color(kit::C_TEAL));
            }
        });
    }

    fn view_qa(&mut self, ui: &mut egui::Ui) {
        if self.bound.is_none() {
            self.bind_hint(ui);
            return;
        }
        self.ensure_shop_loaded();
        let Some(shop) = self.shop_full.clone() else {
            if !self.shop_error.is_empty() {
                ui.label(RichText::new(format!("本店数据加载失败：{}", self.shop_error)).color(kit::C_RED));
                if kit::ghost_button(ui, "重试").clicked() {
                    self.shop_loaded_for = None;
                }
            } else {
                ui.label(RichText::new("正在加载本店数据…").color(kit::C_GREY));
            }
            return;
        };
        let shop_id = shop.id.clone();
        // 表单
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(if self.qa_editing.is_some() { "修改问答" } else { "新增问答" })
                    .size(19.0)
                    .strong()
                    .color(kit::C_TEAL),
            );
            ui.add_space(12.0);
            let fw = ui.available_width().min(560.0);
            kit::form_label(ui, "标准问法");
            kit::form_input(ui, &mut self.qa_q, "例如：胡柚怎么保存？", fw);
            kit::form_label(ui, "命中关键词（逗号分隔）");
            kit::form_input(ui, &mut self.qa_k, "例如：胡柚，保存，放多久", fw);
            kit::form_label(ui, "答案（事实即可，小妖负责语气）");
            ui.add_sized(
                [fw, 72.0],
                egui::TextEdit::multiline(&mut self.qa_a)
                    .hint_text("例如：阴凉通风处放两周更甜，冷藏可放一个月。")
                    .font(egui::TextStyle::Body),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if kit::primary_button(ui, if self.qa_editing.is_some() { "保存修改" } else { "添加问答" }, kit::C_TEAL).clicked() {
                    let qa = QaEntry {
                        k: self
                            .qa_k
                            .split(['，', ',', '、'])
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect(),
                        q: self.qa_q.trim().to_string(),
                        a: self.qa_a.trim().to_string(),
                    };
                    if qa.q.is_empty() || qa.a.is_empty() {
                        self.qa_status = "问法和答案都要填。".to_string();
                    } else {
                        let result = match self.qa_editing {
                            Some(idx) => self.client().update_qa(&shop_id, idx, &qa),
                            None => self.client().add_qa(&shop_id, &qa),
                        };
                        match result {
                            Ok(updated) => {
                                self.shop_full = Some(updated);
                                // 埋点旁路：商家回答访客问题（只记长度，不记原文）。
                                telemetry::track(EventProps::MerchantReplySent(
                                    MerchantReplySentProps {
                                        shop_id: shop_id.clone(),
                                        length: qa.a.chars().count() as u64,
                                        // 商家端这条是「店铺问答」编辑，不属于某一段游客会话。
                                        session_id: String::new(),
                                        ts: now_ms(),
                                    },
                                ));
                                self.qa_status = "已保存到后台，本店客服即时生效。".to_string();
                                self.qa_q.clear();
                                self.qa_k.clear();
                                self.qa_a.clear();
                                self.qa_editing = None;
                            }
                            Err(e) => self.qa_status = format!("保存失败：{e}"),
                        }
                    }
                }
                if self.qa_editing.is_some() && kit::ghost_button(ui, "取消修改").clicked() {
                    self.qa_editing = None;
                    self.qa_q.clear();
                    self.qa_k.clear();
                    self.qa_a.clear();
                }
            });
            if !self.qa_status.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&self.qa_status).size(13.0).color(kit::C_TEAL));
            }
        });
        ui.add_space(16.0);
        // 列表
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!("本店问答（{} 条）", shop.qa.len()))
                    .size(17.0)
                    .strong()
                    .color(kit::C_TEAL),
            );
            ui.add_space(8.0);
            for (i, qa) in shop.qa.iter().enumerate() {
                ui.label(RichText::new(format!("{}. {}", i + 1, qa.q)).size(15.0).strong());
                ui.label(RichText::new(&qa.a).size(13.5).color(kit::C_GREY));
                ui.horizontal(|ui| {
                    if kit::ghost_button(ui, "改这条").clicked() {
                        self.qa_editing = Some(i);
                        self.qa_q = qa.q.clone();
                        self.qa_k = qa.k.join("，");
                        self.qa_a = qa.a.clone();
                    }
                    if kit::ghost_button(ui, "删这条").clicked() {
                        match self.client().delete_qa(&shop_id, i) {
                            Ok(updated) => {
                                self.shop_full = Some(updated);
                                self.qa_status = "已删除。".to_string();
                                if self.qa_editing == Some(i) {
                                    self.qa_editing = None;
                                }
                            }
                            Err(e) => self.qa_status = format!("删除失败：{e}"),
                        }
                    }
                });
                ui.add_space(10.0);
            }
        });
    }

    fn view_stats(&mut self, ui: &mut egui::Ui) {
        if self.bound.is_none() {
            self.bind_hint(ui);
            return;
        }
        // 两个刷新入口任何时刻都同时可用：一次统计、一次周报，
        // 不再受 `stats` 是否已加载影响（旧版 stats 一旦为 Some 就只剩周报按钮）。
        // 取下限避免与后面的 `&mut self` 方法借用冲突；StatsToday 很小，克隆无压力。
        match self.stats.clone() {
            // 状态行统一显示在按钮上方（成功时为空），卡片里不再重复一遍。
            Some(s) => kit::stats_today_card(ui, &s, ""),
            None => {
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("本店今日咨询")
                            .size(19.0)
                            .strong()
                            .color(kit::C_TEAL),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("还没取过统计，点「刷新统计」从后台取本店数据。")
                            .size(13.0)
                            .color(kit::C_GREY),
                    );
                });
            }
        }
        if !self.stats_status.is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(&self.stats_status)
                    .size(13.0)
                    .color(kit::C_RED),
            );
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if kit::primary_button(ui, "刷新统计", kit::C_TEAL).clicked() {
                self.load_stats();
            }
            ui.add_space(8.0);
            if kit::primary_button(ui, "刷新周报聚合", kit::C_GOLD).clicked() {
                self.load_weekly();
            }
        });
        ui.add_space(10.0);
        match &self.weekly {
            Some(agg) => kit::weekly_report_card(ui, agg),
            None => {
                ui.label(
                    RichText::new("点「刷新周报聚合」按店铺 / 主题 / 近 7 天看。")
                        .size(13.0)
                        .color(kit::C_GREY),
                );
            }
        }
    }

    fn view_settings(&mut self, ui: &mut egui::Ui) {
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
                    applog::info("连接", "后台连接成功");
                    "连接成功：后台在线。".to_string()
                }
                Err(e) => {
                    applog::warn("连接", format!("后台连接失败：{e}"));
                    format!("已保存，但暂时连不上：{e}")
                }
            };
            // 连接变了，本店数据要重取
            self.shop_loaded_for = None;
            self.shop_full = None;
        }
        ui.add_space(16.0);
        // 隐私与日志：埋点上报开关（默认关）。改了当场落设置文件并同步给埋点门面。
        let mut tel = self.prefs.telemetry_enabled;
        let mut changed = false;
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("隐私与日志").size(16.0).strong());
            ui.add_space(8.0);
            if ui
                .checkbox(&mut tel, "上传匿名使用数据（默认关闭）")
                .on_hover_text("只上传次数 / 耗时 / 报错类别，不含聊天原文和手机号")
                .changed()
            {
                changed = true;
            }
            ui.label(
                RichText::new(format!(
                    "事件日志目录：{}",
                    telemetry::sink::default_dir().display()
                ))
                .size(12.0),
            );
        });
        if changed {
            self.prefs.telemetry_enabled = tel;
            let conn = ConnConfig {
                base_url: self.base_url.trim().to_string(),
                token: self.token.trim().to_string(),
            };
            match prefs::save("merchant", &self.prefs) {
                Ok(p) => applog::info("配置", format!("设置已保存 {}", p.display())),
                Err(e) => applog::warn("配置", format!("设置保存失败：{e}")),
            }
            if let Some(t) = telemetry::global() {
                t.set_upload(tel, &conn.base_url, &conn.token);
            }
        }
        ui.add_space(16.0);
        if let Some(id) = self.bound.clone() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("当前绑定店铺编号：{id}")).size(14.0));
                ui.add_space(8.0);
                if kit::ghost_button(ui, "解绑（换一家店）").clicked() {
                    self.bound = None;
                    self.shop_full = None;
                    self.shop_loaded_for = None;
                    self.chat.msgs.clear();
                }
            });
        }
    }
}
