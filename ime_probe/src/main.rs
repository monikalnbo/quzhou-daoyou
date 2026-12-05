//! 分支 C 探针：纯 Rust 拼音库能不能替掉 librime 的位置。
//!
//! 只回答三件事，多一个字都不写：
//!   1. 能编过吗？（warm-up）
//!   2. 给一段拼音，能拿出什么候选？（单字 / 词 / 整句）
//!   3. 体积增量多少？（把链接后的 exe 当二进制大小处理，词库是 include_bytes!，
//!      所以 exe 增量 ≈ 库 + 词库的静态增量。）
//!
//! 另一个对照库 `pinyin`（mozillazg/rust-pinyin）只做「汉字→拼音」，这里只验证
//! 它没有候选/组字能力，不做产品建议。

use std::process::ExitCode;
use std::time::Instant;

use inputx_pinyin::{PinyinEngine, Session};

/// 探针例句：单字、常用词、带点口语的短句、长句。
const SHORT: &str = "zhongguo";
const WORD: &str = "nihao";
const SENTENCE: &str = "womingshizaiquzhoudaoyou";
const LONG: &str = "mingtianwomenyaoququzhoujuyou";
/// 超过引擎 30 字节整句窗口的输入（用来如实暴露边界）。
const TOO_LONG: &str = "jintiantianqizhenbucuowomenyiqiqujianglangshankanshuiba";

fn main() -> ExitCode {
    println!("== Rust Pinyin IME Probe (inputx-pinyin) ==");
    println!("cargo pkg: sanguai-ime-probe {}", env!("CARGO_PKG_VERSION"));
    println!();

    let t0 = Instant::now();
    let engine = PinyinEngine::new();
    println!("[init] PinyinEngine::new() ok in {:?}", t0.elapsed());

    let dict = engine.dict();

    // ---- 1. 单字/词候选：直接 FST 精确查 ----
    for q in [SHORT, WORD, "shi", "ma", "menpiao"] {
        let t = Instant::now();
        let cands = dict.lookup(q);
        println!(
            "\n[lookup] {q:>10}  {:>4} cands  {:?}",
            cands.len(),
            t.elapsed()
        );
        for (i, c) in cands.iter().take(8).enumerate() {
            println!("   {}. {}", i + 1, c);
        }
    }

    // ---- 2. 组字会话：逐键输入 ----
    for input in [WORD, SENTENCE] {
        let mut s = Session::new(&engine);
        for ch in input.chars() {
            s.input_char(ch);
        }
        let t = Instant::now();
        let cands = s.candidates().to_vec();
        println!(
            "\n[session] input={input:?}  preedit={:?}  {:>4} cands  {:?}",
            s.input(),
            cands.len(),
            t.elapsed()
        );
        for (i, c) in cands.iter().take(8).enumerate() {
            println!("   {}. {}", i + 1, c);
        }
        // 选第一个上屏（提交）
        let committed = s.commit(0);
        println!("   commit#1 -> {:?}", committed);
    }

    // ---- 3. 整句（Viterbi 组句）：这是与 librime 最需要比的点 ----
    println!(
        "\n[window] 整句窗口固定 [4,30] 字节（超长输入返回空，需上层自己切）"
    );
    for input in [WORD, SENTENCE, LONG, TOO_LONG] {
        let t = Instant::now();
        let best = dict.top_k_compositions(input, 5);
        println!(
            "\n[sentence] input={input:?}  耗时={:?}  top-{} 候选",
            t.elapsed(),
            best.len()
        );
        for (i, (score, sent)) in best.iter().enumerate() {
            println!("   {}. {sent}   (score={score:.0})", i + 1);
        }
        if best.is_empty() {
            println!("   (空：无法整句覆盖，或输入长度超出 [4,30] 字节窗口)");
        }
    }

    // ---- 3b. 词条覆盖抽查：这些词「有没有」决定整句质量 ----
    for w in ["mingzi", "quzhou", "daoyou", "juhui", "jianglangshan", "zhouyou"] {
        let c = dict.lookup(w);
        println!("[cover] {w:>10} -> {:?}", c.iter().take(4).collect::<Vec<_>>());
    }

    // ---- 3c. 若真接进产品：逐键组句要上层自己驱动（Session 不做组句）----
    {
        let mut s = Session::new(&engine);
        println!("\n[integrate] 逐键输入并调用 top_k_compositions（这是产品里必须自己写的那层）");
        let mut last = String::new();
        for ch in "mingtianwomenyaoquzhou".chars() {
            s.input_char(ch);
            let best = dict
                .top_k_compositions(s.input(), 1)
                .into_iter()
                .next()
                .map(|(_, sent)| sent)
                .unwrap_or_else(|| "(无)".into());
            println!("   {:>22} -> {}", s.input(), best);
            last = best;
        }
        println!("   final -> {last}");
    }

    // ---- 4. 对照库 pinyin：只做汉字→拼音，做不了输入法 ----
    {
        use pinyin::ToPinyin;
        let s: Vec<&str> = "衢州导游".to_pinyin().flatten().map(|p| p.plain()).collect();
        println!("\n[contrast] pinyin crate 汉字->拼音: {:?}", s);
        println!("[contrast] pinyin crate 没有 candidate / session / 整句 API（它压根不是 IME）");
    }

    // ---- 5. 覆盖边界：未收入的字/词 ----
    let unknown = dict.lookup("qwertyuiop");
    println!("\n[edge] lookup(\"qwertyuiop\") -> {} 条", unknown.len());
    let no_path = dict.top_k_compositions("qwertyuiopzz", 3);
    println!("[edge] top_k_compositions(\"qwertyuiopzz\") -> {} 条（空 = 无法组句）", no_path.len());

    println!("\n== PROBE OK ==");
    ExitCode::SUCCESS
}
