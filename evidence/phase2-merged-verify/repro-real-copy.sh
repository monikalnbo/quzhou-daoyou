#!/usr/bin/env bash
# 真实库只读副本复核：把真实库（runtime/run/sanguai_db，sha 381c9fb2...）复制到临时目录，
# 在 unshare -n 里用「合并后代码」的 server 打开副本跑迁移，验证：
#   - 迁移出 3 条 legacy-2026-12-02-*（真实库里 chatlog 日期是 2026-12-02）；
#   - 重启后 migrated_at_ms / 记录数 / server_id 不变（幂等），副本库不重复计数。
# 原库只读：只 cp -a，不打开、不写入；跑完删除临时目录。
#
# 用法：unshare -n bash repro-real-copy.sh <run_dir> <live_db_dir> <mvt> <out_dir>
set -u
RUN_DIR="$1"
LIVE_DB="$2"
MVT="$3"
OUT_DIR="$4"
BASE="127.0.0.1:8642"
TOKEN="sanguai-demo"

mkdir -p "$OUT_DIR"
echo "real db sha before copy: $(sha256sum "$LIVE_DB/db" | cut -d' ' -f1)" \
  | tee "$OUT_DIR/18a-real-copy-source.txt"
sha256sum "$LIVE_DB/db" >>"$OUT_DIR/18a-real-copy-source.txt"

T=$(mktemp -d /tmp/realcopy.XXXXXX) || exit 90
mkdir -p "$T/server"
cp -a "$RUN_DIR/server/sanguai-server" "$RUN_DIR/server"/lib*.so "$T/server/"
cp -a "$LIVE_DB" "$T/server/sanguai_db"
echo "copied db sha (should equal source): $(sha256sum "$T/server/sanguai_db/db" | cut -d' ' -f1)" \
  | tee -a "$OUT_DIR/18a-real-copy-source.txt"
cd "$T/server" || exit 91

ip link set lo up

start() {
  ./sanguai-server --headless >"$OUT_DIR/$1" 2>&1 &
  PID=$!
  for _ in $(seq 1 100); do
    "$MVT" http "$BASE" "$TOKEN" ping >/dev/null 2>&1 && return 0
    sleep 0.2
  done
  echo "server start failed: $1" >&2
  cat "$OUT_DIR/$1" >&2
  return 92
}

stop() {
  sleep 2  # sled 异步 flush；服务端无优雅停机
  kill "$PID" 2>/dev/null
  for _ in $(seq 1 50); do kill -0 "$PID" 2>/dev/null || return 0; sleep 0.1; done
  kill -9 "$PID" 2>/dev/null
}

fail=0
start 18b-server-first.log || exit 92
"$MVT" http "$BASE" "$TOKEN" baseline >"$OUT_DIR/18c-real-baseline.json" 2>&1
c1=$?
echo "exit=$c1 real-baseline: $(cat "$OUT_DIR/18c-real-baseline.json")"
[ "$c1" = 0 ] || fail=1
stop
"$MVT" readmeta "$T/server/sanguai_db" >"$OUT_DIR/18d-real-meta-before-restart.json" 2>&1
echo "meta before restart: $(cat "$OUT_DIR/18d-real-meta-before-restart.json")"

start 18e-server-second.log || exit 92
"$MVT" http "$BASE" "$TOKEN" baseline >"$OUT_DIR/18f-real-baseline-after-restart.json" 2>&1
c2=$?
echo "exit=$c2 real-baseline-after-restart: $(cat "$OUT_DIR/18f-real-baseline-after-restart.json")"
[ "$c2" = 0 ] || fail=1
stop
"$MVT" readmeta "$T/server/sanguai_db" >"$OUT_DIR/18g-real-meta-after-restart.json" 2>&1
echo "meta after restart: $(cat "$OUT_DIR/18g-real-meta-after-restart.json")"

A=$(cat "$OUT_DIR/18d-real-meta-before-restart.json")
Bb=$(cat "$OUT_DIR/18g-real-meta-after-restart.json")
sub() { echo "$1" | grep -o "\"$2\":[^,}]*" | head -1 | sed "s/^\"$2\"://"; }
ok=1
[ "$(sub "$A" migrated_at_ms)" = "$(sub "$Bb" migrated_at_ms)" ] || ok=0
[ "$(sub "$A" p2_logs)" = "$(sub "$Bb" p2_logs)" ] || ok=0
[ "$(sub "$A" p2_count_keys)" = "$(sub "$Bb" p2_count_keys)" ] || ok=0
[ "$(sub "$A" legacy_chatlog_keys)" = "$(sub "$Bb" legacy_chatlog_keys)" ] || ok=0
[ "$(sub "$A" server_id)" = "$(sub "$Bb" server_id)" ] || ok=0
tf() { [ "$1" = 1 ] && echo true || echo false; }
echo "{\"scenario\":\"real-copy-idempotent-meta\",\"pass\":$(tf "$ok"),\"checks\":[{\"check\":\"migrated_at_ms_unchanged\",\"ok\":$(tf "$([ "$(sub "$A" migrated_at_ms)" = "$(sub "$Bb" migrated_at_ms)" ] && echo 1 || echo 0)")},{\"check\":\"p2_logs_unchanged\",\"ok\":$(tf "$([ "$(sub "$A" p2_logs)" = "$(sub "$Bb" p2_logs)" ] && echo 1 || echo 0)")},{\"check\":\"p2_count_unchanged\",\"ok\":$(tf "$([ "$(sub "$A" p2_count_keys)" = "$(sub "$Bb" p2_count_keys)" ] && echo 1 || echo 0)")},{\"check\":\"legacy_keys_untouched\",\"ok\":$(tf "$([ "$(sub "$A" legacy_chatlog_keys)" = "$(sub "$Bb" legacy_chatlog_keys)" ] && echo 1 || echo 0)")},{\"check\":\"server_id_stable\",\"ok\":$(tf "$([ "$(sub "$A" server_id)" = "$(sub "$Bb" server_id)" ] && echo 1 || echo 0)")}],\"migrated_at_ms\":$(sub "$A" migrated_at_ms)}" | tee "$OUT_DIR/18h-real-copy-idempotent-meta.json"
[ "$ok" = 1 ] || fail=1

echo "real db sha after run (source must be untouched): $(sha256sum "$LIVE_DB/db" | cut -d' ' -f1)" \
  | tee -a "$OUT_DIR/18a-real-copy-source.txt"

cd /
rm -rf "$T"
echo "OVERALL_FAIL=$fail"
exit "$fail"
