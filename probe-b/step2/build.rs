use std::process::Command;

fn pkg_config(args: &[&str]) -> String {
    let out = Command::new("pkg-config")
        .args(args)
        .output()
        .expect("run pkg-config");
    assert!(out.status.success(), "pkg-config {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn main() {
    println!("cargo:rerun-if-env-changed=LIBPINYIN_PREFIX");
    let prefix = std::env::var("LIBPINYIN_PREFIX").expect("LIBPINYIN_PREFIX not set");
    println!("cargo:rustc-link-search=native={prefix}/lib");
    println!("cargo:rustc-link-lib=dylib=pinyin");
    // libpinyin 公开头文件用 glib 类型，链接期也需要 glib 的 g_free。
    for l in pkg_config(&["--libs", "glib-2.0"]).split_whitespace() {
        if let Some(rest) = l.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={rest}");
        } else if let Some(rest) = l.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={rest}");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
