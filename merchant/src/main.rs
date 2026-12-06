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
use sanguai_infrastructure::api_contract::{
    MerchantMonsterView, MerchantQuotaView, MerchantSessionView,
};
use sanguai_infrastructure::client_trace;
use sanguai_infrastructure::http_client::HttpBackendClient;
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
    /// 自动回复记录：游客问了什么、小妖怎么答的（需求③，商家要看得见）
    AutoReplies,
    Register,
    Qa,
    Stats,
    Settings,
}

/// 商家手工会话三态：唯一真源是后台会话 `state`，这里只是界面阶段的映射。
#[derive(PartialEq, Clone, Copy)]
enum HandoffPhase {
    /// `bot`：小妖自动回复，输入框锁定
    Bot,
    /// `waiting_human`：已转人工、等待接单，按钮不可重复点
    Waiting,
    /// `human`：商家在人工回复，输入框解锁
    Human,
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
    /// 机器人问答通道。待接线：目前界面只提供「人工回复」（compose_* 各分支都走
    /// do_merchant_reply），这条自动问答链路保留着，等商家端恢复「直接问小妖」入口再启。
    #[allow(dead_code)]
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
    // 套餐额度（第 22 项 + 单店自营改造）：套餐名 / 已用 / 剩余全部由后台算好，
    // 走 `/v1/merchant/quota`，前端一个数字都不硬编码。
    quota: Option<MerchantQuotaView>,
    /// 评审第 8 项：额度查过一次但没拿到（后台不在线 / 请求失败）。
    /// 有它就不再一直显示「正在读取…」，改为给一句可讲清楚的状态。
    quota_failed: bool,
    quota_rx: Receiver<Result<MerchantQuotaView, String>>,
    quota_tx: Sender<Result<MerchantQuotaView, String>>,
    next_quota_poll: std::time::Instant,
    /// 上次看到的额度：用尽那一刻只发一次 quota_exhausted，不刷屏。
    last_quota_remaining: Option<u64>,
    /// 本店运维快照（小妖配置 / 会话状态 / 自动回复记录）的轮询通道，
    /// 三类数据一次请求各自拉到，后台在线时 5 秒一轮。
    ops_rx: Receiver<MerchantOpsPoll>,
    ops_tx: Sender<MerchantOpsPoll>,
    next_ops_poll: std::time::Instant,
    /// 本店值班小妖配置（GET `/v1/merchant/shops/{id}/monster`）
    monster_cfg: Option<MerchantMonsterView>,
    monster_status: String,
    /// 当前会话：`state` 决定界面处于自动回复中 / 转人工中 / 人工回复中
    session: Option<MerchantSessionView>,
    session_status: String,
    /// 商家点过「转人工」但后台还没回同步结果时的过渡态（点一下就锁住按钮，
    /// 防连点；后台确认后以拿到的那份会话视图为准）。
    handoff_pending: bool,
    /// 本店自动回复记录（游客问 + 小妖答）
    auto_replies: Vec<ConsultationRecord>,
    auto_status: String,
    /// 自动回复记录上次成功拉取的时刻（界面上给出「几秒前刷新」的依据）
    auto_fetched_ms: Option<i64>,
    /// 已并进消息流的人工回复最大 seq：轮询时只补新回复，不重复追加。
    last_session_reply_seq: u64,
}

/// 一次运维轮询的产物：小妖配置 / 会话 / 自动回复，三者互不阻塞。
struct MerchantOpsPoll {
    monster: Result<MerchantMonsterView, String>,
    session: Result<MerchantSessionView, String>,
    auto: Result<Vec<ConsultationRecord>, String>,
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
        let (ops_tx, ops_rx) = std::sync::mpsc::channel();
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
            quota_failed: false,
            quota_rx,
            quota_tx,
            next_quota_poll: std::time::Instant::now(),
            last_quota_remaining: None,
            ops_rx,
            ops_tx,
            next_ops_poll: std::time::Instant::now(),
            monster_cfg: None,
            monster_status: String::new(),
            session: None,
            session_status: String::new(),
            handoff_pending: false,
            auto_replies: Vec::new(),
            auto_status: String::new(),
            auto_fetched_ms: None,
            last_session_reply_seq: 0,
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
        self.session = None;
        self.session_status.clear();
        self.handoff_pending = false;
        self.auto_replies.clear();
        self.auto_status.clear();
        self.auto_fetched_ms = None;
        self.last_session_reply_seq = 0;
        self.monster_cfg = None;
        self.monster_status.clear();
        self.next_ops_poll = std::time::Instant::now();
        // 换店后额度是另一格：清掉上一家的数字与失败标记，立即重查。
        self.quota = None;
        self.quota_failed = false;
        self.next_quota_poll = std::time::Instant::now();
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
        while let Ok(res) = self.quota_rx.try_recv() {
            let q = match res {
                Ok(q) => q,
                Err(_) => {
                    // 评审第 8 项：一次没取到就标失败，界面按真实状态显示，
                    // 不再永远停在「正在读取套餐额度…」。
                    self.quota_failed = true;
                    continue;
                }
            };
            // 用尽：商家端记一次 quota_exhausted（不刷屏）。套餐标识 / 总数 / 已用
            // 现在都由后台的 `/v1/merchant/quota` 一并给出，不再留空。
            if q.quota_remaining == 0 && self.last_quota_remaining != Some(0) {
                telemetry::track(EventProps::QuotaExhausted(QuotaExhaustedProps {
                    plan_id: q.plan_id.clone(),
                    quota_total: q.quota_total,
                    quota_used: q.quota_used,
                }));
                applog::info("额度", format!("{} 今日额度已用完", q.plan_name));
            }
            self.last_quota_remaining = Some(q.quota_remaining);
            self.quota_failed = false;
            self.quota = Some(q);
        }
        let now = std::time::Instant::now();
        if now >= self.next_quota_poll {
            self.next_quota_poll = now + std::time::Duration::from_secs(15);
            // 额度按店记：带上本店 id 只取本店那一格，没有绑店就不轮询。
            let conn: ConnConfig = self.store.get("conn").unwrap_or_default();
            if let Some(shop_id) = self.bound.clone() {
                let tx = self.quota_tx.clone();
                std::thread::spawn(move || {
                    // 单店自营视图：套餐名 + 已用 + 剩余，一个接口全给。
                    let q = HttpBackendClient::new(&conn)
                        .merchant_quota(&shop_id)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(q);
                });
            }
        }
    }

    /// 本店运维轮询：小妖配置 / 会话状态 / 自动回复记录。
    ///
    /// 一次线程里串三个请求（后台在本机，开销可忽略），后台不在线就整轮跳过、
    /// 保留上一次成功值；会话视图变了要同步刷新消息流。
    fn poll_ops(&mut self) {
        while let Ok(p) = self.ops_rx.try_recv() {
            match p.monster {
                Ok(v) => {
                    self.monster_cfg = Some(v);
                    self.monster_status.clear();
                }
                Err(e) => self.monster_status = format!("取小妖配置失败：{e}"),
            }
            match p.session {
                Ok(v) => {
                    let changed = self
                        .session
                        .as_ref()
                        .map(|s| s.state != v.state || s.replies.len() != v.replies.len())
                        .unwrap_or(true);
                    self.session = Some(v);
                    self.session_status.clear();
                    if changed {
                        self.apply_session_to_chat();
                    }
                }
                Err(e) => self.session_status = format!("取会话状态失败：{e}"),
            }
            match p.auto {
                Ok(list) => {
                    self.auto_replies = list;
                    self.auto_status.clear();
                    self.auto_fetched_ms = Some(now_ms());
                }
                Err(e) => self.auto_status = format!("取自动回复记录失败：{e}"),
            }
        }
        let now = std::time::Instant::now();
        if now < self.next_ops_poll {
            return;
        }
        self.next_ops_poll = now + std::time::Duration::from_secs(5);
        let Some(shop_id) = self.bound.clone() else {
            return;
        };
        let conn: ConnConfig = self.store.get("conn").unwrap_or_default();
        let tx = self.ops_tx.clone();
        std::thread::spawn(move || {
            let client = HttpBackendClient::new(&conn);
            let p = MerchantOpsPoll {
                monster: client.merchant_monster(&shop_id),
                session: client.merchant_session(&shop_id),
                auto: client.merchant_auto_replies(&shop_id, 20),
            };
            let _ = tx.send(p);
        });
    }

    /// 把后台给的人工会话视图并进本店消息流。
    ///
    /// 消息流只有两只角色：游客（Role::User）与小妖（Role::Bot）。商家人工回复
    /// 也落在 Role::Bot 上，用 tag「人工回复」把两者区分开（不新增角色，免动 kit）。
    /// 这里按会话 `replies` 的 seq 增量补进消息流，避免每次轮询重复追加。
    fn apply_session_to_chat(&mut self) {
        let Some(sess) = self.session.clone() else {
            return;
        };
        let Some(shop) = self.shop_full.clone() else {
            return;
        };
        let before = self.chat.msgs.len();
        for r in &sess.replies {
            if r.seq <= self.last_session_reply_seq {
                continue;
            }
            self.chat.msgs.push(ChatMessage {
                role: Role::Bot,
                text: r.text.clone(),
                tag: Some("人工回复".to_string()),
            });
        }
        if let Some(last) = sess.replies.last() {
            self.last_session_reply_seq = last.seq;
        }
        if self.chat.msgs.len() != before {
            self.save_chat();
            applog::info(
                "商家",
                format!(
                    "会话 {} 状态={} 人工回复 {} 条（店铺 {}）",
                    sess.session_id,
                    sess.state,
                    sess.replies.len(),
                    shop.id
                ),
            );
        }
    }

    fn save_chat(&self) {
        if let Some(id) = self.bound.clone() {
            self.store.put(&format!("chat:shop:{id}"), &self.chat.msgs);
        }
    }

    /// 商家端直接向小妖提问。待接线：现在只有人工回复入口（见 compose_human），
    /// 这个自动问答流程暂时没有调用点，保留以免删除整条链路；界面恢复入口时接上。
    #[allow(dead_code)]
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
            // 全链路追踪（旁路）：与服务端同一个 trace_id，商家端只补客户端观感。
            let trace = client_trace::start("merchant", "shop", &id, &monster, &text, "");
            // 旁路：这个工作线程之后写的日志都挂到本次 trace_id 上（后台按 trace_id
            // 把「端发起 → 后台 → 模型 → 回答」串成一根线），不改界面逻辑。
            client_trace::bind_thread(&trace.trace_id);
            let resp = client
                .chat_with_trace(
                    &ChatRequest {
                        context: "shop".to_string(),
                        shop_id: Some(id),
                        monster,
                        message: text,
                        device_id: None,
                        device_name: None,
                        session_id: None,
                    },
                    &trace.trace_id,
                )
                .map(|r| {
                    trace.ok(&r.answer, &r.source, t0.elapsed().as_millis() as u64);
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
                        source: if r.source == "ai" {
                            "ai".to_string()
                        } else if r.source == "fallback" {
                            "fallback".to_string()
                        } else {
                            "kb".to_string()
                        },
                        length: r.answer.chars().count() as u64,
                        latency_ms: t0.elapsed().as_millis() as u64,
                        offline: false,
                    }));
                    r
                })
                .unwrap_or_else(|e| {
                    trace.failed(&e, t0.elapsed().as_millis() as u64);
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
            } else if resp.source == "fallback" {
                "未命中·不硬答"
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

fn truncate(s: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// 回答来源 → 界面上的一句中文（v0.3.0 起服务端发 `kb` / `ai` / `fallback`）。
fn source_label(source: &str) -> &'static str {
    match source {
        "ai" => "AI增强",
        "fallback" => "未命中·不硬答",
        "quota" => "额度提示",
        _ => "本地知识库",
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
    sanguai_domain::now_ms()
}

impl eframe::App for MerchantApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.poll_quota();
        self.poll_ops();
        if self.refresh_stats && self.bound.is_some() {
            self.refresh_stats = false;
            self.load_stats();
        }
        if self.thinking {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        } else {
            // 轮询（额度 / 小妖配置 / 会话 / 自动回复）要有由头才会被驱动：
            // 没在思考时也每秒醒一次，界面上的后台状态才会跟着变。
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
        }
        let chat = self.view == View::Chat;

        // ① 顶部固定区：页眉 / 页签（聊天页再加头像台），不随消息滚动。
        egui::TopBottomPanel::top("merchant-top")
            .frame(kit::header_frame())
            .show(ctx, |ui| {
                kit::header(ui, "三小妖上岗 · 商家端", "小妖替你守店", "商家上下文");
                // 第 22 项 / 需求②：顶部常驻「套餐名 · 今日剩余 N 次（已用 M / 共 T）」。
                // 三个数字全部来自后台 `/v1/merchant/quota`，前端不做任何加减或写死。
                if let Some(q) = &self.quota {
                    let color = if q.quota_remaining == 0 { kit::C_RED } else { kit::C_GREY };
                    let txt = if q.quota_remaining == 0 {
                        format!("{} · 今日剩余 0 次（已用 {} / 共 {}）", q.plan_name, q.quota_used, q.quota_total)
                    } else {
                        format!(
                            "{} · 今日剩余 {} 次（已用 {} / 共 {}）",
                            q.plan_name, q.quota_remaining, q.quota_used, q.quota_total
                        )
                    };
                    ui.label(RichText::new(txt).size(kit::T_AUX).color(color));
                    if q.quota_remaining == 0 {
                        ui.label(RichText::new("升级套餐后即可恢复").size(kit::T_AUX).color(kit::C_RED));
                    }
                    ui.add_space(6.0);
                } else if self.bound.is_none() {
                    // 未绑定店铺：没有店就没有额度可查，直接说清楚，不显示「正在读取」。
                    ui.label(
                        RichText::new("绑定店铺后显示本店套餐额度")
                            .size(kit::T_AUX)
                            .color(kit::C_GREY),
                    );
                    ui.add_space(6.0);
                } else if self.quota_failed {
                    ui.label(
                        RichText::new("套餐额度暂未取到（后台未连接，恢复后自动刷新）")
                            .size(kit::T_AUX)
                            .color(kit::C_RED),
                    );
                    ui.add_space(6.0);
                } else {
                    ui.label(RichText::new("正在读取套餐额度…").size(kit::T_AUX).color(kit::C_GREY));
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    for (view, label) in [
                        (View::Chat, "本店客服"),
                        (View::AutoReplies, "自动回复"),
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
                        .truncate()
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
                        View::AutoReplies => self.view_auto_replies(ui),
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
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(kit::HEADER_PAD_X, kit::SP3)))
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
            ui.label(RichText::new("先绑定你的店铺").size(kit::FS_SECTION).strong().color(kit::C_TEAL));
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
        // 评审第 13 项：值班页用精简圆径（104），把省下来的高度让给消息与今日数据条。
        kit::avatar_stage_sized(
            ui,
            &self.assets,
            &monster,
            self.thinking,
            true,
            -1.0,
            Some(&format!("{} · 值班中", shop.name)),
            kit::STAGE_COMPACT_R,
        );
        // 评审第 13 项：今日咨询量 / 剩余额度 / 未转人工 → 顶部数据条（一行三格），
        // 数据全部来自已有的 stats / quota / session 轮询，不新增请求。
        self.duty_data_bar(ui);
        // 需求⑤：本店值班小妖选择。三只小妖由后台 `/monster` 接口给出（不写死
        // 名字），选中即写回后台店铺聚合，下次拉取以后台为准。
        self.view_monster_picker(ui, &shop);
    }

    /// 值班页顶部数据条（评审第 13 项）：今日咨询量 / 剩余额度 / 待人工会话。
    /// 三格都复用已有轮询结果，没有数据的那格显示「—」，不额外发请求。
    fn duty_data_bar(&mut self, ui: &mut egui::Ui) {
        let today = match &self.stats {
            Some(s) => match s.shop_total {
                Some(n) => format!("{n} 次"),
                None => format!("{} 次", s.total),
            },
            None if !self.stats_status.is_empty() => "暂时取不到".to_string(),
            None => "—".to_string(),
        };
        let remaining = match &self.quota {
            Some(q) => format!("{} / {}", q.quota_remaining, q.quota_total),
            None if self.quota_failed => "暂时取不到".to_string(),
            None => "—".to_string(),
        };
        let pending = match self.session.as_ref().map(|s| s.state.as_str()) {
            Some("waiting_human") => "1 个".to_string(),
            _ => "0 个".to_string(),
        };
        kit::data_bar(
            ui,
            &[
                ("今日咨询量", today, kit::C_INK),
                ("套餐剩余额度", remaining, kit::C_TEAL),
                ("未转人工", pending, kit::C_RED),
            ],
        );
        ui.add_space(kit::SP2);
    }

    /// 小妖选择行：当前值班 + 候选（id/名字都来自后台）。
    fn view_monster_picker(&mut self, ui: &mut egui::Ui, shop: &Shop) {
        let (current, options) = match &self.monster_cfg {
            Some(cfg) => (cfg.monster.clone(), cfg.options.clone()),
            None => (
                shop.monster.clone(),
                monsters()
                    .into_iter()
                    .map(|m| sanguai_infrastructure::api_contract::MonsterOption {
                        id: m.id.to_string(),
                        name: m.name.to_string(),
                    })
                    .collect(),
            ),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("值班小妖：").size(kit::T_AUX).color(kit::C_GREY));
            for opt in &options {
                let selected = opt.id == current;
                let btn = egui::Button::new(
                    RichText::new(&opt.name)
                        .size(13.0)
                        .color(if selected { egui::Color32::WHITE } else { kit::C_TEAL }),
                )
                .fill(if selected { kit::C_TEAL } else { kit::C_CARD })
                .stroke(egui::Stroke::new(1.0_f32, kit::C_LINE))
                .rounding(egui::Rounding::same(kit::R_PILL));
                if ui.add(btn).clicked() && !selected {
                    self.select_monster(&shop.id, &opt.id);
                }
            }
            if !self.monster_status.is_empty() {
                ui.label(RichText::new(&self.monster_status).size(kit::T_AUX).color(kit::C_RED));
            }
        });
    }

    /// 选小妖：写回后台（店铺聚合 + 身份表），成功就刷新本店快照。
    fn select_monster(&mut self, shop_id: &str, monster: &str) {
        applog::info("商家", format!("换值班小妖：店铺 {shop_id} → {monster}"));
        match self.client().set_merchant_monster(shop_id, monster) {
            Ok(v) => {
                self.monster_status.clear();
                self.monster_cfg = Some(v);
                self.shop_loaded_for = None; // 强制重取本店完整数据（含新小妖人设）
                self.ensure_shop_loaded();
                self.next_ops_poll = std::time::Instant::now();
            }
            Err(e) => self.monster_status = format!("换小妖失败：{e}"),
        }
    }

    /// 自动回复记录页（需求③）：游客问 + 小妖答，最近优先，数据来自
    /// `GET /v1/merchant/shops/{id}/auto-replies`。
    fn view_auto_replies(&mut self, ui: &mut egui::Ui) {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("自动回复记录").size(kit::FS_SECTION).strong().color(kit::C_TEAL));
                ui.add_space(8.0);
                if kit::ghost_button(ui, "立即刷新").clicked() {
                    self.next_ops_poll = std::time::Instant::now();
                }
                if let Some(ms) = self.auto_fetched_ms {
                    let ago = ((now_ms() - ms).max(0) / 1000) as u64;
                    ui.label(
                        RichText::new(format!("{ago} 秒前刷新（每 5 秒自动更新）"))
                            .size(kit::T_AUX)
                            .color(kit::C_GREY),
                    );
                }
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("这里是小妖替你回答游客的原话。要接手某场对话，去「本店客服」点转人工。")
                    .size(13.5)
                    .color(kit::C_GREY),
            );
            ui.add_space(10.0);
            if !self.auto_status.is_empty() {
                ui.label(RichText::new(&self.auto_status).size(13.0).color(kit::C_RED));
            }
            if self.bound.is_none() {
                ui.label(RichText::new("先绑定店铺才能看本店自动回复。").size(13.5).color(kit::C_GREY));
                return;
            }
            if self.auto_replies.is_empty() {
                ui.label(
                    RichText::new("本店还没有游客来问过；等第一位游客上门，小妖的回答会出现在这里。")
                        .size(13.5)
                        .color(kit::C_GREY),
                );
                return;
            }
            let list = self.auto_replies.clone();
            for r in &list {
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} · {}", monster_name(&r.monster), r.ts))
                                .size(kit::T_AUX)
                                .color(kit::C_GREY),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(source_label(&r.source))
                                .size(kit::T_AUX)
                                .color(kit::C_TEAL),
                        );
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("游客：{}", r.user)).size(13.5).color(kit::C_INK));
                    ui.add_space(2.0);
                    ui.label(RichText::new(format!("小妖：{}", r.answer)).size(13.5).color(kit::C_INK));
                });
                ui.add_space(6.0);
            }
        });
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

    /// 界面三态：后台 `state` 是唯一真源，这里只做映射
    /// `bot → 自动回复中`、`waiting_human → 转人工中`、`human → 人工回复中`、
    /// 还没开会话（None / closed）也按自动回复中处理。
    fn handoff_phase(&self) -> HandoffPhase {
        match self.session.as_ref().map(|s| s.state.as_str()) {
            Some("waiting_human") => HandoffPhase::Waiting,
            Some("human") => HandoffPhase::Human,
            _ => HandoffPhase::Bot,
        }
    }

    /// 商家端聊天页的输入区（放在底部固定面板里）。
    ///
    /// 需求④：**默认只读**。自动回复中时输入框不可打字，原位只有一个「转人工」
    /// 按钮；点了转人工（写回后台 `bot → waiting_human`）后进入「转人工中」，
    /// 人工回复中才真正解锁输入框。按钮文字 / 可点性都跟着三态走，不做两套真源。
    fn view_chat_compose(&mut self, ui: &mut egui::Ui) {
        let Some(shop) = self.shop_full.clone() else {
            return;
        };
        let phase = self.handoff_phase();
        // 状态条：让商家一眼看清现在谁在回。
        ui.horizontal(|ui| {
            let (dot, label, color) = match phase {
                HandoffPhase::Bot => ("●", "自动回复中（小妖替你值守）", kit::C_GREY),
                HandoffPhase::Waiting => ("●", "转人工中（等待接单）", kit::C_GOLD),
                HandoffPhase::Human => ("●", "人工回复中（你在回）", kit::C_TEAL),
            };
            ui.label(RichText::new(dot).size(kit::T_AUX).color(color));
            ui.label(RichText::new(label).size(kit::T_AUX).color(color));
            if let Some(s) = &self.session {
                if s.state == "waiting_human" {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("摘要：{}", truncate(&s.last_message_summary, 40)))
                            .size(kit::T_AUX)
                            .color(kit::C_GREY),
                    );
                }
            }
            if !self.session_status.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&self.session_status).size(kit::T_AUX).color(kit::C_RED));
            }
        });
        ui.add_space(6.0);
        match phase {
            HandoffPhase::Bot => self.compose_locked(ui, &shop),
            HandoffPhase::Waiting => self.compose_waiting(ui, &shop),
            HandoffPhase::Human => self.compose_human(ui, &shop),
        }
    }

    /// 自动回复中：输入区不可打字，只放「转人工」按钮。
    fn compose_locked(&mut self, ui: &mut egui::Ui, shop: &Shop) {
        ui.horizontal(|ui| {
            let mut locked = String::new();
            let hint = ui.add_enabled(
                false,
                egui::TextEdit::singleline(&mut locked)
                    .hint_text("小妖正在自动回复；要亲自接话，请先点右侧「转人工」")
                    .desired_width((ui.available_width() - 140.0).max(80.0)),
            );
            hint.on_hover_text("自动回复中，输入框锁定");
            let btn = ui.add_enabled(
                !self.handoff_pending,
                egui::Button::new(
                    RichText::new(if self.handoff_pending { "转人工中…" } else { "转人工" })
                        .color(egui::Color32::WHITE)
                        .size(kit::T_BODY),
                )
                .fill(if self.handoff_pending { kit::C_GREY } else { kit::C_TEAL })
                .stroke(egui::Stroke::NONE)
                .rounding(egui::Rounding::same(kit::R_SM))
                .min_size(egui::vec2(120.0, kit::H_CTRL)),
            );
            if btn.clicked() {
                self.start_handoff(&shop.id);
            }
        });
        ui.add_space(2.0);
        ui.label(
            RichText::new(format!(
                "本店自动回复由「{}」负责；点「转人工」后会有客服/你自己接手。",
                monster_name(&shop.monster)
            ))
            .size(kit::T_AUX)
            .color(kit::C_GREY),
        );
    }

    /// 转人工中：转人工已写回后台，输入框**已解锁**（需求④：点过转人工才可打字）；
    /// 「转人工」按钮变成不可再点的「已转人工」；发出第一句即自动接单进入人工回复中。
    fn compose_waiting(&mut self, ui: &mut egui::Ui, shop: &Shop) {
        if let Some(kit::ChatAction::Send(t)) =
            kit::chat_compose(ui, &mut self.chat, &shop.qa, false, false, None)
        {
            self.do_merchant_reply(&shop.id, t);
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            // 需求④：按钮文字与可点性跟状态一致——转人工中显示不可点的「已转人工」。
            ui.add_enabled(
                false,
                egui::Button::new(RichText::new("已转人工").color(egui::Color32::WHITE).size(kit::T_BODY))
                    .fill(kit::C_GREY)
                    .stroke(egui::Stroke::NONE)
                    .rounding(egui::Rounding::same(kit::R_SM))
                    .min_size(egui::vec2(120.0, kit::H_CTRL)),
            );
            ui.label(
                RichText::new(format!(
                    "转人工已提交（会话 shop-{}）；发送第一句即由你接手。",
                    shop.id
                ))
                .size(kit::T_AUX)
                .color(kit::C_GREY),
            );
        });
    }

    /// 人工回复中：输入框解锁，发送即 `human → human` 追加一条人工回复。
    fn compose_human(&mut self, ui: &mut egui::Ui, shop: &Shop) {
        if let Some(kit::ChatAction::Send(t)) =
            kit::chat_compose(ui, &mut self.chat, &shop.qa, false, false, None)
        {
            self.do_merchant_reply(&shop.id, t);
        }
    }

    /// 点「转人工」：写回后台 `bot → waiting_human`。
    fn start_handoff(&mut self, shop_id: &str) {
        if self.handoff_pending {
            return;
        }
        self.handoff_pending = true;
        let summary = self
            .session
            .as_ref()
            .map(|s| s.last_message_summary.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| self.chat.msgs.last().map(|m| truncate(&m.text, 60)))
            .unwrap_or_default();
        let client = self.client();
        let shop_id = shop_id.to_string();
        applog::info("商家", format!("点转人工：店铺 {shop_id} 会话 shop-{shop_id}"));
        match client.merchant_handoff(&shop_id, &summary) {
            Ok(v) => {
                let phase = v.state.clone();
                self.session = Some(v);
                self.session_status.clear();
                self.handoff_pending = false;
                self.apply_session_to_chat();
                applog::info("商家", format!("转人工已写回后台：state={phase}"));
                // 后台状态变了，下一轮立刻刷新一次，界面无需等 5 秒。
                self.next_ops_poll = std::time::Instant::now();
            }
            Err(e) => {
                self.handoff_pending = false;
                self.session_status = format!("转人工失败：{e}");
                applog::warn("商家", format!("转人工失败：{e}"));
            }
        }
    }

    /// 人工回复：`waiting_human → human`（首次回复自动接单）或 `human → human`。
    fn do_merchant_reply(&mut self, shop_id: &str, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        match self.client().merchant_reply(shop_id, &text) {
            Ok(v) => {
                self.session = Some(v);
                self.session_status.clear();
                self.apply_session_to_chat();
                // 本地已经拿到官方回写视图，下一轮轮询只补增量。
                self.next_ops_poll = std::time::Instant::now();
            }
            Err(e) => {
                self.session_status = format!("回复失败：{e}");
                applog::warn("商家", format!("人工回复失败：{e}"));
            }
        }
    }

    fn view_register(&mut self, ui: &mut egui::Ui) {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("雇小妖上岗").size(kit::FS_SECTION).strong().color(kit::C_TEAL));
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
                    .size(kit::FS_SECTION)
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
                                self.qa_status = "已保存 ✓ 已写入后台，本店客服即时生效。".to_string();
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
                ui.label(RichText::new(&self.qa_status).size(13.0).strong().color(kit::C_TEAL));
            }
        });
        ui.add_space(16.0);
        // 列表
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!("本店问答（{} 条）", shop.qa.len()))
                    .size(kit::FS_SECTION)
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
                            .size(kit::FS_SECTION)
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
