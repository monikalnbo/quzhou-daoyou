# 阶段 2 GUI 取证保全报告（不是新开发）

- 取证时间（UTC）：2026-12-02T19:50Z 前后（本机 2026-12-03 03:50 +0800）
- 仓库：`monikalnbo/quzhou-daoyou`（private）
- 被保全对象：`33abecd`（rust gui 轮次成果）及其四张截图、三份文档、artifact 清单
- 本分支 `phase2/gui-evidence-preserve` **只追加证据文件**，父提交就是 `33abecd`。
  未改动任何源码、未重跑 Actions、未重拍截图、未 force push、未改任何既有远端分支。

## 0. 结论先行

**即使不建任何新分支、远端保持现状，这轮 GUI 成果也能 100% 完整拿回来。**

`33abecd` 仍然是 `phase2/gui-polish`（现指向 `8c215ba`）和 `phase2/gui-polish-docs`（`a358693`）、
`phase2/integration-r2`（`acad2b5`）的祖先，GitHub 上对象本身仍可取回；四张截图与三份文档在该提交里
的 blob 与当前远端分支末端逐字节相同；artifact `SanXiaoYao-Windows` 仍可下载，且本次实测下载
98,413,008 字节、sha256 与 GitHub 记录的 digest 完全一致。

## 1. GitHub API 原始核查

### 1.1 `GET /repos/monikalnbo/quzhou-daoyou/commits/33abecd` → HTTP 200

```
sha      33abecd9e3cbb91faa426298352ccccb0e20bbbc
author   monikalnbo <monikalnbo@users.noreply.github.com>  2026-12-02T17:57:28Z
message  收口：末端 run 46934879314 产物清单留档与报告定稿
parents  550650bdfa2b264f1667fc2ff3490900de57c090
stats    +89 -8, 3 files
         evidence/joint-actions/RUNS.md (modified)
         ...（完整 JSON 见 raw/commit-33abecd.json）
```

### 1.2 `GET /repos/.../actions/runs/46935158768` → 仍存在，成功

```
id             46935158768
name           Build Windows
head_branch    phase2/gui-polish
head_sha       33abecd9e3cbb91faa426298352ccccb0e20bbbc
event          push
status         completed
conclusion     success
created_at     2026-12-02T17:57:32Z
updated_at     2026-12-02T17:59:51Z
actor          monikalnbo
```

### 1.3 `GET /repos/.../actions/runs/46935158768/artifacts` → artifact 仍可下载

```
total_count 1
name             SanXiaoYao-Windows
size_in_bytes    98413008
expired          false
digest           sha256:9f99f5c7b9c986cdefc6f1989444b84640951f089b66a847b7c428c018f74678
created_at       2026-12-02T17:59:47Z
expires_at       2027-03-02T17:57:33Z
workflow_run     head_branch=phase2/gui-polish head_sha=33abecd9e3...
```

本次实际下载（`/tmp/artifact-dl/SanXiaoYao-Windows.zip`）：
`size=98,413,008`，`sha256=9f99f5c7b9c986cdefc6f1989444b84640951f089b66a847b7c428c018f74678`，
与 GitHub digest **一致**，证明可以完整取回。

> 说明：`RUNS.md` / `REPORT.md` 里写的是 98,413,010 B，那是 run 46934879314（head `550650b`）的产物；
> 本 run（`33abecd`）的产物是 98,413,008 B。两者只差 evidence 文档，代码与资源相同。

### 1.4 远端 `phase2/gui-polish` 当前指向

```
GET /repos/.../git/ref/heads/phase2/gui-polish
refs/heads/phase2/gui-polish -> 8c215ba5baae1a9bd11025487c9e78a9808d864f (commit)
```

`git ls-remote`（只读）同一结果：

```
afd9456b98ec28fd5d3d78c604198cfa9cfefd75  refs/heads/main
8c215ba5baae1a9bd11025487c9e78a9808d864f  refs/heads/phase2/gui-polish
a3586939d7eda4dccdc3d5d9e47b9a264289d3b9  refs/heads/phase2/gui-polish-docs
acad2b5c7ee94a0489a3ea6409f71091a3b4efc9  refs/heads/phase2/integration-r2
```

### 1.5 `8c215ba` 是谁、什么时候、什么信息

```
sha       8c215ba5baae1a9bd11025487c9e78a9808d864f
author    monikalnbo <monikalnbo@users.noreply.github.com>  2026-12-02T18:54:53Z
message   证据：02/03 重拍去掉悬停残留，同步日志与说明
parents   f6455fb867fe8bce7bd11ddf52ac9cdb9dcb2e9d
files     evidence/phase2-gui-merged/02-replying.png (modified)
          evidence/phase2-gui-merged/03-after-switch.png (modified)
          evidence/phase2-gui-merged/README.md (modified)
```

**它不是回退。** `compare/33abecd...8c215ba` 返回 `status=ahead, ahead_by=3, behind_by=0`：

```
4814325 2026-12-02T18:39:54Z 证据：合并后 33abecd 界面侧复核（四张实拍 + 三端流程原始输出）
f6455fb 2026-12-02T18:52:59Z 证据：合并后界面侧复核报告（跑通项、Actions run 46943844100、回滚与 df 记录）
8c215ba 2026-12-02T18:54:53Z 证据：02/03 重拍去掉悬停残留，同步日志与说明
```

`git diff --stat 33abecd 8c215ba` 只有 `evidence/phase2-gui-merged/*` 新增（21 个文件，+279 行），
**没有删除或改写 `33abecd` 的任何内容**。

> “外部强制回退到 1c56774”在本任务可查范围内**无法证实**。第三方 `/events` 返回空
> （private repo 不公开事件），仓库是 free + private，`/rulesets` 403 无审计能力。
> 能确认的是：远程 `phase2/gui-polish` 现在是 `1c56774` 的**后代**（`compare/1c56774...8c215ba`
> 返回 `ahead_by=23, behind_by=0`），本机所有克隆的远端 ref reflog 也只有快进记录，
> 没有任何非快进/回退痕迹。相关结论按“无法确认”记录，不臆测。

### 1.6 其它相关 run

| run | 分支 | head | 结论 | 说明 |
| --- | --- | --- | --- | --- |
| 46935158768 | phase2/gui-polish | 33abecd | success | 本次取证对象 |
| 46934879314 | phase2/gui-polish | 550650b | success | `33abecd` 报告里引用的“末端 run” |
| 46948202130 | phase2/gui-polish | 8c215ba | success | 当前远端分支末端 run |
| 46949096128 | phase2/gui-polish-docs | a358693 | success | docs 分支 |
| 46955484592 | phase2/integration-r2 | acad2b5 | **in_progress**（取证时） | 未终止、未删除，保持原样 |

## 2. 本机仍保留 `33abecd` 的克隆目录

逐个 `git cat-file -t 33abecd` 复核，结果为 `commit` 的目录：

| 绝对路径 | HEAD | 含 33abecd 的本地/远端分支 | 备注 |
| --- | --- | --- | --- |
| `/root/p2repo` | `phase2/gui-polish` @ `a358693`（= docs，领先 origin/gui-polish 21） | `phase2/gui-polish`, `phase2/gui-polish-docs`, `remotes/origin/phase2/db-merged-verify` | origin 指向本机 `.../repo`；工作区干净；reflog 完整记录 `33abecd` 提交 |
| `/root/p2repo2/repo` | `phase2/gui-polish` @ `8c215ba` | `phase2/gui-polish`, `origin/phase2/gui-polish` | origin 为 GitHub；完整克隆，git 对象里保留 `33abecd` |
| `.../person-main-.../repo` | `phase2/db-layer` @ `ee12733`（工作区 68 个改动，未提交） | 旧分支 `phase2/gui-polish` @ `1c56774`；`origin/phase2/gui-polish` @ `33abecd` | 注意：本地分支 `phase2/gui-polish` 落后，但对象仍在 |
| `.../person-main-.../merged-verify-clone` | `phase2/db-merged-verify` @ `d4a9a76` | `phase2/db-merged-verify`, `origin/phase2/gui-polish` | 曾 `reset --hard 33abecd`，对象完整 |

不含 `33abecd` 的目录（`MISSING`）：`/root/work/qzhou`、`/root/work/db-phase2`、
`.../integration-r2`（空/未完成克隆）。

关键事实：`/root/p2repo` 是 2026-12-03 02:05Z 之前从 GitHub 克隆的完整仓库，之后只做本地提交，
**其 git 对象库里 `33abecd` 及其整条证据链都在，且该目录是本地独立仓库，不依赖远端存活**。
即使 GitHub 上的对象被 GC，这个目录也能 `git clone` 出全部内容。

此外，本次新建的独立克隆 `.../evidence-preserve-repo` 也验证了：
`git fetch origin 33abecd9e3cb...`（按 SHA 直接取）成功，说明 GitHub 侧仍允许按对象取回。

## 3. 四张截图 + 三份文档（路径 / 大小 / sha256）

内容取自 `33abecd` 的 git blob（与工作区逐字节一致）：

| 文件 | 字节 | sha256 |
| --- | ---: | --- |
| `evidence/phase2-gui/01-idle.png` | 132,245 | `0be3b64bad5749a59b8c390be548ff44de9a7a5c4d9a3dd60e530f73483b4ca9` |
| `evidence/phase2-gui/02-replying.png` | 155,268 | `7845ac1d7694500b3c3f07b3ada7498ecf51f1cae17e9027c138ed7b7c7f8d01` |
| `evidence/phase2-gui/03-after-switch.png` | 125,977 | `7dd851a6a41b08cc8d6fa02fd7b513f9161911040e5ff3770d26bbb642c97c9c` |
| `evidence/phase2-gui/04-missing-assets.png` | 115,568 | `d7fd5be7de50eb47ccdf3be8acd909d13d12fa4b713f026bfd165407d517b2bf` |
| `evidence/phase2-gui/REPORT.md` | 7,264 | `3b90dc829e930b6bf613ad949cc4bcef444437c9641dcd0b958820145b19d3c8` |
| `evidence/joint-actions/RUNS.md` | 3,150 | `30fd6d6d378a2511b500188882bb4ae432151c35e697dcb6709bf9e5cf846e7b` |
| `evidence/joint-actions/artifact-listing-final.txt` | 5,973 | `bb80fa0e90ef1d9d4501257e07062cfa9bfeac270a2b077069d466f7af9f1283` |
| `evidence/joint-actions/artifact-listing-550650b.txt` | 5,735 | `449c7b42441b402e7dfbcf17fd9f072f40332c9c5ce8169877eea09402377d57` |
| `evidence/phase2-gui/DISK.md` | 703 | `f83e3d6627529f8162a4db688a0c3e931c72d4baf4ade159c01a3ec952f3f4af` |

本机实体文件（同一内容的落地副本）：

| 路径 | 字节 | sha256 |
| --- | ---: | --- |
| `/root/p2repo/evidence/phase2-gui/01-idle.png` | 132,245 | `0be3b64b…b4ca9` |
| `/root/p2repo/evidence/phase2-gui/02-replying.png` | 155,268 | `7845ac1d…f8d01` |
| `/root/p2repo/evidence/phase2-gui/03-after-switch.png` | 125,977 | `7dd851a6…c97c9c` |
| `/root/p2repo/evidence/phase2-gui/04-missing-assets.png` | 115,568 | `d7fd5be7…7b2bf` |
| `/root/p2repo/evidence/phase2-gui/REPORT.md` | 7,264 | `3b90dc82…9d3c8` |
| `/root/p2repo/evidence/joint-actions/RUNS.md` | 3,150 | `30fd6d6d…46e7b` |
| `/root/p2repo/evidence/joint-actions/artifact-listing-*.txt` | 10 个文件 | 见 `artifact-listing-550650b.txt` 等 |

`/root/p2repo2/repo` 与 `.../merged-verify-clone` 下的同名文件 sha256 与上表完全一致。

“artifact 清单文件”共 10 份（`artifact-listing-{1c47c01,550650b,638bf84,75f7371,8d5e1c7,ba22dea,eff1acc,f10e910,ffac7c5,final}.txt`），
每个克隆都有全套。

## 4. 本次 push 的证物 ref

- ref：`refs/heads/phase2/gui-evidence-preserve`
- 分支从 `33abecd` 切出，**父提交 = 33abecd**，本分支只在 `evidence/preserve-20261203/` 下新增文件。
- 内容：本报告、`sha256-manifest.txt`、`raw/*.json`（GitHub API 原始返回）、`all-runs.tsv`。

## 5. 直接回答：不建新分支，成果还能不能完整拿回来？

**能，完整能。**

1. **提交对象**：`33abecd` 在 GitHub 上仍可取回（API 200；`git fetch origin 33abecd…` 成功）。
   它还是 `phase2/gui-polish`（@`8c215ba`）、`phase2/gui-polish-docs`（@`a358693`）、
   `phase2/integration-r2`（@`acad2b5`）三个**现存远端分支**的祖先，
   所以哪怕未来有 GC，只要这三个分支还在，对象就不可回收。
2. **截图与文档**：四张 PNG、`REPORT.md`、`RUNS.md`、10 份 artifact 清单都在 `33abecd` 树里，
   并且与当前远端分支末端的 blob **逐字节相同**（见 1.5 与第 3 节），可从任一现存分支 `git show` 取回。
3. **构建产物**：artifact `SanXiaoYao-Windows` 未过期（`expires_at 2027-03-02`），
   本次实测下载 98,413,008 字节、sha256 与 GitHub digest 一致；过期后仍可用本机克隆 + 同一 workflow
   在 `33abecd` 上重建（但本次未重跑）。
4. **本机副本**：`/root/p2repo`、`/root/p2repo2/repo`、`.../repo`、`.../merged-verify-clone`
   四个独立克隆各有一份完整对象与工作区文件，即使 GitHub 全挂也能取回。

**唯一潜在丢失点（目前未丢）**：如果三个祖先分支将来都被删除并被 force push 到不含 `33abecd` 的历史，
同时本机克隆全部损毁，且 artifact 过期，则 `33abecd` 只能靠 GitHub 的 dangling-object 短期残留——
而私有仓库 free 计划没有长期对象保留承诺。本次新建的 `phase2/gui-evidence-preserve`
就是为这个极小概率兜底；但**它不是“拿回成果”的必要条件**。

## 6. 严格遵守

- 未 force push；未改 `phase2/gui-polish` / `phase2/gui-polish-docs` / `phase2/db-merged-verify` / `main`。
- 只新建并推了 `phase2/gui-evidence-preserve`。
- 未删除任何远端分支或 Actions run。
- 未编译、未重跑 Actions、未重拍截图、未改任何源码。
- 动手前 `df -h /`：`/dev/vda1 40G 25G used 16G avail 61%`；收尾再报一次。
