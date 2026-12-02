#!/usr/bin/env bash
# 真实库副本内容核对：只读复制 runtime/run/sanguai_db，在 unshare -n 里起合并后 server，
# 用全时间窗查 /api/logs/query 与 /api/report/aggregate，确认迁移出的 13 条真实记录
# 实际落在哪一天（真实库 chatlog 键是 2026-12-02，而复核当天是 12-03）。
# 原库只读；跑完删临时目录。
#
# 用法：unshare -n bash inspect-real-copy-dates.sh <run_dir> <live_db_dir> <mvt> <out_dir>
set -u
RUN_DIR="$1"
LIVE_DB="$2"
MVT="$3"
OUT_DIR="$4"
BASE="127.0.0.1:8642"
TOKEN="sanguai-demo"
ALL_FROM=0
ALL_TO=9999999999999

mkdir -p "$OUT_DIR"
T=$(mktemp -d /tmp/realdates.XXXXXX) || exit 90
mkdir -p "$T/server"
cp -a "$RUN_DIR/server/sanguai-server" "$RUN_DIR/server"/lib*.so "$T/server/"
cp -a "$LIVE_DB" "$T/server/sanguai_db"
cd "$T/server" || exit 91
ip link set lo up

./sanguai-server --headless >"$OUT_DIR/18l-server.log" 2>&1 &
PID=$!
for _ in $(seq 1 100); do
  curl -s -o /dev/null "http://$BASE/api/ping" && break
  sleep 0.2
done

H=(-H "X-App-Token: $TOKEN")
curl -s "${H[@]}" "http://$BASE/api/logs/query?limit=5000&from_ms=$ALL_FROM&to_ms=$ALL_TO" \
  -o "$OUT_DIR/18i-real-logs-all.json"
curl -s "${H[@]}" "http://$BASE/api/report/aggregate?from_ms=$ALL_FROM&to_ms=$ALL_TO" \
  -o "$OUT_DIR/18j-real-agg-all.json"
curl -s "${H[@]}" "http://$BASE/api/logs/today" -o "$OUT_DIR/18k-real-logs-today.json"

echo "== logs/query all window: count and per-day histogram =="
jq -r 'length' "$OUT_DIR/18i-real-logs-all.json"
jq -r 'group_by(.day)[] | "\(.[0].day) \(length)"' "$OUT_DIR/18i-real-logs-all.json"
echo "== ids =="
jq -r '.[].id' "$OUT_DIR/18i-real-logs-all.json" | sort | head -20
echo "== first record =="
jq -c '.[0]' "$OUT_DIR/18i-real-logs-all.json"
echo "== aggregate all window: total/daily/by_monster =="
jq -c '{total,daily,by_monster}' "$OUT_DIR/18j-real-agg-all.json"
echo "== logs/today count (today is 12-03) =="
jq -r 'length' "$OUT_DIR/18k-real-logs-today.json"

sleep 2
kill "$PID" 2>/dev/null
for _ in $(seq 1 50); do kill -0 "$PID" 2>/dev/null || break; sleep 0.1; done
kill -9 "$PID" 2>/dev/null
cd /
rm -rf "$T"
echo "real db sha after inspect (must be unchanged): $(sha256sum "$LIVE_DB/db" | cut -d' ' -f1)"
