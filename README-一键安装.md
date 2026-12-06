# 三小妖上岗 · Linux 一键安装（小白版）

这份说明面向第一次用命令行的同学。复制粘贴就能装，装完会告诉你成功长什么样；
万一失败，照着「失败怎么办」那一节的建议重跑即可。

脚本位置：[`install.sh`](install.sh)（仓库根目录）。它同时负责**安装、自检、卸载**三件事。

---

## 1. 先说结论：三条命令

**安装**（复制整行到终端，回车，等它跑完）：

```bash
curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash
```

**体检**（装完随时可跑，只看现状、不改系统）：

```bash
sanguai-check
```

**卸载**（程序删干净，聊天数据默认保留）：

```bash
sudo sanguai-uninstall
# 连聊天记录 / 配置一起删（想彻底清空再加 --purge）：
sudo sanguai-uninstall --purge
```

> 如果 `sanguai-uninstall` 找不到（比如装的时候没生成启动器），等价写法：
> ```bash
> curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- --uninstall
> ```

---

## 2. 能用在什么系统上

| 项目 | 要求 |
| --- | --- |
| 系统 | Ubuntu 22.04+ / Debian 12+（脚本会自动检查，太老会直接提示，没有绕法） |
| CPU | x86_64 |
| 权限 | 有 `sudo` 最好（装到 `/opt/sanxiaoyao` 和 `/usr/local/bin`）；没有也能装，见第 6 节 |
| 网络 | 能访问 github.com（没有就按第 7 节配代理 / 镜像） |
| 桌面 | 后台 `sanguai-server` **不需要**桌面；游客端 / 商家端 / 客服端需要图形桌面 |

依赖（Rust 编译工具链、图形库、openssl、librime、python3 等）脚本会自动用 `apt-get` 装，
不用你一条条敲。**用预编译包时连 Rust 都不装。**

---

## 3. 两种安装方式，默认帮你选

| 方式 | 加什么参数 | 做什么 | 耗时 / 磁盘 |
| --- | --- | --- | --- |
| 源码编译（默认） | 不加（或 `--source`） | 装 Rust → `git clone` → 在**你这台机器**上 `cargo build --release` → 摆发布目录 | 约 10~40 分钟 / 约 5GB |
| 预编译包 | `--prebuilt` | 下载 GitHub Release 的官方包，校验 SHA-256 后解压安装 | 约 3 分钟 / 下载约 180MB |

正式版 Release 都带预编译包，**机器慢或磁盘小就想快，加 `--prebuilt`**。想指定版本：

```bash
curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- --version v0.5.15
```

> 如果指定版本没有预编译包，脚本会自动退回源码编译，并在屏幕上告诉你。

常见参数（完整列表见 `install.sh --help`）：

```
--prebuilt / --source   用预编译包 / 用源码编译
--version vX.Y.Z        指定版本（默认最新正式版）
--prefix DIR            程序目录（默认 /opt/sanxiaoyao）
--bin-dir DIR           启动器目录（默认 /usr/local/bin）
--data-dir DIR          聊天数据/配置目录（默认 /var/lib/sanxiaoyao）
--tmp-dir DIR           临时目录（默认 /tmp，预编译解压至少 700MB）
--work-dir DIR          源码/编译缓存目录（默认 ~/.cache/sanxiaoyao，约 5GB）
--no-deps               不装系统依赖（你自己已装好时用）
--no-selftest           装完不自检（不推荐）
--check                 只体检
--uninstall [--purge]   卸载（--purge 连数据一起删）
```

---

## 4. 安装时屏幕上会发生什么（看到这些就说明一切正常）

脚本按顺序打印 0~8 步，最后打印「安装结束」。关键几行长这样：

```
== 第 0 步：检查系统 ==
[√] CPU：x86_64（支持）
[√] glibc 2.41 ≥ 2.35（Ubuntu 22.04+ / Debian 12+ 水平）
[√] 包管理器：apt-get

== 第 1 步：装系统依赖 ==          ← 会自动 apt-get，问 y/n 都没有，全自动
[√] github.com 可访问

== 第 3 步：下载官方预编译包（不装 Rust、不编译） ==   ← --prebuilt 才有
  安装包：SanXiaoYao-Linux-v0.5.15.tar.gz（版本 v0.5.15）
  下载地址：https://github.com/monikalnbo/quzhou-daoyou/releases/download/v0.5.15/SanXiaoYao-Linux-v0.5.15.tar.gz
  [√] SHA-256 校验通过（与 Release 记录一致）
  [√] 解压完成

== 第 7 步：装到 /opt/sanxiaoyao，并生成启动器 ==
  [√] 程序文件就位：/opt/sanxiaoyao/current
  [√] 启动器：/usr/local/bin（sanguai-visitor / merchant / support / server / sanguai / sanguai-check / sanguai-uninstall）

== 第 8 步：自检（发布包标准：start.sh --check） ==
  ...（会真起一次后台并 curl /healthz）
  PKG-CHECK OK

------------------------------------------------------------------
  安装结束。
```

判成功的唯一标准：最后看到 **`安装结束`**，并且自检那一步出现 **`PKG-CHECK OK`**。

装好后的七条命令：

```
sanguai            起后台(8642) + 控制层(8650)，Ctrl+C 一起退；没桌面自动无界面
sanguai-server     只起后台（无桌面时自动 --headless）
sanguai-visitor    游客端（要图形桌面）
sanguai-merchant   商家端（要图形桌面）
sanguai-support    客服端（要图形桌面）
sanguai-check      体检
sanguai-uninstall  卸载（加 --purge 连数据一起删）
```

看后台活着没有：`curl http://127.0.0.1:8642/healthz`。
首次登录后台：账号 `admin` / 密码 `admin123`，**登录后立刻改密码**；应用 Token 默认
`sanguai-demo`，正式用请改。

---

## 5. 文件都装到哪了？（卸载/备份用得上）

| 内容 | 位置 |
| --- | --- |
| 程序本体（四端 + librime + 控制层 + start.sh） | `/opt/sanxiaoyao/current/` |
| 启动器（七条命令） | `/usr/local/bin/` |
| 聊天数据 / 配置（**卸载默认保留**） | `/var/lib/sanxiaoyao/` |
| 用户配置（界面端偏好） | `~/.config/sanxiaoyao/` |
| 源码 / 编译缓存（源码模式才用） | `~/.cache/sanxiaoyao/` |
| 安装记录（卸载靠它） | `/opt/sanxiaoyao/.install-state` |

备份：拷 `/var/lib/sanxiaoyao/` 和 `~/.config/sanxiaoyao/` 就够（程序重装即可）。
卸载会删程序、启动器、编译缓存；**数据只有加 `--purge` 才删**。

普通用户安装（无 sudo）时，以上路径自动变成：
`~/.sanxiaoyao/`、`~/.local/bin/`、`~/.local/share/sanxiaoyao/`。
若 `~/.local/bin` 不在 PATH 里，脚本会提示你把 `export PATH="$HOME/.local/bin:$PATH"` 写进 `~/.bashrc`。

---

## 6. 没有 root / 不想动系统目录

不用 sudo，装到自己家目录（数据也放家目录，不需要任何特权）：

```bash
curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- \
  --prefix "$HOME/.sanxiaoyao" --bin-dir "$HOME/.local/bin"
```

卸载同样带这两个参数（或者直接用生成的 `sanguai-uninstall`）：

```bash
curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- \
  --uninstall --prefix "$HOME/.sanxiaoyao" --bin-dir "$HOME/.local/bin"
```

---

## 7. 失败怎么办（照着报错对号入座）

脚本出错时会打印「怎么办：」并给具体建议。下面是常见几种，**改完后整条命令原样重跑**即可，
已下载的包/已装的依赖不会白费。

| 屏幕提示 | 原因 | 怎么办 |
| --- | --- | --- |
| `要 root 或 sudo` | 系统目录需要特权 | 找管理员开 sudo；或按第 6 节装到家目录 |
| `github.com 可访问` 失败 / 网络 | 连不上 GitHub | 换网络；或配代理：`export https_proxy=http://代理地址:端口` 后重跑；或镜像方式 `curl -fsSL https://ghproxy.com/https://raw.githubusercontent.com/...` |
| `下载失败（curl 退出码 N）` | 下载中断 / 被墙 | `curl -I https://github.com` 确认；重跑（会自动重下）；或浏览器手动下 Release 包 |
| `SHA-256 对不上` | 包下坏了 | 删掉重跑（脚本会重下）；换网络；**不要强行安装** |
| `临时目录空间不够` | `/tmp` 太小 | `--tmp-dir /data/tmp`（`df -h /data` 确认 ≥1GB） |
| `建不了临时目录` | `--tmp-dir` 路径不存在/不可写 | 先 `mkdir -p` 那个目录再重跑 |
| `glibc ... 不够` | 系统太老 | 换 Ubuntu 22.04+ / Debian 12+ |
| `编译超时`（退出码 124） | 源码编译超过时间上限 | 改用预编译包 `--prebuilt`；或加 `--no-deps` 后在有网的机器上手动编 |
| `start.sh --check 报失败` | 运行时缺系统库 / 端口占用 | 按上面明细装上缺的库后 `sanguai-check`；端口占用见下 |
| `端口被占`（自检退出 3） | 8642 / 8650 已被别的程序占了 | 换端口：`SANGUAI_PORT=8643 sanguai-server`，控制层用 `SANGUAI_CONTROL_PORT` |
| 界面端没反应 / 提示需要图形桌面 | 当前是 SSH 无桌面会话 | 在本机图形桌面（或远程桌面）里运行界面端；纯服务器只跑 `sanguai-server` |
| 界面中文变方块 | 没装中文字体 | `sudo apt-get install -y fonts-noto-cjk` 后重开 |

兜底：`sanguai-check` 输出最后 20 行贴出来即可定位（安装记录、启动器、`start.sh --check`、
中文引擎探针都在里面）。卸载重装也不丢数据，可以放心试。

---

## 8. 这个脚本为什么只在用户机器 / Actions 上编译？

仓库内的 CI（`.github/workflows/`）负责打包和发布；本机开发环境从不执行 `cargo build --release`，
避免 release target 把磁盘吃满。本脚本的源码模式只在你自己的机器上编译，预编译模式则完全不编译。
