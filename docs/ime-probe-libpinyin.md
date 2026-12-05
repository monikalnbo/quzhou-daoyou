# 分支 B：内嵌 libpinyin 最小可行性探针（报告草稿，随 run 更新）

分支：`feat/ime-probe-libpinyin`（从 main `0c11875` 切出，**不合并、不改 main**）
探针只在本分支的 `.github/workflows/ime-probe-libpinyin.yml` 跑，本分支另把主构建
`build-*.yml` 改成 `workflow_dispatch` 占位，避免每次 push 连带跑全量。main 上的构建文件未动。

## 一、真实 Actions run

| 步骤 | run id | 内容 | 结论 |
|------|--------|------|------|
| step1-a | 47532871788 | 首次自编 libpinyin 2.10.2（官方 release tarball 含数据） | **失败**：库已编出（`libpinyin.so.15.0.0`，840K），仅在最后 `du` 检查写错路径（`share/` 应为 `lib/libpinyin/data`） |
| step1-b | 47533141775 | 修正数据目录核对 + 断言 table.conf / *.bin / bigram.db 齐全 | **success**：全绿；库 840K，数据目录 48M |
| step2-a | 47533306452 | Rust FFI 编 + 跑 | **失败**：第 7 步 shell `LD_LIBRARY_PATH` 未定义被 `set -u` 拦截（前 6 步全绿） |
| step2-b | （待填） | 同 step2，修 shell 变量 | （待填） |

## 二、能调到的函数

`probe-b/step2/src/main.rs`（纯 FFI，不引第三方绑定 crate，仅用 `pinyin.h` 公开 C API）：

- `pinyin_init` / `pinyin_fini`
- `pinyin_set_options`
- `pinyin_alloc_instance` / `pinyin_free_instance`
- `pinyin_parse_more_full_pinyins`
- `pinyin_guess_sentence` + `pinyin_get_sentence`
- `pinyin_guess_candidates` + `pinyin_get_n_candidate` / `pinyin_get_candidate` / `pinyin_get_candidate_string`

输出（真实 run 见报告结尾）：词级 → 短句 → 长句共 6 组输入的整句与候选词。

## 三、许可证结论

（待真实调用结果后补齐，见报告正文）
