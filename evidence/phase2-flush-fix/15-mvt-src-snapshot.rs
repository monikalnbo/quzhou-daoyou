//! 阶段 2 合并后复核用的小工具（不属于被测仓库）。
//!
//! 子命令：
//! - http <BASE> <TOKEN> <scenario>：在独立网络命名空间里对被测服务端发真实 HTTP 请求
//! - seedlegacy <parent_dir>：用真实 sled 0.34 构造「阶段 1 形状」旧库（parent_dir/db-p1）
//!
//! 输出为一行 JSON，原始输出直接留档。绝不构建 release / workspace 全量。

use std::io::{Read, Write};
use std::net::TcpStream;

use serde_json::json;

// ======================= 最小 HTTP/1.1 客户端 =======================

struct HttpReply {
    status: u16,
    body: String,
}

fn http_call(
    base: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<HttpReply, String> {
    let addr = base.trim_start_matches("http://").trim_end_matches('/');
    let mut sock = TcpStream::connect(addr).map_err(|e| format!("connect {addr}: {e}"))?;
    sock.set_read_timeout(Some(std::time::Duration::from_secs(60)))
        .map_err(|e| format!("set timeout: {e}"))?;
    let payload = body.unwrap_or("");
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAccept: application/json\r\n"
    );
    if let Some(t) = token {
        req.push_str(&format!("X-App-Token: {t}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.as_bytes().len()));
    }
    req.push_str("\r\n");
    req.push_str(payload);
    sock.write_all(req.as_bytes()).map_err(|e| format!("write: {e}"))?;

    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).map_err(|e| format!("read: {e}"))?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((h, b)) => (h.to_string(), b.to_string()),
        None => (text, String::new()),
    };
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let chunked = head.to_ascii_lowercase().contains("transfer-encoding: chunked");
    let body = if chunked { dechunk(&body) } else { body };
    Ok(HttpReply { status, body })
}

fn dechunk(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((size_line, after)) = rest.split_once("\r\n") {
        let size_hex = size_line.trim().split(';').next().unwrap_or("0");
        let Ok(size) = usize::from_str_radix(size_hex, 16) else { break };
        if after.len() < size {
            out.push_str(after);
            break;
        }
        out.push_str(&after[..size]);
        let mut next = &after[size..];
        next = next.strip_prefix("\r\n").unwrap_or(next);
        rest = next;
        if size == 0 {
            break;
        }
    }
    out
}

fn get(base: &str, path: &str, token: &str) -> Result<HttpReply, String> {
    http_call(base, "GET", path, Some(token), None)
}

fn post(base: &str, path: &str, token: &str, body: &str) -> Result<HttpReply, String> {
    http_call(base, "POST", path, Some(token), Some(body))
}

fn fail(scenario: &str, msg: &str) -> ! {
    println!(
        "{{\"scenario\":\"{scenario}\",\"pass\":false,\"error\":\"{}\"}}",
        esc(msg)
    );
    std::process::exit(1);
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "")
}

fn expect_json(r: &HttpReply, what: &str) -> serde_json::Value {
    if r.status != 200 {
        fail(what, &format!("HTTP {} body={}", r.status, r.body));
    }
    serde_json::from_str(&r.body)
        .unwrap_or_else(|e| fail(what, &format!("bad json {e}: {}", r.body)))
}

fn emit_scenario(name: &str, checks: Vec<(&str, bool)>, detail: &str) {
    let all = checks.iter().all(|(_, ok)| *ok);
    let list: Vec<String> = checks
        .iter()
        .map(|(k, ok)| format!("{{\"check\":\"{k}\",\"ok\":{ok}}}"))
        .collect();
    println!(
        "{{\"scenario\":\"{name}\",\"pass\":{all},\"checks\":[{}],\"detail\":{detail}}}",
        list.join(",")
    );
    if !all {
        std::process::exit(1);
    }
}

fn today_start_ms() -> i64 {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(now_ms())
        .single()
        .and_then(|d| {
            d.date_naive()
                .and_hms_opt(0, 0, 0)
                .and_then(|t| chrono::Local.from_local_datetime(&t).single())
                .map(|dt| dt.timestamp_millis())
        })
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn day_of(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

// ======================= scenario: http =======================

fn run_http(base: &str, token: &str, scenario: &str) {
    match scenario {
        "ping" => {
            let p = get(base, "/api/ping", token).unwrap_or_else(|e| fail(scenario, &e));
            let v = expect_json(&p, scenario);
            println!(
                "{{\"scenario\":\"ping\",\"status\":{},\"body\":{}}}",
                p.status,
                serde_json::to_string(&v).unwrap()
            );
        }
        "baseline" => {
            let p = get(base, "/api/ping", token).unwrap_or_else(|e| fail(scenario, &e));
            let st = get(base, "/api/storage/info", token).unwrap_or_else(|e| fail(scenario, &e));
            let stats = get(base, "/api/stats/today", token).unwrap_or_else(|e| fail(scenario, &e));
            let logs = get(base, "/api/logs/today", token).unwrap_or_else(|e| fail(scenario, &e));
            let ping: serde_json::Value = serde_json::from_str(&p.body).unwrap_or_default();
            let stv = expect_json(&st, scenario);
            let sv = expect_json(&stats, scenario);
            let lv = expect_json(&logs, scenario);
            let ids: Vec<String> = lv
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|r| r["id"].as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            println!(
                "{{\"scenario\":\"baseline\",\"ping_status\":{},\"ping\":{},\"storage\":{},\"stats\":{},\"logs_count\":{},\"log_ids\":{}}}",
                p.status,
                serde_json::to_string(&ping).unwrap(),
                serde_json::to_string(&stv).unwrap(),
                serde_json::to_string(&sv).unwrap(),
                lv.as_array().map(|a| a.len()).unwrap_or(0),
                serde_json::to_string(&ids).unwrap()
            );
        }
        "chat-growth" => {
            let before = expect_json(&get(base, "/api/stats/today", token).unwrap(), scenario);
            let before_dujiao = before["by_monster"]
                .as_array()
                .and_then(|a| a.iter().find(|m| m["monster"] == "dujiao"))
                .and_then(|m| m["count"].as_u64())
                .unwrap_expect(scenario);
            let before_store =
                expect_json(&get(base, "/api/storage/info", token).unwrap(), scenario);
            let before_logs = before_store["logs"].as_u64().unwrap_expect(scenario);

            // AA 段：阶段 1 兼容路径（不带 device/session）
            let body = json!({
                "context": "visitor",
                "monster": "dujiao",
                "message": "江郎山门票多少钱"
            });
            let chat = post(base, "/api/chat", token, &body.to_string()).unwrap();
            let cv = expect_json(&chat, scenario);

            let after = expect_json(&get(base, "/api/stats/today", token).unwrap(), scenario);
            let after_dujiao = after["by_monster"]
                .as_array()
                .and_then(|a| a.iter().find(|m| m["monster"] == "dujiao"))
                .and_then(|m| m["count"].as_u64())
                .unwrap_expect(scenario);
            let after_store =
                expect_json(&get(base, "/api/storage/info", token).unwrap(), scenario);
            let after_logs = after_store["logs"].as_u64().unwrap_expect(scenario);

            let checks = vec![
                ("total_before_3", before["total"].as_u64() == Some(3)),
                ("total_after_4", after["total"].as_u64() == Some(4)),
                ("dujiao_before_1", before_dujiao == 1),
                ("dujiao_after_2", after_dujiao == 2),
                ("storage_logs_before_3", before_logs == 3),
                ("storage_logs_after_4", after_logs == 4),
                ("chat_topic_ticket", cv["topic"].as_str() == Some("ticket")),
                ("chat_session_null_legacy_path", cv["session_id"].is_null()),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"before_stats\":{},\"after_stats\":{},\"chat\":{},\"storage_before\":{},\"storage_after\":{}}}",
                    serde_json::to_string(&before).unwrap(),
                    serde_json::to_string(&after).unwrap(),
                    serde_json::to_string(&cv).unwrap(),
                    serde_json::to_string(&before_store).unwrap(),
                    serde_json::to_string(&after_store).unwrap()
                ),
            );
        }
        "shops" => {
            // AB 段：店铺上下文（techang 已绑定）——同时生产 1 条 shopping 主题的真实记录
            let body = json!({
                "context": "shop",
                "shop_id": "techang",
                "monster": "baibu",
                "message": "胡柚多少钱一箱"
            });
            let chat = post(base, "/api/chat", token, &body.to_string()).unwrap();
            let cv = expect_json(&chat, scenario);
            let all = expect_json(
                &get(base, "/api/report/aggregate?days=7", token).unwrap(),
                scenario,
            );
            let techang = expect_json(
                &get(base, "/api/report/aggregate?days=7&shop_id=techang", token).unwrap(),
                scenario,
            );
            let minsu = expect_json(
                &get(base, "/api/report/aggregate?days=7&shop_id=minsu", token).unwrap(),
                scenario,
            );
            let shops = all["shops"].as_array().cloned().unwrap_or_default();
            let unbound = shops
                .iter()
                .find(|s| s["shop_id"].is_null())
                .cloned()
                .unwrap_or_default();
            let techang_stat = shops
                .iter()
                .find(|s| s["shop_id"] == "techang")
                .cloned()
                .unwrap_or_default();
            let checks = vec![
                ("chat_topic_shopping", cv["topic"].as_str() == Some("shopping")),
                ("all_total_5", all["total"].as_u64() == Some(5)),
                ("shops_has_null_unbound", shops.iter().any(|s| s["shop_id"].is_null())),
                ("unbound_total_3", unbound["total"].as_u64() == Some(3)),
                ("techang_total_2", techang_stat["total"].as_u64() == Some(2)),
                ("filter_techang_total_2", techang["total"].as_u64() == Some(2)),
                ("filter_techang_only_shop", techang["shops"].as_array().map(|a| a.len()) == Some(1)),
                ("filter_minsu_total_0", minsu["total"].as_u64() == Some(0)),
                ("filter_minsu_shops_empty", minsu["shops"].as_array().map(|a| a.len()) == Some(0)),
                ("filter_minsu_daily_empty", minsu["daily"].as_array().map(|a| a.len()) == Some(0)),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"chat\":{},\"aggregate_all\":{},\"aggregate_techang\":{},\"aggregate_minsu\":{}}}",
                    serde_json::to_string(&cv).unwrap(),
                    serde_json::to_string(&all).unwrap(),
                    serde_json::to_string(&techang).unwrap(),
                    serde_json::to_string(&minsu).unwrap()
                ),
            );
        }
        "window" => {
            let start = today_start_ms();
            let end = start + 86_400_000 - 1;
            let today = expect_json(
                &get(
                    base,
                    &format!("/api/report/aggregate?from_ms={start}&to_ms={end}"),
                    token,
                )
                .unwrap(),
                scenario,
            );
            let empty = expect_json(
                &get(
                    base,
                    "/api/report/aggregate?from_ms=1577836800000&to_ms=1577923199999",
                    token,
                )
                .unwrap(),
                scenario,
            );
            let checks = vec![
                ("today_window_total_5", today["total"].as_u64() == Some(5)),
                ("today_window_from_ms", today["from_ms"].as_i64() == Some(start)),
                ("today_window_to_ms", today["to_ms"].as_i64() == Some(end)),
                ("today_window_daily_1", today["daily"].as_array().map(|a| a.len()) == Some(1)),
                ("empty_window_total_0", empty["total"].as_u64() == Some(0)),
                ("empty_window_shops_empty", empty["shops"].as_array().map(|a| a.len()) == Some(0)),
                ("empty_window_daily_empty", empty["daily"].as_array().map(|a| a.len()) == Some(0)),
                (
                    "empty_window_topics_all_zero",
                    empty["topics"]
                        .as_array()
                        .map(|a| a.iter().all(|t| t["asked"] == 0))
                        .unwrap_or(false),
                ),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"today_window\":{},\"empty_window\":{},\"today_start_ms\":{start}}}",
                    serde_json::to_string(&today).unwrap(),
                    serde_json::to_string(&empty).unwrap()
                ),
            );
        }
        "topic" => {
            let agg = expect_json(
                &get(base, "/api/report/aggregate?days=7", token).unwrap(),
                scenario,
            );
            let ticket = expect_json(
                &get(base, "/api/logs/query?topic=ticket", token).unwrap(),
                scenario,
            );
            let legend = expect_json(
                &get(base, "/api/logs/query?topic=legend", token).unwrap(),
                scenario,
            );
            let shopping = expect_json(
                &get(base, "/api/logs/query?topic=shopping", token).unwrap(),
                scenario,
            );
            let users = |v: &serde_json::Value| -> Vec<String> {
                v.as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|r| r["user"].as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let t = ticket.as_array().map(|a| a.len()).unwrap_or(0);
            let l = legend.as_array().map(|a| a.len()).unwrap_or(0);
            let s = shopping.as_array().map(|a| a.len()).unwrap_or(0);
            let topics = agg["topics"].as_array().cloned().unwrap_or_default();
            let asked = |id: &str| -> u64 {
                topics
                    .iter()
                    .find(|t| t["topic"] == id)
                    .and_then(|t| t["asked"].as_u64())
                    .unwrap_or(999)
            };
            let heat = |id: &str| -> f64 {
                topics
                    .iter()
                    .find(|t| t["topic"] == id)
                    .and_then(|t| t["heat"].as_f64())
                    .unwrap_or(-1.0)
            };
            // 此时共 5 条：legacy(legend/hours/shopping) + 新增 ticket + 新增 shopping
            let checks = vec![
                ("topic_ticket_1", t == 1),
                ("topic_legend_1", l == 1),
                ("topic_shopping_2", s == 2),
                ("topic_hours_1", {
                    let hours = expect_json(
                        &get(base, "/api/logs/query?topic=hours", token).unwrap(),
                        scenario,
                    );
                    hours.as_array().map(|a| a.len()) == Some(1)
                }),
                ("agg_ticket_1", asked("ticket") == 1),
                ("agg_legend_1", asked("legend") == 1),
                ("agg_shopping_2", asked("shopping") == 2),
                ("agg_heat_max_1", (heat("shopping") - 1.0).abs() < 1e-6),
                (
                    "agg_heat_half",
                    (heat("ticket") - 0.5).abs() < 1e-6 && (heat("legend") - 0.5).abs() < 1e-6,
                ),
                ("agg_topics_11", topics.len() == 11),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"ticket_logs\":{},\"legend_logs\":{},\"shopping_logs\":{},\"agg\":{}}}",
                    serde_json::to_string(&users(&ticket)).unwrap(),
                    serde_json::to_string(&users(&legend)).unwrap(),
                    serde_json::to_string(&users(&shopping)).unwrap(),
                    serde_json::to_string(&agg).unwrap()
                ),
            );
        }
        "session-path" => {
            let payload = json!({
                "context": "visitor",
                "monster": "baibu",
                "message": "廿八都古镇怎么走",
                "device_id": "dev-merged-verify-0001",
                "device_name": "合并后复核机"
            });
            let chat = post(base, "/api/chat", token, &payload.to_string()).unwrap();
            let cv = expect_json(&chat, scenario);
            let sid = cv["session_id"].as_str().unwrap_or("").to_string();
            let sessions = expect_json(&get(base, "/api/sessions", token).unwrap(), scenario);
            let devices = expect_json(&get(base, "/api/devices", token).unwrap(), scenario);
            let agg = expect_json(
                &get(base, "/api/report/aggregate?days=7", token).unwrap(),
                scenario,
            );
            let sess_ok = sessions
                .as_array()
                .map(|a| a.iter().any(|s| s["id"] == sid.as_str()))
                .unwrap_or(false);
            let dev_ok = devices
                .as_array()
                .map(|a| a.iter().any(|d| d["device_id"] == "dev-merged-verify-0001"))
                .unwrap_or(false);
            let checks = vec![
                ("chat_session_id_present", !sid.is_empty()),
                ("chat_topic_route", cv["topic"].as_str() == Some("route")),
                ("session_listed", sess_ok),
                ("device_listed", dev_ok),
                ("agg_total_6", agg["total"].as_u64() == Some(6)),
                ("agg_sessions_1", agg["sessions"].as_u64() == Some(1)),
                ("agg_devices_1", agg["devices"].as_u64() == Some(1)),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"chat\":{},\"sessions\":{},\"devices\":{},\"aggregate\":{}}}",
                    serde_json::to_string(&cv).unwrap(),
                    serde_json::to_string(&sessions).unwrap(),
                    serde_json::to_string(&devices).unwrap(),
                    serde_json::to_string(&agg).unwrap()
                ),
            );
        }
        // ===== 停服丢写复查用（flush-fix 轮新增，不属于原复核工具） =====
        "write-burst" => {
            // 连续写入 N 条咨询（默认 8 条，AA 兼容路径，不带 device/session），
            // 写入后立刻返回；调用方随后立即发 SIGTERM，不等 sled 的 500ms 异步 flush。
            // 期望：优雅停机场景下，这 N 条全部在库（marker / expect_ids 由调用方从原始输出取）。
            let n: usize = std::env::var("BURST_N")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(8);
            let prefix = std::env::var("BURST_PREFIX").unwrap_or_else(|_| "flushfix".to_string());
            let before = expect_json(&get(base, "/api/storage/info", token).unwrap(), scenario);
            let before_logs = before["logs"].as_u64().unwrap_expect(scenario);
            let mut users: Vec<String> = Vec::new();
            for i in 0..n {
                let user = format!("{prefix}-写入后立刻停服-{i:02}");
                let body = json!({
                    "context": "visitor",
                    "monster": "dujiao",
                    "message": user
                });
                let chat = post(base, "/api/chat", token, &body.to_string()).unwrap();
                let _ = expect_json(&chat, scenario);
                users.push(user);
            }
            let after_before_kill =
                expect_json(&get(base, "/api/storage/info", token).unwrap(), scenario);
            let after_raw = get(base, "/api/logs/query?limit=5000", token).unwrap();
            let after_json: serde_json::Value = serde_json::from_str(&after_raw.body).unwrap_or_default();
            let recs = after_json.as_array().cloned().unwrap_or_default();
            let mut resolved: Vec<serde_json::Value> = Vec::new();
            let mut ids: Vec<String> = Vec::new();
            for user in &users {
                if let Some(rec) = recs.iter().find(|r| r["user"].as_str() == Some(user.as_str())) {
                    let id = rec["id"].as_str().unwrap_or("").to_string();
                    ids.push(id.clone());
                    resolved.push(json!({
                        "user": user,
                        "id": id,
                        "monster": rec["monster"],
                        "answer": rec["answer"],
                        "at_ms": rec["at_ms"],
                        "topic": rec["topic"],
                        "context": rec["context"],
                    }));
                } else {
                    ids.push(String::new());
                    resolved.push(json!({"user": user, "id": "", "found_via_api": false}));
                }
            }
            let ok = ids.iter().all(|s| !s.is_empty())
                && after_before_kill["logs"].as_u64() == Some(before_logs + n as u64);
            // 落一份 expect 文件：停服重启后按 id / user / monster / answer / at_ms / topic 逐条核对。
            let expect_path = std::env::var("EXPECT_FILE").unwrap_or_else(|_| {
                fail(scenario, "missing EXPECT_FILE env (path to write write-burst expectations)")
            });
            let expect_doc = json!({
                "scenario": "write-burst",
                "prefix": prefix,
                "n": n,
                "storage_before": before,
                "ids": ids,
                "records": resolved,
            });
            std::fs::write(
                &expect_path,
                serde_json::to_vec_pretty(&expect_doc).unwrap_or_default(),
            )
            .unwrap_or_else(|e| fail(scenario, &format!("write expect file: {e}")));
            println!(
                "{{\"scenario\":\"write-burst\",\"pass\":{ok},\"n\":{n},\"prefix\":{},\"expect_file\":{},\"storage_before\":{},\"storage_after_write\":{},\"ids\":{},\"records\":{}}}",
                serde_json::to_string(&prefix).unwrap(),
                serde_json::to_string(&expect_path).unwrap(),
                serde_json::to_string(&before).unwrap(),
                serde_json::to_string(&after_before_kill).unwrap(),
                serde_json::to_string(&ids).unwrap(),
                serde_json::to_string(&resolved).unwrap()
            );
            std::process::exit(if ok { 0 } else { 1 });
        }
        "verify-after-restart" => {
            // 停服后重启调用：逐条核对 expect file 里的 n 条记录（id / user / monster / answer / at_ms / topic）
            // 是否都在 /api/logs/query 里，且 /api/storage/info.logs 是否等于期望总数。
            let expect_path = std::env::var("EXPECT_FILE").unwrap_or_else(|_| fail(scenario, "missing EXPECT_FILE env"));
            let expect_after = std::env::var("EXPECTED_COUNT").unwrap_or_else(|_| fail(scenario, "missing EXPECTED_COUNT env"));
            let expected_count: u64 = expect_after.parse().unwrap_or_else(|_| fail(scenario, "bad EXPECTED_COUNT"));
            let raw = std::fs::read_to_string(expect_path).unwrap_or_else(|e| fail(scenario, &format!("read expect: {e}")));
            let expect_doc: serde_json::Value =
                serde_json::from_str(&raw).unwrap_or_else(|e| fail(scenario, &format!("parse expect: {e}")));
            let expect_records = expect_doc["records"].as_array().cloned().unwrap_or_default();
            let st = expect_json(&get(base, "/api/storage/info", token).unwrap(), scenario);
            let all_raw = get(base, "/api/logs/query?limit=5000", token).unwrap();
            let all: serde_json::Value = serde_json::from_str(&all_raw.body).unwrap_or_default();
            let recs = all.as_array().cloned().unwrap_or_default();
            let mut per: Vec<serde_json::Value> = Vec::new();
            let mut missing = 0u64;
            let mut mismatch = 0u64;
            for e in &expect_records {
                let by_id = recs.iter().find(|r| r["id"] == e["id"]);
                let by_user = recs.iter().find(|r| r["user"] == e["user"]);
                let found = by_id.or(by_user);
                match found {
                    None => {
                        missing += 1;
                        per.push(json!({"user": e["user"], "id": e["id"], "found": false}));
                    }
                    Some(r) => {
                        let ok_id = r["id"] == e["id"];
                        let ok_user = r["user"] == e["user"];
                        let ok_monster = r["monster"] == e["monster"];
                        let ok_answer = r["answer"] == e["answer"];
                        let ok_at = r["at_ms"] == e["at_ms"];
                        let ok_topic = r["topic"] == e["topic"];
                        if !(ok_id && ok_user && ok_monster && ok_answer && ok_at && ok_topic) {
                            mismatch += 1;
                        }
                        per.push(json!({
                            "user": e["user"], "id": e["id"], "found": true,
                            "id_match": ok_id, "user_match": ok_user, "monster_match": ok_monster,
                            "answer_match": ok_answer, "at_ms_match": ok_at, "topic_match": ok_topic
                        }));
                    }
                }
            }
            let expected_n = expect_records.len() as u64;
            let pass = missing == 0
                && mismatch == 0
                && st["logs"].as_u64() == Some(expected_count)
                && expected_n + 3 == expected_count; // 预置库自带 3 条 legacy 记录
            println!(
                "{{\"scenario\":\"verify-after-restart\",\"pass\":{pass},\"checks\":{{\"expected_n\":{expected_n},\"missing\":{missing},\"mismatch\":{mismatch},\"storage_logs\":{},\"storage_logs_expected\":{expected_count}}},\"storage\":{},\"records\":{},\"agg_total\":{}}}",
                st["logs"].as_u64().unwrap_or(0),
                serde_json::to_string(&st).unwrap(),
                serde_json::to_string(&per).unwrap(),
                expect_json(&get(base, "/api/report/aggregate?days=7", token).unwrap(), scenario)["total"]
            );
            std::process::exit(if pass { 0 } else { 1 });
        }
        "aggregate" => {
            // 完整周报聚合面（六条 E2E 中的 aggregate）：默认 7 天 + 全时间窗。
            let now = now_ms();
            let all = expect_json(
                &get(base, "/api/report/aggregate?days=7", token).unwrap(),
                scenario,
            );
            let all_time = expect_json(
                &get(
                    base,
                    &format!("/api/report/aggregate?from_ms=0&to_ms={}", now + 86_400_000),
                    token,
                )
                .unwrap(),
                scenario,
            );
            let shops = all["shops"].as_array().cloned().unwrap_or_default();
            let unbound = shops
                .iter()
                .find(|s| s["shop_id"].is_null())
                .and_then(|s| s["total"].as_u64())
                .unwrap_or(0);
            let techang = shops
                .iter()
                .find(|s| s["shop_id"] == "techang")
                .and_then(|s| s["total"].as_u64())
                .unwrap_or(0);
            let topics = all["topics"].as_array().cloned().unwrap_or_default();
            let heat_shopping = topics
                .iter()
                .find(|t| t["topic"] == "shopping")
                .and_then(|t| t["heat"].as_f64())
                .unwrap_or(-1.0);
            let checks = vec![
                ("agg_total_6", all["total"].as_u64() == Some(6)),
                ("agg_shops_unbound_4", unbound == 4),
                ("agg_shops_techang_2", techang == 2),
                ("agg_daily_1", all["daily"].as_array().map(|a| a.len()) == Some(1)),
                ("agg_topics_11", topics.len() == 11),
                ("agg_sessions_1", all["sessions"].as_u64() == Some(1)),
                ("agg_devices_1", all["devices"].as_u64() == Some(1)),
                ("agg_heat_max_1", (heat_shopping - 1.0).abs() < 1e-6),
                ("agg_all_time_total_6", all_time["total"].as_u64() == Some(6)),
                ("agg_all_time_daily_1", all_time["daily"].as_array().map(|a| a.len()) == Some(1)),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"all\":{},\"all_time\":{}}}",
                    serde_json::to_string(&all).unwrap(),
                    serde_json::to_string(&all_time).unwrap()
                ),
            );
        }
        "stats-shop" => {
            // 「按店铺」的今日统计面。实测口径（合并后代码）：
            // - by_monster 按店铺过滤（techang 只有 baibu=2）；
            // - total 仍是全站今日总数（StatsToday.total 不带店铺口径），店铺数在 shop_total；
            // - 未绑定过咨询的店铺（minsu）：by_monster 全 0、shop_total 0，但 total 仍为全站 6。
            let techang = expect_json(
                &get(base, "/api/stats/today?shop_id=techang", token).unwrap(),
                scenario,
            );
            let minsu = expect_json(
                &get(base, "/api/stats/today?shop_id=minsu", token).unwrap(),
                scenario,
            );
            let by = |v: &serde_json::Value, id: &str| -> Option<u64> {
                v["by_monster"]
                    .as_array()
                    .and_then(|a| a.iter().find(|m| m["monster"] == id))
                    .and_then(|m| m["count"].as_u64())
            };
            let checks = vec![
                ("techang_total_site_wide_6", techang["total"].as_u64() == Some(6)),
                ("techang_shop_total_2", techang["shop_total"].as_u64() == Some(2)),
                ("techang_baibu_2", by(&techang, "baibu") == Some(2)),
                ("techang_dujiao_0", by(&techang, "dujiao") == Some(0)),
                ("minsu_total_site_wide_6", minsu["total"].as_u64() == Some(6)),
                ("minsu_shop_total_0", minsu["shop_total"].as_u64() == Some(0)),
                ("minsu_by_monster_all_zero", by(&minsu, "dujiao") == Some(0)
                    && by(&minsu, "baibu") == Some(0)
                    && by(&minsu, "yaguai") == Some(0)),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"techang\":{},\"minsu\":{}}}",
                    serde_json::to_string(&techang).unwrap(),
                    serde_json::to_string(&minsu).unwrap()
                ),
            );
        }
        "shop-contract" => {
            // 契约 §4.4：get_shop(&self, shop_id: &str) -> Result<Shop, String>
            // 语义：存在返回 Shop；不存在返回错误（HTTP 层 404，body 含「不存在」）。
            let ok = get(base, "/api/shops/techang", token).unwrap_or_else(|e| fail(scenario, &e));
            let okv = expect_json(&ok, scenario);
            let missing = get(base, "/api/shops/no-such-shop-xyz", token).unwrap_or_else(|e| fail(scenario, &e));
            let miss_body = missing.body.clone();
            let checks = vec![
                ("existing_status_200", ok.status == 200),
                ("existing_id_techang", okv["id"].as_str() == Some("techang")),
                ("existing_name_present", okv["name"].as_str().map(|s| !s.is_empty()) == Some(true)),
                ("missing_status_404", missing.status == 404),
                ("missing_body_mentions_not_exist", miss_body.contains("不存在")),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"existing\":{{\"status\":{},\"body\":{}}},\"missing\":{{\"status\":{},\"body\":\"{}\"}}}}",
                    ok.status,
                    serde_json::to_string(&okv).unwrap(),
                    missing.status,
                    esc(&miss_body)
                ),
            );
        }
        "read-state" => {
            let st = expect_json(&get(base, "/api/storage/info", token).unwrap(), scenario);
            let stats = expect_json(&get(base, "/api/stats/today", token).unwrap(), scenario);
            let logs = expect_json(&get(base, "/api/logs/today", token).unwrap(), scenario);
            let agg = expect_json(
                &get(base, "/api/report/aggregate?days=7", token).unwrap(),
                scenario,
            );
            println!(
                "{{\"scenario\":\"read-state\",\"storage\":{},\"stats\":{},\"logs_count\":{},\"aggregate_total\":{}}}",
                serde_json::to_string(&st).unwrap(),
                serde_json::to_string(&stats).unwrap(),
                logs.as_array().map(|a| a.len()).unwrap_or(0),
                agg["total"]
            );
        }
        "idempotent" => {
            // 与 idempotent-meta 配合：先取一次 HTTP 视图（与重启前的 read-state 对比），
            // 然后校验两条独立证据：HTTP schema 视图 + 读库 migrated_at_ms。
            let st = expect_json(&get(base, "/api/storage/info", token).unwrap(), scenario);
            let stats = expect_json(&get(base, "/api/stats/today", token).unwrap(), scenario);
            let logs = expect_json(&get(base, "/api/logs/today", token).unwrap(), scenario);
            let agg = expect_json(
                &get(base, "/api/report/aggregate?days=7", token).unwrap(),
                scenario,
            );
            let logs_n = logs.as_array().map(|a| a.len()).unwrap_or(0);
            let checks = vec![
                ("storage_migrated", st["version"].as_u64() == Some(2)),
                ("storage_logs_still_6", st["logs"].as_u64() == Some(6)),
                ("storage_sessions_1", st["sessions"].as_u64() == Some(1)),
                ("storage_devices_1", st["devices"].as_u64() == Some(1)),
                ("storage_shop_identities_2", st["shop_identities"].as_u64() == Some(2)),
                ("stats_total_still_6", stats["total"].as_u64() == Some(6)),
                ("logs_today_still_6", logs_n == 6),
                ("agg_total_still_6", agg["total"].as_u64() == Some(6)),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"storage\":{},\"stats\":{},\"logs_count\":{},\"aggregate_total\":{}}}",
                    serde_json::to_string(&st).unwrap(),
                    serde_json::to_string(&stats).unwrap(),
                    logs_n,
                    agg["total"]
                ),
            );
        }
        "query-limits" => {
            // limit 默认 200 / 上限 5000：6 条记录时都不截断（证明不误伤）；
            // limit=2 / offset=1 证明分页真的生效；limit=9999 不报错。
            let default_n = expect_json(&get(base, "/api/logs/query", token).unwrap(), scenario);
            let l2 = expect_json(&get(base, "/api/logs/query?limit=2", token).unwrap(), scenario);
            let l1 = expect_json(
                &get(base, "/api/logs/query?limit=1&offset=1", token).unwrap(),
                scenario,
            );
            let l9999 = expect_json(
                &get(base, "/api/logs/query?limit=9999", token).unwrap(),
                scenario,
            );
            let dd = default_n.as_array().map(|a| a.len()).unwrap_or(0);
            let d2 = l2.as_array().map(|a| a.len()).unwrap_or(0);
            let d1 = l1.as_array().map(|a| a.len()).unwrap_or(0);
            let d9999 = l9999.as_array().map(|a| a.len()).unwrap_or(0);
            let checks = vec![
                ("default_returns_all_6", dd == 6),
                ("limit_2", d2 == 2),
                ("offset_1_limit_1", d1 == 1),
                ("limit_above_cap_no_error", d9999 == 6),
            ];
            emit_scenario(
                scenario,
                checks,
                &format!(
                    "{{\"default\":{dd},\"limit2\":{d2},\"offset1_limit1\":{d1},\"limit9999\":{d9999}}}"
                ),
            );
        }
        other => fail(other, "unknown scenario"),
    }
}

// ======================= scenario: seedlegacy =======================

/// 直接按 sled 0.34 的键形状写「阶段 1 旧库」：默认树 `chatlog:<day>` + `count:*`，
/// 并清掉全新库 `open()` 时自动写入的迁移门闩，等价于一个真正的阶段 1 库。
/// 服务端启动时 `migrate()` 会自动把旧记录搬进 `p2_logs`。
fn run_seedlegacy(parent: &str) {
    let db_dir = format!("{parent}/db-p1");
    std::fs::create_dir_all(&db_dir).expect("创建预置库目录失败");
    let day = day_of(now_ms());
    let db = sled::open(&db_dir).expect("打开预置库失败");
    let meta = db.open_tree("p2_meta").expect("打开 p2_meta 失败");
    let _ = meta.remove("schema_version");
    let _ = meta.remove("migrated_at_ms");
    let _ = meta.remove("server_id");
    // 清空阶段 2 树，回到真正的「阶段 1 形状」；保留默认树里的 seeded/kb/shops/app_token。
    for tree in ["p2_logs", "p2_count", "p2_sessions", "p2_devices", "p2_shops"] {
        let t = db.open_tree(tree).expect("打开阶段 2 树失败");
        t.clear().expect("清空阶段 2 树失败");
    }
    // 清掉已有 chatlog:*/count:* 旧键，避免其它日期的残留记录混入迁移。
    let mut stale: Vec<sled::IVec> = Vec::new();
    for kv in db.iter() {
        let Ok((k, _)) = kv else { continue };
        let k = String::from_utf8_lossy(&k).to_string();
        if k.starts_with("chatlog:") || k.starts_with("count:") {
            stale.push(sled::IVec::from(k.as_bytes()));
        }
    }
    for k in stale {
        let _ = db.remove(&k);
    }

    let rec = |ts: &str, ctx: &str, shop: Option<&str>, monster: &str, user: &str, answer: &str| {
        json!({
            "ts": ts, "context": ctx, "shop_id": shop, "monster": monster,
            "user": user, "answer": answer, "source": "local"
        })
    };
    // ts 用「此刻往前 10 分钟」的本地时刻，保证迁移出的 at_ms 落在今天且早于 now，
    // 从而被 /api/logs/today、/api/report/aggregate 的今天窗口正常收录。
    let ts_at = |ago_secs: i64| -> String {
        use chrono::TimeZone;
        chrono::Local
            .timestamp_millis_opt(now_ms() - ago_secs * 1000)
            .single()
            .map(|d| d.format("%H:%M:%S").to_string())
            .unwrap_or_else(|| "00:00:01".to_string())
    };
    let records = vec![
        rec(&ts_at(601), "visitor", None, "dujiao", "衢州三怪是哪三小妖", "（复核预置）旧记录 1：传说与打卡"),
        rec(&ts_at(600), "visitor", None, "yaguai", "南孔家庙几点关门", "（复核预置）旧记录 2：开放时间"),
        rec(&ts_at(599), "shop", Some("techang"), "baibu", "胡柚多少钱一箱", "（复核预置）旧记录 3：特产与购物"),
    ];
    db.insert(
        format!("chatlog:{day}").as_bytes(),
        serde_json::to_vec(&records).unwrap(),
    )
    .unwrap();
    db.insert(
        format!("count:total:{day}").as_bytes(),
        serde_json::to_vec(&3u64).unwrap(),
    )
    .unwrap();
    for (m, c) in [("dujiao", 1u64), ("baibu", 1), ("yaguai", 1)] {
        db.insert(
            format!("count:monster:{m}:{day}").as_bytes(),
            serde_json::to_vec(&c).unwrap(),
        )
        .unwrap();
    }
    db.insert(
        format!("count:shop:techang:{day}").as_bytes(),
        serde_json::to_vec(&1u64).unwrap(),
    )
    .unwrap();
    db.insert(
        format!("count:shopmonster:techang:baibu:{day}").as_bytes(),
        serde_json::to_vec(&1u64).unwrap(),
    )
    .unwrap();
    db.flush().unwrap();
    drop(db);
    println!(
        "{{\"scenario\":\"seedlegacy\",\"db_dir\":\"{}\",\"day\":\"{day}\",\"legacy_records\":3}}",
        esc(&db_dir)
    );
}

// ======================= scenario: readmeta =======================

/// 服务端停止后直接读库，核对「重启不重复迁移」用的关键键值。
/// 只用于测试库副本，绝不指向真实库。
fn run_readmeta(db_dir: &str) {
    let db = sled::open(db_dir).expect("打开库失败");
    let get_json = |tree: &sled::Tree, key: &str| -> serde_json::Value {
        tree.get(key)
            .ok()
            .flatten()
            .map(|v| serde_json::from_slice(&v).unwrap_or(serde_json::Value::Null))
            .unwrap_or(serde_json::Value::Null)
    };
    let meta = db.open_tree("p2_meta").expect("打开 p2_meta 失败");
    let logs = db.open_tree("p2_logs").expect("打开 p2_logs 失败");
    let count = db.open_tree("p2_count").expect("打开 p2_count 失败");
    let sessions = db.open_tree("p2_sessions").expect("打开 p2_sessions 失败");
    let devices = db.open_tree("p2_devices").expect("打开 p2_devices 失败");

    let mut legacy_chatlog = 0u64;
    let mut legacy_count = 0u64;
    let mut chatlog_days: Vec<String> = Vec::new();
    let mut seeded = false;
    for kv in db.iter() {
        let Ok((k, _)) = kv else { continue };
        let Ok(k) = String::from_utf8(k.to_vec()) else { continue };
        if k.starts_with("chatlog:") {
            legacy_chatlog += 1;
            chatlog_days.push(k.trim_start_matches("chatlog:").to_string());
        } else if k.starts_with("count:") {
            legacy_count += 1;
        } else if k == "seeded" {
            seeded = true;
        }
    }
    chatlog_days.sort();

    println!(
        "{{\"scenario\":\"readmeta\",\"db_dir\":\"{}\",\"schema_version\":{},\"migrated_at_ms\":{},\"server_id\":{},\
\"app_token\":{},\"seeded\":{seeded},\"chatlog_days\":{},\
\"p2_logs\":{},\"p2_count_keys\":{},\"p2_sessions\":{},\"p2_devices\":{},\
\"legacy_chatlog_keys\":{legacy_chatlog},\"legacy_count_keys\":{legacy_count}}}",
        esc(db_dir),
        get_json(&meta, "schema_version"),
        get_json(&meta, "migrated_at_ms"),
        get_json(&meta, "server_id"),
        get_json(&db, "app_token"),
        serde_json::to_string(&chatlog_days).unwrap(),
        logs.len(),
        count.len(),
        sessions.len(),
        devices.len(),
    );
}

// ======================= main =======================

trait UnwrapExpect<T> {
    fn unwrap_expect(self, scenario: &str) -> T;
}
impl<T> UnwrapExpect<T> for Option<T> {
    fn unwrap_expect(self, scenario: &str) -> T {
        self.unwrap_or_else(|| fail(scenario, "missing numeric field (unexpected JSON shape)"))
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("http") => {
            let base = args
                .get(2)
                .map(|s| s.as_str())
                .unwrap_or_else(|| fail("args", "missing base"));
            let token = args
                .get(3)
                .map(|s| s.as_str())
                .unwrap_or_else(|| fail("args", "missing token"));
            let scenario = args
                .get(4)
                .map(|s| s.as_str())
                .unwrap_or_else(|| fail("args", "missing scenario"));
            run_http(base, token, scenario);
        }
        Some("seedlegacy") => {
            let parent = args
                .get(2)
                .map(|s| s.as_str())
                .unwrap_or_else(|| fail("args", "missing parent dir"));
            run_seedlegacy(parent);
        }
        Some("readmeta") => {
            let db_dir = args
                .get(2)
                .map(|s| s.as_str())
                .unwrap_or_else(|| fail("args", "missing db dir"));
            run_readmeta(db_dir);
        }
        other => {
            eprintln!("usage: mvt <http|seedlegacy|readmeta> ... (got {other:?})");
            std::process::exit(2);
        }
    }
}
