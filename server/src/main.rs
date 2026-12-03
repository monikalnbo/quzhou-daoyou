#![cfg_attr(windows, windows_subsystem = "windows")]
// Windows 上以 GUI 子系统链接：双击运行不弹黑色控制台窗口。
// 日志走文件（见 infrastructure/src/applog.rs），不需要控制台；
// 从已有的控制台/CI 启动时，标准输出仍会接过去。
//! 《三小妖上岗》后台端（平台上下文，sanguai-server）。
//! 接口层职责：协议适配与界面——HTTP API 由基础设施层提供、用例由应用层编排、
//! 本文件只负责组装与管理窗口，不直接碰 sled / HTTP 细节。
//!
//! 启动方式：
//! - 双击/直接运行：API 服务（0.0.0.0:8642）+ egui 管理窗口
//! - `--headless` 或环境变量 SANGUAI_HEADLESS=1：只跑 API，无窗口

use eframe::egui;
use egui::RichText;
use sanguai_application::SanGuaiServices;
use sanguai_domain::*;
use sanguai_infrastructure::openai::{call_chat_completion, OpenAiGateway};
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::telemetry::event::*;
use sanguai_infrastructure::{applog, db_path};
use sanguai_ui as kit;
use std::sync::Arc;

fn build_services() -> (Arc<SanGuaiServices>, Arc<SledPlatformStore>) {
    let store = SledPlatformStore::open(db_path("sanguai_db"));
    let config: Arc<dyn ConfigRepository> = store.clone();
    let ai = OpenAiGateway::new(config.clone());
    let services = Arc::new(SanGuaiServices::new(
        store.clone(),
        store.clone(),
        store.clone(),
        config,
        ai,
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
    ));
    (services, store)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 日志自检（CI 用）：只落文件，不开窗口。
    if std::env::var("SANXIAOYAO_LOG_SELFTEST").as_deref() == Ok("1") {
        applog::init("server", env!("CARGO_PKG_VERSION"));
        applog::log_startup("server", env!("CARGO_PKG_VERSION"));
        applog::self_test();
    }
    applog::init("server", env!("CARGO_PKG_VERSION"));
    applog::install_panic_hook("后台");
    applog::log_startup("server", env!("CARGO_PKG_VERSION"));
    // 端口只在基础设施层解析（默认值唯一来源：SERVER_PORT / SANGUAI_PORT）。
    let addr = sanguai_infrastructure::http_server::resolve_addr();
    applog::info("启动", format!("监听地址：{addr}"));
    // 埋点（旁路）：后台自己只落本地，不做上报（默认关，保持零外呼）。
    telemetry::init("server", env!("CARGO_PKG_VERSION"));
    telemetry::track(EventProps::AppStart(AppStartProps {
        site: "server".to_string(),
    }));
    let (services, store) = build_services();

    let headless = std::env::args().any(|a| a == "--headless")
        || std::env::var("SANGUAI_HEADLESS").map(|v| v == "1").unwrap_or(false);
    // 停机收尾钩子：SIGTERM / SIGINT 触发优雅停机后，由 store 显式 flush 数据库。
    let shutdown_hook: Arc<dyn sanguai_infrastructure::http_server::ShutdownHook> = store.clone();
    if headless {
        applog::info("启动", "无窗口模式（--headless / SANGUAI_HEADLESS=1）：只跑 API");
        let rt = tokio::runtime::Runtime::new()?;
        rt.block_on(sanguai_infrastructure::http_server::serve_with_shutdown_hook(
            services,
            &addr,
            shutdown_hook,
        ))?;
        telemetry::shutdown();
        return Ok(());
    }

    // API 在后台线程跑，管理窗口在主线程。
    // 端口被占用等启动失败会通过 `api_err` 回传，概览页直接把这个框标红，
    // 不再只写一行日志、窗口上还挂着「运行中」。
    let api_err: Arc<std::sync::Mutex<Option<String>>> =
        Arc::new(std::sync::Mutex::new(None));
    {
        let services = services.clone();
        applog::info("启动", "API 服务在后台线程启动，管理窗口在主线程");
        let api_addr = addr.clone();
        let api_err_thread = api_err.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("tokio 运行时");
            if let Err(e) = rt.block_on(
                sanguai_infrastructure::http_server::serve_with_shutdown_hook(
                    services,
                    &api_addr,
                    shutdown_hook,
                ),
            ) {
                let msg = format!("{e}");
                applog::error("服务", format!("API 服务退出：{msg}"));
                if let Ok(mut g) = api_err_thread.lock() {
                    *g = Some(msg);
                }
            }
        });
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([940.0, 640.0])
            .with_title("三小妖上岗 · 后台"),
        ..Default::default()
    };
    let app_services = services.clone();
    let result = eframe::run_native(
        "三小妖上岗 · 后台",
        options,
        Box::new(move |cc| {
            kit::setup_fonts(&cc.egui_ctx);
            kit::setup_style(&cc.egui_ctx);
            Ok(Box::new(AdminApp::new(
                &cc.egui_ctx,
                app_services,
                store,
                api_err,
            )))
        }),
    );
    if let Some(t) = telemetry::global() {
        telemetry::track(EventProps::AppExit(AppExitProps {
            site: "server".to_string(),
            uptime_ms: t.uptime_ms(),
        }));
    }
    telemetry::shutdown();
    result.map_err(|e| -> Box<dyn std::error::Error> { format!("窗口运行失败：{e}").into() })
}

#[derive(PartialEq, Clone, Copy)]
enum View {
    Overview,
    Ai,
    Shops,
    Weekly,
    Logs,
}

struct AdminApp {
    services: Arc<SanGuaiServices>,
    store: Arc<SledPlatformStore>,
    assets: kit::Assets,
    view: View,
    // 概览表单
    advertise_addr: String,
    token: String,
    // AI 配置表单
    ai_enabled: bool,
    base_url: String,
    api_key: String,
    model: String,
    status: String,
    /// 实际监听地址（由 `http_server::resolve_addr()` 算出，界面只显示不写死）。
    api_addr: String,
    /// API 服务启动失败原因（端口被占用等）；`Some` 时概览页标红。
    api_err: Arc<std::sync::Mutex<Option<String>>>,
}

impl AdminApp {
    fn new(
        ctx: &egui::Context,
        services: Arc<SanGuaiServices>,
        store: Arc<SledPlatformStore>,
        api_err: Arc<std::sync::Mutex<Option<String>>>,
    ) -> Self {
        let settings = store.ai_settings();
        Self {
            advertise_addr: store.advertise_addr(),
            token: store.app_token(),
            ai_enabled: settings.ai_enabled,
            base_url: settings.base_url.clone(),
            api_key: settings.api_key.clone(),
            model: settings.model.clone(),
            services,
            store,
            assets: kit::Assets::load(ctx),
            view: View::Overview,
            status: String::new(),
            api_addr: sanguai_infrastructure::http_server::resolve_addr(),
            api_err,
        }
    }

    fn save_platform(&mut self) {
        self.store.save_advertise_addr(self.advertise_addr.trim());
        self.store.save_app_token(self.token.trim());
        self.status = "已保存：对外地址与应用 Token 已更新（API 鉴权立即生效）。".to_string();
    }

    fn save_ai(&mut self) {
        let settings = AiSettings {
            base_url: self.base_url.trim().to_string(),
            api_key: self.api_key.trim().to_string(),
            model: self.model.trim().to_string(),
            ai_enabled: self.ai_enabled,
        };
        self.store.save_ai_settings(&settings);
        self.status = "已保存：AI 配置已写入后台数据库，游客端/商家端下一次提问即生效。".to_string();
    }

    fn test_ai(&mut self) {
        let settings = AiSettings {
            base_url: self.base_url.trim().to_string(),
            api_key: self.api_key.trim().to_string(),
            model: self.model.trim().to_string(),
            ai_enabled: true,
        };
        match call_chat_completion(&settings, "你是一个连通性测试助手。", "请只回复：连接成功") {
            Ok(text) => {
                let brief: String = text.chars().take(60).collect();
                self.status = format!("测试连接成功，模型回复：{brief}");
            }
            Err(e) => self.status = format!("测试连接失败：{e}"),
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

impl eframe::App for AdminApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::SidePanel::left("admin-nav")
            .exact_width(168.0)
            .show(ctx, |ui| {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    if let Some(t) = self.assets.tex.get("group") {
                        ui.add(
                            egui::Image::new(t)
                                .max_size(egui::vec2(120.0, 120.0))
                                .rounding(egui::Rounding::same(14.0)),
                        );
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new("三小妖上岗").size(17.0).strong().color(kit::C_TEAL));
                    ui.label(RichText::new("后台 · 平台上下文").size(12.5).color(kit::C_GREY));
                });
                ui.add_space(24.0);
                for (view, label) in [
                    (View::Overview, "总览"),
                    (View::Ai, "AI 配置"),
                    (View::Shops, "店铺列表"),
                    (View::Weekly, "小妖周报"),
                    (View::Logs, "咨询记录"),
                ] {
                    let selected = self.view == view;
                    let btn = egui::Button::new(
                        RichText::new(label)
                            .size(15.0)
                            .color(if selected { egui::Color32::WHITE } else { kit::C_TEAL }),
                    )
                    .fill(if selected { kit::C_TEAL } else { egui::Color32::TRANSPARENT })
                    .stroke(egui::Stroke::NONE)
                    .rounding(egui::Rounding::same(10.0));
                    if ui.add_sized([152.0, 38.0], btn).clicked() {
                        self.view = view;
                    }
                    ui.add_space(4.0);
                }
                ui.add_space(16.0);
                ui.label(
                    RichText::new(format!(
                        "API 已监听 {}\n游客端 / 商家端经\nTailscale 组网接入",
                        self.api_addr
                    ))
                    .size(12.0)
                    .color(kit::C_GREY),
                );
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.set_width(ui.available_width());
                match self.view {
                    View::Overview => self.view_overview(ui),
                    View::Ai => self.view_ai(ui),
                    View::Shops => self.view_shops(ui),
                    View::Weekly => self.view_weekly(ui),
                    View::Logs => self.view_logs(ui),
                }
            });
        });
    }
}

impl AdminApp {
    fn view_overview(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "后台总览", "数据都在这一台机器上", "平台上下文");
        let stats = self.services.today_stats(None);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("服务状态").size(19.0).strong().color(kit::C_TEAL));
            ui.add_space(8.0);
            match self.api_err.lock().ok().and_then(|g| g.clone()) {
                Some(err) => {
                    ui.label(
                        RichText::new("● API 服务没起来，客户端连不上")
                            .strong()
                            .color(egui::Color32::from_rgb(200, 60, 50)),
                    );
                    ui.label(RichText::new(err).color(egui::Color32::from_rgb(200, 60, 50)));
                    ui.label("处理完后关掉本窗口重新打开即可；端口冲突也可以改用 SANGUAI_PORT 指定别的端口。");
                }
                None => {
                    ui.label(format!(
                        "● API 服务运行中：监听 {}，业务接口统一 /v1 前缀（旧 /api 兼容），校验 X-App-Token；/healthz 无需鉴权。",
                        self.api_addr
                    ));
                }
            }
            ui.label(format!("今日咨询总量：{} 次", stats.total));
            for mc in &stats.by_monster {
                ui.label(format!("· {}：{} 次", monster_name(&mc.monster), mc.count));
            }
            ui.add_space(16.0);
            ui.label(RichText::new("Tailscale 组网").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "1）三台设备都装 Tailscale 并登录同一账号；2）在这台后台机上看它的 100.x 地址；3）把地址填到下面备忘；4）游客端 / 商家端设置里填 http://100.x.x.x:8642 + 同一个 Token 即可互联。局域网 / 本机回环同样可用。",
                )
                .size(13.5)
                .color(kit::C_GREY),
            );
            ui.add_space(12.0);
            let fw = ui.available_width().min(520.0);
            kit::form_label(ui, "本机对外地址备忘（Tailscale 100.x / 局域网 IP）");
            kit::form_input(ui, &mut self.advertise_addr, "例如 100.88.12.34", fw);
            kit::form_label(ui, "应用 Token（X-App-Token，三端一致）");
            kit::form_input(ui, &mut self.token, "sanguai-demo", fw);
            if kit::primary_button(ui, "保存地址与 Token", kit::C_TEAL).clicked() {
                self.save_platform();
            }
            if !self.status.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&self.status).size(13.0).color(kit::C_TEAL));
            }
        });
    }

    fn view_ai(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "AI 配置", "OpenAI 协议 · 配在后台，游客端不接触 key", "平台上下文");
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("AI 增强").size(19.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            ui.label(
                RichText::new("问答逻辑与现版一致：本地知识库先匹配，开启 AI 后拿命中内容作上下文润色表达，失败自动回退本地答案。回复简短约束写在小妖人设里。")
                    .size(13.5)
                    .color(kit::C_GREY),
            );
            ui.add_space(12.0);
            ui.checkbox(&mut self.ai_enabled, "启用 AI 增强");
            ui.add_space(12.0);
            let fw = ui.available_width().min(520.0);
            kit::form_label(ui, "接口地址（base_url）");
            kit::form_input(ui, &mut self.base_url, "https://api.openai.com/v1", fw);
            kit::form_label(ui, "API Key（只存后台数据库）");
            kit::form_input(ui, &mut self.api_key, "sk-…", fw);
            kit::form_label(ui, "模型");
            kit::form_input(ui, &mut self.model, "gpt-4o-mini", fw);
            ui.horizontal(|ui| {
                if kit::primary_button(ui, "保存配置", kit::C_TEAL).clicked() {
                    self.save_ai();
                }
                if kit::ghost_button(ui, "测试连接").clicked() {
                    self.test_ai();
                }
            });
            if !self.status.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&self.status).size(13.0).color(kit::C_TEAL));
            }
        });
    }

    fn view_shops(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "店铺列表", "注册与问答维护在商家端完成，这里只看", "平台上下文");
        for shop in self.store.list_shops() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if let Some(t) = self.assets.tex.get(shop.monster.as_str()) {
                        ui.add(
                            egui::Image::new(t)
                                .max_size(egui::vec2(48.0, 48.0))
                                .rounding(egui::Rounding::same(10.0)),
                        );
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&shop.name).size(17.0).strong().color(kit::C_TEAL));
                        ui.label(
                            RichText::new(format!(
                                "{} · 值班：{} · 问答 {} 条 · 编号 {}",
                                shop.typ,
                                monster_name(&shop.monster),
                                shop.qa.len(),
                                shop.id
                            ))
                            .size(13.0)
                            .color(kit::C_GREY),
                        );
                    });
                });
            });
            ui.add_space(12.0);
        }
    }

    fn view_weekly(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "小妖周报", "本周最该补的十件事（样例数据）", "平台上下文");
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, item) in self.services.weekly_report().iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{}.", i + 1))
                            .size(15.0)
                            .strong()
                            .color(kit::C_RED),
                    );
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&item.q).size(15.0));
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width().min(420.0), 6.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().rect_filled(rect, 3.0, kit::C_TEAL_SOFT);
                        let mut fill = rect;
                        fill.set_width(rect.width() * item.heat);
                        ui.painter().rect_filled(fill, 3.0, kit::C_GOLD);
                    });
                    ui.label(
                        RichText::new(format!("热度 {:.0}", item.heat * 100.0))
                            .size(13.0)
                            .color(kit::C_GREY),
                    );
                });
                ui.add_space(10.0);
            }
        });
    }

    fn view_logs(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "咨询记录", "今天每一次提问都在这里", "平台上下文");
        let logs = self.services.today_logs();
        if logs.is_empty() {
            ui.label(RichText::new("今天还没有咨询记录。").color(kit::C_GREY));
            return;
        }
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            for rec in logs.iter().rev().take(50) {
                let where_txt = match (&rec.context, &rec.shop_id) {
                    (_, Some(id)) => format!("店铺 {id}"),
                    _ => "游客端".to_string(),
                };
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {} · 来源 {}",
                        rec.ts,
                        where_txt,
                        monster_name(&rec.monster),
                        if rec.source == "ai" { "AI增强" } else { "本地知识库" }
                    ))
                    .size(12.5)
                    .color(kit::C_GREY),
                );
                ui.label(RichText::new(format!("问：{}", rec.user)).size(14.0));
                let ans: String = rec.answer.chars().take(90).collect();
                ui.label(RichText::new(format!("答：{ans}")).size(13.5).color(kit::C_TEAL));
                ui.add_space(10.0);
            }
        });
    }
}
