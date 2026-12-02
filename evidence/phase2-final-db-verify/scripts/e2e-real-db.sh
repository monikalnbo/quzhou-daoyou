#!/bin/bash
# 阶段2 终版 · 真实库只读副本复验（unshare -n 内运行）
set -u
SRC=/root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/runtime/run/sanguai_db
R=/root/db-final-verify-real
E=/root/db-final-verify-evidence/real
H='X-App-Token: sanguai-demo'; B=http://127.0.0.1:8642
FAIL=0
val(){ python3 -I -c "import json,sys;d=json.load(sys.stdin);print($1)"; }
expect(){ if [ "$2" = "$3" ]; then echo "OK   $1 = $2"; else echo "FAIL $1 actual=$2 expected=$3"; FAIL=$((FAIL+1)); fi; }

echo "===== 只读副本与 sha256 ====="
echo "SRC_SHA_BEFORE=$(sha256sum "$SRC/db" | cut -d' ' -f1)"
echo "SRC_STAT_BEFORE=$(stat -c '%s %y' "$SRC/db")"
cd "$R" || exit 1
rm -rf sanguai_db; mkdir -p "$E"
cp -a "$SRC" ./sanguai_db
echo "COPY_SHA=$(sha256sum ./sanguai_db/db | cut -d' ' -f1)"
echo "SRC_SHA_AFTER_COPY=$(sha256sum "$SRC/db" | cut -d' ' -f1)"
echo "COPY_DIR=$(ls -la ./sanguai_db | tr '\n' ' ')"

./sanguai-server --headless > server-real.log 2>&1 & PID=$!
for i in $(seq 1 40); do curl -s -m 1 -H "$H" "$B/api/ping" >/dev/null 2>&1 && break; sleep 0.5; done
echo "ping=$(curl -s -H "$H" "$B/api/ping") pid=$PID"
echo "NETNS=$(ip -brief addr | tr -s ' ' | tr '\n' ' ')"

echo; echo "===== 迁移后（真实库副本，首次启动）====="
curl -s -H "$H" "$B/api/storage/info" | tee "$E/01-storage-migrated.json"; echo
curl -s -H "$H" "$B/api/stats/today" | tee "$E/02-stats-today.json"; echo
curl -s -H "$H" "$B/api/logs/today" > "$E/03-logs-today.json"
echo "logs_today=$(python3 -I -c "import json;print(len(json.load(open('$E/03-logs-today.json'))))")"
curl -s -H "$H" "$B/api/report/aggregate?days=7" | tee "$E/04-agg-7d.json" | python3 -I -c "import json,sys;d=json.load(sys.stdin);print('agg7d total=%s sessions=%s devices=%s by_monster=%s shops=%s'%(d['total'],d['sessions'],d['devices'],[(m['monster'],m['count']) for m in d['by_monster']],[(s['shop_id'],s['total']) for s in d['shops']]))"
curl -s -H "$H" "$B/api/report/aggregate?from_ms=1796140800000&to_ms=1796227199999" > "$E/04b-agg-legacy-day.json"
python3 -I -c "import json;d=json.load(open('$E/04b-agg-legacy-day.json'));print('agg legacy-day(2026-12-02): total=%s daily=%s'%(d['total'],d['daily']))"
curl -s -H "$H" "$B/api/report/aggregate?days=7&shop_id=techang" > "$E/05-agg-techang.json"
curl -s -H "$H" "$B/api/report/aggregate?days=7&shop_id=minsu" > "$E/06-agg-minsu.json"
python3 -I -c "import json;a=json.load(open('$E/05-agg-techang.json'));b=json.load(open('$E/06-agg-minsu.json'));print('agg techang total=',a['total'],[(m['monster'],m['count']) for m in a['by_monster']]);print('agg minsu total=',b['total'],[(m['monster'],m['count']) for m in b['by_monster']])"

MIG1=$(val "d['migrated_at_ms']" < "$E/01-storage-migrated.json")
LOGS1=$(val "d['logs']" < "$E/01-storage-migrated.json")
SESS1=$(val "d['sessions']" < "$E/01-storage-migrated.json")
DEV1=$(val "d['devices']" < "$E/01-storage-migrated.json")
SHOPS1=$(val "d['shop_identities']" < "$E/01-storage-migrated.json")
printf 'migrated_at_ms=%s logs=%s sessions=%s devices=%s shop_identities=%s\n' "$MIG1" "$LOGS1" "$SESS1" "$DEV1" "$SHOPS1"
expect "真实库迁移 logs 条数(旧 chatlog 13 条)" "$LOGS1" "13"
expect "真实库 by_monster 总数" "$(val "sum(m['count'] for m in d['by_monster'])" < "$E/04-agg-7d.json")" "13"
expect "真实库 by_monster 分布" "$(val "[(m['monster'],m['count']) for m in d['by_monster']]" < "$E/04-agg-7d.json")" "[('dujiao', 11), ('baibu', 1), ('yaguai', 1)]"
expect "真实库 shops 拆分" "$(val "[(s['shop_id'],s['total']) for s in d['shops']]" < "$E/04-agg-7d.json")" "[(None, 12), ('techang', 1)]"
expect "真实库 shop_identities(种子 2 店)" "$SHOPS1" "2"

echo; echo "===== 重启幂等 ====="
kill $PID 2>/dev/null; wait $PID 2>/dev/null; sleep 1
./sanguai-server --headless >> server-real.log 2>&1 & PID2=$!
for i in $(seq 1 40); do curl -s -m 1 -H "$H" "$B/api/ping" >/dev/null 2>&1 && break; sleep 0.5; done
curl -s -H "$H" "$B/api/storage/info" | tee "$E/07-storage-restart.json"; echo
curl -s -H "$H" "$B/api/stats/today" | tee "$E/08-stats-restart.json"; echo
curl -s -H "$H" "$B/api/logs/today" > "$E/09-logs-restart.json"
echo "logs_restart=$(python3 -I -c "import json;print(len(json.load(open('$E/09-logs-restart.json'))))")"
expect "重启后 migrated_at_ms 不变" "$(val "d['migrated_at_ms']" < "$E/07-storage-restart.json")" "$MIG1"
expect "重启后 logs 不变" "$(val "d['logs']" < "$E/07-storage-restart.json")" "$LOGS1"
expect "重启后 sessions 不变" "$(val "d['sessions']" < "$E/07-storage-restart.json")" "$SESS1"
expect "重启后 devices 不变" "$(val "d['devices']" < "$E/07-storage-restart.json")" "$DEV1"
expect "重启后 stats.total 不变" "$(val "d['total']" < "$E/08-stats-restart.json")" "$(val "d['total']" < "$E/02-stats-today.json")"
expect "真实库 2026-12-02 窗口 total" "$(val "d['total']" < "$E/04b-agg-legacy-day.json")" "13"
expect "真实库今日(2026-12-03) stats 为 0(旧数据不是今天)" "$(val "d['total']" < "$E/02-stats-today.json")" "0"
expect "重启后 logs_today 条数不变" "$(python3 -I -c "import json;print(len(json.load(open('$E/09-logs-restart.json'))))")" "$(python3 -I -c "import json;print(len(json.load(open('$E/03-logs-today.json'))))")"

kill $PID2 2>/dev/null; wait $PID2 2>/dev/null; sleep 1
ss -ltn | grep -q ':8642' && echo 'PORT_STILL_LISTENING' || echo 'port freed'

echo; echo "===== 原库 sha256 前后 ====="
echo "SRC_SHA_AFTER_ALL=$(sha256sum "$SRC/db" | cut -d' ' -f1)"
echo "SRC_STAT_AFTER_ALL=$(stat -c '%s %y' "$SRC/db")"
echo "COPY_SHA_AFTER_RUN=$(sha256sum "$R/sanguai_db/db" | cut -d' ' -f1)"
echo "FAIL_COUNT=$FAIL"
if [ "$FAIL" -eq 0 ]; then echo "OVERALL_FAIL=False"; else echo "OVERALL_FAIL=True"; fi
