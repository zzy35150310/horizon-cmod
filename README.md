# horizon-cmod — 让 Horizon 运行 C 语言模组

让 [Horizon](https://playhorizon.dev)（用 Rust 重写的 Minecraft）加载并运行**用 C 语言写的模组**。

Horizon 的原生模组只能是 Rust（启动器会在玩家电脑上把 Rust 源码编译进游戏）。这个项目的做法是：用一个 Rust 原生模组当**加载器**，运行时用系统自带的 `dlopen` / `LoadLibraryW` 打开 `cmods/` 文件夹里由 C 编译出的动态库，再通过一套纯 C 的接口（`horizon_cmod.h`）把游戏钩子转发给 C 代码。

```
游戏 (Rust)
  └─ horizon_cmod（Rust 原生模组 = 加载器，libhorizon_cmod.dylib）
        │  dlopen / LoadLibraryW
        ▼
   <游戏目录>/cmods/libxxx.dylib（C 模组，clang 编译出来的动态库）
```

跨语言边界只传 C 类型（整数、指针、`*const c_char`），所有结构体都是 `#[repr(C)]`；所有会被 C 调用的 Rust 函数都包了 `catch_unwind`；加载器不依赖任何 crates.io 上的包。

## 已实测

在 macOS (arm64) + Horizon nightly `0342a42` 上实际编译并跑通：C 模组的 `on_load` / `on_server_started` / `on_tick` / `on_player_join` / `on_server_stopping` 全部触发，C 代码发出的广播进了游戏服务器日志、发给玩家的消息出现在聊天栏。日志见 [`evidence/test_run_log.txt`](evidence/test_run_log.txt)。

## 目录结构

```
horizon-cmod/
├── horizon_cmod.h          C 模组接口头文件（写 C 模组只需要看这个）
├── build_cmod.sh           把 cmods/*/*.c 编译成动态库
├── install.sh              一键：编译 C 模组 → 复制到实例的 cmods →（可选）重编加载器
├── cmods/
│   └── hello/hello.c       示例 C 模组（进服发欢迎语、每 100 tick 写日志…）
├── loader/                 Rust 原生模组（加载器）源码
│   ├── horizon-mod.toml    模组清单（含 [native] 版本钉子）
│   ├── Cargo.toml          只依赖 SDK 里的 horizon-mod-api
│   └── src/lib.rs          加载器实现 + 钩子转发
└── evidence/test_run_log.txt
```

## 写一个 C 模组

只需要实现一个函数，返回填好的 `HorizonCModModule`（不需要的回调填 `NULL`）：

```c
#include "horizon_cmod.h"

static const HorizonCModHost *g_host = NULL;

static void on_load(const HorizonCModHost *host) {
    g_host = host;
    host->log(host->userdata, HORIZON_LOG_INFO, "我的模组加载了");
}

static void on_player_join(uint64_t hi, uint64_t lo, const char *name) {
    char buf[128];
    snprintf(buf, sizeof buf, "欢迎 %s！", name);
    g_host->player_tell(g_host->userdata, hi, lo, buf);   /* 给这个玩家发聊天栏消息 */
}

static const HorizonCModModule MY_MODULE = {
    .abi_version = HORIZON_CMOD_ABI_VERSION,
    .name = "my_mod",
    .version = "0.1.0",
    .on_load = on_load,
    .on_player_join = on_player_join,
};

HORIZON_CMOD_API const HorizonCModModule *horizon_cmod_entry(void) {
    return &MY_MODULE;
}
```

**v1 的回调**：`on_load`、`on_server_started`、`on_server_stopping`、`on_tick(tick)`、`on_player_join(hi, lo, name)`、`on_player_leave(hi, lo, name)`、`on_player_died(hi, lo, cause)`。

**C 能调用的宿主函数**：

| 函数 | 作用 |
|---|---|
| `host->log(userdata, level, utf8)` | 往游戏标准输出写一行（`HORIZON_LOG_INFO/WARN/ERROR`） |
| `host->player_tell(userdata, hi, lo, utf8)` | 给某个玩家发聊天栏消息 |
| `host->broadcast(userdata, utf8)` | 向所有在线玩家广播系统消息（也会进服务器日志和聊天栏） |

> 玩家用 `hi/lo` 两个 `uint64` 表示（Horizon 玩家 UUID 是 u128），钩子传进来的原样传回即可。

## 编译 & 安装

```bash
# 1. 编译 C 模组
./build_cmod.sh
# 等价于：clang -dynamiclib -O2 -fPIC -I. cmods/hello/hello.c -o cmods/libhello.dylib

# 2. 编译加载器（Rust 原生模组）并选中给实例
horizon-launcher native-build "<本目录>/loader" \
  --instance "<实例名>" \
  --version "<版本标签，如 nightly-2026-12-25-0342a42>" \
  --trust-native-code -v

# 3. 把 C 模组复制到实例游戏目录的 cmods/
cp cmods/libhello.dylib "<游戏目录>/cmods/"
```

或者用脚本一步做完（改完 C 代码只需 `./install.sh`，几秒）：

```bash
HORIZON_INSTANCE="<实例名>" \
HORIZON_GAME_DIR="<实例游戏目录>" \
HORIZON_VERSION="<版本标签>" \
./install.sh --loader
```

相关工具与约定：

- C 模组文件夹：`<游戏目录>/cmods`（即和 `options.txt`、`saves/` 同级；也可用环境变量 `HORIZON_CMODS_DIR` 指定，还兼容 `HORIZON_HOME/cmods`、`INST_DIR/cmods`、可执行文件旁的 `cmods`）
- 加载器依赖的 SDK 路径照官方模板写（`.horizon/sdk/api/crates/horizon-mod-api`），真正构建时 `horizon-launcher native-build` 会换成它自己的同版本 SDK
- 平台：macOS `clang -dynamiclib` → `.dylib`；Linux `clang -shared` → `.so`；Windows `clang -shared` → `.dll`（`build_cmod.sh` 会按系统自动选）
- 多个 C 模组就是往 `cmods/` 放多个动态库，加载器按文件名顺序全部加载

## 更新

| 改了什么 | 要做的事 |
|---|---|
| C 模组代码（`cmods/*/*.c`） | `./install.sh` |
| 加载器 Rust 代码（`loader/src/lib.rs`） | `./install.sh --loader` |
| Horizon 更新了版本 | 改 `loader/horizon-mod.toml` 里 `[native]` 的 `game`、`horizon`、`mixins` 三行，再 `./install.sh --loader` |

`[native]` 的三行是加载器锁死的 Horizon 版本：原生模组接口还是实验性的，Horizon 一换 commit 旧加载器就不能用，必须按新版本重编一次。

## 加更多钩子

现在只转发了 7 个钩子。加新钩子要同时改三处（字段顺序一致）：

1. `horizon_cmod.h` 的 `HorizonCModModule` 里加一个函数指针字段；
2. `loader/src/lib.rs` 的 `HorizonCModModule` 结构体里加同类型字段，并在 `impl Hooks for Mod` 里加对应钩子方法（方法名/参数照 `mod_api::Hooks` 的写法，SDK 源码 `crates/horizon-mod-vocab/generated/mod_api_generated.rs` 里有 100+ 个钩子：`break_block`、`player_chat`、`player_move` 等）；
3. `./install.sh --loader`。

## 限制与注意事项

1. **没有沙箱**：C 模组和游戏在同一进程里，C 代码野指针 / 越界写会直接把游戏弄崩；tick 钩子跑在服务器线程上，别在里面阻塞。
2. **版本锁死**：原生模组绑定 Horizon 的精确 commit，Horizon 更新就得重编加载器。
3. **不适合上官方模组仓库**：官方仓库会人工审核原生模组源码，「运行时加载任意第三方 C 库」基本过不了审；自用 / 自行分发没问题。
4. **`host->log` 写在游戏标准输出里**：终端或用 `horizon-ctl launch` 启动时能看到；想直接看见可以像 `hello.c` 一样用 `broadcast` / `player_tell` 发到聊天栏（`broadcast` 同时进 `logs/latest.log`）。
5. **平台**：只在 macOS arm64 上实测过。Linux（`.so`）和 Windows（`.dll`）的加载代码已经写好但未验证；Windows 上建议统一用 clang 编译 C 模组。
6. 多人游戏里 C 模组只作用于服务器那一端（单人世界 = 内置服务器），客户端不用装。
7. 接口版本号在 `horizon_cmod.h` 的 `HORIZON_CMOD_ABI_VERSION`，加载器只加载 `abi_version` 相同的 C 模组。

## 许可

MIT，见 [`LICENSE`](LICENSE)。
