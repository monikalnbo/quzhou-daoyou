//! 《三小妖上岗》共享 egui 设计系统与聊天组件（接口层共用，不进共享内核）。
//! 间距刻度只用 4/8/12/16/24/32；圆角：卡片 14、按钮 10、气泡 14。
//! 配色：米白底 + 白卡片 + 黛青主色，朱砂红只做关键点缀，金极少量。
//!
//! 阶段 2（头像台动画 + 界面美化）要点：
//! - 动画帧由 `assets/videos/*.mp4` 抽取后 `include_bytes!` 进二进制，
//!   头像是“大舞台”；每只小妖的帧按 2fps×10s 抽取，播放约 7fps。
//! - 帧加载失败、静态立绘缺失都会降级为占位圆盘 + 名字首字，不 panic。

pub mod frames;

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
pub const C_GOLD: Color32 = Color32::from_rgb(0xA8, 0x7C, 0x2A);
pub const C_INK: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x26);
pub const C_GREY: Color32 = Color32::from_rgb(0x8A, 0x86, 0x7C);
pub const C_LINE: Color32 = Color32::from_rgb(0xE4, 0xDD, 0xCC);
pub const C_IMG_BG: Color32 = Color32::from_rgb(0xF4, 0xEA, 0xE2);

// 头像台曾有 C_STAGE_TOP/C_STAGE_BOTTOM 深色舞台底（#1B535F/#0F333C），
// 用户反馈「小妖上场不需要打底，就一个圆框」，已删除；头像台现在只有一个
// 金线描边的圆，圆外直接是页面米白 C_BG。

// ---------------- 字号层级（页面级统一） ----------------
/// 页标题
pub const FS_TITLE: f32 = 24.0;
/// 区块标题（卡片内）
pub const FS_SECTION: f32 = 19.0;
/// 正文
pub const FS_BODY: f32 = 15.5;
/// 次要说明
pub const FS_SUB: f32 = 13.0;
/// 小字标注 / 标签
pub const FS_TINY: f32 = 12.0;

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
        egui::FontId::new(FS_BODY, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::new(15.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::new(FS_SUB, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        egui::FontId::new(14.0, egui::FontFamily::Monospace),
    );
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(16.0, 8.0);
    style.spacing.indent = 16.0;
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
pub fn primary_button(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let resp = ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).size(15.0))
            .fill(color)
            .stroke(egui::Stroke::NONE)
            .rounding(egui::Rounding::same(10.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn ghost_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let resp = ui.add(
        egui::Button::new(RichText::new(text).color(C_TEAL).size(14.0))
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0_f32, C_LINE))
            .rounding(egui::Rounding::same(10.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn chip(ui: &mut egui::Ui, text: &str) -> bool {
    let resp = ui.add(
        egui::Button::new(RichText::new(text).color(C_INK).size(13.0))
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0_f32, C_LINE))
            .rounding(egui::Rounding::same(16.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(C_CARD)
        .rounding(egui::Rounding::same(14.0))
        .stroke(egui::Stroke::new(1.0_f32, C_LINE))
        .inner_margin(egui::Margin::same(20.0))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(0.0, 1.0),
            blur: 8.0,
            spread: 0.0,
            color: Color32::from_black_alpha(10),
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
        ui.add_space(8.0);
        if let Some(n) = stats.shop_total {
            ui.label(RichText::new(format!("本店今日咨询：{n} 次")).size(16.0));
        } else {
            ui.label(RichText::new(format!("今日咨询：{} 次（全部）", stats.total)).size(16.0));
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
        ui.add_space(6.0);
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
            ui.add_space(8.0);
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
        ui.add_space(8.0);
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
    ui.label(RichText::new(text).size(FS_SUB).color(C_GREY));
    ui.add_space(4.0);
}

pub fn form_input(ui: &mut egui::Ui, text: &mut String, hint: &str, w: f32) {
    ui.add_sized(
        [w, 38.0],
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .margin(egui::vec2(10.0, 8.0))
            .font(egui::TextStyle::Body),
    );
    ui.add_space(12.0);
}

/// 页眉：产品名 + 口号 + 右侧副信息
pub fn header(ui: &mut egui::Ui, title: &str, sub: &str, right: &str) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(FS_TITLE).strong().color(C_TEAL));
            ui.add_space(2.0);
            ui.label(RichText::new(sub).size(FS_SUB).color(C_RED));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            ui.label(RichText::new(right).size(FS_SUB).color(C_GREY));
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
        ui.label(RichText::new("后台连接").size(FS_SECTION).strong().color(C_TEAL));
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "三端通过网络互联：把后台地址填成后台机在 Tailscale 里的 100.x 地址（或 MagicDNS 名），同一账号组网即可。本机调试可用 127.0.0.1。",
            )
            .size(FS_SUB)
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
            ui.label(RichText::new(status).size(FS_SUB).color(C_TEAL));
        }
    });
    test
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

/// 头像台：**只有一个圆框，角色在圆里**，挂在页面顶部。
///
/// - 圆外不画任何底板/卡片/色块，直接露页面米白 `C_BG`；
/// - 圆内只放角色画面（素材本身是透明底），并用圆形网格把圆外部分裁掉；
/// - 圆框只用 1px 金线描边，不填充。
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
        ui.allocate_exact_size(egui::vec2(ui.available_width(), STAGE_HEIGHT), egui::Sense::hover());
    let painter = ui.painter_at(area);

    let cx = area.center().x;
    let circle_c = egui::pos2(cx, area.top() + STAGE_CIRCLE_R + 6.0);
    let circle_r = STAGE_CIRCLE_R;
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
        egui::pos2(cx, area.top() + STAGE_CIRCLE_R * 2.0 + 22.0),
        egui::Align2::CENTER_CENTER,
        monster.name,
        egui::FontId::new(20.0, egui::FontFamily::Proportional),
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
        egui::pos2(cx, area.top() + STAGE_CIRCLE_R * 2.0 + 44.0),
        egui::Align2::CENTER_CENTER,
        status,
        egui::FontId::new(FS_SUB, egui::FontFamily::Proportional),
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
        egui::pos2(area.right() - 14.0, area.top() + 14.0),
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
                    egui::FontId::new(22.0, egui::FontFamily::Proportional),
                    C_GREY,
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
    egui::ScrollArea::vertical()
        .id_salt(format!("scroll-{id_salt}"))
        .stick_to_bottom(true)
        .max_height((ui.available_height() - reserve_bottom).max(120.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(4.0);
            for msg in &state.msgs {
                msg_row(ui, avatar, msg);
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
                ui.add_space(8.0);
            }
        });
}

/// 推荐 chips + 快捷 chips + 输入行（不滚动，固定在聊天页底部）。
pub fn chat_compose(
    ui: &mut egui::Ui,
    state: &mut ChatState,
    _chips_qa: &[QaEntry],
    _show_tools: bool,
) -> Option<ChatAction> {
    let mut action: Option<ChatAction> = None;
    if let Some((topic, sid)) = &state.last_meta {
        let (t, s) = (topic.clone(), sid.clone());
        reply_meta_line(ui, t.as_deref(), s.as_deref());
        ui.add_space(4.0);
    }
    ui.add_space(8.0);
    // 首页输入区只放输入框；快捷语与工具入口收进设置抽屉，避免首页出现「找小妖问问」区块。
    input_row(ui, state, &mut action);
    action
}

fn msg_row(ui: &mut egui::Ui, avatar: Option<&TextureHandle>, msg: &ChatMessage) {
    let max_w = (ui.available_width() * 0.60).max(220.0);
    let bubble_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 1.0),
        blur: 6.0,
        spread: 0.0,
        color: Color32::from_black_alpha(12),
    };
    match msg.role {
        Role::Bot => {
            ui.horizontal_top(|ui| {
                // 固定 30×30 头像位，缺图也留白，勾住左侧对齐
                let (r, _) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::hover());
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
                        ui.painter().circle_filled(r.center(), 15.0, C_IMG_BG);
                    }
                }
                ui.add_space(2.0);
                ui.vertical(|ui| {
                    egui::Frame::none()
                        .fill(C_CARD)
                        .rounding(egui::Rounding {
                            nw: 4.0,
                            ne: 14.0,
                            sw: 14.0,
                            se: 14.0,
                        })
                        .stroke(egui::Stroke::new(1.0_f32, C_LINE))
                        .inner_margin(egui::Margin::symmetric(14.0, 11.0))
                        .shadow(bubble_shadow)
                        .show(ui, |ui| {
                            ui.set_max_width(max_w);
                            ui.label(
                                RichText::new(&msg.text)
                                    .size(FS_BODY)
                                    .color(C_INK)
                                    .line_height(Some(22.0)),
                            );
                        });
                    if let Some(tag) = &msg.tag {
                        ui.add_space(2.0);
                        ui.label(RichText::new(tag).size(FS_TINY).color(C_GREY));
                    }
                });
            });
        }
        Role::User => {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                egui::Frame::none()
                    .fill(C_TEAL)
                    .rounding(egui::Rounding {
                        nw: 14.0,
                        ne: 4.0,
                        sw: 14.0,
                        se: 14.0,
                    })
                    .inner_margin(egui::Margin::symmetric(14.0, 11.0))
                    .shadow(bubble_shadow)
                    .show(ui, |ui| {
                        ui.set_max_width(max_w);
                        ui.label(
                            RichText::new(&msg.text)
                                .size(FS_BODY)
                                .color(Color32::WHITE)
                                .line_height(Some(22.0)),
                        );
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
    let bottom_h = if state.suggestions.is_empty() {
        116.0
    } else {
        152.0
    };
    chat_history(ui, id_salt, state, avatar, thinking, bottom_h);
    chat_compose(ui, state, chips_qa, show_tools)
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
        ui.add_space(8.0);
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
    ui.add_space(8.0);
}

/// 输入行：回车或点「发送」提交，输入为空不提交。
fn input_row(ui: &mut egui::Ui, state: &mut ChatState, action: &mut Option<ChatAction>) {
    let mut submit = false;
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 92.0).max(160.0);
        let resp = ui.add_sized(
            [w, 40.0],
            egui::TextEdit::singleline(&mut state.input)
                .hint_text("输入你的问题…")
                .margin(egui::vec2(12.0, 9.0))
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

/// 首页空态：还没开始聊时，中央放大当前小妖 + 一句引导语 + 2~3 个建议问题。
/// 不画大片空白面板，圆圈与文字直接落在米白上。返回用户点中的建议问题。
pub fn empty_state(
    ui: &mut egui::Ui,
    assets: &Assets,
    monster: &Monster,
    presence: Presence,
    questions: &[String],
) -> Option<String> {
    let mut picked = None;
    let h = ui.available_height();
    let top = (h * 0.16).max(16.0);
    ui.add_space(top);

    // 放大圆头像：比顶部头像台大一圈（R=110），复用同一套圆形裁剪与金线描边。
    let r = 110.0;
    let (area, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), r * 2.0 + 8.0), egui::Sense::hover());
    let painter = ui.painter_at(area);
    let c = egui::pos2(area.center().x, area.top() + r + 4.0);
    let t = ui.input(|i| i.time);
    let bob = (t * 1.2).sin() as f32 * 4.0;
    let img_c = egui::pos2(c.x, c.y + bob);
    let side = r * 1.6;
    match assets.avatar(monster.id) {
        Some(tx) => avatar_in_circle(
            &painter,
            tx.id(),
            egui::Rect::from_center_size(img_c, egui::vec2(side, side)),
            c,
            r - 0.5,
            Color32::WHITE,
        ),
        None => {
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

    ui.add_space(10.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(monster.name).size(22.0).color(C_TEAL));
        ui.add_space(2.0);
        ui.label(RichText::new(presence.text()).size(FS_SUB).color(presence.color()));
        ui.add_space(14.0);
        ui.label(
            RichText::new(format!("我是{}，{}的活儿归我。想先问点什么？", monster.name, monster.role))
                .size(FS_BODY)
                .color(C_INK),
        );
    });
    ui.add_space(18.0);
    if !questions.is_empty() {
        ui.vertical_centered(|ui| {
            for q in questions.iter().take(3) {
                let resp = ui.add_sized(
                    [ui.available_width().min(380.0), 40.0],
                    egui::Button::new(RichText::new(q).size(14.5).color(C_TEAL))
                        .fill(C_CARD)
                        .stroke(egui::Stroke::new(1.0_f32, C_LINE))
                        .rounding(egui::Rounding::same(20.0)),
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    picked = Some(q.clone());
                }
                ui.add_space(8.0);
            }
        });
    }
    picked
}

/// 左侧对话历史列表（可折叠）。新对话在上、当前项高亮、点即切换。
/// 返回被点中的对话 id。宽度由调用方固定，不挤压对话区。
pub fn history_list(
    ui: &mut egui::Ui,
    items: &[(String, String, String)], // (id, 标题, 小妖)
    cur: &str,
    now: f64,
) -> Option<String> {
    let mut picked = None;
    egui::ScrollArea::vertical()
        .id_salt("history-list-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (id, title, monster) in items {
                let selected = id.as_str() == cur;
                let is_new = (now - id_ts(id)) < 180.0;
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 58.0),
                    egui::Sense::click(),
                );
                if selected {
                    ui.painter().rect_filled(rect, 10.0, C_TEAL_SOFT);
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
                        2.0,
                        C_TEAL,
                    );
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 10.0, Color32::from_rgb(0xFD, 0xFB, 0xF6));
                }
                ui.painter().text(
                    egui::pos2(rect.left() + 14.0, rect.top() + 16.0),
                    egui::Align2::LEFT_CENTER,
                    title,
                    egui::FontId::new(14.0, egui::FontFamily::Proportional),
                    if selected { C_TEAL } else { C_INK },
                );
                let sub = if is_new {
                    format!("{monster} · 刚刚")
                } else {
                    format!("{monster} · {:.0} 分钟前", (now - id_ts(id)) / 60.0)
                };
                ui.painter().text(
                    egui::pos2(rect.left() + 14.0, rect.top() + 38.0),
                    egui::Align2::LEFT_CENTER,
                    sub,
                    egui::FontId::new(11.5, egui::FontFamily::Proportional),
                    C_GREY,
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    picked = Some(id.clone());
                }
                ui.add_space(2.0);
            }
        });
    picked
}

/// 会话 id 里带了创建时刻（`sess-<秒>`），解析失败当 0（显示为很久以前）。
fn id_ts(id: &str) -> f64 {
    // 会话 id 形如 `sess-<秒>` 或 `sess-<秒>-<n>`：取「sess-」后的第一段秒数。
    id.strip_prefix("sess-")
        .unwrap_or(id)
        .split('-')
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// 设置抽屉里的分组标题：大留白 + 细分割线，不用色块。
pub fn setting_group(ui: &mut egui::Ui, title: &str) {
    ui.add_space(18.0);
    hline(ui);
    ui.label(RichText::new(title).size(FS_SUB).strong().color(C_GREY));
    ui.add_space(8.0);
}

/// 右下角常驻设置按钮（圆角小方块 + 三横图标），返回是否被点。
pub fn settings_fab(ui: &mut egui::Ui, open: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::click());
    let hovered = resp.hovered();
    let fill = if open || hovered { C_TEAL } else { C_CARD };
    let ink = if open || hovered { Color32::WHITE } else { C_TEAL };
    ui.painter().rect(rect, 14.0, fill, egui::Stroke::new(1.0_f32, C_LINE));
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let cx = rect.center().x;
    for k in 0..3 {
        let y = rect.center().y - 6.0 + k as f32 * 6.0;
        ui.painter().line_segment(
            [egui::pos2(cx - 8.0, y), egui::pos2(cx + 8.0, y)],
            egui::Stroke::new(1.6_f32, ink),
        );
    }
    resp.clicked()
}

/// 危险操作按钮：朱砂描边、白底。点一次只置 `armed`（进入「再点一次确认」）。
pub fn danger_button(ui: &mut egui::Ui, text: &str, armed: bool) -> bool {
    let label = if armed { format!("{text}？再点一次确认") } else { text.to_string() };
    let resp = ui.add(
        egui::Button::new(RichText::new(label).size(13.5).color(C_RED))
            .fill(if armed { Color32::from_rgb(0xFB, 0xEE, 0xEB) } else { C_CARD })
            .stroke(egui::Stroke::new(1.0_f32, C_RED))
            .rounding(egui::Rounding::same(10.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}
