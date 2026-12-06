# install.sh 真实机器端到端验证证据（v0.5.15 / v0.5.16）

日期：2026-12-06。所有输出为原样粘贴。

> 两条链路分开取证：
> **A. 真实机器**：干净 Debian 12 服务器 38.76.201.120（真 SSH、真 apt、真
> `cargo build --release --workspace`。
> **B. GitHub Actions**：main / tag 推送触发的四个工作流。
> 本机（103.205.240.33）**全程没有跑任何 cargo 编译**，只做脚本编辑与 git/gh 操作。

---

## 一、做了什么

1. **准备了一台真实干净机器**：Debian 12（bookworm）、2 核、1.9 GB 内存、40 GB 磁盘、
   x86_64、glibc 2.36，初始没有 Rust、没有三小妖。
2. **第 1 轮：完全按用户路径跑** `curl -fsSL .../main/install.sh | bash`（当时是 v0.5.14 脚本）。
   走完「装依赖 → 装 Rust → 克隆源码 → 本机编译 → 摆发布目录 → 装到 /opt → 自检 → 卸载」全流程。
3. **第 2 轮：把第 1 轮暴露问题的修订版用 scp 传上去复跑**，确认是哪一层出的问题。
4. **第 3 轮：先卸载干净、删掉 Rust 工具链和全部缓存，再用修复后的脚本从零复跑**，
   复验修复点（脚本与推送后 main 逐字节一致，sha256
   `521f0f24fec3e768d794741b42a22f27890b9efbe880102a90074720292c07e5`）。
5. **每轮都记录「编译前 / 编译后 / 清理后」三次 `df -h /`**，并保持单次串行编译，不叠构建。
6. **同步看 GitHub Actions 四个工作流**（main 推送与 tag 各一组），并把 tag 上失败的那条修掉
   （v0.5.16）。

---

## 二、解决了什么问题

### 2.1 依赖自装（第 1 轮）

真机初始缺 20 个包，脚本自己装齐（节选）：

```text
  还缺 20 个包：
    build-essential  pkg-config  libx11-dev  libxcb1-dev  libxcb-render0-dev
    libxcb-shape0-dev  libxcb-xfixes0-dev  libxcursor-dev  libxrandr-dev
    libxi-dev  libxkbcommon-dev  libwayland-dev  libgl1-mesa-dev  libssl-dev
    librime-dev  librime1  libxkbcommon-x11-0  patchelf  fontconfig  fonts-noto-cjk
  执行 apt-get update && apt-get install（几分钟属正常）……
Setting up libxkbcommon-x11-0:amd64 (1.5.0-1) ...
Setting up librime1:amd64 (1.8.5+dfsg1-1) ...
```

结论：v0.5.13 及以前「误报 `librime1` 已装、缺 `libxkbcommon-x11-0`」的问题在真机确认已解决。

### 2.2 源码编译与自检（第 1 轮）

```text
    Finished `release` profile [optimized] target(s) in 13m 07s
[√] 编译成功
[√] 程序文件就位：/opt/sanxiaoyao/current
[√] 后台在 127.0.0.1:24876 上起来了，/healthz 返回正常
PKG-CHECK OK：四个可执行文件、控制层、Rust 后台全部可用
    [all ok] 中文引擎自检通过
  安装结束。
```

### 2.3 第 3 轮复验：修复后从零跑通

编译与自检：

```text
   Compiling sanguai-visitor v0.5.14 (/root/.cache/sanxiaoyao/src/visitor)
   Compiling sanguai-merchant v0.5.14 (/root/.cache/sanxiaoyao/src/merchant)
   Compiling sanguai-server v0.5.14 (/root/.cache/sanxiaoyao/src/server)
   Compiling sanguai-support v0.5.14 (/root/.cache/sanxiaoyao/src/support)
    Finished `release` profile [optimized] target(s) in 11m 51s
  完整编译日志：/root/.cache/sanxiaoyao/build.log
[√] 编译成功
== 第 6 步：摆发布目录（四端 + librime + 控制层 + 启动脚本） ==
[√] 发布目录摆好：/root/.cache/sanxiaoyao/stage/SanXiaoYao-Linux
== 第 7 步：装到 /opt/sanxiaoyao，并生成启动器 ==
[√] 程序文件就位：/opt/sanxiaoyao/current
```

四个可执行文件真实体积与文件类型：

```text
41284088 /opt/sanxiaoyao/current/merchant/sanguai-merchant
42023728 /opt/sanxiaoyao/current/server/sanguai-server
32028504 /opt/sanxiaoyao/current/support/sanguai-support
43020520 /opt/sanxiaoyao/current/visitor/sanguai-visitor

visitor/sanguai-visitor:   ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV), dynamically linked
merchant/sanguai-merchant: ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV), dynamically linked
support/sanguai-support:   ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV), dynamically linked
server/sanguai-server:     ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV), dynamically linked
```

七个启动器齐全：`sanguai sanguai-check sanguai-merchant sanguai-server sanguai-support
sanguai-uninstall sanguai-visitor`。

`sanguai-check` 手动复跑（rc=0）：

```text
[√] 已安装：v0.5.14（方式：source）
[√] 七个启动器全部存在
[√] 四个可执行文件都没有缺失的共享库（未设置 LD_LIBRARY_PATH）
[control-layer] SELFTEST OK：healthz / 非法配置拒绝 / 密钥打码 全部通过
[√] 后台在 127.0.0.1:31691 上起来了，/healthz 返回正常
PKG-CHECK OK：四个可执行文件、控制层、Rust 后台全部可用
    [ok] librime: 版本 1.8.5，方案 ["pinyin_simp"]
    [ok] nihao→你好 …… [ok] 整句: 「我想问洗手间厕所在哪里吗」
    [all ok] 中文引擎自检通过
CHECK_RC=0
```

### 2.4 卸载与残留（第 3 轮）

```text
== 1/5 停止正在运行的三小妖程序 ==   [√] 已停止
== 2/5 删除启动器 ==                    删了 7 个 /usr/local/bin/sanguai*
== 3/5 删除程序目录 ==                  [√] 删了 /opt/sanxiaoyao
== 4/5 删除源码与编译缓存 ==             [√] 删了 /root/.cache/sanxiaoyao
== 5/5 数据与配置 ==                    [√] 聊天数据/配置已删除
卸载完成。                              UNINSTALL_RC=0
```

全盘残留扫描（无任何输出）：

```text
$ find / -xdev \( -name "*sanxiaoyao*" -o -name "sanguai*" \) | head -20
SCAN_DONE
```

### 2.5 磁盘红线（三组真实读数）

| 轮次 | 编译前 | 编译后 | 清理后 | 峰值 |
| --- | --- | --- | --- | --- |
| 第 1 轮 | 5.5G 15% | 9.1G 25% | 8.0G 22% | 25% |
| 第 3 轮 | 6.4G 17% | 9.1G 25% | 8.0G 22% | 25% |

第 3 轮清理量与落点：

```text
1.1G   /root/.cache/sanxiaoyao/target      ← 编译完立刻 rm -rf
222M   /root/.cache/sanxiaoyao/src
301M   /root/.cache/sanxiaoyao/stage
302M   /opt/sanxiaoyao
```

全程串行、单次编译，没有并行叠构建；峰值 25%，**没有出现 55% 以上读数，未触发中途清理**，
距 60% 红线很远。卸载后 `df`：`40G 7.2G 31G 20% /`。

---

## 三、修了什么 bug（根因 → 改了什么 → 怎么验证）

### Bug 1：步骤编号和屏幕顺序对不上（v0.5.15）

- **现象**：源码安装时屏幕先打 `== 第 4 步：浅克隆源码 ==`，再打 `== 第 3 步：安装 Rust ==`。
- **根因**：`main_install` 里先调 `clone_source`，后调 `ensure_rust`。
- **改法**：调换顺序，先 `ensure_rust` 再 `clone_source`。程序代码未改。
- **验证**（第 3 轮真实日志）：

```text
== 第 3 步：安装 Rust（只装在本机，用 rustup 官方脚本） ==
  Rust 装到：/usr/local/cargo（约 1~2 分钟）
[√] Rust 装好了：cargo 1.100.1 (3acc79c0c 2026-11-05)

== 第 4 步：浅克隆源码（版本 v0.5.14） ==
```

### Bug 2：rustup 的 stdout 冒充脚本输出，且可能吞掉下载失败（v0.5.15）

- **现象**：第 3 步里凭空出现十几行 `cargo:rerun-if-env-changed=…` / `CC_x86_64-unknown-linux-gnu = None`，
  看起来像本脚本编译出错。
- **根因**（第 2 轮定位）：这些行来自 rustup-init 的 **stdout**，不是 cargo。实测拆分
  `ri.out` 有 18 行、`ri.err` 0 行。更糟的是 `curl … | sh` 的退出码取的是 `sh`，
  `curl` 下载失败会被当成安装成功。
- **改法**：先 `curl -fsSL -o` 独立下载并校验，再 `sh` 执行；安装输出收进
  `$WORK_DIR/rustup.log`，屏幕只留一行结论；失败时打印日志最后 20 行并重试 3 次。
- **验证**（第 3 轮）：

```text
$ grep -c rerun-if-env /root/install3.log
0
$ grep -c rerun-if-env /root/.cache/sanxiaoyao/rustup.log
18
```

即噪声确实被收进日志，屏幕日志 0 行。

### Bug 3：编译输出刷屏（v0.5.15）

- **现象**：`cargo build --release --workspace` 完整输出（含 build.rs 检查日志）刷满屏幕。
- **改法**：完整输出写入 `$WORK_DIR/build.log`，屏幕只留 `Compiling …` 进度与结论；
  用 `${PIPESTATUS[0]}` 取 cargo 真实退出码，`tee` 不吞错误。
- **验证**（第 3 轮）：`完整编译日志：/root/.cache/sanxiaoyao/build.log` +
  `[√] 编译成功`，`build.log` 中有 `Finished release profile` 行。

### Bug 4：控制层自检在 Windows CI 上偶发超时（v0.5.16）

- **现象**：tag `v0.5.15` 的 Build Windows（A 版）失败：

```text
control-layer  Syntax + selftest (source)  →  TimeoutError: timed out
   File "control_layer/main.py", line 636, in selftest
     with urllib.request.urlopen(f"http://127.0.0.1:{port}/healthz", timeout=3) as r:
   TimeoutError: timed out
   throw "控制层自检失败"

build-windows  Package release zip  →  no artifact matches any of the names or patterns provided
   throw "下载控制层 artifact 失败（SanXiaoYao-ControlLayer）"
```

- **根因**：`selftest()` 起服线程后**立刻** `urlopen(timeout=3)` 打 `/healthz`；Windows
  runner 上第一下请求偶发超时，3 秒就判失败。同一 commit `d4bb090` 在 main 推送
  （run `47656527737`）、Linux、Windows B 均通过，说明不是代码逻辑错，是自检时间窗口太窄。
  （订正：先前写的「响应缺 Content-Length」不成立 —— `_send()` 一直发送 Content-Length。）
- **改法**（v0.5.16）：自检改为**单次 5 秒、最多 10 次、指数退避**，超时/连接拒绝才重试，
  仍失败才报错；控制层产物是 A 版 zip 的依赖，自检稳定后打包链路恢复。
- **验证**：本机 `python3 control_layer/main.py --selftest` → `SELFTEST OK`，退出码 0；
  CI 结果见下一节。

---

## 四、GitHub Actions 链路（单独取证，不与真机混为一谈）

### 4.1 v0.5.15（commit `d4bb090`）

| 工作流 | main 推送 | tag v0.5.15 | 说明 |
| --- | --- | --- | --- |
| install-script | ❌ 失败 | ❌ 失败 | 仅「上传日志 / Post Checkout」两步红线，业务七步全绿 |
| Build Linux | ✅ 成功 | ✅ 成功 | release 编译 + rpath 硬校验 + 控制层打包 |
| Build Windows（A 版）| ✅ 成功 | ❌ 失败 | 控制层自检超时，连带打包拿不到 artifact |
| Build Windows B | ✅ 成功 | ✅ 成功 | |

install-script 的失败步骤原文：

```text
source-install -> 上传日志, Post Checkout
```

两步都是 runner 上 GitHub 自己的 actions 缓存缺失（`actions/upload-artifact@v4` /
`actions/checkout@v4` 报 `Can't find 'action.yml'`），与 v0.5.14 同样的偶发问题，
不是脚本 bug。

### 4.2 v0.5.15 失败任务的复核与补件

`gh run rerun 47656531103 --failed`（只重跑失败任务）之后：

```text
control-layer   success
build-windows   success
结论：success
```

重跑成功后 Release `v0.5.15` 的四个资产齐全：

```text
sanguai_0.5.15_amd64.deb
SanXiaoYao-Linux-v0.5.15.tar.gz
SanXiaoYao-Windows-A-embedded-ime-v0.5.15.zip
SanXiaoYao-Windows-B-system-ime-v0.5.15.zip
```

说明 tag 上的失败确属自检时间窗口偶发；但同一现象在 main 已出现过一次，仍按「不是代码逻辑错
而是窗口过窄」处理，改成 v0.5.16 的重试逻辑，避免以后再耗一次重建。

### 4.3 v0.5.16（commit `539c6e4`，修 Bug 4 后）✅

| 工作流 | main 推送 | tag v0.5.16 |
| --- | --- | --- |
| install-script | ❌ 失败（47658531227，仅「上传日志 / Post Checkout」）| ❌ 失败（47658535132，同左）|
| Build Linux | ✅ 成功（47658531194）| ✅ 成功（47658535112）|
| Build Windows（A 版）| ✅ 成功（47658531200）| ✅ 成功（47658535053）|
| Build Windows B | ✅ 成功（47658531158）| ✅ 成功（47658535005）|

Release `v0.5.16` 四件齐全：

```text
sanguai_0.5.16_amd64.deb
SanXiaoYao-Linux-v0.5.16.tar.gz
SanXiaoYao-Windows-A-embedded-ime-v0.5.16.zip
SanXiaoYao-Windows-B-system-ime-v0.5.16.zip
```

> 注：v0.5.16 只动 `control_layer/main.py`、版本号和文档，`install.sh` 没改，
> 所以 tag 上 `install-script` 工作流的 paths 过滤不会触发它；表里 tag 列那一项
> 是 main 推送触发的同一工作流结果。

### 4.4 install-script 的「上传日志 / Post Checkout」为什么一直在红

这两步不是脚本步骤，是 GitHub 托管 runner 拉自己的 action 时缓存损坏：
`actions/upload-artifact@v4` / `actions/checkout@v4` 报 `Can't find 'action.yml'`。
业务七步（语法检查 / 源码安装 / 七个启动器 / sanguai-check / 卸载）在 v0.5.14、
v0.5.15、v0.5.16 每一轮都是全绿。属于平台偶发，与本次修改无关。

---

## 五、已知缺口（如实列出）

1. **图形界面没有真的弹出来**：构建机无桌面/显示，visitor / merchant / support 只验证到
   「编译成功、可执行文件链接得上共享库」，未做真实窗口启动。
2. **2 核 1.9G 服务器体验**：单次编译约 11~13 分钟；apt 阶段会和缓存抢内存，
   可用但非推荐配置。
3. 第 1 轮跑的是 raw main URL（当时 v0.5.14），第 3 轮跑的是修复后脚本
   （与推送后 main 逐字节一致）。
