//! 用户偏好配置（本轮新增）。
//!
//! 为什么不用 [`crate::LocalStore`]：那是 sled 库，落在 **exe 同目录**。
//! 安装到 `Program Files` 或只读介质时那里根本写不进去，偏好就不该放那儿。
//! 这里把偏好写到「当前用户自己的配置目录」：
//!
//! * Windows：`%APPDATA%\SanXiaoYao\visitor.json`
//! * macOS：`~/Library/Application Support/SanXiaoYao/visitor.json`
//! * Linux：`$XDG_CONFIG_HOME/sanxiaoyao/visitor.json`，缺省 `~/.config/sanxiaoyao/…`
//!
//! 三条硬要求：
//! 1. **字段级容错**：文件缺失 / JSON 语法坏 / 某个字段类型不对，都只影响那一个
//!    字段（回退默认值），其余能读出来的字段照常保留；任何情况都不 panic。
//! 2. **原子写**：先写同目录临时文件，`sync_all` 后 rename 覆盖正式文件，
//!    断电或崩溃时不会留下「写了一半」的配置。
//! 3. **值域钳制**：音量越界 / 妖精 id 不认识，一律收敛到合法值。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 配置文件里的版本号。以后改结构时靠它做迁移。
pub const PREFS_VERSION: u32 = 1;

/// 用户偏好（持久化字段）。
///
/// `history_open` 不在这里：历史侧栏是「当前窗口」的状态，不是用户偏好。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prefs {
    pub version: u32,
    /// 上次选中的小妖 id（`dujiao` / `baibu` / `yaguai`）。
    pub monster: String,
    /// 音量 0.0..=1.0（当前版本没有语音，只记录偏好）。
    pub volume: f32,
    /// 头像台是否播放帧动画。
    pub anim: bool,
    /// 首次启动引导是否已经走完（只引导一次）。
    pub guide_done: bool,
    /// 埋点事件是否允许**上报**到后台。默认 `false`（只落本地）。
    /// 关闭时事件只写本机 JSONL，不发任何网络请求。
    #[serde(default)]
    pub telemetry_enabled: bool,
    /// 界面字号（正文字号，pt）。设置抽屉的「字体大小」改的就是它；
    /// 默认等于界面基准字号，界面上按 14~22 之间可调。
    #[serde(default = "default_font_body")]
    pub font_body: f32,
}

pub const DEFAULT_MONSTER: &str = "dujiao";

/// 正文字号默认值（和 `sanguai_ui::FS_BODY` 一致；这里写常量是为了
/// 老配置文件没有这个字段时也能反序列化出同一个值）。
pub const DEFAULT_FONT_BODY: f32 = 15.5;
/// 可调字号下限 / 上限（和设置抽屉里的滑块范围一致）。
pub const FONT_BODY_MIN: f32 = 14.0;
pub const FONT_BODY_MAX: f32 = 22.0;

fn default_font_body() -> f32 {
    DEFAULT_FONT_BODY
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            version: PREFS_VERSION,
            monster: DEFAULT_MONSTER.to_string(),
            volume: 0.8,
            anim: true,
            guide_done: false,
            telemetry_enabled: false,
            font_body: DEFAULT_FONT_BODY,
        }
    }
}

impl Prefs {
    /// 把值收敛到合法范围。读文件和以后从界面写回都走这里，
    /// 保证「磁盘上的值永远是可用的值」。
    pub fn sanitize(&mut self) {
        if self.version == 0 || self.version > PREFS_VERSION {
            self.version = PREFS_VERSION;
        }
        if !matches!(self.monster.as_str(), "dujiao" | "baibu" | "yaguai") {
            self.monster = DEFAULT_MONSTER.to_string();
        }
        if !self.volume.is_finite() {
            self.volume = 0.0;
        }
        self.volume = self.volume.clamp(0.0, 1.0);
        if !self.font_body.is_finite() || self.font_body <= 0.0 {
            self.font_body = DEFAULT_FONT_BODY;
        }
        self.font_body = self.font_body.clamp(FONT_BODY_MIN, FONT_BODY_MAX);
    }
}

/// 应用配置根目录（不含 app 名，不做任何 IO）。
///
/// 和 [`prefs_dir`] 分开是为了能单测：在 Windows 上把 `APPDATA` 指到临时目录，
/// 直接断言「偏好落在 `%APPDATA%\SanXiaoYao`，而不是 exe 同目录」。
/// `appdata = None` 表示环境变量缺失（此时才降级到 exe 同目录）。
pub fn prefs_base(appdata: Option<&std::ffi::OsStr>) -> PathBuf {
    if cfg!(windows) {
        appdata
            .map(PathBuf::from)
            // APPDATA 理论上一定存在；真没有就退回 exe 同目录，宁可降级也不能 panic
            .unwrap_or_else(|| crate::db_path(""))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(|h| Path::new(&h).join("Library/Application Support"))
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

/// 应用配置目录（不存在则创建）。
pub fn prefs_dir(app: &str) -> PathBuf {
    let appdata = std::env::var_os("APPDATA");
    let dir = prefs_base(appdata.as_deref()).join(app);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 配置文件完整路径。`SANXIAOYAO_CONFIG_DIR` 可覆盖目录（自测 / 截图脚本用）。
pub fn prefs_path(app: &str) -> PathBuf {
    let dir = match std::env::var_os("SANXIAOYAO_CONFIG_DIR") {
        Some(d) if !d.is_empty() => {
            let p = PathBuf::from(d);
            let _ = std::fs::create_dir_all(&p);
            p
        }
        _ => prefs_dir(app),
    };
    dir.join(format!("{app}.json"))
}

/// 逐字段从 JSON 里取值。类型不对只是那一个字段回退，不动别的字段。
fn read_field<T: for<'de> Deserialize<'de>>(root: &serde_json::Value, key: &str) -> Option<T> {
    root.get(key)
        .and_then(|v| serde_json::from_value::<T>(v.clone()).ok())
}

/// 从文本解析（纯函数，单元测试直接用）。
///
/// 返回 `(偏好, 是否发生了回退)`：第二个值只用于日志/自检，不影响行为。
pub fn parse_str(text: &str) -> (Prefs, Vec<String>) {
    let mut out = Prefs::default();
    let mut notes = Vec::new();
    let root: serde_json::Value = match serde_json::from_str(text) {
        Ok(v @ serde_json::Value::Object(_)) => v,
        Ok(_) => {
            notes.push("配置顶层不是对象，整份回退默认值".to_string());
            return (out, notes);
        }
        Err(e) => {
            notes.push(format!("配置 JSON 解析失败（{e}），整份回退默认值"));
            return (out, notes);
        }
    };

    if let Some(v) = read_field::<u32>(&root, "version") {
        out.version = v;
    } else if root.get("version").is_some() {
        notes.push("version 字段类型不对，用默认值".to_string());
    }
    match read_field::<String>(&root, "monster") {
        Some(v) => out.monster = v,
        None if root.get("monster").is_some() => {
            notes.push("monster 字段类型不对，用默认值".to_string())
        }
        None => {}
    }
    match read_field::<f64>(&root, "volume") {
        Some(v) => out.volume = v as f32,
        None if root.get("volume").is_some() => {
            notes.push("volume 字段类型不对，用默认值".to_string())
        }
        None => {}
    }
    match read_field::<bool>(&root, "anim") {
        Some(v) => out.anim = v,
        None if root.get("anim").is_some() => notes.push("anim 字段类型不对，用默认值".to_string()),
        None => {}
    }
    match read_field::<bool>(&root, "guide_done") {
        Some(v) => out.guide_done = v,
        None if root.get("guide_done").is_some() => {
            notes.push("guide_done 字段类型不对，用默认值".to_string())
        }
        None => {}
    }
    match read_field::<bool>(&root, "telemetry_enabled") {
        Some(v) => out.telemetry_enabled = v,
        None if root.get("telemetry_enabled").is_some() => {
            notes.push("telemetry_enabled 字段类型不对，用默认值（关闭）".to_string())
        }
        None => {}
    }
    match read_field::<f64>(&root, "font_body") {
        Some(v) => out.font_body = v as f32,
        None if root.get("font_body").is_some() => {
            notes.push("font_body 字段类型不对，用默认字号".to_string())
        }
        // 老配置文件没有这个字段：不算错误，直接用默认字号。
        None => {}
    }

    // 值域收敛（妖精 id 不认识 / 音量越界）：不算错误，但要记一笔。
    let before = out.clone();
    out.sanitize();
    if before.monster != out.monster {
        notes.push(format!(
            "monster「{}」不认识，收敛到 {}",
            before.monster, out.monster
        ));
    }
    if before.volume != out.volume {
        notes.push(format!("volume {} 越界，收敛到 {}", before.volume, out.volume));
    }
    (out, notes)
}

/// 从文件读取。文件不存在 → 默认值；任何读错误 → 默认值（不崩）。
pub fn load(app: &str) -> (Prefs, PathBuf) {
    let path = prefs_path(app);
    let text = std::fs::read_to_string(&path).ok();
    let prefs = match text {
        Some(t) => parse_str(&t).0,
        None => Prefs::default(),
    };
    (prefs, path)
}

/// 原子写：同目录临时文件 → `sync_all` → rename 覆盖。
///
/// rename 在同一分区上是原子的：读者要么看到旧的完整文件，要么看到新的完整
/// 文件，不会看到写了一半的 JSON。临时文件名带进程号，避免同机两个实例互相踩。
pub fn save_to(path: &Path, prefs: &Prefs) -> std::io::Result<()> {
    let mut p = prefs.clone();
    p.sanitize();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_vec_pretty(&p)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_file_name(format!(
        "{}.{}.tmp",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("prefs.json"),
        std::process::id()
    ));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&body)?;
        f.write_all(b"\n")?;
        // 先把内容刷到磁盘，再让 rename 生效，顺序不能反。
        f.sync_all()?;
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// 写默认目录下的配置文件。
pub fn save(app: &str, prefs: &Prefs) -> std::io::Result<PathBuf> {
    let path = prefs_path(app);
    save_to(&path, prefs)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sanguai_prefs_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn defaults_when_text_is_garbage() {
        for bad in ["", "{", "null", "[1,2,3]", "\"nope\"", "{\"a\":"] {
            let (p, notes) = parse_str(bad);
            assert_eq!(p, Prefs::default(), "坏输入 {bad:?} 应整份回退默认值");
            assert!(!notes.is_empty(), "坏输入 {bad:?} 应留下说明");
        }
    }

    #[test]
    fn bad_field_keeps_the_others() {
        // volume 是字符串（类型不对），monster/anim/guide_done 都是好的：
        // 只有 volume 回退，其余字段照常保留——这就是「字段级回退」。
        let (p, notes) = parse_str(
            r#"{"version":1,"monster":"baibu","volume":"loud","anim":false,"guide_done":true,"telemetry_enabled":"yes"}"#,
        );
        assert_eq!(p.monster, "baibu", "好字段不能被坏字段连累");
        assert_eq!(p.volume, 0.8, "坏掉的 volume 用默认值");
        assert!(!p.anim);
        assert!(p.guide_done);
        assert!(!p.telemetry_enabled, "坏掉的开关必须回退为关闭");
        assert!(notes.iter().any(|n| n.contains("volume")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("telemetry_enabled")), "{notes:?}");
    }

    #[test]
    fn unknown_field_is_ignored() {
        let (p, _) = parse_str(r#"{"monster":"yaguai","volume":0.25,"future":123}"#);
        assert_eq!(p.monster, "yaguai");
        assert!((p.volume - 0.25).abs() < 1e-6);
    }

    /// 老版本设置文件里没有这个字段：必须按「关闭」处理，不能因为缺字段就不写或报错。
    #[test]
    fn telemetry_switch_defaults_to_off_for_old_files() {
        let (p, notes) = parse_str(r#"{"version":1,"monster":"dujiao","volume":0.5}"#);
        assert!(!p.telemetry_enabled, "缺字段必须默认关闭上报");
        assert!(notes.is_empty(), "缺字段不算错误：{notes:?}");

        let (on, _) = parse_str(r#"{"telemetry_enabled":true}"#);
        assert!(on.telemetry_enabled, "显式打开要生效");
    }

    #[test]
    fn out_of_range_is_clamped() {
        let (p, notes) = parse_str(r#"{"monster":"nonexist","volume":9.5,"anim":true}"#);
        assert_eq!(p.monster, DEFAULT_MONSTER);
        assert_eq!(p.volume, 1.0);
        assert!(p.anim);
        assert!(notes.iter().any(|n| n.contains("越界")), "{notes:?}");

        let (p2, _) = parse_str(r#"{"volume":-3,"monster":"dujiao"}"#);
        assert_eq!(p2.volume, 0.0);
    }

    #[test]
    fn save_then_load_roundtrip_is_atomic_and_clean() {
        let dir = tmpdir("roundtrip");
        let path = dir.join("visitor.json");
        let mut want = Prefs::default();
        want.monster = "yaguai".into();
        want.volume = 0.42;
        want.anim = false;
        want.guide_done = true;
        want.telemetry_enabled = true;
        save_to(&path, &want).unwrap();

        // 目录里只应剩下正式文件：临时文件必须已经被 rename 走了。
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["visitor.json".to_string()], "残留临时文件：{names:?}");

        let text = std::fs::read_to_string(&path).unwrap();
        let (got, notes) = parse_str(&text);
        assert_eq!(got, want, "写进去再读回来必须一致");
        assert!(notes.is_empty(), "自己写的文件不该有回退：{notes:?}");

        // 覆盖写：再存一份，旧内容被整体替换（rename 覆盖，不是追加）。
        let mut want2 = want.clone();
        want2.monster = "baibu".into();
        save_to(&path, &want2).unwrap();
        let (got2, _) = parse_str(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(got2, want2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_never_writes_out_of_range_values() {
        let dir = tmpdir("clamp");
        let path = dir.join("visitor.json");
        let mut bad = Prefs::default();
        bad.volume = 5.0;
        bad.monster = "dragon".into();
        save_to(&path, &bad).unwrap();
        let (got, _) = parse_str(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(got.volume, 1.0);
        assert_eq!(got.monster, DEFAULT_MONSTER);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tmpdir("missing");
        let path = dir.join("nope.json");
        assert!(!path.exists());
        let prefs = match std::fs::read_to_string(&path).ok() {
            Some(t) => parse_str(&t).0,
            None => Prefs::default(),
        };
        assert_eq!(prefs, Prefs::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 配置目录必须是「用户配置目录」，不能是 exe 同目录。
    ///
    /// Windows（Actions 上就是 windows-latest）：`%APPDATA%\SanXiaoYao\visitor.json`。
    /// 这条是产品最关心的「写入位置」证据：`prefs_base` 只做路径拼接、不碰环境变量
    /// 之外的东西，所以能把 APPDATA 指到任意目录再断言。
    #[cfg(windows)]
    #[test]
    fn default_location_is_appdata_not_exe_dir() {
        use std::ffi::OsStr;
        let fake = PathBuf::from(r"C:\Users\tester\AppData\Roaming");
        let base = prefs_base(Some(OsStr::new(fake.as_os_str())));
        assert_eq!(base, fake, "Windows 下必须用 %APPDATA% 作为根，不能是 exe 同目录");

        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap();
        assert_ne!(base, exe_dir, "配置根不得落在 exe 所在目录");
        // `.json` 文件名由 prefs_path 拼，这里只断言根 + app 名。
        assert_eq!(base.join("SanXiaoYao"), fake.join("SanXiaoYao"));
    }

    #[cfg(not(windows))]
    #[test]
    fn default_location_is_user_config_not_exe_dir() {
        let base = prefs_base(None);
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap();
        assert_ne!(base, exe_dir, "配置根不得落在 exe 所在目录");
        if std::env::var_os("XDG_CONFIG_HOME").is_some() || std::env::var_os("HOME").is_some() {
            let s = base.to_string_lossy();
            assert!(s.contains(".config") || s.contains("Application Support"), "{s}");
        }
    }
}
