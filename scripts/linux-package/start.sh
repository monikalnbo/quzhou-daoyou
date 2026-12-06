#!/usr/bin/env bash
# 《三小妖上岗》Linux 启动脚本（打进发布包，解压后直接 ./start.sh）
#
#   ./start.sh                 后台 + 控制层一起起（默认端口 8642 / 8650）
#   ./start.sh server          只起 Rust 后台（无界面）
#   ./start.sh visitor         起游客端（需要图形环境）
#   ./start.sh merchant        起商家端（需要图形环境）
#   ./start.sh support         起客服端（需要图形环境）
#   ./start.sh --check         自检：验共享库、真起后台打 /healthz、控制层自检
#
# 退出码：0 = 成功；1 = 自检失败；3 = 端口被占（后台会打印中文提示）。
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$HERE" || { echo "进不去目录 $HERE"; exit 1; }

SANGUAI_PORT="${SANGUAI_PORT:-8642}"
CONTROL_PORT="${SANGUAI_CONTROL_PORT:-8650}"
CTRL_BIN="$HERE/control_layer/sanguai-control"
CTRL_PY="$HERE/control_layer/main.py"
# 运行数据目录：后台默认把 sled 库落在「可执行文件同目录/data」，而系统包安装后
# /usr/lib/sanguai 是 root 只读，普通用户一跑就 panic「本地数据库打开失败」。
# 规则：显式给了 SANXIAOYAO_DATA_DIR 就照用；包目录本身可写（绿色版解压）就用
# 包内 data/；只读（系统包）才落到 $XDG_DATA_HOME/sanguai 或 ~/.local/share/sanguai。
if [ -z "${SANXIAOYAO_DATA_DIR:-}" ]; then
  if [ -w "$HERE" ]; then
    SANXIAOYAO_DATA_DIR="$HERE/data"
  else
    SANXIAOYAO_DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/sanguai"
  fi
  export SANXIAOYAO_DATA_DIR
fi
mkdir -p "$SANXIAOYAO_DATA_DIR" 2>/dev/null || true
# 控制层配置：优先包内 config.json（绿色版重解压也留得住）；包目录只读时退到
# 上面那个可写数据目录，避免写着写着权限报错。
if [ -f "$HERE/control_layer/config.json" ]; then
  CTRL_CONFIG="$HERE/control_layer/config.json"
elif [ -w "$HERE/control_layer" ]; then
  CTRL_CONFIG="$HERE/control_layer/config.json"
else
  CTRL_CONFIG="$SANXIAOYAO_DATA_DIR/control_layer-config.json"
fi
export SANGUAI_PORT

say() { printf '%s\n' "$*"; }

die() {
  say "错误：$*"
  exit 1
}

run_binary() {
  # $1 = 子目录名，$2 = 可执行文件名
  local dir="$1" bin="$2"
  [ -x "$HERE/$dir/$bin" ] || die "找不到可执行文件：$dir/$bin（包不完整？请重新解压）"
  shift 2
  "$HERE/$dir/$bin" "$@"
}

control_run() {
  # 配置固定写在包内 control_layer/config.json，显式传 --config 双保险：
  # 控制层单文件版运行时会解压到 /tmp/_MEI*，不指定的话老版本会把配置写进临时目录，
  # 进程一退配置和 token 就没了。
  # 优先用打进包里的独立二进制（不要求用户装 Python）
  if [ -x "$CTRL_BIN" ]; then
    "$CTRL_BIN" --config "$CTRL_CONFIG" "$@"
  elif command -v python3 >/dev/null 2>&1; then
    python3 "$CTRL_PY" --config "$CTRL_CONFIG" "$@"
  else
    say "提示：这个包里的控制层二进制起不来，系统也没有 python3；聊天仍可用（Rust 后台自带本地兜底）。"
    return 127
  fi
}

missing_libs() {
  # 打印缺的共享库（空 = 都找得到）。不依赖 LD_LIBRARY_PATH：包里二进制
  # 靠 rpath $ORIGIN 找同目录 .so，拷到任何目录都该能起。
  local f
  for f in visitor/sanguai-visitor merchant/sanguai-merchant server/sanguai-server support/sanguai-support; do
    [ -f "$HERE/$f" ] || continue
    if ! ldd "$HERE/$f" 2>&1 | grep -q 'not found'; then
      continue
    fi
    say "  $f 缺："
    ldd "$HERE/$f" 2>&1 | grep 'not found' | sed 's/^/    /'
  done
}

do_check() {
  local rc=0
  say "==== 1/4 文件与共享库 ===="
  for d in visitor merchant server support; do
    case "$d" in
      visitor) b=sanguai-visitor ;;
      merchant) b=sanguai-merchant ;;
      server) b=sanguai-server ;;
      support) b=sanguai-support ;;
    esac
    if [ ! -x "$HERE/$d/$b" ]; then
      say "[X] 缺可执行文件：$d/$b"
      rc=1
    fi
  done
  local missing
  missing="$(missing_libs)"
  if [ -n "$missing" ]; then
    say "[X] 有二进制找不到共享库："
    printf '%s\n' "$missing"
    rc=1
  else
    say "[√] 四个可执行文件都没有缺失的共享库（未设置 LD_LIBRARY_PATH）"
  fi

  say "==== 2/4 控制层自检 ===="
  if control_run --selftest; then
    say "[√] 控制层自检通过"
  else
    say "[X] 控制层自检失败（脚本或依赖问题）"
    rc=1
  fi

  say "==== 3/4 真起后台并探活 ===="
  local port="${SANGUAI_CHECK_PORT:-}"
  if [ -z "$port" ]; then
    port="$((20000 + RANDOM % 20000))"
  fi
  local tmp
  tmp="$(mktemp -d)"
  (
    export SANGUAI_HEADLESS=1
    export SANGUAI_PORT="$port"
    # 自检一律用临时目录，不污染包目录，也不受包目录是否可写影响。
    export SANXIAOYAO_DATA_DIR="$tmp/data"
    export SANXIAOYAO_CONFIG_DIR="$tmp/config"
    export SANXIAOYAO_RECEIVED_EVENT_DIR="$tmp/received"
    export SANXIAOYAO_EVENT_DIR="$tmp/events"
    cd "$HERE/server" && exec "$HERE/server/sanguai-server" --headless
  ) >"$tmp/server.out" 2>&1 &
  local pid=$!
  local ready=0 i
  for i in $(seq 1 60); do
    if curl -fsS --max-time 1 "http://127.0.0.1:$port/healthz" >/dev/null 2>&1; then
      ready=1
      break
    fi
    sleep 0.5
  done
  if [ "$ready" -eq 1 ]; then
    say "[√] 后台在 127.0.0.1:$port 上起来了，/healthz 返回正常"
    local body
    body="$(curl -fsS --max-time 2 "http://127.0.0.1:$port/healthz" || true)"
    [ -n "$body" ] && say "    healthz: $body"
  else
    say "[X] 后台 30 秒内没起来（端口 $port），下面是它自己的输出："
    sed 's/^/    /' "$tmp/server.out" || true
    rc=1
  fi
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  rm -rf "$tmp"

  say "==== 4/4 结论 ===="
  if [ "$rc" -eq 0 ]; then
    say "PKG-CHECK OK：四个可执行文件、控制层、Rust 后台全部可用"
  else
    say "PKG-CHECK FAILED：上面标 [X] 的项需要处理"
  fi
  return "$rc"
}

case "${1:-run}" in
  --check|--selftest|check)
    do_check
    ;;
  server)
    say "启动 Rust 后台：127.0.0.1:$SANGUAI_PORT（无界面）"
    export SANGUAI_HEADLESS=1
    run_binary server sanguai-server --headless
    ;;
  visitor)
    run_binary visitor sanguai-visitor
    ;;
  merchant)
    run_binary merchant sanguai-merchant
    ;;
  support)
    run_binary support sanguai-support
    ;;
  run|start|"")
    say "启动 Rust 后台（127.0.0.1:$SANGUAI_PORT）和 Python 控制层（127.0.0.1:$CONTROL_PORT）"
    export SANGUAI_HEADLESS=1
    "$HERE/server/sanguai-server" --headless &
    srv=$!
    control_run &
    ctl=$!
    cleanup() {
      kill "$srv" "$ctl" 2>/dev/null || true
      wait "$srv" "$ctl" 2>/dev/null || true
    }
    trap cleanup INT TERM EXIT
    say "已启动。后台：http://127.0.0.1:$SANGUAI_PORT/healthz ；控制层：http://127.0.0.1:$CONTROL_PORT/healthz"
    say "按 Ctrl+C 退出。"
    wait "$srv"
    ;;
  -h|--help|help)
    sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
    ;;
  *)
    say "不认识的参数：$1"
    say "可用：./start.sh / server / visitor / merchant / support / --check"
    exit 64
    ;;
esac
