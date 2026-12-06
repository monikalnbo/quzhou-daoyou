#!/usr/bin/env bash
# 《三小妖上岗》Linux 一键装环境 + 本地编译脚本（v0.5.9）
#
# 干净的 Ubuntu / Debian 上跑这一条：它装系统依赖、装 Rust、在本仓库里编 release，
# 最后摆出一个能直接跑的目录（四端 + 控制层 + start.sh）。
#
# 用法：
#   ./packaging/linux/install-build.sh             # 装依赖 → 装 Rust → 编译 → 摆好目录
#   ./packaging/linux/install-build.sh --check     # 只看：缺什么、该跑哪条 apt-get（不改系统）
#   ./packaging/linux/install-build.sh --deps      # 只装系统依赖，不编译
#   ./packaging/linux/install-build.sh --no-deps   # 依赖已装好，直接编译（CI / 二次运行）
#   ./packaging/linux/install-build.sh --help
#
# 依赖从哪来（不抄长名单）：
#   * 编译期：egui / winit / librime 构建要的头文件和 pkg-config 文件，逐条列在
#     下面的 BUILD_PKGS 里，每条为什么需要都写了注释；
#   * 运行期：编译完对摆好的**每个可执行文件真跑 `ldd`**，把解析到的每个 .so
#     反查 `dpkg -S` 得到 Debian 包名，逐个打印；有 `not found` 就红。
#     `--check` 也会打印这份运行时清单。
#
# 约定：
#   * root 跑：Rust 装到 /usr/local；普通用户跑：Rust 装进 ~/.cargo，编译不用 sudo。
#   * 编出的二进制靠 rpath `$ORIGIN`（以及游客端的 `$ORIGIN/lib`）找同目录 .so，
#     **不需要 LD_LIBRARY_PATH**；脚本自己也从不设置它。
#   * 可重复运行：装过的依赖、装过的 Rust、编过的东西再跑都不会坏。
#
# 产物：<仓库>/build/linux-local/SanXiaoYao-Linux/
#   跑 `.../start.sh --check` 自检，或 `.../start.sh` 起后台 + 控制层。
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
OUT_ROOT="${OUT_ROOT:-$REPO_ROOT/build/linux-local}"
PKG_DIR="$OUT_ROOT/SanXiaoYao-Linux"

say() { printf '%s\n' "$*"; }
hr() { say "--------------------------------------------------------------------"; }
die() { say "[X] $*" >&2; exit 1; }

usage() { sed -n '2,28p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; }

MODE="build"
WANT_DEPS=1
for arg in "$@"; do
  case "$arg" in
    -h|--help)  usage; exit 0 ;;
    --check)    MODE="check" ;;
    --deps)     MODE="deps" ;;
    --no-deps)  WANT_DEPS=0 ;;
    *) say "不认识的参数：$arg（--help 看用法）" >&2; exit 64 ;;
  esac
done

command -v apt-get >/dev/null 2>&1 \
  || die "本脚本只处理 Ubuntu / Debian（需要 apt-get）。其它发行版请自行装依赖后加 --no-deps。"
. /etc/os-release 2>/dev/null || true
say "系统：${PRETTY_NAME:-未知 Debian 系}"

# ── 编译期系统依赖（逐条写清为什么） ─────────────────────────────────────
BUILD_PKGS=(
  build-essential        # Rust 链接要 gcc / ld / libc 头
  pkg-config             # build.rs 用它找 x11 / wayland 的 .pc
  libx11-dev             # X11 窗口（winit x11 后端）
  libxcb1-dev            # X11 的 XCB 协议基础库
  libxcb-render0-dev     # XCB Render 扩展（egui 画字/图）
  libxcb-shape0-dev      # 窗口形状（无边框/异形窗）
  libxcb-xfixes0-dev     # 指针修复扩展（winit 光标）
  libxcursor-dev         # 光标主题
  libxrandr-dev          # 多显示器 / 分辨率
  libxi-dev              # XInput2 触摸与输入设备
  libxkbcommon-dev       # 键盘布局（Linux 输入法走 xkb）
  libwayland-dev         # Wayland 后端
  libgl1-mesa-dev        # OpenGL 上下文
  libssl-dev             # 网络栈的系统 SSL 头
  librime-dev            # A 版内嵌 Rime：编译期头文件
  librime1               # A 版内嵌 Rime：运行期 librime.so.1
  patchelf               # 改写随包 .so 的 RUNPATH
  python3                # Linux 版控制层（纯标准库）
  curl                   # 装 rustup / 自检探活
)

pkg_of() {
  # ldd 报的路径 → Debian 包名。必须先用**原路径**查：老 Ubuntu 的 dpkg 数据库
  # 记的是 /lib/... ，新系统记 /usr/lib/...；先 readlink -f 再查会在老系统上
  # 一路查空（run 47611547361 的 deb 反查就是这么全空的）。查不到才退回。
  local so="$1" owner
  owner="$(dpkg -S "$so" 2>/dev/null | awk -F: '{print $1}' | head -n1)"
  if [ -z "$owner" ]; then
    owner="$(dpkg -S "$(readlink -f "$so")" 2>/dev/null | awk -F: '{print $1}' | head -n1)"
  fi
  [ -n "$owner" ] && printf '%s\n' "$owner"
  return 0
}

runtime_pkgs_for() {
  # 输入若干 ELF；对每个跑 ldd，取 `=> /路径` 的解析结果，再用 dpkg -S 反查包名。
  # 输出：去重排序后的 Debian 包名，一行一个。
  [ "$#" -gt 0 ] || return 0
  command -v dpkg >/dev/null 2>&1 || return 0
  local elf so
  {
    for elf in "$@"; do
      [ -f "$elf" ] || continue
      # dpkg -S 查不到时退出码是 1；配上 set -e/pipefail 会静默退出
      # （run 47607975177 的 Item1-A 就是编译完整好之后卡在这里）。在 pkg_of 里吞掉。
      mapfile -t libs < <(ldd "$elf" 2>/dev/null | awk '/=> \//{print $3}')
      for so in "${libs[@]}"; do
        [ -f "$so" ] || continue
        pkg_of "$so" || true
      done
    done
  } | sed 's/,.*//' | sort -u
}

report_missing_libs() {
  # 打印缺口；全齐返回 0，有缺返回 1。
  local elf found=0
  for elf in "$@"; do
    [ -f "$elf" ] || continue
    if ldd "$elf" 2>&1 | grep -q 'not found'; then
      found=1
      say "  $elf 缺："
      ldd "$elf" 2>&1 | grep 'not found' | sed 's/^/    /'
    fi
  done
  return "$found"
}

apt_install_cmd() { say "sudo apt-get update && sudo apt-get install -y ${BUILD_PKGS[*]}"; }

collect_elves() {
  # 摆好的可执行文件（四端 + rime_probe），一行一个路径。
  local f
  for f in \
    "$PKG_DIR/visitor/sanguai-visitor" "$PKG_DIR/visitor/rime_probe" \
    "$PKG_DIR/merchant/sanguai-merchant" "$PKG_DIR/server/sanguai-server" \
    "$PKG_DIR/support/sanguai-support"; do
    [ -f "$f" ] && printf '%s\n' "$f"
  done
}

# ── --check：只体检，不改系统 ─────────────────────────────────────────────
do_check() {
  hr
  say "一、系统依赖（编译期，逐包检查）"
  local pkg missing=()
  for pkg in "${BUILD_PKGS[@]}"; do
    if dpkg -s "$pkg" >/dev/null 2>&1; then
      say "  [√] $pkg"
    else
      say "  [ ] $pkg  —— 没装"
      missing+=("$pkg")
    fi
  done
  if [ "${#missing[@]}" -gt 0 ]; then
    say
    say "要装的话，复制这一行："
    apt_install_cmd
  fi
  hr
  say "二、Rust 工具链"
  if command -v cargo >/dev/null 2>&1; then
    say "  [√] $(command -v cargo)（$(cargo --version 2>/dev/null || echo 版本读不出)）"
  else
    say "  [ ] 没装 cargo —— 脚本会用 rustup 装（root 到 /usr/local，普通用户到 ~/.cargo）"
  fi
  hr
  say "三、已编出的产物（有的话顺便查缺库 + 反查运行期系统包）"
  local elfs=() f
  while IFS= read -r f; do elfs+=("$f"); done < <(collect_elves)
  if [ "${#elfs[@]}" -eq 0 ]; then
    say "  还没编过（$PKG_DIR 里没有可执行文件）"
  else
    say "  已编出 ${#elfs[@]} 个："
    printf '    %s\n' "${elfs[@]}"
    if report_missing_libs "${elfs[@]}"; then
      say "  [√] 共享库都能找到（没有设置 LD_LIBRARY_PATH）"
      local rt
      rt="$(runtime_pkgs_for "${elfs[@]}")"
      say "  运行期系统包（由 ldd → dpkg -S 反查，逐个列出）："
      if [ -n "$rt" ]; then printf '%s\n' "$rt" | sed 's/^/    /'; else say "    （全部来自包内 .so）"; fi
    else
      say "  [X] 有缺库，见上；装完系统依赖再来"
    fi
  fi
  hr
  say "体检结束（--check 不改系统、不编译；去掉 --check 就是真跑）。"
}

install_deps() {
  if [ "$(id -u)" -eq 0 ]; then
    say "==== 装系统依赖（root） ===="
    apt-get update
    DEBIAN_FRONTEND=noninteractive apt-get install -y "${BUILD_PKGS[@]}"
  elif command -v sudo >/dev/null 2>&1; then
    say "==== 装系统依赖（sudo） ===="
    sudo apt-get update
    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y "${BUILD_PKGS[@]}"
  else
    die "不是 root 也没有 sudo：先手工装这些，再用 --no-deps 重跑： ${BUILD_PKGS[*]}"
  fi
}

ensure_rust() {
  if command -v cargo >/dev/null 2>&1 && command -v rustc >/dev/null 2>&1; then
    say "Rust 已就绪：$(cargo --version)，$(rustc --version)"
    return 0
  fi
  say "==== 用 rustup 装 Rust（stable，minimal） ===="
  if [ "$(id -u)" -eq 0 ]; then
    export RUSTUP_HOME="${RUSTUP_HOME:-/usr/local/rustup}"
    export CARGO_HOME="${CARGO_HOME:-/usr/local/cargo}"
  else
    export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
    export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
  fi
  mkdir -p "$CARGO_HOME" "$RUSTUP_HOME"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path
  export PATH="$CARGO_HOME/bin:$PATH"
  command -v cargo >/dev/null 2>&1 || die "rustup 装完还是找不到 cargo（PATH=$PATH）"
  say "Rust 装好：$(cargo --version)"
}

build_and_stage() {
  say "==== 编译（workspace，release） ===="
  cd "$REPO_ROOT"
  say "仓库：$REPO_ROOT"
  cargo build --release --workspace

  say "==== 摆目录：$PKG_DIR ===="
  # 只清自己摆出来的子目录，绝不 rm 整个 OUT_ROOT：CI 把 OUT_ROOT 指到
  # 仓库外的共享临时目录时，少删一层比多删一层安全（Linux 版 CI 的教训）。
  [ -n "$PKG_DIR" ] && [ "$PKG_DIR" != "/" ] || die "PKG_DIR 异常：$PKG_DIR"
  rm -rf "$PKG_DIR"
  mkdir -p "$PKG_DIR"
  local d
  for d in visitor merchant server support; do mkdir -p "$PKG_DIR/$d"; done

  cp target/release/sanguai-visitor  "$PKG_DIR/visitor/"
  cp target/release/rime_probe       "$PKG_DIR/visitor/"
  cp target/release/sanguai-merchant "$PKG_DIR/merchant/"
  cp target/release/sanguai-server   "$PKG_DIR/server/"
  cp target/release/sanguai-support  "$PKG_DIR/support/"

  # prefer-dynamic：libstd 与 workspace 的 .so 跟着走，靠 $ORIGIN rpath 找。
  local libdir std_so
  libdir="$(rustc --print target-libdir)"
  std_so="$(ls "$libdir"/libstd-*.so | sed -n 1p)"
  say "libstd：$std_so"
  for d in visitor merchant server support; do
    cp target/release/*.so "$PKG_DIR/$d/"
    cp "$std_so" "$PKG_DIR/$d/"
  done

  # A 版中文引擎：librime + 依赖闭包放 visitor/lib/，既可 dlopen 也自带依赖。
  say "==== 收 librime 与它的依赖闭包 ===="
  local lib
  lib="$(ldconfig -p 2>/dev/null | awk '$1 == "librime.so.1" {print $NF; exit}')"
  [ -n "$lib" ] || lib="$(dpkg -L librime1 2>/dev/null | awk '/\/librime\.so\.1$/ {print; exit}')"
  [ -n "$lib" ] && [ -f "$lib" ] || die "找不到 librime.so.1（librime1 没装上？）"
  mkdir -p "$PKG_DIR/visitor/lib"
  cp -L "$lib" "$PKG_DIR/visitor/lib/librime.so.1"
  ldd "$lib" | awk '/=> \//{print $3}' | while IFS= read -r so; do
    [ -f "$so" ] || continue
    case "$(basename "$so")" in
      libc.so*|libm.so*|libstdc++.so*|libgcc_s.so*|libpthread.so*|libdl.so*|librt.so*|ld-linux*) continue ;;
    esac
    cp -L "$so" "$PKG_DIR/visitor/lib/"
  done
  local so
  for so in "$PKG_DIR/visitor/lib/"*.so*; do
    patchelf --remove-rpath "$so" 2>/dev/null || true
    patchelf --set-rpath '$ORIGIN' "$so"
  done
  # dlopen 搜索用的是**调用方（exe）的 RUNPATH**，所以把 $ORIGIN/lib 补进游客端和
  # rime_probe，这样它从 exe 同目录找不到 librime 时能找到 exe/lib/librime.so.1。
  patchelf --add-rpath '$ORIGIN/lib' "$PKG_DIR/visitor/sanguai-visitor"
  patchelf --add-rpath '$ORIGIN/lib' "$PKG_DIR/visitor/rime_probe"

  # 控制层：纯标准库 python3，拷源码；start.sh 优先用打包二进制，没有就 python3。
  mkdir -p "$PKG_DIR/control_layer"
  cp control_layer/main.py control_layer/README.md "$PKG_DIR/control_layer/"

  cp scripts/linux-package/start.sh scripts/linux-package/README.txt "$PKG_DIR/"
  cp LICENSE "$PKG_DIR/"
  mkdir -p "$PKG_DIR/third-party"
  cp visitor/licenses/* "$PKG_DIR/third-party/"

  chmod +x "$PKG_DIR/start.sh" "$PKG_DIR/visitor/rime_probe" \
    "$PKG_DIR/visitor/sanguai-visitor" "$PKG_DIR/merchant/sanguai-merchant" \
    "$PKG_DIR/server/sanguai-server" "$PKG_DIR/support/sanguai-support"

  say "==== 运行期依赖：对每个可执行文件真跑 ldd ===="
  local elfs=()
  while IFS= read -r f; do elfs+=("$f"); done < <(collect_elves)
  if ! report_missing_libs "${elfs[@]}"; then
    die "有可执行文件缺共享库（见上）：本次装的系统依赖不够"
  fi
  say "  [√] 全部可执行文件的共享库都找得到（未设置 LD_LIBRARY_PATH）"
  local rt
  rt="$(runtime_pkgs_for "${elfs[@]}")"
  if [ -n "$rt" ]; then
    say "  这些系统包对应真实链接到的 .so（ldd → dpkg -S 反查）："
    printf '%s\n' "$rt" | sed 's/^/    /'
  else
    say "  （全部来自包内 .so，无额外系统包）"
  fi

  # 中文引擎从包内加载：rime_probe 不设 SANXIAOYAO_RIME_LIB、不设 LD_LIBRARY_PATH，
  # 只靠 exe 自己的 $ORIGIN 找同目录 librime.so.1，部署一份词库再打三个词。
  say "==== 中文引擎（包内 librime）探针 ===="
  local probe_work rc=0
  probe_work="$(mktemp -d)"
  ( cd "$PKG_DIR/visitor" && env -u SANXIAOYAO_RIME_LIB -u LD_LIBRARY_PATH \
      ./rime_probe "$probe_work" ) 2>&1 | sed 's/^/  /' || rc=$?
  rm -rf "$probe_work"
  [ "$rc" -eq 0 ] || die "rime_probe 失败（退出码 $rc）：包里 librime 没加载起来"
  say "  [√] rime_probe 全部通过（nihao→你好 / 翻页 / menpiao→票，均来自包内 librime）"
}

main() {
  case "$MODE" in
    check) do_check; exit 0 ;;
    deps)  install_deps; exit 0 ;;
  esac
  if [ "$WANT_DEPS" -eq 1 ]; then install_deps; else say "跳过系统依赖（--no-deps）"; fi
  ensure_rust
  build_and_stage
  hr
  say "完成。产物在：$PKG_DIR"
  say "自检：  $PKG_DIR/start.sh --check"
  say "启动：  $PKG_DIR/start.sh"
  say "（界面端需要图形环境；无显示器的机器上四端会打印缺 DISPLAY 后退出，属正常。）"
}

main
