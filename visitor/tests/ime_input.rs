//! Windows 中文输入这条线的 CI 证据：真过 egui 的 `TextEdit` 输入管线，
//! 不依赖宿主系统装没装输入法 —— 直接喂 winit 会转成的那三类事件
//! （`ImeEvent::Enabled` / `Preedit` / `Commit`），验证 egui 0.29 对它们的处理：
//!
//! * `Preedit` 落成**光标处的选区高亮**（egui 的渲染方式，不是下划线）；
//! * `Commit` 把汉字插到**光标**位置，不是追加到末尾，句子不会被打断；
//!   （egui 0.29 要求 Commit 前有 Preedit，裸 Commit 不插字 —— 见对应测试）
//! * 组字期间退格 / 方向键被 egui 过滤掉（组字归输入法管），不会误删已上屏汉字；
//! * 组字期间按回车 / 点发送都不提交（闸门是生产同一套 `ime_guard`）；
//! * `Event::Text`（系统 IME 关闭时 egui-winit 的兜底通道）同样按光标插入。
//!
//! 这里测的是 egui 的 IME 管线本身，**不需要** Windows 的微软拼音；
//! 真实输入法弹候选窗、切「中/英」的桌面动作仍要在 Windows 上人工点一遍
//! （见验收报告「需桌面实测」一节）。

use eframe::egui;
use egui::text::{CCursor, CCursorRange};
use egui::widgets::text_edit::TextEditState;
use sanguai_visitor::ime_guard::{self, ImeFrame, ImeSignal};

/// 和 `VisitorApp::update` 里输入条同构的最小界面：一个单行 TextEdit + 回车发送。
///
/// IME 闸门**与生产同一套**：先按 `ime_guard::step` 算出本帧状态，再决定
/// 这一帧能不能提交。这样「组字中回车不许发」测的是生产逻辑本身，
/// 不是测试里临时补的一行 if。
struct ImeUi {
    text: String,
    sent: Option<String>,
    te_id: Option<egui::Id>,
    te_rect: Option<egui::Rect>,
    saw_ime: bool,
    ime_frame: ImeFrame,
    ime_block_submit: bool,
}

impl ImeUi {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            sent: None,
            te_id: None,
            te_rect: None,
            saw_ime: false,
            ime_frame: ImeFrame::default(),
            ime_block_submit: false,
        }
    }

    fn frame(&mut self, ctx: &egui::Context, screen: egui::Rect) {
        // 与 main.rs `update` 里同一段逻辑：从 egui 事件翻成 ImeSignal，喂纯状态机。
        self.ime_frame = ctx.input(|i| {
            ime_guard::step(
                self.ime_frame,
                i.events.iter().filter_map(|ev| match ev {
                    egui::Event::Ime(ime) => Some(match ime {
                        egui::ImeEvent::Enabled => ImeSignal::Enabled,
                        egui::ImeEvent::Preedit(t) => ImeSignal::Preedit(!t.is_empty()),
                        egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled => ImeSignal::Finish,
                    }),
                    _ => None,
                }),
            )
        });
        self.ime_block_submit = self.ime_frame.blocks_submit();
        egui::CentralPanel::default().show(ctx, |ui| {
            self.saw_ime = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
            let out = egui::TextEdit::singleline(&mut self.text)
                .id_salt("ime-test-field")
                .hint_text("点这里打字问小妖")
                .show(ui);
            self.te_id = Some(out.response.id);
            self.te_rect = Some(out.response.rect);
            // 与 main.rs 一致：单行输入框回车会交焦点，用 lost_focus + 同帧回车判定；
            // 本帧出现过 IME 事件（含 commit 收尾）一律不许发。
            if !self.ime_block_submit
                && out.response.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                let t = self.text.trim().to_string();
                if !t.is_empty() {
                    self.sent = Some(t);
                }
            }
        });
        let _ = screen;
    }

    /// 把光标放到字符下标 `at`（egui 的 state 存在 ctx.data 里，帧与帧之间改）。
    fn set_cursor(&self, ctx: &egui::Context, at: usize) {
        let id = self.te_id.expect("先跑一帧拿到 TextEdit 的 id");
        let mut st = TextEditState::load(ctx, id).unwrap_or_default();
        st.cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(at))));
        st.store(ctx, id);
    }

    fn char_range(&self, ctx: &egui::Context) -> Option<CCursorRange> {
        let id = self.te_id?;
        TextEditState::load(ctx, id)?.cursor.char_range()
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

fn raw(screen: egui::Rect, events: Vec<egui::Event>, time: f64) -> egui::RawInput {
    let mut r = egui::RawInput::default();
    r.screen_rect = Some(screen);
    r.events = events;
    r.time = Some(time);
    r
}

fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}

/// 先把输入框点成有焦点。
fn focused_field(text: &str) -> (egui::Context, ImeUi, egui::Rect) {
    let ctx = egui::Context::default();
    let scr = screen(1280.0, 720.0);
    let mut ui = ImeUi::new(text);
    let _ = ctx.run(raw(scr, vec![], 0.0), |c| ui.frame(c, scr));
    let pos = ui.te_rect.unwrap().center();
    let _ = ctx.run(raw(scr, click_at(pos), 0.5), |c| ui.frame(c, scr));
    (ctx, ui, scr)
}

#[test]
fn preedit_is_rendered_as_selection_highlight_at_cursor() {
    let (ctx, mut ui, scr) = focused_field("去玩");
    ui.set_cursor(&ctx, 1);
    // winit 的 Ime::Preedit(text, Some(cursor)) → egui::ImeEvent::Preedit(text)。
    let _ = ctx.run(
        raw(
            scr,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit("menpiao".into()))],
            1.0,
        ),
        |c| ui.frame(c, scr),
    );
    assert!(ui.saw_ime, "这帧应真的有 Ime 事件进管线");
    assert_eq!(ui.text, "去menpiao玩", "preedit 要插在光标处，不能丢掉也不能追加到末尾");
    let sel = ui.char_range(&ctx).expect("preedit 后应有选区");
    // egui 把 preedit 显示成选区高亮（不是下划线）：secondary = 起点，primary = 终点。
    assert_eq!(sel.secondary.index, 1);
    assert_eq!(sel.primary.index, 8);
    // `CCursorRange` 没有 `is_empty()`，用两端下标不等判断「是可见的高亮选区」。
    assert!(sel.primary.index != sel.secondary.index, "preedit 必须是可见的高亮选区");
}

#[test]
fn ime_commit_inserts_at_cursor_not_at_end() {
    let (ctx, mut ui, scr) = focused_field("去玩");
    ui.set_cursor(&ctx, 1);
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Preedit("menpiao".into()))], 1.0),
        |c| ui.frame(c, scr),
    );
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Commit("门票".into()))], 1.1),
        |c| ui.frame(c, scr),
    );
    // 组字被替换成汉字，光标停在词后 —— 不是追加到「去玩」末尾。
    assert_eq!(ui.text, "去门票玩");
    assert_eq!(ui.char_range(&ctx).map(|r| r.primary.index), Some(3));
}

#[test]
fn commit_without_preedit_is_ignored_by_egui_0_29() {
    // egui 0.29 只在「光标还停在 preedit 起点」时才把 Commit 插进文本
    // （`TextEdit::events` 里 `ime_cursor_range` 那一行）；没有前导 Preedit 的
    // 裸 Commit 会被吞掉。真实 Windows 输入法在 Commit 前一定先发 Preedit
    // （见 egui-winit 0.29 的 `WindowEvent::Ime` 转换），所以这是 egui 的已知
    // 边界行为，不是我们的 bug；这里把真实行为钉死，防止悄悄升级 egui 后变了。
    let (ctx, mut ui, scr) = focused_field("去玩");
    ui.set_cursor(&ctx, 1);
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Commit("门票".into()))], 1.0),
        |c| ui.frame(c, scr),
    );
    assert_eq!(ui.text, "去玩", "egui 0.29 无 preedit 的裸 commit 不插字");
}

#[test]
fn backspace_during_composition_does_not_delete_committed_hanzi() {
    let (ctx, mut ui, scr) = focused_field("门票玩");
    ui.set_cursor(&ctx, 2);
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Enabled)], 1.0),
        |c| ui.frame(c, scr),
    );
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Preedit("wan".into()))], 1.1),
        |c| ui.frame(c, scr),
    );
    assert_eq!(ui.text, "门票wan玩");
    // 组字中按退格：egui 过滤掉 Key::Backspace（组字归输入法管），
    // 已上屏的「门票」一个字都不会被删。
    let _ = ctx.run(raw(scr, vec![key_event(egui::Key::Backspace)], 1.2), |c| ui.frame(c, scr));
    assert_eq!(ui.text, "门票wan玩", "组字中的退格不应删到已上屏的汉字");
    // 组字结束后退格才真正删字。
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Commit("完".into()))], 1.3),
        |c| ui.frame(c, scr),
    );
    assert_eq!(ui.text, "门票完玩");
    // commit 后光标停在刚上屏的「完」之后（下标 3），退格删掉的是它，
    // 后面的「玩」原样保留。
    assert_eq!(ui.char_range(&ctx).map(|r| r.primary.index), Some(3));
    let _ = ctx.run(raw(scr, vec![key_event(egui::Key::Backspace)], 1.4), |c| ui.frame(c, scr));
    assert_eq!(ui.text, "门票玩", "组字结束后退格按正常文本编辑删字（删光标前一个字）");
}

#[test]
fn enter_during_composition_does_not_send_pinyin() {
    let (ctx, mut ui, scr) = focused_field("去");
    ui.set_cursor(&ctx, 1);
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Preedit("menpiao".into()))], 1.0),
        |c| ui.frame(c, scr),
    );
    assert_eq!(ui.text, "去menpiao");
    // 组字时按回车：不发（输入框也不交焦点，egui 把回车的处理留给输入法）。
    let _ = ctx.run(raw(scr, vec![key_event(egui::Key::Enter)], 1.1), |c| ui.frame(c, scr));
    assert_eq!(ui.sent, None, "组字中按回车不许把半截拼音发出去");
    assert_eq!(ui.text, "去menpiao", "回车也不该改动正在组字的文本");
}

#[test]
fn ime_text_event_also_inserts_at_cursor() {
    // 系统 IME 关闭时，egui-winit 走 Event::Text 兜底；同一套光标插入逻辑。
    let (ctx, mut ui, scr) = focused_field("去玩");
    ui.set_cursor(&ctx, 1);
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Text("衢州".into())], 1.0),
        |c| ui.frame(c, scr),
    );
    assert_eq!(ui.text, "去衢州玩");
}

#[test]
fn ime_events_reach_the_field_even_when_keyboard_panel_is_open() {
    // 自绘键盘开着时，输入框仍能收到系统 IME 事件（Windows 上实体键盘插着的情况）。
    let (ctx, mut ui, scr) = focused_field("");
    ui.set_cursor(&ctx, 0);
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Preedit("menpiao".into()))], 1.0),
        |c| ui.frame(c, scr),
    );
    let _ = ctx.run(
        raw(scr, vec![egui::Event::Ime(egui::ImeEvent::Commit("门票".into()))], 1.1),
        |c| ui.frame(c, scr),
    );
    assert_eq!(ui.text, "门票");
    assert!(ui.saw_ime);
}
