//! 游客端里**不依赖界面**的纯逻辑。
//!
//! 两件事：
//! * [`idle`]：「一句回答结束后多久没有新问题，就把当前这页上下文归档」；
//! * [`kiosk`]：景区公用机的退出密码门（5 次错→冷却 30 秒）与虚拟键盘按键规则；
//! * [`ime_guard`]：系统输入法组字中不许把半截拼音当问题发出去（纯状态机）；
//! * [`exit_guard`]：免密退出只认真实物理 Esc，自绘键盘没有任何 Esc 通道。
//!
//! 单独成 lib（而不是写在 `main.rs` 里）是为了让 CI 能直接单测：
//! `sanguai-visitor` 这个 exe 在 Windows 上是 GUI 子系统
//! （`#![cfg_attr(windows, windows_subsystem = "windows")]`），没有控制台时
//! 测试框架的输出并不可靠；而 lib 的测试目标一定是普通控制台程序。
pub mod cn_input;
pub mod exit_guard;
pub mod idle;
pub mod ime_guard;
pub mod kiosk;
pub mod kiosk_input;
