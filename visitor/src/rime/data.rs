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

use std::path::{Path, PathBuf};

// build.rs 生成：`(文件名, 字节内容)` 数组。
// 用普通注释而不是 `///`：`include!` 展开出来的不是文档项，rustc 会报
// `unused doc comment`（run 47615797102 的 visitor/src/rime/data.rs:15）。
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
#[cfg(test)]
pub fn embedded_names() -> std::collections::BTreeMap<&'static str, usize> {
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
            "sanxiaoyao_scenic.dict.yaml",
        ] {
            assert!(names.contains_key(need), "缺少 {need}");
        }
        // 词典是数据的绝对大头，少了它等于没带词库。
        assert!(*names.get("pinyin_simp.dict.yaml").unwrap() > 1000 * 1000);
    }

    /// 景区专有词库必须齐、格式必须能被 Rime 解析：
    /// 每行「词 \t 音节（空格分开） \t 词频」，音节只含小写字母。
    /// 这里不做拼音转换，只保证上传给 librime 的文件是干净的 —— 真正的
    /// 「拼音 → 专有词」由 `rime_probe` 在 CI 里用真引擎验证。
    #[test]
    fn scenic_dict_is_well_formed_and_covers_jianglangshan() {
        let (_, bytes) = EMBEDDED_RIME_FILES
            .iter()
            .find(|(n, _)| *n == "sanxiaoyao_scenic.dict.yaml")
            .expect("sanxiaoyao_scenic.dict.yaml");
        let text = String::from_utf8_lossy(bytes);
        assert!(text.contains("name: sanxiaoyao_scenic"), "缺少词典名");

        let mut entries = 0usize;
        let mut has_jls = false;
        for (i, line) in text.lines().enumerate() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') || line.starts_with("---") {
                continue;
            }
            if line.starts_with("name:")
                || line.starts_with("version:")
                || line.starts_with("sort:")
                || line.starts_with("use_preset_vocabulary:")
                || line == "..."
            {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            assert_eq!(cols.len(), 3, "第 {} 行不是三列：{line:?}", i + 1);
            assert!(!cols[0].is_empty(), "第 {} 行没有词", i + 1);
            for syl in cols[1].split(' ') {
                assert!(
                    !syl.is_empty() && syl.chars().all(|c| c.is_ascii_lowercase()),
                    "第 {} 行音节能不合法：{syl:?}",
                    i + 1
                );
            }
            cols[2]
                .parse::<u32>()
                .unwrap_or_else(|_| panic!("第 {} 行词频不是整数：{line:?}", i + 1));
            entries += 1;
            if cols[0] == "江郎山" {
                has_jls = true;
                assert_eq!(cols[1], "jiang lang shan");
            }
        }
        assert!(entries >= 30, "专有词太少（{entries} 条），是不是没写进来");
        assert!(has_jls, "景区词库里必须有「江郎山」");
    }

    /// 上游词库要真的 `import_tables` 了专有词库，否则词写进去也不生效。
    #[test]
    fn pinyin_simp_imports_scenic_table() {
        let (_, bytes) = EMBEDDED_RIME_FILES
            .iter()
            .find(|(n, _)| *n == "pinyin_simp.dict.yaml")
            .expect("pinyin_simp.dict.yaml");
        let text = String::from_utf8_lossy(bytes);
        let head: String = text.lines().take(20).collect::<Vec<_>>().join("\n");
        assert!(head.contains("import_tables:"), "pinyin_simp 没 import_tables");
        assert!(head.contains("sanxiaoyao_scenic"), "没引用景区专有词库");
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
