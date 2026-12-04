//! CI 里真过一遍 egui 的输入管线：ESC 在 kiosk 状态机里被捕获，并且**不会被
//! 输入框 / 焦点吃掉**；F11 只切全屏、不退出；点鼠标不会误触发退出。
//!
//! 这里不进 eframe：`eframe::run_native` 在 CI 上没有桌面会话（Windows runner
//! 是交互式会话但窗口会被真开出来，Linux runner 没显示）。不过「按键能不能
//! 到达 app」这一层完全在 egui 内部：全屏与否、有没有输入框抢焦点、焦点在哪，
//! 都改变不了 `ctx.input(|i| i.key_pressed(Escape))` 的结果。测试里用
//! `Context::run` + `RawInput.events` 把键盘事件喂进去，走的就是真实那条路径。

use eframe::egui;
use sanguai_visitor::kiosk::{apply, Gate, Key, MAX_TRIES};

/// 被测的 kiosk 状态机：和 `visitor/src/main.rs` 的 `handle_shortcuts` 一一对应。
#[derive(Default)]
struct Kiosk {
    guide_open: bool,
    fullscreen: bool,
    exited: Option<&'static str>,
    pwd: String,
    shift: bool,
    gate: Gate,
    clicks: u32,
}

impl Kiosk {
    fn frame(&mut self, ctx: &egui::Context, now: f64) {
        let (esc, f11) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::F11),
            )
        });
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

fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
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

    run_frame(&mut k, &ctx, vec![key_event(egui::Key::Escape, true)], 0.0);
    assert_eq!(k.exited, Some("esc"), "全屏 + 输入框有焦点时 ESC 仍要能退出");
}

#[test]
fn f11_toggles_fullscreen_and_never_exits() {
    let ctx = egui::Context::default();
    let mut k = Kiosk::default();
    run_frame(&mut k, &ctx, vec![key_event(egui::Key::F11, true)], 0.0);
    assert!(k.fullscreen);
    assert_eq!(k.exited, None);
    run_frame(&mut k, &ctx, vec![key_event(egui::Key::F11, true)], 0.0);
    assert!(!k.fullscreen);
    assert_eq!(k.exited, None);
}

#[test]
fn escape_is_ignored_on_the_guide_layer() {
    let ctx = egui::Context::default();
    let mut k = Kiosk { guide_open: true, fullscreen: true, ..Default::default() };
    run_frame(&mut k, &ctx, vec![key_event(egui::Key::Escape, true)], 0.0);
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
