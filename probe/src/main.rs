//! 分支A · librime 最小探针（静态链接导入库 `rime.lib`，运行时加载 `rime.dll`）。
//!
//! 只证明一件事：**Rust 侧能链接 librime 并成功调用真实函数**。
//! 调用链（每一步打印真实返回值与文字）：
//!
//! ```text
//! rime_get_api() -> api 表指针 & data_size
//! RimeSetup + RimeInitialize(traits)  -> 初始化引擎
//! RimeStartMaintenance(1) + RimeJoinMaintenanceThread() -> 部署内嵌拼音方案
//! RimeCreateSession() -> 会话 id
//! RimeSelectSchema(sid, "pinyin_simp")
//! RimeProcessKey(sid, 'n','i','h','a','o') -> 组字
//! RimeGetContext -> 候选列表（打印前 5 条）
//! RimeCommitComposition + RimeGetCommit -> 上屏文本
//! ```
//!
//! 任一必需步骤失败退出码 1；成功打印 `PROBE-OK` 与上屏文本。
//! 数据目录、时区预算都在下面常量里，方便对照报告。

use std::ffi::{c_char, c_int, c_void, CString};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// librime C API 声明（逐字段照 rime_api.h 1.18.0）
// ---------------------------------------------------------------------------

type Bool = c_int;
type RimeSessionId = usize;

#[repr(C)]
struct RimeTraits {
    data_size: c_int,
    shared_data_dir: *const c_char,
    user_data_dir: *const c_char,
    distribution_name: *const c_char,
    distribution_code_name: *const c_char,
    distribution_version: *const c_char,
    app_name: *const c_char,
    modules: *const *const c_char,
    min_log_level: c_int,
    log_dir: *const c_char,
    prebuilt_data_dir: *const c_char,
    staging_dir: *const c_char,
}

impl RimeTraits {
    fn new() -> Self {
        // RIME_STRUCT_INIT：data_size = sizeof(Type) - sizeof(data_size)
        let mut t: RimeTraits = unsafe { std::mem::zeroed() };
        t.data_size = (std::mem::size_of::<RimeTraits>() - std::mem::size_of::<c_int>()) as c_int;
        t
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RimeComposition {
    length: c_int,
    cursor_pos: c_int,
    sel_start: c_int,
    sel_end: c_int,
    preedit: *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RimeCandidate {
    text: *mut c_char,
    comment: *mut c_char,
    reserved: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RimeMenu {
    page_size: c_int,
    page_no: c_int,
    is_last_page: Bool,
    highlighted_candidate_index: c_int,
    num_candidates: c_int,
    candidates: *mut RimeCandidate,
    select_keys: *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RimeContext {
    data_size: c_int,
    composition: RimeComposition,
    menu: RimeMenu,
    commit_text_preview: *mut c_char,
    select_labels: *mut *mut c_char,
}

#[repr(C)]
struct RimeCommit {
    data_size: c_int,
    text: *mut c_char,
}

// 探针不用 RimeApi 结构体：只按名字调用导出的 C 函数，这样「静态链接
// 导入库」这件事本身就被验证到了。下面全是 rime_api.h 里的 C 入口。
extern "C" {
    fn rime_get_api() -> *const c_void;
    fn RimeSetup(traits: *mut RimeTraits);
    fn RimeInitialize(traits: *mut RimeTraits);
    fn RimeFinalize();
    fn RimeStartMaintenance(full_check: Bool) -> Bool;
    fn RimeJoinMaintenanceThread();
    fn RimeCreateSession() -> RimeSessionId;
    fn RimeDestroySession(sid: RimeSessionId) -> Bool;
    fn RimeSelectSchema(sid: RimeSessionId, schema_id: *const c_char) -> Bool;
    fn RimeProcessKey(sid: RimeSessionId, keycode: c_int, mask: c_int) -> Bool;
    fn RimeGetContext(sid: RimeSessionId, ctx: *mut RimeContext) -> Bool;
    fn RimeFreeContext(ctx: *mut RimeContext) -> Bool;
    fn RimeCommitComposition(sid: RimeSessionId) -> Bool;
    fn RimeGetCommit(sid: RimeSessionId, commit: *mut RimeCommit) -> Bool;
    fn RimeFreeCommit(commit: *mut RimeCommit) -> Bool;
    fn RimeGetSchemaList(list: *mut RimeSchemaList) -> Bool;
    fn RimeFreeSchemaList(list: *mut RimeSchemaList);
    fn RimeGetUserDataDir() -> *const c_char;
}

#[repr(C)]
struct RimeSchemaListItem {
    schema_id: *mut c_char,
    name: *mut c_char,
    reserved: *mut c_void,
}

#[repr(C)]
struct RimeSchemaList {
    size: usize,
    list: *mut RimeSchemaListItem,
}

// ---------------------------------------------------------------------------
// 探针本体
// ---------------------------------------------------------------------------

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn step_ok(name: &str, detail: impl std::fmt::Display) {
    println!("[ok] {name}: {detail}");
}

fn fail(name: &str, detail: impl std::fmt::Display) -> ! {
    println!("[FAIL] {name}: {detail}");
    std::process::exit(1);
}

/// 把 `shared/` 数据目录和 `user/` 工作目录指到参数给的根目录下。
fn dirs(root: &Path) -> (PathBuf, PathBuf) {
    let shared = root.join("shared");
    let user = root.join("user");
    std::fs::create_dir_all(&shared).expect("建 shared 目录失败");
    std::fs::create_dir_all(&user).expect("建 user 目录失败");
    (shared, user)
}

fn main() {
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("rime-link-probe-{}", std::process::id()))
        });
    println!("数据根目录：{}", root.display());
    let (shared, user) = dirs(&root);

    // 1) 静态链接的导入库 -> rime_get_api
    // SAFETY: rime.dll 必须与 exe 同目录（CI 里显式拷过去）；rime_get_api 返回
    // 指向静态函数表的指针，进程生命周期内有效。
    let api = unsafe { rime_get_api() };
    if api.is_null() {
        fail("rime_get_api", "返回空指针");
    }
    let api_data_size = unsafe { *(api as *const c_int) };
    step_ok(
        "链接 librime",
        format!("rime_get_api()={api:p}，RimeApi::data_size={api_data_size}（字段之后字节数）"),
    );

    // 2) setup + initialize
    let c_shared = CString::new(shared.to_string_lossy().as_bytes()).unwrap();
    let c_user = CString::new(user.to_string_lossy().as_bytes()).unwrap();
    let c_name = CString::new("RimeLinkProbe").unwrap();
    let c_code = CString::new("rime-link-probe").unwrap();
    let c_ver = CString::new("0.1.0").unwrap();
    let c_app = CString::new("rime.linkprobe").unwrap();
    let mut traits = RimeTraits::new();
    traits.shared_data_dir = c_shared.as_ptr();
    traits.user_data_dir = c_user.as_ptr();
    traits.distribution_name = c_name.as_ptr();
    traits.distribution_code_name = c_code.as_ptr();
    traits.distribution_version = c_ver.as_ptr();
    traits.app_name = c_app.as_ptr();
    traits.min_log_level = 1;
    // traits 必须活到 initialize 之后：这里是 main 栈上的局部，后续不挪动，
    // 函数结束前调 finalize，符合 librime「记住指针」的要求。
    unsafe {
        RimeSetup(&mut traits);
        RimeInitialize(&mut traits);
    }
    step_ok(
        "RimeSetup + RimeInitialize",
        format!("user={:?}", cstr(unsafe { RimeGetUserDataDir() })),
    );

    // 3) 部署（把 shared/ 里的方案编译成引擎格式）
    // 超时上限说明见报告：这一步在本探针里是同步等待，CI 侧对整步设了 15 分钟上限。
    let t0 = std::time::Instant::now();
    unsafe {
        let ok = RimeStartMaintenance(1);
        RimeJoinMaintenanceThread();
        step_ok("RimeStartMaintenance(1) + JoinMaintenanceThread", format!("返回 {ok}，耗时 {:.2?}", t0.elapsed()));
    }
    // 4) 会话 + 方案
    let sid = unsafe { RimeCreateSession() };
    if sid == 0 {
        fail("RimeCreateSession", "返回 0（会话创建失败）");
    }
    step_ok("RimeCreateSession", format!("session_id={sid}"));

    let schema = CString::new("pinyin_simp").unwrap();
    let sel = unsafe { RimeSelectSchema(sid, schema.as_ptr()) };
    if sel == 0 {
        fail("RimeSelectSchema(pinyin_simp)", "返回 0（方案没部署上 / 数据目录不对）");
    }
    step_ok("RimeSelectSchema(pinyin_simp)", "返回 1（真选上了）");

    // 5) 组字：逐键喂 nihao
    for ch in "nihao".chars() {
        unsafe {
            RimeProcessKey(sid, ch as c_int, 0);
        }
    }
    let mut ctx: RimeContext = unsafe { std::mem::zeroed() };
    ctx.data_size = (std::mem::size_of::<RimeContext>() - std::mem::size_of::<c_int>()) as c_int;
    if unsafe { RimeGetContext(sid, &mut ctx) } == 0 {
        fail("RimeGetContext(nihao)", "返回 0");
    }
    let preedit = cstr(ctx.composition.preedit);
    let n = ctx.menu.num_candidates.max(0) as usize;
    let mut cands = Vec::new();
    for i in 0..n.min(5) {
        // SAFETY: i < num_candidates，指针非空（n>0 时由 librime 填充）。
        let c = unsafe { &*ctx.menu.candidates.add(i) };
        cands.push(cstr(c.text));
    }
    step_ok(
        "RimeProcessKey nihao + RimeGetContext",
        format!("preedit='{preedit}'，本页 {n} 条，前 {} 条 {:?}", cands.len(), cands),
    );
    unsafe { RimeFreeContext(&mut ctx) };

    // 6) 上屏：选第一条靠空格键（真实按键，不 fake API 表）
    let space_consumed = unsafe { RimeProcessKey(sid, 0x20, 0) };
    let mut commit = RimeCommit {
        data_size: (std::mem::size_of::<RimeCommit>() - std::mem::size_of::<c_int>()) as c_int,
        text: std::ptr::null_mut(),
    };
    let got = unsafe { RimeGetCommit(sid, &mut commit) };
    let text = if got != 0 { cstr(commit.text) } else { String::new() };
    if got != 0 {
        unsafe { RimeFreeCommit(&mut commit) };
    }
    if text.is_empty() {
        fail(
            "上屏",
            format!("空格键 返回 {space_consumed}，但 RimeGetCommit 没拿到文本（got={got}）"),
        );
    }
    step_ok("上屏", format!("空格键 返回 {space_consumed}，RimeGetCommit 文本 = '{text}'"));

    // 7) 方案清单（证明部署真的产出了方案）
    let mut list = RimeSchemaList { size: 0, list: std::ptr::null_mut() };
    let mut ids = Vec::new();
    if unsafe { RimeGetSchemaList(&mut list) } != 0 {
        for i in 0..list.size {
            // SAFETY: i < list.size。
            let item = unsafe { &*list.list.add(i) };
            ids.push(cstr(item.schema_id));
        }
        unsafe { RimeFreeSchemaList(&mut list) };
    }
    step_ok("RimeGetSchemaList", format!("{:?}", ids));

    unsafe {
        RimeDestroySession(sid);
        RimeFinalize();
    }

    println!("PROBE-OK nihao->{text}（librime 被 Rust 链接并真实调用成功）");
}
