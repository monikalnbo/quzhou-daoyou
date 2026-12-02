#!/usr/bin/env bash
# 阶段 2 收口 · 六条端到端回归（必须在 unshare -n 里执行）
# 改自 evidence/phase2-merged-verify/run-e2e.sh：
#   - 停服不再 sleep 2 兜底：写入完立即 SIGTERM，最多等 15s 优雅退出；超时才 SIGKILL 并记 TIMEOUT。
#   - 固定六条场景：chat-growth / shops(按店铺) / window(时间窗) / topic(按主题) / migrate-idempotent / aggregate
#   - 迁移幂等：重启前后 readmeta 逐字段 + HTTP 视图对比；不等待任何 flush 周期。
#
# 用法：unshare -n bash run-e2e-6.sh <run_dir> <mvt> <out_dir>
set -u
RUN_DIR="$1"
MVT="$2"
OUT_DIR="$3"
BASE="127.0.0.1:8642"
TOKEN="sanguai-demo"

mkdir -p "$OUT_DIR"
ip link set lo up
ip -brief addr show lo | tee "$OUT_DIR/00-netns-lo.txt"
cd "$RUN_DIR" || exit 90

start_server() {
  ./sanguai-server --headless >"$OUT_DIR/server-$1.log" 2>&1 &
  echo $! >"$OUT_DIR/server-$1.pid"
  for _ in $(seq 1 100); do
    "$MVT" http "$BASE" "$TOKEN" ping >/dev/null 2>&1 && return 0
    sleep 0.2
  done
  echo "server failed to start:" >&2
  cat "$OUT_DIR/server-$1.log" >&2
  return 91
}

# 立刻 SIGTERM，等进程退出，记录耗时；若超时才 SIGKILL。
stop_server_now() {
  local pid t0 t1
  pid=$(cat "$OUT_DIR/server-$1.pid")
  t0=$(date +%s%3N)
  kill "$pid" 2>/dev/null
  for _ in $(seq 1 150); do
    if ! kill -0 "$pid" 2>/dev/null; then
      t1=$(date +%s%3N)
      echo "$((t1 - t0))" >"$OUT_DIR/stop-$1-ms.txt"
      echo "server $1 stopped in $((t1 - t0)) ms after SIGTERM"
      return 0
    fi
    sleep 0.1
  done
  echo "TIMEOUT" >"$OUT_DIR/stop-$1-ms.txt"
  echo "server $1 did NOT exit within 15s; SIGKILL" >&2
  kill -9 "$pid" 2>/dev/null
  return 93
}

scenario() {
  local name="$1"
  "$MVT" http "$BASE" "$TOKEN" "$name" >"$OUT_DIR/$2.json" 2>&1
  local code=$?
  echo "exit=$code $(cat "$OUT_DIR/$2.json")"
  return "$code"
}

FAILS=()
fail_count=0
fail() { FAILS+=("$1"); fail_count=$((fail_count + 1)); }

start_server first || exit 91
echo "== netns view =="; cat /proc/net/dev | grep -E "lo|eth" || true

scenario baseline 10-baseline || fail baseline
scenario chat-growth 11-chat-growth || fail chat-growth
scenario shops 12-shops || fail shops-by-shop
scenario window 13-window || fail window
scenario topic 14-topic || fail topic
scenario session-path 15-session-path || fail session-path
scenario read-state 16-read-state-before-restart || fail read-state
stop_server_now first
echo "-- server 1 stopped (no sleep) --"
"$MVT" readmeta "$RUN_DIR/sanguai_db" >"$OUT_DIR/17-db-meta-before-restart.json" 2>&1

start_server second || exit 91
scenario idempotent 18-idempotent-http || fail migrate-idempotent
scenario aggregate 19-aggregate || fail aggregate
stop_server_now second
echo "-- server 2 stopped (no sleep) --"
"$MVT" readmeta "$RUN_DIR/sanguai_db" >"$OUT_DIR/20-db-meta-after-restart.json" 2>&1

echo "== db meta before restart =="; cat "$OUT_DIR/17-db-meta-before-restart.json"
echo "== db meta after restart  =="; cat "$OUT_DIR/20-db-meta-after-restart.json"

A=$(cat "$OUT_DIR/17-db-meta-before-restart.json")
Bb=$(cat "$OUT_DIR/20-db-meta-after-restart.json")
sub() { echo "$1" | grep -o "\"$2\":[^,}]*" | head -1 | sed "s/^\"$2\"://"; }
ok=1
[ "$(sub "$A" migrated_at_ms)" = "$(sub "$Bb" migrated_at_ms)" ] || ok=0
[ "$(sub "$A" schema_version)" = "$(sub "$Bb" schema_version)" ] || ok=0
[ "$(sub "$A" p2_logs)" = "$(sub "$Bb" p2_logs)" ] || ok=0
[ "$(sub "$A" p2_count_keys)" = "$(sub "$Bb" p2_count_keys)" ] || ok=0
[ "$(sub "$A" p2_sessions)" = "$(sub "$Bb" p2_sessions)" ] || ok=0
[ "$(sub "$A" p2_devices)" = "$(sub "$Bb" p2_devices)" ] || ok=0
[ "$(sub "$A" legacy_chatlog_keys)" = "$(sub "$Bb" legacy_chatlog_keys)" ] || ok=0
[ "$(sub "$A" server_id)" = "$(sub "$Bb" server_id)" ] || ok=0
tf() { [ "$1" = 1 ] && echo true || echo false; }
if [ "$ok" != 1 ]; then fail migrate-idempotent-meta; fi
echo "{\"scenario\":\"migrate-idempotent-meta\",\"pass\":$(tf "$ok"),\"before\":$A,\"after\":$Bb}" | tee "$OUT_DIR/21-idempotent-meta.json"

echo "FAIL_COUNT=$fail_count"
if [ "$fail_count" -ne 0 ]; then
  printf 'FAILED: %s\n' "${FAILS[*]}"
  exit 1
fi
exit 0
