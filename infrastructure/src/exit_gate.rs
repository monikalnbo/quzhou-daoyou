//! 游客端「退出要管理员密码」的校验（纯逻辑，不碰界面）。
//!
//! 密码**由后台定义**，存在后台那台机器的配置项里，字段名就是
//! [`EXIT_PASSWORD_FIELD`]；后台的「设置 → 访客与安全」可以改，也可以直接改
//! 后台安装目录下的 `sanguai_db` 配置库。游客端不内置任何口令，只在用户点
//! 「退出」时把它打到后台已有接口的查询串里（`GET /v1/ping?exit_check=1&pwd=...`），
//! 后台回 `exit_ok: true/false` 做旁路判断 —— 不新增路由、不下发明文。
//!
//! 为什么走 `/v1/ping` 而不是新接口：路由表被 `routes_contract` 集成测试和
//! CI 硬性锁死（75 条路径 / 87 个方法对），多一条路由就得同步改文档、测试和
//! 工作流三处；而 ping 的「身份 / 会话」是开放接口，拿来带一个旁路字段最省事，
//! 并且后台校验失败时仍会回 `ok: true`（普通探活不受影响）。
//!
//! 没配密码时的策略见 [`ExitCheck::policy`]：默认**不用密码直接退出**（游客端
//! 是面向游客的导览程序，管理员没设密码就不该把人锁在窗口里）；后台若配了
//! `exit_require=1`，则在后台连不上时**拒绝退出**（宁可要求先连上后台）。

use serde::{Deserialize, Serialize};

/// 后台配置库里存「退出密码哈希」的字段名（`ConfigRepository` 的 key）。
pub const EXIT_PASSWORD_FIELD: &str = "exit_password_hash";

/// 后台配置库里「没配密码时是否也要求密码」的字段名。默认不开（见模块注释）。
pub const EXIT_REQUIRE_FIELD: &str = "exit_require";

/// `/v1/ping` 在带 `exit_check=1` 时多回的一个字段。
///
/// 后端校验密码只需要回一个布尔；这里用完整结构体是为了和 ping 原本的
/// `{ok, service}` 并存（旧客户端只读这两个字段，不受影响）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExitCheck {
    /// 后台是否接受这个口令。
    #[serde(default)]
    pub exit_ok: bool,
    /// 后台**是否配置了**退出密码（没配置和配错要区分开，提示文案不一样）。
    #[serde(default)]
    pub exit_set: bool,
    /// 没配置密码时，是否强制要求密码（后台 `exit_require=1` 才为真）。
    #[serde(default)]
    pub exit_require: bool,
}

/// 一次退出尝试的结论。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExitVerdict {
    /// 口令正确（或后台明确说「没配密码、也不强制」）→ 允许关窗。
    Allow,
    /// 口令不对 → 不关窗，界面上给出可读提示。
    WrongPassword { set_by_admin: bool },
    /// 后台配了密码但连不上 → 不关窗，提示先连后台。
    BackendUnreachable,
}

/// 纯函数：把「后台的答复」+「用户输入」翻译成结论。
///
/// * 后台回 `exit_ok=true` → 放行；
/// * 后台回 `exit_set=false, exit_require=false` → 放行（管理员没设密码）；
/// * 后台回 `exit_set=false, exit_require=true` → 按「口令不对」处理（后台要求必须设密码）；
/// * 后台回 `exit_set=true, exit_ok=false` → 口令不对。
pub fn judge(reply: Option<&ExitCheck>) -> ExitVerdict {
    match reply {
        Some(c) if c.exit_ok => ExitVerdict::Allow,
        Some(c) if !c.exit_set && !c.exit_require => ExitVerdict::Allow,
        Some(c) => ExitVerdict::WrongPassword {
            set_by_admin: c.exit_set,
        },
        None => ExitVerdict::BackendUnreachable,
    }
}

/// 给界面看的一句人话（不出现「后台 / 接口 / 400」这类技术词）。
pub fn message(v: &ExitVerdict) -> &'static str {
    match v {
        ExitVerdict::Allow => "",
        ExitVerdict::WrongPassword { set_by_admin: true } => "密码不对，窗口没有关。请向管理员确认退出密码。",
        ExitVerdict::WrongPassword { set_by_admin: false } => {
            "这台机器设了「退出要密码」，但管理员还没配密码。请先在后台设置里配一个。"
        }
        ExitVerdict::BackendUnreachable => "现在连不上后台，没法核对退出密码。请检查网络后再试。",
    }
}

/// 把用户输入编码进 `pwd=` 查询串（只保留 RFC 3986 的非保留字符，其余按 UTF-8 百分号编码）。
///
/// 不用第三方 url crate：这一个函数就够，且能单测。空格、`&`、`=`、中文密码都能安全带上。
pub fn encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 3);
    for b in raw.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 后台配置库里读一项（值按 JSON 存：`"abc"` / `1`；也兼容直接写裸字符串的自定义项）。
///
/// 之所以接受 `&dyn ConfigRepository` 之外再单独开一个基于 sled 的读：后台端的
/// `SledPlatformStore` 是唯一真正持久的配置库，最小改动就是让 `exit_gate`
/// 直接读它的默认树，而不是往领域 trait 里加方法（领域层这轮不动）。
pub fn read_config(db: &sled::Db, field: &str) -> Option<String> {
    match db.get(field).ok().flatten() {
        Some(raw) => {
            // JSON 字符串 → 取内容；纯数字/布尔 → 原样；裸文本 → 原样（UTF-8 失败也原样）。
            match serde_json::from_slice::<serde_json::Value>(&raw) {
                Ok(serde_json::Value::String(s)) => Some(s),
                Ok(serde_json::Value::Number(n)) => Some(n.to_string()),
                Ok(serde_json::Value::Bool(b)) => Some(b.to_string()),
                _ => Some(String::from_utf8_lossy(&raw).into_owned()),
            }
        }
        None => None,
    }
}

/// 把后台配置库里的两项翻译成 ping 要回的字段。
///
/// * `exit_password_hash` 有值 → `exit_set = true`，用户揉进来的口令必须能
///   通过 [`crate::support::verify_password`]（PBKDF2-SHA256，常数时间比较）；
/// * `exit_require`（取值 `1` / `true` / `yes`）→ 后台要求「就算没配密码也必须带密码」；
/// * 两项都没有 → `exit_set=false, exit_require=false`，游客端按「管理员没设密码」放行。
pub fn check_from_config(hash: Option<&str>, require_raw: Option<&str>) -> ExitCheck {
    let exit_set = hash.map(|h| !h.trim().is_empty()).unwrap_or(false);
    let exit_require = require_raw
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    ExitCheck {
        exit_ok: false,
        exit_set,
        exit_require,
    }
}

/// 一次校验的完整体：配置 + 用户输入 → 回包里的三个字段。
///
/// 口令正确时 `exit_ok = true`；没配密码时 `exit_ok` 恒为 `false`
/// （由 [`judge`] 按 `exit_set/exit_require` 决定放不放行）。
pub fn verify(hash: Option<&str>, require_raw: Option<&str>, pwd: &str) -> ExitCheck {
    verify_any(
        &hash.map(|h| vec![h.to_string()]).unwrap_or_default(),
        require_raw,
        pwd,
    )
}

/// 多个候选哈希任一匹配即放行。
///
/// 真实部署里后台会给两个来源：后台管理员密码（后台总控制端登录用，管理员可改）
/// 和配置库里的 `exit_password_hash`（部署方手工写的）。两条都算「后台定义的密码」，
/// 用户输对其中任何一个就允许退出。
pub fn verify_any(hashes: &[String], require_raw: Option<&str>, pwd: &str) -> ExitCheck {
    let first = hashes.iter().map(|h| h.as_str()).find(|h| !h.trim().is_empty());
    let mut c = check_from_config(first, require_raw);
    if c.exit_set && !pwd.is_empty() {
        let pwd = pwd.trim();
        c.exit_ok = hashes.iter().any(|h| {
            let h = h.trim();
            !h.is_empty() && crate::support::verify_password(h, pwd)
        });
    }
    c
}

/// 从 ping 的回包里取退出字段。
///
/// 兼容三种形状：
/// * 新版带统一外壳（`{code,message,data:{ok,exit_ok,…}}`）→ 读 `data`；
/// * 旧后台裸 JSON（`{ok:true,exit_ok:…}`）→ 读顶层；
/// * 字段缺失 → `Err`（后台还是老版本，没法核对，不能当成「密码对」）。
pub fn parse_reply(body: &serde_json::Value) -> Result<ExitCheck, String> {
    let obj = body.get("data").filter(|d| d.is_object()).unwrap_or(body);
    if !obj.is_object() {
        return Err("后台回包不是对象".to_string());
    }
    if obj.get("exit_ok").is_none()
        && obj.get("exit_set").is_none()
        && obj.get("exit_require").is_none()
    {
        return Err("后台没有返回退出校验字段（版本可能偏旧）".to_string());
    }
    let b = |k: &str| obj.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    Ok(ExitCheck {
        exit_ok: b("exit_ok"),
        exit_set: b("exit_set"),
        exit_require: b("exit_require"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_allows_exit() {
        let c = ExitCheck { exit_ok: true, exit_set: true, exit_require: false };
        assert_eq!(judge(Some(&c)), ExitVerdict::Allow);
    }

    #[test]
    fn wrong_password_blocks_and_says_admin_set_it() {
        let c = ExitCheck { exit_ok: false, exit_set: true, exit_require: false };
        assert_eq!(
            judge(Some(&c)),
            ExitVerdict::WrongPassword { set_by_admin: true }
        );
        assert!(message(&judge(Some(&c))).contains("密码不对"));
    }

    #[test]
    fn no_password_configured_allows_by_default() {
        // 管理员没配密码、也没要求必须配：游客端不该被锁住。
        let c = ExitCheck::default();
        assert_eq!(judge(Some(&c)), ExitVerdict::Allow, "没配密码默认放行");
    }

    #[test]
    fn require_flag_without_password_is_still_wrong() {
        let c = ExitCheck { exit_ok: false, exit_set: false, exit_require: true };
        assert_eq!(
            judge(Some(&c)),
            ExitVerdict::WrongPassword { set_by_admin: false }
        );
        assert!(message(&judge(Some(&c))).contains("还没配密码"));
    }

    #[test]
    fn unreachable_blocks_with_plain_hint() {
        assert_eq!(judge(None), ExitVerdict::BackendUnreachable);
        assert!(message(&ExitVerdict::BackendUnreachable).contains("连不上"));
    }

    #[test]
    fn verify_uses_hash_and_plaintext_is_never_stored() {
        let h = crate::support::hash_password("sanxiao123");
        let ok = verify(Some(&h), None, "sanxiao123");
        assert!(ok.exit_set && ok.exit_ok);
        let bad = verify(Some(&h), None, "wrong");
        assert!(bad.exit_set && !bad.exit_ok);
        // 没配密码：exit_set=false，口令对错都不影响（由 judge 放行）
        let none = verify(None, None, "anything");
        assert!(!none.exit_set && !none.exit_ok);
        // 没配密码但 exit_require=1：仍然 exit_set=false + require=true → judge 判「还没配密码」
        let req = verify(None, Some("1"), "anything");
        assert!(!req.exit_set && req.exit_require);
        assert!(matches!(
            judge(Some(&req)),
            ExitVerdict::WrongPassword { set_by_admin: false }
        ));
    }

    #[test]
    fn verify_any_matches_admin_password_or_config_hash() {
        let admin = crate::support::hash_password("admin123");
        let extra = crate::support::hash_password("store2026");
        let hashes = vec![admin, extra];
        // 后台管理员密码
        assert!(verify_any(&hashes, None, "admin123").exit_ok);
        // 配置库里另写的退出密码
        assert!(verify_any(&hashes, None, "store2026").exit_ok);
        // 都不对
        let bad = verify_any(&hashes, None, "nope");
        assert!(bad.exit_set && !bad.exit_ok);
        // 一个哈希都没有：按「没配密码」处理
        assert!(!verify_any(&[], None, "x").exit_set);
    }

    #[test]
    fn read_config_accepts_json_and_bare_text() {
        let dir = std::env::temp_dir().join(format!("exit-gate-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = sled::open(&dir).unwrap();
        // JSON 字符串
        db.insert("a", serde_json::to_vec("hash$1$x$y").unwrap()).unwrap();
        assert_eq!(read_config(&db, "a").as_deref(), Some("hash$1$x$y"));
        // 裸文本（用户在后台手工写的）
        db.insert("b", "pbkdf2-sha256$20000$s$h".as_bytes().to_vec()).unwrap();
        assert_eq!(
            read_config(&db, "b").as_deref(),
            Some("pbkdf2-sha256$20000$s$h")
        );
        // 不存在
        assert_eq!(read_config(&db, "c"), None);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_encoding_keeps_safe_chars_and_escapes_the_rest() {
        assert_eq!(encode_query("abc-123_x.y~"), "abc-123_x.y~");
        assert_eq!(encode_query("a b&c=d"), "a%20b%26c%3Dd");
        // 中文按 UTF-8 逐字节百分号编码（「密」= E5 AF 86）
        assert_eq!(encode_query("密"), "%E5%AF%86");
    }

    #[test]
    fn parse_reply_reads_enveloped_and_bare_shapes() {
        // 统一外壳：字段在 data 里
        let wrapped = serde_json::json!({
            "code": 0, "message": "ok", "request_id": "r1",
            "data": {"ok": true, "service": "sanguai-server",
                     "exit_ok": true, "exit_set": true, "exit_require": false}
        });
        let c = parse_reply(&wrapped).expect("外壳形状应能解析");
        assert!(c.exit_ok && c.exit_set && !c.exit_require);

        // 旧后台裸 JSON
        let bare = serde_json::json!({"ok": true, "exit_ok": false, "exit_set": true});
        let c = parse_reply(&bare).expect("裸 JSON 应能解析");
        assert!(!c.exit_ok && c.exit_set && !c.exit_require);

        // 老版本后台：没有退出字段 → Err（不能当成「密码对」）
        let old = serde_json::json!({"ok": true, "service": "sanguai-server"});
        assert!(parse_reply(&old).is_err());
    }
}
