/*
 * hello.c —— 示例 C 模组
 *
 * 功能：
 *   - 加载时往游戏日志写一行
 *   - 服务器启动时向所有玩家广播一条消息
 *   - 每 100 tick（约 5 秒）往日志写一次当前 tick 数
 *   - 有玩家进服时给他发一条欢迎消息，并在日志里记一笔
 *   - 有玩家死亡时广播死因
 *
 * 编译（在 horizon-cmod 目录下运行 ./build_cmod.sh 即可）：
 *   macOS : clang -dynamiclib -O2 -fPIC -I. cmods/hello/hello.c -o cmods/libhello.dylib
 *   Linux : clang -shared    -O2 -fPIC -I. cmods/hello/hello.c -o cmods/libhello.so
 *   Windows: clang -shared   -O2 -I. cmods/hello/hello.c -o cmods/hello.dll
 */
#include "horizon_cmod.h"
#include <stdio.h>

static const HorizonCModHost *g_host = NULL;

static void say(const char *text) {
    if (g_host && g_host->log) {
        g_host->log(g_host->userdata, HORIZON_LOG_INFO, text);
    }
}

static void on_load(const HorizonCModHost *host) {
    g_host = host;
    say("hello.c：C 模组被加载了！");
}

static void on_server_started(void) {
    say("hello.c：服务器已启动");
    if (g_host && g_host->broadcast) {
        g_host->broadcast(g_host->userdata, "[Hello C Mod] C 语言模组加载成功！");
    }
}

static void on_server_stopping(void) {
    say("hello.c：服务器要关闭了，再见");
}

static void on_tick(uint64_t tick) {
    if (tick % 100 == 0) {
        char buf[96];
        snprintf(buf, sizeof buf, "hello.c：服务器已经跑了 %llu 个 tick",
                 (unsigned long long)tick);
        say(buf);
    }
}

static void on_player_join(uint64_t player_hi, uint64_t player_lo, const char *name) {
    char buf[200];
    snprintf(buf, sizeof buf, "hello.c：玩家 %s 进入了游戏", name ? name : "?");
    say(buf);

    if (g_host && g_host->player_tell) {
        snprintf(buf, sizeof buf, "欢迎你，%s！——来自 C 语言写的模组", name ? name : "冒险家");
        g_host->player_tell(g_host->userdata, player_hi, player_lo, buf);
    }
}

static void on_player_leave(uint64_t player_hi, uint64_t player_lo, const char *name) {
    (void)player_hi;
    (void)player_lo;
    char buf[200];
    snprintf(buf, sizeof buf, "hello.c：玩家 %s 离开了游戏", name ? name : "?");
    say(buf);
}

static void on_player_died(uint64_t player_hi, uint64_t player_lo, const char *cause) {
    (void)player_hi;
    (void)player_lo;
    char buf[200];
    snprintf(buf, sizeof buf, "[Hello C Mod] 有玩家死亡了，死因：%s", cause ? cause : "未知");
    if (g_host && g_host->broadcast) {
        g_host->broadcast(g_host->userdata, buf);
    }
}

static const HorizonCModModule HELLO_MODULE = {
    .abi_version = HORIZON_CMOD_ABI_VERSION,
    .name = "hello",
    .version = "0.1.0",
    .on_load = on_load,
    .on_server_started = on_server_started,
    .on_server_stopping = on_server_stopping,
    .on_tick = on_tick,
    .on_player_join = on_player_join,
    .on_player_leave = on_player_leave,
    .on_player_died = on_player_died,
};

HORIZON_CMOD_API const HorizonCModModule *horizon_cmod_entry(void) {
    return &HELLO_MODULE;
}
