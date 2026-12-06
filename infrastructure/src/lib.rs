//! 《三小妖上岗》基础设施层（crate: sanguai-infrastructure）。
//!
//! DDD 分层：本层实现领域层定义的仓储 trait 与应用层定义的端口——
//! sled 仓储、内嵌知识仓储、OpenAI 协议网关、HTTP 客户端 / 服务端传输。
//! 接口层（三个 app）只通过本层与应用层工作，不直接碰 sled / HTTP 细节。

pub mod api_contract;
pub mod applog;
pub mod client_trace;
pub mod data_keys;
pub mod embedded;
pub mod exit_gate;
pub mod http_client;
#[cfg(feature = "http-server")]
pub mod admin_api;
#[cfg(feature = "http-server")]
pub mod http_server;
pub mod metrics;
pub mod openai;
pub mod platform_admin;
pub mod prefs;
pub mod sled_store;
pub mod support;
pub mod telemetry;
pub mod trace;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ---------------- 内嵌种子知识库 ----------------
pub static KB_BYTES: &[u8] = include_bytes!("../../assets/kb.json");

#[derive(Deserialize)]
pub struct KbSeed {
    pub visitor: Vec<sanguai_domain::QaEntry>,
    pub stories: Vec<sanguai_domain::Story>,
    pub shops: Vec<sanguai_domain::Shop>,
}

pub fn load_seed() -> KbSeed {
    serde_json::from_slice(KB_BYTES).expect("内置知识库解析失败")
}

// ---------------- 常量 ----------------
pub const DEFAULT_TOKEN: &str = "sanguai-demo";
/// 后台默认端口（**唯一默认值来源**）。
/// 运行时用 `SANGUAI_PORT` 覆盖；监听地址由
/// `http_server::resolve_addr()` 统一算出，界面 / 文档不得再各自写死。
pub const SERVER_PORT: u16 = 8642;
/// 默认监听地址（仅做「默认值」用途，实际监听请用 `http_server::resolve_addr()`）。
pub const SERVER_ADDR: &str = "0.0.0.0:8642";

/// 客户端连接配置（值对象）：后台地址 + 应用 token。
/// 地址可填 Tailscale 100.x / MagicDNS 名 / 局域网 IP / 127.0.0.1。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ConnConfig {
    pub base_url: String,
    pub token: String,
}

impl Default for ConnConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8642".to_string(),
            token: DEFAULT_TOKEN.to_string(),
        }
    }
}

// ---------------- 路径与本地存储 ----------------
/// 数据目录：可执行文件同目录下的子文件夹（每端独立，互不干扰）
pub fn db_path(dir_name: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join(dir_name);
        }
    }
    PathBuf::from(dir_name)
}

/// 用户级可写目录（**客户端**本地库的兜底落点）。
///
/// 游客端/商家端/客服端默认把 sled 库放在 `<exe 目录>/<名字>`，系统包安装后
/// 那是 `/usr/lib/sanguai/*`（root 只读），普通用户一启动就 panic
/// 「本地数据库打开失败」（run 47612098256 的客人/商家/客服三行就是这个）。
/// 这里按平台给一个用户级目录，写不进 exe 目录时才用它。
pub fn user_db_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| Path::new(&h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share")))
    };
    match base {
        Some(b) if !b.as_os_str().is_empty() => b.join("SanXiaoYao"),
        // 环境变量缺失时退回系统临时目录：宁可换位置也不能 panic
        _ => std::env::temp_dir().join("SanXiaoYao"),
    }
}

/// 目录能不能真的写：建目录 + 写一个探针文件（和 applog::writable 同一判定思路）。
fn dir_writable(dir: &std::path::Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-probe");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// 客户端本地库的最终路径：exe 同目录可写就用它（绿色版习惯不变），
/// 不可写（系统包安装到 /usr/lib 下）才回退到 [`user_db_dir`]。
pub fn client_db_path(dir_name: &str) -> PathBuf {
    let beside_exe = db_path(dir_name);
    if dir_writable(beside_exe.parent().unwrap_or_else(|| std::path::Path::new("."))) {
        return beside_exe;
    }
    let fallback = user_db_dir().join(dir_name);
    crate::applog::warn(
        "启动",
        format!(
            "{} 写不进去（多半是系统包安装目录），本地库改放 {}",
            beside_exe.display(),
            fallback.display()
        ),
    );
    let _ = std::fs::create_dir_all(&fallback);
    fallback
}

/// 服务端数据目录的环境变量（绝对路径优先；相对路径按当前工作目录解析）。
pub const DATA_DIR_ENV: &str = "SANXIAOYAO_DATA_DIR";

/// 数据根目录（**服务端**库文件的唯一落点）：
///
/// 1. 设了 [`DATA_DIR_ENV`] → 用它；
/// 2. 否则 `<可执行文件目录>/data/`；
/// 3. 目录不存在就自动创建（失败只记日志，交给 sled 打开时报出真实错误）。
///
/// 路径规则只在**这里**写一份：`server/src/main.rs` 与文档都指向本函数，
/// 不在别处再拼一个 "data/" 字面量。
pub fn data_dir() -> PathBuf {
    let dir = match std::env::var_os(DATA_DIR_ENV) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => db_path("data"),
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        crate::applog::warn("启动", format!("数据目录 {} 创建失败：{e}", dir.display()));
    }
    dir
}

/// 数据目录下的某个库路径（与 [`data_dir`] 同一套规则，带自动建目录）。
pub fn data_path(dir_name: &str) -> PathBuf {
    data_dir().join(dir_name)
}

pub fn db_get_json<T: for<'de> Deserialize<'de>>(db: &sled::Db, key: &str) -> Option<T> {
    db.get(key)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_slice(&v).ok())
}

pub fn db_put_json<T: Serialize>(db: &sled::Db, key: &str, val: &T) {
    if let Ok(bytes) = serde_json::to_vec(val) {
        let _ = db.insert(key, bytes);
    }
}

/// 客户端本地存储（连接配置、绑定店铺、聊天记录），基于 sled。
pub struct LocalStore {
    db: sled::Db,
}

impl LocalStore {
    pub fn open(dir_name: &str) -> Self {
        Self {
            db: sled::open(client_db_path(dir_name)).expect("本地数据库打开失败"),
        }
    }

    pub fn get<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Option<T> {
        db_get_json(&self.db, key)
    }

    pub fn put<T: Serialize>(&self, key: &str, val: &T) {
        db_put_json(&self.db, key, val);
    }
}
