//! 《三小妖上岗》共享 egui 设计系统与聊天组件（接口层共用，不进共享内核）。
//! 间距刻度只用 4/8/12/16/24/32/48（`SP1..SP7`）；圆角只用 4/10/16/20
//! （`R_XS/R_SM/R_MD/R_PILL`）；控件高度只用 `H_SM/H_CTRL/H_ROW`。
//! 配色：米白底 + 白卡片 + 黛青主色，朱砂红只做关键点缀，金极少量。
//!
//! 阶段 2（头像台动画 + 界面美化）要点：
//! - 动画帧由 `assets/videos/*.mp4` 抽取后 `include_bytes!` 进二进制，
//!   头像是“大舞台”；每只小妖的帧按 2fps×10s 抽取，播放约 7fps。
//! - 帧加载失败、静态立绘缺失都会降级为占位圆盘 + 名字首字，不 panic。

pub mod frames;
/// 游客端输入法策略（系统输入法优先，探测不到才内置键盘）。纯逻辑，CI 单测。
pub mod input_mode;

use eframe::egui;
use egui::{Color32, RichText, TextureHandle};
use sanguai_domain::{
    ChatMessage, Monster, MonsterCount, QaEntry, Role, StatsToday, StoreError, StoreErrorCode,
    WeeklyAggregate,
};
use std::collections::HashMap;
use std::time::Duration;

// ---------------- 内嵌素材 ----------------
// 静态立绘 / 组图 / 字体：三个 exe 均通过本 crate 内嵌，运行时不再读外部文件。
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
/// 金描边 / 金色强调。字体不大时按正文级的深金走（原 0xA8,0x7C,0x2A 在米白上只有 3.37:1）。
pub const C_GOLD: Color32 = Color32::from_rgb(0x8A, 0x64, 0x20);
/// 装饰用亮金（描边线、图标底），**不要**拿来当小字颜色：对比只有 3.37:1。
pub const C_GOLD_LINE: Color32 = Color32::from_rgb(0xA8, 0x7C, 0x2A);
pub const C_INK: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x26);
/// 次级文字。原 0x8A,0x86,0x7C 在白卡上 3.63:1，做提示字不达标；加深到 4.8:1 以上。
pub const C_GREY: Color32 = Color32::from_rgb(0x6E, 0x6A, 0x60);
pub const C_LINE: Color32 = Color32::from_rgb(0xE4, 0xDD, 0xCC);
pub const C_IMG_BG: Color32 = Color32::from_rgb(0xF4, 0xEA, 0xE2);
/// 悬停浅底（比卡片略暖一点点，不用整块色）
pub const C_FILL_HOVER: Color32 = Color32::from_rgb(0xFD, 0xFB, 0xF6);
/// 抽屉遮罩：主区变暗用的半透明墨色
pub const C_SCRIM: Color32 = Color32::from_black_alpha(64);

// 头像台曾有 C_STAGE_TOP/C_STAGE_BOTTOM 深色舞台底（#1B535F/#0F333C），
// 用户反馈「小妖上场不需要打底，就一个圆框」，已删除；头像台现在只有一个
// 金线描边的圆，圆外直接是页面米白 C_BG。

// ---------------- 间距档位（全局唯一一套，不许随手写别的数值） ----------------
//
// 界面里所有 padding / 间隔 / 行高 / 圆角都从这里取。新增界面时先在下面
// 找一档复用，找不到再加档；不要在调用点直接写 14.0、18.0 这类数字。
/// 4：同一行内图标与文字的微距
pub const SP1: f32 = 4.0;
/// 8：同类元素之间的间隔
pub const SP2: f32 = 8.0;
/// 12：列表项内部留白 / 小段落之间
pub const SP3: f32 = 12.0;
/// 16：区块之间、面板内边距
pub const SP4: f32 = 16.0;
/// 24：分区之间、页面左右边距
pub const SP5: f32 = 24.0;
/// 32：大节之间（抽屉顶栏下方、空态顶部）
pub const SP6: f32 = 32.0;
/// 48：整页级别的呼吸位
pub const SP7: f32 = 48.0;

/// 按钮 / 输入框统一高度
pub const H_CTRL: f32 = 40.0;
/// 列表项（历史会话、抽屉里的小妖行）统一高度
pub const H_ROW: f32 = 56.0;
/// 小号控件（ghost 按钮、分组标题行）统一高度
pub const H_SM: f32 = 28.0;

/// 小圆角：标签、气泡内侧角
pub const R_XS: f32 = 4.0;
/// 控件圆角：按钮、输入框
pub const R_SM: f32 = 10.0;
/// 容器圆角：卡片、抽屉、面板
pub const R_MD: f32 = 16.0;
/// 胶囊圆角：chip、头像底座
pub const R_PILL: f32 = 20.0;

/// 正文阅读栏最大宽度：窗口再宽也不让内容无限拉伸
pub const PAGE_MAX: f32 = 760.0;
/// 左侧对话历史栏宽度（展开态）
pub const HISTORY_W: f32 = 248.0;
/// 设置抽屉宽度上限
pub const DRAWER_W: f32 = 400.0;
/// 宽窄断点：窗口窄于该值时左侧历史自动收起成左上角「☰ 历史」浮层。
///
/// 产品口径是 **900px**（不是按 `HISTORY_W + PAGE_MAX` 估的 860）：窗口拉到
/// 899 就该是浮层，拉到 900 才回到并排两栏。窗口最小宽度是 720，仍是浮层。
pub const WIDE_MIN: f32 = 900.0;
/// 右下角设置按钮直径
pub const FAB: f32 = 48.0;

// ---------------- 字号层级（一屏最多三级） ----------------
/// 一级：页面标题 / 抽屉标题
pub const T_TITLE: f32 = 20.0;
/// 二级：正文（消息、按钮、输入框、列表主标题）
pub const T_BODY: f32 = 15.5;
/// 三级：辅助小字（状态、说明、时间、分组标题）
pub const T_AUX: f32 = 12.5;

/// 页标题（商户端/后台的整页大标题，不属于首页三级层级）
pub const FS_TITLE: f32 = 24.0;
/// 卡片内区块标题
pub const FS_SECTION: f32 = 19.0;
/// 正文
pub const FS_BODY: f32 = T_BODY;
/// 次要说明
pub const FS_SUB: f32 = T_AUX;
/// 小字标注 / 标签
pub const FS_TINY: f32 = T_AUX;

// ---------------- 四端页眉统一常量 ----------------
/// 页眉外框左右内边距（四端一致）。
pub const HEADER_PAD_X: f32 = SP5;
/// 页眉外框上下内边距（四端一致）。
pub const HEADER_PAD_Y: f32 = SP3;
/// 页眉标题行到下一行（页签 / 状态行）的间距。
pub const HEADER_GAP: f32 = SP3;

/// 四端共用的页眉外框：米白底 + 统一内边距，别再各写一份 `Frame + Margin`。
pub fn header_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(C_BG)
        .inner_margin(egui::Margin::symmetric(HEADER_PAD_X, HEADER_PAD_Y))
}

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
    set_text_styles(&mut style, FS_BODY);
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        egui::FontId::new(14.0, egui::FontFamily::Monospace),
    );
    style.spacing.item_spacing = egui::vec2(SP2, SP2);
    style.spacing.button_padding = egui::vec2(SP4, SP2);
    style.spacing.indent = SP4;
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.text_edit_width = 320.0;

    let v = &mut style.visuals;
    v.window_fill = C_BG;
    v.panel_fill = C_BG;
    v.faint_bg_color = Color32::from_rgb(0xFB, 0xF8, 0xF1);
    v.extreme_bg_color = C_CARD;
    v.override_text_color = Some(C_INK);
    v.hyperlink_color = C_TEAL;
    v.selection.bg_fill = Color32::from_rgb(0xC9, 0xD8, 0xD6);
    v.selection.stroke = egui::Stroke::new(1.0_f32, C_TEAL);
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 2.0),
        blur: 12.0,
        spread: 0.0,
        color: Color32::from_black_alpha(18),
    };
    // 输入框（TextEdit）默认浅米白，聚焦时描黛青
    v.widgets.inactive.bg_fill = Color32::from_rgb(0xFD, 0xFB, 0xF6);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = egui::Rounding::same(10.0);
        w.bg_stroke = egui::Stroke::new(1.0_f32, C_LINE);
        w.fg_stroke = egui::Stroke::new(1.0_f32, C_INK);
        w.expansion = 0.0;
    }
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, C_TEAL);
    v.widgets.hovered.weak_bg_fill = C_TEAL_SOFT;
    v.widgets.active.bg_fill = C_TEAL_SOFT;
    v.widgets.noninteractive.rounding = egui::Rounding::same(12.0);
    v.widgets.noninteractive.bg_fill = C_CARD;
    v.widgets.noninteractive.weak_bg_fill = C_CARD;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, C_LINE);
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, C_INK);
    ctx.set_style(style);
}

/// 正文字号可选范围（游客端「设置 → 字体大小」）。
pub const FONT_BODY_MIN: f32 = 14.0;
pub const FONT_BODY_MAX: f32 = 22.0;

/// 走 `TextStyle::Body` 的字号记忆（`ctx.style().text_styles`），
/// 和 `RichText::new(x).size(T_BODY)` 这类显式写死的不一样：换字号后自动跟着变。
fn set_text_styles(style: &mut egui::Style, body: f32) {
    // 其它字号跟正文按同一比例缩放，避免「正文变大、标题反而小」。
    let k = body / FS_BODY;
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::new(26.0 * k, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::new(body, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::new(15.0 * k, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::new(FS_SUB * k, egui::FontFamily::Proportional),
    );
}

/// 设置里的「字体大小」：把走 `TextStyle` 的全局字号改成 `body`，并把界面整体
/// 缩放到基准值（基准 = 默认正文 15.5 / 当前正文 15.5 → 1.0，即不缩放）。
///
/// 为什么还要 `set_zoom_factor`：界面里大量文字是 `RichText::size(T_BODY)` 写死的，
/// 只改 `TextStyle` 它们不跟着变。整体缩放在这里等价于「按比例放大界面」，
/// 同时和 egui 自己的 Ctrl +/- 缩放走同一套，行为可预期。
///
/// 传进来的 `body` 会先钳到 [`FONT_BODY_MIN`, `FONT_BODY_MAX`]。
pub fn apply_font_scale(ctx: &egui::Context, body: f32) {
    let body = if body.is_finite() { body } else { FS_BODY };
    let body = body.clamp(FONT_BODY_MIN, FONT_BODY_MAX);
    let mut style = (*ctx.style()).clone();
    set_text_styles(&mut style, body);
    ctx.set_style(style);
    ctx.set_zoom_factor((body / FS_BODY).clamp(0.9, 1.45));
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

/// 三只小妖的静态图 + 动画帧纹理。
///
/// 加载策略：任何一张图/一帧坏了都只跳过它，记录一条日志（写进运行日志文件）；
/// `tex` 与 `frames_tex` 都可能是空的，渲染方必须能处理“没有纹理”的情况。
#[derive(Default)]
pub struct Assets {
    pub tex: HashMap<String, TextureHandle>,
    /// 去背景后的动画帧（透明底），头像台深色舞台上播放。
    pub frames_tex: HashMap<String, Vec<TextureHandle>>,
    /// 未去背景的原始动画帧，仅作自查/取证用（`SANXIAOYAO_VERIFY=1`）。
    pub frames_raw: HashMap<String, usize>,
}

impl Assets {
    pub fn load(ctx: &egui::Context) -> Self {
        // 取证钩子：模拟“动画帧/立绘文件缺失”，界面必须降级为占位而不是崩溃。
        if std::env::var("SANXIAOYAO_HIDE_ASSETS").as_deref() == Ok("1") {
            sanguai_infrastructure::applog::warn(
                "素材",
                "模拟资源缺失（SANXIAOYAO_HIDE_ASSETS=1）：全部走占位降级",
            );
            return Self::default();
        }
        let mut tex = HashMap::new();
        for (id, bytes, label) in [
            ("dujiao", IMG_DUJIAO, "独角小妖"),
            ("baibu", IMG_BAIBU, "白布小妖"),
            ("yaguai", IMG_YAGUAI, "鸭小妖"),
        ] {
            match load_texture(ctx, id, bytes, 420) {
                Some(t) => {
                    tex.insert(id.to_string(), t);
                }
                None => sanguai_infrastructure::applog::warn(
                    "素材",
                    format!("静态立绘解码失败：{id}（{label}），界面用占位圆代替"),
                ),
            }
        }
        if let Some(t) = load_texture(ctx, "group", IMG_GROUP, 980) {
            tex.insert("group".to_string(), t);
        } else {
            sanguai_infrastructure::applog::warn(
                "素材",
                "组图 group 解码失败，后台侧栏不显示群像",
            );
        }

        let mut frames_tex: HashMap<String, Vec<TextureHandle>> = HashMap::new();
        for (mid, frames) in [
            ("dujiao", frames::FRAMES_DUJIAO),
            ("baibu", frames::FRAMES_BAIBU),
            ("yaguai", frames::FRAMES_YAGUAI),
        ] {
            let mut vec = Vec::new();
            let mut bad = 0usize;
            for (i, bytes) in frames.iter().enumerate() {
                if let Some(t) = load_texture(ctx, &format!("{mid}-f{i}"), bytes, 320) {
                    vec.push(t);
                } else {
                    bad += 1;
                }
            }
            if bad > 0 {
                sanguai_infrastructure::applog::warn(
                    "素材",
                    format!("{mid} 有 {bad}/{} 帧解码失败，已跳过（播放不会崩）", frames.len()),
                );
            }
            sanguai_infrastructure::applog::info(
                "素材",
                format!(
                    "{mid}: 静态立绘 {}，动画帧 {}/{}",
                    if tex.contains_key(mid) { "已加载" } else { "缺失（用占位）" },
                    vec.len(),
                    frames.len()
                ),
            );
            frames_tex.insert(mid.to_string(), vec);
        }
        // 原始帧只统计数量（不建纹理，省显存）：用于证明“编进 exe 的帧”确实存在，
        // 而播放用的是去背景版本。
        let mut frames_raw = HashMap::new();
        for (mid, frames) in [
            ("dujiao", frames::FRAMES_DUJIAO),
            ("baibu", frames::FRAMES_BAIBU),
            ("yaguai", frames::FRAMES_YAGUAI),
        ] {
            frames_raw.insert(mid.to_string(), frames.len());
        }
        let ok_avatars = ["dujiao", "baibu", "yaguai"]
            .iter()
            .filter(|id| tex.contains_key(**id))
            .count();
        let ok_frames = ["dujiao", "baibu", "yaguai"]
            .iter()
            .filter(|id| frames_tex.get(**id).map(|v| !v.is_empty()).unwrap_or(false))
            .count();
        sanguai_infrastructure::applog::info(
            "素材",
            format!("头像加载完成：立绘 {ok_avatars}/3，动画 {ok_frames}/3 组"),
        );
        Self {
            tex,
            frames_tex,
            frames_raw,
        }
    }

    pub fn avatar(&self, monster_id: &str) -> Option<&TextureHandle> {
        self.tex.get(monster_id)
    }

    /// 取某一时刻应显示的纹理：有动画帧时按 `fps` 循环播放，否则退回静态立绘。
    /// 两者都缺失时返回 None（调用方画占位）。
    pub fn frame(&self, monster_id: &str, t: f64, fps: f64) -> Option<&TextureHandle> {
        if let Some(frames) = self.frames_tex.get(monster_id) {
            if !frames.is_empty() {
                let idx = ((t.max(0.0) * fps) as usize) % frames.len();
                return frames.get(idx);
            }
        }
        self.tex.get(monster_id)
    }

    pub fn frame_count(&self, monster_id: &str) -> usize {
        self.frames_tex.get(monster_id).map(|f| f.len()).unwrap_or(0)
    }

    pub fn has_avatar(&self, monster_id: &str) -> bool {
        self.tex.contains_key(monster_id)
    }
}

// ---------------- 通用小部件 ----------------
//
// 同一条竖线上排的按钮、输入框、列表项统一取 `H_CTRL` / `H_ROW`，
// 不许在调用点各写各的高度——这是「左边缘对齐、高度统一」的落点。

/// 主按钮：黛青底白字，高度 `H_CTRL`，左右留白 `SP4`。
pub fn primary_button(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::new(T_BODY, egui::FontFamily::Proportional),
        Color32::WHITE,
    );
    let w = galley.size().x + SP4 * 2.0;
    let resp = ui.add_sized(
        [w, H_CTRL],
        egui::Button::new(RichText::new(text).color(Color32::WHITE).size(T_BODY))
            .truncate()
            .fill(color)
            .stroke(egui::Stroke::NONE)
            .rounding(egui::Rounding::same(R_SM)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 次级按钮：白底细线黛青字，高度 `H_CTRL`（和主按钮同高，同一行不参差）。
pub fn ghost_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::new(14.0, egui::FontFamily::Proportional),
        C_TEAL,
    );
    let w = (galley.size().x + SP3 * 2.0).max(H_CTRL);
    let resp = ui.add_sized(
        [w, H_CTRL],
        egui::Button::new(RichText::new(text).color(C_TEAL).size(T_BODY))
            .truncate()
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0_f32, C_LINE))
            .rounding(egui::Rounding::same(R_SM)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 小号描边按钮：`H_SM` 高，给页眉这种窄行用（不与主按钮混排）。
pub fn mini_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::new(T_AUX, egui::FontFamily::Proportional),
        C_TEAL,
    );
    let w = galley.size().x + SP3 * 2.0;
    let resp = ui.add_sized(
        [w, H_SM],
        egui::Button::new(RichText::new(text).color(C_TEAL).size(T_AUX))
            .truncate()
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0_f32, C_LINE))
            .rounding(egui::Rounding::same(R_SM)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 保存成功后就地反馈（评审第 11 项 · 按钮附近，不跟页面底部的状态行抢位置）。
///
/// 画法：
/// - 主按钮保存 → `save_button()`：按钮自己变「已保存 ✓」，`SAVE_FLASH_SECS` 秒后变回来；
/// - 想在按钮旁边单独放一行字 → `saved_flash()`。
///
/// 计时一律走 `ui.input(|i| i.time)`，不额外存 Instant；调用方只需存一个「何时保存成功」的
/// `f64`（`Option<f64>`），以及可选的失败文案。
pub const SAVE_FLASH_SECS: f64 = 2.0;

/// 就地反馈的状态小盒子，放在 App 里。`saved_at` 为空 = 没保存过。
#[derive(Default, Clone, Debug)]
pub struct SaveFeedback {
    pub saved_at: Option<f64>,
    pub error: Option<String>,
}

impl SaveFeedback {
    pub fn ok(&mut self, now: f64) {
        self.saved_at = Some(now);
        self.error = None;
    }
    pub fn fail(&mut self, err: impl Into<String>) {
        self.saved_at = None;
        self.error = Some(err.into());
    }
    pub fn clear(&mut self) {
        self.saved_at = None;
        self.error = None;
    }
    /// 刚刚保存成功的那 `SAVE_FLASH_SECS` 秒内为真。
    pub fn just_saved(&self, now: f64) -> bool {
        self.saved_at
            .map(|t| now - t >= 0.0 && now - t < SAVE_FLASH_SECS)
            .unwrap_or(false)
    }
}

/// 主按钮：按下返回 true；若是保存且刚保存成功，按钮本身在 2 秒内显示「已保存 ✓」并变绿，
/// 期间点它会再保存一次（幂等，不影响业务）。
pub fn save_button(
    ui: &mut egui::Ui,
    label: &str,
    saved_label: &str,
    just_saved: bool,
    color: egui::Color32,
) -> bool {
    let (text, fill) = if just_saved {
        (saved_label, C_TEAL)
    } else {
        (label, color)
    };
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::new(T_BODY, egui::FontFamily::Proportional),
        Color32::WHITE,
    );
    let w = galley.size().x + SP4 * 2.0;
    let resp = ui.add_sized(
        [w, H_CTRL],
        egui::Button::new(RichText::new(text).color(Color32::WHITE).size(T_BODY))
            .fill(fill)
            .stroke(egui::Stroke::NONE)
            .rounding(egui::Rounding::same(R_SM)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// 在按钮附近画「已保存 ✓」（2 秒内）或保存失败的红字。返回是否有东西可画。
///
/// 调用方在每个保存按钮下面（同一 `ui.horizontal` 里或按钮正下方）调一次即可。
pub fn saved_flash(ui: &mut egui::Ui, fb: &SaveFeedback, now: f64) -> bool {
    if let Some(err) = &fb.error {
        ui.label(RichText::new(format!("保存失败：{err}")).size(T_AUX).color(C_RED));
        return true;
    }
    if fb.just_saved(now) {
        ui.label(
            RichText::new("已保存 ✓")
                .size(T_AUX)
                .strong()
                .color(C_TEAL),
        );
        return true;
    }
    false
}

pub fn chip(ui: &mut egui::Ui, text: &str) -> bool {
    let resp = ui.add(
        egui::Button::new(RichText::new(text).color(C_INK).size(T_AUX))
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0_f32, C_LINE))
            .rounding(egui::Rounding::same(R_PILL)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// 顶部数据条（评审第 13 项）：一行三格「标签 + 数值」，分别给出本店今日咨询量 /
/// 套餐剩余额度 / 待人工会话数。整条落在一张白卡里，和页面其他卡片同一档圆角与描边，
/// 不新造配色。`items` 为空时不画（例如都还没取到数据）。
pub fn data_bar(ui: &mut egui::Ui, items: &[(&str, String, Color32)]) {
    if items.is_empty() {
        return;
    }
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let n = items.len() as f32;
            let gap = SP4;
            let cell_w = ((ui.available_width() - gap * (n - 1.0)) / n).max(80.0);
            for (i, (label, value, color)) in items.iter().enumerate() {
                ui.allocate_ui_with_layout(
                    egui::vec2(cell_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.add(egui::Label::new(RichText::new(*label).size(T_AUX).color(C_GREY)).truncate());
                        ui.add(
                            egui::Label::new(
                                RichText::new(value).size(T_TITLE).strong().color(*color),
                            )
                            .truncate(),
                        );
                    },
                );
                if i + 1 < items.len() {
                    ui.add_space(gap);
                }
            }
        });
    });
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(C_CARD)
        .rounding(egui::Rounding::same(R_MD))
        .stroke(egui::Stroke::new(1.0_f32, C_LINE))
        .inner_margin(egui::Margin::same(SP4))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(0.0, 1.0),
            blur: 8.0,
            spread: 0.0,
            color: Color32::from_black_alpha(10),
        })
}

/// 按真实字体度量把文字截成单行：超宽就砍字加「…」，绝不换行把行高撑起来。
///
/// 用真实字体度量（`layout_no_wrap`）判断，不是按字符数拍脑袋；中文、ASCII
/// 混排都准。二分找最长的「放得下」前缀，复杂度 O(log n) 次排版。
pub fn line_that_fits(ui: &egui::Ui, text: &str, font: egui::FontId, max_w: f32) -> String {
    ui.ctx().fonts(|fonts| {
        let measure = |s: String| {
            fonts
                .layout_no_wrap(s, font.clone(), Color32::WHITE)
                .size()
                .x
        };
        if max_w <= 0.0 || text.is_empty() || measure(text.to_owned()) <= max_w {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let mut cand: String = chars[..mid].iter().collect();
            cand.push('…');
            if measure(cand) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let mut out: String = chars[..lo].iter().collect();
        out.push('…');
        out
    })
}

// ---------------- 阶段 2 · 数据层契约对齐组件 ----------------
//
// 以下类型的字段/错误约定全部照 `docs/phase2-db-contract.md`：
//   - 错误：`StoreError` 序列化为 `{"code":"invalid_input","message":"..."}`，
//     映射到 http 状态码 400/404/409/500（契约 §3）。下方 `StoreFailure` 只负责
//     “把这个错误翻成人话”，不改数据层任何类型。
//   - 主题：`topics()` 返回 11 项 `TopicDef { id, label, keywords }`，
//     顺序即展示顺序（契约 §4.3）。
//   - 统计：`StatsToday { total, by_monster, shop_total }`，
//     `by_monster` 为 `MonsterCount { monster, count }`；
//     带 shop_id 时 `shop_total` 为该店今日量（契约 §4.5 + domain）。
//   - 周报：`WeeklyAggregate`（total / sessions / devices / by_monster / by_source /
//     shops / topics / daily），其中 `TopicStat { topic, label, keywords, asked, heat }`、
//     `DailyCount { day, total }`、`SourceCount`、`ShopStat`（契约 §4.3）。

/// 数据层错误的界面化包装：只读 `StoreError` 的公开字段（`code` / `message`），
/// 按契约 §3 给出中文文案与是否可重试的建议。缺失/未知错误按 `Io` 兜底。
pub struct StoreFailure<'a> {
    pub code: StoreErrorCode,
    pub message: &'a str,
}

impl<'a> StoreFailure<'a> {
    pub fn new(err: &'a StoreError) -> Self {
        Self {
            code: err.code.clone(),
            message: &err.message,
        }
    }

    /// 契约 §3 的 HTTP 状态码，界面可据此区分“输入错/找不到/冲突/服务端坏”。
    pub fn http_status(&self) -> u16 {
        match self.code {
            StoreErrorCode::InvalidInput => 400,
            StoreErrorCode::NotFound => 404,
            StoreErrorCode::Conflict => 409,
            StoreErrorCode::Io | StoreErrorCode::Schema => 500,
        }
    }

    /// 给人看的一句话；`message` 原样保留，便于对照后台日志。
    pub fn human(&self) -> String {
        let hint = match self.code {
            StoreErrorCode::InvalidInput => "请求参数不合法",
            StoreErrorCode::NotFound => "没找到对应记录",
            StoreErrorCode::Conflict => "状态冲突（可能已关闭或重复操作）",
            StoreErrorCode::Io => "本地存储读写失败",
            StoreErrorCode::Schema => "数据结构版本不匹配",
        };
        format!("{hint}：{}", self.message)
    }

    /// 展示一行错误条（红字 + 灰字状态码），返回本身的文字便于日志复用。
    pub fn show(&self, ui: &mut egui::Ui) -> String {
        let text = self.human();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("⚠").size(FS_SUB).color(C_RED));
            ui.label(RichText::new(&text).size(FS_SUB).color(C_RED));
            ui.label(
                RichText::new(format!("(HTTP {})", self.http_status()))
                    .size(FS_TINY)
                    .color(C_GREY),
            );
        });
        text
    }
}

/// 主题清单（照契约 §4.3 的顺序）：返回 `(id, 中文名, 关键词)`。
/// 供聊天气泡的“话题”标签与后台主题分布使用，避免各处另抄一份表。
pub fn topic_catalog() -> Vec<(String, String, Vec<String>)> {
    sanguai_domain::topics()
        .into_iter()
        .map(|t| {
            (
                t.id.to_string(),
                t.label.to_string(),
                t.keywords.iter().map(|k| k.to_string()).collect(),
            )
        })
        .collect()
}

/// 主题 id → 中文名；未知 id 原样返回（契约允许 `other` 及未来新增主题）。
pub fn topic_label(id: &str) -> String {
    sanguai_domain::topics()
        .into_iter()
        .find(|t| t.id == id)
        .map(|t| t.label.to_string())
        .unwrap_or_else(|| id.to_string())
}

/// 一条事实标签行（如“本次话题：美食推荐”），用于聊天气泡下方补充信息。
pub fn fact_line(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(FS_TINY).color(C_GREY));
        ui.label(RichText::new(value).size(FS_TINY).color(C_TEAL));
    });
}

/// 小妖回复下方的“元信息”行：契约里 `ChatResponse.topic` 是主题 id，
/// 界面上要翻成中文；`session_id` 只显示尾部 8 位，方便排查又不占版面。
/// 两者都为空时整行不画（旧服务端/离线回复的兼容路径）。
pub fn reply_meta_line(ui: &mut egui::Ui, topic: Option<&str>, session_id: Option<&str>) {
    let topic_txt = topic.filter(|s| !s.is_empty()).map(topic_label);
    let sid_txt = session_id
        .filter(|s| !s.is_empty())
        .map(|s| format!("会话 …{}", &s[s.len().saturating_sub(8)..]));
    if topic_txt.is_none() && sid_txt.is_none() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(t) = &topic_txt {
            ui.label(
                RichText::new(format!("话题：{t}"))
                    .size(FS_TINY)
                    .color(C_TEAL),
            );
        }
        if let Some(s) = &sid_txt {
            ui.label(RichText::new(s).size(FS_TINY).color(C_GREY));
        }
    });
}

/// 本店今日统计卡（契约 `StatsToday`）：`shop_total` 可空，缺失时显示总条数，
/// 并在备注里注明“店铺维度未启用”，不把 None 当成 0 去误导读者。
pub fn stats_today_card(ui: &mut egui::Ui, stats: &StatsToday, status: &str) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("本店今日咨询").size(FS_SECTION).strong().color(C_TEAL));
        ui.add_space(SP2);
        if let Some(n) = stats.shop_total {
            ui.label(RichText::new(format!("本店今日咨询：{n} 次")).size(T_BODY));
        } else {
            ui.label(RichText::new(format!("今日咨询：{} 次（全部）", stats.total)).size(T_BODY));
            ui.label(
                RichText::new("注：后台未返回本店维度计数，以上为总量。")
                    .size(FS_TINY)
                    .color(C_GREY),
            );
        }
        let by = monster_counts_line(&stats.by_monster);
        ui.label(RichText::new(by).size(FS_SUB).color(C_INK));
        if !status.is_empty() {
            ui.label(RichText::new(status).size(FS_TINY).color(C_RED));
        }
    });
}

/// 小妖 id → 中文名（`MonsterCount.monster` 是 id，界面上要显示人话）。
pub fn monster_label(id: &str) -> String {
    sanguai_domain::monsters()
        .into_iter()
        .find(|m| m.id == id)
        .map(|m| m.name.to_string())
        .unwrap_or_else(|| id.to_string())
}

/// 按小妖的接待次数列表（`MonsterCount` 原样对齐），供统计卡/周报复用。
pub fn monster_counts_line(by: &[MonsterCount]) -> String {
    if by.is_empty() {
        return "（暂无分小妖数据）".to_string();
    }
    by.iter()
        .map(|mc| format!("{} {} 次", monster_label(&mc.monster), mc.count))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 周报聚合卡（契约 `WeeklyAggregate`）：总量 / 会话数 / 设备数 + 主题分布。
/// 空数据时明确写“本段时间没有真实咨询”，而不是留白。
pub fn weekly_report_card(ui: &mut egui::Ui, agg: &WeeklyAggregate) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("经营周报").size(FS_SECTION).strong().color(C_TEAL));
        ui.add_space(SP2);
        ui.horizontal_wrapped(|ui| {
            for (k, v) in [
                ("咨询", agg.total),
                ("会话", agg.sessions),
                ("设备", agg.devices),
            ] {
                chip(ui, &format!("{k} {v}"));
            }
        });
        // 契约 §8.1 ShopStat：按店铺拆分；shop_id=None 表示游客端未绑定店铺导览。
        if !agg.shops.is_empty() {
            ui.add_space(SP2);
            ui.horizontal_wrapped(|ui| {
                for s in &agg.shops {
                    let name = s
                        .shop_id
                        .clone()
                        .unwrap_or_else(|| "未绑定店铺".to_string());
                    let line = format!(
                        "{} {}  · {}",
                        name,
                        s.total,
                        monster_counts_line(&s.by_monster)
                    );
                    chip(ui, &line);
                }
            });
        }
        ui.add_space(SP2);
        if agg.topics.is_empty() {
            ui.label(
                RichText::new("本段时间没有真实咨询（聚合为空，非故障）。")
                    .size(FS_SUB)
                    .color(C_GREY),
            );
            return;
        }
        let top = agg.topics.iter().filter(|t| t.asked > 0).take(5);
        for t in top {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&t.label).size(FS_SUB).color(C_INK));
                ui.label(
                    RichText::new(format!("{} 次", t.asked))
                        .size(FS_TINY)
                        .color(C_GREY),
                );
                // heat ∈ [0,1]；用像素条画热度，避免依赖额外控件。
                let (r, _) = ui.allocate_exact_size(egui::vec2(120.0, 8.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 4.0, C_LINE);
                let w = (r.width() * t.heat.clamp(0.0, 1.0)).max(2.0);
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(r.min, egui::vec2(w, r.height())),
                    4.0,
                    C_TEAL,
                );
            });
        }
    });
}

pub fn form_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(T_AUX).color(C_GREY));
    ui.add_space(SP1);
}

pub fn form_input(ui: &mut egui::Ui, text: &mut String, hint: &str, w: f32) -> egui::Id {
    let resp = ui.add_sized(
        [w, H_CTRL],
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .margin(egui::vec2(SP3, SP2))
            .font(egui::TextStyle::Body),
    );
    ui.add_space(SP3);
    resp.id
}

/// 页眉：产品名 + 口号 + 右侧副信息
///
/// 评审第 3 项：右侧（坐席名等）可能很长。先量右侧宽度并从总宽里让出来，
/// 左侧标题再在剩余宽度里截断——宁可标题省略，也不让右侧被挤出屏幕或裁掉。
pub fn header(ui: &mut egui::Ui, title: &str, sub: &str, right: &str) {
    let right_galley = ui.painter().layout_no_wrap(
        right.to_owned(),
        egui::FontId::new(FS_SUB, egui::FontFamily::Proportional),
        C_GREY,
    );
    let right_w = right_galley.size().x;
    let left_w = (ui.available_width() - right_w - SP4).max(120.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(left_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(FS_TITLE)
                            .strong()
                            .color(C_TEAL),
                    )
                    .truncate(),
                );
                ui.add_space(SP1);
                ui.add(
                    egui::Label::new(RichText::new(sub).size(FS_SUB).color(C_RED)).truncate(),
                );
            },
        );
        if !right.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                ui.label(RichText::new(right).size(FS_SUB).color(C_GREY));
            });
        }
    });
    ui.add_space(SP4);
}

pub fn hline(ui: &mut egui::Ui) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, C_LINE);
    ui.add_space(SP4);
}

/// 连接设置表单（后台地址 + token），返回 true 表示点了「保存并测试连接」。
/// 独立页面用（自带外框与标题）；抽屉里请用 [`conn_form_flat`]，避免卡片套卡片。
pub fn conn_form(ui: &mut egui::Ui, base_url: &mut String, token: &mut String, status: &str) -> bool {
    let mut test = false;
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("后台连接").size(FS_SECTION).strong().color(C_TEAL));
        ui.add_space(SP1);
        test = conn_fields(ui, base_url, token, status).0.clicked();
    });
    test
}

/// 抽屉内联版：不画外框、不写标题（标题由抽屉的分组标题行给），只排字段。
pub fn conn_form_flat(ui: &mut egui::Ui, base_url: &mut String, token: &mut String, status: &str) -> bool {
    conn_fields(ui, base_url, token, status).0.clicked()
}

/// 与 `conn_form_flat` 同一套界面，但把内部三个可聚焦控件的 id
/// （后台地址 / Token / 保存并测试）通过回调交出去——抽屉的 Tab 焦点清单要用。
pub fn conn_form_flat_ids(
    ui: &mut egui::Ui,
    base_url: &mut String,
    token: &mut String,
    status: &str,
    mut on_ids: impl FnMut(&[egui::Id]),
) -> bool {
    let (save, ids) = conn_fields(ui, base_url, token, status);
    on_ids(&ids);
    save.clicked()
}

fn conn_fields(
    ui: &mut egui::Ui,
    base_url: &mut String,
    token: &mut String,
    status: &str,
) -> (egui::Response, [egui::Id; 3]) {
    ui.label(
        RichText::new(
            "三端通过网络互联：把后台地址填成后台机在 Tailscale 里的 100.x 地址（或 MagicDNS 名），同一账号组网即可。本机调试可用 127.0.0.1。",
        )
        .size(T_AUX)
        .color(C_GREY),
    );
    ui.add_space(SP3);
    let fw = ui.available_width();
    form_label(ui, "后台地址（base_url）");
    let url_id = form_input(ui, base_url, "http://100.x.x.x:8642", fw);
    form_label(ui, "应用 Token（X-App-Token）");
    let tok_id = form_input(ui, token, "sanguai-demo", fw);
    let save = primary_button(ui, "保存并测试连接", C_TEAL);
    if !status.is_empty() {
        ui.add_space(SP2);
        ui.label(RichText::new(status).size(T_AUX).color(C_TEAL));
    }
    let save_id = save.id;
    (save, [url_id, tok_id, save_id])
}


#[cfg(test)]
mod tab_tests {
    use super::tab_next;
    use egui::Id;

    fn ids(n: usize) -> Vec<Id> {
        (0..n).map(|i| Id::new(("tab-stop", i))).collect()
    }

    #[test]
    fn forward_and_back_wrap() {
        let s = ids(3);
        assert_eq!(tab_next(&s, Some(s[0]), false), Some(s[1]));
        assert_eq!(tab_next(&s, Some(s[1]), false), Some(s[2]));
        assert_eq!(tab_next(&s, Some(s[2]), false), Some(s[0]), "正向到头要回绕");
        assert_eq!(tab_next(&s, Some(s[0]), true), Some(s[2]), "反向到头要回绕");
        assert_eq!(tab_next(&s, Some(s[2]), true), Some(s[1]));
    }

    #[test]
    fn outside_focus_enters_ring() {
        let s = ids(4);
        let outside = Id::new("main-area-widget");
        assert_eq!(tab_next(&s, Some(outside), false), Some(s[0]), "外来焦点正向进第一个");
        assert_eq!(tab_next(&s, Some(outside), true), Some(s[3]), "外来焦点反向进最后一个");
        assert_eq!(tab_next(&s, None, false), Some(s[0]));
        assert_eq!(tab_next(&s, None, true), Some(s[3]));
    }

    #[test]
    fn empty_ring_is_none() {
        assert_eq!(tab_next(&[], None, false), None);
        assert_eq!(tab_next(&[], Some(Id::new("x")), true), None);
    }

    #[test]
    fn single_stop_stays_put() {
        let s = ids(1);
        assert_eq!(tab_next(&s, Some(s[0]), false), Some(s[0]));
        assert_eq!(tab_next(&s, Some(s[0]), true), Some(s[0]));
    }
}

/// 自查模式（`SANXIAOYAO_VERIFY=1`）：不开窗口，把内嵌资源的加载结果以
/// 文本打到 stdout，供回归与取证使用。返回 true 表示已完成、调用方应退出。
pub fn verify_cli() -> bool {
    if std::env::var("SANXIAOYAO_VERIFY").map(|v| v != "1").unwrap_or(true) {
        return false;
    }
    println!("[verify] 内嵌资源自查（不依赖外部文件）");
    for (mid, frames, still, name) in [
        ("dujiao", frames::FRAMES_DUJIAO, IMG_DUJIAO, "独角小妖"),
        ("baibu", frames::FRAMES_BAIBU, IMG_BAIBU, "白布小妖"),
        ("yaguai", frames::FRAMES_YAGUAI, IMG_YAGUAI, "鸭小妖"),
    ] {
        let ok = frames.iter().filter(|b| image::load_from_memory(b).is_ok()).count();
        let still_ok = image::load_from_memory(still).is_ok();
        // 第 1/6/11/16 帧字节数不同，说明抽到的是不同画面而非重复帧。
        let picks: Vec<usize> = vec![0, 5, 10, 15].into_iter().filter(|i| *i < frames.len()).collect();
        let sizes: Vec<usize> = picks.iter().map(|i| frames[*i].len()).collect();
        println!(
            "[verify] {mid}（{name}）: 静态立绘={}，动画帧 解码成功 {}/{}，样本帧字节数={:?}",
            if still_ok { "OK" } else { "缺失" },
            ok,
            frames.len(),
            sizes
        );
        if ok != frames.len() {
            println!("[verify] 结论: FAIL（有帧无法解码）");
            return true;
        }
    }
    println!("[verify] 结论: PASS（3 只小妖动画帧全部可解码）");
    true
}

// ---------------- 演示/截图驱动 ----------------
/// 由 `SANXIAOYAO_DEMO` 环境变量驱动的一次性界面脚本，用于无头环境稳定截到
/// “动画播放中”的真实画面（人工操作在无头环境不可行）。格式：
/// `send@2,switch@7:baibu,exit@10`（秒；逗号分隔，顺序不限）。
/// 未设置该变量时返回 None，正常运行完全不受影响。
#[derive(Clone, Debug, Default)]
pub struct DemoPlan {
    pub send_at: Option<f64>,
    pub switch_at: Option<(f64, String)>,
    pub exit_at: Option<f64>,
    /// 收到回复后强制把“回复中”状态再多保持几秒，方便截到动画帧。
    pub busy_hold: f64,
}

impl DemoPlan {
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var("SANXIAOYAO_DEMO").ok()?;
        let mut plan = DemoPlan {
            busy_hold: std::env::var("SANXIAOYAO_DEMO_BUSY")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0),
            ..Default::default()
        };
        for part in raw.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (action, arg) = match part.split_once('@') {
                Some((a, b)) => (a.trim(), b.trim()),
                None => continue,
            };
            match action {
                "send" => plan.send_at = arg.parse().ok(),
                "switch" => {
                    if let Some((sec, id)) = arg.split_once(':') {
                        if let Ok(t) = sec.trim().parse::<f64>() {
                            plan.switch_at = Some((t, id.trim().to_string()));
                        }
                    }
                }
                "exit" => plan.exit_at = arg.parse().ok(),
                _ => {}
            }
        }
        Some(plan)
    }
}

// ---------------- 头像台 ----------------
/// 头像台高度：圆框 + 圆下名字/状态，给 10 秒动画足够展示空间。
pub const STAGE_HEIGHT: f32 = 212.0;
/// 圆框半径：直径 152，与原来的头像图同尺寸。
pub const STAGE_CIRCLE_R: f32 = 76.0;
/// 商家端值班页的精简头像台：圆径 104（每屏多留 ~100px 给消息与统计）。
pub const STAGE_COMPACT_R: f32 = 52.0;
const ANIM_FPS: f64 = 7.0;

/// 顶部头像台（旧签名，保留兼容）：内部转调用 `avatar_stage2`。
#[deprecated(note = "改用 avatar_stage2(...)，支持加载态/切换态/降级占位")]
pub fn avatar_stage(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    busy: bool,
    extra_status: Option<&str>,
) {
    avatar_stage2(ui, assets, monster, busy, true, -1.0, extra_status);
}

/// 首页顶部的一行身份：小圆头像（走 `avatar_in_circle`）+ 名字 + 状态，**同一行**。
///
/// 这是「首页只留三块」里的第一块：头像直径压在行高之内，名字是正文字号、
/// 状态是紧跟其后的三级小字；两者从同一条左边缘起排，中间只隔一个 `SP2`。
/// 窄窗口下先截断状态，再截断名字，绝不折行把顶部撑高。
/// 返回这一行占用的矩形（外层据此收高）。
pub fn avatar_header(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    presence: Presence,
    size: f32,
) -> egui::Rect {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), size),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    // 头像直径压在行高之内（最多 44），剩余高度留给上下留白，不撑破顶部区。
    let r = ((size - SP2) * 0.5).min(22.0);
    let c = egui::pos2(rect.left() + r, rect.center().y);
    match assets.avatar(monster.id) {
        Some(t) => avatar_in_circle(
            &painter,
            t.id(),
            egui::Rect::from_center_size(c, egui::vec2(r * 2.0, r * 2.0)),
            c,
            r - 0.5,
            Color32::WHITE,
        ),
        None => {
            painter.circle_filled(c, r, C_IMG_BG);
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                monster.name.chars().next().unwrap_or('妖'),
                egui::FontId::new(r * 0.9, egui::FontFamily::Proportional),
                C_TEAL,
            );
        }
    }
    painter.circle_stroke(
        c,
        r,
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(C_GOLD.r(), C_GOLD.g(), C_GOLD.b(), 170)),
    );
    // 名字 + 状态合成一行：名字正文字号，状态接在后面当三级小字。
    // 整行垂直居中；宽度不够时状态先被省略号截断，绝不折行把顶部撑高。
    let text_x = c.x + r + SP3;
    let text_w = (rect.right() - text_x).max(40.0);
    // 状态至少要留 `SP6` 的位置：名字再长也只占 `text_w - SP6`，保证窄窗口下
    // 「名字 + 状态」仍是一行，且状态不被压成一个孤零零的「…」。
    let name_font = egui::FontId::new(T_BODY, egui::FontFamily::Proportional);
    let name = line_that_fits(ui, &monster.name, name_font.clone(), (text_w - SP6).max(20.0));
    let name_w = ui
        .ctx()
        .fonts(|f| f.layout_no_wrap(name.clone(), name_font.clone(), C_TEAL).size().x);
    painter.text(
        egui::pos2(text_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        name_font,
        C_TEAL,
    );
    // 状态起点 = 名字真实排版宽度 + `SP2`；放不下时按真实字体度量截断成省略号。
    let status_x = text_x + name_w + SP2;
    let status_font = egui::FontId::new(T_AUX, egui::FontFamily::Proportional);
    let status = line_that_fits(
        ui,
        presence.text(),
        status_font.clone(),
        (rect.right() - status_x - SP2).max(0.0),
    );
    painter.text(
        egui::pos2(status_x, rect.center().y + 1.0),
        egui::Align2::LEFT_CENTER,
        status,
        status_font,
        presence.color(),
    );
    rect
}

/// 头像台主体：圆框动画 + 圆下名字/状态。
///
/// 状态：空闲时静态立绘轻微浮动；`busy`（回复中）按约 7fps 循环播放 10 秒动画；
/// `switch_t` 为切换开始时刻（秒），<0 表示不在切换态，切换后 0.45 秒淡入；
/// 没有纹理时降级为「占位圆 + 名字首字」。名字/状态/角标都是普通文字，
/// 用页面上的墨色与灰色，不压深色底（所以不再需要任何背景）。
pub fn avatar_stage2(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    busy: bool,
    anim_on: bool,
    switch_t: f64,
    extra_status: Option<&str>,
) {
    avatar_stage_sized(ui, assets, monster, busy, anim_on, switch_t, extra_status, STAGE_CIRCLE_R);
}

/// 同 [`avatar_stage2`]，但圆径可指定（评审第 13 项：商家端值班页用 [`STAGE_COMPACT_R`]，
/// 名字/状态/角标字号与偏移全部按圆径等比缩，不再各写一套坐标）。
pub fn avatar_stage_sized(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    busy: bool,
    anim_on: bool,
    switch_t: f64,
    extra_status: Option<&str>,
    circle_r: f32,
) {
    let k = circle_r / STAGE_CIRCLE_R;
    // 默认圆径时恰好等于 STAGE_HEIGHT（212 = 圆 152 + 上下 48 + 文字余量 12），
    // 小圆径按同一比例缩，四端头像台之间的空隙不会因为换圆径而变。
    let stage_h = STAGE_HEIGHT * k;
    avatar_stage_impl(ui, assets, monster, busy, anim_on, switch_t, extra_status, circle_r, stage_h, k);
}

#[allow(clippy::too_many_arguments)]
fn avatar_stage_impl(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    busy: bool,
    anim_on: bool,
    switch_t: f64,
    extra_status: Option<&str>,
    circle_r: f32,
    stage_h: f32,
    k: f32,
) {
    let time = ui.input(|i| i.time);
    let switching = switch_t >= 0.0 && time - switch_t < 0.45;
    // 通用设置里关掉动画时：不放帧，只显示静态立绘；状态仍是「回复中…」。
    let animating = (busy && anim_on) || switching;
    // 动画/切换时 60ms 一帧；空闲只做轻微浮动，90ms 足够，省电。
    ui.ctx()
        .request_repaint_after(Duration::from_millis(if animating { 60 } else { 90 }));

    let tex = if animating {
        assets.frame(monster.id, time, ANIM_FPS)
    } else {
        assets.avatar(monster.id)
    };

    let (area, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), stage_h), egui::Sense::hover());
    let painter = ui.painter_at(area);

    // 宽窗口限宽：头像台内容跟着首页正文列一起居中，不随窗口无限拉开。
    let col = area.width().min(PAGE_MAX);
    let cx = area.left() + (area.width() - col) * 0.5 + col * 0.5;
    let circle_c = egui::pos2(cx, area.top() + circle_r + 6.0);
    // 角色画面按圆径的 1.6 倍铺（R=76 → 边长约 122），而不是撑满 152。
    // 立绘/动画帧自带留白，按 152 满铺时人物两侧会被圆切掉（实测动画帧最多
    // 有 8.9% 像素落在圆外）；缩到 1.6R 后最坏也只有 0.3%，人物完整居中。
    let art_side = circle_r * 1.6;

    // 切换瞬间：整体淡入（透明度过渡）。只作用于角色图，圆框始终可见。
    let fade = if switching {
        ((time - switch_t) / 0.45).clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    let tint = Color32::from_white_alpha((fade * 255.0) as u8);
    let bob = if animating { 0.0 } else { (time * 1.4).sin() as f32 * 3.0 };
    let img_c = egui::pos2(cx, circle_c.y + bob);

    match tex {
        Some(t) => {
            // 圆形网格裁切：只保留圆内像素，圆外一个像素都不画。
            let rect = egui::Rect::from_center_size(img_c, egui::vec2(art_side, art_side));
            avatar_in_circle(&painter, t.id(), rect, circle_c, circle_r - 0.5, tint);
        }
        None => {
            // 降级占位：圆里只放名字首字，不铺任何底色（圆内仍是页面米白）
            painter.text(
                circle_c,
                egui::Align2::CENTER_CENTER,
                monster.name.chars().next().unwrap_or('妖'),
                egui::FontId::new(circle_r * 0.9, egui::FontFamily::Proportional),
                C_TEAL,
            );
        }
    }

    // 金线描边：只是轮廓，不填充。
    painter.circle_stroke(
        circle_c,
        circle_r,
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(C_GOLD.r(), C_GOLD.g(), C_GOLD.b(), 170)),
    );

    // 名字与状态：普通文字，直接落在页面米白上。
    painter.text(
        egui::pos2(cx, area.top() + circle_r * 2.0 + SP5 * k),
        egui::Align2::CENTER_CENTER,
        monster.name,
        egui::FontId::new(T_TITLE * k.max(0.7), egui::FontFamily::Proportional),
        C_TEAL,
    );
    // 状态：在线 / 回复中… / 离开，只用黛青与灰，不闪。
    let (status, status_color) = if busy {
        ("回复中…", C_TEAL)
    } else if let Some(s) = extra_status {
        (s, C_GREY)
    } else {
        ("在线", C_TEAL)
    };
    painter.text(
        egui::pos2(cx, area.top() + circle_r * 2.0 + SP5 * k + SP5 * k),
        egui::Align2::CENTER_CENTER,
        status,
        egui::FontId::new(FS_SUB * k.max(0.8), egui::FontFamily::Proportional),
        status_color,
    );

    // 右上角：动画状态角标（帧计数 / 静态 / 占位）。文字，不铺底。
    let frames = assets.frame_count(monster.id);
    let (badge, color) = if frames == 0 {
        ("静态立绘".to_string(), C_GREY)
    } else if animating {
        (format!("动画 {frames} 帧 · 播放中"), C_GREY)
    } else {
        (format!("动画 {frames} 帧 · 待机"), C_GREY)
    };
    painter.text(
        egui::pos2(area.left() + (area.width() - col) * 0.5 + col - SP2, area.top() + SP2),
        egui::Align2::RIGHT_TOP,
        badge,
        egui::FontId::new(11.5, egui::FontFamily::Proportional),
        color,
    );
}

/// 把一张带透明底的图以 `rect` 铺进去，但只保留落在 `center/r` 圆内的部分。
///
/// egui 没有内置圆形裁剪，这里用「圆心 + 圆弧上的 N 个点」做三角扇：
/// 每个顶点的 uv 按 rect 线性算出，所以贴图与整张矩形一样精确；
/// 扇形的边都在圆内（弦比弧短），圆外一个像素都不会画出来。
fn avatar_in_circle(
    painter: &egui::Painter,
    tex: egui::TextureId,
    rect: egui::Rect,
    center: egui::Pos2,
    r: f32,
    tint: Color32,
) {
    const N: usize = 160;
    let uv_of = |p: egui::Pos2| {
        egui::pos2(
            (p.x - rect.left()) / rect.width(),
            (p.y - rect.top()) / rect.height(),
        )
    };
    let mut mesh = egui::Mesh::with_texture(tex);
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: uv_of(center),
        color: tint,
    });
    for k in 0..N {
        let a = k as f32 / N as f32 * std::f32::consts::TAU;
        let p = center + egui::vec2(a.cos(), a.sin()) * r;
        mesh.vertices.push(egui::epaint::Vertex {
            pos: p,
            uv: uv_of(p),
            color: tint,
        });
    }
    for k in 0..N as u32 {
        let a = 1 + k;
        let b = 1 + (k + 1) % N as u32;
        mesh.add_triangle(0, a, b);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// 小妖上岗证：金色描边小牌（金色只做描边，不做填充）。
pub fn duty_badge(ui: &mut egui::Ui, monster: &Monster) {
    let text = format!("上岗证 · {} · {}", monster.name, monster.role);
    let galley = ui.painter().layout_no_wrap(
        text,
        egui::FontId::proportional(11.5),
        C_GOLD,
    );
    let size = egui::vec2(galley.size().x + 18.0, galley.size().y + 8.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect(
        rect,
        9.0,
        C_BG,
        egui::Stroke::new(1.0_f32, C_GOLD),
    );
    ui.painter().galley(
        egui::pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0),
        galley,
        C_GOLD,
    );
}

/// 三只小妖选择卡（游客端）。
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
            let hovered = resp.hovered();
            let painter = ui.painter();
            let fill = if selected {
                // 选中的卡片用极浅黛青，避免整块红太重
                Color32::from_rgb(0xF1, 0xF6, 0xF5)
            } else if hovered {
                Color32::from_rgb(0xFD, 0xFB, 0xF6)
            } else {
                C_CARD
            };
            painter.rect_filled(rect, 14.0, fill);
            painter.rect_stroke(
                rect,
                14.0,
                if selected {
                    egui::Stroke::new(2.0_f32, C_RED)
                } else if hovered {
                    egui::Stroke::new(1.5_f32, C_TEAL)
                } else {
                    egui::Stroke::new(1.0_f32, C_LINE)
                },
            );
            // 小头像：优先静态立绘，缺图就画占位
            let img_rect = egui::Rect::from_center_size(
                egui::pos2(rect.center().x, rect.top() + 38.0),
                egui::vec2(54.0, 54.0),
            );
            painter.rect_filled(img_rect, 27.0, C_IMG_BG);
            if let Some(t) = assets.tex.get(m.id) {
                painter.image(
                    t.id(),
                    img_rect.shrink(3.0),
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                painter.text(
                    img_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    m.name.chars().next().unwrap_or('妖'),
                    egui::FontId::new(T_TITLE, egui::FontFamily::Proportional),
                    C_GREY,
                );
            }
            painter.text(
                egui::pos2(rect.center().x, rect.top() + 72.0),
                egui::Align2::CENTER_TOP,
                m.name,
                egui::FontId::new(T_BODY, egui::FontFamily::Proportional),
                C_TEAL,
            );
            painter.text(
                egui::pos2(rect.center().x, rect.top() + 94.0),
                egui::Align2::CENTER_TOP,
                m.role,
                egui::FontId::new(T_AUX, egui::FontFamily::Proportional),
                C_GREY,
            );
            // 选中标记：右上角小圆点
            if selected {
                painter.circle_filled(
                    egui::pos2(rect.right() - 16.0, rect.top() + 16.0),
                    5.0,
                    C_RED,
                );
            }
            if hovered {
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
    /// 最近一条回复的元信息（契约 `ChatResponse.topic` / `session_id`）。
    /// 只用于界面展示，不写进持久化的消息里。
    pub last_meta: Option<(Option<String>, Option<String>)>,
}

pub enum ChatAction {
    Send(String),
    Story,
    Route,
}

/// 只渲染「消息流 + 思考中」的滚动区，供顶部固定头像台的页面单独塞进 CentralPanel。
///
/// 头像台在 `TopBottomPanel::top` 里固定不滚动，聊天消息在这里自己滚动；
/// 推荐 chips、快捷 chips、输入行用 [`chat_compose`] 渲染在滚动区下方。
pub fn chat_history(
    ui: &mut egui::Ui,
    id_salt: &str,
    state: &ChatState,
    avatar: Option<&TextureHandle>,
    thinking: bool,
    reserve_bottom: f32,
) {
    chat_history_sized(ui, id_salt, state, avatar, thinking, reserve_bottom, T_BODY, 24.0);
}

/// 同 [`chat_history`]，但正文按给定字号 / 行高渲染。
///
/// 游客端在 1600×1000 大屏上按「正文 18–20px」验收（评审第 9 项）：
/// 调用方按屏幕宽度选字号，共享组件本身不写死读者场景。
#[allow(clippy::too_many_arguments)]
pub fn chat_history_sized(
    ui: &mut egui::Ui,
    id_salt: &str,
    state: &ChatState,
    avatar: Option<&TextureHandle>,
    thinking: bool,
    reserve_bottom: f32,
    body: f32,
    line_h: f32,
) {
    egui::ScrollArea::vertical()
        .id_salt(format!("scroll-{id_salt}"))
        .stick_to_bottom(true)
        .max_height((ui.available_height() - reserve_bottom).max(120.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(SP1);
            for msg in &state.msgs {
                msg_row_sized(ui, avatar, msg, body, line_h);
            }
            if thinking {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("小妖正在思考").size(FS_SUB).color(C_GREY));
                    let t = ui.input(|i| i.time);
                    for k in 0..3 {
                        let on = ((t * 2.0) as i64 % 3) == k;
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 2.5, if on { C_TEAL } else { C_LINE });
                    }
                });
                ui.add_space(SP2);
            }
        });
}

/// 推荐 chips + 快捷 chips + 输入行（不滚动，固定在聊天页底部）。
///
/// `monster_name` + `offline` 决定「现在还能不能发」，两者都会把输入区置灰、
/// 并在下面给一句**说清是谁、为什么、什么时候恢复**的提示，而不是只让状态行变灰：
///
/// * `offline = true`：连不上后台 → 「当前连不上后台……」+ 怎么恢复；
/// * 否则 `monster_name = Some(名字)`：这只小妖还在回复上一条 → 「{名字} 正回着上一条……」。
///
/// 置灰时函数强制返回 `None`，即使调用方漏判也发不出去。
pub fn chat_compose(
    ui: &mut egui::Ui,
    state: &mut ChatState,
    _chips_qa: &[QaEntry],
    _show_tools: bool,
    offline: bool,
    monster_name: Option<&str>,
) -> Option<ChatAction> {
    let mut action: Option<ChatAction> = None;
    if let Some((topic, sid)) = &state.last_meta {
        let (t, s) = (topic.clone(), sid.clone());
        reply_meta_line(ui, t.as_deref(), s.as_deref());
        ui.add_space(SP1);
    }
    ui.add_space(SP2);
    // 首页输入区只放输入框；快捷语与工具入口收进设置抽屉，避免首页出现「找小妖问问」区块。
    if offline || monster_name.is_some() {
        ui.add_enabled_ui(false, |ui| {
            input_row(ui, state, &mut action);
        });
        // 置灰之后必须说清楚：为什么发不出去、怎么恢复。
        ui.add_space(SP1);
        let hint = if offline {
            // 游客也能看到这句：不提「后台 / 设置里的地址」这类技术词。
            "当前连不上，这句话发不出去。检查一下网络，恢复后会自动继续。"
                .to_string()
        } else {
            format!("{} 正回着上一条，等它说完再问下一句。", monster_name.unwrap_or("小妖"))
        };
        ui.label(RichText::new(hint).size(T_AUX).color(C_GOLD));
        // 置灰状态下点发送也不该产生动作（add_enabled_ui 已经拦了，这里再兜一层）
        action = None;
    } else {
        input_row(ui, state, &mut action);
    }
    action
}

pub fn msg_row(ui: &mut egui::Ui, avatar: Option<&TextureHandle>, msg: &ChatMessage) {
    msg_row_sized(ui, avatar, msg, T_BODY, 24.0);
}

/// 同 [`msg_row`]，正文与行高可指定（游客端大屏正文 18–20px，见评审第 9 项）。
pub fn msg_row_sized(
    ui: &mut egui::Ui,
    avatar: Option<&TextureHandle>,
    msg: &ChatMessage,
    body: f32,
    line_h: f32,
) {
    // 气泡最多占阅读栏的 68%，长句自己折行；上下行距统一 SP3。
    let max_w = (ui.available_width() * 0.68).max(200.0);
    let bubble_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 1.0),
        blur: 6.0,
        spread: 0.0,
        color: Color32::from_black_alpha(10),
    };
    match msg.role {
        Role::Bot => {
            ui.horizontal_top(|ui| {
                // 固定 32×32 头像位，缺图也留白：所有小妖气泡左边缘落在同一条竖线上
                let (r, _) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
                match avatar {
                    Some(tex) => {
                        ui.painter().image(
                            tex.id(),
                            r,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    None => {
                        ui.painter().circle_filled(r.center(), 16.0, C_IMG_BG);
                    }
                }
                ui.add_space(SP2);
                ui.vertical(|ui| {
                    egui::Frame::none()
                        .fill(C_CARD)
                        .rounding(egui::Rounding {
                            nw: R_XS,
                            ne: R_MD,
                            sw: R_MD,
                            se: R_MD,
                        })
                        .stroke(egui::Stroke::new(1.0_f32, C_LINE))
                        .inner_margin(egui::Margin::symmetric(SP3, SP2))
                        .shadow(bubble_shadow)
                        .show(ui, |ui| {
                            ui.set_max_width(max_w);
                            ui.label(
                                RichText::new(&msg.text)
                                    .size(body)
                                    .color(C_INK)
                                    .line_height(Some(line_h)),
                            );
                        });
                    if let Some(tag) = &msg.tag {
                        ui.add_space(SP1);
                        ui.label(RichText::new(tag).size(T_AUX).color(C_GREY));
                    }
                });
            });
        }
        Role::User => {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                egui::Frame::none()
                    .fill(C_TEAL)
                    .rounding(egui::Rounding {
                        nw: R_MD,
                        ne: R_XS,
                        sw: R_MD,
                        se: R_MD,
                    })
                    .inner_margin(egui::Margin::symmetric(SP3, SP2))
                    .shadow(bubble_shadow)
                    .show(ui, |ui| {
                        ui.set_max_width(max_w);
                        ui.label(
                            RichText::new(&msg.text)
                                .size(body)
                                .color(Color32::WHITE)
                                .line_height(Some(line_h)),
                        );
                    });
            });
        }
    }
    ui.add_space(SP3);
}

/// 气泡上方的说话人标签（人工客服坐席等场景在气泡外单独标人）。
pub fn msg_label(ui: &mut egui::Ui, who: &str, mine: bool) {
    let align = if mine {
        egui::Align::RIGHT
    } else {
        egui::Align::LEFT
    };
    ui.with_layout(egui::Layout::top_down(align), |ui| {
        ui.set_max_width(ui.available_width() * 0.68);
        ui.label(RichText::new(who).size(11.0).color(C_GREY));
    });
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
    let bottom_h = if state.suggestions.is_empty() {
        116.0
    } else {
        152.0
    };
    chat_history(ui, id_salt, state, avatar, thinking, bottom_h);
    chat_compose(ui, state, chips_qa, show_tools, false, None)
}

/// 推荐 chips + 快捷 chips 两行。
#[allow(dead_code)]
fn chip_rows(
    ui: &mut egui::Ui,
    state: &ChatState,
    chips_qa: &[QaEntry],
    show_tools: bool,
    action: &mut Option<ChatAction>,
) {
    if !state.suggestions.is_empty() {
        let suggestions = state.suggestions.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("试试问：").size(FS_SUB).color(C_GREY));
            for q in &suggestions {
                if chip(ui, q) {
                    *action = Some(ChatAction::Send(q.clone()));
                }
            }
        });
        ui.add_space(SP2);
    }

    ui.horizontal_wrapped(|ui| {
        for qa in chips_qa.iter().take(6) {
            if chip(ui, &qa.q) {
                *action = Some(ChatAction::Send(qa.q.clone()));
            }
        }
        if show_tools {
            if ghost_button(ui, "讲个故事").clicked() {
                *action = Some(ChatAction::Story);
            }
            if ghost_button(ui, "三小妖打卡线").clicked() {
                *action = Some(ChatAction::Route);
            }
        }
    });
    ui.add_space(SP2);
}

/// 输入行：回车或点「发送」提交，输入为空不提交。
///
/// 输入框吃掉「一行剩下的全部宽度」，发送按钮固定 `H_CTRL` 高靠右；
/// 窄窗口下输入框最低留 120px，不被裁掉（按钮先让位，不再挤输入框）。
fn input_row(ui: &mut egui::Ui, state: &mut ChatState, action: &mut Option<ChatAction>) {
    let mut submit = false;
    ui.horizontal(|ui| {
        let btn_w = T_BODY * 2.0 + SP4 * 2.0;
        let w = (ui.available_width() - btn_w - SP2).max(120.0);
        let resp = ui.add_sized(
            [w, H_CTRL],
            egui::TextEdit::singleline(&mut state.input)
                .hint_text("输入你的问题…")
                .margin(egui::vec2(SP3, SP2))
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
        *action = Some(ChatAction::Send(state.input.clone()));
    }
}

// ---------------- 游客端新首页：悬浮头像 / 胶囊输入 / 圆形按钮 ----------------

/// 底部输入区：**胶囊形**外框（左右全圆）+ 一圈柔和阴影，右侧圆形的黛青发送键。
///
/// 阴影用的是 `egui::epaint::Shadow`（eframe/egui 0.29 没有 CSS 那种 box-shadow，
/// 阴影是 `Frame::shadow` 交给 `epaint` 在图形后端画的一层模糊圆角矩形）。
/// 置灰逻辑与 [`chat_compose`] 一致：离线 / 正在回复时整条不可用，并在下方给出原因。
pub fn compose_block(
    ui: &mut egui::Ui,
    state: &mut ChatState,
    offline: bool,
    busy: Option<&str>,
) -> Option<ChatAction> {
    let enabled = !offline && busy.is_none();
    let mut action = None;
    let mut submit = false;
    let pill_h = H_CTRL + SP3; // 52：胶囊高度
    // 胶囊：白底 + 1px 细线 + 往下 2px 的 10px 模糊淡影（浮在米色背景上）。
    let frame = egui::Frame::none()
        .fill(if enabled { C_CARD } else { Color32::from_rgb(0xF2, 0xEE, 0xE4) })
        .stroke(egui::Stroke::new(1.0_f32, if enabled { C_LINE } else { C_LINE }))
        .rounding(egui::Rounding::same(pill_h * 0.5))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(0.0, 2.0),
            blur: 10.0,
            spread: 0.0,
            color: Color32::from_black_alpha(if enabled { 26 } else { 10 }),
        })
        .inner_margin(egui::Margin::symmetric(SP4, SP1));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let send_d = pill_h - SP1; // 48：圆形发送键直径
            let w = (ui.available_width() - send_d - SP2).max(80.0);
            let resp = ui.add_enabled_ui(enabled, |ui| {
                ui.add_sized(
                    [w, pill_h - SP1],
                    egui::TextEdit::singleline(&mut state.input)
                        .hint_text(if enabled { "输入你的问题…" } else { "现在发不出去" })
                        .frame(false)
                        .margin(egui::vec2(0.0, 0.0))
                        .font(egui::TextStyle::Body),
                )
            });
            let te = resp.inner;
            if enabled && te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                submit = true;
            }
            if send_circle(ui, enabled, send_d).clicked() && enabled {
                submit = true;
            }
        });
    });
    if submit && !state.input.trim().is_empty() {
        action = Some(ChatAction::Send(state.input.trim().to_string()));
    }
    if !enabled {
        ui.add_space(SP1);
        let hint = if offline {
            "当前连不上，这句话发不出去。检查一下网络，恢复后会自动继续。".to_string()
        } else {
            format!(
                "{} 正回着上一条，等它说完再问下一句。",
                busy.unwrap_or("小妖")
            )
        };
        ui.label(RichText::new(hint).size(T_AUX).color(C_GOLD));
    }
    action
}

/// 圆形发送键：黛青实心圆 + 白色上箭头；不可用时整颗变浅灰。
fn send_circle(ui: &mut egui::Ui, enabled: bool, d: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(d, d), egui::Sense::click());
    let fill = if enabled { C_TEAL } else { Color32::from_rgb(0xDD, 0xD8, 0xCB) };
    let ink = if enabled { Color32::WHITE } else { C_GREY };
    ui.painter().circle_filled(rect.center(), d * 0.5, fill);
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .circle_stroke(rect.center(), d * 0.5, egui::Stroke::new(2.0_f32, C_TEAL_SOFT));
    }
    // 上箭头（两条线 + 箭头），不依赖字体里有没有箭头字符。
    let c = rect.center();
    let s = d * 0.22;
    let stroke = egui::Stroke::new(2.0_f32, ink);
    ui.painter().line_segment([egui::pos2(c.x, c.y + s), egui::pos2(c.x, c.y - s)], stroke);
    ui.painter().line_segment(
        [egui::pos2(c.x - s * 0.7, c.y - s * 0.3), egui::pos2(c.x, c.y - s)],
        stroke,
    );
    ui.painter().line_segment(
        [egui::pos2(c.x + s * 0.7, c.y - s * 0.3), egui::pos2(c.x, c.y - s)],
        stroke,
    );
    resp
}

/// 圆形小按钮的种类（左上设置 / 右上退出全屏）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CircleIcon {
    /// 三道横杠（设置）
    Bars,
    /// 四角箭头（全屏 / 退出全屏）
    Fullscreen,
    /// 门 + 箭头（退出）
    Exit,
}

/// 圆形小按钮：白底圆 + 细线 + 淡影，悬停/激活时填黛青。返回是否被点。
pub fn circle_button(ui: &mut egui::Ui, kind: CircleIcon, active: bool, d: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(d, d), egui::Sense::click());
    let hovered = resp.hovered();
    let on = active || hovered;
    let fill = if on { C_TEAL } else { C_CARD };
    let ink = if on { Color32::WHITE } else { C_TEAL };
    let r = d * 0.5;
    // 阴影：圆形按钮下面一层很淡的圆，做「浮起来」的视觉。
    ui.painter()
        .circle_filled(rect.center() + egui::vec2(0.0, 1.5), r, Color32::from_black_alpha(18));
    ui.painter()
        .circle(rect.center(), r, fill, egui::Stroke::new(1.0_f32, C_LINE));
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let c = rect.center();
    let stroke = egui::Stroke::new(1.6_f32, ink);
    match kind {
        CircleIcon::Bars => {
            for k in 0..3 {
                let y = c.y - SP2 * 0.6 + k as f32 * SP2 * 0.6;
                ui.painter()
                    .line_segment([egui::pos2(c.x - SP3 * 0.5, y), egui::pos2(c.x + SP3 * 0.5, y)], stroke);
            }
        }
        CircleIcon::Fullscreen => {
            let s = SP3 * 0.55;
            for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let corner = egui::pos2(c.x + sx * s, c.y + sy * s);
                ui.painter().line_segment(
                    [corner, egui::pos2(corner.x - sx * s * 0.7, corner.y)],
                    stroke,
                );
                ui.painter().line_segment(
                    [corner, egui::pos2(corner.x, corner.y - sy * s * 0.7)],
                    stroke,
                );
            }
        }
        CircleIcon::Exit => {
            // 门框（左侧竖线 + 上下短横）+ 向外的箭头。
            let x0 = c.x - SP3 * 0.6;
            ui.painter()
                .line_segment([egui::pos2(x0, c.y - SP3 * 0.7), egui::pos2(x0, c.y + SP3 * 0.7)], stroke);
            ui.painter().line_segment(
                [egui::pos2(x0, c.y - SP3 * 0.7), egui::pos2(x0 + SP2 * 0.6, c.y - SP3 * 0.7)],
                stroke,
            );
            ui.painter().line_segment(
                [egui::pos2(x0, c.y + SP3 * 0.7), egui::pos2(x0 + SP2 * 0.6, c.y + SP3 * 0.7)],
                stroke,
            );
            ui.painter().line_segment(
                [egui::pos2(x0 + SP1, c.y), egui::pos2(c.x + SP3 * 0.7, c.y)],
                stroke,
            );
            ui.painter().line_segment(
                [egui::pos2(c.x + SP3 * 0.7 - SP1, c.y - SP1), egui::pos2(c.x + SP3 * 0.7, c.y)],
                stroke,
            );
            ui.painter().line_segment(
                [egui::pos2(c.x + SP3 * 0.7 - SP1, c.y + SP1), egui::pos2(c.x + SP3 * 0.7, c.y)],
                stroke,
            );
        }
    }
    resp
}

/// 顶部悬浮的圆形头像（Muse 那种「一小团浮在页面上」的头像窗口），
/// 右侧跟名字 + 状态小字。返回这一团的宽度。
///
/// 和 [`avatar_header`] 的区别：那个是通栏身份行（占满宽度、左对齐、底下一道线）；
/// 这个是**一块浮起来的圆**，宽高各自固定，外面用 `Area` 摆在屏幕顶部中间，
/// 不占正文宽度、也不是一条「栏」。
pub fn floating_avatar(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    presence: Presence,
    d: f32,
) -> f32 {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(d, d), egui::Sense::hover());
    let c = rect.center();
    let r = d * 0.5;
    // 浮起来的影子：头像下面再画一个略大的半透明圆。
    ui.painter()
        .circle_filled(c + egui::vec2(0.0, 2.0), r + 1.0, Color32::from_black_alpha(20));
    ui.painter().circle_filled(c, r, C_IMG_BG);
    if let Some(t) = assets.avatar(monster.id) {
        circle_image(ui.painter(), t, c, r - 1.0);
    } else {
        ui.painter().text(
            c,
            egui::Align2::CENTER_CENTER,
            monster.name.chars().next().unwrap_or('妖'),
            egui::FontId::new(d * 0.45, egui::FontFamily::Proportional),
            C_TEAL,
        );
    }
    ui.painter().circle_stroke(
        c,
        r,
        egui::Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(C_GOLD.r(), C_GOLD.g(), C_GOLD.b(), 190)),
    );

    // 名字 + 状态紧贴头像右侧，整体垂直居中。
    let text_x = rect.right() + SP3;
    let name_font = egui::FontId::new(T_BODY, egui::FontFamily::Proportional);
    let name = line_that_fits(ui, &monster.name, name_font.clone(), 200.0);
    let name_w = ui
        .ctx()
        .fonts(|f| f.layout_no_wrap(name.clone(), name_font.clone(), C_TEAL).size().x);
    ui.painter()
        .text(egui::pos2(text_x, c.y - SP3 * 0.45), egui::Align2::LEFT_CENTER, name, name_font, C_TEAL);
    let status_font = egui::FontId::new(T_AUX, egui::FontFamily::Proportional);
    ui.painter().text(
        egui::pos2(text_x, c.y + SP3 * 0.85),
        egui::Align2::LEFT_CENTER,
        presence.text(),
        status_font,
        presence.color(),
    );
    d + SP3 + name_w.max(48.0)
}

/// 顶栏悬浮头像的**动画版**：和 [`floating_avatar`] 同一块圆形位置，
/// 但「回复中且开了动画」或「刚切换小妖」时铺动画帧，否则铺静态立绘。
///
/// 与 [`avatar_stage2`] 的区别：那个是占满正文宽度的头像台（圆径固定 76、
/// 下方还有名字/状态/角标），这个是顶部的**一小团浮窗**（圆径由调用方给，
/// 名字与状态在右边）。动画帧同样走圆形网格裁切，不会出现方角。
pub fn floating_avatar_animated(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    presence: Presence,
    busy: bool,
    anim_on: bool,
    switch_t: f64,
    d: f32,
) -> f32 {
    let time = ui.input(|i| i.time);
    let switching = switch_t >= 0.0 && time - switch_t < 0.45;
    let animating = (busy && anim_on) || switching;
    // 动画 60ms 一帧；待机时只做轻微浮动，90ms 足够。
    ui.ctx()
        .request_repaint_after(Duration::from_millis(if animating { 60 } else { 90 }));
    let tex = if animating {
        assets.frame(monster.id, time, ANIM_FPS)
    } else {
        assets.avatar(monster.id)
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(d, d), egui::Sense::hover());
    let c = rect.center();
    let r = d * 0.5;
    // 浮起来的影子 + 圆底 + 圆形裁切的立绘/动画帧 + 金色描边。
    ui.painter()
        .circle_filled(c + egui::vec2(0.0, 2.0), r + 1.0, Color32::from_black_alpha(20));
    ui.painter().circle_filled(c, r, C_IMG_BG);
    let fade = if switching {
        ((time - switch_t) / 0.45).clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    let tint = Color32::from_white_alpha((fade * 255.0) as u8);
    match tex {
        Some(t) => {
            // 画面按圆径的 1.6 倍铺（与 avatar_stage2 同一口径），人物不会被圆切掉。
            let art = r * 2.0 * 1.6;
            let img_rect = egui::Rect::from_center_size(c, egui::vec2(art, art));
            avatar_in_circle(ui.painter(), t.id(), img_rect, c, r - 0.5, tint);
        }
        None => {
            ui.painter().text(
                c,
                egui::Align2::CENTER_CENTER,
                monster.name.chars().next().unwrap_or('妖'),
                egui::FontId::new(d * 0.45, egui::FontFamily::Proportional),
                C_TEAL,
            );
        }
    }
    ui.painter().circle_stroke(
        c,
        r,
        egui::Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(C_GOLD.r(), C_GOLD.g(), C_GOLD.b(), 190)),
    );

    let text_x = rect.right() + SP3;
    let name_font = egui::FontId::new(T_BODY, egui::FontFamily::Proportional);
    let name = line_that_fits(ui, &monster.name, name_font.clone(), 200.0);
    let name_w = ui
        .ctx()
        .fonts(|f| f.layout_no_wrap(name.clone(), name_font.clone(), C_TEAL).size().x);
    ui.painter()
        .text(egui::pos2(text_x, c.y - SP3 * 0.45), egui::Align2::LEFT_CENTER, name, name_font, C_TEAL);
    ui.painter().text(
        egui::pos2(text_x, c.y + SP3 * 0.85),
        egui::Align2::LEFT_CENTER,
        presence.text(),
        egui::FontId::new(T_AUX, egui::FontFamily::Proportional),
        presence.color(),
    );
    d + SP3 + name_w.max(48.0)
}

/// 左侧抽屉的外框（设置从左上圆形按钮滑出）：白底 + 右侧投影。
pub fn drawer_frame_left() -> egui::Frame {
    egui::Frame::none()
        .fill(C_CARD)
        .stroke(egui::Stroke::new(1.0_f32, C_LINE))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(SP1, 0.0),
            blur: 24.0,
            spread: 0.0,
            color: Color32::from_black_alpha(40),
        })
        .inner_margin(egui::Margin::symmetric(SP4, SP4))
}

// ---------------- 首页信息架构（访客端重构） ----------------
//
// 首页只放两样：对话区（顶部头像台 + 消息流 + 输入框）和左侧对话历史。
// 「选择小妖」「找小妖问问」全部挪进右下角齿轮打开的侧边抽屉（见 visitor/src/main.rs）。

/// 把一张立绘圆形裁进 `c/r` 里（设置抽屉的小妖头像用）。
pub fn circle_image(painter: &egui::Painter, tex: &TextureHandle, c: egui::Pos2, r: f32) {
    avatar_in_circle(
        painter,
        tex.id(),
        egui::Rect::from_center_size(c, egui::vec2(r * 2.0, r * 2.0)),
        c,
        r - 0.5,
        Color32::WHITE,
    );
}

/// 对局状态：在线 / 回复中 / 离开。只用黛青与灰，不做闪烁。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Online,
    Replying,
    Away,
}

impl Presence {
    pub fn text(self) -> &'static str {
        match self {
            Presence::Online => "在线",
            Presence::Replying => "回复中…",
            Presence::Away => "离开",
        }
    }
    pub fn color(self) -> Color32 {
        match self {
            Presence::Online | Presence::Replying => C_TEAL,
            Presence::Away => C_GREY,
        }
    }
}

/// 首页空态：还没开始聊时，只在正文列里给一句引导。
///
/// 首页只留三块（身份行 / 消息流 / 输入框），所以这里**不放**按钮式入口：
/// 「选小妖」在设置抽屉的「小妖」组，「问一问」在设置抽屉的「找小妖问问」组，
/// 空态再放一遍就是重复入口。不放大立绘（顶部身份行已经有大头像）。
/// 返回 `Option<String>` 只为兼容调用方签名，恒为 `None`。
pub fn empty_state(
    ui: &mut egui::Ui,
    _assets: &Assets,
    monster: &Monster,
    _presence: Presence,
    _questions: &[String],
) -> Option<String> {
    empty_state_scaled(ui, monster, 1.0)
}

/// 空态（可放大）：`k = 1.0` 为基准字号；游客端大屏按 1.15 倍排版
/// （评审第 9 项：1600×1000 下正文 18–20px、内容区垂直居中偏上），
/// 同时画「三小妖打卡路线」小图（评审第 15 项）。
pub fn empty_state_scaled(ui: &mut egui::Ui, monster: &Monster, k: f32) -> Option<String> {
    // 首页只留三块：中间空态不放任何按钮/入口。
    // 「选小妖 / 问一问」都在右下角设置抽屉里，这里只在空态给一句提示，
    // 不重复造入口。
    let block_h = (SP7 + H_CTRL * 2.0 + route_height(k)) * k;
    let top = ((ui.available_height() - block_h) * 0.34).max(SP4);
    ui.add_space(top);
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new(format!("我是{}，{}的活儿归我。", monster.name, monster.role))
                .size(T_BODY * k)
                .color(C_INK),
        );
        ui.add_space(SP2);
        ui.label(
            RichText::new("想聊什么，点下面任意一句就行。")
                .size(T_AUX * k)
                .color(C_GREY),
        );
        ui.add_space(SP5 * k);
        route_map(ui, k);
    });
    None
}

fn route_height(k: f32) -> f32 {
    // 圆点 14 + 街名标签 20 + 上下留白
    (SP7 + 26.0) * k
}

/// 「三小妖打卡路线」：钟楼底街 → 县学街 → 蛟池塘街。
///
/// 纯界面示意，不引入地图与图片素材：一条细线串三个站点，
/// 站点用黛青圆点、街名用三级小字，和正文不在一个视觉层级。
fn route_map(ui: &mut egui::Ui, k: f32) {
    let stops = ["钟楼底街", "县学街", "蛟池塘街"];
    let w = (PAGE_MAX * 0.72)
        .min(ui.available_width() - SP4 * 2.0)
        .max(220.0);
    let h = route_height(k) - SP2 * k;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    let pad = SP5 * k;
    let line_y = rect.top() + 10.0 * k;
    let left = rect.left() + pad;
    let right = rect.right() - pad;
    let painter = ui.painter();
    // 主干线
    painter.line_segment(
        [egui::pos2(left, line_y), egui::pos2(right, line_y)],
        egui::Stroke::new(1.5_f32, C_LINE),
    );
    for (i, name) in stops.iter().enumerate() {
        let x = left + (right - left) * (i as f32 / (stops.len() - 1) as f32);
        let c = egui::pos2(x, line_y);
        painter.circle_filled(c, 6.0 * k, C_CARD);
        painter.circle_stroke(c, 6.0 * k, egui::Stroke::new(1.5_f32, C_TEAL));
        painter.circle_filled(c, 2.5 * k, C_GOLD);
        let galley = painter.layout_no_wrap(
            name.to_string(),
            egui::FontId::new(T_AUX * k, egui::FontFamily::Proportional),
            C_GREY,
        );
        let gx = (x - galley.size().x * 0.5).clamp(rect.left(), rect.right() - galley.size().x);
        painter.galley(egui::pos2(gx, line_y + 10.0 * k), galley, C_GREY);
    }
}

/// 历史列表里的一条（由调用方从业务数据投影出来，界面层不再回查业务）。
pub struct HistItem {
    pub id: String,
    pub title: String,
    /// 小妖显示名（用于搜索、筛选和副标题）。
    pub monster_name: String,
    pub date: f64,
    /// 同一条会话里所有消息文本拼起来，给小写模糊搜索用。
    pub haystack: String,
}

impl HistItem {
    pub fn new(id: impl Into<String>, title: impl Into<String>, monster_name: impl Into<String>, date: f64, haystack: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            monster_name: monster_name.into(),
            date,
            haystack: haystack.into(),
        }
    }
}

/// 历史侧栏里「搜索 + 小妖筛选 + 分组列表 + 单条删除」的全部交互状态。
#[derive(Clone, Debug)]
pub struct HistoryUi {
    /// 搜索框内容（边打边筛，模糊匹配标题 / 小妖名 / 消息正文）。
    pub query: String,
    /// 小妖筛选：`None` = 全部；否则是 normalize 后的小妖名。
    pub monster: Option<String>,
    /// 正在等「再点一次」确认删除的会话 id。
    pub confirm: Option<String>,
    /// 本次要删掉的会话 id（调用方执行删除）。
    pub delete: Option<String>,
}

impl Default for HistoryUi {
    fn default() -> Self {
        Self {
            query: String::new(),
            monster: None,
            confirm: None,
            delete: None,
        }
    }
}

/// 会话按日期分组：今天 / 昨天 / 更早。
///
/// 用本地时区的「日历日」比较，不是「距今 24 小时以内」——凌晨一点问的
/// 应该算「昨天」，而不是「几小时前所以是今天」。
pub fn day_bucket(now: f64, then: f64) -> u8 {
    let epoch = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
    let to_date = |secs: f64| -> i64 {
        chrono::DateTime::from_timestamp(secs as i64, 0)
            .map(|dt| {
                let d = dt.with_timezone(&chrono::Local).date_naive();
                (d - epoch).num_days()
            })
            .unwrap_or(0)
    };
    let d = to_date(now) - to_date(then);
    if d <= 0 {
        0 // 今天（未来时间戳也归今天，不让异常数据凭空多出一个分组）
    } else if d == 1 {
        1 // 昨天
    } else {
        2 // 更早
    }
}

pub const DAY_LABELS: [&str; 3] = ["今天", "昨天", "更早"];

/// 三只小妖的显示名：筛选下拉里用固定顺序，不随历史数据变化而抖动。
pub const MONSTER_NAMES: [&str; 3] = ["独角小妖", "白布小妖", "鸭小妖"];

/// 搜索匹配：空查询全过；否则把拼音无关的「子串 + 大小写不敏感」匹配做在
/// 三块拼起来的文本上（标题 / 小妖名 / 消息正文）。
fn history_match(item: &HistItem, query: &str) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let q = query.trim().to_lowercase();
    let mut hay = String::with_capacity(item.haystack.len() + 32);
    hay.push_str(&item.title.to_lowercase());
    hay.push('\n');
    hay.push_str(&item.monster_name.to_lowercase());
    hay.push('\n');
    hay.push_str(&item.haystack.to_lowercase());
    // 允许多个关键字（空格分隔）同时命中：输入「衢州 夜宵」要能缩小到一条。
    q.split_whitespace().all(|word| hay.contains(word))
}

/// `history_panel` 的输出：被点中的会话 + 搜索框的控件 id（键盘焦点锁要用）。
pub struct HistoryOut {
    pub picked: Option<String>,
    pub search_id: Option<egui::Id>,
}

/// 左侧对话历史列表（可折叠）。新对话在上、当前项高亮、点即切换。
///
/// 本轮增强：搜索框（边打边筛）、按小妖筛选、按日期分组、单条删除（二次确认）。
pub fn history_panel(
    ui: &mut egui::Ui,
    state: &mut HistoryUi,
    items: &[HistItem],
    cur: &str,
    now: f64,
) -> HistoryOut {
    let mut out = HistoryOut { picked: None, search_id: None };
    // ── 搜索框 ───────────────────────────────────────────────
    let w = ui.available_width();
    let search = ui.add_sized(
        [w, H_SM + SP1],
        egui::TextEdit::singleline(&mut state.query)
            .hint_text("搜索对话…")
            .margin(egui::vec2(SP2, SP1))
            .font(egui::FontId::new(T_AUX, egui::FontFamily::Proportional)),
    );
    out.search_id = Some(search.id);
    // 边打边筛：每帧直接用 query 过滤，不需要「回车才生效」。
    let _ = search;
    ui.add_space(SP2);

    // ── 小妖筛选：一行小胶囊，选中即筛 ─────────────────────────
    ui.horizontal_wrapped(|ui| {
        let pill = |ui: &mut egui::Ui, label: &str, on: bool| -> bool {
            let galley = ui.painter().layout_no_wrap(
                label.to_owned(),
                egui::FontId::new(T_AUX, egui::FontFamily::Proportional),
                if on { Color32::WHITE } else { C_TEAL },
            );
            let resp = ui.add_sized(
                [galley.size().x + SP3 * 1.6, H_SM],
                egui::Button::new(
                    RichText::new(label)
                        .size(T_AUX)
                        .color(if on { Color32::WHITE } else { C_TEAL }),
                )
                .truncate()
                .fill(if on { C_TEAL } else { C_CARD })
                .stroke(egui::Stroke::new(1.0_f32, C_LINE))
                .rounding(egui::Rounding::same(R_PILL)),
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            resp.clicked()
        };
        if pill(ui, "全部", state.monster.is_none()) {
            state.monster = None;
        }
        for name in MONSTER_NAMES {
            let on = state.monster.as_deref() == Some(name);
            if pill(ui, name, on) {
                state.monster = if on { None } else { Some(name.to_string()) };
            }
        }
    });
    ui.add_space(SP2);

    // ── 过滤 + 分组 ───────────────────────────────────────────
    let mut buckets: [Vec<usize>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for (i, it) in items.iter().enumerate() {
        if let Some(m) = &state.monster {
            if &it.monster_name != m {
                continue;
            }
        }
        if !history_match(it, &state.query) {
            continue;
        }
        buckets[day_bucket(now, it.date) as usize].push(i);
    }

    if buckets.iter().all(|b| b.is_empty()) {
        ui.add_space(SP3);
        ui.label(
            RichText::new(if state.query.trim().is_empty() {
                "还没有对话。"
            } else {
                "没有匹配的对话，换个关键词试试。"
            })
            .size(T_AUX)
            .color(C_GREY),
        );
        return out;
    }

    let mut picked = None;
    let mut delete: Option<String> = None;
    egui::ScrollArea::vertical()
        .id_salt("history-list-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // 标题留给文字的宽度：行左右各 SP3，再给右侧「⋯」菜单留 SP4
            let text_w = (ui.available_width() - SP3 * 2.0 - SP4).max(40.0);
            for (b, idxs) in buckets.iter().enumerate() {
                if idxs.is_empty() {
                    continue;
                }
                // 分组标题：小字 + 一条细分隔线，不占额外高度档位
                ui.add_space(if b == 0 { SP1 } else { SP2 });
                ui.label(
                    RichText::new(format!("{} · {}", DAY_LABELS[b], idxs.len()))
                        .size(T_AUX)
                        .color(C_GREY),
                );
                ui.add_space(SP1);
                for &i in idxs {
                    let it = &items[i];
                    let (p, del) = history_row(
                        ui,
                        it,
                        cur,
                        now,
                        text_w,
                        state.confirm.as_deref() == Some(it.id.as_str()),
                    );
                    if let Some(id) = p {
                        picked = Some(id);
                    }
                    if let Some(id) = del {
                        if state.confirm.as_deref() == Some(id.as_str()) {
                            delete = Some(id.clone());
                            state.confirm = None;
                        } else {
                            state.confirm = Some(id.clone());
                        }
                    }
                }
            }
        });
    if let Some(id) = delete {
        state.delete = Some(id);
    }
    out.picked = picked;
    out
}

/// 一行历史：标题 + 副标题（小妖 · 相对时间）+ 右侧删除按钮。
///
/// 返回 `(被点的会话 id, 删除按钮点到的会话 id)`。
fn history_row(
    ui: &mut egui::Ui,
    it: &HistItem,
    cur: &str,
    now: f64,
    text_w: f32,
    armed: bool,
) -> (Option<String>, Option<String>) {
    let selected = it.id == cur;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), H_ROW), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(rect, R_SM, C_TEAL_SOFT);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
            2.0,
            C_TEAL,
        );
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, R_SM, C_FILL_HOVER);
    }
    let show_del = resp.hovered() || armed || selected;
    // 有删除按钮时标题让出按钮宽度，避免文字压到按钮下面
    let title_w = if show_del { text_w - H_SM } else { text_w };
    let title = line_that_fits(
        ui,
        &it.title,
        egui::FontId::new(T_BODY, egui::FontFamily::Proportional),
        title_w.max(40.0),
    );
    ui.painter().text(
        egui::pos2(rect.left() + SP3, rect.top() + H_ROW * 0.32),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::new(T_BODY, egui::FontFamily::Proportional),
        if selected { C_TEAL } else { C_INK },
    );
    let when = rel_time(now, it.date);
    let sub = line_that_fits(
        ui,
        &format!("{} · {}", it.monster_name, when),
        egui::FontId::new(T_AUX, egui::FontFamily::Proportional),
        text_w,
    );
    ui.painter().text(
        egui::pos2(rect.left() + SP3, rect.top() + H_ROW * 0.70),
        egui::Align2::LEFT_CENTER,
        sub,
        egui::FontId::new(T_AUX, egui::FontFamily::Proportional),
        C_GREY,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // 删除按钮盖在行右端：平时只在悬停/选中时出现，不打扰阅读。
    let mut del_hit = None;
    if show_del {
        let btn = egui::Rect::from_min_size(
            egui::pos2(rect.right() - H_SM - SP1, rect.center().y - H_SM * 0.5),
            egui::vec2(H_SM, H_SM),
        );
        let inner = ui.interact(btn, egui::Id::new(("hist-del", &it.id)), egui::Sense::click());
        let fill = if armed { Color32::from_rgb(0xFB, 0xEE, 0xEB) } else { C_CARD };
        ui.painter().rect(btn, R_SM, fill, egui::Stroke::new(1.0_f32, if armed { C_RED } else { C_LINE }));
        let ink = if armed { C_RED } else { C_GREY };
        let c = btn.center();
        let d = SP1 * 0.75;
        ui.painter().line_segment(
            [egui::pos2(c.x - d, c.y), egui::pos2(c.x + d, c.y)],
            egui::Stroke::new(1.4_f32, ink),
        );
        if inner.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if armed {
            // 二次确认：按钮本身换成「确认」小字，再点一次才真正删除
            ui.painter().text(
                egui::pos2(c.x, rect.top() + H_ROW * 0.5),
                egui::Align2::CENTER_BOTTOM,
                "",
                egui::FontId::new(T_AUX, egui::FontFamily::Proportional),
                C_RED,
            );
            ui.painter().text(
                egui::pos2(c.x, btn.bottom() + SP1),
                egui::Align2::CENTER_TOP,
                "再点删除",
                egui::FontId::new(T_AUX, egui::FontFamily::Proportional),
                C_RED,
            );
        }
        if inner.clicked() {
            del_hit = Some(it.id.clone());
        }
    }

    // 点删除按钮不该同时打开会话：按钮区域吃掉点击（interact 在上层）
    let picked = if resp.clicked() && del_hit.is_none() { Some(it.id.clone()) } else { None };
    ui.add_space(SP1);
    (picked, del_hit)
}

/// 相对时间：刚刚 / 分钟 / 小时 / 天，超过一天就显示具体日期。
pub fn rel_time(now: f64, then: f64) -> String {
    let ago = (now - then).max(0.0);
    if ago < 180.0 {
        "刚刚".to_string()
    } else if ago < 3600.0 {
        format!("{:.0} 分钟前", ago / 60.0)
    } else if ago < 86400.0 {
        format!("{:.0} 小时前", ago / 3600.0)
    } else {
        chrono::DateTime::from_timestamp(then as i64, 0)
            .map(|dt| {
                use chrono::Datelike;
                let d = dt.with_timezone(&chrono::Local);
                format!("{}月{}日", d.month(), d.day())
            })
            .unwrap_or_else(|| format!("{:.0} 天前", ago / 86400.0))
    }
}

/// 会话 id 里带了创建时刻（`sess-<秒>`），解析失败当 0（显示为很久以前）。
/// 界面与业务层共用：历史分组的「今天/昨天/更早」就靠它。
pub fn sess_secs(id: &str) -> f64 {
    // 会话 id 形如 `sess-<秒>` 或 `sess-<秒>-<n>`：取「sess-」后的第一段秒数。
    id.strip_prefix("sess-")
        .unwrap_or(id)
        .split('-')
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// 设置抽屉里的分组标题：分割线 + 一行「序号 + 组名」，不用色块/嵌套卡片。
/// 首个分组不画线（顶栏下面已经有 SP4 留白），避免出现双线。
pub fn setting_group(ui: &mut egui::Ui, title: &str, first: bool) -> egui::Response {
    if first {
        ui.add_space(SP2);
    } else {
        ui.add_space(SP5);
        hline(ui);
    }
    let resp = ui.label(RichText::new(title).size(T_AUX).strong().color(C_GREY));
    ui.add_space(SP2);
    resp
}

/// Tab 焦点循环：给定一份有序的停靠点清单和「当前焦点」，返回下一个。
///
/// 正向 Tab 走到最后一个回到第一个；Shift+Tab 反之。当前焦点不在清单里
/// （例如刚从主区 Tab 进来）时，正向落到第一个、反向落到最后一个。
/// 清单为空返回 None（调用方据此不动焦点）。
pub fn tab_next(stops: &[egui::Id], cur: Option<egui::Id>, shift: bool) -> Option<egui::Id> {
    let n = stops.len();
    if n == 0 {
        return None;
    }
    let idx = cur.and_then(|c| stops.iter().position(|s| *s == c));
    let i = match (idx, shift) {
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
        (None, false) => 0,
        (None, true) => n - 1,
    };
    Some(stops[i])
}

/// 右下角常驻设置按钮（圆形小按钮 + 三横图标），返回是否被点。
pub fn settings_fab(ui: &mut egui::Ui, open: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(FAB, FAB), egui::Sense::click());
    let hovered = resp.hovered();
    let fill = if open || hovered { C_TEAL } else { C_CARD };
    let ink = if open || hovered { Color32::WHITE } else { C_TEAL };
    // 真圆：半径 = 直径一半，不再用圆角方块
    ui.painter().circle(rect.center(), FAB * 0.5, fill, egui::Stroke::new(1.0_f32, C_LINE));
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let cx = rect.center().x;
    for k in 0..3 {
        let y = rect.center().y - SP2 + k as f32 * SP2;
        ui.painter().line_segment(
            [egui::pos2(cx - SP2, y), egui::pos2(cx + SP2, y)],
            egui::Stroke::new(1.6_f32, ink),
        );
    }
    resp.clicked()
}

/// 危险操作按钮：朱砂描边、白底。点一次只置 `armed`（进入「再点一次确认」）。
pub fn danger_button(ui: &mut egui::Ui, text: &str, armed: bool) -> bool {
    danger_button_resp(ui, text, armed).clicked()
}

/// 同上，但把完整 `Response` 交出去（抽屉的 Tab 焦点清单要用它的 id）。
pub fn danger_button_resp(ui: &mut egui::Ui, text: &str, armed: bool) -> egui::Response {
    let label = if armed { format!("{text}？再点一次确认") } else { text.to_string() };
    let resp = ui.add(
        egui::Button::new(RichText::new(label).size(T_AUX).color(C_RED))
            .fill(if armed { Color32::from_rgb(0xFB, 0xEE, 0xEB) } else { C_CARD })
            .stroke(egui::Stroke::new(1.0_f32, C_RED))
            .rounding(egui::Rounding::same(R_SM)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 右侧滑出抽屉的外框：白底、1px 细线、左侧投影（表示压在主页上）。
/// 抽屉里不许再套 `card_frame`——同一屏最多两级边框（页面 / 这里）。
pub fn drawer_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(C_CARD)
        .stroke(egui::Stroke::new(1.0_f32, C_LINE))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(-SP1, 0.0),
            blur: 24.0,
            spread: 0.0,
            color: Color32::from_black_alpha(40),
        })
        .inner_margin(egui::Margin::symmetric(SP4, SP4))
}

/// 抽屉 / 侧栏用的一个分组小标题行（不带线，给二级标题用）。
pub fn group_heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(T_AUX).strong().color(C_GREY));
    ui.add_space(SP2);
}

/// 设置项一行：左标签 + 右侧控件区（同一个 `H_CTRL` 高度，左右边缘对齐）。
pub fn setting_row(ui: &mut egui::Ui, label: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width() * 0.38, H_CTRL),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.label(RichText::new(label).size(T_BODY).color(C_INK));
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            right(ui);
        });
    });
}

/// 居中的阅读栏宽度：宽窗口限宽 `PAGE_MAX`，窄窗口吃满可用宽度。
pub fn content_width(ui: &egui::Ui) -> f32 {
    ui.available_width().min(PAGE_MAX)
}

/// 首页正文列：宽屏居中限宽 `PAGE_MAX`，窄屏吃满。页眉、消息流、输入框都走它，
/// 这样它们的左边缘永远落在同一条竖线上。
pub fn page_column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let w = content_width(ui);
    centered_column(ui, w, add);
}

/// 居中限宽后的一行内容（调用方在里面排版）。宽屏时左右留出对称空白。
pub fn centered_column(ui: &mut egui::Ui, w: f32, add: impl FnOnce(&mut egui::Ui)) {
    let avail = ui.available_width();
    let pad = ((avail - w) * 0.5).max(0.0);
    // 高度必须取「横向布局之前」的父级剩余高度：`ui.horizontal` 内部的子布局
    // 可用高度是无限的，在里面再问 `available_height()` 会得到 0 或者一个
    // 假的大值——滚动区就会长到屏幕顶端，把消息流压成贴着分隔线的一条缝。
    let h = ui.available_height();
    ui.horizontal(|ui| {
        ui.add_space(pad);
        ui.allocate_ui_with_layout(
            egui::vec2(w, h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| add(ui),
        );
        ui.add_space(pad);
    });
}

/// 抽屉打开时的压暗层：把主区整体压到半透明墨色下，抽屉本身浮在上面。
/// 返回被点中的空白（关闭抽屉）。点击穿透被这张全屏交互层吃掉，不会误触主页。
pub fn scrim(ctx: &egui::Context, alpha_t: f32) -> bool {
    let screen = ctx.screen_rect();
    let mut clicked = false;
    egui::Area::new(egui::Id::new("drawer-scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            let a = (alpha_t.clamp(0.0, 1.0) * 64.0) as u8;
            ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(a));
            clicked = resp.clicked();
        });
    clicked
}
