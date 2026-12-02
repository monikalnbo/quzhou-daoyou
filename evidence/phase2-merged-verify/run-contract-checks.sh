#!/usr/bin/env bash
# 阶段 2 合并后复核 · 第三轮只读检查（必须在 unshare -n 里执行）
# 复用第二轮跑完的库（6 条记录），验证 query-limits 与 get_shop 契约行为。
# 不与第二轮的 6 条覆盖场景混在一起，需第三轮证据也单独留档。
set -u
RUN_DIR="$1"
MVT="$2"
OUT_DIR="$3"
BASE="127.0.0.1:8642"
TOKEN="sanguai-demo"

mkdir -p "$OUT_DIR"
ip link set lo up
cd "$RUN_DIR" || exit 90

./sanguai-server --headless >"$OUT_DIR/server-third.log" 2>&1 &
PID=$!
for _ in $(seq 1 100); do
  if "$MVT" http "$BASE" "$TOKEN" ping >/dev/null 2>&1; then break; fi
  sleep 0.2
done

fail=0
"$MVT" http "$BASE" "$TOKEN" stats-shop >"$OUT_DIR/31-stats-shop.json" 2>&1
c1=$?; [ "$c1" = 0 ] || fail=1
"$MVT" http "$BASE" "$TOKEN" shop-contract >"$OUT_DIR/31b-shop-contract.json" 2>&1
c2=$?; [ "$c2" = 0 ] || fail=1
"$MVT" http "$BASE" "$TOKEN" query-limits >"$OUT_DIR/32-query-limits.json" 2>&1
c3=$?; [ "$c3" = 0 ] || fail=1
echo "exit=$c1 stats-shop: $(cat "$OUT_DIR/31-stats-shop.json")"
echo "exit=$c2 shop-contract: $(cat "$OUT_DIR/31b-shop-contract.json")"
echo "exit=$c3 query-limits: $(cat "$OUT_DIR/32-query-limits.json")"

sleep 2
kill "$PID" 2>/dev/null
for _ in $(seq 1 50); do kill -0 "$PID" 2>/dev/null || break; sleep 0.1; done
kill -9 "$PID" 2>/dev/null
echo "OVERALL_FAIL=$fail"
exit "$fail"
