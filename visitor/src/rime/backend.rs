//! 「当前这一轮用哪套中文」的统一出口：真引擎，还是自带词库。
//!
//! 界面只认 [`CnBackend`]，不用关心下面是谁：
//!
//! ```text
//! backend.sync(&typed);          // 输入框里的拼音变了
//! let snap = backend.snapshot(); // 拿当前页候选（每页 5 条）
//! backend.commit(2);             // 点第 3 条
//! ```
//!
//! 降级链：
//! 1. `RimeEngine` 起来了 → 用它（词库 65,000 条，真拼音引擎）；
//! 2. 起不来（没装 librime / 数据目录不可写 / 部署失败）→ `Fallback`，
//!    用仓库自带的 100+ 条景区常用词 + 拼音音节表。这条路径**一定**能出字，
//!    而且不需要任何外部文件；
//! 3. 连词库文件都读不到（理论上不会，它是编进 binary 的）→ 界面仍然能打
//!    英文和数字，不会卡死。
//!
//! 自带词库这一档存在的意义就是「引擎坏了也能开口说话」——不是主方案。

use crate::cn_input;
use sanguai_infrastructure::applog;
use crate::rime::{RimeEngine, Snapshot};

/// 每页候选数。引擎侧的 `default.yaml` 里 `menu.page_size` 也是 5，
/// 两档对齐后界面上的翻页按钮行为一致。
pub const PAGE_SIZE: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// librime 真引擎。
    Engine,
    /// 自带景区词库。
    Fallback,
}

impl Mode {
    /// 候选条右侧的小字，告诉游客现在是哪一档（也方便现场排查）。
    pub fn label(self) -> &'static str {
        match self {
            Mode::Engine => "引擎词库",
            Mode::Fallback => "自带词库",
        }
    }
}

pub struct CnBackend {
    engine: Option<RimeEngine>,
    /// 最近一次 `sync` 的输入（引擎模式下用来避免重复重放）。
    last_input: String,
    /// 自带词库模式的当前页（0 起）。
    fb_page: usize,
    /// `open` 失败的原因（日志 / 状态提示用）。
    pub failure: Option<String>,
}

impl CnBackend {
    /// 尽量用真引擎，不行就自带词库。**不返回 Err**：这个类型本身就是兜底。
    pub fn open() -> Self {
        let user_dir = crate::rime::engine::default_user_dir();
        match RimeEngine::open(&user_dir) {
            Ok(engine) => {
                applog::info(
                    "输入法",
                    format!(
                        "librime {} 已接入（数据目录 {}）",
                        engine.version(),
                        user_dir.display()
                    ),
                );
                Self {
                    engine: Some(engine),
                    last_input: String::new(),
                    fb_page: 0,
                    failure: None,
                }
            }
            Err(e) => {
                applog::warn("输入法", crate::rime::startup_hint(&e));
                Self {
                    engine: None,
                    last_input: String::new(),
                    fb_page: 0,
                    failure: Some(e),
                }
            }
        }
    }

    /// 测试 / 强制降级用。
    pub fn fallback_only(reason: Option<String>) -> Self {
        Self {
            engine: None,
            last_input: String::new(),
            fb_page: 0,
            failure: reason,
        }
    }

    pub fn mode(&self) -> Mode {
        if self.engine.is_some() {
            Mode::Engine
        } else {
            Mode::Fallback
        }
    }

    /// 输入框里的拼音变了：同步给引擎（或重置自带词库的页码）。
    pub fn sync(&mut self, typed: &str) {
        if typed == self.last_input {
            return;
        }
        self.last_input = typed.to_string();
        self.fb_page = 0;
        if let Some(eng) = self.engine.as_mut() {
            if typed.is_empty() {
                eng.clear();
            } else {
                eng.set_input(typed);
            }
        }
    }

    /// 当前页候选。
    pub fn snapshot(&self) -> Snapshot {
        if let Some(eng) = self.engine.as_ref() {
            return eng.snapshot();
        }
        let all = cn_input::lookup(&self.last_input, cn_input::MAX_CANDIDATES);
        let start = self.fb_page * PAGE_SIZE;
        let page: Vec<_> = all.iter().skip(start).take(PAGE_SIZE).collect();
        let candidates = page
            .iter()
            .enumerate()
            .map(|(i, e)| crate::rime::Candidate {
                text: e.word.to_string(),
                index: i,
                comment: String::new(),
            })
            .collect();
        Snapshot {
            preedit: self.last_input.clone(),
            input: self.last_input.clone(),
            candidates,
            page_no: self.fb_page as i32,
            has_prev: self.fb_page > 0,
            has_next: all.len() > start + PAGE_SIZE,
        }
    }

    /// 翻页。引擎模式交给 `change_page`，自带词库按页号夹取。
    pub fn page(&mut self, delta: i32) {
        if let Some(eng) = self.engine.as_mut() {
            eng.page(delta);
            return;
        }
        let total = cn_input::lookup(&self.last_input, cn_input::MAX_CANDIDATES).len();
        let pages = total.div_ceil(PAGE_SIZE).max(1);
        let next = self.fb_page as i64 + delta as i64;
        self.fb_page = next.clamp(0, pages as i64 - 1) as usize;
    }

    /// 上屏第 `index` 条（本页内），返回上屏文本。
    pub fn commit(&mut self, index: usize) -> Option<String> {
        if let Some(eng) = self.engine.as_mut() {
            let text = eng.commit_index(index)?;
            // 上屏后引擎的 composition 已经没了，输入框也会跟着删掉拼音，
            // 下一帧 `sync("")` 会再 clear 一次，幂等。
            self.last_input.clear();
            return Some(text);
        }
        let all = cn_input::lookup(&self.last_input, cn_input::MAX_CANDIDATES);
        let idx = self.fb_page * PAGE_SIZE + index;
        let word = all.get(idx)?.word.to_string();
        self.last_input.clear();
        self.fb_page = 0;
        Some(word)
    }

    /// 直接上屏整段拼音的原文（引擎里回车/空格兜底；自带词库没有 raw 概念，
    /// 返回输入本身，由调用方决定插不插）。
    pub fn commit_raw(&mut self, typed: &str) -> String {
        if let Some(eng) = self.engine.as_mut() {
            let t = eng.commit_raw(typed);
            self.last_input.clear();
            return t;
        }
        self.last_input.clear();
        self.fb_page = 0;
        typed.to_string()
    }

    /// 忘掉「上次同步的内容」：切中英文时输入框里的字母不再算拼音，
    /// 下一次 `sync` 必须重新喂给引擎，否则会沿用旧 composition。
    pub fn clear_synced(&mut self) {
        self.last_input.clear();
        self.fb_page = 0;
        if let Some(eng) = self.engine.as_mut() {
            eng.clear();
        }
    }

    /// 现在是不是「有候选可上屏」。
    pub fn is_composing(&self) -> bool {
        !self.last_input.is_empty() && !self.snapshot().candidates.is_empty()
    }

    /// 换一套干净的用户目录重开引擎（首启部署失败的恢复入口）。
    ///
    /// 场景：`%LOCALAPPDATA%\SanXiaoYao\logs` 的父目录在景区机器上不可写，
    /// 或者上一次部署被断电打断写了半份 `build/` 缓存。这时把引擎整个丢掉，
    /// 在给定目录（null 表示临时目录）重新部署一次。**失败也不返回 Err**：
    /// 还是落回自带词库，界面照常能打字。
    pub fn reopen(&mut self, user_dir: Option<&std::path::Path>) -> Result<String, String> {
        let dir = match user_dir {
            Some(d) => d.to_path_buf(),
            None => crate::rime::engine::default_user_dir(),
        };
        // 先彻底放掉旧引擎再开新的：librime 的 `finalize()` 是全局的，
        // 如果先 initialize 了新的、旧引擎随后才 Drop 掉 finalize，会把
        // 刚起来的引擎一起销毁（表现为「重试后候选一样是空的」）。
        self.engine = None;
        self.last_input.clear();
        self.fb_page = 0;
        match RimeEngine::open(&dir) {
            Ok(engine) => {
                let v = engine.version();
                self.engine = Some(engine);
                self.last_input.clear();
                self.fb_page = 0;
                self.failure = None;
                applog::info(
                    "输入法",
                    format!("librime {} 重新部署成功（数据目录 {}）", v, dir.display()),
                );
                Ok(v)
            }
            Err(e) => {
                self.engine = None;
                self.failure = Some(e.clone());
                applog::warn("输入法", format!("重新部署失败，继续用自带词库：{e}"));
                Err(e)
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_pages_through_scenic_words() {
        // 自带词库路径完全不碰 FFI，可以在任何机器上测。
        let mut b = CnBackend::fallback_only(Some("test".into()));
        assert_eq!(b.mode(), Mode::Fallback);
        b.sync("ni");
        let s = b.snapshot();
        assert!(!s.candidates.is_empty());
        assert_eq!(s.candidates[0].text, "你好");
        assert!(!s.has_prev);
        b.page(-1); // 已经在第一页，不许翻到 -1
        assert_eq!(b.snapshot().page_no, 0);
    }

    #[test]
    fn fallback_commit_returns_word_and_clears() {
        let mut b = CnBackend::fallback_only(None);
        b.sync("menpiao");
        let word = b.commit(0).unwrap();
        assert_eq!(word, "门票");
        assert!(!b.is_composing());
    }

    #[test]
    fn empty_input_is_not_composing() {
        let b = CnBackend::fallback_only(None);
        assert!(!b.is_composing());
    }

    #[test]
    fn mode_labels_exist() {
        assert_eq!(Mode::Engine.label(), "引擎词库");
        assert_eq!(Mode::Fallback.label(), "自带词库");
    }
}
