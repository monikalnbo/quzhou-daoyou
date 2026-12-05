//! librime 的 C API 绑定（`rime_get_api` 结构体 + 自版本化结构）。
//!
//! 为什么走 `rime_get_api` 而不是逐个 `dlsym("RimeProcessKey")`：
//!
//! * **Windows 官方 dll 不导出那些小写函数**。实测 librime 1.18.0 `msvc-x64`
//!   的 `rime.dll` 只导出 `RimeSetup` / `RimeProcessKey` / `RimeGetContext` 这类
//!   大写名（`objdump -p` 可见），而 Linux 发行版（Debian 1.13.1 / Ubuntu 1.7.3）
//!   只导出 **`rime_get_api`**，大写符号被 C++ 名字修饰掉。两边的共同点只有
//!   `rime_get_api`，所以绑定它，一份代码跑两边；
//! * `RimeApi` 是**自版本化结构**：`data_size` 写明提供方有多大，字段只追加不改序。
//!   1.7.3 / 1.13.1 / 1.18.0 的字段前缀完全一致（逐字段核对过），所以一份
//!   `#[repr(C)]` 定义可以同时对接三个版本；新增字段只在 `data_size` 够时才读。
//!
//! 结构体定义是照着 `rime_api.h`（1.13.1，BSD-3）逐字段抄的；这里的注释只写
//! 「我们用得到的那几个」和版本差异，其余照抄保证 `repr(C)` 偏移不错位。
//!
//! 用法见 [`crate::rime::RimeEngine::open`]：加载 dll → 取 `RimeApi` 指针 →
//! 只碰 `data_size` 覆盖到 `get_context` / `select_candidate_on_current_page`
//! 为止的字段（1.7.3 起就有）。

#![allow(non_snake_case, non_camel_case_types, dead_code)]

use std::ffi::{c_char, c_int, c_void};

pub type RimeSessionId = usize;
pub type RimeNotificationHandler =
    Option<extern "C" fn(*mut c_void, RimeSessionId, *const c_char, *const c_char)>;

/// `RimeTraits`：1.6 起布局没变（`data_size` + 12 个指针 / 1 个 int）。
///
/// 注意 `data_size` 的写法：`RIME_STRUCT_INIT` 宏是
/// `data_size = sizeof(Type) - sizeof(data_size)`，不是整个结构的大小
/// （自版本化结构只算 `data_size` 之后的字节）。写错会让 librime 认为
/// 「你只提供了 data_size 一个字段」，后面全是空指针 —— 实测表现是部署失败。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeTraits {
    pub data_size: c_int,
    pub shared_data_dir: *const c_char,
    pub user_data_dir: *const c_char,
    pub distribution_name: *const c_char,
    pub distribution_code_name: *const c_char,
    pub distribution_version: *const c_char,
    pub app_name: *const c_char,
    pub modules: *const *const c_char,
    pub min_log_level: c_int,
    pub log_dir: *const c_char,
    pub prebuilt_data_dir: *const c_char,
    pub staging_dir: *const c_char,
}

impl RimeTraits {
    /// 全空、`data_size` 按 librime 的算法填好（对应 `RIME_STRUCT_INIT`）。
    pub fn new() -> Self {
        Self {
            data_size: (std::mem::size_of::<Self>() - std::mem::size_of::<c_int>()) as c_int,
            shared_data_dir: std::ptr::null(),
            user_data_dir: std::ptr::null(),
            distribution_name: std::ptr::null(),
            distribution_code_name: std::ptr::null(),
            distribution_version: std::ptr::null(),
            app_name: std::ptr::null(),
            modules: std::ptr::null(),
            min_log_level: 0,
            log_dir: std::ptr::null(),
            prebuilt_data_dir: std::ptr::null(),
            staging_dir: std::ptr::null(),
        }
    }
}

impl Default for RimeTraits {
    fn default() -> Self {
        Self::new()
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeComposition {
    pub length: c_int,
    pub cursor_pos: c_int,
    pub sel_start: c_int,
    pub sel_end: c_int,
    pub preedit: *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeCandidate {
    pub text: *mut c_char,
    pub comment: *mut c_char,
    pub reserved: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeMenu {
    pub page_size: c_int,
    pub page_no: c_int,
    pub is_last_page: c_int,
    pub highlighted_candidate_index: c_int,
    pub num_candidates: c_int,
    pub candidates: *mut RimeCandidate,
    pub select_keys: *mut c_char,
}

/// `RimeContext`。`data_size` 只覆盖到 `commit_text_preview` 之后（0.9.2 布局），
/// 这样 1.7.3 起的任何版本都能安全读；`select_labels` 是我们**没有**声明在
/// `data_size` 里的尾字段吗？—— 不，这里声明了，但只在 `data_size` 够大时才读它，
/// 读之前用 [`has_member`] 判断（1.7.3 就带了这两个字段，实测可用）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeContext {
    pub data_size: c_int,
    pub composition: RimeComposition,
    pub menu: RimeMenu,
    pub commit_text_preview: *mut c_char,
    pub select_labels: *mut *mut c_char,
}

impl RimeContext {
    pub fn new() -> Self {
        // SAFETY: 全零是 C 结构体合法的初始状态（指针空、整数 0）。
        unsafe { std::mem::zeroed() }
    }
    /// 按 `RIME_STRUCT_INIT` 的算法填 `data_size`。
    pub fn init(mut self) -> Self {
        self.data_size = (std::mem::size_of::<Self>() - std::mem::size_of::<c_int>()) as c_int;
        self
    }
}

impl Default for RimeContext {
    fn default() -> Self {
        Self::new().init()
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeCommit {
    pub data_size: c_int,
    pub text: *mut c_char,
}

impl RimeCommit {
    pub fn new() -> Self {
        Self {
            data_size: (std::mem::size_of::<Self>() - std::mem::size_of::<c_int>()) as c_int,
            text: std::ptr::null_mut(),
        }
    }
}

impl Default for RimeCommit {
    fn default() -> Self {
        Self::new()
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeStatus {
    pub data_size: c_int,
    pub schema_id: *mut c_char,
    pub schema_name: *mut c_char,
    pub is_disabled: c_int,
    pub is_composing: c_int,
    pub is_ascii_mode: c_int,
    pub is_full_shape: c_int,
    pub is_simplified: c_int,
    pub is_traditional: c_int,
    pub is_ascii_punct: c_int,
}

/// `RimeSchemaList` / `RimeSchemaInfo`（只有 `get_schema_list` 用得到）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeSchemaInfo {
    pub schema_id: *mut c_char,
    pub name: *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeSchemaList {
    pub size: usize,
    pub list: *mut RimeSchemaInfo,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RimeStringSlice {
    pub str_: *mut c_char,
    pub length: usize,
}

/// 只用于占位：我们知道这几个原生结构在 `RimeApi` 里出现的位置，但不用它们的内容。
#[repr(C)]
pub struct RimeConfig {
    pub ptr: *mut c_void,
}

#[repr(C)]
pub struct RimeConfigIterator {
    pub list: *mut c_void,
    pub map: *mut c_void,
    pub index: c_int,
    pub key: *const c_char,
    pub path: *const c_char,
}

#[repr(C)]
pub struct RimeCandidateListIterator {
    pub ptr: *mut c_void,
    pub index: c_int,
    pub candidate: RimeCandidate,
}

#[repr(C)]
pub struct RimeModule {
    pub data_size: c_int,
    pub name: *const c_char,
}

/// `RimeApi`：1.0 起的全部函数指针，**按 `rime_api.h` 的顺序逐字段对齐**。
///
/// 字段顺序不能动！librime 是按偏移填表的，插一个字段后面全错位。
/// 这里相对 1.13.1 的有意差异：把 1.13.1 里的 `typedef` 别名展开成原生类型，
/// 语义不变。
#[repr(C)]
pub struct RimeApi {
    /// 提供方（librime 实例）填写的自身大小：`sizeof(RimeApi) - sizeof(data_size)`。
    pub data_size: c_int,
    pub setup: extern "C" fn(a0: *mut RimeTraits),
    pub set_notification_handler: extern "C" fn(a0: RimeNotificationHandler, a1: *mut c_void),
    pub initialize: extern "C" fn(a0: *mut RimeTraits),
    pub finalize: extern "C" fn(),
    pub start_maintenance: extern "C" fn(a0: c_int) -> c_int,
    pub is_maintenance_mode: extern "C" fn() -> c_int,
    pub join_maintenance_thread: extern "C" fn(),
    pub deployer_initialize: extern "C" fn(a0: *mut RimeTraits),
    pub prebuild: extern "C" fn() -> c_int,
    pub deploy: extern "C" fn() -> c_int,
    pub deploy_schema: extern "C" fn(a0: *const c_char) -> c_int,
    pub deploy_config_file: extern "C" fn(a0: *const c_char, a1: *const c_char) -> c_int,
    pub sync_user_data: extern "C" fn() -> c_int,
    pub create_session: extern "C" fn() -> RimeSessionId,
    pub find_session: extern "C" fn(a0: RimeSessionId) -> c_int,
    pub destroy_session: extern "C" fn(a0: RimeSessionId) -> c_int,
    pub cleanup_stale_sessions: extern "C" fn(),
    pub cleanup_all_sessions: extern "C" fn(),
    pub process_key: extern "C" fn(a0: RimeSessionId, a1: c_int, a2: c_int) -> c_int,
    pub commit_composition: extern "C" fn(a0: RimeSessionId) -> c_int,
    pub clear_composition: extern "C" fn(a0: RimeSessionId),
    pub get_commit: extern "C" fn(a0: RimeSessionId, a1: *mut RimeCommit) -> c_int,
    pub free_commit: extern "C" fn(a0: *mut RimeCommit) -> c_int,
    pub get_context: extern "C" fn(a0: RimeSessionId, a1: *mut RimeContext) -> c_int,
    pub free_context: extern "C" fn(a0: *mut RimeContext) -> c_int,
    pub get_status: extern "C" fn(a0: RimeSessionId, a1: *mut RimeStatus) -> c_int,
    pub free_status: extern "C" fn(a0: *mut RimeStatus) -> c_int,
    pub set_option: extern "C" fn(a0: RimeSessionId, a1: *const c_char, a2: c_int),
    pub get_option: extern "C" fn(a0: RimeSessionId, a1: *const c_char) -> c_int,
    pub set_property: extern "C" fn(a0: RimeSessionId, a1: *const c_char, a2: *const c_char),
    pub get_property: extern "C" fn(a0: RimeSessionId, a1: *const c_char, a2: *const c_char, a3: usize) -> c_int,
    pub get_schema_list: extern "C" fn(a0: *mut RimeSchemaList) -> c_int,
    pub free_schema_list: extern "C" fn(a0: *mut RimeSchemaList),
    pub get_current_schema: extern "C" fn(a0: RimeSessionId, a1: *const c_char, a2: usize) -> c_int,
    pub select_schema: extern "C" fn(a0: RimeSessionId, a1: *const c_char) -> c_int,
    pub schema_open: extern "C" fn(a0: *const c_char, a1: *mut RimeConfig) -> c_int,
    pub config_open: extern "C" fn(a0: *const c_char, a1: *mut RimeConfig) -> c_int,
    pub config_close: extern "C" fn(a0: *mut RimeConfig) -> c_int,
    pub config_get_bool: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: *mut c_int) -> c_int,
    pub config_get_int: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: *mut c_int) -> c_int,
    pub config_get_double: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: *mut f64) -> c_int,
    pub config_get_string: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: *const c_char, a3: usize) -> c_int,
    pub config_get_cstring: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char) -> *const c_char,
    pub config_update_signature: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char) -> c_int,
    pub config_begin_map: extern "C" fn(a0: *mut RimeConfigIterator, a1: *mut RimeConfig, a2: *const c_char) -> c_int,
    pub config_next: extern "C" fn(a0: *mut RimeConfigIterator) -> c_int,
    pub config_end: extern "C" fn(a0: *mut RimeConfigIterator),
    pub simulate_key_sequence: extern "C" fn(a0: RimeSessionId, a1: *const c_char) -> c_int,
    pub register_module: extern "C" fn(a0: *mut RimeModule) -> c_int,
    pub find_module: extern "C" fn(a0: *const c_char) -> *mut RimeModule,
    pub run_task: extern "C" fn(a0: *const c_char) -> c_int,
    pub get_shared_data_dir: extern "C" fn() -> *const c_char,
    pub get_user_data_dir: extern "C" fn() -> *const c_char,
    pub get_sync_dir: extern "C" fn() -> *const c_char,
    pub get_user_id: extern "C" fn() -> *const c_char,
    pub get_user_data_sync_dir: extern "C" fn(a0: *const c_char, a1: usize),
    pub config_init: extern "C" fn(a0: *mut RimeConfig) -> c_int,
    pub config_load_string: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char) -> c_int,
    pub config_set_bool: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: c_int) -> c_int,
    pub config_set_int: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: c_int) -> c_int,
    pub config_set_double: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: f64) -> c_int,
    pub config_set_string: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: *const c_char) -> c_int,
    pub config_get_item: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: *mut RimeConfig) -> c_int,
    pub config_set_item: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char, a2: *mut RimeConfig) -> c_int,
    pub config_clear: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char) -> c_int,
    pub config_create_list: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char) -> c_int,
    pub config_create_map: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char) -> c_int,
    pub config_list_size: extern "C" fn(a0: *mut RimeConfig, a1: *const c_char) -> usize,
    pub config_begin_list: extern "C" fn(a0: *mut RimeConfigIterator, a1: *mut RimeConfig, a2: *const c_char) -> c_int,
    pub get_input: extern "C" fn(a0: RimeSessionId) -> *const c_char,
    pub get_caret_pos: extern "C" fn(a0: RimeSessionId) -> usize,
    pub select_candidate: extern "C" fn(a0: RimeSessionId, a1: usize) -> c_int,
    pub get_version: extern "C" fn() -> *const c_char,
    pub set_caret_pos: extern "C" fn(a0: RimeSessionId, a1: usize),
    pub select_candidate_on_current_page: extern "C" fn(a0: RimeSessionId, a1: usize) -> c_int,
    pub candidate_list_begin: extern "C" fn(a0: RimeSessionId, a1: *mut RimeCandidateListIterator) -> c_int,
    pub candidate_list_next: extern "C" fn(a0: *mut RimeCandidateListIterator) -> c_int,
    pub candidate_list_end: extern "C" fn(a0: *mut RimeCandidateListIterator),
    pub user_config_open: extern "C" fn(a0: *const c_char, a1: *mut RimeConfig) -> c_int,
    pub candidate_list_from_index: extern "C" fn(a0: RimeSessionId, a1: *mut RimeCandidateListIterator, a2: c_int) -> c_int,
    pub get_prebuilt_data_dir: extern "C" fn() -> *const c_char,
    pub get_staging_dir: extern "C" fn() -> *const c_char,
    pub commit_proto: extern "C" fn(a0: RimeSessionId, a1: *mut c_void),
    pub context_proto: extern "C" fn(a0: RimeSessionId, a1: *mut c_void),
    pub status_proto: extern "C" fn(a0: RimeSessionId, a1: *mut c_void),
    pub get_state_label: extern "C" fn(a0: RimeSessionId, a1: *const c_char, a2: c_int) -> *const c_char,
    pub delete_candidate: extern "C" fn(a0: RimeSessionId, a1: usize) -> c_int,
    pub delete_candidate_on_current_page: extern "C" fn(a0: RimeSessionId, a1: usize) -> c_int,
    pub get_state_label_abbreviated: extern "C" fn(a0: RimeSessionId, a1: *const c_char, a2: c_int, a3: c_int) -> RimeStringSlice,
    pub set_input: extern "C" fn(a0: RimeSessionId, a1: *const c_char) -> c_int,
    pub get_shared_data_dir_s: extern "C" fn(a0: *const c_char, a1: usize),
    pub get_user_data_dir_s: extern "C" fn(a0: *const c_char, a1: usize),
    pub get_prebuilt_data_dir_s: extern "C" fn(a0: *const c_char, a1: usize),
    pub get_staging_dir_s: extern "C" fn(a0: *const c_char, a1: usize),
    pub get_sync_dir_s: extern "C" fn(a0: *const c_char, a1: usize),
    pub highlight_candidate: extern "C" fn(a0: RimeSessionId, a1: usize) -> c_int,
    pub highlight_candidate_on_current_page: extern "C" fn(a0: RimeSessionId, a1: usize) -> c_int,
    /// 第二个参数是 `Bool backward`（C 侧 `c_int`），**不是页数差**。
    pub change_page: extern "C" fn(a0: RimeSessionId, a1: c_int) -> c_int,
}

/// `RIME_API_AVAILABLE(api, func)` 的 Rust 版：字段地址落在 `data_size` 之内才允许调用。
///
/// 1.7.3 没有 `change_page` / `select_candidate`，直接调会越过对方提供的表。
pub fn has_member(api: &RimeApi, offset_of: usize) -> bool {
    (std::mem::size_of::<c_int>() + api.data_size as usize) > offset_of
}

/// 取 `RimeApi::change_page` 与 `get_context` 的偏移，供 [`has_member`] 用。
pub fn offset_of_change_page() -> usize {
    std::mem::offset_of!(RimeApi, change_page)
}
