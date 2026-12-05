//! CI 里把「鼠标退出 → 管理员密码框 + 屏幕键盘」这条界面路径真跑一遍 egui：
//!
//! * 密码框是真正的 `TextEdit::password(true)`，屏幕键盘按出来的字直接进它；
//! * 屏幕上显示的是掩码圆点（`•`），**明文不出现在画出来的 galley 里**；
//! * 屏幕键盘（`kiosk::Key` 通道）里没有 Esc，按任何键都不会触发免密退出；
//! * 对照组：同一个框里，软键盘形态的逻辑 Esc（`physical_key=None`）不会退出，
//!   而真实物理 Esc 仍会退出 —— 两条通道分得开，密码框这条路不破坏 ESC 后门。
//!
//! 与 `visitor/src/main.rs` 的 `exit_modal` 同构：先画 `TextEdit`，再画
//! `kiosk::char_rows` / `kiosk::symbol_rows` 的键；按键只改 `exit_pwd`，
//! 掩码由 egui 自己画。不进 eframe，`Context::run` 就是真实输入管线。

use eframe::egui;
use sanguai_visitor::exit_guard;
use sanguai_visitor::kiosk::{self, Key};

/// 和 `VisitorApp::exit_modal` 同构的最小界面：密码框 + 字母/符号/功能键。
struct ExitUi {
    pwd: String,
    cursor: usize,
    shift: bool,
    sym: bool,
    /// 每帧从 `TextEditOutput.galley` 抓到的实际显示文字。
    shown: String,
    te_id: Option<egui::Id>,
    /// 屏幕键盘上按下的键（一帧最多一个，和真实界面一致）。
    pressed: Option<Key>,
}

impl Default for ExitUi {
    fn default() -> Self {
        Self {
            pwd: String::new(),
            cursor: 0,
            shift: false,
            sym: false,
            shown: String::new(),
            te_id: None,
            pressed: None,
        }
    }
}

impl ExitUi {
    fn frame(&mut self, ctx: &egui::Context) {
        // 先把「上一帧按下的键」落到密码串里 —— 和界面里 `press` 的处理同拍。
        if let Some(k) = self.pressed.take() {
            if kiosk::apply(&mut self.pwd, k, &mut self.shift) {
                self.cursor = self.pwd.chars().count();
            }
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            let out = egui::TextEdit::singleline(&mut self.pwd)
                .id_salt("visitor-exit-input")
                .password(true)
                .char_limit(kiosk::MAX_PWD_LEN)
                .desired_width(300.0)
                .show(ui);
            self.te_id = Some(out.response.id);
            if let Some(r) = out.cursor_range {
                self.cursor = r.primary.ccursor.index.min(self.pwd.chars().count());
            }
            // 密码框画出来的真实文字（password 模式下应该是圆点）。
            self.shown = out.galley.text().to_string();

            // 屏幕键盘：字母层 / 符号层（和 exit_modal 同一套布局函数）。
            let rows = if self.sym {
                kiosk::symbol_rows()
            } else {
                kiosk::char_rows()
            };
            for row in rows {
                for k in row {
                    let label = match k {
                        Key::Char(c) if !self.sym && self.shift => c.to_ascii_uppercase(),
                        Key::Char(c) => c,
                        _ => ' ',
                    };
                    let _ = ui.button(label.to_string());
                }
            }
        });
    }
}

fn run_frame(ui_state: &mut ExitUi, ctx: &egui::Context) {
    let raw = egui::RawInput::default();
    let _ = ctx.run(raw, |ctx| ui_state.frame(ctx));
}

#[test]
fn virtual_keyboard_types_into_the_password_box_and_mask_is_shown() {
    let ctx = egui::Context::default();
    let mut ui_state = ExitUi::default();
    run_frame(&mut ui_state, &ctx);

    // 屏幕键盘按 `abc123`：每帧按一个键，和真人点键的节奏一致。
    for c in "abc123".chars() {
        ui_state.pressed = Some(Key::Char(c));
        run_frame(&mut ui_state, &ctx);
    }

    assert_eq!(ui_state.pwd, "abc123", "屏幕键盘的字符应进密码串");
    assert_eq!(ui_state.pwd.chars().count(), 6);
    assert_eq!(ui_state.cursor, 6, "光标应跟到末尾");

    // 画出来的是掩码圆点（和 kiosk::mask 同一个字符），明文一个字都不许出现。
    assert_eq!(ui_state.shown.chars().count(), 6, "掩码位数与密码长度一致");
    assert!(
        ui_state.shown.chars().all(|c| c == '•'),
        "密码框应显示掩码圆点，实际显示 {:?}",
        ui_state.shown
    );
    assert!(!ui_state.shown.contains("abc"), "明文不得回显");
    assert_eq!(ui_state.shown, kiosk::mask("abc123"));
}

#[test]
fn symbol_layer_is_available_for_passwords_with_symbols() {
    let ctx = egui::Context::default();
    let mut ui_state = ExitUi::default();
    ui_state.sym = true;
    let mut n = 0;
    // 符号层里取前 8 个可打印符号按进去（后台密码不限制字符集）。
    for row in kiosk::symbol_rows() {
        for k in row {
            if let Key::Char(c) = k {
                ui_state.pressed = Some(Key::Char(c));
                run_frame(&mut ui_state, &ctx);
                n += 1;
                if n == 8 {
                    break;
                }
            }
        }
        if n == 8 {
            break;
        }
    }
    assert_eq!(ui_state.pwd.chars().count(), 8);
    assert!(ui_state.shown.chars().all(|c| c == '•'));
}

#[test]
fn password_box_never_produces_a_physical_escape() {
    // 对照组：屏幕键盘里根本没有 Esc 键；就算游客在密码串里打出 "esc"，
    // 也只是三个掩码圆点，退出通道（只认物理 Esc）不会被打通。
    let mut pwd = String::new();
    let mut shift = false;
    for c in "esc".chars() {
        kiosk::apply(&mut pwd, Key::Char(c), &mut shift);
    }
    assert_eq!(pwd, "esc");
    assert_eq!(kiosk::mask(&pwd), "•••");
    assert!(
        !exit_guard::exit_from_physical_esc(egui::Key::Escape, None, egui::Modifiers::default()),
        "软键盘形态的逻辑 Esc 不构成退出"
    );
    assert!(
        exit_guard::exit_from_physical_esc(
            egui::Key::Escape,
            Some(egui::Key::Escape),
            egui::Modifiers::default()
        ),
        "同一时刻物理 Esc 仍能免密退出（后门没被密码框破坏）"
    );
}

#[test]
fn exit_keyboard_layout_has_no_escape_key() {
    let mut count = 0;
    for row in kiosk::char_rows().into_iter().chain(kiosk::symbol_rows()) {
        for k in row {
            count += 1;
            match k {
                Key::Char(c) => assert!(
                    c != '\u{1b}',
                    "键盘布局里不该有 ESC 控制字符"
                ),
                // 其余是功能键，没有 Esc 变体（`kiosk::Key` 枚举本身就没有）。
                Key::Shift | Key::Back | Key::Clear | Key::Sym => {}
            }
        }
    }
    assert!(count >= 32, "字母层 + 符号层应覆盖到全部键位，实际 {}", count);
}
