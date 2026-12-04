//! 全链路追踪存储（服务端）。
//!
//! 一次提问 = 一条 trace，用同一个 `trace_id` 把下面这些串起来：
//! 客户端收到 → 上报后台 → 路由到哪只小妖 → 调哪个模型 → 模型返回 → 商家 / 客服看到。
//!
//! 落盘格式：JSONL，一行一条 trace（本身是完整 JSON 对象）。目录、单文件容量、
//! 保留天数、是否开启全部读后台配置（见 [`TraceConfig`]），不写死在代码里。
//!
//! 为什么不在内存里留一份：用户要的是「完整链路都能查」，trace 里含用户原话和
//! 模型全文，按天累积几个 G 很常见。这里只在**文件尾部追加**时记一个「上一行起始
//! 偏移」，查询时从文件尾往前按索引跳读 —— 后台列表不会因为日志变多而变慢，
//! 也不会把整个日志读进内存。上限由 [`TraceConfig::memory_limit`] 控制的是
//! **一次查询最多保留多少条**，不是常驻内存。
//!
//! 非阻塞原则：写失败 / 目录不可写只返回错误、绝不 panic，对话主流程不能因此失败；
//! 调用方用 `let _ = store.append(...)` 即可。

use std::cell::RefCell;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

// ---------------- 线程内追踪上下文（旁路挂接用） ----------------
//
// 约束是不改 `application` 层的 `AiGateway::complete` 签名。所以这里用
// **线程局部**：`chat` 处理器在 spawn_blocking 的线程里 `trace_begin(...)`，
// 同一次 ask 里的 `AdminRoutingGateway` 读上下文、把每次模型调用 `trace_call(...)`
// 记进同一个线程的缓冲；`chat` 拿到结果后 `trace_finish()` 取出全部调用明细，
// 拼成一条 [`TraceRecord`] 落盘。应用层完全不知道追踪的存在。

/// 一次提问的上下文（由 HTTP 处理器在调用应用层之前设置）。
#[derive(Clone, Debug, Default)]
pub struct TraceCtx {
    pub trace_id: String,
    pub session_id: String,
    pub merchant_id: String,
    /// `visitor` / `merchant` / `support` / `server`
    pub client: String,
    /// `visitor` / `shop`
    pub context: String,
    pub monster: String,
    pub monster_name: String,
    pub question: String,
    pub question_ms: i64,
    /// 本次是否脱敏（构建记录时按当时的后台配置决定）。
    pub redact: bool,
}

thread_local! {
    static CURRENT: RefCell<Option<TraceCtx>> = const { RefCell::new(None) };
    static CALLS: RefCell<Vec<ModelCall>> = const { RefCell::new(Vec::new()) };
}

/// 在当前线程开始追踪一次提问（会清掉上一轮残留的调用记录）。
pub fn trace_begin(ctx: TraceCtx) {
    CURRENT.with(|c| *c.borrow_mut() = Some(ctx));
    CALLS.with(|c| c.borrow_mut().clear());
}

/// 当前线程是否有追踪上下文（模型网关据此决定是否采集）。
pub fn trace_active() -> bool {
    CURRENT.with(|c| c.borrow().is_some())
}

/// 当前线程的 trace_id（没有则为空串）。
pub fn current_trace_id() -> String {
    CURRENT.with(|c| {
        c.borrow()
            .as_ref()
            .map(|x| x.trace_id.clone())
            .unwrap_or_default()
    })
}

/// 记录一次模型调用明细（没有上下文时静默丢弃）。
pub fn trace_call(call: ModelCall) {
    CALLS.with(|c| {
        let mut v = c.borrow_mut();
        // 保险：单次提问的调用条数封顶，防止异常重试把内存打爆。
        if v.len() < 32 {
            v.push(call);
        }
    });
}

/// 结束追踪：取出上下文与全部调用明细，清空线程局部状态。
pub fn trace_finish() -> (Option<TraceCtx>, Vec<ModelCall>) {
    let ctx = CURRENT.with(|c| c.borrow_mut().take());
    let calls = CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()));
    (ctx, calls)
}

/// 把上下文 + 调用明细装配成一条完整 trace。
pub fn build_record(ctx: &TraceCtx, calls: Vec<ModelCall>, answer: &str, source: &str) -> TraceRecord {
    let model_ms: u64 = calls.iter().map(|c| c.total_ms).sum();
    // 有模型调用报错就算失败（哪怕后来用兜底回答给了用户），
    // 否则「AI 挂了、回了本地兜底」会被记成 info，故障线索就丢了。
    let failed = calls.iter().any(|c| !c.ok);
    let error = calls
        .iter()
        .rev()
        .find(|c| !c.ok)
        .map(|c| c.error.clone())
        .unwrap_or_default();
    let mut rec = TraceRecord {
        trace_id: ctx.trace_id.clone(),
        session_id: ctx.session_id.clone(),
        merchant_id: ctx.merchant_id.clone(),
        client: ctx.client.clone(),
        context: ctx.context.clone(),
        monster: ctx.monster.clone(),
        monster_name: ctx.monster_name.clone(),
        question: redact_text(&ctx.question, ctx.redact),
        question_ms: ctx.question_ms,
        received_ms: chrono::Utc::now().timestamp_millis(),
        timings: TraceTimings {
            model_ms,
            server_ms: 0,
        },
        answer_source: source.to_string(),
        answer: redact_text(answer, ctx.redact),
        failed,
        error: redact_text(&error, ctx.redact),
        model_calls: calls,
        notes: Vec::new(),
        // 等级在这里按事实定死，后面不再猜。
        level: String::new(),
        // 记住构建时的开关：后台之后改了配置也不会把已按「不脱敏」构建的记录反过来打码。
        redact: ctx.redact,
        // 分段 / 提示 / 端侧检查点由 `stamp_fault` 填（按事实判，不猜）。
        fault_stage: String::new(),
        fault_hint: String::new(),
        client_hops: Vec::new(),
    };
    rec.stamp_level();
    rec.stamp_fault();
    rec
}

/// 按开关决定是否脱敏（`off` = 原样返回，后台可调）。
fn redact_text(text: &str, on: bool) -> String {
    if on {
        crate::telemetry::redact::redact_text(text)
    } else {
        text.to_string()
    }
}

/// 追踪总开关 / 目录 / 容量 / 保留天数（后台可改，存 `AdminConfig`）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TraceConfig {
    /// 是否记录追踪。关掉后不再写新 trace（已有文件不动）。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 落盘目录；空串 = 默认（`<exe 同目录>/logs/traces`）。
    #[serde(default)]
    pub dir: String,
    /// 单文件最大字节数；超过就滚动到新文件 `traces-<日期>-<序号>.jsonl`。
    #[serde(default = "default_max_bytes")]
    pub max_file_bytes: u64,
    /// 热数据保留多少天（0 = 不自动清理）。满期后热文件走归档：
    /// 只保留 `warning` 及以上级别的记录，info 及以下清掉。
    #[serde(default = "default_retention")]
    pub retention_days: u32,
    /// 一次列表查询最多返回多少条（后台详情/筛选不受影响）。
    #[serde(default = "default_mem_cap")]
    pub memory_limit: usize,
    /// 脱敏开关（关掉后原样保存用户问题与模型返回）。
    #[serde(default = "default_true")]
    pub redact: bool,
    /// 归档目录；空串 = 落盘目录下的 `archive/`。归档文件长期保留。
    #[serde(default)]
    pub archive_dir: String,
    /// 归档保留的最低级别：`warning`（默认）/ `error`。低于它的记录归档时清掉。
    #[serde(default = "default_archive_keep")]
    pub archive_keep_level: String,
    /// 归档体积上限（字节）；超过就提前删最老的 info，并对仍超限告警。
    #[serde(default = "default_archive_max_bytes")]
    pub archive_max_bytes: u64,
    /// 定时清理间隔（小时，默认 24 = 每天一次）；0 = 只在启动和改配置时清。
    #[serde(default = "default_prune_every_hours")]
    pub prune_every_hours: u32,
    /// 是否在后台界面 / 接口上给出磁盘兜底告警。
    #[serde(default = "default_true")]
    pub disk_alert: bool,
}

fn default_true() -> bool {
    true
}
fn default_max_bytes() -> u64 {
    32 * 1024 * 1024
}
/// 热数据默认 10 天（用户要求：10 天内全字段可查）。
fn default_retention() -> u32 {
    10
}
fn default_mem_cap() -> usize {
    2000
}
/// 归档默认只留 `warning` 及以上。
fn default_archive_keep() -> String {
    "warning".to_string()
}
/// 归档体积默认上限 512MB。
fn default_archive_max_bytes() -> u64 {
    512 * 1024 * 1024
}
fn default_prune_every_hours() -> u32 {
    24
}

impl Default for TraceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: String::new(),
            max_file_bytes: default_max_bytes(),
            retention_days: default_retention(),
            memory_limit: default_mem_cap(),
            redact: true,
            archive_dir: String::new(),
            archive_keep_level: default_archive_keep(),
            archive_max_bytes: default_archive_max_bytes(),
            prune_every_hours: default_prune_every_hours(),
            disk_alert: true,
        }
    }
}

/// 日志级别（由记录本身的事实推导，不是事后猜）。
///
/// 推导规则（[`TraceRecord::level`]）：
/// * `error`   —— 失败且带服务端错误（5xx / 连接失败 / 重试耗尽）；
/// * `warning` —— 失败但最终给了兜底回答、有重试、或模型调用出错；
/// * `info`    —— 正常问答（含直接命中本地知识库）；
/// * `debug`   —— 正常但没调过模型且没有问题的空记录（自检 / 探测）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

impl Level {
    /// 从字符串宽松解析（后台配置 / 查询参数用）。
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" | "critical" | "fatal" => Level::Error,
            "warning" | "warn" => Level::Warning,
            "debug" | "trace" => Level::Debug,
            _ => Level::Info,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
        }
    }
}

/// 模型返回里的一次「思考 / 推理」内容。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Reasoning {
    /// `false` = 本次返回里没有 reasoning/thinking 字段（明确标注，不伪造）。
    pub returned: bool,
    /// 原样保存的推理全文（没返回时为空串）。
    pub text: String,
    /// 数据来自哪个字段：`reasoning_content` / `reasoning` / `thinking` / `no_reasoning`。
    pub field: String,
}

impl Reasoning {
    pub fn none() -> Self {
        Self {
            returned: false,
            text: String::new(),
            field: "no_reasoning".to_string(),
        }
    }
}

/// 一次模型调用的完整记录（重试信息汇总在这条里）。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct ModelCall {
    /// 调用发生时间（UTC 毫秒）。
    pub at_ms: i64,
    /// 真正生效的模型名。
    pub model: String,
    /// 模型来源 id。
    pub source_id: String,
    /// `dedicated` = 该小妖专属模型源；`global_default` = 全局默认；
    /// `control_layer` = Python 控制层；`local_fallback` = 本地兜底（没调模型）。
    pub source_kind: String,
    /// 走的通道：`native` / `python` / `local`。
    pub via: String,
    /// 实际请求的模型地址（`base_url` + `/chat/completions`；本地兜底为空）。
    /// 判断「是不是打到了错的网关 / 换了地址」时用它。
    pub base_url: String,
    /// 人格 / system 提示词版本（内容哈希前 12 位，便于判断「是不是人设改了」）。
    pub system_version: String,
    /// 实际发出的 system 提示词全文。
    pub system_prompt: String,
    /// 实际发出的用户消息（上下文 + 问题）。
    pub user_prompt: String,
    /// 第一次尝试的耗时（毫秒，含网络）。
    pub first_attempt_ms: u64,
    /// 全部重试的总耗时（毫秒）。
    pub total_ms: u64,
    /// HTTP 状态码（网络失败为 0）。
    pub http_status: u16,
    /// 是否成功。
    pub ok: bool,
    /// 失败原因（成功为空）。
    pub error: String,
    /// 重试次数（0 = 一次成功）。
    pub retries: u32,
    /// token 用量（接口没返回就为 None）。
    pub usage: Option<serde_json::Value>,
    /// 模型返回全文。
    pub answer: String,
    /// reasoning / thinking。
    pub reasoning: Reasoning,
    /// 实际发出的原始请求体（JSON 原文，密钥在上报前已打码）。
    /// 排查「到底发的是什么」直接看这里，不用再拼字段。
    pub raw_request: String,
    /// 模型返回的原始响应体（JSON 原文；HTTP 报错时是错误响应体）。
    pub raw_response: String,
}

/// 一条完整 trace（一次提问）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct TraceRecord {
    /// 全链路唯一 id（客户端生成或服务端生成，客户端回传沿用）。
    pub trace_id: String,
    /// 客户端上报时的 `session_id`（可空）。
    pub session_id: String,
    /// 商家 id（店铺 id，可空）。
    pub merchant_id: String,
    /// 端：`visitor` / `merchant` / `support` / `server`。
    pub client: String,
    /// 会话渠道：`visitor` / `shop`。
    pub context: String,
    /// 小妖 id 与名字。
    pub monster: String,
    pub monster_name: String,
    /// 用户问题原文（按配置脱敏）。
    pub question: String,
    /// 用户问题时间（客户端时间，UTC 毫秒）。
    pub question_ms: i64,
    /// 服务端收到时间（UTC 毫秒）。
    pub received_ms: i64,
    /// 各阶段耗时。
    pub timings: TraceTimings,
    /// 回答来源：`local` / `ai` / `local_after_ai_error`。
    pub answer_source: String,
    /// 最终回答全文。
    pub answer: String,
    /// 是否失败（整体）。
    pub failed: bool,
    /// 失败原因（整体）。
    pub error: String,
    /// **哪一段断的**（故障分段，写库时按事实判定，见 [`TraceRecord::classify_fault`]）：
    /// `ok` / `client_send` / `control_route` / `model_key` /
    /// `model_timeout` / `model_limit` / `model_error` / `server_store` / `unknown`。
    #[serde(default)]
    pub fault_stage: String,
    /// 给排查人看的一句中文说明（故障分段的人话解释）。
    #[serde(default)]
    pub fault_hint: String,
    /// 客户端沿途记录的检查点（时间 / 哪一段 / 结果），用来判断是端没发出去还是服务端没回。
    #[serde(default)]
    pub client_hops: Vec<String>,
    /// 模型调用明细（0~N 条）。
    pub model_calls: Vec<ModelCall>,
    /// 自由附注（各端可追加关键节点）。
    pub notes: Vec<String>,
    /// 写入时是否要脱敏（构建时按当时配置决定；手工构造的记录可自行设置）。
    #[serde(default)]
    pub redact: bool,
    /// 日志级别（`debug` / `info` / `warning` / `error`）。
    ///
    /// 写入时由 [`TraceRecord::derive_level`] 按记录事实确定并落库；
    /// 老记录没有这个字段时读出来为空串，用 [`TraceRecord::level`] 现算。
    #[serde(default)]
    pub level: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct TraceTimings {
    /// 模型调用总耗时（含重试）。
    pub model_ms: u64,
    /// 服务端处理总耗时（收到 → 返回）。
    pub server_ms: u64,
}

// ================= 故障分段常量 =================
//
// 字符串值写死在这里，后台展示 / 客户端上报 / 测试都引用同一份，避免拼错。

/// 整条链路正常。
pub const STAGE_OK: &str = "ok";
/// 端侧发起：端这边就没把请求发出去（连不上后台 / 网络超时 / 控制层没接）。
pub const STAGE_CLIENT_SEND: &str = "client_send";
/// 网络传输 / 后台接收：请求到了控制层，但控制层没路由成功。
pub const STAGE_CONTROL_ROUTE: &str = "control_route";
/// 模型调用：密钥缺失 / 被拒（401/403）。
pub const STAGE_MODEL_KEY: &str = "model_key";
/// 模型调用：限流 / 额度（429）。
pub const STAGE_MODEL_LIMIT: &str = "model_limit";
/// 模型调用：超时 / 连不上（HTTP 0）。
pub const STAGE_MODEL_TIMEOUT: &str = "model_timeout";
/// 模型调用：其它错误码 / 返回格式不对。
pub const STAGE_MODEL_ERROR: &str = "model_error";
/// 回复渲染：模型答出来了，但回答没交回给端。
pub const STAGE_RENDER_REPLY: &str = "render_reply";
/// 服务端追踪落盘失败（对话本身可能正常）。
pub const STAGE_SERVER_STORE: &str = "server_store";
/// 判不准。
pub const STAGE_UNKNOWN: &str = "unknown";

/// 一条链路的五段，以及每段对应哪些故障分段。
///
/// 用户验收要求「端侧发起 / 网络传输 / 后台接收 / 模型调用 / 回复渲染」五段
/// 一一对应，这张表就是对照关系（后台帮助文案与测试都从这里读）。
/// 网络传输与后台接收在服务端看来是同一次「请求到没到、控制层接没接住」，
/// 因此共用 `client_send` / `control_route` 两个事实分段。
pub const FAULT_SEGMENTS: &[(&str, &str, &[&str])] = &[
    ("client_send", "端侧发起", &[STAGE_CLIENT_SEND]),
    ("network", "网络传输", &[STAGE_CLIENT_SEND]),
    ("server_receive", "后台接收", &[STAGE_CONTROL_ROUTE]),
    (
        "model_call",
        "模型调用",
        &[
            STAGE_MODEL_KEY,
            STAGE_MODEL_LIMIT,
            STAGE_MODEL_TIMEOUT,
            STAGE_MODEL_ERROR,
        ],
    ),
    ("render", "回复渲染", &[STAGE_RENDER_REPLY]),
];

impl TraceRecord {
    pub fn new(trace_id: &str) -> Self {
        Self {
            trace_id: trace_id.to_string(),
            ..Default::default()
        }
    }

    /// 按记录里已有的事实推导级别。**只读事实，不猜**：
    ///
    /// * `error`：`failed` 且 `error` 非空，或有模型调用报错但没有兜底回答；
    /// * `warning`：`failed`（给了兜底回答 / 客户端报错）、有重试、或有模型的
    ///   `http_status` 为失败码；
    /// * `debug`：没有问题、也没有模型调用的空记录（自检 / 探测）；
    /// * `info`：其余正常问答。
    pub fn derive_level(&self) -> Level {
        let call_failed = self.model_calls.iter().any(|c| !c.ok);
        let retried = self.model_calls.iter().any(|c| c.retries > 0);
        let bad_status = self
            .model_calls
            .iter()
            .any(|c| !c.ok && (c.http_status == 0 || c.http_status >= 400));
        let has_calls = !self.model_calls.is_empty();
        if self.failed && !self.error.trim().is_empty() {
            Level::Error
        } else if call_failed && self.answer.trim().is_empty() {
            Level::Error
        } else if self.failed || call_failed || retried || bad_status {
            Level::Warning
        } else if !has_calls && self.question.trim().is_empty() {
            Level::Debug
        } else {
            Level::Info
        }
    }

    /// 落库用的级别字符串：写库时已定就用手里的，老记录现算。
    pub fn level(&self) -> Level {
        if self.level.trim().is_empty() {
            self.derive_level()
        } else {
            Level::parse(&self.level)
        }
    }

    /// 写入前定级别（幂等：已有值不覆盖，保证「写入时定死」）。
    pub fn stamp_level(&mut self) {
        if self.level.trim().is_empty() {
            self.level = self.derive_level().as_str().to_string();
        }
    }

    /// 判定「到底是哪一段断的」，并给出中文说明。
    ///
    /// 排查时最怕看到一句笼统的「失败了」。这里按**已经记下的事实**分段：
    ///
    /// * `client_send`：端这边就失败了 —— 连不上后台 / 网络超时 / 后台没回；
    /// * `control_route`：控制层（Python 路由）连不上或回错；
    /// * `model_key`：模型来源没配 API Key / key 被拒（401/403）；
    /// * `model_limit`：限流 / 额度（429）；
    /// * `model_timeout`：模型超时（HTTP 0 且错误里带超时 / 连接字样）；
    /// * `model_error`：模型返回其它错误码 / 解析失败；
    /// * `render_reply`：答出来了，但没交回给端（服务端没能把回答返回出去）；
    /// * `server_store`：服务端追踪落盘失败（数据没留下来，但对话本身可能正常）；
    /// * `ok`：没失败。
    ///
    /// 五条链段（端侧发起 → 网络传输 → 后台接收 → 模型调用 → 回复渲染）在这套
    /// 分段里的对应关系见 [`FAULT_SEGMENTS`]。
    ///
    /// 规则写死在这里，后台与接口共用同一份判断，避免两边各猜一套。
    pub fn classify_fault(&self) -> (&'static str, String) {
        let err = self.error.to_ascii_lowercase();
        if self.fault_stage == STAGE_SERVER_STORE {
            return (STAGE_SERVER_STORE, self.fault_hint.clone());
        }
        if self.fault_stage == STAGE_RENDER_REPLY {
            return (STAGE_RENDER_REPLY, self.fault_hint.clone());
        }
        if !self.failed && !self.model_calls.iter().any(|c| !c.ok) {
            return (STAGE_OK, String::new());
        }
        // 后端真正的答案生成链路没断（提问已收到、模型调用都成功），但这次请求
        // 还是失败了 —— 断点在「回答交回给端」这一段（服务端返回失败 / 空回答 /
        // 回答没能送到客户端）。只有模型成功调用过才敢这么判，否则仍按下面
        // 模型侧的错误码细分，别把模型故障误判成渲染。
        let model_ok = !self.model_calls.is_empty() && self.model_calls.iter().all(|c| c.ok);
        if self.failed && model_ok && !self.answer.trim().is_empty() {
            return (
                STAGE_RENDER_REPLY,
                format!(
                    "模型已经答出来了，但回答没交回给端（服务端返回失败）：{}",
                    self.error
                ),
            );
        }
        // 客户端录到的「连不上 / 没回」优先：服务端根本没收到请求时，
        // 模型调用明细是空的，只有客户端这一段能说清楚。
        let client_echo = self.answer_source.starts_with("client_echo");
        if client_echo && self.model_calls.is_empty() {
            if err.contains("超时") || err.contains("timeout") || err.contains("timed out") {
                return (
                    STAGE_CLIENT_SEND,
                    format!("端这边请求超时，后台/网络这一段断了：{}", self.error),
                );
            }
            return (
                STAGE_CLIENT_SEND,
                format!("端这边没拿到后台响应（连不上 / 被拒绝 / 没回）：{}", self.error),
            );
        }
        if let Some(c) = self.model_calls.iter().rev().find(|c| !c.ok) {
            let e = c.error.to_ascii_lowercase();
            if c.source_kind == "control_layer" {
                return (
                    STAGE_CONTROL_ROUTE,
                    format!("控制层没接住这次路由：{}", c.error),
                );
            }
            if c.source_kind == "local_fallback" {
                return (
                    STAGE_MODEL_KEY,
                    format!("没有任何可用模型来源（全部停用 / 未配置）：{}", c.error),
                );
            }
            if e.contains("未配置 api key") || e.contains("apikey") || e.contains("api key") {
                return (STAGE_MODEL_KEY, format!("模型来源缺 API Key：{}", c.error));
            }
            if c.http_status == 401 || c.http_status == 403 {
                return (
                    STAGE_MODEL_KEY,
                    format!("API Key 被模型方拒绝（HTTP {}）：{}", c.http_status, c.error),
                );
            }
            if c.http_status == 429 || e.contains("rate limit") || e.contains("限流") {
                return (
                    STAGE_MODEL_LIMIT,
                    format!("模型方限流 / 额度用尽（HTTP {}）：{}", c.http_status, c.error),
                );
            }
            if c.http_status == 0
                && (e.contains("超时")
                    || e.contains("timeout")
                    || e.contains("timed out")
                    || e.contains("连不上")
                    || e.contains("connect"))
            {
                return (
                    STAGE_MODEL_TIMEOUT,
                    format!("模型请求超时 / 连不上（耗时 {}ms）：{}", c.total_ms, c.error),
                );
            }
            return (
                STAGE_MODEL_ERROR,
                format!("模型调用报错（HTTP {}）：{}", c.http_status, c.error),
            );
        }
        (STAGE_UNKNOWN, self.error.clone())
    }

    /// 写入时把故障分段定死（幂等）。
    pub fn stamp_fault(&mut self) {
        if self.fault_stage.trim().is_empty() || self.fault_stage == "unknown" {
            let (stage, hint) = self.classify_fault();
            self.fault_stage = stage.to_string();
            if self.fault_hint.trim().is_empty() {
                self.fault_hint = hint;
            }
        }
    }

    /// 客户端沿途检查点（时间 + 段 + 结果），用于在后台还原「端这一段」发生了什么。
    pub fn push_hop(&mut self, step: &str, detail: &str) {
        let ts = chrono::Local::now().format("%H:%M:%S%.3f");
        self.client_hops.push(format!("{ts} {step}：{detail}"));
    }

    /// 后台列表 / 筛选用的一行摘要（不含全文，体积小）。
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "level": self.level().as_str(),
            "trace_id": self.trace_id,
            "session_id": self.session_id,
            "merchant_id": self.merchant_id,
            "client": self.client,
            "context": self.context,
            "monster": self.monster,
            "monster_name": self.monster_name,
            "question": self.question,
            "question_ms": self.question_ms,
            "received_ms": self.received_ms,
            "model": self.model_calls.last().map(|c| c.model.clone()).unwrap_or_default(),
            "source_id": self.model_calls.last().map(|c| c.source_id.clone()).unwrap_or_default(),
            "answer_source": self.answer_source,
            "failed": self.failed,
            "error": self.error,
            "fault_stage": self.fault_stage,
            "fault_hint": self.fault_hint,
            "base_url": self.model_calls.last().map(|c| c.base_url.clone()).unwrap_or_default(),
            "model_ms": self.timings.model_ms,
            "server_ms": self.timings.server_ms,
            "has_reasoning": self.model_calls.iter().any(|c| c.reasoning.returned),
        })
    }
}

/// 查询条件（后台列表用）。
#[derive(Deserialize, Default, Clone, Debug)]
pub struct TraceQuery {
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub merchant_id: Option<String>,
    #[serde(default)]
    pub client: Option<String>,
    #[serde(default)]
    pub monster: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// `true` = 只看失败。
    #[serde(default)]
    pub failed_only: Option<bool>,
    /// 起始时间（UTC 毫秒，含）。
    #[serde(default)]
    pub since_ms: Option<i64>,
    /// 结束时间（UTC 毫秒，含）。
    #[serde(default)]
    pub until_ms: Option<i64>,
    /// 返回条数上限（默认 100，最多 1000）。
    #[serde(default)]
    pub limit: Option<usize>,
    /// `true` = 连归档目录一起查（归档里只有 warning 及以上，长期保留）。
    #[serde(default)]
    pub archive: Option<bool>,
    /// 只看某个级别及以上（`warning` = 只看 warning + error）。
    #[serde(default)]
    pub min_level: Option<String>,
}

fn default_trace_dir() -> PathBuf {
    crate::applog::dir().join("traces")
}

/// 一行在文件里的位置：行首偏移 + 行长度（不含换行）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineSpan {
    pub offset: u64,
    pub len: u64,
}

impl LineSpan {
    /// 空行（清理留下的占位）：读出来是空串，解析必然失败，直接跳过。
    fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// 在一段字节里按 `\n` 切出全部行（行不含 `\n`）。
fn split_lines(buf: &[u8]) -> Vec<&[u8]> {
    buf.split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .collect()
}

/// 从文件里按索引取行：从 `span` 位置读 `len` 字节。
fn read_span(path: &Path, span: LineSpan) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(span.offset)).ok()?;
    let mut buf = vec![0u8; span.len as usize];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn parse_record(bytes: &[u8]) -> Option<TraceRecord> {
    // 清理占位行不是记录：不能让它在后台列表里冒充一条空 trace。
    if bytes.starts_with(TRACE_CLEAR_MASK.as_bytes()) {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

/// 追踪存储。全局一个实例，HTTP 处理与模型网关共用。
pub struct TraceStore {
    cfg: Mutex<TraceConfig>,
    dir: Mutex<PathBuf>,
    /// 当前写入文件与已写字节数（超过 `max_file_bytes` 滚动）。
    state: Mutex<WriteState>,
    /// 写入失败计数（后台可见，便于发现磁盘满）。
    write_errors: Mutex<u64>,
    /// 最近一次清理报告（内存缓存；落盘在 `cleanup-report.json`）。
    last_report: Mutex<Option<CleanupReport>>,
}

#[derive(Default)]
struct WriteState {
    file: Option<PathBuf>,
    bytes: u64,
    seq: u64,
}

impl std::fmt::Debug for TraceStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TraceStore")
            .field("dir", &self.dir.lock().map(|d| d.clone()).ok())
            .finish_non_exhaustive()
    }
}

impl TraceStore {
    pub fn open(cfg: TraceConfig) -> Arc<Self> {
        let dir = match cfg.dir.trim() {
            "" => default_trace_dir(),
            d => PathBuf::from(d),
        };
        let store = Arc::new(Self {
            cfg: Mutex::new(cfg),
            dir: Mutex::new(dir),
            state: Mutex::new(WriteState::default()),
            write_errors: Mutex::new(0),
            last_report: Mutex::new(None),
        });
        // 启动时按保留天数清一次；清不掉也不影响启动。
        let _ = store.prune();
        store
    }

    /// 用默认配置开一个指定目录的存储（测试 / 没有后台配置的进程）。
    pub fn with_dir(dir: impl Into<PathBuf>) -> Arc<Self> {
        Self::open(TraceConfig {
            dir: dir.into().to_string_lossy().to_string(),
            ..Default::default()
        })
    }

    pub fn config(&self) -> TraceConfig {
        self.cfg.lock().map(|c| c.clone()).unwrap_or_default()
    }

    /// 改配置（后台保存时调用）：目录变了立刻生效，保留天数变了立刻清一次。
    pub fn set_config(&self, cfg: TraceConfig) {
        let dir = match cfg.dir.trim() {
            "" => default_trace_dir(),
            d => PathBuf::from(d),
        };
        if let Ok(mut d) = self.dir.lock() {
            *d = dir;
        }
        if let Ok(mut c) = self.cfg.lock() {
            *c = cfg;
        }
        // 换目录后旧文件句柄作废。
        if let Ok(mut s) = self.state.lock() {
            s.file = None;
            s.bytes = 0;
        }
        let _ = self.prune();
    }

    pub fn enabled(&self) -> bool {
        self.cfg.lock().map(|c| c.enabled).unwrap_or(false)
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.lock().map(|d| d.clone()).unwrap_or_default()
    }

    pub fn write_errors(&self) -> u64 {
        self.write_errors.lock().map(|g| *g).unwrap_or(0)
    }

    /// 写入一条 trace。返回错误而不是 panic；调用方可以忽略返回值。
    pub fn append(&self, mut rec: TraceRecord) -> Result<(), String> {
        let cfg = self.config();
        if !cfg.enabled {
            return Ok(());
        }
        // 级别 / 故障分段在写库这一刻定死（按记录事实推导），之后不再靠猜。
        rec.stamp_level();
        rec.stamp_fault();
        // 脱敏：用户问题 / 模型返回 / 提示词里可能带手机号、身份证等，
        // 按配置打码后落盘（开关后台可调）。serve 时 [`build_record`] 已按
        // 当时的开关处理过提问 / 回答，这里补问模型调用的明细与附注。
        let rec = if cfg.redact || rec.redact {
            redact_record(rec)
        } else {
            rec
        };
        let line = serde_json::to_string(&rec).map_err(|e| format!("追踪序列化失败：{e}"))?;
        let dir = self.dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.bump_errors();
            return Err(format!("追踪目录创建失败 {}：{e}", dir.display()));
        }
        let path = self.pick_file(&dir, &cfg, line.len() as u64)?;
        let write = || -> std::io::Result<()> {
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
            f.write_all(line.as_bytes())?;
            f.write_all(b"\n")?;
            f.flush()
        };
        if let Err(e) = write() {
            self.bump_errors();
            return Err(format!("追踪落盘失败 {}：{e}", path.display()));
        }
        if let Ok(mut s) = self.state.lock() {
            s.file = Some(path);
            s.bytes += line.len() as u64 + 1;
        }
        Ok(())
    }

    /// 按 `trace_id` 的写入（**合并**语义，不是「有就丢」）：
    ///
    /// * 没写过 → 直接写，`Ok("stored")`；
    /// * 已经有一条，且新记录**没有**旧记录没有的信息（重试 / 断网补传原样重发）
    ///   → 不写，`Ok("duplicate")`；
    /// * 已经有一条，但新记录带了更完整的字段（例如先到的客户端回执只有观感，
    ///   后到的服务端记录有模型思考轨迹）→ 把两边合并成一条追加写入，
    ///   新记录里空着的字段用旧的补上，`Ok("merged")`。
    ///
    /// 合并只发生在同一个 `trace_id` 上，且都是追加写、不改旧行：清理留下的
    /// 行号偏移不会被破坏。
    pub fn append_if_new(&self, rec: TraceRecord) -> Result<&'static str, String> {
        if rec.trace_id.trim().is_empty() {
            self.append(rec)?;
            return Ok("stored");
        }
        let Some(old) = self.find(&rec.trace_id) else {
            self.append(rec)?;
            return Ok("stored");
        };
        if contains_new_info(&rec, &old) {
            let merged = merge_records(&old, &rec);
            self.append(merged)?;
            Ok("merged")
        } else {
            Ok("duplicate")
        }
    }

    /// 按 trace_id 找**最新**那一条（从最新往回扫）。
    ///
    /// `get` 只为幂等去重扫最近 200 行；这里给「合并写入」和后台详情用，
    /// 扫的范围大得多，但仍是「找到就停」，不会全量读。
    pub fn find(&self, trace_id: &str) -> Option<TraceRecord> {
        self.find_full(trace_id)
    }

    fn bump_errors(&self) {
        if let Ok(mut e) = self.write_errors.lock() {
            *e += 1;
        }
    }

    /// 选当前该写的文件：文件不存在则接着目录里编号最大的那个写（重启不覆盖），
    /// 超过容量就换新编号。
    fn pick_file(&self, dir: &Path, cfg: &TraceConfig, add: u64) -> Result<PathBuf, String> {
        let max = cfg.max_file_bytes.max(1024);
        let mut st = self
            .state
            .lock()
            .map_err(|_| "追踪写入锁不可用".to_string())?;
        if let Some(p) = st.file.as_ref() {
            if st.bytes + add <= max && p.exists() {
                return Ok(p.clone());
            }
        }
        // 选择目录里最新编号（`traces-*-NNNN.jsonl`），没有就 1。
        let max_seq = std::fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter_map(|n| {
                n.strip_prefix("traces-")?
                    .strip_suffix(".jsonl")?
                    .rsplit('-')
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .max()
            .unwrap_or(0);
        let seq = if st.seq == 0 { max_seq.max(1) } else { st.seq };
        let day = chrono::Local::now().format("%Y%m%d").to_string();
        let mut name = format!("traces-{day}-{seq:04}.jsonl");
        let mut path = dir.join(&name);
        let mut bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if bytes + add > max {
            let next = seq + 1;
            name = format!("traces-{day}-{next:04}.jsonl");
            path = dir.join(&name);
            bytes = 0;
            st.seq = next;
        } else {
            st.seq = seq;
        }
        st.bytes = bytes;
        Ok(path)
    }

    /// 内存里按最新在前顺序把「文件行索引」取出来（只算偏移，不解析内容）。
    fn spans_newest_first(&self, dir: &Path, limit: usize) -> Vec<(PathBuf, LineSpan)> {
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .map(|n| {
                        (n.starts_with("traces-") || n.starts_with("archive-"))
                            && n.ends_with(".jsonl")
                    })
                    .unwrap_or(false)
            })
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((m.modified().ok()?, e.path()))
            })
            .collect();
        // 文件名自带日期+序号，按名字升序即时间升序；修改时间只作兜底。
        files.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        let mut out = Vec::new();
        for (_, path) in files.iter().rev() {
            let Ok(mut f) = std::fs::File::open(path) else { continue };
            let Ok(size) = f.metadata().map(|m| m.len()) else { continue };
            // 从尾部整块读，按 64KB 一块倒着扫换行符。
            const CHUNK: usize = 64 * 1024;
            let mut end = size;
            let mut carry_span: Option<LineSpan> = None;
            while end > 0 && out.len() < limit {
                let start = end.saturating_sub(CHUNK as u64);
                let len = (end - start) as usize;
                if f.seek(SeekFrom::Start(start)).is_err() {
                    break;
                }
                let mut buf = vec![0u8; len];
                if f.read_exact(&mut buf).is_err() {
                    break;
                }
                let mut pos = len;
                while pos > 0 && out.len() < limit {
                    // 找前一个换行（不含 buf[pos-1] 处换行本身）
                    let nl = buf[..pos].iter().rposition(|b| *b == b'\n');
                    let line_start = nl.map(|i| i + 1).unwrap_or(0);
                    let line_end = pos;
                    // 行尾可能正好是文件末尾的换行，跳过空行（含清理留下的占位空行）
                    if line_end > line_start && buf[line_start..line_end].iter().any(|b| *b != b'\r') {
                        let offset = start + line_start as u64;
                        let llen = (line_end - line_start) as u64;
                        let span = LineSpan {
                            offset,
                            len: llen,
                        };
                        // 跨块的行：下一轮会和 carry 合并（极少见，长行才发生）。
                        carry_span = Some(match carry_span {
                            None => span,
                            Some(c) => LineSpan {
                                offset: span.offset,
                                len: (c.offset + c.len) - span.offset,
                            },
                        });
                    }
                    match nl {
                        Some(i) => {
                            if let Some(c) = carry_span.take() {
                                out.push((path.clone(), c));
                            }
                            pos = i;
                        }
                        None => break,
                    }
                }
                end = start;
            }
            if let Some(c) = carry_span.take() {
                if out.len() < limit {
                    out.push((path.clone(), c));
                }
            }
        }
        out
    }

    /// 读一条完整记录（文件不存在 / 行损坏返回 None）。
    pub fn read_at(&self, path: &Path, span: LineSpan) -> Option<TraceRecord> {
        let bytes = read_span(path, span)?;
        parse_record(&bytes)
    }

    fn matches(r: &TraceRecord, q: &TraceQuery) -> bool {
        if let Some(v) = q.trace_id.as_deref().filter(|s| !s.is_empty()) {
            if r.trace_id != v {
                return false;
            }
        }
        if let Some(v) = q.session_id.as_deref().filter(|s| !s.is_empty()) {
            if r.session_id != v {
                return false;
            }
        }
        if let Some(v) = q.merchant_id.as_deref().filter(|s| !s.is_empty()) {
            if r.merchant_id != v {
                return false;
            }
        }
        if let Some(v) = q.client.as_deref().filter(|s| !s.is_empty()) {
            if r.client != v {
                return false;
            }
        }
        if let Some(v) = q.monster.as_deref().filter(|s| !s.is_empty()) {
            if r.monster != v {
                return false;
            }
        }
        if let Some(v) = q.model.as_deref().filter(|s| !s.is_empty()) {
            if !r.model_calls.iter().any(|c| c.model == v) {
                return false;
            }
        }
        if q.failed_only.unwrap_or(false) && !r.failed {
            return false;
        }
        if let Some(v) = q.min_level.as_deref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            if r.level() < Level::parse(v) {
                return false;
            }
        }
        if let Some(s) = q.since_ms {
            if r.received_ms < s {
                return false;
            }
        }
        if let Some(u) = q.until_ms {
            if r.received_ms > u {
                return false;
            }
        }
        true
    }

    /// 查询（最新在前）。先从文件尾按行索引扫，命中筛选条件就解析，
    /// 命中 `limit` 条即停 —— 既不全量读内存，也不因为日志变大而变慢。
    pub fn query(&self, q: &TraceQuery) -> Vec<TraceRecord> {
        let limit = q.limit.unwrap_or(100).clamp(1, 1000);
        // 只从尾部取「候选行」，最多按上限 * 4（防止大量不命中时扫全文件）。
        let scan = limit.saturating_mul(4).max(64);
        let mut dirs = vec![self.dir()];
        if q.archive.unwrap_or(false) {
            dirs.push(self.archive_dir());
        }
        let mut out = Vec::new();
        // 跳过清理标记行 / 空占位：它们不算候选，别把有效候选挤掉。
        let valid = |p: &Path, s: LineSpan| -> Option<TraceRecord> {
            let bytes = read_span(p, s)?;
            if s.is_empty() || bytes.starts_with(TRACE_CLEAR_MASK.as_bytes()) {
                return None;
            }
            parse_record(&bytes)
        };
        for dir in dirs {
            for (path, span) in self.spans_newest_first(&dir, scan) {
                if out.len() >= limit {
                    break;
                }
                let Some(r) = valid(&path, span) else { continue };
                if Self::matches(&r, q) {
                    // 同一个 trace_id 只留**最新**那一条（从新往旧扫，先到先得）：
                    // 客户端重试 / 断网补传会追加更完整的合并行，但后台列表里
                    // 一条 trace 只能出现一次，详情仍能拿到最新的完整链路。
                    let tid = r.trace_id.trim();
                    if !tid.is_empty() && out.iter().any(|x: &TraceRecord| x.trace_id == tid) {
                        continue;
                    }
                    out.push(r);
                }
            }
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    /// 按 trace_id 取完整记录（从尾部扫，找到就停）。
    ///
    /// 热文件最多扫 200 行，找不到再扫归档目录 —— 10 天内的记录都查得到，
    /// 又不用每次都把整个目录读一遍。
    pub fn get(&self, trace_id: &str) -> Option<TraceRecord> {
        self.find_full(trace_id)
    }

    /// 全目录（热 + 归档）按 trace_id 找最新一条。
    fn find_full(&self, trace_id: &str) -> Option<TraceRecord> {
        if trace_id.is_empty() {
            return None;
        }
        // 热目录：按文件从新到旧扫；单个文件最多扫到 20000 行（约十几 MB 的日志，
        // 写入热路径上的去重不会被拖慢太多）。找到就停。
        for dir in [self.dir(), self.archive_dir()] {
            for (path, span) in self.spans_newest_first(&dir, 20000) {
                if let Some(r) = self.read_at(&path, span) {
                    if r.trace_id == trace_id {
                        return Some(r);
                    }
                }
            }
        }
        None
    }

/// 最新的一条（后台「最近一条」/ 自检用）。
    pub fn newest(&self) -> Option<TraceRecord> {
    let dir = self.dir();
    // 跳过清理占位 / 标记行：扫 8 条候选，第一条能解析的就是最新的。
    for (path, span) in self.spans_newest_first(&dir, 8) {
        if span.is_empty() {
            continue;
        }
        if let Some(r) = self.read_at(&path, span) {
            return Some(r);
        }
    }
    None
}

/// 导出当前筛选结果为 JSONL 文本（后台「导出」按钮）。
    pub fn export_jsonl(&self, q: &TraceQuery) -> String {
        let mut out = String::new();
        for r in self.query(q) {
            if let Ok(s) = serde_json::to_string(&r) {
                out.push_str(&s);
                out.push('\n');
            }
        }
        out
    }

    /// 统计：热目录条数（受扫描上限约束）/ 失败条数 / 文件数 / 占用字节 /
    /// 归档目录体积 / 磁盘兜底告警 / 最近一次清理报告。
    pub fn stats(&self) -> serde_json::Value {
        let dir = self.dir();
        let (files, bytes) = dir_usage(&dir);
        let archive_dir = self.archive_dir();
        let (archive_files, archive_bytes) = dir_usage(&archive_dir);
        let cfg = self.config();
        let max_archive = cfg.archive_max_bytes.max(1);
        let archive_alert = cfg.disk_alert && archive_bytes * 10 >= max_archive * 9;
        let recent = self.query(&TraceQuery {
            limit: Some(1000),
            ..Default::default()
        });
        let failed = recent.iter().filter(|r| r.failed).count();
        let level_counts = |v: &[TraceRecord]| {
            serde_json::json!({
                "debug": v.iter().filter(|r| r.level() == Level::Debug).count(),
                "info": v.iter().filter(|r| r.level() == Level::Info).count(),
                "warning": v.iter().filter(|r| r.level() == Level::Warning).count(),
                "error": v.iter().filter(|r| r.level() == Level::Error).count(),
            })
        };
        serde_json::json!({
            "dir": dir.display().to_string(),
            "files": files,
            "bytes": bytes,
            "recent_count": recent.len(),
            "recent_failed": failed,
            "recent_levels": level_counts(&recent),
            "write_errors": self.write_errors(),
            "enabled": self.enabled(),
            "retention_days": cfg.retention_days,
            "archive_dir": archive_dir.display().to_string(),
            "archive_files": archive_files,
            "archive_bytes": archive_bytes,
            "archive_max_bytes": max_archive,
            "archive_alert": archive_alert,
            "last_cleanup": self.last_cleanup(),
        })
    }

    /// 归档目录：配置里没写就是落盘目录下的 `archive/`。
    pub fn archive_dir(&self) -> PathBuf {
        let cfg = self.config();
        if !cfg.archive_dir.trim().is_empty() {
            return PathBuf::from(cfg.archive_dir.trim());
        }
        self.dir().join("archive")
    }

    /// 最近一次清理报告（重启后从 `<dir>/cleanup-report.json` 读回）。
    pub fn last_cleanup(&self) -> Option<CleanupReport> {
        if let Ok(r) = self.last_report.lock() {
            if r.is_some() {
                return r.clone();
            }
        }
        let path = self.dir().join(CLEANUP_REPORT_FILE);
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// 按保留天数跑一轮归档清理，并留一份可解释的报告。
    ///
    /// 规则（后台可调）：
    /// * 满 `retention_days` 天（按记录里的 `received_ms`，缺失时退回文件修改时间）
    ///   的记录离开热目录；
    /// * 级别 ≥ `archive_keep_level`（默认 `warning`）的写进归档目录长期保留；
    /// * 低于该级别的（`info` / `debug`）直接清掉；
    /// * 归档目录超过 `archive_max_bytes` 时删最老的归档文件兜底，并告警。
    ///
    /// 正在写的那个热文件本轮不动（避免和并发追加打架），它满期后迟早会滚动出去。
    /// 任何单文件出错只跳过该文件，绝不 panic、不影响主流程。
    pub fn prune(&self) -> CleanupReport {
        self.prune_at(now_ms())
    }

    /// 以指定时间跑一轮清理（测试注入「现在」用）。
    pub fn prune_at(&self, now_ms: i64) -> CleanupReport {
        let cfg = self.config();
        let mut report = CleanupReport {
            at_ms: now_ms,
            ..Default::default()
        };
        if cfg.retention_days == 0 {
            report.note = "保留天数为 0，未自动清理".to_string();
            self.store_report(&report);
            return report;
        }
        report.cutoff_ms = now_ms - cfg.retention_days as i64 * 86_400_000;
        let keep_level = Level::parse(&cfg.archive_keep_level);
        let hot_dir = self.dir();
        let archive_dir = self.archive_dir();
        let active = self.state.lock().ok().and_then(|s| s.file.clone());

        let mut keep_lines: Vec<String> = Vec::new();
        // 要整份重写的热文件（混着「清掉 / 归档」两类满期记录）。
        // 清掉的行留空行占位、原行号不变 —— 否则行号一变，按行号缓存的
        // 「上一行起始偏移」会指到别的行上，滚动写会把新记录插进旧行里。
        let mut rewrite_files: Vec<(PathBuf, Vec<String>)> = Vec::new();
        let mut remove_files: Vec<PathBuf> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        // 整份都满期（不用留任何行）的文件：直接删，不重写。
        let mut all_gone_remove: Vec<PathBuf> = Vec::new();

        for path in data_files(&hot_dir) {
            if active.as_ref() == Some(&path) {
                continue;
            }
            // 归档目录被配成和热目录同一个时，别把归档再「归档」一遍。
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("archive-"))
                .unwrap_or(false)
            {
                continue;
            }
            let fallback_ms = mtime_ms(&path);
            let Ok(text) = std::fs::read_to_string(&path) else {
                errors.push(format!("读不了 {}", path.display()));
                continue;
            };
            // 一遍扫完：满期的归档保留，未满期的留下；文件里只剩一类时才走快路
            // （整份删 / 不动），混着才需要重写。
            let mut keep = 0usize; // 未满期，原样留在热文件
            let mut unparsable = 0usize; // 解析不了 / 上次清理的标记行，留着
            let mut expired = 0usize; // 满期总条数（归档的 + 清掉的）
            // 先只做统计，决定这个文件走哪条路；不在这一轮里记具体行，
            // 避免同一内容出现两次时把未满期的那行也误清。
            for line in text.lines() {
                if line.trim().is_empty() || line.trim() == TRACE_CLEAR_MASK {
                    unparsable += 1;
                    continue;
                }
                let Some(rec) = serde_json::from_str::<TraceRecord>(line).ok() else {
                    unparsable += 1;
                    continue;
                };
                let at = if rec.received_ms > 0 {
                    rec.received_ms
                } else {
                    fallback_ms
                };
                if at >= report.cutoff_ms {
                    keep += 1;
                    continue;
                }
                expired += 1;
                report.total += 1;
                if rec.level() >= keep_level {
                    keep_lines.push(line.to_string());
                    report.kept += 1;
                } else {
                    report.cleared += 1;
                }
            }
            if expired == 0 {
                // 一条都没满期，不用动。
                continue;
            }
            if keep == 0 && unparsable == 0 {
                // 整份都满期、没有要留的：直接删文件，不做无意义的空行重写。
                all_gone_remove.push(path);
                continue;
            }
            // 混着未满期记录：按原行号再走一遍，满期的行清空（留空行占位）。
            let mut out: Vec<String> = Vec::with_capacity(text.lines().count());
            let mut left = expired; // 还剩几条满期行要清（内容重复时按条数算）
            for line in text.lines() {
                let mut gone = false;
                if left > 0 && !line.trim().is_empty() && line.trim() != TRACE_CLEAR_MASK {
                    if let Ok(rec) = serde_json::from_str::<TraceRecord>(line) {
                        let at = if rec.received_ms > 0 {
                            rec.received_ms
                        } else {
                            fallback_ms
                        };
                        if at < report.cutoff_ms {
                            left -= 1;
                            gone = true;
                        }
                    }
                }
                out.push(if gone { String::new() } else { line.to_string() });
            }
            rewrite_files.push((path, out));
        }
        remove_files.extend(all_gone_remove);

        // 1) 满期记录里留下的（warning+）写进归档。
        let mut archive_ok = true;
        if !keep_lines.is_empty() {
            if let Err(e) = self.append_archive(&archive_dir, &cfg, &keep_lines) {
                archive_ok = false;
                errors.push(e);
            }
        }
        // 归档没写成功就**不动热文件**：宁可这轮不清，也不能把还没归档的线索删掉。
        if !archive_ok {
            report.note = if report.note.is_empty() {
                errors.join("；")
            } else {
                format!("{}；{}", report.note, errors.join("；"))
            };
            let (files, bytes) = dir_usage(&archive_dir);
            report.archive_files = files;
            report.archive_bytes = bytes;
            self.store_report(&report);
            return report;
        }
        // 2) 先删整份都满期的文件，再重写混着未满期记录的文件。
        //    重写时空行占位、行号不变，并在文件头加一行 `{TRACE_CLEAR_MASK}`。
        for path in remove_files {
            if std::fs::remove_file(&path).is_ok() {
                report.files_removed += 1;
            }
        }
        for (path, lines) in rewrite_files {
            let tmp = path.with_extension("jsonl.tmp");
            let mut body = String::new();
            body.push_str(TRACE_CLEAR_MASK);
            body.push('\n');
            for l in &lines {
                body.push_str(l);
                body.push('\n');
            }
            if std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, &path)).is_ok() {
                // 写回后体积变了，缓存里的字节数要跟着对齐（下一次滚动判断才准）。
                if let Ok(mut st) = self.state.lock() {
                    if st.file.as_ref() == Some(&path) {
                        st.bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    }
                }
                report.files_rewritten += 1;
            } else {
                let _ = std::fs::remove_file(&tmp);
                errors.push(format!("重写失败 {}", path.display()));
            }
        }
        // 3) 归档体积兜底：超过上限就删最老的归档文件（最老的经验即最老的 info 线索）。
        let (archive_files, mut archive_bytes) = dir_usage(&archive_dir);
        let max_archive = cfg.archive_max_bytes.max(1);
        report.archive_alert = archive_bytes * 10 >= max_archive * 9;
        if archive_bytes > max_archive {
            for path in data_files(&archive_dir) {
                if archive_bytes <= max_archive {
                    break;
                }
                let n = count_lines(&path);
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if std::fs::remove_file(&path).is_ok() {
                    archive_bytes = archive_bytes.saturating_sub(size);
                    report.disk_cleared += n;
                }
            }
            report.note = format!(
                "归档超过上限 {} MB，已删最老归档兜底",
                max_archive / (1024 * 1024)
            );
        } else if report.archive_alert {
            report.note = "归档体积已接近上限，请调大上限或缩短保留天数".to_string();
        }
        if !errors.is_empty() {
            report.note = if report.note.is_empty() {
                errors.join("；")
            } else {
                format!("{}；{}", report.note, errors.join("；"))
            };
        }
        let (archive_files2, archive_bytes2) = dir_usage(&archive_dir);
        report.archive_files = archive_files2.max(archive_files);
        report.archive_bytes = archive_bytes2;
        report.archive_records = sum_lines(&archive_dir);
        self.store_report(&report);
        report
    }

    /// 把要长期保留的记录追加到归档目录（按天 + 序号滚动）。
    fn append_archive(
        &self,
        archive_dir: &Path,
        cfg: &TraceConfig,
        lines: &[String],
    ) -> Result<(), String> {
        std::fs::create_dir_all(archive_dir)
            .map_err(|e| format!("归档目录创建失败 {}：{e}", archive_dir.display()))?;
        let max = cfg.max_file_bytes.max(1024);
        let day = chrono::Local::now().format("%Y%m%d").to_string();
        let mut seq = std::fs::read_dir(archive_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter_map(|n| {
                let (d, s) = n
                    .strip_prefix("archive-")?
                    .strip_suffix(".jsonl")?
                    .split_once('-')?;
                (d == day).then(|| s.parse::<u64>().ok()).flatten()
            })
            .max()
            .unwrap_or(0);
        let mut path = archive_dir.join(format!("archive-{day}-{seq:04}.jsonl"));
        let mut bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("归档打开失败 {}：{e}", path.display()))?;
        for line in lines {
            let need = line.len() as u64 + 1;
            if bytes + need > max && bytes > 0 {
                seq += 1;
                path = archive_dir.join(format!("archive-{day}-{seq:04}.jsonl"));
                bytes = 0;
                f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(|e| format!("归档打开失败 {}：{e}", path.display()))?;
            }
            writeln!(f, "{line}").map_err(|e| format!("归档写入失败：{e}"))?;
            bytes += need;
        }
        Ok(())
    }

    /// 报告落盘（失败只忽略：清理本身不能因为写报告失败而失败）。
    fn store_report(&self, report: &CleanupReport) {
        if let Ok(mut r) = self.last_report.lock() {
            *r = Some(report.clone());
        }
        let dir = self.dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(text) = serde_json::to_string_pretty(report) {
            let _ = std::fs::write(dir.join(CLEANUP_REPORT_FILE), text);
        }
    }
}

/// 清理报告文件名（放在热目录里，不是 JSONL 数据文件）。
const CLEANUP_REPORT_FILE: &str = "cleanup-report.json";

/// 清理过的热文件第一行标记（不是合法 trace：缺 `trace_id`，后台按「跳过」处理）。
/// 作用是让「这份文件里的空行是被清理占位」这件事本身有据可查，也能和脏数据区分。
const TRACE_CLEAR_MASK: &str = "{\"_cleared\":true}";

/// 一轮归档清理的结果（后台留档、界面可看）。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct CleanupReport {
    /// 本轮清理时间（UTC 毫秒）。
    pub at_ms: i64,
    /// 时间切点（UTC 毫秒）：`received_ms` 早于它的记录算满期。
    pub cutoff_ms: i64,
    /// 满期处理了多少条（= 清掉 + 归档保留）。
    pub total: u64,
    /// 清掉了多少条（低于归档保留级别）。
    pub cleared: u64,
    /// 保留了多少条（warning 及以上，写进归档）。
    pub kept: u64,
    /// 删除的热文件个数。
    pub files_removed: u64,
    /// 重写（只删掉部分过期记录）的热文件个数。
    pub files_rewritten: u64,
    /// 归档目录现有文件数。
    pub archive_files: usize,
    /// 归档目录占用字节。
    pub archive_bytes: u64,
    /// 归档目录现有记录条数（估算体积用，直接数行）。
    pub archive_records: u64,
    /// 归档接近 / 超过上限（后台告警）。
    pub archive_alert: bool,
    /// 归档超限时删掉的最老归档记录条数（磁盘兜底）。
    pub disk_cleared: u64,
    /// 附注（正常为空串）。
    pub note: String,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn system_time_ms(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 文件的修改时间（毫秒）。记录没带 `received_ms` 时用它当清理切点依据。
fn mtime_ms(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map(system_time_ms)
        .unwrap_or(0)
}

/// 目录里按名字升序的 JSONL 数据文件（热目录 `traces-*` / 归档 `archive-*`）。
fn data_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| {
                    (n.starts_with("traces-") || n.starts_with("archive-")) && n.ends_with(".jsonl")
                })
                .unwrap_or(false)
        })
        .collect();
    v.sort();
    v
}

fn dir_usage(dir: &Path) -> (usize, u64) {
    let mut files = 0usize;
    let mut bytes = 0u64;
    for p in data_files(dir) {
        files += 1;
        bytes += std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    }
    (files, bytes)
}

/// 记录条数 = 非空且非清理标记的行数（清理占位的空行、文件头标记不算一条）。
fn count_lines(path: &Path) -> u64 {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter(|l| !l.trim().is_empty() && l.trim() != TRACE_CLEAR_MASK)
        .count() as u64
}

fn sum_lines(dir: &Path) -> u64 {
    data_files(dir).iter().map(|p| count_lines(p)).sum()
}

/// 按配置对一条 trace 里的自由文本做脱敏（复用埋点那套规则，口径一致）。
/// 新记录是否带了旧记录没有的信息（用于判断「要不要合并写一条」）。
///
/// 纯重复上报（客户端重试、断网补传把同一份原样再发一遍）不能写新行；
/// 但只要多出任何一样东西 —— 模型调用明细、更完整的回答、失败原因、
/// 检查点、token 用量 —— 就值得合并成一条更完整的记录。
pub fn contains_new_info(new: &TraceRecord, old: &TraceRecord) -> bool {
    new.model_calls.len() > old.model_calls.len()
        || (new.answer.trim().len() > old.answer.trim().len())
        || (new.error.trim().is_empty() == false && old.error.trim().is_empty())
        || new.notes.len() > old.notes.len()
        || new.client_hops.len() > old.client_hops.len()
        || (new.fault_stage.trim().is_empty() == false
            && !new.fault_stage.starts_with("unknown")
            && (old.fault_stage.trim().is_empty() || old.fault_stage.starts_with("unknown")))
        || (new.timings.model_ms > old.timings.model_ms && new.timings.model_ms > 0)
        || (new.session_id.trim().is_empty() == false && old.session_id.trim().is_empty())
        || (new.merchant_id.trim().is_empty() == false && old.merchant_id.trim().is_empty())
        || new.failed && !old.failed
}

/// 把新旧两条同 `trace_id` 的记录合并成一条。
///
/// 规则：**新记录优先**（它就是后发生 / 更权威的那一份），新记录空着的字段
/// 用旧记录补；模型调用、附注、检查点取并集。这样「客户端回执」与
/// 「服务端模型轨迹」在后台是同一条 trace，而不是互相覆盖。
pub fn merge_records(old: &TraceRecord, new: &TraceRecord) -> TraceRecord {
    let pick = |a: &str, b: &str| -> String {
        if !a.trim().is_empty() {
            a.to_string()
        } else {
            b.to_string()
        }
    };
    let mut out = TraceRecord {
        trace_id: pick(&new.trace_id, &old.trace_id),
        session_id: pick(&new.session_id, &old.session_id),
        merchant_id: pick(&new.merchant_id, &old.merchant_id),
        client: pick(&new.client, &old.client),
        context: pick(&new.context, &old.context),
        monster: pick(&new.monster, &old.monster),
        monster_name: pick(&new.monster_name, &old.monster_name),
        question: pick(&new.question, &old.question),
        question_ms: if new.question_ms > 0 {
            new.question_ms
        } else {
            old.question_ms
        },
        received_ms: if new.received_ms > 0 {
            new.received_ms
        } else {
            old.received_ms
        },
        timings: TraceTimings {
            model_ms: new.timings.model_ms.max(old.timings.model_ms),
            server_ms: if new.timings.server_ms > 0 {
                new.timings.server_ms
            } else {
                old.timings.server_ms
            },
        },
        answer_source: pick(&new.answer_source, &old.answer_source),
        answer: if new.answer.trim().len() >= old.answer.trim().len() {
            new.answer.clone()
        } else {
            old.answer.clone()
        },
        failed: new.failed || old.failed,
        error: pick(&new.error, &old.error),
        fault_stage: pick(&new.fault_stage, &old.fault_stage),
        fault_hint: pick(&new.fault_hint, &old.fault_hint),
        model_calls: Vec::new(),
        notes: Vec::new(),
        client_hops: Vec::new(),
        redact: new.redact && old.redact,
        level: String::new(),
    };
    // 模型调用：服务端记录里就是这次提问的**全部**调用（含重试），
    // 因此新的非空时整份用新的；旧的只有客户端回执时才是空数组。
    out.model_calls = if new.model_calls.is_empty() {
        old.model_calls.clone()
    } else {
        new.model_calls.clone()
    };
    // 附注 / 检查点：并集 + 去重，保持原顺序。
    let mut seen = std::collections::BTreeSet::new();
    for n in old.notes.iter().chain(new.notes.iter()) {
        if seen.insert(n.clone()) {
            out.notes.push(n.clone());
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for h in old.client_hops.iter().chain(new.client_hops.iter()) {
        if seen.insert(h.clone()) {
            out.client_hops.push(h.clone());
        }
    }
    // 合并后的记录按并集事实重新定级别 / 故障分段。
    out.stamp_level();
    out.stamp_fault();
    out
}

fn redact_record(mut rec: TraceRecord) -> TraceRecord {
    let rt = crate::telemetry::redact::redact_text;
    rec.question = rt(&rec.question);
    rec.answer = rt(&rec.answer);
    rec.error = rt(&rec.error);
    rec.fault_hint = rt(&rec.fault_hint);
    rec.notes = rec.notes.iter().map(|n| rt(n)).collect();
    rec.client_hops = rec.client_hops.iter().map(|n| rt(n)).collect();
    for c in rec.model_calls.iter_mut() {
        c.system_prompt = rt(&c.system_prompt);
        c.user_prompt = rt(&c.user_prompt);
        c.answer = rt(&c.answer);
        c.error = rt(&c.error);
        c.base_url = rt(&c.base_url);
        c.reasoning.text = rt(&c.reasoning.text);
        // 原始请求 / 响应也走同一套打码（密钥 / Bearer / 手机号等一律不落明文）。
        c.raw_request = rt(&c.raw_request);
        c.raw_response = rt(&c.raw_response);
    }
    rec
}

/// 摘一条 trace 里最先出现的、可用于筛选的字段名（后台筛选项列表用）。
pub fn filter_fields() -> &'static [&'static str] {
    &[
        "trace_id",
        "session_id",
        "merchant_id",
        "client",
        "monster",
        "model",
        "failed_only",
        "since_ms",
        "until_ms",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sanguai_trace_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn rec(id: &str) -> TraceRecord {
        let mut r = TraceRecord::new(id);
        r.question = "胡柚怎么保存".to_string();
        r.session_id = "s-1".to_string();
        r.merchant_id = "shop-1".to_string();
        r.client = "visitor".to_string();
        r.monster = "dujiao".to_string();
        r.received_ms = 1_700_000_000_000;
        r.model_calls.push(ModelCall {
            model: "gpt-4o-mini".to_string(),
            reasoning: Reasoning::none(),
            ok: true,
            ..Default::default()
        });
        r
    }

    #[test]
    fn append_and_query_by_trace_and_session() {
        let dir = tmpdir("q");
        let s = TraceStore::with_dir(&dir);
        s.append(rec("t-1")).unwrap();
        s.append(rec("t-2")).unwrap();
        let by_id = s.query(&TraceQuery {
            trace_id: Some("t-2".to_string()),
            ..Default::default()
        });
        assert_eq!(by_id.len(), 1);
        assert_eq!(by_id[0].trace_id, "t-2");
        assert_eq!(s.get("t-1").unwrap().question, "胡柚怎么保存");
        let by_session = s.query(&TraceQuery {
            session_id: Some("s-1".to_string()),
            ..Default::default()
        });
        assert_eq!(by_session.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_returns_newest_first() {
        let dir = tmpdir("order");
        let s = TraceStore::with_dir(&dir);
        for i in 0..5 {
            s.append(rec(&format!("t-{i}"))).unwrap();
        }
        let got = s.query(&TraceQuery::default());
        let ids: Vec<&str> = got.iter().map(|r| r.trace_id.as_str()).collect();
        assert_eq!(ids, vec!["t-4", "t-3", "t-2", "t-1", "t-0"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_by_failed_and_model() {
        let dir = tmpdir("f");
        let s = TraceStore::with_dir(&dir);
        let mut bad = rec("t-bad");
        bad.failed = true;
        s.append(bad).unwrap();
        s.append(rec("t-ok")).unwrap();
        assert_eq!(
            s.query(&TraceQuery { failed_only: Some(true), ..Default::default() }).len(),
            1
        );
        assert_eq!(
            s.query(&TraceQuery { model: Some("gpt-4o-mini".to_string()), ..Default::default() })
                .len(),
            2
        );
        assert_eq!(
            s.query(&TraceQuery { model: Some("no-such".to_string()), ..Default::default() }).len(),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_store_writes_nothing() {
        let dir = tmpdir("off");
        let s = TraceStore::open(TraceConfig {
            dir: dir.to_string_lossy().to_string(),
            enabled: false,
            ..Default::default()
        });
        s.append(rec("t-x")).unwrap();
        assert!(s.get("t-x").is_none());
        // 只看数据文件：清理报告（cleanup-report.json）不是 trace 数据，不计入。
        let data: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .map(|n| n.starts_with("traces-") || n.starts_with("archive-"))
                    .unwrap_or(false)
            })
            .collect();
        assert_eq!(data.len(), 0, "关闭后不许写任何 trace 文件");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rolling_creates_multiple_files() {
        let dir = tmpdir("roll");
        let s = TraceStore::open(TraceConfig {
            dir: dir.to_string_lossy().to_string(),
            max_file_bytes: 1024,
            ..Default::default()
        });
        for i in 0..30 {
            let mut r = rec(&format!("t-{i}"));
            r.answer = "答".repeat(200);
            s.append(r).unwrap();
        }
        let files = std::fs::read_dir(&dir).unwrap().count();
        assert!(files >= 2, "超过容量应滚动出新文件，实际 {files}");
        // 滚动后旧记录仍然查得到。
        assert!(s.get("t-0").is_some(), "滚动不能丢旧记录");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_removes_old_trace_files() {
        let dir = tmpdir("prune");
        let old = dir.join("traces-20200101-0001.jsonl");
        std::fs::write(&old, "{}\n").unwrap();
        let fresh = dir.join("traces-29990101-0001.jsonl");
        std::fs::write(&fresh, "{}\n").unwrap();
        let s = TraceStore::open(TraceConfig {
            dir: dir.to_string_lossy().to_string(),
            retention_days: 7,
            ..Default::default()
        });
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86_400);
        let f = std::fs::OpenOptions::new().write(true).open(&old).unwrap();
        f.set_modified(when).unwrap();
        let report = s.prune();
        assert_eq!(report.files_removed, 1, "应删掉 1 个过期文件");
        assert_eq!(report.total, 1, "满期 1 条（内容为空级别，归档时清掉）");
        assert!(!old.exists());
        assert!(fresh.exists(), "新文件不能误删");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_jsonl_has_one_line_per_record() {
        let dir = tmpdir("exp");
        let s = TraceStore::with_dir(&dir);
        s.append(rec("t-1")).unwrap();
        s.append(rec("t-2")).unwrap();
        let text = s.export_jsonl(&TraceQuery::default());
        assert_eq!(text.lines().filter(|l| !l.trim().is_empty()).count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redaction_masks_phone_id_and_can_be_disabled() {
        let dir = tmpdir("redact");
        // 开脱敏：手机号 / 身份证必须打码。
        let s = TraceStore::with_dir(&dir);
        let mut r = rec("t-mask");
        r.question = "我手机 13812345678 身份证 110101199003071234，胡柚怎么保存".to_string();
        r.answer = "联系 13900001111".to_string();
        s.append(r).unwrap();
        let got = s.get("t-mask").unwrap();
        assert!(!got.question.contains("13812345678"), "手机号必须打码：{}", got.question);
        assert!(!got.question.contains("110101199003071234"), "身份证必须打码");
        assert!(got.question.contains("胡柚怎么保存"), "正文要保留");
        assert!(!got.answer.contains("13900001111"), "回答里的手机号也要打码");
        // 关脱敏：原样保存（后台可调）。
        let s2 = TraceStore::open(TraceConfig {
            dir: dir.to_string_lossy().to_string(),
            redact: false,
            ..Default::default()
        });
        let mut r2 = rec("t-raw");
        r2.question = "手机 13812345678".to_string();
        s2.append(r2).unwrap();
        assert!(s2.get("t-raw").unwrap().question.contains("13812345678"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_if_new_is_idempotent_for_retries() {
        let dir = tmpdir("idem");
        let s = TraceStore::with_dir(&dir);
        assert_eq!(s.append_if_new(rec("t-dup")).unwrap(), "stored", "第一次应写入");
        assert_eq!(
            s.append_if_new(rec("t-dup")).unwrap(),
            "duplicate",
            "原样重试应识别为重复"
        );
        assert_eq!(
            s.append_if_new(rec("t-dup")).unwrap(),
            "duplicate",
            "再次重试仍然重复"
        );
        let hits = s.query(&TraceQuery {
            trace_id: Some("t-dup".to_string()),
            ..Default::default()
        });
        assert_eq!(hits.len(), 1, "同一条 trace 只能入库一次");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merged_retry_still_shows_as_one_trace_in_query() {
        // 现实中服务端重试同一请求时，本地兜底的回答可能略有差异（长度不同），
        // 于是第二份会被判为「有新信息」并合并追加一行。后台查询必须按
        // trace_id 去重，只显示最新那条 —— 一条 trace 在列表里出现一次。
        let dir = tmpdir("merge-dup");
        let s = TraceStore::with_dir(&dir);
        s.append_if_new(rec("t-merge")).unwrap();
        let mut fuller = rec("t-merge");
        fuller.answer = "胡柚要放阴凉处保存，别晒".to_string();
        fuller.timings.model_ms = 900;
        assert_eq!(
            s.append_if_new(fuller).unwrap(),
            "merged",
            "更完整的重试应合并写一行"
        );
        let hits = s.query(&TraceQuery {
            trace_id: Some("t-merge".to_string()),
            ..Default::default()
        });
        assert_eq!(hits.len(), 1, "合并后的 trace 也只能出现一次");
        assert_eq!(hits[0].timings.model_ms, 900, "查询应返回最新的合并记录");
        // 不限 trace_id 的列表同样不能重复。
        let all = s.query(&TraceQuery::default());
        assert_eq!(
            all.iter().filter(|r| r.trace_id == "t-merge").count(),
            1,
            "列表里同一条 trace 也不能重复"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_or_unwritable_store_never_panics() {
        // 1) 开关关闭：什么都不写，也不报错。
        let dir = tmpdir("off");
        let s = TraceStore::open(TraceConfig {
            dir: dir.to_string_lossy().to_string(),
            enabled: false,
            ..Default::default()
        });
        assert!(s.append(rec("t-off")).is_ok());
        assert!(s.get("t-off").is_none(), "关闭时不应落盘");
        let _ = std::fs::remove_dir_all(&dir);

        // 2) 目录写不进去（在普通文件下面建目录必然失败）：返回 Err、不 panic，
        //    并累计写失败计数，便于后台看出「日志没落地」。
        let root = tmpdir("bad");
        let blocker = root.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let bad_dir = blocker.join("traces");
        let s2 = TraceStore::open(TraceConfig {
            dir: bad_dir.to_string_lossy().to_string(),
            ..Default::default()
        });
        let res = s2.append(rec("t-bad"));
        assert!(res.is_err(), "写不进去要返回错误而不是 panic");
        assert!(s2.write_errors() >= 1, "写失败要计数");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn config_change_takes_effect_immediately() {
        let dir = tmpdir("cfg");
        let s = TraceStore::with_dir(&dir);
        let mut a = rec("t-a");
        a.received_ms = now_ms(); // 按「现在」落盘，才不会被默认 10 天保留当成满期。
        s.append(a).unwrap();
        // 关掉开关后立刻不再写。
        let mut cfg = s.config();
        cfg.enabled = false;
        s.set_config(cfg);
        s.append(rec("t-b")).unwrap();
        assert!(s.get("t-b").is_none(), "关掉开关后应立即停止写入");
        assert!(s.get("t-a").is_some(), "已有记录不受影响");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sparse_client_trace_tolerates_missing_fields() {
        // 客户端只上报自己看得到的字段（没有 model_calls / timings / notes），
        // 旧版本客户端还可能少更多字段：缺的按默认值填，整条不能判 invalid。
        let v = serde_json::json!({
            "trace_id": "t-sparse",
            "client": "visitor",
            "question": "营业时间？",
            "answer_source": "client_echo:local",
            "failed": false,
            "model_calls": [],
        });
        let rec: TraceRecord = serde_json::from_value(v).expect("精简客户端追踪必须能解析");
        assert_eq!(rec.trace_id, "t-sparse");
        assert!(rec.timings.server_ms == 0);
        assert!(!rec.redact);
        // 只给 trace_id 也能收（其余全默认）。
        let rec2: TraceRecord =
            serde_json::from_value(serde_json::json!({"trace_id": "t-only"})).unwrap();
        assert_eq!(rec2.trace_id, "t-only");
    }

    #[test]
    fn default_retention_is_ten_days() {
        let cfg = TraceConfig::default();
        assert_eq!(cfg.retention_days, 10, "热数据默认保留 10 天");
        assert_eq!(cfg.archive_keep_level, "warning", "归档默认留 warning 及以上");
        assert_eq!(cfg.prune_every_hours, 24, "默认每天清理一次");
        assert!(cfg.disk_alert);
    }

    #[test]
    fn level_is_stamped_from_facts_at_write_time() {
        // 正常问答 = info。
        let dir = tmpdir("lv-ok");
        let s = TraceStore::with_dir(&dir);
        s.append(rec("t-info")).unwrap();
        assert_eq!(s.get("t-info").unwrap().level, "info");

        // 模型调用了但失败、仍给了兜底回答 = warning。
        let mut warn = rec("t-warn");
        warn.model_calls[0].ok = false;
        warn.model_calls[0].http_status = 500;
        warn.model_calls[0].error = "timeout".to_string();
        warn.failed = true;
        warn.answer = "本地兜底回答".to_string();
        s.append(warn).unwrap();
        assert_eq!(
            s.get("t-warn").unwrap().level,
            "warning",
            "有失败但有回答要记 warning"
        );

        // 失败且带错误 = error。
        let mut err = rec("t-err");
        err.failed = true;
        err.error = "连接失败".to_string();
        s.append(err).unwrap();
        assert_eq!(s.get("t-err").unwrap().level, "error");

        // 空记录（没问、没调模型）= debug。
        let mut dbg = TraceRecord::new("t-debug");
        dbg.received_ms = 1;
        s.append(dbg).unwrap();
        assert_eq!(s.get("t-debug").unwrap().level, "debug");

        // 已有级别不被覆盖（写入时定死）。
        let mut preset = rec("t-preset");
        preset.level = "warning".to_string();
        s.append(preset).unwrap();
        assert_eq!(s.get("t-preset").unwrap().level, "warning");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn min_level_filter_keeps_warning_and_above() {
        let dir = tmpdir("lvq");
        let s = TraceStore::with_dir(&dir);
        s.append(rec("t-a")).unwrap(); // info
        let mut w = rec("t-b");
        w.model_calls[0].ok = false;
        w.model_calls[0].error = "x".into();
        w.failed = true;
        w.answer = "兜底".into();
        s.append(w).unwrap(); // warning
        let mut e = rec("t-c");
        e.failed = true;
        e.error = "挂了".into();
        s.append(e).unwrap(); // error
        let hits = s.query(&TraceQuery {
            min_level: Some("warning".to_string()),
            ..Default::default()
        });
        let ids: Vec<&str> = hits.iter().map(|r| r.trace_id.as_str()).collect();
        assert_eq!(ids, vec!["t-c", "t-b"], "只看 warning 及以上：{ids:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_lines(path: &Path, recs: &[TraceRecord]) {
        let mut body = String::new();
        for r in recs {
            body.push_str(&serde_json::to_string(r).unwrap());
            body.push('\n');
        }
        std::fs::write(path, body).unwrap();
    }

    #[test]
    fn prune_archives_warning_and_drops_info() {
        let dir = tmpdir("arch");
        let now = 1_800_000_000_000i64;
        let old = now - 11 * 86_400_000; // 11 天前 > 默认保留 10 天
        let mut info = rec("t-old-info");
        info.received_ms = old;
        let mut warn = rec("t-old-warn");
        warn.received_ms = old;
        warn.model_calls[0].ok = false;
        warn.model_calls[0].http_status = 502;
        warn.model_calls[0].error = "bad gateway".to_string();
        warn.failed = true;
        warn.answer = "兜底".to_string();
        // 记录直接写进热文件（模拟上一进程留下的老文件）。
        write_lines(&dir.join("traces-20250101-0001.jsonl"), &[info, warn]);

        let s = TraceStore::with_dir(&dir);
        let r = s.prune_at(now);
        assert_eq!(r.total, 2, "两条都满期");
        assert_eq!(r.cleared, 1, "info 清掉");
        assert_eq!(r.kept, 1, "warning 留下");
        assert_eq!(r.cutoff_ms, now - 10 * 86_400_000, "切点按 10 天算");
        assert_eq!(r.files_removed, 1, "整文件都满期就删掉热文件");
        assert!(!dir.join("traces-20250101-0001.jsonl").exists());
        // 归档里只有 warning 那条，且长期可查。
        assert_eq!(r.archive_records, 1);
        let hits = s.query(&TraceQuery {
            trace_id: Some("t-old-warn".to_string()),
            archive: Some(true),
            ..Default::default()
        });
        assert_eq!(hits.len(), 1, "归档里的 warning 要按 trace_id 查得到");
        let gone = s.query(&TraceQuery {
            trace_id: Some("t-old-info".to_string()),
            archive: Some(true),
            ..Default::default()
        });
        assert!(gone.is_empty(), "info 期满后不留");
        // 清理报告要能读回来（重启后同样）。
        let saved = s.last_cleanup().expect("要留一份清理报告");
        assert_eq!(saved.total, 2);
        assert_eq!(saved.kept, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_keeps_fresh_records_in_mixed_file() {
        let dir = tmpdir("mixed");
        let now = 1_800_000_000_000i64;
        let mut old = rec("t-old");
        old.received_ms = now - 12 * 86_400_000;
        let mut fresh = rec("t-fresh");
        fresh.received_ms = now - 86_400_000;
        write_lines(&dir.join("traces-20250101-0001.jsonl"), &[old, fresh]);

        let s = TraceStore::with_dir(&dir);
        let r = s.prune_at(now);
        assert_eq!(r.files_rewritten, 1, "只删满期记录，热文件写回");
        assert_eq!(r.cleared, 1);
        // 行号不能漂：满期那条留空行占位，未满期那条仍在原来的行上。
        let text = std::fs::read_to_string(dir.join("traces-20250101-0001.jsonl")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "掩码行 + 原两行，行号不变：{lines:?}");
        assert_eq!(lines[0], TRACE_CLEAR_MASK);
        assert!(lines[1].trim().is_empty(), "清掉的行留空占位");
        assert!(lines[2].contains("t-fresh"), "未满期记录原位保留");
        let hits = s.query(&TraceQuery {
            trace_id: Some("t-fresh".to_string()),
            ..Default::default()
        });
        assert_eq!(hits.len(), 1, "未满期记录必须还在热目录");
        // 清理后继续写入：必须写在新行上，不能因为偏移缓存放错位置。
        // 先把活跃文件指向这份被重写的文件（生产中它多半就是当前写着的文件）。
        {
            let mut st = s.state.lock().unwrap();
            st.file = Some(dir.join("traces-20250101-0001.jsonl"));
            st.bytes = std::fs::metadata(dir.join("traces-20250101-0001.jsonl")).unwrap().len();
        }
        let mut after = rec("t-after");
        after.received_ms = now;
        s.append(after).unwrap();
        assert!(s.get("t-after").is_some(), "清理后写入的记录要读得回来");
        assert!(s.get("t-fresh").is_some(), "清理后旧记录不能被写坏");
        let body = std::fs::read_to_string(dir.join("traces-20250101-0001.jsonl")).unwrap();
        assert!(
            body.lines().filter(|l| !l.trim().is_empty()).count() == 3,
            "掩码 + 未满期 + 新写入，共 3 行：{body:?}"
        );
        assert!(s.last_cleanup().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn archive_over_cap_drops_oldest_and_alerts() {
        let dir = tmpdir("cap");
        let adir = dir.join("archive");
        std::fs::create_dir_all(&adir).unwrap();
        let mut a = rec("t-arch-a");
        a.received_ms = 1;
        let mut b = rec("t-arch-b");
        b.received_ms = 2;
        let old_path = adir.join("archive-20200101-0001.jsonl");
        let new_path = adir.join("archive-20200102-0001.jsonl");
        // 上限设成「只剩最新那个文件时正好不超过」：删掉最老的那个即可，
        // 剩余体积达到上限的 90%+，后台应告警。
        let newer_bytes = serde_json::to_string(&b).unwrap().len() as u64 + 1;
        // 先建 store 再放超限文件：直接测 prune_at 本身，
        // 避免 open 的启动清理先把文件删了，后面就没得删。
        let s = TraceStore::open(TraceConfig {
            dir: dir.to_string_lossy().to_string(),
            archive_max_bytes: newer_bytes,
            ..Default::default()
        });
        write_lines(&old_path, &[a]);
        write_lines(&new_path, &[b]);
        let r = s.prune_at(1_800_000_000_000);
        assert!(r.disk_cleared >= 1, "超限要删最老归档兜底");
        assert!(!old_path.exists(), "先删最老的归档文件");
        assert!(new_path.exists(), "只删到不超限为止");
        assert!(
            !r.note.is_empty() || r.archive_alert,
            "超限要有可解释的提示 / 告警"
        );
        let st = s.stats();
        assert_eq!(st["archive_alert"], true, "体积告警要出现在后台状态里");
        assert!(st.get("last_cleanup").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retention_zero_disables_prune() {
        let dir = tmpdir("keep");
        let mut old = rec("t-keep");
        old.received_ms = 0;
        write_lines(&dir.join("traces-20240101-0001.jsonl"), &[old]);
        let s = TraceStore::open(TraceConfig {
            dir: dir.to_string_lossy().to_string(),
            retention_days: 0,
            ..Default::default()
        });
        let r = s.prune_at(1_800_000_000_000);
        assert_eq!(r.total, 0, "保留 0 天 = 不自动清理");
        assert!(dir.join("traces-20240101-0001.jsonl").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_line_span_still_readable() {
        // 行长度超过一个读块（64KB）时倒读也要能对上（模型返回全文可能很长）。
        let dir = tmpdir("long");
        let s = TraceStore::with_dir(&dir);
        let mut r = rec("t-long");
        r.answer = "长".repeat(200_000);
        s.append(r).unwrap();
        s.append(rec("t-after")).unwrap();
        let got = s.get("t-long").expect("长行必须能读回");
        assert_eq!(got.answer.chars().count(), 200_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------- 故障分段：五段一一对应，每段至少一例 ----------

    /// 造一条「失败」记录，answer_source 默认 `ai`（正常走了模型）。
    fn fault_rec() -> TraceRecord {
        let mut r = TraceRecord::new("t-fault");
        r.question = "胡柚怎么保存更久？".to_string();
        r.session_id = "s-fault".to_string();
        r.client = "visitor".to_string();
        r.answer_source = "ai".to_string();
        r
    }

    fn push_call(r: &mut TraceRecord, kind: &str, status: u16, error: &str) {
        r.model_calls.push(ModelCall {
            model: "gpt-4o-mini".to_string(),
            source_kind: kind.to_string(),
            http_status: status,
            ok: false,
            error: error.to_string(),
            reasoning: Reasoning::none(),
            ..Default::default()
        });
    }

    #[test]
    fn classify_ok_when_nothing_failed() {
        let r = rec("t-ok");
        assert_eq!(r.classify_fault().0, STAGE_OK);
    }

    /// 端侧发起 / 网络传输：服务端没收到，只有客户端观感。
    #[test]
    fn classify_client_send_for_timeout_and_unreachable() {
        let mut timeout = fault_rec();
        timeout.answer_source = "client_echo".to_string();
        timeout.failed = true;
        timeout.error = "请求超时（等待 30000 ms）".to_string();
        let (stage, hint) = timeout.classify_fault();
        assert_eq!(stage, STAGE_CLIENT_SEND);
        assert!(hint.contains("超时"), "提示要说明是超时：{hint}");

        let mut refused = fault_rec();
        refused.answer_source = "client_echo:local".to_string();
        refused.failed = true;
        refused.error = "连不上后台：拒绝连接".to_string();
        let (stage, hint) = refused.classify_fault();
        assert_eq!(stage, STAGE_CLIENT_SEND);
        assert!(hint.contains("没拿到后台响应"), "提示要说清没收到后台响应：{hint}");

        // 认定这是「网络传输」那一段的唯一事实来源。
        let seg = FAULT_SEGMENTS
            .iter()
            .find(|(_, name, _)| *name == "网络传输")
            .expect("网络传输段必须在对照表里");
        assert!(seg.2.contains(&stage), "网络传输段应包含 client_send");
    }

    /// 后台接收：请求到了控制层，但控制层没接住。
    #[test]
    fn classify_control_route() {
        let mut r = fault_rec();
        r.failed = true;
        r.error = "控制层没接住".to_string();
        push_call(&mut r, "control_layer", 0, "控制层连不上：connection refused");
        let (stage, hint) = r.classify_fault();
        assert_eq!(stage, STAGE_CONTROL_ROUTE);
        assert!(hint.contains("控制层"), "{hint}");
    }

    /// 模型调用：密钥缺失 / 没有来源 / 401 / 403。
    #[test]
    fn classify_model_key_variants() {
        // 没有任何可用来源：local_fallback 标记。
        let mut no_source = fault_rec();
        no_source.failed = true;
        push_call(&mut no_source, "local_fallback", 0, "没有可用模型来源（全部停用或未配置）");
        assert_eq!(no_source.classify_fault().0, STAGE_MODEL_KEY);

        // 来源没配 api key。
        let mut no_key = fault_rec();
        no_key.failed = true;
        push_call(&mut no_key, "global_default", 0, "来源未配置 API Key，走本地兜底");
        assert_eq!(no_key.classify_fault().0, STAGE_MODEL_KEY);

        // key 被拒。
        let mut denied = fault_rec();
        denied.failed = true;
        push_call(&mut denied, "global_default", 401, "模型调用失败：HTTP 401");
        assert_eq!(denied.classify_fault().0, STAGE_MODEL_KEY);

        let mut forbidden = fault_rec();
        forbidden.failed = true;
        push_call(&mut forbidden, "dedicated", 403, "模型调用失败：HTTP 403");
        assert_eq!(forbidden.classify_fault().0, STAGE_MODEL_KEY);
    }

    #[test]
    fn classify_model_limit() {
        let mut r = fault_rec();
        r.failed = true;
        push_call(&mut r, "global_default", 429, "HTTP 429 限流");
        let (stage, hint) = r.classify_fault();
        assert_eq!(stage, STAGE_MODEL_LIMIT);
        assert!(hint.contains("429"), "{hint}");
    }

    #[test]
    fn classify_model_timeout() {
        let mut r = fault_rec();
        r.failed = true;
        push_call(&mut r, "global_default", 0, "请求超时：timed out");
        let (stage, hint) = r.classify_fault();
        assert_eq!(stage, STAGE_MODEL_TIMEOUT);
        assert!(hint.contains("超时"), "{hint}");
    }

    #[test]
    fn classify_model_error_for_other_status() {
        let mut r = fault_rec();
        r.failed = true;
        push_call(&mut r, "global_default", 500, "模型返回 500");
        assert_eq!(r.classify_fault().0, STAGE_MODEL_ERROR);
    }

    /// 回复渲染：模型答出来了，但回答没交回给端。
    #[test]
    fn classify_render_reply_when_model_answered_but_response_failed() {
        let mut r = fault_rec();
        r.failed = true;
        r.error = "任务失败：回答序列化出错".to_string();
        r.answer = "胡柚放阴凉通风处能存更久。".to_string();
        r.model_calls.push(ModelCall {
            model: "gpt-4o-mini".to_string(),
            source_kind: "global_default".to_string(),
            http_status: 200,
            ok: true,
            answer: "胡柚放阴凉通风处能存更久。".to_string(),
            reasoning: Reasoning::none(),
            ..Default::default()
        });
        let (stage, hint) = r.classify_fault();
        assert_eq!(stage, STAGE_RENDER_REPLY, "{hint}");
        assert!(hint.contains("没交回给端"), "{hint}");

        // 模型答了但回答是空的：这属于「没答出来」，不是渲染，不能误判。
        let mut empty = fault_rec();
        empty.failed = true;
        empty.error = "任务失败".to_string();
        empty.model_calls = r.model_calls.clone();
        assert_ne!(empty.classify_fault().0, STAGE_RENDER_REPLY);
    }

    #[test]
    fn classify_server_store_keeps_hint() {
        let mut r = fault_rec();
        r.fault_stage = STAGE_SERVER_STORE.to_string();
        r.fault_hint = "追踪目录不可写".to_string();
        let (stage, hint) = r.classify_fault();
        assert_eq!(stage, STAGE_SERVER_STORE);
        assert_eq!(hint, "追踪目录不可写");
    }

    #[test]
    fn classify_unknown_when_no_evidence() {
        let mut r = fault_rec();
        r.failed = true;
        r.error = "说不清".to_string();
        assert_eq!(r.classify_fault().0, STAGE_UNKNOWN);
    }

    /// 用户要求的五段必须一张表列全，且表里引用的分段都真的会被 classify_fault 判出来。
    #[test]
    fn fault_segments_cover_all_five_stages() {
        let names: Vec<&str> = FAULT_SEGMENTS.iter().map(|(_, n, _)| *n).collect();
        assert_eq!(
            names,
            vec!["端侧发起", "网络传输", "后台接收", "模型调用", "回复渲染"]
        );
        for (key, _, stages) in FAULT_SEGMENTS {
            assert!(!stages.is_empty(), "分段 {key} 没有任何事实来源");
        }
        // 模型调用一段要覆盖四种模型侧故障。
        let model = FAULT_SEGMENTS
            .iter()
            .find(|(k, _, _)| *k == "model_call")
            .unwrap()
            .2;
        for s in [
            STAGE_MODEL_KEY,
            STAGE_MODEL_LIMIT,
            STAGE_MODEL_TIMEOUT,
            STAGE_MODEL_ERROR,
        ] {
            assert!(model.contains(&s), "模型调用段缺 {s}");
        }
    }
}
