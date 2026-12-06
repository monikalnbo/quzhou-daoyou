#!/usr/bin/env bash
# 《三小妖上岗》Linux .deb 打包脚本（v0.5.9）
#
# 前置：已经在仓库根目录 `cargo build --release --workspace` 编过；控制层
# 在 `control_layer/dist/sanguai-control`（没有就退回用 python3 跑 main.py）。
# 本脚本只做「摆文件树 + 写 DEBIAN 控制文件 + dpkg-deb 打包 + 自检」，不编译。
#
# 用法：
#   packaging/linux/build-deb.sh [输出目录，默认 dist-deb]
#   产物：<输出目录>/sanguai_<版本>_amd64.deb
#
# 设计要点：
#   * 四个界面端 + 后台 + 控制层全在 /usr/lib/sanguai/，`/usr/bin` 下只有
#     四个薄壳启动器（exec 精确路径，不受 $PATH / 当前目录影响）。
#   * Depends **不是抄的**：对要装进去的每个 ELF 跑 `ldd`，把解析到的 .so 用
#     `dpkg -S` 反查包名，再排除包内自带（rime 闭包 / libstd / libsanguai_*）
#     与 base 包，得到 Depends。见 emit_depends。
#   * .so 一律不打包进 deb（库由 Depends 里的系统包提供）；唯一例外是
#     librime 及其依赖闭包（系统源里没有稳定版本，必须随包，放 /usr/lib/sanguai/lib）。
#   * postinst / prerm 只做 ldconfig 与 desktop 缓存刷新；**卸载不删用户配置**
#     （配置在 $XDG_CONFIG_HOME/sanxiaoyao 或 /usr/lib/sanguai/control_layer/config.json，
#     prerm/postrm 都不碰）。
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

VERSION="${SANGUAI_VERSION:-}"
if [ -z "$VERSION" ]; then
  # 注意：仓库根的 Cargo.toml 是纯虚拟 workspace（没有 [package]/version 行），
  # 以前这里 grep 根清单会退出 1，套在 $( ) 里被 set -e 直接掐死、整步静默失败。
  # 所以按「真实 crate 清单」取，取不到也给出声。
  for manifest in domain/Cargo.toml application/Cargo.toml server/Cargo.toml; do
    [ -f "$manifest" ] || continue
    VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$manifest" | head -n1)"
    [ -n "$VERSION" ] && break
  done
fi
[ -n "$VERSION" ] || {
  echo "读不出版本号：可在仓库根目录运行，或设 SANGUAI_VERSION=x.y.z" >&2
  exit 1
}
printf '版本：%s\n' "$VERSION"
ARCH="amd64"
OUT_DIR="${1:-dist-deb}"
STAGE="$OUT_DIR/stage"
DEB="$OUT_DIR/sanguai_${VERSION}_${ARCH}.deb"
APPDIR="usr/lib/sanguai"

say() { printf '%s\n' "$*"; }

# ── 0. 前置检查：产物在不在 ───────────────────────────────────────────────
need=(
  target/release/sanguai-visitor target/release/rime_probe
  target/release/sanguai-merchant target/release/sanguai-server target/release/sanguai-support
)
for f in "${need[@]}"; do
  [ -f "$f" ] || { echo "缺 $f：先 cargo build --release --workspace" >&2; exit 1; }
done
CTRL_BIN="control_layer/dist/sanguai-control"
[ -f "$CTRL_BIN" ] || say "提示：没有 $CTRL_BIN，控制层将用 python3 跑 main.py（Depends 会加 python3）"

# ── 1. 摆文件树 ───────────────────────────────────────────────────────────
say "==== 摆文件树：$STAGE/$APPDIR ===="
rm -rf "$STAGE"
# 清掉上一次构建留下的 .deb：否则后面 `ls dist-deb/sanguai_*_amd64.deb` 可能
# 拿到旧包，验收的就是旧东西。
rm -f "$OUT_DIR"/sanguai_*_amd64.deb
mkdir -p "$STAGE/DEBIAN" \
  "$STAGE/$APPDIR/"{visitor,merchant,server,support,control_layer,lib} \
  "$STAGE/usr/bin" \
  "$STAGE/usr/share/applications" \
  "$STAGE/usr/share/icons/hicolor/256x256/apps" \
  "$STAGE/usr/share/doc/sanguai"

for d in visitor merchant server support; do
  mkdir -p "$STAGE/$APPDIR/$d"
done
cp target/release/sanguai-visitor  "$STAGE/$APPDIR/visitor/"
cp target/release/rime_probe       "$STAGE/$APPDIR/visitor/"
cp target/release/sanguai-merchant "$STAGE/$APPDIR/merchant/"
cp target/release/sanguai-server   "$STAGE/$APPDIR/server/"
cp target/release/sanguai-support  "$STAGE/$APPDIR/support/"

# prefer-dynamic：libstd 与 workspace 的 .so 放在各端同目录（rpath $ORIGIN 能找到）。
LIBDIR="$(rustc --print target-libdir)"
STD_SO="$(ls "$LIBDIR"/libstd-*.so | sed -n 1p)"
for d in visitor merchant server support; do
  cp target/release/*.so "$STAGE/$APPDIR/$d/"
  cp "$STD_SO" "$STAGE/$APPDIR/$d/"
done

# librime + 依赖闭包 → /usr/lib/sanguai/lib（游客端 exe 已带 RUNPATH $ORIGIN/lib）。
say "==== 收 librime 闭包 → $APPDIR/lib ===="
lib="$(ldconfig -p 2>/dev/null | awk '$1 == "librime.so.1" {print $NF; exit}')"
[ -n "$lib" ] || lib="$(dpkg -L librime1 2>/dev/null | awk '/\/librime\.so\.1$/ {print; exit}')"
[ -n "$lib" ] && [ -f "$lib" ] || { echo "找不到 librime.so.1（librime1 没装？）" >&2; exit 1; }
cp -L "$lib" "$STAGE/$APPDIR/lib/librime.so.1"
env -u LD_LIBRARY_PATH ldd "$lib" | awk '/=> \//{print $3}' | while IFS= read -r so; do
  [ -f "$so" ] || continue
  case "$(basename "$so")" in
    libc.so*|libm.so*|libstdc++.so*|libgcc_s.so*|libpthread.so*|libdl.so*|librt.so*|ld-linux*) continue ;;
  esac
  # liblzma / libunwind 是 Ubuntu 的「平台库」（Essential:yes 层级），系统包
  # 一定自带；copylibs 那种策略也把它们留在系统里。跟 libc 同类，不往包里拷。
  case "$(basename "$so")" in
    liblzma.so*|libunwind.so*) continue ;;
  esac
  cp -L "$so" "$STAGE/$APPDIR/lib/"
done
for so in "$STAGE/$APPDIR/lib/"*.so*; do
  patchelf --remove-rpath "$so" 2>/dev/null || true
  patchelf --set-rpath '$ORIGIN' "$so"
done
# dlopen 搜索用调用方 RUNPATH：游客端与 rime_probe 都补 $ORIGIN/lib。
patchelf --add-rpath '$ORIGIN/lib' "$STAGE/$APPDIR/visitor/sanguai-visitor"
patchelf --add-rpath '$ORIGIN/lib' "$STAGE/$APPDIR/visitor/rime_probe"
# 程序自己的查找顺序里还有「exe 同目录的 lib/」这一档（visitor/src/rime/dylib.rs），
# tar 包里 librime 就摆在 visitor/lib/，deb 里它挪到了上一级的 $APPDIR/lib。
# 加一个 dpkg 管的符号链接，让这一档照旧命中，不用依赖 RUNPATH 兜底。
ln -snf ../lib "$STAGE/$APPDIR/visitor/lib"

# 控制层
if [ -f "$CTRL_BIN" ]; then
  cp "$CTRL_BIN" "$STAGE/$APPDIR/control_layer/sanguai-control"
  chmod 755 "$STAGE/$APPDIR/control_layer/sanguai-control"
  CTRL_NEEDS_PY=0
else
  CTRL_NEEDS_PY=1
fi
cp control_layer/main.py control_layer/README.md "$STAGE/$APPDIR/control_layer/"

# 文档 / 第三方许可
cp LICENSE CHANGELOG.md "$STAGE/usr/share/doc/sanguai/" 2>/dev/null || cp LICENSE "$STAGE/usr/share/doc/sanguai/"
cp visitor/licenses/* "$STAGE/usr/share/doc/sanguai/"
cat > "$STAGE/usr/share/doc/sanguai/README.zh-CN.md" <<'DOC'
# 三小妖上岗（Linux 版）

四个界面端：游客端、商家端、客服端、后台服务；外加控制层（模型调用 / 路由 / 限流 / 统计）。

## 安装后怎么用

| 命令 | 作用 |
|------|------|
| `sanguai-visitor`  | 游客端（需要桌面环境） |
| `sanguai-merchant` | 商家端（需要桌面环境） |
| `sanguai-support`  | 客服端（需要桌面环境） |
| `sanguai-server`   | 后台服务；`sanguai-server --headless` 无界面模式 |
| `sanguai`          | 起后台 + 控制层（默认端口 8642 / 8650） |
| `sanguai-check`    | 自检：共享库、控制层、后台探活 |

也可以在应用菜单里找到对应图标。端口被占：`SANGUAI_PORT=8643 sanguai-server --headless`。
中文显示成方块：`sudo apt-get install -y fonts-noto-cjk`。

程序安装在 `/usr/lib/sanguai/`；用户配置保存在 `~/.config/sanxiaoyao/`，
**卸载程序不会删除这些配置**。

## 授权

个人非商业使用免费；禁止修改与再分发；商业使用须事先书面授权并支付授权费。
详见 `/usr/share/doc/sanguai/LICENSE`。
DOC

# 图标：仓库里只有 PNG。256 的桌面规范图标用 group.png 现缩，
# 没有 ImageMagick 就退而用 IMG2ICON / python3-PIL，再不行用原图。
ICON_SRC="assets/group.png"
ICON_DST="$STAGE/usr/share/icons/hicolor/256x256/apps/sanguai.png"
if command -v convert >/dev/null 2>&1; then
  convert "$ICON_SRC" -resize 256x256 "$ICON_DST"
elif command -v python3 >/dev/null 2>&1 && python3 -c 'import PIL' 2>/dev/null; then
  python3 - "$ICON_SRC" "$ICON_DST" <<'PY'
import sys
from PIL import Image
Image.open(sys.argv[1]).convert("RGBA").resize((256, 256), Image.LANCZOS).save(sys.argv[2])
PY
else
  cp "$ICON_SRC" "$ICON_DST"
fi

# /usr/bin 启动器：薄壳，exec 精确路径。
for pair in \
  "sanguai-visitor:visitor/sanguai-visitor:游客端" \
  "sanguai-merchant:merchant/sanguai-merchant:商家端" \
  "sanguai-support:support/sanguai-support:客服端" \
  "sanguai-server:server/sanguai-server:后台服务"; do
  IFS=: read -r name rel _ <<<"$pair"
  cat > "$STAGE/usr/bin/$name" <<SH
#!/bin/sh
# 三小妖上岗 —— $(basename "$rel") 启动器（安装时生成）
exec /usr/lib/sanguai/$rel "\$@"
SH
  chmod 755 "$STAGE/usr/bin/$name"
done

cat > "$STAGE/usr/bin/sanguai" <<'SH'
#!/bin/sh
# 三小妖上岗：起后台 + 控制层（Ctrl+C 一起退）
set -u
PREFIX=/usr/lib/sanguai
PORT="${SANGUAI_PORT:-8642}"
CONTROL_PORT="${SANGUAI_CONTROL_PORT:-8650}"
# /usr/lib/sanguai 是 root 只读装的，sled 库不能往那儿写：默认落到用户数据目录。
if [ -z "${SANXIAOYAO_DATA_DIR:-}" ]; then
  SANXIAOYAO_DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/sanguai"
  export SANXIAOYAO_DATA_DIR
fi
mkdir -p "$SANXIAOYAO_DATA_DIR" 2>/dev/null || true
CTRL_CFG="$SANXIAOYAO_DATA_DIR/control-layer-config.json"
"$PREFIX/server/sanguai-server" --headless &
srv=$!
if [ -x "$PREFIX/control_layer/sanguai-control" ]; then
  "$PREFIX/control_layer/sanguai-control" --config "$CTRL_CFG" &
else
  python3 "$PREFIX/control_layer/main.py" --config "$CTRL_CFG" &
fi
ctl=$!
trap 'kill "$srv" "$ctl" 2>/dev/null; wait "$srv" "$ctl" 2>/dev/null' INT TERM EXIT
echo "后台：http://127.0.0.1:$PORT/healthz ；控制层：http://127.0.0.1:$CONTROL_PORT/healthz"
wait "$srv"
SH
chmod 755 "$STAGE/usr/bin/sanguai"

cat > "$STAGE/usr/bin/sanguai-check" <<'SH'
#!/bin/sh
# 三小妖上岗：安装后自检（共享库 / 控制层 / 后台 /healthz）
set -u
PREFIX=/usr/lib/sanguai
rc=0
for b in visitor/sanguai-visitor merchant/sanguai-merchant server/sanguai-server support/sanguai-support; do
  [ -x "$PREFIX/$b" ] || { echo "[X] 缺 $PREFIX/$b"; rc=1; }
  if ldd "$PREFIX/$b" 2>&1 | grep -q 'not found'; then
    echo "[X] $b 缺共享库："; ldd "$PREFIX/$b" | grep 'not found'; rc=1
  fi
done
[ "$rc" -eq 0 ] && echo "[√] 四个可执行文件共享库齐全（未设 LD_LIBRARY_PATH）"
if [ -x "$PREFIX/control_layer/sanguai-control" ]; then
  "$PREFIX/control_layer/sanguai-control" --selftest && echo "[√] 控制层自检通过" || { echo "[X] 控制层自检失败"; rc=1; }
elif command -v python3 >/dev/null 2>&1; then
  python3 "$PREFIX/control_layer/main.py" --selftest && echo "[√] 控制层自检通过" || { echo "[X] 控制层自检失败"; rc=1; }
fi
port="${SANGUAI_CHECK_PORT:-$((20000 + $$ % 20000))}"
tmp="$(mktemp -d)"
# 数据目录必须显式指到临时目录：后台默认把 sled 库落在「可执行文件同目录/data」，
# 而安装后那是 /usr/lib/sanguai/server（root 只读），普通用户跑自检会因打不开库
# 直接 panic 退出——load 得到、/healthz 却起不来（run 47612098256 就是这么红的）。
( cd "$PREFIX/server" && SANGUAI_HEADLESS=1 SANGUAI_PORT="$port" \
  SANXIAOYAO_DATA_DIR="$tmp/data" \
  SANXIAOYAO_CONFIG_DIR="$tmp/config" SANXIAOYAO_EVENT_DIR="$tmp/events" \
  SANXIAOYAO_RECEIVED_EVENT_DIR="$tmp/received" exec "$PREFIX/server/sanguai-server" --headless ) >"$tmp/srv.out" 2>&1 &
pid=$!
ok=0
for _ in $(seq 1 60); do
  if curl -fsS --max-time 1 "http://127.0.0.1:$port/healthz" >/dev/null 2>&1; then ok=1; break; fi
  sleep 0.5
done
if [ "$ok" -eq 1 ]; then echo "[√] 后台 /healthz 正常（127.0.0.1:$port）"; else echo "[X] 后台没起来"; sed 's/^/    /' "$tmp/srv.out"; rc=1; fi
kill "$pid" 2>/dev/null; wait "$pid" 2>/dev/null
rm -rf "$tmp"
[ "$rc" -eq 0 ] && echo "PCK-CHECK OK" || echo "PCK-CHECK FAILED"
exit "$rc"
SH
chmod 755 "$STAGE/usr/bin/sanguai-check"

# desktop 入口（四端 + 一键起后台）
mk_desktop() {
  local bin="$1" name="$2" comment="$3" category="$4"
  cat > "$STAGE/usr/share/applications/$bin.desktop" <<EOF
[Desktop Entry]
Type=Application
Version=1.0
Name=$name
Comment=$comment
Exec=/usr/bin/$bin
Icon=sanguai
Terminal=false
Categories=$category;
StartupWMClass=$bin
EOF
}
mk_desktop sanguai-visitor  "三小妖上岗 · 游客端" "景区游客问答终端（内嵌中文输入法）" "Utility"
mk_desktop sanguai-merchant "三小妖上岗 · 商家端" "商家工作台" "Office"
mk_desktop sanguai-support  "三小妖上岗 · 客服端" "客服工作台" "Office"
mk_desktop sanguai          "三小妖上岗 · 后台"   "起 Rust 后台与控制层（无界面）" "System"

# ── 2. Depends：对装进去的每个 ELF 跑 ldd，反查 Debian 包名 ──────────────
say "==== 由 ldd + dpkg -S 反查 Depends ===="
# dpkg -S 要用**ldd 报出来的原路径**去查：老 Ubuntu 的 dpkg 数据库里记的是
# /lib/... ，新系统记的是 /usr/lib/...，先 readlink -f 再查会在老系统上一路查空
# （run 47611547361 的 Item1-B 就是这么全空的）。原路径查不到才退回 readlink。
pkg_of() {
  local so="$1" owner
  owner="$(dpkg -S "$so" 2>/dev/null | awk -F: '{print $1}' | head -n1)"
  if [ -z "$owner" ]; then
    owner="$(dpkg -S "$(readlink -f "$so")" 2>/dev/null | awk -F: '{print $1}' | head -n1)"
  fi
  [ -n "$owner" ] && printf '%s\n' "$owner"
  return 0
}
mapfile -t ELVES < <(find "$STAGE/$APPDIR" -type f -perm -u+x | sort)
say "  待查 ELF：${#ELVES[@]} 个"
ALL_PKGS="$(
  for elf in "${ELVES[@]}"; do
    # 跑 ldd 前先剥掉 LD_LIBRARY_PATH：CI runner 上它可能指着别处的库，
    # 那会把「运行时其实找不到、要装系统包才有」的依赖解析成包内已有，
    # 反查出来的 Depends 就漏了。要的是目标机器上的真实解析结果。
    # 别用 `while read`：管道最后一段在子 shell 里，命令替换里 set -e 的语义
    # 一绕就可能整段静默失联；这里用数组接住再逐行处理。
    mapfile -t libs < <(env -u LD_LIBRARY_PATH ldd "$elf" 2>/dev/null | awk '/=> \//{print $3}')
    for so in "${libs[@]}"; do
      # 同 install-build.sh：dpkg -S 查不到会返回 1，`set -e -o pipefail` 下会把
      # 整个「反查 Depends」的子 shell 提前打断，必须吞掉这个退出码。
      pkg_of "$so" || true
    done
  done
)" || true
say "  解析到的库出现次数（前 10）："
printf '%s\n' "$ALL_PKGS" | sed '/^$/d' | sort | uniq -c | sort -rn | head -10 | sed 's/^/    /'
# dpkg 对「多包提供同一路径」会输出 "liba, libb"：拆开，逐个去重；
# 再排掉包内自带的 .so（librime 闭包）与 base 里必然存在的 libc6。
DEPS="$(
  printf '%s\n' "$ALL_PKGS" | tr ',' '\n' | sed 's/^ *//; s/ *$//' | while IFS= read -r p; do
    [ -n "$p" ] || continue
    case "$p" in
      librime*|libopencc*|libmarisa*|libyaml-cpp*|libleveldb*|libglog*) continue ;;
      # libc6 是每个系统必有的基础库；sun-java6/wine 之类也认它，不写进 Depends。
      # 其余（libgcc-s1、zlib1g、liblzma5、libunwind8…）一律按 ldd 实测写，
      # 少写一个都可能让目标机加载失败。
      libc6|libc6-dev|base-files|dpkg) continue ;;
    esac
    printf '%s\n' "$p"
  done | sort -u | paste -sd, -
)"
if [ "$CTRL_NEEDS_PY" -eq 1 ]; then DEPS="python3,${DEPS}"; fi
DEPS="${DEPS#,}"
# 空 Depends 不是「不需要」，而是「没查到」——dpkg 会照单全收打出一个装不上的包，
# 所以这里必须红，不给静默放行。
[ -n "$DEPS" ] || {
  echo "[X] Depends 反查结果为空：ldd/dpkg -S 没解析到任何系统库" >&2
  # 把「哪一步断的」直接摊开：ldd 到底解出了什么、dpkg -S 对同一个路径怎么说。
  sample="${ELVES[0]:-}"
  if [ -n "$sample" ]; then
    echo "---- 抽样 ELF：$sample ----" >&2
    env -u LD_LIBRARY_PATH ldd "$sample" 2>&1 | sed 's/^/    /' >&2 || true
    echo "---- dpkg -S 对 /lib/x86_64-linux-gnu/libc.so.6 ----" >&2
    dpkg -S /lib/x86_64-linux-gnu/libc.so.6 2>&1 | sed 's/^/    /' >&2 || true
    echo "---- dpkg -S 对 readlink 后的同一路径 ----" >&2
    dpkg -S "$(readlink -f /lib/x86_64-linux-gnu/libc.so.6)" 2>&1 | sed 's/^/    /' >&2 || true
  fi
  exit 1
}
say "  Depends = $DEPS"

# ── 3. DEBIAN 控制文件 ────────────────────────────────────────────────────
INSTALLED_SIZE="$(du -sk "$STAGE" | awk '{print $1}')"
cat > "$STAGE/DEBIAN/control" <<EOF
Package: sanguai
Version: $VERSION
Architecture: $ARCH
Maintainer: SanXiaoYao <2725854295@qq.com>
Installed-Size: $INSTALLED_SIZE
Depends: $DEPS
Section: utils
Priority: optional
Homepage: https://github.com/monikalnbo/quzhou-daoyou
Description: 三小妖上岗 —— 衢州文旅导览桌面程序（游客端 / 商家端 / 客服端 / 后台）
 四个界面端与一个后台服务，外加控制层（模型调用、路由、限流、统计）。
 游客端内置 librime 中文输入法，目标机器无需另装输入法。
 .
 数据与配置保存在用户目录（~/.config/sanxiaoyao 或 /usr/lib/sanguai/control_layer），
 卸载程序不会删除用户配置。
EOF

cat > "$STAGE/DEBIAN/postinst" <<'SH'
#!/bin/sh
set -e
# 只刷动态库缓存与桌面数据库；不启动任何服务，不碰用户配置。
if command -v ldconfig >/dev/null 2>&1; then ldconfig; fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
echo "三小妖上岗装好了：sanguai-visitor / sanguai-merchant / sanguai-support / sanguai / sanguai-check"
exit 0
SH
cat > "$STAGE/DEBIAN/prerm" <<'SH'
#!/bin/sh
set -e
# 卸载前只做「别留坏缓存」；程序没有系统服务、没有开机自启，无需停止。
# 用户配置（~/.config/sanxiaoyao、control_layer/config.json）故意不删。
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
exit 0
SH
chmod 755 "$STAGE/DEBIAN/postinst" "$STAGE/DEBIAN/prerm"

# ── 4. 打包 ───────────────────────────────────────────────────────────────
# 包内不出现任何搜狗相关文件（构建前主动核查）。
if find "$STAGE" -iname '*sogou*' -o -iname '*搜狗*' | grep -q .; then
  echo "[X] 包里出现了搜狗相关文件（违反发布约束）" >&2
  find "$STAGE" -iname '*sogou*' -o -iname '*搜狗*'
  exit 1
fi
chmod -R go-w "$STAGE" || true
mkdir -p "$OUT_DIR"
rm -f "$DEB"
dpkg-deb --build --root-owner-group "$STAGE" "$DEB"
say "==== 产物 ===="
ls -l "$DEB"
dpkg-deb --info "$DEB"
