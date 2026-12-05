//! v0.3.0 问题 2 的**端到端验收**：知识库匹配松紧 + 三级兜底链。
//!
//! 全部走真 HTTP、真 sled、真 OpenAI 协议网关，模型只连本机桩（127.0.0.1），
//! 不碰外网、不花一分钱。AI 开关走和后台界面同一条保存路径（`ConfigRepository`）。
//!
//! 固定用例集（问句 → 期望来源）：
//! | 问句 | 知识库 | 期望 `source` |
//! | --- | --- | --- |
//! | 江郎山门票多少钱 | 命中（长关键词 64 分） | `kb` |
//! | 胡柚怎么保存 | 命中（2 字关键词 40 分） | `kb` |
//! | 现在还有免费游吗 | 命中（3 字关键词 48 分） | `kb` |
//! | 你们店几点关门 | **不命中** | `fallback` / `ai` |
//! | 今天天气怎么样 | **不命中** | `fallback` / `ai` |
//!
//! 三条硬底线（断言就钉这三条）：
//! 1. 无关问题**绝不**返回知识库里的任何事实（不硬凑、不串台）；
//! 2. AI 开着时，无关问题由 AI 作答，但发给模型的提示词里**不带知识库条目**；
//! 3. AI 关着或返回 500 时，无关问题只回固定的「超出本小妖见识」话术。
#![cfg(feature = "http-server")]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use sanguai_application::{AiGateway, SanGuaiServices};
use sanguai_domain::{ConfigRepository, DEFAULT_CONFIDENCE_THRESHOLD};
use sanguai_infrastructure::http_server::router_with_stores_and_admin;
use sanguai_infrastructure::openai::OpenAiGateway;
use sanguai_infrastructure::platform_admin::PlatformAdmin;
use sanguai_infrastructure::sled_store::SledPlatformStore;

const APP_TOKEN: &str = sanguai_infrastructure::DEFAULT_TOKEN;
/// 桩模型源的 key（只证明能走真网关，不是真 key）。
const STUB_KEY: &str = "sk-answer-chain-stub";
const STUB_MODEL: &str = "stub-chain-model";

/// 桩模型答案：故意跟知识库毫无关系，用来验「有没有串台」。
const STUB_ANSWER: &str =
    "这道题不在我的资料里，我只能凭常识聊聊天气和作息，具体以你所在的地方为准。";

/// 判断「有没有串台」只看**知识原文**（人设提示词本身会提「知识库」三个字，不能误判）。
const KB_FACT_HUYOU: &str = "后熟";
const KB_FACT_FREE: &str = "全球免费游衢州";
/// 「江郎山门票多少钱」命中的那条答案原文里的独有说法（不是其它条目的三爿石）。
const KB_FACT_JIANGLANG: &str = "不报死数";

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sanguai_answer_chain_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 记录每次发给模型的 (system, user)，用来验提示词里没夹知识库条目。
#[derive(Clone, Default)]
struct Capture(Arc<std::sync::Mutex<Vec<(String, String)>>>);

impl AiGateway for Capture {
    fn complete(&self, system: &str, user: &str) -> Result<String, String> {
        self.0
            .lock()
            .unwrap()
            .push((system.to_string(), user.to_string()));
        Ok(STUB_ANSWER.to_string())
    }
}

/// 只会失败的网关（模拟 AI 返回 500 / 断网）。
struct FailingGateway;

impl AiGateway for FailingGateway {
    fn complete(&self, _system: &str, _user: &str) -> Result<String, String> {
        Err("模型调用失败：HTTP 500".to_string())
    }
}

/// 起一个桩模型源，返回 (base_url, 收到的请求数)。
fn start_stub(status: u16) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_thread = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            hits_for_thread.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut content_length = 0usize;
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
            if content_length > 0 {
                let mut body = vec![0u8; content_length];
                let _ = std::io::Read::read_exact(&mut reader, &mut body);
            }
            let body = if status == 200 {
                serde_json::json!({
                    "id": "stub-chain",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "message": {"role": "assistant", "content": STUB_ANSWER},
                        "finish_reason": "stop"
                    }],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
                })
            } else {
                serde_json::json!({"error": {"message": "stub 故意失败", "type": "server_error"}})
            }
            .to_string();
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}/v1"), hits)
}

/// 用给定存储 / 网关 / 后台配置起真服务，返回访问地址。
fn serve(
    store: Arc<SledPlatformStore>,
    admin: Arc<PlatformAdmin>,
    gateway: Arc<dyn AiGateway>,
) -> String {
    let config: Arc<dyn ConfigRepository> = store.clone();
    let services = Arc::new(SanGuaiServices::new(
        store.clone(),
        store.clone(),
        store.clone(),
        config,
        gateway,
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
    ));
    let app = router_with_stores_and_admin(
        services,
        Arc::new(sanguai_infrastructure::support::SupportStore::demo()),
        Arc::new(sanguai_infrastructure::support::BillingStore::demo()),
        Arc::new(sanguai_infrastructure::support::MerchantStore::demo()),
        admin,
    );
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let base = format!("http://127.0.0.1:{port}");
    let base_for_srv = base.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let _ = rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}"))
                .await
                .expect("answer_chain 测试端口绑定失败");
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
    });
    wait_ready(&base_for_srv);
    base
}

/// 建一套独立存储：AI 开关与 key 直接写配置仓储（等价于后台「保存配置」）。
fn make_store(tag: &str, ai_enabled: bool, api_key: &str) -> Arc<SledPlatformStore> {
    let store = SledPlatformStore::open(tmp_dir(&format!("{tag}_db")));
    store.save_ai_settings(&sanguai_domain::AiSettings {
        base_url: "http://stub.invalid/v1".to_string(),
        api_key: api_key.to_string(),
        model: STUB_MODEL.to_string(),
        ai_enabled,
        answer_confidence_threshold: DEFAULT_CONFIDENCE_THRESHOLD,
    });
    store
}

fn make_admin(tag: &str) -> Arc<PlatformAdmin> {
    PlatformAdmin::open(tmp_dir(&format!("{tag}_admin")), Some("admin123".to_string()))
}

fn wait_ready(base: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(r) = ureq::get(&format!("{base}/healthz"))
            .timeout(Duration::from_millis(300))
            .call()
        {
            if r.status() == 200 {
                return;
            }
        }
        assert!(std::time::Instant::now() < deadline, "服务 10 秒内没起来");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 一次提问，返回 (source, answer, suggestions)。
fn ask(base: &str, message: &str) -> (String, String, Vec<String>) {
    let resp = ureq::post(&format!("{base}/v1/chat"))
        .set("X-App-Token", APP_TOKEN)
        .timeout(Duration::from_secs(30))
        .send_json(serde_json::json!({
            "context": "visitor",
            "monster": "dujiao",
            "message": message,
        }))
        .unwrap_or_else(|e| panic!("提问「{message}」失败：{e}"));
    let v: serde_json::Value = resp.into_json().unwrap();
    let d = &v["data"];
    let source = d["source"].as_str().unwrap_or("").to_string();
    let answer = d["answer"].as_str().unwrap_or("").to_string();
    let suggestions = d["suggestions"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    (source, answer, suggestions)
}

fn assert_no_kb_fact(where_: &str, text: &str) {
    for fact in [KB_FACT_HUYOU, KB_FACT_FREE, KB_FACT_JIANGLANG] {
        assert!(
            !text.contains(fact),
            "{where_}：回答里混进了知识库事实「{fact}」，发生了串台：{text}"
        );
    }
}

#[test]
fn answer_chain_never_invents_facts() {
    // ---------- 1) 知识库命中：AI 开着也只润色（捕获网关直接返回润色结果） ----------
    let capture = Capture::default();
    let h = serve(
        make_store("kb", true, STUB_KEY),
        make_admin("kb"),
        Arc::new(capture.clone()),
    );
    for (q, fact) in [
        ("江郎山门票多少钱", KB_FACT_JIANGLANG),
        ("胡柚怎么保存", KB_FACT_HUYOU),
        ("现在还有免费游吗", KB_FACT_FREE),
    ] {
        let (source, answer, _) = ask(&h, q);
        assert_eq!(source, "kb", "「{q}」应命中知识库，实际 source={source}");
        assert!(!answer.trim().is_empty(), "「{q}」回答不能为空");
        // 润色提示词里必须带那条知识原文，模型才有「只改语气」的依据。
        let calls = capture.0.lock().unwrap();
        let (_, user) = calls.last().expect("命中知识后应调用一次润色");
        assert!(
            user.contains(fact),
            "「{q}」润色提示词里应有知识原文「{fact}」，实际：{user}"
        );
    }

    // ---------- 2) 无关问题 + AI 开着 → source=ai，提示词里不带任何知识条目 ----------
    capture.0.lock().unwrap().clear();
    for q in ["你们店几点关门", "今天天气怎么样"] {
        let (source, answer, suggestions) = ask(&h, q);
        assert_eq!(source, "ai", "「{q}」不该命中知识库，AI 开着应由 AI 答");
        assert_eq!(answer, STUB_ANSWER, "「{q}」应是桩模型原文");
        assert!(suggestions.is_empty(), "「{q}」AI 作答时不应带知识推荐");
        assert_no_kb_fact(&format!("「{q}」AI 回答"), &answer);
        let calls = capture.0.lock().unwrap();
        let (system, user) = calls.last().expect("AI 兜底应调用一次模型");
        // 关键：提示词里**没有**任何知识条目原文（问句 / 答句都不许带）。
        for fact in ["后熟", "三爿石", "全球免费游衢州", "问：", "答："] {
            assert!(
                !user.contains(fact),
                "「{q}」AI 兜底提示词里夹带了知识库内容「{fact}」：{user}"
            );
        }
        assert_eq!(user, q, "AI 兜底应只把用户原话交给模型（人设走 system）");
        assert!(!system.is_empty(), "AI 兜底仍应带人设 system 提示词");
    }

    // ---------- 3) 无关问题 + AI 关着 → source=fallback，固定话术 ----------
    let h = serve(
        make_store("off", false, ""),
        make_admin("off"),
        Arc::new(FailingGateway),
    );
    for q in ["你们店几点关门", "今天天气怎么样"] {
        let (source, answer, _) = ask(&h, q);
        assert_eq!(source, "fallback", "「{q}」AI 关着时应走兜底");
        assert_eq!(
            answer,
            sanguai_domain::AnswerPolicy::FALLBACK_TEXT,
            "「{q}」兜底必须是固定话术"
        );
        assert!(
            answer.contains("超出本小妖"),
            "兜底话术应明确说「超出本小妖见识」"
        );
        assert_no_kb_fact(&format!("「{q}」兜底"), &answer);
    }
    // 同一个服务上，命中知识的问题仍然正常答（不是把整个知识库关掉）。
    let (source, answer, _) = ask(&h, "江郎山门票多少钱");
    assert_eq!(source, "kb", "AI 关着不影响知识库命中");
    assert!(
        answer.contains(KB_FACT_JIANGLANG),
        "知识库答案应含江郎山事实：{answer}"
    );

    // ---------- 4) 无关问题 + AI 开着但模型调用失败 → source=fallback ----------
    // 这里直接走 `OpenAiGateway` + 桩基址：桩返回 500，网关拿到的是真 HTTP 失败，
    // 应用层只能落回兜底。用 `FailingGateway` 是不行的——那等于「AI 关着」，
    // 证明不了「AI 开着但挂了」也会兜底。
    let (stub_base, hits) = start_stub(500);
    let store = SledPlatformStore::open(tmp_dir("ai500_db"));
    store.save_ai_settings(&sanguai_domain::AiSettings {
        base_url: stub_base,
        api_key: STUB_KEY.to_string(),
        model: STUB_MODEL.to_string(),
        ai_enabled: true,
        answer_confidence_threshold: DEFAULT_CONFIDENCE_THRESHOLD,
    });
    let config: Arc<dyn ConfigRepository> = store.clone();
    let gateway = OpenAiGateway::new(config);
    let h = serve(store, make_admin("ai500"), gateway);
    let (source, answer, _) = ask(&h, "你们店几点关门");
    assert_eq!(source, "fallback", "AI 开着但返回 500 时应落回兜底");
    assert_eq!(answer, sanguai_domain::AnswerPolicy::FALLBACK_TEXT);
    assert!(
        hits.load(Ordering::SeqCst) >= 1,
        "桩模型确实被请求过，失败原因才可信"
    );

    println!(
        "==== 三级问答链验收通过：kb×3（含 AI 润色）/ ai×2（提示词无知识）/ fallback×3（AI 关 + AI 500），无串台 ===="
    );
}
