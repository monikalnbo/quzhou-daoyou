# 分支 B：内嵌 libpinyin 最小可行性探针（最终报告）

- 仓库：`monikalnbo/quzhou-daoyou`
- 分支：`feat/ime-probe-libpinyin`，从 main `0c11875` 切出，**未合并、main 未改动**（见文末校验）
- 探针本体：`probe-b/step2/`（`Cargo.toml` / `build.rs` / `src/main.rs`）
- CI：`.github/workflows/ime-probe-libpinyin.yml`（只在 ubuntu-22.04 跑本探针）
- 结论：**技术上可行（能链接、能真实调用、能整句组词）；工程上不建议进入产品**（许可证硬冲突 + Windows 构建壁垒 + 体积，详见第五节）

> 所有结论都来自真实 Actions run（下表 run id 可在
> `https://github.com/monikalnbo/quzhou-daoyou/actions` 直接查）。本机没有跑过任何
> `cargo build/check`；Windows 体积增量是**基于真实产物的推算**，已在文中标注。

---

## 一、真实 Actions run 一览（按时间顺序）

| # | step | run id | 做了什么 | 结论 |
|---|------|--------|----------|------|
| 1 | step1-a | 47532871788 | 首次自编 libpinyin 2.10.2（官方 release tarball，自带模型数据） | **失败**：库已编出（`libpinyin.so.15.0.0`，840K），仅最后 `du` 检查写错路径（`share/` 应为 `lib/libpinyin/data`） |
| 2 | step1-b | 47533141775 | 修正数据目录核对，断言 `table.conf` / `*.bin` / `bigram.db` 齐全 | **success**：全绿；库 840K，数据目录 48M |
| 3 | step2-a | 47533306452 | Rust FFI 编译 + 运行 | **失败**：运行步 `set -u` 下 `LD_LIBRARY_PATH` 未定义（前 6 步全绿，编译已通过） |
| 4 | step2-b | 47533494021 | 修上一处 shell 变量 | **失败**：`probe-b/step2` 被当作根 workspace 成员，报 “current package believes it's in a workspace when it's not” |
| 5 | step2-c | 47533660884 | 加空 `[workspace]` 隔断；运行步加 sysroot | **失败**：二进制链接的是动态 `libstd-*.so`（仓库根 `.cargo/config.toml` 设了 `-C prefer-dynamic`），rpath 只有 `$ORIGIN/deps`，找不到 libstd |
| 6 | step2-d | 47533892489 | 把 `$(rustc --print sysroot)/lib` 加进 `LD_LIBRARY_PATH` | **失败**：libstd 实际在 sysroot 的 `lib/rustlib/x86_64-unknown-linux-gnu/lib/`，单层 `lib` 仍找不到 |
| 7 | step2-e | **47534078112** | 用 `find` 定位 `libstd-*.so` 所在目录再加进路径 | **success（首次真实跑起来）**：库链接、`pinyin_init` OK，7/7 组拿到整句和候选 |
| 8 | step3 | **47534532117** | 发现全拼解析器**不接受空格**，改喂连写拼音（+ 单引号对照） | **success**：整句组句成立，7/7 组 sentence+candidate（报告正文采用此 run） |
| 9 | step3b | **47534717342** | 仅修正输出标签（`parsed keys`→`parsed chars`，返回值是字符数不是音节数） | **success**：与 step3 同结果，最终引用 run |

关于「反复失败」的说明（硬约束里的约定）：第 3、4、5、6 次都是**同一类环境问题**
（cargo workspace 隔离 / 动态 libstd 路径），每次都已拿到具体报错原文并有明确修改，
属于「小步快跑」内的正常迭代，不是卡死。第 7 次起不再失败。**运行环境**：因为
libpinyin 源码不面向 Windows（`src/include/memory_chunk.h` 无条件 `#include <unistd.h>`、
用 mmap），且 MSYS2 无现成包，probe 跑在 **ubuntu-22.04**（与仓库既有 Linux CI 同一 glibc
基线），用以回答「能否被 Rust 链接并调用」这个核心问题。

---

## 二、最小调用代码（真实文件：`probe-b/step2/src/main.rs`）

纯 FFI，不引第三方绑定 crate，只声明用到的 `pinyin.h` 公开 API。

```rust
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_uint};

#[repr(C)] struct PinyinContext   { _private: [u8; 0] }
#[repr(C)] struct PinyinInstance  { _private: [u8; 0] }
#[repr(C)] struct LookupCandidate { _private: [u8; 0] }

#[link(name = "pinyin")]           // build.rs 里给出 LIBPINYIN_PREFIX/lib 搜索路径
extern "C" {
    fn pinyin_init(systemdir: *const c_char, userdir: *const c_char) -> *mut PinyinContext;
    fn pinyin_fini(context: *mut PinyinContext);
    fn pinyin_set_options(context: *mut PinyinContext, options: c_uint) -> bool;
    fn pinyin_alloc_instance(context: *mut PinyinContext) -> *mut PinyinInstance;
    fn pinyin_free_instance(instance: *mut PinyinInstance);
    fn pinyin_parse_more_full_pinyins(instance: *mut PinyinInstance,
                                      pinyins: *const c_char) -> usize;
    fn pinyin_guess_sentence(instance: *mut PinyinInstance) -> bool;
    fn pinyin_get_sentence(instance: *mut PinyinInstance, index: u8,
                           sentence: *mut *mut c_char) -> bool;   // 返回串需 g_free
    fn pinyin_guess_candidates(instance: *mut PinyinInstance, offset: usize,
                               sort_option: c_uint) -> bool;
    fn pinyin_get_n_candidate(instance: *mut PinyinInstance, num: *mut c_uint) -> bool;
    fn pinyin_get_candidate(instance: *mut PinyinInstance, index: c_uint,
                            candidate: *mut *mut LookupCandidate) -> bool;
    fn pinyin_get_candidate_string(instance: *mut PinyinInstance,
                                   candidate: *const LookupCandidate,
                                   out: *mut *const c_char) -> bool; // 内部缓冲，不要 g_free
    fn g_free(ptr: *mut std::os::raw::c_void);
}

fn run_case(ctx: *mut PinyinContext, input: &str) -> (Option<String>, Vec<String>) {
    let inst = unsafe { pinyin_alloc_instance(ctx) };
    let pinyins = CString::new(input).unwrap();
    let parsed = unsafe { pinyin_parse_more_full_pinyins(inst, pinyins.as_ptr()) };

    let mut sentence = None;
    if parsed > 0 && unsafe { pinyin_guess_sentence(inst) } {
        let mut out: *mut c_char = std::ptr::null_mut();
        if unsafe { pinyin_get_sentence(inst, 0, &mut out) } && !out.is_null() {
            sentence = Some(unsafe { CStr::from_ptr(out) }.to_string_lossy().into_owned());
            unsafe { g_free(out as *mut _) };
        }
    }

    let mut cands = Vec::new();
    if parsed > 0
        && unsafe { pinyin_guess_candidates(inst, 0, 0x4 /*长度*/ | 0x10 /*词频*/) }
    {
        let mut n: c_uint = 0;
        if unsafe { pinyin_get_n_candidate(inst, &mut n) } {
            for i in 0..n {
                let mut c: *mut LookupCandidate = std::ptr::null_mut();
                let mut s: *const c_char = std::ptr::null();
                if unsafe { pinyin_get_candidate(inst, i, &mut c) } && !c.is_null()
                    && unsafe { pinyin_get_candidate_string(inst, c, &mut s) } && !s.is_null()
                {
                    cands.push(unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned());
                }
            }
        }
    }
    unsafe { pinyin_free_instance(inst) };
    (sentence, cands)
}

fn main() {
    let data = CString::new(std::env::var("LIBPINYIN_DATA").unwrap()).unwrap();
    let ctx = unsafe { pinyin_init(data.as_ptr(), data.as_ptr()) };
    assert!(!ctx.is_null());
    // PINYIN_INCOMPLETE | PINYIN_CORRECT_ALL | USE_DIVIDED_TABLE | USE_RESPLIT_TABLE | DYNAMIC_ADJUST
    unsafe { pinyin_set_options(ctx, (1<<3) | (0xFF<<21) | (1<<7) | (1<<8) | (1<<9)) };
    let (s, c) = run_case(ctx, "qingwenjianglangshanmenpiaoduoshaoqian");
    println!("sentence   : {s:?}");
    println!("candidates : {}", c.join(" | "));
    unsafe { pinyin_fini(ctx) };
}
```

`build.rs`（真实内容）：读 `LIBPINYIN_PREFIX` → `link-search` → `link-lib=pinyin`，
再通过 `pkg-config --libs glib-2.0` 补 glib 链接参数（libpinyin 的字符串用 glib 内存管理）。

---

## 三、真实输出（run 47534717342，原样）

```
== libpinyin FFI probe (Rust -> libpinyin) ==
data dir: .../build/install/lib/libpinyin/data
pinyin_init: OK
pinyin_set_options: true

--- input: "quzhou" ---
parsed chars: 6
sentence   : 衢州
candidates : 衢州 | 曲周 | 衢州市 | 曲轴 | 区 | 去 | 曲 | 取 | 趣 | 渠

--- input: "nihao" ---
parsed chars: 5
sentence   : 你好
candidates : 你好 | 你好吗 | 你 | 尼 | 呢 | 泥 | 妮 | 拟 | 逆 | 倪

--- input: "woxiangququzhou" ---
parsed chars: 15
sentence   : 我想去衢州
candidates : 我想去衢州 | 我想曲曲肘 | 我想去取州 | 我想 | 我 | 沃 | 卧 | 窝 | 握 | 涡

--- input: "jintiantianqizhendehenhao" ---
parsed chars: 25
sentence   : 今天天气真的很好
candidates : 今天天气真的很好 | 今天天气真的很号 | 今天天气镇的很好 | 今天天气 | 今天 | 金 | 今 | 进 | 近 | 仅

--- input: "womenmingtianqujianglangshanwanba" ---
parsed chars: 33
sentence   : 我们明天去江郎山万把
candidates : 我们明天去江郎山万把 | 我们明天去江郎山万八 | 我们明天去江郎山万巴 | 我们 | 我 | 沃 | 卧 | 窝 | 握 | 涡

--- input: "qingwenjianglangshanmenpiaoduoshaoqian" ---
parsed chars: 38
sentence   : 请问江郎山门票多少钱
candidates : 请问江郎山门票多少钱 | 请问江郎山门票多少前 | 请问 | 清 | 请 | 青 | 情 | 亲 | 庆 | 轻

--- input: "qing'wen'jianglangshan'menpiao'duoshao'qian" ---
parsed chars: 43
sentence   : 请问江郎山门票多少钱
candidates : 请问江郎山门票多少钱 | 请问江郎山门票多少前 | 请问 | 清 | 请 | 青 | 情 | 亲 | 庆 | 轻

summary: sentence 7/7 cases, candidates 7/7 cases
open .../data/user.conf failed.        <- 用户词库目录只传了系统目录，无用户词库，属预期
=== probe exit: 0 ===
```

---

## 四、组词能力评估（诚实版）

**能做到**：
- **词级**：`quzhou`→衢州、`nihao`→你好，首候选正确。
- **整句/长句**：连写拼音 15～43 字符都能给出完整句子。7 组里 6 组首候选整句正确
  （「我想去衢州」「今天天气真的很好」「请问江郎山门票多少钱」）。
- 单引号 `'` 可作强制分隔，结果与连写一致（最后两组对照）。
- 候选给出的是「短语级」候选（如 `我想去衢州` / `我想` / 单字），不是逐音节单字拼凑。

**局限（都必须写进产品决策）**：
1. **只吃连写拼音，不吃空格**。`pinyin_parse_more_full_pinyins` 遇到空格即停止解析
   （step2-e 实测 `"ni hao"` 只解析 2 个字符、`"qing wen ..."` 只解析 4 个）。输入层要自己
   去掉空格/换成 `'`。
2. **不做分词，纯按拼音串做 n-best**。所以有歧义时会错：`wanba` 首选「万把」而不是
   「玩吧」；`xiangwan` 类同音串也会走偏。要贴合本项目语料需要额外加用户词典/领域词表。
3. **专名靠词库**：`quzhou`/`jianglangshan` 能对，是因为模型里带这些词；换生僻地名需要
   自建词典，不是开箱即用。
4. 只在 **Linux** 上验证；Windows 上的可行性见第五节（有硬壁垒）。

一句话：**「能整句组词」成立，但对本项目是「通用语料 + 需喂对输入 + 需补词典」**，
不是拿来即用的专用输入法引擎。

---

## 五、许可证结论（明确结论，无「待确认」）

分三块看，结论分开下：

1. **libpinyin 代码本体：GPL-3.0-or-later。**
   `COPYING` 是 GPLv3 全文，`src/pinyin.h` 等每个源文件头都写 “GNU General Public
   License … either version 3 of the License, or (at your option) any later version”。
   `libpinyin.so` 是这份代码的编译产物，同样受 GPLv3 约束。

2. **模型数据也受 GPLv3 覆盖，不能单独按「数据」摘出去。**
   - `data/*.bin`、`bigram.db` 是由 `data/Makefile.am` / `utils/`（都是 GPLv3 头）里的
     工具从 `.table`、`interpolation2.text` 生成的，属于「基于本作品的产物」；
   - 只有 `opengram` 词表部分注明「contains some entries from android-pinyin-ime,
     distributed under Apache License 2.0」（`opengram.license` 为 Apache-2.0 全文）。
     Apache-2.0 与 GPLv3 兼容，但**它只是整份数据里的一小块**，不改变其余大部分数据随
     libpinyin 走 GPLv3 的事实。也就是说：**想只留 opengram、丢掉 GPL 部分，等于把
     输入法模型掏空，没有实用价值**。

3. **静态/动态链接进本项目 exe 分发 → 触发 GPL 传染，与本项目许可直接冲突。**
   - GPLv3 下，把 libpinyin 链接进可执行文件并分发，整个「组合作品」须以 GPLv3 提供
     源码；本项目是**商业许可**（`README.md` 第 363 行起：个人非商业免费、禁止修改/
     再分发、商业使用须书面授权付费），两者**互斥**：不可能既满足 GPLv3 又满足「禁止
     再分发 + 商业收费」。
   - 换动态链接也躲不开：GPLv3 对「与 GPL 程序结合成一个程序」的判定不看静态/动态，
     看是否构成单一作品；把 libpinyin 当输入法核心嵌进产品即属此类。
   - **唯一合法路径**：向 libpinyin 作者取得**商业/例外授权**（GPLv3 §7 允许权利人另授），
     或整体把本项目改为 GPLv3 开源（与现有商业模式冲突，不现实）。

**结论：按现状（不分叉、不买授权、不开源）不能把 libpinyin 嵌进本产品分发。**

---

## 六、体积增量（Windows 产物）

用真实产物量了三组数：

| 项 | 数值 | 来源 |
|----|------|------|
| `libpinyin.so.15.0.0`（Linux 动态库） | **0.91 MB**（磁盘 840K） | 本机同 tarball 编出，run 47533141775 也报 840K |
| 模型数据目录总计 | **51.46 MB 原始 / 20.74 MB deflate 后** | 本机 `make install` 后逐文件 zlib 压缩实测 |
| 其中 `bigram.db` | 25.85 MB → 10.03 MB | 同上 |
| 其中 `pinyin_index.bin` + `phrase_index.bin` | 18.39 MB → 7.82 MB | 同上 |

**推算 Windows zip 增量**：
- 模型数据按 deflate 进 zip：**约 +21 MB**（这是主项，几乎无法再压）。
- Windows 版 libpinyin 需 **MSYS2/MinGW 编译**（源码用 `<unistd.h>`/mmap，非原生 Windows
  可编），产出 `libpinyin-15.dll` 约 **0.9–1.5 MB**，另需静态/随包的 **glib-2.0.dll**
  约 **1.5–2.5 MB** 及其依赖（gettext/iconv/pcre 等，若静态链可省去一部分）→ 合计约
  **+3～4 MB**。
- **合计：Windows zip 约 +24～25 MB**（相较当前主包的 153 MB，约 +16%）。

> 这是**推算值**，不是 Windows CI 实测：book-B 探针按要求只在 Linux 跑通。
> 若真要进产品，需要再单开一个 Windows 构建 run 实测，但那要过 MSYS2 编译关，
> 成本远高于本次探针范围。

---

## 七、是否建议进入产品

**不建议（按当前形态）。** 三条硬理由，任一条都足以否决：

1. **许可证硬冲突**：libpinyin 及其模型数据是 GPLv3，静态/动态嵌进商业闭源产物即触发
   传染；与项目「禁止再分发 + 商业收费」许可不能共存。不买例外授权就只能放弃。
2. **Windows 构建壁垒**：源码不面向 Windows，需 MSYS2/MinGW 交叉/原生编译，MSYS2 无
   现成包；相比 Linux 只是多一层工具链，但对本项目「Windows 是主分发端」是实打实的
   新增维护面。
3. **体积**：主包已 153 MB，再 +24～25 MB（+16%），且模型数据几乎不可压。

**若仍要做，最小代价路线**：
- 先解决许可证（找作者拿例外授权，或确认只做个人非商业版且整体 GPLv3 开源）；
- 输入层做好「去空格 / 连写 / 必要时加 `'`」的规范化，并接入项目自己的地名/景点词表
  （否则 `wanba` 这类歧义会伤体验）；
- Windows 侧单独排一次「MSYS2 编 libpinyin + 打包 dll + 模型数据」的构建 run 验证体积
  与运行，再谈是否合入。

**替代方案（可并行评估）**：`oxpinyin`（libpinyin 的 Rust 重写，原生支持 Windows
x86_64），但**许可证同样是 GPL-3.0**，许可证问题不变；优势只在 Windows 原生编译更省事。
是否值得另开分支探，需产品侧先定许可证口径。

---

## 八、约束校验（证明没越界）

- main 未被改动：`git rev-parse origin/main` = `0c11875…`，与本分支 merge-base 一致；
  `git log origin/main..HEAD` 为本探针的 12 个提交，全在 `feat/ime-probe-libpinyin`。
- 未合并：分支仅 push 到远端同名分支，未开 PR、未 merge。
- 本机未跑 cargo：只有 `libpinyin` 的 `./configure && make`（量体积用），无 `cargo build/check`。
- 主构建未受影响：本分支把 `build-windows.yml` / `build-linux.yml` 改成 `workflow_dispatch`
  占位，main 上原文件未动（见 `git diff origin/main..HEAD -- .github/workflows/` 仅含本分支改动）。
