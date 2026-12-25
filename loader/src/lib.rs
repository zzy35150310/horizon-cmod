//! Horizon C 模组加载器（模组 id：`horizon_cmod`）
//!
//! Horizon 的原生模组只能用 Rust 写（启动器在你的电脑上把 Rust 源码编译进游戏）。
//! 这个原生模组自己是个普通的 Rust 模组，但它启动时会去游戏目录的 `cmods/` 文件夹里
//! 找 C 语言编译出来的动态库（macOS `.dylib` / Linux `.so` / Windows `.dll`），
//! 用系统自带的 `dlopen` / `LoadLibraryW` 把它加载进来，再通过一套纯 C 的接口
//! （见 `horizon_cmod.h`）把游戏的钩子转发给 C 代码。
//!
//! 设计要点：
//! - 跨语言边界只传 C 类型（整数、指针、`*const c_char`），结构体都是 `#[repr(C)]`；
//! - 所有会被 C 调用的 Rust 函数都包了 `catch_unwind`，Rust 的 panic 不会穿过 FFI；
//! - 不依赖任何 crates.io 上的包，`dlopen`/`dlsym` 直接声明成 `extern "C"`，
//!   所以不需要 Cargo.lock，也不需要在玩家电脑上联网下依赖。

use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use mod_api::{
    self, Hooks, PlayerDiedEvent, PlayerLoggedInEvent, PlayerLoggedOutEvent, ServerHost,
    ServerStartedEvent, ServerStoppingEvent, ServerTickEvent, ServerTickPhase, Text,
};

/// C 模组接口版本号，必须和 `horizon_cmod.h` 里的 `HORIZON_CMOD_ABI_VERSION` 一致。
const CMOD_ABI_VERSION: u32 = 1;
/// 每个 C 模组动态库要导出的入口符号名。
const ENTRY_SYMBOL: &CStr = c"horizon_cmod_entry";

type LogFn = unsafe extern "C" fn(*mut c_void, c_int, *const c_char);
type PlayerTellFn = unsafe extern "C" fn(*mut c_void, u64, u64, *const c_char) -> c_int;
type BroadcastFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;

/// 传给 C 模组的游戏能力表，字段顺序和 `horizon_cmod.h` 里的 `HorizonCModHost` 一一对应。
#[repr(C)]
pub struct HorizonCModHost {
    abi_version: u32,
    userdata: *mut c_void,
    log: Option<LogFn>,
    player_tell: Option<PlayerTellFn>,
    broadcast: Option<BroadcastFn>,
}

// `userdata` 永远是空指针，函数指针都是普通函数，跨线程只读共享是安全的。
unsafe impl Send for HorizonCModHost {}
unsafe impl Sync for HorizonCModHost {}

/// C 模组向加载器登记的"回调表"，字段顺序和 `horizon_cmod.h` 里的 `HorizonCModModule` 一一对应。
#[repr(C)]
pub struct HorizonCModModule {
    abi_version: u32,
    name: *const c_char,
    version: *const c_char,
    on_load: Option<unsafe extern "C" fn(*const HorizonCModHost)>,
    on_server_started: Option<unsafe extern "C" fn()>,
    on_server_stopping: Option<unsafe extern "C" fn()>,
    on_tick: Option<unsafe extern "C" fn(u64)>,
    on_player_join: Option<unsafe extern "C" fn(u64, u64, *const c_char)>,
    on_player_leave: Option<unsafe extern "C" fn(u64, u64, *const c_char)>,
    on_player_died: Option<unsafe extern "C" fn(u64, u64, *const c_char)>,
}

/// 传给 C 模组的宿主表（静态常量，全局唯一，`on_load` 里把它的指针交给 C）。
static HOST: HorizonCModHost = HorizonCModHost {
    abi_version: CMOD_ABI_VERSION,
    userdata: std::ptr::null_mut(),
    log: Some(host_log),
    player_tell: Some(host_player_tell),
    broadcast: Some(host_broadcast),
};

// ---------------------------------------------------------------------------
// 当前钩子拿到的 ServerHost：放在线程局部里，C 模组回调 host_player_tell / broadcast 时取用
// ---------------------------------------------------------------------------

/// 把 `&mut dyn ServerHost` 胖指针拆成 (数据指针, vtable 指针) 两个普通指针。
/// 这样做是因为线程局部变量里没法写「带生命周期的 trait 对象」指针，
/// 而 trait 对象胖指针在内存里就是这两个字。
type HostPtr = (*mut c_void, *mut c_void);

fn host_to_raw(host: &mut dyn ServerHost) -> HostPtr {
    unsafe { std::mem::transmute::<&mut dyn ServerHost, HostPtr>(host) }
}

/// 把 (数据指针, vtable 指针) 拼回 `&mut dyn ServerHost`。
///
/// 安全性：调用方保证只在对应钩子执行期间使用（钩子参数 `host` 在整个钩子期间都有效），
/// 并且只在同一个线程里取用。
unsafe fn host_from_raw(raw: HostPtr) -> &'static mut (dyn ServerHost + 'static) {
    unsafe { std::mem::transmute::<HostPtr, &'static mut (dyn ServerHost + 'static)>(raw) }
}

thread_local! {
    static HOST_CTX: RefCell<Option<HostPtr>> = const { RefCell::new(None) };
}

/// 进入一个钩子时把 `host` 存进线程局部，离开（Drop）时恢复原值。
struct HostScope {
    prev: Option<HostPtr>,
}

impl HostScope {
    fn enter(host: &mut dyn ServerHost) -> Self {
        let raw = host_to_raw(host);
        let prev = HOST_CTX.with(|cell| cell.borrow_mut().replace(raw));
        HostScope { prev }
    }
}

impl Drop for HostScope {
    fn drop(&mut self) {
        let prev = self.prev;
        HOST_CTX.with(|cell| *cell.borrow_mut() = prev);
    }
}

/// 用当前钩子的 `ServerHost` 执行一段代码；不在钩子里时返回 `None`。
fn with_host<R>(f: impl FnOnce(&mut dyn ServerHost) -> R) -> Option<R> {
    let raw = HOST_CTX.with(|cell| *cell.borrow());
    raw.map(|raw| f(unsafe { host_from_raw(raw) }))
}

// ---------------------------------------------------------------------------
// 暴露给 C 的三个宿主函数（全部 catch_unwind，绝不把 panic 抛过 FFI）
// ---------------------------------------------------------------------------

unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn uuid_from_parts(hi: u64, lo: u64) -> u128 {
    ((hi as u128) << 64) | (lo as u128)
}

fn uuid_parts(uuid: u128) -> (u64, u64) {
    ((uuid >> 64) as u64, uuid as u64)
}

unsafe extern "C" fn host_log(_userdata: *mut c_void, level: c_int, message: *const c_char) {
    let _ = std::panic::catch_unwind(|| {
        let text = unsafe { cstr_to_string(message) };
        match level {
            2 => eprintln!("[horizon_cmod][错误] {text}"),
            1 => eprintln!("[horizon_cmod][警告] {text}"),
            _ => println!("[horizon_cmod][信息] {text}"),
        }
    });
}

unsafe extern "C" fn host_player_tell(
    _userdata: *mut c_void,
    player_hi: u64,
    player_lo: u64,
    message: *const c_char,
) -> c_int {
    let ok = std::panic::catch_unwind(|| {
        let text = unsafe { cstr_to_string(message) };
        with_host(|host| {
            let uuid = uuid_from_parts(player_hi, player_lo);
            match host.player(uuid) {
                Some(player) => player.tell(host, Text::literal(text)).unwrap_or(false),
                None => false,
            }
        })
        .unwrap_or(false)
    })
    .unwrap_or(false);
    c_int::from(ok)
}

unsafe extern "C" fn host_broadcast(_userdata: *mut c_void, message: *const c_char) -> c_int {
    let ok = std::panic::catch_unwind(|| {
        let text = unsafe { cstr_to_string(message) };
        with_host(|host| host.messages().broadcast(Text::literal(text)).is_ok()).unwrap_or(false)
    })
    .unwrap_or(false);
    c_int::from(ok)
}

// ---------------------------------------------------------------------------
// 系统动态库加载（dlopen / LoadLibraryW）
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod sys {
    use std::ffi::{c_char, c_int, c_void};

    #[cfg_attr(target_os = "linux", link(name = "dl"))]
    unsafe extern "C" {
        pub fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        pub fn dlclose(handle: *mut c_void) -> c_int;
        pub fn dlerror() -> *mut c_char;
    }

    /// RTLD_NOW | RTLD_LOCAL：立刻解析符号，不把符号暴露给别的库。
    #[cfg(target_os = "macos")]
    pub const OPEN_FLAGS: c_int = 0x2 | 0x4;
    #[cfg(not(target_os = "macos"))]
    pub const OPEN_FLAGS: c_int = 0x2 | 0;
}

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn LoadLibraryW(path: *const u16) -> *mut c_void;
        pub fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        pub fn FreeLibrary(module: *mut c_void) -> i32;
    }
}

/// 打开一个动态库，返回系统句柄。
#[cfg(unix)]
fn open_library(path: &Path) -> Result<*mut c_void, String> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| "路径里包含空字符".to_owned())?;
    unsafe {
        sys::dlerror(); // 清掉旧的错误
        let handle = sys::dlopen(c_path.as_ptr(), sys::OPEN_FLAGS);
        if handle.is_null() {
            let err = sys::dlerror();
            let msg = if err.is_null() {
                "dlopen 失败（没有更多信息）".to_owned()
            } else {
                CStr::from_ptr(err).to_string_lossy().into_owned()
            };
            Err(msg)
        } else {
            Ok(handle)
        }
    }
}

#[cfg(windows)]
fn open_library(path: &Path) -> Result<*mut c_void, String> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let handle = unsafe { sys::LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        Err(format!("LoadLibraryW 失败（错误码 {}）", std::io::Error::last_os_error()))
    } else {
        Ok(handle)
    }
}

#[cfg(unix)]
fn close_library(handle: *mut c_void) {
    unsafe {
        let _ = sys::dlclose(handle);
    }
}

#[cfg(windows)]
fn close_library(handle: *mut c_void) {
    unsafe {
        let _ = sys::FreeLibrary(handle);
    }
}

#[cfg(unix)]
fn resolve_entry(handle: *mut c_void) -> Option<*const HorizonCModModule> {
    let symbol = unsafe { sys::dlsym(handle, ENTRY_SYMBOL.as_ptr()) };
    if symbol.is_null() {
        return None;
    }
    let entry: unsafe extern "C" fn() -> *const HorizonCModModule = unsafe { std::mem::transmute(symbol) };
    Some(unsafe { entry() })
}

#[cfg(windows)]
fn resolve_entry(handle: *mut c_void) -> Option<*const HorizonCModModule> {
    let symbol = unsafe { sys::GetProcAddress(handle, ENTRY_SYMBOL.as_ptr().cast::<u8>()) };
    if symbol.is_null() {
        return None;
    }
    let entry: unsafe extern "C" fn() -> *const HorizonCModModule = unsafe { std::mem::transmute(symbol) };
    Some(unsafe { entry() })
}

// ---------------------------------------------------------------------------
// 加载器状态：扫描 cmods 文件夹、加载每个动态库、记住模块指针
// ---------------------------------------------------------------------------

struct ModEntry {
    /// 动态库句柄。永远不 dlclose：模块指针会被钩子长期持有，卸载反而会出事。
    #[allow(dead_code)]
    handle: *mut c_void,
    module: *const HorizonCModModule,
}

// SAFETY: 句柄和模块指针只在服务器线程（钩子）里用；本结构体用 Mutex 包着。
unsafe impl Send for ModEntry {}

struct Loader {
    scanned: bool,
    entries: Vec<ModEntry>,
}

static LOADER: OnceLock<Mutex<Loader>> = OnceLock::new();

fn loader() -> &'static Mutex<Loader> {
    LOADER.get_or_init(|| {
        Mutex::new(Loader {
            scanned: false,
            entries: Vec::new(),
        })
    })
}

fn log_line(level: &str, text: &str) {
    println!("[horizon_cmod][{level}] {text}");
}

/// 候选的 cmods 文件夹，按优先级排列；实际使用第一个存在的。
fn cmod_candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // 1. 环境变量覆盖（方便手动测试）
    if let Some(dir) = std::env::var_os("HORIZON_CMODS_DIR") {
        if !dir.is_empty() {
            dirs.push(PathBuf::from(dir));
        }
    }
    // 2. 游戏当前工作目录下的 cmods
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("cmods"));
    }
    // 3. Horizon 游戏主目录（horizon-ctl 用 HORIZON_HOME 指定）下的 cmods
    if let Some(dir) = std::env::var_os("HORIZON_HOME") {
        if !dir.is_empty() {
            dirs.push(PathBuf::from(dir).join("cmods"));
        }
    }
    // 4. 启动器给实例设置的目录环境变量
    for key in ["INST_DIR", "INST_MC_DIR"] {
        if let Some(dir) = std::env::var_os(key) {
            if !dir.is_empty() {
                dirs.push(PathBuf::from(dir).join("cmods"));
            }
        }
    }
    // 5. 游戏可执行文件旁边的 cmods
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("cmods"));
        }
    }
    dirs
}

fn is_library_file(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let ext = ext.to_ascii_lowercase();
            ext == "dylib" || ext == "so" || ext == "dll"
        }
        None => false,
    }
}

/// 加载一个动态库，校验入口和 ABI 版本，成功就放进 entries 并调用它的 on_load。
fn load_cmod_file(path: &Path, entries: &mut Vec<ModEntry>) {
    let shown = path.display();

    let handle = match open_library(path) {
        Ok(h) => h,
        Err(e) => {
            log_line("错误", &format!("打不开 {shown}：{e}"));
            return;
        }
    };

    let module = match resolve_entry(handle) {
        Some(m) if !m.is_null() => m,
        _ => {
            log_line(
                "错误",
                &format!("{shown} 没有导出 horizon_cmod_entry 函数，不是合法的 C 模组"),
            );
            close_library(handle);
            return;
        }
    };

    let (abi, name) = unsafe {
        let abi = (*module).abi_version;
        let name_ptr = (*module).name;
        let name = if name_ptr.is_null() {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名模组".to_owned())
        } else {
            cstr_to_string(name_ptr)
        };
        (abi, name)
    };

    if abi != CMOD_ABI_VERSION {
        log_line(
            "错误",
            &format!("{shown} 的 ABI 版本是 {abi}，加载器只支持 {CMOD_ABI_VERSION}，跳过"),
        );
        close_library(handle);
        return;
    }

    // 调 on_load，把宿主能力表交给 C。
    let on_load = unsafe { (*module).on_load };
    if let Some(on_load) = on_load {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            on_load(&HOST as *const HorizonCModHost);
        }));
        if result.is_err() {
            log_line("错误", &format!("{name} 的 on_load 出了异常，跳过这个模组"));
            close_library(handle);
            return;
        }
    }

    entries.push(ModEntry { handle, module });
    log_line("信息", &format!("已加载 C 模组：{name}（{shown}）"));
}

/// 第一次进入服务器钩子时扫描并加载 cmods 文件夹，之后不再重复扫描。
fn ensure_scanned() {
    let mut guard = loader().lock().unwrap_or_else(|e| e.into_inner());
    if guard.scanned {
        return;
    }
    guard.scanned = true;

    match std::env::current_dir() {
        Ok(cwd) => log_line("信息", &format!("游戏工作目录（cwd）：{}", cwd.display())),
        Err(e) => log_line("信息", &format!("读不到游戏工作目录：{e}")),
    }

    let candidates = cmod_candidates();
    let Some(dir) = candidates.iter().find(|d| d.is_dir()).cloned() else {
        let tried: Vec<String> = candidates.iter().map(|d| d.display().to_string()).collect();
        log_line(
            "信息",
            &format!("没有找到 cmods 文件夹（找过：{}），本次不加载任何 C 模组", tried.join("；")),
        );
        return;
    };

    log_line("信息", &format!("扫描 C 模组文件夹：{}", dir.display()));

    let read_dir = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) => {
            log_line("错误", &format!("读不了 {}：{e}", dir.display()));
            return;
        }
    };

    let mut files: Vec<PathBuf> = read_dir
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_library_file(p))
        .collect();
    files.sort();

    if files.is_empty() {
        log_line("信息", "cmods 文件夹里没有 .dylib/.so/.dll 文件");
        return;
    }

    let mut entries = std::mem::take(&mut guard.entries);
    for file in &files {
        load_cmod_file(file, &mut entries);
    }
    guard.entries = entries;
    log_line("信息", &format!("C 模组加载完成，共 {} 个", guard.entries.len()));
}

fn module_snapshot() -> Vec<*const HorizonCModModule> {
    let guard = loader().lock().unwrap_or_else(|e| e.into_inner());
    guard.entries.iter().map(|e| e.module).collect()
}

/// 依次对每个已加载的 C 模组调用同一个回调。某个模组出错不影响其他模组。
fn for_each_module(mut f: impl FnMut(&HorizonCModModule)) {
    for module in module_snapshot() {
        if module.is_null() {
            continue;
        }
        let module_ref = unsafe { &*module };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(module_ref)));
    }
}

// ---------------------------------------------------------------------------
// Horizon 模组钩子：把游戏事件转发给 C 模组
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Mod;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    /// 服务器（单人世界或专用服）打开成功：先确保 C 模组都加载好了，再通知它们。
    fn server_started(&self, host: &mut dyn ServerHost, _event: &mut ServerStartedEvent) {
        let _scope = HostScope::enter(host);
        ensure_scanned();
        for_each_module(|m| {
            if let Some(cb) = m.on_server_started {
                unsafe { cb() };
            }
        });
    }

    /// 服务器开始关闭：通知 C 模组。
    fn server_stopping(&self, host: &mut dyn ServerHost, _event: &mut ServerStoppingEvent) {
        let _scope = HostScope::enter(host);
        for_each_module(|m| {
            if let Some(cb) = m.on_server_stopping {
                unsafe { cb() };
            }
        });
    }

    /// 每个服务器 tick 调用一次（只取 tick 开始的那一次，跳过结束阶段）。
    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut ServerTickEvent<'_>) {
        if !matches!(&event.phase, ServerTickPhase::ServerTickStart { .. }) {
            return;
        }
        let tick = event.context.tick.get();
        let _scope = HostScope::enter(host);
        for_each_module(|m| {
            if let Some(cb) = m.on_tick {
                unsafe { cb(tick) };
            }
        });
    }

    /// 玩家进入游戏：把玩家 UUID（拆成 hi/lo 两个 u64）和名字交给 C 模组。
    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        let _scope = HostScope::enter(host);
        let (hi, lo) = uuid_parts(event.player);
        let name = CString::new(event.name).unwrap_or_default();
        for_each_module(|m| {
            if let Some(cb) = m.on_player_join {
                unsafe { cb(hi, lo, name.as_ptr()) };
            }
        });
    }

    /// 玩家离开游戏。
    fn player_logged_out(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedOutEvent<'_>) {
        let _scope = HostScope::enter(host);
        let (hi, lo) = uuid_parts(event.player);
        let name = CString::new(event.name).unwrap_or_default();
        for_each_module(|m| {
            if let Some(cb) = m.on_player_leave {
                unsafe { cb(hi, lo, name.as_ptr()) };
            }
        });
    }

    /// 玩家死亡：cause 是死亡原因（可能为空指针）。
    fn player_died(&self, host: &mut dyn ServerHost, event: &mut PlayerDiedEvent<'_>) {
        let _scope = HostScope::enter(host);
        let (hi, lo) = uuid_parts(event.player);
        let cause = event
            .cause
            .and_then(|c| CString::new(c).ok())
            .unwrap_or_default();
        let cause_ptr = if event.cause.is_some() {
            cause.as_ptr()
        } else {
            std::ptr::null()
        };
        for_each_module(|m| {
            if let Some(cb) = m.on_player_died {
                unsafe { cb(hi, lo, cause_ptr) };
            }
        });
    }
}
