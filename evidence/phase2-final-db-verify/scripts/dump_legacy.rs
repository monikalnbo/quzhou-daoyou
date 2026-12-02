//! 只读诊断：打印旧默认树中的 chatlog:<day> 原始条数与记录摘要。
//! 用法：cargo run -p sanguai-infrastructure --example dump_legacy -- <db_dir>

fn main() {
    let dir = std::env::args().nth(1).expect("需要 sled 目录参数");
    let db = sled::open(&dir).expect("打开数据库失败");
    let mut total = 0usize;
    for item in db.scan_prefix("chatlog:") {
        let (k, v) = item.expect("扫描失败");
        let key = String::from_utf8_lossy(&k).to_string();
        let recs: Vec<serde_json::Value> = serde_json::from_slice(&v).unwrap_or_default();
        println!("{key} len={}", recs.len());
        for (i, r) in recs.iter().enumerate() {
            println!(
                "  [{i:04}] id={} ts={} monster={} shop={} user={}",
                r.get("id").map(|x| x.to_string()).unwrap_or_else(|| "null".into()),
                r.get("ts").map(|x| x.to_string()).unwrap_or_else(|| "null".into()),
                r.get("monster").map(|x| x.to_string()).unwrap_or_else(|| "null".into()),
                r.get("shop_id").map(|x| x.to_string()).unwrap_or_else(|| "null".into()),
                r.get("user").map(|x| x.to_string()).unwrap_or_else(|| "null".into()),
            );
        }
        total += recs.len();
    }
    println!("TOTAL_LEGACY_RECORDS={total}");
    println!(
        "COUNT_KEYS={}",
        db.scan_prefix("count:")
            .filter_map(|r| r.ok())
            .count()
    );
    println!("P2_LOGS_TREE_EXISTS={}", db.open_tree("p2_logs").is_ok());
}
