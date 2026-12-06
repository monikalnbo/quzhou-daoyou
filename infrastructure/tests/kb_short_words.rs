//! 短词匹配回归（v0.5.9）：**拿真知识库** `assets/kb.json` 跑一遍打分，钉死三类用例。
//!
//! 为什么放在 infrastructure 而不放 domain：domain 只依赖 serde，读不到知识库文件；
//! infrastructure 通过 [`sanguai_infrastructure::KB_BYTES`] 内嵌了同一份线上数据，
//! 这里喂进去的就是用户真会问的话、库里真有的知识。
//!
//! 三类用例（都走 [`QuestionAnsweringService::answer_local`]，阈值取默认值 30）：
//! 1. **短词命中**：「门票」「厕所在哪」「停车」各命中一条相关知识；
//! 2. **完整问句命中**：原来能答的照常能答（不许回归）；
//! 3. **无关问题兜底**：「你们店几点关门」这类必须仍然 `NoMatch`（不许放水）。
use sanguai_domain::{
    LocalAnswer, QuestionAnsweringService, DEFAULT_CONFIDENCE_THRESHOLD,
};
use sanguai_infrastructure::load_seed;

/// 用线上知识库跑一次问答，返回 `(命中的标准问法, 分数)`；未命中为 `None`。
fn ask(q: &str) -> Option<(String, i64)> {
    let seed = load_seed();
    match QuestionAnsweringService::answer_local(
        &seed.visitor,
        "dujiao",
        q,
        0,
        DEFAULT_CONFIDENCE_THRESHOLD,
    ) {
        LocalAnswer::Answered { top, score, .. } => Some((top[0].q.clone(), score)),
        LocalAnswer::NoMatch { .. } => None,
    }
}

#[test]
fn short_words_hit_the_right_entry() {
    // (短词, 命中的标准问法里必须出现的词)
    let cases = [
        ("门票", "门票"),
        ("厕所在哪", "卫生间"),
        ("停车", "停车"),
    ];
    for (q, expect_in_question) in cases {
        let (hit, score) = ask(q).unwrap_or_else(|| panic!("短词「{q}」应命中知识库"));
        assert!(
            hit.contains(expect_in_question),
            "短词「{q}」命中了「{hit}」，应命中含「{expect_in_question}」的条目"
        );
        assert!(
            score >= DEFAULT_CONFIDENCE_THRESHOLD,
            "短词「{q}」分数 {score} 未过阈值 {DEFAULT_CONFIDENCE_THRESHOLD}"
        );
        println!("短词「{q}」→「{hit}」 {score} 分");
    }
}

#[test]
fn complete_questions_still_hit() {
    for q in ["江郎山门票多少钱", "现在还有免费游吗", "胡柚什么时候买最好"] {
        let (hit, score) = ask(q).unwrap_or_else(|| panic!("完整问句「{q}」应命中"));
        assert!(
            score >= DEFAULT_CONFIDENCE_THRESHOLD,
            "「{q}」分数 {score} 未过阈值"
        );
        println!("完整问句「{q}」→「{hit}」 {score} 分");
    }
}

#[test]
fn unrelated_questions_still_fall_back() {
    for q in ["你们店几点关门", "今天天气怎么样", "帮我订一张去北京的机票"] {
        if let Some((hit, score)) = ask(q) {
            panic!("无关问题「{q}」不该命中知识库，却命中了「{hit}」{score} 分");
        }
        println!("无关问题「{q}」→ 未命中，走 AI / 兜底");
    }
}

/// 民宿（商家端）知识库里的「停车」：短词规则对商家库同样生效。
#[test]
fn shop_kb_short_word_parking_hits() {
    let seed = load_seed();
    let minsu = seed
        .shops
        .iter()
        .find(|s| s.id == "minsu")
        .expect("样板商家 minsu 应在知识库里");
    match QuestionAnsweringService::answer_local(
        &minsu.qa,
        &minsu.monster,
        "停车",
        0,
        DEFAULT_CONFIDENCE_THRESHOLD,
    ) {
        LocalAnswer::Answered { top, score, .. } => {
            assert!(top[0].q.contains("停车"), "「停车」应命中「{}」", top[0].q);
            assert!(score >= DEFAULT_CONFIDENCE_THRESHOLD);
            println!("商家库短词「停车」→「{}」 {score} 分", top[0].q);
        }
        LocalAnswer::NoMatch { best_score, .. } => {
            panic!("短词「停车」应命中民宿停车条目，最高分只有 {best_score}")
        }
    }
}
