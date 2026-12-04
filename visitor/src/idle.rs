//! 上下文空闲归档的纯逻辑（不碰 egui、不碰存储，方便单测）。
//!
//! 产品规则：小妖**答完一句话**之后 2 分钟（[`RESET_SECS`]）没有新问题，
//! 就把当前这页对话从「正在聊」挪进归档；之后提问不会再带旧上下文。
//!
//! 计时起点是回答**完成**的时刻，不是发问时刻；回复还在路上（`thinking`）、
//! 用户又发了新问题、或者这页根本没答过，都不归档。

/// 上下文自动收起的时限（秒）：一句回答结束后这么久没有新问题就归档。
///
/// 产品要求 2 分钟；这里做成常量，验收时可以用环境变量
/// [`ENV_IDLE_SECS`] 临时改成几秒来观察（不写配置文件）。
pub const RESET_SECS: f64 = 120.0;

/// 验收用的环境变量：覆盖 [`RESET_SECS`]，只影响当次进程。
pub const ENV_IDLE_SECS: &str = "SANXIAOYAO_CTX_IDLE_SECS";

/// 真正生效的时限：默认 [`RESET_SECS`]；环境变量必须是正数，否则回默认。
pub fn idle_limit_secs() -> f64 {
    std::env::var(ENV_IDLE_SECS)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(RESET_SECS)
}

/// 纯函数：这次回答结束时该不该起表、现在到没到收起的时候。
///
/// * `answered_at` 是**这句回答完成**的时刻（不是发问时刻）；
/// * 还在回复中（`thinking`）或用户又发了新问题（`asked_after`）都不收；
/// * 只收一次：调用方收完把 `answered_at` 清掉。
pub fn should_archive(
    answered_at: Option<f64>,
    now: f64,
    limit: f64,
    thinking: bool,
    asked_after: bool,
) -> bool {
    if thinking || asked_after {
        return false;
    }
    match answered_at {
        Some(t) => now - t >= limit,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2 分钟空闲归档：计时从**回答完成**那刻起算，回复中 / 又提问 / 没回答都不收。
    #[test]
    fn context_archives_two_minutes_after_answer() {
        let limit = RESET_SECS;
        assert_eq!(limit, 120.0, "产品要求是 2 分钟");
        let answered = 1_000.0;
        assert!(!should_archive(Some(answered), answered, limit, false, false));
        assert!(!should_archive(
            Some(answered),
            answered + 119.0,
            limit,
            false,
            false
        ));
        assert!(should_archive(
            Some(answered),
            answered + 120.0,
            limit,
            false,
            false
        ));
        assert!(should_archive(
            Some(answered),
            answered + 500.0,
            limit,
            false,
            false
        ));
        // 还在回复 / 用户又问了 / 根本没答过：都不收
        assert!(!should_archive(
            Some(answered),
            answered + 300.0,
            limit,
            true,
            false
        ));
        assert!(!should_archive(
            Some(answered),
            answered + 300.0,
            limit,
            false,
            true
        ));
        assert!(!should_archive(None, answered + 300.0, limit, false, false));
    }

    /// 验收时可以临时把时限改短（环境变量只影响这次进程，不写配置）。
    #[test]
    fn idle_limit_is_configurable_for_acceptance() {
        // 环境变量在同一进程里是共享的：单线程跑（CI 里 `--test-threads=1`），
        // 并且本用例只在开头/结尾各改一次，互不干扰。
        std::env::remove_var(ENV_IDLE_SECS);
        assert_eq!(idle_limit_secs(), RESET_SECS);
        std::env::set_var(ENV_IDLE_SECS, "3.5");
        assert_eq!(idle_limit_secs(), 3.5);
        // 非法值（0 / 负数 / 不是数）一律回默认，不 panic。
        std::env::set_var(ENV_IDLE_SECS, "0");
        assert_eq!(idle_limit_secs(), RESET_SECS);
        std::env::set_var(ENV_IDLE_SECS, "abc");
        assert_eq!(idle_limit_secs(), RESET_SECS);
        std::env::remove_var(ENV_IDLE_SECS);
    }
}
