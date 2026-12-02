# 第 2 阶段 · 契约对齐 + 三小妖播放证据（补交）

分支：`phase2/gui-polish`；基线：`main` 的 `afd9456`；本地目录 `/root/work/gui-phase2`（独立克隆，未碰共享工作树）。

## 1. 核真结果（上一轮声称的交付）

| 项 | 状态 | 实际 |
| --- | --- | --- |
| 分支 `phase2/gui-polish` | 已确认存在 | 远端 `a7d57a1` |
| `be41bd1` | 已确认在远端历史 | `git merge-base --is-ancestor` 通过 |
| `398e81b` | 已确认在远端历史 | 同上 |
| `a7d57a1` | 已确认在远端历史 | 同上 |
| `evidence/*.png` | 已确认存在、非 0、可打开 | 5 张 1280×860 + 1 张 750×250 帧条 |
| `evidence/mp4-probe.txt` | 已确认 | 三只 960×960/24fps/240 帧/10s |
| `evidence/build-release.log` | 已确认 | EXIT=0，9.28s |
| `evidence/resource-manifest.txt` | 已确认 | 76 行 |

## 2. 数据层契约对齐（按 `docs/phase2-db-contract.md`，commit `ee12733`）

数据层分支已合并进本地 `phase2/gui-polish`（merge commit `9953f99`），仅**读取**其类型，未改 domain/application/infrastructure 任何文件。

| 契约条目 | ui/ 侧实现 | 调用侧接入 |
| --- | --- | --- |
| §3 `StoreError { code, message }`、`StoreErrorCode` 五值、HTTP 400/404/409/500 | `StoreFailure::new/http_status/human/show` | 供各页错误条使用 |
| §3 `http_status` 映射 | `StoreFailure::http_status` 与契约表逐项一致 | — |
| §4.3 主题表 11 项（顺序即展示顺序） | `topic_catalog()` / `topic_label()` | — |
| §4.3 `TopicStat { topic, label, keywords, asked, heat }`、`WeeklyAggregate` | `weekly_report_card()`（heat 0–1 像素条，空数据显式提示） | — |
| §4.5 `StatsToday { total, by_monster, shop_total: Option<u64> }` | `stats_today_card()`（`shop_total=None` 不再当 0，显示总量并注明） | merchant `view_stats` 改用共享组件 |
| `MonsterCount { monster, count }` | `monster_label()` / `monster_counts_line()` | — |
| `ChatResponse.topic`（主题 id）/ `session_id` | `reply_meta_line()` + `ChatState.last_meta` | visitor `poll`、merchant `poll` 写入 |

## 3. 三小妖真实播放与降级截图（Xvfb :99，1280×860，构建产物实跑）

| 截图 | 内容 |
| --- | --- |
| `/root/work/gui-phase2/evidence/07-dujiao-playing.png` | 独角小妖播放中（徽标“动画 20 帧 · 播放中”，状态“上场中…”，话题“其他/会话尾号”） |
| `/root/work/gui-phase2/evidence/08-switch-to-baibu.png` | 独角 → 白布 切换瞬间（0.45s 淡入内，卡片高亮移位） |
| `/root/work/gui-phase2/evidence/09-baibu-playing.png` | 白布小妖播放中 |
| `/root/work/gui-phase2/evidence/10-yaguai-playing.png` | 鸭小妖播放中 |
| `/root/work/gui-phase2/evidence/11-missing-assets-fallback.png` | 资源全缺时降级：占位圆盘 + 名字首字“独”，徽标“静态立绘”，不崩溃 |

降级由 `SANXIAOYAO_HIDE_ASSETS=1` 触发（`Assets::load` 提前返回空集合，走既有降级路径），日志见 `evidence/missing-assets.log`；三只加载日志见 `evidence/three-monsters-load.log`。

## 4. 构建

`flock /root/.build.lock cargo build --release --workspace` → `Finished release profile in 36.03s`，EXIT=0，0 warning（原始输出 `evidence/build-release2.log`），构建后已 `rm -rf target`。

## 5. 回滚

```bash
# 回到本轮之前的已验证交付（保留 a7d57a1 的三段成果）
git checkout phase2/gui-polish && git reset --hard a7d57a1
# 或只撤销契约对齐这一提交
git revert --no-edit <本提交>
```

## 6. 需要数据层补充的接口

暂无。契约里的字段（topic/session_id/shop_total/by_monster）已够本轮界面使用；若后续要做“按主题筛选历史”，需要 `ConsultationRepository::query` 已具备的 `topic` 参数经 HTTP 透出（`query_logs` 已支持，无需新增）。
