# 第三档中文输入引擎选型对比（2026-12-05，对应 v0.5.0）

## 先说结论

**选 librime（Rime 输入法内核），以动态库 + `rime_get_api()` 的方式接进游客端屏幕键盘。**
理由一句话：它是唯一一个「许可证干净（BSD-3）、Windows/Linux 都能编成单个动态库、
有成熟整句拼音方案、数据可以全部内嵌离线跑、不需要在景区机器上装输入法框架」
的选项。搜狗明确排除，见下文专节。

## 对比表

| 方案 | 许可证 | Win/Linux | 能否嵌进 Rust+egui | 景区机器额外装什么 | 体积 | 离线 | 词库/整句 | 维护 |
|---|---|---|---|---|---|---|---|---|
| **librime（Rime 内核）** | BSD-3-Clause（内核）；方案数据：rime-prelude LGPL-3.0、pinyin-simp Apache-2.0 | 两者都有官方构建；Windows 是 `rime.dll`（4,098,560 B，只导入 KERNEL32/USER32），Linux 是 `librime.so.1`（Debian 1.13.1 为 3,436,064 B） | 能。运行时 `dlopen`/`LoadLibrary`，只用一个稳定入口 `rime_get_api()` 拿到函数表；我们自己写了 `#[repr(C)]` 绑定和部署/组字/翻页/上屏会话封装 | 无。库和数据都随包分发 | 内核约 3.4–4.1 MB；拼音数据 `pinyin_simp.dict.yaml` 1,266,216 B（65,125 词条）；Linux 还要带 glog/yaml-cpp/leveldb/marisa/opencc 等依赖 so（合计约 10 MB 级） | 是。方案与词典编进 binary，首启解包到可写目录，运行时不下载任何东西 | 整句拼音、逐词候选、翻页、数字选词；`nihao→你好`、`menpiao→门票/门票…` 实测通过 | 社区活跃十余年；ABI 有 `data_size` 自描述，老版本可探测后拒绝 |
| fcitx5 + libime | LGPL-2.1+（libime 同） | 实际上 Linux 友好；Windows 无官方稳定构建 | 很难。它是「输入法框架 + 守护进程 + 客户端协议（DBus/wayland input-method）」，不是可嵌库；要在 egui 里用等于自己实现 fcitx 客户端 | 得装 fcitx5 整套（含 boost、ICU、xkb 等运行依赖） | 依赖树大，单看 libime 就带大量 C++ 运行库 | 可离线，但依赖系统安装 | 好（同源于 pinyin 引擎） | 活跃，但面向桌面发行版，不是嵌入场景 |
| ibus + ibus-pinyin/ibus-libpinyin | LGPL-2.1+ | 仅 Linux（守护进程 + DBus） | 不能直接嵌。ibus 是进程间协议，Windows 没有对应实现 | 装 ibus 守护进程和引擎 | 同上偏大 | 可离线 | 好 | 稳定，但同样不是嵌入库 |
| pinyin（crate 0.11）/ oxpinyin / pinyin-rs | MIT / Apache-2.0 | 纯 Rust，跨平台 | 语法层面能编进来 | 无 | 很小（< 1 MB） | 是 | **只做汉字→拼音（或拼音切分）**，没有候选词表、没有组字状态机、没有整句转换。拿它当输入法等于自己从零写引擎和词库 | 各自维护，功能定位不是 IME |
| 搜狗输入法 | **闭源商业软件，无任何可嵌入授权** | 有 Win/Linux 安装包 | **不能合法嵌入**。没有公开 SDK/再分发许可，打包进我们的安装包属于侵权风险 | 只能在机器上装搜狗，然后走**第一档系统输入法**通道（普通输入框 + 系统 IME），那不是「嵌入」，是「用系统输入法」 | 不适用 | 装好后可离线 | 好 | 商业产品 |
| 搜狗（「调本机已安装的搜狗」） | 同上 | 同上 | 不涉及嵌入。这是我们已有的 tier-1 路径：检测到系统输入法就用普通输入框，由用户在系统里选搜狗/微软拼音 | 管理员在景区机器上装并设为默认 | 0（不随包分发） | 是 | 好 | — |

## 关于搜狗的明确结论

搜狗输入法是**闭源商业软件**，官方不提供可再分发的嵌入 SDK，也没有允许第三方把自己
打包进产品的许可证。把它塞进我们的分发包属于**法律风险**，不是技术问题。所谓
「用本机已经装好的搜狗」在我们架构里等同**第一档系统输入法通道**：界面给普通输入框，
输入交给系统 IME，我们在代码里不链接、不分发搜狗的任何东西。这条路径 v0.4.x 就已经
存在，本次不改。

不为了凑需求硬塞搜狗，也不在报告里含糊带过许可证——结论就是：**不嵌入，不合包。**

## 为什么不用纯 Rust 方案

调研到的 Rust 拼音库（`pinyin`、`oxpinyin`、`pinyin-rs` 一类）解决的是
「汉字 ↔ 拼音」互转和拼音串切分，属于输入法的**零件**：没有候选词频、没有用户输入
状态（composition）、没有整句语言模型。要做成能用的输入法，得自己造词典和转换器，
工作量与风险都远超接一个成熟内核。项目里也没有找到维护活跃、能直接出候选的纯 Rust
IME 引擎（Picin 一类实验项目不成体系）。

## 接进我们代码的方式（可核查）

* `visitor/src/rime/ffi.rs`：`RimeApi` 函数表与 `RimeTraits`/`RimeContext` 等
  `#[repr(C)]` 结构；首字段 `data_size` 用于跨版本探测。
* `visitor/src/rime/dylib.rs`：`SANXIAOYAO_RIME_LIB` → exe 同目录 / `lib/`
  → 系统搜索路径；找不到返回 `None`，绝不 panic。
* `visitor/src/rime/data.rs` + `visitor/build.rs`：把 `data/rime/` 平铺文件
  `include_bytes!` 编进 binary，首启写到可写目录 `rime-user/shared/`。
* `visitor/src/rime/engine.rs`：部署、选 `pinyin_simp`、整串重放、候选/翻页/上屏。
* `visitor/src/rime/backend.rs`：引擎失败自动落回自带景区词库（`cn_input`），
  保证「任何一步失败都还能打字」。
* `visitor/src/bin/rime_probe.rs`：CI 与现场共用的自检程序。

## 体积预期

内核与拼音数据让 visitor 可执行文件/分发包增加约 **5–15 MB**（Windows 主要是
`rime.dll` 4.1 MB + 词库 1.3 MB；Linux 还要看随包的依赖 so）。相对 v0.4.1 的
153,180,149 B（Windows zip）/ 166,267,974 B（Linux tar.gz），占比不到 10%，
具体数字见本次 Actions 产物的实测记录。
