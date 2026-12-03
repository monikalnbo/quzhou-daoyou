#![cfg_attr(windows, windows_subsystem = "windows")]
//! 《三小妖上岗》客服端（人工客服上下文，sanguai-support）。
//!
//! 界面三块：
//! 1. 登录页：客服用户名 + 密码（账号体系见 `infrastructure/src/support.rs`，
//!    密码只以 PBKDF2 哈希落内存，登录走 `POST /v1/support/login` 拿客服 token）；
//! 2. 待接待列表：`GET /v1/support/pending`，按等待时长倒序，含游客匿名标识、
//!    等待时长、最近一条消息摘要、来源商家；
//! 3. 会话详情 + 回复框：`GET /v1/support/{id}` 读，`POST /v1/support/{id}/reply` 写，
//!    顶部有会话状态标识（waiting_human / human / closed）。
//!
//! 与商家端的权限隔离：客服 token 只放 `X-Support-Token` 头，走 `/v1/support/*`
//! 管理路由；商家端口令（`X-App-Token`）仍然照发，但拿不到客服权限。
//! 密码、token 一律不进日志（日志只记「成功/失败」与用户名）。

use eframe::egui;
use egui::RichText;
use sanguai_infrastructure::http_client::SupportClient;
use sanguai_infrastructure::prefs::{self, Prefs};
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::telemetry::event::*;
use sanguai_infrastructure::{applog, ConnConfig, LocalStore};
use sanguai_ui as kit;

use sanguai_infrastructure::api_contract::{
    SupportConversationView, SupportPendingItem, SupportSessionView,
};

const AUTO_REFRESH: std::time::Duration = std::time::Duration::from_secs(2);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 日志自检（CI 用）：只落文件，不开窗口。
    if std::env::var("SANXIAOYAO_LOG_SELFTEST").as_deref() == Ok("1") {
        applog::init("support", env!("CARGO_PKG_VERSION"));
        applog::log_startup("support", env!("CARGO_PKG_VERSION"));
        applog::self_test();
    }
    applog::init("support", env!("CARGO_PKG_VERSION"));
    applog::install_panic_hook("客服端");
    applog::log_startup("support", env!("CARGO_PKG_VERSION"));

    // 埋点（旁路）：本地事件日志永远可用；是否上报由设置文件决定（默认关）。
    let tel = telemetry::init("support", env!("CARGO_PKG_VERSION"));
    let (tel_prefs, _) = prefs::load("support");
    let tel_conn: ConnConfig = LocalStore::open("sanguai_support_db")
        .get("conn")
        .unwrap_or_default();
    tel.set_upload(
        tel_prefs.telemetry_enabled,
        &tel_conn.base_url,
        &tel_conn.token,
    );
    applog::info(
        "埋点",
        format!(
            "事件日志目录={} 上报={} 匿名标识={}",
            telemetry::sink::default_dir().display(),
            if tel_prefs.telemetry_enabled {
                "开"
            } else {
                "关（只落本地）"
            },
            tel.pseudo_id()
        ),
    );
    telemetry::track(EventProps::AppStart(AppStartProps {
        site: "support".to_string(),
    }));

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([940.0, 640.0])
            .with_title("三小妖上岗 · 客服端"),
        ..Default::default()
    };
    let result = eframe::run_native(
        "三小妖上岗 · 客服端",
        options,
        Box::new(move |cc| {
            kit::setup_fonts(&cc.egui_ctx);
            kit::setup_style(&cc.egui_ctx);
            Ok(Box::new(SupportApp::new()))
        }),
    );
    if let Some(t) = telemetry::global() {
        telemetry::track(EventProps::AppExit(AppExitProps {
            site: "support".to_string(),
            uptime_ms: t.uptime_ms(),
        }));
    }
    telemetry::shutdown();
    result.map_err(|e| -> Box<dyn std::error::Error> { format!("窗口运行失败：{e}").into() })
}

struct SupportApp {
    store: LocalStore,
    prefs: Prefs,
    // 连接
    base_url: String,
    app_token: String,
    conn_status: String,
    // 登录
    username: String,
    password: String,
    login_status: String,
    /// 客服 token（只在内存里；进程退出即失效，重新登录即可）。
    support_token: String,
    display_name: String,
    // 待接待
    pending: Vec<SupportPendingItem>,
    mine: Vec<SupportSessionView>,
    list_status: String,
    last_refresh: Option<std::time::Instant>,
    // 会话
    selected: Option<String>,
    conv: Option<SupportConversationView>,
    conv_status: String,
    reply_text: String,
}

impl SupportApp {
    fn new() -> Self {
        let store = LocalStore::open("sanguai_support_db");
        applog::info("配置", "本地存储已打开：sanguai_support_db");
        let conn: ConnConfig = store.get("conn").unwrap_or_default();
        applog::info(
            "配置",
            format!(
                "连接配置：后台 {}，token {}",
                conn.base_url,
                applog::mask(&conn.token)
            ),
        );
        let (pf, _) = prefs::load("support");
        Self {
            store,
            prefs: pf,
            base_url: conn.base_url,
            app_token: conn.token,
            conn_status: String::new(),
            username: String::new(),
            password: String::new(),
            login_status: String::new(),
            support_token: String::new(),
            display_name: String::new(),
            pending: Vec::new(),
            mine: Vec::new(),
            list_status: String::new(),
            last_refresh: None,
            selected: None,
            conv: None,
            conv_status: String::new(),
            reply_text: String::new(),
        }
    }

    fn client(&self) -> SupportClient {
        let conn = ConnConfig {
            base_url: self.base_url.trim().to_string(),
            token: self.app_token.trim().to_string(),
        };
        SupportClient::new(&conn).with_support_token(self.support_token.clone())
    }

    fn logged_in(&self) -> bool {
        !self.support_token.is_empty()
    }

    fn do_login(&mut self) {
        let user = self.username.trim().to_string();
        if user.is_empty() || self.password.is_empty() {
            self.login_status = "用户名和密码都要填。".to_string();
            return;
        }
        // 注：后端收到手输密码后明文不落任何地方（只在请求体里出现一次），
        // SupportStore 只比对 PBKDF2 哈希；这里的 password 字段用完立刻清空。
        match self.client().login(&user, &self.password) {
            Ok(r) => {
                self.support_token = r.token;
                self.display_name = r.display_name;
                self.login_status.clear();
                // 密码用完立刻清掉，不留在界面状态里。
                // 登录成功由 SupportStore::login 统一记一条（含用户名），这里不再重复记。
                self.password.clear();
                telemetry::track(EventProps::SupportLogin(SupportLoginProps {
                    site: "support".to_string(),
                    outcome: "ok".to_string(),
                }));
                self.refresh_lists();
            }
            Err(e) => {
                // 错误提示来自统一外壳的 message，不含密码 / 哈希。
                self.login_status = format!("登录失败：{e}");
                applog::warn("客服", format!("登录失败：{user}"));
                telemetry::track(EventProps::SupportLogin(SupportLoginProps {
                    site: "support".to_string(),
                    outcome: "fail".to_string(),
                }));
            }
        }
    }

    fn logout(&mut self) {
        self.support_token.clear();
        self.display_name.clear();
        self.pending.clear();
        self.mine.clear();
        self.selected = None;
        self.conv = None;
        self.reply_text.clear();
        self.list_status.clear();
        self.conv_status.clear();
    }

    fn refresh_lists(&mut self) {
        self.last_refresh = Some(std::time::Instant::now());
        if !self.logged_in() {
            return;
        }
        let c = self.client();
        match c.pending() {
            Ok(v) => {
                self.pending = v;
                self.list_status.clear();
            }
            Err(e) => self.list_status = format!("待接待列表刷新失败：{e}"),
        }
        match c.mine() {
            Ok(v) => self.mine = v,
            Err(e) => self.list_status = format!("我的会话刷新失败：{e}"),
        }
    }

    fn refresh_conv(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        match self.client().conversation(&id) {
            Ok(v) => {
                self.conv = Some(v);
                self.conv_status.clear();
            }
            Err(e) => self.conv_status = format!("会话加载失败：{e}"),
        }
    }

    fn claim(&mut self, id: &str) {
        match self.client().claim(id) {
            Ok(v) => {
                applog::info("客服", format!("接单成功：{id}"));
                self.selected = Some(v.session_id.clone());
                self.reply_text.clear();
                self.refresh_lists();
                self.refresh_conv();
            }
            Err(e) => {
                // 典型的：HANDOFF_ALREADY_CLAIMED（被别人抢走）→ 直接说清楚。
                self.list_status = format!("接单失败：{e}");
                self.refresh_lists();
            }
        }
    }

    fn send_reply(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let text = self.reply_text.trim().to_string();
        if text.is_empty() {
            return;
        }
        match self.client().reply(&id, &text) {
            Ok(_) => {
                let ts = now_ms();
                // 漏斗串联：顶层 session_id 用客服正在回复的那个会话 id，
                // 与游客端转人工记的事件同一个值。
                telemetry::track_in_session(
                    EventProps::SupportReplySent(SupportReplySentProps {
                        session_id: id.clone(),
                        length: text.chars().count() as u64,
                        ts,
                    }),
                    &id,
                    ts,
                );
                self.reply_text.clear();
                self.conv_status.clear();
                self.refresh_conv();
                self.refresh_lists();
            }
            Err(e) => self.conv_status = format!("回复失败：{e}"),
        }
    }

    fn close_session(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        match self.client().close(&id) {
            Ok(_) => {
                applog::info("客服", format!("结束会话：{id}"));
                self.refresh_conv();
                self.refresh_lists();
            }
            Err(e) => self.conv_status = format!("结束会话失败：{e}"),
        }
    }
}

impl eframe::App for SupportApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 登录后每 2 秒自动刷新列表与会话（坐席要看到新进来的会话）。
        if self.logged_in() {
            let due = self
                .last_refresh
                .map(|t| t.elapsed() >= AUTO_REFRESH)
                .unwrap_or(true);
            if due {
                self.refresh_lists();
                if self.selected.is_some() {
                    self.refresh_conv();
                }
            }
            ctx.request_repaint_after(AUTO_REFRESH);
        }

        egui::TopBottomPanel::top("support-top")
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(24.0, 12.0)),
            )
            .show(ctx, |ui| {
                let right = if self.logged_in() {
                    format!("坐席：{}", self.display_name)
                } else {
                    "未登录".to_string()
                };
                kit::header(ui, "三小妖上岗 · 客服端", "人工客服坐席", &right);
                ui.horizontal(|ui| {
                    if self.logged_in() && kit::ghost_button(ui, "退出登录").clicked() {
                        self.logout();
                    }
                    // 埋点上报开关（默认关），落在 %APPDATA%\SanXiaoYao\support.json。
                    let mut tel = self.prefs.telemetry_enabled;
                    if ui
                        .checkbox(&mut tel, "上传匿名使用数据")
                        .on_hover_text("只上传次数 / 时长 / 报错类别，不含聊天原文与密码")
                        .changed()
                    {
                        self.prefs.telemetry_enabled = tel;
                        match prefs::save("support", &self.prefs) {
                            Ok(p) => applog::info("配置", format!("设置已保存 {}", p.display())),
                            Err(e) => applog::warn("配置", format!("设置保存失败：{e}")),
                        }
                        if let Some(t) = telemetry::global() {
                            let conn = ConnConfig {
                                base_url: self.base_url.trim().to_string(),
                                token: self.app_token.trim().to_string(),
                            };
                            t.set_upload(tel, &conn.base_url, &conn.token);
                        }
                    }
                });
                ui.add_space(8.0);
                kit::hline(ui);
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            if !self.logged_in() {
                self.view_login(ui);
                return;
            }
            self.view_desk(ui);
        });
    }
}

impl SupportApp {
    fn view_login(&mut self, ui: &mut egui::Ui) {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(460.0);
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("客服登录")
                        .size(19.0)
                        .strong()
                        .color(kit::C_TEAL),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("客服账号与商家账号权限隔离：登录后只能看到待接待会话，看不到别家店铺的问答与数据。")
                        .size(13.0)
                        .color(kit::C_GREY),
                );
                ui.add_space(12.0);

                kit::form_label(ui, "客服用户名");
                kit::form_input(ui, &mut self.username, "如 kefu", 300.0);
                ui.add_space(8.0);
                kit::form_label(ui, "密码");
                ui.add(
                    egui::TextEdit::singleline(&mut self.password)
                        .password(true)
                        .desired_width(300.0)
                        .hint_text("登录密码"),
                );
                ui.add_space(12.0);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if kit::primary_button(ui, "登录", kit::C_TEAL).clicked() || enter {
                    self.do_login();
                }
                if !self.login_status.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(&self.login_status)
                            .size(13.0)
                            .color(kit::C_RED),
                    );
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new("演示账号：kefu / sanxiao123（密码只在内存里做哈希校验，不落库、不进日志）")
                        .size(12.0)
                        .color(kit::C_GREY),
                );
            });

            ui.add_space(16.0);
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("后台连接").size(15.0).strong());
                ui.add_space(6.0);
                if kit::conn_form(
                    ui,
                    &mut self.base_url,
                    &mut self.app_token,
                    &self.conn_status,
                ) {
                    let conn = ConnConfig {
                        base_url: self.base_url.trim().to_string(),
                        token: self.app_token.trim().to_string(),
                    };
                    self.store.put("conn", &conn);
                    self.conn_status = "连接配置已保存。".to_string();
                    applog::info(
                        "配置",
                        format!(
                            "保存连接配置：{}，token {}",
                            conn.base_url,
                            applog::mask(&conn.token)
                        ),
                    );
                }
            });
        });
    }

    fn view_desk(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.horizontal_top(|ui| {
            // ---------- 左：待接待 / 我的会话 ----------
            ui.vertical(|ui| {
                ui.set_width(360.0);
                egui::ScrollArea::vertical()
                    .id_salt("support-list-scroll")
                    .max_height(ui.available_height() - 8.0)
                    .show(ui, |ui| {
                        kit::card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("待接待").size(16.0).strong());
                                ui.label(
                                    RichText::new(format!("({})", self.pending.len()))
                                        .size(13.0)
                                        .color(kit::C_GOLD),
                                );
                                if kit::mini_button(ui, "刷新").clicked() {
                                    self.refresh_lists();
                                }
                            });
                            if !self.list_status.is_empty() {
                                ui.label(
                                    RichText::new(&self.list_status)
                                        .size(12.5)
                                        .color(kit::C_RED),
                                );
                            }
                            ui.add_space(6.0);
                            if self.pending.is_empty() {
                                ui.label(
                                    RichText::new("现在没人排队。有游客点「转人工」就会出现在这里。")
                                        .size(13.0)
                                        .color(kit::C_GREY),
                                );
                            }
                            let mut claim_id: Option<String> = None;
                            let mut pick_id: Option<String> = None;
                            for it in &self.pending {
                                let selected = self.selected.as_deref() == Some(&it.session_id);
                                let frame = egui::Frame::none()
                                    .fill(if selected {
                                        kit::C_TEAL_SOFT
                                    } else {
                                        kit::C_CARD
                                    })
                                    .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                                    .rounding(egui::Rounding::same(10.0))
                                    .inner_margin(egui::Margin::same(10.0));
                                frame.show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "等 {}",
                                                wait_text(it.wait_ms)
                                            ))
                                            .size(13.0)
                                            .strong()
                                            .color(kit::C_GOLD),
                                        );
                                        ui.label(
                                            RichText::new(&it.shop_name)
                                                .size(12.5)
                                                .color(kit::C_GREY),
                                        );
                                    });
                                    ui.label(
                                        RichText::new(if it.last_message_summary.is_empty() {
                                            "（游客未留言）"
                                        } else {
                                            &it.last_message_summary
                                        })
                                        .size(13.5),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "匿名标识 {} · {}",
                                            it.visitor_pseudo, it.session_id
                                        ))
                                        .size(11.5)
                                        .color(kit::C_GREY),
                                    );
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        if kit::primary_button(ui, "接单", kit::C_TEAL).clicked()
                                        {
                                            claim_id = Some(it.session_id.clone());
                                        }
                                        if kit::mini_button(ui, "查看").clicked() {
                                            pick_id = Some(it.session_id.clone());
                                        }
                                    });
                                });
                                ui.add_space(8.0);
                            }
                            if let Some(id) = claim_id {
                                self.claim(&id);
                            }
                            if let Some(id) = pick_id {
                                self.selected = Some(id);
                                self.refresh_conv();
                            }
                        });

                        ui.add_space(12.0);
                        kit::card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("我在接待").size(16.0).strong());
                            if self.mine.is_empty() {
                                ui.label(
                                    RichText::new("还没有接单。接单后会话会留在这里。")
                                        .size(13.0)
                                        .color(kit::C_GREY),
                                );
                            }
                            let mut pick_id: Option<String> = None;
                            for s in &self.mine {
                                let selected = self.selected.as_deref() == Some(&s.session_id);
                                let btn = egui::Button::new(
                                    RichText::new(format!(
                                        "{}　[{}]",
                                        s.session_id,
                                        state_label(&s.state)
                                    ))
                                    .size(13.0)
                                    .color(if selected { egui::Color32::WHITE } else { kit::C_INK }),
                                )
                                .fill(if selected { kit::C_TEAL } else { kit::C_CARD })
                                .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                                .rounding(egui::Rounding::same(8.0));
                                let bw = ui.available_width();
                                if ui.add_sized([bw, 30.0], btn).clicked() {
                                    pick_id = Some(s.session_id.clone());
                                }
                                ui.add_space(4.0);
                            }
                            if let Some(id) = pick_id {
                                self.selected = Some(id);
                                self.refresh_conv();
                            }
                        });
                    });
            });

            ui.add_space(14.0);

            // ---------- 右：会话详情 + 回复 ----------
            ui.vertical(|ui| {
                let w = ui.available_width();
                ui.set_width(w);
                self.view_conversation(ui);
            });
        });
    }

    fn view_conversation(&mut self, ui: &mut egui::Ui) {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(id) = self.selected.clone() else {
                ui.label(
                    RichText::new("左边选一个会话，这里显示对话与回复框。")
                        .size(14.0)
                        .color(kit::C_GREY),
                );
                return;
            };
            let state = self
                .conv
                .as_ref()
                .map(|c| c.state.clone())
                .unwrap_or_else(|| "unknown".to_string());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("会话 {id}")).size(16.0).strong());
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("状态：{}", state_label(&state)))
                        .size(13.0)
                        .strong()
                        .color(state_color(&state)),
                );
            });
            if let Some(c) = &self.conv {
                ui.label(
                    RichText::new(format!(
                        "商家 {} · 游客匿名标识 {} · 接单 {}",
                        c.shop_id,
                        c.visitor_pseudo,
                        c.assigned_to.clone().unwrap_or_else(|| "（未接单）".to_string())
                    ))
                    .size(12.0)
                    .color(kit::C_GREY),
                );
            }
            if !self.conv_status.is_empty() {
                ui.label(
                    RichText::new(&self.conv_status)
                        .size(12.5)
                        .color(kit::C_RED),
                );
            }
            ui.add_space(8.0);
            kit::hline(ui);
            ui.add_space(8.0);

            // 消息区：游客摘要（左）+ 客服回复（右），可区分。
            egui::ScrollArea::vertical()
                .id_salt("support-conv-scroll")
                .stick_to_bottom(true)
                .max_height((ui.available_height() - 120.0).max(160.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some(c) = &self.conv {
                        if !c.visitor_summary.is_empty() {
                            bubble(ui, "游客（摘要）", &c.visitor_summary, false);
                        }
                        for r in &c.replies {
                            bubble(ui, "我（人工客服）", &r.text, true);
                        }
                        if c.replies.is_empty() {
                            ui.label(
                                RichText::new("还没有回复。游客消息后台只保存摘要（隐私约束），可参考上方摘要作答。")
                                    .size(12.5)
                                    .color(kit::C_GREY),
                            );
                        }
                    } else {
                        ui.label(
                            RichText::new("正在加载会话…")
                                .size(13.0)
                                .color(kit::C_GREY),
                        );
                    }
                });

            ui.add_space(6.0);
            let claimable = state == "waiting_human";
            let can_type = state == "human";
            if claimable {
                if kit::primary_button(ui, "接这个会话", kit::C_TEAL).clicked() {
                    self.claim(&id);
                }
            }
            ui.horizontal(|ui| {
                let resp = ui.add_enabled(
                    can_type,
                    egui::TextEdit::multiline(&mut self.reply_text)
                        .desired_rows(2)
                        .desired_width(ui.available_width() - 190.0)
                        .hint_text(if can_type {
                            "回复游客…（Enter 发送，Shift+Enter 换行）"
                        } else if claimable {
                            "先接单才能回复"
                        } else {
                            "会话已结束，不能回复"
                        }),
                );
                let enter = resp.has_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                ui.add_space(6.0);
                if ui
                    .add_enabled(can_type, egui::Button::new("发送"))
                    .clicked()
                    || (can_type && enter)
                {
                    self.send_reply();
                }
                if ui
                    .add_enabled(state == "human", egui::Button::new("结束会话"))
                    .clicked()
                {
                    self.close_session();
                }
            });
        });
    }
}

fn bubble(ui: &mut egui::Ui, who: &str, text: &str, mine: bool) {
    let (fill, align, text_color) = if mine {
        (kit::C_TEAL, egui::Align::RIGHT, egui::Color32::WHITE)
    } else {
        (kit::C_TEAL_SOFT, egui::Align::LEFT, kit::C_INK)
    };
    let layout = egui::Layout::top_down(align);
    ui.with_layout(layout, |ui| {
        ui.set_max_width(ui.available_width() * 0.78);
        egui::Frame::none()
            .fill(fill)
            .rounding(egui::Rounding::same(10.0))
            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
            .show(ui, |ui| {
                ui.label(RichText::new(who).size(11.0).color(
                    if mine {
                        egui::Color32::from_white_alpha(190)
                    } else {
                        kit::C_GREY
                    },
                ));
                ui.label(RichText::new(text).size(14.0).color(text_color));
            });
        ui.add_space(6.0);
    });
}

fn state_label(state: &str) -> &str {
    match state {
        "bot" => "机器人",
        "waiting_human" => "排队等人工",
        "human" => "人工接待中",
        "closed" => "已结束",
        _ => "未知",
    }
}

fn state_color(state: &str) -> egui::Color32 {
    match state {
        "waiting_human" => kit::C_GOLD,
        "human" => kit::C_TEAL,
        "closed" => kit::C_GREY,
        _ => kit::C_INK,
    }
}

/// UTC 毫秒（漏斗事件的 props.ts）。
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn wait_text(ms: i64) -> String {
    let secs = (ms / 1000).max(0);
    if secs < 60 {
        format!("{secs} 秒")
    } else if secs < 3600 {
        format!("{} 分 {} 秒", secs / 60, secs % 60)
    } else {
        format!("{} 小时 {} 分", secs / 3600, (secs % 3600) / 60)
    }
}
