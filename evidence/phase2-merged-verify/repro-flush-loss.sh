#!/usr/bin/env bash
# 复现性小实验：服务端没有优雅停机；sled 默认约 500ms 异步 flush。
# 写入一条咨询后「立刻」SIGTERM，重启读库，检查这条咨询是否还在。
# 目的：解释第一次完整 E2E 幂等场景为什么出现假阴性（不是迁移逻辑 bug）。
# 在隔离副本上跑，不碰任何已归档的 E2E 库；同样要求 unshare -n。
#
# 用法：unshare -n bash repro-flush-loss.sh <run_dir> <mvt> <out_dir>
set -u
RUN_DIR="$1"
MVT="$2"
OUT_DIR="$3"
BASE="127.0.0.1:8642"
TOKEN="sanguai-demo"

mkdir -p "$OUT_DIR"
T=$(mktemp -d /tmp/flush-loss.XXXXXX) || exit 90
mkdir -p "$T/server"
cp "$RUN_DIR/server/sanguai-server" "$T/server/"
cp "$RUN_DIR/server"/lib*.so "$T/server/"
cp -a "$RUN_DIR/seedgen/db-p1" "$T/server/sanguai_db"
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

stop_now() {
  kill "$PID" 2>/dev/null
  for _ in $(seq 1 50); do kill -0 "$PID" 2>/dev/null || break; sleep 0.05; done
  kill -9 "$PID" 2>/dev/null
}

start 17a-server-first.log || exit 92
# chat-growth 会 POST 一条咨询，随后只做读取，结束即代表刚写完。
"$MVT" http "$BASE" "$TOKEN" chat-growth >"$OUT_DIR/17b-chat-before-kill.json" 2>&1
echo "chat exit=$? $(cat "$OUT_DIR/17b-chat-before-kill.json")"
# 立刻杀，不等 flush。
stop_now
"$MVT" readmeta "$T/server/sanguai_db" >"$OUT_DIR/17c-readmeta-after-kill.json" 2>&1
echo "readmeta after kill: $(cat "$OUT_DIR/17c-readmeta-after-kill.json")"

start 17d-server-second.log || exit 92
"$MVT" http "$BASE" "$TOKEN" read-state >"$OUT_DIR/17e-state-after-restart.json" 2>&1
echo "state after restart: $(cat "$OUT_DIR/17e-state-after-restart.json")"
sleep 2
stop_now

cd /
rm -rf "$T"
echo "flush-loss repro done"
