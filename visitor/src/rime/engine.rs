//! 把 librime 包成「一个会打拼音的会话」。
//!
//! 这个模块只管三件事，不碰界面：
//! * **启动**：把内嵌的 `data/rime/` 落到可写目录，`setup` → `initialize` →
//!   `start_maintenance` 部署，创建会话并切到 `pinyin_simp` 方案；
//! * **组字**：`set_input` 用「清空 + 重放按键」把光标前的拼音整段喂给引擎。
//!   为什么不是逐键转发：自绘键盘的输入框是文本缓冲，退格 / 清空 / 粘贴都会
//!   一次改好几个字符，逐键同步很容易和引擎里的 composition 对不上。
//!   「每次按文本重建」是幂等的，永远不会漂移；
//! * **取结果 / 上屏 / 翻页**：读 `RimeContext`（**每页**候选数、`is_last_page`），
//!   `select_candidate_on_current_page` + `get_commit` 拿上屏文本。
//!
//! 全部 FFI 调用都在一个线程里做（界面线程），librime 的会话对象本身不是
//! 线程安全的，这里也不打算跨线程共享。

use std::ffi::{c_int, CString};
use std::path::{Path, PathBuf};

use sanguai_infrastructure::applog;

use super::data;
use super::dylib::RimeLib;
use super::ffi::{
    RimeApi, RimeCommit, RimeContext, RimeSchemaList, RimeSessionId, RimeTraits,
};

/// 方案 id（和 `data/rime/` 里的文件名、`schema_list` 对应）。
pub const SCHEMA_ID: &str = "pinyin_simp";

/// 键码（librime 用 X11 keysym 值）。
pub mod keysym {
    #[cfg_attr(not(test), allow(dead_code))] // 仅单测使用：核对键码与 X11 keysym 一致
    pub const BACK_SPACE: i32 = 0xff08;
    #[cfg_attr(not(test), allow(dead_code))] // 同上
    pub const RETURN: i32 = 0xff0d;
    #[cfg_attr(not(test), allow(dead_code))] // 仅单测使用：核对键码与 X11 keysym 一致
    pub const ESCAPE: i32 = 0xff1b;
    pub const PAGE_UP: i32 = 0xff55;
    pub const PAGE_DOWN: i32 = 0xff56;
    #[cfg_attr(not(test), allow(dead_code))] // 同上
    pub const SPACE: i32 = 0x20;
}

/// 当前一页里的一条候选。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    /// 在同一页里的下标（`select_candidate_on_current_page` 用）。
    pub index: usize,
    /// 引擎给的注释（简繁 / 提示），没有就是空串。
    pub comment: String,
}

/// 引擎的一份快照：拼音回显 + 当前页候选 + 是否还有上/下一页。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// 引擎自己的 preedit（`ni hao` 这种带空格的音节串）。
    pub preedit: String,
    /// 当前页候选（**只包含这一页**，不是全部）。
    pub candidates: Vec<Candidate>,
    pub page_no: i32,
    pub has_prev: bool,
    pub has_next: bool,
    /// 已组的拼音（不含分隔空格），用于和输入框文本比对。
    pub input: String,
}

pub struct RimeEngine {
    lib: RimeLib,
    sid: RimeSessionId,
    pub user_dir: PathBuf,
    /// `setup` / `initialize` 之间传给 librime 的 traits 和它指向的字符串。
    /// librime 只保存 traits 的**指针**，所以这块内存必须活到 `finalize` 之后，
    /// 不能像我最初那样放在 `open()` 的栈上。
    _traits: Box<RimeTraits>,
    _traits_strings: Vec<CString>,
}

impl RimeEngine {
    /// 启动引擎。`user_dir` 是**可写**目录（词库缓存、部署产物都落在这里）。
    ///
    /// 失败时返回人话原因，调用方回落自带词库，绝不 panic。
    pub fn open(user_dir: &Path) -> Result<Self, String> {
        let (lib, tried) = RimeLib::open();
        let lib = match lib {
            Some(l) => l,
            None => {
                return Err(format!(
                    "没找到 librime 动态库（rime.dll / librime.so）：{}",
                    super::dylib::describe_attempts(&tried)
                ))
            }
        };
        if !lib.is_usable() {
            return Err("librime 版本太老（RimeApi 表不够长）".into());
        }

        // SAFETY: 库已加载并校验 data_size；下面所有调用都按表里的原型。
        let api: &'static RimeApi = unsafe { &*lib.api() };
        let shared = data::ensure_shared_data(user_dir)?;
        let _ = std::fs::create_dir_all(user_dir);

        let c_shared = CString::new(shared.to_string_lossy().as_bytes())
            .map_err(|_| "共享数据目录路径含 NUL".to_string())?;
        let c_user = CString::new(user_dir.to_string_lossy().as_bytes())
            .map_err(|_| "用户数据目录路径含 NUL".to_string())?;
        let c_name = CString::new("SanXiaoYao").unwrap();
        let c_code = CString::new("sanxiaoyao").unwrap();
        let c_ver = CString::new(env!("CARGO_PKG_VERSION")).unwrap();
        let c_app = CString::new("rime.sanxiaoyao").unwrap();

        // 用 Box：librime 会记住这个结构的地址，`initialize` 之后再挪动内存
        // 就是悬垂指针。放进 Box 之后地址不再变，最后整体交给 RimeEngine 持有。
        let mut traits: Box<RimeTraits> = Box::new(RimeTraits::new());
        traits.shared_data_dir = c_shared.as_ptr();
        traits.user_data_dir = c_user.as_ptr();
        traits.distribution_name = c_name.as_ptr();
        traits.distribution_code_name = c_code.as_ptr();
        traits.distribution_version = c_ver.as_ptr();
        traits.app_name = c_app.as_ptr();
        // 只记警告以上，别把 librime 的 INFO 日志灌进 kiosk 的控制台。
        traits.min_log_level = 2;

        (api.setup)(&mut *traits);
        (api.initialize)(&mut *traits);
        // 全量部署（第一次 ~0.9s，之后 ~0.15s）：我们不在运行时下载任何东西，
        // 词库就在 binary 里，部署只是把它编译成引擎要的格式。
        (api.start_maintenance)(1);
        (api.join_maintenance_thread)();

        let sid = (api.create_session)();
        if sid == 0 {
            (api.finalize)();
            return Err("librime 创建会话失败".into());
        }
        if (api.select_schema)(sid, c_str(SCHEMA_ID).as_ptr()) == 0 {
            // 部署没成功的典型表现：schema_list 里没有方案，或数据目录不完整。
            (api.destroy_session)(sid);
            (api.finalize)();
            return Err(format!(
                "librime 没加载到方案 {SCHEMA_ID}（部署失败或词库缺失）"
            ));
        }
        Ok(Self {
            lib,
            sid,
            user_dir: user_dir.to_path_buf(),
            _traits: traits,
            _traits_strings: vec![c_shared, c_user, c_name, c_code, c_ver, c_app],
        })
    }

    fn api(&self) -> &'static RimeApi {
        // SAFETY: 生命周期与库绑定；库不 dlclose（见 dylib 模块注释）。
        unsafe { &*self.lib.api() }
    }

    /// 把「光标前的拼音」整段设成引擎当前 composition。
    ///
    /// 做法是 `clear_composition` + 逐字符 `process_key`，幂等、可重放：
    /// 同一个字符串无论之前引擎里是什么状态，结果都一样。
    pub fn set_input(&mut self, input: &str) {
        let api = self.api();
        (api.clear_composition)(self.sid);
        for ch in input.chars() {
            // 空格在引擎里是「选第一个候选」，不是分隔符；输入框里若混进空格
            // （粘贴 / 实体键盘），重放时必须换成方案里的分隔符 `'`，
            // 否则会在重放中途把候选提交掉，preedit 和输入框对不上。
            let key = if ch == ' ' { '\'' } else { ch };
            if key.is_ascii() {
                (api.process_key)(self.sid, key as c_int, 0);
            }
        }
    }

    /// 清空组字（输入框里没有拼音时调）。
    pub fn clear(&mut self) {
        (self.api().clear_composition)(self.sid);
    }

    /// 读当前页。
    pub fn snapshot(&self) -> Snapshot {
        let api = self.api();
        let mut ctx = RimeContext::default();
        // SAFETY: ctx 的 data_size 按 RIME_STRUCT_INIT 填好。
        if (api.get_context)(self.sid, &mut ctx) == 0 {
            return Snapshot::default();
        }
        let mut out = Snapshot {
            page_no: ctx.menu.page_no,
            has_prev: ctx.menu.page_no > 0,
            has_next: ctx.menu.is_last_page == 0,
            ..Default::default()
        };
        out.preedit = cstr_to_string(ctx.composition.preedit);
        out.input = out.preedit.chars().filter(|c| *c != ' ').collect();
        if !ctx.menu.candidates.is_null() && ctx.menu.num_candidates > 0 {
            // 注意：`num_candidates` 是**本页**候选数，不是总数。翻页用
            // `is_last_page`，别拿它做算术 —— 实测 page0/page1 都回报 5。
            for i in 0..ctx.menu.num_candidates as usize {
                // SAFETY: 已判空，i 在 num_candidates 之内。
                let cand = unsafe { &*ctx.menu.candidates.add(i) };
                out.candidates.push(Candidate {
                    text: cstr_to_string(cand.text),
                    index: i,
                    comment: cstr_to_string(cand.comment),
                });
            }
        }
        (api.free_context)(&mut ctx);
        out
    }

    /// 翻页。`delta` 只接受 ±1（与引擎的 `change_page` 语义一致）。
    pub fn page(&mut self, delta: i32) {
        let api = self.api();
        // `change_page` 是 1.11 才追加到表尾的字段；Ubuntu 22.04 发行版自带
        // 的是 librime 1.7.3，表里没有它。表够长就调它，否则退回 Page_Up /
        // Page_Down 按键（navigator 从 1.0 起就处理翻页），两边行为一致。
        if super::ffi::has_member(api, super::ffi::offset_of_change_page()) {
            // 形参叫 `backward`，不是「页数差」：传 true 才往回翻。早先直接把
            // delta 传进去，1 被当成「后退」，`shi` 翻页停在 page 0，probe 红过。
            (api.change_page)(self.sid, (delta < 0) as c_int);
        } else {
            let key = if delta < 0 { keysym::PAGE_UP } else { keysym::PAGE_DOWN };
            (api.process_key)(self.sid, key, 0);
        }
    }

    /// 上屏当前页第 `index` 条，返回真正上屏的文本。
    ///
    /// 选完立即 `commit_composition`，再 `get_commit` 取文本；引擎认为没东西
    /// 可提交时返回 `None`（例如候选在重组的过程中变了）。
    pub fn commit_index(&mut self, index: usize) -> Option<String> {
        let api = self.api();
        if (api.select_candidate_on_current_page)(self.sid, index) == 0 {
            return None;
        }
        (api.commit_composition)(self.sid);
        let mut commit = RimeCommit::new();
        if (api.get_commit)(self.sid, &mut commit) == 0 {
            return None;
        }
        let text = cstr_to_string(commit.text);
        (api.free_commit)(&mut commit);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// 把整段 composition 原样上屏（空格 / 回车时兜底用，返回 preedit 原文）。
    pub fn commit_raw(&mut self, input: &str) -> String {
        let api = self.api();
        (api.commit_composition)(self.sid);
        let mut commit = RimeCommit::new();
        let text = if (api.get_commit)(self.sid, &mut commit) != 0 {
            let t = cstr_to_string(commit.text);
            (api.free_commit)(&mut commit);
            t
        } else {
            String::new()
        };
        if text.is_empty() {
            input.to_string()
        } else {
            text
        }
    }

    /// 引擎里现有哪些方案（自检 / 日志用）。
    pub fn schema_ids(&self) -> Vec<String> {
        let api = self.api();
        let mut list = RimeSchemaList { size: 0, list: std::ptr::null_mut() };
        if (api.get_schema_list)(&mut list) == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for i in 0..list.size {
            // SAFETY: i < list.size。
            let info = unsafe { &*list.list.add(i) };
            out.push(cstr_to_string(info.schema_id));
        }
        (api.free_schema_list)(&mut list);
        out
    }

    /// 引擎版本（日志里写清楚现场在用哪个 librime）。
    pub fn version(&self) -> String {
        cstr_to_string((self.api().get_version)())
    }
}

impl Drop for RimeEngine {
    fn drop(&mut self) {
        let api = self.api();
        (api.destroy_session)(self.sid);
        (api.finalize)();
    }
}

fn c_str(s: &str) -> CString {
    CString::new(s).unwrap_or_else(|_| CString::new("").unwrap())
}

fn cstr_to_string(p: *const std::ffi::c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: librime 给的是 NUL 结尾字符串，指针在调用方 free_* 之前有效。
    unsafe { std::ffi::CStr::from_ptr(p) }
        .to_string_lossy()
        .into_owned()
}

/// 引擎放数据的目录：`SANXIAOYAO_RIME_USER_DIR` 优先（CI / 自测），
/// 否则用偏好目录旁边的 `rime-user`，最后退系统临时目录。
pub fn default_user_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("SANXIAOYAO_RIME_USER_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    // 日志目录是程序已经验证过可写的那个（`%LOCALAPPDATA%\SanXiaoYao\logs`…），
    // 拿它的父目录放引擎数据，不另造一套「哪里可写」的判断。
    let logs = applog::dir();
    match logs.parent() {
        Some(p) => p.join("rime-user"),
        None => std::env::temp_dir().join("sanxiaoyao-rime-user"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_constants_are_x11_keysyms() {
        assert_eq!(keysym::SPACE, 0x20);
        assert_eq!(keysym::RETURN, 0xff0d);
        assert_eq!(keysym::BACK_SPACE, 0xff08);
        assert_eq!(keysym::ESCAPE, 0xff1b);
    }

    #[test]
    fn default_user_dir_is_absolute_or_env() {
        let d = default_user_dir();
        assert!(d.is_absolute() || std::env::var_os("SANXIAOYAO_RIME_USER_DIR").is_some());
    }
}
