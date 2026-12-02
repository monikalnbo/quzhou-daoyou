#!/usr/bin/env bash
# 在独立克隆目录里准备一个「可运行 run 目录」：server exe + 同批 dylib + 预置阶段1库副本。
# 用法：bash prepare-run-dir.sh <clone_dir> <work_dir> <run_dir> <mvt>
#   run_dir 必须不存在或为空（每次全新，避免上一轮残留）。
set -eu
CLONE="$1"
WORK="$2"
RUN="$3"
MVT="$4"

rm -rf "$RUN"
mkdir -p "$RUN/server" "$RUN/seedgen"
cp "$CLONE/target/debug/sanguai-server" "$RUN/server/"
cp "$CLONE"/target/debug/lib*.so "$RUN/server/"
# 动态链接的 std 也要随 exe 摆放：cargo 用 -C prefer-dynamic 时会依赖工具链里的 libstd-*.so
RUSTC=${RUSTC:-/root/.cargo/bin/rustc}
STD_SO=$(find "$("$RUSTC" --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/lib" -name 'libstd-*.so' 2>/dev/null | head -1)
if [ -z "$STD_SO" ]; then echo "FATAL: libstd-*.so not found" >&2; exit 3; fi
cp "$STD_SO" "$RUN/server/"
echo "staged std: $STD_SO"
echo "== staged binaries =="
ls -la "$RUN/server"
sha256sum "$RUN/server/sanguai-server"

"$MVT" seedlegacy "$RUN/seedgen" | tee "$RUN/seedgen-result.json"
cp -a "$RUN/seedgen/db-p1" "$RUN/server/sanguai_db"
echo "== staged db =="
du -sh "$RUN/server/sanguai_db"
sha256sum "$RUN/server/sanguai_db/db"
