//! 游客端输入法策略：**有系统输入法就用系统，没有才用内置键盘**。
//!
//! 现场口径（景区公用机）：游客手边没有实体键盘，和 AI 对话必须能打字。
//! 两套输入能力只能**二选一**，绝不能同时冒出来：
//!
//! 1. [`InputPath::System`]：输入区就是一个普通输入框，点它拉起 Windows 的
//!    屏幕键盘（`osk.exe` / 触控键盘），中文交给系统输入法（微软拼音）。
//!    这条路上**不画**自绘键盘，只把输入条往上抬一块，别被软键盘盖住。
//! 2. [`InputPath::Builtin`]：用我们自己的上滑自绘键盘（字母 / 数字 / 标点 /
//!    常用词）；Linux 上再加一层简化拼音候选。
//!
//! 判定规则（全部在这个文件里，CI 可单测，不碰界面）：
//!
//! | 平台 | 后台开关 | 探测结果 | 走哪条 | 原因 |
//! |------|----------|----------|--------|------|
//! | Windows | `auto`（默认） | 找到屏幕键盘程序 | 系统 | [`Source::AutoProbed`] |
//! | Windows | `auto` | 没找到 | 内置 | [`Source::AutoNoIme`] |
//! | Windows | `auto` | 探测出错 | 内置 | [`Source::FailSafe`] |
//! | Windows | `system` | 找到 | 系统 | [`Source::ForcedByAdmin`] |
//! | Windows | `system` | 没找到 / 出错 | 内置 | [`Source::FailSafe`] |
//! | Windows | `builtin` | 无所谓 | 内置 | [`Source::ForcedByAdmin`] |
//! | Linux / 其它 | 任意 | 不探测 | 内置 | [`Source::PlatformDefault`] / [`Source::FailSafe`] |
//!
//! 结论只有一条底线：**任何分支都落到「能打字」的那条路上**，不存在
//! 「两边都没有、打不了字」的死角；界面侧在拉起系统软键盘失败时也会
//! 当场回落内置键盘（见 `visitor/src/main.rs` 的 `ensure_system_keyboard`）。
//!
//! 探测依据（不是拍脑袋）：Windows 上按**文件是否存在**判断有没有可用的
//! 系统软键盘程序 —— `%SystemRoot%\System32\osk.exe`（屏幕键盘）优先，
//! 其次 `%CommonProgramFiles%\microsoft shared\ink\TabTip.exe`（触控键盘）。
//! 判断「中文输入法装没装」不在我们能力范围内（那是管理员在系统里预置的），
//! 这里只回答「点输入框时能不能拉起一块系统软键盘」。
//!
//! 后台开关：环境变量 `SANXIAOYAO_INPUT_MODE`，取值 `auto` / `system` / `builtin`，
//! 缺省或写错都按 `auto`（写错不会让游客打不了字，只是回到自动）。

use std::path::PathBuf;

/// 后台开关的环境变量名。
pub const INPUT_MODE_ENV: &str = "SANXIAOYAO_INPUT_MODE";

/// 系统软键盘存在时，输入条往上抬的屏幕高度比例。
///
/// 为什么是固定比例而不是「量软键盘窗口」：`osk.exe` 是另一个进程的窗口，
/// 我们读不到它的几何（不引 Win32 依赖）；这块固定安全区让输入条落在
/// 软键盘上方，不至于被盖住。Windows 触控键盘停靠时会自己改我们的窗口尺寸，
/// 那种情况下界面本来就会自动让位，这块区域只是多一层保险。
pub const SYSTEM_LIFT_RATIO: f32 = 0.30;

/// 抬升上限（比屏幕一半低一点，免得小屏上把消息区吃光）。
pub const SYSTEM_LIFT_MAX_RATIO: f32 = 0.45;

/// 运行平台（只分「是不是 Windows」，其它一律按内置键盘走）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Linux,
    Other,
}

/// 当前进程的平台（编译期确定）。
pub fn current_platform() -> Platform {
    if cfg!(windows) {
        Platform::Windows
    } else if cfg!(target_os = "linux") {
        Platform::Linux
    } else {
        Platform::Other
    }
}

/// 后台/配置文件的强制开关。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InputMode {
    /// 自动判定（默认）：Windows 上探测系统软键盘，有就用、没有就内置。
    #[default]
    Auto,
    /// 强制系统输入法（Windows）；探测不到时仍兜底内置键盘。
    System,
    /// 强制内置键盘（触屏机上管理员不想要系统软键盘时用）。
    Builtin,
}

impl InputMode {
    /// 解析环境变量/配置文件里的字符串；不认识的返回 `None`（调用方回退 `Auto`）。
    ///
    /// 接受几个常见别名，省得管理员照着中文文档拼错：
    /// `auto` / `system` / `ime` / `system-ime` / `builtin` / `keyboard` / `builtin-keyboard`。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Some(InputMode::Auto),
            "system" | "ime" | "system-ime" | "system_keyboard" | "系统" => Some(InputMode::System),
            "builtin" | "keyboard" | "builtin-keyboard" | "内置" => Some(InputMode::Builtin),
            _ => None,
        }
    }

    /// 从环境变量读开关；没设或写错都按 `Auto`。
    pub fn from_env() -> Self {
        std::env::var(INPUT_MODE_ENV)
            .ok()
            .and_then(|v| Self::parse(&v))
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            InputMode::Auto => "自动",
            InputMode::System => "系统输入法",
            InputMode::Builtin => "内置键盘",
        }
    }
}

/// 本轮最终走哪条输入路。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputPath {
    /// 普通输入框 + 系统软键盘（不画自绘键盘）。
    System,
    /// 自绘上滑键盘（字母/数字/标点/常用词，Linux 另有拼音候选）。
    Builtin,
}

/// 为什么走这条（写日志、界面提示、验收报告都用它）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// 自动探测到系统软键盘。
    AutoProbed,
    /// 自动探测没找到系统软键盘。
    AutoNoIme,
    /// 探测过程出错（环境变量缺失、IO 报错…），按「没有」处理。
    FailSafe,
    /// 后台开关点名要走这条。
    ForcedByAdmin,
    /// 平台决定（Linux 默认内置）。
    PlatformDefault,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::AutoProbed => "自动探测：找到系统软键盘",
            Source::AutoNoIme => "自动探测：没找到系统软键盘",
            Source::FailSafe => "探测失败/强制项不可用：兜底内置键盘",
            Source::ForcedByAdmin => "后台开关指定",
            Source::PlatformDefault => "平台默认：内置键盘",
        }
    }
}

/// 系统软键盘探测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// 找到可用的软键盘程序（带上路径，界面直接拿它拉起）。
    Found(PathBuf),
    /// 该平台没有可探测的系统软键盘（Linux / 其它）。
    Unsupported,
    /// 没找到（Windows 上没有 osk.exe / TabTip.exe）。
    NotFound,
    /// 探测本身出错（环境变量缺失、文件系统报错），按「没找到」处理但原因不同。
    Failed(String),
}

/// 判定结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub path: InputPath,
    pub source: Source,
    /// 系统软键盘程序路径（只有走系统路径且探测成功时才有）。
    pub osk: Option<PathBuf>,
}

impl Decision {
    /// 写日志/报告用的一行说明。
    pub fn describe(&self) -> String {
        let p = match self.path {
            InputPath::System => "系统输入法（普通输入框 + 系统软键盘）",
            InputPath::Builtin => "内置键盘（界面内自绘）",
        };
        format!("{p}；依据：{}", self.source.label())
    }
}

/// 纯判定：平台 + 后台开关 + 探测结果 → 走哪条。
///
/// 所有分支都有返回值，**没有**「两条都不走」的出口（见本文件顶部表格）。
pub fn decide(platform: Platform, mode: InputMode, probe: &Probe) -> Decision {
    let builtin = |source: Source| Decision {
        path: InputPath::Builtin,
        source,
        osk: None,
    };
    let system = |source: Source, p: &PathBuf| Decision {
        path: InputPath::System,
        source,
        osk: Some(p.clone()),
    };
    match mode {
        // 管理员点名内置：不再探测结果如何。
        InputMode::Builtin => builtin(Source::ForcedByAdmin),
        // 点名系统：只在真能拉起时才走系统；拉不起就兜底内置，绝不死角。
        InputMode::System => match (platform, probe) {
            (Platform::Windows, Probe::Found(p)) => system(Source::ForcedByAdmin, p),
            // Linux 上「强制系统输入法」不可实现：按平台默认回落内置。
            (Platform::Linux, _) => builtin(Source::FailSafe),
            (Platform::Other, _) => builtin(Source::FailSafe),
            (Platform::Windows, Probe::NotFound) => builtin(Source::FailSafe),
            (Platform::Windows, Probe::Failed(_)) => builtin(Source::FailSafe),
            (Platform::Windows, Probe::Unsupported) => builtin(Source::FailSafe),
        },
        // 自动：Windows 上按探测结果；其它平台不探测，直接内置。
        InputMode::Auto => match platform {
            Platform::Windows => match probe {
                Probe::Found(p) => system(Source::AutoProbed, p),
                Probe::NotFound => builtin(Source::AutoNoIme),
                Probe::Failed(_) => builtin(Source::FailSafe),
                Probe::Unsupported => builtin(Source::FailSafe),
            },
            _ => builtin(Source::PlatformDefault),
        },
    }
}

/// 系统软键盘程序的两个候选路径（按优先级）。
///
/// 纯计算，不碰文件系统：`system_root` 是 `%SystemRoot%`，`common_program_files`
/// 是 `%CommonProgramFiles%`。真实探测由 [`probe_osk`] 注入「文件是否存在」。
pub fn osk_candidates(
    system_root: Option<&std::ffi::OsStr>,
    common_program_files: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(root) = system_root {
        out.push(PathBuf::from(root).join("System32").join("osk.exe"));
    }
    if let Some(cpf) = common_program_files {
        out.push(
            PathBuf::from(cpf)
                .join("microsoft shared")
                .join("ink")
                .join("TabTip.exe"),
        );
    }
    out
}

/// 探测系统软键盘。
///
/// `exists` 由调用方注入（真实环境传 `|p| p.is_file()`），所以这段逻辑在
/// Windows runner 上可以用假文件集合单测；Linux 上调用方直接传
/// `Platform::Linux` 的结论，不依赖这个函数。
pub fn probe_osk(
    system_root: Option<&std::ffi::OsStr>,
    common_program_files: Option<&std::ffi::OsStr>,
    exists: impl Fn(&std::path::Path) -> bool,
) -> Probe {
    let cands = osk_candidates(system_root, common_program_files);
    if cands.is_empty() {
        // 两个环境变量都没有：不是「没有软键盘」，是「没法判断」。
        return Probe::Failed("SystemRoot / CommonProgramFiles 都缺失，无法探测".into());
    }
    if let Some(p) = cands.into_iter().find(|p| exists(p)) {
        return Probe::Found(p);
    }
    Probe::NotFound
}

/// 系统路径下输入条要向上让出的高度（像素）。
///
/// * 输入框没焦点（游客看消息）→ 0，不白占地方；
/// * 有焦点 → 屏幕高度 × [`SYSTEM_LIFT_RATIO`]（30%）。
///
/// [`SYSTEM_LIFT_MAX_RATIO`]（45%）是**上限保险**：当前 30% 永远低于它，
/// 主要防止以后有人调大比例时把消息区吃光；对小屏它也保证不会超过半屏。
pub fn system_lift_h(screen_h: f32, focused: bool) -> f32 {
    if !focused || !screen_h.is_finite() || screen_h <= 0.0 {
        return 0.0;
    }
    let lift = screen_h * SYSTEM_LIFT_RATIO;
    lift.min(screen_h * SYSTEM_LIFT_MAX_RATIO).max(0.0)
}

/// 自绘键盘这一帧是否可见。
///
/// 系统路径下**永远不可见**（哪怕 `kbd_open` 因为历史状态还是真），
/// 这是「两路不能打架」的硬闸：只有内置路径 + 展开态才画。
pub fn builtin_keyboard_visible(path: InputPath, kbd_open: bool) -> bool {
    path == InputPath::Builtin && kbd_open
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn found(p: &str) -> Probe {
        Probe::Found(PathBuf::from(p))
    }

    #[test]
    fn env_switch_parses_aliases_and_rejects_garbage() {
        assert_eq!(InputMode::parse("auto"), Some(InputMode::Auto));
        assert_eq!(InputMode::parse(""), Some(InputMode::Auto));
        assert_eq!(InputMode::parse(" SYSTEM "), Some(InputMode::System));
        assert_eq!(InputMode::parse("ime"), Some(InputMode::System));
        assert_eq!(InputMode::parse("builtin"), Some(InputMode::Builtin));
        assert_eq!(InputMode::parse("keyboard"), Some(InputMode::Builtin));
        assert_eq!(InputMode::parse("handwrite"), None);
        assert_eq!(InputMode::parse("系统"), Some(InputMode::System));
        assert_eq!(InputMode::parse("内置"), Some(InputMode::Builtin));
    }

    #[test]
    fn auto_on_windows_with_soft_keyboard_takes_system_path() {
        let d = decide(Platform::Windows, InputMode::Auto, &found("C:/Windows/System32/osk.exe"));
        assert_eq!(d.path, InputPath::System);
        assert_eq!(d.source, Source::AutoProbed);
        assert_eq!(d.osk.as_deref(), Some(std::path::Path::new("C:/Windows/System32/osk.exe")));
    }

    #[test]
    fn auto_on_windows_without_soft_keyboard_falls_back_to_builtin() {
        let d = decide(Platform::Windows, InputMode::Auto, &Probe::NotFound);
        assert_eq!(d.path, InputPath::Builtin);
        assert_eq!(d.source, Source::AutoNoIme);
        assert!(d.osk.is_none());
    }

    #[test]
    fn failed_probe_never_leaves_visitor_without_a_keyboard() {
        for probe in [
            Probe::Failed("env missing".into()),
            Probe::Unsupported,
            Probe::NotFound,
        ] {
            for mode in [InputMode::Auto, InputMode::System] {
                let d = decide(Platform::Windows, mode, &probe);
                assert_eq!(
                    d.path,
                    InputPath::Builtin,
                    "探测 {probe:?} + 开关 {mode:?} 必须兜底内置键盘"
                );
            }
        }
    }

    #[test]
    fn linux_always_uses_builtin_even_when_forced_to_system() {
        let d = decide(Platform::Linux, InputMode::Auto, &Probe::Unsupported);
        assert_eq!(d.path, InputPath::Builtin);
        assert_eq!(d.source, Source::PlatformDefault);
        let d = decide(Platform::Linux, InputMode::System, &Probe::Unsupported);
        assert_eq!(d.path, InputPath::Builtin);
        assert_eq!(d.source, Source::FailSafe);
    }

    #[test]
    fn forced_builtin_wins_even_when_system_keyboard_exists() {
        let d = decide(Platform::Windows, InputMode::Builtin, &found("C:/Windows/System32/osk.exe"));
        assert_eq!(d.path, InputPath::Builtin);
        assert_eq!(d.source, Source::ForcedByAdmin);
        assert!(d.osk.is_none());
    }

    #[test]
    fn forced_system_requires_a_launchable_program() {
        let d = decide(Platform::Windows, InputMode::System, &found("C:/Windows/System32/osk.exe"));
        assert_eq!(d.path, InputPath::System);
        assert_eq!(d.source, Source::ForcedByAdmin);
        let d = decide(Platform::Windows, InputMode::System, &Probe::NotFound);
        assert_eq!(d.path, InputPath::Builtin);
        assert_eq!(d.source, Source::FailSafe);
    }

    #[test]
    fn probe_prefers_osk_over_touch_keyboard() {
        let root = OsStr::new(r"C:\Windows");
        let cpf = OsStr::new(r"C:\Program Files\Common Files");
        let hits = vec![
            PathBuf::from(r"C:\Windows\System32\osk.exe"),
            PathBuf::from(r"C:\Program Files\Common Files\microsoft shared\ink\TabTip.exe"),
        ];
        let p = probe_osk(Some(root), Some(cpf), |q| hits.contains(&q.to_path_buf()));
        assert_eq!(p, Probe::Found(PathBuf::from(r"C:\Windows\System32\osk.exe")));
    }

    #[test]
    fn probe_falls_back_to_touch_keyboard_then_not_found() {
        let root = OsStr::new(r"C:\Windows");
        let cpf = OsStr::new(r"C:\Program Files\Common Files");
        let tabtip = PathBuf::from(r"C:\Program Files\Common Files\microsoft shared\ink\TabTip.exe");
        let p = probe_osk(Some(root), Some(cpf), |q| q == tabtip);
        assert_eq!(p, Probe::Found(tabtip));
        let p = probe_osk(Some(root), Some(cpf), |_| false);
        assert_eq!(p, Probe::NotFound);
        let p = probe_osk(None, None, |_| true);
        assert!(matches!(p, Probe::Failed(_)));
    }

    #[test]
    fn system_lift_only_when_input_is_focused() {
        assert_eq!(system_lift_h(1080.0, false), 0.0);
        assert_eq!(system_lift_h(1080.0, true), 324.0);
        // 小屏同样按 30%（90），且低于 45% 上限（135）。
        assert_eq!(system_lift_h(300.0, true), 90.0);
        assert_eq!(system_lift_h(0.0, true), 0.0);
        assert_eq!(system_lift_h(f32::NAN, true), 0.0);
    }

    #[test]
    fn builtin_keyboard_is_never_drawn_on_system_path() {
        assert!(builtin_keyboard_visible(InputPath::Builtin, true));
        assert!(!builtin_keyboard_visible(InputPath::Builtin, false));
        assert!(!builtin_keyboard_visible(InputPath::System, true));
        assert!(!builtin_keyboard_visible(InputPath::System, false));
    }

    #[test]
    fn decision_describes_both_paths_in_chinese() {
        let d = decide(Platform::Windows, InputMode::Auto, &found("C:/Windows/System32/osk.exe"));
        assert!(d.describe().contains("系统输入法"));
        let d = decide(Platform::Linux, InputMode::Auto, &Probe::Unsupported);
        assert!(d.describe().contains("内置键盘"));
    }
}
