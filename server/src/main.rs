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
use sanguai_infrastructure::platform_admin::{
    default_control_layer_base, AuditEntry as AdminAuditEntry, EndpointConfig, ModelSource,
    PersonaConfig, PlatformAdmin,
    RoutingConfig,
};
use sanguai_infrastructure::sled_store::SledPlatformStore;
use sanguai_infrastructure::support::{
    Accounts, BillingStore, HandoffQueue, MerchantStore, SupportStore,
};
use sanguai_infrastructure::telemetry;
use sanguai_infrastructure::telemetry::event::*;
use sanguai_infrastructure::{applog, data_path};
use sanguai_ui as kit;
use std::sync::Arc;

fn build_services() -> (
    Arc<SanGuaiServices>,
    Arc<SledPlatformStore>,
    Arc<sanguai_infrastructure::platform_admin::PlatformAdmin>,
) {
    let store = SledPlatformStore::open(data_path("sanguai_db"));
    let config: Arc<dyn ConfigRepository> = store.clone();
    // 后台配置独立一个库：与业务库分开，坏了一个不影响另一个。
    let admin = sanguai_infrastructure::platform_admin::PlatformAdmin::open(
        data_path("sanguai_admin_db"),
        None,
    );
    // 旁路挂接：应用层仍然只认 AiGateway::complete，这里在调用时实时读后台配置
    // （模型来源 / 路由 / 人格 / 密钥），所以改完下一次请求即生效，不用重启。
    let ai = sanguai_infrastructure::openai::AdminRoutingGateway::new(
        admin.clone(),
        OpenAiGateway::new(config.clone()),
    );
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
    (services, store, admin)
}

/// 计费 / 客服 / 商家 / 工单队列：界面与 HTTP 用**同一份**（后台改额度，商家下一次轮询就能拉到）。
///
/// 四者都挂在平台业务库（`data/sanguai_db`）上：sled 同一路径只能打开一次，
/// 所以共用 `SledPlatformStore` 已打开的句柄，启动时从库里回灌，写成功即落盘。
fn build_stores(
    db: sled::Db,
) -> (
    Arc<SupportStore>,
    Arc<BillingStore>,
    Arc<MerchantStore>,
    Arc<HandoffQueue>,
) {
    (
        Arc::new(SupportStore::open_db(db.clone(), Accounts::demo())),
        Arc::new(BillingStore::open_db(db.clone())),
        Arc::new(MerchantStore::open_db(db.clone())),
        Arc::new(HandoffQueue::open_db(db)),
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 后台是日志的**接收方**：本机日志一律不上行，免得自己喂自己。
    // 必须在 `applog::init` 之前设好——启动头那几行也是本地日志，
    // 设晚了它们会进「待上报」清单（虽然没人取，仍是白占内存）。
    std::env::set_var("SANXIAOYAO_DISABLE_LOG_FORWARD", "1");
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
    // 「不回推自己」的环境变量已在 main 开头设好。
    telemetry::init("server", env!("CARGO_PKG_VERSION"));
    telemetry::track(EventProps::AppStart(AppStartProps {
        site: "server".to_string(),
    }));
    let (services, store, admin) = build_services();
    let (support, billing, merchant, handoffs) = build_stores(store.db().clone());
    // 全链路追踪：HTTP 接口与后台界面共用同一个实例（同一份目录 / 同一批文件）。
    // 后台没配目录时，默认落到数据根目录下的 `data/traces/`，与其它库同处一地。
    let mut trace_cfg = admin.traces();
    if trace_cfg.dir.trim().is_empty() {
        trace_cfg.dir = data_path("traces").to_string_lossy().to_string();
    }
    let traces = sanguai_infrastructure::trace::TraceStore::open(trace_cfg);

    // 保留策略的定时清理：启动先跑一轮（`TraceStore::open` 已跑过），之后按
    // `prune_every_hours` 周期跑（默认 24 小时）。失败只记一条 warning，绝不影响主进程。
    {
        let traces = traces.clone();
        std::thread::spawn(move || loop {
            let hours = traces.config().prune_every_hours.max(1) as u64;
            std::thread::sleep(std::time::Duration::from_secs(hours * 3600));
            let report = traces.prune();
            if report.note.is_empty() {
                applog::info(
                    "追踪清理",
                    format!(
                        "清 {} 条、留 {} 条（切点 {}），归档 {} 个文件 / {} MB",
                        report.cleared,
                        report.kept,
                        report.cutoff_ms,
                        report.archive_files,
                        report.archive_bytes / (1024 * 1024)
                    ),
                );
            } else {
                applog::warn("追踪清理", format!("{report:?}"));
            }
            if report.archive_alert {
                applog::warn(
                    "追踪清理",
                    format!(
                        "归档体积 {} MB 已达到上限的 90%，请调大上限或缩短保留天数",
                        report.archive_bytes / (1024 * 1024)
                    ),
                );
            }
        });
    }

    let headless = std::env::args().any(|a| a == "--headless")
        || std::env::var("SANGUAI_HEADLESS").map(|v| v == "1").unwrap_or(false);
    // 停机收尾钩子：SIGTERM / SIGINT 触发优雅停机后，由 store 显式 flush 数据库。
    // 客服 / 计费 / 商家 / 工单与平台库共用同一个 sled 句柄，flush 一次即全部落盘。
    let shutdown_hook: Arc<dyn sanguai_infrastructure::http_server::ShutdownHook> = store.clone();
    if headless {
        applog::info("启动", "无窗口模式（--headless / SANGUAI_HEADLESS=1）：只跑 API");
        let rt = tokio::runtime::Runtime::new()?;
        rt.block_on(sanguai_infrastructure::http_server::serve_with_shutdown_hook_router(
            sanguai_infrastructure::http_server::router_full(
                services, support, billing, merchant, handoffs, admin, traces,
            ),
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
        let admin = admin.clone();
        let support = support.clone();
        let billing = billing.clone();
        let merchant = merchant.clone();
        let handoffs = handoffs.clone();
        let traces = traces.clone();
        applog::info("启动", "API 服务在后台线程启动，管理窗口在主线程");
        let api_addr = addr.clone();
        let api_err_thread = api_err.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("tokio 运行时");
            if let Err(e) = rt.block_on(
                sanguai_infrastructure::http_server::serve_with_shutdown_hook_router(
                    sanguai_infrastructure::http_server::router_full(
                        services, support, billing, merchant, handoffs, admin, traces,
                    ),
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
    let admin_for_ui = admin.clone();
    let billing_for_ui = billing.clone();
    let traces_for_ui = traces.clone();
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
                admin_for_ui,
                billing_for_ui,
                api_err,
                traces_for_ui,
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
    Account,
    Models,
    Personas,
    Quota,
    Endpoints,
    Audit,
    Traces,
    RunLogs,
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
    /// 知识库命中阈值（0–100）：越高越保守，拿不准就交给 AI 或兜底。
    conf_threshold: i64,
    status: String,
    /// 实际监听地址（由 `http_server::resolve_addr()` 算出，界面只显示不写死）。
    api_addr: String,
    /// API 服务启动失败原因（端口被占用等）；`Some` 时概览页标红。
    api_err: Arc<std::sync::Mutex<Option<String>>>,
    // ---- 后台总控制端 ----
    admin: Arc<PlatformAdmin>,
    billing: Arc<BillingStore>,
    /// 管理员登录表单
    admin_user: String,
    admin_pwd: String,
    /// 管理员 token（None = 未登录；界面上改配置前必须先登录）
    admin_token: Option<String>,
    /// 本机 API 连不上时，配置页仍可用（直接改本机存储）；下面这个开关让用户自己选。
    /// 待接线：配置页还没画这个开关，先保留字段，等界面加上再读。
    #[allow(dead_code)]
    direct_local: bool,
    /// 模型来源草稿（整批编辑后一次保存）
    sources: Vec<ModelSource>,
    routing: RoutingConfig,
    personas: Vec<PersonaConfig>,
    endpoints: EndpointConfig,
    /// 各页自己的输入框
    import_json: String,
    new_source_id: String,
    /// 额度按店记：这一栏填哪家店，下面的「已用次数」就看/改哪家店。
    /// 留空 = 未绑定店铺那一格（游客端不带店铺的提问落这里）。
    quota_shop_input: String,
    quota_used_input: String,
    quota_total_input: String,
    quota_plan_input: String,
    old_pwd: String,
    new_pwd: String,
    admin_status: String,
    /// 登录表单里的即时错误（评审第 7 项：紧贴输入框显示）。
    login_error: Option<String>,
    /// 评审第 11 项：保存成功就在按钮旁边显示「已保存 ✓」（2 秒），
    /// 不再让人去页面底部找状态行。每页一个，互不串台。
    fb_models: kit::SaveFeedback,
    fb_personas: kit::SaveFeedback,
    fb_quota: kit::SaveFeedback,
    fb_endpoints: kit::SaveFeedback,
    fb_platform: kit::SaveFeedback,
    fb_ai: kit::SaveFeedback,
    // ---- 全链路追踪 ----
    traces: Arc<sanguai_infrastructure::trace::TraceStore>,
    trace_cfg: sanguai_infrastructure::trace::TraceConfig,
    /// 列表筛选表单
    tr_trace_id: String,
    tr_session: String,
    tr_merchant: String,
    tr_model: String,
    tr_client: String,
    tr_monster: String,
    tr_failed_only: bool,
    /// 连归档目录一起查（归档里只有 warning 及以上）。
    tr_archive: bool,
    /// 最低级别下拉：`全部` / `debug` / `info` / `warning` / `error`。
    tr_min_level: String,
    tr_limit: usize,
    /// 当前筛出的列表与选中的详情
    tr_rows: Vec<sanguai_infrastructure::trace::TraceRecord>,
    tr_selected: Option<sanguai_infrastructure::trace::TraceRecord>,
    tr_status: String,
    /// 各端回传的运行日志（最新先查）——判断「端这一段断没断」看这里。
    rl_app: String,
    rl_min_level: String,
    rl_q: String,
    /// 只看某一次提问的日志（与「全链路追踪」里的 trace_id 同一个）。
    rl_trace_id: String,
    /// 时间范围：全部 / 近 10 分钟 / 近 1 小时 / 今天（换算成 since_ms 传给接口）。
    rl_range: String,
    rl_limit: usize,
    rl_rows: Vec<serde_json::Value>,
    rl_status: String,
    rl_stored_path: String,
    /// 选中的那条日志原文（详情面板：原始请求 / 原始响应 / trace_id 都在这里）。
    rl_selected: Option<serde_json::Value>,
}

impl AdminApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        ctx: &egui::Context,
        services: Arc<SanGuaiServices>,
        store: Arc<SledPlatformStore>,
        admin: Arc<PlatformAdmin>,
        billing: Arc<BillingStore>,
        api_err: Arc<std::sync::Mutex<Option<String>>>,
        traces: Arc<sanguai_infrastructure::trace::TraceStore>,
    ) -> Self {
        let settings = store.ai_settings();
        let trace_cfg = traces.config();
        // 界面一打开就把后台配置读出来当草稿（还没登录也能看，改才需要登录）。
        let sources = admin.sources_masked();
        let routing = admin.routing();
        let personas = admin.personas();
        let endpoints = admin.endpoints();
        let (quota_used, quota_total, quota_plan) = match billing.quota("") {
            Ok(q) => (q.quota_used, q.quota_total, q.plan_id),
            Err(_) => (0, 0, String::new()),
        };
        Self {
            advertise_addr: store.advertise_addr(),
            token: store.app_token(),
            ai_enabled: settings.ai_enabled,
            base_url: settings.base_url.clone(),
            api_key: settings.api_key.clone(),
            model: settings.model.clone(),
            conf_threshold: settings.answer_confidence_threshold,
            services,
            store,
            assets: kit::Assets::load(ctx),
            view: View::Overview,
            status: String::new(),
            api_addr: sanguai_infrastructure::http_server::resolve_addr(),
            api_err,
            admin,
            billing,
            admin_user: "admin".to_string(),
            admin_pwd: String::new(),
            admin_token: None,
            direct_local: true,
            sources,
            routing,
            personas,
            endpoints,
            import_json: String::new(),
            new_source_id: String::new(),
            quota_shop_input: String::new(),
            quota_used_input: quota_used.to_string(),
            quota_total_input: quota_total.to_string(),
            quota_plan_input: quota_plan,
            old_pwd: String::new(),
            new_pwd: String::new(),
            admin_status: String::new(),
            login_error: None,
            fb_models: Default::default(),
            fb_personas: Default::default(),
            fb_quota: Default::default(),
            fb_endpoints: Default::default(),
            fb_platform: Default::default(),
            fb_ai: Default::default(),
            traces,
            trace_cfg,
            tr_trace_id: String::new(),
            tr_session: String::new(),
            tr_merchant: String::new(),
            tr_model: String::new(),
            tr_client: String::new(),
            tr_monster: String::new(),
            tr_failed_only: false,
            tr_limit: 100,
            tr_archive: false,
            tr_min_level: "全部".to_string(),
            tr_rows: Vec::new(),
            tr_selected: None,
            tr_status: String::new(),
            rl_app: String::new(),
            rl_min_level: "全部".to_string(),
            rl_q: String::new(),
            rl_trace_id: String::new(),
            rl_range: "全部".to_string(),
            rl_limit: 500,
            rl_rows: Vec::new(),
            rl_status: String::new(),
            rl_stored_path: String::new(),
            rl_selected: None,
        }
    }

    // ---------------- 后台控制端：动作 ----------------

    fn load_admin_state(&mut self) {
        self.sources = self.admin.sources_masked();
        self.routing = self.admin.routing();
        self.personas = self.admin.personas();
        self.endpoints = self.admin.endpoints();
        // 先克隆出来：quota() 内部加锁，和 `self` 的可变借用不能同时挂着。
        let shop = self.quota_shop_input.clone();
        if let Ok(q) = self.billing.quota(&shop) {
            self.quota_used_input = q.quota_used.to_string();
            self.quota_total_input = q.quota_total.to_string();
            self.quota_plan_input = q.plan_id;
        }
    }

    /// 本地直连：直接改本机存储（管理员必须已登录后台，避免谁都改额度）。
    fn require_login(&mut self) -> bool {
        if self.admin_token.is_some() {
            true
        } else {
            self.admin_status = "请先在「管理员账号」页登录（默认账号 admin，密码见启动日志 / 配置）。".to_string();
            self.view = View::Account;
            false
        }
    }

    fn do_admin_login(&mut self) {
        self.login_error = None;
        let pw = self.admin_pwd.trim().to_string();
        if pw.is_empty() {
            self.login_error = Some("请先输入管理员密码。".to_string());
            return;
        }
        match self.admin.login(self.admin_user.trim(), &pw) {
            Ok((token, _)) => {
                self.admin_token = Some(token);
                self.admin_pwd.clear();
                self.login_error = None;
                self.admin_status = "登录成功：现在可以改模型、人格、额度、端点、密码。".to_string();
                self.load_admin_state();
            }
            Err(e) => self.login_error = Some(format!("登录失败：{}", e.message)),
        }
    }

    fn do_save_sources(&mut self, now: f64) {
        if !self.require_login() {
            return;
        }
        let actor = self.actor_name();
        match self.admin.save_sources(&actor, self.sources.clone()) {
            Ok(list) => {
                self.sources = list;
                self.admin_status.clear();
                self.fb_models.ok(now);
            }
            Err(e) => {
                self.fb_models.clear();
                self.admin_status = format!("保存失败：{}", e.message);
            }
        }
    }

    fn do_save_routing(&mut self, now: f64) {
        if !self.require_login() {
            return;
        }
        let actor = self.actor_name();
        match self.admin.set_routing(&actor, self.routing.clone()) {
            Ok(r) => {
                self.routing = r;
                self.admin_status.clear();
                self.fb_models.ok(now);
            }
            Err(e) => {
                self.fb_models.clear();
                self.admin_status = format!("保存失败：{}", e.message);
            }
        }
    }

    fn do_save_personas(&mut self, now: f64) {
        if !self.require_login() {
            return;
        }
        let actor = self.actor_name();
        match self.admin.set_personas(&actor, self.personas.clone()) {
            Ok(p) => {
                self.personas = p;
                self.admin_status.clear();
                self.fb_personas.ok(now);
            }
            Err(e) => {
                self.fb_personas.clear();
                self.admin_status = format!("保存失败：{}", e.message);
            }
        }
    }

    fn do_save_endpoints(&mut self, now: f64) {
        if !self.require_login() {
            return;
        }
        let actor = self.actor_name();
        match self.admin.set_endpoints(&actor, self.endpoints.clone()) {
            Ok(ep) => {
                self.endpoints = ep;
                self.admin_status.clear();
                self.fb_endpoints.ok(now);
            }
            Err(e) => {
                self.fb_endpoints.clear();
                self.admin_status = format!("保存失败：{}", e.message);
            }
        }
    }

    fn do_save_quota(&mut self, now: f64) {
        if !self.require_login() {
            return;
        }
        let actor = self.actor_name();
        // 已用次数是按店的：这一栏为空表示改「未绑定店铺」那一格。
        let shop = self.quota_shop_input.trim().to_string();
        let plan = self.quota_plan_input.trim().to_string();
        let used = self.quota_used_input.trim().parse::<u64>();
        let total = self.quota_total_input.trim().parse::<u32>();
        self.fb_quota.clear();
        if let Ok(u) = used {
            if let Err(e) = self.billing.set_quota_used(&shop, u) {
                self.fb_quota.clear();
                self.admin_status = format!("改已用失败：{}", e.message);
                return;
            }
            self.admin.audit(
                &actor,
                "quota.update",
                "billing",
                format!("店铺「{}」已用改为 {u}", shop_label(&shop)),
            );
        }
        if let Ok(t) = total {
            match self.billing.set_plan_quota(&plan, t) {
                Ok(()) => self
                    .admin
                    .audit(&actor, "quota.update", &plan, format!("套餐总量改为 {t}")),
                Err(e) => {
                    self.fb_quota.clear();
                    self.admin_status = format!("改套餐总量失败：{}", e.message);
                    return;
                }
            }
        }
        if let Err(e) = self.billing.change_plan(&plan) {
            self.fb_quota.clear();
            self.admin_status = format!("改套餐失败：{}", e.message);
            return;
        }
        self.admin_status.clear();
        self.fb_quota.ok(now);
    }

    fn do_change_password(&mut self) {
        if !self.require_login() {
            return;
        }
        let actor = self.actor_name();
        match self
            .admin
            .change_password(&actor, self.old_pwd.trim(), self.new_pwd.trim())
        {
            Ok(()) => {
                self.old_pwd.clear();
                self.new_pwd.clear();
                self.admin_token = None; // 改密后旧 token 全部失效
                self.admin_status = "密码已修改，已自动登出，请用新密码重新登录。".to_string();
            }
            Err(e) => self.admin_status = format!("改密失败：{}", e.message),
        }
    }

    fn do_import_json(&mut self) {
        if !self.require_login() {
            return;
        }
        let actor = self.actor_name();
        match self.admin.import_json(&actor, &self.import_json) {
            Ok(list) => {
                self.sources = list;
                self.admin_status = "导入成功，已生效。".to_string();
            }
            Err(e) => self.admin_status = format!("导入失败（线上配置未改动）：{}", e.message),
        }
    }

    fn do_export_json(&mut self) {
        self.import_json = self.admin.export_json();
        self.admin_status = "已导出到下方文本框（Key 已打码，可直接贴给别人）。".to_string();
    }

    fn do_test_source(&mut self, idx: usize) {
        let Some(src) = self.sources.get(idx).cloned() else {
            return;
        };
        // 测试用真实 key：界面只有打码值，这里从存储里取原值
        let real = self
            .admin
            .sources()
            .into_iter()
            .find(|s| s.id == src.id)
            .map(|s| s.api_key)
            .unwrap_or_default();
        let settings = AiSettings {
            base_url: src.base_url.clone(),
            api_key: real,
            model: src.model.clone(),
            ai_enabled: true,
            answer_confidence_threshold: self.conf_threshold,
        };
        match call_chat_completion(&settings, "你是一个连通性测试助手。", "请只回复：连接成功") {
            Ok(text) => {
                let brief: String = text.chars().take(60).collect();
                self.admin_status = format!("来源 {} 测试成功，模型回复：{brief}", src.id);
            }
            Err(e) => self.admin_status = format!("来源 {} 测试失败：{e}", src.id),
        }
    }

    fn actor_name(&self) -> String {
        if self.admin_token.is_some() {
            "admin".to_string()
        } else {
            "local-ui".to_string()
        }
    }

    fn save_platform(&mut self, now: f64) {
        self.store.save_advertise_addr(self.advertise_addr.trim());
        self.store.save_app_token(self.token.trim());
        self.status.clear();
        self.fb_platform.ok(now);
    }

    fn save_ai(&mut self, now: f64) {
        let settings = AiSettings {
            base_url: self.base_url.trim().to_string(),
            api_key: self.api_key.trim().to_string(),
            model: self.model.trim().to_string(),
            ai_enabled: self.ai_enabled,
            answer_confidence_threshold: self.conf_threshold,
        };
        self.store.save_ai_settings(&settings);
        self.status.clear();
        self.fb_ai.ok(now);
    }

    fn test_ai(&mut self) {
        let settings = AiSettings {
            base_url: self.base_url.trim().to_string(),
            api_key: self.api_key.trim().to_string(),
            model: self.model.trim().to_string(),
            ai_enabled: true,
            answer_confidence_threshold: self.conf_threshold,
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
        // 保存成功字会在 2 秒后自己消失：有字亮着就让界面按 200ms 重画，到点自然清掉。
        let now = ctx.input(|i| i.time);
        for fb in [
            &self.fb_models,
            &self.fb_personas,
            &self.fb_quota,
            &self.fb_endpoints,
            &self.fb_platform,
            &self.fb_ai,
        ] {
            if fb.just_saved(now) {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }

        egui::SidePanel::left("admin-nav")
            .exact_width(168.0)
            .show(ctx, |ui| {
                ui.add_space(kit::SP5);
                // 评审第 5 项：导航位置漂移的根因是头部高度不定——
                // 图片没加载时少占 120px，下面菜单整体上移，点到别的项上。
                // 这里改成「固定占位」：图片区永远 120×120，有没有图都占同样高度。
                ui.vertical_centered(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(120.0, 120.0), egui::Sense::hover());
                    if let Some(t) = self.assets.tex.get("group") {
                        egui::Image::new(t)
                            .fit_to_exact_size(egui::vec2(120.0, 120.0))
                            .rounding(egui::Rounding::same(14.0))
                            .paint_at(ui, rect);
                    }
                    ui.add_space(kit::SP2);
                    ui.label(RichText::new("三小妖上岗").size(kit::FS_SECTION).strong().color(kit::C_TEAL));
                    ui.label(RichText::new("后台 · 平台上下文").size(kit::FS_SUB).color(kit::C_GREY));
                });
                ui.add_space(kit::SP5);
                for (view, label) in [
                    (View::Overview, "总览"),
                    (View::Account, "管理员账号"),
                    (View::Models, "模型与路由"),
                    (View::Personas, "小妖人设"),
                    (View::Quota, "额度与套餐"),
                    (View::Endpoints, "集中端点"),
                    (View::Audit, "审计日志"),
                    (View::Traces, "全链路追踪"),
                    (View::RunLogs, "日志 / 轨迹"),
                    (View::Ai, "AI 兜底配置"),
                    (View::Shops, "店铺列表"),
                    (View::Weekly, "小妖周报"),
                    (View::Logs, "咨询记录"),
                ] {
                    let selected = self.view == view;
                    let btn = egui::Button::new(
                        RichText::new(label)
                            .size(kit::FS_BODY)
                            .color(if selected { egui::Color32::WHITE } else { kit::C_TEAL }),
                    )
                    .fill(if selected { kit::C_TEAL } else { egui::Color32::TRANSPARENT })
                    .stroke(egui::Stroke::NONE)
                    .rounding(egui::Rounding::same(10.0));
                    if ui.add_sized([152.0, 38.0], btn).clicked() {
                        self.view = view;
                        // 进「集中端点」时从后台重新读一次，页面永远显示已保存的配置，
                        // 而不是上次界面上没保存的残留。
                        if view == View::Endpoints {
                            self.endpoints = self.admin.endpoints();
                        }
                    }
                    ui.add_space(4.0);
                }
                ui.add_space(kit::SP4);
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
                    View::Account => self.view_account(ui),
                    View::Models => self.view_models(ui),
                    View::Personas => self.view_personas(ui),
                    View::Quota => self.view_quota(ui),
                    View::Endpoints => self.view_endpoints(ui),
                    View::Audit => self.view_audit(ui),
                    View::Traces => self.view_traces(ui),
                    View::RunLogs => self.view_run_logs(ui),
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

    // ================= 后台总控制端各页 =================

    fn view_account(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "管理员账号", "后台改配置前先登录：账号密码都在配置里，不写死", "平台上下文");
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (state, color) = if self.admin_token.is_some() {
                ("● 已登录（管理员）".to_string(), kit::C_TEAL)
            } else {
                ("○ 未登录：可以查看，改配置前请先登录".to_string(), kit::C_GREY)
            };
            ui.label(RichText::new(state).strong().color(color));
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "第一次启动时密码按顺序取：环境变量 SANGUAI_ADMIN_PASSWORD → 安装目录密码文件 → 演示默认 admin123。\n                     演示默认值只用于本机试用，正式使用请在下面改成自己的密码。",
                )
                .size(13.0)
                .color(kit::C_GREY),
            );
            ui.add_space(12.0);
            let fw = ui.available_width().min(420.0);
            if self.admin_token.is_none() {
                kit::form_label(ui, "管理员账号");
                kit::form_input(ui, &mut self.admin_user, "admin", fw);
                kit::form_label(ui, "密码");
                // 评审第 6 项：不要预画实心圆点冒充已填写，改浅灰提示语。
                ui.add_sized(
                    [fw, 40.0],
                    egui::TextEdit::singleline(&mut self.admin_pwd)
                        .password(true)
                        .hint_text("请输入密码"),
                );
                ui.add_space(8.0);
                if kit::primary_button(ui, "登录", kit::C_TEAL).clicked() {
                    self.do_admin_login();
                }
                // 评审第 7 项：登录失败的提示紧贴表单（按钮下方、红色、>=13px），
                // 不再跟页面底部的「改密结果」共用同一段远距离状态。
                if let Some(msg) = &self.login_error {
                    ui.add_space(kit::SP2);
                    ui.label(RichText::new(msg).size(13.0).color(kit::C_RED));
                }
            } else {
                if kit::ghost_button(ui, "退出登录").clicked() {
                    self.admin_token = None;
                    self.admin_status = "已退出登录。".to_string();
                }
            }
            ui.add_space(16.0);
            kit::hline(ui);
            ui.add_space(12.0);
            ui.label(RichText::new("修改密码").size(16.0).strong().color(kit::C_TEAL));
            ui.label(
                RichText::new("改密后所有已登录的管理员 token 立刻失效，需要重新登录；游客端「退出密码」也跟着变。")
                    .size(kit::FS_SUB)
                    .color(kit::C_GREY),
            );
            ui.add_space(8.0);
            kit::form_label(ui, "原密码");
            ui.add_sized(
                [fw, 40.0],
                egui::TextEdit::singleline(&mut self.old_pwd)
                    .password(true)
                    .hint_text("请输入原密码"),
            );
            kit::form_label(ui, "新密码（至少 6 位）");
            ui.add_sized(
                [fw, 40.0],
                egui::TextEdit::singleline(&mut self.new_pwd)
                    .password(true)
                    .hint_text("请输入新密码"),
            );
            ui.add_space(8.0);
            if kit::primary_button(ui, "修改密码", kit::C_RED).clicked() {
                self.do_change_password();
            }
            if !self.admin_status.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&self.admin_status).size(13.0).color(kit::C_GOLD));
            }
        });
    }

    fn view_models(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "模型与路由", "每只小妖可以单独选模型；改完下次提问即生效，不用重启", "平台上下文");
        if let Some(src) = self.admin.resolve_source("") {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("当前实际生效").size(16.0).strong().color(kit::C_TEAL));
                ui.label(format!("全局默认 → {}（{} / {}）", src.name, src.model, src.alias));
            });
        }
        ui.add_space(12.0);
        // 先拷一份草稿：界面里改的是草稿，点「保存」才写回生效配置。
        let mut draft: Vec<ModelSource> = self.sources.clone();
        let mut remove: Option<usize> = None;
        let mut test: Option<usize> = None;
        let source_count = draft.len();
        for (i, src) in draft.iter_mut().enumerate() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut src.enabled, "启用");
                    ui.label(
                        RichText::new(format!("来源 {}", src.id))
                            .size(kit::FS_BODY)
                            .strong()
                            .color(kit::C_TEAL),
                    );
                });
                let fw = ui.available_width().min(520.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        kit::form_label(ui, "展示名");
                        kit::form_input(ui, &mut src.name, "例如 豆包-主力", fw / 2.0 - 8.0);
                        kit::form_label(ui, "接口地址 base_url");
                        kit::form_input(ui, &mut src.base_url, "https://…/v1", fw / 2.0 - 8.0);
                        kit::form_label(ui, "模型名");
                        kit::form_input(ui, &mut src.model, "gpt-4o-mini", fw / 2.0 - 8.0);
                    });
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        kit::form_label(ui, "API Key（只显示打码值；留空/保留 **** 即不修改）");
                        kit::form_input(ui, &mut src.api_key, "****", fw / 2.0 - 8.0);
                        kit::form_label(ui, "模型别名（运营看的名）");
                        kit::form_input(ui, &mut src.alias, "可选", fw / 2.0 - 8.0);
                        kit::form_label(ui, "倍率 / 并发 / 超时(ms)");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut src.multiplier).speed(0.1));
                            ui.add(egui::DragValue::new(&mut src.concurrency).range(1..=128));
                            ui.add(egui::DragValue::new(&mut src.timeout_ms).range(1000..=300000));
                        });
                        kit::form_label(ui, "重试 / 失败冷却(ms) / 排队上限");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut src.retries).range(0..=10));
                            ui.add(egui::DragValue::new(&mut src.cooldown_ms).range(0..=600000));
                            ui.add(egui::DragValue::new(&mut src.queue_limit).range(0..=64));
                        });
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if kit::ghost_button(ui, "测试连接").clicked() {
                        test = Some(i);
                    }
                    if source_count > 1 && kit::ghost_button(ui, "删除这个来源").clicked() {
                        remove = Some(i);
                    }
                });
            });
            ui.add_space(10.0);
        }
        self.sources = draft;
        if let Some(i) = test {
            self.do_test_source(i);
        }
        if let Some(i) = remove {
            let gone = self.sources.remove(i);
            self.admin_status = format!("已从草稿移除 {}，点「保存全部来源」后生效。", gone.id);
        }
        ui.horizontal(|ui| {
            kit::form_input(ui, &mut self.new_source_id, "新来源 id（英文，如 night）", 220.0);
            if kit::ghost_button(ui, "加一个来源").clicked() {
                let id = sanguai_infrastructure::platform_admin::normalize_id(&self.new_source_id);
                if id.is_empty() || self.sources.iter().any(|s| s.id == id) {
                    self.admin_status = "来源 id 为空或已存在。".to_string();
                } else {
                    self.sources.push(ModelSource {
                        id,
                        name: "新来源".to_string(),
                        base_url: "https://api.openai.com/v1".to_string(),
                        api_key: String::new(),
                        model: "gpt-4o-mini".to_string(),
                        alias: String::new(),
                        multiplier: 1.0,
                        concurrency: 4,
                        queue_limit: 8,
                        timeout_ms: 25_000,
                        retries: 1,
                        cooldown_ms: 30_000,
                        enabled: true,
                    });
                    self.new_source_id.clear();
                }
            }
        });
        ui.add_space(10.0);
        let now = ui.input(|i| i.time);
        if kit::save_button(ui, "保存全部来源", "已保存 ✓", self.fb_models.just_saved(now), kit::C_TEAL) {
            self.do_save_sources(now);
        }
        ui.add_space(16.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("路由：全局默认 + 每只小妖").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(6.0);
            self.routing_default_row(ui);
            let names: Vec<(String, String)> = self
                .personas
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            for (id, name) in names {
                self.routing_monster_row(ui, &id, &name);
            }
            if kit::save_button(ui, "保存路由", "已保存 ✓", self.fb_models.just_saved(now), kit::C_TEAL) {
                self.do_save_routing(now);
            }
        });
        ui.add_space(16.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("JSON 导入 / 导出").size(16.0).strong().color(kit::C_TEAL));
            ui.label(
                RichText::new("非法 JSON 或字段不合法时会整批拒绝，线上配置不会变化。导出的 Key 已打码。")
                    .size(kit::FS_SUB)
                    .color(kit::C_GREY),
            );
            ui.add_space(6.0);
            ui.add_sized(
                [ui.available_width().min(560.0), 120.0],
                egui::TextEdit::multiline(&mut self.import_json)
                    .hint_text("{\"sources\": [...]}"),
            );
            ui.horizontal(|ui| {
                if kit::ghost_button(ui, "导出当前配置").clicked() {
                    self.do_export_json();
                }
                if kit::primary_button(ui, "导入", kit::C_TEAL).clicked() {
                    self.do_import_json();
                }
            });
        });
        if !self.admin_status.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(&self.admin_status).size(13.0).color(kit::C_GOLD));
        }
    }

    /// 可选项：当前已启用的来源（id + 模型名）。
    fn source_choices(&self) -> Vec<(String, String)> {
        self.sources
            .iter()
            .filter(|s| s.enabled)
            .map(|s| (s.id.clone(), format!("{}（{}）", s.id, s.model)))
            .collect()
    }

    fn routing_default_row(&mut self, ui: &mut egui::Ui) {
        let choices = self.source_choices();
        let mut cur = self.routing.default_source.clone();
        ui.horizontal(|ui| {
            ui.label(RichText::new("全局默认").size(13.0).color(kit::C_GREY));
            egui::ComboBox::from_id_salt("admin-routing-default")
                .selected_text(cur.clone())
                .show_ui(ui, |ui| {
                    for (id, label) in &choices {
                        ui.selectable_value(&mut cur, id.clone(), label);
                    }
                });
            if let Some(src) = self.admin.resolve_source("") {
                ui.label(
                    RichText::new(format!("实际生效：{} / {}", src.model, src.alias))
                        .size(kit::FS_SUB)
                        .color(kit::C_TEAL),
                );
            }
        });
        self.routing.default_source = cur;
    }

    fn routing_monster_row(&mut self, ui: &mut egui::Ui, mid: &str, name: &str) {
        let choices = self.source_choices();
        let mut cur = self.routing.monsters.get(mid).cloned().unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).size(13.0).color(kit::C_GREY));
            let combo_id = format!("admin-routing-{mid}");
            egui::ComboBox::from_id_salt(combo_id)
                .selected_text(if cur.is_empty() {
                    "跟随默认".to_string()
                } else {
                    cur.clone()
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut cur, String::new(), "跟随默认");
                    for (id, label) in &choices {
                        ui.selectable_value(&mut cur, id.clone(), label);
                    }
                });
            if let Some(src) = self.admin.resolve_source(mid) {
                ui.label(
                    RichText::new(format!("实际生效：{} / {}", src.model, src.alias))
                        .size(kit::FS_SUB)
                        .color(kit::C_TEAL),
                );
            }
        });
        if cur.is_empty() {
            self.routing.monsters.remove(mid);
        } else {
            self.routing.monsters.insert(mid.to_string(), cur);
        }
    }

    fn view_personas(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "小妖人设", "名字、提示词、可用模型；改完下次提问即生效", "平台上下文");
        let source_ids: Vec<String> = self.sources.iter().map(|s| s.id.clone()).collect();
        for p in self.personas.iter_mut() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut p.enabled, "启用");
                    kit::form_input(ui, &mut p.name, "小妖名字", 220.0);
                });
                let fw = ui.available_width().min(560.0);
                kit::form_label(ui, "提示词（人设 / 回答约束）");
                ui.add_sized(
                    [fw, 96.0],
                    egui::TextEdit::multiline(&mut p.prompt),
                );
                kit::form_label(ui, "可选模型（不勾 = 全部已启用来源都可以）");
                ui.horizontal_wrapped(|ui| {
                    for sid in &source_ids {
                        let mut on = p.source_ids.contains(sid);
                        if ui.checkbox(&mut on, sid).changed() {
                            if on {
                                p.source_ids.push(sid.clone());
                            } else {
                                p.source_ids.retain(|x| x != sid);
                            }
                        }
                    }
                });
            });
            ui.add_space(10.0);
        }
        let now = ui.input(|i| i.time);
        if kit::save_button(ui, "保存人设", "已保存 ✓", self.fb_personas.just_saved(now), kit::C_TEAL) {
            self.do_save_personas(now);
        }
        if !self.admin_status.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(&self.admin_status).size(13.0).color(kit::C_GOLD));
        }
    }

    fn view_quota(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "额度与套餐", "后台改了，商家端下一次轮询就能拉到", "平台上下文");
        let shop = self.quota_shop_input.trim().to_string();
        let plans = self.billing.all_plans(&shop);
        let quota = self.billing.quota(&shop).ok();
        let usage = self.billing.usage_by_shop();
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(q) = &quota {
                ui.label(format!(
                    "当前套餐：{} · 本店已用 {} / 共 {} · 剩余 {}",
                    q.plan_id, q.quota_used, q.quota_total, q.quota_remaining
                ));
            }
            ui.add_space(10.0);
            let fw = ui.available_width().min(420.0);
            kit::form_label(ui, "看/改哪家店（留空 = 未绑定店铺）");
            kit::form_input(ui, &mut self.quota_shop_input, "店铺 id，如 techang", fw);
            kit::form_label(ui, "当前套餐 id");
            kit::form_input(ui, &mut self.quota_plan_input, "free / pro", fw);
            kit::form_label(ui, "该店已用次数");
            kit::form_input(ui, &mut self.quota_used_input, "0", fw);
            kit::form_label(ui, "该套餐总量（每店同额）");
            kit::form_input(ui, &mut self.quota_total_input, "20", fw);
            let now = ui.input(|i| i.time);
            if kit::save_button(ui, "保存额度与套餐", "已保存 ✓", self.fb_quota.just_saved(now), kit::C_TEAL) {
                self.do_save_quota(now);
            }
            if !usage.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("各店已用（每店各算各的）").size(13.0).color(kit::C_GREY));
                for row in &usage {
                    let label = row["label"].as_str().unwrap_or("");
                    let used = row["quota_used"].as_u64().unwrap_or(0);
                    ui.label(RichText::new(format!("· {label}：已用 {used} 次")).size(13.0));
                }
            }
        });
        ui.add_space(12.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("套餐表").size(16.0).strong().color(kit::C_TEAL));
            for p in &plans {
                ui.label(format!(
                    "· {}（{}）：总量 {} · 价格 {} 分",
                    p.plan_id, p.name, p.quota_total, p.price_cents
                ));
            }
        });
        if !self.admin_status.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(&self.admin_status).size(13.0).color(kit::C_GOLD));
        }
    }

    fn view_endpoints(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "集中端点", "三端 + 控制层地址集中在这里改", "平台上下文");
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let fw = ui.available_width().min(520.0);
            let ep = &mut self.endpoints;
            kit::form_label(ui, "后台 API 地址");
            kit::form_input(ui, &mut ep.api_base, "http://127.0.0.1:8642", fw);
            kit::form_label(ui, "客服端地址");
            kit::form_input(ui, &mut ep.support_base, "http://127.0.0.1:8642", fw);
            kit::form_label(ui, "商家端地址");
            kit::form_input(ui, &mut ep.merchant_base, "http://127.0.0.1:8642", fw);
            kit::form_label(ui, "游客端地址");
            kit::form_input(ui, &mut ep.visitor_base, "http://127.0.0.1:8642", fw);
            ui.add_space(8.0);
            ui.checkbox(&mut ep.control_layer_enabled, "启用 Python 控制层（模型调用 / 限流 / 统计交给它）");
            kit::form_label(ui, "控制层地址");
            // 默认地址同时作为绑定值：hint 只是占位，不进状态，用户不改直接保存会撞校验。
            let default_base = default_control_layer_base();
            kit::form_input(ui, &mut ep.control_layer_base, &default_base, fw);
            let now = ui.input(|i| i.time);
            if kit::save_button(ui, "保存端点", "已保存 ✓", self.fb_endpoints.just_saved(now), kit::C_TEAL) {
                self.do_save_endpoints(now);
            }
        });
        ui.add_space(12.0);
        let c = self.admin.control_status();
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("控制层状态").size(16.0).strong().color(kit::C_TEAL));
            ui.label(format!("启用：{} · 地址：{}", c.enabled, if c.base_url.is_empty() { "未填" } else { &c.base_url }));
            ui.label(format!("最近探测：{} {}", c.state, c.detail));
        });
        if !self.admin_status.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(&self.admin_status).size(13.0).color(kit::C_GOLD));
        }
    }

    fn view_audit(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "审计日志", "谁 / 改了什么 / 什么时候；不含密钥与密码", "平台上下文");
        let entries: Vec<AdminAuditEntry> = self.admin.audit_tail(100);
        if entries.is_empty() {
            ui.label(RichText::new("还没有写操作记录。").color(kit::C_GREY));
            return;
        }
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            for e in entries.iter().rev() {
                ui.label(
                    RichText::new(format!("#{} · 操作者 {} · {}", e.seq, e.actor, e.action))
                        .size(13.5)
                        .strong()
                        .color(kit::C_TEAL),
                );
                ui.label(RichText::new(format!("对象：{} · {}", e.target, e.detail)).size(kit::FS_SUB).color(kit::C_GREY));
                ui.add_space(8.0);
            }
        });
    }

    fn view_overview(&mut self, ui: &mut egui::Ui) {
        kit::header(ui, "后台总览", "数据都在这一台机器上", "平台上下文");
        let stats = self.services.today_stats(None);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("服务状态").size(kit::FS_SECTION).strong().color(kit::C_TEAL));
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
            // 评审第 10 项：原来把 1）2）3）4）挤在一段里，改成真正的分行编号列表。
            for (i, step) in [
                "三台设备都装 Tailscale 并登录同一账号。",
                "在这台后台机上看它的 100.x 地址。",
                "把地址填到下面「本机对外地址备忘」。",
                "游客端 / 商家端设置里填 http://100.x.x.x:8642 + 同一个 Token 即可互联。",
            ]
            .iter()
            .enumerate()
            {
                ui.horizontal_top(|ui| {
                    ui.add_sized(
                        [18.0, 20.0],
                        egui::Label::new(
                            RichText::new(format!("{}.", i + 1))
                                .size(13.5)
                                .strong()
                                .color(kit::C_TEAL),
                        ),
                    );
                    ui.label(RichText::new(*step).size(13.5).color(kit::C_GREY));
                });
                ui.add_space(kit::SP1);
            }
            ui.label(
                RichText::new("局域网 / 本机回环同样可用。")
                    .size(13.5)
                    .color(kit::C_GREY),
            );
            ui.add_space(12.0);
            let fw = ui.available_width().min(520.0);
            kit::form_label(ui, "本机对外地址备忘（Tailscale 100.x / 局域网 IP）");
            kit::form_input(ui, &mut self.advertise_addr, "例如 100.88.12.34", fw);
            kit::form_label(ui, "应用 Token（X-App-Token，三端一致）");
            kit::form_input(ui, &mut self.token, "sanguai-demo", fw);
            let now = ui.input(|i| i.time);
            if kit::save_button(ui, "保存地址与 Token", "已保存 ✓", self.fb_platform.just_saved(now), kit::C_TEAL) {
                self.save_platform(now);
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
            ui.label(RichText::new("AI 增强").size(kit::FS_SECTION).strong().color(kit::C_TEAL));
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
            kit::form_label(ui, "知识库命中阈值（0–100，越高越保守）");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut self.conf_threshold).range(0..=100));
                ui.label(
                    RichText::new("默认 30：分数不够就交给 AI，AI 关着就回兜底，不硬凑知识")
                        .size(12.5)
                        .color(kit::C_GREY),
                );
            });
            ui.horizontal(|ui| {
                let now = ui.input(|i| i.time);
                if kit::save_button(ui, "保存配置", "已保存 ✓", self.fb_ai.just_saved(now), kit::C_TEAL) {
                    self.save_ai(now);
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
                        ui.label(RichText::new(&shop.name).size(kit::FS_SECTION).strong().color(kit::C_TEAL));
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
                            .size(kit::FS_BODY)
                            .strong()
                            .color(kit::C_RED),
                    );
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&item.q).size(kit::FS_BODY));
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

    // ================= 全链路追踪（阶段二） =================

    fn tr_query(&self) -> sanguai_infrastructure::trace::TraceQuery {
        use sanguai_infrastructure::trace::TraceQuery;
        let opt = |v: &str| {
            let t = v.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        };
        TraceQuery {
            trace_id: opt(&self.tr_trace_id),
            session_id: opt(&self.tr_session),
            merchant_id: opt(&self.tr_merchant),
            client: opt(&self.tr_client),
            monster: opt(&self.tr_monster),
            model: opt(&self.tr_model),
            failed_only: if self.tr_failed_only { Some(true) } else { None },
            since_ms: None,
            until_ms: None,
            limit: Some(self.tr_limit.clamp(1, 1000)),
            archive: if self.tr_archive { Some(true) } else { None },
            min_level: if self.tr_min_level == "全部" {
                None
            } else {
                Some(self.tr_min_level.clone())
            },
        }
    }

    fn do_trace_query(&mut self) {
        self.tr_rows = self.traces.query(&self.tr_query());
        self.tr_status = format!("筛出 {} 条（最新在前）。", self.tr_rows.len());
    }

    fn do_trace_export(&mut self) {
        let text = self.traces.export_jsonl(&self.tr_query());
        if text.trim().is_empty() {
            self.tr_status = "当前筛选没有记录，未导出。".to_string();
            return;
        }
        let dir = self.traces.dir();
        let name = format!("traces-export-{}.jsonl", utc_stamp());
        let path = dir.join(&name);
        let _ = std::fs::create_dir_all(&dir);
        match std::fs::write(&path, text.as_bytes()) {
            Ok(()) => self.tr_status = format!("已导出 {} 条到 {}", text.lines().count(), path.display()),
            Err(e) => self.tr_status = format!("导出失败：{e}"),
        }
    }

    fn do_trace_save_cfg(&mut self) {
        if !self.require_login() {
            return;
        }
        let actor = self.actor_name();
        match self.admin.save_traces(&actor, self.trace_cfg.clone()) {
            Ok(cfg) => {
                // 本进程内的监听实例同步生效（目录 / 保留天数 / 开关）。
                self.traces.set_config(cfg.clone());
                self.trace_cfg = cfg;
                self.tr_status = "追踪配置已保存：下一次写日志即按新配置。".to_string();
            }
            Err(e) => self.tr_status = format!("保存失败：{}", e.message),
        }
    }

    fn do_trace_prune(&mut self) {
        let r = self.traces.prune();
        self.tr_status = format!(
            "清理完成（切点 {}）：满期 {} 条，清掉 {} 条（info 及以下），归档保留 {} 条（warning 及以上）。",
            ms_to_local(&r.cutoff_ms),
            r.total,
            r.cleared,
            r.kept
        );
    }

    fn view_traces(&mut self, ui: &mut egui::Ui) {
        let red = egui::Color32::from_rgb(200, 60, 50);

        kit::header(
            ui,
            "全链路追踪",
            "用户问题 / 模型思考 / 模型回答 / 链路耗时 / 报错；按 trace_id 串起一次提问的全过程",
            "平台上下文",
        );

        // ---- 状态概览 ----
        let stats = self.traces.stats();
        let s_of = |k: &str| stats.get(k).cloned().unwrap_or(serde_json::Value::Null);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("落盘状态").size(kit::FS_SECTION).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            let enabled = self.trace_cfg.enabled;
            ui.label(
                RichText::new(if enabled {
                    "● 追踪已开启：每次提问都会落一条 trace（写失败不影响对话）"
                } else {
                    "○ 追踪已关闭：不再写新 trace，已有文件保留"
                })
                .color(if enabled { kit::C_TEAL } else { kit::C_GREY }),
            );
            ui.label(
                RichText::new(format!(
                    "目录：{}\n文件 {} 个 · 占用 {} 字节 · 近期失败 {} 条 · 写失败计数 {}\n近 1000 条级别：info {} · warning {} · error {} · debug {} · 热数据保留 {} 天",
                    s_of("dir"),
                    s_of("files"),
                    s_of("bytes"),
                    s_of("recent_failed"),
                    s_of("write_errors"),
                    s_of("recent_levels")["info"],
                    s_of("recent_levels")["warning"],
                    s_of("recent_levels")["error"],
                    s_of("recent_levels")["debug"],
                    s_of("retention_days"),
                ))
                .size(kit::FS_SUB)
                .color(kit::C_GREY),
            );
        });

        // ---- 筛选 ----
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("筛选").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            let fw = ui.available_width().min(360.0);
            kit::form_label(ui, "trace_id（完整或留空）");
            kit::form_input(ui, &mut self.tr_trace_id, "例如 t-1730000000-ab12", fw);
            kit::form_label(ui, "会话 id");
            kit::form_input(ui, &mut self.tr_session, "session_id", fw);
            kit::form_label(ui, "商家 id");
            kit::form_input(ui, &mut self.tr_merchant, "商家 / 店铺 id", fw);
            kit::form_label(ui, "模型名");
            kit::form_input(ui, &mut self.tr_model, "例如 gpt-4o-mini", fw);
            kit::form_label(ui, "端（visitor / merchant / support / server，留空 = 全部）");
            kit::form_input(ui, &mut self.tr_client, "visitor", fw);
            kit::form_label(ui, "小妖（baibu 等，留空 = 全部）");
            kit::form_input(ui, &mut self.tr_monster, "baibu", fw);
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.tr_failed_only, "只看失败");
                ui.add_space(12.0);
                ui.checkbox(&mut self.tr_archive, "含归档（warning 及以上）");
            });
            ui.horizontal(|ui| {
                ui.label("最低级别");
                egui::ComboBox::from_id_salt("tr_min_level")
                    .selected_text(self.tr_min_level.clone())
                    .show_ui(ui, |ui| {
                        for lv in ["全部", "debug", "info", "warning", "error"] {
                            ui.selectable_value(&mut self.tr_min_level, lv.to_string(), lv);
                        }
                    });
                ui.add_space(12.0);
                ui.label("最多条数");
                let mut lim = self.tr_limit as i32;
                if ui.add(egui::DragValue::new(&mut lim).range(1..=1000)).changed() {
                    self.tr_limit = lim.max(1) as usize;
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if kit::primary_button(ui, "查询", kit::C_TEAL).clicked() {
                    self.do_trace_query();
                }
                if kit::ghost_button(ui, "导出 JSONL").clicked() {
                    self.do_trace_export();
                }
                if !self.tr_status.is_empty() {
                    ui.label(RichText::new(&self.tr_status).size(kit::FS_SUB).color(kit::C_GREY));
                }
            });
        });

        // ---- 列表 ----
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("记录列表（最新在前）").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            if self.tr_rows.is_empty() {
                ui.label(RichText::new("还没有加载记录：点上面的「查询」，或等客户端上报。").size(kit::FS_SUB).color(kit::C_GREY));
            }
            let rows = self.tr_rows.clone();
            for r in rows {
                let when = ms_to_local(&r.received_ms);
                let lv = r.level();
                let head = format!(
                    "[{}] {} · {} · {} · {} · {}ms{}",
                    lv.as_str(),
                    when,
                    if r.client.is_empty() { "?" } else { r.client.as_str() },
                    if r.monster_name.is_empty() { r.monster.as_str() } else { r.monster_name.as_str() },
                    if r.answer_source.is_empty() { "-" } else { r.answer_source.as_str() },
                    r.timings.server_ms,
                    if r.failed { " · 失败" } else { "" },
                );
                let q: String = r.question.chars().take(60).collect();
                let label = if q.is_empty() { head.clone() } else { format!("{head}\n问：{q}") };
                let color = match lv {
                    sanguai_infrastructure::trace::Level::Error => red,
                    sanguai_infrastructure::trace::Level::Warning => {
                        egui::Color32::from_rgb(200, 140, 40)
                    }
                    _ if r.failed => red,
                    _ => kit::C_TEAL,
                };
                let btn = egui::Button::new(RichText::new(label).size(kit::FS_SUB).color(color))
                .fill(egui::Color32::TRANSPARENT)
                .stroke(egui::Stroke::NONE);
                if ui.add(btn).clicked() {
                    self.tr_selected = Some(r.clone());
                }
            }
        });

        // ---- 详情 ----
        if let Some(r) = self.tr_selected.clone() {
            self.trace_detail(ui, &r);
        }

        // ---- 配置 ----
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("追踪配置（后台可调，不写死）").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            ui.checkbox(&mut self.trace_cfg.enabled, "记录全链路追踪");
            ui.checkbox(&mut self.trace_cfg.redact, "敏感信息打码（手机号 / 身份证等）");
            ui.add_space(6.0);
            let fw = ui.available_width().min(420.0);
            kit::form_label(ui, "落盘目录（留空 = 程序同目录 logs/traces）");
            kit::form_input(ui, &mut self.trace_cfg.dir, "例如 D:\\sanguai\\logs\\traces", fw);
            ui.horizontal(|ui| {
                ui.label("单文件上限（MB）");
                let mut mb = (self.trace_cfg.max_file_bytes / (1024 * 1024)).max(1);
                if ui.add(egui::DragValue::new(&mut mb).range(1..=1024)).changed() {
                    self.trace_cfg.max_file_bytes = mb * 1024 * 1024;
                }
                ui.add_space(12.0);
                ui.label("保留天数（0 = 不清理）");
                let mut rd = self.trace_cfg.retention_days;
                if ui.add(egui::DragValue::new(&mut rd).range(0..=3650)).changed() {
                    self.trace_cfg.retention_days = rd;
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if kit::primary_button(ui, "保存配置", kit::C_TEAL).clicked() {
                    self.do_trace_save_cfg();
                }
                if kit::ghost_button(ui, "按保留天数清理一次").clicked() {
                    self.do_trace_prune();
                }
            });
        });

        // ---- 保留策略 / 归档 ----
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("保留策略与归档（满期只降级、不粗暴删光）").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "热数据保留期满后自动走归档：warning / error 长期留着当故障线索，info / debug 清掉。",
                )
                .size(kit::FS_SUB)
                .color(kit::C_GREY),
            );
            ui.add_space(6.0);
            let fw = ui.available_width().min(420.0);
            kit::form_label(ui, "归档目录（留空 = 落盘目录下 archive/）");
            kit::form_input(ui, &mut self.trace_cfg.archive_dir, "例如 D:\\sanguai\\logs\\traces\\archive", fw);
            ui.horizontal(|ui| {
                ui.label("归档保留级别");
                egui::ComboBox::from_id_salt("tr_keep_level")
                    .selected_text(self.trace_cfg.archive_keep_level.clone())
                    .show_ui(ui, |ui| {
                        for lv in ["warning", "error"] {
                            ui.selectable_value(
                                &mut self.trace_cfg.archive_keep_level,
                                lv.to_string(),
                                lv,
                            );
                        }
                    });
                ui.add_space(12.0);
                ui.label("清理间隔（小时，0 = 只启动/保存时清）");
                let mut h = self.trace_cfg.prune_every_hours;
                if ui.add(egui::DragValue::new(&mut h).range(0..=720)).changed() {
                    self.trace_cfg.prune_every_hours = h;
                }
            });
            ui.horizontal(|ui| {
                ui.label("归档体积上限（MB）");
                let mut mb = (self.trace_cfg.archive_max_bytes / (1024 * 1024)).max(1);
                if ui.add(egui::DragValue::new(&mut mb).range(1..=102400)).changed() {
                    self.trace_cfg.archive_max_bytes = mb * 1024 * 1024;
                }
                ui.add_space(12.0);
                ui.checkbox(&mut self.trace_cfg.disk_alert, "磁盘接近上限时后台告警");
            });
            ui.add_space(8.0);
            if kit::primary_button(ui, "保存保留策略", kit::C_TEAL).clicked() {
                self.do_trace_save_cfg();
            }
        });

        // ---- 最近一次清理报告 ----
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("最近一次清理").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            match self.traces.last_cleanup() {
                None => {
                    ui.label(
                        RichText::new("还没有清理记录：启动或保存配置后会跑一轮。")
                            .size(kit::FS_SUB)
                            .color(kit::C_GREY),
                    );
                }
                Some(r) => {
                    let archive_alert = stats.get("archive_alert").and_then(|v| v.as_bool()).unwrap_or(false);
                    ui.label(
                        RichText::new(format!(
                            "时间 {} · 切点 {} · 满期 {} 条 · 清掉 {} 条 · 归档保留 {} 条",
                            ms_to_local(&r.at_ms),
                            ms_to_local(&r.cutoff_ms),
                            r.total,
                            r.cleared,
                            r.kept
                        ))
                        .size(kit::FS_SUB),
                    );
                    ui.label(
                        RichText::new(format!(
                            "归档目录：{} · {} 个文件 · {} MB / 上限 {} MB · 约 {} 条",
                            self.traces.archive_dir().display(),
                            r.archive_files,
                            r.archive_bytes / (1024 * 1024),
                            self.trace_cfg.archive_max_bytes / (1024 * 1024),
                            r.archive_records
                        ))
                        .size(12.0)
                        .color(kit::C_GREY),
                    );
                    if r.disk_cleared > 0 {
                        ui.label(
                            RichText::new(format!(
                                "磁盘兜底：归档超限，已删最老归档 {} 条。",
                                r.disk_cleared
                            ))
                            .size(12.0)
                            .color(red),
                        );
                    }
                    if archive_alert && self.trace_cfg.disk_alert {
                        ui.label(
                            RichText::new("⚠ 归档体积已到上限的 90%：建议调大上限或缩短保留天数。")
                                .size(kit::FS_SUB)
                                .color(red),
                        );
                    }
                    if !r.note.is_empty() {
                        ui.label(RichText::new(&r.note).size(12.0).color(kit::C_GREY));
                    }
                }
            }
        });
    }

    fn trace_detail(&self, ui: &mut egui::Ui, r: &sanguai_infrastructure::trace::TraceRecord) {
        let red = egui::Color32::from_rgb(200, 60, 50);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("详情").size(kit::FS_SECTION).strong().color(kit::C_TEAL));
            ui.label(
                RichText::new(format!(
                    "级别：{} · trace_id：{} · 会话：{} · 商家：{} · 端：{} · 渠道：{}",
                    r.level().as_str(),
                    r.trace_id,
                    r.session_id,
                    r.merchant_id,
                    r.client,
                    r.context
                ))
                .size(kit::FS_SUB)
                .color(kit::C_GREY),
            );

            // 分块零：哪一段断的 / 端侧检查点
            let stage = if r.fault_stage.is_empty() { "unknown" } else { r.fault_stage.as_str() };
            let stage_txt = fault_stage_name(stage);
            let ok = stage == "ok" && !r.failed;
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("分段：{}（{}）", stage, stage_txt))
                    .size(13.5)
                    .strong()
                    .color(if ok { kit::C_TEAL } else { red }),
            );
            if !r.fault_hint.is_empty() {
                ui.label(RichText::new(&r.fault_hint).size(kit::FS_SUB).color(if ok { kit::C_GREY } else { red }));
            }
            if !r.client_hops.is_empty() {
                block_title(ui, "端侧检查点（客户端沿途记录）");
                for h in &r.client_hops {
                    ui.label(RichText::new(format!("· {h}")).size(12.0).color(kit::C_GREY));
                }
            }

            // 分块一：用户问题
            block_title(ui, "① 用户问题");
            ui.label(
                RichText::new(format!(
                    "时间 {} · 小妖 {}（{}）",
                    ms_to_local(&r.question_ms),
                    monster_name(&r.monster),
                    r.monster
                ))
                .size(kit::FS_SUB)
                .color(kit::C_GREY),
            );
            ui.label(RichText::new(&r.question).size(14.0));

            // 分块二：模型思考
            block_title(ui, "② 模型思考轨迹");
            if r.model_calls.is_empty() {
                ui.label(RichText::new("本次没有调用模型（本地知识库直接回答）。").size(kit::FS_SUB).color(kit::C_GREY));
            }
            for (i, c) in r.model_calls.iter().enumerate() {
                ui.label(
                    RichText::new(format!(
                        "#{} {} · 来源 {}（{}）· 通道 {} · 提示词版本 {} · HTTP {} · 首次 {}ms / 总 {}ms · 重试 {}",
                        i + 1,
                        c.model,
                        c.source_id,
                        if c.source_kind == "dedicated" { "该小妖专属" } else { "全局默认" },
                        c.via,
                        c.system_version,
                        c.http_status,
                        c.first_attempt_ms,
                        c.total_ms,
                        c.retries,
                    ))
                    .size(12.0)
                    .color(kit::C_GREY),
                );
                if let Some(u) = &c.usage {
                    ui.label(RichText::new(format!("token：{u}")).size(11.5).color(kit::C_GREY));
                }
                if !c.base_url.is_empty() {
                    ui.label(
                        RichText::new(format!("模型地址：{}", c.base_url))
                            .size(11.5)
                            .color(kit::C_GREY),
                    );
                }
                // 实际发出的提示词原文（排查「是不是人设 / 上下文跑偏了」直接看这里）。
                if !c.system_prompt.is_empty() {
                    ui.collapsing("实际发出的 system 提示词", |ui| {
                        ui.label(RichText::new(&c.system_prompt).size(12.0));
                    });
                }
                if !c.user_prompt.is_empty() {
                    ui.collapsing("实际发出的用户消息", |ui| {
                        ui.label(RichText::new(&c.user_prompt).size(12.0));
                    });
                }
                if !c.answer.is_empty() {
                    ui.collapsing("模型返回原文", |ui| {
                        ui.label(RichText::new(&c.answer).size(12.0));
                    });
                }
                if c.reasoning.returned {
                    ui.label(RichText::new("reasoning：").size(kit::FS_SUB).strong().color(kit::C_TEAL));
                    ui.label(RichText::new(&c.reasoning.text).size(kit::FS_SUB));
                } else {
                    ui.label(
                        RichText::new(format!("reasoning：无（字段 {}）", c.reasoning.field))
                            .size(12.0)
                            .color(kit::C_GREY),
                    );
                }
                // 原始请求 / 原始响应原文（密钥已打码）：后台直接看到实际发出去 / 收回来的 JSON。
                if !c.raw_request.is_empty() {
                    ui.collapsing("原始请求（JSON，密钥已打码）", |ui| {
                        ui.label(RichText::new(&c.raw_request).size(11.5).monospace());
                    });
                }
                if !c.raw_response.is_empty() {
                    ui.collapsing("原始响应（JSON，密钥已打码）", |ui| {
                        ui.label(RichText::new(&c.raw_response).size(11.5).monospace());
                    });
                }
                if !c.ok {
                    ui.label(RichText::new(format!("调用失败：{}", c.error)).size(12.0).color(red));
                }
            }

            // 分块三：模型回答
            block_title(ui, "③ 模型回答 / 最终回复");
            ui.label(
                RichText::new(format!(
                    "来源：{}",
                    if r.answer_source.is_empty() { "-" } else { r.answer_source.as_str() }
                ))
                    .size(kit::FS_SUB)
                    .color(kit::C_GREY),
            );
            ui.label(RichText::new(&r.answer).size(14.0));

            // 分块四：链路耗时
            block_title(ui, "④ 链路耗时");
            let model_ms = if r.timings.model_ms > 0 {
                r.timings.model_ms as i64
            } else {
                r.model_calls.iter().map(|c| c.total_ms as i64).sum()
            };
            ui.label(
                RichText::new(format!(
                    "客户端提问 {} → 服务端收到 {} → 总处理 {}ms（模型 {}ms）",
                    ms_to_local(&r.question_ms),
                    ms_to_local(&r.received_ms),
                    r.timings.server_ms,
                    model_ms,
                ))
                .size(kit::FS_SUB)
                .color(kit::C_GREY),
            );

            // 分块五：报错
            block_title(ui, "⑤ 报错");
            if r.failed {
                ui.label(RichText::new(format!("本次失败：{}", r.error)).size(13.0).color(red));
            } else {
                ui.label(RichText::new("无报错。").size(kit::FS_SUB).color(kit::C_GREY));
            }
            if !r.notes.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new("附注：").size(kit::FS_SUB).strong().color(kit::C_TEAL));
                for n in &r.notes {
                    ui.label(RichText::new(format!("· {n}")).size(12.0).color(kit::C_GREY));
                }
            }
        });
    }

    /// 「日志 / 轨迹」：各端回传的运行日志（哪一段断了看这里）+ 提示去哪儿看整条 trace。
    fn view_run_logs(&mut self, ui: &mut egui::Ui) {
        let red = egui::Color32::from_rgb(200, 60, 50);
        let orange = egui::Color32::from_rgb(200, 140, 40);
        kit::header(
            ui,
            "日志 / 轨迹",
            "游客端 / 商家端 / 客服端把运行日志和错误按批回传到这里；模型思考轨迹去「全链路追踪」按 trace_id 看",
            "平台上下文",
        );

        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(
                    "判断「**哪一段断的**」（五段一一对应）：\n\
                     · 端侧发起：这里连一条该端的日志都没有 → 端没发出去（上传开关没开 / 端被关）\n\
                     · 网络传输：有「请求发起」但没有「收到回答」，且服务端没收到 → 本机断网 / 地址配错\n\
                     · 后台接收：请求到了服务端但控制层没路由成功 → 看「请求到了但没路由」\n\
                     · 模型调用：有「模型调用失败」/ 401 / 429 / 超时 → key 失效、限流或模型地址错\n\
                     · 回复渲染：模型已经答出来，但回答没交回给端（服务端返回失败）→ 看渲染 / 回传报错\n\
                     · 「全链路追踪」里没有对应 trace_id → 服务端追踪落盘失败（server_store）",
                )
                .size(kit::FS_SUB)
                .color(kit::C_GREY),
            );
            if !self.rl_stored_path.is_empty() {
                ui.label(
                    RichText::new(format!("落盘位置：{}", self.rl_stored_path))
                        .size(11.5)
                        .color(kit::C_GREY),
                );
            }
        });

        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("筛选").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            let fw = ui.available_width().min(360.0);
            kit::form_label(ui, "端（app）");
            egui::ComboBox::from_id_salt("rl_app")
                .selected_text(if self.rl_app.is_empty() { "全部".to_string() } else { self.rl_app.clone() })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.rl_app, String::new(), "全部");
                    for a in ["visitor", "merchant", "support", "server"] {
                        ui.selectable_value(&mut self.rl_app, a.to_string(), a);
                    }
                });
            kit::form_label(ui, "trace_id（只看某一次提问）");
            kit::form_input(ui, &mut self.rl_trace_id, "留空 = 全部；可粘贴「全链路追踪」里的 trace_id", fw);
            kit::form_label(ui, "关键字（频道 / 正文）");
            kit::form_input(ui, &mut self.rl_q, "例如 超时 / 401 / 模型调用", fw);
            ui.horizontal(|ui| {
                ui.label("时间");
                egui::ComboBox::from_id_salt("rl_range")
                    .selected_text(self.rl_range.clone())
                    .show_ui(ui, |ui| {
                        for r in ["全部", "近 10 分钟", "近 1 小时", "今天"] {
                            ui.selectable_value(&mut self.rl_range, r.to_string(), r);
                        }
                    });
                ui.add_space(12.0);
                ui.label("最低级别");
                egui::ComboBox::from_id_salt("rl_min_level")
                    .selected_text(self.rl_min_level.clone())
                    .show_ui(ui, |ui| {
                        for lv in ["全部", "debug", "info", "warning", "error"] {
                            ui.selectable_value(&mut self.rl_min_level, lv.to_string(), lv);
                        }
                    });
                ui.add_space(12.0);
                ui.label("最多条数");
                let mut lim = self.rl_limit as i32;
                if ui.add(egui::DragValue::new(&mut lim).range(1..=5000)).changed() {
                    self.rl_limit = lim.max(1) as usize;
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if kit::primary_button(ui, "查询", kit::C_TEAL).clicked() {
                    self.do_run_logs_query();
                }
                if !self.rl_status.is_empty() {
                    ui.label(RichText::new(&self.rl_status).size(kit::FS_SUB).color(kit::C_GREY));
                }
            });
        });

        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("运行日志（最新在前）").size(16.0).strong().color(kit::C_TEAL));
            ui.add_space(4.0);
            if self.rl_rows.is_empty() {
                ui.label(
                    RichText::new("还没有日志：点「查询」；若一直空，先看客户端是不是没连上后台 / 没开上报。")
                        .size(kit::FS_SUB)
                        .color(kit::C_GREY),
                );
            }
            for row in self.rl_rows.clone() {
                let app = row.get("app").and_then(|v| v.as_str()).unwrap_or("?");
                let level = row.get("level").and_then(|v| v.as_str()).unwrap_or("info");
                let channel = row.get("channel").and_then(|v| v.as_str()).unwrap_or("");
                let msg = row.get("message").and_then(|v| v.as_str()).unwrap_or("");
                let ts = row.get("ts").and_then(|v| v.as_i64()).unwrap_or(0);
                let tid = row.get("trace_id").and_then(|v| v.as_str()).unwrap_or("");
                let color = match level {
                    "error" | "critical" | "fatal" => red,
                    "warning" | "warn" => orange,
                    _ => kit::C_GREY,
                };
                let head = if tid.is_empty() {
                    format!("[{level}] {} · {app} · {channel}", ms_to_local(&ts))
                } else {
                    format!("[{level}] {} · {app} · {channel} · trace {tid}", ms_to_local(&ts))
                };
                // 点一行 → 详情面板（原始请求 / 原始响应原文，排查直接看）。
                let selected = ui
                    .selectable_label(false, RichText::new(format!("{head}\n{msg}")).size(12.0).color(color))
                    .clicked();
                if selected {
                    self.rl_selected = Some(row.clone());
                }
                ui.add_space(2.0);
            }
        });

        // 详情面板：这条日志的完整原文（含原始请求 / 原始响应）。
        if let Some(sel) = self.rl_selected.clone() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let app = sel.get("app").and_then(|v| v.as_str()).unwrap_or("?");
                let level = sel.get("level").and_then(|v| v.as_str()).unwrap_or("info");
                let channel = sel.get("channel").and_then(|v| v.as_str()).unwrap_or("");
                let ts = sel.get("ts").and_then(|v| v.as_i64()).unwrap_or(0);
                ui.label(
                    RichText::new(format!("日志详情 · [{level}] {app} · {channel} · {}", ms_to_local(&ts)))
                        .size(kit::FS_BODY)
                        .strong()
                        .color(kit::C_TEAL),
                );
                let tid = sel.get("trace_id").and_then(|v| v.as_str()).unwrap_or("");
                if !tid.is_empty() {
                    ui.label(RichText::new(format!("trace_id：{tid}")).size(12.0).color(kit::C_GREY));
                    if kit::primary_button(ui, "只看这次提问的日志", kit::C_TEAL).clicked() {
                        self.rl_trace_id = tid.to_string();
                        self.do_run_logs_query();
                    }
                }
                if let Some(m) = sel.get("message").and_then(|v| v.as_str()) {
                    ui.add_space(4.0);
                    ui.collapsing("日志正文", |ui| {
                        ui.label(RichText::new(m).size(12.0));
                    });
                }
                // 日志行里没有原始请求 / 响应（那是模型调用的字段，不在这条日志里）。
                // 不摆假的折叠框，直接告诉排查人去哪看。
                ui.label(
                    RichText::new(
                        "这条日志对应的原始请求 / 原始响应，在「全链路追踪」里按 trace_id 打开那条记录、\
                         展开模型调用即可看到（密钥已打码）。",
                    )
                    .size(11.5)
                    .color(kit::C_GREY),
                );
                ui.add_space(4.0);
                ui.collapsing("完整原文（JSON）", |ui| {
                    let pretty =
                        serde_json::to_string_pretty(&sel).unwrap_or_else(|_| sel.to_string());
                    ui.label(RichText::new(pretty).size(11.5).monospace());
                });
                if kit::primary_button(ui, "收起详情", kit::C_GREY).clicked() {
                    self.rl_selected = None;
                }
            });
        }
    }

    fn do_run_logs_query(&mut self) {
        let min_level = if self.rl_min_level == "全部" {
            String::new()
        } else {
            self.rl_min_level.clone()
        };
        let q = sanguai_infrastructure::admin_api::ReceivedLogQuery {
            app: self.rl_app.clone(),
            min_level,
            q: self.rl_q.clone(),
            trace_id: self.rl_trace_id.clone(),
            since_ms: logs_range_since_ms(&self.rl_range),
            until_ms: None,
            limit: self.rl_limit,
        };
        let v = sanguai_infrastructure::admin_api::query_received_logs(&q);
        self.rl_rows = v
            .get("items")
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default();
        self.rl_stored_path = v
            .get("stored_path")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let count = v.get("count").and_then(|x| x.as_u64()).unwrap_or(0);
        let scanned = v.get("scanned").and_then(|x| x.as_u64()).unwrap_or(0);
        self.rl_status = format!("查到 {count} 条（回看 {scanned} 行）");
        // 上次选中的那条不在新结果里就收起详情，避免看着跟列表对不上。
        self.rl_selected = None;
    }

    fn view_logs(&mut self, ui: &mut egui::Ui) {        kit::header(ui, "咨询记录", "今天每一次提问都在这里", "平台上下文");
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
                        match rec.source.as_str() {
                            "ai" => "AI增强",
                            "fallback" => "未命中·兜底",
                            "quota" => "额度提示",
                            _ => "本地知识库",
                        }
                    ))
                    .size(kit::FS_SUB)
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

/// 故障分段 → 排查人看得懂的一句话。
fn fault_stage_name(stage: &str) -> &'static str {
    match stage {
        "ok" => "整条链路正常，没有断点",
        "client_send" => "客户端没把请求发出去（本机网络 / 地址配错 / 端被关）",
        "control_route" => "请求到了服务端，但控制层没路由成功",
        "model_key" => "模型密钥失效或没有权限（key 不对 / 额度没了）",
        "model_timeout" => "模型调用超时（模型慢 / 网络卡）",
        "model_limit" => "模型被限流或超额（429 / 频率超限）",
        "model_error" => "模型接口报错（其它 4xx / 5xx 或返回格式不对）",
        "render_reply" => "模型答出来了，但回答没交回给端（渲染 / 回传失败）",
        "server_store" => "模型答了，但服务端追踪没落盘",
        "unknown" => "判不准：看下面的检查点和报错原文",
        _ => "未知分段",
    }
}

/// 后台展示用的分块小标题。
fn block_title(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).size(14.5).strong().color(kit::C_TEAL));
    ui.add_space(2.0);
}

/// UTC 毫秒 → `YYYY-MM-DD HH:MM:SS`（本地展示；空 = "-"）。
fn ms_to_local(ms: &i64) -> String {
    if *ms <= 0 {
        return "-".to_string();
    }
    match chrono::DateTime::from_timestamp_millis(*ms) {
        Some(dt) => dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string(),
        None => "-".to_string(),
    }
}

/// 日志页「时间」筛选项 → `since_ms`（None = 不限）。截止时间不设，
/// 看的是「从现在往前推」。
fn logs_range_since_ms(range: &str) -> Option<i64> {
    use chrono::{Local, TimeZone};
    let now = Local::now();
    match range {
        "近 10 分钟" => Some(now.timestamp_millis() - 10 * 60 * 1000),
        "近 1 小时" => Some(now.timestamp_millis() - 60 * 60 * 1000),
        "今天" => {
            let midnight = now.date_naive().and_hms_opt(0, 0, 0)?;
            Some(Local.from_local_datetime(&midnight).single()?.timestamp_millis())
        }
        _ => None,
    }
}

/// 导出文件名用的时间戳（UTC，无特殊字符）。
fn utc_stamp() -> String {
    chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string()
}

/// 额度审计里的店铺展示名：空串统一写成「未绑定店铺」。
fn shop_label(shop_id: &str) -> &str {
    if shop_id.trim().is_empty() {
        "未绑定店铺"
    } else {
        shop_id
    }
}
