//! 游客端里**不依赖界面**的纯逻辑。
//!
//! 现在只有一件：「一句回答结束后多久没有新问题，就把当前这页上下文归档」。
//! 单独成 lib（而不是写在 `main.rs` 里）是为了让 CI 能直接单测：
//! `sanguai-visitor` 这个 exe 在 Windows 上是 GUI 子系统
//! （`#![cfg_attr(windows, windows_subsystem = "windows")]`），没有控制台时
//! 测试框架的输出并不可靠；而 lib 的测试目标一定是普通控制台程序。
//!
//! 业务规则见 [`idle`]。
pub mod idle;
