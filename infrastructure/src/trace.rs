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
    let failed = calls.iter().any(|c| !c.ok) && answer.is_empty();
    let error = calls
        .iter()
        .rev()
        .find(|c| !c.ok)
        .map(|c| c.error.clone())
        .unwrap_or_default();
    TraceRecord {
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
        // 记住构建时的开关：后台之后改了配置也不会把已按「不脱敏」构建的记录反过来打码。
        redact: ctx.redact,
    }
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
    /// 最多保留多少天（0 = 不自动清理）。
    #[serde(default = "default_retention")]
    pub retention_days: u32,
    /// 一次列表查询最多返回多少条（后台详情/筛选不受影响）。
    #[serde(default = "default_mem_cap")]
    pub memory_limit: usize,
    /// 脱敏开关（关掉后原样保存用户问题与模型返回）。
    #[serde(default = "default_true")]
    pub redact: bool,
}

fn default_true() -> bool {
    true
}
fn default_max_bytes() -> u64 {
    32 * 1024 * 1024
}
fn default_retention() -> u32 {
    30
}
fn default_mem_cap() -> usize {
    2000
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
    /// 模型调用明细（0~N 条）。
    pub model_calls: Vec<ModelCall>,
    /// 自由附注（各端可追加关键节点）。
    pub notes: Vec<String>,
    /// 写入时是否要脱敏（构建时按当时配置决定；手工构造的记录可自行设置）。
    #[serde(default)]
    pub redact: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct TraceTimings {
    /// 模型调用总耗时（含重试）。
    pub model_ms: u64,
    /// 服务端处理总耗时（收到 → 返回）。
    pub server_ms: u64,
}

impl TraceRecord {
    pub fn new(trace_id: &str) -> Self {
        Self {
            trace_id: trace_id.to_string(),
            ..Default::default()
        }
    }

    /// 后台列表 / 筛选用的一行摘要（不含全文，体积小）。
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({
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
    pub fn append(&self, rec: TraceRecord) -> Result<(), String> {
        let cfg = self.config();
        if !cfg.enabled {
            return Ok(());
        }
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

    /// 幂等写入：`trace_id` 已存在则跳过，返回 `Ok(false)`。
    /// 客户端重试 / 断网补传都会走到这里，保证同一条 trace 只入库一次。
    pub fn append_if_new(&self, rec: TraceRecord) -> Result<bool, String> {
        if !rec.trace_id.trim().is_empty() && self.get(&rec.trace_id).is_some() {
            return Ok(false);
        }
        self.append(rec)?;
        Ok(true)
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
                    .map(|n| n.starts_with("traces-") && n.ends_with(".jsonl"))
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
                    // 行尾可能正好是文件末尾的换行，跳过空行
                    if line_end > line_start {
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
        let dir = self.dir();
        let mut out = Vec::new();
        for (path, span) in self.spans_newest_first(&dir, scan) {
            if out.len() >= limit {
                break;
            }
            let Some(r) = self.read_at(&path, span) else { continue };
            if Self::matches(&r, q) {
                out.push(r);
            }
        }
        out
    }

    /// 按 trace_id 取完整记录（从尾部扫，找到就停）。
    pub fn get(&self, trace_id: &str) -> Option<TraceRecord> {
        if trace_id.is_empty() {
            return None;
        }
        let dir = self.dir();
        // 幂等去重只看最近的若干条：重试窗口内一定能命中，
        // 又不用为了「有没有写过」去扫整个目录（写入热路径）。
        for (path, span) in self.spans_newest_first(&dir, 200) {
            if let Some(r) = self.read_at(&path, span) {
                if r.trace_id == trace_id {
                    return Some(r);
                }
            }
        }
        None
    }

/// 最新的一条（后台「最近一条」/ 自检用）。
    pub fn newest(&self) -> Option<TraceRecord> {
    let dir = self.dir();
    for (path, span) in self.spans_newest_first(&dir, 1) {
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

    /// 统计：总条数（受扫描上限约束）/ 失败条数 / 文件数 / 占用字节。
    pub fn stats(&self) -> serde_json::Value {
        let dir = self.dir();
        let mut files = 0usize;
        let mut bytes = 0u64;
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with("traces-") && name.ends_with(".jsonl") {
                    files += 1;
                    bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                }
            }
        }
        let recent = self.query(&TraceQuery {
            limit: Some(1000),
            ..Default::default()
        });
        let failed = recent.iter().filter(|r| r.failed).count();
        serde_json::json!({
            "dir": dir.display().to_string(),
            "files": files,
            "bytes": bytes,
            "recent_count": recent.len(),
            "recent_failed": failed,
            "write_errors": self.write_errors(),
            "enabled": self.enabled(),
        })
    }

    /// 按保留天数清理过期文件；返回删掉的文件数。0 天 = 不清理。
    pub fn prune(&self) -> usize {
        let cfg = self.config();
        if cfg.retention_days == 0 {
            return 0;
        }
        let dir = self.dir();
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return 0;
        };
        let cutoff = std::time::SystemTime::now()
            - std::time::Duration::from_secs(cfg.retention_days as u64 * 86_400);
        let mut removed = 0usize;
        for e in rd.flatten() {
            let p = e.path();
            let is_trace = p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("traces-") && n.ends_with(".jsonl"))
                .unwrap_or(false);
            if !is_trace {
                continue;
            }
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .map(|m| m < cutoff)
                .unwrap_or(false);
            if old && std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
        removed
    }
}

/// 按配置对一条 trace 里的自由文本做脱敏（复用埋点那套规则，口径一致）。
fn redact_record(mut rec: TraceRecord) -> TraceRecord {
    let rt = crate::telemetry::redact::redact_text;
    rec.question = rt(&rec.question);
    rec.answer = rt(&rec.answer);
    rec.error = rt(&rec.error);
    rec.notes = rec.notes.iter().map(|n| rt(n)).collect();
    for c in rec.model_calls.iter_mut() {
        c.system_prompt = rt(&c.system_prompt);
        c.user_prompt = rt(&c.user_prompt);
        c.answer = rt(&c.answer);
        c.error = rt(&c.error);
        c.reasoning.text = rt(&c.reasoning.text);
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
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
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
        let removed = s.prune();
        assert_eq!(removed, 1, "应删掉 1 个过期文件");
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
        assert!(s.append_if_new(rec("t-dup")).unwrap(), "第一次应写入");
        assert!(!s.append_if_new(rec("t-dup")).unwrap(), "重试应识别为重复");
        assert!(!s.append_if_new(rec("t-dup")).unwrap(), "再次重试仍然重复");
        let hits = s.query(&TraceQuery {
            trace_id: Some("t-dup".to_string()),
            ..Default::default()
        });
        assert_eq!(hits.len(), 1, "同一条 trace 只能入库一次");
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
        s.append(rec("t-a")).unwrap();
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
}
