# 阶段 2 · 界面侧合并后复核报告

- 复核代码：`phase2/gui-polish` @ `4814325`，其父 `33abecd` 为合并后 HEAD（已含数据层 `ee7398f`）。
  `4814325` 只新增本目录（证据），未改任何源码，因此以下结论对 `33abecd` 同样成立。
- 复核时间：2026-12-02 18:36–18:52 UTC
- 本机环境：Xvfb `:98` 1280x860x24（本任务独占）、独立目录 `/root/p2repo2`；
  **本机未做任何 `cargo build --release`**，release 产物只来自 CI。

---

## 1. §8 七项逐条结论

| # | 条目 | 结论 | 依据 |
| - | ---- | ---- | ---- |
| 1 | 11 个主题目录 | 通过 | `domain/src/data_layer.rs` `topics()` 内 `id:` 恰 11 个（ticket/route/food/hours/shopping/stay/legend/family/weather/invoice/other）；接口聚合输出 `topics[]` 同为 11 项（见 `three-end-flow-output.txt` T2b/T9）。注意：主题是代码内常量目录，仓库根下**没有** 11 个主题文件夹，此前“11 个主题目录”若指物理目录则不成立，按“主题目录表”理解。 |
| 2 | 错误码 400/404/409/500 + 中文文案 | 通过（409 说明见 §5） | `domain/src/data_layer.rs:76` `http_status()`：InvalidInput→400、NotFound→404、Conflict→409、Io/Schema→500，`message` 为中文；实测 400「未知小妖：nope」「未知渠道：nope（只能是 visitor / shop）」、404「会话不存在：sess-nope」。 |
| 3 | 会话 id 展示 | 通过 | 接口返回 `session_id`（游客 `sess-1a2380b8a24-0001`，T3/T11）；界面 `ui/src/lib.rs` 渲染「会话 …尾号」。 |
| 4 | 今日统计按店铺 | 通过 | T6 全局 `total:2`；T7 `?shop_id=techang` → `total:2, shop_total:1, baibu:1`。 |
| 5 | 周报聚合 + 店铺 chips（未绑定显示「未绑定店铺」） | 通过 | T8 店铺维度 `total:1`；T9 全店铺 `shops:[null 1, techang 1]`；`ui/src/lib.rs:517` `unwrap_or_else(|| "未绑定店铺")`。 |
| 6 | 店铺发现走 `/api/shops` | 通过 | 商户端取列表即 `GET /api/shops`，T2c/T12 返回 techang、minsu 两店。 |
| 7 | `ConsultationQuery.limit` 默认 200、上限 5000 | 通过 | `sled_store.rs:19-20,475-478`：`QUERY_DEFAULT_LIMIT=200`、`QUERY_MAX_LIMIT=5000`，`unwrap_or(200).min(5000)`；`domain/src/data_layer.rs:281` 注释一致。T14 未带 limit 返回 2 条（库内仅 2 条）。注：`SessionQuery` 是另一套默认 100/上限 1000，不属于本项。 |

源码未因复核而修改（七项均通过，无需就地修复）。

## 2. 三端流程原始输出

完整原文见同目录 `three-end-flow-output.txt`（由 `/root/p2repo2/tools/flow.sh` 对
`http://127.0.0.1:8642` 实跑，服务端为合并后代码编译的 `sanguai-server --headless`，全新 sled 库）。
要点：

- T0/T0b：无 `X-App-Token` → `HTTP/1.1 401 Unauthorized` + 正文 `invalid X-App-Token`（ping 与 stats 皆是）。
- T1：`X-App-Token: sanguai-demo` → `HTTP/1.1 200 OK` `{"ok":true,"service":"sanguai-server"}`。
- T2→T3→T4：初始 `total:0` → 游客提问（dujiao）→ `total:1`，`dujiao:1`。
- T5：商户端店铺提问（techang/baibu，`session_id:null` 走 ask_shop 路径，与商户端 App 一致）。
- T6/T7：全局 `total:2`；店铺维度 `shop_total:1`。
- T8/T9：商户周报 techang `total:1`；全部店铺 `total:2, sessions:1, devices:1, shops[null 1 / techang 1]`。
- T10–T14：存储 `logs:2 sessions:1 devices:1 shop_identities:2`；会话列表含 `sess-1a2380b8a24-0001`；
  400/404 如实返回；`logs/query` 返回 2 条。

### 切换小妖时名称/身份/头像同步变化

由 `03-after-switch.png` 实拍佐证：`switch@7:baibu` 后卡片高亮、名字「白布小妖」、身份「上场中…」、
立绘换为白布小妖一帧同屏一致；`visitor-03-after-switch.log` 记录三只帧均 20/20 加载。

## 3. 四张头像台截图（合并后代码实拍，未复用旧帧）

| 绝对路径 | 内容 | 角标文字 |
| --- | --- | --- |
| `/root/p2repo2/shots/01-idle.png` | 待机 | `动画 20 帧 · 待机` |
| `/root/p2repo2/shots/02-replying.png` | 回复中（busy 保持） | `动画 20 帧 · 播放中` |
| `/root/p2repo2/shots/03-after-switch.png` | 切换到白布小妖之后 | `动画 20 帧 · 播放中` |
| `/root/p2repo2/shots/04-missing-assets.png` | 资源缺失降级 | `静态立绘` |

各图对应的运行命令、截取时刻、状态行见同目录 `README.md`；同目录另有
`01-idle.png`…`04-missing-assets.png` 与四份运行日志。四张均在窗口出现后 ≥9 秒抓取
（更早 Xvfb 尚未呈现 GL 帧，会得到空图），抓前做一次无声指针移动推动呈现。

## 4. GitHub Actions

- 触发：推送 `4814325` 后 GitHub **没有为这次 push 生成 run**（同分支此前 push 均正常，
  `gh run list` 只到 `46935158768`；远端 `git ls-remote` 已确认 `4814325` 在分支上）。
  因此用同 HEAD 手动触发：`gh workflow run build-windows.yml --ref phase2/gui-polish`。
- **run 编号：46943844100**，链接 <https://github.com/monikalnbo/quzhou-daoyou/actions/runs/46943844100>
  （event=workflow_dispatch，head `4814325`，结论 **success**，耗时约 2m38s，2026-12-02T18:46:33Z → 18:49:11Z）。
- artifact：**`SanXiaoYao-Windows`**，**98,413,010 字节**（API `size_in_bytes`），未过期。
  下载解压后目录 122,222,947 字节 / 74 个文件：3 个 exe、4 个 dll、3 个 mp4、60 帧 png、README、资源清单、2 个脚本。

### artifact 内顶层文件与字节数

| 文件 | 字节 |
| --- | --- |
| sanguai-visitor.exe | 29,956,608 |
| sanguai-server.exe | 30,114,816 |
| sanguai-merchant.exe | 29,970,432 |
| sanguai_domain.dll | 2,006,528 |
| sanguai_application.dll | 110,080 |
| sanguai_infrastructure.dll | 9,264,640 |
| std-3b7b0a042028dca8.dll | 786,432 |
| README.md | 11,626 |
| resource-manifest.txt | 11,470 |
| assets/videos/{dujiao,baibu,yaguai}.mp4 | 3 个 |
| assets/frames-{dujiao,baibu,yaguai}/f01..f20.png | 60 个 |
| scripts/{extract_frames.sh,gen_resource_manifest.sh} | 2 个 |

三个 exe 与三层库 dll + 工具链 std dll 同目录，符合分发形态。

### artifact 内 mp4 与仓库源文件 sha256 对比（全部一致）

| 文件 | artifact 内 | 仓库源 | 一致 |
| --- | --- | --- | --- |
| dujiao.mp4 | `581b809ac13e75f6cf6cdfb32644286b671ad5ab91dfb03e328ae620394314e9` | 同值 | ✅ |
| baibu.mp4 | `69a3926434f80c01203f6b6a32c9d9838526069e12ff56cfd3969cedaba2b873` | 同值 | ✅ |
| yaguai.mp4 | `24972e34556f1699c130add6f2e7005fe3533562286c189265285630c112c7c1` | 同值 | ✅ |

## 5. 据实说明（未做/受限项，不含糊）

1. **409 无法从 `/api/chat` 触发**。错误映射代码确实把 Conflict 映射为 409，`touch()`
   在会话已关闭时返回「会话已关闭：{id}」；但 `/api/chat` 的 `start_or_resume` 在设备
   已有会话已关闭时会**新建**会话，不会走 `touch`，所以通过对外 API 只能观察到 400/404，
   409 目前只在库层路径上可达。这是设计现状，不是本轮引入的缺陷；未擅自改动。
   实测 `DELETE /api/sessions/:id` 幂等，重复删除仍 200。
2. 商户端店铺提问 `session_id` 为 `null`：走 `ask_shop` 非会话路径，与商户端 App 行为一致，非缺陷。
3. 界面 `chat_panel` 在消息区之后无条件渲染 `last_meta`（会话 id / 主题）行，待机时也显示最近一次
   元信息，属现有渲染位置，不影响数据正确性；本轮未改界面代码。
4. 主题是代码内常量目录（`topics()`），仓库根下没有 11 个物理主题文件夹；见 §1 第 1 行。
5. 本次 push 未自动触发 Actions，改用 workflow_dispatch，run 与 HEAD 一一对应（见 §4）。

## 6. df -h / 前后

构建前（debug，仅用于截图；**非 release**）：

```
Filesystem      Size  Used Avail Use% Mounted on
/dev/vda1        40G   29G   12G  71% /
```

拍完立刻 `rm -rf target` 后：

```
Filesystem      Size  Used Avail Use% Mounted on
/dev/vda1        40G   27G   14G  67% /
```

全程可用空间未低于 5G（最低 12G）。

## 7. 回滚命令

```bash
# 回滚本次证据提交（只删证据目录，源码不动）
git revert --no-edit 4814325

# 把分支整体退回合并点之前的数据层提交（界面合并前状态）
git checkout phase2/gui-polish
git reset --hard ee7398f

# 只回滚界面侧改动、保留数据层
git checkout ee7398f -- ui/ visitor/ merchant/ application/src/lib.rs infrastructure/src/http_server.rs
```

## 8. 文件

- `three-end-flow-output.txt`：三端流程 curl 原始输出（含响应头）
- `02-stats-before.json` … `13-sessions.json`：各步接口原文
- `01-idle.png` / `02-replying.png` / `03-after-switch.png` / `04-missing-assets.png`：四张实拍
- `visitor-01-idle.log` … `visitor-04-missing-assets.log`：四张截图对应的运行日志
- `README.md`：截图与运行命令对照表、抓屏方法
