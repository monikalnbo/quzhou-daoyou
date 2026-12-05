//! 只做一件事：把官方 release 里的 `rime.lib`（导入库）接到链接器上。
//!
//! - `RIME_LIB_DIR`：包含 `rime.lib` 的目录（CI 里指向解压后的 vendor 目录）。
//! - 运行时 rime.dll 与 exe 同目录（CI 里显式拷贝）。
//!
//! 这里用「显式传搜索路径 + dylib」：rime.lib 是 MSVC 导入库（不是静态实现库），
//! 链接器按库名解析 `__imp_RimeXxx` 符号，并在 PE 里写一条对 rime.dll 的导入。

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=RIME_LIB_DIR");
    let dir = match std::env::var("RIME_LIB_DIR") {
        Ok(d) if !d.is_empty() => d,
        _ => panic!("缺少环境变量 RIME_LIB_DIR（指向含 rime.lib 的目录）"),
    };
    let lib = Path::new(&dir).join("rime.lib");
    if !lib.is_file() {
        panic!("找不到 {}", lib.display());
    }
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-lib=dylib=rime");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-lib=dylib=user32");
        println!("cargo:rustc-link-lib=dylib=kernel32");
    }
}
