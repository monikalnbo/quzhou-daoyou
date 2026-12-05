# 《三小妖上岗》Debian 快速开始（小白版）

这份说明只讲一件事：**拿到安装包之后，怎么在 Debian 上一步一步跑起来**。
不用装 Rust、不用装 Python，跟着编号走就行。Ubuntu 22.04+ 的步骤和本文几乎一样（命令通用），差别只有防火墙一段。

---

## 第 0 步：先确认系统版本（重要）

在终端执行：

```bash
lsb_release -d ; ldd --version | head -1
```

- 必须是 **Debian 12（bookworm）或更新**，glibc 版本 **≥ 2.35**。
- Debian 11 及更老的系统 glibc 只有 2.31，程序起不来（自检会报 `GLIBC_2.3x not found`），只能升级系统，没有绕法。

> Debian 装系统时如果设了 root 密码，默认**没有 sudo**。下面命令里写 `sudo` 的地方，
> 没有 sudo 就先执行 `su -` 切到 root 再去掉 `sudo` 执行；或者装上：`apt-get install -y sudo` 后把自己加进 sudo 组。

## 第 1 步：从 GitHub Release 下载安装包

1. 浏览器打开发布页：`https://github.com/monikalnbo/quzhou-daoyou/releases`。
2. 选最上面那个版本，在 **Assets** 里下载 `SanXiaoYao-Linux-v<版本号>.tar.gz`。
3. 也可以在终端下（版本号换成页面上的实际版本）：

```bash
curl -LO https://github.com/monikalnbo/quzhou-daoyou/releases/download/v0.5.0/SanXiaoYao-Linux-v0.5.0.tar.gz
```

## 第 2 步：装两个基础包（白板机必做）

```bash
sudo apt-get update
sudo apt-get install -y fonts-noto-cjk curl
```

- `fonts-noto-cjk`：中文字体。不装的话，界面端打开全是方块字（后台无界面模式不受影响）。
- `curl`：自检和探活要用。Debian 最小化安装默认没有 curl。
- 后台和控制层**不需要**再装任何东西：不用 Python、不用运行时，解压就能跑。

## 第 3 步：解压

```bash
tar -xzf SanXiaoYao-Linux-v<版本号>.tar.gz
cd SanXiaoYao-Linux
```

解压后目录长这样（四个端各一个文件夹，外加控制层和启动脚本）：

```
SanXiaoYao-Linux/
├── start.sh            ← 统一启动脚本（自检 / 后台 / 三端都走它）
├── server/             后台：sanguai-server + libsanguai_*.so + libstd-*.so
├── visitor/            游客端：sanguai-visitor + 同套 .so
│   └── lib/            中文拼音引擎 librime.so.1 及依赖（只游客端用）
├── merchant/           商家端：sanguai-merchant + 同套 .so
├── support/            客服端：sanguai-support + 同套 .so
├── control_layer/      控制层单文件程序 sanguai-control（不用装 Python）
├── README.txt
└── LICENSE
```

**关键：每个文件夹里的可执行文件只能配自己文件夹里的 `.so`。**
只拷单个可执行文件出去是打不开的；要单独拷走某一端，把**整个子文件夹**一起拷。

游客端 `visitor/lib/` 里是中文拼音引擎（librime）和它的依赖，**不用在系统里安装
librime**。自绘键盘打中文时用它；万一这份库起不来，程序会自动退回自带的景区常用词，
仍然能打字。现场可以用 `visitor/rime_probe 一个临时目录` 自检引擎能不能用。

## 第 4 步：先自检，再启动

```bash
./start.sh --check
```

四项全过会打印 `PKG-CHECK OK`。有 `[X]` 的项先按第 7 步处理，别硬启动。

启动（按你的机器有没有桌面二选一）：

**A. 服务器 / 无桌面：只跑后台 + 控制层**

```bash
./start.sh            # 后台（8642）+ 控制层（8650），无界面，Ctrl+C 退出
./start.sh server     # 只起后台
```

**B. 有桌面：再开界面端**（各开一个终端，或双击对应目录里的可执行文件）

```bash
./start.sh visitor    # 游客端（景区公用机：全屏、点选提问）
./start.sh merchant   # 商家端
./start.sh support    # 客服端（演示账号 kefu / sanxiao123）
```

后台必须先起且一直开着，各端才连得上。

### 首次配置（需要桌面，在后台机上打开 `server/` 里的可执行文件）

1. 「管理员账号」页登录：默认 `admin` / `admin123`，**登录后立刻改密码**。
   纯无头部署改不了界面密码时，可用环境变量指定：`SANGUAI_ADMIN_PASSWORD=你的密码 ./start.sh server`。
2. 「总览」页的应用 Token 默认 `sanguai-demo`，正式使用改成自己的；三端连同一台后台时填同一个 Token。
3. AI 可选配：「AI 兜底配置」打开 AI 增强，填 OpenAI 协议的接口地址 / Key / 模型名。不配也能用，本地知识库照常答。

### 端口被占时

```bash
SANGUAI_PORT=8643 ./start.sh server          # 后台换 8643
SANGUAI_CONTROL_PORT=8651 ./start.sh          # 控制层换 8651
```

## 第 5 步：开机自启（可选，systemd）

```bash
sudo tee /etc/systemd/system/sanxiaoyao.service > /dev/null <<'EOF'
[Unit]
Description=三小妖上岗 后台+控制层
After=network.target

[Service]
WorkingDirectory=/home/YOUR_USER/SanXiaoYao-Linux
ExecStart=/home/YOUR_USER/SanXiaoYao-Linux/start.sh
Restart=on-failure
User=YOUR_USER

[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload
sudo systemctl enable --now sanxiaoyao
```

路径和 `YOUR_USER` 换成你自己的。状态看 `systemctl status sanxiaoyao`，日志看 `journalctl -u sanxiaoyao -f`。

## 第 6 步：局域网 / 跨机器访问

- Debian 默认**没有启用的防火墙**，一般局域网内其它机器直接就能连后台的 8642，不用放行。
- 如果你装了 ufw 并启用了：`sudo ufw allow 8642/tcp`。
- 跨机器时，各端连接设置里把后台地址填成后台机的局域网 IP 或 Tailscale 100.x 地址（端口 8642）+ 同一个应用 Token。本机自测地址是 `http://127.0.0.1:8642`。
- 验证后台活着：`curl http://127.0.0.1:8642/healthz`，返回 `{"code":0,...,"ok":true}` 即正常。

## 第 7 步：常见报错怎么办

### 7.1 自检报 GLIBC 版本不够

系统太老。Debian 11 升到 12，或换 Ubuntu 22.04+。没有其它绕法。

### 7.2 界面文字是方块

没装中文字体：`sudo apt-get install -y fonts-noto-cjk`，装完重开界面端。

### 7.3 界面端双击 / 命令启动没反应

- 确认当前是**图形桌面会话**（纯 SSH 登录没有桌面，界面端起不来，只能跑无界面后台）。
- 在终端里运行看报错：`./start.sh visitor`，终端会直接打出失败原因。

### 7.4 端口被占用（start.sh 退出码 3）

```bash
ss -tlnp | grep 8642        # 看谁占着
```

常见原因是上一次的后台没关干净：`pkill -x sanguai-server` 结束后再启；或按第 4 步换端口。

### 7.5 连不上后台 / 鉴权失败

1. 后台在不在：`curl http://127.0.0.1:8642/healthz`。
2. 地址对不对：本机 `http://127.0.0.1:8642`；跨机填后台机 IP，不要填 127.0.0.1。
3. Token 与后台「总览」页一致（默认 `sanguai-demo`）。

### 7.6 控制层起不来

不影响聊天，后台自带本地兜底。控制层只管模型调用的路由 / 限流 / 统计，需要时再看 `control_layer/` 的说明排查。

## 第 8 步：怎么彻底卸载

```bash
pkill -x sanguai-server ; pkill -x sanguai-visitor
pkill -x sanguai-merchant ; pkill -x sanguai-support ; pkill -x sanguai-control
sudo systemctl disable --now sanxiaoyao 2>/dev/null ; sudo rm -f /etc/systemd/system/sanxiaoyao.service
rm -rf ~/SanXiaoYao-Linux        # 换成你的实际解压目录
```

数据都在解压目录里（见附表），删掉目录即删干净：不写注册表（Linux 也没有）、不留系统服务（自启单元按上面删）、不往系统目录放文件。

---

## 出问题时看日志

- 每个端的日志在各自文件夹的 `logs/` 里，如 `server/logs/server-20261205-081500.log`，每次启动一个新文件，记事本/文本编辑器能直接打开。
- 出问题时把对应端**最新那个 `.log`** 整个发出来即可；token 在日志里自动打码，不会泄露密钥。
- 日志单个超过 5MB 自动换新、最多保留 10 个，不用手动清理。想看更细：启动前设 `SANXIAOYAO_LOG_LEVEL=debug`。

---

## 附：各端数据目录（都在各自子文件夹内）

| 程序 | 数据目录 | 删掉会怎样 |
| --- | --- | --- |
| 后台（`server/`） | `server/sanguai_db` | 店铺、知识库、咨询记录、Token、AI 配置全部清空（恢复出厂） |
| 游客端（`visitor/`） | `visitor/sanguai_visitor_db` | 游客端连接设置、聊天记录清空 |
| 商家端（`merchant/`） | `merchant/sanguai_merchant_db` | 连接设置、绑定店铺、本店聊天记录清空 |
| 客服端（`support/`） | `support/sanguai_support_db` | 连接设置清空 |
| 控制层（`control_layer/`） | `control_layer/config.json` | 模型源配置与控制层 token 重置（文件不存在时自动重建） |

只想「恢复出厂」不想卸载：关掉程序，删掉对应数据目录，再打开即可。
注意：计费额度与进行中的人工会话目前只存内存，后台重启即清零（数据目录里没有它们），演示时重启等于干净重来。
