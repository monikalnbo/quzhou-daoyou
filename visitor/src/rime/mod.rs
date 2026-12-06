//! 屏幕键盘背后的中文输入引擎（第三档降级路径）。
//!
//! **两个交付版本共用同一份界面代码，靠编译特性区分：**
//!
//! * **A 版（内嵌输入法，默认）** `--features embedded-ime`：
//!   自带 `rime.dll` / `librime.so` + 65,125 条内嵌词库，主机什么都没装也能
//!   拼音打整句。分层：
//!   * [`ffi`] —— `rime_get_api` 表与版本化结构的 `#[repr(C)]` 定义；
//!   * [`dylib`] —— 运行时加载 `rime.dll` / `librime.so`，找不到就返回 `None`；
//!   * [`data`] —— 内嵌在 binary 里的方案/词典，首次启动落到可写目录；
//!   * [`engine`] —— 「喂拼音 → 出候选 → 翻页 → 上屏」的会话封装。
//!
//! * **B 版（不带内嵌）** `--no-default-features`：
//!   上面四个模块根本不编译，只保留本文件末尾那组**空实现**（类型和
//!   [`backend::CnBackend`] 同名同方法）：候选永远为空、`is_composing()` 永远
//!   false。界面因此不会画候选条，中文 100% 交给系统输入法。
//!   **B 版在没有中文输入法的主机上打不出中文** —— 这是它省体积的代价，
//!   README / 发布说明里写明了，不伪装成能用。
//!
//! A 版里 **失败一定能打字**：任何一步失败（库没装、数据写不进、方案没部署上）
//! 都返回 `Err`，界面上回落 [`crate::cn_input`] 自带的景区词库 —— 那条路一直
//! 都在，不需要网络，也不会因为引擎挂了变成不能输入。
//!
//! 为什么选 librime 而不是别的，见仓库里的选型报告：
//! `evidence/ime-selection-2026-12-05.md`。

#[cfg(feature = "embedded-ime")]
mod backend;
#[cfg(feature = "embedded-ime")]
mod data;
#[cfg(feature = "embedded-ime")]
mod dylib;
#[cfg(feature = "embedded-ime")]
mod engine;
#[cfg(feature = "embedded-ime")]
mod ffi;

#[cfg(feature = "embedded-ime")]
pub use backend::{CnBackend, Mode};
#[cfg(feature = "embedded-ime")]
pub use engine::{Candidate, RimeEngine, Snapshot, SCHEMA_ID};

/// 引擎起不来时给人看的一句话（写进日志和「输入状态」提示）。
#[cfg(feature = "embedded-ime")]
pub fn startup_hint(err: &str) -> String {
    format!("中文引擎没起来（{err}），已切到自带词库，仍可打常用词")
}

/// B 版：跟 A 版同样的类型名，但候选永远为空。
#[cfg(not(feature = "embedded-ime"))]
mod none {
    /// 和 A 版 [`super::Candidate`] 同名字段，界面代码不用分叉。
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Candidate {
        pub text: String,
        pub index: usize,
        pub comment: String,
    }

    /// 和 A 版同名字段；候选永远为空、从不 composing。
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Snapshot {
        pub preedit: String,
        pub input: String,
        pub candidates: Vec<Candidate>,
        pub page_no: i32,
        pub has_prev: bool,
        pub has_next: bool,
    }

    /// B 版没有引擎文件可加载，这个类型只为了不引用 `dylib` 模块。
    /// 只有 `rime_probe` 这种 `--no-default-features` 下的二进制会用到它，
    /// 普通 B 版可执行文件不构造，因此精确收口而不是删掉。
    #[allow(dead_code)]
    pub struct RimeEngine;

    /// 与 A 版保持同一常量，避免引用方分叉。
    pub const SCHEMA_ID: &str = "pinyin_simp";

    /// 与 A 版同名；B 版没有引擎，标签如实写「系统输入法」。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Mode {
        Engine,
        Fallback,
    }

    impl Mode {
        pub fn label(self) -> &'static str {
            "系统输入法"
        }
    }

    /// 没有内嵌引擎：候选永远为空。
    pub struct CnBackend {
        /// 恒为 `None`（界面据此不画「重试」）。
        pub failure: Option<String>,
        last_input: String,
    }

    impl CnBackend {
        /// 永远返回空实现：B 版不打开任何引擎。
        pub fn open() -> Self {
            Self { failure: None, last_input: String::new() }
        }

        /// 测试里用；与 `open` 一样是空的。
        pub fn fallback_only(_reason: Option<String>) -> Self {
            Self { failure: None, last_input: String::new() }
        }

        pub fn sync(&mut self, typed: &str) {
            self.last_input = typed.to_string();
        }

        pub fn snapshot(&self) -> Snapshot {
            Snapshot { input: self.last_input.clone(), ..Snapshot::default() }
        }

        pub fn page(&mut self, _delta: i32) {}

        pub fn commit(&mut self, _index: usize) -> Option<String> {
            None
        }

        pub fn commit_raw(&mut self, typed: &str) -> String {
            self.last_input.clear();
            typed.to_string()
        }

        pub fn clear_synced(&mut self) {
            self.last_input.clear();
        }

        pub fn mode(&self) -> Mode {
            Mode::Fallback
        }

        pub fn is_composing(&self) -> bool {
            false
        }

        pub fn reopen(&mut self, _user_dir: Option<&std::path::Path>) -> Result<String, String> {
            Err("本版本不带内嵌输入法（B 版）：中文请用系统输入法".to_string())
        }
    }
}

#[cfg(not(feature = "embedded-ime"))]
pub use none::{Candidate, CnBackend, Mode, Snapshot, SCHEMA_ID};

/// B 版的「引擎没起来」提示：这里根本没有引擎，直接说清楚。
#[cfg(not(feature = "embedded-ime"))]
pub fn startup_hint(_err: &str) -> String {
    "本版本不带内嵌输入法（B 版）：中文请用系统输入法".to_string()
}
