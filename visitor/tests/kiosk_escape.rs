//! CI 里真过一遍 egui 的输入管线，验证「免密退出只认**物理** Esc」这条纪律：
//!
//! * 真实物理键盘的 Esc（`physical_key == Some(Escape)`）—— 全屏、焦点在输入框里
//!   也照样能退出；
//! * 软键盘 / 输入法 / 脚本塞进来的逻辑 Esc（`physical_key == None`）—— **不得**退出；
//! * 自绘键盘（密码键盘、提问键盘）只有 `kiosk::Key` / `AskKey` 通道，枚举里没有
//!   Esc，按出来的任何键都改不出退出；
//! * F11 只切全屏；鼠标点击在冷却期无效；引导层不响应 Esc。
//!
//! 对照组（证明旧逻辑确实是个后门）：同一个 `Kiosk` 里额外保留一个「旧判定」，
//! 即 `i.key_pressed(Escape)` —— 喂同一个 `physical_key: None` 的软 Esc 时它为真，
//! 说明修复前的代码会把软键盘 Esc 当成免密退出放行。新判定同时为假。
//!
//! 这里不进 eframe：按键能不能到达 app 完全在 egui 内部（焦点、全屏都改变不了
//! `ctx.input` 的结果）；测试用 `Context::run` + `RawInput.events` 喂进真实事件。

use eframe::egui;
use sanguai_visitor::exit_guard;
use sanguai_visitor::kiosk::{apply, Gate, Key, MAX_TRIES};

/// 被测的 kiosk 状态机：和 `visitor/src/main.rs` 的 `handle_shortcuts` 一一对应。
#[derive(Default)]
struct Kiosk {
    guide_open: bool,
    fullscreen: bool,
    exited: Option<&'static str>,
    /// 旧判定（修复前）的结果，只为对照组保留，不参与退出分支。
    old_logic_saw_esc: bool,
    pwd: String,
    shift: bool,
    gate: Gate,
    clicks: u32,
}

impl Kiosk {
    fn frame(&mut self, ctx: &egui::Context, now: f64) {
        let (esc, old_esc, f11) = ctx.input(|i| {
            // 新判定：只认真实物理 Esc（和 main.rs 里逐字一致）。
            let esc = i.events.iter().any(|e| match e {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } => exit_guard::exit_from_physical_esc(*key, *physical_key, *modifiers),
                _ => false,
            });
            // 旧判定：修复前用的 `i.key_pressed(Escape)`。保留作对照组。
            let old_esc = i.key_pressed(egui::Key::Escape);
            (esc, old_esc, i.key_pressed(egui::Key::F11))
        });
        self.old_logic_saw_esc = old_esc;
        if esc && !self.guide_open {
            self.exited = Some("esc");
            return;
        }
        if f11 {
            self.fullscreen = !self.fullscreen;
        }
        let _ = egui::CentralPanel::default().show(ctx, |ui| {
            ui.label("kiosk");
            if ui
                .add(egui::Button::new("虚拟键"))
                .clicked()
                && !self.gate.is_locked(now)
            {
                self.clicks += 1;
            }
            // 故意放一个有焦点的输入框：Esc 必须照样能到 app。
            let te = ui.add(egui::TextEdit::singleline(&mut self.pwd));
            te.request_focus();
        });
    }
}

/// 一个**没有物理键位**的按键事件：等同软键盘 / IME / 脚本注入。
fn soft_key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    }
}

/// 一个**真实物理键盘**的按键事件：`physical_key` 与逻辑键同一个码。
fn physical_key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    }
}

fn run_frame(k: &mut Kiosk, ctx: &egui::Context, events: Vec<egui::Event>, now: f64) {
    let raw = egui::RawInput {
        events,
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| k.frame(ctx, now));
}

#[test]
fn escape_is_captured_by_kiosk_even_when_a_text_field_has_focus() {
    let ctx = egui::Context::default();
    let mut k = Kiosk { fullscreen: true, ..Default::default() };
    // 先空跑两帧，让输入框真的拿到焦点（egui 的焦点在下一帧生效）。
    run_frame(&mut k, &ctx, vec![], 0.0);
    run_frame(&mut k, &ctx, vec![], 0.0);
    assert!(ctx.memory(|m| m.focused().is_some()), "输入框应已拿到焦点");

    run_frame(&mut k, &ctx, vec![physical_key_event(egui::Key::Escape, true)], 0.0);
    assert_eq!(k.exited, Some("esc"), "全屏 + 输入框有焦点时物理 ESC 仍要能退出");
}

#[test]
fn soft_keyboard_escape_cannot_exit_and_the_old_logic_would_have() {
    let ctx = egui::Context::default();
    let mut k = Kiosk { fullscreen: true, ..Default::default() };
    run_frame(&mut k, &ctx, vec![], 0.0);
    run_frame(&mut k, &ctx, vec![], 0.0);
    assert!(ctx.memory(|m| m.focused().is_some()));

    // 对照组：同一个软 Esc 事件，旧判定 `key_pressed(Escape)` 会为真 ——
    // 修复前这里就会 `exited = Some("esc")`，游客用软键盘一下绕过密码门。
    run_frame(&mut k, &ctx, vec![soft_key_event(egui::Key::Escape, true)], 0.0);
    assert!(k.old_logic_saw_esc, "对照组：旧判定能在软 Esc 上触发（这正是被修掉的后门）");
    assert_eq!(k.exited, None, "软键盘 Esc（physical_key=None）不得触发免密退出");
}

#[test]
fn esc_with_modifiers_is_not_a_bare_physical_exit() {
    let mods = egui::Modifiers {
        ctrl: true,
        ..Default::default()
    };
    // Ctrl+Esc 是操作系统级组合，不能当成工作人员「裸按一下」的免密退出。
    assert!(!exit_guard::exit_from_physical_esc(
        egui::Key::Escape,
        Some(egui::Key::Escape),
        mods
    ));
    // 裸按物理 Esc 才放行。
    assert!(exit_guard::exit_from_physical_esc(
        egui::Key::Escape,
        Some(egui::Key::Escape),
        egui::Modifiers::default()
    ));
}

#[test]
fn f11_toggles_fullscreen_and_never_exits() {
    let ctx = egui::Context::default();
    let mut k = Kiosk::default();
    run_frame(&mut k, &ctx, vec![physical_key_event(egui::Key::F11, true)], 0.0);
    assert!(k.fullscreen);
    assert_eq!(k.exited, None);
    run_frame(&mut k, &ctx, vec![physical_key_event(egui::Key::F11, true)], 0.0);
    assert!(!k.fullscreen);
    assert_eq!(k.exited, None);
}

#[test]
fn escape_is_ignored_on_the_guide_layer() {
    let ctx = egui::Context::default();
    let mut k = Kiosk { guide_open: true, fullscreen: true, ..Default::default() };
    run_frame(&mut k, &ctx, vec![physical_key_event(egui::Key::Escape, true)], 0.0);
    assert_eq!(k.exited, None, "引导层（游客还在选小妖）不响应 ESC 退出");
}

#[test]
fn mouse_clicks_cannot_exit_during_password_cooldown() {
    let ctx = egui::Context::default();
    let mut k = Kiosk::default();
    let now = 100.0;
    // 先错满 5 次进入冷却
    for _ in 0..MAX_TRIES {
        k.gate.fail(now);
    }
    assert!(k.gate.is_locked(now));
    // 冷却期点虚拟键：一次也不该记进去（界面出口按钮同理是灰的）
    let click = egui::Event::PointerButton {
        pos: egui::pos2(10.0, 10.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    };
    run_frame(&mut k, &ctx, vec![click], now);
    assert_eq!(k.clicks, 0, "冷却期间点击无效");
    assert_eq!(k.exited, None);
}

#[test]
fn wrong_password_sequence_locks_the_mouse_exit_gate() {
    let mut g = Gate::new();
    let now = 0.0;
    let mut pwd = String::new();
    let mut shift = false;
    for c in "wrong".chars() {
        apply(&mut pwd, Key::Char(c), &mut shift);
    }
    assert_eq!(pwd, "wrong");
    for i in 0..MAX_TRIES {
        assert!(!g.is_locked(now), "第 {} 次之前不该锁", i + 1);
        g.fail(now);
    }
    assert!(g.is_locked(now));
    assert!(g.locked_left(now) > 29.0);
}

/// 自绘键盘（两种）没有任何一个键能当 Esc 用 —— 枚举里也没有 Esc 变体。
#[test]
fn no_on_screen_key_can_act_as_escape() {
    let keys = exit_guard::all_draw_keys();
    assert!(keys.len() > 60, "两套自绘键盘的键应都枚举到，实际 {}", keys.len());
    for k in keys {
        assert!(!k.is_exit_capable(), "自绘键盘的键 {:?} 不该能触发退出", k);
        let label = k.label();
        assert!(
            !label.eq_ignore_ascii_case("esc") && !label.eq_ignore_ascii_case("escape"),
            "自绘键盘上不该出现 ESC 键，发现了标签 {:?}",
            label
        );
    }
}

/// 自绘密码键盘敲出来的「esc」只是普通字符，不产生任何物理键事件。
#[test]
fn typing_esc_on_the_virtual_password_keyboard_is_just_text() {
    let mut pwd = String::new();
    let mut shift = false;
    for c in "esc".chars() {
        apply(&mut pwd, Key::Char(c), &mut shift);
    }
    assert_eq!(pwd, "esc", "自绘键盘只往密码串里写字符");
    // 软键 → 没有物理键位 → 退出判定的两个条件都不成立。
    assert!(!exit_guard::exit_from_physical_esc(
        egui::Key::Escape,
        None,
        egui::Modifiers::default()
    ));
}
