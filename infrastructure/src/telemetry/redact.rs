//! 脱敏（隐私硬要求）：**落盘与上传前**都走这里。
//!
//! 明确禁止采集 / 上传 / 落盘：手机号、身份证号、精确定位坐标、密钥 / token。
//! 本模块对事件 JSON 里的**所有字符串**扫一遍，命中就替换成占位符；
//! 属性结构本身已经不含原文，这里是第二道兜底（防止以后误把 free text 塞进来）。
//!
//! 脱敏点在 [`super::Telemetry::track_in_session`]：本地 `events-*.jsonl`
//! 与上报缓冲写的是同一份脱敏后的事件，所以两处文件都不含原文
//! （反证见 `tests/redact_counter.rs`）。
//!
//! 规则（宁可多抹，不可漏抹）：
//! * 手机号：11 位、1 开头、第二位 3–9 → `[phone]`
//! * 身份证：18 位（17 位数字 + 数字/X）或 15 位 → `[id_card]`
//! * 坐标：2–3 位整数 + 4 位以上小数（经纬度量级）→ `[geo]`
//! * 密钥：`sk-` 开头的长串 / 32 位以上连续十六进制串（含纯数字）→ `[secret]`
//!   纯数字的 11 / 15 / 18 位仍优先按手机号 / 身份证处理。
//! * 令牌 / 口令：`Bearer xxx`、`api_key=` / `apikey=` / `token=` /
//!   `password=` / `secret=` / `pwd=` / `X-App-Token:` / `X-Admin-Token:` /
//!   `Authorization:` 后面的值 → `[secret]`（键名保留，排查时看得出是哪个字段）。
//!
//! **边界（重要的取舍）**：用户问题原文、模型返回原文、system 提示词**不做**
//! 整体删除，只命中上面这些模式才替换 —— 故障排查需要看到原话，不能为了脱敏
//! 把关键内容删掉。落库时哪些字段被打码见 [`masked_fields`]。

use serde_json::Value;

/// 展示给后台 / 文档的「哪些字段会被打码」说明（唯一真源，界面直接读）。
pub fn masked_fields() -> &'static [(&'static str, &'static str)] {
    &[
        ("手机号", "11 位、1 开头、第二位 3–9"),
        ("身份证", "18 位或 15 位"),
        ("经纬度", "2–3 位整数 + 4 位以上小数"),
        ("模型密钥", "sk- 开头 / 32 位以上十六进制"),
        ("Bearer 令牌", "`Bearer <值>` 后面的值"),
        ("键值令牌", "api_key / apikey / token / password / secret / pwd 等键后面的值"),
        ("请求头令牌", "Authorization / X-App-Token / X-Admin-Token 后面的值"),
    ]
}

/// 对单段文本做脱敏。
pub fn redact_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        // 密钥：sk-xxxx
        if (c == 's' || c == 'S')
            && i + 2 < chars.len()
            && chars[i + 1] == 'k'
            && chars[i + 2] == '-'
        {
            let mut j = i + 3;
            while j < chars.len()
                && (chars[j].is_ascii_alphanumeric() || chars[j] == '_' || chars[j] == '-')
            {
                j += 1;
            }
            if j > i + 3 {
                out.push_str("[secret]");
                i = j;
                continue;
            }
        }
        // 密钥：32 位以上连续十六进制串（纯数字的短串留给下面按手机号 / 身份证判断）。
        // 必须放在「数字连续段」之前：`0123abcd...` 这种字母数字混合的串，
        // 单看数字段只有 10 位，会漏掉。
        if c.is_ascii_hexdigit() {
            let mut j = i;
            while j < chars.len() && chars[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j - i >= 32 {
                out.push_str("[secret]");
                i = j;
                continue;
            }
        }
        if c.is_ascii_digit() {
            let start = i;
            let mut j = i;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            let n = j - start;
            // 身份证：17 位数字 + X 结尾
            if n == 17 && j < chars.len() && (chars[j] == 'X' || chars[j] == 'x') {
                out.push_str("[id_card]");
                i = j + 1;
                continue;
            }
            if n == 18 || n == 15 {
                out.push_str("[id_card]");
                i = j;
                continue;
            }
            if n == 11 && chars[start] == '1' && matches!(chars.get(start + 1), Some('3'..='9')) {
                out.push_str("[phone]");
                i = j;
                continue;
            }
            if n >= 32 {
                out.push_str("[secret]");
                i = j;
                continue;
            }
            for ch in &chars[start..j] {
                out.push(*ch);
            }
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    redact_geo_decimal(&redact_tokens(&out))
}

/// 令牌 / 口令：`Bearer xxx`、`api_key=xxx`、`"password": "xxx"`、
/// `X-Admin-Token: xxx` 这类「键 + 分隔符 + 值」的形态。
///
/// 只抹值、保留键名：排查时能看出是哪个字段被打了码。
/// 不用正则（本仓库不引 regex 依赖），按 ASCII 前缀扫描。
fn redact_tokens(input: &str) -> String {
    // 长的键放前面，避免 `x-app-token` 先被 `token` 命中后前缀被拆开。
    const KEYS: [&str; 10] = [
        "x-admin-token",
        "x-app-token",
        "authorization",
        "api_key",
        "api-key",
        "apikey",
        "password",
        "passwd",
        "pwd",
        "token",
    ];
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        // Bearer <值>
        if at_word_start(&lower, i) && lower[i..].starts_with("bearer") {
            let after = i + "bearer".len();
            let mut k = after;
            while k < input.len() && (input.as_bytes()[k] as char).is_ascii_whitespace() {
                k += 1;
            }
            if k > after {
                if let Some(end) = token_value_end(input, k) {
                    out.push_str(&input[i..k]);
                    out.push_str("[secret]");
                    i = end;
                    continue;
                }
            }
        }
        // 键 = 值 / 键: 值
        let mut matched = None;
        for key in KEYS {
            if at_word_start(&lower, i) && lower[i..].starts_with(key) {
                if let Some((seg_end, val_end)) = key_value_span(input, i + key.len()) {
                    matched = Some((seg_end, val_end));
                    break;
                }
            }
        }
        if let Some((seg_end, val_end)) = matched {
            out.push_str(&input[i..seg_end]);
            out.push_str("[secret]");
            i = val_end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn at_word_start(lower: &str, i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = lower.as_bytes()[i - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'-')
}

#[inline]
fn is_value_stop(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b',' | b';' | b'}' | b']' | b'&' | b'\\'
    )
}

/// 从 `k` 开始取一个「值」的结束位置（不含结尾引号 / 标点）。
/// 空值或已经是占位符的不算。
fn token_value_end(input: &str, k: usize) -> Option<usize> {
    if k >= input.len() || is_value_stop(input.as_bytes()[k]) {
        return None;
    }
    let mut end = k;
    while end < input.len() && !is_value_stop(input.as_bytes()[end]) {
        end += 1;
    }
    let val = &input[k..end];
    if val.len() < 3 || val.starts_with('[') {
        return None;
    }
    Some(end)
}

/// 解析「键 + 可选引号 + 可选空格 + ( `=` 或 `:` ) + 可选引号 + 值」。
/// 返回 `(值区段起点用于原样复制的 seg_end, 值结束位置)`。
fn key_value_span(input: &str, after_key: usize) -> Option<(usize, usize)> {
    let mut k = after_key;
    let skip_ws = |k: &mut usize| {
        while *k < input.len() && (input.as_bytes()[*k] as char).is_ascii_whitespace() {
            *k += 1;
        }
    };
    skip_ws(&mut k);
    // 键本身带引号：`"api_key": ...`
    if k < input.len() && input.as_bytes()[k] == b'"' {
        k += 1;
        skip_ws(&mut k);
    }
    if k >= input.len() || !matches!(input.as_bytes()[k], b'=' | b':') {
        return None;
    }
    k += 1;
    skip_ws(&mut k);
    if k < input.len() && matches!(input.as_bytes()[k], b'"' | b'\'') {
        k += 1;
    }
    let end = token_value_end(input, k)?;
    // `Authorization: Bearer xxx`：键命中的「值」其实是 Bearer 这个词，
    // 真正的令牌在它后面。这里不再按「键=值」处理，交给下面的 Bearer 规则
    // 连同令牌一起抹掉（输出保留 `Bearer [secret]`，能看出是哪类头）。
    if input[k..end].eq_ignore_ascii_case("bearer") {
        let mut k2 = end;
        while k2 < input.len() && (input.as_bytes()[k2] as char).is_ascii_whitespace() {
            k2 += 1;
        }
        if token_value_end(input, k2).is_some() {
            return None;
        }
    }
    Some((k, end))
}

/// 处理 `28.941234` / `118.872145` 这类高精度小数（经纬度特征：2–3 位整数 + 4 位以上小数）。
fn redact_geo_decimal(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let int_len = i - start;
            if i < chars.len() && chars[i] == '.' {
                let dot = i;
                let mut k = i + 1;
                while k < chars.len() && chars[k].is_ascii_digit() {
                    k += 1;
                }
                let frac = k - dot - 1;
                if (2..=3).contains(&int_len) && frac >= 4 {
                    out.push_str("[geo]");
                    i = k;
                    continue;
                }
            }
            for ch in &chars[start..i] {
                out.push(*ch);
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 递归脱敏 JSON 里所有字符串值。
pub fn redact_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(redact_text(s)),
        Value::Array(a) => Value::Array(a.iter().map(redact_value).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, val)| (k.clone(), redact_value(val)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 对整条事件跑一遍脱敏：`props` 走 [`redact_value`]，另外把顶层字符串字段
/// （`session_id` / `user_pseudo_id` / `app_version` / `platform`）也扫一遍——
/// 客户端上报的 `session_id` 是调用方给的，不排除被塞进别的东西。
///
/// 本地落盘与上报缓冲都走这一条，保证两边是同一份数据。
pub fn redact_event(ev: &super::event::TelemetryEvent) -> super::event::TelemetryEvent {
    super::event::TelemetryEvent {
        event: ev.event.clone(),
        ts: ev.ts,
        session_id: redact_text(&ev.session_id),
        user_pseudo_id: redact_text(&ev.user_pseudo_id),
        app_version: redact_text(&ev.app_version),
        platform: redact_text(&ev.platform),
        props: redact_value(&ev.props),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_phone_numbers() {
        assert_eq!(redact_text("联系我 13812345678 谢谢"), "联系我 [phone] 谢谢");
        assert_eq!(redact_text("13900001111"), "[phone]");
        // 不是手机号的 11 位（不以 1[3-9] 开头）不动
        assert_eq!(redact_text("20231234567"), "20231234567");
    }

    #[test]
    fn redacts_id_cards() {
        assert_eq!(redact_text("330802199001011234"), "[id_card]");
        assert_eq!(redact_text("33080219900101123X"), "[id_card]");
        assert_eq!(
            redact_text("身份证 330802900101123 完"),
            "身份证 [id_card] 完"
        );
    }

    #[test]
    fn redacts_coordinates() {
        assert_eq!(
            redact_text("位置 28.941234,118.872145"),
            "位置 [geo],[geo]"
        );
        assert_eq!(redact_text("经纬度 28.9412"), "经纬度 [geo]");
        // 普通金额 / 版本号不动
        assert_eq!(redact_text("v1.0.0 价格 12.5"), "v1.0.0 价格 12.5");
    }

    #[test]
    fn redacts_secrets() {
        assert_eq!(redact_text("token sk-demo-123456"), "token [secret]");
        assert_eq!(
            redact_text("key 0123456789abcdef0123456789abcdef"),
            "key [secret]"
        );
    }

    #[test]
    fn redacts_json_recursively() {
        let v = json!({
            "a": "13812345678",
            "b": ["330802199001011234", 3],
            "c": {"nested": "sk-abc123", "n": 7}
        });
        let r = redact_value(&v);
        assert_eq!(r["a"], "[phone]");
        assert_eq!(r["b"][0], "[id_card]");
        assert_eq!(r["b"][1], 3);
        assert_eq!(r["c"]["nested"], "[secret]");
        assert_eq!(r["c"]["n"], 7);
    }

    #[test]
    fn plain_text_is_untouched() {
        let s = "app_start visitor windows 1.0.0";
        assert_eq!(redact_text(s), s);
        // 普通中文问句、正常对话不能被误伤
        let q = "游客问：古厝的门楼有什么讲究？";
        assert_eq!(redact_text(q), q);
    }

    #[test]
    fn masks_bearer_and_key_value_tokens() {
        assert_eq!(
            redact_text("Authorization: Bearer abc.def.ghi"),
            "Authorization: Bearer [secret]"
        );
        // 短令牌（12 位十六进制，不足以命中 32 位规则）也必须被抹掉
        assert_eq!(
            redact_text("Authorization: Bearer deadbeefcafe 用户问题=胡柚"),
            "Authorization: Bearer [secret] 用户问题=胡柚"
        );
        assert_eq!(
            redact_text("authorization=Bearer xyz123"),
            "authorization=Bearer [secret]"
        );
        assert_eq!(redact_text("api_key=abcd1234"), "api_key=[secret]");
        assert_eq!(redact_text("apikey: zzzzzzz"), "apikey: [secret]");
        assert_eq!(
            redact_text(r#"{"password": "passw0rd!"}"#),
            r#"{"password": "[secret]"}"#
        );
        assert_eq!(
            redact_text("token=abcdef123456&x=1"),
            "token=[secret]&x=1"
        );
        // 请求头形态
        assert_eq!(
            redact_text("X-App-Token: sanguai-demo"),
            "X-App-Token: [secret]"
        );
        assert_eq!(
            redact_text("x-admin-token=admin-secret-xyz"),
            "x-admin-token=[secret]"
        );
        // 键名保留，值与后面的内容不串
        assert_eq!(
            redact_text("password=secret123 用户又问了别的问题"),
            "password=[secret] 用户又问了别的问题"
        );
        // 已经是占位符不重复处理
        assert_eq!(redact_text("token=[secret]"), "token=[secret]");
        // 空值不动
        assert_eq!(redact_text("token="), "token=");
    }

    #[test]
    fn keeps_question_and_answer_text() {
        let q = "用户问：南靖土楼怎么买票？模型答：可在官方小程序购买。";
        assert_eq!(redact_text(q), q);
    }
}
