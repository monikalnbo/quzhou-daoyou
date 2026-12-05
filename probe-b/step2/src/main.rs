//! 分支 B 最小探针：Rust -> libpinyin 的 FFI 调用。
//!
//! 只声明用到的最小子集，不引第三方绑定 crate：
//!   pinyin_init / pinyin_set_options / pinyin_alloc_instance /
//!   pinyin_parse_more_full_pinyins / pinyin_guess_sentence /
//!   pinyin_get_sentence / pinyin_guess_candidates /
//!   pinyin_get_n_candidate / pinyin_get_candidate / pinyin_get_candidate_string
//!
//! 目标：给定一串拼音，拿到整句 + 候选词。

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_uint};

#[repr(C)]
struct PinyinContext {
    _private: [u8; 0],
}
#[repr(C)]
struct PinyinInstance {
    _private: [u8; 0],
}
#[repr(C)]
struct LookupCandidate {
    _private: [u8; 0],
}

type PinyinOption = c_uint;

// 取自 src/storage/pinyin_custom2.h
const PINYIN_INCOMPLETE: PinyinOption = 1 << 3;
const USE_DIVIDED_TABLE: PinyinOption = 1 << 7;
const USE_RESPLIT_TABLE: PinyinOption = 1 << 8;
const DYNAMIC_ADJUST: PinyinOption = 1 << 9;
const PINYIN_CORRECT_ALL: PinyinOption = 0xFF << 21;
// 取自 src/pinyin.h 的 sort_option_t
const SORT_BY_PHRASE_LENGTH: c_uint = 0x4;
const SORT_BY_FREQUENCY: c_uint = 0x10;

#[link(name = "pinyin")]
extern "C" {
    fn pinyin_init(systemdir: *const c_char, userdir: *const c_char) -> *mut PinyinContext;
    fn pinyin_fini(context: *mut PinyinContext);
    fn pinyin_set_options(context: *mut PinyinContext, options: PinyinOption) -> bool;
    fn pinyin_alloc_instance(context: *mut PinyinContext) -> *mut PinyinInstance;
    fn pinyin_free_instance(instance: *mut PinyinInstance);
    fn pinyin_parse_more_full_pinyins(
        instance: *mut PinyinInstance,
        pinyins: *const c_char,
    ) -> usize;
    fn pinyin_guess_sentence(instance: *mut PinyinInstance) -> bool;
    fn pinyin_get_sentence(
        instance: *mut PinyinInstance,
        index: u8,
        sentence: *mut *mut c_char,
    ) -> bool;
    fn pinyin_guess_candidates(
        instance: *mut PinyinInstance,
        offset: usize,
        sort_option: c_uint,
    ) -> bool;
    fn pinyin_get_n_candidate(instance: *mut PinyinInstance, num: *mut c_uint) -> bool;
    fn pinyin_get_candidate(
        instance: *mut PinyinInstance,
        index: c_uint,
        candidate: *mut *mut LookupCandidate,
    ) -> bool;
    fn pinyin_get_candidate_string(
        instance: *mut PinyinInstance,
        candidate: *const LookupCandidate,
        candidate_string: *mut *const c_char,
    ) -> bool;
    fn g_free(ptr: *mut std::os::raw::c_void);
}

fn cstr(s: &str) -> CString {
    CString::new(s).expect("no interior nul")
}

/// 取一个 g_malloc 出来的 UTF-8 字符串，读完立即 g_free。
unsafe fn take_glib_string(out: *mut c_char) -> Option<String> {
    if out.is_null() {
        return None;
    }
    let s = CStr::from_ptr(out).to_string_lossy().into_owned();
    g_free(out as *mut _);
    Some(s)
}

struct CaseResult {
    input: String,
    parsed: usize,
    sentence: Option<String>,
    candidates: Vec<String>,
}

/// 每轮新建 instance：context 复用，instance 用完即释放，避免 reset 语义问题。
fn run_case(context: *mut PinyinContext, input: &str, max_candidates: usize) -> CaseResult {
    let instance = unsafe { pinyin_alloc_instance(context) };
    assert!(!instance.is_null(), "pinyin_alloc_instance returned NULL");

    let parsed = unsafe { pinyin_parse_more_full_pinyins(instance, cstr(input).as_ptr()) };

    let mut sentence = None;
    if parsed > 0 && unsafe { pinyin_guess_sentence(instance) } {
        let mut out: *mut c_char = std::ptr::null_mut();
        if unsafe { pinyin_get_sentence(instance, 0, &mut out) } {
            sentence = unsafe { take_glib_string(out) };
        }
    }

    let mut candidates = Vec::new();
    if parsed > 0 {
        let ok = unsafe {
            pinyin_guess_candidates(instance, 0, SORT_BY_PHRASE_LENGTH | SORT_BY_FREQUENCY)
        };
        if ok {
            let mut n: c_uint = 0;
            if unsafe { pinyin_get_n_candidate(instance, &mut n) } {
                for i in 0..n.min(max_candidates as c_uint) {
                    let mut cand: *mut LookupCandidate = std::ptr::null_mut();
                    if !unsafe { pinyin_get_candidate(instance, i, &mut cand) } || cand.is_null() {
                        continue;
                    }
                    // 注意：candidate_string 指向实例内部缓冲，不能 g_free。
                    let mut out: *const c_char = std::ptr::null();
                    if unsafe { pinyin_get_candidate_string(instance, cand, &mut out) }
                        && !out.is_null()
                    {
                        candidates.push(
                            unsafe { CStr::from_ptr(out) }.to_string_lossy().into_owned(),
                        );
                    }
                }
            }
        }
    }

    unsafe { pinyin_free_instance(instance) };

    CaseResult {
        input: input.to_string(),
        parsed,
        sentence,
        candidates,
    }
}

fn main() {
    let data_dir =
        std::env::var("LIBPINYIN_DATA").expect("set LIBPINYIN_DATA to libpinyin data dir");

    println!("== libpinyin FFI probe (Rust -> libpinyin) ==");
    println!("data dir: {data_dir}");

    let data = cstr(&data_dir);
    let context = unsafe { pinyin_init(data.as_ptr(), data.as_ptr()) };
    if context.is_null() {
        eprintln!("pinyin_init returned NULL (data dir wrong / data unreadable)");
        std::process::exit(2);
    }
    println!("pinyin_init: OK");

    let options: PinyinOption = PINYIN_INCOMPLETE
        | PINYIN_CORRECT_ALL
        | USE_DIVIDED_TABLE
        | USE_RESPLIT_TABLE
        | DYNAMIC_ADJUST;
    let set = unsafe { pinyin_set_options(context, options) };
    println!("pinyin_set_options: {set}");

    // 词级 → 短句 → 长句，逐步加长。
    // 注意：libpinyin 的全拼解析器不接受空格分隔，空格处就停止解析
    // （step2-d 实测 "ni hao" 只解析出 2，"qing wen ..." 只解析出 4）。
    // 正确输入是连写拼音，或用单引号 ' 当分隔符。
    let cases: &[&str] = &[
        "quzhou",                                       // 词级：衢州
        "nihao",                                        // 词级：你好
        "woxiangququzhou",                              // 短句：我想去衢州
        "jintiantianqizhendehenhao",                    // 句子：今天天气真的很好
        "womenmingtianqujianglangshanwanba",            // 长句：我们明天去江郎山玩吧
        "qingwenjianglangshanmenpiaoduoshaoqian",       // 更长：请问江郎山门票多少钱
        "qing'wen'jianglangshan'menpiao'duoshao'qian",  // 同上，单引号分隔对照
    ];

    let mut results = Vec::new();
    for case in cases {
        results.push(run_case(context, case, 10));
    }

    unsafe { pinyin_fini(context) };

    println!("\n========== 结果 ==========");
    let mut sentence_ok = 0;
    let mut cand_ok = 0;
    for r in &results {
        println!("\n--- input: {:?} ---", r.input);
        // pinyin_parse_more_full_pinyins 的返回值是「已解析的拼音字符数」，
        // 不是音节数（例如 "quzhou" -> 6 个字符 -> 2 个音节）。
        println!("parsed chars: {}", r.parsed);
        match &r.sentence {
            Some(s) => {
                println!("sentence   : {s}");
                sentence_ok += 1;
            }
            None => println!("sentence   : <none>"),
        }
        if r.candidates.is_empty() {
            println!("candidates : <none>");
        } else {
            println!("candidates : {}", r.candidates.join(" | "));
            cand_ok += 1;
        }
    }

    println!(
        "\nsummary: sentence {sentence_ok}/{} cases, candidates {cand_ok}/{} cases",
        results.len(),
        results.len()
    );
    if sentence_ok == 0 && cand_ok == 0 {
        std::process::exit(5);
    }
}
