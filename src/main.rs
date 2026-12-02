// 《三小妖上岗》独立桌面版
// 原生 GUI（eframe/egui）+ sled 嵌入式 NoSQL + OpenAI 兼容协议 AI 接入。
// 单文件产品：知识库、字体、角色图全部内嵌进二进制；
// 运行时数据（知识库副本/聊天记录/商家配置/设置）存可执行文件同目录的 sanguai_db/。

mod frames;

use eframe::egui;
use egui::{Color32, RichText, TextureHandle};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

// ---------------- 内嵌素材 ----------------
static FONT_BYTES: &[u8] = include_bytes!("../assets/font.otf");
static KB_BYTES: &[u8] = include_bytes!("../assets/kb.json");
static IMG_DUJIAO: &[u8] = include_bytes!("../assets/dujiao.png");
static IMG_BAIBU: &[u8] = include_bytes!("../assets/baibu.png");
static IMG_YAGUAI: &[u8] = include_bytes!("../assets/yaguai.png");
static IMG_GROUP: &[u8] = include_bytes!("../assets/group.png");

// ---------------- 数据结构 ----------------
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Qa {
    k: Vec<String>,
    q: String,
    a: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Story {
    monster: String,
    title: String,
    text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Shop {
    id: String,
    name: String,
    monster: String,
    #[serde(rename = "type")]
    typ: String,
    qa: Vec<Qa>,
}

#[derive(Deserialize)]
struct KbSeed {
    visitor: Vec<Qa>,
    stories: Vec<Story>,
    shops: Vec<Shop>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Settings {
    base_url: String,
    api_key: String,
    model: String,
    ai_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: String::new(),
            model: "gpt-4o-mini".to_string(),
            ai_enabled: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
enum Role {
    User,
    Bot,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Msg {
    role: Role,
    text: String,
    #[serde(default)]
    tag: Option<String>, // "AI增强" / "本地知识库" / "打卡线" / "故事"
}

// ---------------- 小妖人设 ----------------
struct Monster {
    id: &'static str,
    name: &'static str,
    role: &'static str,
    prefixes: &'static [&'static str],
    suffixes: &'static [&'static str],
    fallback: &'static str,
    system: &'static str,
}

fn monsters() -> Vec<Monster> {
    vec![
        Monster {
            id: "dujiao",
            name: "独角小妖",
            role: "导览讲解",
            prefixes: &["本小妖答你：", "且听本小妖说——", "钟楼钟响，本小妖答："],
            suffixes: &["分毫不差，放心走。", "记好了。"],
            fallback: "这个问题，超出本小妖四百年的见识了。本小妖不编——你换个问法，或者问问下面这几个，本小妖张口就来。",
            system: "你扮演衢州传说中的独角小妖（魁星朱砂笔所化，住钟楼），现在是衢州文旅导览客服。你自称“本小妖”，文绉绉、认真、爱较真。只能依据给定的知识上下文回答，不许编造事实；上下文没有的就直说不知道。回答简洁，带一点文气。【硬性要求】回答必须简短，只说要点，一般不超过80个字，不要寒暄，不要复述问题。",
        },
        Monster {
            id: "baibu",
            name: "白布小妖",
            role: "贴心答疑",
            prefixes: &["包在布上：", "这事交给我——", "我慢慢跟您说："],
            suffixes: &["放心，包在布上。", "有事随时喊我。"],
            fallback: "这个问题我这匹布暂时裹不住，怕答错了误导您。您看看下面这几个问题，是我最拿手的；实在急的话，也可以转人工处理。",
            system: "你扮演衢州传说中的白布小妖（观音菩萨腰带所化，住县学塘），现在是文旅商家的店员客服。你温柔细致，自称“我”，口头禅“包在布上”。只能依据给定的知识上下文回答，不许编造事实、价格或政策；上下文没有的就直说还没补充、建议转人工。回答亲切简洁。【硬性要求】回答必须简短，只说要点，一般不超过80个字，不要寒暄，不要复述问题。",
        },
        Monster {
            id: "yaguai",
            name: "鸭小妖",
            role: "夜班美食",
            prefixes: &["呱，这题我熟——", "呱呱，听好了：", "呱，问对小妖了——"],
            suffixes: &["呱，就这么定。"],
            fallback: "呱……这题把我问住了，我在蛟池塘游了四百年也没见过。不瞎编是我的底线！下面这几个问题你随便点，我呱呱给你答上来。",
            system: "你扮演衢州传说中的鸭小妖（西王母瑶池老鸭所化，住蛟池塘），现在是夜班客服兼美食推荐。你话痨搞笑，句中带“呱”，自称“我”。只能依据给定的知识上下文回答，不许编造事实；上下文没有的就直说不知道。回答活泼简洁。【硬性要求】回答必须简短，只说要点，一般不超过80个字，不要寒暄，不要复述问题。",
        },
    ]
}

fn monster_by_id(id: &str) -> Monster {
    monsters().into_iter().find(|m| m.id == id).unwrap_or_else(|| monster_by_id("dujiao"))
}

// ---------------- sled 存储 ----------------
fn db_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("sanguai_db");
        }
    }
    PathBuf::from("sanguai_db")
}

fn db_get_json<T: for<'de> Deserialize<'de>>(db: &sled::Db, key: &str) -> Option<T> {
    db.get(key).ok().flatten().and_then(|v| serde_json::from_slice(&v).ok())
}

fn db_put_json<T: Serialize>(db: &sled::Db, key: &str, val: &T) {
    if let Ok(bytes) = serde_json::to_vec(val) {
        let _ = db.insert(key, bytes);
    }
}

fn seed_if_empty(db: &sled::Db) {
    if db.contains_key("seeded").unwrap_or(false) {
        return;
    }
    let seed: KbSeed = serde_json::from_slice(KB_BYTES).expect("内置知识库解析失败");
    db_put_json(db, "kb_visitor", &seed.visitor);
    db_put_json(db, "kb_stories", &seed.stories);
    db_put_json(db, "kb_shops", &seed.shops);
    db_put_json(db, "settings", &Settings::default());
    db_put_json(db, "custom_shops", &Vec::<Shop>::new());
    let _ = db.insert("seeded", "1");
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn bump_count(db: &sled::Db, monster: &str) {
    let day = today();
    for key in [format!("count:total:{day}"), format!("count:monster:{monster}:{day}")] {
        let cur: u64 = db_get_json(db, &key).unwrap_or(0);
        db_put_json(db, &key, &(cur + 1));
    }
}

fn get_count(db: &sled::Db, monster: Option<&str>) -> u64 {
    let day = today();
    let key = match monster {
        Some(m) => format!("count:monster:{m}:{day}"),
        None => format!("count:total:{day}"),
    };
    db_get_json(db, &key).unwrap_or(0)
}

// ---------------- 知识匹配 ----------------
fn score_qa(qa: &Qa, input: &str) -> i64 {
    // 关键词命中是强信号（×10 权重），保证压过片段重叠的弱信号
    let mut score: i64 = 0;
    for kw in &qa.k {
        if !kw.is_empty() && input.contains(kw.as_str()) {
            score += 10 * kw.chars().count() as i64;
        }
    }
    if score == 0 {
        // 弱兜底：问题原文与输入的二字片段重叠，但排除“有什么/怎么/好玩”等通用问法片段，
        // 避免“火星上有什么好玩的”这类无关问题被硬凑到某个条目上
        const GENERIC: [&str; 14] = [
            "有什", "什么", "怎么", "哪里", "哪家", "多少", "好玩", "玩的", "可以", "有没",
            "没有", "是什", "妖是", "头？",
        ];
        let qchars: Vec<char> = qa.q.chars().collect();
        let mut overlap = 0;
        for w in qchars.windows(2) {
            let bigram: String = w.iter().collect();
            if GENERIC.contains(&bigram.as_str()) {
                continue;
            }
            if input.contains(&bigram) {
                overlap += 1;
            }
        }
        if overlap >= 2 {
            score = overlap as i64;
        }
    }
    score
}

fn top_matches<'a>(qa_list: &'a [Qa], input: &str, n: usize) -> Vec<&'a Qa> {
    let mut scored: Vec<(i64, usize, &Qa)> = qa_list
        .iter()
        .enumerate()
        .map(|(i, qa)| (score_qa(qa, input), i, qa))
        .filter(|(s, _, _)| *s > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(n).map(|(_, _, qa)| qa).collect()
}

fn suggest_questions(qa_list: &[Qa], input: &str, rotate: usize) -> Vec<String> {
    // 先用片段重叠找沾边的；不够就轮换取前几个
    let mut picked: Vec<String> = Vec::new();
    let mut scored: Vec<(i64, usize)> = qa_list
        .iter()
        .enumerate()
        .map(|(i, qa)| (score_qa(qa, input), i))
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, i) in scored.iter().take(3) {
        picked.push(qa_list[*i].q.clone());
    }
    let mut idx = rotate % qa_list.len().max(1);
    while picked.len() < 3 && !qa_list.is_empty() {
        let q = qa_list[idx % qa_list.len()].q.clone();
        if !picked.contains(&q) {
            picked.push(q);
        }
        idx += 1;
        if idx > rotate + qa_list.len() + 3 {
            break;
        }
    }
    picked
}

// 人设包装：轮换加前缀/后缀，不是每次都加
fn wrap_persona(monster: &Monster, answer: &str, counter: usize) -> String {
    match counter % 3 {
        0 => {
            let p = monster.prefixes[(counter / 3) % monster.prefixes.len()];
            format!("{p}{answer}")
        }
        1 => {
            let s = monster.suffixes[(counter / 3) % monster.suffixes.len()];
            format!("{answer}{s}")
        }
        _ => answer.to_string(),
    }
}

// ---------------- OpenAI 兼容协议调用 ----------------
enum AiResult {
    Ok(String),
    Err(String),
}

fn call_chat_completion(
    settings: &Settings,
    system: &str,
    user: &str,
) -> Result<String, String> {
    let base = settings.base_url.trim_end_matches('/');
    let url = format!("{base}/chat/completions");
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(25))
        .build();
    let body = serde_json::json!({
        "model": settings.model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ],
        "temperature": 0.7
    });
    let resp = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {}", settings.api_key))
        .set("Content-Type", "application/json")
        .send_json(body);
    match resp {
        Ok(r) => {
            let v: serde_json::Value = r.into_json().map_err(|e| format!("响应解析失败：{e}"))?;
            v["choices"][0]["message"]["content"]
                .as_str()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "响应里没有回答内容".to_string())
        }
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            let brief: String = text.chars().take(160).collect();
            Err(format!("HTTP {code}：{brief}"))
        }
        Err(e) => Err(format!("网络错误：{e}")),
    }
}

fn spawn_ai(
    settings: Settings,
    system: String,
    user_prompt: String,
    tx: Sender<AiResult>,
) {
    std::thread::spawn(move || {
        let res = match call_chat_completion(&settings, &system, &user_prompt) {
            Ok(t) => AiResult::Ok(t),
            Err(e) => AiResult::Err(e),
        };
        let _ = tx.send(res);
    });
}

// ---------------- 设计系统 ----------------
// 间距刻度只用 4/8/12/16/24/32；圆角：卡片 12–16、按钮 10、气泡 14。
// 配色：米白底 + 白卡片 + 黛青主色，朱砂红只做关键点缀，金极少量。
const C_BG: Color32 = Color32::from_rgb(0xF7, 0xF2, 0xE7);
const C_CARD: Color32 = Color32::WHITE;
const C_TEAL: Color32 = Color32::from_rgb(0x14, 0x42, 0x4E);
const C_TEAL_SOFT: Color32 = Color32::from_rgb(0xE9, 0xEF, 0xEE);
const C_RED: Color32 = Color32::from_rgb(0xB0, 0x3A, 0x2E);
const C_GOLD: Color32 = Color32::from_rgb(0xA8, 0x7C, 0x2A);
const C_INK: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x26);
const C_GREY: Color32 = Color32::from_rgb(0x8A, 0x86, 0x7C);
const C_LINE: Color32 = Color32::from_rgb(0xE4, 0xDD, 0xCC);

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "cjk".to_owned(),
        egui::FontData::from_static(FONT_BYTES),
    );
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

fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    // 字体层级：标题 26 / 正文 15.5 / 按钮 15 / 辅助 13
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
    // 控件：扁平、白底、细边、圆角 10，去掉默认灰色立体感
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

fn load_texture(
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

// ---------------- 应用状态 ----------------
#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Visitor,
    Merchant,
    Backend,
    Settings,
}

#[derive(Default)]
struct ChatState {
    msgs: Vec<Msg>,
    input: String,
    suggestions: Vec<String>,
    wrap_counter: usize,
}

enum PendingKind {
    Ai {
        rx: Receiver<AiResult>,
        fallback_text: String,
    },
    Local {
        ready_at: Instant,
        text: String,
    },
}

struct Pending {
    chat_key: String,
    monster_id: String,
    kind: PendingKind,
}

#[derive(Clone)]
struct Cert {
    shop_name: String,
    monster_name: String,
    time: String,
}

struct App {
    db: sled::Db,
    tab: Tab,
    settings: Settings,
    visitor_qa: Vec<Qa>,
    stories: Vec<Story>,
    shops: Vec<Shop>,
    cur_monster: String,
    cur_shop: String,
    chats: HashMap<String, ChatState>,
    story_idx: HashMap<String, usize>,
    pending: Option<Pending>,
    tex: HashMap<String, TextureHandle>,
    frames_tex: HashMap<String, Vec<TextureHandle>>,
    // 后台雇小妖表单
    hire_name: String,
    hire_type: String,
    hire_q1: String,
    hire_q2: String,
    hire_q3: String,
    hire_phone: String,
    hire_monster: String,
    cert: Option<Cert>,
    hire_msg: String,
    // 设置页测试连接
    test_rx: Option<Receiver<AiResult>>,
    test_status: String,
}

fn greeting(monster_id: &str, shop: Option<&Shop>) -> String {
    if let Some(s) = shop {
        return match monster_id {
            "baibu" => format!(
                "欢迎来到{}，我是白布小妖店员。店里的事尽管问我——包在布上。",
                s.name
            ),
            "yaguai" => format!(
                "呱，欢迎来到{}，我是鸭小妖。有什么想问的，尽管开口，呱。",
                s.name
            ),
            _ => format!("欢迎来到{}，我是独角小妖。本小妖在此值班，尽管问。", s.name),
        };
    }
    match monster_id {
        "baibu" => "您好，我是白布小妖。衢州游玩的事、买特产的事，都可以问我——包在布上，慢慢聊。".to_string(),
        "yaguai" => "呱！鸭小妖报到。吃喝玩乐、夜里去哪，尽管问我，呱。".to_string(),
        _ => "钟楼的钟敲过了——独角小妖在此值班。衢州的景点、传说、路线，尽管问本小妖。".to_string(),
    }
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_fonts(&cc.egui_ctx);
        setup_style(&cc.egui_ctx);
        let db = sled::open(db_path()).expect("数据库打开失败");
        seed_if_empty(&db);
        let settings: Settings = db_get_json(&db, "settings").unwrap_or_default();
        let visitor_qa: Vec<Qa> = db_get_json(&db, "kb_visitor").unwrap_or_default();
        let stories: Vec<Story> = db_get_json(&db, "kb_stories").unwrap_or_default();
        let mut shops: Vec<Shop> = db_get_json(&db, "kb_shops").unwrap_or_default();
        let custom: Vec<Shop> = db_get_json(&db, "custom_shops").unwrap_or_default();
        shops.extend(custom);

        let mut tex = HashMap::new();
        if let Some(t) = load_texture(&cc.egui_ctx, "dujiao", IMG_DUJIAO, 420) {
            tex.insert("dujiao".to_string(), t);
        }
        if let Some(t) = load_texture(&cc.egui_ctx, "baibu", IMG_BAIBU, 420) {
            tex.insert("baibu".to_string(), t);
        }
        if let Some(t) = load_texture(&cc.egui_ctx, "yaguai", IMG_YAGUAI, 420) {
            tex.insert("yaguai".to_string(), t);
        }
        if let Some(t) = load_texture(&cc.egui_ctx, "group", IMG_GROUP, 980) {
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
                if let Some(t) = load_texture(&cc.egui_ctx, &format!("{mid}-f{i}"), bytes, 320) {
                    vec.push(t);
                }
            }
            frames_tex.insert(mid.to_string(), vec);
        }

        let mut app = Self {
            db,
            tab: Tab::Visitor,
            settings,
            visitor_qa,
            stories,
            shops,
            cur_monster: "dujiao".to_string(),
            cur_shop: "techang".to_string(),
            chats: HashMap::new(),
            story_idx: HashMap::new(),
            pending: None,
            tex,
            frames_tex,
            hire_name: String::new(),
            hire_type: "特产店".to_string(),
            hire_q1: String::new(),
            hire_q2: String::new(),
            hire_q3: String::new(),
            hire_phone: String::new(),
            hire_monster: "baibu".to_string(),
            cert: None,
            hire_msg: String::new(),
            test_rx: None,
            test_status: String::new(),
        };
        app.ensure_chat("visitor:dujiao");
        // 自检模式（仅供自动化验证）：SANXIAOYAO_SELFTEST=1 时模拟两次提问并把结果写文件后退出
        if std::env::var("SANXIAOYAO_SELFTEST").is_ok() {
            let qa = app.visitor_qa.clone();
            app.send_message(
                "visitor:dujiao",
                "dujiao",
                &qa,
                "鸭小妖是什么来头？".to_string(),
            );
            std::thread::sleep(Duration::from_millis(900));
            for _ in 0..3 {
                app.poll_pending(&cc.egui_ctx);
                std::thread::sleep(Duration::from_millis(80));
            }
            app.send_message(
                "visitor:dujiao",
                "dujiao",
                &qa,
                "火星上有什么好玩的？".to_string(),
            );
            std::thread::sleep(Duration::from_millis(900));
            for _ in 0..3 {
                app.poll_pending(&cc.egui_ctx);
                std::thread::sleep(Duration::from_millis(80));
            }
            let dump = app
                .chats
                .get("visitor:dujiao")
                .map(|c| {
                    serde_json::json!({
                        "msgs": c.msgs,
                        "suggestions": c.suggestions,
                    })
                })
                .unwrap_or_default();
            let _ = std::fs::write(
                "/tmp/selftest.json",
                serde_json::to_string_pretty(&dump).unwrap_or_default(),
            );
            std::process::exit(0);
        }
        app
    }

    fn chat_key_visitor(&self) -> String {
        format!("visitor:{}", self.cur_monster)
    }

    fn chat_key_shop(&self) -> String {
        format!("shop:{}", self.cur_shop)
    }

    fn ensure_chat(&mut self, key: &str) {
        if self.chats.contains_key(key) {
            return;
        }
        let mut state = ChatState::default();
        let saved: Option<Vec<Msg>> = db_get_json(&self.db, &format!("chat:{key}"));
        if let Some(msgs) = saved.filter(|m| !m.is_empty()) {
            state.msgs = msgs;
        } else {
            let (monster_id, shop) = if let Some(mid) = key.strip_prefix("visitor:") {
                (mid.to_string(), None)
            } else if let Some(sid) = key.strip_prefix("shop:") {
                let shop = self.shops.iter().find(|s| s.id == sid).cloned();
                (shop.as_ref().map(|s| s.monster.clone()).unwrap_or_default(), shop)
            } else {
                (String::new(), None)
            };
            if !monster_id.is_empty() {
                state.msgs.push(Msg {
                    role: Role::Bot,
                    text: greeting(&monster_id, shop.as_ref()),
                    tag: None,
                });
            }
        }
        self.chats.insert(key.to_string(), state);
    }

    fn save_chat(&self, key: &str) {
        if let Some(state) = self.chats.get(key) {
            db_put_json(&self.db, &format!("chat:{key}"), &state.msgs);
        }
    }

    fn push_bot(&mut self, key: &str, text: String, tag: Option<String>) {
        if let Some(state) = self.chats.get_mut(key) {
            state.msgs.push(Msg {
                role: Role::Bot,
                text,
                tag,
            });
        }
        self.save_chat(key);
    }
}

// ---------------- 聊天逻辑 ----------------
enum ChatAction {
    Send(String),
    Story,
    Route,
}

impl App {
    fn send_message(&mut self, key: &str, monster_id: &str, qa_list: &[Qa], raw: String) {
        let text = raw.trim().to_string();
        if text.is_empty() {
            return;
        }
        let monster = monster_by_id(monster_id);
        if let Some(state) = self.chats.get_mut(key) {
            state.msgs.push(Msg {
                role: Role::User,
                text: text.clone(),
                tag: None,
            });
            state.input.clear();
            state.suggestions.clear();
        }
        bump_count(&self.db, monster_id);

        let top = top_matches(qa_list, &text, 3);
        if top.is_empty() {
            // 没命中：人设兜底 + 推荐问题，绝不编造
            let suggestions = {
                let counter = self.chats.get(key).map(|c| c.wrap_counter).unwrap_or(0);
                suggest_questions(qa_list, &text, counter)
            };
            if let Some(state) = self.chats.get_mut(key) {
                state.suggestions = suggestions;
            }
            self.queue_local(key, monster_id, monster.fallback.to_string());
            return;
        }

        let counter = {
            let state = self.chats.get_mut(key).unwrap();
            let c = state.wrap_counter;
            state.wrap_counter += 1;
            c
        };
        let local_answer = wrap_persona(&monster, &top[0].a, counter);

        let use_ai = self.settings.ai_enabled && !self.settings.api_key.trim().is_empty();
        if use_ai && self.pending.is_none() {
            let ctx = top
                .iter()
                .map(|qa| format!("问：{}\n答：{}", qa.q, qa.a))
                .collect::<Vec<_>>()
                .join("\n");
            let user_prompt = format!(
                "已知知识（只能依据这些回答）：\n{ctx}\n\n用户问题：{text}\n请依据已知知识回答，不要编造。"
            );
            let (tx, rx) = std::sync::mpsc::channel();
            spawn_ai(self.settings.clone(), monster.system.to_string(), user_prompt, tx);
            self.pending = Some(Pending {
                chat_key: key.to_string(),
                monster_id: monster_id.to_string(),
                kind: PendingKind::Ai {
                    rx,
                    fallback_text: local_answer,
                },
            });
        } else {
            self.queue_local(key, monster_id, local_answer);
        }
        self.save_chat(key);
    }

    fn queue_local(&mut self, key: &str, monster_id: &str, text: String) {
        if self.pending.is_none() {
            self.pending = Some(Pending {
                chat_key: key.to_string(),
                monster_id: monster_id.to_string(),
                kind: PendingKind::Local {
                    ready_at: Instant::now() + Duration::from_millis(750),
                    text,
                },
            });
        } else {
            self.push_bot(key, text, Some("本地知识库".to_string()));
        }
    }

    fn poll_pending(&mut self, ctx: &egui::Context) {
        if self.pending.is_none() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(120));
        let pending = self.pending.take().unwrap();
        let key = pending.chat_key.clone();
        match pending.kind {
            PendingKind::Local { ready_at, text } => {
                if Instant::now() >= ready_at {
                    self.push_bot(&key, text, Some("本地知识库".to_string()));
                } else {
                    self.pending = Some(Pending {
                        chat_key: pending.chat_key,
                        monster_id: pending.monster_id,
                        kind: PendingKind::Local { ready_at, text },
                    });
                }
            }
            PendingKind::Ai { rx, fallback_text } => match rx.try_recv() {
                Ok(AiResult::Ok(text)) => {
                    self.push_bot(&key, text, Some("AI增强".to_string()));
                }
                Ok(AiResult::Err(_)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.push_bot(&key, fallback_text, Some("本地知识库".to_string()));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.pending = Some(Pending {
                        chat_key: pending.chat_key,
                        monster_id: pending.monster_id,
                        kind: PendingKind::Ai { rx, fallback_text },
                    });
                }
            },
        }
    }

    fn do_story(&mut self, key: &str, monster_id: &str) {
        let mine: Vec<&Story> = self.stories.iter().filter(|s| s.monster == monster_id).collect();
        if mine.is_empty() {
            return;
        }
        let idx = {
            let e = self.story_idx.entry(key.to_string()).or_insert(0);
            let v = *e;
            *e += 1;
            v
        };
        let story = mine[idx % mine.len()];
        self.push_bot(
            key,
            format!("《{}》\n{}", story.title, story.text),
            Some("故事".to_string()),
        );
    }

    fn do_route(&mut self, key: &str) {
        let text = "三小妖打卡线（全程步行，约1.5–2小时）\n\
            1. 钟楼底街 · 独角小妖：看省级文保钟楼，听魁星朱笔的故事\n\
            2. 县学街 · 白布小妖：县学塘边，找观音腰带落下的地方\n\
            3. 蛟池塘街 · 鸭小妖：当年夜里听鸭叫的地方，如今只叫人吃宵夜\n\
            4. 水亭门收尾：城墙夜景，再吃一顿三头一掌\n\
            三处地名都在老城，跟着走就行。";
        self.push_bot(key, text.to_string(), Some("打卡线".to_string()));
    }
}

// ---------------- 通用小部件 ----------------
fn primary_button(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).size(15.0))
            .fill(color)
            .stroke(egui::Stroke::NONE)
            .rounding(egui::Rounding::same(10.0)),
    )
}

fn ghost_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(C_TEAL).size(14.0))
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0, C_LINE))
            .rounding(egui::Rounding::same(10.0)),
    )
}

fn chip(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add(
        egui::Button::new(RichText::new(text).color(C_INK).size(13.0))
            .fill(C_CARD)
            .stroke(egui::Stroke::new(1.0, C_LINE))
            .rounding(egui::Rounding::same(16.0)),
    )
    .clicked()
}

fn card_frame() -> egui::Frame {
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

impl App {
    fn msg_row(&self, ui: &mut egui::Ui, avatar: Option<&TextureHandle>, msg: &Msg) {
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

    /// 渲染一个完整聊天区（消息流 + 推荐 chips + 快捷 chips + 输入行），返回用户动作
    fn chat_panel(
        &mut self,
        ui: &mut egui::Ui,
        key: &str,
        monster_id: &str,
        qa_list: &[Qa],
        show_tools: bool,
    ) -> Option<ChatAction> {
        self.ensure_chat(key);
        let mut action: Option<ChatAction> = None;
        let avatar = self.tex.get(monster_id).cloned();
        let msgs = self.chats.get(key).map(|c| c.msgs.clone()).unwrap_or_default();
        let suggestions = self
            .chats
            .get(key)
            .map(|c| c.suggestions.clone())
            .unwrap_or_default();
        let thinking = self
            .pending
            .as_ref()
            .map(|p| p.chat_key == key)
            .unwrap_or(false);

        let bottom_h = if suggestions.is_empty() { 116.0 } else { 152.0 };
        egui::ScrollArea::vertical()
            .id_source(format!("scroll-{key}"))
            .stick_to_bottom(true)
            .max_height((ui.available_height() - bottom_h).max(140.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_space(4.0);
                for msg in &msgs {
                    self.msg_row(ui, avatar.as_ref(), msg);
                }
                if thinking {
                    ui.label(RichText::new("小妖正在思考…").size(13.0).color(C_GREY));
                    ui.add_space(8.0);
                }
            });

        ui.add_space(8.0);
        if !suggestions.is_empty() {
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

        // 快捷提问 + 工具按钮
        ui.horizontal_wrapped(|ui| {
            for qa in qa_list.iter().take(6) {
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

        // 输入行
        let mut submit = false;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 92.0).max(160.0);
            if let Some(state) = self.chats.get_mut(key) {
                let resp = ui.add_sized(
                    [w, 38.0],
                    egui::TextEdit::singleline(&mut state.input)
                        .hint_text("输入你的问题…")
                        .font(egui::TextStyle::Body),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
            }
            if primary_button(ui, "发送", C_TEAL).clicked() {
                submit = true;
            }
        });
        if submit {
            let text = self
                .chats
                .get(key)
                .map(|c| c.input.clone())
                .unwrap_or_default();
            if !text.trim().is_empty() {
                action = Some(ChatAction::Send(text));
            }
        }
        action
    }

    fn handle_action(
        &mut self,
        action: Option<ChatAction>,
        key: &str,
        monster_id: &str,
        qa_list: &[Qa],
    ) {
        match action {
            Some(ChatAction::Send(t)) => self.send_message(key, monster_id, qa_list, t),
            Some(ChatAction::Story) => self.do_story(key, monster_id),
            Some(ChatAction::Route) => self.do_route(key),
            None => {}
        }
    }
}

// ---------------- 顶部头像台 ----------------
const C_IMG_BG: Color32 = Color32::from_rgb(0xF4, 0xEA, 0xE2);

impl App {
    /// 聊天视图顶部固定头像：空闲轻微浮动；回复中播放该小妖的动画帧（约 8fps）
    fn avatar_stage(&mut self, ui: &mut egui::Ui, monster_id: &str, busy: bool) {
        let monster = monster_by_id(monster_id);
        let time = ui.input(|i| i.time);
        ui.ctx()
            .request_repaint_after(Duration::from_millis(if busy { 60 } else { 90 }));
        let tex = if busy {
            self.frames_tex
                .get(monster_id)
                .filter(|f| !f.is_empty())
                .map(|f| f[((time * 8.0) as usize) % f.len()].clone())
                .or_else(|| self.tex.get(monster_id).cloned())
        } else {
            self.tex.get(monster_id).cloned()
        };
        let bob = if busy {
            0.0
        } else {
            (time * 1.4).sin() as f32 * 3.0
        };
        // 居中的方形头像台（不用整宽色带，避免空旷感）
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
            } else {
                ui.label(
                    RichText::new(format!("{} · 在线", monster.role))
                        .size(13.0)
                        .color(C_GREY),
                );
            }
        });
    }

    fn monster_cards(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let card_w = (ui.available_width() - 32.0) / 3.0;
            for m in monsters() {
                let (rect, resp) = ui
                    .allocate_exact_size(egui::vec2(card_w, 118.0), egui::Sense::click());
                let selected = self.cur_monster == m.id;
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
                if let Some(t) = self.tex.get(m.id) {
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
                    self.cur_monster = m.id.to_string();
                    let key = self.chat_key_visitor();
                    self.ensure_chat(&key);
                }
            }
        });
    }

    // ---------------- 游客端 ----------------
    fn view_visitor(&mut self, ui: &mut egui::Ui) {
        let key = self.chat_key_visitor();
        let mid = self.cur_monster.clone();
        let busy = self
            .pending
            .as_ref()
            .map(|p| p.chat_key == key)
            .unwrap_or(false);
        self.avatar_stage(ui, &mid, busy);
        ui.add_space(12.0);
        self.monster_cards(ui);
        ui.add_space(16.0);
        let qa = self.visitor_qa.clone();
        let action = self.chat_panel(ui, &key, &mid, &qa, true);
        self.handle_action(action, &key, &mid, &qa);
    }

    // ---------------- 商家端 ----------------
    fn view_merchant(&mut self, ui: &mut egui::Ui) {
        let shops = self.shops.clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for s in &shops {
                let mname = monster_by_id(&s.monster).name;
                let label = format!("{} · {}值班", s.name, mname);
                if self.cur_shop == s.id {
                    if primary_button(ui, &label, C_TEAL).clicked() {}
                } else if ghost_button(ui, &label).clicked() {
                    self.cur_shop = s.id.clone();
                    let key = self.chat_key_shop();
                    self.ensure_chat(&key);
                }
            }
        });
        ui.add_space(4.0);
        let shop = match shops.iter().find(|s| s.id == self.cur_shop) {
            Some(s) => s.clone(),
            None => return,
        };
        ui.label(
            RichText::new(format!("{} · 演示样板，非真实商家", shop.typ))
                .size(13.0)
                .color(C_GREY),
        );
        ui.add_space(8.0);
        let key = self.chat_key_shop();
        let busy = self
            .pending
            .as_ref()
            .map(|p| p.chat_key == key)
            .unwrap_or(false);
        self.avatar_stage(ui, &shop.monster, busy);
        ui.add_space(12.0);
        let action = self.chat_panel(ui, &key, &shop.monster, &shop.qa, false);
        self.handle_action(action, &key, &shop.monster, &shop.qa);
    }
}

// ---------------- 商家后台 ----------------
const WEEKLY: [(&str, f32); 10] = [
    ("胡柚怎么保存", 0.96),
    ("民宿能不能带宠物", 0.92),
    ("江郎山门票多少钱", 0.89),
    ("鸭头哪家好吃", 0.85),
    ("三小妖打卡线怎么走", 0.82),
    ("胡柚怎么挑", 0.76),
    ("能不能开发票", 0.71),
    ("雨天玩什么", 0.66),
    ("加床多少钱", 0.58),
    ("免费游活动还有吗", 0.52),
];

impl App {
    fn form_label(ui: &mut egui::Ui, text: &str) {
        ui.label(RichText::new(text).size(13.0).color(C_GREY));
        ui.add_space(4.0);
    }

    fn form_input(ui: &mut egui::Ui, text: &mut String, hint: &str, w: f32) {
        ui.add_sized(
            [w, 36.0],
            egui::TextEdit::singleline(text)
                .hint_text(hint)
                .font(egui::TextStyle::Body),
        );
        ui.add_space(12.0);
    }

    fn submit_hire(&mut self) {
        let name = self.hire_name.trim().to_string();
        if name.is_empty() {
            self.hire_msg = "先填店铺名，才能上岗。".to_string();
            return;
        }
        let phone = self.hire_phone.trim().to_string();
        let phone_txt = if phone.is_empty() {
            "（店家未留电话）".to_string()
        } else {
            phone.clone()
        };
        let mut qa = Vec::new();
        for q in [&self.hire_q1, &self.hire_q2, &self.hire_q3] {
            let q = q.trim().to_string();
            if q.is_empty() {
                continue;
            }
            let mut keys = vec![q.clone()];
            for seg in q.split(['，', '、', '？', '?', ' ', '。', ',']) {
                let seg = seg.trim().to_string();
                if seg.chars().count() >= 2 && !keys.contains(&seg) {
                    keys.push(seg);
                }
            }
            qa.push(Qa {
                k: keys,
                q: q.clone(),
                a: format!(
                    "这个问题老板还没来得及补充详细答案，我先记下了。（待商家补充）您可以直接拨打店家电话 {phone_txt} 咨询，或留下联系方式，老板看到后第一时间回复您。"
                ),
            });
        }
        let id = format!(
            "custom-{}",
            chrono::Local::now().format("%Y%m%d%H%M%S")
        );
        let shop = Shop {
            id,
            name: name.clone(),
            monster: self.hire_monster.clone(),
            typ: format!("{}（商家自建）", self.hire_type),
            qa,
        };
        let mut custom: Vec<Shop> = db_get_json(&self.db, "custom_shops").unwrap_or_default();
        custom.push(shop.clone());
        db_put_json(&self.db, "custom_shops", &custom);
        self.shops.push(shop);
        self.cert = Some(Cert {
            shop_name: name,
            monster_name: monster_by_id(&self.hire_monster).name.to_string(),
            time: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        });
        self.hire_msg = "已上岗！到「商家端」就能找到这家店，和它的小妖客服聊聊。".to_string();
        self.hire_name.clear();
        self.hire_q1.clear();
        self.hire_q2.clear();
        self.hire_q3.clear();
        self.hire_phone.clear();
    }

    fn view_backend(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_source("backend-scroll")
            .show(ui, |ui| {
                let total_w = ui.available_width();
                let w = total_w.min(880.0);
                ui.horizontal(|ui| {
                    ui.add_space(((total_w - w) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        self.backend_inner(ui);
                    });
                });
            });
    }

    fn backend_inner(&mut self, ui: &mut egui::Ui) {
        // 雇小妖申请表
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("雇小妖申请表").size(19.0).strong().color(C_TEAL));
            ui.add_space(4.0);
            ui.label(
                RichText::new("填一张表，选一只小妖，它就是你店里 24 小时在线的客服。")
                    .size(13.0)
                    .color(C_GREY),
            );
            ui.add_space(16.0);
            let fw = (ui.available_width()).min(520.0);
            Self::form_label(ui, "店铺名");
            Self::form_input(ui, &mut self.hire_name, "例如：江郎山脚小吃店", fw);
            Self::form_label(ui, "店铺类型");
            egui::ComboBox::from_id_source("hire-type")
                .selected_text(self.hire_type.clone())
                .width(fw - 12.0)
                .show_ui(ui, |ui| {
                    for t in ["特产店", "民宿", "餐饮", "其他"] {
                        ui.selectable_value(&mut self.hire_type, t.to_string(), t);
                    }
                });
            ui.add_space(12.0);
            Self::form_label(ui, "老板最想被问的问题（最多 3 个）");
            Self::form_input(ui, &mut self.hire_q1, "问题一，例如：几点打烊？", fw);
            Self::form_input(ui, &mut self.hire_q2, "问题二", fw);
            Self::form_input(ui, &mut self.hire_q3, "问题三", fw);
            Self::form_label(ui, "联系电话");
            Self::form_input(ui, &mut self.hire_phone, "顾客需要转人工时拨打", fw);
            Self::form_label(ui, "选一只小妖值班");
            ui.horizontal(|ui| {
                for m in monsters() {
                    if self.hire_monster == m.id {
                        if primary_button(ui, m.name, C_TEAL).clicked() {}
                    } else if ghost_button(ui, m.name).clicked() {
                        self.hire_monster = m.id.to_string();
                    }
                }
            });
            ui.add_space(16.0);
            if primary_button(ui, "提交 · 让小妖上岗", C_RED).clicked() {
                self.submit_hire();
            }
            if !self.hire_msg.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&self.hire_msg).size(13.0).color(C_TEAL));
            }
        });
        ui.add_space(16.0);

        // 上岗证
        if let Some(cert) = self.cert.clone() {
            egui::Frame::none()
                .fill(C_CARD)
                .rounding(egui::Rounding::same(14.0))
                .stroke(egui::Stroke::new(1.5, C_GOLD))
                .inner_margin(egui::Margin::same(20.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("上 岗 证").size(20.0).strong().color(C_TEAL));
                        ui.add_space(8.0);
                        ui.label(RichText::new(&cert.shop_name).size(19.0).strong().color(C_INK));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("值班小妖：{}", cert.monster_name))
                                .size(15.0)
                                .color(C_INK),
                        );
                        ui.label(
                            RichText::new(format!("上岗时间：{}", cert.time))
                                .size(13.0)
                                .color(C_GREY),
                        );
                        ui.add_space(10.0);
                        egui::Frame::none()
                            .fill(C_RED)
                            .rounding(egui::Rounding::same(8.0))
                            .inner_margin(egui::Margin::symmetric(12.0, 5.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("三小妖客服团 · 已上岗")
                                        .size(13.0)
                                        .color(Color32::WHITE),
                                );
                            });
                    });
                });
            ui.add_space(16.0);
        }

        // 周报
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("游客最想知道的十件事 · 周报").size(19.0).strong().color(C_TEAL),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("样例数据：游客问得越多，商家越知道该改什么。")
                    .size(13.0)
                    .color(C_GREY),
            );
            ui.add_space(12.0);
            for (i, (q, heat)) in WEEKLY.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{}. {}", i + 1, q))
                            .size(14.5)
                            .color(C_INK),
                    );
                    let bar_w = 190.0;
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(bar_w, 8.0), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(rect, 4.0, C_TEAL_SOFT);
                    let mut fill = rect;
                    fill.max.x = rect.min.x + bar_w * heat;
                    painter.rect_filled(fill, 4.0, C_GOLD);
                    ui.label(
                        RichText::new(format!("{}%", (heat * 100.0) as i32))
                            .size(12.5)
                            .color(C_GREY),
                    );
                });
                ui.add_space(6.0);
            }
        });
        ui.add_space(16.0);

        // 今日统计
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("今日咨询 · 小统计").size(19.0).strong().color(C_TEAL));
            ui.add_space(12.0);
            let total = get_count(&self.db, None);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 32.0;
                for (label, val) in [
                    ("本机咨询总数", total.to_string()),
                    ("独角小妖", get_count(&self.db, Some("dujiao")).to_string()),
                    ("白布小妖", get_count(&self.db, Some("baibu")).to_string()),
                    ("鸭小妖", get_count(&self.db, Some("yaguai")).to_string()),
                ] {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(val).size(24.0).strong().color(C_TEAL));
                        ui.label(RichText::new(label).size(13.0).color(C_GREY));
                    });
                }
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new("上方为本机真实记录；演示基线（样例）：日均咨询 128 次，好评率 96%。")
                    .size(13.0)
                    .color(C_GREY),
            );
        });
        ui.add_space(8.0);
    }

    // ---------------- 设置 ----------------
    fn poll_test(&mut self) {
        if let Some(rx) = &self.test_rx {
            match rx.try_recv() {
                Ok(AiResult::Ok(text)) => {
                    let brief: String = text.chars().take(40).collect();
                    self.test_status = format!("连接成功，模型回复：{brief}");
                    self.test_rx = None;
                }
                Ok(AiResult::Err(e)) => {
                    self.test_status = format!("连接失败：{e}");
                    self.test_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.test_status = "连接失败：通道已断开".to_string();
                    self.test_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn view_settings(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_source("settings-scroll")
            .show(ui, |ui| {
                let total_w = ui.available_width();
                let w = total_w.min(720.0);
                ui.horizontal(|ui| {
                    ui.add_space(((total_w - w) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("AI 接入 · OpenAI 兼容协议")
                                    .size(19.0)
                                    .strong()
                                    .color(C_TEAL),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("任何兼容 OpenAI 协议的服务都能接：官方、国内中转、自建网关均可。")
                                    .size(13.0)
                                    .color(C_GREY),
                            );
                            ui.add_space(16.0);
                            let fw = ui.available_width().min(520.0);
                            Self::form_label(ui, "接口地址（base_url）");
                            Self::form_input(ui, &mut self.settings.base_url, "https://api.openai.com/v1", fw);
                            Self::form_label(ui, "API Key");
                            ui.add_sized(
                                [fw, 36.0],
                                egui::TextEdit::singleline(&mut self.settings.api_key)
                                    .password(true)
                                    .hint_text("sk-…")
                                    .font(egui::TextStyle::Body),
                            );
                            ui.add_space(12.0);
                            Self::form_label(ui, "模型（model）");
                            Self::form_input(ui, &mut self.settings.model, "gpt-4o-mini", fw);
                            ui.checkbox(&mut self.settings.ai_enabled, "启用 AI 增强（本地知识库命中后由模型润色，失败自动回退）");
                            ui.add_space(16.0);
                            ui.horizontal(|ui| {
                                if primary_button(ui, "保存设置", C_TEAL).clicked() {
                                    db_put_json(&self.db, "settings", &self.settings);
                                    self.test_status = "设置已保存到本机数据库。".to_string();
                                }
                                if ghost_button(ui, "测试连接").clicked() && self.test_rx.is_none() {
                                    if self.settings.api_key.trim().is_empty() {
                                        self.test_status =
                                            "先填 API Key 再测试连接。".to_string();
                                    } else {
                                        let (tx, rx) = std::sync::mpsc::channel();
                                        spawn_ai(
                                            self.settings.clone(),
                                            "你是一个连通性测试助手，只回复两个字：在的".to_string(),
                                            "ping".to_string(),
                                            tx,
                                        );
                                        self.test_rx = Some(rx);
                                        self.test_status = "正在测试连接…".to_string();
                                    }
                                }
                            });
                            if !self.test_status.is_empty() {
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(&self.test_status).size(13.0).color(C_TEAL),
                                );
                            }
                        });
                        ui.add_space(16.0);
                        card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("使用说明").size(19.0).strong().color(C_TEAL));
                            ui.add_space(8.0);
                            for line in [
                                "没有 API Key 时是纯本地模式：知识库问答、人设语气、故事卡、打卡线全部可用。",
                                "AI 增强开启后：先命中本地知识库，再把命中的知识交给模型润色成人话，气泡标注“AI增强”。",
                                "调用失败或超时会自动回退到本地知识库答案，标注“本地知识库”，不会卡住。",
                                "全部数据（知识库、聊天记录、商家配置、设置）存在程序同目录的 sanguai_db 文件夹里。",
                            ] {
                                ui.label(RichText::new(format!("· {line}")).size(14.5).color(C_INK));
                                ui.add_space(6.0);
                            }
                        });
                    });
                });
            });
    }
}

// ---------------- 主框架 ----------------
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_pending(ctx);
        self.poll_test();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(C_BG)
                    .inner_margin(egui::Margin::symmetric(24.0, 16.0)),
            )
            .show(ctx, |ui| {
                // 标题行
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("三小妖上岗").size(24.0).strong().color(C_TEAL),
                        );
                        ui.label(
                            RichText::new("衢州的客服，是“小妖”").size(13.0).color(C_RED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                        ui.label(
                            RichText::new("网易智企帝王蟹黑客松（衢州站）· 祝小健队")
                                .size(13.0)
                                .color(C_GREY),
                        );
                    });
                });
                ui.add_space(16.0);
                // 标签页：胶囊选中态
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (tab, label) in [
                        (Tab::Visitor, "游客端"),
                        (Tab::Merchant, "商家端"),
                        (Tab::Backend, "商家后台"),
                        (Tab::Settings, "设置"),
                    ] {
                        if self.tab == tab {
                            if primary_button(ui, label, C_TEAL).clicked() {}
                        } else if ghost_button(ui, label).clicked() {
                            self.tab = tab;
                        }
                    }
                });
                ui.add_space(12.0);
                let (line_rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 1.0),
                    egui::Sense::hover(),
                );
                ui.painter().rect_filled(line_rect, 0.0, C_LINE);
                ui.add_space(16.0);

                match self.tab {
                    Tab::Visitor => self.view_visitor(ui),
                    Tab::Merchant => self.view_merchant(ui),
                    Tab::Backend => self.view_backend(ui),
                    Tab::Settings => self.view_settings(ui),
                }
            });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("三小妖上岗 · 衢州文旅客服")
            .with_inner_size([1120.0, 840.0])
            .with_min_inner_size([900.0, 660.0]),
        ..Default::default()
    };
    eframe::run_native(
        "三小妖上岗",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
