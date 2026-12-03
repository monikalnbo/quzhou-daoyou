#!/bin/bash
# 阶段2 终版 6 条端到端场景（构造数据，全新空库），在 unshare -n 内运行。
set -u
R=/root/db-final-verify-e2e
E=/root/db-final-verify-evidence/e2e
SITE=/root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/db-final-verify-delivery/RUN
H='X-App-Token: sanguai-demo'; B=http://127.0.0.1:8642
FAIL=0
step(){ echo; echo "===== $* ====="; }
val(){ python3 -I -c "import json,sys;d=json.load(sys.stdin);print($1)"; }
expect(){ # name actual expected
  if [ "$2" = "$3" ]; then echo "OK   $1 = $2"; else echo "FAIL $1 actual=$2 expected=$3"; FAIL=$((FAIL+1)); fi
}
cd "$R" || exit 1
rm -rf "$R/sanguai_db"
mkdir -p "$E"
echo "BIN=$(sha256sum "$R/sanguai-server" | cut -d' ' -f1)"
echo "DB_BEFORE_EXISTS=$([ -e "$R/sanguai_db/db" ] && echo yes || echo no)"
./sanguai-server --headless > "$R/server.log" 2>&1 & PID=$!
for i in $(seq 1 40); do curl -s -m 1 -H "$H" "$B/api/ping" >/dev/null 2>&1 && break; sleep 0.5; done
echo "ping=$(curl -s -H "$H" "$B/api/ping")  pid=$PID"
echo "NETNS_CHECK=$(ip -brief addr | tr -s ' ' | tr '\n' ' ')"

TODAY_START=$(date -d 'today 00:00:00' +%s%3N); DAY=$(date +%F)
echo "DAY=$DAY TODAY_START=$TODAY_START"

step "S1 咨询增长（阶段1兼容路径，不带 device/session）"
curl -s -H "$H" "$B/api/stats/today" | tee "$E/s1-stats-before.json"; echo
P1=$(curl -s -H "$H" -H 'Content-Type: application/json' -d '{"context":"visitor","monster":"dujiao","message":"江郎山门票多少钱"}' "$B/api/chat")
echo "$P1" | tee "$E/s1-chat1.json"; echo
P2=$(curl -s -H "$H" -H 'Content-Type: application/json' -d '{"context":"visitor","monster":"baibu","message":"廿八都古镇怎么走"}' "$B/api/chat")
echo "$P2" | tee "$E/s1-chat2.json"; echo
curl -s -H "$H" "$B/api/stats/today" | tee "$E/s1-stats-after.json"; echo
TOT_A=$(val "d['total']" < "$E/s1-stats-after.json")
expect "S1 stats.total(全站,2 次提问)" "$TOT_A" "2"
expect "S1 chat1.session_id" "$(echo "$P1" | val "d['session_id']")" "None"
expect "S1 chat2.session_id" "$(echo "$P2" | val "d['session_id']")" "None"
expect "S1 chat1.topic" "$(echo "$P1" | val "d['topic']")" "ticket"
expect "S1 chat2.topic" "$(echo "$P2" | val "d['topic']")" "route"

step "S2 按店铺（含未绑定 shop_id:null）+ S6 店铺拆分"
S_TC=$(curl -s -H "$H" -H 'Content-Type: application/json' -d '{"context":"shop","shop_id":"techang","monster":"dujiao","message":"你们的胡柚怎么卖？"}' "$B/api/chat")
echo "$S_TC" | tee "$E/s2-chat-techang.json"; echo
S_MS=$(curl -s -H "$H" -H 'Content-Type: application/json' -d '{"context":"shop","shop_id":"minsu","monster":"dujiao","message":"民宿能不能带宠物"}' "$B/api/chat")
echo "$S_MS" | tee "$E/s2-chat-minsu.json"; echo
S_MS2=$(curl -s -H "$H" -H 'Content-Type: application/json' -d '{"context":"shop","shop_id":"minsu","monster":"dujiao","message":"加床多少钱"}' "$B/api/chat")
echo "$S_MS2" | tee "$E/s2-chat-minsu2.json"; echo
curl -s -H "$H" "$B/api/stats/today?shop_id=techang" | tee "$E/s2-stats-techang.json"; echo
curl -s -H "$H" "$B/api/stats/today?shop_id=minsu" | tee "$E/s2-stats-minsu.json"; echo
curl -s -H "$H" "$B/api/stats/today" | tee "$E/s2-stats-noshop.json"; echo
curl -s -H "$H" "$B/api/report/aggregate?days=7" | tee "$E/s2-agg-all.json" | python3 -I -c "import json,sys;d=json.load(sys.stdin);print('aggregate(days=7): total=%s shops=%s'%(d['total'],[(s['shop_id'],s['total']) for s in d['shops']]))"
for id in techang minsu; do
  curl -s -H "$H" "$B/api/report/aggregate?days=7&shop_id=$id" > "$E/s2-agg-$id.json"
  echo "aggregate(shop_id=$id): $(python3 -I -c "import json;d=json.load(open('$E/s2-agg-$id.json'));print('total=%s by_monster=%s'%(d['total'],[(m['monster'],m['count']) for m in d['by_monster']]))")"
done
AGG_SHOPS=$(val "[(s['shop_id'],s['total']) for s in d['shops']]" < "$E/s2-agg-all.json")
expect "S2/S6 aggregate.shops(全站拆分)" "$AGG_SHOPS" "[(None, 2), ('minsu', 2), ('techang', 1)]"
expect "S2 stats(shop=techang).total(全站口径)" "$(val "d['total']" < "$E/s2-stats-techang.json")" "5"
expect "S2 stats(shop=techang).shop_total" "$(val "d['shop_total']" < "$E/s2-stats-techang.json")" "1"
expect "S2 stats(shop=techang).by_monster(店铺小妖 baibu)" "$(val "[(m['monster'],m['count']) for m in d['by_monster']]" < "$E/s2-stats-techang.json")" "[('dujiao', 0), ('baibu', 1), ('yaguai', 0)]"
expect "S2 stats(shop=minsu).shop_total" "$(val "d['shop_total']" < "$E/s2-stats-minsu.json")" "2"
expect "S2 stats(shop=minsu).by_monster" "$(val "[(m['monster'],m['count']) for m in d['by_monster']]" < "$E/s2-stats-minsu.json")" "[('dujiao', 0), ('baibu', 0), ('yaguai', 2)]"
expect "S2 stats 无 shop_id 时 shop_total" "$(val "d['shop_total']" < "$E/s2-stats-noshop.json")" "None"
MISS=$(curl -s -o "$E/s2-shop-missing.txt" -w '%{http_code}' -H "$H" -H 'Content-Type: application/json' -d '{"context":"shop","shop_id":"no-such-shop","monster":"dujiao","message":"在吗"}' "$B/api/chat")
echo "shop 不存在 HTTP=$MISS body=$(cat "$E/s2-shop-missing.txt")"
expect "S2 店铺不存在 HTTP 状态" "$MISS" "404"

step "S3 按时间窗（今天 vs 2020 空窗）"
NOW=$(date +%s%3N)
echo "NOW(写入后取样)=$NOW"
curl -s -H "$H" "$B/api/report/aggregate?from_ms=$TODAY_START&to_ms=$NOW" | tee "$E/s3-agg-window-today.json" | python3 -I -c "import json,sys;d=json.load(sys.stdin);print('window today: total=%s daily=%s'%(d['total'],d['daily']))"
curl -s -H "$H" "$B/api/report/aggregate?from_ms=1577836800000&to_ms=1577923199999" | tee "$E/s3-agg-window-2020.json" | python3 -I -c "import json,sys;d=json.load(sys.stdin);print('window 2020: total=%s shops=%s daily=%s'%(d['total'],d['shops'],d['daily']))"
expect "S3 今天窗口 total" "$(val "d['total']" < "$E/s3-agg-window-today.json")" "5"
expect "S3 2020 空窗 total" "$(val "d['total']" < "$E/s3-agg-window-2020.json")" "0"
expect "S3 2020 空窗 shops" "$(val "d['shops']" < "$E/s3-agg-window-2020.json")" "[]"
expect "S3 今日 daily" "$(val "d['daily']" < "$E/s3-agg-window-today.json")" "[{'day': '$DAY', 'total': 5}]"

step "S4 按提问主题与 heat"
curl -s -H "$H" "$B/api/report/aggregate?days=7" > "$E/s4-agg.json"
python3 -I -c "import json;d=json.load(open('$E/s4-agg.json'));print('topics:',[(t['topic'],t['asked'],round(t['heat'],4)) for t in d['topics']])"
for t in ticket route stay shopping; do
  curl -s -H "$H" "$B/api/logs/query?topic=$t&limit=50" > "$E/s4-logs-$t.json"
  echo "logs?topic=$t -> $(python3 -I -c "import json;d=json.load(open('$E/s4-logs-$t.json'));print(len(d),[(x['monster'],x['user']) for x in d])")"
done
expect "S4 topics.asked(ticket)" "$(val "next(t['asked'] for t in d['topics'] if t['topic']=='ticket')" < "$E/s4-agg.json")" "1"
expect "S4 topics.asked(route)" "$(val "next(t['asked'] for t in d['topics'] if t['topic']=='route')" < "$E/s4-agg.json")" "1"
expect "S4 topics.asked(stay)" "$(val "next(t['asked'] for t in d['topics'] if t['topic']=='stay')" < "$E/s4-agg.json")" "2"
expect "S4 topics.asked(shopping)" "$(val "next(t['asked'] for t in d['topics'] if t['topic']=='shopping')" < "$E/s4-agg.json")" "1"
expect "S4 heat(ticket)=1/2" "$(val "round(next(t['heat'] for t in d['topics'] if t['topic']=='ticket'),4)" < "$E/s4-agg.json")" "0.5"
expect "S4 heat(stay)=1.0" "$(val "round(next(t['heat'] for t in d['topics'] if t['topic']=='stay'),4)" < "$E/s4-agg.json")" "1.0"
expect "S4 topic 检索 ticket 条数" "$(python3 -I -c "import json;print(len(json.load(open('$E/s4-logs-ticket.json'))))")" "1"
expect "S4 topic 检索 stay 条数" "$(python3 -I -c "import json;print(len(json.load(open('$E/s4-logs-stay.json'))))")" "2"
expect "S4 topic 检索 shopping 条数" "$(python3 -I -c "import json;print(len(json.load(open('$E/s4-logs-shopping.json'))))")" "1"

step "S5 迁移幂等（重启后条数与 migrated_at_ms 不变）"
curl -s -H "$H" "$B/api/storage/info" | tee "$E/s5-storage-before.json"; echo
curl -s -H "$H" "$B/api/logs/today" > "$E/s5-logs-before.json"
echo "logs_before=$(python3 -I -c "import json;print(len(json.load(open('$E/s5-logs-before.json'))))")"
MC_BEFORE=$(val "d['migrated_at_ms']" < "$E/s5-storage-before.json")
LOGS_BEFORE=$(python3 -I -c "import json;print(len(json.load(open('$E/s5-logs-before.json'))))")
kill $PID 2>/dev/null; wait $PID 2>/dev/null; sleep 1
./sanguai-server --headless >> "$R/server.log" 2>&1 & PID2=$!
for i in $(seq 1 40); do curl -s -m 1 -H "$H" "$B/api/ping" >/dev/null 2>&1 && break; sleep 0.5; done
curl -s -H "$H" "$B/api/storage/info" | tee "$E/s5-storage-after.json"; echo
curl -s -H "$H" "$B/api/stats/today" | tee "$E/s5-stats-after.json"; echo
curl -s -H "$H" "$B/api/logs/today" > "$E/s5-logs-after.json"
echo "logs_after=$(python3 -I -c "import json;print(len(json.load(open('$E/s5-logs-after.json'))))")"
expect "S5 重启后 logs 条数" "$(python3 -I -c "import json;print(len(json.load(open('$E/s5-logs-after.json'))))")" "$LOGS_BEFORE"
expect "S5 重启后 migrated_at_ms" "$(val "d['migrated_at_ms']" < "$E/s5-storage-after.json")" "$MC_BEFORE"
expect "S5 重启后 schema version" "$(val "d['version']" < "$E/s5-storage-after.json")" "2"
expect "S5 重启后 stats.total" "$(val "d['total']" < "$E/s5-stats-after.json")" "5"
expect "S5 重启后 storage.logs" "$(val "d['logs']" < "$E/s5-storage-after.json")" "5"

echo
echo "===== 汇总 ====="
echo "DAY=$DAY"
echo "FAIL_COUNT=$FAIL"
if [ "$FAIL" -eq 0 ]; then echo "OVERALL_FAIL=False"; else echo "OVERALL_FAIL=True"; fi
kill $PID2 2>/dev/null; wait $PID2 2>/dev/null
sleep 1
ss -ltn | grep -q ':8642' && echo 'PORT_STILL_LISTENING' || echo 'port freed'
