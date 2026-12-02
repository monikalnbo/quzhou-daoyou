#!/usr/bin/env bash
# 验证「切小妖=新会话」最小方案 A 的可行性：关闭当前会话后，旧 session_id 是否自愈为新会话
set -u
SRV_DIR="$1"; OUT="$2"; BASE="127.0.0.1:8642"; TOKEN="sanguai-demo"
mkdir -p "$OUT"; T=$(mktemp -d /tmp/probe-close.XXXXXX) || exit 90
cp "$SRV_DIR/sanguai-server" "$T/"; cp "$SRV_DIR"/lib*.so "$T/"; cd "$T" || exit 91
ip link set lo up
./sanguai-server --headless >"$OUT/server.log" 2>&1 & PID=$!
for _ in $(seq 1 100); do curl -s -H "X-App-Token: $TOKEN" "$BASE/api/ping" >/dev/null 2>&1 && break; sleep 0.2; done
api() { local m="$1" p="$2" b="${3:-}"; if [ -n "$b" ]; then curl -sS -X "$m" "$BASE$p" -H "X-App-Token: $TOKEN" -H 'Content-Type: application/json' -d "$b"; else curl -sS -X "$m" "$BASE$p" -H "X-App-Token: $TOKEN"; fi; }
CHAT1=$(api POST /api/chat '{"context":"visitor","monster":"dujiao","message":"衢州三怪是哪三小妖","device_id":"dev-probe-close-0001","device_name":"关闭实验设备","session_id":null}')
S1=$(echo "$CHAT1" | jq -r '.session_id')
echo "第1问 session_id=$S1"
echo -n "关闭会话 DELETE /api/sessions/$S1: "; api DELETE "/api/sessions/$S1" | jq -c '{id,closed,turn_count}'
CHAT2=$(api POST /api/chat "{\"context\":\"visitor\",\"monster\":\"dujiao\",\"message\":\"再问一句\",\"device_id\":\"dev-probe-close-0001\",\"device_name\":\"关闭实验设备\",\"session_id\":\"$S1\"}")
S2=$(echo "$CHAT2" | jq -r '.session_id')
echo "关闭后带旧 session_id 再问: session_id=$S2 （是否新会话：$( [ "$S1" != "$S2" ] && echo YES || echo NO )）"
echo -n "会话列表: "; api GET "/api/sessions?device_id=dev-probe-close-0001" | jq -c '[.[] | {id,closed,turn_count,monster}]'
kill "$PID" 2>/dev/null; for _ in $(seq 1 150); do kill -0 "$PID" 2>/dev/null || break; sleep 0.1; done
cd /; rm -rf "$T"; echo "probe done"
