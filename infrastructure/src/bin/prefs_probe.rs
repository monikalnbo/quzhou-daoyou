//! 持久化验证用的小工具（只服务测试/验收，不参与三端产品）。
//!
//! `prefs_probe show`        打印当前配置文件路径 + 读到的字段值
//! `prefs_probe set <k> <v>` 用产品同一套 `prefs::save` 改一个字段（monster /
//!                           volume / anim / guide_done / telemetry_enabled / font_body），
//!                           验证「改值 → 关闭 → 重开是新值」。
use sanguai_infrastructure::prefs;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("show") => {
            let (p, path) = prefs::load("visitor");
            println!("path={}", path.display());
            println!("exists={}", path.is_file());
            println!("version={}", p.version);
            println!("monster={}", p.monster);
            println!("volume={:.3}", p.volume);
            println!("anim={}", p.anim);
            println!("guide_done={}", p.guide_done);
            println!("telemetry_enabled={}", p.telemetry_enabled);
            println!("font_body={:.1}", p.font_body);
        }
        Some("set") if args.len() >= 3 => {
            let (mut p, path) = prefs::load("visitor");
            match args[1].as_str() {
                "monster" => p.monster = args[2].clone(),
                "volume" => p.volume = args[2].parse().expect("volume 要个数字"),
                "anim" => p.anim = args[2] == "true",
                "guide_done" => p.guide_done = args[2] == "true",
                "telemetry_enabled" => p.telemetry_enabled = args[2] == "true",
                "font_body" => p.font_body = args[2].parse().expect("font_body 要个数字"),
                other => {
                    eprintln!("未知字段 {other}");
                    std::process::exit(2);
                }
            }
            prefs::save_to(&path, &p).expect("写配置失败");
            println!("wrote={}", path.display());
        }
        _ => {
            eprintln!("用法: prefs_probe show | prefs_probe set <字段> <值>");
            std::process::exit(2);
        }
    }
}
