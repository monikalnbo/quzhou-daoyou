//! 《三小妖上岗》共享 egui 设计系统与聊天组件（接口层共用，不进共享内核）。
//! 间距刻度只用 4/8/12/16/24/32；圆角：卡片 14、按钮 10、气泡 14。
//! 配色：米白底 + 白卡片 + 黛青主色，朱砂红只做关键点缀，金极少量。

pub mod frames;

use eframe::egui;
use egui::{Color32, RichText, TextureHandle};
use sanguai_domain::{ChatMessage, Monster, QaEntry, Role};
use std::collections::HashMap;
use std::time::Duration;

// ---------------- 内嵌素材 ----------------
pub static FONT_BYTES: &[u8] = include_bytes!("../../assets/font.otf");
pub static IMG_DUJIAO: &[u8] = include_bytes!("../../assets/dujiao.png");
pub static IMG_BAIBU: &[u8] = include_bytes!("../../assets/baibu.png");
pub static IMG_YAGUAI: &[u8] = include_bytes!("../../assets/yaguai.png");
pub static IMG_GROUP: &[u8] = include_bytes!("../../assets/group.png");

// ---------------- 配色 ----------------
pub const C_BG: Color32 = Color32::from_rgb(0xF7, 0xF2, 0xE7);
pub const C_CARD: Color32 = Color32::WHITE;
pub const C_TEAL: Color32 = Color32::from_rgb(0x14, 0x42, 0x4E);
pub const C_TEAL_SOFT: Color32 = Color32::from_rgb(0xE9, 0xEF, 0xEE);
pub const C_RED: Color32 = Color32::from_rgb(0xB0, 0x3A, 0x2E);
pub const C_GOLD: Color32 = Color32::from_rgb(0xA8, 0x7C, 0x2A);
pub const C_INK: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x26);
pub const C_GREY: Color32 = Color32::from_rgb(0x8A, 0x86, 0x7C);
pub const C_LINE: Color32 = Color32::from_rgb(0xE4, 0xDD, 0xCC);
pub const C_IMG_BG: Color32 = Color32::from_rgb(0xF4, 0xEA, 0xE2);

// ---------------- 字体与全局样式 ----------------
pub fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("cjk".to_owned(), egui::FontData::from_static(FONT_BYTES));
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "cjk".to_owned());
    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .insert(0, "cjk".to_owned());
    ctx.set_fonts(fonts);
}

pub fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::new(26.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::new(15.5, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::new(15.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::new(13.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        egui::FontId::new(14.0, egui::FontFamily::Monospace),
    );
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(14.0, 7.0);
    style.spacing.indent = 16.0;
    style.spacing.scroll.bar_width = 6.0;

    let v = &mut style.visuals;
    v.window_fill = C_BG;
    v.panel_fill = C_BG;
    v.faint_bg_color = Color32::from_rgb(0xFB, 0xF8, 0xF1);
    v.extreme_bg_color = C_CARD;
    v.override_text_color = Some(C_INK);
    v.hyperlink_color = C_TEAL;
    v.selection.bg_fill = Color32::from_rgb(0xC9, 0xD8, 0xD6);
    v.selection.stroke = egui::Stroke::new(1.0, C_TEAL);
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 2.0),
        blur: 12.0,
        spread: 0.0,
        color: Color32::from_black_alpha(18),
    };
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = egui::Rounding::same(10.0);
        w.bg_fill = C_CARD;
        w.weak_bg_fill = C_CARD;
        w.bg_stroke = egui::Stroke::new(1.0, C_LINE);
        w.fg_stroke = egui::Stroke::new(1.0, C_INK);
        w.expansion = 0.0;
    }
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, C_TEAL);
    v.widgets.hovered.weak_bg_fill = C_TEAL_SOFT;
    v.widgets.active.bg_fill = C_TEAL_SOFT;
    v.widgets.noninteractive.rounding = egui::Rounding::same(12.0);
    v.widgets.noninteractive.bg_fill = C_CARD;
    v.widgets.noninteractive.weak_bg_fill = C_CARD;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, C_LINE);
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, C_INK);
    ctx.set_style(style);
}

// ---------------- 图片资源 ----------------
pub fn load_texture(
    ctx: &egui::Context,
    name: &str,
    bytes: &[u8],
    max_dim: u32,
) -> Option<TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > max_dim || img.height() > max_dim {
        img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    let color = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba.into_raw());
    Some(ctx.load_texture(name, color, egui::TextureOptions::LINEAR))
}

/// 三只小妖的静态图 + 动画帧纹理
#[derive(Default)]
pub struct Assets {
    pub tex: HashMap<String, TextureHandle>,
    pub frames_tex: HashMap<String, Vec<TextureHandle>>,
}

impl Assets {
    pub fn load(ctx: &egui::Context) -> Self {
        let mut tex = HashMap::new();
        if let Some(t) = load_texture(ctx, "dujiao", IMG_DUJIAO, 420) {
            tex.insert("dujiao".to_string(), t);
        }
        if let Some(t) = load_texture(ctx, "baibu", IMG_BAIBU, 420) {
            tex.insert("baibu".to_string(), t);
        }
        if let Some(t) = load_texture(ctx, "yaguai", IMG_YAGUAI, 420) {
            tex.insert("yaguai".to_string(), t);
        }
        if let Some(t) = load_texture(ctx, "group", IMG_GROUP, 980) {
            tex.insert("group".to_string(), t);
        }
        let mut frames_tex: HashMap<String, Vec<TextureHandle>> = HashMap::new();
        for (mid, frames) in [
            ("dujiao", frames::FRAMES_DUJIAO),
            ("baibu", frames::FRAMES_BAIBU),
            ("yaguai", frames::FRAMES_YAGUAI),
        ] {
            let mut vec = Vec::new();
            for (i, bytes) in frames.iter().enumerate() {
                if let Some(t) = load_texture(ctx, &format!("{mid}-f{i}"), bytes, 320) {
                    vec.push(t);
                }
            }
            frames_tex.insert(mid.to_string(), vec);
        }
        Self { tex, frames_tex }
    }

    pub fn avatar(&self, monster_id: &str) -> Option<&TextureHandle> {
        self.tex.get(monster_id)
    }
}

// ---------------- 通用小部件 ----------------
pub fn primary_button(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).size(15.0))
            .fill(color)
            .stroke(egui::Stroke::NONE)
            .rounding(egui::Rounding::same(10.0)),
    )
}

pub fn ghost_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(C_TEAL).size(14.0))
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0, C_LINE))
            .rounding(egui::Rounding::same(10.0)),
    )
}

pub fn chip(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add(
        egui::Button::new(RichText::new(text).color(C_INK).size(13.0))
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0, C_LINE))
            .rounding(egui::Rounding::same(16.0)),
    )
    .clicked()
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(C_CARD)
        .rounding(egui::Rounding::same(14.0))
        .stroke(egui::Stroke::new(1.0, C_LINE))
        .inner_margin(egui::Margin::same(16.0))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(0.0, 1.0),
            blur: 8.0,
            spread: 0.0,
            color: Color32::from_black_alpha(10),
        })
}

pub fn form_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(C_GREY));
    ui.add_space(4.0);
}

pub fn form_input(ui: &mut egui::Ui, text: &mut String, hint: &str, w: f32) {
    ui.add_sized(
        [w, 36.0],
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .font(egui::TextStyle::Body),
    );
    ui.add_space(12.0);
}

/// 页眉：产品名 + 口号 + 右侧副信息
pub fn header(ui: &mut egui::Ui, title: &str, sub: &str, right: &str) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(24.0).strong().color(C_TEAL));
            ui.label(RichText::new(sub).size(13.0).color(C_RED));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            ui.label(RichText::new(right).size(13.0).color(C_GREY));
        });
    });
    ui.add_space(16.0);
}

pub fn hline(ui: &mut egui::Ui) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, C_LINE);
    ui.add_space(16.0);
}

/// 连接设置表单（后台地址 + token），返回 true 表示点了「保存并测试连接」
pub fn conn_form(ui: &mut egui::Ui, base_url: &mut String, token: &mut String, status: &str) -> bool {
    let mut test = false;
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("后台连接").size(19.0).strong().color(C_TEAL));
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "三端通过网络互联：把后台地址填成后台机在 Tailscale 里的 100.x 地址（或 MagicDNS 名），同一账号组网即可。本机调试可用 127.0.0.1。",
            )
            .size(13.0)
            .color(C_GREY),
        );
        ui.add_space(16.0);
        let fw = ui.available_width().min(520.0);
        form_label(ui, "后台地址（base_url）");
        form_input(ui, base_url, "http://100.x.x.x:8642", fw);
        form_label(ui, "应用 Token（X-App-Token）");
        form_input(ui, token, "sanguai-demo", fw);
        if primary_button(ui, "保存并测试连接", C_TEAL).clicked() {
            test = true;
        }
        if !status.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(status).size(13.0).color(C_TEAL));
        }
    });
    test
}

// ---------------- 顶部头像台 ----------------
/// 聊天视图顶部固定头像：空闲轻微浮动；回复中播放该小妖的动画帧（约 8fps）
pub fn avatar_stage(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    busy: bool,
    extra_status: Option<&str>,
) {
    let time = ui.input(|i| i.time);
    ui.ctx()
        .request_repaint_after(Duration::from_millis(if busy { 60 } else { 90 }));
    let tex = if busy {
        assets
            .frames_tex
            .get(monster.id)
            .filter(|f| !f.is_empty())
            .map(|f| f[((time * 8.0) as usize) % f.len()].clone())
            .or_else(|| assets.tex.get(monster.id).cloned())
    } else {
        assets.tex.get(monster.id).cloned()
    };
    let bob = if busy { 0.0 } else { (time * 1.4).sin() as f32 * 3.0 };
    let (area, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 112.0), egui::Sense::hover());
    let cx = area.center().x;
    let img_c = egui::pos2(cx, area.top() + 54.0 + bob);
    ui.painter().rect_filled(
        egui::Rect::from_center_size(img_c, egui::vec2(104.0, 104.0)),
        20.0,
        C_IMG_BG,
    );
    if let Some(t) = &tex {
        ui.put(
            egui::Rect::from_center_size(img_c, egui::vec2(96.0, 96.0)),
            egui::Image::new(t)
                .max_size(egui::vec2(96.0, 96.0))
                .rounding(egui::Rounding::same(16.0)),
        );
    }
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(monster.name).size(17.0).strong().color(C_TEAL));
        ui.add_space(2.0);
        if busy {
            ui.label(RichText::new("回复中…").size(13.0).color(C_RED));
        } else if let Some(s) = extra_status {
            ui.label(RichText::new(s).size(13.0).color(C_GREY));
        } else {
            ui.label(
                RichText::new(format!("{} · 在线", monster.role))
                    .size(13.0)
                    .color(C_GREY),
            );
        }
    });
}

/// 三只小妖选择卡（游客端）
pub fn monster_cards(
    ui: &mut egui::Ui,
    assets: &Assets,
    monsters: &[Monster],
    cur: &str,
) -> Option<String> {
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        let card_w = (ui.available_width() - 32.0) / 3.0;
        for m in monsters {
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(card_w, 118.0), egui::Sense::click());
            let selected = cur == m.id;
            let painter = ui.painter();
            painter.rect_filled(rect, 14.0, C_CARD);
            painter.rect_stroke(
                rect,
                14.0,
                if selected {
                    egui::Stroke::new(2.0, C_RED)
                } else {
                    egui::Stroke::new(1.0, C_LINE)
                },
            );
            if let Some(t) = assets.tex.get(m.id) {
                let img_rect = egui::Rect::from_center_size(
                    egui::pos2(rect.center().x, rect.top() + 36.0),
                    egui::vec2(54.0, 54.0),
                );
                painter.rect_filled(img_rect, 10.0, C_IMG_BG);
                painter.image(
                    t.id(),
                    img_rect.shrink(2.0),
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            painter.text(
                egui::pos2(rect.center().x, rect.top() + 72.0),
                egui::Align2::CENTER_TOP,
                m.name,
                egui::FontId::new(15.5, egui::FontFamily::Proportional),
                C_TEAL,
            );
            painter.text(
                egui::pos2(rect.center().x, rect.top() + 94.0),
                egui::Align2::CENTER_TOP,
                m.role,
                egui::FontId::new(12.5, egui::FontFamily::Proportional),
                C_GREY,
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                picked = Some(m.id.to_string());
            }
        }
    });
    picked
}

// ---------------- 聊天面板 ----------------
#[derive(Default)]
pub struct ChatState {
    pub msgs: Vec<ChatMessage>,
    pub input: String,
    pub suggestions: Vec<String>,
}

pub enum ChatAction {
    Send(String),
    Story,
    Route,
}

fn msg_row(ui: &mut egui::Ui, avatar: Option<&TextureHandle>, msg: &ChatMessage) {
    let max_w = (ui.available_width() * 0.64).max(220.0);
    let bubble_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 1.0),
        blur: 6.0,
        spread: 0.0,
        color: Color32::from_black_alpha(12),
    };
    match msg.role {
        Role::Bot => {
            ui.horizontal_top(|ui| {
                if let Some(tex) = avatar {
                    ui.add(
                        egui::Image::new(tex)
                            .max_size(egui::vec2(30.0, 30.0))
                            .rounding(egui::Rounding::same(15.0)),
                    );
                }
                ui.vertical(|ui| {
                    egui::Frame::none()
                        .fill(C_CARD)
                        .rounding(egui::Rounding::same(14.0))
                        .stroke(egui::Stroke::new(1.0, C_LINE))
                        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                        .shadow(bubble_shadow)
                        .show(ui, |ui| {
                            ui.set_max_width(max_w);
                            ui.label(RichText::new(&msg.text).size(15.5).color(C_INK));
                        });
                    if let Some(tag) = &msg.tag {
                        ui.label(RichText::new(tag).size(12.0).color(C_GREY));
                    }
                });
            });
        }
        Role::User => {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                egui::Frame::none()
                    .fill(C_TEAL)
                    .rounding(egui::Rounding::same(14.0))
                    .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                    .shadow(bubble_shadow)
                    .show(ui, |ui| {
                        ui.set_max_width(max_w);
                        ui.label(RichText::new(&msg.text).size(15.5).color(Color32::WHITE));
                    });
            });
        }
    }
    ui.add_space(12.0);
}

/// 渲染完整聊天区（消息流 + 推荐 chips + 快捷 chips + 输入行），返回用户动作。
pub fn chat_panel(
    ui: &mut egui::Ui,
    id_salt: &str,
    state: &mut ChatState,
    avatar: Option<&TextureHandle>,
    chips_qa: &[QaEntry],
    show_tools: bool,
    thinking: bool,
) -> Option<ChatAction> {
    let mut action: Option<ChatAction> = None;
    let bottom_h = if state.suggestions.is_empty() {
        116.0
    } else {
        152.0
    };
    egui::ScrollArea::vertical()
        .id_source(format!("scroll-{id_salt}"))
        .stick_to_bottom(true)
        .max_height((ui.available_height() - bottom_h).max(140.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(4.0);
            for msg in &state.msgs {
                msg_row(ui, avatar, msg);
            }
            if thinking {
                ui.label(RichText::new("小妖正在思考…").size(13.0).color(C_GREY));
                ui.add_space(8.0);
            }
        });

    ui.add_space(8.0);
    if !state.suggestions.is_empty() {
        let suggestions = state.suggestions.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("试试问：").size(13.0).color(C_GREY));
            for q in &suggestions {
                if chip(ui, q) {
                    action = Some(ChatAction::Send(q.clone()));
                }
            }
        });
        ui.add_space(8.0);
    }

    ui.horizontal_wrapped(|ui| {
        for qa in chips_qa.iter().take(6) {
            if chip(ui, &qa.q) {
                action = Some(ChatAction::Send(qa.q.clone()));
            }
        }
        if show_tools {
            if ghost_button(ui, "讲个故事").clicked() {
                action = Some(ChatAction::Story);
            }
            if ghost_button(ui, "三小妖打卡线").clicked() {
                action = Some(ChatAction::Route);
            }
        }
    });
    ui.add_space(8.0);

    let mut submit = false;
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 92.0).max(160.0);
        let resp = ui.add_sized(
            [w, 38.0],
            egui::TextEdit::singleline(&mut state.input)
                .hint_text("输入你的问题…")
                .font(egui::TextStyle::Body),
        );
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        if primary_button(ui, "发送", C_TEAL).clicked() {
            submit = true;
        }
    });
    if submit && !state.input.trim().is_empty() {
        action = Some(ChatAction::Send(state.input.clone()));
    }
    action
}
