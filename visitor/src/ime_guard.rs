//! 系统输入法「正在组字」的纯状态机 —— 答复器/输入框的安全闸。
//!
//! 背景（现场形态：Windows 公用机，游客点输入框拉起系统软键盘 + 微软拼音）：
//! egui-winit 把 winit 的 `WindowEvent::Ime` 原样转成 `egui::Event::Ime`，
//! 我们只关心其中一件事：**这一帧能不能把输入框里的文字当作问题发出去**。
//!
//! * 组字中按回车 = 「上屏首选词」，不是「发送」，半截拼音不许发出去；
//! * 这一帧只要出现任何 IME 事件，都不允许把当前文本当成最终问题提交 ——
//!   该帧的事件是输入法在改文本（preedit / commit / 关闭），下一帧再看输入框。
//!
//! 为什么单独成模块：这里是纯函数，CI 直接在 `cargo test -p sanguai-visitor`
//! 里跑，不依赖 Windows 桌面、不依赖 egui 窗口；界面只负责把 egui 事件翻成
//! [`ImeSignal`] 喂进来。
//!
//! 注意：真正把汉字插进 `TextEdit` 的逻辑在 egui 0.29 自己的管线上
//! （见 `tests/ime_input.rs`）；本模块只管「能不能提交」。

/// 一帧里从 egui 事件翻译出来的、对该状态机有意义的信号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImeSignal {
    /// `ImeEvent::Enabled`：输入法开始接管这块输入框。
    Enabled,
    /// `ImeEvent::Preedit(text)`：`true` 表示 preedit 非空（真在组字），
    /// `false` 表示输入法把 preedit 清空了（egui/winit 用空 preedit 表示取消）。
    Preedit(bool),
    /// `ImeEvent::Commit` 或 `ImeEvent::Disabled`：这一轮组字结束。
    Finish,
}

/// 一帧的组字状态：`composing` 是喂完本帧所有信号后的状态，
/// `saw_event` 表示本帧是否出现过 IME 事件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImeFrame {
    pub composing: bool,
    pub saw_event: bool,
}

impl ImeFrame {
    /// 把本帧的一个信号并进来（同一帧可能有多个，按顺序）。
    pub fn absorb(&mut self, signal: ImeSignal) {
        self.saw_event = true;
        self.composing = match signal {
            ImeSignal::Enabled => true,
            ImeSignal::Preedit(non_empty) => non_empty,
            ImeSignal::Finish => false,
        };
    }

    /// 本帧是否禁止「回车/点发送」提交。
    ///
    /// 只要本帧出现过 IME 事件就禁止：该帧的文本正在被输入法改写，
    /// 哪怕这一帧已经是 Commit 收尾，也要等下一帧再让用户确认发送。
    pub fn blocks_submit(&self) -> bool {
        self.composing || self.saw_event
    }
}

/// 纯函数入口：从上一帧状态开始，按顺序吃掉本帧信号，得到新状态。
pub fn step(previous: ImeFrame, signals: impl IntoIterator<Item = ImeSignal>) -> ImeFrame {
    let mut frame = ImeFrame {
        composing: previous.composing,
        saw_event: false,
    };
    for signal in signals {
        frame.absorb(signal);
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_of(prev: ImeFrame, signals: &[ImeSignal]) -> ImeFrame {
        step(prev, signals.iter().copied())
    }

    #[test]
    fn preedit_marks_composing_and_blocks_submit() {
        let f = frame_of(ImeFrame::default(), &[ImeSignal::Preedit(true)]);
        assert!(f.composing);
        assert!(f.blocks_submit());
    }

    #[test]
    fn empty_preedit_clears_composing_but_still_blocks_this_frame() {
        let prev = ImeFrame { composing: true, saw_event: false };
        let f = frame_of(prev, &[ImeSignal::Preedit(false)]);
        assert!(!f.composing);
        assert!(f.blocks_submit(), "清空 preedit 的这一帧也别提交");
    }

    #[test]
    fn commit_ends_composition_and_next_idle_frame_allows_send() {
        let prev = ImeFrame { composing: true, saw_event: false };
        let f = frame_of(prev, &[ImeSignal::Finish]);
        assert!(!f.composing);
        assert!(f.blocks_submit(), "commit 的当帧不许发");
        let idle = frame_of(f, &[]);
        assert!(!idle.composing);
        assert!(!idle.blocks_submit(), "下一帧没有 IME 事件就该放行");
        assert!(!idle.saw_event);
    }

    #[test]
    fn enter_during_composition_never_sends() {
        // 一帧里「组字中 + 回车」是常见形态：Composing 期间按回车。
        let f = frame_of(ImeFrame::default(), &[ImeSignal::Preedit(true)]);
        let sending = f.blocks_submit();
        assert!(sending, "组字中回车只能上屏，不能发送");
    }

    #[test]
    fn commit_in_the_same_frame_as_enter_still_blocks() {
        // 输入法把「首选词上屏 + 回车」压在同一帧：该帧仍然不许发送，
        // 下一帧再让用户确认（否则会把刚上屏的半个词当问题发出去）。
        let f = frame_of(ImeFrame { composing: true, saw_event: false }, &[ImeSignal::Finish]);
        assert!(f.saw_event);
        assert!(f.blocks_submit());
    }
}
