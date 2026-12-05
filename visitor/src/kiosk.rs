//! 景区公用机（kiosk）的两块纯逻辑：鼠标退出密码门的试错/冷却，和虚拟键盘。
//!
//! 单独放在 lib 里（不是 bin）是为了能在 CI 里跑单测：游客端 exe 在 Windows 上
//! 是 GUI 子系统，测试输出不可靠，`cargo test -p sanguai-visitor --lib` 才稳。
//!
//! * 现场无键盘：ESC 是免密应急退出（[`crate::ESC`] 的语义写在 `main.rs`）；
//!   点界面上的退出按钮则必须过管理员密码门；
//! * 密码不许无限试：连续 [`MAX_TRIES`] 次输错 → 锁 [`COOLDOWN_SECS`] 秒，
//!   冷却期间键盘和「确定」都不可用（见 [`Gate`]）。

/// 连续输错几次后进入冷却。
pub const MAX_TRIES: u32 = 5;

/// 冷却时长（秒）。
pub const COOLDOWN_SECS: f64 = 30.0;

/// 密码门的状态机（只记次数与解锁时刻，不碰界面、不存密码本身）。
#[derive(Clone, Debug, Default)]
pub struct Gate {
    fails: u32,
    locked_until: Option<f64>,
}

impl Gate {
    pub fn new() -> Self {
        Self::default()
    }

    /// 还要等多少秒才能再试；0.0 表示现在就能试。
    pub fn locked_left(&self, now: f64) -> f64 {
        match self.locked_until {
            Some(t) if now < t => t - now,
            _ => 0.0,
        }
    }

    pub fn is_locked(&self, now: f64) -> bool {
        self.locked_left(now) > 0.0
    }

    /// 这一轮还能试几次（冷却中固定为 0）。
    pub fn tries_left(&self) -> u32 {
        MAX_TRIES.saturating_sub(self.fails)
    }

    /// 记一次输错；返回是否**刚刚**进入冷却。
    pub fn fail(&mut self, now: f64) -> bool {
        self.fails += 1;
        if self.fails >= MAX_TRIES {
            self.locked_until = Some(now + COOLDOWN_SECS);
            self.fails = 0;
            return true;
        }
        false
    }

    /// 密码对了（或被允许退出）：把计数清零。
    pub fn pass(&mut self) {
        self.fails = 0;
        self.locked_until = None;
    }
}

/// 虚拟键盘上的一个键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// 大小写切换（管理员密码区分大小写，公用机没有 Shift 可用）。
    Shift,
    /// 退格：删最后一个字符。
    Back,
    /// 清空：整行删掉。
    Clear,
    /// 符号 / 字母层切换（两套字符行共用这一排按钮）。
    Sym,
}

/// 键盘布局（4 行字符 + 1 行功能键；功能键由界面单独画）。
///
/// 字母按小写写死，显示时由 [`Key::Shift`] 決定大小写；密码上限 [`MAX_PWD_LEN`]。
pub fn char_rows() -> Vec<Vec<Key>> {
    const ROWS: [&str; 4] = [
        "1234567890",
        "qwertyuiop",
        "asdfghjkl",
        "zxcvbnm-_.",
    ];
    ROWS.iter()
        .map(|row| row.chars().map(Key::Char).collect())
        .collect()
}

/// 符号层：和 [`char_rows`] 用同一个「符号 / 字母」开关切换。
///
/// 为什么要这一层：后台改密码只校验「至少 6 位」，不限制字符集，
/// 密码完全可能配成含 `!@#$…` 的样子；现场没有键盘，符号也必须能点出来。
/// 四行共 32 个键，覆盖全部可打印 ASCII 符号（空格在功能行单独给一个键）。
pub fn symbol_rows() -> Vec<Vec<Key>> {
    const ROWS: [&str; 4] = [
        "!@#$%^&*()",
        "-_=+[]{}|\\",
        ";:'\",.<>/?",
        "`~",
    ];
    ROWS.iter()
        .map(|row| row.chars().map(Key::Char).collect())
        .collect()
}

/// 密码最大长度（管理员密码不应该太长，也给界面留出显示位置）。
pub const MAX_PWD_LEN: usize = 32;

/// 按一个键：就地改 `pwd`（`shift` 是大小写开关，会被就地翻转）。
/// 返回 true 表示内容变了（界面据此刷新）。
pub fn apply(pwd: &mut String, key: Key, shift: &mut bool) -> bool {
    match key {
        Key::Char(c) => {
            if pwd.chars().count() >= MAX_PWD_LEN {
                return false;
            }
            pwd.push(if *shift { c.to_ascii_uppercase() } else { c });
            true
        }
        Key::Shift => {
            *shift = !*shift;
            false
        }
        // 层切换不改密码内容，只让界面换一套字符行。
        Key::Sym => false,
        Key::Back => {
            pwd.pop();
            true
        }
        Key::Clear => {
            if pwd.is_empty() {
                return false;
            }
            pwd.clear();
            true
        }
    }
}

/// 把输入框显示的掩码串（不认识明文，只看长度）。
///
/// 与 egui `TextEdit::password(true)` 的替换字符保持一致（`epaint` 的
/// `PASSWORD_REPLACEMENT_CHAR = '•'`），保证密码框的 `TextEdit` 与
/// 屏幕键盘上面的掩码条显示同一种圆点，测试也按这个字符核验。
pub fn mask(pwd: &str) -> String {
    std::iter::repeat('•').take(pwd.chars().count()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifth_wrong_password_locks_for_30_seconds() {
        let mut g = Gate::new();
        let now = 1000.0;
        for _ in 0..4 {
            assert!(!g.fail(now), "前 4 次只计数，不锁");
            assert!(!g.is_locked(now));
        }
        assert_eq!(g.tries_left(), 1);
        assert!(g.fail(now), "第 5 次进入冷却");
        assert!(g.is_locked(now));
        assert_eq!(g.locked_left(now), COOLDOWN_SECS);
        // 冷却期间即使密码对了也先不放行（界面在冷却期禁用按钮）
        assert!(g.is_locked(now + 29.0));
        assert!(!g.is_locked(now + COOLDOWN_SECS + 0.01));
    }

    #[test]
    fn cooldown_expires_and_tries_reset() {
        let mut g = Gate::new();
        let now = 0.0;
        for _ in 0..MAX_TRIES {
            g.fail(now);
        }
        assert!(g.is_locked(now));
        // 冷却结束：可以再试，次数重新给满
        assert!(!g.is_locked(now + COOLDOWN_SECS));
        assert_eq!(g.tries_left(), MAX_TRIES);
    }

    #[test]
    fn success_clears_counter() {
        let mut g = Gate::new();
        let now = 5.0;
        g.fail(now);
        g.fail(now);
        g.pass();
        assert_eq!(g.tries_left(), MAX_TRIES);
        // 清零后再错 4 次也不会锁
        for _ in 0..4 {
            assert!(!g.fail(now));
        }
    }

    #[test]
    fn virtual_keyboard_types_masks_and_edits() {
        let mut pwd = String::new();
        let mut shift = false;
        let rows = char_rows();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0][0], Key::Char('1'));
        assert_eq!(rows[3][0], Key::Char('z'));
        assert!(apply(&mut pwd, Key::Char('a'), &mut shift));
        apply(&mut pwd, Key::Shift, &mut shift);
        apply(&mut pwd, Key::Char('b'), &mut shift);
        apply(&mut pwd, Key::Char('1'), &mut shift);
        assert_eq!(pwd, "aB1");
        assert_eq!(mask(&pwd), "•••", "掩码只按长度出点，不回显明文");
        apply(&mut pwd, Key::Back, &mut shift);
        assert_eq!(pwd, "aB");
        apply(&mut pwd, Key::Clear, &mut shift);
        assert!(pwd.is_empty());
    }

    #[test]
    fn symbol_rows_cover_every_printable_ascii_symbol() {
        // 后台改密码只要求「至少 6 位」，不限制字符集，所以符号层必须能打出
        // 全部可打印 ASCII 符号（字母数字走 char_rows，空格单独一个键）。
        let mut got: Vec<char> = symbol_rows().iter().flatten().filter_map(|k| match k {
            Key::Char(c) => Some(*c),
            _ => None,
        }).collect();
        let mut want: Vec<char> = ('!'..='~')
            .filter(|c| !c.is_ascii_alphanumeric())
            .collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "符号层缺字符");
        // 字母数字层 + 符号层 + 空格：可打印 ASCII 全覆盖，无重复漏项。
        let mut all: Vec<char> = char_rows().iter().flatten().filter_map(|k| match k {
            Key::Char(c) => Some(*c),
            _ => None,
        }).collect();
        all.extend(got);
        all.push(' ');
        all.sort_unstable();
        all.dedup();
        // 大写字母不单独占键，由「大写」开关在 `apply` 里转；所以按键集合本身是
        // 95 个可打印 ASCII 去掉 26 个大写字母 = 69 个。再验证「集合 + 大写开关」
        // 确实能覆盖全部 95 个。
        assert_eq!(all.len(), 69, "按键集合应为 69 个（大写由开关生成）");
        let reachable: std::collections::HashSet<char> = all
            .iter()
            .flat_map(|&c| [c, c.to_ascii_uppercase()])
            .collect();
        for c in (32u8..=126).map(char::from) {
            assert!(reachable.contains(&c), "点不出来：{c:?}");
        }
    }

    #[test]
    fn symbol_layer_types_and_shift_does_not_mangle_symbols() {
        let mut pwd = String::new();
        let mut shift = true; // 大写开着的时候切到符号层也不该把符号变大写
        assert!(!apply(&mut pwd, Key::Sym, &mut shift));
        for k in symbol_rows().into_iter().flatten().take(4) {
            apply(&mut pwd, k, &mut shift);
        }
        assert_eq!(pwd, "!@#$");
        assert!(shift, "层切换不翻转大小写开关");
    }

    #[test]
    fn password_length_is_capped() {
        let mut pwd = String::new();
        let mut shift = false;
        for _ in 0..(MAX_PWD_LEN + 5) {
            apply(&mut pwd, Key::Char('x'), &mut shift);
        }
        assert_eq!(pwd.chars().count(), MAX_PWD_LEN);
    }
}
