#!/usr/bin/env bash
# 数据层事实核对：游客咨询的 shop_id 归属（只读实验，不改产品行为）
# 用法：unshare -n bash probe-visitor-shop.sh <server_dir> <out_dir>
set -u
SRV_DIR="$1"
OUT="$2"
BASE="127.0.0.1:8642"
TOKEN="sanguai-demo"
mkdir -p "$OUT"

T=$(mktemp -d /tmp/probe-shop.XXXXXX) || exit 90
cp "$SRV_DIR/sanguai-server" "$T/"
cp "$SRV_DIR"/lib*.so "$T/"
cd "$T" || exit 91
ip link set lo up

api() { # method path [json]
  local m="$1" p="$2" body="${3:-}"
  if [ -n "$body" ]; then
    curl -sS -X "$m" "$BASE$p" -H "X-App-Token: $TOKEN" -H 'Content-Type: application/json' -d "$body"
  else
    curl -sS -X "$m" "$BASE$p" -H "X-App-Token: $TOKEN"
  fi
}

./sanguai-server --headless >"$OUT/server.log" 2>&1 &
PID=$!
for _ in $(seq 1 100); do api GET /api/ping >/dev/null 2>&1 && break; sleep 0.2; done

echo "## P1 游客会话提问（visitor + device，无 shop_id，与 visitor/src/main.rs:243 同形）"
CHAT=$(api POST /api/chat '{"context":"visitor","monster":"dujiao","message":"游客问：胡柚多少钱一箱","device_id":"dev-probe-visitor-0001","device_name":"游客设备 0001","session_id":null}')
echo "$CHAT"
SID=$(echo "$CHAT" | jq -r '.session_id')

echo; echo "## P2 该游客会话详情（GET /api/sessions 过滤）"
api GET "/api/sessions?device_id=dev-probe-visitor-0001"

echo; echo "## P3 咨询记录里的 context/shop_id/device/session"
api GET "/api/logs/query?device_id=dev-probe-visitor-0001" | jq -c '[.[] | {context,shop_id,device_id,session_id,day}]'

echo; echo "## P4 店铺维度统计（商户端默认口径）"
echo -n "stats?shop_id=techang: "; api GET "/api/stats/today?shop_id=techang" | jq -c '{total,shop_total}'
echo -n "aggregate?shop_id=techang: "; api GET "/api/report/aggregate?days=7&shop_id=techang" | jq -c '{total,shops}'
echo -n "aggregate 全店铺: "; api GET "/api/report/aggregate?days=7" | jq -c '{total,shops}'

echo; echo "## P5 对照：商户端同会话路径提问（shop 上下文带 techang）"
api POST /api/chat '{"context":"shop","shop_id":"techang","monster":"baibu","message":"商户问：胡柚多少钱一箱","device_id":"dev-probe-merchant-0001","device_name":"商户设备 0001","session_id":null}' | jq -c '{session_id,topic}'
echo -n "stats?shop_id=techang（新增后）: "; api GET "/api/stats/today?shop_id=techang" | jq -c '{total,shop_total}'

echo; echo "## P6 切小妖（同 device + channel + day，换 monster）"
S1=$(api POST /api/chat '{"context":"visitor","monster":"dujiao","message":"衢州三怪是哪三小妖","device_id":"dev-probe-switch-0001","device_name":"游客设备 sw01","session_id":null}' | jq -r '.session_id')
S2=$(api POST /api/chat '{"context":"visitor","monster":"baibu","message":"白布小妖是什么来头","device_id":"dev-probe-switch-0001","device_name":"游客设备 sw01","session_id":null}' | jq -r '.session_id')
echo "dujiao session_id=$S1"
echo "baibu  session_id=$S2"
echo -n "会话记录: "; api GET "/api/sessions?device_id=dev-probe-switch-0001" | jq -c '[.[] | {id,monster,turn_count,shop_id,day}]'

echo; echo "## P7 说明：服务端 /api/chat 对 visitor 请求的 shop_id 不做白名单，原样入库；缺绑定是游客端未发送"
api POST /api/chat '{"context":"visitor","shop_id":"techang","monster":"baibu","message":"游客问：特产店怎么走","device_id":"dev-probe-visitor-0002","device_name":"游客设备 0002","session_id":null}' | jq -c '{session_id,topic}'
echo -n "该条的库内记录: "; api GET "/api/logs/query?device_id=dev-probe-visitor-0002" | jq -c '[.[] | {context,shop_id,monster,session_id}]'
echo -n "aggregate 全店铺（含 techang 游客桶）: "; api GET "/api/report/aggregate?days=7" | jq -c '{shops}'

# 优雅停机（本脚本不带 sleep，直接 SIGTERM）
kill "$PID" 2>/dev/null
for _ in $(seq 1 150); do kill -0 "$PID" 2>/dev/null || break; sleep 0.1; done
echo; echo "## server.log"; cat "$OUT/server.log"
cd /
rm -rf "$T"
echo; echo "probe done"
