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

use serde_json::Value;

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
    redact_geo_decimal(&out)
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
    }
}
