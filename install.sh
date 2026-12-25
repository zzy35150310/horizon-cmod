#!/bin/bash
# 一键把 C 模组装进 Horizon 实例：
#   1. 用 clang 把 cmods/*/*.c 编译成动态库
#   2. 复制到实例游戏目录的 cmods/ 文件夹
#   3. 加 --loader 参数时，再让 Horizon 启动器把 Rust 加载器重新编译进实例
#
# 用法：
#   ./install.sh              只重新编译并复制 C 模组（改 C 代码后用这个）
#   ./install.sh --loader     连 Rust 加载器一起重新编译（改 loader/ 或 Horizon 更新后用这个）
#
# 用环境变量指定实例（都有默认值）：
#   HORIZON_INSTANCE="<实例名>"        默认 horizon-2-2
#   HORIZON_GAME_DIR="<实例游戏目录>"   默认 ~/Library/Application Support/horizon/instances/$HORIZON_INSTANCE
#   HORIZON_VERSION="<版本标签>"        默认 nightly-2026-12-25-0342a42
set -e

ROOT="$(cd "$(dirname "$0")" && pwd)"
INSTANCE="${HORIZON_INSTANCE:-horizon-2-2}"
GAME_DIR="${HORIZON_GAME_DIR:-$HOME/Library/Application Support/horizon/instances/$INSTANCE}"
VERSION="${HORIZON_VERSION:-nightly-2026-12-25-0342a42}"

cd "$ROOT"
./build_cmod.sh

mkdir -p "$GAME_DIR/cmods"
shopt -s nullglob
for lib in "$ROOT"/cmods/*.dylib "$ROOT"/cmods/*.so "$ROOT"/cmods/*.dll; do
    cp "$lib" "$GAME_DIR/cmods/"
    echo "已复制到 $GAME_DIR/cmods/$(basename "$lib")"
done

if [ "$1" = "--loader" ]; then
    echo "重新编译 Rust 加载器……"
    horizon-launcher native-build "$ROOT/loader" --instance "$INSTANCE" --version "$VERSION" --trust-native-code -v
fi

echo "完成。启动实例「${INSTANCE}」即可（C 模组的 log 输出在游戏标准输出里，聊天消息会直接出现在聊天栏）。"
