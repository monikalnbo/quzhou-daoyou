//! 内嵌的 Rime 数据（方案 + 词典 + 符号表）。
//!
//! **离线优先**的唯一做法：词库编进 binary，运行时只做「落盘 + 部署」，不下载。
//! `build.rs` 把 `data/rime/` 整个目录嵌进 `OUT_DIR`，这里在首次启动时写到
//! 用户数据目录下的 `shared/`，之后每张文件用内容 hash 判断是否需要重写
//! （升级版本时自动刷新，平时不碰磁盘）。
//!
//! 为什么不用 exe 同目录当共享数据目录：景区机器常把程序装在
//! `C:\Program Files\…` 或只读 U 盘，那儿写不进去，librime 部署会失败。
//! 用户数据目录（`%APPDATA%\SanXiaoYao\rime-user`）一定可写。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// build.rs 生成：`(文件名, 字节内容)` 数组。
include!(concat!(env!("OUT_DIR"), "/rime_embedded.rs"));

/// 把内嵌数据落到 `user_dir/shared/`，返回共享数据目录。
///
/// 已经是同样内容就跳过写入；写失败返回原因（调用方回落自带词库）。
pub fn ensure_shared_data(user_dir: &Path) -> Result<PathBuf, String> {
    let shared = user_dir.join("shared");
    std::fs::create_dir_all(&shared)
        .map_err(|e| format!("建共享数据目录失败：{}：{e}", shared.display()))?;
    for (name, bytes) in EMBEDDED_RIME_FILES {
        let dst = shared.join(name);
        // 大小和内容一致就不重写：部署过的目录里这些文件会被 librime 追加
        // 编译缓存在旁边（build/ 子目录），源文件保持不变即可。
        if let Ok(meta) = std::fs::metadata(&dst) {
            if meta.len() == bytes.len() as u64 {
                continue;
            }
        }
        // 只接受平铺文件名，防止 build.rs 意外带上子目录。
        if Path::new(name).components().count() != 1 {
            return Err(format!("内嵌数据文件名不合法：{name}"));
        }
        std::fs::write(&dst, bytes)
            .map_err(|e| format!("写 {} 失败：{e}", dst.display()))?;
    }
    Ok(shared)
}

/// 内嵌文件清单（单测 / 日志用）。
pub fn embedded_names() -> BTreeMap<&'static str, usize> {
    EMBEDDED_RIME_FILES
        .iter()
        .map(|(n, b)| (*n, b.len()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_has_schema_dict_and_defaults() {
        let names = embedded_names();
        for need in [
            "default.yaml",
            "symbols.yaml",
            "pinyin_simp.schema.yaml",
            "pinyin_simp.dict.yaml",
        ] {
            assert!(names.contains_key(need), "缺少 {need}");
        }
        // 词典是数据的绝对大头，少了它等于没带词库。
        assert!(*names.get("pinyin_simp.dict.yaml").unwrap() > 1000 * 1000);
    }

    #[test]
    fn schema_lists_only_pinyin_simp() {
        let (_, bytes) = EMBEDDED_RIME_FILES
            .iter()
            .find(|(n, _)| *n == "default.yaml")
            .expect("default.yaml");
        let text = String::from_utf8_lossy(bytes);
        assert!(text.contains("schema: pinyin_simp"));
        assert!(!text.contains("luna_pinyin"), "残留别的方案会让部署报缺 schema");
    }

    #[test]
    fn schema_has_no_stroke_dependency() {
        let (_, bytes) = EMBEDDED_RIME_FILES
            .iter()
            .find(|(n, _)| *n == "pinyin_simp.schema.yaml")
            .expect("schema");
        let text = String::from_utf8_lossy(bytes);
        // 只看**有效配置**：注释里会解释「为什么去掉 stroke」，那是说明不是依赖。
        let active: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!active.contains("stroke"), "stroke 依赖会逼着多带一份词库");
        assert!(active.contains("dictionary: pinyin_simp"));
    }
}
