#!/usr/bin/env bash
# 阶段 2 合并后复核 · 端到端重跑（必须在 unshare -n 里执行）
#
# 设计：
# - 服务端和客户端在同一个空网络命名空间：只有 loopback，别路进程（0.0.0.0:8642）不可见；
# - 服务端 DB 路径是「exe 同目录/sanguai_db」，所以 run 目录里放 server+dylibs+sanguai_db；
# - 每个场景一行 JSON 落盘，原始输出直接留档（不加工）。
#
# 用法：unshare -n bash run-e2e.sh <run_dir> <mvt> <out_dir>
set -u
RUN_DIR="$1"
MVT="$2"
OUT_DIR="$3"
BASE="127.0.0.1:8642"
TOKEN="sanguai-demo"

mkdir -p "$OUT_DIR"
# 新建网络命名空间里 lo 默认是 DOWN，必须先拉起，否则 127.0.0.1 也不通。
ip link set lo up
ip -brief addr show lo | tee "$OUT_DIR/19-netns-lo.txt"
cd "$RUN_DIR" || exit 90

start_server() {
  ./sanguai-server --headless >"$OUT_DIR/server-$1.log" 2>&1 &
  echo $! >"$OUT_DIR/server-$1.pid"
  for _ in $(seq 1 100); do
    if "$MVT" http "$BASE" "$TOKEN" ping >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done
  echo "server failed to start, log:" >&2
  cat "$OUT_DIR/server-$1.log" >&2
  return 91
}

stop_server() {
  local pid
  # sled 默认每 500ms 异步 flush 一次；先等 2s 再发 SIGTERM，
  # 否则刚写入的记录还没落盘就被杀，重启读库会看不到（不是幂等性问题）。
  sleep 2
  pid=$(cat "$OUT_DIR/server-$1.pid")
  kill "$pid" 2>/dev/null
  for _ in $(seq 1 50); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.1
  done
  kill -9 "$pid" 2>/dev/null
}

scenario() {
  local name="$1"
  "$MVT" http "$BASE" "$TOKEN" "$name" >"$OUT_DIR/$2.json" 2>&1
  local code=$?
  echo "exit=$code $(cat "$OUT_DIR/$2.json")"
  return "$code"
}

fail=0
start_server first || exit 91
echo "== netns view =="; cat /proc/net/dev | grep -E "lo|eth" || true

scenario baseline 20-baseline || fail=1
scenario chat-growth 21-chat-growth || fail=1
scenario shops 22-shops || fail=1
scenario window 23-window || fail=1
scenario topic 24-topic || fail=1
scenario session-path 25-session-path || fail=1
scenario read-state 26-read-state-before-restart || fail=1
stop_server first
echo "-- server 1 stopped --"
"$MVT" readmeta "$RUN_DIR/sanguai_db" >"$OUT_DIR/27-db-meta-before-restart.json" 2>&1

start_server second || exit 91
scenario idempotent 28-idempotent-http || fail=1
stop_server second
echo "-- server 2 stopped --"
"$MVT" readmeta "$RUN_DIR/sanguai_db" >"$OUT_DIR/29-db-meta-after-restart.json" 2>&1

echo "== db meta before restart =="; cat "$OUT_DIR/27-db-meta-before-restart.json"
echo "== db meta after restart  =="; cat "$OUT_DIR/29-db-meta-after-restart.json"

A=$(cat "$OUT_DIR/27-db-meta-before-restart.json")
Bb=$(cat "$OUT_DIR/29-db-meta-after-restart.json")
sub() { echo "$1" | grep -o "\"$2\":[^,}]*" | head -1 | sed "s/^\"$2\"://"; }
ok=1
[ "$(sub "$A" migrated_at_ms)" = "$(sub "$Bb" migrated_at_ms)" ] || ok=0
[ "$(sub "$A" p2_logs)" = "$(sub "$Bb" p2_logs)" ] || ok=0
[ "$(sub "$A" p2_count_keys)" = "$(sub "$Bb" p2_count_keys)" ] || ok=0
[ "$(sub "$A" legacy_chatlog_keys)" = "$(sub "$Bb" legacy_chatlog_keys)" ] || ok=0
[ "$(sub "$A" server_id)" = "$(sub "$Bb" server_id)" ] || ok=0
tf() { [ "$1" = 1 ] && echo true || echo false; }
echo "{\"scenario\":\"idempotent-meta\",\"pass\":$(tf "$ok"),\"checks\":[{\"check\":\"migrated_at_ms_unchanged\",\"ok\":$(tf "$([ "$(sub "$A" migrated_at_ms)" = "$(sub "$Bb" migrated_at_ms)" ] && echo 1 || echo 0)")},{\"check\":\"p2_logs_unchanged\",\"ok\":$(tf "$([ "$(sub "$A" p2_logs)" = "$(sub "$Bb" p2_logs)" ] && echo 1 || echo 0)")},{\"check\":\"p2_count_unchanged\",\"ok\":$(tf "$([ "$(sub "$A" p2_count_keys)" = "$(sub "$Bb" p2_count_keys)" ] && echo 1 || echo 0)")},{\"check\":\"legacy_keys_untouched\",\"ok\":$(tf "$([ "$(sub "$A" legacy_chatlog_keys)" = "$(sub "$Bb" legacy_chatlog_keys)" ] && echo 1 || echo 0)")},{\"check\":\"server_id_stable\",\"ok\":$(tf "$([ "$(sub "$A" server_id)" = "$(sub "$Bb" server_id)" ] && echo 1 || echo 0)")}],\"migrated_at_ms_before\":$(sub "$A" migrated_at_ms),\"migrated_at_ms_after\":$(sub "$Bb" migrated_at_ms)}" | tee "$OUT_DIR/2a-idempotent-meta.json"
[ "$ok" = 1 ] || fail=1

echo "OVERALL_FAIL=$fail"
exit "$fail"
