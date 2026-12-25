#!/bin/bash
# 把 cmods/ 下的 C 模组编译成当前系统能加载的动态库。
# 用法：./build_cmod.sh            编译所有 cmods/*/*.c
#       ./build_cmod.sh hello      只编译 cmods/hello/hello.c
set -e

ROOT="$(cd "$(dirname "$0")" && pwd)"
CC="${CC:-clang}"
cd "$ROOT"

case "$(uname -s)" in
    Darwin) EXT="dylib"; FLAGS="-dynamiclib" ;;
    Linux)  EXT="so";    FLAGS="-shared" ;;
    MINGW*|MSYS*|CYGWIN*) EXT="dll"; FLAGS="-shared" ;;
    *) echo "不认识的操作系统：$(uname -s)"; exit 1 ;;
esac

build_one() {
    local src="$1"
    local dir name out
    dir="$(dirname "$src")"
    name="$(basename "$dir")"
    out="$ROOT/cmods/lib${name}.${EXT}"
    echo "编译 $src -> $out"
    "$CC" $FLAGS -O2 -fPIC -Wall -Wextra -I"$ROOT" "$src" -o "$out"
    echo "完成：$out"
}

if [ -n "$1" ]; then
    shopt -s nullglob
    found=0
    for src in "$ROOT"/cmods/*/*.c; do
        name="$(basename "$(dirname "$src")")"
        if [ "$name" = "$1" ]; then
            build_one "$src"
            found=1
        fi
    done
    if [ "$found" = 0 ]; then
        echo "找不到 cmods/$1/*.c"; exit 1
    fi
else
    shopt -s nullglob
    for src in "$ROOT"/cmods/*/*.c; do
        build_one "$src"
    done
fi
