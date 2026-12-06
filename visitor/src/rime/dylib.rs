//! 运行时加载 librime 动态库，并取出 [`RimeApi`](super::ffi::RimeApi) 表。
//!
//! 为什么不用 `libloading` crate：我们只需要 `dlopen`/`dlsym` 两个函数，
//! 自己声明比多引一个依赖（以及它跨平台的一堆 cfg）更省事，也更容易写清
//! 「找不到就返回 None，绝不 panic」这条底线。
//!
//! 查找顺序（第一个找到的用）：
//! 1. 环境变量 `SANXIAOYAO_RIME_LIB`（自测 / 运维指定）；
//! 2. exe 同目录，再找 exe 同目录下的 `lib/`：
//!    * Windows：`rime.dll`
//!    * Linux：`librime.so.1` → `librime.so`
//! 3. 系统默认搜索路径（Windows 是 PATH；Linux 由 `dlopen("librime.so.1")`
//!    交给 ld.so 缓存，等价于「发行版装过 librime」）。
//!
//! 加载失败（没装、位数不对、依赖缺失）一律 `None`，调用方落到自带拼音词库。

use std::ffi::{c_char, c_void};

#[cfg(unix)]
use std::ffi::{c_int, CString};
use std::path::{Path, PathBuf};

use super::ffi::RimeApi;

/// 已加载的动态库 + `RimeApi` 指针。
///
/// 故意**不**在 Drop 里 `dlclose` 解析出来的表：librime 的 `finalize()` 之后
/// 再 dlclose 是安全的，但 Windows 上 `FreeLibrary` 时如果还有会话没销毁会
/// 让进程退出时崩在 atexit 里。这个库跟着进程活到结束最省事。
pub struct RimeLib {
    api: *const RimeApi,
}

// SAFETY: `RimeApi` 表在 `initialize` 之前指向静态数据；librime 自己内部有锁，
// 我们在 UI 线程单线程调用。指针本身不会在进程内失效（不 dlclose）。
unsafe impl Send for RimeLib {}

impl RimeLib {
    /// 按查找顺序尝试加载。返回 `(库, 失败原因列表)`，失败时第一项是 `None`，
    /// 原因列表会写进日志，方便现场判断是「没装」还是「装了但依赖缺」。
    pub fn open() -> (Option<RimeLib>, Vec<String>) {
        let mut tried = Vec::new();

        let mut candidates: Vec<Option<PathBuf>> = Vec::new();
        if let Some(p) = std::env::var_os("SANXIAOYAO_RIME_LIB") {
            if !p.is_empty() {
                candidates.push(Some(PathBuf::from(p)));
            }
        }
        if let Some(dir) = exe_dir() {
            for name in LIB_NAMES {
                candidates.push(Some(dir.join(name)));
                candidates.push(Some(dir.join("lib").join(name)));
            }
        }
        // 最后一项 Some(None) 表示「按系统搜索路径直接按名字打开」。
        for c in candidates {
            match load_one(c.as_deref()) {
                Ok(api) => {
                    // `c` 只是「试到哪一个候选成功了」，失败原因列表里已有
                    // 未命中的路径，成功路径不必再存一份。
                    return (Some(RimeLib { api }), tried);
                }
                Err(e) => tried.push(e),
            }
        }
        for name in LIB_NAMES {
            match load_one_name(name) {
                Ok(api) => {
                    return (Some(RimeLib { api }), tried);
                }
                Err(e) => tried.push(e),
            }
        }
        (None, tried)
    }

    /// 原始 `RimeApi` 表指针。调用前必须确认 [`RimeLib::is_usable`]。
    pub fn api(&self) -> *const RimeApi {
        self.api
    }

    /// `data_size` 至少覆盖到 `get_context` / `select_candidate_on_current_page`。
    ///
    /// `data_size` 是「`data_size` 字段之后的字节数」。这几个字段的偏移：
    /// 1.7.3 起就存在，`get_context` 之前有 24 个指针，之后到
    /// `select_candidate_on_current_page` 还有 13 个左右。为了不依赖具体数字，
    /// 直接按「表里最后一个我们一定要用的字段」的偏移比较。
    pub fn is_usable(&self) -> bool {
        // SAFETY: `api` 非空（加载时校验过）。
        let api = unsafe { &*self.api };
        api.data_size as usize >= ABI_MIN_DATA_SIZE
    }
}

/// 能用我们的调用序列的最低门槛。
///
/// `data_size` 是「`data_size` 之后的字节数」（`RIME_STRUCT_INIT` 的算法）。
/// 我们实际用到的最后一个字段是 `get_staging_dir`：
///
/// * 1.7.3（Ubuntu 22.04 的 `librime1`）表里一共 85 个函数指针（`setup` …
///   `status_proto`），到 `get_staging_dir` 是第 83 个，
///   `data_size = 83 * 8 = 664`；
/// * 1.8+ 起 `select_candidate` 之后插了 `delete_candidate` 等字段
///   （1.13.1 到 `get_staging_dir` 是 87 个指针，696 字节；1.18 也是 696）。
///
/// 所以门槛取 664：1.7.3 刚好够、更老的（1.6 及以前没有
/// `select_candidate_on_current_page`）不接。这个值是 `data_size` 不是
/// 「表的总大小」，别再加 4 —— 早先写 760 把 Ubuntu 22.04 上的 1.7.3
/// 误判成「太老」，probe 在 CI 上直接红过。
const ABI_MIN_DATA_SIZE: usize = 664;

const LIB_NAMES: &[&str] = if cfg!(windows) {
    &["rime.dll"]
} else if cfg!(target_os = "macos") {
    &["librime.1.dylib", "librime.dylib"]
} else {
    &["librime.so.1", "librime.so"]
};

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

fn load_one(path: Option<&Path>) -> Result<*const RimeApi, String> {
    match path {
        Some(p) => load_path(p),
        None => Err("(skip)".into()),
    }
}

fn display(p: &Path) -> String {
    p.display().to_string()
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "dl")]
    extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }

    const RTLD_NOW: c_int = 2;
    const RTLD_LOCAL: c_int = 0;

    fn dlopen_cstr(c: &CString) -> Result<*mut c_void, String> {
        // SAFETY: 传的是有效 C 字符串；返回空指针时读 dlerror。
        let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        if h.is_null() {
            let msg = unsafe {
                let e = dlerror();
                if e.is_null() {
                    "dlopen failed".to_string()
                } else {
                    std::ffi::CStr::from_ptr(e).to_string_lossy().into_owned()
                }
            };
            return Err(msg);
        }
        Ok(h)
    }

    pub(super) fn load_path(p: &Path) -> Result<*const RimeApi, String> {
        let c = CString::new(p.as_os_str().as_bytes())
            .map_err(|_| format!("path has NUL: {}", p.display()))?;
        let name = display(p);
        let h = dlopen_cstr(&c).map_err(|e| format!("{name}: {e}"))?;
        resolve(h).map_err(|e| format!("{name}: {e}"))
    }

    pub(super) fn load_name(name: &str) -> Result<*const RimeApi, String> {
        let c = CString::new(name).map_err(|_| "bad name".to_string())?;
        let h = dlopen_cstr(&c).map_err(|e| format!("{name} (system): {e}"))?;
        resolve(h).map_err(|e| format!("{name} (system): {e}"))
    }

    fn resolve(h: *mut c_void) -> Result<*const RimeApi, String> {
        let sym = unsafe { dlsym(h, b"rime_get_api\0".as_ptr() as *const c_char) };
        if sym.is_null() {
            return Err("missing rime_get_api".into());
        }
        // SAFETY: 符号类型是 `RimeApi* (*)(void)`。
        let f: extern "C" fn() -> *const RimeApi = unsafe { std::mem::transmute(sym) };
        let api = f();
        if api.is_null() {
            return Err("rime_get_api returned NULL".into());
        }
        Ok(api)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    // LOAD_WITH_ALTERED_SEARCH_PATH：先按给的完整路径找 dll，它自己的依赖
    // 也在同一目录找。景区机器常见「cctv 把 rime.dll 随手扔在 exe 旁边」的部署，
    // 靠这个标志才找得到 rime.dll 依赖的 libgcc 等。
    const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub(super) fn load_path(p: &Path) -> Result<*const RimeApi, String> {
        let name = display(p);
        let w = wide(p.as_os_str());
        // SAFETY: 宽字符串以 NUL 结尾。
        let h = unsafe { LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if h.is_null() {
            return Err(format!("{name}: LoadLibrary failed (error {})", unsafe { GetLastError() }));
        }
        resolve(h).map_err(|e| format!("{name}: {e}"))
    }

    pub(super) fn load_name(name: &str) -> Result<*const RimeApi, String> {
        let os = std::ffi::OsStr::new(name);
        let w = wide(os);
        // SAFETY: 宽字符串以 NUL 结尾。
        let h = unsafe { LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), 0) };
        if h.is_null() {
            return Err(format!("{name} (system): LoadLibrary failed (error {})", unsafe { GetLastError() }));
        }
        resolve(h).map_err(|e| format!("{name} (system): {e}"))
    }

    fn resolve(h: *mut c_void) -> Result<*const RimeApi, String> {
        // SAFETY: h 是有效模块句柄，符号名以 NUL 结尾。
        let sym = unsafe { GetProcAddress(h, b"rime_get_api\0".as_ptr() as *const c_char) };
        if sym.is_null() {
            return Err("missing rime_get_api".into());
        }
        // SAFETY: 符号类型是 `RimeApi* (__cdecl*)(void)`。
        let f: extern "C" fn() -> *const RimeApi = unsafe { std::mem::transmute(sym) };
        let api = f();
        if api.is_null() {
            return Err("rime_get_api returned NULL".into());
        }
        let _ = h;
        Ok(api)
    }
}

use imp::{load_name as load_one_name, load_path};

#[cfg(not(any(unix, windows)))]
fn load_path(_p: &Path) -> Result<*const RimeApi, String> {
    Err("unsupported platform".into())
}

#[cfg(not(any(unix, windows)))]
fn load_one_name(_n: &str) -> Result<*const RimeApi, String> {
    Err("unsupported platform".into())
}

/// 纯路径逻辑，单测用：给定 exe 目录，返回所有候选路径（不含系统搜索）。
#[cfg_attr(not(test), allow(dead_code))] // 仅单测使用：核对候选顺序
pub fn candidate_paths(exe_dir: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for name in LIB_NAMES {
        v.push(exe_dir.join(name));
        v.push(exe_dir.join("lib").join(name));
    }
    v
}

/// 日志里用：把「试过哪些地方」拼成一行。
pub fn describe_attempts(errors: &[String]) -> String {
    if errors.is_empty() {
        return String::from("(未尝试任何路径)");
    }
    errors.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_cover_exe_dir_and_lib_subdir() {
        let dir = Path::new("/opt/kiosk");
        let got = candidate_paths(dir);
        assert!(got.contains(&PathBuf::from("/opt/kiosk").join(LIB_NAMES[0])));
        assert!(got.iter().any(|p| p.starts_with("/opt/kiosk/lib")));
    }

    #[test]
    fn missing_library_is_none_not_panic() {
        let err = load_path(Path::new("/nonexistent/nope.so")).unwrap_err();
        assert!(err.contains("nope.so"), "err = {err}");
    }
}
