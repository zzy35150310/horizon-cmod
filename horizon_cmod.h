/*
 * horizon_cmod.h —— Horizon C 语言模组接口（ABI 版本 1）
 *
 * 用法：写一个 C 文件，实现 horizon_cmod_entry()，返回一个 HorizonCModModule 结构体。
 * 然后用 clang/gcc 编译成动态库：
 *   macOS : clang -dynamiclib -O2 -fPIC -I. hello.c -o libhello.dylib
 *   Linux : clang -shared    -O2 -fPIC -I. hello.c -o libhello.so
 *   Windows: clang -shared   -O2 -I. hello.c -o hello.dll
 * 再把动态库放进游戏的 cmods 文件夹，Horizon 启动后由加载器（horizon_cmod 原生模组）自动加载。
 *
 * 注意：C 模组和游戏在同一个进程里运行，没有沙箱。C 代码里的野指针、越界写
 * 会直接把游戏弄崩，写的时候小心内存。
 */
#ifndef HORIZON_CMOD_H
#define HORIZON_CMOD_H

#include <stdint.h>
#include <stddef.h>

#ifdef _WIN32
#  define HORIZON_CMOD_API __declspec(dllexport)
#else
#  define HORIZON_CMOD_API __attribute__((visibility("default")))
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* 接口版本号。加载器只加载 abi_version 等于这个数的模组。 */
#define HORIZON_CMOD_ABI_VERSION 1u

/* 日志级别，传给 HorizonCModHost.log 的第二个参数 */
enum {
    HORIZON_LOG_INFO  = 0,
    HORIZON_LOG_WARN  = 1,
    HORIZON_LOG_ERROR = 2
};

/*
 * 游戏宿主（由加载器提供，C 模组只读）。
 *
 * 玩家用一对 uint64（hi, lo）来表示：它是 Horizon 里玩家 UUID（u128）的高 64 位和低 64 位。
 * 钩子回调里传给你的 (player_hi, player_lo)，原样传回给 player_tell 就行。
 */
typedef struct HorizonCModHost {
    uint32_t abi_version;
    void    *userdata;   /* 加载器自己用，C 模组不要改，原样传回即可 */

    /* 往游戏日志（标准输出）写一行 UTF-8 文本 */
    void (*log)(void *userdata, int level, const char *utf8);

    /* 给某个玩家发一条聊天栏消息。成功返回 1，失败（玩家不在线等）返回 0 */
    int  (*player_tell)(void *userdata, uint64_t player_hi, uint64_t player_lo, const char *utf8);

    /* 给所有在线玩家广播一条系统消息（也会写进服务器日志）。成功返回 1，失败返回 0 */
    int  (*broadcast)(void *userdata, const char *utf8);
} HorizonCModHost;

/*
 * 一个 C 模组的"登记表"。不需要的回调填 NULL 即可。
 * 所有字符串都必须是 UTF-8、以 0 结尾、在模组整个生命周期内有效（用字符串字面量最稳）。
 */
typedef struct HorizonCModModule {
    uint32_t abi_version;                      /* 必须等于 HORIZON_CMOD_ABI_VERSION */
    const char *name;                          /* 模组名，必填 */
    const char *version;                       /* 模组版本，可以填 NULL */

    /* 模组被加载时调用一次，host 之后一直有效 */
    void (*on_load)(const HorizonCModHost *host);

    /* 服务器（单人世界或专用服）启动完成 / 开始关闭时调用 */
    void (*on_server_started)(void);
    void (*on_server_stopping)(void);

    /* 每个服务器 tick 调用一次。tick 是世界打开以来经过的 tick 数（20 tick ≈ 1 秒） */
    void (*on_tick)(uint64_t tick);

    /* 玩家进服 / 离服 / 死亡 */
    void (*on_player_join)(uint64_t player_hi, uint64_t player_lo, const char *name);
    void (*on_player_leave)(uint64_t player_hi, uint64_t player_lo, const char *name);
    void (*on_player_died)(uint64_t player_hi, uint64_t player_lo, const char *cause); /* cause 可能是 NULL */
} HorizonCModModule;

/*
 * 每个 C 模组动态库必须导出这唯一一个符号。
 * 返回的指针必须在模组的整个生命周期内有效（通常指向一个 static 全局变量）。
 */
HORIZON_CMOD_API const HorizonCModModule *horizon_cmod_entry(void);

#ifdef __cplusplus
}
#endif

#endif /* HORIZON_CMOD_H */
