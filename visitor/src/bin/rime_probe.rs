//! 中文引擎自检（CI 与现场排查共用）。
//!
//! 用法：
//! ```text
//! rime_probe [用户数据目录]
//! ```
//! 不给目录就在系统临时目录里新建一个（每次跑都是全新部署，最接近景区机器
//! 第一次开机）。做四件事并逐条打印：
//!
//! 1. 加载 librime、部署内嵌词库、切到 `pinyin_simp`；
//! 2. 打 `nihao` → 第一条候选必须是「你好」，上屏后文本是「你好」；
//! 3. 打 `shi` 取第一页、翻到第二页（词库里一千多条，一定有第二页）；
//! 4. 打 `menpiao` → 首选含「票」；
//! 5. 一句整句（我想问洗手间厕所在哪里吗），逐段上屏，拼出来不少于 9 个字。
//!
//! 任意一条失败退出码 1，全部通过退出码 0。

use std::path::PathBuf;

use sanguai_visitor::rime::RimeEngine;

fn step(name: &str, ok: bool, detail: String) {
    println!("{} {name}: {detail}", if ok { "[ok]" } else { "[FAIL]" });
    if !ok {
        std::process::exit(1);
    }
}

fn main() {
    let user_dir: PathBuf = match std::env::args().nth(1) {
        Some(p) => PathBuf::from(p),
        None => std::env::temp_dir().join(format!("sanxiaoyao-rime-probe-{}", std::process::id())),
    };
    println!("用户数据目录：{}", user_dir.display());

    let mut eng = match RimeEngine::open(&user_dir) {
        Ok(e) => e,
        Err(e) => {
            println!("[FAIL] 引擎启动失败：{e}");
            std::process::exit(1);
        }
    };
    step(
        "librime",
        true,
        format!("版本 {}，方案 {:?}", eng.version(), eng.schema_ids()),
    );

    // 1) 你好
    eng.set_input("nihao");
    let snap = eng.snapshot();
    let first = snap.candidates.first().map(|c| c.text.clone()).unwrap_or_default();
    step(
        "nihao→你好",
        first == "你好" && snap.candidates.len() >= 3,
        format!("preedit='{}' 首页 {:?}", snap.preedit, texts(&snap)),
    );
    let committed = eng.commit_index(0).unwrap_or_default();
    step("上屏", committed == "你好", format!("上屏文本='{committed}'"));

    // 2) 翻页。`shi` 在词库里有一千多条，第一页后面一定还有。
    // 顺带查 menpiao 首选是「门票」（只断言含「票」，不锁死整词，避免词库
    // 权重微调时误报）。
    eng.set_input("shi");
    let p0 = eng.snapshot();
    step(
        "shi 首页",
        p0.candidates.len() >= 5 && p0.has_next,
        format!("page={} 共 {} 条，有下一页={}", p0.page_no, p0.candidates.len(), p0.has_next),
    );
    eng.page(1);
    let p1 = eng.snapshot();
    step(
        "翻页",
        p1.page_no == 1 && !p1.candidates.is_empty(),
        format!("第 {} 页 {:?}", p1.page_no, texts(&p1)),
    );
    eng.page(-1);
    let p_back = eng.snapshot();
    step(
        "翻回第一页",
        p_back.page_no == 0,
        format!("第 {} 页 {:?}", p_back.page_no, texts(&p_back)),
    );
    eng.clear();
    eng.set_input("menpiao");
    let mp = eng.snapshot();
    let mp_first = mp.candidates.first().map(|c| c.text.clone()).unwrap_or_default();
    step(
        "menpiao → 门票",
        mp_first.contains('票'),
        format!("首选 {mp_first:?}，首页 {:?}", texts(&mp)),
    );
    eng.clear();

    // 2b) 景区专有词：走 import_tables 合并进来的 sanxiaoyao_scenic。
    // 这条是「自定义词库真的生效」的唯一硬证据 —— 通用词库里没有「江郎山」。
    eng.set_input("jianglangshan");
    let jls = eng.snapshot();
    let jls_first = jls.candidates.first().map(|c| c.text.clone()).unwrap_or_default();
    let jls_has = jls.candidates.iter().any(|c| c.text == "江郎山");
    let jls_committed = eng.commit_index(
        jls.candidates.iter().position(|c| c.text == "江郎山").unwrap_or(0),
    )
    .unwrap_or_default();
    step(
        "jianglangshan → 江郎山",
        jls_has && jls_committed == "江郎山",
        format!("首选 {jls_first:?}，上屏 {jls_committed:?}，首页 {:?}", texts(&jls)),
    );
    // 「衢州」两个字都要能一次整词上屏，验证多字专有词不是靠单字拼的。
    eng.set_input("quzhou");
    let qz = eng.snapshot();
    let qz_has = qz.candidates.iter().any(|c| c.text == "衢州");
    if qz_has {
        let i = qz.candidates.iter().position(|c| c.text == "衢州").unwrap();
        let got = eng.commit_index(i).unwrap_or_default();
        step("quzhou → 衢州", got == "衢州", format!("上屏 {got:?}"));
    } else {
        step("quzhou → 衢州", false, format!("首页 {:?}", texts(&qz)));
    }
    eng.clear();

    // 3) 整句：逐段打拼音、取第一条候选
    let mut sentence = String::new();
    for (pinyin, expect) in [
        ("wo", "我"),
        ("xiang", "想"),
        ("wen", "问"),
        ("xishoujian", "洗手间"),
        ("cesuo", "厕所"),
        ("zai", "在"),
        ("nali", "哪里"),
    ] {
        eng.set_input(pinyin);
        let s = eng.snapshot();
        let got = s.candidates.first().map(|c| c.text.clone()).unwrap_or_default();
        let text = eng.commit_index(0).unwrap_or_default();
        let text = if text.is_empty() { got } else { text };
        println!("     {pinyin} → {text}（期望 {expect}）");
        sentence.push_str(&text);
    }
    eng.set_input("ma");
    let ma = eng.commit_index(0).unwrap_or_default();
    sentence.push_str(&ma);
    step(
        "整句",
        sentence.chars().count() >= 9,
        format!("「{sentence}」"),
    );

    println!("[all ok] 中文引擎自检通过");
}

fn texts(s: &sanguai_visitor::rime::Snapshot) -> Vec<String> {
    s.candidates.iter().map(|c| c.text.clone()).collect()
}
