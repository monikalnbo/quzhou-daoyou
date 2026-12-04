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
pub fn mask(pwd: &str) -> String {
    std::iter::repeat('●').take(pwd.chars().count()).collect()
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
        assert_eq!(mask(&pwd), "●●●", "掩码只按长度出点，不回显明文");
        apply(&mut pwd, Key::Back, &mut shift);
        assert_eq!(pwd, "aB");
        apply(&mut pwd, Key::Clear, &mut shift);
        assert!(pwd.is_empty());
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
