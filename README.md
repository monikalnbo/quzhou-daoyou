# 三小妖上岗 · 独立桌面版

网易智企帝王蟹黑客松（衢州站）参赛作品《三小妖上岗》的**独立产品原型**：
让《聊斋志异》里的衢州三小妖（独角小妖、白布小妖、鸭小妖）上岗当客服——
游客侧是三小妖导览客服，商家侧是文旅商家「雇小妖当店员」。

这是一个**原生桌面应用**，不依赖浏览器、不依赖服务器，双击 exe 即可运行。

## 技术选型

| 层 | 选型 |
| --- | --- |
| GUI | Rust + eframe/egui 0.29（原生渲染，非网页套壳） |
| 数据库 | sled 嵌入式 NoSQL（知识库、聊天记录、商家配置、设置全存本地） |
| AI 接入 | OpenAI 兼容协议（`/chat/completions`），可接官方 / 中转 / 自建网关 |
| 打包 | 单个可执行文件：字体（Noto Sans CJK SC）、知识库、角色图、动画帧全部内嵌 |

运行时会在 exe 同目录自动生成 `sanguai_db/` 文件夹存放数据，删掉它即恢复出厂状态。

## 功能

- **游客端**：选一只小妖聊天（导览讲解 / 贴心答疑 / 夜班美食），顶部头像会呼吸浮动、
  回复时播放小妖的动作动画；快捷提问、「讲个故事」、「三小妖打卡线」一键生成路线卡。
- **商家端**：样板商家（特产铺、民宿）的小妖店员客服；后台新雇的店也会出现在这里。
- **商家后台**：雇小妖申请表（提交生成「上岗证」，店铺与问题自动入库）、
  《游客最想知道的十件事》周报、今日咨询统计。
- **设置**：OpenAI 协议配置（base_url / api_key / model）+ 测试连接。

### 聊天与 AI 增强逻辑

1. 先用关键词匹配**本地知识库**（衢州文旅问答 29 条 + 传说故事卡 6 张 + 商家问答）。
2. 开启「AI 增强」且填了 API Key 时：把命中的前 3 条知识作为上下文 + 小妖人设
   system prompt 调 `{base_url}/chat/completions`，回答标注「AI增强」，
   并要求模型简短作答（不超过 80 字、只说要点）。
3. 调用失败 / 超时自动回退到本地知识库答案（带人设语气），标注「本地知识库」。
4. 没命中知识库时，小妖用人设口吻兜底并推荐 3 个可问的问题，**绝不编造**。

## 本地构建

需要 stable Rust（rustup 安装即可）：

```bash
cargo build --release
# 产物：target/release/sanxiaoyao（Windows 上为 sanxiaoyao.exe）
./target/release/sanxiaoyao
```

Linux 下运行需要图形环境（X11/Wayland 均可）。

## 在 GitHub 上编译 Windows exe

本仓库带了 GitHub Actions 工作流（`.github/workflows/build-windows.yml`）：

1. 把整个项目推到 GitHub 仓库。
2. 每次 `push` 会自动触发构建；也可以在仓库的 **Actions** 页手动
   点 **Build Windows → Run workflow**。
3. 构建完成后，在该次运行页面底部 **Artifacts** 处下载
   **`SanXiaoYao-Windows`**，里面就是 `sanxiaoyao.exe`。
4. exe 拷到任何 Windows 电脑上双击即可运行，无需安装、无需联网
   （AI 增强功能需要联网 + 自备 API Key）。

## OpenAI 协议配置说明

打开应用 →「设置」页：

| 字段 | 说明 | 示例 |
| --- | --- | --- |
| 接口地址 base_url | 兼容 OpenAI 协议的服务根地址 | `https://api.openai.com/v1` |
| API Key | 你的密钥，只存在本机数据库里 | `sk-...` |
| 模型 model | 模型名 | `gpt-4o-mini` |
| AI 增强 | 开关。关 = 纯本地知识库模式 | — |

填好后点「测试连接」验证，再点「保存设置」。配置保存在本机 sled 数据库中，
不会上传到任何地方（除了调用你填写的接口本身）。

## 目录结构

```
rust-app/
├── Cargo.toml
├── README.md
├── .github/workflows/build-windows.yml   # GitHub 编译 Windows exe
├── assets/
│   ├── kb.json          # 知识库种子（首次启动写入 sled）
│   ├── font.otf         # 内嵌中文字体 Noto Sans CJK SC
│   ├── dujiao.png / baibu.png / yaguai.png / group.png
│   └── frames-<monster>/  # 回复中播放的动画帧（从动画视频抽取）
└── src/
    ├── main.rs          # 界面、聊天逻辑、存储、AI 调用
    └── frames.rs        # 动画帧内嵌清单
```

## 说明

- 商家端两个样板商家为演示数据（虚构），价格均为样板价。
- 票价、开放时间等信息以景区官方公告为准，知识库不报死数。
