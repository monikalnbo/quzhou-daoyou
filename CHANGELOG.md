# 更新日志

## v0.5.16（2026-12-06）

修 tag `v0.5.15` 的 GitHub Actions「Build Windows（A 版）」失败：

- **控制层自检在 Windows runner 上偶发超时**：`control_layer/main.py` 的
  `selftest()` 起线程后立刻用 `urllib.request.urlopen(..., timeout=3)` 打
  `/healthz`，在 GitHub 的 Windows runner 上偶发 `TimeoutError: timed out`
  （同一份代码在 main 推送和 Linux 上一直通过）。自检目的是确认进程能起来，
  不是测网络。修法：给端口最多 10 次重试、单次 5 秒、指数退避，超时/连接拒绝
  都重试，仍失败才报错。
- **连带失败**：控制层 artifact 是 A 版 zip 的依赖，它失败导致打包步骤
  `no artifact matches`。自检稳定后该链路恢复。
- 程序代码未改，只有自检逻辑、版本号与文档。

## v0.5.15（2026-12-06）

修 `install.sh` 在**真实干净 Debian 12 机器**（真 SSH、真 apt、真 cargo 编译）上跑出来的 2 个问题：

- **步骤编号与屏幕顺序不一致**：源码安装时屏幕先打 `== 第 4 步：浅克隆源码 ==`
  再打 `== 第 3 步：安装 Rust ==`。根因是 `main_install` 先调 `clone_source` 后调
  `ensure_rust`。修法：先 `ensure_rust` 再 `clone_source`，第 3/4/5 步与屏幕一致。
- **rustup 的 stdout 冒充脚本输出，且可能把下载失败当成安装成功**：
  `curl … | sh` 执行时会把十几行 `cargo:rerun-if-env-changed=…` / `CFLAGS… = None`
  直接打到屏幕上，像脚本编译出错；同时管道退出码取的是 `sh`，`curl` 下载失败会被忽略。
  修法：先 `curl -fsSL … -o` 独立下载校验，再 `sh` 执行，安装过程输出收进
  `$WORK_DIR/rustup.log`，屏幕上只留结论；失败时打印日志最后 20 行。
- **编译输出刷屏**：cargo 的完整输出改为写入 `$WORK_DIR/build.log`，屏幕保留
  `Compiling …` 进度和最终结论，并在成功时提示完整日志位置（`PIPESTATUS[0]`
  保证 cargo 退出码不被 `tee` 吞掉）。
- 程序代码未改，只有脚本、版本号与文档。

## v0.5.14（2026-12-06）

修 `install.sh` 在受限 root / 容器环境里实测暴露的 4 个问题（预编译路径）：

- **装错版本**：未指定版本时 GitHub Release API 被限流（403），回退到 git tag
  后挑中了旧预发布 `v0.19.rc-1`。修法：预发布过滤覆盖 `.rc` / `rc1` / `rc.1` /
  `-alpha` / `a` / `-beta` / `b` / `-pre` / `-dev` / `-SNAPSHOT`，API 与 git
  tag 两条路径都过滤；版本排序改成逐段数值比较（`0.10.0` > `0.9.0`，不再按字符串）。
- **显式 `--version` 还走限流 API**：现在显式版本直接拼
  `releases/download/<tag>/<asset>` 固定下载地址，不经 API；API 只用于「最新版」发现，
  失败时提示改用 `--version` 或配 `GITHUB_TOKEN`（不再误报「查不到版本」）。
- **解压报 uid 改属主失败被说成文件损坏**：加 `tar --no-same-owner`；解压失败时保留
  tar 原始 stderr，按「改属主 / 磁盘或权限 / 包截断」分因给不同提示；SHA-256 已校验
  通过时明确说明不是下载损坏。
- **依赖误报 + 缺包**：`librime1` 改为等价包组 `librime1|librime1t64`（Ubuntu 24.04
  改名后不再误报）；新增 `libxkbcommon-x11-0`；中文引擎探针的 stderr 无害日志降级为
  「可忽略」提示，不再打红色失败。
- 程序代码未改，只有脚本、版本号与文档。

## v0.5.13（2026-12-06）

继续修 `install.sh` 自检 / 卸载在**自定义路径**下失灵（v0.5.12 只兜住了标准目录）：

- 根因：`--prefix $HOME/opt` 这类任意路径不在 v0.5.12 的查找清单里
  （清单只有 `~/.sanxiaoyao`、`/opt/sanxiaoyao`、XDG share、`/var/lib/sanxiaoyao`），
  而 `sanguai-check` / `sanguai-uninstall` 启动器调用脚本时不带路径，
  于是照样去找 `/opt/sanxiaoyao`，CI 上 `install-script` 因此仍红。
- 修法：生成两个启动器时把安装时的 `--prefix` / `--bin-dir` / `--data-dir`
  直接写进命令，启动器不再靠猜路径；`.install-state` 兜底逻辑保留。
- 程序代码未改，只有脚本和版本号。

## v0.5.12（2026-12-06）

修 `install.sh` 一个真 bug（只在**非默认路径**安装时才暴露，CI 上抓到的）：

- `sanguai-check` / `sanguai-uninstall` 这两个启动器调用脚本时只带 `--check` /
  `--uninstall`、不带 `--prefix`，之前会按默认路径 `/opt/sanxiaoyao` 去找安装，
  于是装到 `$HOME/opt` 之类位置的人一检查就报「没找到安装记录」。
- 现在两个模式都会先读安装记录（先看自己的 `PREFIX`，再依次找
  `~/.sanxiaoyao`、`/opt/sanxiaoyao`、`~/.local/share/sanxiaoyao`、`/var/lib/sanxiaoyao`），
  按记录里的 `INSTALL_ROOT` / `BIN_DIR` / `DATA_ROOT` 还原真实路径；体检完再还原回
  默认值，不影响别的流程。
- 程序代码未改，只有脚本和版本号。


## v0.5.11（2026-12-06）

新增 Linux 一键安装脚本 `install.sh`（同时负责安装 / 自检 / 卸载），程序代码与
v0.5.10 完全一致，只加脚本、文档和版本号：

- `curl -fsSL .../main/install.sh | bash` 一条命令装完：自动识别 Ubuntu 22.04+ / Debian 12+、
  装系统依赖，默认在**用户本机**拉源码 + `cargo build --release`；
  `--prebuilt` 改为下载官方预编译包（校验 SHA-256，不装 Rust、不编译）。
- 安装后生成七条启动器：`sanguai` / `sanguai-server` / `sanguai-visitor` /
  `sanguai-merchant` / `sanguai-support` / `sanguai-check` / `sanguai-uninstall`，
  装完自动跑发布包标准 `start.sh --check`（含真起后台探活 `/healthz` 与中文引擎探针）。
- 卸载 `--uninstall` 删程序与启动器、默认保留聊天数据；`--purge` 才连数据一起删；
  安装记录写在 `PREFIX/.install-state`，卸载可靠、路径有安全校验。
- 普通用户无 sudo 时可 `--prefix ~/.sanxiaoyao --bin-dir ~/.local/bin` 装到家目录。
- 新增小白向说明 `README-一键安装.md`（每步做什么、成功长什么样、失败怎么办），
  README 的 Linux 部署教程补了「一键安装（推荐）」一节。


## v0.5.10（2026-12-06）

把 v0.5.9 留下的 4 处 `#[allow(dead_code)]` 真正删掉（不是再压一条 allow）：

- `infrastructure` `visitor_err`：礼貌文案已由 `chat()` 里的 402 分支直接返回，
  这个函数没人调；接到 `quota_consume` 上会让管理端错误文案变游客话、丢掉精确 message，故删除。
- `infrastructure` `launched_at`：注释写「仅测试用」，但单测里没有一处调用；连同
  因此没用的 `Duration` / `UNIX_EPOCH` import 一起去掉。
- `ui` `chip_rows`：仓库里零调用，聊天区走 `chat_compose` 自带 chips、游客端另有
  `quick` 胶囊行；删除后 `ghost_button` 仍有 15 处调用。
- `visitor` `prefs_path` 字段：只赋值从未读取（启动日志用局部变量 `pf_path`），删字段。

改后 `#[allow(dead_code)]` 从 15 处降到 11 处，剩下的全部是 C-ABI 布局所需、
Rime 占位类型或已登记「待接线」的。编译验证见对应 run（`<RUN_IDS>`）。


## v0.5.9（2026-12-06）

把编译日志里的 warning 清到 0（一处代码行为都没改，只删死代码、补 cfg、修构建配置）：

- `infrastructure`：删掉没人调用的 `call_source`、`split_lines`、`get_support`；
  只在单测里用的 `flush_traces` 加 `#[cfg(test)]`。4 条 → 0。
- `visitor`：`rime` 模块里只在单测/特定平台用的项改用 `#[cfg]` / `#[cfg_attr]`
  精确收口；`data.rs` 的未用 import 与悬空文档注释修掉；`BACK_SPACE`/`RETURN`/`SPACE`/`ESCAPE` 四个键码补进
  X11 keysym 单测当防回归锚点。9 条 → 0。
- `merchant` / `server`：自动问答链路和「直连本地」路由开关确实没接界面入口，
  按原意保留并标 `#[allow(dead_code)]` + 「待接线：…」注释（见更新说明清单）。
- `visitor` 集成测试：删掉未用的 `Kiosk::new`、没读过的 `shift` 字段，`ctx.run`
  返回值显式丢弃。
- Windows 构建：`.cargo/config.toml` 的 rpath 参数只在 unix 生效，MSVC 不再刷
  `LNK4044`（Windows A 版 94 条、B 版 22 条 → 0），同时保留 `prefer-dynamic`，
  分发包里 `std-*.dll` 的约定不变。
- 实测：Linux `47616603883`、Windows A `47616603915`、Windows B `47616603934`
  三个 run 全绿，`warning:` 行数 0、`LNK4044` 0。逐条清单见
  `evidence/warning-cleanup-2026-12-06.md`。

## v0.5.8（2026-12-06）

把 v0.5.6 起一直红的「屏幕键盘端到端」测试修绿（程序本身没改），A 版重新出包：

- 测试键盘与主界面布局对齐：补面板内边距（同 `main.rs:927` 的
  `inner_margin(SP3, PAD)`）、字符行间距与键宽公式一致（`item_spacing.x = gap`），
  10 键一行不再把最后一列挤出面板。
- 点击前断言键 / 候选 / 发送键完整落在面板内；每点一个字母就断言它进了拼音串，
  丢键当场红。
- 真实 run 47556842722：屏幕键盘两条用例 `2 passed`，整句
  「我想问洗手间厕所在哪里吗」原样发出；「江郎山」「门票」一键上屏。
- 分发包内容、界面、词库、许可不变；版本号 0.5.8 全量对齐。

## v0.5.7（2026-12-06）

把 v0.5.6 新增的屏幕键盘端到端测试修到能稳定通过（程序本身没改）：

- 同一测试进程只开一个 librime 引擎，两个用例轮流借用、不 Drop 不重开：
  Windows 上 `finalize` 后再 `initialize` 的会话取不到候选。
- 用例 2 先打 `jianglangshan`（数字键上屏「江郎山」），再打 `menpiao`
  （空格上屏「门票」）；测试候选条不再重复画「中/英」键。
- 版本号 0.5.7 全量对齐；分发包内容与 v0.5.6 相同。

把 v0.5.6 新增的屏幕键盘端到端测试修到能稳定通过（程序本身没改）：

- 同一测试进程只开一个 librime 引擎，两个用例轮流借用、不 Drop 不重开：
  Windows 上 `finalize` 后再 `initialize` 的会话取不到候选。
- 用例 2 先打 `jianglangshan`（数字键上屏「江郎山」），再打 `menpiao`
  （空格上屏「门票」）；测试候选条不再重复画「中/英」键。
- 版本号 0.5.7 全量对齐；分发包内容与 v0.5.6 相同。

## v0.5.6（2026-12-06）

补上验收要求的端到端证据：没装中文输入法的机器上，用鼠标点屏幕键盘打整句。

- 新增 `visitor/tests/on_screen_ime.rs`：用生产键盘布局 + egui 真实鼠标事件
  点字母键，真实 librime 出候选，点候选上屏，点发送；断言整句
  「我想问洗手间厕所在哪里吗」被原样发出，并断言「门票」「江郎山」可一键上屏。
- Windows A 版 CI 新增步骤 `Integration test (on-screen keyboard types and sends
  a full Chinese sentence)`：`SANXIAOYAO_RIME_LIB` 指向随包 `rime.dll`，
  引擎起不来或回退就红。
- 分发包内容、界面、词库、许可不变；版本号 0.5.6 全量对齐。

## v0.5.5（2026-12-06）

把 v0.5.4 清理步骤自己的 bug 修掉（B 版 zip 仍没发出来）：

- v0.5.4 的清理会先把 `dist-b/server/logs` 整个目录删掉，同一批里还排着
  `dist-b/server/logs/server-*.log`；`$ErrorActionPreference = "Stop"` 下
  再删一个已不存在的文件就抛 `Cannot find path`，打包步骤红在清理语句上。
- 修法：按路径深度从浅到深删，删前 `Test-Path` 跳过已随父目录消失的条目，
  删除本身加 `-ErrorAction SilentlyContinue`；复查断言把 `*.log` 也算上。
- 版本号 0.5.5 全量对齐（各 crate、`Cargo.lock`、`control_layer/main.py VERSION`、README）。

## v0.5.4（2026-12-06）

接着 v0.5.3 把 B 版 zip 没发出来的问题一次修干净：

- v0.5.3 只清了 `dist-b/control_layer` 和 cwd，漏了真正落库的地方：
  「运行闸门」会真起 `dist-b/server/sanguai-server.exe`，数据目录默认就落在
  exe 旁边的 `data/`，于是 `dist-b/server/data/sanguai_admin_db` 被带进 zip 前检查。
- 修法：`Package B zip` 打包前对**整个 dist-b 递归**扫 `sanguai*_db` / `logs` / `*.log`，
  逐条打印后删除，清不掉直接 throw；原有断言保留。
- 版本号 0.5.4 全量对齐（各 crate、`Cargo.lock`、`control_layer/main.py VERSION`、README），
  让 tag 资产内的版本号与 tag 一致（v0.5.3 tag 打在版本号提交之前，内部仍报 0.5.2）。

## v0.5.3（2026-12-06）

修 v0.5.2 打 tag 时 **B 版 zip 没发出来**的问题（B 版本身运行没问题，是打包步骤红）：

- `Package B zip` 步骤里控制层 exe 会先跑一次 `--selftest`，真起进程后在
  `dist-b/control_layer/` 旁边写下 `sanguai_admin_db`；紧接着的
  「zip 里混进了本地库」断言命中 → 打包失败 → B 版没有 Release 资产。
  A 版有独立的 `Strip CI run state from dist` 步骤，B 版漏了。
- 修法：打包前按 A 版同一套名字（`sanguai*_db`）清一遍，清不掉就红；
  顺带把两版打包时的「解压后总字节数 / 文件数」写进日志，验收直接对数字。
- 版本号 0.5.3 全量对齐（各 crate、`Cargo.lock`、`control_layer/main.py VERSION`、README）。

## v0.5.2（2026-12-06）

修 v0.5.1 里 B 版**后台起不来**的回退，并把 A 版的自定义词库与许可补齐：

- **B 版 `sanguai_infrastructure.dll` 缺 `http-server`（功能回退，已修）**：
  v0.5.0 / v0.5.1 的 B 包里份 dll 是按默认特性编的（14,592,512 B，导出里没有
  `http_server*`），而 `sanguai-server.exe` 要从它导入
  `http_server11router_full` / `http_server12resolve_addr` / `http_server15bind_error_text`，
  后台一启动就因缺符号秒退。根因是 B 工作流里多次 `cargo build -p …` 交替编译，
  最后留在 `target/release` 的那份 dll 不是后台要的。修法：先编 B 版游客端，
  再一次性 `cargo build -p merchant -p server -p support --features
  sanguai-infrastructure/http-server`，并加两道闸门 —— 编译期查 dll 导出必须含
  `http_server*`，运行期把分发包里的后台真起起来等 `/healthz`。A 版的同名检查也补了
  「启动即退出就报 ExitCode」，不再等 30 秒超时。
- **A 版支持加景区专有词**：新增 `visitor/data/rime/sanxiaoyao_scenic.dict.yaml`
  （江郎山、廿八都、烂柯山、龙游石窟、导游线路…约 40 条，词频 900000），
  由上游 `pinyin_simp.dict.yaml` 用 `import_tables` 挂载，上游词条一行未改；
  `rime_probe` 增加 `jianglangshan → 江郎山`、`quzhou → 衢州` 两条真引擎断言。
- **许可**：A 版分发包新增 `third-party/`（librime BSD-3、rime-prelude LGPL-3.0、
  rime-pinyin-simp Apache-2.0 全文 + `THIRD-PARTY-NOTICES.md` 说明「可提供源码」）；
  Linux 包同样带上。搜狗仍然不打包（闭源、无可再分发许可），B 版不带任何引擎。
- 两版 `怎么运行.txt` / `README-WINDOWS-快速开始.md` 写清「能打出什么、打不出什么」。
- 版本号 0.5.2 全量对齐（各 crate、`Cargo.lock`、`control_layer/main.py VERSION`、README）。

## v0.5.1（2026-12-06）

修 v0.5.0 里 B 版分发包的**功能回退**，并把 Release 资产改成英文名：

- **B 版 zip 不再缺东西**：v0.5.0 的 B 包只有 26 个条目，漏掉了 `README.md`、
  `assets/`（三只小妖的动画帧与源视频）、`control_layer/`、`docs/`、`scripts/`、
  `resource-manifest.txt`、`server/data/`（A 版和 v0.4.3 都有，共 103 个条目）。
  这一版让 `build-windows-b.yml` 与 A 版走同一套资源暂存流程，并加文件数下限断言；
  打包时现场下载控制层 artifact、跑一次 `--selftest` 再进包。
  B 版省的仍然只是**输入法引擎**（`rime.dll` + 内嵌词库 + `rime_probe.exe`）。
- **Release 资产改 ASCII 名**：`SanXiaoYao-Windows-A-embedded-ime-v<版本>.zip` /
  `SanXiaoYao-Windows-B-system-ime-v<版本>.zip`。GitHub 发布页会把资产名里的中文
  替换成 `-`（v0.5.0 实际落成 `SanXiaoYao-Windows-A-.-v0.5.0.zip`），
  用户按文档里的名字找不到文件。Actions artifact 名保留中文、不变。
- `change_page` 的语义按 librime 头文件修正（第二参是 `Bool backward`，不是页数差），
  自检里补了「翻到第二页再翻回第一页」；`rime_probe.exe` 不再被误判为「弹黑窗的 GUI 包」；
  Linux 打包脚本不再用 `tar | head`（pipefail 下会以 2 退出）。
- 版本号 0.5.1 全量对齐（各 crate、`Cargo.lock`、`control_layer/main.py VERSION`、README）。

## v0.5.0（2026-12-05）

游客端做成**两个可交付版本**，同一份 `main`，靠 Cargo 特性开关 + 两份独立的
Windows 流水线区分（A / B 各一次真实 run，各一套 artifact）：

- **A 版「内嵌输入法」**（默认，`--features embedded-ime`）：自带 librime 拼音引擎 +
  65,125 条内嵌词库。**主机什么都没装，游客也能打整句中文**——有候选、能翻页、能上屏。
- **B 版「仅系统输入法」**（`--no-default-features`）：不打包 `rime.dll`、不内嵌词库、
  不编译 `rime` 模块，中文全交给主机系统输入法。**主机没装中文输入法时打不出中文**，
  这是它省体积的已知代价，写在 `怎么运行.txt` 第一屏，不伪装、也不回落肉词库充数。

两版的退出密码虚拟键盘、无 ESC 键、「判断失败落到能打字的路径」、组字中拦发送全部一致。

- 新增 `visitor/src/rime/`：`ffi.rs`（`rime_get_api` 函数表 + `data_size` 探测）、
  `dylib.rs`（`SANXIAOYAO_RIME_LIB` → exe 同目录 / `lib/` → 系统路径，找不到返回 `None` 不 panic）、
  `engine.rs`（部署 / 整串重放 / 候选 / 翻页 / 上屏）、`backend.rs`（引擎失败自动落回自带景区词库）
- 方案与词典（`pinyin_simp`，65,125 词条）由 `build.rs` `include_bytes!` 进 binary，
  首启解包到可写目录；**运行时不下载任何东西**
- 候选条画在键盘最上一行；失败时显示「自带词库·重试」，点一下就地重部署
- Windows 包内带 `rime.dll`（4.1 MB，只导入 KERNEL32/USER32）；Linux 包内
  `visitor/lib/librime.so.1` 及依赖 so，RUNPATH 全部为 `$ORIGIN`
- 选型对比与搜狗结论（闭源商业软件、无嵌入授权，**不嵌入、不合包**）见
  `evidence/ime-selection-2026-12-05.md`
- `visitor/Cargo.toml` 新增 `embedded-ime` 特性（默认开）；B 版里 `rime` 模块换成同名空实现，
  界面一行不用改，B 版也不会出现「引擎词库 / 自带词库」那一档
- Artifact / zip 改名以便分辨：`SanXiaoYao-Windows-A-内嵌输入法`、
  `SanXiaoYao-Windows-B-仅系统输入法`；B 版由独立流水线 `build-windows-b.yml` 产出
- 版本号 0.5.0 全量对齐（各 crate、`Cargo.lock`、`control_layer/main.py VERSION`、README）

完整说明见 `docs/updates/2026-12-05-v0.5.0.md`。

## v0.4.3（2026-12-05）

v0.4.2 的收尾版：去掉一个写了没读的字段（`VisitorApp::exit_te_rect`），清掉编译期
`field is never read` 噪音；游客端行为与 v0.4.2 完全一致 —— 免密退出仍只认
**真实物理键盘的 Esc**，自绘键盘没有 Esc 通道，鼠标退出的密码框仍是真 `TextEdit::password`
+ 屏幕键盘（显示 `•` 掩码），系统软键盘拉起失败仍当场回落内置键盘。

- 无界面 / 无业务行为变化；商家端、客服端、后台不受影响
- 版本号 0.4.3 全量对齐（各 crate、`Cargo.lock`、`control_layer/main.py VERSION`、README、`/health`）

## v0.4.2（2026-12-05）

免密退出只看**真实物理键盘的 Esc**，自绘键盘彻底没有 Esc 通道；鼠标退出的管理员密码
也可以直接用屏幕键盘输。修的是「软键盘能伪造 Esc 绕过密码门」这个后门。

- 新增纯判定模块 `visitor/src/exit_guard.rs`：`exit_from_physical_esc` 要求
  `physical_key == Some(Escape)` 且无 Ctrl/Alt/Shift/Cmd 组合；**不再**用
  `i.key_pressed(Key::Escape)`（那会把软键盘/输入法塞进来的逻辑 Esc 也放行）
- `handle_shortcuts` 的 ESC 退出改走该函数，逐事件检查物理键位
- 自绘键盘走独立通道 `kiosk::Key` / `kiosk_input::AskKey`：两个枚举都**没有 Esc 变体**，
  按出来的只是普通字符或界面动作，永远进不了退出通道
- 鼠标退出的密码框改成真正的 `TextEdit::password(true)`：可接实体键盘，也可点屏幕
  键盘输入，显示掩码圆点（`•`），明文不回显；点框时系统路拉起系统软键盘、
  拉不起来当场回落内置键盘（判定失败仍有内置键盘兜底）
- 密码框的屏幕键盘保留字母/符号/大小写/退格/清空/取消，**没有 Esc 键**
- 仍如实说明：密码由后台定义、前端不硬编码；内置键盘不做中文全拼

完整说明见 `docs/updates/2026-12-05-v0.4.2.md`。

## v0.4.1（2026-12-05）

游客端输入法策略改为「**有系统输入法用系统，没有才用内置键盘**」——按「系统软键盘
在不在」判断，而不是按操作系统一刀切；两条路二选一、不打架，任何情况都能打字。

- 新增纯判定模块 `ui/src/input_mode.rs`（CI 单测，不碰界面）：平台 + 后台开关 + 探测结果
  → 走系统路 / 内置路，**每个分支都落到能打字的路**，不存在死角
- 探测依据：Windows 按文件是否存在找 `%SystemRoot%\System32\osk.exe`，
  其次 `%CommonProgramFiles%\microsoft shared\ink\TabTip.exe`；都缺失/出错 → 内置
- 后台开关：环境变量 `SANXIAOYAO_INPUT_MODE` = `auto`（默认）/ `system` / `builtin`，
  写错按 `auto`，管理员可强制
- 系统路：输入区就是普通输入框，点它 `spawn` 拉起系统软键盘（中文交给微软拼音）；
  **不画自绘键盘**，只按 `屏高×0.30`（上限 0.45）给输入条留不遮挡的安全区
- 内置路：上滑自绘键盘（0.20 秒滑出）+ 简化拼音候选，功能行/三层键与 v0.3.0 一致
- **拉起失败兜底**：运行时 `ensure_system_keyboard` 拉起失败当场切回内置键盘并展开，
  不会卡在「两边都没有、打不了字」
- 两路互斥：`builtin_keyboard_visible` 硬闸保证系统路永不出自绘键盘，同一帧两层不同时占位
- 输入闸门抽成纯状态机 `visitor/src/ime_guard.rs`：组字中回车/点发送一律拦下，
  commit 当帧也不放行，下一帧无 IME 事件才恢复（`ime_input.rs` 的 UI 测试同用这一套）
- 修复 v0.4.0 两条 `cn_input` 单测的错误断言（`delete_before`/`replace_before` 超界与光标语义），
  并按 egui 0.29 实际行为修正 `ime_input.rs` 两处期望（裸 commit 不插字、commit 后退格删刚上屏字）
- 退出管理员密码门不变（仍用自绘密码键盘，不依赖系统输入法）
- 如实说明：内置键盘不做中文全拼合成，只有 ~100 条景区常用词简化拼音候选；
  Windows 中文依赖管理员系统预置输入法

完整说明见 `docs/updates/2026-12-05-v0.4.1.md`。

## v0.4.0（2026-12-05）

> 注：本版「按操作系统分平台」的口径已被 v0.4.1 取代（改为按系统软键盘是否存在判断）。

游客端中文输入按平台分开落地：Windows 走系统 IME，Linux 自绘简化拼音输入法。

- Windows（主交付平台）：接系统中文输入法（微软拼音），egui-winit 把
  `WindowEvent::Ime` 转成 `egui::Event::Ime` 交给输入框；组字 preedit
  在光标处渲染成高亮选区、`Commit` 插在光标处（不追加末尾）、
  组字中 Backspace 不删已上屏汉字 —— 均由 egui 输入管线实测（`tests/ime_input.rs`）
- 组字中按回车是「上屏」不是「发送」：`ask_pending_pinyin` 同时守卫
  回车发送、发送按钮、键盘发送键三处，半截拼音发不出去
- Linux：界面内自绘简化拼音输入法。字母键打拼音 → 键盘上方候选条出词
  （全拼 / 前缀 / 声母缩写三档优先级）→ 点候选整词上屏；功能行新增「中/英」键
- 词库落成仓库数据文件 `visitor/data/pinyin_common.tsv`（122 条，覆盖景区
  问路、门票、时间、厕所、美食、价格、投诉等场景），`include_str!` 进 lib，CI 可测
- 输入框光标 / 选区 / 退格 / 清空 / 粘贴两平台共用 `egui::TextEdit`，
  平台差异只在「字符从哪来」
- 如实说明：自绘键盘打不出汉字，Windows 中文依赖管理员在系统里预置中文输入法；
  Linux 词库有限，冷僻字、人名、方言词打不出；GUI 点选需桌面环境实测

完整说明见 `docs/updates/2026-12-05-v0.4.0.md`。

## v0.3.0（2026-12-05）

三件事：游客端改回「真实输入框 + 上滑虚拟键盘」、后台重启不再丢会话与客服登录态、
知识库匹配收紧并补上「不编造」的三级兜底。视觉方向（米白 / 黛青 / 朱砂 / 金描边、
4-8-12-16-24 间距档位）不变。

**游客端 · 输入方式（提交 `b5e19a7`，矮屏修正 `7d813d4`）**

- 恢复游客端文字输入框：游客可以自由打字提问，「点一句直接问」按钮降为辅助
- 点输入框 → 自绘虚拟键盘从屏幕底部滑上来（0.20 秒），输入框抬到键盘上方
- 键盘三层：字母数字（大写由「大写」键切，26 字母 + 0–9 + `' , . ?`）/ 符号（全部可打印英文符号 + 中文标点 `，。？！、；：（）《`）/ 常用词（10 个整词追加）
- 功能行（8 键）：符号/字母、常用词、大写/小写、空格、退格、清空、收起、发送
- 收起键盘：点「收起」/ 点键盘与输入条以外的空白 / 空输入时再点输入框
- 发送后清空输入并收起键盘；工作人员插实体键盘可回车发送，互不冲突
- 键盘升起时消息区随之变矮、贴底消息不丢；全屏 / 非全屏都不遮挡输入条
- 如实说明：自绘键盘不走系统输入法，**不支持拼音等中文合成输入**，
  只能打字母数字标点 + 10 个常用词整词追加
- 退出密码门、ESC 免密退出、各端分离与其余界面行为不变

**后台 · 重启不丢（PR #16）**

- 客服 / 计费 / 商家 / 转人工四个 store 从内存态改成共用同一个 sled 库文件，每次写 flush 落盘后才回成功
- 数据目录默认 `<exe>/data/`，可用 `SANXIAOYAO_DATA_DIR` 覆盖；启动自动建库 + 幂等迁移（schema 3）
- 真跨进程验收：建会话 → 接单 → 耗额度 → 杀进程 → 同目录重启 → 原 token 仍有效、会话仍 `human`、额度 `1`、工单 `accepted`

**问答 · 不乱答（PR #17）**

- 匹配分归一化 0–100，无关问题（几点关门 / 今天天气）在真知识库上得 0 分
- 新增可配置信度阈值 `answer_confidence_threshold`（默认 30，后台拖动条可调，越界自动夹住）
- 三级链：过阈值 → 只答最高分那条（`source=kb`，AI 只润色）→ 没命中且 AI 开着交 AI（`source=ai`，提示词不带知识）→ AI 关/失败给固定话术（`source=fallback`）

完整说明见 `docs/updates/2026-12-05-v0.3.0.md`。

## v0.2.3（2026-12-05）

UI 整改版：按 v0.2.2 设计评审的 15 项清单逐项落地，视觉方向（米白 / 黛青 / 朱砂 / 金描边、4-8-12-16-24 间距档位）不变。

**第一档 · 挡路的**

- 游客端顶部标题与消息气泡重叠：改成不透明吸顶栏，消息流从栏下方开始
- 客服端登录页卡片套卡片：登录表单不再自带一层卡片
- 客服端坐席名被截断：右侧文字先量宽让位，改截断左侧标题
- 按钮文字折行：主按钮 / 次按钮 / 小按钮 / 页签统一禁止折行
- 后台左侧导航纵向漂移：导航头图固定占位，菜单起点不再随图片加载跳动

**第二档 · 看着别扭的**

- 管理员密码框预画假圆点：改为「请输入密码」提示语
- 登录错误提示离表单太远：红字紧贴登录按钮下方
- 商家端「正在读取套餐额度…」常驻：未绑店 / 取不到都显示真实状态
- 游客端字太小留白太大：大屏下正文、问题胶囊、推荐提问整体放大
- 后台总览组网说明：四步改成逐行编号列表
- 保存成功反馈：按钮就地变「已保存 ✓」2 秒，不再只写在页面底部

**第三档 · 打磨**

- 对比度：次级文字 4.83:1、金色 4.79:1（米白底），正文 ≥4.5:1、提示 ≥3:1
- 商家端值班页：头像台缩小，顶部加一行三格数据条（今日咨询量 / 套餐剩余额度 / 未转人工）
- 四端页眉统一 ui kit 字号与间距常量
- 游客端空白对话区：加「钟楼底街 → 县学街 → 蛟池塘街」打卡路线小图

完整说明见 `docs/updates/2026-12-05-v0.2.3.md`。

## v0.19.rc-1（2026-12-04，预发布）

首个挂载到 GitHub Releases 的版本。

- 三端分离：游客端 / 商家端 / 总端，外加支持端；配置集中在总端，用户端与商家端免设置
- DDD 三层（domain / application / infrastructure）以动态库形式与四个 exe 配套分发
- Windows 构建由 GitHub Actions 完成，分发包为四文件夹结构（visitor / merchant / server / support），任一文件夹可独立拷走运行
- 本版本起仓库采用商业许可协议（见 LICENSE）：个人非商业使用免费，禁止修改与再分发，商业使用须授权
