#!/usr/bin/env bash
# 优雅停机修复 · 同一个停服丢写复现（改自 evidence/phase2-merged-verify/repro-flush-loss.sh）
#
# 与旧脚本的唯一区别：写入后「立刻」SIGTERM，不再 sleep 2；
# 停服后先 readmeta（两进程都退出后才读，保持不变），再重启做逐条核对。
#
# 用法：unshare -n bash run-flush-repro.sh <label> <run_dir> <mvt> <out_dir> <expect_log_count>
#   label: before | after （只影响输出文件名/期望说明）
#   run_dir: 含 server/sanguai-server + server/lib*.so + server/sanguai_db（预置库 db-p1 的拷贝）
#   expect_log_count: 停服前写入 n 条后库内应有条数（预置 3 + n）
set -u
LABEL="$1"
RUN_DIR="$2"
MVT="$3"
OUT_DIR="$4"
EXPECT_COUNT="$5"
BASE="127.0.0.1:8642"
TOKEN="sanguai-demo"

mkdir -p "$OUT_DIR"
T=$(mktemp -d /tmp/flush-repro.XXXXXX) || exit 90
mkdir -p "$T/server"
cp "$RUN_DIR/server/sanguai-server" "$T/server/"
cp "$RUN_DIR/server"/lib*.so "$T/server/"
cp -a "$RUN_DIR/server/sanguai_db" "$T/server/sanguai_db"
cd "$T/server" || exit 91

ip link set lo up

start() {
  ./sanguai-server --headless >"$OUT_DIR/$LABEL-$1" 2>&1 &
  PID=$!
  for _ in $(seq 1 100); do
    "$MVT" http "$BASE" "$TOKEN" ping >/dev/null 2>&1 && return 0
    sleep 0.2
  done
  echo "server start failed: $LABEL-$1" >&2
  cat "$OUT_DIR/$LABEL-$1" >&2
  return 92
}

# SIGTERM（与生产停服一致），最多等 15s；超时才 SIGKILL，并如实记录是否走到 SIGKILL。
stop_graceful() {
  local t0 t1
  kill "$PID" 2>/dev/null
  t0=$(date +%s%3N)
  for _ in $(seq 1 150); do
    kill -0 "$PID" 2>/dev/null || { t1=$(date +%s%3N); echo "$((t1 - t0))" >"$OUT_DIR/$LABEL-stop-ms.txt"; return 0; }
    sleep 0.1
  done
  echo "TIMEOUT" >"$OUT_DIR/$LABEL-stop-ms.txt"
  kill -9 "$PID" 2>/dev/null
  return 93
}

start burst.log || exit 92
# 写入 N 条（默认 8），随后「立刻」SIGTERM —— 不等 sled 500ms 异步 flush。
EXPECT_FILE="$OUT_DIR/$LABEL-expect.json" \
  "$MVT" http "$BASE" "$TOKEN" write-burst >"$OUT_DIR/$LABEL-1-write-burst.json" 2>&1
echo "write-burst exit=$? $(cat "$OUT_DIR/$LABEL-1-write-burst.json")"
stop_graceful || exit 93
echo "stop elapsed ms: $(cat "$OUT_DIR/$LABEL-stop-ms.txt")"
"$MVT" readmeta "$T/server/sanguai_db" >"$OUT_DIR/$LABEL-2-readmeta-after-kill.json" 2>&1
echo "readmeta after kill: $(cat "$OUT_DIR/$LABEL-2-readmeta-after-kill.json")"

start restart.log || exit 92
EXPECT_FILE="$OUT_DIR/$LABEL-1-write-burst.json" EXPECTED_COUNT="$EXPECT_COUNT" \
  "$MVT" http "$BASE" "$TOKEN" verify-after-restart >"$OUT_DIR/$LABEL-3-verify-after-restart.json" 2>&1
VRC=$?
echo "verify-after-restart exit=$VRC $(cat "$OUT_DIR/$LABEL-3-verify-after-restart.json")"
stop_graceful || true

cd /
rm -rf "$T"
echo "$LABEL repro done verdict=$( [ "$VRC" = 0 ] && echo ALL_PRESENT || echo LOST_RECORDS )"
exit "$VRC"
