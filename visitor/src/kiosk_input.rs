//! 游客「输入框 + 上滑虚拟键盘」的纯逻辑（不碰界面，CI 可单测）。
//!
//! 景区公用机现场没有键盘、也不该拉起系统输入法，所以游客打字全靠这块
//! 自绘键盘：点输入框 → 键盘从底部滑上来，输入框跟着抬到键盘上方（微信式）。
//!
//! 这里只放三样能单独验证的东西：
//! * 键盘布局（字母 / 符号 / 常用词三层）与按键语义 [`apply`]；
//! * 键盘面板高度 [`panel_height`]——输入框上抬的位置就按它算；
//! * 两个「收起」判定：[`input_click_toggles_open`]（空输入再点一下收起）、
//!   [`tap_is_outside`]（点键盘与输入条以外的空白处收起）。
//!
//! 说明（如实）：键盘是自绘的，**不走系统输入法，不支持拼音/手写等中文合成输入**。
//! 能打的是英文字母（大小写）、数字、中英文标点、空格，外加一层「常用词」胶囊
//! （点一下把词追加进输入框，词本身可以继续用退格删改）。中文自由造句不在能力范围内，
//! 界面上也如实标注。

/// 输入框最多能打多少字（防止公用机上有人一直按）。
pub const MAX_ASK_LEN: usize = 120;

/// 键盘滑出 / 收起的动画时长（秒）。用 egui 的 `animate_value_with_time` 插值。
pub const ANIM_SECS: f32 = 0.20;

/// 键盘单行按键的高度（逻辑像素）。
pub const ROW_H: f32 = 52.0;

/// 行间距。
pub const GAP: f32 = 6.0;

/// 最下面功能行（大写 / 空格 / 退格 / 收起 / 发送…）的高度。
pub const FUNC_H: f32 = 44.0;

/// 键盘面板内边距（上下各一份）。
pub const PAD: f32 = 8.0;

/// 面板最多占屏幕高度的比例：小窗口 / 非全屏时键盘也不会把消息区吃光。
pub const MAX_SCREEN_RATIO: f32 = 0.45;

/// 面板最小高度，避免极端窄屏上压成一条线。
pub const MIN_PANEL_H: f32 = 160.0;

/// 键盘层：字母数字 / 符号（含中文标点）/ 常用词。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Layer {
    #[default]
    Alpha,
    Symbol,
    Word,
}

/// 键盘上的一个键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskKey {
    /// 打一个字符（字母按 [`apply`] 的 `shift` 转大小写）。
    Char(char),
    /// 大小写开关。
    Shift,
    /// 字母数字 / 符号层切换。
    Sym,
    /// 切换到常用词层。
    Word,
    /// 退格。
    Back,
    /// 清空。
    Clear,
    /// 打一个空格。
    Space,
    /// 追加第 n 个常用词。
    Phrase(usize),
    /// 收起键盘。
    Hide,
    /// 发送。
    Send,
}

/// 字母层前三行按手机九宫格的习惯排；第四行是字母 + 三个最常用英文标点。
/// 大写不单独占键，由 `shift` 开关转换（同密码键盘的做法）。
pub fn letter_rows() -> [[char; 10]; 4] {
    [
        ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'],
        ['q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p'],
        ['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l', '\''],
        ['z', 'x', 'c', 'v', 'b', 'n', 'm', ',', '.', '?'],
    ]
}

/// 符号层：前三行覆盖全部可打印 ASCII 符号，第四行是中文常用标点。
///
/// 中文标点是**直接打出来的字符**（不是输入法），所以「，。？！」这类
/// 游客最常用的标点可以点；但一个汉字的词还得走常用词层。
pub fn symbol_rows() -> [[char; 10]; 4] {
    [
        ['!', '@', '#', '$', '%', '^', '&', '*', '(', ')'],
        ['-', '_', '=', '+', '[', ']', '{', '}', '|', '\\'],
        [';', ':', '"', '<', '>', '/', '`', '~', '\'', ' '],
        ['，', '。', '？', '！', '、', '；', '：', '（', '）', '《'],
    ]
}

/// 常用词层（每行 5 个，点一下追加进输入框）。
///
/// 这是「中文自由输入做不到」时的兜底：常用问句里的词点着拼，
/// 拼完仍可退格删改、和英文数字混着打。
pub const WORDS: [&str; 10] = [
    "你好", "谢谢", "多少钱", "在哪里", "怎么走",
    "有什么", "好吃的", "好玩的", "开放时间", "门票",
];

/// 常用词层一行几个。
pub const WORDS_PER_ROW: usize = 5;

/// 当前层有多少行字符键（不含功能行）。
pub fn row_count(layer: Layer) -> usize {
    match layer {
        Layer::Alpha => letter_rows().len(),
        Layer::Symbol => symbol_rows().len(),
        Layer::Word => (WORDS.len() + WORDS_PER_ROW - 1) / WORDS_PER_ROW,
    }
}

/// 界面按行取键：返回这一层每一行的键，渲染与点击逻辑共用同一份定义。
pub fn rows_for(layer: Layer) -> Vec<Vec<AskKey>> {
    match layer {
        Layer::Alpha => letter_rows()
            .iter()
            .map(|row| row.iter().map(|&c| AskKey::Char(c)).collect())
            .collect(),
        Layer::Symbol => symbol_rows()
            .iter()
            .map(|row| row.iter().map(|&c| AskKey::Char(c)).collect())
            .collect(),
        Layer::Word => {
            let mut rows: Vec<Vec<AskKey>> = Vec::new();
            for (i, _) in WORDS.iter().enumerate() {
                if i % WORDS_PER_ROW == 0 {
                    rows.push(Vec::new());
                }
                rows.last_mut().unwrap().push(AskKey::Phrase(i));
            }
            rows
        }
    }
}

/// 键盘面板的自然高度（按行数算，不含屏幕上限）。
pub fn natural_height(layer: Layer) -> f32 {
    (row_count(layer) as f32 * (ROW_H + GAP)) + FUNC_H + PAD * 2.0
}

/// 键盘面板的实际高度：自然高度夹在 [`MIN_PANEL_H`] 与屏幕的
/// [`MAX_SCREEN_RATIO`] 之间。输入框上抬的距离就用这个值。
///
/// 全屏 / 非全屏、窗口大小变化时都按当前 `screen_h` 重新算，
/// 所以成品不会在切换全屏后盖住输入框。
pub fn panel_height(screen_h: f32, layer: Layer) -> f32 {
    let cap = (screen_h * MAX_SCREEN_RATIO).max(MIN_PANEL_H);
    natural_height(layer).clamp(MIN_PANEL_H, cap)
}

/// 每一行字符键实际能用的高度。
///
/// 正常屏幕（全屏 1080 / 窗口 720 / 640）就是 [`ROW_H`]；只有屏幕矮到
/// `panel_height` 被 [`MAX_SCREEN_RATIO`] 压下来时，才按剩余空间把行高压小，
/// 保证「字符行 + 功能行」不会被面板底边裁掉（发送键永远点得到）。
pub fn key_row_height(screen_h: f32, layer: Layer) -> f32 {
    let n = row_count(layer) as f32;
    let panel = panel_height(screen_h, layer);
    let usable = panel - FUNC_H - PAD * 2.0 - GAP * n;
    (usable / n).clamp(8.0, ROW_H)
}

/// 按一个键改输入串。返回 true 表示内容变了（界面据此重绘 / 清空提示）。
///
/// 只在这里改文本，界面不自己拼字符串，CI 才能直接验证「按键 → 输入内容」。
pub fn apply(input: &mut String, key: AskKey, shift: &mut bool) -> bool {
    match key {
        AskKey::Char(c) => {
            if input.chars().count() >= MAX_ASK_LEN {
                return false;
            }
            input.push(if *shift { c.to_ascii_uppercase() } else { c });
            true
        }
        AskKey::Space => apply(input, AskKey::Char(' '), shift),
        AskKey::Phrase(i) => match WORDS.get(i) {
            Some(w) => {
                if input.chars().count() >= MAX_ASK_LEN {
                    return false;
                }
                input.push_str(w);
                true
            }
            None => false,
        },
        AskKey::Shift => {
            *shift = !*shift;
            false
        }
        AskKey::Back => input.pop().is_some(),
        AskKey::Clear => {
            if input.is_empty() {
                return false;
            }
            input.clear();
            true
        }
        // 切层 / 收起 / 发送不改内容，由界面处理。
        AskKey::Sym | AskKey::Word | AskKey::Hide | AskKey::Send => false,
    }
}

/// 点输入框这一下的结果：true = 打开键盘，false = 收起键盘。
///
/// 微信式规则：键盘没开 → 点一下打开；键盘开着且输入框里**已有字** → 保持打开
/// （不会因为误触把键盘收掉）；键盘开着且输入框是空的 → 再点一下收起。
pub fn input_click_toggles_open(open: bool, has_text: bool) -> bool {
    if !open {
        true
    } else {
        has_text
    }
}

/// 点击位置是否落在「键盘 + 输入条」以外的区域。
///
/// rect 用 `(min_x, min_y, max_x, max_y)` 传，方便不依赖 egui 类型直接单测。
pub fn tap_is_outside(
    pos: (f32, f32),
    keyboard: (f32, f32, f32, f32),
    compose: (f32, f32, f32, f32),
) -> bool {
    fn inside(p: (f32, f32), r: (f32, f32, f32, f32)) -> bool {
        p.0 >= r.0 && p.0 <= r.2 && p.1 >= r.1 && p.1 <= r.3
    }
    !inside(pos, keyboard) && !inside(pos, compose)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(layer: Layer) -> Vec<char> {
        rows_for(layer)
            .iter()
            .flatten()
            .filter_map(|k| match k {
                AskKey::Char(c) => Some(*c),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn letters_digits_and_shift_cover_both_cases() {
        let mut input = String::new();
        let mut shift = false;
        for c in ['h', 'e', 'l', 'l', 'o'] {
            assert!(apply(&mut input, AskKey::Char(c), &mut shift));
        }
        apply(&mut input, AskKey::Shift, &mut shift);
        apply(&mut input, AskKey::Char('a'), &mut shift);
        assert_eq!(input, "helloA");
        // 数字和标点不受大小写影响
        apply(&mut input, AskKey::Char('1'), &mut shift);
        apply(&mut input, AskKey::Char(','), &mut shift);
        assert_eq!(input, "helloA1,");

        let mut chars = collect(Layer::Alpha);
        for c in 'a'..='z' {
            assert!(chars.contains(&c), "字母层缺 {c}");
        }
        for c in '0'..='9' {
            assert!(chars.contains(&c), "字母层缺数字 {c}");
        }
        assert_eq!(chars.len(), 40);
    }

    #[test]
    fn every_printable_ascii_is_typable() {
        let mut keys: Vec<char> = collect(Layer::Alpha);
        keys.extend(collect(Layer::Symbol));
        keys.retain(|c| c.is_ascii()); // 中文标点另有用例，这里只看英文键盘范围
        keys.push(' ');
        keys.sort_unstable();
        keys.dedup();
        // 大写由 Shift 开关生成，所以按键集合是 95 个可打印 ASCII 去掉 26 个大写。
        assert_eq!(keys.len(), 69, "按键集合应为 69 个（大写由开关生成）");
        let reachable: std::collections::HashSet<char> = keys
            .iter()
            .flat_map(|&c| [c, c.to_ascii_uppercase()])
            .collect();
        for c in (32u8..=126).map(char::from) {
            assert!(reachable.contains(&c), "点不出来：{c:?}");
        }
    }

    #[test]
    fn chinese_punctuation_keys_exist() {
        let sym = collect(Layer::Symbol);
        for c in ['，', '。', '？', '！', '、', '；', '：', '（', '）', '《'] {
            assert!(sym.contains(&c), "符号层缺中文标点 {c}");
        }
        // 中文标点确实能打进输入框，且 shift 不会把它弄坏。
        let mut input = String::new();
        let mut shift = true;
        apply(&mut input, AskKey::Sym, &mut shift);
        for k in rows_for(Layer::Symbol).last().unwrap().iter().take(4) {
            assert!(apply(&mut input, *k, &mut shift));
        }
        assert_eq!(input, "，。？！");
        assert!(shift, "切层不翻转大小写开关");
    }

    #[test]
    fn backspace_clear_and_length_cap() {
        let mut input = String::new();
        let mut shift = false;
        for _ in 0..(MAX_ASK_LEN + 5) {
            apply(&mut input, AskKey::Char('x'), &mut shift);
        }
        assert_eq!(input.chars().count(), MAX_ASK_LEN, "超过上限不再追加");
        assert!(!apply(&mut input, AskKey::Char('y'), &mut shift));
        assert!(apply(&mut input, AskKey::Back, &mut shift));
        assert_eq!(input.chars().count(), MAX_ASK_LEN - 1);
        assert!(apply(&mut input, AskKey::Clear, &mut shift));
        assert!(input.is_empty());
        assert!(!apply(&mut input, AskKey::Clear, &mut shift), "空串再清空不算变化");
        assert!(!apply(&mut input, AskKey::Back, &mut shift));
    }

    #[test]
    fn word_layer_appends_common_phrases_and_edits() {
        let mut input = String::new();
        let mut shift = false;
        // 常用词按行铺开，每行不超过 5 个。
        let rows = rows_for(Layer::Word);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.len() <= WORDS_PER_ROW));
        assert!(apply(&mut input, AskKey::Phrase(0), &mut shift));
        assert!(apply(&mut input, AskKey::Phrase(3), &mut shift));
        assert_eq!(input, "你好在哪里");
        // 点完还能退格，和英文数字混打也没问题。
        apply(&mut input, AskKey::Char('?'), &mut shift);
        assert_eq!(input, "你好在哪里?");
        assert!(!apply(&mut input, AskKey::Phrase(999), &mut shift), "越界词号不应崩溃");
    }

    #[test]
    fn key_rows_and_function_row_always_fit_inside_panel() {
        // 全屏 1080、窗口 720 / 640、很矮的 480 都要放得下（发送键不能被裁）。
        for h in [1080.0, 720.0, 640.0, 480.0, 360.0] {
            for layer in [Layer::Alpha, Layer::Symbol, Layer::Word] {
                let kh = key_row_height(h, layer);
                let need = row_count(layer) as f32 * (kh + GAP) + FUNC_H + PAD * 2.0;
                assert!(
                    need <= panel_height(h, layer) + 0.01,
                    "{h} {layer:?}：键盘内容 {need} 超出面板 {}",
                    panel_height(h, layer)
                );
                assert!(kh > 0.0);
            }
        }
        // 正常全屏上不缩水：行高就是 ROW_H。
        assert_eq!(key_row_height(1080.0, Layer::Alpha), ROW_H);
    }

    #[test]
    fn panel_height_positive_and_capped_on_any_screen() {
        for (kh, layer) in [
            (320.0, Layer::Alpha),
            (800.0, Layer::Alpha),
            (1000.0, Layer::Symbol),
            (1000.0, Layer::Word),
            (4000.0, Layer::Alpha),
        ] {
            let h = panel_height(kh, layer);
            assert!(h >= MIN_PANEL_H, "屏幕 {kh} 上键盘太矮：{h}");
            assert!(h <= (kh * MAX_SCREEN_RATIO).max(MIN_PANEL_H) + 0.01, "屏幕 {kh} 上键盘太高：{h}");
            assert!(h > 0.0);
        }
        // 常用词层比字母层矮：层切换后输入框跟着落下来一点。
        assert!(natural_height(Layer::Word) < natural_height(Layer::Alpha));
        // 动画时长必须是正数，否则滑出没有过程。
        assert!(ANIM_SECS > 0.0);
    }

    #[test]
    fn input_click_toggles_open_wechat_style() {
        // 键盘没开：点输入框 → 打开。
        assert!(input_click_toggles_open(false, false));
        assert!(input_click_toggles_open(false, true));
        // 键盘开着、输入框有字：再点不会收起（避免误触）。
        assert!(input_click_toggles_open(true, true));
        // 键盘开着、输入框空：再点一下收起。
        assert!(!input_click_toggles_open(true, false));
    }

    #[test]
    fn blank_tap_outside_keyboard_and_compose_collapses() {
        let kb = (0.0, 700.0, 1280.0, 1000.0);
        let bar = (0.0, 640.0, 1280.0, 700.0);
        assert!(tap_is_outside((400.0, 300.0), kb, bar), "点消息区应判定为空白处");
        assert!(!tap_is_outside((400.0, 800.0), kb, bar), "点键盘不算空白处");
        assert!(!tap_is_outside((400.0, 660.0), kb, bar), "点输入条不算空白处");
        assert!(!tap_is_outside((0.0, 700.0), kb, bar), "边界算在键盘内");
    }
}
