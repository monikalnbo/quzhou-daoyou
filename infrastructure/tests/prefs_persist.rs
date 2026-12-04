//! 跨进程持久化验收：真起两个进程，验证「改值 → 关闭 → 重开仍是新值」。
//!
//! 本测试用 `std::process::Command` 在本机真实启动 `prefs_probe`（同一份
//! `prefs` 读写代码），用 `SANXIAOYAO_CONFIG_DIR` 把配置目录指到一个临时目录，
//! 绝不碰用户真实配置。CI 里 windows-latest 会真跑一遍。
use std::path::PathBuf;
use std::process::Command;

fn probe_bin() -> PathBuf {
    // 集成测试的可执行文件在 target/debug/deps/<name>-<hash>；同一 target 目录下
    // 的 bin 产物在 target/debug/。CARGO_BIN_EXE_<name> 由 cargo 直接提供，
    // 但那是「本 crate 的 bin」——这里正好是同一个 crate。
    PathBuf::from(env!("CARGO_BIN_EXE_prefs_probe"))
}

fn run(envdir: &str, args: &[&str]) -> String {
    let out = Command::new(probe_bin())
        .args(args)
        .env("SANXIAOYAO_CONFIG_DIR", envdir)
        .output()
        .expect("启动 prefs_probe 失败");
    assert!(
        out.status.success(),
        "prefs_probe {args:?} 失败：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn field(stdout: &str, key: &str) -> String {
    stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("输出里没有 {key}：\n{stdout}"))
        .to_string()
}

#[test]
fn survives_process_restart() {
    let dir = std::env::temp_dir().join(format!(
        "sanguai_prefs_proc_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let dir_s = dir.to_string_lossy().to_string();

    // 进程 1：确认是首次（文件还不存在），改成 白布小妖 / 音量 0.35 / 关动画。
    let first = run(&dir_s, &["show"]);
    assert_eq!(field(&first, "exists"), "false", "第一次不该有配置文件");
    assert_eq!(field(&first, "monster"), "dujiao");
    assert_eq!(field(&first, "font_body"), "15.5", "默认字号应对应 15.5");
    run(&dir_s, &["set", "monster", "baibu"]);
    run(&dir_s, &["set", "volume", "0.35"]);
    run(&dir_s, &["set", "anim", "false"]);
    run(&dir_s, &["set", "guide_done", "true"]);
    run(&dir_s, &["set", "font_body", "19.0"]);
    let path = field(&run(&dir_s, &["show"]), "path");
    assert!(PathBuf::from(&path).is_file(), "配置文件应真实落盘：{path}");
    // 配置文件应该在指定的配置目录里，而不是当前工作目录 / exe 旁边。
    assert!(
        PathBuf::from(&path).starts_with(&dir),
        "配置写到别处去了：{path} 不在 {dir_s} 下"
    );

    // 进程 2（全新进程，不复用任何内存状态）：读到的必须还是新值。
    let second = run(&dir_s, &["show"]);
    assert_eq!(field(&second, "exists"), "true");
    assert_eq!(field(&second, "monster"), "baibu", "重启后小妖应保持");
    assert_eq!(field(&second, "volume"), "0.350", "重启后音量应保持");
    assert_eq!(field(&second, "anim"), "false", "重启后动画开关应保持");
    assert_eq!(field(&second, "guide_done"), "true");
    assert_eq!(field(&second, "font_body"), "19.0", "重启后字号应保持");
    assert_eq!(field(&second, "path"), path, "两次必须指向同一个文件");

    // 目录里只应有正式文件，没有 .tmp 残留（原子写的证据）。
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(names, vec!["visitor.json".to_string()], "残留临时文件：{names:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_file_does_not_crash_and_keeps_good_fields() {
    let dir = std::env::temp_dir().join(format!(
        "sanguai_prefs_bad_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let dir_s = dir.to_string_lossy().to_string();
    // 手写一份「一个字段坏了、其余是好的」配置。
    std::fs::write(
        dir.join("visitor.json"),
        r#"{"version":1,"monster":"yaguai","volume":"loud","anim":false,"guide_done":true}"#,
    )
    .unwrap();

    // 进程照样能起来、能读出好字段；坏掉的那个字段回退默认，不整份重置。
    let out = run(&dir_s, &["show"]);
    assert_eq!(field(&out, "monster"), "yaguai");
    assert_eq!(field(&out, "volume"), "0.800");
    assert_eq!(field(&out, "anim"), "false");
    assert_eq!(field(&out, "guide_done"), "true");
    // 老配置没有 font_body 字段：回默认字号，不算错误。
    assert_eq!(field(&out, "font_body"), "15.5");

    // 整份都坏掉：回默认值，但进程不崩、不写坏文件。
    std::fs::write(dir.join("visitor.json"), "{not json at all").unwrap();
    let out = run(&dir_s, &["show"]);
    assert_eq!(field(&out, "monster"), "dujiao");
    assert_eq!(field(&out, "exists"), "true");

    let _ = std::fs::remove_dir_all(&dir);
}
