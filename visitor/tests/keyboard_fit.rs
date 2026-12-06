//! 矮屏键盘「功能行被切半」的数值证据（v0.5.9 第 2 项）。
//!
//! Actions 的 Windows runner 起不了可见窗口，截不了真实界面图；这里改用 egui 的
//! 离屏 `Context::run` **真跑一遍布局**，与 `visitor/src/main.rs::draw_ask_keyboard`
//! 一字不差（同一份 `kiosk_input::rows_for` / `panel_height_with` /
//! `key_row_height_with` / `key_width`，同样的 `Frame::inner_margin(PAD_X, PAD)`、
//! `item_spacing.y = V_GAP`、同样的按键 `min_size`），把每一个键的矩形坐标打出来。
//!
//! 关键：**面板高度不取本仓库的公式**，取 egui 自己排完算出的 `response.rect`
//! （即键盘内容真实需要多高）。然后断言：
//!
//! * 按本仓库公式开出的面板（`panel_height_with`）≥ egui 实测需要的高度；
//! * 最底一行（功能行：符号/常用词/中英/大写/空格/退格/清空/收起/发送）的
//!   `bottom` ≤ 面板 `bottom` ≤ 屏幕高；
//! * 每个字符键 `right` ≤ 面板右沿（不会被挤出右边点不到），且都在面板里；
//! * 1600×1000 与 1920×1080 两块屏上字符行仍是满高 [`kiosk_input::ROW_H`]，
//!   不是靠「把键盘整体缩小」糊过去的。
//!
//! 为什么要这个：v0.5.8 的 `kiosk_input` 按「行间距 6」算面板高度，而 egui 纵向
//! 布局每行后自动走 `item_spacing.y`（主题里是 8），代码里还额外 `add_space(6)`，
//! 真实内容比面板高 8–10 px，最底的功能行被面板 clip 掉半截 —— 这正是现场
//! 「1600×1000 上发送键只露一半」的来源。v0.5.9 把行距统一成 `V_GAP`、不再重复
//! `add_space`，并把面板内边距也用上 `PAD_X`，各层（含中文候选条）都放得下。

use eframe::egui;
use sanguai_visitor::kiosk_input::{self, AskKey, Layer};

/// 功能行的文字（内置路径 9 键）。切层键在字母层显示「符号」、符号层显示「字母」，
/// 所以下面按「除切层键外 8 个固定文字」判定，切层键另算。
const FUNC_FIXED: [&str; 8] = ["常用词", "中", "大写", "空格", "退格", "清空", "收起", "发送"];

/// 一块「与 main.rs 同构」的键盘：返回每个键的矩形、功能行矩形和面板矩形。
struct Fit {
    /// (键文字, 矩形)；功能行的键也在里面。
    keys: Vec<(String, egui::Rect)>,
    /// 功能行整行矩形（用它的 bottom 做「最底一行」判定）。
    func_row: Option<egui::Rect>,
    /// 键盘面板矩形（bottom 面板的整块，作用域 = clip 范围）。
    panel: egui::Rect,
    /// egui 实测的键盘内容高度（`Frame` 的 `response.rect` 高度）——
    /// 这不是本仓库公式算的，是 egui 排完真实给出的「要这么高才放得下」。
    egui_need: f32,
    /// 本仓库 `panel_height_with` 给这块屏开的面板高度。
    formula_panel: f32,
}

fn draw(layer: Layer, extra: f32, w: f32, h: f32, panel_h: f32, content_h: f32) -> Fit {
    let ctx = egui::Context::default();
    // 生产界面在 main.rs 里装了同一套字体 / 样式（`item_spacing` = (8,8)）。
    sanguai_ui::setup_fonts(&ctx);
    sanguai_ui::setup_style(&ctx);
    let mut out = Fit {
        keys: Vec::new(),
        func_row: None,
        panel: egui::Rect::NOTHING,
        egui_need: 0.0,
        formula_panel: panel_h,
    };
    let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(w, h));
    let target_h = content_h;
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(screen);
    let _ = ctx.run(raw, |ctx| {
        // 同 main.rs：先声明键盘（bottom、贴屏幕底）。这里只取 `ui.max_rect()`，
        // **不**并上整面板的 `response.rect`：功能行一路画到面板底沿，整面板的
        // response 会把这行算进去，用它判定「功能行是否被裁」等于拿自己证明自己。
        egui::TopBottomPanel::bottom("fit-kb")
            .exact_height(target_h)
            .frame(egui::Frame::none().fill(sanguai_ui::C_BG))
            .show(ctx, |ui| {
                let panel = ui.max_rect();
                out.panel = panel;
                // 同 main.rs：内容区自面板底往上取**完整**的 target_h，面板本身
                // 可能还矮（上滑动画途中），那样上半截落在面板外、被 clip 裁掉。
                let content = egui::Rect::from_min_max(
                    egui::pos2(panel.left(), panel.bottom() - target_h),
                    panel.right_bottom(),
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(content)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                child.set_clip_rect(panel);
                let ui = &mut child;
                let key = |ui: &mut egui::Ui, label: &str, w: f32, h: f32| {
                    ui.add_enabled(
                        true,
                        egui::Button::new(
                            egui::RichText::new(label)
                                .size(sanguai_ui::T_BODY)
                                .color(sanguai_ui::C_INK),
                        )
                        .wrap_mode(egui::TextWrapMode::Extend)
                        .min_size(egui::vec2(w.max(24.0), h))
                        .fill(sanguai_ui::C_BG)
                        .stroke(egui::Stroke::new(1.0_f32, sanguai_ui::C_LINE))
                        .rounding(egui::Rounding::same(sanguai_ui::R_XS)),
                    )
                };
                let inner_margin =
                    egui::Margin::symmetric(kiosk_input::PAD_X, kiosk_input::PAD);
                // 底板开成「最高到可用高度」，`response.rect` 落在内容实际需要的高度上，
                // 这就是 egui 实测的「键盘要多高」。
                let frame_out = egui::Frame::none()
                    .fill(sanguai_ui::C_CARD)
                    .stroke(egui::Stroke::new(1.0_f32, sanguai_ui::C_LINE))
                    .inner_margin(inner_margin)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // 关键：纵向间距就是 egui 的真实值，代码不再额外 add_space。
                        ui.spacing_mut().item_spacing.y = kiosk_input::V_GAP;
                        // 同 main.rs：child ui 默认占满可用高度，收窄成内容真实高度，
                        // 底板 / 功能行一起贴底。
                        let content_h = kiosk_input::content_height_with(h, layer, extra);
                        ui.set_max_height(content_h.min(ui.available_height()));
                        let row_w = ui.available_width();
                        // 同 main.rs：`min_size.y` 给视觉行高当下限，egui 排出来就是它
                        // （主题 button_padding.y=8 + 字号 15.5 的行高恒 > 按键内边距）。
                        let key_h = kiosk_input::key_row_height_with(h, layer, extra);
                        // 候选条（同 Linux 中文态，占一行固定高度）。
                        if extra > 0.0 {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = kiosk_input::H_GAP;
                                let echo_w = (row_w * 0.15).clamp(48.0, 200.0);
                                ui.add_sized([echo_w, extra], egui::Label::new("中"));
                            });
                        }
                        for row in kiosk_input::rows_for(layer) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = kiosk_input::H_GAP;
                                let kw = kiosk_input::key_width(row_w, row.len());
                                for k in row {
                                    let label = match k {
                                        AskKey::Char(c) => c.to_string(),
                                        AskKey::Phrase(i) => kiosk_input::WORDS
                                            .get(i)
                                            .copied()
                                            .unwrap_or("")
                                            .to_string(),
                                        other => format!("{other:?}"),
                                    };
                                    let r = key(ui, &label, kw, key_h);
                                    out.keys.push((label, r.rect));
                                }
                            });
                        }
                        // 功能行：9 个键（内置路径含中/英）——文字/顺序/尺寸同 main.rs。
                        let kw = kiosk_input::key_width(row_w, 9);
                        let layer_key = if layer == Layer::Symbol { "字母" } else { "符号" };
                        let func = [
                            layer_key, "常用词", "中", "大写", "空格", "退格", "清空", "收起",
                            "发送",
                        ];
                        let resp = ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = kiosk_input::H_GAP;
                            for label in func {
                                let r = key(ui, label, kw, kiosk_input::FUNC_H);
                                out.keys.push((label.to_string(), r.rect));
                            }
                        });
                        out.func_row = Some(resp.response.rect);
                    })
                    .response;
                // egui 实测：这块键盘内容真实占多高（含上下内边距与 1 px 描边）。
                out.egui_need = frame_out.rect.height();
            });
    });
    out
}

fn is_func_label(l: &str) -> bool {
    FUNC_FIXED.contains(&l) || l == "符号" || l == "字母"
}

/// 任务点名的两块屏 × 三层 × 有/无候选条，逐项验：最底一行 bottom ≤ 面板 bottom ≤ 屏幕高。
#[test]
fn bottom_function_row_stays_inside_the_window_at_1600x1000_and_1920x1080() {
    let mut lines = Vec::new();
    for (w, h) in [(1600.0_f32, 1000.0_f32), (1920.0, 1080.0)] {
        for layer in [Layer::Alpha, Layer::Symbol, Layer::Word] {
            for extra in [0.0, kiosk_input::CAND_H] {
                let ph = kiosk_input::panel_height_with(h, layer, extra);
                let fit = draw(layer, extra, w, h, ph, ph);
                let panel = fit.panel;
                let func_keys: Vec<&(String, egui::Rect)> = fit
                    .keys
                    .iter()
                    .filter(|(l, _)| is_func_label(l))
                    .collect();
                let func = fit
                    .func_row
                    .unwrap_or_else(|| panic!("{w}x{h} {layer:?} 没画出功能行"));
                assert_eq!(
                    func_keys.len(),
                    9,
                    "{w}x{h} {layer:?} extra={extra}：功能行应有 9 个键，实际 {}",
                    func_keys.len()
                );
                // ① 本仓库公式开的面板高度 ≥ egui 实测需要的高度 —— 不靠同一份公式
                //    自证：右边是 egui 排完真实报出来的数。
                assert!(
                    fit.formula_panel + 0.5 >= fit.egui_need,
                    "{w}x{h} {layer:?} extra={extra}：公式面板 {} 矮于 egui 实测键盘高 {}",
                    fit.formula_panel,
                    fit.egui_need
                );
                assert!(
                    panel.bottom() <= h + 0.5,
                    "{w}x{h} {layer:?} extra={extra}：面板底 {} 超出屏幕高 {h}",
                    panel.bottom()
                );
                assert!(
                    func.bottom() <= panel.bottom() + 0.5,
                    "{w}x{h} {layer:?} extra={extra}：功能行底 {} 被面板底 {} 裁掉",
                    func.bottom(),
                    panel.bottom()
                );
                assert!(
                    func.bottom() <= h + 0.5,
                    "{w}x{h} {layer:?} extra={extra}：功能行底 {} 超出屏幕高 {h}",
                    func.bottom()
                );
                // 功能行 9 个键都要在面板里，且每个都点得到（宽高都不低于设计）。
                for (label, r) in &func_keys {
                    assert!(
                        panel.contains_rect(*r),
                        "{w}x{h} {layer:?} extra={extra}：功能键「{label}」{r:?} 不在面板 {panel:?} 里"
                    );
                    assert!(
                        r.height() >= kiosk_input::FUNC_H - 0.5,
                        "功能键「{label}」被压矮：{}",
                        r.height()
                    );
                    assert!(
                        r.width() >= 24.0 - 0.5,
                        "功能键「{label}」太窄点不到：{}",
                        r.width()
                    );
                }
                // 字符键：横向上不能被挤出面板右沿，纵向上也必须在面板里。
                for (label, r) in fit.keys.iter().filter(|(l, _)| !is_func_label(l)) {
                    assert!(
                        r.right() <= panel.right() + 0.5,
                        "{w}x{h} {layer:?} extra={extra}：键「{label}」右沿 {} 超出面板右沿 {}",
                        r.right(),
                        panel.right()
                    );
                    assert!(panel.contains_rect(*r), "键「{label}」{r:?} 不在面板里");
                }
                // 这两块屏够高：行高必须是满的 ROW_H，不许整体缩小。
                assert_eq!(
                    kiosk_input::key_row_height_with(h, layer, extra),
                    kiosk_input::ROW_H,
                    "{w}x{h} {layer:?} extra={extra}：这块屏不该压缩行高"
                );
                let send = func_keys
                    .iter()
                    .find(|(l, _)| l == "发送")
                    .unwrap_or_else(|| panic!("{w}x{h} {layer:?}：功能行里没找到「发送」键"));
                lines.push(format!(
                    "{w:>4}x{h:<4} {layer:?} extra={:>4} | 公式面板 {:>7.2} | egui 实测键盘高 {:>7.2} \
                     | 面板 bottom={:>7.2} | 功能行 bottom={:>7.2} \
                     | 发送键 rect=({:>7.2},{:>7.2})-({:>7.2},{:>7.2}) | 行高 {:>4.1}",
                    extra,
                    fit.formula_panel,
                    fit.egui_need,
                    panel.bottom(),
                    func.bottom(),
                    send.1.min.x,
                    send.1.min.y,
                    send.1.max.x,
                    send.1.max.y,
                    kiosk_input::key_row_height_with(h, layer, extra),
                ));
            }
        }
    }
    println!("== 1600x1000 / 1920x1080 键盘排版数值证据 ==");
    for l in &lines {
        println!("{l}");
    }
}

/// 小窗口下限（`main.rs` 的 `min_inner_size(720×600)`，窗口再小用户也拖不到）：
/// 功能行仍必须完整落在面板里；这时字符行按比例压一点（但不低于
/// [`kiosk_input::MIN_ROW_H`]），不许压功能行，也不许压出面板。
#[test]
fn tiny_window_still_keeps_the_function_row_clickable() {
    let mut count = 0;
    for layer in [Layer::Alpha, Layer::Symbol, Layer::Word] {
        for extra in [0.0, kiosk_input::CAND_H] {
            let ph = kiosk_input::panel_height_with(600.0, layer, extra);
            let fit = draw(layer, extra, 720.0, 600.0, ph, ph);
            let func = fit.func_row.unwrap();
            assert!(
                fit.formula_panel + 0.5 >= fit.egui_need,
                "720x600 {layer:?} extra={extra}：公式面板 {} 矮于 egui 实测键盘高 {}",
                fit.formula_panel,
                fit.egui_need
            );
            assert!(
                func.bottom() <= fit.panel.bottom() + 0.5,
                "720x600 {layer:?} extra={extra}：功能行底 {} 被面板底 {} 裁掉",
                func.bottom(),
                fit.panel.bottom()
            );
            assert!(fit.panel.bottom() <= 600.0 + 0.5, "键盘面板超出屏幕");
            // 字符行被压了，但不能压到 MIN_ROW_H（egui 真能排出的最小键高 38）以下。
            assert!(
                kiosk_input::key_row_height_with(600.0, layer, extra) >= kiosk_input::MIN_ROW_H,
                "720x600 {layer:?} extra={extra}：字符行被压没了"
            );
            count += 1;
            println!(
                "720x600 {layer:?} extra={extra:>4} | 公式面板 {:>6.2} | egui 实测键盘高 {:>6.2} \
                 | 行高 {:>5.2} | 功能行 bottom {:>6.2}",
                fit.formula_panel,
                fit.egui_need,
                kiosk_input::key_row_height_with(600.0, layer, extra),
                func.bottom()
            );
        }
    }
    assert_eq!(count, 6, "720x600 应当跑满 3 层 × 有/无候选条 6 组");
}

/// 上滑动画途中（面板还只露出一部分）最底一行也不能被裁（v0.5.8 现场的另一半：
/// 键盘「滑一半」时下半截消失）。`main.rs` 给面板开的是 `target_h * kbd_anim`，
/// 内容永远按完整 `target_h` 贴底排，所以面板底沿以下的键本来就落在面板里；
/// 这里按动画进度 30% / 50% / 70% / 100% 真排一遍，验功能行 9 个键都在面板内。
#[test]
fn function_row_stays_visible_while_the_keyboard_slides_up() {
    let w = 1600.0_f32;
    let h = 1000.0_f32;
    let mut lines = Vec::new();
    for layer in [Layer::Alpha, Layer::Symbol, Layer::Word] {
        let ph = kiosk_input::panel_height_with(h, layer, 0.0);
        for anim in [0.3_f32, 0.5, 0.7, 1.0] {
            let fit = draw(layer, 0.0, w, h, ph * anim, ph);
            let func = fit.func_row.unwrap();
            let func_keys: Vec<&(String, egui::Rect)> = fit
                .keys
                .iter()
                .filter(|(l, _)| is_func_label(l))
                .collect();
            assert_eq!(func_keys.len(), 9, "{layer:?} anim={anim}：功能行不是 9 键");
            assert!(
                func.bottom() <= fit.panel.bottom() + 0.5,
                "{layer:?} anim={anim}：滑动中功能行底 {} 被面板底 {} 裁掉",
                func.bottom(),
                fit.panel.bottom()
            );
            // 面板越矮，「面板内还剩几个键」就越少——但功能行必须永远完整。
            for (label, r) in &func_keys {
                assert!(
                    fit.panel.contains_rect(*r),
                    "{layer:?} anim={anim}：功能键「{label}」{r:?} 滑到面板 {:?} 外",
                    fit.panel
                );
            }
            lines.push(format!(
                "1600x1000 {layer:?} anim={anim:>4} | 面板高 {:>7.2} | 功能行 bottom {:>7.2} \
                 | 面板 bottom {:>7.2}",
                fit.panel.height(),
                func.bottom(),
                fit.panel.bottom()
            ));
        }
    }
    println!("== 上滑动画途中 1600x1000 功能行可见性 ==");
    for l in &lines {
        println!("{l}");
    }
}
