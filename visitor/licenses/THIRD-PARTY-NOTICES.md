# 三小妖上岗 · 游客端 A 版（内嵌输入法）第三方组件与许可

本文件随 A 版分发包一起提供。B 版（仅系统输入法）**不包含**下列任何组件。

## 1. librime（Rime 输入法内核）

- 我们分发的东西：Windows 包里的 `visitor/rime.dll`（4,098,560 B）、
  Linux 包里的 `librime.so.1`（及其运行依赖 so）。
- 调用方式：运行时动态加载，只走一个稳定入口 `rime_get_api()` 拿函数表
  （见 `visitor/src/rime/dylib.rs`、`visitor/src/rime/ffi.rs`）。没有静态链接。
- 许可证：**BSD-3-Clause**。Copyright (c) 2014, RIME Developers。
  全文见同目录 `LICENSE-librime.txt`。
- BSD-3 要求「二进制分发时在文档中复现版权声明、条件与免责声明」——
  本目录里的 `LICENSE-librime.txt` 就是履行这一条；它同时被编译进
  `sanguai-visitor.exe`，程序跑起来在用户数据目录 `rime-user/shared/` 里也有一份。

### 可提供源码

librime 是开源软件，要求提供源码时我们照做：

- 上游：<https://github.com/rime/librime>
- 我们随包使用的 Windows 版本：**librime 1.18.0**（CI 里 `rime_probe` 会打印实际版本号，
  见 Actions 日志 `[ok] librime: 版本 1.18.0`）。
- 获取同版本源码：`git clone https://github.com/rime/librime && git checkout 1.18.0`
  （若该 tag 与市售构建有差异，以我们仓库 `visitor/README` 记录的构建参数为准）。
  需要离线拷贝时联系：2725854295@qq.com。

## 2. Rime 方案数据

| 文件 | 来源 | 许可证 | 用途 |
|---|---|---|---|
| `default.yaml`、`symbols.yaml` | rime/rime-prelude | **LGPL-3.0**（`LICENSE-rime-prelude.txt`） | 默认配置与符号表 |
| `pinyin_simp.schema.yaml`、`pinyin_simp.dict.yaml` | rime/rime-pinyin-simp（源自 Android PinyinIME） | **Apache-2.0**（`LICENSE-rime-pinyin-simp.txt`） | 简体拼音方案 + 65,125 条基础词库 |
| `sanxiaoyao_scenic.dict.yaml` | 三小妖自编 | 随本项目 LICENSE | 景区专有词（江郎山、衢州一线） |

- 数据以**未修改的原文**形式编进 binary，运行时原样写到 `rime-user/shared/`；
  我们只在上游 `pinyin_simp.dict.yaml` 的 YAML 头里加了 `import_tables` 两行，
  用来挂载自编的景区词库，词条正文未改动。
- LGPL-3.0 的数据文件是「配置/数据」，不是链接进程序的代码库；我们以源文件
  形式原样分发（连同许可证全文），并可通过上面同一联系方式提供。
- Apache-2.0 要求保留版权与许可声明 —— 同上，原文件 + 许可证全文都在包里。

## 3. 明确排除

**搜狗输入法不在本包内，也不在任何一版里。** 它是闭源商业软件，没有可再分发的
嵌入许可。A 版用的是 librime（BSD-3）；B 版一个输入法引擎都不带，中文交给主机
系统输入法（如 Windows 微软拼音）。我们不分发、不链接、不反编译搜狗的字典或程序。
