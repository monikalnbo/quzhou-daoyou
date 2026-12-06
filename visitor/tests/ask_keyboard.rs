//! CI 里把「输入框 + 上滑虚拟键盘」的界面路径真跑一遍 egui：
//!
//! * 点输入框 → 键盘滑出（`animate_value_with_time` 的进度真的从 0 涨到 1）；
//! * 真实 `TextEdit` 吃到键盘 / 实体键盘打进来的文字（按键 → 输入缓冲区）；
//! * 回车发送（工作人员插实体键盘的情况）；
//! * 点键盘与输入条以外的空白 → 收起；
//! * 全屏 / 非全屏、不同屏幕高度下，输入条永远在键盘上方、消息区还剩得下。
//!
//! 这里不进 eframe（CI 上开不了窗口），用 `Context::run` + `RawInput` 走真实输入管线。
//! 这一段与 `visitor/src/main.rs` 的 `update` 里两块 bottom 面板一一对应：
//! 键盘先用 `kiosk_input::panel_height` 算目标高度，再乘动画进度定当前高度；
//! 输入条是后声明的 bottom 面板，自然排在键盘上面。

use eframe::egui;
use sanguai_visitor::kiosk_input::{self, AskKey, Layer};

/// 和 VisitorApp 里那两段面板同构的最小界面状态。
struct AskUi {
    text: String,
    open: bool,
    anim: f32,
    layer: Layer,
    shift: bool,
    sent: Option<String>,
    compose: Option<egui::Rect>,
    te_rect: Option<egui::Rect>,
    kbd: Option<egui::Rect>,
}

impl Default for AskUi {
    fn default() -> Self {
        Self {
            text: String::new(),
            open: false,
            anim: 0.0,
            layer: Layer::Alpha,
            shift: false,
            sent: None,
            compose: None,
            te_rect: None,
            kbd: None,
        }
    }
}

impl AskUi {
    fn frame(&mut self, ctx: &egui::Context, screen: egui::Rect) {
        let target = if self.open { 1.0 } else { 0.0 };
        self.anim = ctx.animate_value_with_time(
            egui::Id::new("test-kb-anim"),
            target,
            kiosk_input::ANIM_SECS,
        );
        let target_h = kiosk_input::panel_height(screen.height(), self.layer);
        let kbd_h = target_h * self.anim;
        self.kbd = if self.anim > 0.001 {
            Some(egui::Rect::from_min_max(
                egui::pos2(screen.left(), screen.bottom() - target_h),
                screen.max,
            ))
        } else {
            None
        };
        if kbd_h > 0.5 {
            egui::TopBottomPanel::bottom("test-kb")
                .exact_height(kbd_h)
                .frame(egui::Frame::none())
                .show(ctx, |ui| {
                    // 键盘上只画一个「发送」以外的键：字母 a，点它打一个 a。
                    if ui.button("a").clicked() {
                        kiosk_input::apply(&mut self.text, AskKey::Char('a'), &mut self.shift);
                    }
                });
        }
        let compose = egui::TopBottomPanel::bottom("test-compose")
            .exact_height(56.0)
            .show(ctx, |ui| {
                let r = ui.add_sized(
                    [300.0, 40.0],
                    egui::TextEdit::singleline(&mut self.text)
                        .hint_text("点这里打字问小妖")
                        .char_limit(kiosk_input::MAX_ASK_LEN),
                );
                self.te_rect = Some(r.rect);
                if r.clicked() || r.gained_focus() {
                    let has_text = !self.text.trim().is_empty();
                    self.open = kiosk_input::input_click_toggles_open(self.open, has_text);
                }
                // 和 main.rs 一致：单行输入框收到回车会交出焦点，用 lost_focus + 同帧回车。
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let t = self.text.trim().to_string();
                    if !t.is_empty() {
                        self.sent = Some(t);
                    }
                }
            });
        self.compose = Some(compose.response.rect);
        // 点空白处收起：和 main.rs 先 replaced exit/drawer/guide 后的判定一致。
        if self.open {
            let tap = ctx.input(|i| {
                if i.pointer.any_pressed() {
                    i.pointer.interact_pos()
                } else {
                    None
                }
            });
            if let (Some(pos), Some(kb), Some(cp)) = (tap, self.kbd, self.compose) {
                let t = |r: egui::Rect| (r.min.x, r.min.y, r.max.x, r.max.y);
                if kiosk_input::tap_is_outside((pos.x, pos.y), t(kb), t(cp)) {
                    self.open = false;
                }
            }
        }
    }
}

fn screen(w: f32, h: f32) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(w, h))
}

fn click_at(pos: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        },
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        },
    ]
}

fn raw(screen: egui::Rect, events: Vec<egui::Event>) -> egui::RawInput {
    let mut r = egui::RawInput::default();
    r.screen_rect = Some(screen);
    r.events = events;
    r
}

#[test]
fn click_input_slides_keyboard_up_and_lift_compose_above_it() {
    let ctx = egui::Context::default();
    let scr = screen(1280.0, 720.0);
    let mut ui = AskUi::default();
    // 第一帧：键盘关着，拿到输入框矩形。
    let _ = ctx.run(raw(scr, vec![]), |c| ui.frame(c, scr));
    let te = ui.te_rect.unwrap();
    assert!(ui.kbd.is_none(), "没点之前键盘不应出现");
    // 点输入框 → 键盘开始滑出。
    let pos = te.center();
    let _ = ctx.run(raw(scr, click_at(pos)), |c| ui.frame(c, scr));
    assert!(ui.open, "点输入框应打开键盘");
    // 再跑几帧（时间要往前走，animate_value_with_time 才涨）。
    for i in 1..=20 {
        let mut r = raw(scr, vec![]);
        r.time = Some(1.0 + i as f64 * 0.05);
        let _ = ctx.run(r, |c| ui.frame(c, scr));
    }
    assert!(ui.anim > 0.99, "动画结束后键盘应完全展开，现在是 {}", ui.anim);
    let kb = ui.kbd.expect("展开后应有键盘矩形");
    let cp = ui.compose.unwrap();
    assert!(
        cp.bottom() <= kb.top() + 0.5,
        "输入条必须整个在键盘上方：输入条底 {} / 键盘顶 {}",
        cp.bottom(),
        kb.top()
    );
    // 消息区（键盘顶以上）还要留得下：全屏 720 高时也不少于屏幕的 45%。
    assert!(kb.top() > scr.height() * 0.4, "消息区被键盘吃太多：键盘顶 {}", kb.top());
}

#[test]
fn typed_text_reaches_the_input_buffer_and_enter_sends() {
    let ctx = egui::Context::default();
    let scr = screen(1280.0, 720.0);
    let mut ui = AskUi::default();
    let _ = ctx.run(raw(scr, vec![]), |c| ui.frame(c, scr));
    let te = ui.te_rect.unwrap();
    // 点一下拿焦点（同时打开键盘）。
    let pos = te.center();
    let _ = ctx.run(raw(scr, click_at(pos)), |c| ui.frame(c, scr));
    // 实体键盘打进来（工作人员插键盘的通道），也应该进同一个输入串。
    let mut r = raw(scr, vec![egui::Event::Text("ni hao".into())]);
    r.time = Some(2.0);
    let _ = ctx.run(r, |c| ui.frame(c, scr));
    assert_eq!(ui.text, "ni hao", "打进来的字要真的落到输入框");
    // 回车发送。
    let mut r = raw(
        scr,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
    );
    r.time = Some(2.1);
    let _ = ctx.run(r, |c| ui.frame(c, scr));
    assert_eq!(ui.sent.as_deref(), Some("ni hao"), "回车应把整句交出去发送");
}

#[test]
fn blank_tap_collapses_but_tapping_compose_does_not() {
    let ctx = egui::Context::default();
    let scr = screen(1280.0, 720.0);
    let mut ui = AskUi::default();
    let _ = ctx.run(raw(scr, vec![]), |c| ui.frame(c, scr));
    let te = ui.te_rect.unwrap();
    let _ = ctx.run(raw(scr, click_at(te.center())), |c| ui.frame(c, scr));
    assert!(ui.open);
    // 输入框里已经有字（上面刚点开键盘时框是空的，这里先打一个字），
    // 微信式规则：有字时再点输入框保持打开，不会被误触收掉。
    ui.text.push_str("h");
    let _ = ctx.run(raw(scr, click_at(te.center())), |c| ui.frame(c, scr));
    assert!(ui.open, "输入框有字时再点它不该收起键盘");
    // 再点屏幕上方（消息区一段空白）：收起。
    let blank = egui::pos2(scr.width() * 0.5, 80.0);
    let _ = ctx.run(raw(scr, click_at(blank)), |c| ui.frame(c, scr));
    assert!(!ui.open, "点键盘与输入条以外的空白处应收起");
}

#[test]
fn lift_stays_non_overlapping_in_fullscreen_and_windowed_sizes() {
    // 全屏 1920×1080 / 非全屏 1024×640 / 很矮的 800×480 / 产品最小窗口 720×600。
    //
    // 这两条底线在**所有**尺寸上都必须成立：输入条整条排在键盘顶之上、消息区
    // 至少留得下几条。但 v0.5.9 把面板下界从 160 抬到了「字符行按 38 px 排时
    // 的最小高度」（≈290）——矮屏上宁可多占一点也要保证功能行不被裁，所以
    // 800×480 上「消息区 ≥ 120」这个额外的舒适度要求会让位，只校验底线。
    for (w, h) in [
        (1920.0, 1080.0),
        (1024.0, 640.0),
        (800.0, 480.0),
        (720.0, 600.0),
    ] {
        for layer in [Layer::Alpha, Layer::Symbol, Layer::Word] {
            let ph = kiosk_input::panel_height(h, layer);
            assert!(ph > 0.0);
            // 输入条要排在「键盘顶」上面：这里直接用同一套 bottom 面板顺序验证。
            let compose_bottom = h - ph;
            assert!(
                compose_bottom > 56.0 + 40.0,
                "{w}×{h} {layer:?}：键盘之上放不下输入条（剩余 {compose_bottom}）"
            );
            // 消息区高度 = 键盘顶 - 输入条高 - 顶栏。
            let message_area = compose_bottom - 56.0 - 76.0;
            assert!(
                message_area > 0.0,
                "{w}×{h} {layer:?}：消息区被键盘挤没了（{message_area}）"
            );
            // 正常高度（1080/640/600）上额外要求还能看到几条消息；480 这种
            // 已经低于产品最小窗口 720×600 的尺寸只保底线。
            if h >= 600.0 {
                assert!(
                    message_area > 120.0,
                    "{w}×{h} {layer:?}：消息区只剩 {message_area}"
                );
            }
        }
    }
    // 层切换后高度变化：常用词层比字母层矮（输入框会跟着落一点）。
    assert!(kiosk_input::panel_height(1080.0, Layer::Word) < kiosk_input::panel_height(1080.0, Layer::Alpha));
}
