//! 路由集合 == 契约（用户第 4 条要求）。
//!
//! **单源**：`docs/api-contract.md` 第 3 节那张端点表就是「契约」。本测试
//!
//! 1. 在运行时**解析这张表**（不是复制一份硬编码清单，文档改了这里自动跟着改）；
//! 2. 枚举 `router()` 真正注册的 (路径, 方法) —— 通过 `Router` 的 `Debug` 输出，
//!    因为 axum 0.7.9 没有公开的路由反射接口。这里读的是 `path_router` 的
//!    `routes`（RouteId → MethodRouter，含 `allow_header`）与 `node.paths`
//!    （RouteId → 路径），axum 版本在 Cargo.lock 里钉死为 0.7.9；
//! 3. 逐条比对：**缺一条或多一条都失败**，并把差的条目原样打出来。
//!
//! 解析不到任何路由时直接失败（防止 `Debug` 格式变了导致「空集 == 空集」假绿）。
#![cfg(feature = "http-server")]

use std::collections::BTreeSet;
use std::sync::Arc;

use sanguai_application::SanGuaiServices;
use sanguai_domain::ConfigRepository;
use sanguai_infrastructure::http_server::router;
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::sled_store::SledPlatformStore;

fn tmp_db(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_routes_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make_services() -> Arc<SanGuaiServices> {
    let store = SledPlatformStore::open(tmp_db("svc"));
    let config: Arc<dyn ConfigRepository> = store.clone();
    let ai = OpenAiGateway::new(config.clone());
    Arc::new(SanGuaiServices::new(
        store.clone(),
        store.clone(),
        store.clone(),
        config,
        ai,
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
    ))
}

// ---------------- 1. 解析契约文档 ----------------

/// 从 `docs/api-contract.md` 第 3 节端点表里读出 (相对路径, 方法) 集合。
///
/// 表格形如：
/// ```text
/// | 方法 | 路径（相对） | 说明 | `data` |
/// | GET | `/ping` | 连通性 | ... |
/// | PUT / DELETE | `/shops/{id}/qa/{idx}` | ... | ... |
/// ```
fn contract_from_doc(doc: &str) -> BTreeSet<(String, String)> {
    let start = doc
        .find("## 3. 业务端点")
        .expect("契约文档里找不到「## 3. 业务端点」");
    let rest = &doc[start..];
    // 到下一个标题（转人工小节）为止，避免把后面的示例 / 套餐表读进来。
    let end = rest.find("\n### ").unwrap_or(rest.len());
    let section = &rest[..end];

    let mut out = BTreeSet::new();
    for line in section.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').collect();
        if cells.len() < 2 {
            continue;
        }
        let methods_cell = cells[0].trim();
        let path_cell = cells[1].trim();
        if methods_cell == "方法" || methods_cell.contains("---") {
            continue;
        }
        // 方法列可能是 "PUT / DELETE" / "GET / POST" / 单个。
        let methods: Vec<String> = methods_cell
            .split('/')
            .flat_map(|s| s.split_whitespace())
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| {
                matches!(s.as_str(), "GET" | "POST" | "PUT" | "DELETE" | "PATCH")
            })
            .collect();
        // 路径列是反引号包着的相对路径，可能带查询串（如 `/stats/today?shop_id=`）。
        let raw_path = path_cell.trim_matches('`').trim();
        let raw_path = raw_path.split('?').next().unwrap_or(raw_path).trim();
        if methods.is_empty() || !raw_path.starts_with('/') {
            continue;
        }
        let path = normalize_path(raw_path);
        for m in methods {
            out.insert((path.clone(), m));
        }
    }
    out
}

/// 路径参数统一写成 `{name}`，让文档里的 `{id}` 和路由里的 `:id` 可比。
fn normalize_path(path: &str) -> String {
    path.split('/')
        .map(|seg| {
            if let Some(name) = seg.strip_prefix(':') {
                format!("{{{name}}}")
            } else {
                seg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

// ---------------- 2. 枚举 Router 实际注册的路由 ----------------

/// 从 `format!("{:?}", router)` 里取出 `path_router: PathRouter {...}` 原文。
fn path_router_debug(router_dbg: &str) -> &str {
    let idx = router_dbg
        .find("path_router: ")
        .expect("Router Debug 里找不到 path_router");
    let after = &router_dbg[idx + "path_router: ".len()..];
    let brace = after.find('{').expect("path_router 后面没有 `{`");
    let body_start = idx + "path_router: ".len() + brace;
    let end = matching_brace(router_dbg, body_start).expect("path_router 的大括号不配对");
    &router_dbg[body_start..=end]
}

/// 从 `i` 位置的 `{` 开始找配对的 `}`（跳过字符串），返回其下标。
fn matching_brace(s: &str, i: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    debug_assert_eq!(bytes[i], b'{');
    let mut depth = 0usize;
    let mut in_str = false;
    let mut esc = false;
    let mut j = i;
    while j < bytes.len() {
        let b = bytes[j];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(j);
                    }
                }
                _ => {}
            }
        }
        j += 1;
    }
    None
}

/// 在 `field` 后面找到它的 `{...}` 体（用于 `routes: {...}` / `node: ... paths: {...}`）。
fn map_body_after<'a>(s: &'a str, field: &str) -> &'a str {
    let idx = s
        .find(field)
        .unwrap_or_else(|| panic!("Debug 里找不到 `{field}`"));
    let after = &s[idx + field.len()..];
    let brace_off = after
        .find('{')
        .unwrap_or_else(|| panic!("`{field}` 后面没有 `{{`"));
    let start = idx + field.len() + brace_off;
    let end = matching_brace(s, start).unwrap_or_else(|| panic!("`{field}` 大括号不配对"));
    &s[start + 1..end]
}

/// 把 `{RouteId(0): <value>, RouteId(1): <value>}` 切成 (id, value 原文)。
fn split_route_map(body: &str) -> Vec<(u32, String)> {
    let bytes = body.as_bytes();
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    let mut key_start: Option<usize> = None;
    let mut value_start: Option<usize> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'(' | b'[' | b'<' => depth += 1,
            b'}' | b')' | b']' | b'>' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            if key_start.is_none() && body[i..].starts_with("RouteId(") {
                key_start = Some(i);
            } else if let Some(ks) = key_start {
                if value_start.is_none() && b == b':' {
                    value_start = Some(i + 1);
                } else if value_start.is_some() && b == b',' {
                    out.push(parse_entry(&body[ks..i]));
                    key_start = None;
                    value_start = None;
                }
            }
        }
        i += 1;
    }
    if let Some(ks) = key_start {
        if value_start.is_some() {
            out.push(parse_entry(body[ks..].trim_end_matches('}').trim()));
        }
    }
    out
}

fn parse_entry(entry: &str) -> (u32, String) {
    let entry = entry.trim();
    let open = entry.find('(').expect("条目里没有 RouteId(");
    let close = entry[open..].find(')').expect("RouteId 缺少 `)`") + open;
    let id: u32 = entry[open + 1..close]
        .trim()
        .parse()
        .expect("RouteId 不是数字");
    let value = entry[close + 1..]
        .trim()
        .strip_prefix(':')
        .unwrap_or_default()
        .trim()
        .to_string();
    (id, value)
}

/// 从一个 MethodRouter 的 Debug 原文里取出方法集合（HEAD 是 GET 自动附带的，去掉）。
fn methods_of(method_router: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(pos) = method_router.find("allow_header: Bytes(") {
        let rest = &method_router[pos + "allow_header: Bytes(".len()..];
        if let Some(q1) = rest.find('"') {
            if let Some(q2) = rest[q1 + 1..].find('"') {
                for m in rest[q1 + 1..q1 + 1 + q2].split(',') {
                    let m = m.trim().to_ascii_uppercase();
                    if !m.is_empty() && m != "HEAD" {
                        out.insert(m);
                    }
                }
            }
        }
    }
    if out.is_empty() {
        // allow_header 是 None 的情况（一般不会出现在本路由里）：从字段名推断。
        for (field, method) in [
            ("get:", "GET"),
            ("post:", "POST"),
            ("put:", "PUT"),
            ("delete:", "DELETE"),
            ("patch:", "PATCH"),
            ("options:", "OPTIONS"),
        ] {
            if let Some(pos) = method_router.find(field) {
                let tail = &method_router[pos + field.len()..];
                let head = &tail[..tail.len().min(12)];
                if head.trim_start().starts_with("Route") {
                    out.insert(method.to_string());
                }
            }
        }
    }
    // HEAD 是 GET 的自动附带，契约表不列它。
    out.remove("HEAD");
    out
}

/// 枚举 router 实际注册的 (规范化路径, 方法)。
fn actual_routes() -> BTreeSet<(String, String)> {
    let services = make_services();
    let dbg = format!("{:?}", router(services));
    let pr = path_router_debug(&dbg);

    let routes_body = map_body_after(pr, "routes: ");
    let routes: Vec<(u32, String)> = split_route_map(routes_body);
    assert!(
        !routes.is_empty(),
        "没能从 Router Debug 里解析出任何路由（格式变了？）：\n{dbg}"
    );

    let paths_body = map_body_after(pr, "paths: ");
    let paths: Vec<(u32, String)> = split_route_map(paths_body);
    let path_of = |id: u32| -> String {
        paths
            .iter()
            .find(|(pid, _)| *pid == id)
            .map(|(_, p)| p.trim_matches('"').to_string())
            .unwrap_or_else(|| panic!("RouteId({id}) 在 paths 里找不到对应路径：{dbg}"))
    };

    let mut out = BTreeSet::new();
    for (id, value) in &routes {
        assert!(
            !value.starts_with("Route("),
            "发现非 MethodRouter 路由（Route service），本测试无法枚举其方法：RouteId({id})"
        );
        let methods = methods_of(value);
        assert!(
            !methods.is_empty(),
            "RouteId({id}) 解析不出任何方法（allow_header 是 None 或 Skip？）：{value}"
        );
        let path = normalize_path(&path_of(*id));
        for m in methods {
            // HEAD 是 GET 自动附带的，OPTIONS 是 axum 按需补的 —— 契约表两者都不列，
            // 不同平台上 allow_header 是否带上它们并不稳定，统一剔除以保证跨平台一致。
            if m == "HEAD" || m == "OPTIONS" {
                continue;
            }
            out.insert((path.clone(), m));
        }
    }
    out
}

// ---------------- 3. 比对 ----------------

#[test]
fn registered_routes_match_api_contract_doc() {
    let doc = std::fs::read_to_string("../docs/api-contract.md")
        .expect("读不到 ../docs/api-contract.md（测试的工作目录应是 infrastructure/）");

    let relative = contract_from_doc(&doc);
    // 先证明「解析器真的读出了东西」：契约表是 62 条路径 / 76 个方法对。
    let rel_paths: BTreeSet<&str> = relative.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        rel_paths.len(),
        62,
        "契约表解析出 {} 条路径，预期 62 条（要么文档变了，要么解析器坏了）：{rel_paths:#?}",
        rel_paths.len()
    );
    assert_eq!(
        relative.len(),
        76,
        "契约表解析出 {} 个方法对，预期 76 个：{relative:#?}",
        relative.len()
    );
    assert!(
        doc.contains("GET /healthz"),
        "契约文档里找不到健康检查 `GET /healthz`"
    );

    // 期望集合：业务/客服/计费三套同时挂 `/v1` 与 `/api`，外加 `/healthz`。
    let mut expected: BTreeSet<(String, String)> = BTreeSet::new();
    for (path, method) in &relative {
        for prefix in ["/v1", "/api"] {
            expected.insert((format!("{prefix}{path}"), method.clone()));
        }
    }
    expected.insert(("/healthz".to_string(), "GET".to_string()));

    let actual = actual_routes();

    // 数量自检 —— 平台无关写法。
    //
    // 为什么不再写死「117 / 143」：方法对总数里有一部分来自 axum 自己的默认行为
    // （例如给 GET 路由自动补 HEAD、给 MethodRouter 补 `OPTIONS` 的 allow_header），
    // 后者在不同平台 / 不同 axum 补丁版本的 `Debug` 文本里不一致，会导致 Linux 绿、
    // Windows 红的假红（API 47346846390 就是这么挂的）。真正要守的是「代码注册的
    // (路径, 方法) 集合 == 契约文档集合」，数量只作「解析器没读空」的自检。
    //
    // 期望值全部由契约集合推导：每个契约路径挂 /v1、/api 两套，外加 /healthz。
    let expected_paths: BTreeSet<&str> = expected.iter().map(|(p, _)| p.as_str()).collect();
    let actual_paths: BTreeSet<&str> = actual.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        actual_paths.len(),
        expected_paths.len(),
        "实际注册 {} 条路径，按契约应为 {} 条（差集见下方断言）：\n实际多出：{:#?}\n契约有但没注册：{:#?}",
        actual_paths.len(),
        expected_paths.len(),
        actual_paths.difference(&expected_paths).collect::<Vec<_>>(),
        expected_paths.difference(&actual_paths).collect::<Vec<_>>()
    );
    // 每个契约方法对都必须真的注册到；多出来的只允许是 axum 自动补的 OPTIONS。
    // （逆向的「代码有、契约没有」由下方 extra 断言逐条列出，除 OPTIONS 外必须为空。）
    assert!(
        actual.len() >= expected.len(),
        "实际注册 {} 个方法对，少于契约的 {} 个：{:#?}",
        actual.len(),
        expected.len(),
        expected.difference(&actual).collect::<Vec<_>>()
    );

    let missing: Vec<_> = expected.difference(&actual).cloned().collect();
    let extra: Vec<_> = actual.difference(&expected).cloned().collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "路由与契约不一致：\n契约有、代码没有（缺）：{missing:#?}\n代码有、契约没有（多）：{extra:#?}"
    );

    // 结论行固定前缀 + 动态数字：CI 只匹配固定前缀，避免数字随平台/路由增减而假红。
    eprintln!(
        "路由契约一致（与 docs/api-contract.md 逐条对上）：{} 条路径 / {} 个方法对（含 /healthz）",
        actual_paths.len(),
        actual.len()
    );
}
