//! 「有系统输入法用系统，没有才用内置键盘」两路的界面行为，在 CI 里真跑 egui。
//!
//! 两件事分开验证：
//!
//! 1. **策略判定**（`sanguai_ui::input_mode::decide`）—— 纯逻辑，见该模块单测；
//! 2. **界面让位方式**（这里）—— 系统路径只让出固定抬升区、绝不画自绘键盘；
//!    内置路径才是上滑键盘；拉起系统软键盘失败时当场切回内置键盘，
//!    同一帧里两路不能同时出现。
//!
//! 这里不进 eframe（CI 开不了窗口），用 `Context::run` + `RawInput` 走真实布局；
//! 面板顺序与 `visitor/src/main.rs` 的 `update` 一致：键盘 bottom 先声明、
//! 输入条 bottom 后声明，消息区（CentralPanel）自然只剩中间。

use eframe::egui;
use sanguai_ui::input_mode::{builtin_keyboard_visible, system_lift_h, InputPath};

/// 和 VisitorApp 里最小同构的两路状态机。
///
/// `decision` 就是启动时 `decide()` 的结论；`launch_fails` 模拟「点输入框后
/// `osk.exe` 没拉起来」，用来验证兜底：失败 → 当帧改成内置键盘。
struct TwoPathUi {
    path: InputPath,
    launch_fails: bool,
    text: String,
    kbd_open: bool,
    kbd_anim: f32,
    focused: bool,
    /// 这一帧自绘键盘占的高度（0 = 没画）。
    kbd_h: f32,
    /// 这一帧输入条上方让出的高度（系统路径的抬升区）。
    lift_h: f32,
    msg_rect: Option<egui::Rect>,
    compose_rect: Option<egui::Rect>,
}

impl TwoPathUi {
    fn new(path: InputPath) -> Self {
        Self {
            path,
            launch_fails: false,
            text: String::new(),
            kbd_open: false,
            kbd_anim: 0.0,
            focused: false,
            kbd_h: 0.0,
            lift_h: 0.0,
            msg_rect: None,
            compose_rect: None,
        }
    }

    /// 点一下输入框（两条路共同的入口）。
    fn click_input(&mut self) {
        match self.path {
            InputPath::System => {
                // 真实代码路径：`ensure_system_keyboard` 拉起 osk.exe；拉不起来就兜底。
                if self.launch_fails {
                    self.path = InputPath::Builtin;
                    self.kbd_open = true;
                } else {
                    self.focused = true;
                }
            }
            InputPath::Builtin => {
                self.kbd_open = !self.kbd_open;
            }
        }
    }

    fn frame(&mut self, ctx: &egui::Context, screen: egui::Rect) {
        self.kbd_h = 0.0;
        self.lift_h = 0.0;
        // 系统路径：只留固定抬升区（输入框有焦点时）；内置路径不留（与 main.rs 一致）。
        if self.path == InputPath::System {
            self.lift_h = system_lift_h(screen.height(), self.focused);
        }
        // 内置路径：上滑键盘（动画中高度 × 进度）。
        let target = if builtin_keyboard_visible(self.path, self.kbd_open) {
            1.0
        } else {
            0.0
        };
        self.kbd_anim = ctx.animate_value_with_time(
            egui::Id::new("two-path-kb-anim"),
            target,
            sanguai_visitor::kiosk_input::ANIM_SECS,
        );
        let panel_h = 220.0;
        if self.kbd_anim > 0.001 {
            let h = panel_h * self.kbd_anim;
            self.kbd_h = h;
            egui::TopBottomPanel::bottom("two-path-kb")
                .exact_height(h)
                .frame(egui::Frame::none())
                .show(ctx, |ui| {
                    let (r, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                    self.kbd_h = r.height();
                });
        }
        if self.lift_h > 0.5 {
            egui::TopBottomPanel::bottom("two-path-lift")
                .exact_height(self.lift_h)
                .frame(egui::Frame::none())
                .show(ctx, |_ui| {});
        }
        egui::TopBottomPanel::bottom("two-path-compose")
            .exact_height(56.0)
            .show(ctx, |ui| {
                let r = ui.add_sized(
                    [320.0, 40.0],
                    egui::TextEdit::singleline(&mut self.text),
                );
                self.compose_rect = Some(r.rect);
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
            self.msg_rect = Some(r);
        });
    }
}

fn run_frames(ctx: &egui::Context, ui: &mut TwoPathUi, n: usize) {
    let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1180.0, 800.0));
    for _ in 0..n {
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(screen);
        raw.time = Some(ctx.input(|i| i.time) + 0.1);
        // egui 0.29 的 run 返回需要处理的结果，测试里只驱动帧、不看返回值。
        let _ = ctx.run(raw, |ctx| ui.frame(ctx, screen));
    }
}

#[test]
fn system_path_reserves_lift_space_and_draws_no_keyboard() {
    let ctx = egui::Context::default();
    let mut ui = TwoPathUi::new(InputPath::System);
    ui.click_input();
    assert!(ui.focused);
    run_frames(&ctx, &mut ui, 6);
    assert_eq!(ui.kbd_h, 0.0, "系统路径绝不能画自绘键盘");
    assert!(ui.lift_h > 100.0, "点开输入框后要给系统软键盘让位：{}", ui.lift_h);
    let msg = ui.msg_rect.unwrap();
    let compose = ui.compose_rect.unwrap();
    assert!(
        msg.bottom() <= compose.top() + 0.5,
        "消息区在输入条上方：msg.bottom={} compose.top={}",
        msg.bottom(),
        compose.top()
    );
    assert!(msg.height() > 300.0, "让位后消息区还留得下：{}", msg.height());
}

#[test]
fn builtin_path_slides_keyboard_up_and_lifts_compose() {
    let ctx = egui::Context::default();
    let mut ui = TwoPathUi::new(InputPath::Builtin);
    ui.click_input();
    assert!(ui.kbd_open);
    run_frames(&ctx, &mut ui, 6);
    assert!(ui.kbd_h > 150.0, "内置键盘滑出来并占到高度：{}", ui.kbd_h);
    assert_eq!(ui.lift_h, 0.0, "内置路径不额外留抬升区（键盘本身就把输入条顶上去了）");
    let msg = ui.msg_rect.unwrap();
    let compose = ui.compose_rect.unwrap();
    assert!(msg.bottom() <= compose.top() + 0.5);
}

#[test]
fn failed_system_keyboard_launch_falls_back_to_builtin_keyboard() {
    let ctx = egui::Context::default();
    let mut ui = TwoPathUi::new(InputPath::System);
    ui.launch_fails = true;
    ui.click_input();
    assert_eq!(ui.path, InputPath::Builtin, "拉起失败必须当场回落内置键盘");
    assert!(ui.kbd_open);
    run_frames(&ctx, &mut ui, 6);
    assert!(ui.kbd_h > 150.0, "兜底后键盘真的能打：{}", ui.kbd_h);
    assert_eq!(ui.lift_h, 0.0, "切回内置后不再保留系统抬升区");
}

#[test]
fn two_paths_are_never_visible_at_the_same_time() {
    let ctx = egui::Context::default();
    // 系统路径：哪怕状态里 kbd_open 还是真，也不能画。
    let mut sys = TwoPathUi::new(InputPath::System);
    sys.kbd_open = true;
    sys.focused = true;
    run_frames(&ctx, &mut sys, 6);
    assert_eq!(sys.kbd_h, 0.0);
    assert!(sys.lift_h > 0.0);
    // 内置路径：只画键盘，不画抬升区。
    let mut bi = TwoPathUi::new(InputPath::Builtin);
    bi.focused = true;
    bi.kbd_open = true;
    run_frames(&ctx, &mut bi, 6);
    assert_eq!(bi.lift_h, 0.0);
    assert!(bi.kbd_h > 0.0);
}

#[test]
fn system_lift_is_proportional_and_capped_on_short_screens() {
    assert!((system_lift_h(800.0, true) - 240.0).abs() < 0.01);
    assert!((system_lift_h(800.0, false)).abs() < f32::EPSILON);
    // 极矮屏仍是 30%（60），并在 45% 上限（90）以内，别把消息区吃光。
    assert!((system_lift_h(200.0, true) - 60.0).abs() < 0.01);
}
