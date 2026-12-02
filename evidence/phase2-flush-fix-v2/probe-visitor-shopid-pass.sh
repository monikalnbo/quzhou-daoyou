#!/usr/bin/env bash
# 验证：visitor 上下文即使显式传 shop_id，服务端 visitor 用例是否保留
set -u
SRV_DIR="$1"; OUT="$2"; BASE="127.0.0.1:8642"; TOKEN="sanguai-demo"
mkdir -p "$OUT"; T=$(mktemp -d /tmp/probe-shopid.XXXXXX) || exit 90
cp "$SRV_DIR/sanguai-server" "$T/"; cp "$SRV_DIR"/lib*.so "$T/"; cd "$T" || exit 91
ip link set lo up
./sanguai-server --headless >"$OUT/server.log" 2>&1 & PID=$!
for _ in $(seq 1 100); do curl -s -H "X-App-Token: $TOKEN" "$BASE/api/ping" >/dev/null 2>&1 && break; sleep 0.2; done
api() { local m="$1" p="$2" b="${3:-}"; if [ -n "$b" ]; then curl -sS -X "$m" "$BASE$p" -H "X-App-Token: $TOKEN" -H 'Content-Type: application/json' -d "$b"; else curl -sS -X "$m" "$BASE$p" -H "X-App-Token: $TOKEN"; fi; }
echo "## P7a visitor 请求带 shop_id=techang（无 session_id，设备新）"
api POST /api/chat '{"context":"visitor","shop_id":"techang","monster":"baibu","message":"特产店怎么走","device_id":"dev-probe-p7-0001","device_name":"P7设备","session_id":null}' | jq -c .
echo; echo "## P7b 同一设备再问一次（会话已存在，仍带 shop_id）"
api POST /api/chat '{"context":"visitor","shop_id":"techang","monster":"baibu","message":"胡柚怎么保存","device_id":"dev-probe-p7-0001","device_name":"P7设备","session_id":null}' | jq -c .
echo; echo "## P7c 该设备的会话（看 session.shop_id）"
api GET "/api/sessions?device_id=dev-probe-p7-0001" | jq -c '[.[] | {id,channel,shop_id,monster,turn_count}]'
echo; echo "## P7d 该设备的咨询记录（看 record.shop_id）"
api GET "/api/logs/query?device_id=dev-probe-p7-0001" | jq -c '[.[] | {context,shop_id,monster,session_id}]'
echo; echo "## P7e 店铺统计 / 聚合"
echo -n "stats?shop_id=techang: "; api GET "/api/stats/today?shop_id=techang" | jq -c '{total,shop_total}'
echo -n "aggregate?shop_id=techang: "; api GET "/api/report/aggregate?days=7&shop_id=techang" | jq -c '{total,shops}'
echo; echo "## P7f 对照：shop 上下文同设备（应进 techang 桶）"
api POST /api/chat '{"context":"shop","shop_id":"techang","monster":"baibu","message":"胡柚怎么保存","device_id":"dev-probe-p7-0002","device_name":"P7商户设备","session_id":null}' | jq -c '{session_id,topic}'
echo -n "stats?shop_id=techang: "; api GET "/api/stats/today?shop_id=techang" | jq -c '{total,shop_total}'
kill "$PID" 2>/dev/null; for _ in $(seq 1 150); do kill -0 "$PID" 2>/dev/null || break; sleep 0.1; done
cat "$OUT/server.log"; cd /; rm -rf "$T"; echo "probe done"
