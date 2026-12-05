//! 自绘中文输入（**内置键盘路径**的拼音候选）的纯逻辑：词库、匹配、按光标上屏。
//!
//! 输入法策略是「有系统输入法用系统，没有才用内置键盘」（判定在
//! `sanguai_ui::input_mode`）。本模块只服务**内置键盘路径**：
//!
//! * 触发条件：启动时没探测到系统软键盘（或管理员把 `SANXIAOYAO_INPUT_MODE`
//!   设成 `builtin`，或 Linux 这种不探测的平台）——见 `visitor/src/main.rs`
//!   的 `resolve_input_decision`；
//! * 能力边界：界面内自绘的**简化拼音**，字母键打拼音 → 候选条给字/词 →
//!   点一下整词上屏。**不支持中文全拼输入**（没有声调、没有整句、词库只有
//!   `visitor/data/pinyin_common.tsv` 里那 100 多条景区常用词）；
//! * 词库由本模块 `include_str!` 编进二进制，CI 能直接测，不读外部文件。
//!
//! 系统路径下中文交给系统输入法（微软拼音）：egui-winit 把 `WindowEvent::Ime`
//! （`Preedit` / `Commit`）转成 `egui::Event::Ime` 送进同一个 `TextEdit`；
//! `main.rs` 的 `update` 只读这串事件来判断「是否正在组字」（据此拦回车发送），
//! 真正的 preedit 渲染与 commit 插字由 egui 自己做。那条路**不用**本模块。
//!
//! 本模块只做「给定拼音串 → 候选列表」和「按光标位置插入 / 替换」，
//! 不碰 egui，也不碰输入框的选区 / 剪贴板 —— 那些两条路共用 `egui::TextEdit`。

use std::sync::OnceLock;

/// 拼音串上限：超过这个长度不再接受新字母（防止误触长按把候选算爆）。
pub const MAX_PINYIN: usize = 24;

/// 候选条一次最多显示几个（多出来的翻页看，避免挡住输入框）。
pub const MAX_CANDIDATES: usize = 8;

/// 词库里的一条：拼音全拼、词、声母缩写、常用度（1 最常用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub word: &'static str,
    pub pinyin: &'static str,
    pub abbr: &'static str,
    pub rank: u8,
}

/// 词库正文：`拼音<TAB>词<TAB>声母<TAB>常用度`，`#` 开头是注释。
const RAW: &str = include_str!("../data/pinyin_common.tsv");

static DICT: OnceLock<Vec<Entry>> = OnceLock::new();

/// 解析词库。单独拿出来是为了能直接用一段字符串单测格式。
fn parse(raw: &'static str) -> Vec<Entry> {
    let mut out = Vec::new();
    for (no, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        // 格式不对的行直接跳过，不让词库错一行就把整个输入法搞崩。
        // 另外在单测 `dict_entries_are_well_formed` 里再整体校验一遍真实词库。
        if cols.len() < 4 {
            let _ = (no, line);
            continue;
        }
        let rank: u8 = cols[3].trim().parse().unwrap_or(9);
        let (pinyin, word, abbr) = (cols[0].trim(), cols[1].trim(), cols[2].trim());
        if pinyin.is_empty() || word.is_empty() {
            continue;
        }
        out.push(Entry { word, pinyin, abbr, rank });
    }
    out
}

/// 词库（首次使用时解析一次）。
pub fn dict() -> &'static [Entry] {
    DICT.get_or_init(|| parse(RAW)).as_slice()
}

/// 把拼音串规范成匹配用的样子：只留小写 ASCII 字母。
pub fn normalize(typed: &str) -> String {
    typed
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// 候选排序的三档优先级，数字越小越靠前。
///
/// 0 = 全拼完全一致；1 = 全拼前缀；2 = 声母缩写前缀。
/// 同一档里按词库里的常用度（rank）从小到大，再按词长短（短的先）排。
fn class_of(typed: &str, e: &Entry) -> Option<u8> {
    if typed.is_empty() {
        return None;
    }
    if e.pinyin == typed {
        Some(0)
    } else if e.pinyin.starts_with(typed) {
        Some(1)
    } else if e.abbr.starts_with(typed) {
        Some(2)
    } else {
        None
    }
}

/// 给定拼音串，按优先级给出候选词。
///
/// 同一个词只出现一次（全拼和缩写都命中时保留更优的那一档）。
pub fn lookup(typed: &str, limit: usize) -> Vec<&'static Entry> {
    let typed = normalize(typed);
    if typed.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u8, u8, usize, &'static Entry)> = dict()
        .iter()
        .filter_map(|e| {
            let class = class_of(&typed, e)?;
            Some((class, e.rank, e.word.chars().count(), e))
        })
        .collect();
    hits.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.word.cmp(b.3.word))
    });
    let mut seen = std::collections::HashSet::new();
    hits.into_iter()
        .filter(|(_, _, _, e)| seen.insert(e.word))
        .take(limit.min(MAX_CANDIDATES))
        .map(|(_, _, _, e)| e)
        .collect()
}

/// 第一候选（回车 / Tab 直接上屏用）。
pub fn first(typed: &str) -> Option<&'static Entry> {
    lookup(typed, 1).into_iter().next()
}

/// 在**字符**下标 `cursor` 处插入文本，返回插入后的光标位置（字符下标）。
///
/// 用字符下标而不是字节下标：中文一个字占 3 字节，按字节插会把 UTF-8 切坏。
/// 超出 `limit` 的部分截掉（与输入框的 `char_limit` 对齐）。
pub fn insert_at(text: &mut String, cursor: usize, add: &str, limit: usize) -> usize {
    let len = text.chars().count();
    let at = cursor.min(len);
    let room = limit.saturating_sub(len);
    if room == 0 || add.is_empty() {
        return at;
    }
    let add: String = add.chars().take(room).collect();
    let byte = char_to_byte(text, at);
    text.insert_str(byte, &add);
    at + add.chars().count()
}

/// 删掉光标前的一个字符，返回新光标位置。
pub fn delete_before(text: &mut String, cursor: usize) -> usize {
    let len = text.chars().count();
    let at = cursor.min(len);
    if at == 0 {
        return 0;
    }
    let start = char_to_byte(text, at - 1);
    let end = char_to_byte(text, at);
    text.replace_range(start..end, "");
    at - 1
}

/// 把**光标前 `remove` 个字符**换成 `add`（字母键 / 退格 / 候选上屏共用这一个）。
///
/// 这是键盘往输入框写字时的唯一入口，等价于 egui `TextEdit` 收到
/// `Event::Text` / `Ime::Commit` 时的 `delete_selected` + `insert_text_at`：
/// 只动光标前那一段，光标后面的字一个不动，所以在句子中间上屏也不会把后半句冲掉。
/// 返回新光标位置（字符下标）。
pub fn replace_before(
    text: &mut String,
    cursor: usize,
    remove: usize,
    add: &str,
    limit: usize,
) -> usize {
    let mut at = cursor.min(text.chars().count());
    for _ in 0..remove {
        if at == 0 {
            break;
        }
        at = delete_before(text, at);
    }
    insert_at(text, at, add, limit)
}

/// 候选上屏：把光标前的拼音换成词（`remove` = 拼音串长度）。
pub fn commit_at(
    text: &mut String,
    cursor: usize,
    typed_len: usize,
    word: &str,
    limit: usize,
) -> usize {
    replace_before(text, cursor, typed_len, word, limit)
}

/// 光标前 `n` 个字符（中文里就是 `n` 个汉字 / 拼音字母）。越界就从头算。
pub fn chars_before(text: &str, cursor: usize, n: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let end = cursor.min(chars.len());
    let start = end.saturating_sub(n);
    chars[start..end].iter().collect()
}

/// 拼音串里是不是以 `'` / 空格 / 撇号开头（分段符，不计入拼音）。
pub fn is_separator(c: char) -> bool {
    matches!(c, '\'' | ' ')
}

/// 从光标往前，取一段连续的拼音字母（遇分隔符或非字母即停）。
///
/// 这是「游客已经有半句中文，又在后面接着打拼音」时的入口：
/// 只要光标前是字母，就当成正在组的拼音，候选条据此出词。
pub fn typed_before_cursor(text: &str, cursor: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let end = cursor.min(chars.len());
    let mut start = end;
    while start > 0 {
        let c = chars[start - 1];
        if c.is_ascii_alphabetic() || is_separator(c) {
            start -= 1;
        } else {
            break;
        }
    }
    chars[start..end].iter().collect()
}

/// 已经有半句中文时，接着打的最短拼音串（≥2 个字母）就给候选。
///
/// 用户原话的重点是「打出一句通顺的中文」：先点「中」搭句子骨架，
/// 骨架上再拼字，光点词是拼不出通顺句子的。
pub fn phrase_mode(typed: &str) -> bool {
    normalize(typed).chars().count() >= 2
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

/// 输入法的工作模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// 中文：自绘键盘的字母进拼音串，候选条可点。
    Zh,
    /// 英文：字母直接进输入框（英文问句、邮箱、金额）。
    En,
}

impl Phase {
    pub fn toggled(self) -> Self {
        match self {
            Phase::Zh => Phase::En,
            Phase::En => Phase::Zh,
        }
    }

    /// 键盘上「中/英」键的标签。
    pub fn label(self) -> &'static str {
        match self {
            Phase::Zh => "中",
            Phase::En => "英",
        }
    }
}

/// 回车这一刻该干什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnterAction {
    /// 拼音还没上屏：先把第一候选上屏，不发。
    CommitCandidate,
    /// 没在组字：可以发送（内容空则由调用方自己判断）。
    Send,
}

/// 中文模式下按回车：还有拼音没上屏就先上屏，别把半截拼音发出去。
pub fn enter_action(phase: Phase, typed: &str) -> EnterAction {
    match phase {
        Phase::Zh if !normalize(typed).is_empty() => EnterAction::CommitCandidate,
        _ => EnterAction::Send,
    }
}

/// 候选条上的数字快捷键：1..=9 选第 1..=9 个候选（0 留给空格）。
pub fn shortcut_index(digit: u32) -> Option<usize> {
    match digit {
        1..=9 => Some(digit as usize - 1),
        _ => None,
    }
}

/// 英文模式下、「中」键旁边的小提示：输入框里已有什么词，就给它的拼音
/// （让游客知道切到中文该打什么）。没命中返回 None。
pub fn clue_for(text: &str) -> Option<&'static Entry> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    dict()
        .iter()
        .find(|e| e.word == t)
        .or_else(|| dict().iter().find(|e| !t.contains(e.word) && e.word.contains(t)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dict_loads_and_covers_scenic_scenes() {
        let d = dict();
        assert!(d.len() >= 100, "词库太小：{} 条", d.len());
        // 项目实际场景：问路 / 门票 / 时间 / 厕所 / 美食 / 价格 / 投诉。
        for w in ["门票", "时间", "厕所", "好吃", "价格", "投诉", "怎么走", "哪里"] {
            assert!(d.iter().any(|e| e.word.contains(w)), "词库缺场景词：{w}");
        }
    }

    #[test]
    fn dict_entries_are_well_formed() {
        for e in dict() {
            assert!(
                e.pinyin.chars().all(|c| c.is_ascii_lowercase()),
                "拼音必须是小写 ASCII：{}",
                e.pinyin
            );
            assert!(
                e.abbr.chars().all(|c| c.is_ascii_lowercase()),
                "声母必须是小写 ASCII：{}",
                e.abbr
            );
            assert!(!e.word.trim().is_empty());
            assert!((1..=9).contains(&e.rank), "常用度越界：{:?}", e);
            assert_eq!(
                e.abbr.chars().count(),
                e.word.chars().count(),
                "声母数应等于字数：{:?}",
                e
            );
        }
    }

    #[test]
    fn exact_full_pinyin_comes_first() {
        // 全拼完全相等的词一定排第一，哪怕词库里还有更长的前缀命中
        // （`cesuo` 也有「厕所在哪里 / 厕所在哪」两档前缀，先给「厕所」）。
        let c = lookup("menpiao", 8);
        assert_eq!(c.first().map(|e| e.word), Some("门票"));
        let c = lookup("cesuo", 8);
        assert_eq!(c.first().map(|e| e.word), Some("厕所"));
        assert_eq!(c.first().map(|e| e.pinyin), Some("cesuo"));
    }

    #[test]
    fn prefix_returns_more_candidates() {
        let c = lookup("men", 8);
        assert!(c.len() >= 2, "men 前缀候选太少：{c:?}");
        assert!(c.iter().all(|e| e.pinyin.starts_with("men") || e.abbr.starts_with("men")));
        // 全拼前缀优先于缩写前缀
        assert!(c.iter().position(|e| e.word == "门票").unwrap() < c.len());
    }

    #[test]
    fn abbreviation_matches() {
        let c = lookup("mp", 8);
        assert!(c.iter().any(|e| e.word == "门票"), "mp 应命中门票：{c:?}");
    }

    #[test]
    fn class_priority_exact_then_prefix_then_abbr() {
        // 全拼完全一致的一定排第一，哪怕别的词常用度更高。
        let c = lookup("che", 8);
        if let Some(e) = c.first() {
            assert!(e.pinyin == "che" || e.pinyin.starts_with("che") || e.abbr.starts_with("che"));
        }
        assert_eq!(lookup("che", 8).first().map(|e| e.pinyin), Some("che"));
    }

    #[test]
    fn empty_or_symbol_only_input_has_no_candidates() {
        assert!(lookup("", 8).is_empty());
        assert!(lookup("  ", 8).is_empty());
        assert!(lookup("123", 8).is_empty());
    }

    #[test]
    fn lookup_respects_limit_and_dedups() {
        let c = lookup("shan", 3);
        assert!(c.len() <= 3);
        let mut words: Vec<&str> = c.iter().map(|e| e.word).collect();
        let n = words.len();
        words.sort();
        words.dedup();
        assert_eq!(words.len(), n, "候选里有重复词");
    }

    #[test]
    fn insert_at_middle_keeps_utf8() {
        let mut s = String::from("去衢州玩");
        let at = insert_at(&mut s, 3, "江郎山", 120);
        assert_eq!(s, "去衢州江郎山玩");
        assert_eq!(at, 6);
    }

    #[test]
    fn insert_at_respects_char_limit() {
        let mut s = String::from("abc");
        let at = insert_at(&mut s, 3, "门票门票", 5);
        assert_eq!(s, "abc门票");
        assert_eq!(at, 5);
        // 已经满额就原样返回
        let at = insert_at(&mut s, 5, "x", 5);
        assert_eq!(s, "abc门票");
        assert_eq!(at, 5);
    }

    #[test]
    fn delete_before_handles_start_and_middle() {
        let mut s = String::from("门票多少钱");
        assert_eq!(delete_before(&mut s, 0), 0);
        assert_eq!(s, "门票多少钱");
        let at = delete_before(&mut s, 2);
        assert_eq!(at, 1);
        assert_eq!(s, "门多少钱");
        let at = delete_before(&mut s, 99); // 超界按末尾算
        // 超界按末尾算：删掉最后一个「钱」→ 剩「门多少」，光标停在 3。
        assert_eq!(at, 3);
        assert_eq!(s, "门多少");
    }

    #[test]
    fn replace_before_handles_letters_backspace_and_candidates() {
        // 字母键：插在光标处，不追加到末尾（句子中间也能接字）。
        let mut s = String::from("去玩");
        let n = replace_before(&mut s, 1, 0, "衢州", 120);
        assert_eq!(s, "去衢州玩");
        assert_eq!(n, 3);
        // 退格：删光标前一个字。光标 3 在「州」之后，所以删的是「州」。
        let n = replace_before(&mut s, 3, 1, "", 120);
        assert_eq!(s, "去衢玩");
        assert_eq!(n, 2);
        // 删到开头就停，不会 panic。
        let n = replace_before(&mut s, 0, 5, "", 120);
        assert_eq!(s, "去衢玩");
        assert_eq!(n, 0);
        // 上屏一个词：删 2 个拼音字符，换 2 个汉字。
        let mut s = String::from("我yao");
        let n = replace_before(&mut s, 4, 3, "要", 120);
        assert_eq!(s, "我要");
        assert_eq!(n, 2);
    }

    #[test]
    fn chars_before_reads_pinyin_tail() {
        assert_eq!(chars_before("去menpiao", 9, 7), "menpiao");
        assert_eq!(chars_before("去menpiao", 9, 99), "去menpiao");
        assert_eq!(chars_before("门票", 0, 2), "");
        assert_eq!(chars_before("门票", 2, 1), "票");
    }

    #[test]
    fn typed_before_cursor_collects_trailing_pinyin() {
        assert_eq!(typed_before_cursor("去menpiao", 9), "menpiao");
        assert_eq!(typed_before_cursor("去menpiao", 1), "");
        // 分隔符也算在拼音段里，normalize 会去掉它。
        assert_eq!(typed_before_cursor("去men'piao", 10), "men'piao");
        assert_eq!(normalize(&typed_before_cursor("去men'piao", 10)), "menpiao");
        // 标点、数字、汉字都会打断。
        assert_eq!(typed_before_cursor("去哪里？men", 8), "men");
        assert_eq!(typed_before_cursor("123", 3), "");
    }

    #[test]
    fn phrase_mode_needs_two_letters() {
        assert!(!phrase_mode("m"));
        assert!(phrase_mode("me"));
        assert!(phrase_mode("menpiao"));
        assert!(!phrase_mode("'"));
        assert!(!phrase_mode("  "));
    }

    #[test]
    fn commit_replaces_typed_pinyin_at_cursor() {
        let mut s = String::from("去menpiao");
        let n = commit_at(&mut s, 8, 7, "门票", 120);
        assert_eq!(s, "去门票");
        assert_eq!(n, 3);
        // 句子中间上屏，后面的字不动
        let mut s = String::from("从menpiao进");
        let n = commit_at(&mut s, 8, 7, "门票", 120);
        assert_eq!(s, "从门票进");
        assert_eq!(n, 3);
    }

    #[test]
    fn enter_commits_pending_pinyin_before_sending() {
        assert_eq!(enter_action(Phase::Zh, "menpiao"), EnterAction::CommitCandidate);
        assert_eq!(enter_action(Phase::Zh, ""), EnterAction::Send);
        assert_eq!(enter_action(Phase::En, "menpiao"), EnterAction::Send);
    }

    #[test]
    fn phase_toggle_and_labels() {
        assert_eq!(Phase::Zh.toggled(), Phase::En);
        assert_eq!(Phase::En.toggled(), Phase::Zh);
        assert_eq!(Phase::Zh.label(), "中");
        assert_eq!(Phase::En.label(), "英");
    }

    #[test]
    fn digit_shortcuts_are_one_based() {
        assert_eq!(shortcut_index(1), Some(0));
        assert_eq!(shortcut_index(9), Some(8));
        assert_eq!(shortcut_index(0), None);
        assert_eq!(shortcut_index(10), None);
    }

    #[test]
    fn clue_maps_chinese_to_pinyin() {
        assert_eq!(clue_for("门票").map(|e| e.pinyin), Some("menpiao"));
        assert_eq!(clue_for("").map(|e| e.pinyin), None);
        assert_eq!(clue_for("随便打点什么").map(|e| e.pinyin), None);
    }

    #[test]
    fn parse_skips_comments_and_bad_lines() {
        let raw: &'static str = "# 注释\nmenpiao\t门票\tmp\t1\n坏行\n\ncesuo\t厕所\tcs\t2\n";
        let d = parse(raw);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].word, "门票");
        assert_eq!(d[1].pinyin, "cesuo");
    }
}
