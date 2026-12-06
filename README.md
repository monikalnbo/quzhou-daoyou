# 三小妖上岗 · 三端分离版

网易智企帝王蟹黑客松（衢州站）参赛作品《三小妖上岗》：
让《聊斋志异·衢州三怪》里的三只小妖（独角小妖、白布小妖、鸭小妖）上岗当客服——
游客侧是三小妖导览客服，商家侧是文旅商家「雇小妖当店员」。

本版起改为**三端分离 + 组网互联**架构：游客端、商家端、后台是三个独立程序，
通过 HTTP/JSON API 互联（可跑在 Tailscale 虚拟局域网上），不再整合在一个程序里——
游客端里没有任何商家 / 后台界面与数据，商家端也只能看到本店数据。

## 三端架构（文字版）

```
                        Tailscale 虚拟局域网（或普通局域网 / 本机回环）
   ┌──────────────────┐        HTTP/JSON + X-App-Token        ┌──────────────────┐
   │  游客端           │ ───────────────────────────────────▶ │                  │
   │  sanguai-visitor │                                       │  后台             │
   │  导览上下文       │                                       │  sanguai-server  │
   └──────────────────┘                                       │  平台上下文       │
   ┌──────────────────┐                                       │                  │
   │  商家端           │ ───────────────────────────────────▶ │  全部数据在这台：  │
   │  sanguai-merchant│        只以本店 shop_id 访问           │  知识库 / 店铺 /   │
   │  商家上下文       │                                       │  咨询记录 / AI配置 │
   └──────────────────┘                                       └──────────────────┘
        ▲ 后台连不上时游客端自动回退内嵌知识库（离线模式，界面小字标注）
```

| 程序 | 职责 |
| --- | --- |
| `sanguai-server`（后台） | 持有全部数据（知识库、店铺、聊天记录、咨询计数、AI 配置）；提供 HTTP/JSON API（监听 `0.0.0.0:8642`）；带 egui 管理窗口（服务状态、组网地址、AI 配置、店铺列表、周报十件事、今日统计、咨询记录）。`--headless` 可无窗口只跑 API |
| `sanguai-visitor`（游客端） | 选小妖聊天、讲故事、三小妖打卡线；聊天优先调后台 API，后台连不上自动回退内嵌本地知识库并标注「离线模式」。不包含任何商家 / 后台功能 |
| `sanguai-merchant`（商家端） | 本店客服聊天、雇小妖注册表单、本店问答增删改、本店咨询量统计。只以本店 `shop_id` 请求；店铺列表接口只返回 id + 店名 + 类型 + 值班小妖等公开字段，不返回别家问答 |
| `sanguai-support`（客服端） | 人工客服接待台：登录后看待接待列表、接单、回复游客。客服 token 只走 `X-Support-Token`，与商家端 `X-App-Token` 权限隔离，看不到别家店铺数据。演示账号 `kefu` / `sanxiao123`（上线前必须换成真实账号体系） |

### API 清单（后台，全部校验请求头 `X-App-Token`，不对返回 401）

> **统一契约文档：[docs/api-contract.md](docs/api-contract.md)**（唯一真源）。
> 业务接口统一 `/v1/...` 前缀，`/api/...` 作为旧版兼容别名同时保留；
> 所有响应都是 `{code,message,data,request_id}` 外壳，错误码集中定义。
> 端口默认 `8642`，可用 `SANGUAI_PORT` 覆盖；`GET /healthz` 免鉴权探活。

| 方法与路径 | 说明 |
| --- | --- |
| `GET /v1/ping`（旧 `/api/ping`） | 连通性检查 |
| `POST /api/chat` | `{context: visitor\|shop, shop_id?, monster, message}` → `{answer, source: kb\|ai\|fallback, suggestions}`。三级问答链：命中知识库（分数过阈值）→ `kb`；没命中且开了 AI 增强 → `ai`；没命中且 AI 关着 / 失败 → `fallback`（固定话术，不硬凑知识） |
| `GET /api/shops` | 店铺公开列表（只给摘要） |
| `GET /api/shops/{id}` | 一家店的完整数据（商家端维护本店问答用） |
| `POST /api/shops` | 雇小妖注册，老板的问题生成占位答案 |
| `POST /api/shops/{id}/qa`、`PUT/DELETE /api/shops/{id}/qa/{idx}` | 本店问答增 / 改 / 删 |
| `GET /api/report/weekly` | 周报十件事 |
| `GET /api/stats/today?shop_id=` | 今日统计（带 shop_id 返回该店口径） |
| `GET /api/logs/today` | 今日咨询记录 |

### 隐私与埋点（采集什么 / 存哪里 / 怎么关）

详细说明见 **[docs/telemetry.md](docs/telemetry.md)**，这里只说结论：

- **采集**：启动 / 退出、选小妖、发消息条数与字数、AI 或本地来源、回复耗时、
  转人工、商家回复、会话结束、接口与程序错误。**不采集**聊天原文、手机号、
  身份证、姓名、精确位置、IP、token、密钥。
- **匿名身份**：本机生成的随机 UUID（`%APPDATA%\SanXiaoYao\pseudo_id.txt`），
  和账号 / 手机号无关，删掉即重新匿名。
- **存哪里**：`%APPDATA%\SanXiaoYao\logs\events-YYYYMMDD.jsonl`，按天滚动、
  单文件 5 MB 切片、最多留 30 个文件。
- **怎么关**：**默认就是关的**，游客端界面上没有上报开关，事件只写本机 JSONL，
  **不发任何网络请求**；设置文件损坏或无权限时同样回退为「关」。
  （商家端 / 客服端的开关在各自设置里。）
- **怎么导出**：把上面那个 `logs\events-YYYYMMDD.jsonl` 直接复制走即可。
- 埋点在后台线程 + 有界队列里跑，队列满丢弃并计数、写失败静默降级，
  **绝不影响聊天主流程**。

## DDD 分层说明

代码按领域驱动设计（DDD）四层组织，三个限界上下文共享领域层作为共享内核，
上下文之间只通过 API / 应用层 DTO 契约通信，不共享数据库表结构之外的耦合：

```
┌─ 接口层（三个 app，只做界面与协议适配，调应用层，不直接碰 sled / HTTP 细节）
│    visitor（导览上下文） · merchant（商家上下文） · server（平台上下文）
│    sanguai-ui：三端共用的 egui 设计系统与聊天组件（静态库，不进 dll）
├─ 应用层  sanguai_application.dll
│    用例编排：游客提问 / 商家提问 / 讲故事 / 生成打卡线 / 雇小妖注册 /
│    商家维护问答 / 生成周报 / 今日统计；跨上下文 DTO 契约；AiGateway 出站端口
├─ 领域层  sanguai_domain.dll（共享内核）
│    实体（小妖、店铺、知识条目、会话）、值对象、聚合根（店铺）、
│    仓储 trait（只定义接口）、领域服务（关键词匹配问答、人设表达）
│    ——不依赖任何框架（不引 egui / axum / sled）
└─ 基础设施层  sanguai_infrastructure.dll
     sled 仓储实现、内嵌知识仓储（游客离线用）、OpenAI 协议网关、
     HTTP 客户端 / 服务端（axum）传输实现

依赖方向：app → application → domain ← infrastructure（实现 domain/application 的 trait 与端口）
```

### 动态库分发

DDD 每一层各是一个 Rust `dylib`：`sanguai_domain.dll`、`sanguai_application.dll`、
`sanguai_infrastructure.dll`（Linux 下为 `libsanguai_*.so`）。三个 exe 链接这三个库，
**每个 exe 都要和这三个 dll 放在同一目录才能运行**，CI artifact 会为每个端各放一份。
三个端的目录结构见下面「三端分发结构」。

### 三端分发结构（从 Actions 下载的 artifact 长这样）

Windows 产物分**两个版本**，各自的 artifact 名字一眼可分：
`SanXiaoYao-Windows-A-内嵌输入法`（自带 librime 拼音引擎 + 65,125 条通用词
+ 景区专有词〔江郎山、衢州一线〕，主机什么都不用装也能打整句中文）与
`SanXiaoYao-Windows-B-仅系统输入法`（不打包引擎，中文靠主机自带输入法；
主机没装中文输入法就打不出中文）。A 版包内 `third-party/` 带 librime（BSD-3）
与 Rime 数据（LGPL-3.0 / Apache-2.0）许可证全文及「可提供源码」说明。Release 里对应的 zip 用英文名
`SanXiaoYao-Windows-A-embedded-ime-v<版本>.zip` / `SanXiaoYao-Windows-B-system-ime-v<版本>.zip`
（GitHub 发布页会把资产名里的中文替换成 `-`，英文名下载稳定；两种名字是同一个包）。
两个 artifact 解压后结构相同，
**三个一级文件夹各装一个端**，每个文件夹都是「exe + 它运行所需的全部 dll + 一份怎么运行」
的自包含组合（A 版游客端另带 `rime.dll` 与词库）：

```
SanXiaoYao-Windows-A-内嵌输入法/   （B 版目录名把 A-内嵌输入法 换成 B-仅系统输入法）
├── visitor/                     游客端
│   ├── sanguai-visitor.exe
│   ├── sanguai_domain.dll
│   ├── sanguai_application.dll
│   ├── sanguai_infrastructure.dll
│   ├── std-<hash>.dll           ← Rust 标准库动态库（缺它起不来）
│   └── 怎么运行.txt
├── merchant/                    商家端
│   ├── sanguai-merchant.exe
│   ├── sanguai_domain.dll / sanguai_application.dll / sanguai_infrastructure.dll
│   ├── std-<hash>.dll
│   └── 怎么运行.txt
├── server/                      后台
│   ├── sanguai-server.exe
│   ├── sanguai_domain.dll / sanguai_application.dll / sanguai_infrastructure.dll
│   ├── std-<hash>.dll
│   └── 怎么运行.txt
├── assets/                      动画源视频 + 20 帧图（复现用）
├── scripts/                     抽帧 / 资源清单脚本
├── resource-manifest.txt        全部文件的 sha256 清单
├── README.md
└── README-WINDOWS-快速开始.md
```

- **每个文件夹都能单独拷走运行**：三份 dll 是同一批构建产物，内容一样，
  只是为了让每个端各自目录自包含（`.cargo/config.toml` 的 `prefer-dynamic` +
  `rpath $ORIGIN` 要求 dll 与 exe 同目录）。
- **不要只拷 exe**：少了同目录的 dll 会弹「找不到 xxx.dll」。
- 先启动 `server/sanguai-server.exe`，再按需打开 `visitor/` 或 `merchant/` 里的 exe；
  游客端有离线兜底，不连后台也能用。

注意：Rust 的 dylib 还会动态依赖工具链自带的 std 动态库
（Windows `std-<hash>.dll` / Linux `libstd-<hash>.so`），分发时需一并放入同一目录
（CI 打包步骤已自动从工具链目录拷入；本机手动分发见「构建」一节）。
因此请**始终整 workspace 一起构建**，保证 exe 与 dll 是同一批产物。

链式 dylib 有一个 rustc 硬约束：整条依赖图里 `std` 只能出现一次
（否则报 `cannot satisfy dependencies so std only shows up once`）。
本仓库已在 `.cargo/config.toml` 里统一设置 `-C prefer-dynamic`
（全图动态链接 std）+ `-Wl,-rpath,$ORIGIN`（从 exe 自身目录找 dll），
三层 dll 因此都能成立；不要删掉这个配置文件。

本机实测产物大小（Linux，Windows 同量级）：

| 文件 | 大小 |
| --- | --- |
| sanguai-server | 39,376,736 B（约 37.6 MiB） |
| sanguai-visitor | 39,096,032 B（约 37.3 MiB） |
| sanguai-merchant | 39,104,920 B（约 37.3 MiB） |
| libsanguai_domain.so | 815,112 B |
| libsanguai_application.so | 93,192 B |
| libsanguai_infrastructure.so | 11,649,224 B（约 11.1 MiB，含 axum/tokio/sled） |
| libstd-<hash>.so（工具链） | 2,840,040 B |

## Tailscale 组网步骤

三端通信就是普通的 HTTP/JSON over TCP，地址可配置，因此天然跑在 Tailscale 上：

1. 三台设备（后台机、游客机、商家机）都安装 Tailscale 并登录**同一账号**；
2. 在后台机上查看它的 Tailscale 地址（`100.x.x.x`，或 MagicDNS 名如 `xxx.tailnet.ts.net`），
   可填进后台窗口「总览」里备忘；
3. 后台机运行 `sanguai-server`（保持窗口开着或用 `--headless`）；
4. 商家端 / 客服端打开「设置」，后台地址填 `http://100.x.x.x:8642`（或 MagicDNS 名），
   Token 填与后台一致的值（默认 `sanguai-demo`，在后台总览里可改），保存并测试连接；
   游客端界面上没有连接表单，地址与 token 存在本地配置里（默认 `http://127.0.0.1:8642`）；
5. 互联完成。同一局域网时填局域网 IP、本机调试填 `127.0.0.1` 同样可用——不需要真的加入任何特定网络，地址怎么填就走哪条路。

安全说明：Token 是演示级的应用层校验（请求头 `X-App-Token`），真正的传输安全由
Tailscale 的加密隧道提供；不要把 8642 端口直接暴露到公网。

## 构建

```bash
# 需要 Rust stable（cargo 在 ~/.cargo/bin 时先 export PATH）
cargo build --release --workspace   # 必须整 workspace 一起构建

# 产物（target/release/）：
#   sanguai-server / sanguai-visitor / sanguai-merchant        三个可执行
#   libsanguai_domain.so / libsanguai_application.so /
#   libsanguai_infrastructure.so                                三层动态库（Windows 为 .dll）
```

手动组装分发目录（Linux 示例）：把三个 exe、三个 `libsanguai_*.so` 和工具链的
`libstd-*.so`（`$(rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/lib/`）
拷到同一目录即可运行；exe 已带 `$ORIGIN` rpath，会从自身目录找库。
Windows 下把 `target/release` 里的三个 exe、三个 dll 与 `std-*.dll` 放同一目录即可。

运行时数据（都在各自 exe 同目录，互不干扰，删掉即恢复出厂）：

| 程序 | 数据目录 |
| --- | --- |
| 后台 | `sanguai_db/`（sled：知识库、店铺、咨询记录、AI 配置、Token） |
| 游客端 | `sanguai_visitor_db/`（连接配置、聊天记录） |
| 商家端 | `sanguai_merchant_db/`（连接配置、绑定店铺、本店聊天记录） |

Linux 发布包（`Build Linux` 工作流）固定在 **ubuntu-22.04** runner 上构建，
产物要求 **GLIBC ≤ 2.35**：Ubuntu 22.04 及更新的系统（22.04 / 24.04 / Debian 12 等）
都能直接运行。构建末尾有一道闸门（`scripts/linux-package/check-glibc.sh`），
会把整包里所有 ELF（四个可执行文件 + `libsanguai_*.so` + `libstd-*.so` + 控制层单文件）
的 GLIBC 需求扫一遍，超过 2.35 直接让 CI 变红，不会再出现「README 写 22.04、实际却要 2.43」。
排查命令：`./start.sh --check` 第一步失败、或报 `version 'GLIBC_2.43' not found`，就是包编错了。

GitHub Actions 在 windows-latest 上整 workspace 构建，把产物按端拆成 `visitor/`、
`merchant/`、`server/` 三个一级文件夹（每个都带同一套 dll 与 std dll），连同资源与清单
打成 artifact 上传：`.github/workflows/build-windows.yml` 出 **A 版**
（artifact `SanXiaoYao-Windows-A-内嵌输入法`，Release zip `SanXiaoYao-Windows-A-embedded-ime-v<版本>.zip`），
`.github/workflows/build-windows-b.yml` 出 **B 版**
（artifact `SanXiaoYao-Windows-B-仅系统输入法`，Release zip `SanXiaoYao-Windows-B-system-ime-v<版本>.zip`，
用 `--no-default-features` 编，不含引擎；资源/文档/控制层与 A 版一样带齐）。
打包时会自检：任一端缺 exe / 三个业务 dll / std dll
就直接让构建失败，不会上传残缺包。

**Windows 用户不会命令行？** 先看 [`README-WINDOWS-快速开始.md`](README-WINDOWS-快速开始.md)：
从 Actions 下载 artifact → 解压 → 双击哪个 exe → 防火墙放行 → 常见报错 → 彻底卸载，一步一句。

**Debian 用户？** 先看 [`README-DEBIAN-快速开始.md`](README-DEBIAN-快速开始.md)：
系统版本确认（Debian 12+）→ 白板机准备 → 自检 → 无界面 / 桌面两种启动 → systemd 自启 → 常见报错 → 彻底卸载。Ubuntu 22.04+ 步骤基本一致，通用教程见下文「Linux 部署教程」。

### 动画资源（阶段 2）

- 源视频：`assets/videos/{dujiao,baibu,yaguai}.mp4`，各 10 秒 / 24fps / 960×960 / H.264。
- 运行时用的不是视频解码，而是预抽帧：`scripts/extract_frames.sh` 以 2fps 抽出
  **每只 20 帧**（260×260，并把米白底抠成透明），放进 `assets/frames-<小妖>/`。
- 帧图由 `ui/src/frames.rs` 的 `include_bytes!` 在**编译期打进三个 exe**，
  所以 exe 单独拷走也能播放动画；缺帧会编译报错（宁可编译失败也不运行时黑屏）。
- 打包步骤除 exe/dll 外，还附带 `assets/videos/`、`assets/frames-*/`、
  `scripts/`、`README.md`，并用 `scripts/gen_resource_manifest.sh` 生成
  `dist/resource-manifest.txt`（每项含大小与 sha256，便于核对）。

## 功能一览

- **游客端**：三只小妖选聊（导览讲解 / 贴心答疑 / 夜班美食）；聊天页顶部固定一个
  **圆形头像台**（直径 152、1px 金线描边、不填底，圆外直接是页面米白），
  空闲时立绘轻微上下浮动、回复中在圆内按约 7fps 循环播放 20 帧动画、
  切换小妖有 0.45 秒淡入，缺资源时圆内显示名字首字（不崩溃、不白屏；
  `SANXIAOYAO_HIDE_ASSETS=1` 可复现）；消息区在头像台下方自己滚动，
  窗口变矮时头像台不会被挤走；快捷提问 chips、无匹配时推荐问题、「讲个故事」、
  「三小妖打卡线」一键路线卡；离线模式自动兜底。
  **界面收纳**：不再有通栏顶栏——顶部只有一团悬浮的圆形头像窗（名字 + 状态），
  中间消息流、底部**胶囊形**输入条；左上圆形「☰」打开**左侧**设置抽屉，
  里面只有三项：小妖、字体大小、退出；右上两个圆钮是全屏与退出。
  **没有历史列表**：侧栏、搜索、单条删除这些入口整个删掉了，聊天记录照样落本地库
  （`sanguai_visitor_db`），只是不在界面上展示；每次启动接着上一段会话继续聊。
  **上下文自动收起**：小妖答完一句后 2 分钟没有新问题，当前这页对话就归档到本地
  （`ctxarch:visitor:<会话>:<时间戳>`）并把当前页重置，之后提问不会再把旧对话喂给模型。
  **设置持久化**：当前小妖 / 字体大小 / 引导标记写在用户目录
  （Windows `%APPDATA%\SanXiaoYao\visitor.json`，绝不写 exe 同目录），临时文件 + rename 原子写；
  文件损坏、缺字段或类型不对时按字段回退默认，不会崩溃。
  **退出要密码**：点「退出」要输入**后台管理员密码**（后台配置项，默认演示值 `admin123`，
  可用环境变量 `SANGUAI_ADMIN_PASSWORD` 或后台改密），游客端不存任何明文；密码不对只提示、不关窗。
  **默认全屏**：启动即全屏（`NativeOptions` 的 `with_fullscreen(true)`），
  `F11` 切换全屏 / 窗口，`Esc` 先关抽屉、再退出全屏。
  **键盘**：`Ctrl+,` 开关设置抽屉，抽屉打开时 `Tab` 焦点锁在抽屉内循环。
  **首次启动**：没有任何配置和历史时直接弹出「先选一只小妖」引导，选完只出现一次。
- **商家端**：绑定本店后以本店知识答客；雇小妖注册（店名/类型/值班小妖/电话/老板五问，
  提交后自动绑定，问题生成占位答案）；问答管理增删改即时生效；本店今日咨询统计。
- **后台**：总览（服务状态、今日咨询量、Tailscale 地址备忘、Token 设置）、
  AI 配置（base_url / api_key / model + 测试连接，key 只存后台）、店铺列表、
  小妖周报十件事、今日咨询记录。
- **问答逻辑**：打分式关键词匹配（归一化 0–100，可配置信度阈值，默认 30）→ 过阈值才用
  那一条知识作答（`source=kb`，人设只负责语气，AI 开着也只许润色）→ 没命中时：AI 增强开着
  就交给 AI（`source=ai`，提示词不带知识库条目）、关着或失败就回固定兜底话术
  （`source=fallback`）。无关问题拿 0 分，不会被相近知识顶上来。

## 下载

正式分发包在 [GitHub Releases](https://github.com/monikalnbo/quzhou-daoyou/releases) 下载：解压后任选一端文件夹（visitor / merchant / server / support）拷走即可运行，exe 与同目录 dll 不可拆开。

## Linux 部署教程

**白板 Linux 能不能用：能。** 后台和控制层不依赖任何预装软件（不用装 Python、不用装运行时），解压就能跑；只有三个界面端需要图形桌面。以下以 Ubuntu / Debian 为例。

### 一键安装（推荐，curl 一条命令）

不想手动下载、解压、处理依赖，可以一行命令装好（脚本在仓库根目录 `install.sh`）：

```bash
curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash
```

- 自动识别 Ubuntu 22.04+ / Debian 12+（x86_64）、装系统依赖、取最新正式版；
- 默认**本机拉源码编译**：装 Rust → `git clone` → `cargo build --release`（约 10~40 分钟，需约 5GB 磁盘）；加 `--prebuilt` 改为**下载官方预编译包**（不装 Rust、不编译，约 3 分钟）；
- 装完自动跑发布包标准自检（`start.sh --check`，真起后台探活 `/healthz`），全过打印 `PKG-CHECK OK`；
- 装完就有 `sanguai` `sanguai-server` `sanguai-visitor` `sanguai-merchant` `sanguai-support` `sanguai-check` `sanguai-uninstall` 七条命令。

日常维护：

```bash
sanguai-check                    # 随时体检（只看现状，不改系统）
sudo sanguai-uninstall           # 卸载程序，聊天数据保留
sudo sanguai-uninstall --purge   # 连数据一起删
# 或者不依赖已装启动器，直接：
curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- --uninstall
```

不需要 root 时（没 sudo 的普通用户），装到自己家目录：

```bash
curl -fsSL https://raw.githubusercontent.com/monikalnbo/quzhou-daoyou/main/install.sh | bash -s -- \
  --prefix "$HOME/.sanxiaoyao" --bin-dir "$HOME/.local/bin"
```

小白版详细说明（每步做什么、成功长什么样、失败怎么办）见 **[README-一键安装.md](README-一键安装.md)**。

### 系统要求

- x86_64 架构；glibc ≥ 2.35，即 Ubuntu 22.04+ / Debian 12+（太老的系统自检会直接报 GLIBC 版本不够，升级系统即可，没有绕法）。
- 后台 + 控制层：无界面模式运行，**不需要桌面**，白板服务器版系统即可。
- 游客端 / 商家端 / 客服端：需要图形桌面会话（本机桌面或远程桌面均可）。

### 白板机先装两样（只有界面端需要）

```bash
sudo apt-get update
sudo apt-get install -y fonts-noto-cjk curl   # 中文字体（不装的话界面文字是方块）+ 自检要用的 curl
```

Ubuntu 桌面版自带中文字体，可跳过字体那一步；服务器版系统请务必装。

### 部署步骤

```bash
# 1. 到 Releases 下载 Linux 包并解压
tar -xzf SanXiaoYao-Linux-vX.Y.Z.tar.gz
cd SanXiaoYao-Linux

# 2. 自检：验共享库、控制层、真起一次后台探活，全过打印 PKG-CHECK OK
./start.sh --check

# 3. 启动（二选一）
./start.sh          # 后台（8642）+ 控制层（8650）一起起，无界面，Ctrl+C 退出
./start.sh server   # 只起后台
```

界面端在桌面上另开终端（或直接双击对应目录里的可执行文件）：

```bash
./start.sh visitor    # 游客端（景区公用机：全屏、无键盘、点选提问）
./start.sh merchant   # 商家端
./start.sh support    # 客服端
```

- 端口被占：`SANGUAI_PORT=8643 ./start.sh server`（控制层端口改 `SANGUAI_CONTROL_PORT`）。
- 别的机器要连这台后台，放行防火墙：`sudo ufw allow 8642/tcp`。

### 首次配置（后台界面，桌面上运行 `server/` 里的可执行文件）

1. **改管理员密码**：「管理员账号」页登录（默认账号 `admin`，密码 `admin123`），登录后立刻改掉。无桌面、纯无头部署时可用环境变量 `SANGUAI_ADMIN_PASSWORD` 指定密码。
2. **改应用 Token**：「总览」页的应用 Token 默认 `sanguai-demo`，正式使用请改成自己的；三端连接时填同一个 Token。
3. **配 AI（可选）**：「AI 兜底配置」打开 AI 增强，填任意 OpenAI 协议的接口地址 / Key / 模型名。不配也能用——本地知识库照常答，只是没有 AI 润色。
4. **客服账号**：客服端演示账号 `kefu / sanxiao123`，正式使用请在后台改掉。

### 多机部署

后台放一台机器，三端放其他机器：在各端的连接设置里把后台地址填成后台机的局域网 IP 或 Tailscale 100.x 地址（端口 8642）+ 同一个应用 Token。组网步骤见上文「Tailscale 组网步骤」。

### 数据在哪 / 怎么备份

- 店铺、问答、后台配置：`server/sanguai_db/`（后台目录下，随程序走）。
- 控制层配置：`control_layer/config.json`（含控制层 token，重启不丢）。
- 备份就拷这两处。注意：各端可执行文件与同目录的 `.so` 是一套，不可拆开单独拷贝。

### 开机自启（可选，systemd）

```ini
# /etc/systemd/system/sanxiaoyao.service
[Unit]
Description=三小妖上岗 后台+控制层
After=network.target

[Service]
WorkingDirectory=/opt/SanXiaoYao-Linux
ExecStart=/opt/SanXiaoYao-Linux/start.sh
Restart=on-failure
User=YOUR_USER

[Install]
WantedBy=multi-user.target
```

`sudo systemctl enable --now sanxiaoyao` 启用。

### 常见问题

- **自检报 GLIBC_x.xx not found**：系统太老，换 Ubuntu 22.04+ / Debian 12+。
- **界面文字是方块**：没装中文字体，装 `fonts-noto-cjk` 后重开界面端。
- **界面端双击没反应**：确认当前是图形桌面会话；纯 SSH 无桌面只能跑后台无界面模式。
- **控制层起不来**：不影响聊天，后台自带本地兜底回复；控制层只影响模型调用的路由 / 限流 / 统计。
- **端口被占退 3**：换端口（见上）或先停掉占用 8642 / 8650 的进程。

## 授权

本项目采用商业许可协议（全文见 [LICENSE](LICENSE)）：

- 个人非商业使用：免费
- 禁止修改、改编与再分发（未经授权）
- 商业使用：须事先取得书面授权并支付授权费，联系邮箱 2725854295@qq.com
