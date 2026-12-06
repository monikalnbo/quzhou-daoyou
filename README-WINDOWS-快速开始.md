# 《三小妖上岗》Windows 快速开始（小白版）

这份说明只讲一件事：**拿到安装包之后，怎么在 Windows 上一步一步跑起来**。
不用装 Rust，不用会命令行，跟着编号点就行。

---

## 第 1 步：从 GitHub Release 下载安装包

1. 用浏览器打开发布页：`https://github.com/monikalnbo/quzhou-daoyou/releases`。
2. 选最上面那个版本（标题形如 `三小妖上岗 v0.5.13`，版本号比这里写的更新就用新的）。
3. 在页面下方 **Assets** 里按需要挑**一个** Windows 包下载：
   - `SanXiaoYao-Windows-A-embedded-ime-v<版本号>.zip`（**A 版**，推荐）：
     包里自带拼音输入法引擎，**电脑什么都不用装**，游客就能打中文（整句、候选、翻页）。
     **能打**：常用规范词 + 景区专有词（江郎山、廿八都、龙游石窟、导游线路这类整词直接上屏）；
     **打不出**：极冷僻字、繁体字、引擎里没有词条的生造词（只能逐字选或打不出来）。
   - `SanXiaoYao-Windows-B-system-ime-v<版本号>.zip`（**B 版**，省体积）：不带输入法引擎。
     中文完全靠电脑系统的中文输入法（Windows 自带的微软拼音即可）；
     **如果这台电脑没装任何中文输入法，B 版打不出中文**，只能打字母和数字。
     能打什么完全取决于这台电脑装的输入法（装了微软拼音就是它支持的全部中文）。
   - 文件名里的版本号跟着发布走，以页面上的实际名字为准。
   - 仓库是公开的，不需要登录 GitHub。

> 想从 Actions 下也可以（需要登录 GitHub，产物会过期）：Actions → **Build Windows**
> （B 版是 **Build Windows B (system IME only)**）→ 最新一次带绿色对勾的运行 →
> 页面最下面 **Artifacts** → `SanXiaoYao-Windows-A-内嵌输入法` /
> `SanXiaoYao-Windows-B-仅系统输入法`。

> 说明：Actions 的 artifact 名字带中文（`A-内嵌输入法` / `B-仅系统输入法`），
> Release 里的 zip 文件名用英文（`A-embedded-ime` / `B-system-ime`）——GitHub 发布页会把
> 中文文件名改成 `-`，英文名下载时才对得上。两种名字指的是同一个包。

## 第 2 步：解压

1. 找到下载好的 Windows 包（`SanXiaoYao-Windows-A-embedded-ime-….zip` 或
   `SanXiaoYao-Windows-B-system-ime-….zip`，一般在「下载」文件夹里）。
2. 右键它，选 **全部解压缩…**（不要直接双击进压缩包再拖单个文件）。
3. 解压到一个**全英文、没有空格的路径**，例如 `D:\sanxiaoyao`。
4. 不要放在 `C:\Program Files` 下面，也不要放在网络盘或 OneDrive 同步目录里。

## 第 3 步：确认目录里该有哪些文件

解压后打开的文件夹里，会看到**四个子文件夹**，四个端一分为四：

```
SanXiaoYao-Windows\
├── visitor\        游客端
│   ├── sanguai-visitor.exe        ← 双击这个
│   ├── sanguai_domain.dll
│   ├── sanguai_application.dll
│   ├── sanguai_infrastructure.dll
│   ├── std-<一串字母数字>.dll       ← 工具链 dll，名字不固定，有就行
│   ├── rime.dll                   ← 中文拼音引擎，必须和 exe 放一起（B 版没有这个文件）
│   ├── rime_probe.exe             ← 现场自检用，平时不用点（B 版没有）
│   └── 怎么运行.txt
├── merchant\       商家端
│   ├── sanguai-merchant.exe       ← 双击这个
│   ├── （同样三个 dll + std dll + 怎么运行.txt）
├── server\         后台
│   ├── sanguai-server.exe         ← 双击这个
│   ├── （同样三个 dll + std dll + 怎么运行.txt）
├── support\        客服端
│   ├── sanguai-support.exe        ← 双击这个
│   ├── （同样三个 dll + std dll + 怎么运行.txt）
├── control_layer\  （Python 控制层单文件程序，自愿使用）
│   ├── sanguai-control.exe
│   └── README.md
├── assets\         （资源，复现用，不影响运行）
├── scripts\
├── resource-manifest.txt          （资源清单，带 sha256）
├── README.md
└── README-WINDOWS-快速开始.md      （就是本文件）
```

**关键：每个文件夹里的 exe 只能配自己文件夹里的 dll。**
只拷 exe 出去是打不开的；要单独拷走某一端，请把**整个子文件夹**（例如整个
`visitor\`）一起拷。

`visitor\rime.dll` 是自绘键盘打中文用的拼音引擎，**不用另外安装输入法**。
它起不来时候选条会显示「自带词库」，程序自动退回自带的景区常用词，仍然能打字；
把 `rime.dll` 放回 `visitor\` 后点一下候选条上的「重试」即可恢复，不用重启。

## 第 4 步：先开后台，再开游客端 / 商家端 / 客服端

1. 进 `server\` 文件夹，双击 `sanguai-server.exe`。
   - 会弹出一个「三小妖上岗 · 后台」窗口，同时在本机开 HTTP 服务，端口 **8642**。
   - **这个窗口不要关**，关了后台就停了。
   - 第一次运行时如果弹出 Windows 防火墙提示，见第 5 步。
2. 进 `visitor\` 文件夹，双击 `sanguai-visitor.exe` 打开游客端。
   - **默认是全屏**打开的，桌面上只剩一只悬浮的圆形小妖头像在顶部，右上角两个小圆钮：
     全屏开关、退出。
   - 左上角的**三条杠圆钮**是「设置」，点开是左侧抽屉，里面只有三项：
     换小妖、调字体大小、退出。
   - 按 **F11** 在窗口/全屏之间切换；按 **Esc** 先关抽屉，抽屉关着时再按就会退出全屏。
   - 点「退出」要输入**后台设定的管理员密码**（默认演示密码 `admin123`，后台可用环境变量
     `SANGUAI_ADMIN_PASSWORD` 改），密码不对只会提示，不会退出。
3. 进 `merchant\` 文件夹，双击 `sanguai-merchant.exe` 打开商家端。
4. 进 `support\` 文件夹，双击 `sanguai-support.exe` 打开客服端（演示账号 `kefu` / `sanxiao123`）。
5. 四个窗口可以同时开着；后台必须始终开着，各端才连得上。

> 只想让后台在后台跑、不显示窗口：在 `server\` 文件夹的地址栏输入 `cmd` 回车，
> 再执行 `sanguai-server.exe --headless`。这个黑色窗口同样不要关。

**不想装 Python 也能用；想用完整的模型调用层，再启动控制层（可跳过）**

包里的 `control_layer\sanguai-control.exe` 是打包好的单文件程序，不依赖 Python。
它负责「调上游大模型 / 路由 / 限流 / 统计」；不启动它，后台自带本地兜底回复，聊天照样能用。

1. 在 `control_layer\` 文件夹的地址栏输入 `cmd` 回车。
2. 执行 `sanguai-control.exe`（默认监听 `127.0.0.1:8650`）；停止就关掉这个黑窗口或按 `Ctrl+C`。
3. 到后台界面的「端点 / 模型」设置里，把控制层打开、地址填 `http://127.0.0.1:8650`。
   （控制层连不上时，后台会自动回退到内置路由，不会让聊天挂掉。）

> 配置存在 `control_layer\config.json`（就在程序旁边，重启不会丢）。里面有你填的
> 模型源密钥和管理 token，别把它发给别人。

## 第 5 步：放行 Windows 防火墙（局域网 / 手机访问才需要）

本机自己用（127.0.0.1）不用放行；要让同一局域网的其它电脑或手机连进来，需要放行 8642。

**方式 A（弹窗，最简单）**

1. 第一次运行 `sanguai-server.exe` 时，Windows 会弹「是否允许…通过防火墙」。
2. 勾上 **专用网络**（家里 / 店里 Wi-Fi），点 **允许访问**。
3. 如果当时点了「取消」，就按方式 B 补上。

**方式 B（手动）**

1. 按 `Win + R`，输入 `wf.msc`，回车。
2. 左侧点 **入站规则**。
3. 右侧点 **新建规则…**。
4. 选 **端口** → 下一步。
5. 选 **TCP**，特定本地端口填 `8642` → 下一步。
6. 选 **允许连接** → 下一步 → 三个网络都勾上或只勾「专用」→ 下一步。
7. 名称填「三小妖后台 8642」，点 **完成**。
8. 查本机局域网 IP：按 `Win + R` 输入 `cmd` 回车，执行 `ipconfig`，看「IPv4 地址」（一般是 `192.168.x.x`）。
9. 商家端的「设置」里把后台地址填成 `http://192.168.x.x:8642`，Token 保持 `sanguai-demo`（后台总览里显示的值），点保存并测试连接。
   （游客端界面上没有连接设置，地址写在配置文件里，见第 7 步。）

## 第 6 步：常见报错怎么办

### 6.1 端口被占用（后台一启动就退出 / 两端连不上）

1. 按 `Win + R` 输入 `cmd` 回车。
2. 执行 `netstat -ano | findstr :8642`。
3. 记下最后一列的数字（进程号 PID）。
4. 执行 `taskkill /PID 那个数字 /F` 结束占用的程序。
5. 常见原因是**上一次的 sanguai-server 没关干净**，任务管理器里结束所有 `sanguai-server.exe` 再重开。

### 6.2 缺少 DLL（弹窗提示「找不到 xxx.dll」「由于找不到 std-xxx.dll」）

1. 先确认你是**整个压缩包解压**的，不是只拖了 exe 出来。
2. 看报错的是哪个程序：是 `sanguai-server.exe` 就看 `server\`，其余类推。
   确认这个子文件夹里 `sanguai_domain.dll`、`sanguai_application.dll`、
   `sanguai_infrastructure.dll`、`std-<一串字母数字>.dll` 都和 exe 在一起。
3. 如果提示缺 `VCRUNTIME140.dll` 或 `MSVCP140.dll`：到微软官网下载
   **Microsoft Visual C++ 2015-2022 Redistributable (x64)** 安装后重开。
4. 仍然缺：删掉解压目录，重新解压一次（可能是解压不完整）。

### 6.3 连不上后台（界面提示「连不上后台」/「鉴权失败」）

1. 确认后台窗口还开着（或 `--headless` 黑窗口没关）。
2. 本机使用：设置里地址填 `http://127.0.0.1:8642`。
3. 局域网使用：地址填 `http://本机 IPv4:8642`，并确认第 5 步防火墙已放行。
4. 确认 Token 与后台一致（默认 `sanguai-demo`）。
5. 在浏览器打开 `http://127.0.0.1:8642/api/ping`，能显示 `{"ok":true,...}` 说明后台活着；
   显示不了就是后台没起来或被防火墙拦了。

## 第 7 步：怎么彻底卸载

1. 关闭四个窗口（后台、游客端、商家端、客服端）。
2. 打开任务管理器（`Ctrl + Shift + Esc`），在「详细信息」里结束所有
   `sanguai-server.exe`、`sanguai-visitor.exe`、`sanguai-merchant.exe`、`sanguai-support.exe`。
3. 数据文件夹建在**程序所在的那个子文件夹里**（第一次运行后才会有）：
   `server\sanguai_db`、`visitor\sanguai_visitor_db`、`merchant\sanguai_merchant_db`，
   聊天记录、店铺都在这里。
   游客端的**界面设置**（当前小妖、字体大小、是否看过首次引导）不放在 exe 旁边，
   而是写在 Windows 用户配置目录：
   `%APPDATA%\SanXiaoYao\visitor.json`（Win + R 粘贴 `%APPDATA%\SanXiaoYao` 回车即可看到）。
   这样程序放在只读目录、U 盘里也能正常记住设置，也不会污染安装目录。
   游客端聊天记录仍保存在 `visitor\sanguai_visitor_db` 里，只是界面上不再显示历史列表。
4. **直接删除整个解压出来的 `SanXiaoYao-Windows` 文件夹**，四个子文件夹与聊天数据一并删干净。
   （如果当初把数据目录改到了别处，请手动删除那几个文件夹。）
   想连「记住的小妖 / 字号」也一起清掉，再删 `%APPDATA%\SanXiaoYao\visitor.json` 即可
   （删掉后下次打开会回到默认，并重新走一次「先选一只小妖」的引导）。
5. 删除下载的 `SanXiaoYao-Windows.zip`。
6. 如果第 5 步加过防火墙规则：按 `Win + R` 输入 `wf.msc` → 入站规则 →
   找到「三小妖后台 8642」→ 右键 **删除**。

做到这里就彻底卸载完了，本机不留注册表项、不留后台服务、不留开机启动。


---

## 出问题时看日志（不用开命令行）

三个端都会把运行过程写成日志文件，**界面上没有日志窗口，也不会弹控制台**，就是普通文本文件：

1. 先看 exe 同目录下的 `logs\` 文件夹，例如 `visitor\logs\visitor-20261203-081500.log`。
   每次启动一个新文件，文件名里带启动时间。
2. 如果程序放在只读位置（比如直接双击压缩包里的 exe）写不进去，日志会自动改存到：
   `%LOCALAPPDATA%\SanXiaoYao\logs\`。
   打开方法：在文件资源管理器地址栏输入 `%LOCALAPPDATA%\SanXiaoYao\logs` 回车。
   日志第一行会写着「日志文件：」实际路径，打开就能确认。
3. 出问题时，把 `logs` 里**最新那个 `.log`** 整个发出来即可（记事本能直接打开）。
   里面有时间、做了什么、错在哪；token 会自动打码，不会泄露密钥。
4. 日志会自己收拾：单个文件超过 5MB 自动换新，最多保留 10 个，不用担心越攒越大。
5. 想看得更细，可以设环境变量 `SANXIAOYAO_LOG_LEVEL=debug` 再启动；默认是 `info`，不用改也能定位常见问题。

---

## 附：三端各自的数据目录（都在各自子文件夹内）

| 程序 | 数据目录 | 删掉会怎样 |
| --- | --- | --- |
| 后台（`server\`） | `server\sanguai_db` | 店铺、知识库、咨询记录、Token、AI 配置全部清空（恢复出厂） |
| 游客端（`visitor\`） | `visitor\sanguai_visitor_db` | 游客端连接设置、聊天记录清空 |
| 游客端设置（`visitor\`） | `%APPDATA%\SanXiaoYao\visitor.json` | 当前小妖、字号、引导标记恢复默认 |
| 商家端（`merchant\`） | `merchant\sanguai_merchant_db` | 商家端连接设置、绑定店铺、本店聊天记录清空 |

只想「恢复出厂」不想卸载：关掉程序，删掉对应数据文件夹，再打开即可。
