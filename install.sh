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
DL_BASE="https://github.com/${REPO_SLUG}/releases/download"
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
  # 游客端内嵌中文引擎运行期 librime.so.1。包名随发行版变：
  # Ubuntu 22.04/Debian 12 是 librime1，Ubuntu 24.04+ 改名 librime1t64。
  # "a|b" = 等价包组，missing_pkgs 按本发行版实际提供的那个判断。
  'librime1|librime1t64'
  libxkbcommon-x11-0   # 键盘布局运行库（X11 输入；缺它会 panic：xkbcommon-x11 起不来）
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
      [ "$i" -le "$#" ] || die "$arg 后面要跟一个值，例如 $arg v0.5.14。" "看 --help 的用法。" 64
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

# 包是否「装了」：dpkg 已安装状态。
pkg_installed() { dpkg-query -W -f='${db:Status-Abbrev}' "$1" 2>/dev/null | grep -q 'i[i]'; }

# 包是否「这个发行版提供」：已安装或 apt 仓库里能查到。
# 用来处理改名包（Ubuntu 24.04 的 librime1t64）和缺包误报：
# 不能只 dpkg -s 硬编码包名，否则 24.04 永远报缺 librime1（其实系统里是 librime1t64）。
pkg_available() {
  pkg_installed "$1" && return 0
  apt-cache show "$1" >/dev/null 2>&1 && return 0
  return 1
}

# 等价包组：本发行版提供的那个才要；都不提供时退回第一项让 apt 报真错误。
# 输出：要装/要查的包名之一。
resolve_pkg() {
  local name
  for name in "$@"; do pkg_available "$name" && { printf '%s\n' "$name"; return 0; }; done
  printf '%s\n' "$1"
}

missing_pkgs() {
  local pkg real group
  for pkg in "${BUILD_PKGS[@]}"; do
    # 等价包组写成 "a|b"（# 后面是注释，数组里已去掉）。
    case "$pkg" in
      *'|'*) group="${pkg//|/ }" ;;
      *)     group="$pkg" ;;
    esac
    # shellcheck disable=SC2086
    real="$(resolve_pkg $group)"
    pkg_installed "$real" || printf '%s\n' "$real"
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

# 版本判定唯一真相源：预发布后缀识别 + 语义化版本数值比较。
# 约定：正式版标签形如 vX.Y.Z（允许补丁段缺失）或用元数据（v0.5.14+build）；
# 带 rc/alpha/beta/pre/dev/SNAPSHOT 后缀、或 `X.Y.Z-任意字` 的一律算预发布，
# 只有明确标 latest_release=1 才当正式版（GitHub 的 /releases/latest 口径）。
# 版本号逐段按数字比（0.10.0 > 0.9.0，不是字符串序）。
SEMVER_PY='
import re, sys
RC = re.compile(r"(?:^|[.~_+-])(rc|alpha|beta|pre|dev|snapshot)(?=[.~_+-]?[0-9]|$)", re.I)
VER = re.compile(r"^[vV]?(\d+)(?:\.(\d+))?(?:\.(\d+))?(?:\.(\d+))?$")
def norm(t):
    t = (t or "").strip()
    if not t or "-" in t: return None
    core = t.split("+", 1)[0]
    m = VER.match(core)
    if not m: return None
    g = [int(x) if x else 0 for x in m.groups()]
    while len(g) > 3 and g[-1] == 0: g.pop()
    return tuple(g)
def verdict(line):
    # 输入：<tag>\t<latest_release 标记 0/1>；输出：stable / prerelease / invalid
    parts = line.rstrip("\n").split("\t")
    tag = parts[0]; latest = len(parts) > 1 and parts[1].strip() == "1"
    if not tag or "-" in tag or RC.search(tag.split("+", 1)[0]):
        return "prerelease"
    return "stable" if (latest or norm(tag)) else "invalid"
mode = sys.argv[1]
if mode == "classify":
    for line in sys.stdin: print(verdict(line))
elif mode == "sortkey":
    for line in sys.stdin:
        parts = line.rstrip("\n").split("\t")
        k = norm(parts[0])
        if k is None: continue
        # 每段高位补零再拼成同宽度字符串，保证 0.10.0 > 0.9.0 且排序稳定。
        print(".".join("%06d" % x for x in k) + "\t" + parts[0])
'

# 从“标签<tab>标记”清单里挑出最新的正式版标签。
# 标准输入：每行 <tag> 或 <tag><TAB>latest_release(0/1)
# 标准输出：挑中的最新正式版标签；没有则无输出、返回 1。
select_latest_tag() {
  local tmp
  tmp="$(mktemp 2>/dev/null)" || return 1
  # 先规范化输入（去 refs/tags/、补 v、去首尾空白），再判定与排序。
  while IFS= read -r line; do
    local t="${line%%$'\t'*}" f=""
    case "$line" in *$'\t'*) f="${line#*$'\t'}" ;; esac
    t="$(normalize_tag "$t")"
    if [ -n "$f" ]; then printf '%s\t%s\n' "$t" "$f"; else printf '%s\n' "$t"; fi
  done > "$tmp"
  local ok_tags
  ok_tags="$(python3 -c "$SEMVER_PY" classify < "$tmp" | paste -d'\t' "$tmp" - \
    | awk -F'\t' '$NF=="stable"{print $1}')"
  rm -f "$tmp" 2>/dev/null || true
  [ -n "$ok_tags" ] || return 1
  printf '%s\n' "$ok_tags" \
    | python3 -c "$SEMVER_PY" sortkey 2>/dev/null \
    | sort -V | tail -n1 | cut -f2-
}

# API 请求统一入口：配了 token 就带上，匿名配额 60 次/小时，带 token 5000 次/小时。
# 公开仓库用只读 token 即可；没有 token 也照常工作（失败走 git 标签兜底）。
api_get() {
  local tok="${GITHUB_TOKEN:-${GH_TOKEN:-}}" url="$1" tmo="${2:-20}"
  if [ -n "$tok" ]; then
    curl -fsSL --max-time "$tmo" -H 'Accept: application/vnd.github+json' \
      -H "Authorization: Bearer $tok" "$url" 2>/dev/null
  else
    curl -fsSL --max-time "$tmo" -H 'Accept: application/vnd.github+json' "$url" 2>/dev/null
  fi
}

latest_release_json() { api_get "$API_BASE/releases/latest" 20; }

# 标签规范化：接受 0.5.14 / V0.5.14 / refs/tags/... / v0.5.14 等写法。
# 纯版本号补 v 前缀；分支名（如 main）原样返回，交给源码路径使用。
normalize_tag() {
  local t="$1"
  t="${t#refs/tags/}"
  t="$(printf '%s' "$t" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
  case "$t" in
    V[0-9]*) printf 'v%s\n' "${t#V}" ;;
    v*) printf '%s\n' "$t" ;;
    [0-9]*) printf 'v%s\n' "$t" ;;
    *) printf '%s\n' "$t" ;;
  esac
}

# 给显式 --version 补全版本号：GitHub Release 的标签一律带 v。
explicit_tag() { normalize_tag "$VERSION_ARG"; }

resolve_version() {
  # 显式指定：原样使用（不查 API，见 download_prebuilt）。
  if [ -n "$VERSION_ARG" ]; then explicit_tag; return 0; fi

  # 正式版发现：API 优先（能拿到 latest 标记），失败再退 git 标签。
  local json tag
  json="$(latest_release_json)"
  if [ -n "$json" ]; then
    tag="$(json_get "$json" tag_name)"
    # /releases/latest 只会返回正式版，但仍过一遍预发布判定防平台数据异常。
    if [ -n "${tag:-}" ]; then
      if printf '%s\t1\n' "$tag" | python3 -c "$SEMVER_PY" classify 2>/dev/null \
          | grep -qx stable; then
        printf '%s\n' "$tag"; return 0
      fi
      warn "Release API 返回的 ${tag} 是预发布/非正式版号，改从 git 标签挑。" >&2
    fi
  else
    warn "Release API 限流或不可用（GitHub 匿名请求每小时 60 次，多人共用出口很快用完）。" >&2
  fi

  warn "改从 git 标签挑最新正式版（自动排除 rc/alpha/beta 等预发布）。" >&2
  local tags
  tags="$(GIT_TERMINAL_PROMPT=0 git ls-remote --tags --refs "$REPO_URL" 2>/dev/null \
    | sed 's#.*refs/tags/##')"
  if [ -z "$tags" ]; then
    warn "git 标签也拉不到（网络或仓库问题）。" >&2
    return 1
  fi
  tag="$(printf '%s\n' "$tags" | select_latest_tag)" || {
    warn "git 标签里没有任何正式版（只有预发布或格式不认识）。" >&2
    return 1
  }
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

  # 真机实测：sh.rustup.rs 的执行过程会往 stdout 打十几行
  # `cargo:rerun-if-env-changed=...` / `CFLAGS... = None`，乍看像本脚本编译出问题。
  # 更糟的是 `curl | sh` 的退出码取的是 sh，curl 下载失败会被当成安装成功。
  # 改成先独立下载校验，再执行，且把安装过程输出收进日志，屏幕上只留结论。
  local n=1 rc=0
  wrkdir "$WORK_DIR"
  local rlog="$WORK_DIR/rustup.log"
  while [ "$n" -le 3 ]; do
    if curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs -o "$WORK_DIR/rustup-init.sh"; then
      if sh "$WORK_DIR/rustup-init.sh" -y --profile minimal --default-toolchain stable --no-modify-path >"$rlog" 2>&1; then
        rc=0
        break
      fi
      rc=$?
      say "  rustup 安装失败（rc=$rc），日志：$rlog"
    else
      rc=$?
      say "  下载 rustup 安装脚本失败（rc=$rc）。"
    fi
    warn "rustup 安装第 $n 次失败，2 秒后重试……"
    sleep 2
    n=$((n + 1))
  done
  if [ "$rc" -ne 0 ]; then
    say "  rustup 日志最后 20 行："
    tail -20 "$rlog" 2>/dev/null | sed 's/^/    /'
  fi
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
  local log="$WORK_DIR/build.log"
  wrkdir "$WORK_DIR"
  ( cd "$src" && CARGO_TARGET_DIR="$target" cargo build --release --workspace ) \
    2>&1 | tee "$log"
  rc=${PIPESTATUS[0]}
  # 成功时只留一行结论和警告数，完整输出回看日志即可（build.rs 的检查日志在真机上会刷几十行）。
  say "  完整编译日志：$log"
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
  local rime_pkg
  rime_pkg="$(resolve_pkg librime1 librime1t64)"
  [ -n "$librime" ] || librime="$(dpkg -L "$rime_pkg" 2>/dev/null | awk '/\/librime\.so\.1$/{print; exit}')"
  if [ -z "$librime" ] || [ ! -f "$librime" ]; then
    die "找不到 librime.so.1（${rime_pkg} 没装？）。" \
"补装：sudo apt-get install -y ${rime_pkg} patchelf，然后重跑（编译结果还在，只会重摆目录）。"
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
# 预编译包候选：命名由 .github/workflows/build-linux.yml 固定。
# 下载地址是可以直接拼出来的（releases/download/<tag>/<asset>），不需要 API。
prebuilt_candidates() {
  printf '%s\n' \
    "SanXiaoYao-Linux-$1.tar.gz" \
    "SanXiaoYao-Linux-$1.tgz"
}

prebuilt_url() { printf '%s/%s/%s\n' "$DL_BASE" "$1" "$2"; }

# 资产是否存在：GitHub 对已发布资产 302 到 S3，HEAD 比 GET 便宜。
asset_exists() {
  local code
  code="$(curl -fsS -I -L -o /dev/null -w '%{http_code}' --max-time 20 "$1" 2>/dev/null)" || return 1
  case "$code" in 200|206|302|303|307|308) return 0 ;; *) return 1 ;; esac
}

# 可选：拿 Release 里的 SHA-256。只有 API 正常时才有；失败不影响安装（显式版本
# 模式本来就不依赖 API）。空输出 = 没有记录。
release_digest_for() {
  api_get "$API_BASE/releases/tags/$1" 8 \
    | python3 -c 'import json,sys
try: d=json.load(sys.stdin)
except Exception: sys.exit(0)
for a in d.get("assets") or []:
    if a.get("name")==sys.argv[1]:
        print(a.get("digest") or ""); break' "$2" 2>/dev/null
}

download_prebuilt() {
  step "第 3 步：下载官方预编译包（不装 Rust、不编译）"
  local tag="${1:-${RESOLVED_REF:-}}"
  [ -n "$tag" ] || die "内部错误：预编译模式没拿到版本号。" "带 --version vX.Y.Z 重跑。"

  # 找包：直接按固定命名拼 URL，HEAD 探测。显式 --version 不查 API，
  # 避免 GitHub 匿名 API 限流（每小时 60 次，共用出口很快就 403）。
  local name url cand found=0
  while IFS= read -r cand; do
    url="$(prebuilt_url "$tag" "$cand")"
    if asset_exists "$url"; then name="$cand"; found=1; break; fi
  done < <(prebuilt_candidates "$tag")

  if [ "$found" -eq 0 ]; then
    if [ "$EXPLICIT_PREBUILT" -eq 1 ]; then
      die "版本 ${tag} 的 Release 里没有官方 Linux 预编译包（试过：$(prebuilt_candidates "$tag" | paste -sd' / ' -)）。" \
"1) 发布页确认这个版本有没有 Linux 包：https://github.com/$REPO_SLUG/releases/tag/${tag}
2) 换最新版：去掉 --version 重跑；
3) 或改用源码编译：去掉 --prebuilt。"
    fi
    warn "版本 ${tag} 没有预编译包，自动改为源码编译。"
    USE_PREBUILT=0
    return 1
  fi
  say "  安装包：$name（版本 $tag）"
  say "  下载地址：$url"

  local digest=""
  digest="$(release_digest_for "$tag" "$name")" || true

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
3) 也可浏览器手动下载：https://github.com/$REPO_SLUG/releases
4) 下载后重跑（脚本会自动重下）。"
  fi
  say "  下载完成：$(du -h "$tmp/$name" | awk '{print $1}')"

  local sha_ok=0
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
    sha_ok=1
    ok "SHA-256 校验通过（与 Release 记录一致）"
  else
    warn "没查到该 Release 的 SHA-256（API 限流或该版本未记录），跳过校验。"
  fi

  say "  解压中……"
  local unpack="$tmp/unpack"
  mkdir -p "$unpack"
  local log="$tmp/extract.err" unrc=0
  case "$name" in
    *.tar.gz|*.tgz)
      # --no-same-owner：容器 / 受限 root 里没有 CAP_CHOWN 时，tar 默认要把
      # 文件属主改成打包时的 uid（例如 1001），于是报
      #   tar: Cannot change ownership to uid 1001, gid 1001: Operation not permitted
      # 这不是包坏了，也不需要保留属主；跳过 chown 就能正常解压。
      tar --no-same-owner -xzf "$tmp/$name" -C "$unpack" 2>"$log" || unrc=$?
      ;;
    *.zip)
      python3 - "$tmp/$name" "$unpack" 2>"$log" <<'PY' || unrc=$?
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z: z.extractall(sys.argv[2])
PY
      ;;
    *) die "不认识的安装包格式：$name" "改为源码方式（去掉 --prebuilt）。" ;;
  esac

  if [ "$unrc" -ne 0 ]; then
    say ""
    say "  解压工具的原始报错（原样保留）："
    if [ -s "$log" ]; then sed 's/^/    /' "$log"; else say "    （解压工具没有输出，退出码 $unrc）"; fi
    say ""
    if grep -qiE 'ownership|not permitted|chown|Operation not permitted' "$log" 2>/dev/null; then
      die "解压时改文件属主失败（tar 退出码 $unrc），不是安装包损坏。" \
"原因：当前环境不允许 chown（容器/受限 root 常见）。包本身是好的，重跑即可：
  1) 直接重跑同一条命令（本版本已自动加 tar --no-same-owner）；
  2) 仍不行就手动解压：tar --no-same-owner -xzf \"$tmp/$name\" -C 目标目录；
  3) 注意：脚本退出会把这处临时目录清掉，需要的话先 cp \"$tmp/$name\" 出来。${sha_ok:+（提示：SHA-256 已校验通过）}"
    elif grep -qiE 'no space|Cannot write|write error|disk full|ENOSPC' "$log" 2>/dev/null; then
      die "解压写盘失败（tar 退出码 $unrc）：磁盘空间不足或目录不可写。" \
"1) df -h 看空间（解压至少还要 700MB）；
2) 用 --tmp-dir 换到大盘目录后重跑；
3) 检查目标目录权限。"
    elif grep -qiE 'unexpected EOF|truncated|gzip: .*invalid|not in gzip format|Damaged' "$log" 2>/dev/null; then
      if [ "$sha_ok" -eq 1 ]; then
        die "解压失败（tar 退出码 $unrc），但 SHA-256 已校验通过——不是下载损坏。" \
"1) 换一个支持该压缩格式的解压工具后手动解压；
2) 把上面的原始报错发出来排查；
3) 也可改用源码方式（去掉 --prebuilt）。"
      else
        die "解压失败（tar 退出码 $unrc，像是包不完整/损坏）。" \
"1) 删掉临时目录重跑（脚本会重下并校验 SHA-256）；
2) 换网络再试；
3) 手动检查包：tar -tzf <安装包> | head"
      fi
    else
      die "解压失败（tar 退出码 $unrc，原因见上面的原始报错）。" \
"1) 按上面的原始报错对症处理（常见：空间不足、权限、压缩格式不支持）；
2) 也可改用源码方式（去掉 --prebuilt）。"
    fi
  fi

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
    local probe_work logdir out err probe_rc=0
    probe_work="$(mktemp -d 2>/dev/null)"
    logdir="$(mktemp -d 2>/dev/null)"
    out="$logdir/probe.out"
    err="$logdir/probe.err"
    # 不接管道：管道会让 $? 变成 sed 的退出码，探针真失败了也看不出来。
    ( cd "$pkg/visitor" && env -u SANXIAOYAO_RIME_LIB -u LD_LIBRARY_PATH ./rime_probe "$probe_work" ) \
      >"$out" 2>"$err" || probe_rc=$?
    if [ -s "$out" ]; then sed 's/^/    /' "$out"; fi
    rm -rf "$probe_work" 2>/dev/null || true
    if [ "$probe_rc" -eq 0 ]; then
      # 探针 stderr 里会有 librime 自己的试加载日志（例如先试系统 rime 失败、
      # 再回落到包内 librime.so.1）。退出码 0 说明最终用的是包内引擎，
      # 这些日志只是过程记录，不能当错误吓用户。
      if [ -s "$err" ]; then
        say "    ${C_YEL}[i]${C_END} 以下为探针内部日志（可忽略：已回落到包内 librime，不影响结果）"
        sed 's/^/      /' "$err"
      fi
      ok "中文引擎探针通过（词库 + librime 都从包内加载）"
    else
      say "  ${C_RED}[X]${C_END} 中文引擎探针失败（退出码 $probe_rc）"
      if [ -s "$err" ]; then
        say "    探针 stderr（原样保留）："
        sed 's/^/      /' "$err"
      fi
      say "  怎么办：先跑 sanguai-check 看四项结论；仍不行把上面输出发出来。"
      rc=1
    fi
    rm -rf "$logdir" 2>/dev/null || true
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
"1) 直接指定版本（不需要 API）：... | bash -s -- --version vX.Y.Z
2) 配 GitHub Token 提高 API 配额（每分钟 60 次 → 5000 次/小时）：
     export GITHUB_TOKEN=ghp_xxxxxxxx（或 GH_TOKEN，只读公开仓库的 fine-grained token 即可）
3) 网络恢复后重跑；
4) 发布页核对：https://github.com/$REPO_SLUG/releases"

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
    if download_prebuilt "$RESOLVED_REF"; then
      INSTALL_SOURCE="prebuilt"
    else
      INSTALL_SOURCE="source"
    fi
  fi

  if [ "$USE_PREBUILT" -eq 0 ]; then
    ensure_git
    # 第 3 步 Rust 在前、第 4 步克隆在后，和屏幕上的步骤编号一致。
    ensure_rust
    clone_source "$RESOLVED_REF"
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
