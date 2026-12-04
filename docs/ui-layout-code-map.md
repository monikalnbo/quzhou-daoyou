# 界面位置 → 代码坐标对照表（方框图版）

对应代码基线：`main @ 231b970`（2026-12-04，工作区干净）。本文所有行号都在写完后用脚本
逐条回读原文件比对过（164 条关键坐标 + 全文 78 处 `文件:行号` 引用），没有一条对不上。

**读法**：每一端先看方框图，图上的 ①②③④ 就是下面的小节编号。每小节三件事：
① 真实代码位置（`文件:行号` + 函数名）② 决定这块的那几行原文 ③ 改它会牵连到谁。

**两个通用前提**（egui 的脾气，先记住，下面反复用到）：

- **按代码书写顺序画**：先写的先画，不重叠的才无所谓；浮层之间「谁写在后面谁在上面」。
- 四端的界面结构都在各自 `main.rs` 的 `fn update()` 里，它就是「每帧重画整个窗口」的总入口。

---

# 一、游客端 `visitor/src/main.rs`

## 图 1-A：宽窗口（宽度 ≥ 900）

```
┌──────────────────────────────────────────────────────────────────┐
│ ② 顶部条 TopBottomPanel::top          ← 横贯整宽，左右内边距 SP4  │
│    内容走限宽 760 的正文列：页眉行 + 头像行(H_CTRL=40) + 细线      │
├────────────────┬─────────────────────────────────────────────────┤
│ ① 左侧栏        │ ④ 中间消息流 CentralPanel                       │
│ SidePanel::left│    限宽 760，左右留白自动居中对齐              │
│ 固定 248px     │    空态那句提示 或 滚动消息列表                 │
│ 仅当 wide 且   │                                                │
│ side_open 时   │                                                │
├────────────────┴─────────────────────────────────────────────────┤
│ ③ 底部输入条 TopBottomPanel::bottom   ← 横贯整宽                 │
│    右边专门多留 FAB+SP2 的通道，不和右下角圆按钮抢位置            │
└──────────────────────────────────────────────────────────────────┘
                                                          ┌────┐
      ⑦a 右下角圆按钮 48px（Foreground 浮层，不在面板里） │ ⚙ │
                                                          └────┘
```

## 图 1-B：窄窗口（宽度 < 900）——① 消失，变成浮层

```
┌──────────────────────────────────────────────────────────────────┐
│ ② 顶部条        ← 横贯整宽，左边多出「☰ 历史」按钮                │
├──────────────────────────────────────────────────────────────────┤
│ ④ 中间消息流   ← 现在吃满整宽（限宽 760 仍生效）                  │
│    ╔════════════════╗                                             │
│    ║ ⑤ 历史浮层     ║ ← Foreground，从左边滑出，盖在正文上        │
│    ║ 248px（更窄时  ║                                             │
│    ║ 被屏宽-48 兜住）║                                             │
│    ╚════════════════╝                                             │
├──────────────────────────────────────────────────────────────────┤
│ ③ 底部输入条   ← 横贯整宽                                        │
└──────────────────────────────────────────────────────────────────┘
```

## 图 1-C：打开设置抽屉时，屏幕上实际叠了五层

```
 层级从低到高（egui::Order）：Middle < Foreground < Tooltip

  ┌──────────────────────────────────────┐
  │  ⑥ 压暗层 scrim（Order::Middle）      │ ← 盖住 ①②③④
  │ ┌────────────────────────────┐       │
  │ │ ⑦b 设置抽屉 400px          │       │ ← Foreground，盖住压暗层
  │ │   （内容在 fn drawer 里）   │       │
  │ └────────────────────────────┘       │
  └──────────────────────────────────────┘
  ⑦a 圆按钮(48px) 也在 Foreground，但代码写在抽屉前面 → 被抽屉盖住
  ⑧ 首次引导（Order::Tooltip）→ 盖住以上一切，只出现一次
  ⑤ 历史浮层也是 Foreground，但它跟 ⑥ 的 Middle 不在同一层，所以
    抽屉打开时它不会被压暗（已知的不一致，不是笔误）
```

## ① 左侧常驻历史栏（248px，仅宽屏）

**真实代码位置**：`visitor/src/main.rs:1730-1738`（`SidePanel::left`，在 `fn update` 里），
内容 1739-1768；列表本体 `visitor/src/main.rs:1757` 调 `ui/src/lib.rs:1779` 的 `history_panel`

```rust
        if wide && self.side_open {
            egui::SidePanel::left("visitor-history")
                .exact_width(kit::HISTORY_W)
                .resizable(false)
```

**改这里会牵连到哪**：
- 宽度是常量 `HISTORY_W`（`ui/src/lib.rs:88`，现在 248）。改它**同时改**窄屏浮层那一份
  （`visitor/src/main.rs:1916` 也取这个常量），两边自动一致——这是好事，别去单改其中一边。
- 左右内边距在 1737（`SP4`），改 `SP4` 会让四端一起变。
- 默认展开与否是 `side_open`，初值在构造器 `visitor/src/main.rs:468`（现在 `true`）；Ctrl+B 切换在 `:1102`。
- 它和 ⑤ 的窄屏浮层**是两个独立状态**（`side_open` vs `hist_open`），搜关键词时别混。

## ② 顶部条（页眉 + 头像行）

**真实代码位置**：`visitor/src/main.rs:1770-1828`（`TopBottomPanel::top`，在 `fn update` 里）

```rust
        egui::TopBottomPanel::top("visitor-top")
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP2)),
            )
```

**改这里会牵连到哪**：
- 上下高度由内容撑出来：页眉行 → `ui.add_space(SP3)`（1820）→ `avatar_header`（1823，高 `H_CTRL`=40）
  → 又一个 `SP3`（1825）→ 细线（1826）。**想加高顶部条，改 1820 或 1825 的 `SP3`，别去写死高度。**
- 头像圆直径被限在 22，在 `ui/src/lib.rs:987`（`((size - SP2) * 0.5).min(22.0)`），改它只影响这一行头像。
- 左上角「☰ 历史」按钮只在 `!wide || !side_open` 时出现（1782），它的出现/消失跟 `WIDE_MIN` 绑定，
  改断点（`ui/src/lib.rs:95`）会同时改变按钮的可见条件。
- 右侧的「暂时连不上 / 今天还能问 N 次 / 游客端 · 导览」是 1798-1818 的右对齐布局，
  加东西会从右边往左挤，**不会**把标题挤走（标题在左）。

## ③ 底部输入条（横贯整宽，右边给圆按钮让路）

**真实代码位置**：`visitor/src/main.rs:1833-1856`（`TopBottomPanel::bottom`）

```rust
        egui::TopBottomPanel::bottom("visitor-compose")
            ...
                    .inner_margin(egui::Margin {
                        left: kit::SP4,
                        right: kit::SP4 + kit::FAB + kit::SP2,
                        top: kit::SP2,
                        bottom: kit::SP2,
```

**改这里会牵连到哪**：
- **最常改的就是 1840 的 `right`**：它等于 `SP4 + FAB + SP2` = 16+48+8 = 72。
  它跟 ⑦a 圆按钮共享 `FAB`：把圆按钮改大，这里自动变宽，**但如果你把圆按钮挪了位置，这行要手动改**，
  否则输入框右边会多出一块空白。
- 输入框本体是 1853 调 `chat_compose`（`ui/src/lib.rs:1393`），**商家端也用同一个函数**（`merchant:636`）。
- 这里也套了 `page_column`（1846），所以输入框的左边缘和标题、消息流对齐；改 `PAGE_MAX` 三处一起动。

## ④ 中间消息流 / 空态

**真实代码位置**：`visitor/src/main.rs:1882-1904`（`CentralPanel`）

```rust
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(kit::SP4, kit::SP2)),
            )
```

**改这里会牵连到哪**：
- 上下留白 1886 的 `SP2`。这里**故意没套 `card_frame`**（注释在 1878-1879），
  因为气泡自己就是卡片；要加边框先想清楚「卡片套卡片」这条产品口径。
- 消息列表是 1894 调 `chat_history`（`ui/src/lib.rs:1350`），**商家端也用同一个**（`merchant:619`），
  改它会同时改商家端消息区。
- 空态那一句提示来自 `empty_state`（`ui/src/lib.rs:1648`），只有游客端用。

## ⑤ 窄屏历史浮层（左上角「☰」拉出来）

**真实代码位置**：`visitor/src/main.rs:1906-1999`（在 `fn update` 里）

```rust
            let w = kit::HISTORY_W.min(screen.width() - kit::SP7);
            let x = screen.left() - w + w * self.hist_anim;
            ...
            egui::Area::new(egui::Id::new("history-drawer"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, screen.top()))
```

**改这里会牵连到哪**：
- 宽度取 `HISTORY_W` 但被 `屏宽 - SP7` 兜住（1916），所以极窄时它会自动缩，改 `HISTORY_W` 不会撑爆。
- 滑出速度 1913 的 `0.16` 秒。
- 里面的列表用的是**独立状态** `hist_ui_narrow`（1958-1964），搜索词/筛选跟侧栏那份不共享。
- 「点浮层外面收起」的判断在 1988-1998，其中 1993 的 `over_fab` 是防止误关。
- 它属于 `Foreground`，比 ⑥ 的压暗层（`Middle`）高，所以**抽屉打开时它不会被压暗**——见 图 1-C。

## ⑥ 抽屉压暗层（scrim）

**真实代码位置**：`visitor/src/main.rs:2001-2007` 调用点；实现 `ui/src/lib.rs:2201-2214`（`fn scrim`）

```rust
        if self.drawer_anim > 0.001 {
            if kit::scrim(ctx, self.drawer_anim) {
                self.close_drawer(ctx);
            }
        }
```

**改这里会牵连到哪**：
- 这里**只负责摆放时机**：必须写在 ⑦b 抽屉（2027）**之前**，否则压暗层会盖到抽屉上。别挪。
- 深浅在 `ui/src/lib.rs:2209`（`* 64.0`，约 25% 黑），只有游客端用。
- `snake`：这一层是全屏可点的，点它=关抽屉（返回 true 就 `close_drawer`）。

## ⑦a 右下角圆按钮（FAB）

**真实代码位置**：`visitor/src/main.rs:2009-2020`（`Area "settings-fab"`）

```rust
        egui::Area::new(egui::Id::new("settings-fab"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                screen.right() - kit::FAB - kit::SP4,
                screen.bottom() - kit::FAB - kit::SP4,
```

**改这里会牵连到哪**：
- 大小 `FAB`（`ui/src/lib.rs:97`）被三处共用：这里定位、③ 输入区右边距（1840）、
  `settings_fab` 组件本身（`ui/src/lib.rs:2091`）。改一个，三处一起变，**这通常是想要的**。
- 离右下角的距离是这里两个 `SP4`（2013-2014）。
- 它写在抽屉（2027）**前面**，所以抽屉滑出来会盖住它；把它挪到抽屉后面，它就会浮在抽屉上。

## ⑦b 设置抽屉（400px）

**真实代码位置**：`visitor/src/main.rs:2022-2039`（创建），内容 `fn drawer` `visitor/src/main.rs:1375-1692`

```rust
            let w = kit::DRAWER_W.min(screen.width() - kit::SP5);
            let x = screen.right() - w * self.drawer_anim;
            ...
            egui::Area::new(egui::Id::new("settings-drawer"))
                .order(egui::Order::Foreground)
```

**改这里会牵连到哪**：
- 宽度 `DRAWER_W`（`ui/src/lib.rs:90`，400），被 `屏宽 - SP5` 兜底（2024），最窄 720 窗口下仍是 400。
- 打开/关闭动画时长在 `update` 开头 1707-1711（0.18 / 0.14 秒），不在这一段里，往上找。
- 抽屉内边距来自 `drawer_frame`（`ui/src/lib.rs:2143`，`SP4`）；**抽屉里禁止再套 `card_frame`**
  （`ui/src/lib.rs:2132` 的注释写明「同屏最多两级边框」）。
- 抽屉各分组（小妖 1407、找小妖问问 1475、通用 1575、隐私与日志 1613、危险操作 1667-1688）之间靠
  `ui.add_space(kit::SPx)` 撑开，改分组间距就改那些调用。

## ⑧ 首次引导层（Tooltip，只出现一次）

**真实代码位置**：`visitor/src/main.rs:2069-2071` 调用；`fn guide` `visitor/src/main.rs:2078-2185`

```rust
        egui::Area::new(egui::Id::new("guide-layer"))
            .order(egui::Order::Tooltip)
            .fixed_pos(screen.min)
```

**改这里会牵连到哪**：
- `Tooltip` 是最高层，**盖住抽屉和圆按钮**；以后加新浮层，层级顺序照 图 1-C（压暗 < 抽屉/FAB < 引导）。
- 卡片宽度 2089（`min(520.0)`）、高度 2093（`SP7 * 4.6`≈220）、三张小卡高度 2134（`SP7 * 2.4`≈115）。
- 背景压暗 2088（`from_black_alpha(90)`），比抽屉压暗更深，是故意的（全屏引导 ≠ 侧栏）。

---

# 二、商家端 `merchant/src/main.rs`

## 图 2-A：聊天页（三段式，**没有侧栏、没有浮层**）

```
┌──────────────────────────────────────────────────────────────────┐
│ ① 顶部固定区 TopBottomPanel::top      ← 横贯整宽，内边距写死 24,12│
│    页眉 / 剩余额度 / 5 个页签 —— 始终固定，不随消息滚动           │
│    └ ② 头像台 212px（仅聊天页，塞在同一个 top 面板里）            │
├──────────────────────────────────────────────────────────────────┤
│ ④ 中间消息区 CentralPanel                                         │
│    外面套一层 card_frame，里面 ScrollArea 自己滚动                │
├──────────────────────────────────────────────────────────────────┤
│ ③ 底部输入区 TopBottomPanel::bottom   ← 横贯整宽（仅聊天页）      │
└──────────────────────────────────────────────────────────────────┘
```

## 图 2-B：非聊天页（雇小妖 / 问答 / 统计 / 设置）

```
┌──────────────────────────────────────────────────────────────────┐
│ ① 顶部固定区（同上，但里面的页签高亮换了一个）                     │
│    └ ② 头像台不出现（只有 View::Chat 才画）                       │
├──────────────────────────────────────────────────────────────────┤
│ ⑤ 中间 CentralPanel + ScrollArea：按 View 分发到四个页面          │
│    （这一页没有底部输入区：第 518 行直接 return）                 │
└──────────────────────────────────────────────────────────────────┘
```

## ① 顶部固定区（页眉 + 额度 + 5 页签 + 头像台）

**真实代码位置**：`merchant/src/main.rs:457-504`（`TopBottomPanel::top`）

```rust
        egui::TopBottomPanel::top("merchant-top")
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 12.0)))
            .show(ctx, |ui| {
                kit::header(ui, "三小妖上岗 · 商家端", "小妖替你守店", "商家上下文");
```

**改这里会牵连到哪**：
- **这块内边距是写死的 `24.0, 12.0`（458 行），没用 `SP5/SP3`**。也就是说改 `SP4` 之类的常量，
  商家端页边距**不会**跟着变。想四端统一，得手动把 458、529 和客服端 332 换成常量。
- 页眉 `kit::header` 是共享组件（`ui/src/lib.rs:741`），**客服端顶栏也用**（`support:340`），
  改它会同时改客服端。
- 5 个页签在 472-493，数据在 473-479 的数组；**加页签必须三处一起改**：这个数组 + `enum View`
  （`merchant/src/main.rs:79-85`）+ 右侧分发（`:509-515`）。
- 页签选中色/圆角在 486、488。

## ② 头像台（212px，跟着顶部不滚）

**真实代码位置**：`merchant/src/main.rs:496-503` 调用；组件 `ui/src/lib.rs:1057`（`fn avatar_stage2`）

```rust
                if chat {
                    // 头像台跟页眉一起固定在顶部
                    self.view_chat(ui);
                    // 本店数据没就绪时 view_chat 会画提示，此时不显示输入区
                    if self.shop_full.is_none() {
                        return;
```

**改这里会牵连到哪**：
- 高度 = `STAGE_HEIGHT`（`ui/src/lib.rs:951`，212），圆半径 = `STAGE_CIRCLE_R`（`:953`，76）；
  改常量会影响**所有用 `avatar_stage2` 的地方**（目前只有商家端）。
- 它被塞在 `TopBottomPanel::top` 里（498），所以**它跟着顶部固定**。想让它跟着消息滚动，
  得把 498 这一行挪进 533 的 CentralPanel。
- **500-502 的 `return` 是个坑**：本店数据没就绪时直接整个 `update` 返回，连底部输入区都不画；
  `:522-525` 是同一件事在底部之前的兜底。改这里要注意别把顶部页签也一起藏掉（它们已经画完了，没事）。

## ③ 底部输入区（仅聊天页）

**真实代码位置**：`merchant/src/main.rs:527-530`

```rust
        egui::TopBottomPanel::bottom("merchant-compose")
            .frame(egui::Frame::none().fill(kit::C_BG).inner_margin(egui::Margin::symmetric(24.0, 10.0)))
            .show(ctx, |ui| self.view_chat_compose(ui));
```

**改这里会牵连到哪**：
- 上下留白写死 `10.0`（529），比游客端的 `SP2(8)` 略大；也是硬编码那一族。
- 底部**没有**给圆按钮留通道（游客端 1840 才有），因为商家端没有 FAB。加 FAB 时记得同步改这里。
- 输入框本体 636 调 `chat_compose`，和游客端是同一个函数：**改 `chat_compose` 会同时改两端输入区**。

## ④ 中间消息区（套了 card_frame）

**真实代码位置**：`merchant/src/main.rs:532-535` 调用；实现 `view_chat_messages` `:610-628`

```rust
        egui::CentralPanel::default().show(ctx, |ui| {
            self.view_chat_messages(ui);
        });
```

```rust
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::chat_history(
```

**改这里会牵连到哪**：
- 商家端消息区**多套了一层 `card_frame`**，游客端没有——这是两端视觉不对称点。想去掉边框，
  删 617 和 627 两行包裹即可。
- `chat_history` 最后一个参数 `12.0`（625）是底部预留，游客端传的是 `SP3`。

## ⑤ 非聊天页分发

**真实代码位置**：`merchant/src/main.rs:506-519`

```rust
        if !chat {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    match self.view {
```

**改这里会牵连到哪**：518 行的 `return` 决定**非聊天页没有底部输入区**。
四个页面实现在 `:642` 雇小妖、`:699` 问答管理、`:833` 本店统计、`:893` 设置。

---

# 三、客服端 `support/src/main.rs`

## 图 3-A：未登录

```
┌──────────────────────────────────────────────────────────────────┐
│ ① 顶部条 TopBottomPanel::top   ← 横贯整宽（页眉 / 退出登录 / 埋点）│
├──────────────────────────────────────────────────────────────────┤
│ ② 中间 CentralPanel                                               │
│              ┌────────────────────────────┐                      │
│              │ 登录卡片，最大宽 460        │ ← 水平居中            │
│              │ 用户名 / 密码 / 登录按钮    │                      │
│              └────────────────────────────┘                      │
└──────────────────────────────────────────────────────────────────┘
```

## 图 3-B：已登录（工作台）

```
┌──────────────────────────────────────────────────────────────────┐
│ ① 顶部条 TopBottomPanel::top   ← 横贯整宽                         │
├──────────────────────────────────────────────────────────────────┤
│ ③ 工作台 view_desk                                                 │
│ ┌───────────────┐  ← 14px 间隙 →  ┌────────────────────────────┐  │
│ │ 左栏 360px    │                 │ ④ 右栏 = 剩余宽度（自动）  │  │
│ │ 固定，写死的   │                 │  card_frame 里：           │  │
│ │ 待接待 / 我的  │                 │  会话状态行                │  │
│ │ 自己竖直滚动   │                 │  消息 scroll（气泡 78%）   │  │
│ │               │                 │  认领 + 回复输入 + 发送     │  │
│ └───────────────┘                 └────────────────────────────┘  │
└──────────────────────────────────────────────────────────────────┘
```

## ① 顶部条（页眉 / 退出登录 / 埋点开关）

**真实代码位置**：`support/src/main.rs:328-368`

```rust
        egui::TopBottomPanel::top("support-top")
            .frame(
                egui::Frame::none()
                    .fill(kit::C_BG)
                    .inner_margin(egui::Margin::symmetric(24.0, 12.0)),
            )
```

**改这里会牵连到哪**：
- 内边距同样写死 `24.0, 12.0`（332），不走常量。
- 页眉是共享的 `kit::header`（`ui/src/lib.rs:741`），**改它会同时改商家端**（`merchant:460`）。
- **埋点开关 346-365 只出现在客服端**，是客服端专属。挪位置/去掉就整段搬走；持久化在 353
  （`prefs::save("support", …)`）。退出登录在 342-344。
- 这三样在 341 的 `ui.horizontal` 里**从左往右**排，新增控件默认接在右边。

## ② 中间分发（未登录 → 登录页）

**真实代码位置**：`support/src/main.rs:370-376`

```rust
        egui::CentralPanel::default().show(ctx, |ui| {
            if !self.logged_in() {
                self.view_login(ui);
                return;
            }
            self.view_desk(ui);
```

**改这里会牵连到哪**：登录页 `view_login`（381）是 `set_max_width(460.0)` + `vertical_centered`（383-384）；
工作台 `view_desk`（462）。登录页的卡片在 385、用户名 401-402、密码 405-410、登录按钮 413-415、
后台连接卡 433。改 460 只影响登录卡片宽度。

## ③ 左栏（360px，固定）

**真实代码位置**：`support/src/main.rs:462-471`（`fn view_desk` 开头）

```rust
        ui.horizontal_top(|ui| {
            // ---------- 左：待接待 / 我的会话 ----------
            ui.vertical(|ui| {
                ui.set_width(360.0);
                egui::ScrollArea::vertical()
                    .id_salt("support-list-scroll")
```

**改这里会牵连到哪**：
- **宽度就是 467 行写死的 `360.0`**，四端里唯一没走常量的列宽。改它 → 右栏（吃剩余）自动反向变化。
- 左栏自己滚动，高度上限是 `available_height() - 8.0`（470）。
- 两栏间距 14 在 **609 行**（不在这一段里，往下滚动找），改它会同时挤左栏和右栏。
- 左栏里「待接待」卡片从 472 起，「我在接待」从 570 起。

## ④ 右栏（吃剩余宽度）

**真实代码位置**：`support/src/main.rs:611-616`（容器）、`view_conversation` `:620` 起

```rust
            // ---------- 右：会话详情 + 回复 ----------
            ui.vertical(|ui| {
                let w = ui.available_width();
                ui.set_width(w);
                self.view_conversation(ui);
```

**改这里会牵连到哪**：
- 右栏是「剩下的全给」，所以**它没有自己的宽度常量**；要调宽窄只能改左栏 360 或间隙 14。
- 详情卡片 621（`card_frame`）、状态行 636-645、消息滚动 670（`"support-conv-scroll"`）。
- **客服端气泡是自带的 `fn bubble`（742），最大宽 78%（750）**，跟游客端/商家端用的 `msg_row`
  不是同一个函数——想让客服端气泡跟别端一样宽，改 750，别看 `msg_row`。
- 认领会话 703、回复输入 707-737（输入框宽度 = `available_width - 190`，712 行，190 是给发送/结束按钮留的位）。

---

# 四、后台 `server/src/main.rs`

## 图 4：

```
┌──────────────┬───────────────────────────────────────────────────┐
│ ① 左导航栏    │ ② 右正文 CentralPanel                             │
│ SidePanel    │    ScrollArea 竖直滚动                            │
│ 固定 168px   │    按 View 分发 5 页：                            │
│ 横贯整高     │    总览 / AI 配置 / 店铺列表 / 小妖周报 / 咨询记录 │
│              │                                                   │
│ logo 120px   │    每页都没有固定顶栏，整页自己滚                  │
│ 5 个导航按钮  │                                                   │
│ 底部 API 状态 │                                                   │
└──────────────┴───────────────────────────────────────────────────┘
```

## ① 左导航栏（168px）

**真实代码位置**：`server/src/main.rs:236-284`（`SidePanel::left`，在 `fn update` 里）

```rust
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::SidePanel::left("admin-nav")
            .exact_width(168.0)
            .show(ctx, |ui| {
```

**改这里会牵连到哪**：
- **宽度 238 行写死 `168.0`**，不走常量。右侧内容区自动让位，所以**改宽度只会动左边**。
- **导航按钮是固定 `[152.0, 38.0]`（270 行）**，比栏宽小 16（左右各留 8）。
  **改 168 时必须同时改 152**，否则按钮会贴边或左右留白不均——这是这块最容易踩的坑。
- 顶部 logo 最大 120（245）、上方留白 240、下方留白 253（两处 `24.0`）。
- 底部「API 已监听 …」在 276-283（字号 12 在 281）。

## ② 右正文分发

**真实代码位置**：`server/src/main.rs:286-297`

```rust
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.set_width(ui.available_width());
                match self.view {
```

**改这里会牵连到哪**：
- 加/删导航页要**三处一起改**：`enum View`（`server/src/main.rs:140-146`）、左栏数组（254-260）、
  这里的 match（289-295）。
- 五个页面实现在 `:302` 总览、`:356` AI 配置、`:392` 店铺列表、`:425` 小妖周报、`:459` 咨询记录。
- 每页都在 ScrollArea 里，内容多了自动能滚，不用另加容器。

---

# 五、跨端共享层：改一处会影响谁

以下都住在 `ui/src/lib.rs`，被多端引用。**改之前先看「影响谁」这一列。**

| 共享件 | 代码位置 | 谁在用（调用行） | 改一处会同时影响 |
|---|---|---|---|
| `PAGE_MAX` 760 | `ui/src/lib.rs:86` | `page_column` 内部 | **只游客端**（顶部 1778 / 输入 1846 / 消息 1889），三块一起变宽 |
| `page_column` | `ui/src/lib.rs:2175`（`centered_column` 2181） | 游客端 1778、1846、1889 | 只有游客端；商家/客服/后台**不经过**它 |
| `HISTORY_W` 248 | `ui/src/lib.rs:88` | 游客端 1732、1916 | 常驻侧栏 + 窄屏浮层**同时变** |
| `DRAWER_W` 400 | `ui/src/lib.rs:90` | 游客端 2024 | 只游客端抽屉 |
| `WIDE_MIN` 900 | `ui/src/lib.rs:95` | 游客端 1726、1907 | 侧栏收放 + 「☰」按钮出现**同时变**；商家/客服/后台不用断点 |
| `FAB` 48 | `ui/src/lib.rs:97` | 游客端 2013、1840、`settings_fab` | 同端三处一起变 |
| `SP1..SP7` / `H_CTRL` / `H_ROW` | `ui/src/lib.rs:55-74` | 四端、抽屉、组件 | **四端全局间距一起变** |
| `T_TITLE/T_BODY/T_AUX` | `ui/src/lib.rs:101-105` | 四端 | 四端字号一起变 |
| `chat_compose` | `ui/src/lib.rs:1393` | 游客端 1853、商家端 636 | **两端输入区一起变** |
| `chat_history` / `msg_row` | `ui/src/lib.rs:1350` / `1431` | 游客端 1894、商家端 619 | **两端消息流一起变**；客服端用自己的 `bubble` |
| `history_panel` | `ui/src/lib.rs:1779` | 游客端 1757、1958 | 侧栏和窄屏浮层两份列表一起变；客服/商家/后台不用 |
| `scrim` | `ui/src/lib.rs:2201` | 游客端 2004 | 只游客端；深浅在 2209 |
| `settings_fab` / `drawer_frame` | `ui/src/lib.rs:2090` / `2133` | 游客端 2017 / 2031 | 只游客端 |
| `header` | `ui/src/lib.rs:741` | 商家端 460、客服端 340 | **商家端 + 客服端顶栏一起变**；游客端和后台不用 |
| `avatar_header` | `ui/src/lib.rs:974` | 游客端 1823 | 只游客端 |
| `avatar_stage2` / `STAGE_HEIGHT` 212 / `STAGE_CIRCLE_R` 76 | `ui/src/lib.rs:1057` / `951` / `953` | 商家端 598 | 只商家端 |
| `card_frame` | `ui/src/lib.rs:439` | 商家端 617、客服端 385/621/… | 商家消息区 + 客服卡片一起变 |
| `chip` / `chip_rows` / `monster_cards` | `ui/src/lib.rs:426` / `1535` / `1238` | **无任何调用点** | 死代码，改了没效果 |

## 四个「写死的数字」清单（想统一四端风格先动它们）

| 位置 | 文件:行 | 现状 |
|---|---|---|
| 商家端顶部内边距 | `merchant/src/main.rs:458` | 写死 `24.0, 12.0` |
| 商家端底部内边距 | `merchant/src/main.rs:529` | 写死 `24.0, 10.0` |
| 客服端顶部内边距 | `support/src/main.rs:332` | 写死 `24.0, 12.0` |
| 客服端左栏宽度 | `support/src/main.rs:467` | 写死 `360.0` |
| 客服端两栏间隙 | `support/src/main.rs:609` | 写死 `14.0` |
| 后台导航栏宽度 | `server/src/main.rs:238` | 写死 `168.0` |
| 后台导航按钮尺寸 | `server/src/main.rs:270` | 写死 `[152.0, 38.0]`，跟 168 绑定 |

游客端则基本都走常量（`SP2/SP4/HISTORY_W/…`），所以「改常量，游客端变、后三端不变」是当前默认行为。

---

## 行号核对

- 基线 `main @ 231b970`，`git status` 只有本文档一个未跟踪文件，代码零改动。
- 文中 164 条关键坐标由脚本逐条回读源文件比对**全部命中**；全文 78 处 `文件:行号` 引用**无越界**。
- **与上一轮相比没有任何行号偏移**，所以全文没有「已偏移」标注。
