//! 阶段 2 键空间编解码（sled 树名 / 键格式的唯一事实来源）。
//!
//! 设计要点：
//! - 新数据全部进命名树（sled `open_tree`），与旧的默认树 `chatlog:<day>` /
//!   `count:*` 完全分开；旧键只读、不删除，迁移幂等。
//! - 所有有序扫描键都把时间戳放在前 13 位零填充的毫秒值，保证字节序 = 时间序；
//!   时间窗查询用 `range(from..=to)` 剪枝，不扫全表。
//! - 记录键包含 `id` 后缀，同一毫秒内的多条记录不会互相覆盖。
//!
//! 键格式（`{...}` 为变量，`|` 仅用于可读性，实际是普通字符串拼接）：
//! ```text
//! 树 p2_meta:     schema_version / server_id / migrated_at_ms
//! 树 p2_sessions: {started_ms:013}:{session_id}
//! 树 p2_logs:     {at_ms:013}:{record_id}
//! 树 p2_devices:  {device_id}
//! 树 p2_shops:    {shop_id}
//! 树 p2_count:    total:{day} / monster:{monster}:{day} / shop:{shop}:{day} /
//!                 shopmonster:{shop}:{monster}:{day} / device:{device}:{day} /
//!                 session:{session}:{day}
//! ```

pub const TREE_META: &str = "p2_meta";
pub const TREE_SESSIONS: &str = "p2_sessions";
pub const TREE_LOGS: &str = "p2_logs";
pub const TREE_DEVICES: &str = "p2_devices";
pub const TREE_SHOPS: &str = "p2_shops";
pub const TREE_COUNT: &str = "p2_count";

pub const KEY_SCHEMA_VERSION: &str = "schema_version";
pub const KEY_SERVER_ID: &str = "server_id";
pub const KEY_MIGRATED_AT: &str = "migrated_at_ms";

/// 13 位零填充毫秒时间戳（支持到公元 2286 年；负数按 0 处理）。
pub fn ms13(ms: i64) -> String {
    format!("{:013}", ms.max(0))
}

pub fn session_key(started_at_ms: i64, session_id: &str) -> String {
    format!("{}:{}", ms13(started_at_ms), session_id)
}

pub fn log_key(at_ms: i64, record_id: &str) -> String {
    format!("{}:{}", ms13(at_ms), record_id)
}

/// 解析 `{ms13}:{id}` 键；格式不符返回 None（坏键跳过，不让整库读挂掉）。
pub fn split_ts_key(key: &str) -> Option<(i64, &str)> {
    let (ts, id) = key.split_once(':')?;
    if ts.len() != 13 {
        return None;
    }
    let ms: i64 = ts.parse().ok()?;
    if id.is_empty() {
        return None;
    }
    Some((ms, id))
}

/// 有序树的时间窗扫描上界：`to_ms` 的键后缀用 `\u{10FFFF}` 兜住所有 id。
/// （sled 的 range 是字节序，取 `ms13(to) + ":" + MAX` 即包含该毫秒全部记录。）
pub fn ts_range_end(to_ms: i64) -> String {
    format!("{}:\u{10FFFF}", ms13(to_ms))
}

pub fn ts_range_start(from_ms: i64) -> String {
    format!("{}:", ms13(from_ms))
}

// ---------------- 计数键 ----------------

pub fn count_total(day: &str) -> String {
    format!("total:{day}")
}
pub fn count_monster(monster: &str, day: &str) -> String {
    format!("monster:{monster}:{day}")
}
pub fn count_shop(shop_id: &str, day: &str) -> String {
    format!("shop:{shop_id}:{day}")
}
pub fn count_shop_monster(shop_id: &str, monster: &str, day: &str) -> String {
    format!("shopmonster:{shop_id}:{monster}:{day}")
}
pub fn count_device(device_id: &str, day: &str) -> String {
    format!("device:{device_id}:{day}")
}
pub fn count_session(session_id: &str, day: &str) -> String {
    format!("session:{session_id}:{day}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ms13_is_fixed_width_and_ordered() {
        assert_eq!(ms13(0), "0000000000000");
        assert_eq!(ms13(1_700_000_000_000), "1700000000000");
        assert!(ms13(999) < ms13(1000));
        assert!(ms13(-5) == ms13(0), "负数按 0 处理，不产生 '-' 破坏字节序");
    }

    #[test]
    fn session_key_roundtrip() {
        let key = session_key(1_700_000_000_123, "sess-abc-0001");
        let (ms, id) = split_ts_key(&key).expect("合法键");
        assert_eq!(ms, 1_700_000_000_123);
        assert_eq!(id, "sess-abc-0001");
    }

    #[test]
    fn bad_keys_are_rejected_not_panicking() {
        assert!(split_ts_key("abc").is_none());
        assert!(split_ts_key("123:no-padding").is_none());
        assert!(split_ts_key("0000000000001:").is_none());
    }

    #[test]
    fn range_bounds_cover_whole_millisecond() {
        let start = ts_range_start(1000);
        let end = ts_range_end(2000);
        assert_eq!(start, "0000000001000:");
        assert!(end.starts_with("0000000002000:"));
        // 同一毫秒内 id 以 'z' / 中文开头都落在区间里
        assert!(format!("\u{4e2d}").as_str() < "\u{10FFFF}");
    }
}
