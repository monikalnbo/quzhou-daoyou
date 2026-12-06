//! 游客「输入框 + 上滑虚拟键盘」的纯逻辑（不碰界面，CI 可单测）。
//!
//! 现场形态：景区公用机不接实体键盘。输入法策略是**有系统输入法用系统，
//! 没有才用内置键盘**（判定在 `sanguai_ui::input_mode`）：
//!
//! * **系统路径**（Windows 上自动探测到 `osk.exe` / 触控键盘）：输入区就是普通
//!   输入框，点它拉起系统软键盘，中文交给系统输入法 —— 这套自绘键盘**不出现**；
//! * **内置路径**（没探测到 / Linux / 管理员强制）：就是这里这套 —— 点输入框
//!   → 键盘从底部滑上来，输入框跟着抬到键盘上方（微信式），字母数字标点都能打。
//!
//! 这里只放三样能单独验证的东西：
//! * 键盘布局（字母 / 符号 / 常用词三层）与按键语义 [`apply`]；
//! * 键盘面板高度 [`panel_height`]——输入框上抬的位置就按它算；
//! * 两个「收起」判定：[`input_click_toggles_open`]（空输入再点一下收起）、
//!   [`tap_is_outside`]（点键盘与输入条以外的空白处收起）。
//!
//! 中文两条路（界面上按平台分）：
//! * Windows：中文交给系统输入法（微软拼音），egui/winit 把 preedit / commit 送进
//!   输入框，自绘键盘只负责英文、数字、标点；
//! * Linux：系统输入法（fcitx5 / ibus）接不稳，这里自绘一层简化拼音候选
//!   （纯逻辑在 [`crate::cn_input`]，词库文件 `visitor/data/pinyin_common.tsv`）。
//!   冷僻字、人名、方言词打不出，界面上如实标注。
//!
//! 键盘往输入框写字统一走 [`crate::cn_input::replace_before`]（按光标插入 / 替换），
//! 所以句子中间接着打也不会把后半句冲掉；光标 / 选区 / 剪贴板仍是 `egui::TextEdit`
//! 自己管，两个平台共用同一套编辑逻辑，差别只在「字符从哪来」。

/// 输入框最多能打多少字（防止公用机上有人一直按）。
pub const MAX_ASK_LEN: usize = 120;

/// 键盘滑出 / 收起的动画时长（秒）。用 egui 的 `animate_value_with_time` 插值。
pub const ANIM_SECS: f32 = 0.20;

/// 键盘单行按键的高度（逻辑像素）。
pub const ROW_H: f32 = 52.0;

/// **纵向**行间距 —— 这是 egui `item_spacing.y` 的真实值（主题里 `SP2`）。
///
/// v0.5.9 修的就是这里：以前算面板高度用的是随手定的 6，而 egui 纵向布局每放完
/// 一个控件会**自动**再走一个 `item_spacing.y`（=8），代码里还额外 `add_space(6)`，
/// 结果键盘真实内容比面板高 8–10 px，最底下的功能行（发送/收起）被面板裁掉半截。
/// 现在处处按这个真实值算，并且不再额外加空行。
pub const V_GAP: f32 = 8.0;

/// **横向**按键之间的视觉间隙（同一行里两个键之间）。
///
/// 生产界面把 `ui.spacing().item_spacing.x` 也设成这个值，算键宽和实际排版才一致；
/// 以前公式按 3 算、实际间距是 8，10 个键的行比可用宽度多出 45 px，
/// 最右一列被挤出面板（CI run 47556568059 的实测：p 键右沿 1303 > 1280）。
pub const H_GAP: f32 = 3.0;

/// 最下面功能行（大写 / 空格 / 退格 / 收起 / 发送…）的高度。
pub const FUNC_H: f32 = 44.0;

/// 键盘面板内边距（上下各一份；左右另用 [`PAD_X`]）。
pub const PAD: f32 = 8.0;

/// 键盘面板内容区左右内边距（生产界面 `Frame::inner_margin` 的 x 分量 = `SP3`）。
pub const PAD_X: f32 = 12.0;

/// 字符行被压到极限时也不低于这个高度，再矮就不让压面板了。
///
/// 取 egui **实际能排出来的最小键高**：按键是 `Button`，高度 = 一行字（主题
/// `T_BODY` 15.5 的行高约 22 px）+ 上下 `button_padding` 各 8 px ≈ 38 px。
/// 早先写 8 只是「理论上能压」，但 `min_size` 只是下限——真排的时候键还是
/// 38 px 高，面板按 8 算就会矮 20–30 px，最底的功能行又被裁（run 47607280188
/// 在 720×600 + 候选条上实测：公式 270，egui 实际要 290）。所以下界必须等于
/// 真能排出来的高度，压缩的余地只存在于 38–52 之间。
pub const MIN_ROW_H: f32 = 38.0;

/// 面板最多占屏幕高度的比例：小窗口 / 非全屏时键盘也不会把消息区吃光。
pub const MAX_SCREEN_RATIO: f32 = 0.45;

/// 面板最小高度，避免极端窄屏上压成一条线。
pub const MIN_PANEL_H: f32 = 160.0;

/// Linux 中文候选条的高度（键盘最上一行：拼音回显 + 候选字/词）。
pub const CAND_H: f32 = 38.0;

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
    /// 中文 / 英文切换（只在 Linux 的自绘拼音输入里出现）。
    Lang,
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
    natural_height_with(layer, 0.0)
}

/// 自然高度 + 额外一行（Linux 中文候选条）。`extra` 是那一行的键高，间距另加。
///
/// v0.5.9 起这里用**真实**的纵向间距 [`V_GAP`]（egui `item_spacing.y`），不再用
/// 随手定的 6；`extra` 行前面那一截间距也是 `V_GAP`。这样 `natural_height_with`
/// 和 egui 实际排出来的高度一致，面板按它开就不会再把功能行切掉。
pub fn natural_height_with(layer: Layer, extra: f32) -> f32 {
    let extra = if extra > 0.0 { extra + V_GAP } else { 0.0 };
    (row_count(layer) as f32 * (ROW_H + V_GAP)) + FUNC_H + PAD * 2.0 + extra
}

/// 键盘面板的实际高度：自然高度夹在 [`MIN_PANEL_H`] 与屏幕的
/// [`MAX_SCREEN_RATIO`] 之间。输入框上抬的距离就用这个值。
///
/// 全屏 / 非全屏、窗口大小变化时都按当前 `screen_h` 重新算，
/// 所以成品不会在切换全屏后盖住输入框。
pub fn panel_height(screen_h: f32, layer: Layer) -> f32 {
    panel_height_with(screen_h, layer, 0.0)
}

/// 带候选条的面板高度（Linux 中文模式）。上限仍是屏幕的 [`MAX_SCREEN_RATIO`]，
/// 矮屏上候选条优先保住（它只有一行），字符行由 [`key_row_height_with`] 压。
///
/// v0.5.9：下界不再是死值 [`MIN_PANEL_H`]，而是「字符行压到 [`MIN_ROW_H`] 时
/// 仍然放得下的最小高度」——正常屏幕两者一样；只有屏幕矮到 45% 上限比它更低时，
/// 才以「放得下」为准，宁可多占一点点，也不让最底下的功能行被裁。
pub fn panel_height_with(screen_h: f32, layer: Layer, extra: f32) -> f32 {
    let cap = (screen_h * MAX_SCREEN_RATIO).max(MIN_PANEL_H);
    natural_height_with(layer, extra)
        .min(cap)
        .max(min_panel_to_fit(layer, extra))
}

/// 字符行压到 [`MIN_ROW_H`] 时，键盘内容的最小高度（上下内边距 / 功能行 / 各行间距都算上）。
pub fn min_panel_to_fit(layer: Layer, extra: f32) -> f32 {
    let n = row_count(layer) as f32;
    let extra_h = if extra > 0.0 { extra + V_GAP } else { 0.0 };
    n * (MIN_ROW_H + V_GAP) + FUNC_H + PAD * 2.0 + extra_h
}

/// 按当前面板高度排版时，键盘内容的真实高度（egui 纵向布局的口径）。
///
/// 面板拿这个值开高就保证内容不会被底边裁掉；正常情形下它就等于面板高度，
/// 只有行高被压到 [`MIN_ROW_H`] 下限时才会略小于内容（那种屏幕已经矮到极限）。
pub fn content_height_with(screen_h: f32, layer: Layer, extra: f32) -> f32 {
    let n = row_count(layer) as f32;
    let extra_h = if extra > 0.0 { extra + V_GAP } else { 0.0 };
    n * (key_row_height_with(screen_h, layer, extra) + V_GAP) + FUNC_H + PAD * 2.0 + extra_h
}

/// 一行 `n` 个键在可用宽度 `avail` 里，每个键应占的宽度（扣掉键间横向间距 [`H_GAP`]）。
///
/// 下限 24 px 与按键 `min_size` 一致：屏幕太窄、10 个键挤不下 24 px 时宁可让这一行
/// 横向滚动/裁一点，也不把键压成点不中的细条。
pub fn key_width(avail: f32, n: usize) -> f32 {
    if n == 0 {
        return avail;
    }
    let n = n as f32;
    ((avail - H_GAP * (n - 1.0)) / n).max(24.0)
}

/// 每一行字符键实际能用的高度。
///
/// 正常屏幕（全屏 1080 / 窗口 720 / 640）就是 [`ROW_H`]；只有屏幕矮到
/// `panel_height` 被 [`MAX_SCREEN_RATIO`] 压下来时，才按剩余空间把行高压小，
/// 保证「字符行 + 功能行」不会被面板底边裁掉（发送键永远点得到）。
pub fn key_row_height(screen_h: f32, layer: Layer) -> f32 {
    key_row_height_with(screen_h, layer, 0.0)
}

/// 同上，但面板里多一行（候选条）：先扣掉候选条那一行，再压字符行。
///
/// v0.5.9 起用真实的纵向间距 [`V_GAP`]；字符行之间共 `n` 段间距（每行后面一段，
/// 功能行前面那一段正是最后一行的后间距），候选条前面再一段，与
/// [`natural_height_with`] 严格互逆。
pub fn key_row_height_with(screen_h: f32, layer: Layer, extra: f32) -> f32 {
    let n = row_count(layer) as f32;
    let panel = panel_height_with(screen_h, layer, extra);
    let extra_h = if extra > 0.0 { extra + V_GAP } else { 0.0 };
    let usable = panel - FUNC_H - PAD * 2.0 - V_GAP * n - extra_h;
    (usable / n).clamp(MIN_ROW_H, ROW_H)
}

/// 按一个键改输入串（追加到末尾）。返回 true 表示内容变了。
///
/// 保留这个签名给「没有光标概念」的调用方和单测；界面实际走 [`apply_at`]，
/// 按真实光标位置插字 —— 两者共用 [`crate::cn_input::replace_before`]，
/// 不会出现「键盘走一套、候选走另一套」的问题。
pub fn apply(input: &mut String, key: AskKey, shift: &mut bool) -> bool {
    let mut cursor = input.chars().count();
    apply_at(input, &mut cursor, key, shift)
}

/// 按一个键，在**光标处**改输入串，并同步光标位置。
///
/// 只在这里改文本，界面不自己拼字符串，CI 才能直接验证「按键 → 输入内容」。
/// 光标由调用方从 `egui::TextEdit` 的 state 里取 / 存：键盘按光标插字，
/// 选区、粘贴、Ctrl+A 这些仍交给 `TextEdit` 自己处理。
pub fn apply_at(input: &mut String, cursor: &mut usize, key: AskKey, shift: &mut bool) -> bool {
    use crate::cn_input;
    match key {
        AskKey::Char(c) => {
            if input.chars().count() >= MAX_ASK_LEN {
                return false;
            }
            let c = if *shift { c.to_ascii_uppercase() } else { c };
            let s = c.to_string();
            *cursor = cn_input::replace_before(input, *cursor, 0, &s, MAX_ASK_LEN);
            true
        }
        AskKey::Space => apply_at(input, cursor, AskKey::Char(' '), shift),
        AskKey::Phrase(i) => match WORDS.get(i) {
            Some(w) => {
                if input.chars().count() >= MAX_ASK_LEN {
                    return false;
                }
                *cursor = cn_input::replace_before(input, *cursor, 0, w, MAX_ASK_LEN);
                true
            }
            None => false,
        },
        AskKey::Shift => {
            *shift = !*shift;
            false
        }
        AskKey::Back => {
            let before = *cursor;
            *cursor = cn_input::delete_before(input, *cursor);
            *cursor != before
        }
        AskKey::Clear => {
            if input.is_empty() {
                *cursor = 0;
                return false;
            }
            input.clear();
            *cursor = 0;
            true
        }
        // 切层 / 切语言 / 收起 / 发送不改内容，由界面处理。
        AskKey::Sym | AskKey::Word | AskKey::Lang | AskKey::Hide | AskKey::Send => false,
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
        // 判定用 `content_height_with`：那是 egui 纵向布局的真实口径（行高 + 间距 +
        // 功能行 + 上下内边距），不能再用「我以为是 6」的旧模型。
        for h in [1080.0, 1000.0, 720.0, 640.0, 480.0, 360.0] {
            for layer in [Layer::Alpha, Layer::Symbol, Layer::Word] {
                for extra in [0.0, CAND_H] {
                    let panel = panel_height_with(h, layer, extra);
                    let need = content_height_with(h, layer, extra);
                    assert!(
                        need <= panel + 0.01,
                        "屏幕 {h} {layer:?} extra={extra}：键盘内容 {need} 超出面板 {panel}"
                    );
                    assert!(key_row_height_with(h, layer, extra) >= MIN_ROW_H);
                }
            }
        }
        // 正常全屏上不缩水：行高就是 ROW_H。
        assert_eq!(key_row_height(1080.0, Layer::Alpha), ROW_H);
        assert_eq!(key_row_height(1000.0, Layer::Alpha), ROW_H);
    }

    /// v0.5.9 回归：1600×1000 与 1920×1080 两块屏，每层（含中文候选条）都要
    /// 「键盘内容真实高度 ≤ 面板高度 ≤ 屏幕高度」，即最底一行 bottom 不会越界。
    ///
    /// 这是任务要求的那份数值证据的核心：旧公式（行间距按 6、代码里再 add_space(6)）
    /// 算出来比面板高 8–10 px，正是「功能行只露一半」的根因。
    #[test]
    fn keyboard_fits_1600x1000_and_1920x1080() {
        for (w, h) in [(1600.0_f32, 1000.0_f32), (1920.0, 1080.0)] {
            for layer in [Layer::Alpha, Layer::Symbol, Layer::Word] {
                for extra in [0.0, CAND_H] {
                    let panel = panel_height_with(h, layer, extra);
                    let content = content_height_with(h, layer, extra);
                    assert!(
                        content <= panel + 0.01,
                        "{w}x{h} {layer:?} extra={extra}：内容 {content} > 面板 {panel}"
                    );
                    assert!(
                        panel <= h,
                        "{w}x{h} {layer:?} extra={extra}：面板 {panel} 比屏幕还高"
                    );
                    // 每一行字符键都要按 ROW_H 满高 —— 这两块屏够高，不许靠缩小糊过去。
                    let krow = key_row_height_with(h, layer, extra);
                    assert!(
                        krow >= ROW_H - 0.01,
                        "{w}x{h} {layer:?} extra={extra}：这块屏不该压缩行高（实得 {krow}）"
                    );
                }
            }
        }
    }

    /// 窄屏（720 宽，10 键一行）每个键都不能低于 24 px 可点宽度；
    /// 真到极窄（avail=200，公式算出 17.3 px）时按下限 24 px 排，不继续缩。
    #[test]
    fn narrow_screen_keys_keep_clickable_width() {
        let avail = 720.0 - PAD_X * 2.0;
        let w = key_width(avail, 10);
        assert!(w >= 24.0, "720 宽 10 键不低于 24 px，实得 {w}");
        assert_eq!(key_width(200.0, 10), 24.0, "极窄 10 键应按下限 24 px 排");
        // 正常宽屏按公式均分：10 键 + 9 个 H_GAP 正好铺满。
        let w1600 = key_width(1600.0 - PAD_X * 2.0, 10);
        let used = w1600 * 10.0 + H_GAP * 9.0;
        assert!((used - (1600.0 - PAD_X * 2.0)).abs() < 0.01, "键宽应铺满: {used}");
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
            let cap = (kh * MAX_SCREEN_RATIO).max(MIN_PANEL_H);
            // v0.5.9：矮屏上「放得下功能行」优先于 45% 上限，所以上界是
            // max(比例上限, 按 MIN_ROW_H 排出来的最小可容纳高度)。
            let fit = min_panel_to_fit(layer, 0.0);
            assert!(h >= MIN_PANEL_H, "屏幕 {kh} 上键盘太矮：{h}");
            assert!(
                h <= cap.max(fit) + 0.01,
                "屏幕 {kh} 上键盘太高：{h}（上限 {}）",
                cap.max(fit)
            );
            assert!(h > 0.0);
        }
        // 常用词层比字母层矮：层切换后输入框跟着落下来一点。
        assert!(natural_height(Layer::Word) < natural_height(Layer::Alpha));
        // 动画时长必须是正数，否则滑出没有过程。
        assert!(ANIM_SECS > 0.0);
    }

    #[test]
    fn apply_at_inserts_at_cursor_not_only_at_end() {
        // 光标停在「去玩」中间：字母键插在光标处，退格删光标前一个字。
        let mut input = String::from("去玩");
        let mut cursor = 1;
        let mut shift = false;
        assert!(apply_at(&mut input, &mut cursor, AskKey::Char('a'), &mut shift));
        assert_eq!(input, "去a玩");
        assert_eq!(cursor, 2);
        assert!(apply_at(&mut input, &mut cursor, AskKey::Back, &mut shift));
        assert_eq!(input, "去玩");
        assert_eq!(cursor, 1);
        // 常用词也是插在光标处，不是追加。
        assert!(apply_at(&mut input, &mut cursor, AskKey::Phrase(0), &mut shift));
        assert_eq!(input, "去你好玩");
        assert_eq!(cursor, 3);
        // 清空把光标归零。
        assert!(apply_at(&mut input, &mut cursor, AskKey::Clear, &mut shift));
        assert_eq!(input, "");
        assert_eq!(cursor, 0);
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
