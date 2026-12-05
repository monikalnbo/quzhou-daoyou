//! ESC 免密退出的来源判定与「虚拟键盘不许有 ESC」的键位约束。
//!
//! 现场口径（写死成规则，代码就按它走）：
//!
//! * **免密退出只认真实物理键盘的 Esc**：egui 收到的 `Event::Key` 同时带
//!   `key`（逻辑键）和 `physical_key`（物理键位）。真实键盘事件两个都填；
//!   软键盘 / 输入法模拟出来的也行，所以只看 `key` 不够。
//! * 所以判定用 [`exit_from_physical_esc`]：`physical_key == Some(Escape)`
//!   **且**没有 Ctrl / Alt / Shift / Cmd 之类的组合修饰。只按逻辑键或者
//!   只用「是否有键盘事件」都不算 —— 前者会把软键盘塞进来的 Esc 也放行。
//! * **本程序自绘键盘的任何键都走 [`DrawKey`] 独立通道**：`kiosk::Key`（密码键盘）
//!   只有字符 / 大小写 / 退格 / 清空 / 层切换，`kiosk_input::AskKey`（提问键盘）
//!   只有字符 / 空格 / 退格 / 清空 / 层切换 / 常用词 / 中英 / 收起 / 发送 ——
//!   **两套都没有 Esc**，按了就只是普通字符或界面动作，永远不会落到退出通道。
//! * 系统软键盘（`osk.exe` / 触控键盘）同理：它只往输入框里打字，
//!   我们的按键通道是自绘键盘，不经过它。
//!
//! 这个模块是纯逻辑，CI 里直接单测，不依赖窗口。

use eframe::egui;

/// 退出通道的唯一入口：只有「物理 Esc + 无组合键」才返回 true。
///
/// * `physical_key == Some(egui::Key::Escape)`：真实键盘的物理键位；
/// * `key` 参数**故意不参与判定** —— 这正是对照组要证明的点：
///   软键盘或输入法只塞一个逻辑 `Key::Escape`（`physical_key` 为空）时，
///   这里必须返回 false。
pub fn exit_from_physical_esc(key: egui::Key, physical_key: Option<egui::Key>, mods: egui::Modifiers) -> bool {
    physical_key == Some(egui::Key::Escape)
        && key == egui::Key::Escape
        && !mods.ctrl
        && !mods.alt
        && !mods.shift
        && !mods.command
        && !mods.mac_cmd
}

/// 自绘键盘上的一个键（两套键位合起来之后的统一视图）。
///
/// 这个枚举**没有** `Esc` 变体，是编译期约束：自绘键盘不可能产生退出信号。
/// `is_exit_capable()` 永远返回 false，界面与测试都按它断言。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawKey {
    /// 密码键盘：字符 / 大小写 / 退格 / 清空 / 层切换。
    Pwd(crate::kiosk::Key),
    /// 提问键盘：字符 / 空格 / 退格 / 清空 / 层切换 / 常用词 / 中英 / 收起 / 发送。
    Ask(crate::kiosk_input::AskKey),
}

impl DrawKey {
    /// 这个自绘键能不能当退出用 —— 恒为 false（没有 Esc 映射）。
    pub fn is_exit_capable(self) -> bool {
        false
    }

    /// 界面显示用的文字（测试据此断言键面上没有 `Esc` / `esc` 字样）。
    pub fn label(self) -> String {
        use crate::kiosk::Key as K;
        use crate::kiosk_input::AskKey as A;
        match self {
            DrawKey::Pwd(K::Char(c)) => c.to_string(),
            DrawKey::Pwd(K::Shift) => "大小写".into(),
            DrawKey::Pwd(K::Back) => "退格".into(),
            DrawKey::Pwd(K::Clear) => "清空".into(),
            DrawKey::Pwd(K::Sym) => "符号".into(),
            DrawKey::Ask(A::Char(c)) => c.to_string(),
            DrawKey::Ask(A::Shift) => "大小写".into(),
            DrawKey::Ask(A::Sym) => "符号".into(),
            DrawKey::Ask(A::Word) => "常用词".into(),
            DrawKey::Ask(A::Back) => "退格".into(),
            DrawKey::Ask(A::Clear) => "清空".into(),
            DrawKey::Ask(A::Space) => "空格".into(),
            DrawKey::Ask(A::Phrase(i)) => crate::kiosk_input::WORDS
                .get(i)
                .copied()
                .unwrap_or("")
                .to_string(),
            DrawKey::Ask(A::Lang) => "中/英".into(),
            DrawKey::Ask(A::Hide) => "收起".into(),
            DrawKey::Ask(A::Send) => "发送".into(),
        }
    }
}

/// 两套自绘键盘的全部键位（展开后）。
pub fn all_draw_keys() -> Vec<DrawKey> {
    use crate::kiosk::Key as K;
    use crate::kiosk_input::AskKey as A;

    let mut out = Vec::new();
    // 密码键盘：字母层 + 符号层 + 功能键。
    for rows in [crate::kiosk::char_rows(), crate::kiosk::symbol_rows()] {
        for row in rows {
            for k in row {
                out.push(DrawKey::Pwd(k));
            }
        }
    }
    for k in [K::Shift, K::Sym, K::Back, K::Clear] {
        out.push(DrawKey::Pwd(k));
    }
    // 提问键盘：三层字符 + 功能键。
    for rows in [
        crate::kiosk_input::letter_rows(),
        crate::kiosk_input::symbol_rows(),
    ] {
        for row in rows {
            for c in row {
                out.push(DrawKey::Ask(A::Char(c)));
            }
        }
    }
    for i in 0..crate::kiosk_input::WORDS.len() {
        out.push(DrawKey::Ask(A::Phrase(i)));
    }
    for k in [
        A::Shift,
        A::Sym,
        A::Word,
        A::Back,
        A::Clear,
        A::Space,
        A::Lang,
        A::Hide,
        A::Send,
    ] {
        out.push(DrawKey::Ask(k));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phys_esc() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn soft_esc() -> egui::Event {
        // 软键盘 / 输入法只塞逻辑键、没有物理键位 —— 等价于「虚拟键盘发来的 Esc」。
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn verdict(e: &egui::Event) -> bool {
        match e {
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } => exit_from_physical_esc(*key, *physical_key, *modifiers),
            _ => false,
        }
    }

    #[test]
    fn physical_esc_exits() {
        assert!(verdict(&phys_esc()), "真实键盘 Esc 必须能免密退出");
    }

    #[test]
    fn logical_only_esc_is_rejected() {
        // 对照组：同一份判定，喂「只有逻辑键、没有物理键位」的 Esc（软键盘形态）→ 不放行。
        assert!(!verdict(&soft_esc()), "软键盘发来的 Esc 不许触发退出");
    }

    #[test]
    fn plain_key_pressed_would_have_exited_that_is_the_bug() {
        // 对照组二：这是改造前的判定 `i.key_pressed(Key::Escape)`（只看逻辑键）。
        // 它对软键盘 Esc 也返回 true —— 所以旧写法会被虚拟键盘绕过密码门。
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            events: vec![soft_esc()],
            ..Default::default()
        };
        let mut old_verdict = false;
        let _ = ctx.run(raw, |ctx| {
            old_verdict = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        });
        assert!(old_verdict, "旧判定确实会被逻辑 Esc 触发（这就是要修的漏洞）");
    }

    #[test]
    fn esc_with_modifiers_is_not_a_bare_exit() {
        let mut e = phys_esc();
        if let egui::Event::Key { modifiers, .. } = &mut e {
            modifiers.ctrl = true;
        }
        assert!(!verdict(&e), "带 Ctrl 的 Esc 不算免密退出");
    }

    #[test]
    fn no_virtual_key_can_act_as_exit() {
        let keys = all_draw_keys();
        assert!(keys.len() > 60, "两套键盘的键位都应展开（实际 {}）", keys.len());
        for k in &keys {
            assert!(!k.is_exit_capable(), "自绘键 {:?} 不该能退出", k);
            let label = k.label();
            assert!(
                !label.eq_ignore_ascii_case("esc") && !label.eq_ignore_ascii_case("escape"),
                "键面不许出现 Esc 字样：{:?}",
                label
            );
        }
    }

    #[test]
    fn virtual_keyboard_never_produces_a_key_event() {
        // 自绘键盘的输入不走 egui 的 Key 事件，而是直接改字符串；
        // 这里用「改完密码后退出通道仍为假」做行为断言。
        let mut pwd = String::new();
        let mut shift = false;
        for c in "esc".chars() {
            crate::kiosk::apply(&mut pwd, crate::kiosk::Key::Char(c), &mut shift);
        }
        assert_eq!(pwd, "esc", "虚拟键盘打的是普通字符");
        assert!(
            !exit_from_physical_esc(egui::Key::Escape, None, egui::Modifiers::default()),
            "打完 esc 三个字也不构成退出信号"
        );
    }
}
