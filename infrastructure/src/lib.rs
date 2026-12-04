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
            db: sled::open(db_path(dir_name)).expect("本地数据库打开失败"),
        }
    }

    pub fn get<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Option<T> {
        db_get_json(&self.db, key)
    }

    pub fn put<T: Serialize>(&self, key: &str, val: &T) {
        db_put_json(&self.db, key, val);
    }
}
