#!/usr/bin/env bash
# =============================================================================
# 《三小妖上岗》Linux 一键安装脚本
#
# 在**你自己的机器**上执行一条命令，它会：
#   1. 检查系统（x86_64 + glibc ≥ 2.35，即 Ubuntu 22.04+ / Debian 12+）；
#   2. 装系统依赖（编译/运行要的库、中文字体；需要 root 或 sudo）；
#   3. 拿到程序，二选一：
#        默认：装 Rust → 浅克隆仓库该版本 → 本机 cargo build --release → 摆发布目录
#        --prebuilt：直接下 GitHub Release 的官方预编译包（约 180MB），不编译
#   4. 四个程序（visitor / merchant / support / server）装进 /opt/sanxiaoyao/current，
#      启动器装进 /usr/local/bin（没有 sudo 的普通用户装 ~/.local/bin），另带 sanguai-check 自检、
#      sanguai-uninstall 卸载、sanguai 一键起后台+控制层；
#   5. 写安装记录，卸载靠它找回所有路径；
#   6. 按发布包标准真跑自检 start.sh --check（共享库、控制层、真起后台打 /healthz）。
#
# 复制粘贴就能用：
#   安装（本机编译，最稳，慢）：
#     curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash
#   安装（官方预编译包，不装 Rust 不编译，最快）：
#     curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- --prebuilt
#   只体检不改系统：
#     curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- --check
#   卸载（程序全删；聊天数据默认保留）：
#     curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- --uninstall
#   卸载并连数据一起删：
#     curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- --uninstall --purge
#
# 参数：
#   --version vX.Y.Z   指定版本（默认最新正式版 Release）
#   --prefix DIR       程序目录（默认 /opt/sanxiaoyao；纯普通用户默认 ~/.sanxiaoyao）
#   --bin-dir DIR      启动器目录（默认 /usr/local/bin；纯普通用户默认 ~/.local/bin）
#   --tmp-dir DIR      临时目录（默认 /tmp；预编译模式解压至少需要 700MB）
#   --work-dir DIR     源码/编译缓存目录（默认 ~/.cache/sanxiaoyao；源码编译约 5GB）
#   --data-dir DIR     聊天数据/配置目录（默认 /var/lib/sanxiaoyao；普通用户默认
#                      ~/.local/share/sanxiaoyao；一般不用改）
#   --no-deps          跳过系统依赖安装（自己已装好依赖时用）
#   --no-selftest      装完不跑自检（不推荐）
#   --purge            卸载时连聊天数据/配置一起删
#   -h, --help         看这份说明
#
# 约定：
#   * 编译只发生在**你这台机器**（本脚本）或 GitHub Actions；官方包里已编好，
#     --prebuilt 不装任何编译工具。
#   * 程序文件放系统目录，聊天数据/配置放用户可写目录，升级、重装不丢数据。
#   * 卸载只删脚本自己装的东西；数据默认保留，--purge 才删。
#
# 退出码：0 成功；1 失败；2 系统不支持；64 参数错误；124 编译超时。
# =============================================================================

set -uo pipefail

REPO_SLUG="monikalnbo/quzhou-daoyou"
REPO_URL="https://github.com/${REPO_SLUG}.git"
RAW_BASE="https://raw.githubusercontent.com/${REPO_SLUG}"
API_BASE="https://api.github.com/repos/${REPO_SLUG}"
PROG_NAME="三小妖上岗"

# 编译期 + 运行期系统依赖（与 packaging/linux/install-build.sh 同源，逐条写原因）。
BUILD_PKGS=(
  build-essential      # Rust 链接：gcc / ld
  pkg-config           # build.rs 找 x11 / wayland 的 .pc
  git                  # 浅克隆源码
  ca-certificates      # https 证书（git / curl）
  libx11-dev           # X11 窗口后端
  libxcb1-dev          # XCB 协议基础
  libxcb-render0-dev   # XCB Render（画字/图）
  libxcb-shape0-dev    # 无边框窗口
  libxcb-xfixes0-dev   # 指针修复扩展
  libxcursor-dev       # 鼠标光标
  libxrandr-dev        # 多显示器
  libxi-dev            # 触摸 / 输入设备
  libxkbcommon-dev     # 键盘布局
  libwayland-dev       # Wayland 后端
  libgl1-mesa-dev      # OpenGL
  libssl-dev           # 网络栈 SSL 头
  librime-dev          # 游客端内嵌中文引擎：头文件
  librime1             # 游客端内嵌中文引擎：运行期 librime.so.1
  patchelf             # 改写随包 .so 的 RUNPATH
  python3              # 控制层（纯标准库）+ 自检探活
  curl                 # 下载 / 探活
  fontconfig           # 字体查找
  fonts-noto-cjk       # 中文字体（不装界面是方块）
)

# ---------- 输出 -------------------------------------------------------------
if [ -t 1 ]; then
  C_RED=$'\033[1;31m'; C_GRN=$'\033[1;32m'; C_YEL=$'\033[1;33m'
  C_CYA=$'\033[1;36m'; C_END=$'\033[0m'
else
  C_RED=""; C_GRN=""; C_YEL=""; C_CYA=""; C_END=""
fi

say()  { printf '%s\n' "$*"; }
hr()   { say "------------------------------------------------------------------"; }
step() { say ""; say "${C_CYA}== $* ==${C_END}"; }
ok()   { say "${C_GRN}[√]${C_END} $*"; }
warn() { say "${C_YEL}[!]${C_END} $*"; }
die() {
  say ""
  say "${C_RED}[X] $1${C_END}"
  if [ "${2:-}" != "" ]; then
    say ""
    say "怎么办："
    printf '%s\n' "$2" | sed 's/^/  /'
  fi
  say ""
  exit "${3:-1}"
}

usage() {
  awk 'NR > 1 { if ($0 ~ /^#/) { sub(/^# ?/,""); print } else { exit } }' \
    "${BASH_SOURCE[0]:-$0}" 2>/dev/null || say "用法：见仓库根目录 install.sh 文件头。"
}

# ---------- 权限 -------------------------------------------------------------
EUID_NOW="$(id -u)"
SUDO=""
if [ "$EUID_NOW" -ne 0 ] && command -v sudo >/dev/null 2>&1; then
  SUDO="sudo"
fi
as_root() { if [ -n "$SUDO" ]; then "$SUDO" "$@"; else "$@"; fi; }
have_root() { [ "$EUID_NOW" -eq 0 ] || [ -n "$SUDO" ]; }

need_root_or_sudo() {
  have_root && return 0
  die "这个操作要 root 或 sudo，但当前用户两者都没有。" \
"二选一：
  1) 找管理员开 sudo 后重跑同一条命令；
  2) 不动系统目录，装到自己家目录（不需要任何特权）：
     curl -fsSL $RAW_BASE/main/install.sh | bash -s -- --prefix \$HOME/.sanxiaoyao --bin-dir \$HOME/.local/bin"
}

# ---------- 参数 -------------------------------------------------------------
MODE="install"
USE_PREBUILT=0
EXPLICIT_PREBUILT=0
PURGE=0
WANT_DEPS=1
WANT_SELFTEST=1
VERSION_ARG=""
PREFIX_ARG=""
BIN_ARG=""
TMP_ARG=""
WORK_ARG=""
DATA_ARG=""

if have_root; then
  DEFAULT_PREFIX="/opt/sanxiaoyao"
  DEFAULT_BIN="/usr/local/bin"
  DEFAULT_DATA="/var/lib/sanxiaoyao"
else
  DEFAULT_PREFIX="$HOME/.sanxiaoyao"
  DEFAULT_BIN="$HOME/.local/bin"
  DEFAULT_DATA="${XDG_DATA_HOME:-$HOME/.local/share}/sanxiaoyao"
fi

# 逐个取「带值参数」；不认识的参数直接报错，避免拼错后静默跑错模式。
i=1
while [ "$i" -le "$#" ]; do
  arg="${!i}"
  case "$arg" in
    -h|--help)      MODE="help" ;;
    --check)        MODE="check" ;;
    --uninstall)    MODE="uninstall" ;;
    --purge)        PURGE=1 ;;
    --prebuilt)     USE_PREBUILT=1; EXPLICIT_PREBUILT=1 ;;
    --source)       USE_PREBUILT=0; EXPLICIT_PREBUILT=1 ;;
    --no-deps)      WANT_DEPS=0 ;;
    --no-selftest)  WANT_SELFTEST=0 ;;
    --version=*)    VERSION_ARG="${arg#*=}" ;;
    --prefix=*)     PREFIX_ARG="${arg#*=}" ;;
    --bin-dir=*)    BIN_ARG="${arg#*=}" ;;
    --tmp-dir=*)    TMP_ARG="${arg#*=}" ;;
    --work-dir=*)   WORK_ARG="${arg#*=}" ;;
    --data-dir=*)   DATA_ARG="${arg#*=}" ;;
    --version|--prefix|--bin-dir|--tmp-dir|--work-dir|--data-dir)
      i=$((i + 1))
      [ "$i" -le "$#" ] || die "$arg 后面要跟一个值，例如 $arg v0.5.13。" "看 --help 的用法。" 64
      case "$arg" in
        --version)  VERSION_ARG="${!i}" ;;
        --prefix)   PREFIX_ARG="${!i}" ;;
        --bin-dir)  BIN_ARG="${!i}" ;;
        --tmp-dir)  TMP_ARG="${!i}" ;;
        --work-dir) WORK_ARG="${!i}" ;;
        --data-dir) DATA_ARG="${!i}" ;;
      esac ;;
    "") ;;
    *) die "不认识的参数：$arg" "可用参数见 --help。" 64 ;;
  esac
  i=$((i + 1))
done

PREFIX="${PREFIX_ARG:-$DEFAULT_PREFIX}"
BIN_DIR="${BIN_ARG:-$DEFAULT_BIN}"
DATA_ROOT="${DATA_ARG:-$DEFAULT_DATA}"
WORK_DIR="${WORK_ARG:-${XDG_CACHE_HOME:-$HOME/.cache}/sanxiaoyao}"
STATE_FILE="$PREFIX/.install-state"

# 这些值会进 rm -rf / 写进启动器，先挡掉危险路径。
validate_dir() {
  local p="$1" name="$2"
  case "$p" in
    ""|"/"|"/home"|"/usr"|"/usr/local"|"/opt"|"/etc"|"/root"|"/var"|"/var/lib"|"/tmp"|"."|"..")
      die "$name 路径不安全：'$p'" "换一个具体目录，例如 /opt/sanxiaoyao 或 ~/.sanxiaoyao。" 64 ;;
  esac
  case "$p" in /*) ;; *) die "$name 必须是绝对路径：'$p'" "例如 --prefix /opt/sanxiaoyao。" 64 ;; esac
  [ "${#p}" -ge 8 ] || die "$name 路径太短：'$p'" "换一个更具体的路径。" 64
}
validate_dir "$PREFIX" "--prefix"
validate_dir "$BIN_DIR" "--bin-dir"
validate_dir "$DATA_ROOT" "数据目录"
validate_dir "$WORK_DIR" "--work-dir"

case "$MODE" in help) usage; exit 0 ;; esac

# ---------- 系统检查 ---------------------------------------------------------
glibc_version() { ldd --version 2>/dev/null | sed -n '1p' | grep -oE '[0-9]+\.[0-9]+' | tail -n1; }

check_system() {
  step "第 0 步：检查系统"
  local arch; arch="$(uname -m)"
  case "$arch" in
    x86_64|amd64) ok "CPU：$arch（支持）" ;;
    *) die "CPU 是 $arch，目前只提供 x86_64（Intel/AMD 64 位）Linux 包。" \
"ARM（如苹果 M 系列虚拟机、ARM 服务器）没有现成验收过的包。
可以换 x86_64 机器运行；源码方式理论上可编 ARM，但不在支持范围。" 2 ;;
  esac

  if [ -r /etc/os-release ]; then . /etc/os-release; say "  系统：${PRETTY_NAME:-未知}"; fi

  local gv; gv="$(glibc_version)"
  if [ -z "$gv" ]; then
    warn "读不出 glibc 版本，跳过这项检查。"
  elif printf '2.35\n%s\n' "$gv" | sort -V -C; then
    ok "glibc $gv ≥ 2.35（Ubuntu 22.04+ / Debian 12+ 水平）"
  else
    die "glibc 只有 $gv，低于 2.35，程序会报 GLIBC_2.xx not found。" \
"这不是脚本能补的，得换系统：
  1) 换 Ubuntu 22.04+ / Debian 12+ 的机器（推荐）；
  2) 或升级当前系统（Ubuntu 20.04→22.04、Debian 11→12），升级前先备份。" 2
  fi

  command -v apt-get >/dev/null 2>&1 || die "没有 apt-get，本脚本只支持 Ubuntu/Debian 系。" \
"Fedora / CentOS / Arch 请手动编译或换 Ubuntu 22.04+/Debian 12+ 机器。" 2
  ok "包管理器：apt-get"
  command -v curl >/dev/null 2>&1 && ok "curl 已存在" || warn "curl 未安装（依赖安装会补上）"
  command -v python3 >/dev/null 2>&1 && ok "python3 已存在" || warn "python3 未安装（依赖安装会补上）"
}

missing_pkgs() {
  local pkg
  for pkg in "${BUILD_PKGS[@]}"; do
    dpkg -s "$pkg" >/dev/null 2>&1 || printf '%s\n' "$pkg"
  done
}

install_deps() {
  step "第 1 步：装系统依赖"
  if [ "$WANT_DEPS" -eq 0 ]; then
    warn "按 --no-deps 跳过依赖安装；缺库会在编译或自检里暴露。"
    return 0
  fi

  local missing=() p
  while IFS= read -r p; do missing+=("$p"); done < <(missing_pkgs)
  if [ "${#missing[@]}" -eq 0 ]; then
    ok "系统依赖已齐全，跳过 apt"
    return 0
  fi

  say "  还缺 ${#missing[@]} 个包："; printf '    %s\n' "${missing[@]}"
  if ! have_root; then
    warn "当前用户没有 root/sudo，不能自动装依赖。请管理员执行："
    say "    sudo apt-get update && sudo apt-get install -y ${missing[*]}"
    warn "装好后重跑本脚本（已装的会跳过）。"
    return 0
  fi

  say "  执行 apt-get update && apt-get install（几分钟属正常）……"
  if ! as_root env DEBIAN_FRONTEND=noninteractive apt-get update; then
    die "apt-get update 失败（网络或软件源问题）。" \
"1) 先确认能上网：curl -I https://deb.debian.org 或对应 Ubuntu 源；
2) 需要代理：export https_proxy=http://代理:端口，再重跑；
3) 国内可换清华/阿里镜像源后重跑（/etc/apt/sources.list）；
4) 已装好运行库的话可加 --no-deps 跳过。"
  fi
  if ! as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y "${missing[@]}"; then
    die "装依赖失败（上面有 apt 原始报错）。" \
"1) 某个包找不到：先 apt-get update；
2) 'No space left on device'：df -h 腾空间（源码编译约需 5GB）；
3) 手动装：sudo apt-get install -y ${missing[*]}；
4) 装好后重跑同一条命令。"
  fi
  ok "系统依赖装完了"
}

# ---------- 网络 / 版本 ------------------------------------------------------
net_probe() {
  step "第 2 步：检查 GitHub 能不能连"
  if curl -fsS --max-time 15 -o /dev/null https://github.com 2>/dev/null; then
    ok "github.com 可访问"
    return 0
  fi
  warn "第一次连 github.com 失败，再试一次……"
  curl -fsS --max-time 30 -o /dev/null https://github.com 2>/dev/null && { ok "连接恢复"; return 0; }
  die "连不上 GitHub，拉不了源码/预编译包。" \
"1) 换网络或手机热点重试；
2) 需要代理时先设置再重跑：
     export https_proxy=http://127.0.0.1:7890
     export http_proxy=http://127.0.0.1:7890
3) 国内可临时用镜像：
     curl -fsSL https://ghproxy.com/$RAW_BASE/main/install.sh | bash
   （第三方镜像稳定性无保证，能连官方时优先官方。）"
}

json_get() {
  # $1=json $2=顶层字段名
  printf '%s' "$1" | python3 -c 'import json,sys
try:
    v=json.load(sys.stdin).get(sys.argv[1],"")
    print("" if v is None else v)
except Exception:
    print("")' "$2" 2>/dev/null
}

release_asset() {
  # 从 release JSON 找安装包，输出：name<TAB>url<TAB>sha256
  # 优先 SanXiaoYao-Linux-*.tar.gz，其次 SanXiaoYao-Linux-*.zip，再次 *-stage.zip。
  printf '%s' "$1" | python3 -c 'import json,sys
try:
    d=json.load(sys.stdin)
except Exception:
    sys.exit(0)
assets=d.get("assets") or []
def pick(pred):
    for a in assets:
        n=str(a.get("name","")); u=str(a.get("browser_download_url",""))
        if pred(n) and u:
            return n,u,str(a.get("digest") or "")
    return None
cands=[lambda n: n.startswith("SanXiaoYao-Linux") and n.endswith(".tar.gz"),
       lambda n: n.startswith("SanXiaoYao-Linux") and n.endswith(".zip"),
       lambda n: n.endswith("-stage.zip")]
for c in cands:
    r=pick(c)
    if r:
        print("\t".join(r)); break' 2>/dev/null
}

latest_release_json() {
  curl -fsSL --max-time 20 -H 'Accept: application/vnd.github+json' \
    "$API_BASE/releases/latest" 2>/dev/null
}

resolve_version() {
  if [ -n "$VERSION_ARG" ]; then printf '%s\n' "$VERSION_ARG"; return 0; fi
  local json tag
  json="$(latest_release_json)"
  if [ -n "$json" ]; then tag="$(json_get "$json" tag_name)"; fi
  if [ -n "${tag:-}" ]; then printf '%s\n' "$tag"; return 0; fi
  warn "Release API 查不到最新版，改从 git 标签挑。" >&2
  tag="$(GIT_TERMINAL_PROMPT=0 git ls-remote --tags --refs "$REPO_URL" 2>/dev/null \
    | sed 's#.*refs/tags/##' | grep -E '^v[0-9]' | grep -v -- '-rc' | sort -V | tail -n1)"
  [ -n "$tag" ] || return 1
  printf '%s\n' "$tag"
}

wrkdir() { mkdir -p "$1" 2>/dev/null || die "建不了目录 $1。" "换 --work-dir / --tmp-dir 指定可写目录。"; }

# ---------- 源码方式 ---------------------------------------------------------
ensure_git() {
  command -v git >/dev/null 2>&1 && return 0
  say "  机器上没有 git，先装……"
  need_root_or_sudo
  as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y git \
    || die "装 git 失败。" "手动 sudo apt-get install -y git 后重跑。" 1
  command -v git >/dev/null 2>&1 || die "装完仍找不到 git。" "改用 --prebuilt（不需要 git）。" 1
}

ensure_rust() {
  if command -v cargo >/dev/null 2>&1 && command -v rustc >/dev/null 2>&1; then
    ok "Rust 已就绪：$(cargo --version 2>/dev/null) / $(rustc --version 2>/dev/null)"
    return 0
  fi
  step "第 3 步：安装 Rust（只装在本机，用 rustup 官方脚本）"
  if [ "$EUID_NOW" -eq 0 ]; then
    export RUSTUP_HOME="${RUSTUP_HOME:-/usr/local/rustup}"
    export CARGO_HOME="${CARGO_HOME:-/usr/local/cargo}"
  else
    export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
    export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
  fi
  say "  Rust 装到：$CARGO_HOME（约 1~2 分钟）"
  mkdir -p "$CARGO_HOME" "$RUSTUP_HOME" 2>/dev/null || true

  local n=1
  while [ "$n" -le 3 ]; do
    if curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path; then
      break
    fi
    warn "rustup 安装第 $n 次失败，2 秒后重试……"
    sleep 2
    n=$((n + 1))
  done
  export PATH="$CARGO_HOME/bin:$PATH"
  command -v cargo >/dev/null 2>&1 || die "rustup 跑完仍找不到 cargo（PATH=$PATH）。" \
"1) 检查网络：curl -I https://sh.rustup.rs；
2) 国内可换镜像后重跑：
     export RUSTUP_DIST_SERVER=https://rsproxy.cn
     export RUSTUP_UPDATE_ROOT=https://rsproxy.cn/rustup
3) 或改用官方预编译包（不装 Rust）：
     curl -fsSL $RAW_BASE/main/install.sh | bash -s -- --prebuilt
4) 装好后重新运行本脚本。"
  ok "Rust 装好了：$(cargo --version 2>/dev/null)"
}

clone_source() {
  local ref="$1" src="$WORK_DIR/src"
  step "第 4 步：浅克隆源码（版本 $ref）"
  wrkdir "$WORK_DIR"
  if [ -d "$src/.git" ]; then
    say "  已有源码目录，只更新到 $ref……"
    if ! GIT_TERMINAL_PROMPT=0 git -C "$src" fetch --depth 1 origin "refs/tags/$ref" 2>/dev/null \
       && ! GIT_TERMINAL_PROMPT=0 git -C "$src" fetch --depth 1 origin "$ref" 2>/dev/null; then
      warn "增量更新失败，删掉重克隆（聊天数据不受影响）。"
      rm -rf "$src"
    fi
  fi
  if [ ! -d "$src/.git" ]; then
    say "  git clone --depth 1 --branch $ref（几十 MB，1~2 分钟）……"
    if ! GIT_TERMINAL_PROMPT=0 git clone --quiet --depth 1 --branch "$ref" "$REPO_URL" "$src"; then
      die "git clone 失败（上面有 git 原始报错）。" \
"1) 网络：curl -I https://github.com 看看；代理见前面网络一步；
2) 版本不存在：发布页 https://github.com/$REPO_SLUG/releases 核对，或用 --version 指定；
3) 磁盘满：df -h，源码+编译约 5GB，可用 --work-dir 换到大盘；
4) git 卡住不动：Ctrl+C 后重跑。"
    fi
  fi
  ( cd "$src" && GIT_TERMINAL_PROMPT=0 git checkout --force "$ref" >/dev/null 2>&1 ) || true
  ok "源码就位：$src（$ref）"
}

build_from_source() {
  step "第 5 步：本机编译 release（最慢，约 10~40 分钟）"
  local src="$WORK_DIR/src" target="$WORK_DIR/target"
  wrkdir "$target"

  local free_kb
  free_kb="$(df -k "$target" 2>/dev/null | awk 'NR==2{print $4}')"
  if [ -n "$free_kb" ] && [ "$free_kb" -lt 3000000 ]; then
    warn "编译目录可用空间只有 $((free_kb / 1024)) MB（建议 ≥ 3GB）。"
    say "  可换大盘：--work-dir /data/sanguai-work"
  fi

  say "  命令：cargo build --release --workspace（首次要下几百个 crate）"
  say "  屏幕会滚很多 Compiling ...，属正常；产物在 $target/release"
  say "  另开一个终端 top / df -h 可看进度。"

  local rc=0
  ( cd "$src" && CARGO_TARGET_DIR="$target" cargo build --release --workspace )
  rc=$?
  if [ "$rc" -eq 0 ]; then ok "编译成功"; return 0; fi

  if [ "$rc" -eq 124 ]; then
    die "编译超时被停止。" \
"1) 优先改用官方预编译包（不编译）：
     curl -fsSL $RAW_BASE/main/install.sh | bash -s -- --prebuilt
2) 继续源码编译：换配置更高的机器，或先 --no-selftest 装上再单独跑 sanguai-check。" 124
  fi
  die "编译失败（cargo 退出码 $rc，上面有原始报错）。" \
"1) 缺系统库（Could not find ... .pc）：按报错装对应 -dev 包，确认第 1 步依赖都装了；
2) 下载 crate 超时：换 cargo 镜像，在 ~/.cargo/config.toml 写：
     [source.crates-io]
     replace-with = \"rsproxy\"
     [source.rsproxy]
     registry = \"https://rsproxy.cn/crates.io-index\"
   或直接用官方预编译包：... | bash -s -- --prebuilt
3) 磁盘满（No space left on device）：df -h，换 --work-dir 到大盘；
4) 内存不足被 kill（signal: 9）：关掉别的程序或换机器；
5) 环境修好后重跑，已下载的依赖不会重下。"
}

stage_source_package() {
  step "第 6 步：摆发布目录（四端 + librime + 控制层 + 启动脚本）"
  local src="$WORK_DIR/src" target="$WORK_DIR/target"
  local stage_root="$WORK_DIR/stage" pkg="$WORK_DIR/stage/SanXiaoYao-Linux"
  rm -rf "$stage_root"
  mkdir -p "$pkg/visitor" "$pkg/merchant" "$pkg/server" "$pkg/support" \
    "$pkg/control_layer" "$pkg/third-party"

  local rel="$target/release" d
  cp "$rel/sanguai-visitor"  "$pkg/visitor/"  || die "找不到 $rel/sanguai-visitor。" "看编译输出，确认四端都编出来了。"
  cp "$rel/sanguai-merchant" "$pkg/merchant/" || die "找不到 $rel/sanguai-merchant。" "同上。"
  cp "$rel/sanguai-server"   "$pkg/server/"   || die "找不到 $rel/sanguai-server。" "同上。"
  cp "$rel/sanguai-support"  "$pkg/support/"  || die "找不到 $rel/sanguai-support。" "同上。"
  if [ -f "$rel/rime_probe" ]; then
    cp "$rel/rime_probe" "$pkg/visitor/"
  else
    warn "没有 rime_probe（中文引擎探针），自检会跳过这一项。"
  fi

  # prefer-dynamic：libstd 和 workspace 的 .so 跟着走，靠 $ORIGIN rpath 找。
  local libdir std_so
  libdir="$(rustc --print target-libdir 2>/dev/null)"
  std_so="$(ls "$libdir"/libstd-*.so 2>/dev/null | sed -n 1p)"
  if [ -z "$std_so" ]; then
    die "找不到 libstd-*.so（rustc --print target-libdir 输出为空）。" "确认 rustc 正常：rustc --print target-libdir。"
  fi
  for d in visitor merchant server support; do
    local so
    for so in "$rel"/*.so; do
      [ -f "$so" ] || continue
      cp "$so" "$pkg/$d/"
    done 2>/dev/null || true
    cp "$std_so" "$pkg/$d/"
  done

  # 中文引擎：librime.so.1 + 依赖闭包放 visitor/lib，patchelf 成 $ORIGIN。
  local librime
  librime="$(ldconfig -p 2>/dev/null | awk '$1=="librime.so.1"{print $NF; exit}')"
  [ -n "$librime" ] || librime="$(dpkg -L librime1 2>/dev/null | awk '/\/librime\.so\.1$/{print; exit}')"
  if [ -z "$librime" ] || [ ! -f "$librime" ]; then
    die "找不到 librime.so.1（librime1 没装？）。" \
"补装：sudo apt-get install -y librime1 patchelf，然后重跑（编译结果还在，只会重摆目录）。"
  fi
  mkdir -p "$pkg/visitor/lib"
  cp -L "$librime" "$pkg/visitor/lib/librime.so.1"
  local dep
  while IFS= read -r dep; do
    [ -f "$dep" ] || continue
    case "$(basename "$dep")" in
      libc.so*|libm.so*|libstdc++.so*|libgcc_s.so*|libpthread.so*|libdl.so*|librt.so*|ld-linux*) continue ;;
    esac
    cp -L "$dep" "$pkg/visitor/lib/"
  done < <(ldd "$librime" 2>/dev/null | awk '/=> \//{print $3}')
  local so
  for so in "$pkg/visitor/lib/"*.so*; do
    [ -f "$so" ] || continue
    patchelf --remove-rpath "$so" 2>/dev/null || true
    patchelf --set-rpath '$ORIGIN' "$so" 2>/dev/null \
      || die "patchelf 改写 $so 失败。" "确认已装 patchelf，然后重跑（只会重摆目录）。"
  done
  patchelf --add-rpath '$ORIGIN/lib' "$pkg/visitor/sanguai-visitor" 2>/dev/null || true
  if [ -f "$pkg/visitor/rime_probe" ]; then
    patchelf --add-rpath '$ORIGIN/lib' "$pkg/visitor/rime_probe" 2>/dev/null || true
  fi

  # 控制层、启动脚本、许可与第三方声明。
  cp "$src/control_layer/main.py" "$src/control_layer/README.md" "$pkg/control_layer/" 2>/dev/null \
    || die "源码里找不到 control_layer/main.py。" "确认版本正确，或删掉 $WORK_DIR/src 重拉。"
  cp "$src/scripts/linux-package/start.sh" "$src/scripts/linux-package/README.txt" "$pkg/" 2>/dev/null \
    || die "源码里找不到 scripts/linux-package/start.sh。" "确认版本正确，或删掉 $WORK_DIR/src 重拉。"
  cp "$src/LICENSE" "$pkg/" 2>/dev/null || true
  cp "$src"/visitor/licenses/* "$pkg/third-party/" 2>/dev/null || true
  chmod +x "$pkg/start.sh" "$pkg/visitor/rime_probe" "$pkg/visitor/sanguai-visitor" \
    "$pkg/merchant/sanguai-merchant" "$pkg/server/sanguai-server" "$pkg/support/sanguai-support" 2>/dev/null || true

  # 先对四个可执行文件跑 ldd，缺库就别装。
  local elf missing=0
  for d in visitor merchant server support; do
    case "$d" in
      visitor)  elf="sanguai-visitor" ;;
      merchant) elf="sanguai-merchant" ;;
      server)   elf="sanguai-server" ;;
      support)  elf="sanguai-support" ;;
    esac
    if ldd "$pkg/$d/$elf" 2>&1 | grep -q 'not found'; then
      missing=1
      say "  ${C_RED}[X]${C_END} $d/$elf 缺共享库："
      ldd "$pkg/$d/$elf" 2>&1 | grep 'not found' | sed 's/^/      /'
    fi
  done
  [ "$missing" -eq 0 ] || die "有可执行文件找不到共享库。" "补装第 1 步依赖后重跑（编译结果还在）。"
  ok "发布目录摆好：$pkg"
  STAGED_PKG="$pkg"
}

# ---------- 预编译方式 -------------------------------------------------------
download_prebuilt() {
  step "第 3 步：下载官方预编译包（不装 Rust、不编译）"
  local json tag
  if [ -n "$VERSION_ARG" ]; then
    json="$(curl -fsSL --max-time 20 -H 'Accept: application/vnd.github+json' \
      "$API_BASE/releases/tags/$VERSION_ARG" 2>/dev/null)"
    tag="$VERSION_ARG"
  else
    json="$(latest_release_json)"
    tag="$(json_get "${json:-}" tag_name)"
  fi
  if [ -z "${json:-}" ]; then
    die "查不到版本 ${VERSION_ARG:-最新版} 的 Release。" \
"1) 可能 API 限流，等几分钟重跑；先 curl -I https://api.github.com；
2) 发布页核对版本：https://github.com/$REPO_SLUG/releases；
3) 指定存在的版本 --version vX.Y.Z，或改用源码方式（默认）。"
  fi

  local asset name url digest
  asset="$(release_asset "$json")"
  if [ -z "$asset" ]; then
    if [ "$EXPLICIT_PREBUILT" -eq 1 ]; then
      die "版本 ${tag} 的 Release 里没有预编译安装包。" \
"1) 用最新版（去掉 --version 重跑）；
2) 或改用源码编译：去掉 --prebuilt；
3) 发布页确认构建是否完成：https://github.com/$REPO_SLUG/releases/tag/${tag}"
    fi
    warn "该版本没有预编译包，自动改为源码编译。"
    USE_PREBUILT=0
    return 1
  fi

  name="$(printf '%s' "$asset" | cut -f1)"
  url="$(printf '%s' "$asset" | cut -f2)"
  digest="$(printf '%s' "$asset" | cut -f3)"
  say "  安装包：$name（版本 $tag）"

  local tmp tmp_root="${TMP_ARG:-${TMPDIR:-/tmp}}"
  # --tmp-dir 指向的新目录可能还不存在，先建父目录再 mktemp。
  if [ ! -d "$tmp_root" ]; then
    mkdir -p "$tmp_root" 2>/dev/null || true
  fi
  tmp="$(mktemp -d "$tmp_root/sanguai-install.XXXXXX" 2>/dev/null)" \
    || die "建不了临时目录（$tmp_root 不存在或不可写）。" \
"1) 用 --tmp-dir 指定可写且有空间的目录，例如 --tmp-dir /data/tmp；
2) df -h 确认该目录至少 1GB。"
  mkdir -p "$tmp" 2>/dev/null || die "临时目录建好了但不可写：$tmp" "换 --tmp-dir。"
  local free_kb
  free_kb="$(df -k "$tmp" 2>/dev/null | awk 'NR==2{print $4}')"
  if [ -n "$free_kb" ] && [ "$free_kb" -lt 700000 ]; then
    die "临时目录 $tmp 空间不够（$((free_kb / 1024)) MB，解压至少 700MB）。" \
"换大盘：... | bash -s -- --prebuilt --tmp-dir /data/tmp（df -h /data 确认 ≥1GB）。"
  fi

  say "  下载中（约 180MB，网速慢要等一会儿）……"
  local rc=0
  curl -fL --retry 3 --retry-delay 3 --connect-timeout 20 -o "$tmp/$name" "$url" || rc=$?
  if [ "$rc" -ne 0 ] || [ ! -s "$tmp/$name" ]; then
    die "下载失败（curl 退出码 $rc）。" \
"1) 网络：curl -I https://github.com；代理/镜像见前文；
2) 空间：df -h 确认临时目录 ≥400MB；
3) 也可浏览器手动下载：https://github.com/$REPO_SLUG/releases/latest
4) 下载后重跑（脚本会自动重下）。"
  fi
  say "  下载完成：$(du -h "$tmp/$name" | awk '{print $1}')"

  if [ -n "$digest" ]; then
    local want got
    want="${digest#sha256:}"
    got="$(sha256sum "$tmp/$name" | awk '{print $1}')"
    if [ "$want" != "$got" ]; then
      die "安装包 SHA-256 对不上（可能下载损坏）。" \
"1) 删掉重跑（脚本会重下）；
2) 换网络再试；
3) 校验不过不要强行安装，安全第一。"
    fi
    ok "SHA-256 校验通过（与 Release 记录一致）"
  else
    warn "该 Release 没记录 SHA-256（老版本），跳过校验。"
  fi

  say "  解压中……"
  local unpack="$tmp/unpack"
  mkdir -p "$unpack"
  case "$name" in
    *.tar.gz|*.tgz)
      tar -xzf "$tmp/$name" -C "$unpack" || die "解压失败。" \
"1) 文件可能损坏，删掉重下；2) df -h 看空间；3) 手动 tar -tzf 检查包。" ;;
    *.zip)
      python3 - "$tmp/$name" "$unpack" <<'PY' || die "解压失败。" \
"1) 文件可能损坏，删掉重下；2) 空间不足 df -h；3) 手动 unzip 看报错。"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z: z.extractall(sys.argv[2])
PY
      ;;
    *) die "不认识的安装包格式：$name" "改为源码方式（去掉 --prebuilt）。" ;;
  esac

  STAGED_PKG="$unpack/SanXiaoYao-Linux"
  if [ ! -d "$STAGED_PKG" ]; then
    STAGED_PKG="$(find "$unpack" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | head -n1)"
  fi
  if [ -z "${STAGED_PKG:-}" ] || [ ! -d "$STAGED_PKG" ]; then
    die "解压后找不到程序目录。" "把解压出来的目录结构发出来排查。"
  fi
  ok "解压完成：$STAGED_PKG"
  PKG_TMP_DIR="$tmp"
  return 0
}

# ---------- 安装到最终位置 --------------------------------------------------
install_tree() {
  step "第 7 步：装到 $PREFIX，并生成启动器"
  need_root_or_sudo
  local new="$PREFIX/current.new" old="$PREFIX/current.old"
  as_root mkdir -p "$PREFIX" || die "建不了 $PREFIX。" "检查权限，或换 --prefix 到可写目录。"
  as_root mkdir -p "$BIN_DIR" || die "建不了启动器目录 $BIN_DIR。" "检查权限，或换 --bin-dir 到可写目录。"
  as_root rm -rf "$new" "$old" 2>/dev/null || true
  as_root cp -a "$STAGED_PKG" "$new" || die "复制到 $new 失败。" "检查 $PREFIX 权限和磁盘空间。"
  if [ -d "$PREFIX/current" ]; then
    as_root mv "$PREFIX/current" "$old" || die "替换旧版本失败。" "手动删 $PREFIX/current 后重跑。"
  fi
  as_root mv "$new" "$PREFIX/current" || die "启用新版本失败。" "检查 $PREFIX 权限。"
  as_root rm -rf "$old" "$new" 2>/dev/null || true
  ok "程序文件就位：$PREFIX/current"

  # 数据目录单独放，系统目录只读也能跑。
  if as_root mkdir -p "$DATA_ROOT" 2>/dev/null; then
    if [ -n "$SUDO" ] && [ -n "${SUDO_USER:-}" ]; then
      as_root chown -R "$(id -u "$SUDO_USER"):$(id -g "$SUDO_USER")" "$DATA_ROOT" 2>/dev/null || true
    fi
    say "  数据目录：$DATA_ROOT（卸载默认保留）"
  else
    warn "数据目录 $DATA_ROOT 建不了，运行时改用用户目录 $HOME/.local/share/sanxiaoyao。"
  fi

  # 四个启动器：各自独立的数据子目录 + 配置目录；无图形环境时 server 自动无界面。
  local tmpbin
  tmpbin="$(mktemp -d 2>/dev/null)" || die "建不了临时目录。" "用 --tmp-dir 指定可用目录。"
  local n d exe label data hl
  while IFS='|' read -r n d exe label; do
    data="$DATA_ROOT/$n"
    if [ "$d" = "server" ]; then
      hl='if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
  set -- --headless "$@"
fi'
    else
      hl="if [ -z \"\${DISPLAY:-}\" ] && [ -z \"\${WAYLAND_DISPLAY:-}\" ]; then
  echo \"提示：${label}需要图形桌面（DISPLAY / WAYLAND_DISPLAY 都没设置），窗口打不开。\" >&2
fi"
    fi
    cat > "$tmpbin/$n" <<SH
#!/usr/bin/env bash
# 《三小妖上岗》${label}启动器 —— 由 install.sh 生成，卸载时一并删除。
export SANXIAOYAO_DATA_DIR="$data"
export SANXIAOYAO_RIME_USER_DIR="$data/rime"
export SANXIAOYAO_CONFIG_DIR="\${XDG_CONFIG_HOME:-\$HOME/.config}/sanxiaoyao"
$hl
exec "$PREFIX/current/$d/$exe" "\$@"
SH
    as_root install -m 0755 "$tmpbin/$n" "$BIN_DIR/$n" \
      || die "写启动器 $BIN_DIR/$n 失败。" "检查 $BIN_DIR 权限，或换 --bin-dir。"
  done <<'TABLE'
sanguai-visitor|visitor|sanguai-visitor|游客端
sanguai-merchant|merchant|sanguai-merchant|商家端
sanguai-support|support|sanguai-support|客服端
sanguai-server|server|sanguai-server|后台服务
TABLE

  # 「一键起后台 + 控制层」入口（和 deb 包的 sanguai 一致）。
  cat > "$tmpbin/sanguai" <<SH
#!/usr/bin/env bash
# 《三小妖上岗》：起后台 + 控制层，Ctrl+C 一起退。
set -u
export SANXIAOYAO_DATA_DIR="$DATA_ROOT/server"
CTRL_CFG="$DATA_ROOT/control-layer-config.json"
"$PREFIX/current/server/sanguai-server" --headless &
srv=\$!
ctl=""
if [ -x "$PREFIX/current/control_layer/sanguai-control" ]; then
  "$PREFIX/current/control_layer/sanguai-control" --config "\$CTRL_CFG" &
  ctl=\$!
elif command -v python3 >/dev/null 2>&1; then
  python3 "$PREFIX/current/control_layer/main.py" --config "\$CTRL_CFG" &
  ctl=\$!
fi
trap 'kill "\$srv" \$ctl 2>/dev/null; wait "\$srv" "\$ctl" 2>/dev/null' INT TERM EXIT
echo "后台：http://127.0.0.1:\${SANGUAI_PORT:-8642}/healthz ；控制层：http://127.0.0.1:\${SANGUAI_CONTROL_PORT:-8650}/healthz"
echo "按 Ctrl+C 退出。"
wait "\$srv"
SH
  as_root install -m 0755 "$tmpbin/sanguai" "$BIN_DIR/sanguai" 2>/dev/null || true

  # 保存脚本副本，生成 sanguai-check / sanguai-uninstall。
  local self_src="${BASH_SOURCE[0]:-$0}" fetched=0
  case "$self_src" in
    /dev/fd/*|/proc/self/fd/*|"") ;;
    *) if [ -f "$self_src" ] && [ -r "$self_src" ] \
         && as_root install -m 0644 "$self_src" "$PREFIX/install.sh" 2>/dev/null; then fetched=1; fi ;;
  esac
  if [ "$fetched" -eq 0 ]; then
    if curl -fsSL --max-time 30 -o "$tmpbin/self.sh" "$RAW_BASE/${RESOLVED_REF}/install.sh" 2>/dev/null \
       && as_root install -m 0644 "$tmpbin/self.sh" "$PREFIX/install.sh" 2>/dev/null; then
      fetched=1
    fi
  fi
  if [ "$fetched" -eq 1 ]; then
    # 启动器把安装路径原样传过去：启动器自身不读 .install-state，
    # 靠 install.sh 里按记录找回路径也行，但显式传参最稳（例如 root 装、普通用户跑）。
    printf '#!/usr/bin/env bash\nexec bash %q --check --prefix %q --bin-dir %q --data-dir %q\n' \
      "$PREFIX/install.sh" "$PREFIX" "$BIN_DIR" "$DATA_ROOT" > "$tmpbin/sanguai-check"
    printf '#!/usr/bin/env bash\nexec bash %q --uninstall --prefix %q --bin-dir %q --data-dir %q "$@"\n' \
      "$PREFIX/install.sh" "$PREFIX" "$BIN_DIR" "$DATA_ROOT" > "$tmpbin/sanguai-uninstall"
    as_root install -m 0755 "$tmpbin/sanguai-check" "$BIN_DIR/sanguai-check" 2>/dev/null || true
    as_root install -m 0755 "$tmpbin/sanguai-uninstall" "$BIN_DIR/sanguai-uninstall" 2>/dev/null || true
  else
    warn "没能保存脚本副本，sanguai-check / sanguai-uninstall 未生成；可用 curl 方式自检/卸载。"
  fi
  rm -rf "$tmpbin" 2>/dev/null || true

  # 安装记录：卸载据此找回所有路径。
  local state_tmp
  state_tmp="$(mktemp 2>/dev/null)" || state_tmp="$PREFIX/.install-state.tmp"
  cat > "$state_tmp" <<STATE
MODE=$MODE
INSTALL_ROOT=$PREFIX
BIN_DIR=$BIN_DIR
DATA_ROOT=$DATA_ROOT
WORK_DIR=$WORK_DIR
VERSION=$RESOLVED_REF
SOURCE=$INSTALL_SOURCE
INSTALLED_AT=$(date '+%Y-%m-%d %H:%M:%S')
BINARIES=sanguai-visitor sanguai-merchant sanguai-support sanguai-server sanguai sanguai-check sanguai-uninstall
STATE
  as_root install -m 0644 "$state_tmp" "$STATE_FILE" || die "写安装记录失败。" "检查 $PREFIX 权限。"
  rm -f "$state_tmp"

  # 普通用户装 ~/.local/bin 时提示 PATH。
  if [ "$EUID_NOW" -ne 0 ] && [ -z "$SUDO" ] && [ "$BIN_DIR" = "$HOME/.local/bin" ]; then
    case ":$PATH:" in
      *":$HOME/.local/bin:"*) ;;
      *) warn "$BIN_DIR 不在 PATH；新开终端前先执行（或写进 ~/.bashrc）："
         say "    export PATH=\"$HOME/.local/bin:\$PATH\"" ;;
    esac
  fi
  ok "启动器：$BIN_DIR（sanguai-visitor / merchant / support / server / sanguai / sanguai-check / sanguai-uninstall）"
}

# ---------- 自检（复用发布包标准 start.sh --check） --------------------------
selftest_pkg() {
  local pkg="$1" rc=0
  [ -d "$pkg" ] || die "找不到程序目录 $pkg。" "先安装再自检。"
  step "第 8 步：自检（发布包标准：start.sh --check）"
  [ -x "$pkg/start.sh" ] || die "包里缺 start.sh，无法按标准自检。" \
"删掉 $WORK_DIR/src 重拉源码，或用 --prebuilt 重装。"

  bash "$pkg/start.sh" --check || rc=$?
  if [ "$rc" -ne 0 ]; then
    warn "start.sh --check 报失败（上面有明细）。程序已装好，修好环境后重跑：sanguai-check"
  fi

  # 追加一项：中文引擎探针（start.sh --check 不含）。有 rime_probe 才跑。
  if [ -x "$pkg/visitor/rime_probe" ]; then
    step "附加：中文引擎探针（包内 librime）"
    local probe_work probe_rc=0
    probe_work="$(mktemp -d 2>/dev/null)"
    ( cd "$pkg/visitor" && env -u SANXIAOYAO_RIME_LIB -u LD_LIBRARY_PATH ./rime_probe "$probe_work" ) \
      2>&1 | sed 's/^/    /' || probe_rc=$?
    rm -rf "$probe_work" 2>/dev/null || true
    if [ "$probe_rc" -eq 0 ]; then
      ok "中文引擎探针通过（词库 + librime 都从包内加载）"
    else
      say "  ${C_RED}[X]${C_END} 中文引擎探针失败（退出码 $probe_rc）"
      rc=1
    fi
  else
    warn "包里没有 rime_probe，跳过中文引擎探针。"
  fi
  return "$rc"
}

# ---------- 模式：check ------------------------------------------------------
do_check() {
  step "体检（--check）：只看现状，不改系统"
  # 体检一般由启动器调用（不带 --prefix/--bin-dir），所以先按安装记录还原路径。
  local saved_prefix="$PREFIX" saved_bin="$BIN_DIR" saved_data="$DATA_ROOT"
  local record="$PREFIX/.install-state"
  if [ ! -f "$record" ]; then
    local search
    for search in "$HOME/.sanxiaoyao" "/opt/sanxiaoyao" "${XDG_DATA_HOME:-$HOME/.local/share}/sanxiaoyao" "/var/lib/sanxiaoyao"; do
      if [ -f "$search/.install-state" ]; then record="$search/.install-state"; break; fi
    done
  fi
  if [ -f "$record" ]; then
    local v
    v="$(awk -F= '$1=="INSTALL_ROOT"{sub($1"=","");print}' "$record")"; [ -n "$v" ] && PREFIX="$v"
    v="$(awk -F= '$1=="BIN_DIR"{sub($1"=","");print}' "$record")";      [ -n "$v" ] && BIN_DIR="$v"
    v="$(awk -F= '$1=="DATA_ROOT"{sub($1"=","");print}' "$record")";   [ -n "$v" ] && DATA_ROOT="$v"
    STATE_FILE="$record"
  fi
  say "  程序目录：$PREFIX"
  say "  启动器：  $BIN_DIR"

  if [ -f "$STATE_FILE" ]; then
    say ""
    say "  安装记录："
    sed 's/^/    /' "$STATE_FILE"
    local ver src
    ver="$(awk -F= '$1=="VERSION"{sub($1"=","");print}' "$STATE_FILE")"
    src="$(awk -F= '$1=="SOURCE"{sub($1"=","");print}' "$STATE_FILE")"
    [ -n "$ver" ] && ok "已安装：$ver（方式：${src:-未知}）"
  else
    warn "没找到安装记录（$STATE_FILE）。若装用别的 --prefix，请带上同一个再 --check。"
  fi

  [ -d "$PREFIX/current" ] || die "还没装（$PREFIX/current 不存在）。" \
"先安装：
  curl -fsSL $RAW_BASE/main/install.sh | bash
装好后自检：
  sanguai-check"

  step "启动器检查"
  local n
  for n in sanguai-visitor sanguai-merchant sanguai-support sanguai-server sanguai sanguai-check sanguai-uninstall; do
    if [ -x "$BIN_DIR/$n" ]; then ok "$BIN_DIR/$n"; else say "  ${C_RED}[X]${C_END} 缺 $BIN_DIR/$n"; fi
  done

  local rc=0
  selftest_pkg "$PREFIX/current" || rc=$?
  PREFIX="$saved_prefix"; BIN_DIR="$saved_bin"; DATA_ROOT="$saved_data"
  return "$rc"
}

# ---------- 模式：uninstall ------------------------------------------------
do_uninstall() {
  step "卸载（--uninstall）"
  # 不带参数卸载时（sanguai-uninstall 就是这样），先在常见位置找安装记录，
  # 否则会按默认路径找到空的程序目录、删不掉真正装的启动器。
  if [ ! -f "$STATE_FILE" ]; then
    local search
    for search in "$HOME/.sanxiaoyao" "/opt/sanxiaoyao" "${XDG_DATA_HOME:-$HOME/.local/share}/sanxiaoyao" "/var/lib/sanxiaoyao"; do
      if [ -f "$search/.install-state" ]; then STATE_FILE="$search/.install-state"; break; fi
    done
  fi
  if [ -f "$STATE_FILE" ]; then
    local v
    v="$(awk -F= '$1=="INSTALL_ROOT"{sub($1"=","");print}' "$STATE_FILE")"; [ -n "$v" ] && PREFIX="$v"
    v="$(awk -F= '$1=="BIN_DIR"{sub($1"=","");print}' "$STATE_FILE")";      [ -n "$v" ] && BIN_DIR="$v"
    v="$(awk -F= '$1=="DATA_ROOT"{sub($1"=","");print}' "$STATE_FILE")";   [ -n "$v" ] && DATA_ROOT="$v"
    v="$(awk -F= '$1=="WORK_DIR"{sub($1"=","");print}' "$STATE_FILE")";    [ -n "$v" ] && WORK_DIR="$v"
    say "  安装记录：$STATE_FILE"
  else
    warn "没有安装记录，按默认路径处理（可用 --prefix / --bin-dir 指定）。"
  fi

  step "1/5 停止正在运行的三小妖程序"
  local pid
  for pid in $(pgrep -f "$PREFIX/current" 2>/dev/null || true); do
    [ "$pid" = "$$" ] && continue
    as_root kill "$pid" 2>/dev/null || true
  done
  ok "已停止（没在运行也没关系）"

  step "2/5 删除启动器"
  local names=()
  if [ -f "$STATE_FILE" ]; then
    read -r -a names < <(awk -F= '$1=="BINARIES"{sub($1"=","");print}' "$STATE_FILE")
  fi
  [ "${#names[@]}" -gt 0 ] || names=(sanguai-visitor sanguai-merchant sanguai-support sanguai-server sanguai sanguai-check sanguai-uninstall)
  local n
  for n in "${names[@]}"; do
    case "$n" in
      sanguai-visitor|sanguai-merchant|sanguai-support|sanguai-server|sanguai|sanguai-check|sanguai-uninstall)
        if [ -e "$BIN_DIR/$n" ]; then
          as_root rm -f "$BIN_DIR/$n"
          say "  删了 $BIN_DIR/$n"
        fi ;;
    esac
  done

  step "3/5 删除程序目录（四端 + librime + 控制层）"
  case "$PREFIX" in
    ""|"/"|"/home"|"/usr"|"/usr/local"|"/opt"|"/etc"|"/root"|"/var"|"/var/lib")
      die "程序目录 $PREFIX 不安全，拒绝删除。" "检查 $STATE_FILE。" ;;
  esac
  if [ -d "$PREFIX" ]; then
    as_root rm -rf "$PREFIX" || die "删除 $PREFIX 失败。" "手动 sudo rm -rf $PREFIX"
    ok "删了 $PREFIX"
  else
    say "  $PREFIX 本来就不存在"
  fi

  step "4/5 删除源码与编译缓存（源码编制约 5GB）"
  case "$WORK_DIR" in
    ""|"/"|"/home"|"/usr"|"/opt"|"/etc"|"/root"|"/var"|"/tmp"|"$HOME"|"${XDG_CACHE_HOME:-$HOME/.cache}")
      warn "缓存路径看着不安全（$WORK_DIR），跳过；确认后手动 rm -rf。" ;;
    *)
      if [ -d "$WORK_DIR" ]; then
        rm -rf "$WORK_DIR" 2>/dev/null || as_root rm -rf "$WORK_DIR" 2>/dev/null || true
        ok "删了 $WORK_DIR"
      else
        say "  $WORK_DIR 不存在"
      fi ;;
  esac

  step "5/5 数据与配置"
  if [ "$PURGE" -eq 1 ]; then
    local dirs=("$DATA_ROOT")
    [ "$EUID_NOW" -ne 0 ] && dirs+=("${XDG_DATA_HOME:-$HOME/.local/share}/sanxiaoyao" "${XDG_CONFIG_HOME:-$HOME/.config}/sanxiaoyao")
    if [ -n "${SUDO_USER:-}" ]; then
      local uh
      uh="$(getent passwd "$SUDO_USER" | cut -d: -f6)"
      [ -n "$uh" ] && dirs+=("$uh/.local/share/sanxiaoyao" "$uh/.config/sanxiaoyao")
    fi
    for n in "${dirs[@]}"; do
      [ -e "$n" ] || continue
      case "$n" in ""|"/") continue ;; esac
      as_root rm -rf "$n" 2>/dev/null || true
      say "  删了 $n"
    done
    ok "聊天数据/配置已删除"
  else
    ok "程序已删干净；聊天数据/配置**保留**在："
    say "    $DATA_ROOT"
    say "    ~/.config/sanxiaoyao"
    say "  要连店铺、知识库、聊天记录一起删："
    say "    curl -fsSL $RAW_BASE/main/install.sh | bash -s -- --uninstall --purge"
  fi

  say ""
  say "卸载完成。若之前配过 systemd 开机自启，还要手动清："
  say "  sudo systemctl disable --now sanxiaoyao 2>/dev/null"
  say "  sudo rm -f /etc/systemd/system/sanxiaoyao.service"
  exit 0
}

# ---------- 主流程 -----------------------------------------------------------
main_install() {
  check_system
  install_deps
  net_probe

  RESOLVED_REF="$(resolve_version)" || die "取不到版本号（Release API 和 git 标签都失败）。" \
"1) 指定版本：... | bash -s -- --version vX.Y.Z
2) 网络恢复后重跑；
3) 发布页核对：https://github.com/$REPO_SLUG/releases"

  step "准备安装 ${PROG_NAME} ${RESOLVED_REF}"
  say "  版本：    $RESOLVED_REF"
  say "  程序目录：$PREFIX"
  say "  启动器：  $BIN_DIR"
  say "  数据目录：$DATA_ROOT"
  say "  缓存目录：$WORK_DIR"
  say "  方式：    $( [ "$USE_PREBUILT" -eq 1 ] && echo '官方预编译包（不编译）' || echo '源码 + 本机编译' )"

  local old_ver=""
  if [ -f "$STATE_FILE" ]; then
    old_ver="$(awk -F= '$1=="VERSION"{sub($1"=","");print}' "$STATE_FILE")"
    [ -n "$old_ver" ] && warn "检测到已安装 $old_ver，将覆盖升级（数据和配置保留）。"
  fi

  INSTALL_SOURCE="source"
  STAGED_PKG=""
  PKG_TMP_DIR=""
  if [ "$USE_PREBUILT" -eq 1 ]; then
    if download_prebuilt; then
      INSTALL_SOURCE="prebuilt"
    else
      INSTALL_SOURCE="source"
    fi
  fi

  if [ "$USE_PREBUILT" -eq 0 ]; then
    ensure_git
    clone_source "$RESOLVED_REF"
    ensure_rust
    build_from_source
    stage_source_package
    INSTALL_SOURCE="source"
  fi

  [ -n "${STAGED_PKG:-}" ] || die "没拿到可安装的程序目录。" "把上面的输出发出来排查。"
  install_tree

  if [ "$WANT_SELFTEST" -eq 1 ]; then
    selftest_pkg "$PREFIX/current" || true
  else
    warn "按 --no-selftest 跳过自检；之后可手动 sanguai-check。"
  fi

  # 预编译模式的临时下载/解压目录用过就清。
  if [ -n "${PKG_TMP_DIR:-}" ] && [ -d "$PKG_TMP_DIR" ]; then
    case "$PKG_TMP_DIR" in
      /tmp/*|"${TMPDIR:-/tmp}"/*|"${TMP_ARG%/}"/*) rm -rf "$PKG_TMP_DIR" 2>/dev/null || true ;;
    esac
  fi

  step "装好了！日常就用这几条"
  say "  自检：        ${C_GRN}sanguai-check${C_END}"
  say "  起后台+控制层：${C_GRN}sanguai${C_END}（Ctrl+C 退出；无桌面自动无界面；端口 8642 / 8650）"
  say "  只起后台：    ${C_GRN}sanguai-server${C_END}"
  say "  游客端：      ${C_GRN}sanguai-visitor${C_END}（要图形桌面）"
  say "  商家端：      ${C_GRN}sanguai-merchant${C_END}（要图形桌面）"
  say "  客服端：      ${C_GRN}sanguai-support${C_END}（要图形桌面）"
  say "  看后台活着：  curl http://127.0.0.1:8642/healthz"
  say "  卸载：        ${C_GRN}sanguai-uninstall${C_END}（数据保留；--purge 连数据一起删）"
  say ""
  say "  安装记录：$STATE_FILE"
  say "  出问题先跑 sanguai-check，把最后 20 行发出来即可。"
  say ""
  say "  提示：首次登录 admin / admin123 后请立刻改密码；应用 Token 默认 sanguai-demo，正式用请改。"
  if have_root; then
    say ""
    say "  开机自启（可选）：把下面存成 /etc/systemd/system/sanxiaoyao.service，User= 填实际用户："
    say "    [Unit]"
    say "    Description=三小妖上岗 后台+控制层"
    say "    After=network.target"
    say "    [Service]"
    say "    ExecStart=$BIN_DIR/sanguai"
    say "    Restart=on-failure"
    say "    User=你的用户名"
    say "    [Install]"
    say "    WantedBy=multi-user.target"
    say "  然后：sudo systemctl daemon-reload && sudo systemctl enable --now sanxiaoyao"
  fi
  say ""
  hr
  say "  ${C_GRN}安装结束。${C_END}"
}

case "$MODE" in
  install)   main_install ;;
  check)     do_check ;;
  uninstall) do_uninstall ;;
esac
