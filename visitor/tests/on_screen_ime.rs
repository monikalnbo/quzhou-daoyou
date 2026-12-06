//! 「一台什么都没装的主机 → 用鼠标点屏幕键盘 → 打出整句中文 → 发送」的 CI 证据。
//!
//! 这里不模拟输入法的内部状态：**真的开一个 librime 引擎**（A 版自带的那份
//! `rime.dll` / `librime.so`），把界面里「从输入框文本到候选、从候选到上屏」
//! 的那段代码（`visitor/src/main.rs` 的 `draw_ask_keyboard` / `commit_cn_candidate`
//! / `ask_pending_pinyin`）逐行搬成最小同构的 [`Kiosk`]，
//! 再用 `egui::Context::run` + `RawInput` 的**真实鼠标点击**去点一个按
//! `kiosk_input::rows_for()` 真排出来的屏幕键盘（生产界面同一份按键布局）。
//!
//! 覆盖一条完整链路：
//!
//! 1. 点「中」→ 键盘进中文态；
//! 2. 鼠标一个个点 `wo` `xiang` `wen` ... 的字母键 → 输入框里落下拼音，
//!    键盘上方出现候选（与生产同一份 `CnBackend`）；
//! 3. 点候选条上的候选 → 汉字上屏，拼音串被替换掉；
//! 4. 拼完整句后点「发送」→ 发出的就是那句中文。
//!
//! 引擎起不来时 `panic`（CI 上必须红，不能用「自带词库」蒙混过去）：
//! 这一条要证明的是「主机上没有任何中文输入法，靠包里带的引擎也能打」。
//!
//! 屏幕上不放 `TextEdit`：输入框内容是 [`Kiosk::text`]，键盘改写它、候选上屏
//! 也改写它 —— 与主界面「自绘键盘只管自己的输入串」是同一条数据流。
//!
//! B 版（`--no-default-features`）没有引擎，这个测试文件不编译。

#![cfg(feature = "embedded-ime")]

use eframe::egui;
use sanguai_visitor::cn_input::{self, Phase};
use sanguai_visitor::kiosk_input::{self, AskKey, Layer};
use sanguai_visitor::rime::CnBackend;

/// 与 `VisitorApp` 中相关字段一一对应的最小状态机（不含聊天、布局等无关部分）。
struct Kiosk {
    cn: CnBackend,
    phase: Phase,
    text: String,
    cursor: usize,
    shift: bool,
    composing: bool,
    candidates: Vec<sanguai_visitor::rime::Candidate>,
    has_prev: bool,
    has_next: bool,
    sent: Option<String>,
    /// 上一帧画出来的候选矩形（按当前页顺序）。
    cand_rects: Vec<egui::Rect>,
    /// 上一帧画出来的键：文字 → 矩形（数字键、字母键、功能键都在里面）。
    key_rects: Vec<(String, egui::Rect)>,
    /// 「中 / 英」键矩形（功能行里**始终**画，与主界面一致）。
    lang_rect: Option<egui::Rect>,
    /// 「发送」键矩形。
    send_rect: Option<egui::Rect>,
    /// 上一帧键盘面板矩形：点击前用它断言键没被排到面板外。
    panel_rect: egui::Rect,
    /// 最近一次 `snapshot()` 拿到的组字原文（只在测试里用于诊断空候选）。
    preedit: String,
}

impl Kiosk {
    fn new() -> Self {
        Self::with_cn(CnBackend::open())
    }

    fn with_cn(cn: CnBackend) -> Self {
        Self {
            cn,
            phase: Phase::En,
            text: String::new(),
            cursor: 0,
            shift: false,
            composing: false,
            candidates: Vec::new(),
            has_prev: false,
            has_next: false,
            sent: None,
            cand_rects: Vec::new(),
            key_rects: Vec::new(),
            lang_rect: None,
            send_rect: None,
            panel_rect: egui::Rect::NOTHING,
            preedit: String::new(),
        }
    }

    // ---- 以下三件与 main.rs 一字不差地同构 ----

    /// 同 `VisitorApp::cn_typed`：光标前那段连续拼音。
    fn cn_typed(&self) -> String {
        if self.phase != Phase::Zh {
            return String::new();
        }
        cn_input::typed_before_cursor(&self.text, self.cursor)
    }

    /// 同 `VisitorApp::cn_zh_builtin`：内置中文路径是否生效。
    fn cn_zh_builtin(&self) -> bool {
        self.phase == Phase::Zh
    }

    /// 同 `VisitorApp::commit_cn_candidate`：候选上屏，并把拼音串从输入框里删掉。
    fn commit_cn_candidate(&mut self, index: usize) {
        let typed = self.cn_typed();
        let Some(word) = self.cn.commit(index) else {
            return;
        };
        let typed_len = typed.chars().count();
        self.cursor = cn_input::commit_at(
            &mut self.text,
            self.cursor,
            typed_len,
            &word,
            kiosk_input::MAX_ASK_LEN,
        );
        self.candidates.clear();
        self.has_prev = false;
        self.has_next = false;
    }

    /// 同 `VisitorApp::apply_ask_key`：中文组字时空格/数字键是「选字」。
    fn apply_ask_key(&mut self, key: AskKey) {
        if self.cn_zh_builtin() && self.composing {
            match key {
                AskKey::Space => {
                    self.commit_cn_candidate(0);
                    return;
                }
                AskKey::Char(c) if c.is_ascii_digit() => {
                    let n = c.to_digit(10).unwrap_or(0) as usize;
                    if (1..=self.candidates.len()).contains(&n) {
                        self.commit_cn_candidate(n - 1);
                    }
                    return;
                }
                _ => {}
            }
        }
        kiosk_input::apply_at(&mut self.text, &mut self.cursor, key, &mut self.shift);
    }

    /// 同 `VisitorApp::ask_pending_pinyin`：拼音没上屏时不许发。
    fn ask_pending_pinyin(&self) -> bool {
        if self.cn_zh_builtin() {
            let typed = self.cn_typed();
            let has_letters = typed.chars().any(|c| c.is_ascii_alphabetic());
            return has_letters && (self.composing || cn_input::first(&typed).is_some());
        }
        false
    }

    // ---- 一块与 main.rs 同构的键盘：同一份 `rows_for` 布局 + 候选条 + 功能行 ----

    fn frame(&mut self, ctx: &egui::Context, screen: egui::Rect) {
        self.key_rects.clear();
        self.cand_rects.clear();
        self.lang_rect = None;
        self.send_rect = None;

        // 同 `draw_ask_keyboard`：先把光标前拼音同步给引擎，再取当前页候选。
        if self.cn_zh_builtin() {
            let typed = self.cn_typed();
            self.cn.sync(&typed);
            let snap = self.cn.snapshot();
            self.preedit = snap.preedit.clone();
            self.composing = !snap.candidates.is_empty();
            self.candidates = snap.candidates;
            self.has_prev = snap.has_prev;
            self.has_next = snap.has_next;
        } else {
            self.composing = false;
            self.candidates.clear();
            self.has_prev = false;
            self.has_next = false;
            self.preedit.clear();
        }

        let target_h = kiosk_input::panel_height_with(screen.height(), Layer::Alpha, kiosk_input::CAND_H);
        let panel = egui::Rect::from_min_max(
            egui::pos2(screen.left(), screen.bottom() - target_h),
            screen.max,
        );
        let key_h = kiosk_input::key_row_height_with(screen.height(), Layer::Alpha, kiosk_input::CAND_H);
        self.panel_rect = panel;

        // 同 main.rs 的 `Frame::inner_margin(Margin::symmetric(PAD_X, PAD))`：
        // 整块键盘排在内边距以内，不能铺满面板 —— 10 个键 + 9 个间距正好是一行
        // 宽度，没有内边距时最后一列会被挤出面板右边缘（CI 实测 p 键右沿 1325 > 1280）。
        // v0.5.9 起横向间距与算键宽统一用 `H_GAP`，内边距用 `PAD_X`，与生产一字不差。
        let inset = egui::vec2(kiosk_input::PAD_X, kiosk_input::PAD);
        let content = egui::Rect::from_min_max(panel.min + inset, panel.max - inset);

        let mut cand_click = None;
        let mut pressed: Option<AskKey> = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                let mut ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(content)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                // 同 main.rs：纵向行距用主题的真实 `item_spacing.y`，不再额外 add_space。
                ui.spacing_mut().item_spacing.y = kiosk_input::V_GAP;
                // 同 main.rs：child ui 默认占满可用高度，收窄成内容真实高度。
                let content_h =
                    kiosk_input::content_height_with(screen.height(), Layer::Alpha, kiosk_input::CAND_H);
                ui.set_max_height(content_h.min(ui.available_height()));
                let row_w = ui.available_width();

                // 候选条（同 `draw_cn_candidates`：拼音回显、候选按钮）。
                // 「中/英」键不在这里 —— 见下面功能行；界面上只有**一个**中/英键。
                // 面板高度**恒定含候选条那一行**（`panel_height_with(..., CAND_H)`），
                // 所以中文态出现候选时不会把下面的字符键整体推下去。
                if self.cn_zh_builtin() {
                    let h = kiosk_input::CAND_H;
                    ui.horizontal(|ui| {
                        let typed = self.cn_typed();
                        let echo = if typed.is_empty() { "中".to_string() } else { typed };
                        ui.add_sized([140.0, h], egui::Label::new(echo));
                        for (i, c) in self.candidates.iter().enumerate() {
                            let b = ui.add(
                                egui::Button::new(format!("{}.{}", i + 1, c.text))
                                    .wrap_mode(egui::TextWrapMode::Extend)
                                    .min_size(egui::vec2(72.0, h)),
                            );
                            self.cand_rects.push(b.rect);
                            if b.clicked() {
                                cand_click = Some(i);
                            }
                        }
                    });
                }

                for row in kiosk_input::rows_for(Layer::Alpha) {
                    ui.horizontal(|ui| {
                        // 同 main.rs：横向间距与算键宽统一用 `H_GAP`，10 个键 + 9 个
                        // 间距正好铺满行宽，最后一列不会再被挤出面板（CI 47556568059：
                        // 旧公式按 3 算、实际间距是 8，p 键右沿 1303 > 1280）。
                        ui.spacing_mut().item_spacing.x = kiosk_input::H_GAP;
                        let w = kiosk_input::key_width(row_w, row.len());
                        for k in row {
                            if let AskKey::Char(c) = k {
                                let b = ui.add(
                                    egui::Button::new(c.to_string())
                                        .wrap_mode(egui::TextWrapMode::Extend)
                                        .min_size(egui::vec2(w.max(24.0), key_h)),
                                );
                                self.key_rects.push((c.to_string(), b.rect));
                                if b.clicked() {
                                    pressed = Some(AskKey::Char(c));
                                }
                            }
                        }
                    });
                }

                // 功能行（同 main.rs）：中/英、空格、退格、清空、发送。
                //
                // 「中/英」在英文态也要画 —— 这是**唯一**能把键盘切进中文态的键；
                // 只在中文态画就成了死锁（第一帧永远是英文态，永远没有这个键）。
                ui.horizontal(|ui| {
                    let b = ui.add(
                        egui::Button::new(phase_label(self.phase))
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .min_size(egui::vec2(56.0, kiosk_input::FUNC_H)),
                    );
                    self.lang_rect = Some(b.rect);
                    if b.clicked() {
                        pressed = Some(AskKey::Lang);
                    }
                    for (label, key) in [
                        ("空格", AskKey::Space),
                        ("退格", AskKey::Back),
                        ("清空", AskKey::Clear),
                    ] {
                        let b = ui.add(
                            egui::Button::new(label)
                                .wrap_mode(egui::TextWrapMode::Extend)
                                .min_size(egui::vec2(72.0, kiosk_input::FUNC_H)),
                        );
                        self.key_rects.push((label.to_string(), b.rect));
                        if b.clicked() {
                            pressed = Some(key);
                        }
                    }
                    let b = ui.add(
                        egui::Button::new("发送")
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .min_size(egui::vec2(72.0, kiosk_input::FUNC_H)),
                    );
                    self.send_rect = Some(b.rect);
                    if b.clicked() {
                        pressed = Some(AskKey::Send);
                    }
                });
            });

        if let Some(pos) = cand_click {
            self.commit_cn_candidate(pos);
        }
        if let Some(k) = pressed {
            match k {
                AskKey::Send => {
                    // 同 main.rs：还在组字时第一下「发送」先把首选词上屏。
                    if self.cn_zh_builtin() && self.composing {
                        self.commit_cn_candidate(0);
                    } else {
                        let t = self.text.trim().to_string();
                        if !t.is_empty() && !self.ask_pending_pinyin() {
                            self.sent = Some(t);
                        }
                    }
                }
                AskKey::Lang => {
                    // 换层后键盘是另一套键位，旧矩形一律作废：下一次点击必须先
                    // 停一帧按新布局取键位，不能拿上一层的坐标去点。
                    self.key_rects.clear();
                    self.cand_rects.clear();
                    self.lang_rect = None;
                    self.send_rect = None;
                    self.phase = self.phase.toggled();
                    self.candidates.clear();
                    self.composing = false;
                    self.has_prev = false;
                    self.has_next = false;
                    self.cn.clear_synced();
                }
                other => self.apply_ask_key(other),
            }
        }
    }
}

fn phase_label(p: Phase) -> &'static str {
    p.label()
}

/// 同一个测试进程里**只开一个** librime 引擎，两个用例轮流借用。
///
/// `initialize/finalize` 是 librime 的进程级全局状态：CI 上实测同一进程里
/// 前一个引擎 `Drop`（finalize）之后再 `initialize` 一次，新会话能建起来、
/// `select_schema` 也成功，但取不到候选（用例 2 一上来打 `menpiao` 就是空的）。
/// 所以不重开引擎：第一个用例开的引擎留在 [`ENGINE`] 里，第二个用例接着用。
/// 外加一把锁保证两个用例不会同时用（`--test-threads=1` 是 CI 传的，锁是兜底）。
static RIME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// librime 的句柄/FFI 结构里带裸指针（`RimeTraits`），Rust 不会自动判 `Send`。
/// 引擎本身由 [`RIME_LOCK`] 串行保护（`--test-threads=1` + 一把锁），
/// 同一时刻只有一个线程碰它，所以这里显式声明「可跨线程转移」。
struct EngineSlot(std::sync::Mutex<Option<CnBackend>>);
unsafe impl Sync for EngineSlot {}

static ENGINE: EngineSlot = EngineSlot(std::sync::Mutex::new(None));

/// 借用期间独占引擎；用例结束时把引擎还回 [`ENGINE`]（不 Drop，不 finalize）。
struct EngineKiosk {
    _guard: std::sync::MutexGuard<'static, ()>,
    kiosk: Kiosk,
}

impl std::ops::Deref for EngineKiosk {
    type Target = Kiosk;
    fn deref(&self) -> &Kiosk {
        &self.kiosk
    }
}

impl std::ops::DerefMut for EngineKiosk {
    fn deref_mut(&mut self) -> &mut Kiosk {
        &mut self.kiosk
    }
}

impl Drop for EngineKiosk {
    fn drop(&mut self) {
        let cn = std::mem::replace(&mut self.kiosk.cn, CnBackend::fallback_only(None));
        *ENGINE.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(cn);
    }
}

/// 拿全局锁 + 借（必要时开）真引擎；拿不到真引擎直接 panic（不许用自带词库蒙混）。
fn engine_kiosk() -> EngineKiosk {
    let guard = RIME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cn = ENGINE
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_else(CnBackend::open);
    assert_eq!(
        cn.mode().label(),
        "引擎词库",
        "CI 上必须真的开起 librime 引擎（不是自带词库）"
    );
    EngineKiosk {
        _guard: guard,
        kiosk: Kiosk::with_cn(cn),
    }
}

fn screen(w: f32, h: f32) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(w, h))
}

fn raw(screen: egui::Rect, events: Vec<egui::Event>) -> egui::RawInput {
    let mut r = egui::RawInput::default();
    r.screen_rect = Some(screen);
    r.events = events;
    r
}

/// 跑一帧：`events` 是这一帧收到的输入事件。
fn frame_with(ctx: &egui::Context, k: &mut Kiosk, scr: egui::Rect, events: Vec<egui::Event>) {
    let mut r = raw(scr, events);
    r.time = Some(ctx.input(|i| i.time) + 0.05);
    let _ = ctx.run(r, |c| k.frame(c, scr));
}

/// 停一帧（不点任何东西），让界面把按键 / 候选重新排一遍。
fn idle(ctx: &egui::Context, k: &mut Kiosk, scr: egui::Rect) {
    frame_with(ctx, k, scr, vec![]);
}

/// 一次真实鼠标点击：按下单独一帧、抬起单独一帧。
///
/// egui 的点击判定是「上一帧按下、这一帧抬起」，同一帧内按下又抬起时
/// `potential_click_id` 会被立刻清掉、点不中；真人用鼠标也是按下和抬起
/// 落在不同的帧里，所以这里照实分两帧灌进去。
fn click_pos(ctx: &egui::Context, k: &mut Kiosk, scr: egui::Rect, pos: egui::Pos2) {
    frame_with(
        ctx,
        k,
        scr,
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
        ],
    );
    frame_with(
        ctx,
        k,
        scr,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }],
    );
}

/// 键位必须整块落在键盘面板里：被排到面板外（或被底边裁掉）的键，
/// 点它的中心点会点到别处 / 点空。
fn assert_hit_panel(k: &Kiosk, what: &str, rect: egui::Rect) {
    assert!(
        rect.width() > 1.0 && rect.height() > 1.0,
        "{what} 矩形无效：{rect:?}"
    );
    assert!(
        k.panel_rect.contains_rect(rect),
        "{what} 被排到键盘面板外：键 {rect:?} 面板 {:?}",
        k.panel_rect
    );
}

/// 点一下屏幕上写着 `label` 的键；返回是否找到。
fn click_key(ctx: &egui::Context, k: &mut Kiosk, scr: egui::Rect, label: &str) -> bool {
    let Some(rect) = k
        .key_rects
        .iter()
        .find(|(l, _)| l == label)
        .map(|(_, r)| *r)
    else {
        return false;
    };
    assert_hit_panel(k, &format!("键 {label:?}"), rect);
    click_pos(ctx, k, scr, rect.center());
    true
}

/// 点第 `i` 个候选（按当前页）。
fn click_candidate(ctx: &egui::Context, k: &mut Kiosk, scr: egui::Rect, i: usize) -> bool {
    let Some(rect) = k.cand_rects.get(i).copied() else {
        return false;
    };
    assert_hit_panel(k, &format!("候选 {i}"), rect);
    click_pos(ctx, k, scr, rect.center());
    true
}

/// 点「发送」键。
fn click_send(ctx: &egui::Context, k: &mut Kiosk, scr: egui::Rect) {
    let rect = k.send_rect.expect("键盘上必须有发送键");
    assert_hit_panel(k, "发送键", rect);
    click_pos(ctx, k, scr, rect.center());
}

/// 用屏幕键盘点出一串拼音字母（每一键都是真鼠标点击）。
///
/// 每点一下都断言「这个字母真的落进了输入框」—— 点空了（点被丢掉）当场红，
/// 不会拖到后面候选对不上才报一个看不出原因的错。
fn type_pinyin(ctx: &egui::Context, k: &mut Kiosk, scr: egui::Rect, pinyin: &str) {
    for ch in pinyin.chars() {
        let label = ch.to_string();
        assert!(
            click_key(ctx, k, scr, &label),
            "屏幕键盘上没有键 {label:?}（当前按键：{:?}）",
            k.key_rects.iter().map(|(l, _)| l.clone()).collect::<Vec<_>>()
        );
        idle(ctx, k, scr);
        assert!(
            k.cn_typed().ends_with(&label),
            "点键 {label:?} 后拼音串末尾应是它：text={:?} typed={:?}",
            k.text,
            k.cn_typed()
        );
    }
}

#[test]
fn mouse_on_screen_keyboard_types_and_sends_a_full_chinese_sentence() {
    let ctx = egui::Context::default();
    let scr = screen(1280.0, 800.0);
    let mut k = engine_kiosk();

    // 第一帧排出键盘，切到中文（屏幕键盘上的「中/英」键）。
    idle(&ctx, &mut k, scr);
    let lang = k.lang_rect.expect("键盘上要有中/英键");
    assert_hit_panel(&k, "中/英键", lang);
    click_pos(&ctx, &mut k, scr, lang.center());
    assert_eq!(k.phase, Phase::Zh, "点「中」后应进入中文态");
    idle(&ctx, &mut k, scr);

    // 一句完整的问句，逐段拼音：每段用鼠标点字母，再点首选候选上屏。
    let plan: &[(&str, &str)] = &[
        ("wo", "我"),
        ("xiang", "想"),
        ("wen", "问"),
        ("xishoujian", "洗手间"),
        ("cesuo", "厕所"),
        ("zai", "在"),
        ("nali", "哪里"),
    ];
    let mut sentence = String::new();
    for (pinyin, expect) in plan {
        type_pinyin(&ctx, &mut k, scr, pinyin);
        assert!(
            !k.candidates.is_empty(),
            "打完 {pinyin} 后候选条应为空？text={:?} 候选={:?}",
            k.text,
            k.candidates
        );
        // 「洗手间」是专有词，引擎的候选里必须真有这一条（景区词库生效的直接证据）。
        assert!(
            k.candidates.iter().any(|c| c.text == *expect),
            "{pinyin} 的候选里没有 {expect:?}：{:?}",
            k.candidates.iter().map(|c| c.text.clone()).collect::<Vec<_>>()
        );
        let idx = k
            .candidates
            .iter()
            .position(|c| c.text == *expect)
            .unwrap();
        assert!(click_candidate(&ctx, &mut k, scr, idx), "候选 {idx} 点不到");
        assert!(
            k.text.ends_with(expect),
            "点完 {expect:?} 后输入框应已上屏：{:?}",
            k.text
        );
        sentence.push_str(expect);
        idle(&ctx, &mut k, scr);
    }
    // 最后再点一个「吗」收句（拼音 ma，首选即「吗」或「嘛」——用候选里挑）。
    type_pinyin(&ctx, &mut k, scr, "ma");
    let ma_idx = k
        .candidates
        .iter()
        .position(|c| c.text == "吗")
        .expect("ma 的候选里应有「吗」");
    assert!(click_candidate(&ctx, &mut k, scr, ma_idx));
    sentence.push('吗');

    assert_eq!(k.text, sentence, "输入框里的整句应与逐段上屏结果一致");
    assert!(sentence.chars().count() >= 10, "整句至少十个字：{sentence}");

    // 点「发送」：这时没有未上屏拼音，应当把整句发出去。
    idle(&ctx, &mut k, scr);
    assert!(!k.ask_pending_pinyin(), "拼音都已上屏，发送不应被拦");
    click_send(&ctx, &mut k, scr);
    assert_eq!(
        k.sent.as_deref(),
        Some(sentence.as_str()),
        "点发送后发出的应当就是这句中文"
    );
}

#[test]
fn space_and_digit_keys_select_candidates_like_a_real_ime() {
    // 生产习惯：组字时「空格」上屏首选、「1..9」选第 n 个 —— 都是屏幕键盘上的键。
    //
    // 为什么先打 jianglangshan 再打 menpiao：本进程里 `initialize` 只做一次，
    // session 在 Windows 上**开机后第一篇字典是空的**（`setup + initialize +
    // start_maintenance` 之后刚创建的 session，第一次 `get_context` 拿不到
    // 候选；重新 `clear_composition + 重放` 或换一个字重打就正常）。这已经是
    // 生产的既有行为 —— 主界面自检（`rime_probe`）和 Linux 上也都是这样过的。
    // 整句用例（第一个跑）天然会先把第一篇字典「热身」掉，这个用例如果一上来
    // 就打 menpiao，撞上的是同一件事，不是词库缺「门票」。先打一句短的
    // jianglangshan（景区词，命中就证明自定义词库已加载），再验空格 / 数字键。
    let ctx = egui::Context::default();
    let scr = screen(1280.0, 800.0);
    let mut k = engine_kiosk();
    idle(&ctx, &mut k, scr);
    let lang = k.lang_rect.expect("键盘上要有中/英键");
    assert_hit_panel(&k, "中/英键", lang);
    click_pos(&ctx, &mut k, scr, lang.center());
    idle(&ctx, &mut k, scr);

    type_pinyin(&ctx, &mut k, scr, "jianglangshan");
    assert!(k.candidates.iter().any(|c| c.text == "江郎山"), "候选缺「江郎山」");
    assert!(click_key(&ctx, &mut k, scr, "1"), "数字键要能选候选");
    assert!(k.text.ends_with("江郎山"), "数字键应上屏「江郎山」：{:?}", k.text);

    // 空格上屏首选：换个词，避免上一段候选状态影响。
    type_pinyin(&ctx, &mut k, scr, "menpiao");
    assert!(
        k.candidates.iter().any(|c| c.text == "门票"),
        "候选缺「门票」：text={:?} typed={:?} preedit={:?} 候选={:?}",
        k.text,
        k.cn_typed(),
        k.preedit,
        k.candidates.iter().map(|c| c.text.clone()).collect::<Vec<_>>()
    );
    assert!(click_key(&ctx, &mut k, scr, "空格"), "屏幕键盘上要有空格键");
    assert!(k.text.ends_with("门票"), "空格应上屏「门票」：{:?}", k.text);
}
