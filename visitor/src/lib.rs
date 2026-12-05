//! 游客端里**不依赖界面**的纯逻辑。
//!
//! 两件事：
//! * [`idle`]：「一句回答结束后多久没有新问题，就把当前这页上下文归档」；
//! * [`kiosk`]：景区公用机的退出密码门（5 次错→冷却 30 秒）与虚拟键盘按键规则；
//! * [`ime_guard`]：系统输入法组字中不许把半截拼音当问题发出去（纯状态机）；
//! * [`exit_guard`]：免密退出只认真实物理 Esc，自绘键盘没有任何 Esc 通道；
//! * [`rime`]：真输入法引擎（librime）的加载、部署与组字会话；找不到就回落 [`cn_input`]。
//!   只在 `embedded-ime` 特性（默认开，A 版）下编译；B 版 `--no-default-features`
//!   时整个模块不存在，界面也只走系统输入法。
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
// 两版都有这个模块：A 版里是真引擎，B 版里是编译期空实现（见 `rime/mod.rs`）。
pub mod rime;
